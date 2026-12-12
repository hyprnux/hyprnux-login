//! The system's PAM: [`Pam`] over libpam, with a time limit.
//!
//! Every PAM call runs on a thread of its own and the caller waits on a
//! channel until a deadline. PAM modules can block (a network account service,
//! a home directory daemon) and a blocked PAM call cannot be cancelled, so a
//! call that runs out of time is abandoned: the answer is
//! [`PamError::TimedOut`] and the server ends the process, which ends the
//! thread. The caller never lends memory to a thread it may abandon: the
//! thread owns its copy of the password and wipes it when it ends.
//!
//! Setting a password and checking it are two calls with one budget of
//! [`PAM_LIMIT`]: the budget starts when the password is set and the check
//! uses what is left of it.

use std::cell::Cell;
use std::ffi::{c_int, CStr, CString};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Instant;

use zeroize::Zeroizing;

use super::sys::{self, Step, PAM_AUTHTOK_ERR, PAM_MAXTRIES};
use super::{Pam, PamError, PAM_LIMIT};
use crate::validate::{Secret, UserName};

/// The PAM service that sets the password: the quality check, then the
/// password database. It has no keyring module.
const SET_SERVICE: &CStr = c"hyprnux-firstboot-passwd";
/// The PAM service of a real login, which the new password is checked against.
const LOGIN_SERVICE: &CStr = c"hyprnux-login";
/// The steps that set the password.
const SET_STEPS: &[Step] = &[Step::ChangeToken];
/// The steps of a login check: the password, then the account. Never a
/// session and never credentials.
const LOGIN_STEPS: &[Step] = &[Step::Authenticate, Step::AccountManagement];
/// The name of a thread that runs PAM.
const THREAD_NAME: &str = "pam";

/// The system's PAM.
#[derive(Debug, Default)]
pub struct SystemPam {
    /// When the budget of the password being set ends. The engine serves one
    /// client at a time on one thread, so a `Cell` is enough.
    deadline: Cell<Option<Instant>>,
}

impl SystemPam {
    /// A PAM with no budget running.
    pub fn new() -> SystemPam {
        SystemPam::default()
    }
}

impl Pam for SystemPam {
    fn change_password(&self, user: &UserName, password: &Secret) -> Result<(), PamError> {
        let deadline = Instant::now() + PAM_LIMIT;
        self.deadline.set(Some(deadline));
        match transact(SET_SERVICE, user, password, SET_STEPS, deadline) {
            Ok(()) => Ok(()),
            Err(Failure::Status(status)) if is_rejection(status) => Err(PamError::Rejected),
            Err(Failure::TimedOut) => Err(PamError::TimedOut),
            Err(Failure::Status(_) | Failure::Broken) => Err(PamError::Failed),
        }
    }

    fn verify_login(&self, user: &UserName, password: &Secret) -> Result<(), PamError> {
        let deadline = self
            .deadline
            .get()
            .unwrap_or_else(|| Instant::now() + PAM_LIMIT);
        match transact(LOGIN_SERVICE, user, password, LOGIN_STEPS, deadline) {
            Ok(()) => Ok(()),
            Err(Failure::TimedOut) => Err(PamError::TimedOut),
            Err(Failure::Status(_) | Failure::Broken) => Err(PamError::Failed),
        }
    }
}

/// Why a transaction did not work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Failure {
    /// A step ended with this PAM status.
    Status(c_int),
    /// The deadline passed before the transaction ended.
    TimedOut,
    /// The transaction could not be run at all: no thread, a thread that
    /// panicked, a name PAM cannot take.
    Broken,
}

/// Whether `status` is the quality check refusing the password.
fn is_rejection(status: c_int) -> bool {
    status == PAM_AUTHTOK_ERR || status == PAM_MAXTRIES
}

/// Runs `steps` of `service` for `user` with `password` on a thread of its
/// own, waiting until `deadline`.
fn transact(
    service: &'static CStr,
    user: &UserName,
    password: &Secret,
    steps: &'static [Step],
    deadline: Instant,
) -> Result<(), Failure> {
    let Ok(user) = CString::new(user.as_str()) else {
        return Err(Failure::Broken);
    };
    // The thread owns this copy: it may outlive the wait.
    let password = Zeroizing::new(password.expose().to_vec());
    match bounded(deadline, move || sys::run(service, &user, &password, steps)) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(status)) => Err(Failure::Status(status)),
        Err(failure) => Err(failure),
    }
}

/// Runs `work` on a thread and waits for its result until `deadline`. A thread
/// that is still running at the deadline is left to run: it cannot be
/// cancelled, and the caller ends the process.
fn bounded<T: Send + 'static>(
    deadline: Instant,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Failure> {
    let (sender, receiver) = mpsc::channel();
    thread::Builder::new()
        .name(THREAD_NAME.to_owned())
        .spawn(move || {
            // The receiver is gone when the wait ended: nobody wants the result.
            let _ = sender.send(work());
        })
        .map_err(|_error| Failure::Broken)?;
    match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(result) => Ok(result),
        Err(RecvTimeoutError::Timeout) => Err(Failure::TimedOut),
        Err(RecvTimeoutError::Disconnected) => Err(Failure::Broken),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_call_that_ends_in_time_gives_its_result() {
        let deadline = Instant::now() + Duration::from_secs(30);
        assert_eq!(bounded(deadline, || 7), Ok(7));
    }

    #[test]
    fn a_call_that_does_not_end_by_the_deadline_is_abandoned() {
        let (release, wait) = mpsc::channel::<()>();
        let deadline = Instant::now() + Duration::from_millis(50);
        let outcome = bounded(deadline, move || {
            // Blocks until the test lets it go, like a PAM module that waits.
            let _ = wait.recv();
            7
        });
        assert_eq!(outcome, Err(Failure::TimedOut));
        // Lets the abandoned thread end.
        drop(release);
    }

    #[test]
    fn a_call_that_panics_is_a_broken_transaction() {
        let deadline = Instant::now() + Duration::from_secs(30);
        let outcome = bounded(deadline, || -> u8 { panic!("a module failed") });
        assert_eq!(outcome, Err(Failure::Broken));
    }

    #[test]
    fn a_deadline_that_has_passed_does_not_wait() {
        let (release, wait) = mpsc::channel::<()>();
        let outcome = bounded(Instant::now(), move || {
            let _ = wait.recv();
        });
        assert_eq!(outcome, Err(Failure::TimedOut));
        drop(release);
    }

    #[test]
    fn only_the_quality_statuses_are_a_rejection() {
        for status in [PAM_AUTHTOK_ERR, PAM_MAXTRIES] {
            assert!(is_rejection(status), "{status}");
        }
        for status in [0, 1, 3, 4, 7, 9, 10, 13, 19, 21, 25] {
            assert!(!is_rejection(status), "{status}");
        }
    }

    #[test]
    fn a_new_system_pam_has_no_budget_running() {
        assert_eq!(SystemPam::new().deadline.get(), None);
    }
}

//! The seam between the engine and the system's PAM.
//!
//! [`Pam`] is what the account logic asks to set a password and to check,
//! through the real login service, that the account can log in with it.
//! [`SystemPam`] is the implementation over libpam. `NoPam` refuses every call:
//! the arming step takes it, and so do the tests that have no PAM.
//!
//! The trait never carries a PAM message: a message can hold a name, so an
//! answer is one of the four words of [`PamError`] and nothing else.

use std::time::Duration;

use thiserror::Error;

use crate::validate::{Secret, UserName};

// The one module of the engine with `unsafe` code: the binding to libpam.
#[allow(unsafe_code)]
mod sys;
mod system;

pub use system::SystemPam;

/// The time both calls of one `set_password` may take together, 45 seconds.
/// [`SystemPam`] enforces it itself, with a deadline on the thread that runs
/// PAM. The account logic does not wait on PAM: the time limits the protocol
/// documents rely on this one.
pub const PAM_LIMIT: Duration = Duration::from_secs(45);

/// Why PAM did not do what it was asked. It carries no message of PAM's: a
/// message can hold a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum PamError {
    /// The password quality check refused the new password. Only
    /// [`Pam::change_password`] returns it.
    #[error("the password quality check refused the password")]
    Rejected,
    /// PAM failed.
    #[error("PAM failed")]
    Failed,
    /// PAM did not answer within its time limit. The call may still be
    /// running, so nothing may be assumed about what it did.
    #[error("PAM did not answer in time")]
    TimedOut,
    /// There is no PAM to ask: the answer of `NoPam`.
    #[error("this build has no PAM")]
    Unavailable,
}

/// What sets and checks the password of an account. Each call is a single
/// attempt: nothing here retries, and nothing opens a session.
pub trait Pam {
    /// Sets the password of `user` to `password` through PAM's password
    /// service, so the system's quality rules apply to it.
    /// [`PamError::Rejected`] is the quality check's refusal and the only error
    /// that is about the password itself.
    fn change_password(&self, user: &UserName, password: &Secret) -> Result<(), PamError>;

    /// Checks, through the real login service and with one attempt, that
    /// `user` can log in with `password`. It opens no session.
    fn verify_login(&self, user: &UserName, password: &Secret) -> Result<(), PamError>;
}

/// The PAM of a caller that has none: every call is refused. The arming step
/// is given this one, so that what it can do with a password is plain to read.
#[derive(Debug, Clone, Copy)]
pub struct NoPam;

/// The one [`NoPam`], for the places that need a `&'static dyn Pam`.
pub static NO_PAM: NoPam = NoPam;

impl Pam for NoPam {
    fn change_password(&self, _user: &UserName, _password: &Secret) -> Result<(), PamError> {
        Err(PamError::Unavailable)
    }

    fn verify_login(&self, _user: &UserName, _password: &Secret) -> Result<(), PamError> {
        Err(PamError::Unavailable)
    }
}

/// A PAM for the tests: it records every call and answers the results it was
/// given.
#[cfg(test)]
pub(crate) mod fake {
    use std::cell::RefCell;

    use super::{Pam, PamError};
    use crate::validate::{Secret, UserName};

    /// Which of the two calls was made.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) enum PamStep {
        /// `change_password`.
        Change,
        /// `verify_login`.
        Verify,
    }

    /// One call a [`FakePam`] received. The password is a copy kept by a test
    /// double so that a test can check which bytes arrived; no production code
    /// keeps one.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) struct PamCall {
        /// Which call it was.
        pub kind: PamStep,
        /// The account it was made for.
        pub user: String,
        /// The password bytes it received.
        pub password: Vec<u8>,
    }

    /// Answers every `change_password` with `change` and every `verify_login`
    /// with `verify`, and keeps the calls.
    pub(crate) struct FakePam {
        change: Result<(), PamError>,
        verify: Result<(), PamError>,
        calls: RefCell<Vec<PamCall>>,
    }

    impl FakePam {
        /// A PAM that answers `change` to the one call and `verify` to the
        /// other.
        pub(crate) fn new(change: Result<(), PamError>, verify: Result<(), PamError>) -> FakePam {
            FakePam {
                change,
                verify,
                calls: RefCell::new(Vec::new()),
            }
        }

        /// The calls received so far, in order.
        pub(crate) fn calls(&self) -> Vec<PamCall> {
            self.calls.borrow().clone()
        }

        /// Keeps one call.
        fn record(&self, kind: PamStep, user: &UserName, password: &Secret) {
            self.calls.borrow_mut().push(PamCall {
                kind,
                user: user.as_str().to_owned(),
                password: password.expose().to_vec(),
            });
        }
    }

    impl Pam for FakePam {
        fn change_password(&self, user: &UserName, password: &Secret) -> Result<(), PamError> {
            self.record(PamStep::Change, user, password);
            self.change
        }

        fn verify_login(&self, user: &UserName, password: &Secret) -> Result<(), PamError> {
            self.record(PamStep::Verify, user, password);
            self.verify
        }
    }
}

#[cfg(test)]
mod tests {
    use zeroize::Zeroizing;

    use super::*;

    fn user() -> UserName {
        UserName::parse("ada").unwrap()
    }

    fn password() -> Secret {
        Secret::new_password(Zeroizing::new(b"correct horse battery".to_vec())).unwrap()
    }

    #[test]
    fn a_build_without_pam_refuses_both_calls() {
        assert_eq!(
            NO_PAM.change_password(&user(), &password()),
            Err(PamError::Unavailable)
        );
        assert_eq!(
            NO_PAM.verify_login(&user(), &password()),
            Err(PamError::Unavailable)
        );
    }

    #[test]
    fn every_error_has_a_message_that_names_nothing() {
        let messages = [
            (
                PamError::Rejected,
                "the password quality check refused the password",
            ),
            (PamError::Failed, "PAM failed"),
            (PamError::TimedOut, "PAM did not answer in time"),
            (PamError::Unavailable, "this build has no PAM"),
        ];
        for (error, message) in messages {
            assert_eq!(error.to_string(), message);
        }
    }

    #[test]
    fn the_pam_limit_is_forty_five_seconds() {
        assert_eq!(PAM_LIMIT, Duration::from_secs(45));
    }

    #[test]
    fn a_fake_records_the_user_and_the_bytes_of_each_call_in_order() {
        let pam = fake::FakePam::new(Ok(()), Err(PamError::Failed));
        assert_eq!(pam.change_password(&user(), &password()), Ok(()));
        assert_eq!(
            pam.verify_login(&user(), &password()),
            Err(PamError::Failed)
        );
        let call = |kind| fake::PamCall {
            kind,
            user: "ada".to_owned(),
            password: b"correct horse battery".to_vec(),
        };
        assert_eq!(
            pam.calls(),
            [call(fake::PamStep::Change), call(fake::PamStep::Verify)]
        );
    }
}

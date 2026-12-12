//! The two operations that make the account: creating it, and setting its
//! password.
//!
//! Both run under the state lock and both are safe to cut anywhere. The intent
//! to create the account is recorded in the state before the account exists,
//! and the only account the engine ever removes is the one the state names:
//! after a cut, the state says which account may be half made, and the next
//! call looks at the machine and either goes on from a whole account or puts
//! the machine back to fresh. The password is written only by PAM and is never
//! put in an argument, a file, an error or a log line.
//!
//! No error carries a name, a password or the output of a program: a failure
//! names the program and its exit code.

use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

use crate::accounts::{collect_accounts, mail_dir};
use crate::collect::Env;
use crate::error::{AccountError, FileError};
use crate::gate::{Account, Credential};
use crate::pam::PamError;
use crate::process::{Call, Program};
use crate::rootfs;
use crate::state::State;
use crate::store::{Lock, Store};
use crate::validate::{FullName, Secret, UserName};

/// How long a `getent` lookup of one name may run, in seconds.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);
/// How long `faillock` may run, in seconds.
const FAILLOCK_TIMEOUT: Duration = Duration::from_secs(10);
/// The most bytes read from the list of the login shells, 16 KiB.
const SHELLS_MAX_BYTES: u64 = 16 * 1024;
/// The login shell of the account when the system has fish and lists it. It is
/// also the line of the list of the login shells that says so.
const FISH_SHELL: &str = "/usr/bin/fish";
/// The login shell of the account otherwise.
const BASH_SHELL: &str = "/bin/bash";
/// The group the account joins, so that it can administer the machine.
const ADMIN_GROUP: &str = "wheel";
/// The exit code of a program that did what it was asked.
const EXIT_OK: i32 = 0;
/// The exit code of `getent` when the key is not in the database.
const GETENT_NOT_FOUND: i32 = 2;
/// The exit code of `useradd` when the name is already in use.
const USERADD_NAME_IN_USE: i32 = 9;
/// The exit code of `userdel` when the account does not exist.
const USERDEL_NO_SUCH_USER: i32 = 6;

/// Records the intent to create the account `name`, then creates it: a home
/// directory, a group of its own, membership of `wheel`, a locked password and
/// the login shell the system offers. `full_name` is the name the login screen
/// shows; empty means none.
///
/// The state lock is held for the whole call (another holder makes it
/// [`StoreError::Busy`](crate::error::StoreError::Busy)) and the state is read
/// under it. The phase must allow the creation; that is checked before any
/// program runs. A machine that already has a human account is
/// [`AccountError::AccountsExist`], and a name that an account or a group
/// already has is [`AccountError::NameTaken`]; in both cases nothing is
/// written. So is a name whose home directory or mailbox already exists,
/// whatever stands there: an account that fails is removed with both, and only
/// what `useradd` made itself may go that way.
///
/// The state goes to `pending-password` before `useradd` runs. When `useradd`
/// fails, the account it may have made is removed and the state goes back to
/// `fresh`, unless the name was already in use: that account is not ours and
/// is left alone. When the removal itself fails the state keeps saying
/// `pending-password` and the boot-time check decides. The failure of
/// `useradd` is the error returned in every case but the name in use.
pub fn create_account(
    env: &Env<'_>,
    store: &Store,
    name: &UserName,
    full_name: &FullName,
) -> Result<(), AccountError> {
    let lock = store.lock()?;
    let state = store.read()?.unwrap_or_else(State::fresh);
    let next = state.begin_account(name.clone())?;
    if !collect_accounts(env, store.owner(), &lock)?.is_empty() {
        return Err(AccountError::AccountsExist);
    }
    if exists(env, "passwd", name)? || exists(env, "group", name)? {
        return Err(AccountError::NameTaken);
    }
    // `userdel --remove` deletes the home directory and the mailbox of the
    // account it removes, whatever they hold, and `useradd` reuses a home
    // directory that is already there. The removal of a half-made account
    // would then delete data that was never ours (a kept `/home`, a reinstall).
    // A home directory or a mailbox that is there is a name that is taken. The
    // home directory is checked at the path `useradd` is told to make it at,
    // the mailbox in the directory `login.defs` names (`MAIL_DIR`), the one
    // `userdel` empties.
    let home = home_dir(env, name)?;
    let mailboxes = mail_dir(env, store.owner())?;
    if is_present(&env.paths.homes, name)? || is_present(&mailboxes, name)? {
        return Err(AccountError::NameTaken);
    }
    let shell = login_shell(env, store.owner())?;
    store.write(&lock, &next)?;
    match run_checked(env, &useradd_call(name, full_name, shell, &home)) {
        Ok(()) => Ok(()),
        Err(failure) => Err(undo_creation(env, store, &lock, &next, name, failure)),
    }
}

/// Sets the password of the account the state names, then checks it by one
/// login, and records that the password is set.
///
/// The state lock is held for the whole call and the state is read under it.
/// The phase must be `pending-password`; that is checked before any program
/// runs or PAM is called. The account must be whole: the only human account
/// of the machine, the one the state names, in `wheel`, with a locked password.
/// An account that is not on the machine puts the state back to `fresh`
/// ([`AccountError::Reset`]); one that is there without `wheel`, or without a
/// shadow entry (`useradd` was cut), is removed and does the same, and is never
/// completed or given the password; any other shape is
/// [`AccountError::UnexpectedShape`] and nothing is touched.
///
/// A password the quality check refuses is [`AccountError::PasswordRejected`]:
/// the phase is kept and another password may be sent. A login that does not
/// accept the new password is [`AccountError::LoginRefused`]: the account is
/// removed and the state goes back to `fresh`. A PAM call that runs out of
/// time touches nothing more: it may still be running, so the engine does not
/// clean up after it. The login is checked once, never retried.
///
/// The account databases reach the disk before the state says the password is
/// set, so the state may be cut off behind the password but never ahead of it.
/// When they cannot be flushed the state is left as it is and the error is
/// returned.
pub fn set_password(env: &Env<'_>, store: &Store, password: &Secret) -> Result<(), AccountError> {
    let lock = store.lock()?;
    let state = store.read()?.unwrap_or_else(State::fresh);
    let done = state.password_set()?;
    let Some(user) = state.user() else {
        return Err(AccountError::UnexpectedShape);
    };
    match shape(&collect_accounts(env, store.owner(), &lock)?, user) {
        Shape::Whole => {}
        Shape::Absent => {
            reset(store, &lock, &state)?;
            return Err(AccountError::Reset);
        }
        Shape::Partial => {
            if remove_account(env, user)? {
                reset(store, &lock, &state)?;
                return Err(AccountError::Reset);
            }
            return Err(AccountError::UnexpectedShape);
        }
        Shape::Other => return Err(AccountError::UnexpectedShape),
    }
    match env.pam.change_password(user, password) {
        Ok(()) => {}
        Err(PamError::Rejected) => return Err(AccountError::PasswordRejected),
        Err(error) => return Err(AccountError::Pam(error)),
    }
    match env.pam.verify_login(user, password) {
        Ok(()) => {}
        // The call may still be running in a thread: nothing is cleaned up.
        Err(PamError::TimedOut) => return Err(AccountError::Pam(PamError::TimedOut)),
        Err(_) => return Err(refuse_login(env, store, &lock, &state, user)),
    }
    // The state is on the disk before this call returns; the password and the
    // account must be there first, on whatever filesystem each is kept.
    rootfs::sync_filesystem(&env.paths.etc)?;
    store.write(&lock, &done)?;
    Ok(())
}

/// Runs `call`, which must end with exit code 0. What the program printed is
/// dropped, and wiped, without being read.
fn run_checked(env: &Env<'_>, call: &Call) -> Result<(), AccountError> {
    let code = env.runner.run(call)?.code;
    if code != EXIT_OK {
        return Err(AccountError::ProgramFailed {
            program: call.program(),
            code,
        });
    }
    Ok(())
}

/// Whether `database` (`passwd` or `group`) has an entry called `name`. Only
/// the exit code is read: the entry itself is dropped, and wiped, unread.
fn exists(env: &Env<'_>, database: &str, name: &UserName) -> Result<bool, AccountError> {
    let call = Call::new(Program::Getent)
        .arg(database)
        .arg(name.as_str())
        .timeout(LOOKUP_TIMEOUT);
    let code = env.runner.run(&call)?.code;
    match code {
        EXIT_OK => Ok(true),
        GETENT_NOT_FOUND => Ok(false),
        code => Err(AccountError::ProgramFailed {
            program: call.program(),
            code,
        }),
    }
}

/// The login shell of the account: fish when the system has it as a regular
/// file and lists it among the login shells, bash otherwise. A shell that the
/// list does not have fails the login's `pam_shells` check, which would fail
/// the verification of the password. `owner` is the uid the list must belong
/// to.
fn login_shell(env: &Env<'_>, owner: u32) -> Result<&'static str, AccountError> {
    if !is_regular_file(&env.paths.fish)? {
        return Ok(BASH_SHELL);
    }
    let shells = rootfs::read_root_text(&env.paths.shells, owner, SHELLS_MAX_BYTES)?;
    let listed = shells
        .as_deref()
        .is_some_and(|text| text.lines().any(|line| line.trim() == FISH_SHELL));
    Ok(if listed { FISH_SHELL } else { BASH_SHELL })
}

/// Whether `path` is a regular file, a symbolic link not followed: a link, a
/// directory and a missing path are all "no". Any other failure to look at it
/// is an error.
fn is_regular_file(path: &Path) -> Result<bool, FileError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.file_type().is_file()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(FileError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// The home directory of the account `name`, as `useradd` is told to make it
/// and as the engine looks for it first: the system never picks it.
fn home_dir(env: &Env<'_>, name: &UserName) -> Result<String, FileError> {
    match env.paths.homes.join(name.as_str()).to_str() {
        Some(text) => Ok(text.to_owned()),
        None => Err(FileError::NotUtf8 {
            path: env.paths.homes.clone(),
        }),
    }
}

/// Whether anything is called `name` in `dir`, a symbolic link not followed: a
/// directory, a file, a link and a link to nowhere are all "yes". Any failure
/// to look at it other than "no such entry" is an error, which names `dir` and
/// not the entry, so that it carries no name.
fn is_present(dir: &Path, name: &UserName) -> Result<bool, FileError> {
    match fs::symlink_metadata(dir.join(name.as_str())) {
        Ok(_) => Ok(true),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(FileError::Io {
            path: dir.to_path_buf(),
            source,
        }),
    }
}

/// The `useradd` call that makes the account: the home directory `home`, a
/// group of its own, membership of `wheel` and the login shell `shell`; the
/// comment only when there is a full name; the name last. The home directory
/// is given in full, so that it is the one `create_account` found free, not one
/// that a setting of the system picks. The password is not given, so the
/// account is created locked. `useradd` runs under the default time limit of
/// 30 seconds.
fn useradd_call(name: &UserName, full_name: &FullName, shell: &str, home: &str) -> Call {
    let mut call = Call::new(Program::Useradd)
        .arg("--create-home")
        .arg("--user-group")
        .arg("--groups")
        .arg(ADMIN_GROUP)
        .arg("--shell")
        .arg(shell)
        .arg("--home-dir")
        .arg(home);
    if !full_name.as_str().is_empty() {
        call = call.arg("--comment").arg(full_name.as_str());
    }
    call.arg(name.as_str())
}

/// Puts the machine back after a failed `useradd`, and gives the error to
/// return. `next` is the state that was written before `useradd` ran.
///
/// A name already in use (`useradd` says so by its exit code) means another
/// process made the account first, so it is not ours: nothing is removed, the
/// state goes back to `fresh` and the answer is [`AccountError::NameTaken`].
/// Any other failure removes the account the state names, which `useradd` may
/// have made before it failed, and goes back to `fresh` when that worked. When
/// the removal did not work the state is left as it is, which says
/// `pending-password`: the boot-time check decides. The failure is returned
/// unchanged, except that a state that cannot be written is the error instead:
/// the state then still says `pending-password`, and the next `set_password`
/// finds the account absent and goes back to `fresh`.
fn undo_creation(
    env: &Env<'_>,
    store: &Store,
    lock: &Lock,
    next: &State,
    name: &UserName,
    failure: AccountError,
) -> AccountError {
    let name_in_use = matches!(
        failure,
        AccountError::ProgramFailed {
            program: Program::Useradd,
            code: USERADD_NAME_IN_USE
        }
    );
    if name_in_use {
        return match reset(store, lock, next) {
            Ok(()) => AccountError::NameTaken,
            Err(error) => error,
        };
    }
    // A removal that did not work is dropped on purpose: the failure of
    // `useradd` is the one to report, and the state still names the account, so
    // the boot-time check decides what to do with it.
    if let Ok(true) = remove_account(env, name) {
        if let Err(error) = reset(store, lock, next) {
            return error;
        }
    }
    failure
}

/// Goes back to `fresh` from `state`, which is `pending-password`. The steps
/// already applied are kept.
fn reset(store: &Store, lock: &Lock, state: &State) -> Result<(), AccountError> {
    let fresh = state.rollback_account()?;
    store.write(lock, &fresh)?;
    Ok(())
}

/// Removes the account `name` with its home directory. `true` means the
/// account is gone: `userdel` removed it or says there is none. `false` means
/// `userdel` refused. The only caller passes the user the state names, never
/// one found by a listing. `userdel` runs under the default time limit of 30
/// seconds.
fn remove_account(env: &Env<'_>, name: &UserName) -> Result<bool, AccountError> {
    let call = Call::new(Program::Userdel)
        .arg("--remove")
        .arg(name.as_str());
    let code = env.runner.run(&call)?.code;
    Ok(code == EXIT_OK || code == USERDEL_NO_SUCH_USER)
}

/// What the accounts of the machine are, compared to the one the state names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// The only human account is the one the state names, in `wheel`, with a
    /// locked password.
    Whole,
    /// There is no human account.
    Absent,
    /// The only human account is the one the state names, and it is locked
    /// and not in `wheel`, or has no shadow entry: `useradd` was cut between
    /// its steps.
    Partial,
    /// Anything else: nothing is touched.
    Other,
}

/// The shape of `accounts` against `user`.
fn shape(accounts: &[Account], user: &UserName) -> Shape {
    match accounts {
        [] => Shape::Absent,
        [only] if only.name.as_ref() == Some(user) => match (only.credential, only.in_wheel) {
            (Credential::Locked, true) => Shape::Whole,
            // `useradd` was cut between its steps: no shadow entry yet, or no
            // `wheel` yet. Never completed, never reused.
            (Credential::Locked, false) | (Credential::Missing, _) => Shape::Partial,
            (Credential::Open, _) => Shape::Other,
        },
        _ => Shape::Other,
    }
}

/// What follows a login that did not accept the new password: the failed-login
/// tally of the account the state names is reset, the account is removed, and
/// the state goes back to `fresh` when the account is gone. The answer is always
/// [`AccountError::LoginRefused`], except that a state that cannot be written is
/// the error instead.
///
/// The tally comes first: `faillock` finds the account by its name, so it cannot
/// reset the tally of an account that is already gone, and a tally left behind
/// would count against the next account of that name.
fn refuse_login(
    env: &Env<'_>,
    store: &Store,
    lock: &Lock,
    state: &State,
    user: &UserName,
) -> AccountError {
    let tally = Call::new(Program::Faillock)
        .arg("--user")
        .arg(user.as_str())
        .arg("--reset")
        .timeout(FAILLOCK_TIMEOUT);
    // The outcome is not read: there is nobody to tell, and nothing may hide
    // the refusal of the login. A tally that stays is for the boot-time check.
    let _ = env.runner.run(&tally);
    // A removal that did not work is dropped on purpose: nothing may hide the
    // refusal of the login. The state keeps saying `pending-password` and the
    // account stays for the boot-time check.
    if let Ok(true) = remove_account(env, user) {
        if let Err(error) = reset(store, lock, state) {
            return error;
        }
    }
    AccountError::LoginRefused
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;
    use std::rc::Rc;

    use zeroize::Zeroizing;

    use super::*;
    use crate::accounts::fixtures::{command_line, Machine};
    use crate::collect::fixtures::{euid, Tree};
    use crate::error::{
        AccountsError, ParseError, ParseKind, ProcessError, StoreError, TransitionError,
    };
    use crate::pam::fake::{FakePam, PamCall, PamStep};
    use crate::pam::PAM_LIMIT;
    use crate::process::fake::{exit, FakeRunner};
    use crate::process::Output;
    use crate::state::{Op, Phase, Step};

    /// What a program of a test prints, which no error may repeat.
    const LEAK: &str = "leaked-program-output";
    /// The password of the tests, which no error may repeat.
    const PASSWORD: &str = "correct horse battery";

    const PASSWD_CALL: &str = "getent passwd";
    const USERDB_CALL: &str = "userdbctl --with-nss=no --json=short user";
    const WHEEL_CALL: &str = "getent group wheel";
    const SHADOW_CALL: &str = "getent shadow ada";
    const PASSWD_NAME_CALL: &str = "getent passwd ada";
    const GROUP_NAME_CALL: &str = "getent group ada";
    const USERDEL_CALL: &str = "userdel --remove ada";
    const FAILLOCK_CALL: &str = "faillock --user ada --reset";

    fn ada() -> UserName {
        UserName::parse("ada").unwrap()
    }

    fn ada_admin() -> FullName {
        FullName::parse("Ada Admin").unwrap()
    }

    fn password() -> Secret {
        Secret::new_password(Zeroizing::new(PASSWORD.as_bytes().to_vec())).unwrap()
    }

    // The pure part: the shape of the accounts and the `useradd` call.

    fn account(name: Option<&str>, in_wheel: bool, credential: Credential) -> Account {
        Account {
            name: name.map(|text| UserName::parse(text).unwrap()),
            in_wheel,
            credential,
        }
    }

    #[test]
    fn the_shape_of_the_accounts_decides_what_may_be_done() {
        let made = account(Some("ada"), true, Credential::Locked);
        let cases: Vec<(Vec<Account>, Shape)> = vec![
            (vec![], Shape::Absent),
            (vec![made.clone()], Shape::Whole),
            (
                vec![account(Some("ada"), false, Credential::Locked)],
                Shape::Partial,
            ),
            // Cut after `passwd` and before `shadow`: whatever `wheel` says,
            // the account is never completed.
            (
                vec![account(Some("ada"), true, Credential::Missing)],
                Shape::Partial,
            ),
            (
                vec![account(Some("ada"), false, Credential::Missing)],
                Shape::Partial,
            ),
            (
                vec![account(Some("ada"), true, Credential::Open)],
                Shape::Other,
            ),
            (
                vec![account(Some("ada"), false, Credential::Open)],
                Shape::Other,
            ),
            (
                vec![account(Some("anna"), true, Credential::Locked)],
                Shape::Other,
            ),
            (
                vec![account(Some("anna"), false, Credential::Locked)],
                Shape::Other,
            ),
            (
                vec![account(Some("anna"), false, Credential::Missing)],
                Shape::Other,
            ),
            (vec![account(None, true, Credential::Locked)], Shape::Other),
            (vec![account(None, true, Credential::Missing)], Shape::Other),
            (vec![made.clone(), made.clone()], Shape::Other),
            (
                vec![made, account(Some("anna"), true, Credential::Locked)],
                Shape::Other,
            ),
        ];
        for (accounts, expected) in cases {
            assert_eq!(shape(&accounts, &ada()), expected, "{accounts:?}");
        }
    }

    fn args_of(call: &Call) -> Vec<&str> {
        call.args().iter().map(String::as_str).collect()
    }

    #[test]
    fn the_account_is_made_with_a_home_a_group_of_its_own_wheel_and_a_shell() {
        let call = useradd_call(&ada(), &ada_admin(), BASH_SHELL, "/home/ada");
        assert_eq!(call.program(), Program::Useradd);
        assert_eq!(
            args_of(&call),
            [
                "--create-home",
                "--user-group",
                "--groups",
                "wheel",
                "--shell",
                "/bin/bash",
                "--home-dir",
                "/home/ada",
                "--comment",
                "Ada Admin",
                "ada"
            ]
        );
        assert_eq!(call.time_limit(), Duration::from_secs(30));
    }

    #[test]
    fn an_empty_full_name_leaves_the_comment_out() {
        let call = useradd_call(
            &ada(),
            &FullName::parse("").unwrap(),
            FISH_SHELL,
            "/home/ada",
        );
        assert_eq!(
            args_of(&call),
            [
                "--create-home",
                "--user-group",
                "--groups",
                "wheel",
                "--shell",
                "/usr/bin/fish",
                "--home-dir",
                "/home/ada",
                "ada"
            ]
        );
    }

    #[test]
    fn a_full_name_with_blanks_and_accents_is_one_argument() {
        let call = useradd_call(
            &ada(),
            &FullName::parse("Adèle van Ada").unwrap(),
            BASH_SHELL,
            "/home/ada",
        );
        let args = args_of(&call);
        assert_eq!(args[8], "--comment");
        assert_eq!(args[9], "Adèle van Ada");
        assert_eq!(args.len(), 11);
    }

    // The fixtures: a tree, a system that answers, a PAM, and what they saw.

    /// How a program of the fake system ends.
    #[derive(Debug, Clone, Copy)]
    enum Ending {
        /// It exits with this code and prints [`LEAK`].
        Code(i32),
        /// It runs past its time limit.
        TimedOut,
    }

    impl Ending {
        fn reply(self, program: Program) -> Result<Output, ProcessError> {
            match self {
                Ending::Code(code) => exit(code, LEAK),
                Ending::TimedOut => Err(ProcessError::TimedOut { program }),
            }
        }
    }

    /// What a fake system holds and how the programs that change it end.
    struct System {
        /// The accounts the listings show.
        machine: Machine,
        /// Whether `getent passwd ada` finds the name.
        name_in_passwd: bool,
        /// Whether `getent group ada` finds the name.
        name_in_group: bool,
        /// How `useradd` ends.
        useradd: Ending,
        /// How `userdel` ends.
        userdel: Ending,
    }

    impl System {
        /// A system that shows `machine` and whose programs all succeed.
        fn of(machine: Machine) -> System {
            System {
                machine,
                name_in_passwd: false,
                name_in_group: false,
                useradd: Ending::Code(0),
                userdel: Ending::Code(0),
            }
        }

        fn with_name_in_passwd(mut self) -> System {
            self.name_in_passwd = true;
            self
        }

        fn with_name_in_group(mut self) -> System {
            self.name_in_group = true;
            self
        }

        fn with_useradd(mut self, ending: Ending) -> System {
            self.useradd = ending;
            self
        }

        fn with_userdel(mut self, ending: Ending) -> System {
            self.userdel = ending;
            self
        }

        /// What the programs answer to `call`. A call the engine is not meant
        /// to make fails the test.
        fn answer(&self, call: &Call) -> Result<Output, ProcessError> {
            let args: Vec<&str> = call.args().iter().map(String::as_str).collect();
            match (call.program(), args.as_slice()) {
                (Program::Getent, ["passwd", "ada"]) => lookup(self.name_in_passwd),
                (Program::Getent, ["group", "ada"]) => lookup(self.name_in_group),
                (Program::Useradd, _) => self.useradd.reply(Program::Useradd),
                (Program::Userdel, ["--remove", "ada"]) => self.userdel.reply(Program::Userdel),
                (Program::Faillock, ["--user", "ada", "--reset"]) => exit(0, LEAK),
                _ => self.machine.answer(call),
            }
        }

        fn runner(self) -> FakeRunner {
            FakeRunner::new(move |call| self.answer(call))
        }
    }

    /// The answer of `getent` to a name that is in the database or is not.
    fn lookup(found: bool) -> Result<Output, ProcessError> {
        if found {
            exit(0, LEAK)
        } else {
            exit(2, "")
        }
    }

    /// The listings of a machine whose only person is the account `ada` as
    /// `useradd` leaves it.
    fn whole() -> Machine {
        Machine::empty()
            .with_user("ada", 1000, 1000)
            .with_wheel(998, &["ada"])
            .with_hash("ada", "!")
    }

    fn store_state(tree: &Tree, state: &State) {
        let store = tree.open_store();
        let lock = store.lock().unwrap();
        store.write(&lock, state).unwrap();
    }

    fn stored(tree: &Tree) -> Option<State> {
        tree.open_store().read().unwrap()
    }

    /// A fresh state in which a step is already recorded, so that "unchanged"
    /// says something.
    fn seeded() -> State {
        State::fresh().apply_step(Step::Passphrase).unwrap()
    }

    /// The state once the account's creation is recorded.
    fn pending() -> State {
        seeded().begin_account(ada()).unwrap()
    }

    /// The state of a machine in `phase`, built only by its transitions.
    fn state_in(phase: Phase) -> State {
        match phase {
            Phase::Fresh => seeded(),
            Phase::PendingPassword => pending(),
            Phase::AccountReady => pending().password_set().unwrap(),
            Phase::Done => pending().password_set().unwrap().finish().unwrap(),
        }
    }

    /// A tree whose state says the account's creation is recorded.
    fn pending_tree() -> Tree {
        let tree = Tree::new();
        store_state(&tree, &pending());
        tree
    }

    /// The command lines the runner received, in order.
    fn asked(runner: &FakeRunner) -> Vec<String> {
        runner.calls().iter().map(command_line).collect()
    }

    /// Whether the runner received a call of `program`.
    fn ran(runner: &FakeRunner, program: Program) -> bool {
        runner.calls().iter().any(|call| call.program() == program)
    }

    /// The arguments of the `useradd` call the runner received.
    fn useradd_args(runner: &FakeRunner) -> Vec<String> {
        let calls = runner.calls();
        let call = calls
            .iter()
            .find(|call| call.program() == Program::Useradd)
            .unwrap();
        call.args().to_vec()
    }

    /// The error's texts, which hold no name, no password and no output of a
    /// program.
    fn assert_clean(error: &AccountError) {
        for text in [error.to_string(), format!("{error:?}")] {
            for secret in [PASSWORD, LEAK, "ada", "Ada Admin"] {
                assert!(!text.contains(secret), "{text}");
            }
        }
    }

    fn create(tree: &Tree, runner: &FakeRunner) -> Result<(), AccountError> {
        create_account(&tree.env(runner), &tree.open_store(), &ada(), &ada_admin())
    }

    fn run_set(tree: &Tree, runner: &FakeRunner, pam: &FakePam) -> Result<(), AccountError> {
        set_password(&tree.env_with(runner, pam), &tree.open_store(), &password())
    }

    fn pam_call(kind: PamStep) -> PamCall {
        PamCall {
            kind,
            user: "ada".to_owned(),
            password: PASSWORD.as_bytes().to_vec(),
        }
    }

    /// A PAM that accepts everything.
    fn accepting() -> FakePam {
        FakePam::new(Ok(()), Ok(()))
    }

    // create_account.

    /// The command line of the `useradd` call of an account named `ada` with
    /// the full name `Ada Admin`, the shell bash and the home directory `home`.
    fn useradd_command(home: &Path) -> String {
        format!(
            "useradd --create-home --user-group --groups wheel --shell /bin/bash --home-dir {} --comment Ada Admin ada",
            home.display()
        )
    }

    #[test]
    fn an_account_is_made_on_a_machine_with_no_person_and_a_free_name() {
        let tree = Tree::new();
        store_state(&tree, &seeded());
        let home = tree.paths.homes.join("ada");
        let runner = System::of(Machine::empty()).runner();
        create(&tree, &runner).unwrap();
        assert_eq!(
            asked(&runner),
            [
                PASSWD_CALL,
                USERDB_CALL,
                WHEEL_CALL,
                PASSWD_NAME_CALL,
                GROUP_NAME_CALL,
                useradd_command(&home).as_str()
            ]
        );
        assert_eq!(
            useradd_args(&runner),
            [
                "--create-home",
                "--user-group",
                "--groups",
                "wheel",
                "--shell",
                "/bin/bash",
                "--home-dir",
                home.to_str().unwrap(),
                "--comment",
                "Ada Admin",
                "ada"
            ]
        );
        assert_eq!(stored(&tree), Some(pending()));
    }

    /// The states the probe of a runner found in the store.
    type Seen = Rc<RefCell<Vec<Option<State>>>>;

    #[test]
    fn the_intent_is_recorded_before_useradd_runs() {
        let tree = Tree::new();
        store_state(&tree, &seeded());
        let seen: Seen = Rc::new(RefCell::new(Vec::new()));
        let probe = Rc::clone(&seen);
        let state_dir = tree.paths.state_dir.clone();
        let system = System::of(Machine::empty());
        let runner = FakeRunner::new(move |call| {
            if call.program() == Program::Useradd {
                let store = Store::open(&state_dir, euid()).unwrap();
                probe.borrow_mut().push(store.read().unwrap());
            }
            system.answer(call)
        });
        create(&tree, &runner).unwrap();
        assert_eq!(*seen.borrow(), [Some(pending())]);
    }

    /// What stands at the path of the fish shell.
    #[derive(Debug, Clone, Copy)]
    enum Fish {
        Missing,
        File,
        Link,
        Directory,
    }

    fn install_fish(tree: &Tree, fish: Fish) {
        let path = &tree.paths.fish;
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        match fish {
            Fish::Missing => {}
            Fish::File => tree.write_file(path, "", 0o755),
            Fish::Link => symlink("/nowhere", path).unwrap(),
            Fish::Directory => fs::create_dir(path).unwrap(),
        }
    }

    #[test]
    fn the_login_shell_is_fish_only_when_it_is_there_and_the_system_lists_it() {
        let listed = "/bin/bash\n/usr/bin/fish\n";
        let cases: [(Fish, Option<&str>, &str); 9] = [
            (Fish::File, Some(listed), FISH_SHELL),
            (
                Fish::File,
                Some("# the shells\n \t/usr/bin/fish  \n"),
                FISH_SHELL,
            ),
            (Fish::Missing, Some(listed), BASH_SHELL),
            (Fish::File, None, BASH_SHELL),
            (Fish::File, Some("/bin/bash\n#/usr/bin/fish\n"), BASH_SHELL),
            (
                Fish::File,
                Some("/bin/bash\n/usr/bin/fish2\n/usr/bin/fish/x\n"),
                BASH_SHELL,
            ),
            (Fish::File, Some(""), BASH_SHELL),
            (Fish::Link, Some(listed), BASH_SHELL),
            (Fish::Directory, Some(listed), BASH_SHELL),
        ];
        for (fish, shells, expected) in cases {
            let tree = Tree::new();
            install_fish(&tree, fish);
            if let Some(text) = shells {
                tree.write_file(&tree.paths.shells, text, 0o644);
            }
            let runner = System::of(Machine::empty()).runner();
            create(&tree, &runner).unwrap();
            let args = useradd_args(&runner);
            assert_eq!(args[4], "--shell");
            assert_eq!(args[5], expected, "{fish:?} {shells:?}");
        }
    }

    #[test]
    fn a_list_of_shells_that_cannot_be_trusted_stops_before_anything_is_recorded() {
        let tree = Tree::new();
        install_fish(&tree, Fish::File);
        tree.write_file(&tree.paths.shells, "/usr/bin/fish\n", 0o666);
        store_state(&tree, &seeded());
        let runner = System::of(Machine::empty()).runner();
        let error = create(&tree, &runner).unwrap_err();
        assert!(matches!(error, AccountError::File(_)), "{error:?}");
        assert!(!ran(&runner, Program::Useradd));
        assert_eq!(stored(&tree), Some(seeded()));
    }

    #[test]
    fn a_person_already_on_the_machine_stops_everything_before_any_change() {
        let cases = [
            (
                Machine::empty().with_user("anna", 1000, 1000),
                vec![PASSWD_CALL, USERDB_CALL, WHEEL_CALL, "getent shadow anna"],
            ),
            (
                Machine::empty().with_userdb_user("anna", 60100),
                vec![PASSWD_CALL, USERDB_CALL, WHEEL_CALL],
            ),
        ];
        for (machine, expected) in cases {
            let tree = Tree::new();
            store_state(&tree, &seeded());
            let runner = System::of(machine).runner();
            let error = create(&tree, &runner).unwrap_err();
            assert!(matches!(error, AccountError::AccountsExist), "{error:?}");
            assert_clean(&error);
            assert_eq!(asked(&runner), expected);
            assert_eq!(stored(&tree), Some(seeded()));
        }
    }

    #[test]
    fn a_name_an_account_or_a_group_already_has_is_refused_before_any_change() {
        let cases = [
            (
                System::of(Machine::empty()).with_name_in_passwd(),
                PASSWD_NAME_CALL,
            ),
            (
                System::of(Machine::empty()).with_name_in_group(),
                GROUP_NAME_CALL,
            ),
        ];
        for (system, last_lookup) in cases {
            let tree = Tree::new();
            store_state(&tree, &seeded());
            let runner = system.runner();
            let error = create(&tree, &runner).unwrap_err();
            assert!(matches!(error, AccountError::NameTaken), "{error:?}");
            assert_clean(&error);
            assert_eq!(asked(&runner).last().map(String::as_str), Some(last_lookup));
            assert!(!ran(&runner, Program::Useradd));
            assert_eq!(stored(&tree), Some(seeded()));
        }
    }

    /// What stands at the home directory or the mailbox of a name.
    #[derive(Debug, Clone, Copy)]
    enum Standing {
        Directory,
        File,
        Link,
        BrokenLink,
    }

    /// The two places that `userdel --remove` empties, for the name `ada`.
    fn removable_places(tree: &Tree) -> [PathBuf; 2] {
        [
            tree.paths.homes.join("ada"),
            tree.paths.mail_spool.join("ada"),
        ]
    }

    fn put_standing(path: &Path, standing: Standing) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        match standing {
            Standing::Directory => fs::create_dir(path).unwrap(),
            Standing::File => fs::write(path, "kept").unwrap(),
            Standing::Link => symlink(path.parent().unwrap(), path).unwrap(),
            Standing::BrokenLink => symlink("/nowhere", path).unwrap(),
        }
    }

    #[test]
    fn a_name_whose_home_directory_or_mailbox_exists_is_refused_before_any_change() {
        let standings = [
            Standing::Directory,
            Standing::File,
            Standing::Link,
            Standing::BrokenLink,
        ];
        for standing in standings {
            for place in 0..2 {
                let tree = Tree::new();
                store_state(&tree, &seeded());
                let path = removable_places(&tree)[place].clone();
                put_standing(&path, standing);
                let runner = System::of(Machine::empty()).runner();
                let error = create(&tree, &runner).unwrap_err();
                let what = format!("{standing:?} at place {place}");
                assert!(
                    matches!(error, AccountError::NameTaken),
                    "{what}: {error:?}"
                );
                assert_clean(&error);
                assert!(!ran(&runner, Program::Useradd), "{what}");
                assert!(!ran(&runner, Program::Userdel), "{what}");
                assert_eq!(stored(&tree), Some(seeded()), "{what}");
                assert!(fs::symlink_metadata(&path).is_ok(), "{what}");
            }
        }
    }

    #[test]
    fn a_home_directory_or_a_mailbox_that_cannot_be_looked_at_refuses_the_name() {
        // A file where the directory should be: looking below it fails with
        // something other than "no such entry".
        for place in 0..2 {
            let tree = Tree::new();
            store_state(&tree, &seeded());
            let [home, mailbox] = removable_places(&tree);
            let directory = [home, mailbox][place].parent().unwrap().to_owned();
            fs::create_dir_all(directory.parent().unwrap()).unwrap();
            tree.write_file(&directory, "not a directory", 0o644);
            let runner = System::of(Machine::empty()).runner();
            let error = create(&tree, &runner).unwrap_err();
            assert!(
                matches!(error, AccountError::File(FileError::Io { .. })),
                "place {place}: {error:?}"
            );
            assert_clean(&error);
            assert!(!ran(&runner, Program::Useradd), "place {place}");
            assert_eq!(stored(&tree), Some(seeded()), "place {place}");
        }
    }

    #[test]
    fn the_mailbox_is_looked_for_in_the_mail_dir_of_login_defs() {
        let tree = Tree::new();
        store_state(&tree, &seeded());
        tree.write_file(&tree.paths.login_defs, "MAIL_DIR \"/var/mail\"\n", 0o644);
        let mailbox = tree.root().join("var/mail/ada");
        put_standing(&mailbox, Standing::File);
        let runner = System::of(Machine::empty()).runner();
        let error = create(&tree, &runner).unwrap_err();
        assert!(matches!(error, AccountError::NameTaken), "{error:?}");
        assert!(!ran(&runner, Program::Useradd));
        assert_eq!(stored(&tree), Some(seeded()));
        assert_eq!(fs::read_to_string(&mailbox).unwrap(), "kept");
    }

    #[test]
    fn a_mailbox_outside_the_mail_dir_of_login_defs_does_not_make_the_name_taken() {
        let tree = Tree::new();
        store_state(&tree, &seeded());
        tree.write_file(&tree.paths.login_defs, "MAIL_DIR /var/mail\n", 0o644);
        put_standing(&tree.paths.mail_spool.join("ada"), Standing::File);
        let runner = System::of(Machine::empty()).runner();
        create(&tree, &runner).unwrap();
        assert!(ran(&runner, Program::Useradd));
        assert_eq!(stored(&tree), Some(pending()));
    }

    #[test]
    fn a_mail_dir_that_is_refused_stops_before_any_change() {
        let tree = Tree::new();
        store_state(&tree, &seeded());
        tree.write_file(&tree.paths.login_defs, "MAIL_DIR ../mail\n", 0o644);
        let runner = System::of(Machine::empty()).runner();
        let error = create(&tree, &runner).unwrap_err();
        assert!(
            matches!(
                error,
                AccountError::Accounts(AccountsError::Parse(ParseError {
                    kind: ParseKind::BadMailDir { line: 1 },
                    ..
                }))
            ),
            "{error:?}"
        );
        assert_clean(&error);
        assert!(!ran(&runner, Program::Useradd));
        assert_eq!(stored(&tree), Some(seeded()));
    }

    #[test]
    fn a_home_directory_of_another_name_does_not_make_the_name_taken() {
        let tree = Tree::new();
        store_state(&tree, &seeded());
        for place in [&tree.paths.homes, &tree.paths.mail_spool] {
            fs::create_dir_all(place.join("adam")).unwrap();
            fs::write(place.join("ada2"), "other").unwrap();
        }
        let runner = System::of(Machine::empty()).runner();
        create(&tree, &runner).unwrap();
        assert!(ran(&runner, Program::Useradd));
        assert_eq!(stored(&tree), Some(pending()));
    }

    #[test]
    fn a_lookup_that_fails_stops_before_any_change() {
        let tree = Tree::new();
        store_state(&tree, &seeded());
        let machine = Machine::empty();
        let runner = FakeRunner::new(move |call| {
            if command_line(call) == PASSWD_NAME_CALL {
                exit(1, LEAK)
            } else {
                machine.answer(call)
            }
        });
        let error = create(&tree, &runner).unwrap_err();
        assert!(
            matches!(
                error,
                AccountError::ProgramFailed {
                    program: Program::Getent,
                    code: 1
                }
            ),
            "{error:?}"
        );
        assert_clean(&error);
        assert!(!ran(&runner, Program::Useradd));
        assert_eq!(stored(&tree), Some(seeded()));
    }

    #[test]
    fn a_phase_that_does_not_allow_the_creation_is_refused_before_any_program_runs() {
        for phase in [Phase::PendingPassword, Phase::AccountReady, Phase::Done] {
            let tree = Tree::new();
            store_state(&tree, &state_in(phase));
            let runner = System::of(Machine::empty()).runner();
            let error = create(&tree, &runner).unwrap_err();
            assert!(
                matches!(
                    error,
                    AccountError::Transition(TransitionError::WrongPhase {
                        op: Op::CreateAccount,
                        phase: found
                    }) if found == phase
                ),
                "{phase:?}: {error:?}"
            );
            assert_clean(&error);
            assert!(runner.calls().is_empty(), "{phase:?}");
            assert_eq!(stored(&tree), Some(state_in(phase)));
        }
    }

    #[test]
    fn a_name_already_in_use_when_useradd_runs_is_not_ours_and_nothing_is_removed() {
        let tree = Tree::new();
        store_state(&tree, &seeded());
        let system = System::of(Machine::empty()).with_useradd(Ending::Code(9));
        let runner = system.runner();
        let error = create(&tree, &runner).unwrap_err();
        assert!(matches!(error, AccountError::NameTaken), "{error:?}");
        assert_clean(&error);
        assert!(!ran(&runner, Program::Userdel));
        assert_eq!(stored(&tree), Some(seeded()));
    }

    #[test]
    fn a_failed_useradd_removes_what_it_may_have_made_and_the_state_goes_back_to_fresh() {
        for ending in [Ending::Code(1), Ending::TimedOut] {
            let tree = Tree::new();
            store_state(&tree, &seeded());
            let runner = System::of(Machine::empty()).with_useradd(ending).runner();
            let error = create(&tree, &runner).unwrap_err();
            let as_expected = match ending {
                Ending::Code(code) => matches!(
                    &error,
                    AccountError::ProgramFailed { program: Program::Useradd, code: found }
                        if *found == code
                ),
                Ending::TimedOut => matches!(
                    &error,
                    AccountError::Process(ProcessError::TimedOut {
                        program: Program::Useradd
                    })
                ),
            };
            assert!(as_expected, "{ending:?}: {error:?}");
            assert_clean(&error);
            assert_eq!(
                asked(&runner).last().map(String::as_str),
                Some(USERDEL_CALL)
            );
            assert_eq!(stored(&tree), Some(seeded()), "{ending:?}");
        }
    }

    #[test]
    fn a_clean_up_that_finds_no_such_user_goes_back_to_fresh_too() {
        let tree = Tree::new();
        store_state(&tree, &seeded());
        let system = System::of(Machine::empty())
            .with_useradd(Ending::Code(1))
            .with_userdel(Ending::Code(6));
        let runner = system.runner();
        let error = create(&tree, &runner).unwrap_err();
        assert!(
            matches!(
                error,
                AccountError::ProgramFailed {
                    program: Program::Useradd,
                    code: 1
                }
            ),
            "{error:?}"
        );
        assert_eq!(stored(&tree), Some(seeded()));
    }

    #[test]
    fn a_clean_up_that_fails_leaves_the_intent_and_the_failure_of_useradd_is_returned() {
        for cleanup in [Ending::Code(8), Ending::TimedOut] {
            let tree = Tree::new();
            store_state(&tree, &seeded());
            let system = System::of(Machine::empty())
                .with_useradd(Ending::Code(1))
                .with_userdel(cleanup);
            let runner = system.runner();
            let error = create(&tree, &runner).unwrap_err();
            assert!(
                matches!(
                    error,
                    AccountError::ProgramFailed {
                        program: Program::Useradd,
                        code: 1
                    }
                ),
                "{cleanup:?}: {error:?}"
            );
            assert_clean(&error);
            assert_eq!(
                asked(&runner).last().map(String::as_str),
                Some(USERDEL_CALL)
            );
            assert_eq!(stored(&tree), Some(pending()), "{cleanup:?}");
        }
    }

    #[test]
    fn a_state_lock_held_elsewhere_refuses_the_creation_before_any_program_runs() {
        let tree = Tree::new();
        let holder = tree.open_store();
        let held = holder.lock().unwrap();
        let runner = System::of(Machine::empty()).runner();
        let error = create(&tree, &runner).unwrap_err();
        assert!(
            matches!(error, AccountError::Store(StoreError::Busy)),
            "{error:?}"
        );
        assert_clean(&error);
        assert!(runner.calls().is_empty());
        assert_eq!(stored(&tree), None);

        drop(held);
        create(&tree, &runner).unwrap();
        assert_eq!(
            stored(&tree),
            Some(State::fresh().begin_account(ada()).unwrap())
        );
    }

    #[test]
    fn creating_an_account_never_takes_longer_than_the_time_limit_the_protocol_documents() {
        let tree = Tree::new();
        // A failing `useradd` is the longest run: the clean-up comes after it.
        let runner = System::of(Machine::empty())
            .with_useradd(Ending::Code(1))
            .runner();
        let error = create(&tree, &runner).unwrap_err();
        assert!(
            matches!(error, AccountError::ProgramFailed { .. }),
            "{error:?}"
        );
        assert!(ran(&runner, Program::Userdel));
        let limits: Duration = runner.calls().iter().map(Call::time_limit).sum();
        assert!(
            limits + crate::protocol_doc::MARGIN
                <= Duration::from_secs(crate::protocol_doc::seconds("`create_account`")),
            "the programs may take {limits:?}"
        );
    }

    // set_password.

    #[test]
    fn a_whole_account_gets_its_password_set_and_checked_and_the_state_moves_on() {
        let tree = pending_tree();
        let runner = System::of(whole()).runner();
        let pam = accepting();
        run_set(&tree, &runner, &pam).unwrap();
        assert_eq!(
            pam.calls(),
            [pam_call(PamStep::Change), pam_call(PamStep::Verify)]
        );
        assert_eq!(
            asked(&runner),
            [PASSWD_CALL, USERDB_CALL, WHEEL_CALL, SHADOW_CALL]
        );
        assert_eq!(stored(&tree), Some(state_in(Phase::AccountReady)));
    }

    #[test]
    fn the_state_does_not_move_on_when_the_account_databases_cannot_be_flushed() {
        let tree = pending_tree();
        let runner = System::of(whole()).runner();
        let pam = accepting();
        let mut env = tree.env_with(&runner, &pam);
        env.paths.etc = tree.root().join("nowhere");
        let error = set_password(&env, &tree.open_store(), &password()).unwrap_err();
        assert!(matches!(error, AccountError::File(_)), "{error:?}");
        for text in [error.to_string(), format!("{error:?}")] {
            assert!(!text.contains(PASSWORD) && !text.contains(LEAK), "{text}");
        }
        // The password was set and checked; it is the state that stayed behind.
        assert_eq!(pam.calls().len(), 2);
        assert_eq!(stored(&tree), Some(pending()));
    }

    #[test]
    fn an_account_that_is_not_there_puts_the_state_back_to_fresh() {
        let tree = pending_tree();
        let runner = System::of(Machine::empty()).runner();
        let pam = accepting();
        let error = run_set(&tree, &runner, &pam).unwrap_err();
        assert!(matches!(error, AccountError::Reset), "{error:?}");
        assert_clean(&error);
        assert!(pam.calls().is_empty());
        assert!(!ran(&runner, Program::Userdel));
        assert_eq!(stored(&tree), Some(seeded()));
    }

    /// An account `useradd` was cut after: locked, in no group of `wheel`.
    fn partial() -> Machine {
        Machine::empty()
            .with_user("ada", 1000, 1000)
            .with_wheel(998, &[])
            .with_hash("ada", "!")
    }

    #[test]
    fn an_account_cut_before_wheel_is_removed_and_the_state_goes_back_to_fresh() {
        let tree = pending_tree();
        let runner = System::of(partial()).runner();
        let pam = accepting();
        let error = run_set(&tree, &runner, &pam).unwrap_err();
        assert!(matches!(error, AccountError::Reset), "{error:?}");
        assert_clean(&error);
        assert_eq!(
            asked(&runner).last().map(String::as_str),
            Some(USERDEL_CALL)
        );
        assert!(pam.calls().is_empty());
        assert_eq!(stored(&tree), Some(seeded()));
    }

    #[test]
    fn an_account_cut_before_wheel_that_cannot_be_removed_changes_nothing() {
        for ending in [Ending::Code(8), Ending::TimedOut] {
            let tree = pending_tree();
            let system = System::of(partial()).with_userdel(ending);
            let runner = system.runner();
            let pam = accepting();
            let error = run_set(&tree, &runner, &pam).unwrap_err();
            match ending {
                Ending::Code(_) => assert!(
                    matches!(error, AccountError::UnexpectedShape),
                    "{ending:?}: {error:?}"
                ),
                Ending::TimedOut => assert!(
                    matches!(
                        error,
                        AccountError::Process(ProcessError::TimedOut {
                            program: Program::Userdel
                        })
                    ),
                    "{ending:?}: {error:?}"
                ),
            }
            assert_clean(&error);
            assert!(pam.calls().is_empty());
            assert_eq!(stored(&tree), Some(pending()), "{ending:?}");
        }
    }

    /// An account `useradd` was cut after `passwd` and before `shadow`: no
    /// shadow entry, so nobody can log in to it.
    fn without_shadow(in_wheel: bool) -> Machine {
        let members: &[&str] = if in_wheel { &["ada"] } else { &[] };
        Machine::empty()
            .with_user("ada", 1000, 1000)
            .with_wheel(998, members)
    }

    #[test]
    fn an_account_cut_before_its_shadow_entry_is_removed_and_never_given_the_password() {
        for in_wheel in [true, false] {
            let tree = pending_tree();
            let runner = System::of(without_shadow(in_wheel)).runner();
            let pam = accepting();
            let error = run_set(&tree, &runner, &pam).unwrap_err();
            assert!(matches!(error, AccountError::Reset), "{error:?}");
            assert_clean(&error);
            assert_eq!(
                asked(&runner).last().map(String::as_str),
                Some(USERDEL_CALL),
                "in_wheel {in_wheel}"
            );
            // The password goes nowhere: PAM is not called at all.
            assert!(pam.calls().is_empty(), "in_wheel {in_wheel}");
            assert_eq!(stored(&tree), Some(seeded()), "in_wheel {in_wheel}");
        }
    }

    #[test]
    fn an_account_cut_before_its_shadow_entry_that_cannot_be_removed_changes_nothing() {
        let tree = pending_tree();
        let system = System::of(without_shadow(false)).with_userdel(Ending::Code(8));
        let runner = system.runner();
        let pam = accepting();
        let error = run_set(&tree, &runner, &pam).unwrap_err();
        assert!(matches!(error, AccountError::UnexpectedShape), "{error:?}");
        assert!(pam.calls().is_empty());
        assert_eq!(stored(&tree), Some(pending()));
    }

    /// Machines whose accounts are not the one whole account the state names,
    /// each with what is wrong.
    fn not_whole() -> Vec<(&'static str, Machine)> {
        vec![
            (
                "the password is not locked",
                whole().with_hash("ada", "$6$salt$digest"),
            ),
            (
                "the account has another name",
                Machine::empty()
                    .with_user("anna", 1000, 1000)
                    .with_wheel(998, &["anna"])
                    .with_hash("anna", "!"),
            ),
            (
                "there are two accounts",
                whole().with_user("anna", 1001, 1001).with_hash("anna", "!"),
            ),
            (
                "the name is not one the wizard makes",
                Machine::empty()
                    .with_user("Ada", 1000, 998)
                    .with_wheel(998, &[])
                    .with_hash("Ada", "!"),
            ),
        ]
    }

    #[test]
    fn any_other_shape_of_the_accounts_is_refused_and_nothing_is_touched() {
        for (why, machine) in not_whole() {
            let tree = pending_tree();
            let runner = System::of(machine).runner();
            let pam = accepting();
            let error = run_set(&tree, &runner, &pam).unwrap_err();
            assert!(
                matches!(error, AccountError::UnexpectedShape),
                "{why}: {error:?}"
            );
            assert_clean(&error);
            assert!(!ran(&runner, Program::Userdel), "{why}");
            assert!(!ran(&runner, Program::Faillock), "{why}");
            assert!(pam.calls().is_empty(), "{why}");
            assert_eq!(stored(&tree), Some(pending()), "{why}");
        }
    }

    #[test]
    fn a_password_the_quality_check_refuses_keeps_the_phase_and_is_not_verified() {
        let tree = pending_tree();
        let runner = System::of(whole()).runner();
        let pam = FakePam::new(Err(PamError::Rejected), Ok(()));
        let error = run_set(&tree, &runner, &pam).unwrap_err();
        assert!(matches!(error, AccountError::PasswordRejected), "{error:?}");
        assert_clean(&error);
        assert_eq!(pam.calls(), [pam_call(PamStep::Change)]);
        assert!(!ran(&runner, Program::Userdel));
        assert!(!ran(&runner, Program::Faillock));
        assert_eq!(stored(&tree), Some(pending()));
    }

    #[test]
    fn a_password_that_pam_cannot_set_is_an_error_and_touches_nothing() {
        for failure in [PamError::Failed, PamError::TimedOut, PamError::Unavailable] {
            let tree = pending_tree();
            let runner = System::of(whole()).runner();
            let pam = FakePam::new(Err(failure), Ok(()));
            let error = run_set(&tree, &runner, &pam).unwrap_err();
            assert!(
                matches!(&error, AccountError::Pam(found) if *found == failure),
                "{failure:?}: {error:?}"
            );
            assert_clean(&error);
            assert_eq!(pam.calls(), [pam_call(PamStep::Change)]);
            assert!(!ran(&runner, Program::Userdel));
            assert!(!ran(&runner, Program::Faillock));
            assert_eq!(stored(&tree), Some(pending()), "{failure:?}");
        }
    }

    #[test]
    fn a_build_without_pam_refuses_the_password_and_touches_nothing() {
        let tree = pending_tree();
        let runner = System::of(whole()).runner();
        let error = set_password(&tree.env(&runner), &tree.open_store(), &password()).unwrap_err();
        assert!(
            matches!(error, AccountError::Pam(PamError::Unavailable)),
            "{error:?}"
        );
        assert!(!ran(&runner, Program::Userdel));
        assert_eq!(stored(&tree), Some(pending()));
    }

    #[test]
    fn a_login_that_refuses_the_password_removes_the_account_and_the_state_goes_back_to_fresh() {
        for verify in [PamError::Failed, PamError::Unavailable] {
            let tree = pending_tree();
            let runner = System::of(whole()).runner();
            let pam = FakePam::new(Ok(()), Err(verify));
            let error = run_set(&tree, &runner, &pam).unwrap_err();
            assert!(matches!(error, AccountError::LoginRefused), "{error:?}");
            assert_clean(&error);
            assert_eq!(
                asked(&runner),
                [
                    PASSWD_CALL,
                    USERDB_CALL,
                    WHEEL_CALL,
                    SHADOW_CALL,
                    FAILLOCK_CALL,
                    USERDEL_CALL
                ]
            );
            assert_eq!(stored(&tree), Some(seeded()), "{verify:?}");
        }
    }

    #[test]
    fn a_refused_login_resets_the_tally_first_and_keeps_the_phase_when_the_account_cannot_be_removed(
    ) {
        for cleanup in [Ending::Code(8), Ending::TimedOut] {
            let tree = pending_tree();
            let system = System::of(whole()).with_userdel(cleanup);
            let runner = system.runner();
            let pam = FakePam::new(Ok(()), Err(PamError::Failed));
            let error = run_set(&tree, &runner, &pam).unwrap_err();
            assert!(
                matches!(error, AccountError::LoginRefused),
                "{cleanup:?}: {error:?}"
            );
            assert_clean(&error);
            let calls = asked(&runner);
            assert_eq!(calls[calls.len() - 2], FAILLOCK_CALL);
            assert_eq!(calls[calls.len() - 1], USERDEL_CALL);
            assert_eq!(stored(&tree), Some(pending()), "{cleanup:?}");
        }
    }

    #[test]
    fn a_verification_that_runs_out_of_time_touches_nothing() {
        let tree = pending_tree();
        let runner = System::of(whole()).runner();
        let pam = FakePam::new(Ok(()), Err(PamError::TimedOut));
        let error = run_set(&tree, &runner, &pam).unwrap_err();
        assert!(
            matches!(error, AccountError::Pam(PamError::TimedOut)),
            "{error:?}"
        );
        assert_clean(&error);
        assert!(!ran(&runner, Program::Userdel));
        assert!(!ran(&runner, Program::Faillock));
        assert_eq!(stored(&tree), Some(pending()));
    }

    #[test]
    fn the_login_is_verified_once_whatever_the_answer() {
        let answers = [
            Ok(()),
            Err(PamError::Failed),
            Err(PamError::TimedOut),
            Err(PamError::Unavailable),
        ];
        for verify in answers {
            let tree = pending_tree();
            let runner = System::of(whole()).runner();
            let pam = FakePam::new(Ok(()), verify);
            // Only the PAM calls matter here, not how the operation ended.
            let _outcome = run_set(&tree, &runner, &pam);
            let verifications = pam
                .calls()
                .iter()
                .filter(|call| call.kind == PamStep::Verify)
                .count();
            assert_eq!(verifications, 1, "{verify:?}");
        }
    }

    #[test]
    fn a_phase_that_does_not_allow_the_password_is_refused_before_anything_runs() {
        for phase in [Phase::Fresh, Phase::AccountReady, Phase::Done] {
            let tree = Tree::new();
            store_state(&tree, &state_in(phase));
            let runner = System::of(whole()).runner();
            let pam = accepting();
            let error = run_set(&tree, &runner, &pam).unwrap_err();
            assert!(
                matches!(
                    error,
                    AccountError::Transition(TransitionError::WrongPhase {
                        op: Op::SetPassword,
                        phase: found
                    }) if found == phase
                ),
                "{phase:?}: {error:?}"
            );
            assert_clean(&error);
            assert!(runner.calls().is_empty(), "{phase:?}");
            assert!(pam.calls().is_empty(), "{phase:?}");
            assert_eq!(stored(&tree), Some(state_in(phase)));
        }
    }

    #[test]
    fn a_machine_with_no_state_is_fresh_and_does_not_allow_the_password() {
        let tree = Tree::new();
        let runner = System::of(whole()).runner();
        let pam = accepting();
        let error = run_set(&tree, &runner, &pam).unwrap_err();
        assert!(
            matches!(
                error,
                AccountError::Transition(TransitionError::WrongPhase {
                    op: Op::SetPassword,
                    phase: Phase::Fresh
                })
            ),
            "{error:?}"
        );
        assert!(runner.calls().is_empty());
        assert!(pam.calls().is_empty());
        assert_eq!(stored(&tree), None);
    }

    #[test]
    fn a_state_lock_held_elsewhere_refuses_the_password_before_anything_runs() {
        let tree = pending_tree();
        let holder = tree.open_store();
        let held = holder.lock().unwrap();
        let runner = System::of(whole()).runner();
        let pam = accepting();
        let error = run_set(&tree, &runner, &pam).unwrap_err();
        assert!(
            matches!(error, AccountError::Store(StoreError::Busy)),
            "{error:?}"
        );
        assert_clean(&error);
        assert!(runner.calls().is_empty());
        assert!(pam.calls().is_empty());
        assert_eq!(stored(&tree), Some(pending()));

        drop(held);
        run_set(&tree, &runner, &pam).unwrap();
        assert_eq!(stored(&tree), Some(state_in(Phase::AccountReady)));
    }

    #[test]
    fn the_password_never_appears_in_a_program_call_or_an_error() {
        let pams = [
            FakePam::new(Err(PamError::Rejected), Ok(())),
            FakePam::new(Err(PamError::Failed), Ok(())),
            FakePam::new(Ok(()), Err(PamError::Failed)),
            FakePam::new(Ok(()), Err(PamError::TimedOut)),
            accepting(),
        ];
        for pam in pams {
            let tree = pending_tree();
            let runner = System::of(whole()).runner();
            if let Err(error) = run_set(&tree, &runner, &pam) {
                assert_clean(&error);
            }
            for call in runner.calls() {
                for arg in call.args() {
                    assert!(!arg.contains(PASSWORD), "{call:?}");
                }
            }
        }
    }

    #[test]
    fn setting_a_password_never_takes_longer_than_the_time_limit_the_protocol_documents() {
        let tree = pending_tree();
        // A login that refuses the password is the longest run: the account is
        // removed and the tally reset after both PAM calls.
        let runner = System::of(whole()).runner();
        let pam = FakePam::new(Ok(()), Err(PamError::Failed));
        let error = run_set(&tree, &runner, &pam).unwrap_err();
        assert!(matches!(error, AccountError::LoginRefused), "{error:?}");
        assert!(ran(&runner, Program::Userdel));
        assert!(ran(&runner, Program::Faillock));
        let limits: Duration = runner.calls().iter().map(Call::time_limit).sum();
        assert!(
            limits + PAM_LIMIT + crate::protocol_doc::MARGIN
                <= Duration::from_secs(crate::protocol_doc::seconds("`set_password`")),
            "the programs and PAM may take {:?}",
            limits + PAM_LIMIT
        );
    }
}

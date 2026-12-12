//! The real PAM binding against the real password and login stacks, and the
//! password database lock against a second real process (a record lock of one
//! process never stops the same process, so only another one proves it).
//!
//! These tests create accounts and set passwords on the machine they run on, so
//! they never run on a developer's machine. They are ignored by default and
//! refuse to run anywhere but in the throwaway container that
//! `tests/container/run.sh` starts: they need the token file only that script
//! writes, the same token in the environment, a container marker and root.
//! Run through the script, with one thread.

use std::cell::Cell;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use hyprnux_firstboot::accounts::collect_accounts;
use hyprnux_firstboot::collect::{ignore_note, Env, Paths};
use hyprnux_firstboot::error::{AccountsError, ProcessError};
use hyprnux_firstboot::pam::{Pam, PamError, SystemPam};
use hyprnux_firstboot::process::{Call, Output, Program, Runner, SystemRunner};
use hyprnux_firstboot::store::Store;
use hyprnux_firstboot::validate::{Secret, UserName};
use rustix::fs::{fcntl_lock, FlockOperation};
use zeroize::Zeroizing;

/// The file only the container script writes, with the token in it.
const TOKEN_FILE: &str = "/run/hyprnux-firstboot-pam-test.token";
/// The environment variable the script gives the same token in.
const TOKEN_ENV: &str = "HYPRNUX_FIRSTBOOT_PAM_TEST_TOKEN";
/// A password the quality check accepts.
const GOOD: &str = "correct horse battery";

/// Stops a test that is not in the container, before it touches anything.
fn inside_the_container() {
    let token = fs::read_to_string(TOKEN_FILE).unwrap_or_else(|_| {
        panic!("refusing to run: {TOKEN_FILE} is missing; run tests/container/run.sh")
    });
    assert_eq!(
        std::env::var(TOKEN_ENV).ok().as_deref(),
        Some(token.trim()),
        "refusing to run: the token in the environment is not the container's"
    );
    assert!(
        Path::new("/.dockerenv").exists() || Path::new("/run/.containerenv").exists(),
        "refusing to run: this is not a container"
    );
    assert!(
        rustix::process::geteuid().is_root(),
        "refusing to run: not root"
    );
}

fn user(name: &str) -> UserName {
    UserName::parse(name).unwrap()
}

fn password(text: &str) -> Secret {
    Secret::new_password(Zeroizing::new(text.as_bytes().to_vec())).unwrap()
}

/// Creates the account `name`, locked, the way the engine does.
fn add_account(name: &str) {
    let call = Call::new(Program::Useradd)
        .arg("--create-home")
        .arg("--user-group")
        .arg("--shell")
        .arg("/bin/bash")
        .arg(name);
    let output = SystemRunner.run(&call).unwrap();
    assert_eq!(output.code, 0, "useradd {name}");
}

/// The password field of `name` in the shadow file.
fn shadow_field(name: &str) -> String {
    let shadow = fs::read_to_string("/etc/shadow").unwrap();
    let line = shadow
        .lines()
        .find(|line| line.split(':').next() == Some(name))
        .unwrap_or_else(|| panic!("no shadow entry for {name}"));
    line.split(':').nth(1).unwrap().to_owned()
}

#[test]
#[ignore = "creates accounts: runs only through tests/container/run.sh"]
fn a_password_that_passes_the_quality_check_is_set_and_the_login_accepts_it() {
    inside_the_container();
    add_account("pamgood");
    assert!(shadow_field("pamgood").starts_with('!'), "locked at first");
    let pam = SystemPam::new();
    let who = user("pamgood");
    assert_eq!(pam.change_password(&who, &password(GOOD)), Ok(()));
    let field = shadow_field("pamgood");
    assert!(
        field.starts_with("$y$"),
        "not yescrypt: {:?}",
        field.get(..3)
    );
    assert_eq!(pam.verify_login(&who, &password(GOOD)), Ok(()));
}

#[test]
#[ignore = "creates accounts: runs only through tests/container/run.sh"]
fn a_password_the_quality_check_refuses_is_rejected_and_the_account_stays_locked() {
    inside_the_container();
    add_account("pamweak");
    let pam = SystemPam::new();
    let who = user("pamweak");
    // Both pass the engine's own length check and reach PAM; each holds the
    // account's name, which libpwquality refuses. (A shorter one never gets
    // here: `Secret` refuses it first.)
    for weak in ["1pamweak2xyz", "pamweak!"] {
        assert_eq!(
            pam.change_password(&who, &password(weak)),
            Err(PamError::Rejected),
            "{weak}"
        );
        assert!(shadow_field("pamweak").starts_with('!'), "{weak}");
    }
}

#[test]
#[ignore = "creates accounts: runs only through tests/container/run.sh"]
fn a_login_with_another_password_is_refused() {
    inside_the_container();
    add_account("pamwrong");
    let pam = SystemPam::new();
    let who = user("pamwrong");
    assert_eq!(pam.change_password(&who, &password(GOOD)), Ok(()));
    assert_eq!(
        pam.verify_login(&who, &password("a different horse")),
        Err(PamError::Failed)
    );
}

#[test]
#[ignore = "creates accounts: runs only through tests/container/run.sh"]
fn an_account_with_no_password_cannot_log_in() {
    inside_the_container();
    add_account("pamlocked");
    let pam = SystemPam::new();
    assert_eq!(
        pam.verify_login(&user("pamlocked"), &password(GOOD)),
        Err(PamError::Failed)
    );
}

#[test]
#[ignore = "creates accounts: runs only through tests/container/run.sh"]
fn an_account_that_does_not_exist_is_a_failure_and_not_a_rejection() {
    inside_the_container();
    let pam = SystemPam::new();
    assert_eq!(
        pam.change_password(&user("pamnobody"), &password(GOOD)),
        Err(PamError::Failed)
    );
    assert_eq!(
        pam.verify_login(&user("pamnobody"), &password(GOOD)),
        Err(PamError::Failed)
    );
}

// ── The password database lock, against a second process ──────────────────────

/// The file `lckpwdf` and the engine lock.
const LOCK_FILE: &str = "/etc/.pwd.lock";
/// Set in the environment of the helper process, so the helper "test" does
/// nothing when the whole suite runs.
const HELPER_ENV: &str = "HYPRNUX_FIRSTBOOT_LOCK_HELPER";
/// What the helper prints once it holds the lock, and when it could not take it.
const HELD: &str = "HELPER-HOLDS-THE-LOCK";
const NOT_HELD: &str = "HELPER-DID-NOT-GET-THE-LOCK";

/// The second process. It is this very test binary, started again for the one
/// "test" below, which takes the lock the way the engine does and keeps it
/// until its standard input is closed.
#[test]
#[ignore = "helper process of the lock tests: does nothing unless they start it"]
fn lock_holder_helper() {
    if std::env::var_os(HELPER_ENV).is_none() {
        return;
    }
    inside_the_container();
    let file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(LOCK_FILE)
        .unwrap();
    let taken = fcntl_lock(&file, FlockOperation::NonBlockingLockExclusive);
    println!("{}", if taken.is_ok() { HELD } else { NOT_HELD });
    std::io::stdout().flush().unwrap();
    if taken.is_ok() {
        // Held until the parent closes this end.
        std::io::stdin().read_to_end(&mut Vec::new()).unwrap();
    }
}

/// A running helper process that holds the lock. The lock goes when it ends.
struct Holder {
    child: Child,
    /// Kept open: the helper's last output must find a reader.
    _stdout: BufReader<ChildStdout>,
}

impl Holder {
    /// Starts the helper and returns once it says it holds the lock.
    #[allow(clippy::disallowed_methods)] // A second real process is the point of the test.
    fn start() -> Holder {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "lock_holder_helper", "--nocapture"])
            .env(HELPER_ENV, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let said = stdout
            .by_ref()
            .lines()
            .map_while(Result::ok)
            .find(|line| line.contains(HELD) || line.contains(NOT_HELD));
        assert!(
            said.as_deref().is_some_and(|line| line.contains(HELD)),
            "the helper process did not take the lock: {said:?}"
        );
        Holder {
            child,
            _stdout: stdout,
        }
    }

    /// Ends the helper and waits for it: the lock is free again.
    fn release(&mut self) {
        drop(self.child.stdin.take());
        self.child.wait().unwrap();
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        self.release();
    }
}

/// A runner that counts the programs it is asked to run, and runs them.
struct Counting {
    calls: Cell<u32>,
}

impl Runner for Counting {
    fn run(&self, call: &Call) -> Result<Output, ProcessError> {
        self.calls.set(self.calls.get() + 1);
        SystemRunner.run(call)
    }
}

/// Whether the passwd file has a line for `name`.
fn account_exists(name: &str) -> bool {
    let passwd = fs::read_to_string("/etc/passwd").unwrap();
    passwd
        .lines()
        .any(|line| line.split(':').next() == Some(name))
}

/// The four files of the account databases, as bytes.
fn account_files() -> Vec<Vec<u8>> {
    ["passwd", "shadow", "group", "gshadow"]
        .iter()
        .map(|name| fs::read(Path::new("/etc").join(name)).unwrap())
        .collect()
}

/// `useradd` for `name`, given `secs` seconds to finish (`timeout` ends it
/// after that, with status 124): its exit status.
#[allow(clippy::disallowed_methods)] // The real `useradd` under the real `timeout`: no runner has either.
fn useradd_within(secs: &str, name: &str) -> i32 {
    Command::new("timeout")
        .args([secs, "useradd", "--no-create-home", "--user-group"])
        .args(["--shell", "/bin/bash", name])
        .status()
        .unwrap()
        .code()
        .unwrap_or(-1)
}

#[test]
#[ignore = "creates accounts: runs only through tests/container/run.sh"]
fn a_lock_held_by_another_process_stops_the_collection_before_any_program_runs() {
    inside_the_container();
    let scratch = tempfile::tempdir().unwrap();
    fs::set_permissions(scratch.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let store = Store::open(scratch.path(), 0).unwrap();
    let state_lock = store.lock().unwrap();
    let runner = Counting {
        calls: Cell::new(0),
    };
    let pam = SystemPam::new();
    let env = Env {
        paths: Paths::system(),
        runner: &runner,
        pam: &pam,
        note: &ignore_note,
    };

    let mut holder = Holder::start();
    let started = Instant::now();
    let refused = collect_accounts(&env, 0, &state_lock);
    assert!(
        matches!(&refused, Err(AccountsError::Locked { path }) if path == Path::new(LOCK_FILE)),
        "not refused as locked: {refused:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the engine waited for the lock"
    );
    assert_eq!(runner.calls.get(), 0, "a program ran with the lock held");

    // The refusal left nothing held: once the other process lets go, the
    // collection goes on and asks its programs.
    holder.release();
    let after = collect_accounts(&env, 0, &state_lock);
    assert!(
        !matches!(after, Err(AccountsError::Locked { .. })),
        "still locked after the other process ended: {after:?}"
    );
    assert!(runner.calls.get() > 0, "the collection asked nothing");
}

#[test]
#[ignore = "creates accounts: runs only through tests/container/run.sh"]
fn the_real_useradd_makes_no_account_while_another_process_holds_the_lock() {
    inside_the_container();
    let mut holder = Holder::start();
    let before = account_files();
    // Five seconds: long enough for a tool that refuses at once, and for one
    // that waits (it is ended at five, status 124). Either way nothing may
    // change; the log says which one this version of the tool is.
    let held = useradd_within("5", "lockprobe");
    eprintln!(
        "useradd with the lock held elsewhere: {}",
        if held == 124 {
            "waited for the lock, ended at 5 s".to_string()
        } else {
            format!("refused, status {held}")
        }
    );
    assert_ne!(
        held, 0,
        "useradd finished while the lock was held elsewhere"
    );
    assert!(
        !account_exists("lockprobe"),
        "useradd made an account while the lock was held elsewhere"
    );
    assert!(
        account_files() == before,
        "an account file changed while the lock was held elsewhere"
    );

    // The same command works once the lock is free: it was the lock.
    holder.release();
    assert_eq!(
        useradd_within("20", "lockprobe"),
        0,
        "useradd after the release"
    );
    assert!(account_exists("lockprobe"));
}

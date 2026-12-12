//! The closed set of programs the engine runs, and the one place that starts
//! a process.
//!
//! A program is an enum variant that maps to an absolute path under
//! `/usr/bin`; nothing else can be run, and no shell is ever involved. A
//! program starts with an empty environment but `LC_ALL=C` and
//! `PATH=/usr/bin` (some of them start helpers by name), no standard input
//! unless the call carries a secret for it, `/` as its working directory and
//! a process group of its own, so that a program that runs past its time limit
//! is killed together with the helpers it started. Its output is read through
//! two pipes that are drained all the time, up to a limit; the answer is the
//! exit code and both outputs.
//!
//! A secret reaches a program only through a pipe that holds exactly its bytes
//! and then ends: as the standard input, or as a descriptor that an argument
//! names by its `/proc/self/fd/N` path. It is never an argument, a variable
//! of the environment or a file.
//!
//! An error names the program and never an argument, and nothing here writes
//! to a log: arguments carry names and values that have no place in one.

use std::fmt;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use rustix::io::{Errno, FdFlags};
use rustix::process::{kill_process_group, waitid, Pid, Signal, WaitId, WaitIdOptions};
use zeroize::Zeroizing;

use crate::error::ProcessError;
use crate::validate::Secret;

/// How long a program may run when the call does not say.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
/// The longest time limit a call can set; a longer one is cut to it.
const LONGEST_TIMEOUT: Duration = Duration::from_secs(3600);
/// How long to wait for a killed program to be reaped before giving up on it.
const REAP_GRACE: Duration = Duration::from_secs(5);
/// The most bytes read from the standard output of a program, and as many
/// from its standard error.
const OUTPUT_LIMIT_BYTES: usize = 1024 * 1024;
/// The value of `LC_ALL` in the environment of a program.
const LOCALE: &str = "C";
/// The value of `PATH` in the environment of a program.
const SEARCH_PATH: &str = "/usr/bin";
/// The working directory of a program.
const WORKING_DIR: &str = "/";
/// The most bytes a secret may hold to go through a pipe: the capacity every
/// pipe has, so that filling it never waits for the program to read.
const PIPE_FILL_MAX_BYTES: usize = 4096;
/// What `args()` shows in place of the descriptor path of a secret file
/// argument.
pub const SECRET_FILE_PLACEHOLDER: &str = "/proc/self/fd/<secret>";
/// The first descriptor number a secret pipe may have: the numbers below it
/// are the standard streams.
const FIRST_USABLE_DESCRIPTOR: RawFd = 3;

/// A program the engine may run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    /// `getent`: reads the account and group databases through the system's
    /// own lookup.
    Getent,
    /// `userdbctl`: lists the accounts of the user database service.
    Userdbctl,
    /// `localectl`: sets the keyboard layout.
    Localectl,
    /// `timedatectl`: sets the time zone.
    Timedatectl,
    /// `hostnamectl`: sets the computer name.
    Hostnamectl,
    /// `locale-gen`: generates a locale.
    LocaleGen,
    /// `dracut`: rebuilds the initramfs.
    Dracut,
    /// `lsinitrd`: lists and reads the files of an initramfs image.
    Lsinitrd,
    /// `cryptsetup`: changes the disk passphrase.
    Cryptsetup,
    /// `useradd`: creates the account.
    Useradd,
    /// `userdel`: removes the account the engine created.
    Userdel,
    /// `faillock`: resets the failed-login tally of one account.
    Faillock,
    /// `systemctl`: starts the login render unit.
    Systemctl,
    /// `btrfs`: reads where the hibernation file lies on the disk.
    Btrfs,
}

impl Program {
    /// Every program, in declaration order.
    pub const ALL: [Program; 14] = [
        Program::Getent,
        Program::Userdbctl,
        Program::Localectl,
        Program::Timedatectl,
        Program::Hostnamectl,
        Program::LocaleGen,
        Program::Dracut,
        Program::Lsinitrd,
        Program::Cryptsetup,
        Program::Useradd,
        Program::Userdel,
        Program::Faillock,
        Program::Systemctl,
        Program::Btrfs,
    ];

    /// The file name of the program.
    pub const fn name(self) -> &'static str {
        match self {
            Program::Getent => "getent",
            Program::Userdbctl => "userdbctl",
            Program::Localectl => "localectl",
            Program::Timedatectl => "timedatectl",
            Program::Hostnamectl => "hostnamectl",
            Program::LocaleGen => "locale-gen",
            Program::Dracut => "dracut",
            Program::Lsinitrd => "lsinitrd",
            Program::Cryptsetup => "cryptsetup",
            Program::Useradd => "useradd",
            Program::Userdel => "userdel",
            Program::Faillock => "faillock",
            Program::Systemctl => "systemctl",
            Program::Btrfs => "btrfs",
        }
    }

    /// The absolute path the program is started from.
    pub const fn path(self) -> &'static str {
        match self {
            Program::Getent => "/usr/bin/getent",
            Program::Userdbctl => "/usr/bin/userdbctl",
            Program::Localectl => "/usr/bin/localectl",
            Program::Timedatectl => "/usr/bin/timedatectl",
            Program::Hostnamectl => "/usr/bin/hostnamectl",
            Program::LocaleGen => "/usr/bin/locale-gen",
            Program::Dracut => "/usr/bin/dracut",
            Program::Lsinitrd => "/usr/bin/lsinitrd",
            Program::Cryptsetup => "/usr/bin/cryptsetup",
            Program::Useradd => "/usr/bin/useradd",
            Program::Userdel => "/usr/bin/userdel",
            Program::Faillock => "/usr/bin/faillock",
            Program::Systemctl => "/usr/bin/systemctl",
            Program::Btrfs => "/usr/bin/btrfs",
        }
    }
}

/// Bytes that reach a program through a pipe, never through an argument or the
/// environment. Wiped when the last holder drops it; its `Debug` form hides the
/// content.
#[derive(Clone)]
pub struct SecretBytes(Arc<Zeroizing<Vec<u8>>>);

impl SecretBytes {
    /// A copy of `bytes`; its length is checked when a pipe is filled, not
    /// here.
    pub fn new(bytes: &[u8]) -> SecretBytes {
        SecretBytes(Arc::new(Zeroizing::new(bytes.to_vec())))
    }

    /// The bytes, for the process module and for the tests of fakes.
    pub fn expose(&self) -> &[u8] {
        self.0.as_slice()
    }
}

impl From<&Secret> for SecretBytes {
    fn from(secret: &Secret) -> SecretBytes {
        SecretBytes::new(secret.expose())
    }
}

impl fmt::Debug for SecretBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretBytes(<redacted>)")
    }
}

// Equality by content exists so that the calls of a test can be compared. It
// is not used on a secret path, so its timing does not matter.
impl PartialEq for SecretBytes {
    fn eq(&self, other: &SecretBytes) -> bool {
        self.expose() == other.expose()
    }
}

impl Eq for SecretBytes {}

/// A secret file argument: the index of the argument, the text before the
/// descriptor path, and the secret the descriptor holds.
type SecretFile = (usize, String, SecretBytes);

/// One run of a program: which one, with which arguments, and for how long it
/// may take. A secret never goes in an argument: it goes through a pipe, as the
/// standard input or as a descriptor an argument names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    program: Program,
    args: Vec<String>,
    timeout: Duration,
    stdin: Option<SecretBytes>,
    files: Vec<SecretFile>,
}

impl Call {
    /// A call of `program` with no argument and a time limit of 30 seconds.
    pub fn new(program: Program) -> Call {
        Call {
            program,
            args: Vec::new(),
            timeout: DEFAULT_TIMEOUT,
            stdin: None,
            files: Vec::new(),
        }
    }

    /// Adds one argument. An argument holding a NUL byte makes the call
    /// fail before anything starts.
    #[must_use]
    pub fn arg(mut self, arg: impl Into<String>) -> Call {
        self.args.push(arg.into());
        self
    }

    /// Sets how long the program may run before it is killed. A limit over
    /// one hour is cut to one hour.
    #[must_use]
    pub fn timeout(mut self, timeout: Duration) -> Call {
        self.timeout = timeout.min(LONGEST_TIMEOUT);
        self
    }

    /// Standard input is a pipe that holds exactly `secret` and then ends.
    /// Replaces any earlier input.
    #[must_use]
    pub fn stdin(mut self, secret: SecretBytes) -> Call {
        self.stdin = Some(secret);
        self
    }

    /// Adds one argument that names a descriptor holding `secret`: at run time
    /// the argument is `prefix` followed by `/proc/self/fd/N`, where N is a
    /// pipe that holds exactly `secret` and then ends. `prefix` may be empty.
    /// Until then the argument reads `prefix` followed by
    /// [`SECRET_FILE_PLACEHOLDER`], which is what `args()` shows.
    #[must_use]
    pub fn arg_secret_file(mut self, prefix: &str, secret: SecretBytes) -> Call {
        self.files
            .push((self.args.len(), prefix.to_owned(), secret));
        self.args.push(format!("{prefix}{SECRET_FILE_PLACEHOLDER}"));
        self
    }

    /// The program to run.
    pub fn program(&self) -> Program {
        self.program
    }

    /// The arguments, in order.
    pub fn args(&self) -> &[String] {
        &self.args
    }

    /// How long the program may run.
    pub fn time_limit(&self) -> Duration {
        self.timeout
    }

    /// The secret on standard input, if any.
    pub fn stdin_secret(&self) -> Option<&SecretBytes> {
        self.stdin.as_ref()
    }

    /// The secrets named by descriptor arguments, in argument order.
    pub fn secret_files(&self) -> Vec<&SecretBytes> {
        self.files.iter().map(|(_, _, secret)| secret).collect()
    }

    /// The secrets the program is started with.
    fn secrets(&self) -> Secrets<'_> {
        Secrets {
            stdin: self.stdin.as_ref(),
            files: &self.files,
        }
    }
}

/// What a program that ran to its end answered. The standard output is wiped
/// when dropped: it can carry a password hash. The standard error is kept
/// for diagnosis by the caller and is never put in an error or a log line.
#[derive(Debug)]
pub struct Output {
    /// The exit code.
    pub code: i32,
    /// Everything the program wrote to its standard output.
    pub stdout: Zeroizing<Vec<u8>>,
    /// Everything the program wrote to its standard error.
    pub stderr: Vec<u8>,
}

/// Something that runs the programs of the closed set. The engine runs them
/// through [`SystemRunner`]; tests answer from canned replies.
pub trait Runner {
    /// Runs the call and waits for its end.
    fn run(&self, call: &Call) -> Result<Output, ProcessError>;
}

/// The runner that starts the real programs.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemRunner;

impl Runner for SystemRunner {
    fn run(&self, call: &Call) -> Result<Output, ProcessError> {
        execute(
            call.program,
            Path::new(call.program.path()),
            &call.args,
            call.timeout,
            Limits::SYSTEM,
            call.secrets(),
        )
    }
}

/// The secrets a call adds to the start of its program.
#[derive(Clone, Copy)]
struct Secrets<'a> {
    /// What the standard input holds, when it is not closed.
    stdin: Option<&'a SecretBytes>,
    /// The secret file arguments.
    files: &'a [SecretFile],
}

#[cfg(test)]
impl Secrets<'static> {
    /// No secret: standard input is closed and every argument is as given.
    const NONE: Secrets<'static> = Secrets {
        stdin: None,
        files: &[],
    };
}

/// How much output is read from a program before the call is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Limits {
    stdout_bytes: usize,
    stderr_bytes: usize,
}

impl Limits {
    /// The limits of every real call.
    const SYSTEM: Limits = Limits {
        stdout_bytes: OUTPUT_LIMIT_BYTES,
        stderr_bytes: OUTPUT_LIMIT_BYTES,
    };
}

/// Why reading or waiting failed.
#[derive(Debug)]
enum Failure {
    /// A pipe held more than its limit.
    TooLarge,
    /// A system call failed.
    Io(io::Error),
}

impl Failure {
    /// The error of the call `program` that this failure ended.
    fn into_error(self, program: Program) -> ProcessError {
        match self {
            Failure::TooLarge => ProcessError::OutputTooLarge { program },
            Failure::Io(source) => ProcessError::Io { program, source },
        }
    }
}

/// What the three threads that watch a child tell the caller.
enum Event {
    /// The child ended without being reaped, or waiting for it failed. Until it
    /// is reaped its process id, and so its process group id, are still its own.
    Ended(io::Result<()>),
    /// The child was reaped on the caller's order, or reaping it failed.
    Reaped(io::Result<ExitStatus>),
    /// The standard output reached its end, or reading it failed.
    Stdout(Result<Zeroizing<Vec<u8>>, Failure>),
    /// The standard error reached its end, or reading it failed.
    Stderr(Result<Vec<u8>, Failure>),
}

/// The events received so far.
#[derive(Default)]
struct Pending {
    ended: bool,
    status: Option<ExitStatus>,
    stdout: Option<Zeroizing<Vec<u8>>>,
    stderr: Option<Vec<u8>>,
}

impl Pending {
    /// Records `event`; a failure it carries is returned.
    fn accept(&mut self, event: Event) -> Result<(), Failure> {
        match event {
            Event::Ended(ended) => {
                ended.map_err(Failure::Io)?;
                self.ended = true;
            }
            Event::Reaped(status) => self.status = Some(status.map_err(Failure::Io)?),
            Event::Stdout(bytes) => self.stdout = Some(bytes?),
            Event::Stderr(bytes) => self.stderr = Some(bytes?),
        }
        Ok(())
    }

    /// Whether the child ended and both pipes reached their end, so that
    /// nothing is left to wait for but the reaping.
    fn is_drained(&self) -> bool {
        self.ended && self.stdout.is_some() && self.stderr.is_some()
    }

    /// Whether the child was reaped and both pipes reached their end.
    fn is_complete(&self) -> bool {
        self.status.is_some() && self.stdout.is_some() && self.stderr.is_some()
    }

    /// The answer of the call `program`, once everything arrived.
    fn into_output(self, program: Program) -> Result<Output, ProcessError> {
        let (Some(status), Some(stdout), Some(stderr)) = (self.status, self.stdout, self.stderr)
        else {
            return Err(ProcessError::Io {
                program,
                source: io::Error::other("the answer was read before it was complete"),
            });
        };
        match status.code() {
            Some(code) => Ok(Output {
                code,
                stdout,
                stderr,
            }),
            None => Err(ProcessError::Signaled {
                program,
                signal: status.signal().unwrap_or(0),
            }),
        }
    }
}

/// Starts the program at `path` with `args` and waits for its end for at
/// most `timeout`. `program` only names the program in errors. The pipes of
/// `secrets` are made and filled before anything starts, and a failure to do
/// so ends the call with nothing started.
///
/// This is the only function of the crate that starts a process.
#[allow(clippy::disallowed_methods)] // The one place a process starts: see clippy.toml.
fn execute(
    program: Program,
    path: &Path,
    args: &[String],
    timeout: Duration,
    limits: Limits,
    secrets: Secrets<'_>,
) -> Result<Output, ProcessError> {
    if args.iter().any(|arg| arg.as_bytes().contains(&0)) {
        return Err(ProcessError::BadArgument { program });
    }
    let io_error = |source: io::Error| ProcessError::Io { program, source };
    // The read ends of the secret files stay open in this process until the
    // child has started; every path out of this function closes them.
    let (args, held) = with_secret_files(args, secrets.files).map_err(io_error)?;
    let stdin = match secrets.stdin {
        Some(secret) => Stdio::from(secret_pipe(secret).map_err(io_error)?),
        None => Stdio::null(),
    };
    let spawned = Command::new(path)
        .args(&args)
        .env_clear()
        .env("LC_ALL", LOCALE)
        .env("PATH", SEARCH_PATH)
        .current_dir(WORKING_DIR)
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn();
    drop(held);
    let child = spawned.map_err(|source| ProcessError::Spawn { program, source })?;
    let pid = Pid::from_child(&child);
    let (sender, receiver) = mpsc::channel();
    let (orders, reap_orders) = mpsc::channel();
    let mut reaper = Reaper::new(pid, orders);
    if let Err(source) = watch(child, limits, sender, reap_orders) {
        reaper.stop(&receiver);
        return Err(ProcessError::Io { program, source });
    }
    collect_output(
        program,
        &mut reaper,
        timeout.min(LONGEST_TIMEOUT),
        &receiver,
    )
}

/// A copy of `args` where each secret file argument names a descriptor that
/// holds its secret, and the read ends of those descriptors. The arguments of
/// the call are not changed.
fn with_secret_files(
    args: &[String],
    files: &[SecretFile],
) -> io::Result<(Vec<String>, Vec<OwnedFd>)> {
    let mut args = args.to_vec();
    let mut held = Vec::with_capacity(files.len());
    for (index, prefix, secret) in files {
        let Some(arg) = args.get_mut(*index) else {
            return Err(io::Error::other("a secret file has no argument"));
        };
        let fd = secret_pipe(secret)?;
        // The child must inherit this descriptor. Clearing the flag is sound
        // because the number is private to this call: the descriptor is made
        // here, closed right after the child started, and the engine starts
        // one program at a time, so no other child can inherit it.
        rustix::io::fcntl_setfd(&fd, FdFlags::empty())?;
        *arg = format!("{prefix}/proc/self/fd/{}", fd.as_raw_fd());
        held.push(fd);
    }
    Ok((args, held))
}

/// The read end of a new pipe that holds exactly `secret` and whose write end
/// is closed, so the reader sees the end of the data. It stays close-on-exec.
fn secret_pipe(secret: &SecretBytes) -> io::Result<OwnedFd> {
    let bytes = secret.expose();
    if bytes.len() > PIPE_FILL_MAX_BYTES {
        return Err(io::Error::other("a secret is too large for a pipe"));
    }
    let (reader, mut writer) = io::pipe()?;
    writer.write_all(bytes)?;
    // The reader ends only when no write end is left open.
    drop(writer);
    let fd = OwnedFd::from(reader);
    if !usable_number(fd.as_raw_fd()) {
        return Err(io::Error::other("a descriptor number is not usable"));
    }
    Ok(fd)
}

/// Whether a descriptor of this number can be handed to a child: a number
/// below 3 would clash with the standard streams.
fn usable_number(raw: RawFd) -> bool {
    raw >= FIRST_USABLE_DESCRIPTOR
}

/// Starts the threads that report on `child`: one owns it, sees it end and
/// reaps it when told to, two drain its pipes. They are not joined: each ends
/// by itself when its pipe or the child ends, and the caller learns of it
/// through `events`.
fn watch(
    mut child: Child,
    limits: Limits,
    events: Sender<Event>,
    reap_orders: Receiver<()>,
) -> io::Result<()> {
    let stdout = child.stdout.take().ok_or_else(missing_pipe)?;
    let stderr = child.stderr.take().ok_or_else(missing_pipe)?;
    let waiter_events = events.clone();
    let pid = Pid::from_child(&child);
    spawn_detached("firstboot-wait", move || {
        // The end is seen without reaping the child, so that its process group
        // stays its own until the caller has had its say.
        // The caller stops listening once it has an answer; the event is then
        // not wanted.
        let _ = waiter_events.send(Event::Ended(wait_for_end(pid)));
        // An order and a caller that is gone both mean the same: reap now. The
        // outcome of the receive carries nothing else.
        let _ = reap_orders.recv();
        // As above: nobody listens once the call has its answer.
        let _ = waiter_events.send(Event::Reaped(child.wait()));
    })?;
    let stdout_events = events.clone();
    spawn_detached("firstboot-stdout", move || {
        // As above: nobody is listening once the call has its answer.
        let _ = stdout_events.send(Event::Stdout(read_stdout(stdout, limits.stdout_bytes)));
    })?;
    spawn_detached("firstboot-stderr", move || {
        // As above: nobody is listening once the call has its answer.
        let _ = events.send(Event::Stderr(read_stderr(stderr, limits.stderr_bytes)));
    })
}

/// Blocks until the child `pid` has ended, without reaping it: `waitid` with
/// `NOWAIT` leaves it a zombie that still holds its process id.
fn wait_for_end(pid: Pid) -> io::Result<()> {
    loop {
        match waitid(
            WaitId::Pid(pid),
            WaitIdOptions::EXITED | WaitIdOptions::NOWAIT,
        ) {
            Ok(Some(_status)) => return Ok(()),
            Ok(None) => return Err(io::Error::other("waiting for the child gave no status")),
            Err(Errno::INTR) => {}
            Err(errno) => return Err(io::Error::from(errno)),
        }
    }
}

/// The error for a pipe that was asked for and is not there.
fn missing_pipe() -> io::Error {
    io::Error::other("a requested pipe was not created")
}

/// Runs `work` on a named thread that nobody joins.
fn spawn_detached(name: &str, work: impl FnOnce() + Send + 'static) -> io::Result<()> {
    thread::Builder::new()
        .name(name.to_owned())
        .spawn(work)
        .map(|_detached| ())
}

/// Reads the standard output of a child. The buffer is allocated once at the
/// size it can reach, so reading never moves it and leaves no copy of a
/// password hash behind in memory that is freed without being wiped.
fn read_stdout(pipe: ChildStdout, limit: usize) -> Result<Zeroizing<Vec<u8>>, Failure> {
    let mut bytes: Zeroizing<Vec<u8>> = Zeroizing::new(Vec::with_capacity(limit + 1));
    read_limited(pipe, limit, &mut bytes)?;
    Ok(bytes)
}

/// Reads the standard error of a child.
fn read_stderr(pipe: ChildStderr, limit: usize) -> Result<Vec<u8>, Failure> {
    let mut bytes = Vec::new();
    read_limited(pipe, limit, &mut bytes)?;
    Ok(bytes)
}

/// Reads `reader` to its end into `into`, stopping one byte past `limit`,
/// which is a failure.
fn read_limited(reader: impl Read, limit: usize, into: &mut Vec<u8>) -> Result<(), Failure> {
    reader
        .take(limit as u64 + 1)
        .read_to_end(into)
        .map_err(Failure::Io)?;
    if into.len() > limit {
        return Err(Failure::TooLarge);
    }
    Ok(())
}

/// Waits for the events of the child `pid` until the answer is complete, a
/// failure arrives or `timeout` runs out, in which case the child is killed.
fn collect_output(
    program: Program,
    reaper: &mut Reaper,
    timeout: Duration,
    events: &Receiver<Event>,
) -> Result<Output, ProcessError> {
    let deadline = Instant::now() + timeout;
    let mut pending = Pending::default();
    while !pending.is_complete() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match events.recv_timeout(remaining) {
            Ok(event) => {
                if let Err(failure) = pending.accept(event) {
                    reaper.stop(events);
                    return Err(failure.into_error(program));
                }
                if pending.is_drained() {
                    reaper.order();
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                reaper.stop(events);
                return Err(ProcessError::TimedOut { program });
            }
            Err(RecvTimeoutError::Disconnected) => {
                reaper.stop(events);
                return Err(ProcessError::Io {
                    program,
                    source: io::Error::other("a watching thread ended without reporting"),
                });
            }
        }
    }
    pending.into_output(program)
}

/// The caller's side of the child's end of life: it signals the child's
/// process group and orders its reaping, in that order and never the other
/// way round.
///
/// A process group id is the id of its leader, the child. It belongs to
/// someone else once the child is reaped and its id is reused, so the group is
/// signalled only before the reaping is ordered; the watching thread reaps no
/// sooner than that.
struct Reaper {
    pid: Pid,
    orders: Sender<()>,
    ordered: bool,
}

impl Reaper {
    /// The reaper of the child `pid`, which orders its reaping through
    /// `orders`.
    fn new(pid: Pid, orders: Sender<()>) -> Reaper {
        Reaper {
            pid,
            orders,
            ordered: false,
        }
    }

    /// Orders the reaping of the child, once.
    fn order(&mut self) {
        if !self.ordered {
            self.ordered = true;
            // A watching thread that is gone has nothing left to reap.
            let _ = self.orders.send(());
        }
    }

    /// Kills the process group of the child unless its reaping was ordered,
    /// orders it, then waits, for a bounded time, until the child has been
    /// reaped.
    fn stop(&mut self, events: &Receiver<Event>) {
        if !self.ordered {
            // The whole group is killed, not only the child: a program that
            // runs helpers (a script that starts `sed`, `dracut` that starts
            // its modules) would otherwise leave them holding the pipes. An
            // error means the group is already gone, which is the aim; if the
            // kill failed for another reason, the grace period below bounds
            // the wait.
            let _ = kill_process_group(self.pid, Signal::KILL);
        }
        self.order();
        let deadline = Instant::now() + REAP_GRACE;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match events.recv_timeout(remaining) {
                Ok(Event::Reaped(_)) | Err(_) => return,
                // Output of the killed child and its end: not wanted.
                Ok(Event::Ended(_) | Event::Stdout(_) | Event::Stderr(_)) => {}
            }
        }
    }
}

/// A runner for the tests of the modules that run programs: it records every
/// call and answers from a closure, so no process starts.
#[cfg(test)]
pub(crate) mod fake {
    use std::cell::RefCell;

    use zeroize::Zeroizing;

    use super::{Call, Output, ProcessError, Runner};

    /// What a fake runner answers a call with.
    type Answer = Box<dyn Fn(&Call) -> Result<Output, ProcessError>>;

    /// Answers every call with the result of `answer` and keeps the calls.
    pub(crate) struct FakeRunner {
        answer: Answer,
        calls: RefCell<Vec<Call>>,
    }

    impl FakeRunner {
        /// A runner that answers each call with `answer(call)`.
        pub(crate) fn new(
            answer: impl Fn(&Call) -> Result<Output, ProcessError> + 'static,
        ) -> FakeRunner {
            FakeRunner {
                answer: Box::new(answer),
                calls: RefCell::new(Vec::new()),
            }
        }

        /// The calls received so far, in order.
        pub(crate) fn calls(&self) -> Vec<Call> {
            self.calls.borrow().clone()
        }
    }

    impl Runner for FakeRunner {
        fn run(&self, call: &Call) -> Result<Output, ProcessError> {
            self.calls.borrow_mut().push(call.clone());
            (self.answer)(call)
        }
    }

    /// The answer of a program that ended with `code` after writing `stdout`.
    pub(crate) fn exit(code: i32, stdout: &str) -> Result<Output, ProcessError> {
        Ok(Output {
            code,
            stdout: Zeroizing::new(stdout.as_bytes().to_vec()),
            stderr: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::fake::{exit, FakeRunner};
    use super::*;

    /// Names the program in the errors of the tests; the programs that run are
    /// the ones the tests give a path to.
    const LABEL: Program = Program::Getent;

    fn run_at(path: &str, args: &[&str], timeout: Duration) -> Result<Output, ProcessError> {
        run_limited(path, args, timeout, Limits::SYSTEM)
    }

    fn run_limited(
        path: &str,
        args: &[&str],
        timeout: Duration,
        limits: Limits,
    ) -> Result<Output, ProcessError> {
        timed_limited(path, args, timeout, limits).0
    }

    /// The answer of the call and how long the call took. The time starts
    /// once the gate is held: waiting for the other tests (a busy machine
    /// slows them down) is not the call's.
    fn timed_limited(
        path: &str,
        args: &[&str],
        timeout: Duration,
        limits: Limits,
    ) -> (Result<Output, ProcessError>, Duration) {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        // No scratch tree exists while a program is started: see `spawn_gate`.
        let _apart = crate::collect::fixtures::spawn_gate::exclusive();
        let started = Instant::now();
        let answer = execute(
            LABEL,
            Path::new(path),
            &args,
            timeout,
            limits,
            Secrets::NONE,
        );
        (answer, started.elapsed())
    }

    fn run_shell(script: &str, timeout: Duration) -> Result<Output, ProcessError> {
        run_at("/usr/bin/sh", &["-c", script], timeout)
    }

    fn timed_shell(script: &str, timeout: Duration) -> (Result<Output, ProcessError>, Duration) {
        timed_limited("/usr/bin/sh", &["-c", script], timeout, Limits::SYSTEM)
    }

    const SECONDS_5: Duration = Duration::from_secs(5);

    fn text(bytes: &[u8]) -> String {
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    fn pid_file_in(scratch: &TempDir) -> String {
        scratch.path().join("pid").to_str().unwrap().to_owned()
    }

    fn process_is_gone(pid: &str) -> bool {
        !Path::new("/proc").join(pid.trim()).exists()
    }

    #[test]
    fn every_program_has_an_absolute_path_under_usr_bin_named_after_it() {
        for program in Program::ALL {
            let path = Path::new(program.path());
            assert!(path.is_absolute(), "{}", program.name());
            assert!(
                !path
                    .components()
                    .any(|part| part == std::path::Component::ParentDir),
                "{}",
                program.name()
            );
            assert_eq!(path.parent(), Some(Path::new("/usr/bin")));
            assert_eq!(
                path.file_name().and_then(|name| name.to_str()),
                Some(program.name())
            );
        }
        assert_eq!(Program::LocaleGen.path(), "/usr/bin/locale-gen");
    }

    #[test]
    fn the_program_table_lists_fourteen_distinct_programs() {
        let mut names: Vec<&str> = Program::ALL.iter().map(|program| program.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 14);
    }

    #[test]
    fn a_call_keeps_its_arguments_in_order_and_defaults_to_thirty_seconds() {
        let call = Call::new(Program::Getent)
            .arg("shadow")
            .arg(String::from("jo"));
        assert_eq!(call.program(), Program::Getent);
        assert_eq!(call.args(), ["shadow", "jo"]);
        assert_eq!(call.time_limit(), Duration::from_secs(30));
        let slow = call.timeout(Duration::from_secs(20));
        assert_eq!(slow.time_limit(), Duration::from_secs(20));
    }

    #[test]
    fn a_time_limit_over_one_hour_is_cut_to_one_hour() {
        let call = Call::new(Program::Dracut).timeout(Duration::MAX);
        assert_eq!(call.time_limit(), LONGEST_TIMEOUT);
    }

    #[test]
    fn true_ends_with_code_zero_and_no_output() {
        let output = run_at("/usr/bin/true", &[], SECONDS_5).unwrap();
        assert_eq!(output.code, 0);
        assert!(output.stdout.is_empty());
        assert!(output.stderr.is_empty());
    }

    #[test]
    fn false_ends_with_code_one() {
        let output = run_at("/usr/bin/false", &[], SECONDS_5).unwrap();
        assert_eq!(output.code, 1);
    }

    #[test]
    fn the_environment_is_the_locale_and_the_search_path_and_nothing_else() {
        let output = run_at("/usr/bin/env", &[], SECONDS_5).unwrap();
        let mut lines: Vec<String> = text(&output.stdout).lines().map(str::to_owned).collect();
        lines.sort();
        assert_eq!(lines, ["LC_ALL=C", "PATH=/usr/bin"]);
    }

    #[test]
    fn the_working_directory_is_the_root() {
        let output = run_at("/usr/bin/pwd", &[], SECONDS_5).unwrap();
        assert_eq!(text(&output.stdout), "/\n");
    }

    #[test]
    fn the_standard_input_is_closed() {
        let output = run_at("/usr/bin/cat", &[], SECONDS_5).unwrap();
        assert_eq!(output.code, 0);
        assert!(output.stdout.is_empty());
    }

    #[test]
    fn both_outputs_are_captured_apart() {
        let output = run_shell("echo out; echo err >&2", SECONDS_5).unwrap();
        assert_eq!(text(&output.stdout), "out\n");
        assert_eq!(text(&output.stderr), "err\n");
    }

    #[test]
    fn arguments_reach_the_program_unchanged_and_without_a_shell() {
        let output = run_at("/usr/bin/echo", &["a  b", "$HOME", "`id`;"], SECONDS_5).unwrap();
        assert_eq!(text(&output.stdout), "a  b $HOME `id`;\n");
    }

    #[test]
    fn an_argument_with_a_nul_byte_is_refused_before_anything_starts() {
        // The path does not exist: a start would fail with another error.
        let error = run_at("/nonexistent/program", &["a\0b"], SECONDS_5).unwrap_err();
        assert!(
            matches!(error, ProcessError::BadArgument { program } if program == LABEL),
            "{error:?}"
        );
        let call = Call::new(Program::Getent).arg("passwd\0");
        let error = SystemRunner.run(&call).unwrap_err();
        assert!(
            matches!(error, ProcessError::BadArgument { .. }),
            "{error:?}"
        );
    }

    #[test]
    fn a_program_that_cannot_start_is_a_spawn_error_naming_the_program_only() {
        let error = run_at("/nonexistent/program", &["hunter2"], SECONDS_5).unwrap_err();
        match &error {
            ProcessError::Spawn { program, source } => {
                assert_eq!(*program, LABEL);
                assert_eq!(source.kind(), io::ErrorKind::NotFound);
            }
            other => panic!("{other:?}"),
        }
        assert!(!format!("{error} {error:?}").contains("hunter2"));
    }

    #[test]
    fn a_program_ended_by_a_signal_is_reported_with_the_signal() {
        let error = run_shell("kill -KILL $$", SECONDS_5).unwrap_err();
        assert!(
            matches!(error, ProcessError::Signaled { signal: 9, .. }),
            "{error:?}"
        );
    }

    #[test]
    fn a_program_past_its_time_limit_is_killed() {
        let (answer, took) = timed_limited(
            "/usr/bin/sleep",
            &["30"],
            Duration::from_millis(200),
            Limits::SYSTEM,
        );
        let error = answer.unwrap_err();
        assert!(matches!(error, ProcessError::TimedOut { .. }), "{error:?}");
        assert!(took < SECONDS_5, "took {took:?}");
    }

    #[test]
    fn a_program_past_its_time_limit_has_been_reaped_when_the_call_returns() {
        let scratch = tempfile::tempdir().unwrap();
        let pid_file = pid_file_in(&scratch);
        let script = format!("echo $$ > '{pid_file}'; exec /usr/bin/sleep 30");
        let error = run_shell(&script, Duration::from_secs(1)).unwrap_err();
        assert!(matches!(error, ProcessError::TimedOut { .. }), "{error:?}");
        let pid = fs::read_to_string(&pid_file).unwrap();
        assert!(process_is_gone(&pid), "process {pid} is still there");
    }

    #[test]
    fn a_helper_that_keeps_the_pipes_open_does_not_hold_the_call_past_its_limit() {
        let (answer, took) = timed_shell("sleep 30 & wait", Duration::from_millis(300));
        let error = answer.unwrap_err();
        assert!(matches!(error, ProcessError::TimedOut { .. }), "{error:?}");
        assert!(took < SECONDS_5, "took {took:?}");
    }

    #[test]
    fn a_helper_that_outlives_its_program_and_keeps_the_pipes_open_ends_with_the_time_limit() {
        let (answer, took) = timed_shell("sleep 30 & exit 0", Duration::from_millis(300));
        let error = answer.unwrap_err();
        assert!(matches!(error, ProcessError::TimedOut { .. }), "{error:?}");
        assert!(took < SECONDS_5, "took {took:?}");
    }

    #[test]
    fn output_past_the_limit_after_the_program_ended_fails_the_call_and_reaps_it() {
        let scratch = tempfile::tempdir().unwrap();
        let pid_file = pid_file_in(&scratch);
        let limits = Limits {
            stdout_bytes: 1024,
            stderr_bytes: 1024,
        };
        let script = format!("echo $$ > '{pid_file}'; head -c 65536 /dev/zero; exit 0");
        let error = run_limited("/usr/bin/sh", &["-c", &script], SECONDS_5, limits).unwrap_err();
        assert!(
            matches!(error, ProcessError::OutputTooLarge { .. }),
            "{error:?}"
        );
        let pid = fs::read_to_string(&pid_file).unwrap();
        assert!(process_is_gone(&pid), "process {pid} is still there");
    }

    /// A child that stands for a program: it sleeps in a process group of its
    /// own, as the engine's programs do.
    #[allow(clippy::disallowed_methods)] // A test child; the engine's programs start in `execute`.
    fn sleeper() -> Child {
        // No scratch tree exists while a program is started: see `spawn_gate`.
        let _apart = crate::collect::fixtures::spawn_gate::exclusive();
        Command::new("/usr/bin/sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap()
    }

    /// A reaper of `child` and the orders it gives, with an event channel
    /// that has no sender left, so that waiting on it ends at once.
    fn reaper_of(child: &Child) -> (Reaper, Receiver<()>, Receiver<Event>) {
        let (orders, received) = mpsc::channel();
        let (events_sender, events) = mpsc::channel();
        drop(events_sender);
        (
            Reaper::new(Pid::from_child(child), orders),
            received,
            events,
        )
    }

    #[test]
    fn stopping_a_child_not_reaped_yet_kills_its_group_and_orders_the_reaping() {
        let mut child = sleeper();
        let (mut reaper, orders, events) = reaper_of(&child);
        reaper.stop(&events);
        assert_eq!(child.wait().unwrap().signal(), Some(9));
        assert!(orders.try_recv().is_ok());
    }

    #[test]
    fn stopping_a_child_whose_reaping_was_ordered_signals_nothing() {
        let mut child = sleeper();
        let (mut reaper, orders, events) = reaper_of(&child);
        reaper.order();
        reaper.stop(&events);
        let still_running = child.try_wait().unwrap().is_none();
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(still_running);
        assert!(orders.try_recv().is_ok());
        assert!(orders.try_recv().is_err());
    }

    #[test]
    fn the_reaping_is_ordered_once() {
        let mut child = sleeper();
        let (mut reaper, orders, _events) = reaper_of(&child);
        reaper.order();
        reaper.order();
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(orders.try_recv().is_ok());
        assert!(orders.try_recv().is_err());
    }

    #[test]
    fn output_past_the_limit_kills_the_program_and_fails_the_call() {
        let limits = Limits {
            stdout_bytes: 1024,
            stderr_bytes: 1024,
        };
        let (answer, took) = timed_limited("/usr/bin/yes", &[], Duration::from_secs(20), limits);
        let error = answer.unwrap_err();
        assert!(
            matches!(error, ProcessError::OutputTooLarge { .. }),
            "{error:?}"
        );
        assert!(took < Duration::from_secs(10), "took {took:?}");
    }

    #[test]
    fn error_output_past_the_limit_fails_the_call_too() {
        let limits = Limits {
            stdout_bytes: 1024,
            stderr_bytes: 16,
        };
        let error = run_limited(
            "/usr/bin/sh",
            &["-c", "yes >&2"],
            Duration::from_secs(20),
            limits,
        )
        .unwrap_err();
        assert!(
            matches!(error, ProcessError::OutputTooLarge { .. }),
            "{error:?}"
        );
    }

    #[test]
    fn the_output_limit_is_exact() {
        let limits = Limits {
            stdout_bytes: 5,
            stderr_bytes: 5,
        };
        let at_limit = run_limited("/usr/bin/printf", &["12345"], SECONDS_5, limits).unwrap();
        assert_eq!(text(&at_limit.stdout), "12345");
        let over = run_limited("/usr/bin/printf", &["123456"], SECONDS_5, limits).unwrap_err();
        assert!(
            matches!(over, ProcessError::OutputTooLarge { .. }),
            "{over:?}"
        );
    }

    #[test]
    fn the_fake_runner_records_the_calls_and_answers_from_its_closure() {
        let runner = FakeRunner::new(|call| match call.program() {
            Program::Getent => exit(0, "found\n"),
            program => Err(ProcessError::TimedOut { program }),
        });
        let first = Call::new(Program::Getent).arg("passwd");
        let second = Call::new(Program::Dracut);
        assert_eq!(text(&runner.run(&first).unwrap().stdout), "found\n");
        assert!(matches!(
            runner.run(&second).unwrap_err(),
            ProcessError::TimedOut {
                program: Program::Dracut
            }
        ));
        assert_eq!(runner.calls(), [first, second]);
    }

    /// Runs `call` with the program at `path`, with the secrets the call
    /// carries.
    fn run_call_at(path: &str, call: &Call) -> Result<Output, ProcessError> {
        // No scratch tree exists while a program is started: see `spawn_gate`.
        let _apart = crate::collect::fixtures::spawn_gate::exclusive();
        execute(
            LABEL,
            Path::new(path),
            &call.args,
            SECONDS_5,
            Limits::SYSTEM,
            call.secrets(),
        )
    }

    /// A call of `sh -c script sh`, to which the test adds the arguments.
    fn shell_call(script: &str) -> Call {
        Call::new(LABEL).arg("-c").arg(script).arg("sh")
    }

    #[test]
    fn a_secret_on_standard_input_reaches_the_program_and_ends() {
        let call = Call::new(LABEL).stdin(SecretBytes::new(b"correct horse"));
        let output = run_call_at("/usr/bin/cat", &call).unwrap();
        assert_eq!(output.code, 0);
        assert_eq!(output.stdout.as_slice(), b"correct horse".as_slice());
    }

    #[test]
    fn an_empty_secret_on_standard_input_is_an_input_that_ends_at_once() {
        let call = Call::new(LABEL).stdin(SecretBytes::new(b""));
        let output = run_call_at("/usr/bin/cat", &call).unwrap();
        assert_eq!(output.code, 0);
        assert!(output.stdout.is_empty());
    }

    #[test]
    fn a_secret_with_a_newline_and_non_ascii_bytes_is_delivered_byte_for_byte() {
        let secret = "a\nAdèle b";
        let call = Call::new(LABEL).stdin(SecretBytes::new(secret.as_bytes()));
        let output = run_call_at("/usr/bin/cat", &call).unwrap();
        assert_eq!(output.stdout.as_slice(), secret.as_bytes());
    }

    #[test]
    fn a_later_standard_input_replaces_the_earlier_one() {
        let call = Call::new(LABEL)
            .stdin(SecretBytes::new(b"first"))
            .stdin(SecretBytes::new(b"second"));
        let output = run_call_at("/usr/bin/cat", &call).unwrap();
        assert_eq!(output.stdout.as_slice(), b"second".as_slice());
    }

    #[test]
    fn a_secret_file_argument_names_a_descriptor_that_holds_the_secret() {
        let call = Call::new(LABEL).arg_secret_file("", SecretBytes::new(b"s3cret"));
        let output = run_call_at("/usr/bin/cat", &call).unwrap();
        assert_eq!(output.code, 0);
        assert_eq!(output.stdout.as_slice(), b"s3cret".as_slice());
    }

    #[test]
    fn a_secret_file_argument_keeps_its_prefix() {
        let call = shell_call(r#"cat "${1#--key=}""#)
            .arg_secret_file("--key=", SecretBytes::new(b"s3cret"));
        let output = run_call_at("/usr/bin/sh", &call).unwrap();
        assert_eq!(output.code, 0);
        assert_eq!(output.stdout.as_slice(), b"s3cret".as_slice());
    }

    #[test]
    fn two_secret_files_and_a_standard_input_are_three_different_pipes() {
        let call = shell_call(r#"cat "$1"; cat "$2"; cat"#)
            .arg_secret_file("", SecretBytes::new(b"one\n"))
            .arg_secret_file("", SecretBytes::new(b"two\n"))
            .stdin(SecretBytes::new(b"three\n"));
        let output = run_call_at("/usr/bin/sh", &call).unwrap();
        assert_eq!(text(&output.stdout), "one\ntwo\nthree\n");
    }

    #[test]
    fn the_same_call_runs_twice_with_the_same_secrets() {
        let call = shell_call(r#"cat "$1"; cat"#)
            .arg_secret_file("", SecretBytes::new(b"file;"))
            .stdin(SecretBytes::new(b"input"));
        let first = run_call_at("/usr/bin/sh", &call).unwrap();
        let second = run_call_at("/usr/bin/sh", &call).unwrap();
        assert_eq!(text(&first.stdout), "file;input");
        assert_eq!(text(&second.stdout), "file;input");
    }

    #[test]
    fn no_argument_of_the_call_holds_the_secret() {
        let call = shell_call(r#"printf '%s\n' "$@""#)
            .arg_secret_file("--key=", SecretBytes::new(b"hunter2-secret"))
            .stdin(SecretBytes::new(b"hunter2-input"));
        let output = run_call_at("/usr/bin/sh", &call).unwrap();
        let printed = text(&output.stdout);
        assert!(!printed.contains("hunter2"), "{printed}");
        let lines: Vec<&str> = printed.lines().collect();
        assert_eq!(lines.len(), 1, "{printed}");
        let number = lines[0].strip_prefix("--key=/proc/self/fd/").unwrap();
        assert!(
            !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()),
            "{printed}"
        );
    }

    #[test]
    fn a_program_that_cannot_start_leaks_nothing() {
        let call = Call::new(LABEL)
            .arg_secret_file("--key=", SecretBytes::new(b"tr0ub4dor-file"))
            .stdin(SecretBytes::new(b"tr0ub4dor-input"));
        let error = run_call_at("/nonexistent/program", &call).unwrap_err();
        assert!(matches!(error, ProcessError::Spawn { .. }), "{error:?}");
        let shown = format!("{error} {error:?}");
        assert!(!shown.contains("tr0ub4dor"), "{shown}");
        assert!(!shown.contains("<secret>"), "{shown}");
    }

    #[test]
    fn the_debug_form_of_a_call_hides_every_secret() {
        let secret = SecretBytes::new(b"tr0ub4dor");
        let call = Call::new(Program::Cryptsetup)
            .arg("luksAddKey")
            .arg_secret_file("--new-keyfile=", secret.clone())
            .stdin(secret.clone());
        let shown = format!("{call:?} {secret:?}");
        assert!(!shown.contains("tr0ub4dor"), "{shown}");
        assert_eq!(format!("{secret:?}"), "SecretBytes(<redacted>)");
        assert_eq!(
            call.args(),
            [
                "luksAddKey".to_owned(),
                format!("--new-keyfile={SECRET_FILE_PLACEHOLDER}")
            ]
        );
        assert_eq!(call.stdin_secret(), Some(&secret));
        assert_eq!(call.secret_files(), [&secret]);
    }

    #[test]
    fn a_secret_too_large_for_a_pipe_is_refused_before_anything_starts() {
        let scratch = tempfile::tempdir().unwrap();
        let marker = scratch.path().join("ran");
        let script = format!("echo x > '{}'", marker.to_str().unwrap());
        let too_large = SecretBytes::new(&vec![b'a'; PIPE_FILL_MAX_BYTES + 1]);
        let on_input = shell_call(&script).stdin(too_large.clone());
        let on_file = shell_call(&script).arg_secret_file("", too_large);
        for call in [on_input, on_file] {
            let error = run_call_at("/usr/bin/sh", &call).unwrap_err();
            match &error {
                ProcessError::Io { program, source } => {
                    assert_eq!(*program, LABEL);
                    assert_eq!(source.to_string(), "a secret is too large for a pipe");
                }
                other => panic!("{other:?}"),
            }
            assert!(!marker.exists(), "the program ran");
        }
        let largest = SecretBytes::new(&vec![b'a'; PIPE_FILL_MAX_BYTES]);
        let call = Call::new(LABEL).stdin(largest);
        let output = run_call_at("/usr/bin/cat", &call).unwrap();
        assert_eq!(output.stdout.len(), PIPE_FILL_MAX_BYTES);
    }

    #[test]
    fn a_secret_file_without_an_argument_is_refused_before_anything_starts() {
        let files = [(3, String::new(), SecretBytes::new(b"s3cret"))];
        let secrets = Secrets {
            stdin: None,
            files: &files,
        };
        let _apart = crate::collect::fixtures::spawn_gate::exclusive();
        let error = execute(
            LABEL,
            Path::new("/nonexistent/program"),
            &[],
            SECONDS_5,
            Limits::SYSTEM,
            secrets,
        )
        .unwrap_err();
        assert!(matches!(error, ProcessError::Io { .. }), "{error:?}");
    }

    #[test]
    fn a_descriptor_below_three_is_not_usable() {
        assert!(!usable_number(-1));
        assert!(!usable_number(0));
        assert!(!usable_number(1));
        assert!(!usable_number(2));
        assert!(usable_number(3));
        assert!(usable_number(100));
    }

    #[test]
    fn a_secret_file_descriptor_is_not_left_open_in_the_next_program() {
        let call = shell_call(r#"cat "$1" > /dev/null; ls /proc/self/fd"#)
            .arg_secret_file("", SecretBytes::new(b"s3cret"));
        let first = run_call_at("/usr/bin/sh", &call).unwrap();
        assert_eq!(first.code, 0);
        let plain = Call::new(LABEL).arg("/proc/self/fd");
        let second = run_call_at("/usr/bin/ls", &plain).unwrap();
        assert_eq!(second.code, 0);
        let listed = text(&second.stdout);
        let numbers: Vec<u32> = listed.lines().map(|line| line.parse().unwrap()).collect();
        assert!(!numbers.is_empty(), "{listed}");
        assert!(numbers.iter().all(|number| *number <= 3), "{listed}");
    }

    #[test]
    fn secret_bytes_hide_their_content_and_compare_by_content() {
        let secret = SecretBytes::new(b"tr0ub4dor");
        assert_eq!(format!("{secret:?}"), "SecretBytes(<redacted>)");
        assert_eq!(secret.expose(), b"tr0ub4dor".as_slice());
        let shared = secret.clone();
        assert!(Arc::ptr_eq(&secret.0, &shared.0));
        assert_eq!(secret, shared);
        assert_eq!(secret, SecretBytes::new(b"tr0ub4dor"));
        assert_ne!(secret, SecretBytes::new(b"tr0ub4dos"));
    }

    #[test]
    fn secret_bytes_made_from_a_secret_copy_its_bytes() {
        let secret = Secret::new_old_key(Zeroizing::new(b"Adele-passphrase".to_vec())).unwrap();
        let bytes = SecretBytes::from(&secret);
        assert_eq!(bytes.expose(), secret.expose());
        assert_eq!(bytes, SecretBytes::new(b"Adele-passphrase"));
    }
}

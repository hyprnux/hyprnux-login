//! Error types of the crate, each named after the domain cause it reports.

use std::fmt;
use std::io;
use std::path::PathBuf;

use thiserror::Error;

use crate::accounts::Listing;
use crate::pam::PamError;
use crate::process::Program;
use crate::resume_offset::Entry;
use crate::state::{Op, Phase, Step};

/// Why the state file or its lock could not be read, written or taken.
#[derive(Debug, Error)]
pub enum StoreError {
    /// A system call on `path` failed.
    #[error("{}: {source}", .path.display())]
    Io {
        /// The file or directory the call was made on.
        path: PathBuf,
        /// The error the system reported.
        source: io::Error,
    },
    /// `path` exists but is not something the engine may trust.
    #[error("{}: refused: {reason}", .path.display())]
    Unsafe {
        /// The refused file or directory.
        path: PathBuf,
        /// The rule it broke.
        reason: UnsafeReason,
    },
    /// `path` holds more than `limit` bytes.
    #[error("{}: larger than {limit} bytes", .path.display())]
    TooLarge {
        /// The oversized file.
        path: PathBuf,
        /// The largest accepted size, in bytes.
        limit: u64,
    },
    /// `path` is not a state file: not JSON, not the schema, or incoherent.
    #[error("{}: malformed state: {detail}", .path.display())]
    Malformed {
        /// The refused file.
        path: PathBuf,
        /// The parser's own description, which names no secret: the state
        /// file holds none.
        detail: String,
    },
    /// A state to be written breaks an invariant of the state machine.
    #[error("state refused before writing: {0}")]
    Incoherent(StateIncoherent),
    /// Another process holds the state lock.
    #[error("the state lock is held by another process")]
    Busy,
    /// The new state file was renamed into place, then the flush of its
    /// directory `path` failed: the new state is the one read back, but the
    /// rename may not survive a power cut. Only a write returns it.
    #[error("{}: the new state is in place but the directory could not be flushed: {source}", .path.display())]
    FlushAfterRename {
        /// The store directory.
        path: PathBuf,
        /// The error the system reported.
        source: io::Error,
    },
}

/// The rule a file or directory broke, so the engine refuses to trust it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum UnsafeReason {
    /// The file is a directory, a device, a socket or another special file.
    #[error("not a regular file")]
    NotRegularFile,
    /// The last path component is a symbolic link.
    #[error("is a symbolic link")]
    Symlink,
    /// The owner is not the expected one.
    #[error("owned by uid {found}, expected {expected}")]
    WrongOwner {
        /// The uid the file belongs to.
        found: u32,
        /// The uid the engine requires.
        expected: u32,
    },
    /// The mode grants access to the group or to others.
    #[error("mode {mode:04o} grants access beyond the owner")]
    Permissions {
        /// The permission bits found.
        mode: u32,
    },
    /// The path is not a directory.
    #[error("not a directory")]
    NotDirectory,
    /// A name that is to be one file of a directory is empty, is `.` or `..`,
    /// or holds a `/` or a NUL byte.
    #[error("not a plain file name")]
    NotPlainName,
}

/// A state that breaks an invariant of the state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum StateIncoherent {
    /// The `version` field is not the one this engine understands.
    #[error("unknown state version {0}")]
    UnknownVersion(u32),
    /// The phase names an account but none is recorded.
    #[error("the phase needs a user and none is recorded")]
    UserMissing,
    /// A user is recorded in a phase that has no account.
    #[error("a user is recorded in a phase that has no account")]
    UserUnexpected,
}

/// Why a state could not be rebuilt from its serialized form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum StateDecodeError {
    /// The same step is listed twice.
    #[error("step {} is listed twice", .0.name())]
    DuplicateStep(Step),
    /// The decoded fields break an invariant of the state machine.
    #[error(transparent)]
    Incoherent(#[from] StateIncoherent),
}

/// A transition was asked in a phase that does not allow it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum TransitionError {
    /// The phase the machine is in does not allow the operation.
    #[error("{} is not allowed in phase {}", .op.name(), .phase.name())]
    WrongPhase {
        /// The operation whose transition was refused. A rollback is
        /// reported as the account creation it undoes.
        op: Op,
        /// The phase the machine was in.
        phase: Phase,
    },
}

/// Why a request line was refused. It holds no text from the request: not a
/// value, not a field name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum WireError {
    /// The line, a key or a value is over its size limit.
    #[error("request too large")]
    TooLarge,
    /// The line is not the accepted flat JSON object of strings.
    #[error("malformed request")]
    Malformed,
    /// A value is not a JSON string.
    #[error("a value is not a string")]
    BadType,
    /// A key appears twice.
    #[error("a key appears twice")]
    DuplicateKey,
    /// The `op` key, or a key the operation requires, is absent.
    #[error("a required field is missing")]
    MissingField,
    /// The `op` value names no operation.
    #[error("unknown operation")]
    UnknownOp,
    /// A key the operation does not accept.
    #[error("a field is not accepted by this operation")]
    UnknownField,
    /// A value broke the rule of its field.
    #[error("a value is not acceptable")]
    BadValue,
}

impl WireError {
    /// Every error, in declaration order.
    pub const ALL: [WireError; 8] = [
        WireError::TooLarge,
        WireError::Malformed,
        WireError::BadType,
        WireError::DuplicateKey,
        WireError::MissingField,
        WireError::UnknownOp,
        WireError::UnknownField,
        WireError::BadValue,
    ];

    /// The stable kebab-case code of this error.
    pub fn code(&self) -> &'static str {
        match self {
            WireError::TooLarge => "too-large",
            WireError::Malformed => "malformed",
            WireError::BadType => "bad-type",
            WireError::DuplicateKey => "duplicate-key",
            WireError::MissingField => "missing-field",
            WireError::UnknownOp => "unknown-op",
            WireError::UnknownField => "unknown-field",
            WireError::BadValue => "bad-value",
        }
    }
}

/// Why a file or directory outside the state store could not be read,
/// written or removed.
#[derive(Debug, Error)]
pub enum FileError {
    /// A system call on `path` failed.
    #[error("{}: {source}", .path.display())]
    Io {
        /// The file or directory the call was made on.
        path: PathBuf,
        /// The error the system reported.
        source: io::Error,
    },
    /// `path` exists but is not something the engine may trust.
    #[error("{}: refused: {reason}", .path.display())]
    Unsafe {
        /// The refused file or directory.
        path: PathBuf,
        /// The rule it broke.
        reason: UnsafeReason,
    },
    /// `path` holds more than `limit` bytes.
    #[error("{}: larger than {limit} bytes", .path.display())]
    TooLarge {
        /// The oversized file.
        path: PathBuf,
        /// The largest accepted size, in bytes.
        limit: u64,
    },
    /// `path` is a text file and its content is not valid UTF-8.
    #[error("{}: not valid UTF-8", .path.display())]
    NotUtf8 {
        /// The refused file.
        path: PathBuf,
    },
}

impl FileError {
    /// What went wrong, without the path: the system's own reason, the rule
    /// the file broke or the limit it passed. For the lines that must name no
    /// path (see [`SyncError`]).
    pub(crate) fn cause(&self) -> String {
        match self {
            FileError::Io { source, .. } => source.to_string(),
            FileError::Unsafe { reason, .. } => format!("refused: {reason}"),
            FileError::TooLarge { limit, .. } => format!("larger than {limit} bytes"),
            FileError::NotUtf8 { .. } => "not valid UTF-8".to_owned(),
        }
    }
}

/// Why a program of the closed set did not give an answer. It names the
/// program and never an argument: arguments carry names and values that have
/// no place in a log line.
#[derive(Debug, Error)]
pub enum ProcessError {
    /// An argument holds a NUL byte, so nothing was started.
    #[error("{}: an argument contains a NUL byte", .program.name())]
    BadArgument {
        /// The program that was to be run.
        program: Program,
    },
    /// The program could not be started.
    #[error("{}: could not be started: {source}", .program.name())]
    Spawn {
        /// The program that was to be run.
        program: Program,
        /// The error the system reported.
        source: io::Error,
    },
    /// The program did not finish within its time limit and was killed.
    #[error("{}: did not finish in time", .program.name())]
    TimedOut {
        /// The program that was run.
        program: Program,
    },
    /// The program was ended by a signal.
    #[error("{}: ended by signal {signal}", .program.name())]
    Signaled {
        /// The program that was run.
        program: Program,
        /// The signal number, or 0 when the system gave none.
        signal: i32,
    },
    /// The program wrote more output than the engine accepts and was killed.
    #[error("{}: wrote more output than accepted", .program.name())]
    OutputTooLarge {
        /// The program that was run.
        program: Program,
    },
    /// Waiting for the program or reading its output failed.
    #[error("{}: {source}", .program.name())]
    Io {
        /// The program that was run.
        program: Program,
        /// The error the system reported.
        source: io::Error,
    },
}

/// What is wrong with the text of an account listing. It holds a line number
/// or a limit, never any part of the text: a listing can hold a password
/// hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ParseKind {
    /// The listing has more lines than the engine reads.
    #[error("more than {limit} lines")]
    TooManyLines {
        /// The most lines accepted.
        limit: usize,
    },
    /// A listing that holds one record has another number of lines.
    #[error("expected one line, found {found}")]
    LineCount {
        /// The number of lines found.
        found: usize,
    },
    /// A line is empty.
    #[error("line {line} is empty")]
    BlankLine {
        /// The one-based line number.
        line: usize,
    },
    /// A line has another number of colon-separated fields than the format.
    #[error("line {line} has {found} fields, expected {expected}")]
    FieldCount {
        /// The one-based line number.
        line: usize,
        /// The number of fields the format has.
        expected: usize,
        /// The number of fields found.
        found: usize,
    },
    /// A record has an empty name.
    #[error("line {line} has an empty name")]
    EmptyName {
        /// The one-based line number.
        line: usize,
    },
    /// A field that must be text is not valid UTF-8.
    #[error("line {line} is not valid UTF-8")]
    NotUtf8 {
        /// The one-based line number.
        line: usize,
    },
    /// A field that must be an unsigned decimal number is not one.
    #[error("line {line} has a number that is not an unsigned decimal")]
    BadNumber {
        /// The one-based line number.
        line: usize,
    },
    /// A line is not a JSON object with the keys the engine needs.
    #[error("line {line} is not a record with a name and a uid")]
    BadRecord {
        /// The one-based line number.
        line: usize,
    },
    /// A key of the login definitions has a value that is not an unsigned
    /// decimal number.
    #[error("line {line} has a value that is not an unsigned decimal")]
    BadValue {
        /// The one-based line number.
        line: usize,
    },
    /// The mailbox directory of the login definitions (`MAIL_DIR`) is not an
    /// absolute path made of plain names.
    #[error("line {line} has a mailbox directory that is not an absolute path")]
    BadMailDir {
        /// The one-based line number.
        line: usize,
    },
    /// The lowest uid of the range is above its highest.
    #[error("the lowest uid {min} is above the highest {max}")]
    InvertedRange {
        /// The lowest uid.
        min: u32,
        /// The highest uid.
        max: u32,
    },
}

/// A listing the engine refused to read, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("{} refused: {kind}", .listing.name())]
pub struct ParseError {
    /// The listing that was parsed.
    pub listing: Listing,
    /// What is wrong with it.
    pub kind: ParseKind,
}

/// Why the list of human accounts could not be established. Every variant
/// closes the gate.
#[derive(Debug, Error)]
pub enum AccountsError {
    /// A file the list depends on could not be read or is not trusted.
    #[error(transparent)]
    File(#[from] FileError),
    /// Another process holds the password database lock.
    #[error("{}: the password database is locked by another process", .path.display())]
    Locked {
        /// The lock file.
        path: PathBuf,
    },
    /// A program did not give an answer.
    #[error(transparent)]
    Process(#[from] ProcessError),
    /// A program ended with an exit code the engine does not accept.
    #[error("{} exited with code {code}", .program.name())]
    ProgramFailed {
        /// The program that was run.
        program: Program,
        /// Its exit code.
        code: i32,
    },
    /// The output of a program or a file is not in the format expected.
    #[error(transparent)]
    Parse(#[from] ParseError),
}

/// Why the first boot could not be recorded as done.
#[derive(Debug, Error)]
pub enum DoneError {
    /// The state does not allow finishing.
    #[error("the first boot cannot be closed from this state: {0}")]
    Transition(#[from] TransitionError),
    /// The new state could not be written.
    #[error("the state could not be written: {0}")]
    State(#[from] StoreError),
    /// The done marker could not be written after the state was written as
    /// `done`. The gate is closed by the state alone. This variant and
    /// [`DoneError::StateUnflushed`] are the two that say a record was kept;
    /// every other one comes before the state is in place.
    #[error("the state is recorded as done but the done marker could not be written: {0}")]
    MarkerAfterState(FileError),
    /// The state was renamed into place as `done`, but the flush of its
    /// directory failed ([`StoreError::FlushAfterRename`] in `flush`), so the
    /// record may not survive a power cut. The marker was still tried after
    /// it: `marker` is its failure, `None` when it was written. The gate is
    /// closed for this boot.
    #[error("the state is recorded as done but its directory could not be flushed: {flush}")]
    StateUnflushed {
        /// The failed flush of the state directory.
        flush: StoreError,
        /// The failure of the marker, if it failed too.
        marker: Option<FileError>,
    },
    /// The marker path has no directory part or no file name.
    #[error("{}: not the path of a file in a directory", .path.display())]
    MarkerPath {
        /// The path that was given.
        path: PathBuf,
    },
}

/// Why the arming step could not reach a decision it could carry out. The
/// gate is closed in every case.
#[derive(Debug, Error)]
pub enum ArmError {
    /// The state store could not be opened or locked.
    #[error("state store: {0}")]
    Store(#[from] StoreError),
    /// The flag file or its directory could not be written or removed.
    #[error("flag file: {0}")]
    Flag(#[from] FileError),
    /// The first boot could not be recorded as done.
    #[error("recording the first boot as done: {0}")]
    Done(#[from] DoneError),
    /// The gate found the account complete but no state is left to close.
    #[error("the account is complete but there is no state to close")]
    NoStateToClose,
}

/// Why a list of choices could not be built. The text of every variant is safe
/// for the journal: it names a file, a program or a limit, and never the layout
/// that was asked for nor any line of an output.
#[derive(Debug, Error)]
pub enum CatalogError {
    /// The variants of a layout were asked for and the system does not list
    /// that layout.
    #[error("the keyboard layout is not one the system lists")]
    UnknownLayout,
    /// A file the list comes from could not be read, is too large or is not
    /// text.
    #[error(transparent)]
    File(#[from] FileError),
    /// A program did not give an answer.
    #[error(transparent)]
    Process(#[from] ProcessError),
    /// A program ended with an exit code the engine does not accept.
    #[error("{} exited with code {code}", .program.name())]
    ProgramFailed {
        /// The program that was run.
        program: Program,
        /// Its exit code.
        code: i32,
    },
    /// A source holds more than `limit` entries: lines read, or choices left
    /// once the ones that break their rule are dropped. A list is never cut.
    #[error("more than {limit} entries")]
    TooMany {
        /// The most entries accepted.
        limit: usize,
    },
}

/// Why the descriptor systemd hands to the engine is not the socket the
/// engine serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ListenerFault {
    /// The descriptor is not a socket: a terminal, a file or a pipe.
    #[error("it is not a socket")]
    NotASocket,
    /// The socket is not a stream socket.
    #[error("it is not a stream socket")]
    NotAStream,
    /// The socket does not listen: it is a connected one, or not yet
    /// listening.
    #[error("it is not listening")]
    NotListening,
    /// The socket is not bound to a filesystem path: it belongs to another
    /// address family, is unnamed or has an abstract name.
    #[error("it is not bound to a filesystem path")]
    NotAUnixPath,
    /// The socket is bound to another path than the engine's.
    #[error("it is bound to another path")]
    OtherPath,
}

/// Why the socket server cannot start or has to stop. None of them holds a
/// request or a secret.
#[derive(Debug, Error)]
pub enum ServerError {
    /// The greeter account does not exist, or the lookup does not name it
    /// exactly once. The server never serves without it: the peer check has
    /// nothing to compare with.
    #[error("the greeter account was not found")]
    NoGreeter,
    /// The greeter account could not be looked up.
    #[error("the greeter account could not be looked up: {0}")]
    GreeterLookup(#[from] AccountsError),
    /// Standard input is not the listening socket the engine's unit passes.
    #[error("standard input is not the engine's socket: {reason}")]
    NotTheSocket {
        /// What is wrong with the descriptor.
        reason: ListenerFault,
    },
    /// The listening socket could not be duplicated, woken or accepted on.
    #[error("the listening socket failed: {source}")]
    Listener {
        /// The error the system reported.
        source: io::Error,
    },
    /// The thread that accepts connections could not be started.
    #[error("the thread that accepts connections could not start: {source}")]
    Thread {
        /// The error the system reported.
        source: io::Error,
    },
}

/// Why a setting could not be applied. It holds no value of the request and
/// no output of a program.
#[derive(Debug, Error)]
pub enum ApplyError {
    /// The phase does not allow `apply`.
    #[error(transparent)]
    Transition(#[from] TransitionError),
    /// The state store could not be locked, read or written.
    #[error("state store: {0}")]
    Store(#[from] StoreError),
    /// The value is not one the system lists.
    #[error("the value is not one the system lists")]
    NotListed,
    /// The system's list could not be built.
    #[error("catalog: {0}")]
    Catalog(#[from] CatalogError),
    /// A file could not be read or written.
    #[error(transparent)]
    File(#[from] FileError),
    /// A program could not be run.
    #[error(transparent)]
    Process(#[from] ProcessError),
    /// A program ended with an exit code the engine does not accept.
    #[error("{} exited with code {code}", .program.name())]
    ProgramFailed {
        /// The program that was run.
        program: Program,
        /// Its exit code.
        code: i32,
    },
}

/// Why the first boot could not be closed.
#[derive(Debug, Error)]
pub enum FinishError {
    /// The state store could not be locked or read.
    #[error("state store: {0}")]
    Store(#[from] StoreError),
    /// The state does not allow finishing, or the records could not be
    /// written.
    #[error(transparent)]
    Done(#[from] DoneError),
}

/// Why the account could not be created or its password could not be set. It
/// holds no name, no password and no output of a program: a failure names a
/// program and its exit code.
#[derive(Debug, Error)]
pub enum AccountError {
    /// The phase does not allow the operation.
    #[error(transparent)]
    Transition(#[from] TransitionError),
    /// The state store could not be locked, read or written.
    #[error("state store: {0}")]
    Store(#[from] StoreError),
    /// The list of the human accounts could not be established.
    #[error("accounts: {0}")]
    Accounts(#[from] AccountsError),
    /// A file could not be read or is not trusted.
    #[error(transparent)]
    File(#[from] FileError),
    /// A program could not be run.
    #[error(transparent)]
    Process(#[from] ProcessError),
    /// A program ended with an exit code the engine does not accept.
    #[error("{} exited with code {code}", .program.name())]
    ProgramFailed {
        /// The program that was run.
        program: Program,
        /// Its exit code.
        code: i32,
    },
    /// A human account is already on the machine.
    #[error("an account already exists")]
    AccountsExist,
    /// The account name is already used by an account or a group.
    #[error("the account name is taken")]
    NameTaken,
    /// The account the state names is not on the machine as the state says,
    /// and the state is back to fresh.
    #[error("the account is not there as the state says, and the state is back to fresh")]
    Reset,
    /// The accounts on the machine are not in a shape the engine can go on
    /// from, and nothing was touched.
    #[error("the accounts are not in a shape the engine can continue from")]
    UnexpectedShape,
    /// The password quality check refused the password; the phase is kept and
    /// another password may be sent.
    #[error("the password quality check refused the password")]
    PasswordRejected,
    /// The login did not accept the new password, so the account is removed.
    /// When the removal fails the state keeps its phase and the boot-time
    /// check decides.
    #[error("the login did not accept the new password and the account was removed")]
    LoginRefused,
    /// PAM could not do what it was asked.
    #[error("PAM: {0}")]
    Pam(#[from] PamError),
}

/// Why changing the disk passphrase did not work. It holds no passphrase, no
/// device, no line of the table of the encrypted devices and no output of a
/// program: a failure names a program and its exit code, or a fixed reason.
#[derive(Debug, Error)]
pub enum DiskError {
    /// The phase does not allow the operation.
    #[error(transparent)]
    Transition(#[from] TransitionError),
    /// The state store could not be locked, read or written. The text names
    /// no path; the cause is the error's source.
    #[error("the state store could not be used")]
    Store(#[from] StoreError),
    /// A file of the disk set-up (the table of the encrypted devices, the key
    /// directory, the configuration of the initramfs images) could not be read,
    /// trusted or removed. The text names no path; the cause is the error's
    /// source.
    #[error("a file of the disk set-up could not be used")]
    File(#[from] FileError),
    /// A program could not be run.
    #[error(transparent)]
    Process(#[from] ProcessError),
    /// The initramfs could not be made ready for the new passphrase: it must
    /// carry the console keymap and list no temporary key. The text names no
    /// path; the cause is the error's source.
    #[error("the initramfs could not be made ready for the new passphrase")]
    Initramfs(#[from] InitramfsError),
    /// A program ended with an exit code the engine does not accept.
    #[error("{} exited with code {code}", .program.name())]
    ProgramFailed {
        /// The program that was run.
        program: Program,
        /// Its exit code.
        code: i32,
    },
    /// The disk set-up is not one the engine manages; nothing was changed.
    #[error("the disk set-up is not supported: {0}")]
    Unsupported(Unsupported),
    /// The old passphrase opens no device, or not every device that is
    /// opened by a passphrase; nothing was changed.
    #[error("the passphrase does not open the encrypted devices")]
    WrongPassphrase,
    /// A device has no free keyslot for the new passphrase; nothing was
    /// changed.
    #[error("an encrypted device has no free keyslot")]
    NoKeyslot,
    /// The old and the new passphrase are the same; nothing was changed.
    #[error("the new passphrase is the old one")]
    Unchanged,
    /// The old passphrase, or the temporary key, still opens a device after its
    /// keyslots were removed as many times as the engine allows. The new
    /// passphrase was proven on the device, so it can still be opened.
    #[error("the old passphrase still opens an encrypted device")]
    StillOpens,
}

/// What about the disk set-up the engine does not manage. It is a fixed
/// reason and never a value of the machine: not a device, not a line of the
/// table of the encrypted devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unsupported {
    /// A line of the table of the encrypted devices is malformed.
    Crypttab,
    /// A device is named in a form the engine does not accept.
    Device,
    /// A key is named in a form the engine does not accept.
    KeyFile,
    /// A device has no LUKS2 metadata the engine can read.
    Metadata,
    /// A device could not be examined to tell whether it is a LUKS device.
    Examination,
    /// Two entries of the table name the same device.
    Duplicate,
    /// The table names more encrypted devices than the engine manages.
    TooManyDevices,
    /// The key file of a device does not open it.
    KeyFileDoesNotOpen,
}

impl Unsupported {
    /// Every reason, in declaration order.
    pub const ALL: [Unsupported; 8] = [
        Unsupported::Crypttab,
        Unsupported::Device,
        Unsupported::KeyFile,
        Unsupported::Metadata,
        Unsupported::Examination,
        Unsupported::Duplicate,
        Unsupported::TooManyDevices,
        Unsupported::KeyFileDoesNotOpen,
    ];

    /// The words of the reason, in kebab case.
    pub const fn name(self) -> &'static str {
        match self {
            Unsupported::Crypttab => "crypttab",
            Unsupported::Device => "device",
            Unsupported::KeyFile => "key-file",
            Unsupported::Metadata => "metadata",
            Unsupported::Examination => "examination",
            Unsupported::Duplicate => "duplicate",
            Unsupported::TooManyDevices => "too-many-devices",
            Unsupported::KeyFileDoesNotOpen => "key-file-does-not-open",
        }
    }
}

impl fmt::Display for Unsupported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Why the initramfs could not be made to carry the console keymap and to hold
/// none of the temporary keys. It holds no keymap, no path, no key file name and
/// no output of a program: a failure names a program and its exit code, or a
/// fixed reason.
#[derive(Debug, Error)]
pub enum InitramfsError {
    /// A file or directory could not be read, trusted, synced or renamed. The
    /// text names no path; the cause is the error's source.
    #[error("a file of the initramfs could not be used")]
    File(#[from] FileError),
    /// A program could not be run.
    #[error(transparent)]
    Process(#[from] ProcessError),
    /// `dracut` ended with an exit code the engine does not accept. A
    /// `lsinitrd` that fails never gives this error: it means that an image is
    /// stale, or that a new image is not verified.
    #[error("{} exited with code {code}", .program.name())]
    ProgramFailed {
        /// The program that was run.
        program: Program,
        /// Its exit code.
        code: i32,
    },
    /// The initramfs cannot be checked or rebuilt; the live images were not
    /// changed.
    #[error("the initramfs cannot be checked: {0}")]
    Unsupported(Fault),
    /// An image of the boot partition still lists a temporary key file after the
    /// images were rebuilt without it, or is one the engine cannot rebuild. The
    /// text names neither the image nor the key file.
    #[error("an initramfs image still holds a temporary key")]
    KeyStillInImage,
}

/// What about the initramfs the engine cannot work with. It is a fixed reason
/// and never a value of the machine: not a keymap, not a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// A keyboard setting of the console file (the keymap, the X layout, variant,
    /// model or options) is not a plain value.
    Keymap,
    /// No installed kernel is of the kernel package the engine must keep an
    /// image for: the one of the main image.
    NoKernel,
    /// Several installed kernels are of one kernel package the engine keeps an
    /// image for, or too many kernels are installed to tell.
    AmbiguousKernel,
    /// The main initramfs image does not exist.
    MissingImage,
    /// An initramfs image, or a file that is to become one, is not a regular
    /// file.
    NotRegular,
    /// A new image does not hold the module that opens an encrypted disk.
    ModuleMissing,
    /// A new image does not carry the keyboard settings of the console file, or
    /// they could not be read.
    KeymapMismatch,
    /// A key file name is not a plain name that ends with `.key`.
    KeyName,
    /// The list of the files of an image could not be read in full, so nothing
    /// shows that it holds no temporary key.
    ListingUnreadable,
    /// The boot partition has more images than the engine checks, besides the
    /// ones it keeps.
    TooManyImages,
    /// `dracut` or `lsinitrd` is not installed: the package lists them as an
    /// optional dependency, which every machine the ISO installs has.
    NoDracut,
}

impl Fault {
    /// Every reason, in declaration order.
    pub const ALL: [Fault; 11] = [
        Fault::Keymap,
        Fault::NoKernel,
        Fault::AmbiguousKernel,
        Fault::MissingImage,
        Fault::NotRegular,
        Fault::ModuleMissing,
        Fault::KeymapMismatch,
        Fault::KeyName,
        Fault::ListingUnreadable,
        Fault::TooManyImages,
        Fault::NoDracut,
    ];

    /// The words of the reason, in kebab case.
    pub const fn name(self) -> &'static str {
        match self {
            Fault::Keymap => "keymap",
            Fault::NoKernel => "no-kernel",
            Fault::AmbiguousKernel => "ambiguous-kernel",
            Fault::MissingImage => "missing-image",
            Fault::NotRegular => "not-regular",
            Fault::ModuleMissing => "module-missing",
            Fault::KeymapMismatch => "keymap-mismatch",
            Fault::KeyName => "key-name",
            Fault::ListingUnreadable => "listing-unreadable",
            Fault::TooManyImages => "too-many-images",
            Fault::NoDracut => "no-dracut",
        }
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Why the initramfs images could not be kept in step with the console file
/// after the first boot. Like [`InitramfsError`], no text holds a keymap, a
/// path, a key file name or the output of a program: a file that cannot be
/// used is described by the system's reason or by the rule it broke, never by
/// its path. The command prints the text of the error and nothing of its
/// sources.
#[derive(Debug, Error)]
pub enum SyncError {
    /// The done marker or the arming flag could not be looked at.
    #[error("the first-boot marker or the arming flag could not be looked at: {}", .0.cause())]
    Gate(FileError),
    /// The directory of the lock is not one the engine may trust, or could not
    /// be made.
    #[error("the lock directory of the initramfs cannot be used: {}", .0.cause())]
    LockDir(FileError),
    /// The lock could not be taken.
    #[error("the lock of the initramfs could not be taken: {0}")]
    Lock(io::Error),
    /// The marker of an update that did not end could not be written or
    /// removed.
    #[error("the marker of an unfinished initramfs update cannot be kept: {}", .0.cause())]
    Marker(FileError),
    /// The images could not be checked or rebuilt.
    #[error(transparent)]
    Initramfs(#[from] InitramfsError),
    /// The console file changed again during the rebuild that followed a first
    /// change: the images may not carry it.
    #[error("the keyboard changed again while the initramfs images were rebuilt")]
    Changed,
}

/// Why the resume offset of the hibernation file could not be brought into the
/// boot entries and to the kernel. No text holds a line of a configuration file
/// or the output of a program: a failure names a path of the engine's own, a
/// program and its exit code, or a fixed reason.
#[derive(Debug, Error)]
pub enum ResumeOffsetError {
    /// A file could not be read, checked, written, renamed or flushed.
    #[error(transparent)]
    File(#[from] FileError),
    /// A program could not be run.
    #[error(transparent)]
    Process(#[from] ProcessError),
    /// A program ended with an exit code the engine does not accept.
    #[error("{} exited with code {code}", .program.name())]
    ProgramFailed {
        /// The program that was run.
        program: Program,
        /// Its exit code.
        code: i32,
    },
    /// What `btrfs` printed is not the digits of an offset, so nothing was
    /// written.
    #[error("the resume offset of the hibernation file is not a plain number")]
    BadOffset,
    /// No rEFInd configuration is where the installer writes it.
    #[error("no rEFInd configuration was found on the boot partition or on the ESP")]
    NoConfig,
    /// A rEFInd configuration is on the boot partition and another on the ESP:
    /// which one starts the machine is not known, so neither is changed.
    #[error("a rEFInd configuration was found on the boot partition and on the ESP")]
    AmbiguousConfig,
    /// A configuration file does not hold the entries the way the installer
    /// writes them, so none was changed.
    #[error("{}: {source}", .path.display())]
    Entries {
        /// The configuration file that was refused.
        path: PathBuf,
        /// What is wrong in it.
        source: EntryError,
    },
}

/// What is wrong with the boot entries of a rEFInd configuration. Each reason
/// names the entry by its fixed title and nothing of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum EntryError {
    /// There is no entry titled `Hyprnux`.
    #[error("there is no entry titled \"Hyprnux\"")]
    MissingMain,
    /// Two entries have the title of one the engine keeps.
    #[error("the entry \"{}\" is there twice", .0.title())]
    Duplicate(Entry),
    /// The line that opens the entry is not `menuentry "<title>" {`.
    #[error("the line that opens the entry \"{}\" is not the usual one", .0.title())]
    Malformed(Entry),
    /// The entry holds a block of its own, whose options the engine does not
    /// follow.
    #[error("the entry \"{}\" holds a block of its own", .0.title())]
    Nested(Entry),
    /// The entry is not closed.
    #[error("the entry \"{}\" is not closed", .0.title())]
    Unterminated(Entry),
    /// A line that opens an entry has no `{`, or a line that starts with `}`
    /// holds more than that: rEFInd may read where the entries begin and end
    /// otherwise than the engine does, so the engine cannot tell which entry
    /// a word belongs to.
    #[error("the entries of the file cannot be told from one another with certainty")]
    Ambiguous,
    /// The entry has more than one `resume_offset=` word.
    #[error("the entry \"{}\" has several resume_offset= words", .0.title())]
    ManyTokens(Entry),
    /// The `resume_offset=` word of the entry has no plain number after it.
    #[error("the resume_offset= word of the entry \"{}\" has no plain number", .0.title())]
    BadToken(Entry),
}

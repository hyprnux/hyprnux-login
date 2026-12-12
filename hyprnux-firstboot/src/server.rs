//! The socket server of the engine: it answers the greeter, one client at a
//! time, on the unix socket systemd hands over as standard input.
//!
//! Two threads share the work. One owns the listening socket and does nothing
//! but accept, check who is calling and either hand the connection over or turn
//! it away. The calling thread owns the engine's environment (a runner is not
//! shared between threads) and answers requests, one connection at a time. A
//! caller is only ever served when the kernel says its uid is the greeter's.
//! A connection that arrives while another is served waits a moment for the
//! slot, for the client that has just left it, and is told `busy` if it is still
//! taken after that.
//!
//! The only time the server keeps itself is that moment: an idle connection is
//! dropped by the kernel, through the read timeout of its socket.
//!
//! A request can hold a secret, so it is read into a buffer that is wiped as
//! soon as the line is parsed, and no line of a request ever reaches the
//! journal.

use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::BorrowedFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvError, SyncSender, TrySendError};
use std::sync::{Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rustix::net::{self, sockopt};
use zeroize::{Zeroize, Zeroizing};

use crate::account::{create_account, set_password};
use crate::accounts::{parse_passwd, PasswdEntry};
use crate::apply::apply;
use crate::arm::FLAG_NAME;
use crate::catalog::catalog;
use crate::collect::Env;
use crate::disk::{change_passphrase, disk_need, passphrase_pending};
use crate::error::{
    AccountError, AccountsError, ApplyError, CatalogError, DiskError, DoneError, FinishError,
    ListenerFault, ServerError, StoreError, WireError,
};
use crate::finish::finish;
use crate::pam::PamError;
use crate::prefill::load_prefill;
use crate::process::{Call, Program};
use crate::state::{Phase, State};
use crate::store::Store;
use crate::wire::{parse_request, CatalogKind, ErrorCode, Reply, Request, MAX_REQUEST_BYTES};

/// The account the greeter runs as. Its uid is the only one the server serves.
pub const GREETER_USER: &str = "hyprnux-greeter";
/// The file name of the socket, in the directory of the engine's run files.
pub const SOCKET_NAME: &str = "wizard.sock";
/// How long a connection may stay silent before the server drops it, without
/// a reply.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// How long the write of one reply may block on a client that does not read.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the `busy` line to a client that is turned away may block. The
/// thread that accepts writes it, so it must not wait long.
pub const BUSY_WRITE_TIMEOUT: Duration = Duration::from_secs(1);
/// How long a second client waits for the slot before it is told `busy`. The
/// greeter closes a connection and opens the next at once, and the serving
/// thread frees the slot only after it has seen the end of the first one: a
/// client that is not a second one but the next one must not be turned away for
/// that gap. A client that is really a second one is refused after this.
pub const SLOT_GRACE: Duration = Duration::from_millis(500);
/// How long `getent` may take to look up the greeter account.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);
/// The exit code of `getent` when it found the entry.
const GETENT_OK: i32 = 0;
/// The exit code of `getent` when the key is not in the database.
const GETENT_NOT_FOUND: i32 = 2;
/// The most bytes one read from a client's socket asks for.
const CHUNK_BYTES: usize = 1024;
/// The size of the buffer a request line is read into, in bytes: the longest
/// line the engine accepts, plus one read. Nothing a client sends is held in
/// more than this.
const BUFFER_BYTES: usize = MAX_REQUEST_BYTES + CHUNK_BYTES;
/// The most events that wait for the serving thread. A note that finds the
/// queue full is dropped: it only reports a connection that was refused.
const EVENT_QUEUE_LEN: usize = 64;
/// The name of the thread that accepts connections.
const ACCEPTOR_THREAD: &str = "firstboot-accept";
/// The name of `create_account` in the journal notes.
const CREATE_ACCOUNT: &str = "create_account";
/// The name of `change_passphrase` in the journal notes.
const CHANGE_PASSPHRASE: &str = "change_passphrase";
/// The name of `set_password` in the journal notes.
const SET_PASSWORD: &str = "set_password";

/// The time limits of a connection. The kernel enforces both on the socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// How long a connection may stay silent before it is dropped.
    pub idle: Duration,
    /// How long the write of one reply may block.
    pub write: Duration,
}

impl Limits {
    /// The limits of the running system.
    pub const SYSTEM: Limits = Limits {
        idle: IDLE_TIMEOUT,
        write: WRITE_TIMEOUT,
    };
}

/// The uid of the greeter account, the only caller the server serves. The
/// server does not start without it: with no uid to compare with, any caller
/// would have to be refused or accepted blindly.
pub fn greeter_uid(env: &Env<'_>) -> Result<u32, ServerError> {
    let entries = look_up_greeter(env)?;
    match entries.as_slice() {
        [entry] if entry.name == GREETER_USER => Ok(entry.uid),
        _ => Err(ServerError::NoGreeter),
    }
}

/// The entries `getent` lists for the greeter account: none when the account
/// does not exist.
fn look_up_greeter(env: &Env<'_>) -> Result<Vec<PasswdEntry>, AccountsError> {
    let call = Call::new(Program::Getent)
        .arg("passwd")
        .arg(GREETER_USER)
        .timeout(LOOKUP_TIMEOUT);
    let output = env.runner.run(&call)?;
    match output.code {
        GETENT_OK => Ok(parse_passwd(&output.stdout)?),
        GETENT_NOT_FOUND => Ok(Vec::new()),
        code => Err(AccountsError::ProgramFailed {
            program: call.program(),
            code,
        }),
    }
}

/// The listening socket systemd passes as standard input (`StandardInput=socket`
/// with `Accept=no`), after checking that it is the engine's socket. A binary
/// started by hand, with a terminal or a pipe as standard input, is refused.
pub fn inherited_listener(env: &Env<'_>) -> Result<UnixListener, ServerError> {
    let expected = env.paths.run_dir.join(SOCKET_NAME);
    let stdin = rustix::stdio::stdin();
    check_listener(stdin, &expected)?;
    let inherited = stdin
        .try_clone_to_owned()
        .map_err(|source| ServerError::Listener { source })?;
    Ok(UnixListener::from(inherited))
}

/// Checks that `fd` is a listening stream socket bound to the path `expected`.
fn check_listener(fd: BorrowedFd<'_>, expected: &Path) -> Result<(), ServerError> {
    let refused = |reason| ServerError::NotTheSocket { reason };
    // The system answers a descriptor that is not a socket with an error; what
    // kind it is has no use beyond the refusal.
    let kind = sockopt::socket_type(fd).map_err(|_| refused(ListenerFault::NotASocket))?;
    if kind != net::SocketType::STREAM {
        return Err(refused(ListenerFault::NotAStream));
    }
    let listening =
        sockopt::socket_acceptconn(fd).map_err(|_| refused(ListenerFault::NotASocket))?;
    if !listening {
        return Err(refused(ListenerFault::NotListening));
    }
    // The address is read through a duplicate held by the standard library,
    // which also checks the address family. The lower-level reader asserts that
    // a path is NUL-terminated and would panic on a descriptor built to break it.
    let probe = UnixListener::from(
        fd.try_clone_to_owned()
            .map_err(|source| ServerError::Listener { source })?,
    );
    let address = probe
        .local_addr()
        .map_err(|_| refused(ListenerFault::NotAUnixPath))?;
    match address.as_pathname() {
        Some(path) if path == expected => Ok(()),
        Some(_) => Err(refused(ListenerFault::OtherPath)),
        None => Err(refused(ListenerFault::NotAUnixPath)),
    }
}

/// Serves the greeter on `listener` until accepting fails for good. Only the
/// connections of `greeter_uid` are served. `journal` receives the lines the
/// engine logs: never a request, never a secret.
pub fn serve(
    env: &Env<'_>,
    store: &Store,
    listener: UnixListener,
    greeter_uid: u32,
    limits: Limits,
    journal: &mut dyn FnMut(&str),
) -> Result<(), ServerError> {
    run(
        listener,
        greeter_uid,
        SLOT_GRACE,
        &mut |stream: &UnixStream, journal: &mut dyn FnMut(&str)| {
            serve_connection(env, store, stream, limits, journal)
        },
        journal,
    )
}

/// What the thread that accepts tells the serving thread.
#[derive(Debug)]
enum Event {
    /// A connection from the greeter that took the one slot. The serving
    /// thread answers it and then frees the slot.
    Connection(UnixStream),
    /// A line for the journal.
    Note(String),
    /// Accepting failed for good; the accepting thread has ended.
    Failed(io::Error),
}

/// How the loop of the serving thread ended without an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    /// A connection asked the server to stop.
    Stopped,
    /// The accepting thread ended and left nothing more to handle.
    NoMoreEvents,
}

/// What the serving thread does for one connection: it answers on the stream,
/// writes to the journal it is given, and says whether to go on.
type Handler<'a> = dyn FnMut(&UnixStream, &mut dyn FnMut(&str)) -> Flow + 'a;

/// Runs the accepting thread and the serving loop. `handler` serves each
/// connection that the accepting thread hands over; a second client waits up to
/// `grace` for the slot.
fn run(
    listener: UnixListener,
    greeter_uid: u32,
    grace: Duration,
    handler: &mut Handler<'_>,
    journal: &mut dyn FnMut(&str),
) -> Result<(), ServerError> {
    // A second handle on the socket: shutting it down is how a blocked `accept`
    // is woken, and the accepting thread owns the first one.
    let waker = listener
        .try_clone()
        .map_err(|source| ServerError::Listener { source })?;
    let slot = Slot::new();
    let (sender, events) = mpsc::sync_channel(EVENT_QUEUE_LEN);
    thread::scope(|scope| -> Result<(), ServerError> {
        let listener = &listener;
        let slot = &slot;
        thread::Builder::new()
            .name(ACCEPTOR_THREAD.to_owned())
            .spawn_scoped(scope, move || {
                accept_loop(listener, greeter_uid, slot, grace, sender);
            })
            .map_err(|source| ServerError::Thread { source })?;
        // An error here comes with the end of the accepting thread, so the
        // scope does not wait on it.
        let ended = drain_events(events, slot, handler, journal)?;
        if ended == Ended::Stopped {
            // The accepting thread is blocked in `accept`: the scope waits for
            // it, so it has to be woken.
            wake_acceptor(&waker)?;
        }
        Ok(())
    })
}

/// Accepts connections until accepting fails or the serving thread is gone.
/// A caller that is not the greeter is closed with no reply; the first client
/// takes the slot and goes to the serving thread; a second one waits up to
/// `grace` for the slot and is told `busy` if it is still taken.
fn accept_loop(
    listener: &UnixListener,
    greeter_uid: u32,
    slot: &Slot,
    grace: Duration,
    events: SyncSender<Event>,
) {
    loop {
        let stream = match listener.accept() {
            Ok((stream, _address)) => stream,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                // The serving thread may have ended already, which is how this
                // thread comes to be woken; then nobody wants the error.
                let _ = events.send(Event::Failed(error));
                return;
            }
        };
        match peer_uid(&stream) {
            Ok(uid) if uid == greeter_uid => {}
            // The stream is closed when it goes out of scope: no reply.
            Ok(uid) => {
                if !note(&events, format!("refused a connection from uid {uid}")) {
                    return;
                }
                continue;
            }
            Err(error) => {
                let text =
                    format!("refused a connection whose caller could not be identified: {error}");
                if !note(&events, text) {
                    return;
                }
                continue;
            }
        }
        match slot.take(grace) {
            Taking::Free => {}
            Taking::Waited(waited) => {
                let text = format!(
                    "a second connection waited {} ms for the slot and was served",
                    waited.as_millis()
                );
                if !note(&events, text) {
                    return;
                }
            }
            Taking::Refused => {
                turn_away(&stream);
                let text = format!(
                    "told a second connection busy: the slot was still taken after {} ms",
                    grace.as_millis()
                );
                if !note(&events, text) {
                    return;
                }
                continue;
            }
        }
        if events.send(Event::Connection(stream)).is_err() {
            return;
        }
    }
}

/// The one place a client is served in. The accepting thread takes it for a
/// connection and the serving thread frees it after the connection.
struct Slot {
    /// Whether a connection holds the slot.
    taken: Mutex<bool>,
    /// Signalled when the slot is freed.
    freed: Condvar,
}

/// How taking the slot went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Taking {
    /// The slot was free.
    Free,
    /// The slot was taken, then freed within the grace: the time the caller
    /// waited.
    Waited(Duration),
    /// The slot was still taken when the grace ran out.
    Refused,
}

impl Slot {
    const fn new() -> Slot {
        Slot {
            taken: Mutex::new(false),
            freed: Condvar::new(),
        }
    }

    /// Takes the slot, waiting up to `grace` for the connection that holds it to
    /// free it.
    fn take(&self, grace: Duration) -> Taking {
        // The lock guards a flag that no panic can leave half written.
        let mut taken = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        if !*taken {
            *taken = true;
            return Taking::Free;
        }
        let since = Instant::now();
        let (mut taken, _) = self
            .freed
            .wait_timeout_while(taken, grace, |taken| *taken)
            .unwrap_or_else(PoisonError::into_inner);
        if *taken {
            Taking::Refused
        } else {
            *taken = true;
            Taking::Waited(since.elapsed())
        }
    }

    /// Frees the slot and wakes the client that waits for it.
    fn free(&self) {
        *self.taken.lock().unwrap_or_else(PoisonError::into_inner) = false;
        self.freed.notify_one();
    }
}

/// Queues a line for the journal. A full queue drops it. The result is `false`
/// when the serving thread is gone.
fn note(events: &SyncSender<Event>, text: String) -> bool {
    !matches!(
        events.try_send(Event::Note(text)),
        Err(TrySendError::Disconnected(_))
    )
}

/// The uid of the process at the other end of `stream`, as the kernel
/// recorded it when the connection was made.
fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
    Ok(sockopt::socket_peercred(stream)?.uid.as_raw())
}

/// Tells a client that another one is being served. The connection is closed
/// when `stream` is dropped.
fn turn_away(mut stream: &UnixStream) {
    // The client is turned away whatever happens: a time limit that cannot be
    // set means no write, so this thread cannot block, and a line that cannot
    // be written leaves nobody to report to.
    if stream.set_write_timeout(Some(BUSY_WRITE_TIMEOUT)).is_ok() {
        let _ = stream.write_all(Reply::Error(ErrorCode::Busy).to_line().as_bytes());
    }
}

/// Handles the events of the accepting thread, in the order they came, until
/// one ends the loop. The receiver is dropped when the loop ends, so a send of
/// the accepting thread that is blocked on a full queue fails instead of
/// waiting for a loop that is over.
fn drain_events(
    events: Receiver<Event>,
    slot: &Slot,
    handler: &mut Handler<'_>,
    journal: &mut dyn FnMut(&str),
) -> Result<Ended, ServerError> {
    loop {
        match events.recv() {
            Ok(Event::Connection(stream)) => match handler(&stream, journal) {
                Flow::Continue => {
                    // The slot is freed before the stream is closed: a client
                    // that sees the end of its connection and comes back at
                    // once finds the slot free.
                    slot.free();
                    drop(stream);
                }
                // The slot stays taken: nobody else is served once the server
                // is on its way out.
                Flow::Stop => return Ok(Ended::Stopped),
            },
            Ok(Event::Note(text)) => journal(&text),
            Ok(Event::Failed(source)) => return Err(ServerError::Listener { source }),
            Err(RecvError) => return Ok(Ended::NoMoreEvents),
        }
    }
}

/// Makes a blocked `accept` on the socket fail, so the thread that accepts
/// ends. A shut-down listening socket fails `accept` with `EINVAL` and refuses
/// new connections.
fn wake_acceptor(listener: &UnixListener) -> Result<(), ServerError> {
    net::shutdown(listener, net::Shutdown::Both).map_err(|errno| ServerError::Listener {
        source: errno.into(),
    })
}

/// What the serving thread does after a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    /// Wait for the next connection.
    Continue,
    /// End the server.
    Stop,
}

/// Serves one client: any number of requests, one reply each, until it closes
/// the connection, stays idle, breaks the protocol beyond repair or fails to
/// read its replies.
fn serve_connection(
    env: &Env<'_>,
    store: &Store,
    stream: &UnixStream,
    limits: Limits,
    journal: &mut dyn FnMut(&str),
) -> Flow {
    let limited = stream
        .set_read_timeout(Some(limits.idle))
        .and_then(|()| stream.set_write_timeout(Some(limits.write)));
    if let Err(error) = limited {
        journal(&format!(
            "the time limits of a connection could not be set: {error}"
        ));
        return Flow::Continue;
    }
    let mut reader = LineReader::new(stream);
    loop {
        let parsed = match reader.next_line() {
            Ok(Some(line)) => parse_request(line),
            // The client closed its end. A partial last line is dropped.
            Ok(None) => return Flow::Continue,
            // The line cannot be skipped to the next one: the connection is
            // over once the client knows why.
            Err(LineFault::TooLong) => {
                send(stream, &Reply::Error(ErrorCode::InvalidRequest), journal);
                return Flow::Continue;
            }
            Err(LineFault::Io(error)) => {
                report_read_failure(&error, journal);
                return Flow::Continue;
            }
        };
        reader.finish_line();
        let request = match parsed {
            Ok(request) => request,
            Err(error) => {
                let reply = Reply::Error(ErrorCode::from(&error));
                // A size violation ends the connection; any other bad request
                // leaves the next line readable.
                if !send(stream, &reply, journal) || error == WireError::TooLarge {
                    return Flow::Continue;
                }
                continue;
            }
        };
        let answered = answer(env, store, &request);
        // The request can hold a secret: it is wiped before the reply is sent.
        drop(request);
        for line in &answered.notes {
            journal(line.as_str());
        }
        if !send(stream, &answered.reply, journal) {
            return Flow::Continue;
        }
        if answered.stop {
            return Flow::Stop;
        }
    }
}

/// Writes the reply and a newline to the client. The result is `false` when it
/// could not be written; the journal then says so.
fn send(mut stream: &UnixStream, reply: &Reply, journal: &mut dyn FnMut(&str)) -> bool {
    match stream.write_all(reply.to_line().as_bytes()) {
        Ok(()) => true,
        Err(error) => {
            journal(&format!("a reply could not be sent: {error}"));
            false
        }
    }
}

/// Reports why reading from a client stopped. An idle client is the ordinary
/// case.
fn report_read_failure(error: &io::Error, journal: &mut dyn FnMut(&str)) {
    match error.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => {
            journal("dropped a connection that stayed idle");
        }
        _ => journal(&format!("a connection could not be read: {error}")),
    }
}

/// Why no line could be read.
#[derive(Debug)]
enum LineFault {
    /// A line is longer than [`MAX_REQUEST_BYTES`].
    TooLong,
    /// Reading failed. A read timeout is one of the reasons.
    Io(io::Error),
}

/// Reads newline-ended lines from a source into one fixed buffer that is wiped
/// as the lines are consumed and when the reader is dropped. A buffered reader
/// of the standard library would leave copies of a password in memory that is
/// freed without being wiped.
///
/// The buffer never grows: it holds at most [`MAX_REQUEST_BYTES`] bytes of an
/// unfinished line and one read of [`CHUNK_BYTES`]. Every byte outside the
/// unread part is zero.
struct LineReader<R: Read> {
    source: R,
    /// The buffer, allocated once at [`BUFFER_BYTES`] and never resized.
    buffer: Zeroizing<Vec<u8>>,
    /// The index of the first byte not yet consumed.
    start: usize,
    /// The index after the last byte received.
    end: usize,
    /// The bytes of the line the last call returned, newline included. They
    /// are still in the buffer until [`LineReader::finish_line`].
    taken: usize,
}

impl<R: Read> LineReader<R> {
    fn new(source: R) -> LineReader<R> {
        LineReader {
            source,
            buffer: Zeroizing::new(vec![0; BUFFER_BYTES]),
            start: 0,
            end: 0,
            taken: 0,
        }
    }

    /// The next line, without its newline. `None` means the source ended; a
    /// last line that has no newline is dropped. The line stays in the buffer
    /// until the next call, or until [`LineReader::finish_line`] wipes it.
    fn next_line(&mut self) -> Result<Option<&[u8]>, LineFault> {
        self.finish_line();
        loop {
            let newline = self.buffer[self.start..self.end]
                .iter()
                .position(|byte| *byte == b'\n');
            match newline {
                Some(length) if length > MAX_REQUEST_BYTES => return Err(LineFault::TooLong),
                Some(length) => {
                    self.taken = length + 1;
                    return Ok(Some(&self.buffer[self.start..self.start + length]));
                }
                None if self.end - self.start > MAX_REQUEST_BYTES => {
                    return Err(LineFault::TooLong);
                }
                None => {}
            }
            if self.fill()? == 0 {
                return Ok(None);
            }
        }
    }

    /// Wipes the line the last call returned and moves past it.
    fn finish_line(&mut self) {
        if self.taken > 0 {
            self.buffer[self.start..self.start + self.taken].zeroize();
            self.start += self.taken;
            self.taken = 0;
        }
        if self.start == self.end {
            self.start = 0;
            self.end = 0;
        }
    }

    /// Reads at most one chunk after the unread bytes. The result is the
    /// number of bytes received; 0 means the source ended.
    fn fill(&mut self) -> Result<usize, LineFault> {
        if self.start > 0 {
            // Moves the unread bytes to the front so a whole chunk fits, and
            // wipes the copies the move leaves behind.
            let unread = self.end - self.start;
            self.buffer.copy_within(self.start..self.end, 0);
            self.buffer[unread..self.end].zeroize();
            self.start = 0;
            self.end = unread;
        }
        let want = (self.buffer.len() - self.end).min(CHUNK_BYTES);
        loop {
            match self
                .source
                .read(&mut self.buffer[self.end..self.end + want])
            {
                Ok(received) => {
                    self.end += received;
                    return Ok(received);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(LineFault::Io(error)),
            }
        }
    }
}

/// What the engine decided about one request.
pub(crate) struct Answered {
    /// The reply to send.
    pub(crate) reply: Reply,
    /// Lines for the journal: never a request value, never a secret.
    pub(crate) notes: Vec<String>,
    /// Whether the server ends after this reply.
    pub(crate) stop: bool,
}

impl Answered {
    /// An answer that has nothing for the journal.
    fn reply(reply: Reply) -> Answered {
        Answered {
            reply,
            notes: Vec::new(),
            stop: false,
        }
    }

    /// The `internal` error, with the reason for the journal.
    fn failure(note: String) -> Answered {
        Answered {
            reply: Reply::Error(ErrorCode::Internal),
            notes: vec![note],
            stop: false,
        }
    }
}

/// What the gate says about the machine.
enum Gate {
    /// A wizard may run, and the machine is in this state.
    Open(State),
    /// No wizard may run; the note says why when the gate could not be read.
    Closed(Option<String>),
    /// The state could not be read; the note says why.
    Broken(String),
}

/// Answers one request. The gate comes first: with the flag file gone or the
/// state done, every operation, `status` included, is `already-configured`.
/// Then the phase decides whether the operation is allowed at all.
///
/// The console front end calls it directly: it is the one entry for a request,
/// whoever sent it.
pub(crate) fn answer(env: &Env<'_>, store: &Store, request: &Request) -> Answered {
    let state = match gate(env, store) {
        Gate::Open(state) => state,
        Gate::Closed(note) => {
            return Answered {
                reply: Reply::Error(ErrorCode::AlreadyConfigured),
                notes: note.into_iter().collect(),
                stop: false,
            };
        }
        Gate::Broken(note) => return Answered::failure(note),
    };
    if !state.allows(request.op()) {
        return Answered::reply(Reply::Error(ErrorCode::WrongState));
    }
    // Every operation is listed and there is no catch-all arm: a request kind
    // added to the grammar does not compile until it is answered here.
    match request {
        Request::Status => status(env, store, &state),
        Request::Catalog(kind) => list(env, kind),
        // `apply` reads the state again under its lock: the table check above
        // gives the cheap `wrong-state`, and the lock closes the race.
        Request::Apply(setting) => settled(apply(env, store, setting)),
        // `finish` reads the state again under its lock for the same reason.
        Request::Finish => closed(finish(env, store)),
        // `create_account` reads the state again under its lock, as `apply`
        // does. It is refused while the passphrase of the disk is mandatory
        // (see `passphrase_pending`): the account cannot be made before the
        // temporary key is gone. That is decided from the state and the table
        // alone, with no program: a client that did not send `status` yet is
        // refused and sends it.
        Request::CreateAccount { name, full_name } => {
            if passphrase_pending(env, store.owner(), &state) {
                Answered::reply(Reply::Error(ErrorCode::WrongState))
            } else {
                account_answer(CREATE_ACCOUNT, create_account(env, store, name, full_name))
            }
        }
        // `set_password` reads the state again under its lock, as `apply`
        // does.
        Request::SetPassword { password } => {
            account_answer(SET_PASSWORD, set_password(env, store, password))
        }
        // `change_passphrase` reads the state again under its lock, as `apply`
        // does.
        Request::ChangePassphrase { old, new } => {
            disk_answer(change_passphrase(env, store, old.as_ref(), new))
        }
    }
}

/// The gate: the flag file must be a regular file, not a link, and the stored
/// state must not be done. A flag that cannot be examined closes the gate, like
/// a missing one: the wizard never runs on a doubt.
fn gate(env: &Env<'_>, store: &Store) -> Gate {
    let flag = env.paths.run_dir.join(FLAG_NAME);
    match fs::symlink_metadata(&flag) {
        Ok(meta) if meta.file_type().is_file() => {}
        Ok(_) => return Gate::Closed(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Gate::Closed(None),
        Err(error) => {
            return Gate::Closed(Some(format!(
                "the flag file could not be examined: {}: {error}",
                flag.display()
            )));
        }
    }
    let state = match store.read() {
        Ok(Some(state)) => state,
        Ok(None) => State::fresh(),
        Err(error) => return Gate::Broken(format!("state store: {error}")),
    };
    if state.phase() == Phase::Done {
        return Gate::Closed(None);
    }
    Gate::Open(state)
}

/// The answer to `status`. The install record must belong to the owner of the
/// store: the engine holds every file it reads to the one owner. The key `disk`
/// is measured (see `disk_need`) and the notes of that measure join those of the
/// record.
fn status(env: &Env<'_>, store: &Store, state: &State) -> Answered {
    let loaded = load_prefill(env, store.owner());
    let disk = disk_need(env, store, state);
    let mut notes = loaded.notes;
    notes.extend(disk.notes);
    Answered {
        reply: Reply::Status {
            phase: state.phase(),
            user: state.user().map(|user| user.as_str().to_owned()),
            applied: state.applied().iter().copied().collect(),
            prefill: loaded.prefill,
            disk: disk.need,
        },
        notes,
        stop: false,
    }
}

/// The answer to `catalog`. A layout the system does not list is a bad value;
/// every other failure is the engine's.
fn list(env: &Env<'_>, kind: &CatalogKind) -> Answered {
    match catalog(env, kind) {
        Ok(items) => Answered::reply(Reply::Catalog {
            kind: kind.clone(),
            items,
        }),
        Err(CatalogError::UnknownLayout) => Answered::reply(Reply::Error(ErrorCode::InvalidValue)),
        Err(error) => Answered::failure(format!("catalog: {error}")),
    }
}

/// The answer to `apply`. A value the system does not list is a bad value, a
/// phase that does not allow the setting is a wrong state and a store held by
/// another process is `busy`; every other failure is the engine's.
fn settled(result: Result<(), ApplyError>) -> Answered {
    match result {
        Ok(()) => Answered::reply(Reply::Ok),
        Err(ApplyError::NotListed) => Answered::reply(Reply::Error(ErrorCode::InvalidValue)),
        Err(ApplyError::Transition(_)) => Answered::reply(Reply::Error(ErrorCode::WrongState)),
        Err(ApplyError::Store(StoreError::Busy)) => Answered::reply(Reply::Error(ErrorCode::Busy)),
        Err(error) => Answered::failure(format!("apply: {error}")),
    }
}

/// The answer to `finish`. The server ends after the reply when the first boot
/// was closed, and the notes say whether the done marker could not be written
/// and which cleanups failed. A state that does not allow finishing is a wrong
/// state and a store held by another process is `busy`; every other failure is
/// the engine's, and the server goes on.
fn closed(result: Result<Vec<String>, FinishError>) -> Answered {
    match result {
        Ok(notes) => Answered {
            reply: Reply::Ok,
            notes,
            stop: true,
        },
        Err(FinishError::Done(DoneError::Transition(_))) => {
            Answered::reply(Reply::Error(ErrorCode::WrongState))
        }
        Err(FinishError::Store(StoreError::Busy)) => Answered::reply(Reply::Error(ErrorCode::Busy)),
        Err(error) => Answered::failure(format!("finish: {error}")),
    }
}

/// The answer to `create_account` and `set_password`, which share their
/// failures. A phase that does not allow the operation, or an account that is
/// gone, is a wrong state; an account that exists on the machine already is
/// `already-configured`; a store held by another process is `busy`. A PAM call
/// that did not answer in time may still be running in a thread of this
/// process, so the server ends after the reply: ending the process ends it.
/// Every other failure is the engine's, and the server goes on. A note holds
/// the operation and the error's text, never a value of the request.
fn account_answer(operation: &str, result: Result<(), AccountError>) -> Answered {
    match result {
        Ok(()) => Answered::reply(Reply::Ok),
        Err(AccountError::Transition(_) | AccountError::Reset) => {
            Answered::reply(Reply::Error(ErrorCode::WrongState))
        }
        Err(AccountError::AccountsExist) => {
            Answered::reply(Reply::Error(ErrorCode::AlreadyConfigured))
        }
        Err(AccountError::NameTaken) => Answered::reply(Reply::Error(ErrorCode::NameTaken)),
        Err(AccountError::PasswordRejected) => {
            Answered::reply(Reply::Error(ErrorCode::PasswordRejected))
        }
        Err(AccountError::Store(StoreError::Busy)) => {
            Answered::reply(Reply::Error(ErrorCode::Busy))
        }
        Err(AccountError::Pam(PamError::TimedOut)) => Answered {
            reply: Reply::Error(ErrorCode::Internal),
            notes: vec![format!(
                "{operation}: PAM did not answer in time, the engine ends"
            )],
            stop: true,
        },
        Err(error) => Answered::failure(format!("{operation}: {error}")),
    }
}

/// The answer to `change_passphrase`. A phase that does not allow the
/// operation is a wrong state, a store held by another process is `busy`, and
/// the two refusals of the disk have their own codes: no device opens with the
/// old passphrase (`wrong-passphrase`), a device has no free keyslot
/// (`no-keyslot`). An old passphrase equal to the new one is an invalid value.
/// Every other failure is the engine's (among them an initramfs that could not
/// be made to carry the console keymap, before anything was changed), and the
/// server goes on: a program that timed out was killed with its process group
/// before the runner returned, so nothing is left running. A note holds the
/// operation and the error's text, never a value of the request.
fn disk_answer(result: Result<(), DiskError>) -> Answered {
    match result {
        Ok(()) => Answered::reply(Reply::Ok),
        Err(DiskError::Transition(_)) => Answered::reply(Reply::Error(ErrorCode::WrongState)),
        Err(DiskError::Store(StoreError::Busy)) => Answered::reply(Reply::Error(ErrorCode::Busy)),
        Err(DiskError::WrongPassphrase) => {
            Answered::reply(Reply::Error(ErrorCode::WrongPassphrase))
        }
        Err(DiskError::NoKeyslot) => Answered::reply(Reply::Error(ErrorCode::NoKeyslot)),
        Err(DiskError::Unchanged) => Answered::reply(Reply::Error(ErrorCode::InvalidValue)),
        Err(error) => Answered::failure(format!("{CHANGE_PASSPHRASE}: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs::File;
    use std::net::Shutdown;
    use std::os::fd::{AsFd, OwnedFd};
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::fs::symlink;
    use std::os::unix::net::{SocketAddr, UnixDatagram};
    use std::path::PathBuf;
    use std::rc::Rc;

    use tempfile::TempDir;

    use super::*;
    use crate::collect::fixtures::{euid, set_mode, Tree};
    use crate::disk::DiskNeed;
    use crate::error::{
        Fault, FileError, InitramfsError, ProcessError, TransitionError, UnsafeReason, Unsupported,
    };
    use crate::prefill::Question;
    use crate::process::fake::{exit, FakeRunner};
    use crate::state::{DiskProbe, Op, Step};
    use crate::validate::{FullName, Hostname, Secret, UserName, ZoneName};
    use crate::wire::Apply;

    /// The longest socket path the tests bind, in bytes. A unix socket path
    /// holds 107.
    const MAX_SOCKET_PATH_BYTES: usize = 100;
    /// The send buffer a test asks for, in bytes; the kernel raises it to its
    /// own minimum.
    const SMALL_SEND_BUFFER_BYTES: usize = 4096;

    // The programs a catalog runs, as the fake runner answers them.

    /// A runner that lists three zones and two layouts, and ends every other
    /// program with `code`.
    fn listing_runner(code: i32) -> FakeRunner {
        FakeRunner::new(move |call| match (call.program(), call.args()) {
            (Program::Timedatectl, [list]) if list.as_str() == "list-timezones" => {
                exit(0, "Europe/Paris\nAfrica/Abidjan\nUTC\n")
            }
            (Program::Localectl, [list]) if list.as_str() == "list-x11-keymap-layouts" => {
                exit(0, "us\nfr\n")
            }
            _ => exit(code, ""),
        })
    }

    /// A runner that lists three zones and two layouts, and fails any other
    /// program.
    fn catalog_runner() -> FakeRunner {
        listing_runner(1)
    }

    /// A runner whose every program fails.
    fn failing_runner() -> FakeRunner {
        FakeRunner::new(|_| exit(1, ""))
    }

    // The gate and the states.

    /// A tree whose flag file is in place, as the arming step leaves it, and
    /// whose directory for the install record exists, as on an installed
    /// machine.
    fn armed_tree() -> Tree {
        let tree = Tree::new();
        fs::create_dir_all(&tree.paths.run_dir).unwrap();
        // The directory the engine removes the flag from must be trusted
        // whatever the umask is.
        set_mode(&tree.paths.run_dir, 0o755);
        tree.write_file(&tree.paths.run_dir.join(FLAG_NAME), "armed\n", 0o644);
        fs::create_dir_all(tree.paths.record.parent().unwrap()).unwrap();
        tree
    }

    fn ada() -> UserName {
        UserName::parse("ada").unwrap()
    }

    /// The state of a machine in `phase`, built only by its transitions.
    fn state_in(phase: Phase) -> State {
        let fresh = State::fresh();
        match phase {
            Phase::Fresh => fresh,
            Phase::PendingPassword => fresh.begin_account(ada()).unwrap(),
            Phase::AccountReady => state_in(Phase::PendingPassword).password_set().unwrap(),
            Phase::Done => state_in(Phase::AccountReady).finish().unwrap(),
        }
    }

    fn store_state(tree: &Tree, state: &State) {
        let store = tree.open_store();
        let lock = store.lock().unwrap();
        store.write(&lock, state).unwrap();
    }

    fn password() -> Secret {
        Secret::new_password(Zeroizing::new(b"correct horse battery".to_vec())).unwrap()
    }

    /// One valid request of operation `op`.
    fn request_for(op: Op) -> Request {
        match op {
            Op::Status => Request::Status,
            Op::Catalog => Request::Catalog(CatalogKind::Zones),
            Op::Apply => Request::Apply(Apply::Hostname(Hostname::parse("ws001").unwrap())),
            Op::ChangePassphrase => Request::ChangePassphrase {
                old: None,
                new: password(),
            },
            Op::CreateAccount => Request::CreateAccount {
                name: ada(),
                full_name: FullName::parse("Ada Admin").unwrap(),
            },
            Op::SetPassword => Request::SetPassword {
                password: password(),
            },
            Op::Finish => Request::Finish,
        }
    }

    /// Answers `request` in `tree`.
    fn answer_in(tree: &Tree, runner: &FakeRunner, request: &Request) -> Answered {
        let env = tree.env(runner);
        let store = tree.open_store();
        answer(&env, &store, request)
    }

    fn assert_error(answered: &Answered, code: ErrorCode) {
        assert_eq!(answered.reply, Reply::Error(code));
    }

    // answer: the phases.

    /// Whether the table of the protocol document allows `op` in `phase`.
    fn documented_allows(op: Op, phase: Phase) -> bool {
        match op {
            Op::Status | Op::Catalog => phase != Phase::Done,
            Op::Apply | Op::ChangePassphrase | Op::CreateAccount => phase == Phase::Fresh,
            Op::SetPassword => phase == Phase::PendingPassword,
            Op::Finish => phase == Phase::AccountReady,
        }
    }

    #[test]
    fn every_operation_is_answered_as_the_table_of_phases_says() {
        for phase in [Phase::Fresh, Phase::PendingPassword, Phase::AccountReady] {
            for op in Op::ALL {
                // Every pair has a tree of its own: an allowed operation runs
                // against it for real, with a runner that fails every program
                // but the listings, and what it does to the state, or `finish`
                // to the tree, must not reach the next pair.
                let tree = armed_tree();
                store_state(&tree, &state_in(phase));
                let runner = catalog_runner();
                let answered = answer_in(&tree, &runner, &request_for(op));
                if !documented_allows(op, phase) {
                    assert_error(&answered, ErrorCode::WrongState);
                    assert!(
                        answered.notes.is_empty(),
                        "{} in {}",
                        op.name(),
                        phase.name()
                    );
                } else if (op, phase) == (Op::SetPassword, Phase::PendingPassword) {
                    // The tree has no account, so the account the state names
                    // is gone: the operation answers `wrong-state`, or
                    // `internal` when the listing of the accounts fails in
                    // this runner. The first is also what the table's own
                    // refusal says, so this pair cannot prove the table; the
                    // refused pairs do.
                    assert!(
                        matches!(
                            answered.reply,
                            Reply::Error(ErrorCode::WrongState | ErrorCode::Internal)
                        ),
                        "{:?}",
                        answered.reply
                    );
                } else {
                    assert_ne!(
                        answered.reply,
                        Reply::Error(ErrorCode::WrongState),
                        "{} in {}",
                        op.name(),
                        phase.name()
                    );
                }
                assert_eq!(
                    answered.stop,
                    op == Op::Finish && documented_allows(op, phase),
                    "{} in {}",
                    op.name(),
                    phase.name()
                );
            }
        }
    }

    /// The uuid the crypttab of the tests names.
    const DISK_UUID: &str = "0a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c4d";

    /// An armed tree whose `/etc/crypttab` says `text`.
    fn tree_with_crypttab(text: &str) -> Tree {
        let tree = armed_tree();
        // The directory of the file must be trusted whatever the umask is.
        set_mode(tree.paths.crypttab.parent().unwrap(), 0o755);
        tree.write_file(&tree.paths.crypttab, text, 0o644);
        tree
    }

    /// The line of a device that opens by passphrase.
    fn passphrase_crypttab() -> String {
        format!("root UUID={DISK_UUID} none luks\n")
    }

    /// A runner that says every device is LUKS and fails every other program.
    fn luks_only_runner() -> FakeRunner {
        FakeRunner::new(|call| match call.args().first() {
            Some(first) if first.as_str() == "isLuks" => exit(0, ""),
            _ => exit(1, ""),
        })
    }

    #[test]
    fn change_passphrase_without_a_crypttab_is_answered_ok_and_recorded() {
        let tree = armed_tree();
        store_state(&tree, &state_in(Phase::Fresh));
        let runner = failing_runner();
        let answered = answer_in(&tree, &runner, &request_for(Op::ChangePassphrase));
        assert_eq!(answered.reply, Reply::Ok);
        assert!(answered.notes.is_empty());
        assert!(!answered.stop);
        let state = tree.open_store().read().unwrap().unwrap();
        assert!(state.applied().contains(&Step::Passphrase));
        assert!(runner.calls().is_empty());
    }

    #[test]
    fn a_device_that_cannot_be_examined_is_an_internal_error_and_changes_nothing() {
        let tree = tree_with_crypttab(&passphrase_crypttab());
        store_state(&tree, &state_in(Phase::Fresh));
        let answered = answer_in(
            &tree,
            &luks_only_runner(),
            &request_for(Op::ChangePassphrase),
        );
        assert_error(&answered, ErrorCode::Internal);
        assert!(!answered.stop);
        assert_eq!(answered.notes.len(), 1, "{:?}", answered.notes);
        let state = tree.open_store().read().unwrap().unwrap();
        assert!(!state.applied().contains(&Step::Passphrase));
    }

    #[test]
    fn a_key_directory_the_engine_refuses_is_an_internal_failure_that_changes_nothing() {
        let tree = tree_with_temporary_key();
        set_mode(&tree.paths.key_dir, 0o777);
        store_state(&tree, &state_in(Phase::Fresh));
        let runner = luks_only_runner();
        let answered = answer_in(&tree, &runner, &request_for(Op::ChangePassphrase));
        // Neither `ok`, nor `wrong-state`, nor a code of the disk's own: the
        // engine's failure, with the text `disk_answer` gives a failed file.
        assert_error(&answered, ErrorCode::Internal);
        assert!(!answered.stop);
        let refusal = DiskError::File(FileError::Unsafe {
            path: PathBuf::from("/x"),
            reason: UnsafeReason::Permissions { mode: 0o777 },
        });
        assert_eq!(
            answered.notes,
            [format!("{CHANGE_PASSPHRASE}: {refusal}")],
            "{:?}",
            answered.notes
        );
        // Nothing but the examination of the table ran, and no step is kept.
        assert!(runner.calls().iter().all(|call| call
            .args()
            .first()
            .is_some_and(|first| first.as_str() == "isLuks")));
        let state = tree.open_store().read().unwrap().unwrap();
        assert!(!state.applied().contains(&Step::Passphrase));
    }

    /// One error of the disk operation, with what its answer must be.
    struct DiskCase {
        error: DiskError,
        code: ErrorCode,
        /// Whether the journal gets a note.
        noted: bool,
    }

    fn disk_case(error: DiskError, code: ErrorCode, noted: bool) -> DiskCase {
        DiskCase { error, code, noted }
    }

    /// One error of each kind the disk operation ends with.
    fn disk_cases() -> Vec<DiskCase> {
        let refused = TransitionError::WrongPhase {
            op: Op::ChangePassphrase,
            phase: Phase::Done,
        };
        let mut cases = vec![
            disk_case(DiskError::Transition(refused), ErrorCode::WrongState, false),
            disk_case(DiskError::Store(StoreError::Busy), ErrorCode::Busy, false),
            disk_case(
                DiskError::WrongPassphrase,
                ErrorCode::WrongPassphrase,
                false,
            ),
            disk_case(DiskError::NoKeyslot, ErrorCode::NoKeyslot, false),
            disk_case(DiskError::Unchanged, ErrorCode::InvalidValue, false),
            disk_case(
                DiskError::Store(StoreError::Io {
                    path: PathBuf::from("/x"),
                    source: system_error(),
                }),
                ErrorCode::Internal,
                true,
            ),
            disk_case(
                DiskError::File(FileError::Io {
                    path: PathBuf::from("/x"),
                    source: system_error(),
                }),
                ErrorCode::Internal,
                true,
            ),
            // The runner kills the program's process group before it returns:
            // a timeout leaves nothing running, so the server goes on.
            disk_case(
                DiskError::Process(ProcessError::TimedOut {
                    program: Program::Cryptsetup,
                }),
                ErrorCode::Internal,
                true,
            ),
            disk_case(
                DiskError::ProgramFailed {
                    program: Program::Cryptsetup,
                    code: 1,
                },
                ErrorCode::Internal,
                true,
            ),
            disk_case(DiskError::StillOpens, ErrorCode::Internal, true),
            // The initramfs could not be made to carry the console keymap:
            // nothing was changed, and it is the engine's failure.
            disk_case(
                DiskError::Initramfs(InitramfsError::ProgramFailed {
                    program: Program::Dracut,
                    code: 1,
                }),
                ErrorCode::Internal,
                true,
            ),
            disk_case(
                DiskError::Initramfs(InitramfsError::Unsupported(Fault::NoKernel)),
                ErrorCode::Internal,
                true,
            ),
        ];
        for reason in [
            Unsupported::Crypttab,
            Unsupported::Device,
            Unsupported::KeyFile,
            Unsupported::Metadata,
            Unsupported::Examination,
            Unsupported::Duplicate,
            Unsupported::TooManyDevices,
            Unsupported::KeyFileDoesNotOpen,
        ] {
            cases.push(disk_case(
                DiskError::Unsupported(reason),
                ErrorCode::Internal,
                true,
            ));
        }
        cases
    }

    #[test]
    fn a_disk_operation_that_succeeded_is_answered_ok_and_the_server_goes_on() {
        let answered = disk_answer(Ok(()));
        assert_eq!(answered.reply, Reply::Ok);
        assert!(answered.notes.is_empty());
        assert!(!answered.stop);
    }

    #[test]
    fn every_error_of_the_disk_operation_is_answered_as_documented() {
        for case in disk_cases() {
            let shown = format!("{:?}", case.error);
            let text = case.error.to_string();
            let answered = disk_answer(Err(case.error));
            assert_eq!(answered.reply, Reply::Error(case.code), "{shown}");
            assert!(!answered.stop, "{shown}");
            assert_eq!(answered.notes.len(), usize::from(case.noted), "{shown}");
            for note in &answered.notes {
                assert_eq!(note, &format!("{CHANGE_PASSPHRASE}: {text}"), "{shown}");
                assert!(note.starts_with("change_passphrase: "), "{note}");
                for word in ["hyprnux-install", "correct horse", "/dev", "/etc"] {
                    assert!(!note.contains(word), "{note}");
                }
            }
        }
    }

    /// An armed tree whose table names one device that opens by passphrase and
    /// whose key directory holds the temporary key file of that device.
    fn tree_with_temporary_key() -> Tree {
        let tree = tree_with_crypttab(&passphrase_crypttab());
        fs::create_dir_all(&tree.paths.key_dir).unwrap();
        tree.write_file(
            &tree.paths.key_dir.join("root.key"),
            "invented bytes of a key",
            0o400,
        );
        tree
    }

    /// A runner that says every device is LUKS, answers the test of a key file
    /// with `code` (0 opens, 2 does not) and fails every other program.
    fn probe_runner(code: i32) -> FakeRunner {
        FakeRunner::new(move |call| match call.args().first() {
            Some(first) if first.as_str() == "isLuks" => exit(0, ""),
            Some(first) if first.as_str() == "open" => exit(code, ""),
            _ => exit(1, ""),
        })
    }

    /// A runner that fails the test when any program runs.
    fn silent_runner() -> FakeRunner {
        FakeRunner::new(|call| panic!("no program may run: {:?}", call.program()))
    }

    /// The reply to `status` in `phase`, answered with `runner`.
    fn status_in(tree: &Tree, runner: &FakeRunner, phase: Phase) -> Answered {
        store_state(tree, &state_in(phase));
        answer_in(tree, runner, &Request::Status)
    }

    fn status_disk(tree: &Tree, runner: &FakeRunner, phase: Phase) -> DiskNeed {
        match status_in(tree, runner, phase).reply {
            Reply::Status { disk, .. } => disk,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_status_says_the_passphrase_screen_applies_when_the_temporary_key_opens_the_disk() {
        let tree = tree_with_temporary_key();
        let runner = probe_runner(0);
        assert_eq!(status_disk(&tree, &runner, Phase::Fresh), DiskNeed::Needed);
        assert_eq!(runner.calls().len(), 2);
    }

    #[test]
    fn the_status_says_it_does_not_apply_when_the_temporary_key_opens_nothing() {
        let tree = tree_with_temporary_key();
        assert_eq!(
            status_disk(&tree, &probe_runner(2), Phase::Fresh),
            DiskNeed::NotNeeded
        );
    }

    #[test]
    fn the_status_says_it_does_not_apply_when_the_temporary_key_file_is_gone() {
        let tree = tree_with_crypttab(&passphrase_crypttab());
        assert_eq!(
            status_disk(&tree, &silent_runner(), Phase::Fresh),
            DiskNeed::NotNeeded
        );
    }

    #[test]
    fn the_status_says_it_does_not_apply_without_a_crypttab() {
        let tree = armed_tree();
        assert_eq!(
            status_disk(&tree, &silent_runner(), Phase::Fresh),
            DiskNeed::NotNeeded
        );
    }

    #[test]
    fn the_status_says_it_does_not_apply_once_the_phase_is_past_fresh() {
        let tree = tree_with_temporary_key();
        for phase in [Phase::PendingPassword, Phase::AccountReady] {
            assert_eq!(
                status_disk(&tree, &silent_runner(), phase),
                DiskNeed::NotNeeded,
                "{phase:?}"
            );
        }
    }

    #[test]
    fn the_status_says_the_screen_applies_when_the_crypttab_is_garbled() {
        let tree = tree_with_crypttab("garbled\n");
        assert_eq!(
            status_disk(&tree, &silent_runner(), Phase::Fresh),
            DiskNeed::Needed
        );
    }

    #[test]
    fn the_status_says_the_screen_applies_when_the_probe_cannot_tell() {
        let tree = tree_with_temporary_key();
        assert_eq!(
            status_disk(&tree, &probe_runner(1), Phase::Fresh),
            DiskNeed::Needed
        );
    }

    #[test]
    fn the_status_keeps_the_answer_of_the_probe_and_asks_the_disk_once() {
        let tree = tree_with_temporary_key();
        let runner = probe_runner(0);
        assert_eq!(status_disk(&tree, &runner, Phase::Fresh), DiskNeed::Needed);
        let asked = runner.calls().len();
        let stored = stored_state(&tree).unwrap();
        assert_eq!(stored.disk_probe(), Some(DiskProbe::Opens));
        for _ in 0..2 {
            let reply = answer_in(&tree, &silent_runner(), &Request::Status).reply;
            assert!(matches!(
                reply,
                Reply::Status {
                    disk: DiskNeed::Needed,
                    ..
                }
            ));
        }
        assert_eq!(runner.calls().len(), asked);
    }

    #[test]
    fn the_status_hands_the_notes_of_the_probe_to_the_journal_after_the_prefill_notes() {
        let tree = tree_with_temporary_key();
        // A record that is not JSON is ignored, with a note.
        tree.write_file(&tree.paths.record, "not json", 0o600);
        let answered = status_in(&tree, &probe_runner(1), Phase::Fresh);
        assert_eq!(answered.notes.len(), 2, "{:?}", answered.notes);
        assert_eq!(
            answered.notes[1],
            "the disk probe: cryptsetup exited with code 1"
        );
        assert!(!answered.notes[0].starts_with("the disk probe"));
        assert!(!answered.stop);
        // A probe that tells has nothing to say.
        let quiet = tree_with_temporary_key();
        assert!(status_in(&quiet, &probe_runner(0), Phase::Fresh)
            .notes
            .is_empty());
    }

    #[test]
    fn the_notes_of_a_status_name_no_path_device_or_key() {
        let tree = tree_with_temporary_key();
        let answered = status_in(&tree, &probe_runner(1), Phase::Fresh);
        assert_eq!(answered.notes.len(), 1);
        let root = tree.root().to_str().unwrap();
        for note in &answered.notes {
            for word in [
                root,
                "/dev/",
                "by-uuid",
                "0a1b2c3d",
                "root.key",
                "cryptsetup-keys",
                DISK_UUID,
            ] {
                assert!(!note.contains(word), "{word}: {note}");
            }
        }
    }

    // answer: create_account while the passphrase is mandatory.

    #[test]
    fn a_create_account_is_a_wrong_state_while_the_passphrase_is_mandatory() {
        let opens = State::fresh().with_disk_probe(DiskProbe::Opens).unwrap();
        let cases = [
            // Nothing asked the disk yet: the client has to send `status`.
            ("unprobed", passphrase_crypttab(), State::fresh()),
            ("the key opens", passphrase_crypttab(), opens),
            ("garbled", "garbled\n".to_owned(), State::fresh()),
        ];
        for (name, table, state) in cases {
            let tree = tree_with_crypttab(&table);
            store_state(&tree, &state);
            let runner = silent_runner();
            let answered = answer_in(&tree, &runner, &request_for(Op::CreateAccount));
            assert_error(&answered, ErrorCode::WrongState);
            assert!(answered.notes.is_empty(), "{name}");
            assert!(!answered.stop, "{name}");
            assert_eq!(stored_state(&tree), Some(state), "{name}");
        }
    }

    #[test]
    fn a_create_account_goes_on_when_the_passphrase_is_not_mandatory() {
        let closed = State::fresh().with_disk_probe(DiskProbe::Closed).unwrap();
        let typed = State::fresh().apply_step(Step::Passphrase).unwrap();
        let cases = [
            ("the key opens nothing", passphrase_crypttab(), closed),
            ("the passphrase is changed", passphrase_crypttab(), typed),
            (
                "no kept entry",
                "swap /dev/sda3 /dev/urandom swap\n".to_owned(),
                State::fresh(),
            ),
            ("an empty table", String::new(), State::fresh()),
        ];
        for (name, table, state) in cases {
            let tree = tree_with_crypttab(&table);
            store_state(&tree, &state);
            let answered = answer_in(&tree, &catalog_runner(), &request_for(Op::CreateAccount));
            assert_ne!(
                answered.reply,
                Reply::Error(ErrorCode::WrongState),
                "{name}"
            );
        }
        // No table at all.
        let tree = armed_tree();
        store_state(&tree, &State::fresh());
        let answered = answer_in(&tree, &catalog_runner(), &request_for(Op::CreateAccount));
        assert_ne!(answered.reply, Reply::Error(ErrorCode::WrongState));
    }

    #[test]
    fn a_status_that_found_the_key_closed_lets_a_create_account_go_on() {
        let tree = tree_with_temporary_key();
        store_state(&tree, &State::fresh());
        // Before the status, the passphrase is mandatory.
        let refused = answer_in(&tree, &silent_runner(), &request_for(Op::CreateAccount));
        assert_error(&refused, ErrorCode::WrongState);
        // The status asks the disk: the temporary key opens it.
        assert_eq!(
            status_disk(&tree, &probe_runner(0), Phase::Fresh),
            DiskNeed::Needed
        );
        let refused = answer_in(&tree, &silent_runner(), &request_for(Op::CreateAccount));
        assert_error(&refused, ErrorCode::WrongState);
        // Another disk, on which the key opens nothing.
        let other = tree_with_temporary_key();
        store_state(&other, &State::fresh());
        assert_eq!(
            status_disk(&other, &probe_runner(2), Phase::Fresh),
            DiskNeed::NotNeeded
        );
        let went_on = answer_in(&other, &catalog_runner(), &request_for(Op::CreateAccount));
        assert_ne!(went_on.reply, Reply::Error(ErrorCode::WrongState));
    }

    #[test]
    fn no_note_ever_holds_the_text_of_a_request() {
        // The requests of the walk hold the user `ada`, the full name
        // `Ada Admin`, the host name `ws001` and the password
        // `correct horse battery`.
        for phase in [Phase::Fresh, Phase::PendingPassword, Phase::AccountReady] {
            let tree = armed_tree();
            store_state(&tree, &state_in(phase));
            let root = tree.root().to_str().unwrap();
            for op in Op::ALL {
                let answered = answer_in(&tree, &failing_runner(), &request_for(op));
                for note in &answered.notes {
                    // The random name of the tree's directory is left out: it
                    // may hold any of the words.
                    let text = note.replace(root, "");
                    assert!(
                        !text.contains("correct horse")
                            && !text.contains("Ada Admin")
                            && !text.contains("ada")
                            && !text.contains("ws001"),
                        "{text}"
                    );
                }
            }
        }
    }

    // answer: create_account and set_password.

    /// One error of the account operations, with what its answer must be.
    struct AccountCase {
        error: AccountError,
        code: ErrorCode,
        /// Whether the server ends after the reply.
        stop: bool,
        /// Whether the journal gets a note.
        noted: bool,
    }

    fn account_case(error: AccountError, code: ErrorCode, stop: bool, noted: bool) -> AccountCase {
        AccountCase {
            error,
            code,
            stop,
            noted,
        }
    }

    /// An error of the system for the errors that carry one.
    fn system_error() -> io::Error {
        io::ErrorKind::PermissionDenied.into()
    }

    /// Every error the account operations end with.
    fn account_cases() -> Vec<AccountCase> {
        let refused = TransitionError::WrongPhase {
            op: Op::CreateAccount,
            phase: Phase::Done,
        };
        vec![
            account_case(
                AccountError::Transition(refused),
                ErrorCode::WrongState,
                false,
                false,
            ),
            account_case(AccountError::Reset, ErrorCode::WrongState, false, false),
            account_case(
                AccountError::AccountsExist,
                ErrorCode::AlreadyConfigured,
                false,
                false,
            ),
            account_case(AccountError::NameTaken, ErrorCode::NameTaken, false, false),
            account_case(
                AccountError::PasswordRejected,
                ErrorCode::PasswordRejected,
                false,
                false,
            ),
            account_case(
                AccountError::Store(StoreError::Busy),
                ErrorCode::Busy,
                false,
                false,
            ),
            account_case(
                AccountError::Store(StoreError::Io {
                    path: PathBuf::from("/x"),
                    source: system_error(),
                }),
                ErrorCode::Internal,
                false,
                true,
            ),
            account_case(
                AccountError::Accounts(AccountsError::Locked {
                    path: PathBuf::from("/x"),
                }),
                ErrorCode::Internal,
                false,
                true,
            ),
            account_case(
                AccountError::File(FileError::Io {
                    path: PathBuf::from("/x"),
                    source: system_error(),
                }),
                ErrorCode::Internal,
                false,
                true,
            ),
            account_case(
                AccountError::Process(ProcessError::TimedOut {
                    program: Program::Useradd,
                }),
                ErrorCode::Internal,
                false,
                true,
            ),
            account_case(
                AccountError::ProgramFailed {
                    program: Program::Useradd,
                    code: 1,
                },
                ErrorCode::Internal,
                false,
                true,
            ),
            account_case(
                AccountError::UnexpectedShape,
                ErrorCode::Internal,
                false,
                true,
            ),
            account_case(AccountError::LoginRefused, ErrorCode::Internal, false, true),
            account_case(
                AccountError::Pam(PamError::Rejected),
                ErrorCode::Internal,
                false,
                true,
            ),
            account_case(
                AccountError::Pam(PamError::Failed),
                ErrorCode::Internal,
                false,
                true,
            ),
            account_case(
                AccountError::Pam(PamError::Unavailable),
                ErrorCode::Internal,
                false,
                true,
            ),
            // The call may still run in a thread of this process: the server
            // ends after the reply.
            account_case(
                AccountError::Pam(PamError::TimedOut),
                ErrorCode::Internal,
                true,
                true,
            ),
        ]
    }

    #[test]
    fn an_account_operation_that_succeeded_is_answered_ok_and_the_server_goes_on() {
        for operation in [CREATE_ACCOUNT, SET_PASSWORD] {
            let answered = account_answer(operation, Ok(()));
            assert_eq!(answered.reply, Reply::Ok);
            assert!(answered.notes.is_empty());
            assert!(!answered.stop);
        }
    }

    #[test]
    fn every_error_of_the_account_operations_is_answered_as_documented() {
        for operation in [CREATE_ACCOUNT, SET_PASSWORD] {
            for case in account_cases() {
                let shown = format!("{operation}: {:?}", case.error);
                let text = case.error.to_string();
                let answered = account_answer(operation, Err(case.error));
                assert_eq!(answered.reply, Reply::Error(case.code), "{shown}");
                assert_eq!(answered.stop, case.stop, "{shown}");
                assert_eq!(answered.notes.len(), usize::from(case.noted), "{shown}");
                // A note holds the operation and the error's text, nothing
                // else, and the one of a PAM that did not answer holds its
                // own sentence.
                for note in &answered.notes {
                    let expected = if case.stop {
                        format!("{operation}: PAM did not answer in time, the engine ends")
                    } else {
                        format!("{operation}: {text}")
                    };
                    assert_eq!(note, &expected, "{shown}");
                    assert!(!note.contains('\n'), "{note}");
                }
            }
        }
    }

    #[test]
    fn a_create_account_after_the_account_is_begun_is_a_wrong_state_and_runs_nothing() {
        for phase in [Phase::PendingPassword, Phase::AccountReady] {
            let tree = armed_tree();
            let state = state_in(phase);
            store_state(&tree, &state);
            let runner = catalog_runner();
            let answered = answer_in(&tree, &runner, &request_for(Op::CreateAccount));
            assert_error(&answered, ErrorCode::WrongState);
            assert!(answered.notes.is_empty());
            assert!(!answered.stop);
            assert!(runner.calls().is_empty(), "{:?}", runner.calls());
            assert_eq!(stored_state(&tree), Some(state));
        }
    }

    #[test]
    fn a_set_password_outside_the_pending_password_phase_is_a_wrong_state_and_runs_nothing() {
        for phase in [Phase::Fresh, Phase::AccountReady] {
            let tree = armed_tree();
            let state = state_in(phase);
            store_state(&tree, &state);
            let runner = catalog_runner();
            let answered = answer_in(&tree, &runner, &request_for(Op::SetPassword));
            assert_error(&answered, ErrorCode::WrongState);
            assert!(answered.notes.is_empty());
            assert!(!answered.stop);
            assert!(runner.calls().is_empty(), "{:?}", runner.calls());
            assert_eq!(stored_state(&tree), Some(state));
        }
    }

    // answer: apply.

    /// A request that applies the time zone `zone`.
    fn apply_zone(zone: &str) -> Request {
        Request::Apply(Apply::Timezone(ZoneName::parse(zone).unwrap()))
    }

    /// The state the store of `tree` holds, if it holds one.
    fn stored_state(tree: &Tree) -> Option<State> {
        tree.open_store().read().unwrap()
    }

    #[test]
    fn an_apply_of_a_zone_the_system_lists_is_answered_ok_and_the_step_is_recorded() {
        let tree = armed_tree();
        let answered = answer_in(&tree, &listing_runner(0), &apply_zone("Europe/Paris"));
        assert_eq!(answered.reply, Reply::Ok);
        assert!(answered.notes.is_empty());
        assert!(!answered.stop);
        let state = stored_state(&tree).unwrap();
        assert_eq!(state.phase(), Phase::Fresh);
        assert!(state.applied().contains(&Step::Timezone));
    }

    #[test]
    fn an_apply_of_a_zone_the_system_does_not_list_is_an_invalid_value_and_writes_nothing() {
        let tree = armed_tree();
        let runner = listing_runner(0);
        let answered = answer_in(&tree, &runner, &apply_zone("Asia/Tokyo"));
        assert_error(&answered, ErrorCode::InvalidValue);
        assert!(answered.notes.is_empty());
        let calls = runner.calls();
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!(calls[0].program(), Program::Timedatectl);
        assert_eq!(calls[0].args().len(), 1, "{calls:?}");
        assert_eq!(calls[0].args()[0], "list-timezones");
        assert_eq!(stored_state(&tree), None);
    }

    #[test]
    fn an_apply_whose_program_fails_is_an_internal_error_and_its_note_holds_no_value() {
        let tree = armed_tree();
        let answered = answer_in(&tree, &catalog_runner(), &apply_zone("Europe/Paris"));
        assert_error(&answered, ErrorCode::Internal);
        assert_eq!(answered.notes.len(), 1, "{:?}", answered.notes);
        let note = &answered.notes[0];
        assert!(note.starts_with("apply: "), "{note}");
        assert!(
            note.contains("timedatectl") && note.contains("code 1"),
            "{note}"
        );
        assert!(!note.contains("Paris"), "{note}");
        assert_eq!(stored_state(&tree), None);
    }

    // The keyboard: the greeter starts again when it reads the `ok`, and the
    // new login screen must already be there.

    /// What a client could read, at each moment the login screen was being
    /// rendered: an error of kind `WouldBlock` for nothing yet.
    type Readable = Rc<RefCell<Vec<Result<usize, io::ErrorKind>>>>;

    /// A runner that lists the layouts `us` and `fr`, ends every program that
    /// sets the layout with 0 and the rendering of the login screen with
    /// `render`, and notes in `readable` what `client` could read each time
    /// the login screen was being rendered.
    fn keyboard_runner(client: &UnixStream, readable: &Readable, render: i32) -> FakeRunner {
        let client = client.try_clone().unwrap();
        let readable = Rc::clone(readable);
        FakeRunner::new(move |call| match (call.program(), call.args()) {
            (Program::Localectl, [list]) if list.as_str() == "list-x11-keymap-layouts" => {
                exit(0, "us\nfr\n")
            }
            (Program::Systemctl, _) => {
                let mut byte = [0u8; 1];
                let seen = (&client).read(&mut byte).map_err(|error| error.kind());
                readable.borrow_mut().push(seen);
                exit(render, "")
            }
            _ => exit(0, ""),
        })
    }

    /// Sends the request that applies the layout `fr` on a connection, serves it
    /// with a runner whose rendering ends with `render`, and returns the reply
    /// line, what the client could read while the login screen was being
    /// rendered, and the programs the engine ran.
    fn apply_fr_on_a_connection(tree: &Tree, render: i32) -> (String, Readable, Vec<Call>) {
        let (server, mut client) = UnixStream::pair().unwrap();
        client
            .write_all(b"{\"op\":\"apply\",\"step\":\"keyboard\",\"layout\":\"fr\"}\n")
            .unwrap();
        client.shutdown(Shutdown::Write).unwrap();
        client.set_nonblocking(true).unwrap();
        let readable = Readable::default();
        let runner = keyboard_runner(&client, &readable, render);
        let env = tree.env(&runner);
        let store = tree.open_store();
        let flow = serve_connection(&env, &store, &server, patient(), &mut |_: &str| {});
        assert_eq!(flow, Flow::Continue);
        drop(server);
        // The descriptor is shared with the runner's: the reads below wait.
        client.set_nonblocking(false).unwrap();
        let mut reply = String::new();
        client.read_to_string(&mut reply).unwrap();
        (reply, readable, runner.calls())
    }

    #[test]
    fn a_keyboard_is_answered_ok_only_after_the_login_screen_was_rendered() {
        let tree = armed_tree();
        let (reply, readable, calls) = apply_fr_on_a_connection(&tree, 0);
        assert_eq!(reply, "{\"ok\":true}\n");
        // The rendering ran once, and nothing was on the wire yet: the greeter
        // that starts again at the `ok` finds the new layout in the file it reads.
        assert_eq!(*readable.borrow(), [Err(io::ErrorKind::WouldBlock)]);
        let set = calls
            .iter()
            .position(|call| call.args().first().map(String::as_str) == Some("set-x11-keymap"))
            .unwrap();
        // The layout is set, then its console keymap, then the login screen is
        // rendered: the last program, which reads the files the first two wrote.
        assert_eq!(set + 3, calls.len(), "{calls:?}");
        assert_eq!(
            calls[set + 1].args(),
            ["--no-convert", "set-keymap", "fr-pc"]
        );
        let render = &calls[set + 2];
        assert_eq!(render.program(), Program::Systemctl);
        assert_eq!(render.args(), ["start", "hyprnux-login-render.service"]);
        assert!(stored_state(&tree)
            .unwrap()
            .applied()
            .contains(&Step::Keyboard));
    }

    #[test]
    fn a_keyboard_whose_login_screen_cannot_be_rendered_is_answered_internal_and_not_recorded() {
        let tree = armed_tree();
        let (reply, readable, calls) = apply_fr_on_a_connection(&tree, 1);
        // No `ok` for the greeter to start again on, and the step can be sent again.
        assert_eq!(reply, "{\"ok\":false,\"error\":\"internal\"}\n");
        assert_eq!(*readable.borrow(), [Err(io::ErrorKind::WouldBlock)]);
        assert_eq!(calls.last().unwrap().program(), Program::Systemctl);
        assert_eq!(stored_state(&tree), None);
    }

    #[test]
    fn an_apply_after_the_account_is_begun_is_a_wrong_state_and_runs_nothing() {
        let tree = armed_tree();
        store_state(&tree, &state_in(Phase::PendingPassword));
        let runner = listing_runner(0);
        let answered = answer_in(&tree, &runner, &apply_zone("Europe/Paris"));
        assert_error(&answered, ErrorCode::WrongState);
        assert!(answered.notes.is_empty());
        assert!(runner.calls().is_empty());
    }

    #[test]
    fn an_apply_while_the_store_is_locked_elsewhere_is_busy() {
        let tree = armed_tree();
        let holder = tree.open_store();
        let _held = holder.lock().unwrap();
        let runner = listing_runner(0);
        let answered = answer_in(&tree, &runner, &apply_zone("Europe/Paris"));
        assert_error(&answered, ErrorCode::Busy);
        assert!(answered.notes.is_empty());
        assert!(runner.calls().is_empty());
    }

    #[test]
    fn a_phase_that_changed_under_the_lock_is_a_wrong_state_like_the_table_says() {
        let refused = TransitionError::WrongPhase {
            op: Op::Apply,
            phase: Phase::PendingPassword,
        };
        let answered = settled(Err(ApplyError::Transition(refused)));
        assert_error(&answered, ErrorCode::WrongState);
        assert!(answered.notes.is_empty());
        let refused = TransitionError::WrongPhase {
            op: Op::Finish,
            phase: Phase::Fresh,
        };
        let answered = closed(Err(FinishError::Done(DoneError::Transition(refused))));
        assert_error(&answered, ErrorCode::WrongState);
        assert!(answered.notes.is_empty());
        assert!(!answered.stop);
    }

    // answer: finish.

    #[test]
    fn a_finish_in_a_ready_account_closes_the_first_boot_and_ends_the_server() {
        let tree = armed_tree();
        store_state(&tree, &state_in(Phase::AccountReady));
        let runner = listing_runner(0);
        let answered = answer_in(&tree, &runner, &Request::Finish);
        assert_eq!(answered.reply, Reply::Ok);
        assert!(answered.notes.is_empty());
        assert!(answered.stop);
        assert_eq!(stored_state(&tree).unwrap().phase(), Phase::Done);
        assert_eq!(fs::read(&tree.paths.marker).unwrap(), b"done\n");
        assert!(!tree.paths.run_dir.join(FLAG_NAME).exists());
        let calls = runner.calls();
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!(calls[0].program(), Program::Systemctl);
        // Whatever comes next finds the gate closed.
        let next = answer_in(&tree, &runner, &Request::Status);
        assert_error(&next, ErrorCode::AlreadyConfigured);
    }

    #[test]
    fn a_finish_before_the_account_is_ready_is_a_wrong_state_and_writes_nothing() {
        let tree = armed_tree();
        let runner = listing_runner(0);
        let answered = answer_in(&tree, &runner, &Request::Finish);
        assert_error(&answered, ErrorCode::WrongState);
        assert!(answered.notes.is_empty());
        assert!(!answered.stop);
        assert_eq!(stored_state(&tree), None);
        assert!(!tree.paths.marker.exists());
        assert!(tree.paths.run_dir.join(FLAG_NAME).exists());
        assert!(runner.calls().is_empty());
    }

    #[test]
    fn a_finish_whose_cleanup_fails_still_ends_the_server_and_the_journal_says_so() {
        let tree = armed_tree();
        store_state(&tree, &state_in(Phase::AccountReady));
        let answered = answer_in(&tree, &catalog_runner(), &Request::Finish);
        assert_eq!(answered.reply, Reply::Ok);
        assert!(answered.stop);
        assert_eq!(
            answered.notes,
            ["systemctl exited with code 1 stopping the socket"]
        );
        assert_eq!(stored_state(&tree).unwrap().phase(), Phase::Done);
    }

    #[test]
    fn a_finish_while_the_store_is_locked_elsewhere_is_busy_and_the_server_goes_on() {
        let tree = armed_tree();
        store_state(&tree, &state_in(Phase::AccountReady));
        let holder = tree.open_store();
        let _held = holder.lock().unwrap();
        let runner = listing_runner(0);
        let answered = answer_in(&tree, &runner, &Request::Finish);
        assert_error(&answered, ErrorCode::Busy);
        assert!(answered.notes.is_empty());
        assert!(!answered.stop);
        assert!(runner.calls().is_empty());
    }

    #[test]
    fn a_connection_that_finishes_gets_its_reply_and_the_server_stops_before_the_next_request() {
        let tree = armed_tree();
        store_state(&tree, &state_in(Phase::AccountReady));
        let runner = listing_runner(0);
        let env = tree.env(&runner);
        let store = tree.open_store();
        let (server, mut client) = UnixStream::pair().unwrap();
        client
            .write_all(b"{\"op\":\"finish\"}\n{\"op\":\"status\"}\n")
            .unwrap();
        client.shutdown(Shutdown::Write).unwrap();
        let flow = serve_connection(&env, &store, &server, patient(), &mut |_: &str| {});
        assert_eq!(flow, Flow::Stop);
        drop(server);
        let mut reply = String::new();
        client.read_to_string(&mut reply).unwrap();
        assert_eq!(reply, "{\"ok\":true}\n");
    }

    // answer: the gate.

    fn assert_every_operation_is_already_configured(tree: &Tree) {
        let runner = catalog_runner();
        for op in Op::ALL {
            let answered = answer_in(tree, &runner, &request_for(op));
            assert_error(&answered, ErrorCode::AlreadyConfigured);
        }
    }

    #[test]
    fn without_the_flag_file_every_operation_is_already_configured() {
        let tree = armed_tree();
        fs::remove_file(tree.paths.run_dir.join(FLAG_NAME)).unwrap();
        assert_every_operation_is_already_configured(&tree);
        let answered = answer_in(&tree, &catalog_runner(), &Request::Status);
        assert!(answered.notes.is_empty());
    }

    #[test]
    fn without_the_flag_directory_every_operation_is_already_configured() {
        let tree = Tree::new();
        assert_every_operation_is_already_configured(&tree);
    }

    #[test]
    fn a_flag_that_is_a_symbolic_link_does_not_open_the_gate() {
        let tree = armed_tree();
        let flag = tree.paths.run_dir.join(FLAG_NAME);
        let real = tree.paths.run_dir.join("real");
        fs::rename(&flag, &real).unwrap();
        symlink(&real, &flag).unwrap();
        assert_every_operation_is_already_configured(&tree);
    }

    #[test]
    fn a_flag_that_is_a_directory_does_not_open_the_gate() {
        let tree = armed_tree();
        let flag = tree.paths.run_dir.join(FLAG_NAME);
        fs::remove_file(&flag).unwrap();
        fs::create_dir(&flag).unwrap();
        assert_every_operation_is_already_configured(&tree);
    }

    #[test]
    fn a_flag_that_cannot_be_examined_closes_the_gate_and_says_why() {
        let tree = Tree::new();
        // A file where the directory should be: the flag's path is not
        // reachable, which is not the same as the flag being absent.
        tree.write_file(&tree.paths.run_dir, "not a directory", 0o644);
        let answered = answer_in(&tree, &catalog_runner(), &Request::Status);
        assert_error(&answered, ErrorCode::AlreadyConfigured);
        assert_eq!(answered.notes.len(), 1);
        assert!(answered.notes[0].starts_with("the flag file could not be examined: "));
    }

    #[test]
    fn a_done_state_closes_the_gate_for_every_operation() {
        let tree = armed_tree();
        store_state(&tree, &state_in(Phase::Done));
        assert_every_operation_is_already_configured(&tree);
    }

    #[test]
    fn an_unreadable_state_is_an_internal_error_and_never_an_open_gate() {
        let tree = armed_tree();
        tree.write_file(&tree.paths.state_dir.join("state.json"), "not json", 0o600);
        let answered = answer_in(&tree, &catalog_runner(), &Request::Status);
        assert_error(&answered, ErrorCode::Internal);
        assert_eq!(answered.notes.len(), 1);
        assert!(answered.notes[0].starts_with("state store: "));
    }

    #[test]
    fn a_missing_state_file_is_a_fresh_machine() {
        let tree = armed_tree();
        let answered = answer_in(&tree, &catalog_runner(), &Request::Status);
        match answered.reply {
            Reply::Status { phase, user, .. } => {
                assert_eq!(phase, Phase::Fresh);
                assert_eq!(user, None);
            }
            other => panic!("{other:?}"),
        }
    }

    // answer: status.

    #[test]
    fn the_status_reports_the_phase_the_user_and_the_applied_steps() {
        let tree = armed_tree();
        let state = State::fresh()
            .apply_step(Step::Timezone)
            .unwrap()
            .apply_step(Step::Language)
            .unwrap()
            .begin_account(ada())
            .unwrap();
        store_state(&tree, &state);
        let answered = answer_in(&tree, &catalog_runner(), &Request::Status);
        assert_eq!(
            answered.reply,
            Reply::Status {
                phase: Phase::PendingPassword,
                user: Some("ada".to_owned()),
                applied: vec![Step::Language, Step::Timezone],
                prefill: Default::default(),
                disk: DiskNeed::NotNeeded,
            }
        );
        assert!(answered.notes.is_empty());
    }

    /// Writes the record the installer leaves.
    fn write_record(tree: &Tree, json: &str) {
        tree.write_file(&tree.paths.record, json, 0o600);
    }

    #[test]
    fn the_status_carries_what_the_install_recorded() {
        let tree = armed_tree();
        write_record(
            &tree,
            r#"{"version":1,"answers":{"timezone":"Europe/Paris"},"confirm":["timezone"]}"#,
        );
        let answered = answer_in(&tree, &catalog_runner(), &Request::Status);
        match answered.reply {
            Reply::Status { prefill, .. } => {
                assert_eq!(
                    prefill.timezone.as_ref().map(|zone| zone.as_str()),
                    Some("Europe/Paris")
                );
                assert_eq!(prefill.confirm, [Question::Timezone]);
            }
            other => panic!("{other:?}"),
        }
        assert!(answered.notes.is_empty());
    }

    #[test]
    fn a_record_that_cannot_be_used_does_not_break_the_status() {
        let tree = armed_tree();
        write_record(&tree, "not json");
        let answered = answer_in(&tree, &catalog_runner(), &Request::Status);
        match answered.reply {
            Reply::Status { prefill, .. } => assert_eq!(prefill, Default::default()),
            other => panic!("{other:?}"),
        }
        assert!(!answered.notes.is_empty());
    }

    // answer: catalog.

    #[test]
    fn a_catalog_is_answered_with_the_items_of_the_catalog() {
        let tree = armed_tree();
        let answered = answer_in(
            &tree,
            &catalog_runner(),
            &Request::Catalog(CatalogKind::Zones),
        );
        assert_eq!(
            answered.reply.to_line(),
            "{\"ok\":true,\"kind\":\"zones\",\"items\":[{\"id\":\"Africa/Abidjan\"},{\"id\":\"Europe/Paris\"},{\"id\":\"UTC\"}]}\n"
        );
        assert!(answered.notes.is_empty());
    }

    #[test]
    fn variants_of_a_layout_the_system_does_not_list_are_an_invalid_value() {
        let tree = armed_tree();
        let runner = catalog_runner();
        let request = Request::Catalog(CatalogKind::Variants {
            layout: crate::validate::LayoutName::parse("xx").unwrap(),
        });
        let answered = answer_in(&tree, &runner, &request);
        assert_error(&answered, ErrorCode::InvalidValue);
        assert!(answered.notes.is_empty());
        assert!(
            runner
                .calls()
                .iter()
                .all(|call| call.args().first().map(String::as_str)
                    != Some("list-x11-keymap-variants")),
            "the variants program ran for a layout that is not listed"
        );
    }

    #[test]
    fn a_catalog_that_fails_is_an_internal_error_with_the_reason_in_the_journal() {
        let tree = armed_tree();
        let answered = answer_in(
            &tree,
            &failing_runner(),
            &Request::Catalog(CatalogKind::Zones),
        );
        assert_error(&answered, ErrorCode::Internal);
        assert_eq!(answered.notes.len(), 1);
        assert!(answered.notes[0].starts_with("catalog: "));
    }

    // The greeter's account.

    fn getent_runner(code: i32, stdout: &'static str) -> FakeRunner {
        FakeRunner::new(move |_| exit(code, stdout))
    }

    const GREETER_LINE: &str =
        "hyprnux-greeter:x:972:972:greeter:/var/lib/hyprnux-greeter:/usr/bin/nologin\n";

    fn greeter_uid_with(runner: &FakeRunner) -> Result<u32, ServerError> {
        let tree = Tree::new();
        greeter_uid(&tree.env(runner))
    }

    #[test]
    fn the_greeter_uid_is_the_one_getent_lists() {
        let runner = getent_runner(0, GREETER_LINE);
        assert_eq!(greeter_uid_with(&runner).unwrap(), 972);
        assert_eq!(
            runner.calls(),
            [Call::new(Program::Getent)
                .arg("passwd")
                .arg(GREETER_USER)
                .timeout(LOOKUP_TIMEOUT)]
        );
    }

    #[test]
    fn a_greeter_that_does_not_exist_stops_the_server_from_starting() {
        let runner = getent_runner(GETENT_NOT_FOUND, "");
        assert!(matches!(
            greeter_uid_with(&runner),
            Err(ServerError::NoGreeter)
        ));
    }

    #[test]
    fn two_entries_are_not_one_greeter() {
        let two = "hyprnux-greeter:x:972:972:greeter:/var/lib/hyprnux-greeter:/usr/bin/nologin\n\
                   hyprnux-greeter:x:973:973:greeter:/var/lib/hyprnux-greeter:/usr/bin/nologin\n";
        assert!(matches!(
            greeter_uid_with(&getent_runner(0, two)),
            Err(ServerError::NoGreeter)
        ));
    }

    #[test]
    fn an_entry_for_another_account_is_not_the_greeter() {
        let other = "ada:x:1000:1000:Ada Admin:/home/ada:/bin/zsh\n";
        assert!(matches!(
            greeter_uid_with(&getent_runner(0, other)),
            Err(ServerError::NoGreeter)
        ));
    }

    #[test]
    fn a_lookup_that_fails_or_cannot_be_read_is_a_lookup_error() {
        assert!(matches!(
            greeter_uid_with(&getent_runner(1, "")),
            Err(ServerError::GreeterLookup(AccountsError::ProgramFailed {
                code: 1,
                ..
            }))
        ));
        assert!(matches!(
            greeter_uid_with(&getent_runner(0, "not a passwd line\n")),
            Err(ServerError::GreeterLookup(AccountsError::Parse(_)))
        ));
        let timed_out = FakeRunner::new(|call| {
            Err(ProcessError::TimedOut {
                program: call.program(),
            })
        });
        assert!(matches!(
            greeter_uid_with(&timed_out),
            Err(ServerError::GreeterLookup(AccountsError::Process(_)))
        ));
    }

    // The line reader.

    /// A source that hands out one byte per read and counts the reads asked of
    /// it.
    struct Trickle<'a> {
        bytes: &'a [u8],
        at: usize,
        reads: usize,
    }

    impl Read for Trickle<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.reads += 1;
            if self.at == self.bytes.len() || buf.is_empty() {
                return Ok(0);
            }
            buf[0] = self.bytes[self.at];
            self.at += 1;
            Ok(1)
        }
    }

    /// A source that hands out one chunk per read, then ends.
    struct Chunked<'a> {
        chunks: &'a [&'a [u8]],
        next: usize,
    }

    impl Read for Chunked<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let Some(chunk) = self.chunks.get(self.next) else {
                return Ok(0);
            };
            self.next += 1;
            buf[..chunk.len()].copy_from_slice(chunk);
            Ok(chunk.len())
        }
    }

    /// A source that endlessly gives `byte` and counts what it gave.
    struct Endless {
        byte: u8,
        given: usize,
    }

    impl Read for Endless {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            buf.fill(self.byte);
            self.given += buf.len();
            Ok(buf.len())
        }
    }

    /// A source that is interrupted once, then gives `bytes`, then fails.
    struct Flaky {
        bytes: &'static [u8],
        step: u8,
    }

    impl Read for Flaky {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.step += 1;
            match self.step {
                1 => Err(io::ErrorKind::Interrupted.into()),
                2 => {
                    buf[..self.bytes.len()].copy_from_slice(self.bytes);
                    Ok(self.bytes.len())
                }
                _ => Err(io::ErrorKind::ConnectionReset.into()),
            }
        }
    }

    fn lines_of<R: Read>(reader: &mut LineReader<R>) -> Vec<Vec<u8>> {
        let mut lines = Vec::new();
        while let Some(line) = reader.next_line().unwrap() {
            lines.push(line.to_vec());
        }
        lines
    }

    #[test]
    fn lines_are_returned_without_their_newline_and_in_order() {
        let mut reader = LineReader::new(&b"one\ntwo\n\nthree\n"[..]);
        assert_eq!(lines_of(&mut reader), [&b"one"[..], b"two", b"", b"three"]);
    }

    #[test]
    fn a_line_that_arrives_one_byte_at_a_time_is_put_together() {
        let bytes = b"{\"op\":\"status\"}\n{\"op\":\"finish\"}\n";
        let mut reader = LineReader::new(Trickle {
            bytes,
            at: 0,
            reads: 0,
        });
        assert_eq!(
            lines_of(&mut reader),
            [&b"{\"op\":\"status\"}"[..], b"{\"op\":\"finish\"}"]
        );
    }

    #[test]
    fn a_line_is_returned_by_the_read_that_brings_its_newline() {
        // A client that sends one request and waits for the reply must get it
        // without sending anything more: the reader asks for no byte past the
        // newline of the line it returns.
        let first = &b"{\"op\":\"status\"}\n"[..];
        let second = &b"{\"op\":\"finish\"}\n"[..];
        let bytes = [first, second].concat();
        let mut reader = LineReader::new(Trickle {
            bytes: &bytes,
            at: 0,
            reads: 0,
        });
        assert_eq!(reader.next_line().unwrap(), Some(&first[..first.len() - 1]));
        assert_eq!(reader.source.reads, first.len());
        assert_eq!(
            reader.next_line().unwrap(),
            Some(&second[..second.len() - 1])
        );
        assert_eq!(reader.source.reads, first.len() + second.len());
    }

    #[test]
    fn a_last_line_with_no_newline_is_dropped() {
        let mut reader = LineReader::new(&b"one\npartial"[..]);
        assert_eq!(lines_of(&mut reader), [&b"one"[..]]);
    }

    #[test]
    fn a_line_of_the_longest_size_is_returned_and_one_byte_more_is_refused() {
        let at_limit = [vec![b'a'; MAX_REQUEST_BYTES], vec![b'\n']].concat();
        let mut reader = LineReader::new(&at_limit[..]);
        assert_eq!(
            reader.next_line().unwrap().unwrap().len(),
            MAX_REQUEST_BYTES
        );

        let over = [vec![b'a'; MAX_REQUEST_BYTES + 1], vec![b'\n']].concat();
        let mut reader = LineReader::new(&over[..]);
        assert!(matches!(reader.next_line(), Err(LineFault::TooLong)));
    }

    #[test]
    fn a_line_over_the_limit_without_a_newline_is_refused_without_reading_on() {
        let mut reader = LineReader::new(Endless {
            byte: b'a',
            given: 0,
        });
        assert!(matches!(reader.next_line(), Err(LineFault::TooLong)));
        let given = reader.source.given;
        assert!(given > MAX_REQUEST_BYTES, "{given}");
        assert!(given <= MAX_REQUEST_BYTES + CHUNK_BYTES, "{given}");
    }

    #[test]
    fn a_line_over_the_limit_after_a_good_one_is_refused_once_the_good_one_is_read() {
        let bytes = [
            b"ok\n".to_vec(),
            vec![b'a'; MAX_REQUEST_BYTES + 10],
            b"\n".to_vec(),
        ]
        .concat();
        let mut reader = LineReader::new(&bytes[..]);
        assert_eq!(reader.next_line().unwrap(), Some(&b"ok"[..]));
        assert!(matches!(reader.next_line(), Err(LineFault::TooLong)));
    }

    #[test]
    fn an_interrupted_read_is_tried_again_and_another_failure_is_reported() {
        let mut reader = LineReader::new(Flaky {
            bytes: b"one\ntwo",
            step: 0,
        });
        assert_eq!(reader.next_line().unwrap(), Some(&b"one"[..]));
        match reader.next_line() {
            Err(LineFault::Io(error)) => {
                assert_eq!(error.kind(), io::ErrorKind::ConnectionReset);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn nothing_but_the_unread_bytes_is_left_in_the_buffer() {
        let bytes = b"first secret\nsecond secret\n";
        let mut reader = LineReader::new(&bytes[..]);
        assert_eq!(reader.next_line().unwrap(), Some(&b"first secret"[..]));
        reader.finish_line();
        let outside_the_unread_part = |reader: &LineReader<&[u8]>| {
            reader.buffer[..reader.start]
                .iter()
                .chain(&reader.buffer[reader.end..])
                .all(|byte| *byte == 0)
        };
        assert!(outside_the_unread_part(&reader));
        assert_eq!(reader.next_line().unwrap(), Some(&b"second secret"[..]));
        reader.finish_line();
        assert!(outside_the_unread_part(&reader));
        assert_eq!(reader.next_line().unwrap(), None);
        assert!(reader.buffer.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn no_copy_of_a_consumed_line_is_left_when_the_unread_bytes_move_to_the_front() {
        // The second chunk ends the line that the first one began, so the
        // unread bytes of the first chunk have to move.
        let chunks: [&[u8]; 3] = [b"ab\nc", b"d\nef", b"\n"];
        let mut reader = LineReader::new(Chunked {
            chunks: &chunks,
            next: 0,
        });
        let mut lines = Vec::new();
        while let Some(line) = reader.next_line().unwrap() {
            lines.push(line.to_vec());
            assert!(reader.buffer[reader.end..].iter().all(|byte| *byte == 0));
        }
        assert_eq!(lines, [&b"ab"[..], b"cd", b"ef"]);
        assert!(reader.buffer.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn the_buffer_never_grows() {
        let mut reader = LineReader::new(Endless {
            byte: b'a',
            given: 0,
        });
        assert!(reader.next_line().is_err());
        assert_eq!(reader.buffer.len(), BUFFER_BYTES);
        assert_eq!(reader.buffer.capacity(), BUFFER_BYTES);
    }

    // One connection, over a socket pair.

    /// Time limits long enough that a test that waits fails instead of
    /// hanging.
    fn patient() -> Limits {
        Limits {
            idle: Duration::from_secs(10),
            write: Duration::from_secs(10),
        }
    }

    /// Time limits short enough that a test of a timeout is quick.
    fn impatient() -> Limits {
        Limits {
            idle: Duration::from_millis(150),
            write: Duration::from_millis(150),
        }
    }

    /// Serves `input` to the server end of a socket pair, as a client that
    /// writes it all and then closes its writing side. The result is what the
    /// client reads until the server closes, and the journal lines.
    fn converse(tree: &Tree, runner: &FakeRunner, input: &[u8]) -> (String, Vec<String>) {
        let (server, mut client) = UnixStream::pair().unwrap();
        client.write_all(input).unwrap();
        client.shutdown(Shutdown::Write).unwrap();
        let env = tree.env(runner);
        let store = tree.open_store();
        let mut lines = Vec::new();
        let flow = serve_connection(&env, &store, &server, patient(), &mut |line: &str| {
            lines.push(line.to_owned());
        });
        assert_eq!(flow, Flow::Continue);
        drop(server);
        let mut reply = String::new();
        client.read_to_string(&mut reply).unwrap();
        (reply, lines)
    }

    const STATUS_LINE: &str =
        "{\"ok\":true,\"phase\":\"fresh\",\"user\":null,\"applied\":[],\"prefill\":{},\"confirm\":[],\"disk\":\"not-needed\"}\n";
    const INVALID_REQUEST_LINE: &str = "{\"ok\":false,\"error\":\"invalid-request\"}\n";

    #[test]
    fn pipelined_requests_are_answered_in_order() {
        let tree = armed_tree();
        let input =
            b"{\"op\":\"status\"}\n{\"op\":\"catalog\",\"kind\":\"zones\"}\n{\"op\":\"finish\"}\n";
        let (reply, notes) = converse(&tree, &catalog_runner(), input);
        let expected = [
            STATUS_LINE,
            "{\"ok\":true,\"kind\":\"zones\",\"items\":[{\"id\":\"Africa/Abidjan\"},{\"id\":\"Europe/Paris\"},{\"id\":\"UTC\"}]}\n",
            "{\"ok\":false,\"error\":\"wrong-state\"}\n",
        ]
        .concat();
        assert_eq!(reply, expected);
        assert!(notes.is_empty(), "{notes:?}");
    }

    #[test]
    fn a_request_that_is_not_json_is_refused_and_the_connection_goes_on() {
        let tree = armed_tree();
        let (reply, _) = converse(
            &tree,
            &catalog_runner(),
            b"this is not json\n{\"op\":\"status\"}\n",
        );
        assert_eq!(reply, format!("{INVALID_REQUEST_LINE}{STATUS_LINE}"));
    }

    #[test]
    fn a_value_the_engine_refuses_is_an_invalid_value_and_the_connection_goes_on() {
        let tree = armed_tree();
        let (reply, _) = converse(
            &tree,
            &catalog_runner(),
            b"{\"op\":\"apply\",\"step\":\"hostname\",\"value\":\"Not A Host\"}\n{\"op\":\"status\"}\n",
        );
        assert_eq!(
            reply,
            format!("{{\"ok\":false,\"error\":\"invalid-value\"}}\n{STATUS_LINE}")
        );
    }

    #[test]
    fn a_line_of_exactly_the_longest_size_is_answered() {
        let tree = armed_tree();
        let request = r#"{"op":"status"}"#;
        let mut input = request.to_owned();
        input.push_str(&" ".repeat(MAX_REQUEST_BYTES - request.len()));
        assert_eq!(input.len(), MAX_REQUEST_BYTES);
        input.push('\n');
        input.push_str(request);
        input.push('\n');
        let (reply, _) = converse(&tree, &catalog_runner(), input.as_bytes());
        assert_eq!(reply, format!("{STATUS_LINE}{STATUS_LINE}"));
    }

    #[test]
    fn a_line_one_byte_over_the_longest_size_is_refused_and_the_connection_is_closed() {
        let tree = armed_tree();
        let request = r#"{"op":"status"}"#;
        let mut input = request.to_owned();
        input.push_str(&" ".repeat(MAX_REQUEST_BYTES + 1 - request.len()));
        assert_eq!(input.len(), MAX_REQUEST_BYTES + 1);
        input.push('\n');
        let (reply, _) = converse(&tree, &catalog_runner(), input.as_bytes());
        assert_eq!(reply, INVALID_REQUEST_LINE);
    }

    #[test]
    fn a_key_over_its_limit_is_refused_and_ends_the_connection() {
        let tree = armed_tree();
        let input = format!(
            "{{\"op\":\"status\",\"{}\":\"x\"}}\n{{\"op\":\"status\"}}\n",
            "k".repeat(33)
        );
        let (reply, _) = converse(&tree, &catalog_runner(), input.as_bytes());
        assert_eq!(reply, INVALID_REQUEST_LINE);
    }

    #[test]
    fn a_request_cut_in_the_middle_by_the_end_of_the_connection_gets_no_reply() {
        let tree = armed_tree();
        let (reply, notes) = converse(&tree, &catalog_runner(), b"{\"op\":\"sta");
        assert_eq!(reply, "");
        assert!(notes.is_empty(), "{notes:?}");
    }

    #[test]
    fn a_connection_that_says_nothing_is_dropped_with_no_reply_once_it_is_idle() {
        let tree = armed_tree();
        let runner = catalog_runner();
        let env = tree.env(&runner);
        let store = tree.open_store();
        let (server, mut client) = UnixStream::pair().unwrap();
        let mut lines = Vec::new();
        let flow = serve_connection(&env, &store, &server, impatient(), &mut |line: &str| {
            lines.push(line.to_owned());
        });
        assert_eq!(flow, Flow::Continue);
        assert_eq!(lines, ["dropped a connection that stayed idle"]);
        drop(server);
        let mut reply = Vec::new();
        client.read_to_end(&mut reply).unwrap();
        assert!(reply.is_empty());
    }

    #[test]
    fn a_request_that_stops_halfway_is_dropped_once_the_connection_is_idle() {
        let tree = armed_tree();
        let runner = catalog_runner();
        let env = tree.env(&runner);
        let store = tree.open_store();
        let (server, mut client) = UnixStream::pair().unwrap();
        client.write_all(b"{\"op\":\"sta").unwrap();
        let flow = serve_connection(&env, &store, &server, impatient(), &mut |_: &str| {});
        assert_eq!(flow, Flow::Continue);
        drop(server);
        let mut reply = Vec::new();
        client.read_to_end(&mut reply).unwrap();
        assert!(reply.is_empty());
    }

    #[test]
    fn a_client_that_never_reads_cannot_hold_the_server_past_the_write_limit() {
        let tree = armed_tree();
        // Zones that add up to far more than the send buffer holds.
        let runner = FakeRunner::new(|_| {
            let zones: String = (0..400)
                .map(|index| format!("Region/City_{index:04}_{}\n", "x".repeat(40)))
                .collect();
            exit(0, &zones)
        });
        let env = tree.env(&runner);
        let store = tree.open_store();
        let (server, mut client) = UnixStream::pair().unwrap();
        // The kernel's smallest send buffer: the reply cannot be absorbed by it.
        sockopt::set_socket_send_buffer_size(&server, SMALL_SEND_BUFFER_BYTES).unwrap();
        client
            .write_all(b"{\"op\":\"catalog\",\"kind\":\"zones\"}\n")
            .unwrap();
        let mut lines = Vec::new();
        let flow = serve_connection(&env, &store, &server, impatient(), &mut |line: &str| {
            lines.push(line.to_owned());
        });
        assert_eq!(flow, Flow::Continue);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].starts_with("a reply could not be sent: "),
            "{lines:?}"
        );
        // The client reads nothing: it is still connected when the server gives up.
        drop(client);
    }

    #[test]
    fn a_connection_whose_limits_cannot_be_set_is_not_served() {
        let tree = armed_tree();
        let runner = catalog_runner();
        let env = tree.env(&runner);
        let store = tree.open_store();
        let (server, _client) = UnixStream::pair().unwrap();
        let mut lines = Vec::new();
        let zero = Limits {
            idle: Duration::ZERO,
            write: Duration::from_secs(1),
        };
        let flow = serve_connection(&env, &store, &server, zero, &mut |line: &str| {
            lines.push(line.to_owned());
        });
        assert_eq!(flow, Flow::Continue);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].starts_with("the time limits of a connection could not be set: "));
    }

    #[test]
    fn the_journal_of_a_connection_never_holds_what_the_client_wrote() {
        let tree = tree_with_crypttab(&passphrase_crypttab());
        let input = b"{\"op\":\"change_passphrase\",\"new\":\"correct horse battery\"}\nnot json correct horse battery\n";
        let (_, notes) = converse(&tree, &luks_only_runner(), input);
        assert_eq!(notes.len(), 1, "{notes:?}");
        for note in &notes {
            assert!(note.starts_with("change_passphrase: "), "{note}");
            assert!(!note.contains("correct horse"), "{note}");
        }
    }

    #[test]
    fn the_journal_of_a_set_password_never_holds_the_password() {
        let tree = armed_tree();
        store_state(&tree, &state_in(Phase::PendingPassword));
        let input = b"{\"op\":\"set_password\",\"password\":\"correct horse battery\"}\nnot json correct horse battery\n";
        let (_, notes) = converse(&tree, &failing_runner(), input);
        for note in &notes {
            assert!(!note.contains("correct horse"), "{note}");
        }
    }

    // The loop over the events of the accepting thread.

    /// A grace short enough for a test that waits for all of it.
    const SHORT_GRACE: Duration = Duration::from_millis(100);
    /// A grace no test reaches the end of.
    const LONG_GRACE: Duration = Duration::from_secs(10);

    /// A slot that a client holds.
    fn taken_slot() -> Slot {
        let slot = Slot::new();
        assert_eq!(slot.take(Duration::ZERO), Taking::Free);
        slot
    }

    fn is_taken(slot: &Slot) -> bool {
        *slot.taken.lock().unwrap()
    }

    fn drain(
        events: Receiver<Event>,
        slot: &Slot,
        handler: &mut Handler<'_>,
    ) -> (Result<Ended, ServerError>, Vec<String>) {
        let mut lines = Vec::new();
        let ended = drain_events(events, slot, handler, &mut |line: &str| {
            lines.push(line.to_owned());
        });
        (ended, lines)
    }

    #[test]
    fn events_are_handled_in_the_order_they_came_and_the_connection_frees_the_slot() {
        let (sender, events) = mpsc::sync_channel(8);
        let (stream, _peer) = UnixStream::pair().unwrap();
        sender.send(Event::Note("one".to_owned())).unwrap();
        sender.send(Event::Connection(stream)).unwrap();
        sender.send(Event::Note("two".to_owned())).unwrap();
        drop(sender);
        let slot = taken_slot();
        let mut taken_while_served = None;
        let (ended, lines) = drain(
            events,
            &slot,
            &mut |_: &UnixStream, journal: &mut dyn FnMut(&str)| {
                taken_while_served = Some(is_taken(&slot));
                journal("served");
                Flow::Continue
            },
        );
        assert_eq!(ended.unwrap(), Ended::NoMoreEvents);
        assert_eq!(lines, ["one", "served", "two"]);
        assert_eq!(taken_while_served, Some(true));
        assert!(!is_taken(&slot));
    }

    #[test]
    fn a_connection_that_asks_to_stop_ends_the_loop_and_keeps_the_slot_taken() {
        let (sender, events) = mpsc::sync_channel(8);
        let (stream, _peer) = UnixStream::pair().unwrap();
        sender.send(Event::Connection(stream)).unwrap();
        sender
            .send(Event::Note("never handled".to_owned()))
            .unwrap();
        let slot = taken_slot();
        let (ended, lines) = drain(
            events,
            &slot,
            &mut |_: &UnixStream, _: &mut dyn FnMut(&str)| Flow::Stop,
        );
        assert_eq!(ended.unwrap(), Ended::Stopped);
        assert!(lines.is_empty());
        assert!(is_taken(&slot));
    }

    #[test]
    fn a_failure_of_the_accepting_thread_ends_the_loop_with_its_error() {
        let (sender, events) = mpsc::sync_channel(8);
        sender
            .send(Event::Failed(io::ErrorKind::PermissionDenied.into()))
            .unwrap();
        let slot = Slot::new();
        let (ended, _) = drain(
            events,
            &slot,
            &mut |_: &UnixStream, _: &mut dyn FnMut(&str)| Flow::Continue,
        );
        match ended {
            Err(ServerError::Listener { source }) => {
                assert_eq!(source.kind(), io::ErrorKind::PermissionDenied);
            }
            other => panic!("{other:?}"),
        }
    }

    // Real sockets.

    /// The path of a socket directly inside `dir`. A unix socket path holds at
    /// most 107 bytes, and the temp dir a gate gives can be long.
    fn socket_path(dir: &TempDir) -> PathBuf {
        let path = dir.path().join("s");
        let length = path.as_os_str().len();
        assert!(
            length < MAX_SOCKET_PATH_BYTES,
            "the temp dir is too long for a unix socket path ({length} bytes, at most \
             {MAX_SOCKET_PATH_BYTES}): run the tests with a shorter TMPDIR: {}",
            path.display()
        );
        path
    }

    /// A listener on a fresh path, and a second handle on it to wake it with.
    fn bound_listener() -> (TempDir, PathBuf, UnixListener, UnixListener) {
        let dir = tempfile::tempdir().unwrap();
        let path = socket_path(&dir);
        let listener = UnixListener::bind(&path).unwrap();
        let waker = listener.try_clone().unwrap();
        (dir, path, listener, waker)
    }

    /// Ends the thread that accepts on `waker`'s socket when dropped, so a test
    /// that fails stops instead of waiting for it.
    struct WakeOnDrop(UnixListener);

    impl Drop for WakeOnDrop {
        fn drop(&mut self) {
            // The thread may be gone already, which is the aim.
            let _ = wake_acceptor(&self.0);
        }
    }

    fn read_to_end(stream: &mut UnixStream) -> Vec<u8> {
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).unwrap();
        bytes
    }

    fn read_line(stream: &mut UnixStream) -> String {
        let mut line = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            stream.read_exact(&mut byte).unwrap();
            line.push(byte[0]);
            if byte[0] == b'\n' {
                return String::from_utf8(line).unwrap();
            }
        }
    }

    #[test]
    fn a_caller_that_is_not_the_greeter_is_closed_with_no_reply_and_takes_no_slot() {
        let (_dir, path, listener, waker) = bound_listener();
        let slot = Slot::new();
        let (sender, events) = mpsc::sync_channel(8);
        thread::scope(|scope| {
            // Dropped before the scope waits for the thread that accepts.
            let _wake = WakeOnDrop(waker);
            scope.spawn(|| accept_loop(&listener, euid() + 1, &slot, SHORT_GRACE, sender));
            let mut client = UnixStream::connect(&path).unwrap();
            assert!(read_to_end(&mut client).is_empty());
            match events.recv().unwrap() {
                Event::Note(text) => {
                    assert_eq!(text, format!("refused a connection from uid {}", euid()));
                }
                other => panic!("{other:?}"),
            }
            assert!(!is_taken(&slot));
            // A second caller is refused the same way: the slot was never taken.
            let mut again = UnixStream::connect(&path).unwrap();
            assert!(read_to_end(&mut again).is_empty());
            assert!(matches!(events.recv().unwrap(), Event::Note(_)));
            assert!(!is_taken(&slot));
        });
    }

    #[test]
    fn the_first_greeter_connection_takes_the_slot_and_the_second_is_told_busy() {
        let (_dir, path, listener, waker) = bound_listener();
        let slot = Slot::new();
        let (sender, events) = mpsc::sync_channel(8);
        thread::scope(|scope| {
            // Dropped before the scope waits for the thread that accepts.
            let _wake = WakeOnDrop(waker);
            scope.spawn(|| accept_loop(&listener, euid(), &slot, SHORT_GRACE, sender));
            let _first = UnixStream::connect(&path).unwrap();
            let held = match events.recv().unwrap() {
                Event::Connection(stream) => stream,
                other => panic!("{other:?}"),
            };
            assert!(is_taken(&slot));
            let mut second = UnixStream::connect(&path).unwrap();
            assert_eq!(
                read_to_end(&mut second),
                b"{\"ok\":false,\"error\":\"busy\"}\n"
            );
            // The journal says it, once, and never holds a request.
            match events.recv().unwrap() {
                Event::Note(text) => assert_eq!(
                    text,
                    "told a second connection busy: the slot was still taken after 100 ms"
                ),
                other => panic!("{other:?}"),
            }
            // The client that was turned away never reached the serving thread.
            assert!(events.try_recv().is_err());
            // Once the slot is freed, the next client is handed over.
            slot.free();
            drop(held);
            let _third = UnixStream::connect(&path).unwrap();
            assert!(matches!(events.recv().unwrap(), Event::Connection(_)));
        });
    }

    #[test]
    fn a_client_that_comes_back_before_the_slot_is_freed_is_served_not_told_busy() {
        // The greeter closes a connection and opens the next at once; the serving
        // thread frees the slot a moment later, after it has seen the end of the
        // first one. The next client waits for that moment.
        let (_dir, path, listener, waker) = bound_listener();
        let slot = taken_slot();
        let (sender, events) = mpsc::sync_channel(8);
        thread::scope(|scope| {
            // Dropped before the scope waits for the thread that accepts.
            let _wake = WakeOnDrop(waker);
            scope.spawn(|| accept_loop(&listener, euid(), &slot, LONG_GRACE, sender));
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(100));
                slot.free();
            });
            let started = Instant::now();
            let _next = UnixStream::connect(&path).unwrap();
            loop {
                match events.recv().unwrap() {
                    Event::Connection(_) => break,
                    Event::Note(text) => {
                        assert!(text.starts_with("a second connection waited "), "{text}");
                    }
                    other => panic!("{other:?}"),
                }
            }
            // Served when the slot was freed, not when the grace ran out: a free
            // that does not wake the waiter leaves it to the end of the grace.
            assert!(started.elapsed() < LONG_GRACE);
            assert!(is_taken(&slot));
        });
    }

    #[test]
    fn a_second_client_that_is_still_there_after_the_grace_is_refused_and_the_first_keeps_the_slot()
    {
        let (_dir, path, listener, waker) = bound_listener();
        let slot = taken_slot();
        let (sender, events) = mpsc::sync_channel(8);
        thread::scope(|scope| {
            // Dropped before the scope waits for the thread that accepts.
            let _wake = WakeOnDrop(waker);
            scope.spawn(|| accept_loop(&listener, euid(), &slot, SHORT_GRACE, sender));
            let started = Instant::now();
            let mut second = UnixStream::connect(&path).unwrap();
            assert_eq!(
                read_to_end(&mut second),
                b"{\"ok\":false,\"error\":\"busy\"}\n"
            );
            assert!(started.elapsed() >= SHORT_GRACE);
            assert!(matches!(events.recv().unwrap(), Event::Note(_)));
            assert!(events.try_recv().is_err());
            assert!(is_taken(&slot));
        });
    }

    #[test]
    fn a_free_slot_is_taken_at_once_and_a_second_take_waits_for_the_grace() {
        let slot = Slot::new();
        assert_eq!(slot.take(LONG_GRACE), Taking::Free);
        let started = Instant::now();
        assert_eq!(slot.take(SHORT_GRACE), Taking::Refused);
        assert!(started.elapsed() >= SHORT_GRACE);
        assert!(is_taken(&slot));
    }

    #[test]
    fn a_slot_freed_during_the_grace_is_taken_by_the_one_that_waits() {
        let slot = taken_slot();
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(50));
                slot.free();
            });
            // Freed after about 50 ms: waited for that, or free already if this
            // thread was late; never refused, and never waited for the whole grace.
            let taking = slot.take(LONG_GRACE);
            assert!(
                matches!(taking, Taking::Free)
                    || matches!(taking, Taking::Waited(waited) if waited < LONG_GRACE),
                "{taking:?}"
            );
        });
        assert!(is_taken(&slot));
    }

    #[test]
    fn a_full_event_queue_drops_a_note_and_a_gone_serving_thread_is_noticed() {
        let (sender, events) = mpsc::sync_channel(1);
        assert!(note(&sender, "first".to_owned()));
        assert!(note(&sender, "dropped".to_owned()));
        assert!(matches!(events.recv().unwrap(), Event::Note(text) if text == "first"));
        assert!(events.try_recv().is_err());
        drop(events);
        assert!(!note(&sender, "nobody listens".to_owned()));
    }

    #[test]
    fn the_server_serves_one_client_at_a_time_and_ends_when_a_connection_asks_to_stop() {
        let tree = armed_tree();
        let runner = catalog_runner();
        let env = tree.env(&runner);
        let store = tree.open_store();
        let (_dir, path, listener, waker) = bound_listener();
        let mut served = 0;
        let mut lines = Vec::new();
        thread::scope(|scope| {
            scope.spawn(|| {
                let _wake = WakeOnDrop(waker);
                let status = b"{\"op\":\"status\"}\n";
                let mut first = UnixStream::connect(&path).unwrap();
                first.write_all(status).unwrap();
                assert_eq!(read_line(&mut first), STATUS_LINE);
                // The first client still holds the connection.
                let mut second = UnixStream::connect(&path).unwrap();
                assert_eq!(
                    read_to_end(&mut second),
                    b"{\"ok\":false,\"error\":\"busy\"}\n"
                );
                // Closing the first frees the slot before the client sees the end.
                first.shutdown(Shutdown::Write).unwrap();
                assert!(read_to_end(&mut first).is_empty());
                let mut third = UnixStream::connect(&path).unwrap();
                third.write_all(status).unwrap();
                assert_eq!(read_line(&mut third), STATUS_LINE);
                third.shutdown(Shutdown::Write).unwrap();
                assert!(read_to_end(&mut third).is_empty());
            });
            let result = run(
                listener,
                euid(),
                SHORT_GRACE,
                &mut |stream: &UnixStream, journal: &mut dyn FnMut(&str)| {
                    let flow = serve_connection(&env, &store, stream, patient(), journal);
                    served += 1;
                    if served == 2 {
                        Flow::Stop
                    } else {
                        flow
                    }
                },
                &mut |line: &str| lines.push(line.to_owned()),
            );
            assert!(result.is_ok(), "{result:?}");
        });
        assert_eq!(served, 2);
        // The one line is the second client's `busy`; the third found the slot free.
        assert_eq!(
            lines,
            ["told a second connection busy: the slot was still taken after 100 ms"]
        );
    }

    #[test]
    fn a_listener_that_is_shut_down_ends_the_server_with_an_error() {
        let tree = armed_tree();
        let runner = catalog_runner();
        let env = tree.env(&runner);
        let store = tree.open_store();
        let (_dir, _path, listener, waker) = bound_listener();
        wake_acceptor(&waker).unwrap();
        let result = serve(&env, &store, listener, euid(), patient(), &mut |_: &str| {});
        assert!(
            matches!(result, Err(ServerError::Listener { .. })),
            "{result:?}"
        );
    }

    // The socket systemd hands over.

    #[test]
    fn a_listener_at_the_expected_path_is_the_engines_socket() {
        let (_dir, path, listener, _waker) = bound_listener();
        check_listener(listener.as_fd(), &path).unwrap();
    }

    #[test]
    fn a_listener_at_another_path_is_refused() {
        let (_dir, _path, listener, _waker) = bound_listener();
        let result = check_listener(
            listener.as_fd(),
            Path::new("/run/hyprnux-firstboot/wizard.sock"),
        );
        assert!(matches!(
            result,
            Err(ServerError::NotTheSocket {
                reason: ListenerFault::OtherPath
            })
        ));
    }

    #[test]
    fn a_connected_stream_is_refused_as_not_listening() {
        let (stream, _peer) = UnixStream::pair().unwrap();
        let result = check_listener(stream.as_fd(), Path::new("/anywhere"));
        assert!(matches!(
            result,
            Err(ServerError::NotTheSocket {
                reason: ListenerFault::NotListening
            })
        ));
    }

    #[test]
    fn a_datagram_socket_is_refused_as_not_a_stream() {
        let socket = UnixDatagram::unbound().unwrap();
        let result = check_listener(socket.as_fd(), Path::new("/anywhere"));
        assert!(matches!(
            result,
            Err(ServerError::NotTheSocket {
                reason: ListenerFault::NotAStream
            })
        ));
    }

    #[test]
    fn a_descriptor_that_is_not_a_socket_is_refused() {
        let device: OwnedFd = File::open("/dev/null").unwrap().into();
        let result = check_listener(device.as_fd(), Path::new("/anywhere"));
        assert!(matches!(
            result,
            Err(ServerError::NotTheSocket {
                reason: ListenerFault::NotASocket
            })
        ));
    }

    #[test]
    fn a_listener_with_an_abstract_name_is_refused_as_having_no_path() {
        let name = format!("hyprnux-firstboot-test-{}", std::process::id());
        let address = SocketAddr::from_abstract_name(name.as_bytes()).unwrap();
        let listener = UnixListener::bind_addr(&address).unwrap();
        let result = check_listener(listener.as_fd(), Path::new("/anywhere"));
        assert!(matches!(
            result,
            Err(ServerError::NotTheSocket {
                reason: ListenerFault::NotAUnixPath
            })
        ));
    }

    #[test]
    fn a_refusal_names_the_reason_and_no_path() {
        let refusal = ServerError::NotTheSocket {
            reason: ListenerFault::NotListening,
        };
        assert_eq!(
            refusal.to_string(),
            "standard input is not the engine's socket: it is not listening"
        );
    }
}

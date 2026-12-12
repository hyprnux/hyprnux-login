//! The console front end of the first-boot engine: the questions of the
//! wizard, asked in plain English on a text terminal, for the machine where
//! the greeter cannot run.
//!
//! It is dull and robust on purpose: English only, no colour, no cursor
//! movement, one question per line, and nothing it cannot recover from. It
//! never uses the socket. Every request goes through the one `server::answer`
//! the server calls, so the gate, the state machine, the lock and every
//! validation are the engine's own. A request the engine refuses is shown as
//! one fixed sentence per error code and asked again; the console checks
//! nothing itself except that two typed secrets are equal. Nothing the engine
//! said is repeated on the terminal, and no secret, no value of a request and
//! no path is in a sentence, a note or an error.

use std::io;

use thiserror::Error;
use zeroize::Zeroizing;

use crate::catalog::Item;
use crate::collect::Env;
use crate::disk::DiskNeed;
use crate::prefill::{Prefill, Question};
use crate::server::answer;
use crate::state::{Phase, Step};
use crate::store::Store;
use crate::validate::{
    FullName, Hostname, LayoutName, LocaleName, Secret, UserName, VariantName, ZoneName,
    SECRET_MAX_BYTES,
};
use crate::wire::{Apply, CatalogKind, ErrorCode, Reply, Request};

/// The most entries of a catalogue shown at once.
const LIST_LIMIT: usize = 20;
/// How many refusals of one question the console puts up with before it gives
/// up, so the unit does not spin.
const MAX_REFUSALS: u8 = 5;
/// The longest line the terminal reads, in bytes, newline excluded.
const LINE_MAX_BYTES: usize = 4 * 1024;
/// The longest user name the console suggests, in characters.
const SUGGESTED_NAME_MAX: usize = 32;
/// The first character of a line that asks for a list of the choices.
const SEARCH_MARK: char = '?';

// What the console says: one table, one sentence for each error code and for
// each question. Nothing is built from what the engine said, and no sentence
// holds a value, a secret or a path.

/// The machine is closed: the gate says so.
const ALREADY_SET_UP: &str = "This machine is already set up.";
/// The first boot is closed.
const DONE: &str = "Setup complete. Press Enter to continue to the login screen.";
/// The prompt of the last Enter.
const PROMPT_ENTER: &str = "> ";
/// How the choices of a question are listed and searched.
const HINT_SEARCH: &str = "Type ? to list the choices, or ?text to search them.";
/// A search that finds nothing.
const NOTHING_FOUND: &str = "Nothing matches.";
/// What follows the number of entries a list leaves out.
const MORE_ENTRIES: &str = " more; type ?text to narrow the list.";
/// A line or a secret that is too long to be read.
const TOO_LONG: &str = "That is too long. Try another.";
/// What follows an answer the install configuration gave.
const FROM_INSTALL: &str = " (from the install configuration)";
/// What comes before the name of the account that waits for its password.
const WAITING_BEFORE: &str = "The account ";
/// What comes after the name of the account that waits for its password.
const WAITING_AFTER: &str = " is waiting for its password.";

/// The engine is busy with another client.
const BUSY: &str = "The setup is busy with another request. Try again.";
/// The engine is in another phase than the one the console thought.
const MOVED_ON: &str = "The setup moved on by itself. Checking where it stands.";
/// The engine did not understand the request.
const NOT_UNDERSTOOD: &str = "That could not be sent. Try another.";
/// A value the engine does not accept.
const NOT_ACCEPTED: &str = "That value is not accepted. Try another.";
/// The user name is in use.
const NAME_TAKEN: &str = "That user name is taken. Try another.";
/// The password quality check refused the password.
const PASSWORD_REJECTED: &str = "That password is too weak or too short. Try another.";
/// No disk opens with the passphrase given as the current one.
const WRONG_PASSPHRASE: &str = "The current passphrase does not open the disk.";
/// A disk has no free key slot.
const NO_KEYSLOT: &str =
    "A disk has no free key slot. Skipping is not possible here; ask for help.";
/// The engine failed.
const FAILED: &str = "The setup program failed. Ask for help.";

/// The label of the language question.
const LABEL_LANGUAGE: &str = "Language";
/// The label of the keyboard layout question.
const LABEL_KEYBOARD: &str = "Keyboard layout";
/// The label of the keyboard variant question.
const LABEL_VARIANT: &str = "Variant (Enter for none)";
/// The label of the time zone question.
const LABEL_TIMEZONE: &str = "Time zone";
/// The label of the computer name question.
const LABEL_HOSTNAME: &str = "Computer name";
/// The label of the full name question.
const LABEL_FULL_NAME: &str = "Full name";
/// The label of the user name question.
const LABEL_USER_NAME: &str = "User name";

/// The first prompt for the password.
const PROMPT_PASSWORD: &str = "Password: ";
/// The second prompt for the password.
const PROMPT_REPEAT_PASSWORD: &str = "Repeat the password: ";
/// The two typed passwords are not the same.
const PASSWORDS_DIFFER: &str = "The two passwords differ.";

/// The first line that explains the passphrase.
const PASSPHRASE_INTRO_FIRST: &str = "The disk of this computer needs a passphrase of your own.";
/// The second line that explains the passphrase.
const PASSPHRASE_INTRO_SECOND: &str =
    "Choose the passphrase that unlocks this computer at start-up.";
/// The first prompt for the new passphrase.
const PROMPT_PASSPHRASE: &str = "Passphrase: ";
/// The second prompt for the new passphrase.
const PROMPT_REPEAT_PASSPHRASE: &str = "Repeat the passphrase: ";
/// The two typed passphrases are not the same.
const PASSPHRASES_DIFFER: &str = "The two passphrases differ.";
/// What is said when the disk does not open by the key the installer left, and
/// the passphrase it has now is asked.
const PASSPHRASE_ALREADY_LOCKED: &str =
    "The disk is already locked by a passphrase. Type it so the new one can replace it.";
/// The prompt for the current passphrase.
const PROMPT_CURRENT_PASSPHRASE: &str = "Current passphrase: ";
/// The new passphrase cannot be one.
const PASSPHRASE_REFUSED: &str = "That passphrase is not accepted. Try a longer one.";
/// The new passphrase is the current one.
const PASSPHRASE_UNCHANGED: &str = "The new passphrase must differ from the current one.";

/// Why the console ends when the engine fails.
const REASON_INTERNAL: &str = "the engine failed";
/// Why the console ends when the engine answers what it cannot follow.
const REASON_UNEXPECTED: &str = "the engine answered something unexpected";
/// Why the console ends when no disk has a free key slot.
const REASON_NO_KEYSLOT: &str = "a disk has no free key slot";
/// Why the console ends when the passphrase given as the current one opens no
/// disk.
const REASON_WRONG_PASSPHRASE: &str = "the current passphrase of the disk was refused";

/// The sentence for each error code: exactly one entry per code.
const ERROR_SENTENCES: [(ErrorCode, &str); 10] = [
    (ErrorCode::AlreadyConfigured, ALREADY_SET_UP),
    (ErrorCode::Busy, BUSY),
    (ErrorCode::WrongState, MOVED_ON),
    (ErrorCode::InvalidRequest, NOT_UNDERSTOOD),
    (ErrorCode::InvalidValue, NOT_ACCEPTED),
    (ErrorCode::NameTaken, NAME_TAKEN),
    (ErrorCode::PasswordRejected, PASSWORD_REJECTED),
    (ErrorCode::WrongPassphrase, WRONG_PASSPHRASE),
    (ErrorCode::NoKeyslot, NO_KEYSLOT),
    (ErrorCode::Internal, FAILED),
];

/// The sentence the console says for `code`.
fn sentence_of(code: ErrorCode) -> &'static str {
    ERROR_SENTENCES
        .iter()
        .find(|(known, _)| *known == code)
        .map_or(FAILED, |(_, sentence)| *sentence)
}

/// Why a terminal could not ask.
#[derive(Debug, Error)]
pub enum TerminalError {
    /// The input ended.
    #[error("the input ended")]
    Closed,
    /// A secret was asked and the input is not a terminal.
    #[error("a secret was asked and the input is not a terminal")]
    NotATerminal,
    /// Reading or writing failed.
    #[error("input or output failed: {0}")]
    Io(#[from] io::Error),
    /// A line over 4 KiB, or a secret over 511 bytes. The line was read to its
    /// end and dropped.
    #[error("the line is too long")]
    TooLong,
}

/// What the console talks to. [`SystemTerminal`] is the real one; the tests
/// give a scripted one.
pub trait Terminal {
    /// Shows `text` on a line of its own.
    fn say(&mut self, text: &str);

    /// Shows `prompt`, with no newline after it, and reads one line of answer,
    /// without its newline.
    fn ask(&mut self, prompt: &str) -> Result<String, TerminalError>;

    /// Like [`Terminal::ask`] for a secret: nothing typed is shown, and the
    /// answer is in a buffer that is wiped when dropped. Only a terminal can
    /// ask for a secret.
    fn ask_secret(&mut self, prompt: &str) -> Result<Zeroizing<Vec<u8>>, TerminalError>;
}

/// The terminal of the process: the standard input and output.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemTerminal;

impl SystemTerminal {
    /// The terminal of this process.
    pub fn new() -> SystemTerminal {
        SystemTerminal
    }
}

impl Terminal for SystemTerminal {
    fn say(&mut self, text: &str) {
        // A closed output leaves nowhere to say it; the next question finds the
        // input closed too and reports that.
        let _ = tty::write_text(&[text, "\n"]);
    }

    fn ask(&mut self, prompt: &str) -> Result<String, TerminalError> {
        tty::write_text(&[prompt])?;
        let line = tty::read_line(LINE_MAX_BYTES)?;
        // A line that is not UTF-8 gets replacement characters, which no rule
        // of the engine accepts.
        let text = String::from_utf8_lossy(&line);
        Ok(text.trim_end_matches('\r').to_owned())
    }

    fn ask_secret(&mut self, prompt: &str) -> Result<Zeroizing<Vec<u8>>, TerminalError> {
        tty::read_secret(prompt, SECRET_MAX_BYTES)
    }
}

/// The one place that touches the terminal: bounded reads of the standard
/// input, byte by byte so nothing is left in a buffer of the standard
/// library, and the echo switched off for a secret. It uses only the safe
/// calls of rustix.
mod tty {
    use std::io::{self, Write};

    use rustix::io::Errno;
    use rustix::stdio::stdin;
    use rustix::termios::{isatty, tcgetattr, tcsetattr, LocalModes, OptionalActions, Termios};
    use zeroize::Zeroizing;

    use super::TerminalError;

    /// Writes `parts` to the standard output, in order, and flushes it.
    pub(super) fn write_text(parts: &[&str]) -> io::Result<()> {
        let mut out = io::stdout().lock();
        for part in parts {
            out.write_all(part.as_bytes())?;
        }
        out.flush()
    }

    /// The error for a failed call of the system.
    fn failed(errno: Errno) -> TerminalError {
        TerminalError::Io(io::Error::from(errno))
    }

    /// Reads one line of the standard input, without its newline, into a
    /// buffer of its final size that is wiped when dropped. At most `limit`
    /// bytes are kept: a longer line is read to its end and dropped. The end
    /// of the input after some bytes ends the line; before any, it is
    /// [`TerminalError::Closed`].
    pub(super) fn read_line(limit: usize) -> Result<Zeroizing<Vec<u8>>, TerminalError> {
        let mut line = Zeroizing::new(Vec::with_capacity(limit));
        let mut byte = Zeroizing::new([0u8; 1]);
        let mut too_long = false;
        loop {
            match rustix::io::read(stdin(), &mut byte[..]) {
                Ok(0) => {
                    if line.is_empty() && !too_long {
                        return Err(TerminalError::Closed);
                    }
                    break;
                }
                Ok(_) => {
                    if byte[0] == b'\n' {
                        break;
                    }
                    if line.len() < limit {
                        line.push(byte[0]);
                    } else {
                        too_long = true;
                    }
                }
                Err(errno) if errno == Errno::INTR => {}
                Err(errno) => return Err(failed(errno)),
            }
        }
        if too_long {
            Err(TerminalError::TooLong)
        } else {
            Ok(line)
        }
    }

    /// The terminal with the echo switched off. Dropping it puts the
    /// attributes back, on every path, an error and a panic included.
    struct EchoOff {
        /// The attributes the terminal had.
        saved: Termios,
    }

    impl EchoOff {
        /// Clears `ECHO` and leaves every other attribute as it is.
        fn start() -> Result<EchoOff, TerminalError> {
            let saved = tcgetattr(stdin()).map_err(failed)?;
            let mut quiet = saved.clone();
            quiet.local_modes.remove(LocalModes::ECHO);
            tcsetattr(stdin(), OptionalActions::Now, &quiet).map_err(failed)?;
            Ok(EchoOff { saved })
        }
    }

    impl Drop for EchoOff {
        fn drop(&mut self) {
            // Nothing more can be done when the attributes cannot be put back.
            let _ = tcsetattr(stdin(), OptionalActions::Now, &self.saved);
        }
    }

    /// Shows `prompt`, reads a secret of at most `limit` bytes with the echo
    /// off and ends the line the person typed on. The input must be a
    /// terminal.
    pub(super) fn read_secret(
        prompt: &str,
        limit: usize,
    ) -> Result<Zeroizing<Vec<u8>>, TerminalError> {
        if !isatty(stdin()) {
            return Err(TerminalError::NotATerminal);
        }
        // The echo goes off before the prompt shows, so nothing typed ahead of
        // the prompt is ever displayed.
        let quiet = EchoOff::start()?;
        write_text(&[prompt])?;
        let read = read_line(limit);
        drop(quiet);
        // The Enter key was not echoed. If the output is gone, so is the
        // person's screen: nothing more can be done.
        let _ = write_text(&["\n"]);
        read
    }
}

/// How the dialogue ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The first boot is closed: the person confirmed the end.
    Finished,
    /// The machine was already set up, or became so: there is nothing to ask.
    AlreadyConfigured,
}

/// Why the dialogue could not go on. No value holds anything the person typed
/// or the engine said.
#[derive(Debug, Error)]
pub enum ConsoleError {
    /// The terminal failed or closed.
    #[error("terminal: {0}")]
    Terminal(#[from] TerminalError),
    /// The engine failed or answered what the console cannot follow. The text
    /// is a fixed reason.
    #[error("the engine could not go on: {0}")]
    Engine(String),
    /// One question was refused too many times in a row.
    #[error("too many refused answers to one question")]
    GaveUp,
}

/// Why a step of the dialogue ends without a value.
enum Stop {
    /// Go back to the `status` round.
    Restart,
    /// The dialogue is over, whole.
    Over(Outcome),
    /// The dialogue fails.
    Fail(ConsoleError),
}

impl From<ConsoleError> for Stop {
    fn from(error: ConsoleError) -> Stop {
        Stop::Fail(error)
    }
}

impl From<TerminalError> for Stop {
    fn from(error: TerminalError) -> Stop {
        Stop::Fail(ConsoleError::Terminal(error))
    }
}

/// The failure of the dialogue that is the engine's, with a fixed `reason`.
fn engine(reason: &str) -> Stop {
    Stop::Fail(ConsoleError::Engine(reason.to_owned()))
}

/// How many refusals of one question there were in a row.
#[derive(Debug, Default)]
struct Tries {
    /// The refusals so far.
    count: u8,
}

impl Tries {
    /// Counts one more refusal; the last one allowed gives up.
    fn refused(&mut self) -> Result<(), ConsoleError> {
        self.count += 1;
        if self.count >= MAX_REFUSALS {
            Err(ConsoleError::GaveUp)
        } else {
            Ok(())
        }
    }

    /// Forgets the refusals: the engine accepted something.
    fn clear(&mut self) {
        self.count = 0;
    }
}

/// What the engine made of an answer.
enum Verdict {
    /// It took the answer.
    Accepted,
    /// It refused the answer with this code; the sentence is said and the
    /// refusal counted.
    Refused(ErrorCode),
}

/// What a `status` answer says.
struct Status {
    /// The phase of the first boot.
    phase: Phase,
    /// The account the engine names, if any.
    user: Option<String>,
    /// The steps already applied.
    applied: Vec<Step>,
    /// What the install left for the questions.
    prefill: Prefill,
    /// Whether the passphrase screen applies.
    disk: DiskNeed,
}

/// What the install left for a question, and whether it is taken without
/// asking.
struct Offer {
    /// The value the install gave.
    value: Option<String>,
    /// Whether the value is applied without a question.
    silent: bool,
}

impl Offer {
    /// The offer for `question`: its value is taken without a question unless
    /// the install asks for a confirmation.
    fn new(question: Question, prefill: &Prefill) -> Offer {
        let value = given(question, prefill);
        let silent = value.is_some() && !prefill.confirm.contains(&question);
        Offer { value, silent }
    }

    /// Drops the value when it is the one that was refused.
    fn forget(&mut self, refused: &str) {
        if self.value.as_deref() == Some(refused) {
            self.value = None;
        }
    }
}

/// The choices of a question, fetched from the engine once, on the first
/// search.
struct Listing {
    /// The catalogue of the question; none for a question that has no list.
    kind: Option<CatalogKind>,
    /// The entries, once fetched.
    items: Option<Vec<Item>>,
}

impl Listing {
    /// The listing of `question`.
    fn of(question: Question) -> Listing {
        let kind = match question {
            Question::Language => Some(CatalogKind::Languages),
            Question::Keyboard => Some(CatalogKind::Layouts),
            Question::Timezone => Some(CatalogKind::Zones),
            Question::Hostname => None,
        };
        Listing { kind, items: None }
    }
}

/// What the passphrase screen has collected so far. The secrets stay in
/// buffers that are wiped when dropped; each request gets its own copy, which
/// the request wipes in turn.
#[derive(Default)]
struct Typed {
    /// The new passphrase, once typed twice the same.
    new: Option<Zeroizing<Vec<u8>>>,
    /// The current passphrase of the disk, once the disk refused to open by
    /// the key the installer left and the person was asked.
    old: Option<Zeroizing<Vec<u8>>>,
}

/// The state of one dialogue.
struct Console<'a> {
    /// What the engine works against.
    env: &'a Env<'a>,
    /// The state store.
    store: &'a Store,
    /// Where the questions are asked.
    terminal: &'a mut dyn Terminal,
    /// Where the notes of the engine go.
    journal: &'a mut dyn FnMut(&str),
    /// The times the dialogue went back to the `status` round in a row.
    restarts: Tries,
    /// Whether the way to list the choices was said already.
    hinted: bool,
}

/// Asks the questions of the wizard on `terminal` until the first boot is
/// closed, the machine turns out to be set up, or the dialogue cannot go on.
///
/// Every request goes through the engine's own entry, so the gate, the phases
/// and the validation are its. The notes of its answers go to `journal`, never
/// to the terminal. A `status` request opens each round and its answer decides
/// what is asked: what was applied is not asked again, what the install gave
/// is applied without a question unless it asks for a confirmation, and a
/// machine whose account waits for its password is asked for the password
/// alone.
pub fn run(
    env: &Env<'_>,
    store: &Store,
    terminal: &mut dyn Terminal,
    journal: &mut dyn FnMut(&str),
) -> Result<Outcome, ConsoleError> {
    let mut console = Console {
        env,
        store,
        terminal,
        journal,
        restarts: Tries::default(),
        hinted: false,
    };
    console.dialogue()
}

impl Console<'_> {
    /// Rounds of questions until one ends the dialogue.
    fn dialogue(&mut self) -> Result<Outcome, ConsoleError> {
        loop {
            match self.round() {
                Ok(outcome) | Err(Stop::Over(outcome)) => return Ok(outcome),
                Err(Stop::Restart) => {}
                Err(Stop::Fail(error)) => return Err(error),
            }
        }
    }

    /// One round: what `status` says decides what is asked.
    fn round(&mut self) -> Result<Outcome, Stop> {
        let status = self.status()?;
        match status.phase {
            Phase::Fresh => {
                self.settings(&status)?;
                self.account(&status.prefill)?;
                self.password()?;
            }
            Phase::PendingPassword => {
                let Some(name) = status.user.as_deref() else {
                    return Err(engine(REASON_UNEXPECTED));
                };
                let sentence = format!("{WAITING_BEFORE}{}{WAITING_AFTER}", printable(name));
                self.say(&sentence);
                self.password()?;
            }
            Phase::AccountReady => {}
            Phase::Done => return Err(engine(REASON_UNEXPECTED)),
        }
        self.finish()
    }

    /// Says `text` on a line of its own.
    fn say(&mut self, text: &str) {
        self.terminal.say(text);
    }

    /// Sends `request` through the engine's entry and returns its reply. The
    /// notes of the answer go to the journal.
    fn exchange(&mut self, request: &Request) -> Reply {
        let answered = answer(self.env, self.store, request);
        for note in &answered.notes {
            (self.journal)(note.as_str());
        }
        answered.reply
    }

    /// Like [`Console::exchange`] for a request that changes something: an
    /// accepted one ends the run of restarts.
    fn mutate(&mut self, request: &Request) -> Reply {
        let reply = self.exchange(request);
        if reply == Reply::Ok {
            self.restarts.clear();
        }
        reply
    }

    /// The way back to the `status` round, unless it was taken too often in a
    /// row.
    fn restart(&mut self) -> Stop {
        match self.restarts.refused() {
            Ok(()) => Stop::Restart,
            Err(error) => Stop::Fail(error),
        }
    }

    /// The `status` of the engine.
    fn status(&mut self) -> Result<Status, Stop> {
        match self.exchange(&Request::Status) {
            Reply::Status {
                phase,
                user,
                applied,
                prefill,
                disk,
            } => Ok(Status {
                phase,
                user,
                applied,
                prefill,
                disk,
            }),
            Reply::Error(code) => Err(self.stop_for(code)),
            Reply::Ok | Reply::Catalog { .. } => Err(engine(REASON_UNEXPECTED)),
        }
    }

    /// Says the sentence of `code` and gives the end the dialogue comes to
    /// when the engine refuses something that cannot be asked again.
    fn stop_for(&mut self, code: ErrorCode) -> Stop {
        self.say(sentence_of(code));
        match code {
            ErrorCode::AlreadyConfigured => Stop::Over(Outcome::AlreadyConfigured),
            ErrorCode::WrongState => self.restart(),
            ErrorCode::Internal => engine(REASON_INTERNAL),
            ErrorCode::NoKeyslot => engine(REASON_NO_KEYSLOT),
            ErrorCode::WrongPassphrase => engine(REASON_WRONG_PASSPHRASE),
            ErrorCode::Busy
            | ErrorCode::InvalidRequest
            | ErrorCode::InvalidValue
            | ErrorCode::NameTaken
            | ErrorCode::PasswordRejected => engine(REASON_UNEXPECTED),
        }
    }

    /// What the engine's `reply` to an answer means. A refusal that can be
    /// asked again is said and counted in `tries`; every other refusal ends
    /// the round or the dialogue.
    fn judge(&mut self, reply: Reply, tries: &mut Tries) -> Result<Verdict, Stop> {
        match reply {
            Reply::Ok => Ok(Verdict::Accepted),
            Reply::Error(code) if can_ask_again(code) => {
                self.refuse(code, tries)?;
                Ok(Verdict::Refused(code))
            }
            Reply::Error(code) => Err(self.stop_for(code)),
            Reply::Status { .. } | Reply::Catalog { .. } => Err(engine(REASON_UNEXPECTED)),
        }
    }

    /// Says the sentence of `code` and counts the refusal.
    fn refuse(&mut self, code: ErrorCode, tries: &mut Tries) -> Result<(), Stop> {
        self.refuse_with(sentence_of(code), tries)
    }

    /// Says `sentence` and counts the refusal.
    fn refuse_with(&mut self, sentence: &str, tries: &mut Tries) -> Result<(), Stop> {
        self.say(sentence);
        tries.refused()?;
        Ok(())
    }

    // The settings: language, keyboard, time zone, computer name, passphrase.

    /// The questions of the settings that are not applied yet, then the
    /// passphrase when the disk needs it.
    fn settings(&mut self, status: &Status) -> Result<(), Stop> {
        for question in Question::ALL {
            if status.applied.contains(&question.step()) {
                continue;
            }
            self.settle(question, &status.prefill)?;
            if question == Question::Keyboard && status.applied.contains(&Step::Passphrase) {
                // A new keyboard takes the passphrase step back: look again at
                // what is left to ask.
                return Err(self.restart());
            }
        }
        if status.disk == DiskNeed::Needed && !status.applied.contains(&Step::Passphrase) {
            self.passphrase()?;
        }
        Ok(())
    }

    /// Asks one question until the engine takes an answer.
    fn settle(&mut self, question: Question, prefill: &Prefill) -> Result<(), Stop> {
        let mut tries = Tries::default();
        let mut offer = Offer::new(question, prefill);
        let mut listing = Listing::of(question);
        loop {
            let (text, silent) = self.next_text(question, &mut offer, &mut listing)?;
            let verdict = match self.build(question, &text, silent)? {
                Some(request) => {
                    let reply = self.mutate(&request);
                    self.judge(reply, &mut tries)?
                }
                None => {
                    self.refuse(ErrorCode::InvalidValue, &mut tries)?;
                    Verdict::Refused(ErrorCode::InvalidValue)
                }
            };
            match verdict {
                Verdict::Accepted => return Ok(()),
                Verdict::Refused(_) => offer.forget(&text),
            }
        }
    }

    /// The next answer to `question`, and whether it is the install's, taken
    /// without a question.
    fn next_text(
        &mut self,
        question: Question,
        offer: &mut Offer,
        listing: &mut Listing,
    ) -> Result<(String, bool), Stop> {
        if offer.silent {
            offer.silent = false;
            if let Some(value) = offer.value.as_deref() {
                let line = format!("{}: {}{FROM_INSTALL}", label_of(question), printable(value));
                self.say(&line);
                return Ok((value.to_owned(), true));
            }
        }
        let text = self.choose(question, offer.value.as_deref(), listing)?;
        Ok((text, false))
    }

    /// Asks for the answer to `question`, with `default` taken by an empty
    /// line. A line that starts with `?` lists or searches the choices when
    /// the question has a list.
    fn choose(
        &mut self,
        question: Question,
        default: Option<&str>,
        listing: &mut Listing,
    ) -> Result<String, Stop> {
        if listing.kind.is_some() && !self.hinted {
            self.hinted = true;
            self.say(HINT_SEARCH);
        }
        let prompt = prompt_for(label_of(question), default);
        loop {
            let line = self.ask_line(&prompt)?;
            if listing.kind.is_some() {
                if let Some(search) = line.strip_prefix(SEARCH_MARK) {
                    self.search(listing, search.trim())?;
                    continue;
                }
            }
            if line.is_empty() {
                return Ok(default.unwrap_or_default().to_owned());
            }
            return Ok(line);
        }
    }

    /// Lists the entries of the catalogue of `listing` that contain `text`,
    /// fetching the catalogue the first time.
    fn search(&mut self, listing: &mut Listing, text: &str) -> Result<(), Stop> {
        let Some(kind) = listing.kind.clone() else {
            return Ok(());
        };
        if listing.items.is_none() {
            listing.items = Some(self.fetch(&kind)?);
        }
        if let Some(items) = listing.items.as_deref() {
            self.show(items, text);
        }
        Ok(())
    }

    /// The entries of the catalogue of `kind`.
    fn fetch(&mut self, kind: &CatalogKind) -> Result<Vec<Item>, Stop> {
        match self.exchange(&Request::Catalog(kind.clone())) {
            Reply::Catalog { items, .. } => Ok(items),
            Reply::Error(code) => Err(self.stop_for(code)),
            Reply::Ok | Reply::Status { .. } => Err(engine(REASON_UNEXPECTED)),
        }
    }

    /// Says the first entries of `items` that contain `text`, whatever its
    /// case, one to a line.
    fn show(&mut self, items: &[Item], text: &str) {
        let needle = text.to_lowercase();
        let found: Vec<&Item> = items
            .iter()
            .filter(|item| matches_search(item, &needle))
            .collect();
        if found.is_empty() {
            self.say(NOTHING_FOUND);
            return;
        }
        for item in found.iter().take(LIST_LIMIT) {
            let line = describe(item);
            self.say(&line);
        }
        if found.len() > LIST_LIMIT {
            let line = format!("{}{MORE_ENTRIES}", found.len() - LIST_LIMIT);
            self.say(&line);
        }
    }

    /// The request that applies `text` as the answer to `question`. A text
    /// that breaks the rule of its value, or a layout the engine does not
    /// list, is none: the refusal is the caller's to say.
    ///
    /// A layout the install gave is applied with its default variant. A layout
    /// the person gave is followed by its variants, when it has some.
    fn build(
        &mut self,
        question: Question,
        text: &str,
        silent: bool,
    ) -> Result<Option<Request>, Stop> {
        let setting = match question {
            Question::Language => LocaleName::parse(text).ok().map(Apply::Language),
            Question::Timezone => ZoneName::parse(text).ok().map(Apply::Timezone),
            Question::Hostname => Hostname::parse(text).ok().map(Apply::Hostname),
            Question::Keyboard => return self.keyboard_request(text, silent),
        };
        Ok(setting.map(Request::Apply))
    }

    /// The request that applies the layout `text`, with the variant the person
    /// picks unless the install gave the layout.
    fn keyboard_request(&mut self, text: &str, silent: bool) -> Result<Option<Request>, Stop> {
        let Ok(layout) = LayoutName::parse(text) else {
            return Ok(None);
        };
        let variant = if silent {
            None
        } else {
            let Some(items) = self.variants_of(&layout)? else {
                return Ok(None);
            };
            if items.is_empty() {
                None
            } else {
                match self.choose_variant(&items)? {
                    None => None,
                    Some(name) => match VariantName::parse(&name) {
                        Ok(variant) => Some(variant),
                        Err(_) => return Ok(None),
                    },
                }
            }
        };
        Ok(Some(Request::Apply(Apply::Keyboard { layout, variant })))
    }

    /// The variants of `layout`; none when the engine does not list the
    /// layout.
    fn variants_of(&mut self, layout: &LayoutName) -> Result<Option<Vec<Item>>, Stop> {
        let kind = CatalogKind::Variants {
            layout: layout.clone(),
        };
        match self.exchange(&Request::Catalog(kind)) {
            Reply::Catalog { items, .. } => Ok(Some(items)),
            Reply::Error(ErrorCode::InvalidValue) => Ok(None),
            Reply::Error(code) => Err(self.stop_for(code)),
            Reply::Ok | Reply::Status { .. } => Err(engine(REASON_UNEXPECTED)),
        }
    }

    /// Asks for one of `items`, or none for the layout's default.
    fn choose_variant(&mut self, items: &[Item]) -> Result<Option<String>, Stop> {
        let prompt = prompt_for(LABEL_VARIANT, None);
        loop {
            let line = self.ask_line(&prompt)?;
            if let Some(search) = line.strip_prefix(SEARCH_MARK) {
                self.show(items, search.trim());
                continue;
            }
            return Ok(if line.is_empty() { None } else { Some(line) });
        }
    }

    // The account and its password.

    /// Asks for the full name and the user name, and has the engine create the
    /// account.
    fn account(&mut self, prefill: &Prefill) -> Result<(), Stop> {
        let full_name = self.full_name(prefill)?;
        let mut offered = prefill
            .name
            .as_ref()
            .map(|name| name.as_str().to_owned())
            .or_else(|| suggest_user_name(full_name.as_str()));
        let mut tries = Tries::default();
        loop {
            let prompt = prompt_for(LABEL_USER_NAME, offered.as_deref());
            let typed = self.ask_line(&prompt)?;
            let text = if typed.is_empty() {
                offered.clone().unwrap_or_default()
            } else {
                typed
            };
            let verdict = match UserName::parse(&text) {
                Ok(name) => {
                    let request = Request::CreateAccount {
                        name,
                        full_name: full_name.clone(),
                    };
                    let reply = self.mutate(&request);
                    self.judge(reply, &mut tries)?
                }
                Err(_) => {
                    self.refuse(ErrorCode::InvalidValue, &mut tries)?;
                    Verdict::Refused(ErrorCode::InvalidValue)
                }
            };
            if matches!(verdict, Verdict::Accepted) {
                return Ok(());
            }
            if offered.as_deref() == Some(text.as_str()) {
                offered = None;
            }
        }
    }

    /// Asks for the full name; the install's is the default.
    fn full_name(&mut self, prefill: &Prefill) -> Result<FullName, Stop> {
        let offered = prefill
            .full_name
            .as_ref()
            .map(|name| name.as_str().to_owned());
        let prompt = prompt_for(LABEL_FULL_NAME, offered.as_deref());
        let mut tries = Tries::default();
        loop {
            let typed = self.ask_line(&prompt)?;
            let text = if typed.is_empty() {
                offered.clone().unwrap_or_default()
            } else {
                typed
            };
            match FullName::parse(&text) {
                Ok(name) => return Ok(name),
                Err(_) => self.refuse(ErrorCode::InvalidValue, &mut tries)?,
            }
        }
    }

    /// Asks for the password twice and has the engine set it, until it takes
    /// one.
    fn password(&mut self) -> Result<(), Stop> {
        let mut tries = Tries::default();
        loop {
            let typed = self.typed_twice(
                PROMPT_PASSWORD,
                PROMPT_REPEAT_PASSWORD,
                PASSWORDS_DIFFER,
                &mut tries,
            )?;
            let Ok(password) = Secret::new_password(typed) else {
                self.refuse(ErrorCode::PasswordRejected, &mut tries)?;
                continue;
            };
            let reply = self.mutate(&Request::SetPassword { password });
            match self.judge(reply, &mut tries)? {
                Verdict::Accepted => return Ok(()),
                // The engine put the account back to nothing: the status round
                // says where things stand.
                Verdict::Refused(ErrorCode::InvalidValue) => return Err(self.restart()),
                Verdict::Refused(_) => {}
            }
        }
    }

    // The disk passphrase.

    /// Explains the passphrase, asks for the new one and has the engine change
    /// it, until it does. The first attempt carries no current passphrase: the
    /// disk opens by the key file the installer left. When the disk refuses
    /// that, the current passphrase is asked and the attempt is made again with
    /// it; one the disk refuses is asked again. Every refusal counts toward the
    /// same bound as the refusals of any question.
    fn passphrase(&mut self) -> Result<(), Stop> {
        self.say(PASSPHRASE_INTRO_FIRST);
        self.say(PASSPHRASE_INTRO_SECOND);
        let mut tries = Tries::default();
        let mut typed = Typed::default();
        let mut current_asked = false;
        loop {
            if typed.new.is_none() {
                typed.new = Some(self.typed_twice(
                    PROMPT_PASSPHRASE,
                    PROMPT_REPEAT_PASSPHRASE,
                    PASSPHRASES_DIFFER,
                    &mut tries,
                )?);
            }
            if current_asked && typed.old.is_none() {
                typed.old = Some(self.typed_once(PROMPT_CURRENT_PASSPHRASE, &mut tries)?);
            }
            let new = match typed
                .new
                .as_ref()
                .map(|bytes| Secret::new_password(Zeroizing::new(bytes.to_vec())))
            {
                Some(Ok(secret)) => secret,
                Some(Err(_)) => {
                    typed.new = None;
                    self.refuse_with(PASSPHRASE_REFUSED, &mut tries)?;
                    continue;
                }
                None => continue,
            };
            let old = match typed
                .old
                .as_ref()
                .map(|bytes| Secret::new_old_key(Zeroizing::new(bytes.to_vec())))
            {
                Some(Ok(secret)) => Some(secret),
                Some(Err(_)) => {
                    typed.old = None;
                    self.refuse(ErrorCode::InvalidValue, &mut tries)?;
                    continue;
                }
                None => None,
            };
            let asked_with_current = old.is_some();
            let reply = self.mutate(&Request::ChangePassphrase { old, new });
            match reply {
                Reply::Error(ErrorCode::WrongPassphrase) if !asked_with_current => {
                    self.refuse_with(PASSPHRASE_ALREADY_LOCKED, &mut tries)?;
                    current_asked = true;
                }
                // The current passphrase was given and opens nothing: it is asked
                // again, and the new one stays typed. Ending here would leave
                // tty1 without a console until the next boot for one mistyped
                // phrase.
                Reply::Error(ErrorCode::WrongPassphrase) => {
                    self.refuse(ErrorCode::WrongPassphrase, &mut tries)?;
                    typed.old = None;
                }
                Reply::Error(ErrorCode::InvalidValue) => {
                    // The engine says the two are the same. The disk did not open
                    // by the new one, so the current one typed cannot be the disk's:
                    // both are asked again.
                    self.refuse_with(PASSPHRASE_UNCHANGED, &mut tries)?;
                    typed.new = None;
                    typed.old = None;
                }
                other => {
                    if matches!(self.judge(other, &mut tries)?, Verdict::Accepted) {
                        return Ok(());
                    }
                }
            }
        }
    }

    // The end.

    /// Closes the first boot and waits for the Enter that ends the console.
    fn finish(&mut self) -> Result<Outcome, Stop> {
        let mut tries = Tries::default();
        loop {
            let reply = self.mutate(&Request::Finish);
            if matches!(self.judge(reply, &mut tries)?, Verdict::Accepted) {
                break;
            }
        }
        self.say(DONE);
        // What is typed does not matter, and neither does a closed input: the
        // first boot is over.
        let _ignored = self.terminal.ask(PROMPT_ENTER);
        Ok(Outcome::Finished)
    }

    // Reading what the person types.

    /// Asks for a line, without the blanks around it. A line that is too long
    /// is refused and asked again.
    fn ask_line(&mut self, prompt: &str) -> Result<String, Stop> {
        let mut tries = Tries::default();
        loop {
            match self.terminal.ask(prompt) {
                Ok(line) => return Ok(line.trim().to_owned()),
                Err(TerminalError::TooLong) => self.refuse_with(TOO_LONG, &mut tries)?,
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// Asks for a secret once. A secret that is too long is refused: none.
    fn secret_once(
        &mut self,
        prompt: &str,
        tries: &mut Tries,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, Stop> {
        match self.terminal.ask_secret(prompt) {
            Ok(secret) => Ok(Some(secret)),
            Err(TerminalError::TooLong) => {
                self.refuse_with(TOO_LONG, tries)?;
                Ok(None)
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Asks for a secret until one is read.
    fn typed_once(&mut self, prompt: &str, tries: &mut Tries) -> Result<Zeroizing<Vec<u8>>, Stop> {
        loop {
            if let Some(secret) = self.secret_once(prompt, tries)? {
                return Ok(secret);
            }
        }
    }

    /// Asks for a secret twice, until both are the same. The one check the
    /// console makes itself.
    fn typed_twice(
        &mut self,
        first: &str,
        again: &str,
        differ: &str,
        tries: &mut Tries,
    ) -> Result<Zeroizing<Vec<u8>>, Stop> {
        loop {
            let one = self.typed_once(first, tries)?;
            let two = self.typed_once(again, tries)?;
            if one.as_slice() == two.as_slice() {
                return Ok(one);
            }
            self.refuse_with(differ, tries)?;
        }
    }
}

/// Whether a refusal with `code` is answered by asking the same question again.
fn can_ask_again(code: ErrorCode) -> bool {
    matches!(
        code,
        ErrorCode::Busy
            | ErrorCode::InvalidRequest
            | ErrorCode::InvalidValue
            | ErrorCode::NameTaken
            | ErrorCode::PasswordRejected
    )
}

/// The label of `question`.
fn label_of(question: Question) -> &'static str {
    match question {
        Question::Language => LABEL_LANGUAGE,
        Question::Keyboard => LABEL_KEYBOARD,
        Question::Timezone => LABEL_TIMEZONE,
        Question::Hostname => LABEL_HOSTNAME,
    }
}

/// The value the install gave for `question`, as text.
fn given(question: Question, prefill: &Prefill) -> Option<String> {
    match question {
        Question::Language => prefill
            .language
            .as_ref()
            .map(|value| value.as_str().to_owned()),
        Question::Keyboard => prefill
            .keyboard
            .as_ref()
            .map(|value| value.as_str().to_owned()),
        Question::Timezone => prefill
            .timezone
            .as_ref()
            .map(|value| value.as_str().to_owned()),
        Question::Hostname => prefill
            .hostname
            .as_ref()
            .map(|value| value.as_str().to_owned()),
    }
}

/// The prompt for `label`, with `default` in brackets when there is one.
fn prompt_for(label: &str, default: Option<&str>) -> String {
    match default {
        Some(value) => format!("{label} [{}]: ", printable(value)),
        None => format!("{label}: "),
    }
}

/// `text` with every control character replaced by a blank: nothing the
/// engine or the system names can move the cursor or change the colour.
fn printable(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

/// The line that shows `item` in a list: its id and, when it has another one,
/// its name.
fn describe(item: &Item) -> String {
    match item.name.as_deref() {
        Some(name) if name != item.id => format!("{}  {}", printable(&item.id), printable(name)),
        _ => printable(&item.id),
    }
}

/// Whether `item` is listed by a search for `needle`, which is lower-case:
/// its id or its name contains it, whatever the case.
fn matches_search(item: &Item, needle: &str) -> bool {
    needle.is_empty()
        || item.id.to_lowercase().contains(needle)
        || item
            .name
            .as_deref()
            .is_some_and(|name| name.to_lowercase().contains(needle))
}

/// A user name made of the first word of `full_name`: its ASCII letters,
/// lower-case, at most [`SUGGESTED_NAME_MAX`] of them. None when there is none.
fn suggest_user_name(full_name: &str) -> Option<String> {
    let word = full_name.split_whitespace().next()?;
    let letters: String = word
        .chars()
        .filter(char::is_ascii_alphabetic)
        .map(|ch| ch.to_ascii_lowercase())
        .take(SUGGESTED_NAME_MAX)
        .collect();
    (!letters.is_empty()).then_some(letters)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::{BTreeSet, VecDeque};
    use std::fs;
    use std::rc::Rc;

    use super::*;
    use crate::accounts::fixtures::Machine;
    use crate::arm::FLAG_NAME;
    use crate::collect::fixtures::{set_mode, Tree};
    use crate::error::ProcessError;
    use crate::initramfs::fixtures::{healthy_lsinitrd, write_images, write_kernel};
    use crate::pam::{Pam, PamError};
    use crate::process::fake::{exit, FakeRunner};
    use crate::process::{Call, Output, Program};
    use crate::state::{DiskProbe, State};

    /// The password of the tests; no sentence holds a word of it.
    const PASSWORD: &str = "tangerine-staple-orbit";
    /// Another password, one character away from [`PASSWORD`].
    const OTHER_PASSWORD: &str = "tangerine-staple-orbiT";
    /// A password the quality check of the tests refuses.
    const WEAK_PASSWORD: &str = "aaaaaaaa";
    /// The new passphrase of the tests.
    const PASSPHRASE: &str = "violet-anchor-mosaic";
    /// Another new passphrase, for a person who chooses twice.
    const OTHER_PASSPHRASE: &str = "amber-cobalt-meadow";
    /// The passphrase an earlier owner of the disk chose.
    const PREVIOUS_PASSPHRASE: &str = "copper-lantern-ridge";
    /// A passphrase that opens nothing.
    const WRONG_ANSWER: &str = "nickel-harbor-comet";
    /// The bytes of the temporary key file the installer leaves for the disk of
    /// the tests; invented.
    const TEMPORARY_KEY: &str = "invented bytes of a temporary key";
    /// The name of the temporary key file of the disk of the tests: its mapping
    /// name and the suffix of a key file.
    const TEMPORARY_KEY_FILE: &str = "cryptroot.key";
    /// The keyslots of a LUKS2 device; the engine's own constant is private.
    const LUKS_SLOTS: usize = 32;
    /// The identifier of the encrypted device of the tests.
    const DISK_UUID: &str = "00000001-0000-4000-8000-000000000000";

    /// The locales the C library of the tests can generate.
    const SUPPORTED_LOCALES: &str = "# Locales the C library can generate.\n\
        de_DE.UTF-8 UTF-8\n\
        en_GB.UTF-8 UTF-8\n\
        en_US.UTF-8 UTF-8\n\
        fr_CA.UTF-8 UTF-8\n\
        fr_FR.UTF-8 UTF-8\n";

    /// What the install recorded for all four settings.
    const RECORD_ALL: &str = r#"{"version":1,"answers":{"language":"fr_FR.UTF-8","keyboard":"fr","timezone":"Europe/Paris","hostname":"ws001"}}"#;
    /// What the install recorded for everything but the time zone.
    const RECORD_NO_ZONE: &str =
        r#"{"version":1,"answers":{"language":"fr_FR.UTF-8","keyboard":"fr","hostname":"ws001"}}"#;

    /// An answer a scripted terminal is given: a plain line or a secret.
    #[derive(Clone)]
    enum Input {
        /// An answer to `ask`.
        Line(String),
        /// An answer to `ask_secret`.
        Secret(String),
    }

    fn line(text: &str) -> Input {
        Input::Line(text.to_owned())
    }

    fn secret(text: &str) -> Input {
        Input::Secret(text.to_owned())
    }

    /// A terminal that answers from a script, in order. A secret asked
    /// through `ask`, a plain line asked through `ask_secret` and a question
    /// with no answer left fail the test.
    struct ScriptedTerminal {
        inputs: VecDeque<Input>,
        said: Vec<String>,
        plain_prompts: Vec<String>,
        secret_prompts: Vec<String>,
        ends_when_empty: bool,
    }

    impl ScriptedTerminal {
        fn new(inputs: Vec<Input>) -> ScriptedTerminal {
            ScriptedTerminal {
                inputs: inputs.into(),
                said: Vec::new(),
                plain_prompts: Vec::new(),
                secret_prompts: Vec::new(),
                ends_when_empty: false,
            }
        }

        /// A terminal whose input ends when the script does.
        fn closing(inputs: Vec<Input>) -> ScriptedTerminal {
            ScriptedTerminal {
                ends_when_empty: true,
                ..ScriptedTerminal::new(inputs)
            }
        }

        fn assert_used_up(&self) {
            assert!(
                self.inputs.is_empty(),
                "{} answers were not used",
                self.inputs.len()
            );
        }

        fn said_has(&self, text: &str) -> bool {
            self.said.iter().any(|said| said == text)
        }

        fn count_said(&self, text: &str) -> usize {
            self.said.iter().filter(|said| *said == text).count()
        }

        /// How many plain questions start with `label`.
        fn asked(&self, label: &str) -> usize {
            self.plain_prompts
                .iter()
                .filter(|prompt| prompt.starts_with(label))
                .count()
        }
    }

    impl Terminal for ScriptedTerminal {
        fn say(&mut self, text: &str) {
            self.said.push(text.to_owned());
        }

        fn ask(&mut self, prompt: &str) -> Result<String, TerminalError> {
            self.plain_prompts.push(prompt.to_owned());
            match self.inputs.pop_front() {
                Some(Input::Line(text)) => Ok(text),
                Some(Input::Secret(_)) => panic!("a secret was asked through ask: {prompt}"),
                None if self.ends_when_empty => Err(TerminalError::Closed),
                None => panic!("asked with no answer left: {prompt}"),
            }
        }

        fn ask_secret(&mut self, prompt: &str) -> Result<Zeroizing<Vec<u8>>, TerminalError> {
            self.secret_prompts.push(prompt.to_owned());
            match self.inputs.pop_front() {
                Some(Input::Secret(text)) => Ok(Zeroizing::new(text.into_bytes())),
                Some(Input::Line(_)) => panic!("a line was given for a secret: {prompt}"),
                None if self.ends_when_empty => Err(TerminalError::Closed),
                None => panic!("a secret was asked with no answer left: {prompt}"),
            }
        }
    }

    /// A PAM that refuses the password changes it was told to refuse, accepts
    /// the others, and keeps the passwords it was given.
    #[derive(Default)]
    struct StagedPam {
        refusals: RefCell<VecDeque<PamError>>,
        seen: RefCell<Vec<Vec<u8>>>,
    }

    impl StagedPam {
        fn refuse_next(&self, error: PamError) {
            self.refusals.borrow_mut().push_back(error);
        }

        fn seen(&self) -> Vec<Vec<u8>> {
            self.seen.borrow().clone()
        }
    }

    impl Pam for StagedPam {
        fn change_password(&self, _user: &UserName, password: &Secret) -> Result<(), PamError> {
            self.seen.borrow_mut().push(password.expose().to_vec());
            match self.refusals.borrow_mut().pop_front() {
                Some(error) => Err(error),
                None => Ok(()),
            }
        }

        fn verify_login(&self, _user: &UserName, _password: &Secret) -> Result<(), PamError> {
            Ok(())
        }
    }

    /// One encrypted device: the passphrases that hold a keyslot.
    struct Luks {
        keys: Vec<Vec<u8>>,
    }

    impl Luks {
        fn with_keys(keys: &[&[u8]]) -> Luks {
            Luks {
                keys: keys.iter().map(|key| key.to_vec()).collect(),
            }
        }

        /// A device whose keyslots are all taken.
        fn full(keys: &[&[u8]]) -> Luks {
            let mut device = Luks::with_keys(keys);
            let mut other = 0;
            while device.keys.len() < LUKS_SLOTS {
                device
                    .keys
                    .push(format!("other passphrase {other}").into_bytes());
                other += 1;
            }
            device
        }

        fn opens_with(&self, given: &[u8]) -> bool {
            self.keys.iter().any(|key| key.as_slice() == given)
        }

        /// What `cryptsetup luksDump --dump-json-metadata` prints.
        fn dump(&self) -> String {
            let slots: Vec<String> = (0..self.keys.len())
                .map(|number| format!("\"{number}\":{{}}"))
                .collect();
            format!(
                "{{\"keyslots\":{{{}}},\"tokens\":{{}},\"digests\":{{}}}}",
                slots.join(",")
            )
        }
    }

    /// The machine the programs answer from.
    struct World {
        machine: Machine,
        /// The names `getent` finds.
        taken: BTreeSet<String>,
        luks: Option<Luks>,
        zones: String,
        zones_fail: bool,
    }

    /// The zones of the tests: many, so that a list is cut.
    fn zone_list() -> String {
        let mut zones: Vec<String> = (0..25)
            .map(|number| format!("Etc/Zone{number:02}"))
            .collect();
        zones.push("Europe/Berlin".to_owned());
        zones.push("Europe/Paris".to_owned());
        zones.push("UTC".to_owned());
        zones.join("\n") + "\n"
    }

    /// The accounts of a machine whose only person is `name`, as `useradd`
    /// leaves it.
    fn whole(name: &str) -> Machine {
        Machine::empty()
            .with_user(name, 1000, 1000)
            .with_wheel(998, &[name])
            .with_hash(name, "!")
    }

    /// The answer of `getent` to a name that is in the database or is not.
    fn lookup(found: bool) -> Result<Output, ProcessError> {
        if found {
            exit(0, "found")
        } else {
            exit(2, "")
        }
    }

    impl World {
        fn new() -> World {
            World {
                machine: Machine::empty(),
                taken: BTreeSet::new(),
                luks: None,
                zones: zone_list(),
                zones_fail: false,
            }
        }

        /// What the programs answer to `call`; every program that only
        /// changes the system succeeds.
        fn answer(&mut self, call: &Call) -> Result<Output, ProcessError> {
            if let Some(image) = healthy_lsinitrd(call) {
                return image;
            }
            let args: Vec<&str> = call.args().iter().map(String::as_str).collect();
            match (call.program(), args.as_slice()) {
                (Program::Cryptsetup, rest) => self.cryptsetup(call, rest),
                (Program::Localectl, ["list-x11-keymap-layouts"]) => exit(0, "fr\nus\n"),
                (Program::Localectl, ["list-x11-keymap-variants", "fr"]) => {
                    exit(0, "azerty\noss\n")
                }
                (Program::Localectl, ["list-x11-keymap-variants", "us"]) => exit(1, ""),
                (Program::Timedatectl, ["list-timezones"]) => {
                    if self.zones_fail {
                        exit(1, "")
                    } else {
                        exit(0, &self.zones)
                    }
                }
                (Program::Getent, ["passwd", name]) => lookup(self.taken.contains(*name)),
                (Program::Getent, ["group", name]) if *name != "wheel" => {
                    lookup(self.taken.contains(*name))
                }
                (Program::Getent | Program::Userdbctl, _) => self.machine.answer(call),
                (Program::Useradd, _) => {
                    let name = args.last().copied().unwrap_or_default();
                    self.machine = whole(name);
                    exit(0, "")
                }
                (Program::Userdel, ["--remove", _]) => {
                    self.machine = Machine::empty();
                    exit(0, "")
                }
                _ => exit(0, ""),
            }
        }

        /// What `cryptsetup` does for `call`, on the one device.
        fn cryptsetup(&mut self, call: &Call, args: &[&str]) -> Result<Output, ProcessError> {
            let Some(device) = self.luks.as_mut() else {
                return exit(4, "");
            };
            let code = match args {
                ["isLuks", _] => 0,
                ["luksDump", "--dump-json-metadata", _] => return exit(0, &device.dump()),
                ["open", "--test-passphrase", "--type", "luks", key, _] => {
                    let Some(given) = presented(call, key) else {
                        return exit(1, "");
                    };
                    if device.opens_with(&given) {
                        0
                    } else {
                        2
                    }
                }
                ["luksAddKey", "--batch-mode", key, _, _] => {
                    let Some(given) = presented(call, key) else {
                        return exit(1, "");
                    };
                    let files = call.secret_files();
                    match files.first() {
                        _ if device.keys.len() >= LUKS_SLOTS => 1,
                        _ if !device.opens_with(&given) => 2,
                        Some(new) => {
                            device.keys.push(new.expose().to_vec());
                            0
                        }
                        None => 1,
                    }
                }
                ["luksRemoveKey", "--batch-mode", key, _] => {
                    let Some(given) = presented(call, key) else {
                        return exit(1, "");
                    };
                    let at = device.keys.iter().position(|held| *held == given);
                    match at {
                        Some(at) if device.keys.len() > 1 => {
                            device.keys.remove(at);
                            0
                        }
                        _ => 2,
                    }
                }
                other => panic!("an unexpected cryptsetup call: {other:?}"),
            };
            exit(code, "")
        }
    }

    /// The key a `cryptsetup` call presents through its `--key-file=` argument:
    /// the standard input for `-`, else the bytes of the file the path names.
    /// None when the argument is not that one or the file cannot be read.
    fn presented(call: &Call, argument: &str) -> Option<Vec<u8>> {
        match argument.strip_prefix("--key-file=")? {
            "-" => Some(
                call.stdin_secret()
                    .map_or_else(Vec::new, |secret| secret.expose().to_vec()),
            ),
            path => fs::read(path).ok(),
        }
    }

    /// A tree, the machine and the programs, as the engine meets them at the
    /// first boot.
    struct Rig {
        tree: Tree,
        world: Rc<RefCell<World>>,
        runner: FakeRunner,
        pam: StagedPam,
    }

    impl Rig {
        fn new() -> Rig {
            let tree = Tree::new();
            // The directories the engine writes into must be ones it trusts,
            // whatever the umask of the test is.
            set_mode(&tree.root().join("etc"), 0o755);
            fs::create_dir_all(&tree.paths.run_dir).unwrap();
            set_mode(&tree.paths.run_dir, 0o755);
            tree.write_file(&tree.paths.run_dir.join(FLAG_NAME), "armed\n", 0o644);
            let record_dir = tree.paths.record.parent().unwrap().to_owned();
            fs::create_dir_all(&record_dir).unwrap();
            set_mode(&record_dir, 0o755);
            let locale_dir = tree.paths.supported_locales.parent().unwrap().to_owned();
            fs::create_dir_all(&locale_dir).unwrap();
            tree.write_file(&tree.paths.supported_locales, SUPPORTED_LOCALES, 0o644);
            write_images(&tree);
            write_kernel(&tree);
            let world = Rc::new(RefCell::new(World::new()));
            let shared = Rc::clone(&world);
            let runner = FakeRunner::new(move |call| shared.borrow_mut().answer(call));
            Rig {
                tree,
                world,
                runner,
                pam: StagedPam::default(),
            }
        }

        /// The install's record.
        fn record(&self, json: &str) {
            self.tree.write_file(&self.tree.paths.record, json, 0o600);
        }

        /// The state the machine is in.
        fn store(&self, state: &State) {
            let store = self.tree.open_store();
            let lock = store.lock().unwrap();
            store.write(&lock, state).unwrap();
        }

        fn state(&self) -> State {
            self.tree.open_store().read().unwrap().unwrap()
        }

        /// Gives the machine one encrypted device that opens by a passphrase,
        /// and the temporary key file the installer leaves for it. Whether the
        /// file's key opens the device is up to its keys.
        fn encrypt(&self, device: Luks) {
            self.world.borrow_mut().luks = Some(device);
            self.tree.write_file(
                &self.tree.paths.crypttab,
                &format!("cryptroot UUID={DISK_UUID} none luks\n"),
                0o644,
            );
            let key_dir = &self.tree.paths.key_dir;
            fs::create_dir_all(key_dir).unwrap();
            set_mode(key_dir, 0o755);
            self.tree
                .write_file(&key_dir.join(TEMPORARY_KEY_FILE), TEMPORARY_KEY, 0o400);
        }

        /// The machine of a person who is asked the passphrase again, after a
        /// keyboard change that came after the passphrase: the disk opens only
        /// by `phrase`, no temporary key file is left, and the state kept that
        /// the temporary key once opened it, so the screen is shown.
        fn encrypt_asked_again(&self, phrase: &str) {
            self.encrypt(Luks::with_keys(&[phrase.as_bytes()]));
            fs::remove_file(self.tree.paths.key_dir.join(TEMPORARY_KEY_FILE)).unwrap();
            self.store(&State::fresh().with_disk_probe(DiskProbe::Opens).unwrap());
        }

        /// Whether the temporary key file is still on the machine.
        fn temporary_key_is_left(&self) -> bool {
            self.tree.paths.key_dir.join(TEMPORARY_KEY_FILE).exists()
        }

        fn keys(&self) -> Vec<Vec<u8>> {
            let world = self.world.borrow();
            world
                .luks
                .as_ref()
                .map(|device| device.keys.clone())
                .unwrap()
        }

        /// Runs the dialogue; the result and the lines of the journal.
        fn run(
            &self,
            terminal: &mut ScriptedTerminal,
        ) -> (Result<Outcome, ConsoleError>, Vec<String>) {
            let env = self.tree.env_with(&self.runner, &self.pam);
            let store = self.tree.open_store();
            let mut journal = Vec::new();
            let result = run(&env, &store, terminal, &mut |note: &str| {
                journal.push(note.to_owned())
            });
            (result, journal)
        }

        /// How many times the engine asked for the list of time zones.
        fn zone_lists(&self) -> usize {
            self.runner
                .calls()
                .iter()
                .filter(|call| {
                    call.program() == Program::Timedatectl
                        && call.args().first().map(String::as_str) == Some("list-timezones")
                })
                .count()
        }

        fn ran(&self, program: Program, args: &[&str]) -> bool {
            self.runner.calls().iter().any(|call| {
                call.program() == program
                    && call
                        .args()
                        .iter()
                        .map(String::as_str)
                        .eq(args.iter().copied())
            })
        }
    }

    fn ada() -> UserName {
        UserName::parse("ada").unwrap()
    }

    /// The state of a machine whose four settings are applied.
    fn settled() -> State {
        State::fresh()
            .apply_step(Step::Language)
            .unwrap()
            .apply_step(Step::Keyboard)
            .unwrap()
            .apply_step(Step::Timezone)
            .unwrap()
            .apply_step(Step::Hostname)
            .unwrap()
    }

    /// The answers to the four settings, the layout with its variant.
    fn settings() -> Vec<Input> {
        vec![
            line("fr_FR.UTF-8"),
            line("fr"),
            line("oss"),
            line("Europe/Paris"),
            line("ws001"),
        ]
    }

    /// The answers to the account: a full name, the suggested user name, the
    /// password twice.
    fn account() -> Vec<Input> {
        vec![
            line("Ada Admin"),
            line(""),
            secret(PASSWORD),
            secret(PASSWORD),
        ]
    }

    /// The Enter that ends the console.
    fn enter() -> Vec<Input> {
        vec![line("")]
    }

    fn finished(result: &Result<Outcome, ConsoleError>) {
        assert!(matches!(result, Ok(Outcome::Finished)), "{result:?}");
    }

    // The happy path.

    #[test]
    fn a_fresh_machine_without_disk_encryption_is_set_up_and_closed() {
        let rig = Rig::new();
        let mut terminal = ScriptedTerminal::new([settings(), account(), enter()].concat());
        let (result, journal) = rig.run(&mut terminal);
        finished(&result);
        terminal.assert_used_up();
        assert_eq!(rig.state().phase(), Phase::Done);
        assert_eq!(fs::read(&rig.tree.paths.marker).unwrap(), b"done\n");
        assert!(!rig.tree.paths.run_dir.join(FLAG_NAME).exists());
        assert!(terminal.said_has(DONE));
        assert_eq!(terminal.asked("Passphrase"), 0);
        assert_eq!(
            terminal.secret_prompts,
            [PROMPT_PASSWORD, PROMPT_REPEAT_PASSWORD]
        );
        assert_eq!(rig.pam.seen(), [PASSWORD.as_bytes().to_vec()]);
        assert!(rig.ran(Program::Localectl, &["set-locale", "LANG=fr_FR.UTF-8"]));
        assert!(rig.ran(Program::Timedatectl, &["set-timezone", "Europe/Paris"]));
        assert!(rig.ran(Program::Hostnamectl, &["set-hostname", "ws001"]));
        assert!(journal.is_empty(), "{journal:?}");
    }

    #[test]
    fn a_layout_with_variants_is_followed_by_the_variant_question_and_one_without_is_not() {
        let rig = Rig::new();
        let mut terminal = ScriptedTerminal::new([settings(), account(), enter()].concat());
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        assert_eq!(terminal.asked(LABEL_VARIANT), 1);
        // The empty argument is the keyboard model `localectl` reads as unset,
        // given so that the variant can follow it.
        assert!(rig.ran(Program::Localectl, &["set-x11-keymap", "fr", "", "oss"]));

        let rig = Rig::new();
        let inputs = [
            vec![
                line("fr_FR.UTF-8"),
                line("us"),
                line("Europe/Paris"),
                line("ws001"),
            ],
            account(),
            enter(),
        ]
        .concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        assert_eq!(terminal.asked(LABEL_VARIANT), 0);
    }

    #[test]
    fn a_default_variant_is_taken_by_an_empty_line() {
        let rig = Rig::new();
        let inputs = [
            vec![
                line("fr_FR.UTF-8"),
                line("fr"),
                line(""),
                line("Europe/Paris"),
                line("ws001"),
            ],
            account(),
            enter(),
        ]
        .concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        assert!(rig.ran(Program::Localectl, &["set-x11-keymap", "fr"]));
    }

    // What the install gave.

    #[test]
    fn a_language_the_install_gave_and_does_not_confirm_is_applied_without_a_question() {
        let rig = Rig::new();
        rig.record(r#"{"version":1,"answers":{"language":"fr_FR.UTF-8"}}"#);
        let inputs = [
            vec![line("fr"), line("oss"), line("Europe/Paris"), line("ws001")],
            account(),
            enter(),
        ]
        .concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        terminal.assert_used_up();
        assert!(terminal.said_has("Language: fr_FR.UTF-8 (from the install configuration)"));
        assert_eq!(terminal.asked(LABEL_LANGUAGE), 0);
        assert!(rig.ran(Program::Localectl, &["set-locale", "LANG=fr_FR.UTF-8"]));
    }

    #[test]
    fn a_zone_the_install_asks_to_confirm_is_asked_with_its_default() {
        let rig = Rig::new();
        rig.record(
            r#"{"version":1,"answers":{"language":"fr_FR.UTF-8","keyboard":"fr","timezone":"Europe/Paris","hostname":"ws001"},"confirm":["timezone"]}"#,
        );
        let inputs = [vec![line("")], account(), enter()].concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        terminal.assert_used_up();
        assert_eq!(terminal.plain_prompts[0], "Time zone [Europe/Paris]: ");
        assert!(!terminal
            .said
            .iter()
            .any(|said| said.starts_with("Time zone")));
        assert!(rig.ran(Program::Timedatectl, &["set-timezone", "Europe/Paris"]));
    }

    #[test]
    fn a_zone_the_install_asks_to_confirm_may_be_replaced() {
        let rig = Rig::new();
        rig.record(
            r#"{"version":1,"answers":{"language":"fr_FR.UTF-8","keyboard":"fr","timezone":"Europe/Paris","hostname":"ws001"},"confirm":["timezone"]}"#,
        );
        let inputs = [vec![line("UTC")], account(), enter()].concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        assert!(rig.ran(Program::Timedatectl, &["set-timezone", "UTC"]));
        assert!(!rig.ran(Program::Timedatectl, &["set-timezone", "Europe/Paris"]));
    }

    #[test]
    fn the_install_gives_the_account_defaults() {
        let rig = Rig::new();
        rig.record(
            r#"{"version":1,"answers":{"language":"fr_FR.UTF-8","keyboard":"fr","timezone":"Europe/Paris","hostname":"ws001"},"account":{"username":"jdoe","fullName":"Jane Doe"}}"#,
        );
        let inputs = [
            vec![line(""), line(""), secret(PASSWORD), secret(PASSWORD)],
            enter(),
        ]
        .concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        assert_eq!(terminal.plain_prompts[0], "Full name [Jane Doe]: ");
        assert_eq!(terminal.plain_prompts[1], "User name [jdoe]: ");
        let home = rig.tree.paths.homes.join("jdoe");
        assert!(rig.ran(
            Program::Useradd,
            &[
                "--create-home",
                "--user-group",
                "--groups",
                "wheel",
                "--shell",
                "/bin/bash",
                "--home-dir",
                home.to_str().unwrap(),
                "--comment",
                "Jane Doe",
                "jdoe"
            ]
        ));
    }

    // The catalogues.

    #[test]
    fn a_question_mark_lists_the_first_entries_and_a_search_narrows_the_list() {
        let rig = Rig::new();
        rig.record(RECORD_NO_ZONE);
        let inputs = [
            vec![
                line("?"),
                line("?PARIS"),
                line("?nothing-like-it"),
                line("Europe/Paris"),
            ],
            account(),
            enter(),
        ]
        .concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        terminal.assert_used_up();
        let listed = terminal
            .said
            .iter()
            .filter(|said| said.starts_with("Etc/Zone"))
            .count();
        assert_eq!(listed, LIST_LIMIT);
        assert!(terminal.said_has(&format!("8{MORE_ENTRIES}")));
        assert_eq!(terminal.count_said("Europe/Paris"), 1);
        assert!(terminal.said_has(NOTHING_FOUND));
        assert_eq!(terminal.count_said(HINT_SEARCH), 1);
        // The catalogue is fetched once for the three searches, and the engine
        // lists the zones once more to check the one that is applied.
        assert_eq!(rig.zone_lists(), 2);
    }

    #[test]
    fn a_search_finds_a_name_whatever_its_case() {
        let items = [
            Item {
                id: "fr".to_owned(),
                name: Some("French".to_owned()),
                utc_offset: None,
                country: None,
            },
            Item {
                id: "us".to_owned(),
                name: Some("English (US)".to_owned()),
                utc_offset: None,
                country: None,
            },
        ];
        assert!(matches_search(&items[0], "french"));
        assert!(matches_search(&items[1], "english"));
        assert!(matches_search(&items[1], "us"));
        assert!(!matches_search(&items[0], "english"));
        assert!(matches_search(&items[0], ""));
        assert_eq!(describe(&items[0]), "fr  French");
        let plain = Item {
            id: "UTC".to_owned(),
            name: None,
            utc_offset: None,
            country: None,
        };
        assert_eq!(describe(&plain), "UTC");
    }

    #[test]
    fn nothing_that_moves_the_cursor_is_shown() {
        assert_eq!(printable("a\u{1b}[31mb\nc"), "a [31mb c");
    }

    // Refusals.

    #[test]
    fn a_refused_value_is_asked_again() {
        let rig = Rig::new();
        rig.record(RECORD_NO_ZONE);
        let inputs = [
            vec![
                line("Mars/Olympus"),
                line("not a zone!"),
                line("Europe/Paris"),
            ],
            account(),
            enter(),
        ]
        .concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        terminal.assert_used_up();
        assert_eq!(terminal.count_said(NOT_ACCEPTED), 2);
        assert_eq!(terminal.asked(LABEL_TIMEZONE), 3);
    }

    #[test]
    fn five_refusals_of_one_question_give_up() {
        let rig = Rig::new();
        rig.record(RECORD_NO_ZONE);
        let inputs = ["Mars/A", "Mars/B", "Mars/C", "Mars/D", "Mars/E"]
            .map(line)
            .to_vec();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        assert!(matches!(result, Err(ConsoleError::GaveUp)), "{result:?}");
        terminal.assert_used_up();
        // Every refusal is said, the last one included, before the console
        // gives up.
        assert_eq!(terminal.count_said(NOT_ACCEPTED), usize::from(MAX_REFUSALS));
        assert!(!rig.state().applied().contains(&Step::Timezone));
    }

    #[test]
    fn a_name_that_is_taken_asks_only_the_user_name_again() {
        let rig = Rig::new();
        rig.world.borrow_mut().taken.insert("ada".to_owned());
        let inputs = [
            settings(),
            vec![
                line("Ada Admin"),
                line(""),
                line("ada2"),
                secret(PASSWORD),
                secret(PASSWORD),
            ],
            enter(),
        ]
        .concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        terminal.assert_used_up();
        assert_eq!(terminal.count_said(NAME_TAKEN), 1);
        assert_eq!(terminal.asked(LABEL_FULL_NAME), 1);
        assert_eq!(terminal.asked(LABEL_USER_NAME), 2);
        assert_eq!(
            terminal.plain_prompts[terminal.plain_prompts.len() - 2],
            "User name: "
        );
    }

    #[test]
    fn two_different_passwords_are_asked_again_and_never_go_through_ask() {
        let rig = Rig::new();
        let inputs = [
            settings(),
            vec![
                line("Ada Admin"),
                line(""),
                secret(PASSWORD),
                secret(OTHER_PASSWORD),
                secret(PASSWORD),
                secret(PASSWORD),
            ],
            enter(),
        ]
        .concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        terminal.assert_used_up();
        assert_eq!(terminal.count_said(PASSWORDS_DIFFER), 1);
        assert_eq!(terminal.secret_prompts.len(), 4);
        assert!(!terminal
            .plain_prompts
            .iter()
            .any(|prompt| prompt.contains("assword")));
        assert_eq!(rig.pam.seen(), [PASSWORD.as_bytes().to_vec()]);
    }

    #[test]
    fn a_password_the_engine_rejects_is_asked_again() {
        let rig = Rig::new();
        rig.pam.refuse_next(PamError::Rejected);
        let inputs = [
            settings(),
            vec![
                line("Ada Admin"),
                line(""),
                secret(WEAK_PASSWORD),
                secret(WEAK_PASSWORD),
                secret(PASSWORD),
                secret(PASSWORD),
            ],
            enter(),
        ]
        .concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        terminal.assert_used_up();
        assert_eq!(terminal.count_said(PASSWORD_REJECTED), 1);
        assert_eq!(
            rig.pam.seen(),
            [
                WEAK_PASSWORD.as_bytes().to_vec(),
                PASSWORD.as_bytes().to_vec()
            ]
        );
        assert_eq!(terminal.asked(LABEL_USER_NAME), 1);
    }

    #[test]
    fn a_password_too_short_for_the_rule_is_refused_before_the_engine_hears_of_it() {
        let rig = Rig::new();
        let inputs = [
            settings(),
            vec![
                line("Ada Admin"),
                line(""),
                secret("short"),
                secret("short"),
                secret(PASSWORD),
                secret(PASSWORD),
            ],
            enter(),
        ]
        .concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        assert_eq!(terminal.count_said(PASSWORD_REJECTED), 1);
        assert_eq!(rig.pam.seen(), [PASSWORD.as_bytes().to_vec()]);
    }

    #[test]
    fn a_wrong_state_after_the_account_goes_back_to_the_status_round() {
        let rig = Rig::new();
        // The state says the account waits for its password and the machine has
        // no account: the engine puts the state back to fresh.
        rig.store(&settled().begin_account(ada()).unwrap());
        let inputs = [vec![secret(PASSWORD), secret(PASSWORD)], account(), enter()].concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        terminal.assert_used_up();
        assert_eq!(terminal.count_said(MOVED_ON), 1);
        assert_eq!(terminal.asked(LABEL_FULL_NAME), 1);
        assert_eq!(terminal.asked(LABEL_LANGUAGE), 0);
        assert_eq!(rig.state().phase(), Phase::Done);
    }

    // Machines that are set up, and machines that are half way.

    #[test]
    fn a_machine_that_is_already_set_up_says_so_and_asks_nothing() {
        let rig = Rig::new();
        fs::remove_file(rig.tree.paths.run_dir.join(FLAG_NAME)).unwrap();
        let mut terminal = ScriptedTerminal::new(Vec::new());
        let (result, _) = rig.run(&mut terminal);
        assert!(
            matches!(result, Ok(Outcome::AlreadyConfigured)),
            "{result:?}"
        );
        assert_eq!(terminal.said, [ALREADY_SET_UP]);
        assert!(terminal.plain_prompts.is_empty());
    }

    #[test]
    fn a_machine_whose_state_is_done_is_already_set_up() {
        let rig = Rig::new();
        let done = settled()
            .begin_account(ada())
            .unwrap()
            .password_set()
            .unwrap()
            .finish()
            .unwrap();
        rig.store(&done);
        let mut terminal = ScriptedTerminal::new(Vec::new());
        let (result, _) = rig.run(&mut terminal);
        assert!(
            matches!(result, Ok(Outcome::AlreadyConfigured)),
            "{result:?}"
        );
        assert_eq!(terminal.said, [ALREADY_SET_UP]);
    }

    #[test]
    fn an_account_that_waits_for_its_password_is_asked_for_the_password_alone() {
        let rig = Rig::new();
        rig.store(&State::fresh().begin_account(ada()).unwrap());
        rig.world.borrow_mut().machine = whole("ada");
        let inputs = [vec![secret(PASSWORD), secret(PASSWORD)], enter()].concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        terminal.assert_used_up();
        assert!(terminal.said_has("The account ada is waiting for its password."));
        assert_eq!(terminal.plain_prompts, [PROMPT_ENTER]);
        assert_eq!(rig.state().phase(), Phase::Done);
    }

    /// The accounts of a machine whose `useradd` was cut: the account is there
    /// and locked but not in `wheel`, or its shadow line is not there yet.
    fn half_made_machines() -> [Machine; 2] {
        [
            Machine::empty()
                .with_user("ada", 1000, 1000)
                .with_wheel(998, &[])
                .with_hash("ada", "!"),
            Machine::empty()
                .with_user("ada", 1000, 1000)
                .with_wheel(998, &["ada"]),
        ]
    }

    #[test]
    fn an_account_that_was_only_half_made_is_removed_and_the_account_is_asked_again() {
        for machine in half_made_machines() {
            let rig = Rig::new();
            rig.record(RECORD_ALL);
            rig.store(&State::fresh().begin_account(ada()).unwrap());
            rig.world.borrow_mut().machine = machine;
            // The password is asked first; the engine removes the half-made
            // account and says the setup moved on; the account and its password
            // are then asked from the start.
            let inputs = [vec![secret(PASSWORD), secret(PASSWORD)], account(), enter()].concat();
            let mut terminal = ScriptedTerminal::new(inputs);
            let (result, _) = rig.run(&mut terminal);
            finished(&result);
            terminal.assert_used_up();
            assert!(terminal.said_has("The account ada is waiting for its password."));
            assert_eq!(terminal.count_said(MOVED_ON), 1);
            assert!(rig.ran(Program::Userdel, &["--remove", "ada"]));
            assert!(rig
                .runner
                .calls()
                .iter()
                .any(|call| call.program() == Program::Useradd));
            assert_eq!(rig.state().phase(), Phase::Done);
        }
    }

    #[test]
    fn an_account_that_is_ready_goes_straight_to_the_end() {
        let rig = Rig::new();
        rig.store(
            &State::fresh()
                .begin_account(ada())
                .unwrap()
                .password_set()
                .unwrap(),
        );
        let mut terminal = ScriptedTerminal::new(enter());
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        terminal.assert_used_up();
        assert_eq!(terminal.plain_prompts, [PROMPT_ENTER]);
        assert!(terminal.secret_prompts.is_empty());
        assert_eq!(rig.state().phase(), Phase::Done);
    }

    #[test]
    fn the_settings_that_are_applied_are_not_asked_again() {
        let rig = Rig::new();
        let state = State::fresh()
            .apply_step(Step::Language)
            .unwrap()
            .apply_step(Step::Keyboard)
            .unwrap();
        rig.store(&state);
        let inputs = [
            vec![line("Europe/Paris"), line("ws001")],
            account(),
            enter(),
        ]
        .concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        terminal.assert_used_up();
        assert_eq!(terminal.asked(LABEL_LANGUAGE), 0);
        assert_eq!(terminal.asked(LABEL_KEYBOARD), 0);
        assert_eq!(terminal.asked(LABEL_TIMEZONE), 1);
    }

    // The disk passphrase.

    #[test]
    fn the_passphrase_screen_is_shown_only_when_a_disk_needs_it() {
        let rig = Rig::new();
        rig.record(RECORD_ALL);
        let mut terminal = ScriptedTerminal::new([account(), enter()].concat());
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        assert!(!terminal.said_has(PASSPHRASE_INTRO_SECOND));

        let rig = Rig::new();
        rig.record(RECORD_ALL);
        rig.encrypt(Luks::with_keys(&[TEMPORARY_KEY.as_bytes()]));
        let inputs = [
            vec![secret(PASSPHRASE), secret(PASSPHRASE)],
            account(),
            enter(),
        ]
        .concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        terminal.assert_used_up();
        assert!(terminal.said_has(PASSPHRASE_INTRO_FIRST));
        assert!(terminal.said_has(PASSPHRASE_INTRO_SECOND));
        assert!(PASSPHRASE_INTRO_SECOND
            .contains("Choose the passphrase that unlocks this computer at start-up"));
        assert_eq!(rig.keys(), [PASSPHRASE.as_bytes().to_vec()]);
        assert_eq!(
            terminal.secret_prompts[..2],
            [PROMPT_PASSPHRASE, PROMPT_REPEAT_PASSPHRASE]
        );
    }

    #[test]
    fn the_first_attempt_sends_no_current_passphrase_and_none_is_asked() {
        let rig = Rig::new();
        rig.record(RECORD_ALL);
        rig.encrypt(Luks::with_keys(&[TEMPORARY_KEY.as_bytes()]));
        let inputs = [
            vec![secret(PASSPHRASE), secret(PASSPHRASE)],
            account(),
            enter(),
        ]
        .concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        terminal.assert_used_up();
        // The key the disk opens by is the file the installer left: nothing but
        // the new passphrase ever goes to a program on its standard input.
        assert!(!terminal
            .secret_prompts
            .iter()
            .any(|prompt| prompt == PROMPT_CURRENT_PASSPHRASE));
        assert!(!terminal.said_has(PASSPHRASE_ALREADY_LOCKED));
        assert_eq!(terminal.count_said(WRONG_PASSPHRASE), 0);
        for call in rig.runner.calls() {
            if let Some(input) = call.stdin_secret() {
                assert_eq!(input.expose(), PASSPHRASE.as_bytes());
            }
        }
        let key_file = format!(
            "--key-file={}",
            rig.tree.paths.key_dir.join(TEMPORARY_KEY_FILE).display()
        );
        assert!(rig.runner.calls().iter().any(|call| {
            call.program() == Program::Cryptsetup
                && call.args().first().map(String::as_str) == Some("luksAddKey")
                && call.args().contains(&key_file)
        }));
        assert!(rig.state().applied().contains(&Step::Passphrase));
    }

    #[test]
    fn the_temporary_key_is_gone_from_the_disk_and_the_machine_once_the_passphrase_is_set() {
        let rig = Rig::new();
        rig.record(RECORD_ALL);
        rig.encrypt(Luks::with_keys(&[TEMPORARY_KEY.as_bytes()]));
        assert!(rig.temporary_key_is_left());
        let inputs = [
            vec![secret(PASSPHRASE), secret(PASSPHRASE)],
            account(),
            enter(),
        ]
        .concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        assert_eq!(rig.keys(), [PASSPHRASE.as_bytes().to_vec()]);
        assert!(!rig.temporary_key_is_left());
    }

    #[test]
    fn a_disk_that_does_not_open_by_the_temporary_key_asks_for_the_current_passphrase_once() {
        let rig = Rig::new();
        rig.record(RECORD_ALL);
        rig.encrypt_asked_again(PREVIOUS_PASSPHRASE);
        let inputs = [
            vec![
                secret(PASSPHRASE),
                secret(PASSPHRASE),
                secret(PREVIOUS_PASSPHRASE),
            ],
            account(),
            enter(),
        ]
        .concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        terminal.assert_used_up();
        // The disk says it does not open, the current passphrase is asked once
        // and the second attempt succeeds.
        assert_eq!(terminal.count_said(PASSPHRASE_ALREADY_LOCKED), 1);
        assert_eq!(terminal.count_said(WRONG_PASSPHRASE), 0);
        assert_eq!(
            terminal.secret_prompts[..3],
            [
                PROMPT_PASSPHRASE,
                PROMPT_REPEAT_PASSPHRASE,
                PROMPT_CURRENT_PASSPHRASE
            ]
        );
        assert_eq!(rig.keys(), [PASSPHRASE.as_bytes().to_vec()]);
        assert!(rig.state().applied().contains(&Step::Passphrase));
    }

    #[test]
    fn the_new_passphrase_is_not_typed_again_when_the_current_one_is_asked() {
        let rig = Rig::new();
        rig.record(RECORD_ALL);
        rig.encrypt_asked_again(PREVIOUS_PASSPHRASE);
        let inputs = [
            vec![
                secret(PASSPHRASE),
                secret(PASSPHRASE),
                secret(PREVIOUS_PASSPHRASE),
            ],
            account(),
            enter(),
        ]
        .concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        assert_eq!(
            terminal
                .secret_prompts
                .iter()
                .filter(|prompt| *prompt == PROMPT_PASSPHRASE)
                .count(),
            1
        );
    }

    #[test]
    fn a_wrong_current_passphrase_is_asked_again_and_the_new_one_is_not_typed_again() {
        let rig = Rig::new();
        rig.record(RECORD_ALL);
        rig.encrypt_asked_again(PREVIOUS_PASSPHRASE);
        let inputs = [
            vec![
                secret(PASSPHRASE),
                secret(PASSPHRASE),
                secret(WRONG_ANSWER),
                secret(PREVIOUS_PASSPHRASE),
            ],
            account(),
            enter(),
        ]
        .concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        terminal.assert_used_up();
        assert_eq!(terminal.count_said(PASSPHRASE_ALREADY_LOCKED), 1);
        assert_eq!(terminal.count_said(WRONG_PASSPHRASE), 1);
        assert_eq!(
            terminal
                .secret_prompts
                .iter()
                .filter(|prompt| *prompt == PROMPT_CURRENT_PASSPHRASE)
                .count(),
            2
        );
        assert_eq!(
            terminal
                .secret_prompts
                .iter()
                .filter(|prompt| *prompt == PROMPT_PASSPHRASE)
                .count(),
            1
        );
        assert_eq!(rig.keys(), [PASSPHRASE.as_bytes().to_vec()]);
        assert!(rig.state().applied().contains(&Step::Passphrase));
    }

    #[test]
    fn the_refusals_of_the_current_passphrase_count_toward_the_five() {
        let rig = Rig::new();
        rig.record(RECORD_ALL);
        rig.encrypt_asked_again(PREVIOUS_PASSPHRASE);
        // The first refusal asks for the current passphrase and counts; each
        // wrong one counts too, so the fourth of them is the fifth refusal.
        let mut inputs = vec![secret(PASSPHRASE), secret(PASSPHRASE)];
        for _ in 0..MAX_REFUSALS - 1 {
            inputs.push(secret(WRONG_ANSWER));
        }
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        assert!(matches!(result, Err(ConsoleError::GaveUp)), "{result:?}");
        terminal.assert_used_up();
        assert_eq!(terminal.count_said(PASSPHRASE_ALREADY_LOCKED), 1);
        assert_eq!(
            terminal.count_said(WRONG_PASSPHRASE),
            usize::from(MAX_REFUSALS) - 1
        );
        assert_eq!(rig.keys(), [PREVIOUS_PASSPHRASE.as_bytes().to_vec()]);
        assert!(!rig.state().applied().contains(&Step::Passphrase));
    }

    #[test]
    fn a_current_passphrase_that_is_the_new_one_is_asked_again_with_the_new_one() {
        let rig = Rig::new();
        rig.record(RECORD_ALL);
        rig.encrypt_asked_again(PREVIOUS_PASSPHRASE);
        // The disk does not open by the new passphrase, so a current one equal to
        // it cannot be the disk's: both are asked again.
        let inputs = [
            vec![
                secret(PASSPHRASE),
                secret(PASSPHRASE),
                secret(PASSPHRASE),
                secret(OTHER_PASSPHRASE),
                secret(OTHER_PASSPHRASE),
                secret(PREVIOUS_PASSPHRASE),
            ],
            account(),
            enter(),
        ]
        .concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        terminal.assert_used_up();
        assert_eq!(terminal.count_said(PASSPHRASE_UNCHANGED), 1);
        assert_eq!(terminal.count_said(WRONG_PASSPHRASE), 0);
        assert_eq!(rig.keys(), [OTHER_PASSPHRASE.as_bytes().to_vec()]);
    }

    #[test]
    fn the_refusal_that_asks_for_the_current_passphrase_counts_toward_the_five() {
        let rig = Rig::new();
        rig.record(RECORD_ALL);
        rig.encrypt_asked_again(PREVIOUS_PASSPHRASE);
        // The first refusal asks for the current passphrase, which is typed as
        // the new one; the engine refuses that four times, each time asking for
        // both again: the fifth refusal ends the dialogue.
        let mut inputs = vec![secret(PASSPHRASE), secret(PASSPHRASE), secret(PASSPHRASE)];
        for _ in 0..MAX_REFUSALS - 2 {
            inputs.extend([secret(PASSPHRASE), secret(PASSPHRASE), secret(PASSPHRASE)]);
        }
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        assert!(matches!(result, Err(ConsoleError::GaveUp)), "{result:?}");
        terminal.assert_used_up();
        assert_eq!(terminal.count_said(PASSPHRASE_ALREADY_LOCKED), 1);
        assert_eq!(
            terminal.count_said(PASSPHRASE_UNCHANGED),
            usize::from(MAX_REFUSALS) - 1
        );
        assert_eq!(rig.keys(), [PREVIOUS_PASSPHRASE.as_bytes().to_vec()]);
    }

    #[test]
    fn a_disk_with_no_free_key_slot_ends_the_console_and_offers_no_skip() {
        let rig = Rig::new();
        rig.record(RECORD_ALL);
        rig.encrypt(Luks::full(&[TEMPORARY_KEY.as_bytes()]));
        let inputs = vec![secret(PASSPHRASE), secret(PASSPHRASE)];
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        assert!(matches!(result, Err(ConsoleError::Engine(_))), "{result:?}");
        terminal.assert_used_up();
        assert!(terminal.said_has(NO_KEYSLOT));
        assert!(!terminal
            .said
            .iter()
            .any(|said| said.to_lowercase().contains("skip") && said != NO_KEYSLOT));
    }

    /// Every line a person sees in `terminal`: what was said and every prompt.
    fn shown(terminal: &ScriptedTerminal) -> Vec<String> {
        terminal
            .said
            .iter()
            .chain(&terminal.plain_prompts)
            .chain(&terminal.secret_prompts)
            .cloned()
            .collect()
    }

    /// Whether `text` says "temporary" and, after it, "passphrase", in any case:
    /// the temporary key is not a phrase the person knows.
    fn names_a_temporary_passphrase(text: &str) -> bool {
        let lower = text.to_lowercase();
        lower
            .find("temporary")
            .is_some_and(|at| lower[at..].contains("passphrase"))
    }

    /// The first two texts are samples of what must never be shown: the install
    /// leaves a temporary key, a random file, and no phrase that anyone knows.
    #[test]
    fn the_check_for_a_temporary_passphrase_catches_it_and_only_it() {
        assert!(names_a_temporary_passphrase(
            "Is the disk's current passphrase the installer's temporary one? [Y/n] Passphrase"
        ));
        assert!(names_a_temporary_passphrase(
            "Type the TEMPORARY Passphrase of the install."
        ));
        assert!(!names_a_temporary_passphrase(
            "The disk is already locked by a passphrase. Type it so the new one can replace it."
        ));
        assert!(!names_a_temporary_passphrase(
            "Choose the passphrase that unlocks this computer at start-up."
        ));
    }

    #[test]
    fn no_text_the_person_sees_names_a_temporary_passphrase_or_the_public_one() {
        for sentence in every_sentence() {
            assert!(!names_a_temporary_passphrase(sentence), "{sentence}");
            assert!(!sentence.to_lowercase().contains("hyprnux-install"));
        }
        // The same over what a whole dialogue shows, whichever way it goes.
        let mut seen = Vec::new();
        let rig = Rig::new();
        rig.record(RECORD_ALL);
        rig.encrypt(Luks::with_keys(&[TEMPORARY_KEY.as_bytes()]));
        let inputs = [
            vec![secret(PASSPHRASE), secret(PASSPHRASE)],
            account(),
            enter(),
        ]
        .concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        seen.extend(shown(&terminal));

        let rig = Rig::new();
        rig.record(RECORD_ALL);
        rig.encrypt_asked_again(PREVIOUS_PASSPHRASE);
        let inputs = [
            vec![
                secret(PASSPHRASE),
                secret(PASSPHRASE),
                secret(PREVIOUS_PASSPHRASE),
            ],
            account(),
            enter(),
        ]
        .concat();
        let mut terminal = ScriptedTerminal::new(inputs);
        let (result, _) = rig.run(&mut terminal);
        finished(&result);
        seen.extend(shown(&terminal));

        let rig = Rig::new();
        rig.record(RECORD_ALL);
        rig.encrypt_asked_again(PREVIOUS_PASSPHRASE);
        let mut answers = vec![secret(PASSPHRASE), secret(PASSPHRASE)];
        answers.extend((1..MAX_REFUSALS).map(|_| secret(WRONG_ANSWER)));
        let mut terminal = ScriptedTerminal::new(answers);
        let (result, _) = rig.run(&mut terminal);
        assert!(matches!(result, Err(ConsoleError::GaveUp)), "{result:?}");
        seen.extend(shown(&terminal));

        assert!(seen.iter().any(|line| line == PASSPHRASE_INTRO_FIRST));
        for line in &seen {
            assert!(!names_a_temporary_passphrase(line), "{line}");
            assert!(!line.to_lowercase().contains("hyprnux-install"), "{line}");
        }
    }

    // Failures.

    #[test]
    fn a_failure_of_the_engine_ends_the_console_with_a_fixed_reason_and_a_note() {
        let rig = Rig::new();
        rig.record(RECORD_NO_ZONE);
        rig.world.borrow_mut().zones_fail = true;
        let mut terminal = ScriptedTerminal::new(vec![line("Europe/Paris")]);
        let (result, journal) = rig.run(&mut terminal);
        match result {
            Err(ConsoleError::Engine(reason)) => assert_eq!(reason, REASON_INTERNAL),
            other => panic!("{other:?}"),
        }
        assert!(terminal.said_has(FAILED));
        assert!(
            journal.iter().any(|note| note.starts_with("apply:")),
            "{journal:?}"
        );
        assert!(journal.iter().all(|note| !note.contains("Europe/Paris")));
    }

    #[test]
    fn a_terminal_that_closes_ends_the_console() {
        let rig = Rig::new();
        let mut terminal = ScriptedTerminal::closing(Vec::new());
        let (result, _) = rig.run(&mut terminal);
        assert!(
            matches!(result, Err(ConsoleError::Terminal(TerminalError::Closed))),
            "{result:?}"
        );
    }

    #[test]
    fn no_error_holds_a_value() {
        for error in [
            ConsoleError::GaveUp,
            ConsoleError::Engine(REASON_UNEXPECTED.to_owned()),
            ConsoleError::Terminal(TerminalError::Closed),
            ConsoleError::Terminal(TerminalError::NotATerminal),
            ConsoleError::Terminal(TerminalError::TooLong),
        ] {
            let text = format!("{error} {error:?}");
            for word in [PASSWORD, PASSPHRASE, "ada", "/"] {
                assert!(!text.contains(word), "{text}");
            }
        }
    }

    // The sentences.

    /// Every sentence of the table above, the one per error code included.
    fn every_sentence() -> Vec<&'static str> {
        let mut all: Vec<&'static str> = ERROR_SENTENCES.iter().map(|(_, text)| *text).collect();
        all.extend([
            ALREADY_SET_UP,
            DONE,
            PROMPT_ENTER,
            HINT_SEARCH,
            NOTHING_FOUND,
            MORE_ENTRIES,
            TOO_LONG,
            FROM_INSTALL,
            WAITING_BEFORE,
            WAITING_AFTER,
            LABEL_LANGUAGE,
            LABEL_KEYBOARD,
            LABEL_VARIANT,
            LABEL_TIMEZONE,
            LABEL_HOSTNAME,
            LABEL_FULL_NAME,
            LABEL_USER_NAME,
            PROMPT_PASSWORD,
            PROMPT_REPEAT_PASSWORD,
            PASSWORDS_DIFFER,
            PASSPHRASE_INTRO_FIRST,
            PASSPHRASE_INTRO_SECOND,
            PROMPT_PASSPHRASE,
            PROMPT_REPEAT_PASSPHRASE,
            PASSPHRASES_DIFFER,
            PASSPHRASE_ALREADY_LOCKED,
            PROMPT_CURRENT_PASSPHRASE,
            PASSPHRASE_REFUSED,
            PASSPHRASE_UNCHANGED,
            REASON_INTERNAL,
            REASON_UNEXPECTED,
            REASON_NO_KEYSLOT,
            REASON_WRONG_PASSPHRASE,
        ]);
        all
    }

    #[test]
    fn the_table_has_exactly_one_sentence_for_each_error_code() {
        assert_eq!(ERROR_SENTENCES.len(), ErrorCode::ALL.len());
        for code in ErrorCode::ALL {
            let entries: Vec<&str> = ERROR_SENTENCES
                .iter()
                .filter(|(known, _)| *known == code)
                .map(|(_, text)| *text)
                .collect();
            assert_eq!(entries.len(), 1, "{}", code.name());
            assert!(!entries[0].is_empty(), "{}", code.name());
            assert_eq!(sentence_of(code), entries[0]);
        }
    }

    #[test]
    fn no_sentence_holds_a_brace_a_percent_sign_or_a_word_of_a_secret() {
        for sentence in every_sentence() {
            assert!(!sentence.is_empty());
            for forbidden in ["{", "}", "%"] {
                assert!(!sentence.contains(forbidden), "{sentence}");
            }
            for secret in [
                PASSWORD,
                OTHER_PASSWORD,
                WEAK_PASSWORD,
                PASSPHRASE,
                PREVIOUS_PASSPHRASE,
                OTHER_PASSPHRASE,
                WRONG_ANSWER,
                "tangerine",
                "violet",
                "copper",
                "nickel",
                "amber",
            ] {
                assert!(!sentence.contains(secret), "{sentence}");
            }
        }
    }

    #[test]
    fn a_sentence_names_no_request_and_no_path() {
        for sentence in every_sentence() {
            for name in [
                "create_account",
                "set_password",
                "change_passphrase",
                "catalog",
                "/etc",
                "/run",
                "/var",
            ] {
                assert!(!sentence.contains(name), "{sentence}");
            }
        }
    }

    // The small helpers.

    #[test]
    fn a_user_name_is_suggested_from_the_first_word_of_the_full_name() {
        assert_eq!(suggest_user_name("Ada Admin").as_deref(), Some("ada"));
        assert_eq!(
            suggest_user_name("  Jean-Luc Picard").as_deref(),
            Some("jeanluc")
        );
        assert_eq!(
            suggest_user_name("\u{c9}lodie Martin").as_deref(),
            Some("lodie")
        );
        assert_eq!(suggest_user_name("1234 Ada"), None);
        assert_eq!(suggest_user_name(""), None);
        let long = "a".repeat(40);
        assert_eq!(
            suggest_user_name(&long).map(|name| name.len()),
            Some(SUGGESTED_NAME_MAX)
        );
    }

    #[test]
    fn the_prompt_shows_the_default_in_brackets() {
        assert_eq!(prompt_for("Language", None), "Language: ");
        assert_eq!(
            prompt_for("Language", Some("fr_FR.UTF-8")),
            "Language [fr_FR.UTF-8]: "
        );
    }

    #[test]
    fn the_sixth_refusal_is_never_reached() {
        let mut tries = Tries::default();
        for _ in 1..MAX_REFUSALS {
            assert!(tries.refused().is_ok());
        }
        assert!(matches!(tries.refused(), Err(ConsoleError::GaveUp)));
        tries.clear();
        assert!(tries.refused().is_ok());
    }
}

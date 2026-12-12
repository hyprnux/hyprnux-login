//! The list of human accounts, established from the system's own databases.
//!
//! The parsers take bytes and return values, with no I/O, and refuse
//! anything that is not exactly the format they know: the gate closes on a
//! list that cannot be established, so a parser that guessed would only open
//! it. The collector asks the system through the closed set of programs, under
//! the password database lock, and merges what two independent sources say.

use std::collections::BTreeMap;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rustix::fs::{fcntl_lock, FlockOperation};
use rustix::io::Errno;
use serde::Deserialize;
use zeroize::Zeroizing;

use crate::collect::Env;
use crate::error::{AccountsError, FileError, ParseError, ParseKind};
use crate::gate::{hash_is_locked, Account, Credential};
use crate::process::{Call, Output, Program};
use crate::rootfs;
use crate::store::Lock;
use crate::validate::UserName;

/// The most lines of a listing the engine reads.
const MAX_LINES: usize = 100_000;
/// The most bytes read from `login.defs`.
const LOGIN_DEFS_MAX_BYTES: u64 = 64 * 1024;
/// How long a listing program may run.
const LISTING_TIMEOUT: Duration = Duration::from_secs(20);
/// The number of colon-separated fields of a `passwd` line.
const PASSWD_FIELDS: usize = 7;
/// The number of colon-separated fields of a `group` line.
const GROUP_FIELDS: usize = 4;
/// The number of colon-separated fields of a `shadow` line.
const SHADOW_FIELDS: usize = 9;
/// The exit code of a program that answered.
const EXIT_OK: i32 = 0;
/// The exit code of `getent` when the key is not in the database.
const EXIT_NOT_FOUND: i32 = 2;
/// The lowest uid `login.defs` gives to a human when it does not say.
const DEFAULT_UID_MIN: u32 = 1000;
/// The highest uid `login.defs` gives to a human when it does not say.
const DEFAULT_UID_MAX: u32 = 60000;
/// The first uid of the range systemd keeps for the home directories it
/// manages. Those accounts are people's, but they sit above the range
/// `login.defs` gives, so they are counted on their own.
const MANAGED_HOME_UID_MIN: u32 = 60001;
/// The last uid of the range systemd keeps for the home directories it
/// manages.
const MANAGED_HOME_UID_MAX: u32 = 60513;

/// A text the engine parses, named in the error of its parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Listing {
    /// The output of `getent passwd`.
    Passwd,
    /// The output of `getent group wheel`.
    Group,
    /// The output of `getent shadow` for one account.
    Shadow,
    /// The output of `userdbctl user`.
    UserDb,
    /// The content of `/etc/login.defs`.
    LoginDefs,
}

impl Listing {
    /// Every listing, in declaration order.
    pub const ALL: [Listing; 5] = [
        Listing::Passwd,
        Listing::Group,
        Listing::Shadow,
        Listing::UserDb,
        Listing::LoginDefs,
    ];

    /// The command or file the listing comes from, for logs.
    pub const fn name(self) -> &'static str {
        match self {
            Listing::Passwd => "getent passwd",
            Listing::Group => "getent group",
            Listing::Shadow => "getent shadow",
            Listing::UserDb => "userdbctl user",
            Listing::LoginDefs => "login.defs",
        }
    }
}

/// One account of `getent passwd`: the fields the engine uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswdEntry {
    /// The login name.
    pub name: String,
    /// The user id.
    pub uid: u32,
    /// The id of the primary group.
    pub gid: u32,
}

/// The `wheel` group of `getent group wheel`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupEntry {
    /// The group id.
    pub gid: u32,
    /// The names of the members that are not so by their primary group.
    pub members: Vec<String>,
}

/// One account of the user database service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserdbRecord {
    /// The login name.
    pub name: String,
    /// The user id.
    pub uid: u32,
}

/// The uids that belong to people, as `login.defs` gives them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UidRange {
    /// The lowest uid of a human account.
    pub min: u32,
    /// The highest uid of a human account.
    pub max: u32,
}

impl UidRange {
    /// The range of a system whose `login.defs` says nothing.
    pub const DEFAULT: UidRange = UidRange {
        min: DEFAULT_UID_MIN,
        max: DEFAULT_UID_MAX,
    };

    /// Whether `uid` belongs to a person: it is in the range, or in the one
    /// systemd keeps for the home directories it manages.
    pub fn is_human(self, uid: u32) -> bool {
        (self.min..=self.max).contains(&uid)
            || (MANAGED_HOME_UID_MIN..=MANAGED_HOME_UID_MAX).contains(&uid)
    }
}

/// Parses the output of `getent passwd`: one entry per line, seven fields
/// each. The name, the uid and the gid must be valid, the others are ignored.
/// A final newline is optional; an empty output is an empty list.
pub fn parse_passwd(out: &[u8]) -> Result<Vec<PasswdEntry>, ParseError> {
    passwd_entries(out).map_err(|kind| refused(Listing::Passwd, kind))
}

/// Parses the output of `getent group wheel`: exactly one line of four
/// fields, whose last one is the comma-separated member list.
pub fn parse_group(out: &[u8]) -> Result<GroupEntry, ParseError> {
    group_entry(out).map_err(|kind| refused(Listing::Group, kind))
}

/// Parses the output of `getent shadow <name>`: exactly one line of nine
/// fields, of which the second is the password hash. The hash is wiped when
/// dropped and is never put in an error.
pub fn parse_shadow_hash(out: &[u8]) -> Result<Zeroizing<String>, ParseError> {
    shadow_hash(out).map_err(|kind| refused(Listing::Shadow, kind))
}

/// Parses the output of `userdbctl --with-nss=no --json=short user`: one JSON
/// object per line, each with a string `userName` and a `uid` that fits a
/// `u32`. Other keys are ignored, because systemd adds some. An empty output
/// is an empty list.
pub fn parse_userdb_users(out: &[u8]) -> Result<Vec<UserdbRecord>, ParseError> {
    userdb_users(out).map_err(|kind| refused(Listing::UserDb, kind))
}

/// Parses the content of `/etc/login.defs` for `UID_MIN` and `UID_MAX`. The
/// last occurrence of a key wins and a missing key takes its default. A value
/// that is not an unsigned decimal number is refused, a trailing comment
/// included, and so is a range whose minimum is above its maximum.
pub fn parse_login_defs(text: &str) -> Result<UidRange, ParseError> {
    login_defs_range(text).map_err(|kind| refused(Listing::LoginDefs, kind))
}

/// Establishes the human accounts of the machine: every uid in the range of
/// `login.defs` or in the one of the managed home directories, from either
/// the system's lookup or the user database service, counted once per name and
/// uid. `owner` is the uid the files read must belong to (root, on a real
/// system); `_lock` shows that the caller holds the state lock. The password
/// database lock is held while the programs run, so `useradd` and `passwd`
/// cannot change it between the questions; if another process holds it the
/// answer is an error and nothing is asked.
pub fn collect_accounts(
    env: &Env<'_>,
    owner: u32,
    _lock: &Lock,
) -> Result<Vec<Account>, AccountsError> {
    let range = read_uid_range(env, owner)?;
    // Held until the function returns: closing the descriptor releases it.
    let _database_lock = PasswdLock::take(&env.paths.pwd_lock, owner)?;
    let passwd = list_passwd(env, range)?;
    let userdb = list_userdb(env, range)?;
    let humans = merge(passwd, userdb);
    let wheel = read_wheel(env)?;
    humans
        .iter()
        .map(|human| build_account(env, human, wheel.as_ref()))
        .collect()
}

/// A person found in at least one of the two sources.
#[derive(Debug)]
struct Human {
    name: String,
    /// The primary group, known only when the system's lookup lists the
    /// account.
    gid: Option<u32>,
}

/// The password database lock: an exclusive record lock on the file the C
/// library's `lckpwdf` locks, so the tools that change the database wait for
/// it or refuse to run.
#[derive(Debug)]
struct PasswdLock {
    /// Held for its `Drop`: closing the descriptor releases the lock.
    _file: OwnedFd,
}

impl PasswdLock {
    /// Opens the lock file and locks it without waiting.
    fn take(path: &Path, owner: u32) -> Result<PasswdLock, AccountsError> {
        let file = rootfs::open_lock_file(path, owner)?;
        fcntl_lock(&file, FlockOperation::NonBlockingLockExclusive)
            .map_err(|errno| lock_error(path, errno))?;
        Ok(PasswdLock { _file: file })
    }
}

/// Parses the content of `/etc/login.defs` for `MAIL_DIR`, the directory where
/// `useradd` makes the mailbox of an account and `userdel --remove` deletes
/// it. A line is read as shadow reads it: a key alone is skipped, the leading
/// blanks and double quotes of the value are skipped and the value ends at
/// the next double quote; the last occurrence wins. The value must be an
/// absolute path made of plain names (no `.` or `..`); any other is refused.
/// `None` when no line names it.
pub fn parse_login_defs_mail_dir(text: &str) -> Result<Option<PathBuf>, ParseError> {
    login_defs_mail_dir(text).map_err(|kind| refused(Listing::LoginDefs, kind))
}

/// The directory of the mailboxes, the one `userdel --remove` empties: the
/// `MAIL_DIR` of `login.defs` under the machine's root when it names one,
/// [`Paths::mail_spool`](crate::collect::Paths) otherwise.
pub fn mail_dir(env: &Env<'_>, owner: u32) -> Result<PathBuf, AccountsError> {
    let text = rootfs::read_root_text(&env.paths.login_defs, owner, LOGIN_DEFS_MAX_BYTES)?;
    let named = match text {
        Some(text) => parse_login_defs_mail_dir(&text)?,
        None => None,
    };
    Ok(match named {
        Some(dir) => env.paths.root.join(dir.strip_prefix("/").unwrap_or(&dir)),
        None => env.paths.mail_spool.clone(),
    })
}

/// The error for a failed attempt to lock `path`. A record lock that is held
/// by another process is refused with `EAGAIN` or with `EACCES`, depending on
/// the system; both mean the same.
fn lock_error(path: &Path, errno: Errno) -> AccountsError {
    if errno == Errno::AGAIN || errno == Errno::ACCESS {
        return AccountsError::Locked {
            path: path.to_path_buf(),
        };
    }
    AccountsError::File(FileError::Io {
        path: path.to_path_buf(),
        source: errno.into(),
    })
}

/// The uid range of the machine: `login.defs` when it exists, the defaults
/// when it does not.
fn read_uid_range(env: &Env<'_>, owner: u32) -> Result<UidRange, AccountsError> {
    let text = rootfs::read_root_text(&env.paths.login_defs, owner, LOGIN_DEFS_MAX_BYTES)?;
    match text {
        Some(text) => Ok(parse_login_defs(&text)?),
        None => Ok(UidRange::DEFAULT),
    }
}

/// The accounts of `getent passwd` whose uid is a person's.
fn list_passwd(env: &Env<'_>, range: UidRange) -> Result<Vec<PasswdEntry>, AccountsError> {
    let call = Call::new(Program::Getent)
        .arg("passwd")
        .timeout(LISTING_TIMEOUT);
    let output = run_to_success(env, &call)?;
    let mut entries = parse_passwd(&output.stdout)?;
    entries.retain(|entry| range.is_human(entry.uid));
    Ok(entries)
}

/// The accounts of the user database service whose uid is a person's. The
/// system's own lookup is left out: it is the other source.
fn list_userdb(env: &Env<'_>, range: UidRange) -> Result<Vec<UserdbRecord>, AccountsError> {
    let call = Call::new(Program::Userdbctl)
        .arg("--with-nss=no")
        .arg("--json=short")
        .arg("user")
        .timeout(LISTING_TIMEOUT);
    let output = run_to_success(env, &call)?;
    let mut records = parse_userdb_users(&output.stdout)?;
    records.retain(|record| range.is_human(record.uid));
    Ok(records)
}

/// The `wheel` group; `None` when the system has none, which means nobody is
/// a member.
fn read_wheel(env: &Env<'_>) -> Result<Option<GroupEntry>, AccountsError> {
    let call = Call::new(Program::Getent)
        .arg("group")
        .arg("wheel")
        .timeout(LISTING_TIMEOUT);
    let output = env.runner.run(&call)?;
    match output.code {
        EXIT_OK => Ok(Some(parse_group(&output.stdout)?)),
        EXIT_NOT_FOUND => Ok(None),
        code => Err(AccountsError::ProgramFailed {
            program: call.program(),
            code,
        }),
    }
}

/// Merges the two sources into one entry per name and uid, in the order of
/// the names, so the programs asked afterwards are asked in a fixed order. An
/// account the system's lookup lists keeps the primary group it gives, the
/// first one when it lists the account twice.
fn merge(passwd: Vec<PasswdEntry>, userdb: Vec<UserdbRecord>) -> Vec<Human> {
    let mut humans: BTreeMap<(String, u32), Option<u32>> = BTreeMap::new();
    for entry in passwd {
        humans
            .entry((entry.name, entry.uid))
            .or_insert(Some(entry.gid));
    }
    for record in userdb {
        humans.entry((record.name, record.uid)).or_insert(None);
    }
    humans
        .into_iter()
        .map(|((name, _uid), gid)| Human { name, gid })
        .collect()
}

/// What the gate needs to know about `human`.
///
/// An account only the user database service lists is neither in `wheel` nor
/// locked: the engine never creates such an account, so it can never be the
/// one the gate waits for, and a default that cannot arm the gate (an open
/// credential) is the safe one. The same goes for an account whose name the
/// wizard could never have created: it is counted, with no name, and its hash
/// is not looked up.
fn build_account(
    env: &Env<'_>,
    human: &Human,
    wheel: Option<&GroupEntry>,
) -> Result<Account, AccountsError> {
    let name = UserName::parse(&human.name).ok();
    let Some(gid) = human.gid else {
        return Ok(Account {
            name,
            in_wheel: false,
            credential: Credential::Open,
        });
    };
    let in_wheel =
        wheel.is_some_and(|group| group.gid == gid || group.members.contains(&human.name));
    let credential = match &name {
        Some(name) => shadow_credential(env, name)?,
        None => Credential::Open,
    };
    Ok(Account {
        name,
        in_wheel,
        credential,
    })
}

/// What the shadow entry of `name` says. No entry is [`Credential::Missing`]:
/// the password database cannot authenticate such an account, so nobody logs in
/// to it with a password, whatever its `passwd` line says. A locked hash is
/// [`Credential::Locked`]; any other field, an empty one included, is
/// [`Credential::Open`], because the account may be able to log in.
fn shadow_credential(env: &Env<'_>, name: &UserName) -> Result<Credential, AccountsError> {
    let call = Call::new(Program::Getent)
        .arg("shadow")
        .arg(name.as_str())
        .timeout(LISTING_TIMEOUT);
    let output = env.runner.run(&call)?;
    match output.code {
        EXIT_OK => {
            let hash = parse_shadow_hash(&output.stdout)?;
            Ok(if hash_is_locked(&hash) {
                Credential::Locked
            } else {
                Credential::Open
            })
        }
        EXIT_NOT_FOUND => Ok(Credential::Missing),
        code => Err(AccountsError::ProgramFailed {
            program: call.program(),
            code,
        }),
    }
}

/// Runs `call`, which must end with exit code 0.
fn run_to_success(env: &Env<'_>, call: &Call) -> Result<Output, AccountsError> {
    let output = env.runner.run(call)?;
    if output.code != EXIT_OK {
        return Err(AccountsError::ProgramFailed {
            program: call.program(),
            code: output.code,
        });
    }
    Ok(output)
}

/// A parse error for `listing`.
fn refused(listing: Listing, kind: ParseKind) -> ParseError {
    ParseError { listing, kind }
}

/// The lines of `out`, without the final newline when there is one. An empty
/// output has no line; an output of one newline has one empty line.
fn split_lines(out: &[u8]) -> Result<Vec<&[u8]>, ParseKind> {
    if out.is_empty() {
        return Ok(Vec::new());
    }
    let body = out.strip_suffix(b"\n").unwrap_or(out);
    let mut lines = Vec::new();
    for line in body.split(|byte| *byte == b'\n') {
        if lines.len() == MAX_LINES {
            return Err(ParseKind::TooManyLines { limit: MAX_LINES });
        }
        lines.push(line);
    }
    Ok(lines)
}

/// The only line of `out`; any other number of lines is refused.
fn single_line(out: &[u8]) -> Result<&[u8], ParseKind> {
    let lines = split_lines(out)?;
    match lines.as_slice() {
        [line] => Ok(*line),
        other => Err(ParseKind::LineCount { found: other.len() }),
    }
}

/// Splits `line` at its colons into exactly `N` fields. The colons are
/// counted before anything is collected, so a line of colons cannot make the
/// list grow.
fn split_fields<const N: usize>(line: &[u8], number: usize) -> Result<[&[u8]; N], ParseKind> {
    let found = line.iter().filter(|byte| **byte == b':').count() + 1;
    let wrong_count = ParseKind::FieldCount {
        line: number,
        expected: N,
        found,
    };
    if found != N {
        return Err(wrong_count);
    }
    let fields: Vec<&[u8]> = line.split(|byte| *byte == b':').collect();
    <[&[u8]; N]>::try_from(fields).map_err(|_| wrong_count)
}

/// `field` as text.
fn utf8(field: &[u8], line: usize) -> Result<&str, ParseKind> {
    std::str::from_utf8(field).map_err(|_| ParseKind::NotUtf8 { line })
}

/// `field` as a name: text, and not empty.
fn name_field(field: &[u8], line: usize) -> Result<&str, ParseKind> {
    let name = utf8(field, line)?;
    if name.is_empty() {
        return Err(ParseKind::EmptyName { line });
    }
    Ok(name)
}

/// `field` as an unsigned decimal number that fits a `u32`: digits only, so
/// no sign (a `+` included), no space and no prefix.
fn decimal(field: &[u8]) -> Option<u32> {
    if field.is_empty() || !field.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(field).ok()?.parse().ok()
}

fn passwd_entries(out: &[u8]) -> Result<Vec<PasswdEntry>, ParseKind> {
    let mut entries = Vec::new();
    for (index, line) in split_lines(out)?.into_iter().enumerate() {
        let number = index + 1;
        if line.is_empty() {
            return Err(ParseKind::BlankLine { line: number });
        }
        let [name, _, uid, gid, _, _, _] = split_fields::<PASSWD_FIELDS>(line, number)?;
        let bad_number = ParseKind::BadNumber { line: number };
        entries.push(PasswdEntry {
            name: name_field(name, number)?.to_owned(),
            uid: decimal(uid).ok_or(bad_number)?,
            gid: decimal(gid).ok_or(bad_number)?,
        });
    }
    Ok(entries)
}

fn group_entry(out: &[u8]) -> Result<GroupEntry, ParseKind> {
    let line = single_line(out)?;
    let [_, _, gid, members] = split_fields::<GROUP_FIELDS>(line, 1)?;
    let gid = decimal(gid).ok_or(ParseKind::BadNumber { line: 1 })?;
    let list = utf8(members, 1)?;
    let mut names = Vec::new();
    if !list.is_empty() {
        for member in list.split(',') {
            if member.is_empty() {
                return Err(ParseKind::EmptyName { line: 1 });
            }
            names.push(member.to_owned());
        }
    }
    Ok(GroupEntry {
        gid,
        members: names,
    })
}

fn shadow_hash(out: &[u8]) -> Result<Zeroizing<String>, ParseKind> {
    let line = single_line(out)?;
    let [_, hash, _, _, _, _, _, _, _] = split_fields::<SHADOW_FIELDS>(line, 1)?;
    Ok(Zeroizing::new(utf8(hash, 1)?.to_owned()))
}

/// The keys of a record of the user database service that the engine reads.
#[derive(Deserialize)]
struct RawUserdbRecord {
    #[serde(rename = "userName")]
    user_name: String,
    uid: u32,
}

fn userdb_users(out: &[u8]) -> Result<Vec<UserdbRecord>, ParseKind> {
    let mut records = Vec::new();
    for (index, line) in split_lines(out)?.into_iter().enumerate() {
        let number = index + 1;
        if line.is_empty() {
            return Err(ParseKind::BlankLine { line: number });
        }
        // A derived `Deserialize` also reads a JSON array as a struct, field
        // by field; a record is an object.
        if line.first() != Some(&b'{') {
            return Err(ParseKind::BadRecord { line: number });
        }
        // The parser's own message can quote the text, so it is dropped.
        let raw: RawUserdbRecord =
            serde_json::from_slice(line).map_err(|_| ParseKind::BadRecord { line: number })?;
        if raw.user_name.is_empty() {
            return Err(ParseKind::EmptyName { line: number });
        }
        records.push(UserdbRecord {
            name: raw.user_name,
            uid: raw.uid,
        });
    }
    Ok(records)
}

fn login_defs_range(text: &str) -> Result<UidRange, ParseKind> {
    let mut range = UidRange::DEFAULT;
    for (index, line) in text.lines().enumerate() {
        let number = index + 1;
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = match line.split_once(char::is_whitespace) {
            Some((key, value)) => (key, value.trim()),
            None => (line, ""),
        };
        let slot = match key {
            "UID_MIN" => &mut range.min,
            "UID_MAX" => &mut range.max,
            _ => continue,
        };
        *slot = decimal(value.as_bytes()).ok_or(ParseKind::BadValue { line: number })?;
    }
    if range.min > range.max {
        return Err(ParseKind::InvertedRange {
            min: range.min,
            max: range.max,
        });
    }
    Ok(range)
}

fn login_defs_mail_dir(text: &str) -> Result<Option<PathBuf>, ParseKind> {
    let mut dir = None;
    for (index, line) in text.lines().enumerate() {
        let number = index + 1;
        // As shadow's getdef: every isspace at the end, blanks at the start.
        let line = line.trim_end_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
        let line = line.trim_start_matches([' ', '\t']);
        let Some((key, rest)) = line.split_once([' ', '\t']) else {
            continue;
        };
        if key != "MAIL_DIR" {
            continue;
        }
        let value = rest.trim_start_matches([' ', '\t', '"']);
        let value = value.split('"').next().unwrap_or("");
        if !is_plain_absolute(value) {
            return Err(ParseKind::BadMailDir { line: number });
        }
        dir = Some(PathBuf::from(value));
    }
    Ok(dir)
}

/// Whether `value` is an absolute path made of plain names. Its parts are
/// split by hand: `Path::components` drops a `.` in the middle.
fn is_plain_absolute(value: &str) -> bool {
    value.starts_with('/')
        && !value.contains('\0')
        && value.split('/').all(|part| part != "." && part != "..")
}

/// What the tests of this module and of the ones that use it share.
#[cfg(test)]
pub(crate) mod fixtures {
    use std::collections::BTreeMap;

    use crate::error::ProcessError;
    use crate::process::fake::{exit, FakeRunner};
    use crate::process::{Call, Output, Program};

    /// What the system's databases say, as the programs would print it.
    #[derive(Debug, Clone)]
    pub(crate) struct Machine {
        /// The lines of `getent passwd`.
        pub(crate) passwd: Vec<String>,
        /// The lines of `userdbctl user`, one JSON object each.
        pub(crate) userdb: Vec<String>,
        /// The line of `getent group wheel`; `None` when there is no group.
        pub(crate) group: Option<String>,
        /// The line of `getent shadow <name>`, by name.
        pub(crate) shadow: BTreeMap<String, String>,
    }

    impl Machine {
        /// A machine with the accounts every system has and no person.
        pub(crate) fn empty() -> Machine {
            Machine {
                passwd: vec![
                    "root:x:0:0:root:/root:/bin/bash".to_owned(),
                    "nobody:x:65534:65534:Kernel Overflow User:/:/usr/bin/nologin".to_owned(),
                ],
                userdb: vec![userdb_line("root", 0), userdb_line("nobody", 65534)],
                group: None,
                shadow: BTreeMap::new(),
            }
        }

        /// Adds an account the system's lookup lists.
        pub(crate) fn with_user(mut self, name: &str, uid: u32, gid: u32) -> Machine {
            self.passwd
                .push(format!("{name}:x:{uid}:{gid}::/home/{name}:/bin/bash"));
            self
        }

        /// Adds an account only the user database service lists.
        pub(crate) fn with_userdb_user(mut self, name: &str, uid: u32) -> Machine {
            self.userdb.push(userdb_line(name, uid));
            self
        }

        /// Adds the `wheel` group.
        pub(crate) fn with_wheel(mut self, gid: u32, members: &[&str]) -> Machine {
            self.group = Some(format!("wheel:x:{gid}:{}", members.join(",")));
            self
        }

        /// Adds the shadow line of `name`, with `hash` as its password field.
        pub(crate) fn with_hash(mut self, name: &str, hash: &str) -> Machine {
            self.shadow
                .insert(name.to_owned(), format!("{name}:{hash}:19000:0:99999:7:::"));
            self
        }

        /// What the programs answer to `call`. A call the engine is not meant
        /// to make fails the test.
        pub(crate) fn answer(&self, call: &Call) -> Result<Output, ProcessError> {
            let args: Vec<&str> = call.args().iter().map(String::as_str).collect();
            match (call.program(), args.as_slice()) {
                (Program::Getent, ["passwd"]) => exit(0, &lines(&self.passwd)),
                (Program::Userdbctl, ["--with-nss=no", "--json=short", "user"]) => {
                    exit(0, &lines(&self.userdb))
                }
                (Program::Getent, ["group", "wheel"]) => match &self.group {
                    Some(line) => exit(0, &format!("{line}\n")),
                    None => exit(2, ""),
                },
                (Program::Getent, ["shadow", name]) => match self.shadow.get(*name) {
                    Some(line) => exit(0, &format!("{line}\n")),
                    None => exit(2, ""),
                },
                _ => panic!("the engine made a call the test did not expect: {call:?}"),
            }
        }

        /// A runner that answers like the machine.
        pub(crate) fn runner(&self) -> FakeRunner {
            let machine = self.clone();
            FakeRunner::new(move |call| machine.answer(call))
        }
    }

    /// The record of an account in the output of `userdbctl --json=short`.
    fn userdb_line(name: &str, uid: u32) -> String {
        format!(r#"{{"userName":"{name}","uid":{uid},"gid":{uid},"disposition":"regular"}}"#)
    }

    /// The `entries`, each ended by a newline.
    fn lines(entries: &[String]) -> String {
        entries.iter().map(|line| format!("{line}\n")).collect()
    }

    /// The command line of `call` as one text, to say what was asked.
    pub(crate) fn command_line(call: &Call) -> String {
        let mut text = call.program().name().to_owned();
        for arg in call.args() {
            text.push(' ');
            text.push_str(arg);
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{symlink, PermissionsExt};

    use super::fixtures::{command_line, Machine};
    use super::*;
    use crate::collect::fixtures::{euid, Tree};
    use crate::error::{ProcessError, UnsafeReason};
    use crate::process::fake::{exit, FakeRunner};

    const PASSWD_CALL: &str = "getent passwd";
    const USERDB_CALL: &str = "userdbctl --with-nss=no --json=short user";
    const WHEEL_CALL: &str = "getent group wheel";

    fn name(text: &str) -> UserName {
        UserName::parse(text).unwrap()
    }

    fn passwd(text: &str) -> Vec<PasswdEntry> {
        parse_passwd(text.as_bytes()).unwrap()
    }

    fn passwd_kind(out: &[u8]) -> ParseKind {
        let error = parse_passwd(out).unwrap_err();
        assert_eq!(error.listing, Listing::Passwd);
        error.kind
    }

    fn group_kind(out: &[u8]) -> ParseKind {
        let error = parse_group(out).unwrap_err();
        assert_eq!(error.listing, Listing::Group);
        error.kind
    }

    fn shadow_kind(out: &[u8]) -> ParseKind {
        let error = parse_shadow_hash(out).unwrap_err();
        assert_eq!(error.listing, Listing::Shadow);
        error.kind
    }

    fn userdb_kind(out: &[u8]) -> ParseKind {
        let error = parse_userdb_users(out).unwrap_err();
        assert_eq!(error.listing, Listing::UserDb);
        error.kind
    }

    fn login_defs_kind(text: &str) -> ParseKind {
        let error = parse_login_defs(text).unwrap_err();
        assert_eq!(error.listing, Listing::LoginDefs);
        error.kind
    }

    fn range(min: u32, max: u32) -> UidRange {
        UidRange { min, max }
    }

    #[test]
    fn every_listing_has_a_distinct_name() {
        let mut names: Vec<&str> = Listing::ALL.iter().map(|listing| listing.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), Listing::ALL.len());
    }

    // ---- getent passwd

    #[test]
    fn passwd_lines_give_a_name_a_uid_and_a_gid_each() {
        let entries =
            passwd("root:x:0:0:root:/root:/bin/bash\nada:x:1000:1001:Ada T:/home/ada:/bin/zsh\n");
        assert_eq!(
            entries,
            [
                PasswdEntry {
                    name: "root".to_owned(),
                    uid: 0,
                    gid: 0
                },
                PasswdEntry {
                    name: "ada".to_owned(),
                    uid: 1000,
                    gid: 1001
                },
            ]
        );
    }

    #[test]
    fn a_passwd_output_needs_no_final_newline_and_may_be_empty() {
        assert_eq!(passwd("a:x:1:2:::").len(), 1);
        assert_eq!(passwd("a:x:1:2:::\n").len(), 1);
        assert!(passwd("").is_empty());
    }

    #[test]
    fn the_passwd_fields_that_are_not_read_may_hold_any_byte_but_a_newline() {
        let out = b"a:x:1:2:\xff\xfe\x00 ;\"'`:/home/a:\t\n";
        assert_eq!(parse_passwd(out).unwrap().len(), 1);
    }

    #[test]
    fn a_passwd_output_with_an_empty_line_is_refused() {
        assert_eq!(passwd_kind(b"\n"), ParseKind::BlankLine { line: 1 });
        assert_eq!(
            passwd_kind(b"a:x:1:2:::\n\n"),
            ParseKind::BlankLine { line: 2 }
        );
        assert_eq!(
            passwd_kind(b"a:x:1:2:::\n\nb:x:3:4:::\n"),
            ParseKind::BlankLine { line: 2 }
        );
    }

    #[test]
    fn a_passwd_line_with_a_wrong_field_count_is_refused() {
        assert_eq!(
            passwd_kind(b"ok:x:1:2:::\nshort:x:1\n"),
            ParseKind::FieldCount {
                line: 2,
                expected: 7,
                found: 3
            }
        );
        assert_eq!(
            passwd_kind(b"a:x:1:2:::::\n"),
            ParseKind::FieldCount {
                line: 1,
                expected: 7,
                found: 9
            }
        );
        assert_eq!(
            passwd_kind(b"nocolon"),
            ParseKind::FieldCount {
                line: 1,
                expected: 7,
                found: 1
            }
        );
    }

    #[test]
    fn a_passwd_line_with_an_empty_or_unreadable_name_is_refused() {
        assert_eq!(
            passwd_kind(b":x:1:2:::\n"),
            ParseKind::EmptyName { line: 1 }
        );
        assert_eq!(
            passwd_kind(b"\xff:x:1:2:::\n"),
            ParseKind::NotUtf8 { line: 1 }
        );
    }

    #[test]
    fn a_passwd_uid_or_gid_must_be_an_unsigned_decimal_u32() {
        let accepted = ["0", "7", "007", "1000", "4294967295"];
        for number in accepted {
            let line = format!("a:x:{number}:{number}:::\n");
            assert_eq!(passwd(&line).len(), 1, "{number}");
        }
        let refused = [
            "",
            "+5",
            "-5",
            " 5",
            "5 ",
            "5.0",
            "0x10",
            "1e3",
            "4294967296",
            "five",
            "\u{663}",
        ];
        for number in refused {
            for line in [
                format!("a:x:{number}:1:::\n"),
                format!("a:x:1:{number}:::\n"),
            ] {
                assert_eq!(
                    passwd_kind(line.as_bytes()),
                    ParseKind::BadNumber { line: 1 },
                    "{number:?}"
                );
            }
        }
    }

    #[test]
    fn a_passwd_output_of_a_hundred_thousand_entries_is_read_and_one_more_is_refused() {
        let line = "a:x:1:1:::\n";
        assert_eq!(passwd(&line.repeat(MAX_LINES)).len(), MAX_LINES);
        assert_eq!(
            passwd_kind(line.repeat(MAX_LINES + 1).as_bytes()),
            ParseKind::TooManyLines { limit: MAX_LINES }
        );
    }

    // ---- getent group

    #[test]
    fn a_group_line_gives_the_gid_and_the_members() {
        let group = parse_group(b"wheel:x:998:ada,anna\n").unwrap();
        assert_eq!(group.gid, 998);
        assert_eq!(group.members, ["ada", "anna"]);
        let group = parse_group(b"wheel:x:998:ada").unwrap();
        assert_eq!(group.members, ["ada"]);
    }

    #[test]
    fn a_group_with_an_empty_member_field_has_no_members() {
        let group = parse_group(b"wheel:x:998:\n").unwrap();
        assert_eq!(group.gid, 998);
        assert!(group.members.is_empty());
    }

    #[test]
    fn a_group_with_an_empty_member_name_is_refused() {
        for line in [
            "wheel:x:1:a,",
            "wheel:x:1:,a",
            "wheel:x:1:a,,b",
            "wheel:x:1:,",
        ] {
            assert_eq!(
                group_kind(line.as_bytes()),
                ParseKind::EmptyName { line: 1 },
                "{line}"
            );
        }
    }

    #[test]
    fn a_group_output_is_exactly_one_line_of_four_fields() {
        assert_eq!(group_kind(b""), ParseKind::LineCount { found: 0 });
        assert_eq!(
            group_kind(b"wheel:x:1:a\nother:x:2:b\n"),
            ParseKind::LineCount { found: 2 }
        );
        assert_eq!(
            group_kind(b"wheel:x:1:a\n\n"),
            ParseKind::LineCount { found: 2 }
        );
        assert_eq!(
            group_kind(b"wheel:x:1\n"),
            ParseKind::FieldCount {
                line: 1,
                expected: 4,
                found: 3
            }
        );
        assert_eq!(
            group_kind(b"wheel:x:1:a:b\n"),
            ParseKind::FieldCount {
                line: 1,
                expected: 4,
                found: 5
            }
        );
    }

    #[test]
    fn a_group_gid_or_member_list_that_is_not_valid_is_refused() {
        assert_eq!(
            group_kind(b"wheel:x:-1:a\n"),
            ParseKind::BadNumber { line: 1 }
        );
        assert_eq!(
            group_kind(b"wheel:x::a\n"),
            ParseKind::BadNumber { line: 1 }
        );
        assert_eq!(
            group_kind(b"wheel:x:1:\xff\n"),
            ParseKind::NotUtf8 { line: 1 }
        );
    }

    // ---- getent shadow

    #[test]
    fn the_hash_is_the_second_field_of_a_shadow_line() {
        let line = b"ada:$6$salt$digest:19000:0:99999:7:::\n";
        assert_eq!(parse_shadow_hash(line).unwrap().as_str(), "$6$salt$digest");
        assert_eq!(parse_shadow_hash(b"a:!:::::::").unwrap().as_str(), "!");
        assert_eq!(parse_shadow_hash(b"a::::::::\n").unwrap().as_str(), "");
    }

    #[test]
    fn a_shadow_output_is_exactly_one_line_of_nine_fields() {
        assert_eq!(shadow_kind(b""), ParseKind::LineCount { found: 0 });
        assert_eq!(
            shadow_kind(b"a:!:::::::\nb:!:::::::\n"),
            ParseKind::LineCount { found: 2 }
        );
        for (line, found) in [("a:!::::::", 8), ("a:!::::::::", 10)] {
            assert_eq!(
                shadow_kind(line.as_bytes()),
                ParseKind::FieldCount {
                    line: 1,
                    expected: 9,
                    found
                },
                "{line}"
            );
        }
    }

    #[test]
    fn a_shadow_hash_that_is_not_text_is_refused() {
        assert_eq!(
            shadow_kind(b"a:\xff:::::::\n"),
            ParseKind::NotUtf8 { line: 1 }
        );
    }

    #[test]
    fn a_refused_shadow_line_never_puts_the_hash_in_the_error() {
        let secret = "$6$salt$topsecretdigest";
        for line in [
            format!("ada:{secret}:19000\n"),
            format!("ada:{secret}:19000:0:99999:7:::\nsecond:line\n"),
            format!("ada:{secret}:::::::::\n"),
        ] {
            let error = parse_shadow_hash(line.as_bytes()).unwrap_err();
            let text = format!("{error} {error:?}");
            assert!(!text.contains("topsecret"), "{text}");
            assert!(!text.contains("ada"), "{text}");
        }
    }

    // ---- userdbctl

    #[test]
    fn userdb_lines_give_a_name_and_a_uid_and_extra_keys_are_ignored() {
        let out = br#"{"userName":"root","uid":0}
{"disposition":"regular","uid":60100,"userName":"anna","privileged":{"hashedPassword":["x"]},"service":"io.systemd.Home"}
"#;
        assert_eq!(
            parse_userdb_users(out).unwrap(),
            [
                UserdbRecord {
                    name: "root".to_owned(),
                    uid: 0
                },
                UserdbRecord {
                    name: "anna".to_owned(),
                    uid: 60100
                },
            ]
        );
    }

    #[test]
    fn an_empty_userdb_output_is_an_empty_list_and_the_final_newline_is_optional() {
        assert!(parse_userdb_users(b"").unwrap().is_empty());
        assert_eq!(
            parse_userdb_users(br#"{"userName":"a","uid":1}"#)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn a_userdb_line_that_is_not_an_object_with_a_name_and_a_uid_is_refused() {
        let bad_records = [
            r#"["a",1]"#,
            r#""a""#,
            "42",
            "null",
            "not json",
            "{",
            r#"{"userName":"a"}"#,
            r#"{"uid":1}"#,
            r#"{"userName":1,"uid":1}"#,
            r#"{"userName":"a","uid":"1"}"#,
            r#"{"userName":"a","uid":-1}"#,
            r#"{"userName":"a","uid":1.5}"#,
            r#"{"userName":"a","uid":1e3}"#,
            r#"{"userName":"a","uid":4294967296}"#,
            r#"{"userName":"a","uid":1} trailing"#,
            r#"{"userName":"a","userName":"b","uid":1}"#,
            r#" {"userName":"a","uid":1}"#,
        ];
        for line in bad_records {
            assert_eq!(
                userdb_kind(format!("{line}\n").as_bytes()),
                ParseKind::BadRecord { line: 1 },
                "{line}"
            );
        }
    }

    #[test]
    fn a_userdb_output_with_a_blank_line_or_an_empty_name_is_refused() {
        assert_eq!(userdb_kind(b"\n"), ParseKind::BlankLine { line: 1 });
        assert_eq!(
            userdb_kind(b"{\"userName\":\"a\",\"uid\":1}\n\n"),
            ParseKind::BlankLine { line: 2 }
        );
        assert_eq!(
            userdb_kind(br#"{"userName":"","uid":1}"#),
            ParseKind::EmptyName { line: 1 }
        );
        assert_eq!(
            userdb_kind(b"{\"userName\":\"\xff\",\"uid\":1}"),
            ParseKind::BadRecord { line: 1 }
        );
    }

    #[test]
    fn a_userdb_output_of_a_hundred_thousand_records_is_read_and_one_more_is_refused() {
        let line = "{\"userName\":\"a\",\"uid\":1}\n";
        assert_eq!(
            parse_userdb_users(line.repeat(MAX_LINES).as_bytes())
                .unwrap()
                .len(),
            MAX_LINES
        );
        assert_eq!(
            userdb_kind(line.repeat(MAX_LINES + 1).as_bytes()),
            ParseKind::TooManyLines { limit: MAX_LINES }
        );
    }

    // ---- login.defs

    #[test]
    fn login_defs_without_the_keys_gives_the_defaults() {
        assert_eq!(parse_login_defs("").unwrap(), range(1000, 60000));
        assert_eq!(
            parse_login_defs("# UID_MIN 5\nPASS_MAX_DAYS 99999\nSYS_UID_MIN 201\n").unwrap(),
            range(1000, 60000)
        );
    }

    #[test]
    fn login_defs_keys_are_read_with_any_whitespace_and_the_last_one_wins() {
        let text = "UID_MIN\t500\n  UID_MAX    60100  \nUID_MIN 700\nUID_MIN 800\n";
        assert_eq!(parse_login_defs(text).unwrap(), range(800, 60100));
        assert_eq!(
            parse_login_defs("UID_MAX 2000\n").unwrap(),
            range(1000, 2000)
        );
        assert_eq!(
            parse_login_defs("UID_MIN 2000").unwrap(),
            range(2000, 60000)
        );
    }

    #[test]
    fn login_defs_lines_that_are_not_the_keys_are_ignored() {
        let text = "\n   \n# comment\n   # indented comment\nUID_MINX 5\nuid_min 5\nUID_MIN=5\n";
        assert_eq!(parse_login_defs(text).unwrap(), UidRange::DEFAULT);
    }

    #[test]
    fn a_login_defs_value_that_is_not_an_unsigned_decimal_is_refused() {
        let refused_values = [
            "",
            "abc",
            "-1",
            "+1",
            "1.5",
            "0x10",
            "\"1000\"",
            "1000 # comment",
            "1000 2000",
            "4294967296",
        ];
        for value in refused_values {
            for key in ["UID_MIN", "UID_MAX"] {
                let text = format!("# first\n{key} {value}\n");
                assert_eq!(
                    login_defs_kind(&text),
                    ParseKind::BadValue { line: 2 },
                    "{key} {value:?}"
                );
            }
        }
        assert_eq!(login_defs_kind("UID_MIN"), ParseKind::BadValue { line: 1 });
    }

    #[test]
    fn a_bad_value_is_refused_even_when_a_later_line_replaces_it() {
        assert_eq!(
            login_defs_kind("UID_MIN abc\nUID_MIN 1000\n"),
            ParseKind::BadValue { line: 1 }
        );
    }

    fn mail_dir_of(text: &str) -> Option<PathBuf> {
        parse_login_defs_mail_dir(text).unwrap()
    }

    #[test]
    fn login_defs_without_a_mail_dir_names_none() {
        assert_eq!(mail_dir_of(""), None);
        assert_eq!(mail_dir_of("UID_MIN 1000\n# MAIL_DIR /var/mail\n"), None);
        assert_eq!(mail_dir_of("MAIL_DIRS /x\nMAIL_FILE .mail\n"), None);
        // A key alone is skipped, as shadow skips it.
        assert_eq!(mail_dir_of("MAIL_DIR\n"), None);
        // shadow keeps a carriage return at the start: the key is another one.
        assert_eq!(mail_dir_of("\rMAIL_DIR /var/mail\n"), None);
        assert_eq!(mail_dir_of("MAIL_DIR /a\nMAIL_DIR  \n"), Some("/a".into()));
    }

    #[test]
    fn the_mail_dir_is_read_as_shadow_reads_it_and_the_last_one_wins() {
        let cases = [
            ("MAIL_DIR /var/spool/mail\n", "/var/spool/mail"),
            ("MAIL_DIR\t/var/mail", "/var/mail"),
            ("  MAIL_DIR   /srv/mail/  \r\n", "/srv/mail/"),
            ("MAIL_DIR \"/var/mail\"\n", "/var/mail"),
            ("MAIL_DIR /var/mail\"ignored\n", "/var/mail"),
            ("MAIL_DIR /var/mail\nMAIL_DIR /srv/mail\n", "/srv/mail"),
            ("MAIL_DIR /var/mail \x0b\x0c\r\n", "/var/mail"),
        ];
        for (text, dir) in cases {
            assert_eq!(mail_dir_of(text), Some(PathBuf::from(dir)), "{text:?}");
        }
    }

    #[test]
    fn a_mail_dir_that_is_not_an_absolute_path_of_plain_names_is_refused() {
        let cases = [
            ("MAIL_DIR var/mail\n", 1),
            ("UID_MIN 1000\nMAIL_DIR \"\"\n", 2),
            ("MAIL_DIR /var/../home\n", 1),
            ("MAIL_DIR /var/./mail\n", 1),
            ("MAIL_DIR ~/mail\n", 1),
            ("MAIL_DIR /var/ma\0il\n", 1),
            ("MAIL_DIR /var/mail\nMAIL_DIR mail\n", 2),
        ];
        for (text, line) in cases {
            let error = parse_login_defs_mail_dir(text).unwrap_err();
            assert_eq!(error.listing, Listing::LoginDefs, "{text:?}");
            assert_eq!(error.kind, ParseKind::BadMailDir { line }, "{text:?}");
        }
    }

    #[test]
    fn a_login_defs_range_whose_minimum_is_above_its_maximum_is_refused() {
        assert_eq!(
            login_defs_kind("UID_MIN 2000\nUID_MAX 1000\n"),
            ParseKind::InvertedRange {
                min: 2000,
                max: 1000
            }
        );
        assert_eq!(
            login_defs_kind("UID_MIN 70000\n"),
            ParseKind::InvertedRange {
                min: 70000,
                max: 60000
            }
        );
        assert_eq!(
            parse_login_defs("UID_MIN 1000\nUID_MAX 1000\n").unwrap(),
            range(1000, 1000)
        );
    }

    #[test]
    fn a_uid_is_human_in_the_range_and_in_the_managed_home_range_only() {
        let default = UidRange::DEFAULT;
        for uid in [1000, 1001, 59999, 60000, 60001, 60100, 60513] {
            assert!(default.is_human(uid), "{uid}");
        }
        for uid in [0, 1, 999, 60514, 65534, 65535, u32::MAX] {
            assert!(!default.is_human(uid), "{uid}");
        }
        let narrow = range(500, 600);
        assert!(narrow.is_human(500) && narrow.is_human(600) && narrow.is_human(60001));
        assert!(!narrow.is_human(499) && !narrow.is_human(601) && !narrow.is_human(1000));
    }

    // ---- the collector

    fn ada() -> Machine {
        Machine::empty()
            .with_user("ada", 1000, 1000)
            .with_wheel(998, &["ada"])
            .with_hash("ada", "$6$salt$digest")
    }

    fn collect_with(tree: &Tree, runner: &FakeRunner) -> Result<Vec<Account>, AccountsError> {
        let env = tree.env(runner);
        let store = tree.open_store();
        let lock = store.lock().unwrap();
        collect_accounts(&env, euid(), &lock)
    }

    fn accounts_of(machine: &Machine) -> Vec<Account> {
        let tree = Tree::new();
        collect_with(&tree, &machine.runner()).unwrap()
    }

    fn account(text: &str, in_wheel: bool, credential: Credential) -> Account {
        Account {
            name: Some(name(text)),
            in_wheel,
            credential,
        }
    }

    fn asked(runner: &FakeRunner) -> Vec<String> {
        runner.calls().iter().map(command_line).collect()
    }

    /// A runner that answers like `machine` except to the call whose command
    /// line is `target`, which it answers with `reply`.
    fn answering(
        machine: Machine,
        target: &'static str,
        reply: fn() -> Result<Output, ProcessError>,
    ) -> FakeRunner {
        FakeRunner::new(move |call| {
            if command_line(call) == target {
                reply()
            } else {
                machine.answer(call)
            }
        })
    }

    #[test]
    fn a_machine_with_no_person_has_no_account() {
        assert!(accounts_of(&Machine::empty()).is_empty());
    }

    #[test]
    fn one_regular_account_is_collected_with_its_wheel_membership_and_lock() {
        assert_eq!(
            accounts_of(&ada()),
            [account("ada", true, Credential::Open)]
        );
        let locked = ada().with_hash("ada", "!");
        assert_eq!(
            accounts_of(&locked),
            [account("ada", true, Credential::Locked)]
        );
    }

    #[test]
    fn two_regular_accounts_are_two_accounts_in_the_order_of_their_names() {
        let machine = ada().with_user("anna", 1001, 1001).with_hash("anna", "!");
        assert_eq!(
            accounts_of(&machine),
            [
                account("ada", true, Credential::Open),
                account("anna", false, Credential::Locked)
            ]
        );
    }

    #[test]
    fn an_account_both_sources_list_counts_once() {
        let machine = ada().with_userdb_user("ada", 1000);
        assert_eq!(
            accounts_of(&machine),
            [account("ada", true, Credential::Open)]
        );
    }

    #[test]
    fn an_account_only_the_user_database_lists_has_no_wheel_and_no_lock_and_no_lookup() {
        let tree = Tree::new();
        let machine = Machine::empty()
            .with_userdb_user("anna", 60100)
            .with_wheel(998, &["anna"]);
        let runner = machine.runner();
        let accounts = collect_with(&tree, &runner).unwrap();
        assert_eq!(accounts, [account("anna", false, Credential::Open)]);
        assert!(asked(&runner).iter().all(|call| !call.contains("shadow")));
    }

    #[test]
    fn the_same_name_with_two_uids_counts_twice() {
        let machine = ada().with_userdb_user("ada", 1001);
        assert_eq!(
            accounts_of(&machine),
            [
                account("ada", true, Credential::Open),
                account("ada", false, Credential::Open)
            ]
        );
        let machine = ada().with_user("ada", 1001, 1001);
        assert_eq!(accounts_of(&machine).len(), 2);
    }

    #[test]
    fn an_account_is_in_wheel_by_the_member_list_or_by_its_primary_group() {
        let by_member = Machine::empty()
            .with_user("ada", 1000, 1000)
            .with_wheel(998, &["anna", "ada"]);
        assert!(accounts_of(&by_member)[0].in_wheel);
        let by_group = Machine::empty()
            .with_user("ada", 1000, 998)
            .with_wheel(998, &[]);
        assert!(accounts_of(&by_group)[0].in_wheel);
        let neither = Machine::empty()
            .with_user("ada", 1000, 1000)
            .with_wheel(998, &["anna"]);
        assert!(!accounts_of(&neither)[0].in_wheel);
    }

    #[test]
    fn with_no_wheel_group_nobody_is_in_wheel() {
        let machine = Machine::empty().with_user("ada", 1000, 998);
        assert!(!accounts_of(&machine)[0].in_wheel);
    }

    #[test]
    fn a_member_name_must_match_exactly() {
        let machine = Machine::empty()
            .with_user("ada", 1000, 1000)
            .with_wheel(998, &["ada2", "Ada", "jerem"]);
        assert!(!accounts_of(&machine)[0].in_wheel);
    }

    #[test]
    fn an_account_with_no_shadow_line_has_a_missing_credential() {
        let machine = Machine::empty().with_user("ada", 1000, 1000);
        assert_eq!(
            accounts_of(&machine),
            [account("ada", false, Credential::Missing)]
        );
    }

    #[test]
    fn the_hash_decides_whether_the_account_is_locked() {
        let cases = [
            ("!", Credential::Locked),
            ("*", Credential::Locked),
            ("!!", Credential::Locked),
            ("!$6$salt$digest", Credential::Locked),
            ("", Credential::Open),
            ("$6$salt$digest", Credential::Open),
            ("x", Credential::Open),
        ];
        for (hash, credential) in cases {
            let machine = Machine::empty()
                .with_user("ada", 1000, 1000)
                .with_hash("ada", hash);
            assert_eq!(accounts_of(&machine)[0].credential, credential, "{hash:?}");
        }
    }

    #[test]
    fn an_account_whose_name_the_wizard_could_not_have_made_is_counted_without_a_name() {
        let tree = Tree::new();
        let machine = Machine::empty()
            .with_user("Ada", 1000, 998)
            .with_wheel(998, &[])
            .with_hash("Ada", "!");
        let runner = machine.runner();
        let accounts = collect_with(&tree, &runner).unwrap();
        assert_eq!(
            accounts,
            [Account {
                name: None,
                in_wheel: true,
                credential: Credential::Open
            }]
        );
        assert!(asked(&runner).iter().all(|call| !call.contains("shadow")));
    }

    #[test]
    fn the_accounts_outside_the_range_are_left_out() {
        let machine = Machine::empty()
            .with_user("low", 999, 999)
            .with_user("high", 60514, 60514)
            .with_user("system", 1, 1)
            .with_userdb_user("lowhomed", 500);
        assert!(accounts_of(&machine).is_empty());
        let edges = Machine::empty()
            .with_user("first", 1000, 1000)
            .with_user("last", 60000, 60000)
            .with_user("homedlow", 60001, 60001)
            .with_userdb_user("homedhigh", 60513);
        assert_eq!(accounts_of(&edges).len(), 4);
    }

    #[test]
    fn the_range_comes_from_login_defs_when_there_is_one() {
        let tree = Tree::new();
        tree.write_file(&tree.paths.login_defs, "UID_MIN 500\nUID_MAX 999\n", 0o644);
        let machine = Machine::empty()
            .with_user("anna", 500, 500)
            .with_user("ada", 1000, 1000);
        let accounts = collect_with(&tree, &machine.runner()).unwrap();
        assert_eq!(accounts, [account("anna", false, Credential::Missing)]);
    }

    #[test]
    fn the_programs_are_asked_in_a_fixed_order() {
        let tree = Tree::new();
        let machine = ada().with_user("anna", 1001, 1001);
        let runner = machine.runner();
        collect_with(&tree, &runner).unwrap();
        assert_eq!(
            asked(&runner),
            [
                PASSWD_CALL,
                USERDB_CALL,
                WHEEL_CALL,
                "getent shadow ada",
                "getent shadow anna"
            ]
        );
    }

    #[test]
    fn every_listing_is_asked_with_a_time_limit_of_twenty_seconds() {
        let tree = Tree::new();
        let runner = ada().runner();
        collect_with(&tree, &runner).unwrap();
        assert_eq!(runner.calls().len(), 4);
        for call in runner.calls() {
            assert_eq!(call.time_limit(), LISTING_TIMEOUT);
        }
    }

    #[test]
    fn the_collector_can_run_again_once_it_has_returned() {
        let tree = Tree::new();
        let runner = ada().runner();
        assert_eq!(collect_with(&tree, &runner).unwrap().len(), 1);
        assert_eq!(collect_with(&tree, &runner).unwrap().len(), 1);
    }

    #[test]
    fn the_password_database_lock_file_is_created_with_mode_0600() {
        let tree = Tree::new();
        collect_with(&tree, &Machine::empty().runner()).unwrap();
        let mode = fs::metadata(&tree.paths.pwd_lock)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_program_that_does_not_exit_zero_refuses_the_two_listings() {
        for (target, program) in [
            (PASSWD_CALL, Program::Getent),
            (USERDB_CALL, Program::Userdbctl),
        ] {
            for code in [1, 2, 3, 127] {
                let tree = Tree::new();
                let runner = FakeRunner::new(move |call| {
                    if command_line(call) == target {
                        exit(code, "")
                    } else {
                        Machine::empty().answer(call)
                    }
                });
                let result = collect_with(&tree, &runner);
                assert!(
                    matches!(
                        &result,
                        Err(AccountsError::ProgramFailed { program: failed, code: found })
                            if *failed == program && *found == code
                    ),
                    "{target} {code}: {result:?}"
                );
            }
        }
    }

    #[test]
    fn the_wheel_lookup_accepts_the_codes_zero_and_two_and_no_other() {
        for code in [1, 3, 127] {
            let tree = Tree::new();
            let runner = FakeRunner::new(move |call| {
                if command_line(call) == WHEEL_CALL {
                    exit(code, "")
                } else {
                    ada().answer(call)
                }
            });
            let result = collect_with(&tree, &runner);
            assert!(
                matches!(
                    &result,
                    Err(AccountsError::ProgramFailed { program: Program::Getent, code: found })
                        if *found == code
                ),
                "{code}: {result:?}"
            );
        }
    }

    #[test]
    fn the_shadow_lookup_accepts_the_codes_zero_and_two_and_no_other() {
        for code in [1, 3, 127] {
            let tree = Tree::new();
            let runner = FakeRunner::new(move |call| {
                if command_line(call) == "getent shadow ada" {
                    exit(code, "")
                } else {
                    ada().answer(call)
                }
            });
            let result = collect_with(&tree, &runner);
            assert!(
                matches!(
                    &result,
                    Err(AccountsError::ProgramFailed { program: Program::Getent, code: found })
                        if *found == code
                ),
                "{code}: {result:?}"
            );
        }
    }

    #[test]
    fn a_program_that_times_out_refuses_the_list() {
        for target in [PASSWD_CALL, USERDB_CALL, WHEEL_CALL, "getent shadow ada"] {
            let tree = Tree::new();
            let runner = answering(ada(), target, || {
                Err(ProcessError::TimedOut {
                    program: Program::Getent,
                })
            });
            let result = collect_with(&tree, &runner);
            assert!(
                matches!(
                    result,
                    Err(AccountsError::Process(ProcessError::TimedOut { .. }))
                ),
                "{target}"
            );
        }
    }

    #[test]
    fn output_that_does_not_parse_refuses_the_list_without_quoting_it() {
        let cases: [(&'static str, Listing); 4] = [
            (PASSWD_CALL, Listing::Passwd),
            (USERDB_CALL, Listing::UserDb),
            (WHEEL_CALL, Listing::Group),
            ("getent shadow ada", Listing::Shadow),
        ];
        for (target, listing) in cases {
            let tree = Tree::new();
            let runner = answering(ada(), target, || exit(0, "leaky:$6$secret\n"));
            let error = collect_with(&tree, &runner).unwrap_err();
            assert!(
                matches!(&error, AccountsError::Parse(parse) if parse.listing == listing),
                "{target}: {error:?}"
            );
            let text = format!("{error} {error:?}");
            assert!(
                !text.contains("leaky") && !text.contains("secret"),
                "{text}"
            );
        }
    }

    #[test]
    fn a_login_defs_that_does_not_parse_refuses_the_list_before_any_program_runs() {
        let tree = Tree::new();
        tree.write_file(&tree.paths.login_defs, "UID_MIN lots\n", 0o644);
        let runner = ada().runner();
        let error = collect_with(&tree, &runner).unwrap_err();
        assert!(matches!(
            error,
            AccountsError::Parse(ParseError {
                listing: Listing::LoginDefs,
                ..
            })
        ));
        assert!(runner.calls().is_empty());
    }

    #[test]
    fn a_login_defs_that_others_may_write_is_refused_before_any_program_runs() {
        let tree = Tree::new();
        tree.write_file(&tree.paths.login_defs, "UID_MIN 1000\n", 0o666);
        let runner = ada().runner();
        let error = collect_with(&tree, &runner).unwrap_err();
        assert!(matches!(
            error,
            AccountsError::File(FileError::Unsafe {
                reason: UnsafeReason::Permissions { .. },
                ..
            })
        ));
        assert!(runner.calls().is_empty());
    }

    #[test]
    fn a_login_defs_that_is_a_symbolic_link_or_has_another_owner_is_refused() {
        let tree = Tree::new();
        let target = tree.root().join("etc/real.defs");
        tree.write_file(&target, "UID_MIN 1000\n", 0o644);
        symlink(&target, &tree.paths.login_defs).unwrap();
        let runner = ada().runner();
        let error = collect_with(&tree, &runner).unwrap_err();
        assert!(matches!(
            error,
            AccountsError::File(FileError::Unsafe {
                reason: UnsafeReason::Symlink,
                ..
            })
        ));
        fs::remove_file(&tree.paths.login_defs).unwrap();
        tree.write_file(&tree.paths.login_defs, "UID_MIN 1000\n", 0o644);
        let env = tree.env(&runner);
        let store = tree.open_store();
        let lock = store.lock().unwrap();
        let error = collect_accounts(&env, euid() + 1, &lock).unwrap_err();
        assert!(matches!(
            error,
            AccountsError::File(FileError::Unsafe {
                reason: UnsafeReason::WrongOwner { .. },
                ..
            })
        ));
        assert!(runner.calls().is_empty());
    }

    #[test]
    fn a_lock_file_that_is_a_symbolic_link_is_refused_before_any_program_runs() {
        let tree = Tree::new();
        let target = tree.root().join("etc/elsewhere");
        fs::write(&target, b"").unwrap();
        symlink(&target, &tree.paths.pwd_lock).unwrap();
        let runner = ada().runner();
        let error = collect_with(&tree, &runner).unwrap_err();
        assert!(matches!(
            error,
            AccountsError::File(FileError::Unsafe {
                reason: UnsafeReason::Symlink,
                ..
            })
        ));
        assert!(runner.calls().is_empty());
    }

    #[test]
    fn a_lock_file_that_is_not_a_regular_file_is_refused() {
        let tree = Tree::new();
        fs::create_dir(&tree.paths.pwd_lock).unwrap();
        let runner = ada().runner();
        let error = collect_with(&tree, &runner).unwrap_err();
        assert!(matches!(error, AccountsError::File(_)), "{error:?}");
        assert!(runner.calls().is_empty());
    }

    #[test]
    fn a_lock_file_of_another_owner_is_refused() {
        let tree = Tree::new();
        let runner = ada().runner();
        collect_with(&tree, &runner).unwrap();
        let env = tree.env(&runner);
        let store = tree.open_store();
        let lock = store.lock().unwrap();
        let error = collect_accounts(&env, euid() + 1, &lock).unwrap_err();
        assert!(matches!(
            error,
            AccountsError::File(FileError::Unsafe {
                reason: UnsafeReason::WrongOwner { .. },
                ..
            })
        ));
    }

    #[test]
    fn a_lock_held_by_another_process_is_an_error_and_never_a_wait() {
        // The record lock belongs to the process, so a second descriptor of
        // the test process cannot hold it against the collector; the
        // conversion of the error the system gives another process is what
        // can be checked here.
        let path = Path::new("/etc/.pwd.lock");
        for errno in [Errno::AGAIN, Errno::ACCESS] {
            assert!(matches!(
                lock_error(path, errno),
                AccountsError::Locked { path: held } if held == path
            ));
        }
        for errno in [Errno::IO, Errno::BADF, Errno::NOLCK] {
            assert!(matches!(
                lock_error(path, errno),
                AccountsError::File(FileError::Io { .. })
            ));
        }
    }
}

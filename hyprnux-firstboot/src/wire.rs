//! The wire protocol between the greeter and the engine: one request per
//! line, one reply per line.
//!
//! A request is parsed by hand, never by a general-purpose JSON parser, so a
//! password does not pass through code that was not written for it: every
//! buffer a request is decoded into is wiped when dropped, on error paths
//! too, and no error carries any text of the request.
//!
//! The accepted grammar is one flat JSON object whose values are all strings.
//! Whitespace between tokens is space, tab, CR or LF. A string holds raw
//! UTF-8 or the escapes `\" \\ \/ \b \f \n \r \t \uXXXX` (a surrogate pair
//! for a character outside the basic plane). Keys are at most 32 bytes and
//! values at most 1024 bytes once decoded.

use std::mem;

use serde::Serialize;
use zeroize::Zeroizing;

use crate::catalog::Item;
use crate::disk::DiskNeed;
use crate::error::WireError;
use crate::prefill::{Prefill, Question};
use crate::state::{Op, Phase, Step};
use crate::validate::{
    FullName, Hostname, LayoutName, LocaleName, Secret, UserName, ValueError, VariantName, ZoneName,
};

/// The longest request line the engine reads, in bytes, newline excluded.
pub const MAX_REQUEST_BYTES: usize = 4096;
/// The longest decoded key, in bytes.
const MAX_KEY_BYTES: usize = 32;
/// The longest decoded value, in bytes.
const MAX_VALUE_BYTES: usize = 1024;

/// The key that selects the operation.
const KEY_OP: &str = "op";
/// The key that selects the kind of catalog.
const KEY_KIND: &str = "kind";
/// The key that carries a keyboard layout.
const KEY_LAYOUT: &str = "layout";
/// The key that selects the setting to apply.
const KEY_STEP: &str = "step";
/// The key that carries the value of a setting.
const KEY_VALUE: &str = "value";
/// The key that carries a keyboard variant.
const KEY_VARIANT: &str = "variant";
/// The key that carries the new disk passphrase.
const KEY_NEW: &str = "new";
/// The key that carries the current disk passphrase.
const KEY_OLD: &str = "old";
/// The key that carries the login name of the account to create.
const KEY_NAME: &str = "name";
/// The key that carries the full name of the account to create.
const KEY_FULL_NAME: &str = "full_name";
/// The key that carries the account password.
const KEY_PASSWORD: &str = "password";

/// A validated request. It holds secrets, so it cannot be cloned and its
/// `Debug` form hides them.
#[derive(Debug)]
pub enum Request {
    /// Ask for the phase and the applied steps.
    Status,
    /// Ask for a list of choices.
    Catalog(CatalogKind),
    /// Apply one setting.
    Apply(Apply),
    /// Replace the disk passphrase. `old` is given when the temporary key
    /// of the installer does not open the disks.
    ChangePassphrase {
        /// The current passphrase, if the client supplies it.
        old: Option<Secret>,
        /// The new passphrase.
        new: Secret,
    },
    /// Create the account.
    CreateAccount {
        /// The login name.
        name: UserName,
        /// The name of the person.
        full_name: FullName,
    },
    /// Set the account's password.
    SetPassword {
        /// The new password.
        password: Secret,
    },
    /// Close the first boot.
    Finish,
}

impl Request {
    /// The operation this request asks for.
    pub fn op(&self) -> Op {
        match self {
            Request::Status => Op::Status,
            Request::Catalog(_) => Op::Catalog,
            Request::Apply(_) => Op::Apply,
            Request::ChangePassphrase { .. } => Op::ChangePassphrase,
            Request::CreateAccount { .. } => Op::CreateAccount,
            Request::SetPassword { .. } => Op::SetPassword,
            Request::Finish => Op::Finish,
        }
    }
}

/// Which list a `catalog` request asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogKind {
    /// The languages the system can be set to.
    Languages,
    /// The keyboard layouts.
    Layouts,
    /// The variants of one keyboard layout.
    Variants {
        /// The layout whose variants are listed.
        layout: LayoutName,
    },
    /// The time zones.
    Zones,
}

/// One setting an `apply` request changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Apply {
    /// The system language.
    Language(LocaleName),
    /// The keyboard layout, and its variant if any.
    Keyboard {
        /// The layout.
        layout: LayoutName,
        /// The variant; absent means the layout's default.
        variant: Option<VariantName>,
    },
    /// The time zone.
    Timezone(ZoneName),
    /// The computer name.
    Hostname(Hostname),
}

/// The names of the catalog kinds on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CatalogName {
    Languages,
    Layouts,
    Variants,
    Zones,
}

impl CatalogName {
    const ALL: [CatalogName; 4] = [
        CatalogName::Languages,
        CatalogName::Layouts,
        CatalogName::Variants,
        CatalogName::Zones,
    ];

    const fn name(self) -> &'static str {
        match self {
            CatalogName::Languages => "languages",
            CatalogName::Layouts => "layouts",
            CatalogName::Variants => "variants",
            CatalogName::Zones => "zones",
        }
    }

    fn from_name(name: &str) -> Option<CatalogName> {
        CatalogName::ALL
            .into_iter()
            .find(|candidate| candidate.name() == name)
    }
}

/// Parses one request line, given without its newline. The caller wipes
/// `line` when it holds a secret.
pub fn parse_request(line: &[u8]) -> Result<Request, WireError> {
    if line.len() > MAX_REQUEST_BYTES {
        return Err(WireError::TooLarge);
    }
    let fields = parse_object(line)?;
    build_request(fields)
}

/// The decoded key and value pairs of a request, in the order they came.
/// Every key and value is wiped when dropped.
#[derive(Default)]
struct Fields {
    pairs: Vec<(Zeroizing<String>, Zeroizing<String>)>,
}

impl Fields {
    fn contains(&self, key: &str) -> bool {
        self.pairs
            .iter()
            .any(|(candidate, _)| candidate.as_str() == key)
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.pairs
            .iter()
            .find(|(candidate, _)| candidate.as_str() == key)
            .map(|(_, value)| value.as_str())
    }

    /// Removes `key` and returns its value.
    fn take(&mut self, key: &str) -> Option<Zeroizing<String>> {
        let at = self
            .pairs
            .iter()
            .position(|(candidate, _)| candidate.as_str() == key)?;
        let (_key, value) = self.pairs.remove(at);
        Some(value)
    }

    /// Like [`Fields::take`], for a key the operation requires.
    fn take_required(&mut self, key: &str) -> Result<Zeroizing<String>, WireError> {
        self.take(key).ok_or(WireError::MissingField)
    }

    /// Checks that the keys are exactly the `required` ones plus any of the
    /// `optional` ones. A key outside both sets is refused before a missing
    /// one is reported.
    fn expect_keys(&self, required: &[&str], optional: &[&str]) -> Result<(), WireError> {
        let known = |key: &str| required.contains(&key) || optional.contains(&key);
        if self.pairs.iter().any(|(key, _)| !known(key.as_str())) {
            return Err(WireError::UnknownField);
        }
        if required.iter().any(|key| !self.contains(key)) {
            return Err(WireError::MissingField);
        }
        Ok(())
    }
}

/// A position in the request bytes.
struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Cursor<'a> {
        Cursor { bytes, pos: 0 }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.pos += 1;
        Some(byte)
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.pos += 1;
        }
    }

    /// Consumes `want` or fails.
    fn expect(&mut self, want: u8) -> Result<(), WireError> {
        if self.bump() == Some(want) {
            Ok(())
        } else {
            Err(WireError::Malformed)
        }
    }

    fn is_at_end(&self) -> bool {
        self.pos >= self.bytes.len()
    }
}

/// Parses the whole line as one flat object of strings.
fn parse_object(line: &[u8]) -> Result<Fields, WireError> {
    let mut cursor = Cursor::new(line);
    let mut fields = Fields::default();
    cursor.skip_whitespace();
    cursor.expect(b'{')?;
    cursor.skip_whitespace();
    if cursor.peek() == Some(b'}') {
        cursor.pos += 1;
    } else {
        loop {
            cursor.skip_whitespace();
            let key = parse_string(&mut cursor, MAX_KEY_BYTES)?;
            if fields.contains(&key) {
                return Err(WireError::DuplicateKey);
            }
            cursor.skip_whitespace();
            cursor.expect(b':')?;
            cursor.skip_whitespace();
            let value = parse_value(&mut cursor)?;
            fields.pairs.push((key, value));
            cursor.skip_whitespace();
            match cursor.bump() {
                Some(b',') => {}
                Some(b'}') => break,
                _ => return Err(WireError::Malformed),
            }
        }
    }
    cursor.skip_whitespace();
    if cursor.is_at_end() {
        Ok(fields)
    } else {
        Err(WireError::Malformed)
    }
}

/// Parses a value: only a string is accepted. A value that starts like a
/// JSON number, boolean, null, array or object is the wrong type.
fn parse_value(cursor: &mut Cursor<'_>) -> Result<Zeroizing<String>, WireError> {
    match cursor.peek() {
        Some(b'"') => parse_string(cursor, MAX_VALUE_BYTES),
        Some(b'{' | b'[' | b't' | b'f' | b'n' | b'-' | b'0'..=b'9') => Err(WireError::BadType),
        _ => Err(WireError::Malformed),
    }
}

/// Parses a string starting at its opening quote into a wiped buffer of at
/// most `max_bytes` decoded bytes. The buffer is allocated at its final size,
/// so it never moves and leaves no unwiped copy behind.
fn parse_string(cursor: &mut Cursor<'_>, max_bytes: usize) -> Result<Zeroizing<String>, WireError> {
    cursor.expect(b'"')?;
    let mut decoded = Zeroizing::new(Vec::<u8>::with_capacity(max_bytes));
    loop {
        match cursor.bump().ok_or(WireError::Malformed)? {
            b'"' => break,
            b'\\' => {
                let ch = parse_escape(cursor)?;
                push_char(&mut decoded, ch, max_bytes)?;
            }
            byte if byte < 0x20 => return Err(WireError::Malformed),
            byte => push_bytes(&mut decoded, &[byte], max_bytes)?,
        }
    }
    into_text(decoded)
}

/// Appends `bytes` unless that would pass `max_bytes`.
fn push_bytes(
    decoded: &mut Zeroizing<Vec<u8>>,
    bytes: &[u8],
    max_bytes: usize,
) -> Result<(), WireError> {
    if decoded.len() + bytes.len() > max_bytes {
        return Err(WireError::TooLarge);
    }
    decoded.extend_from_slice(bytes);
    Ok(())
}

/// Appends the UTF-8 form of `ch`, encoded in a wiped scratch buffer.
fn push_char(
    decoded: &mut Zeroizing<Vec<u8>>,
    ch: char,
    max_bytes: usize,
) -> Result<(), WireError> {
    let mut scratch = Zeroizing::new([0u8; 4]);
    let encoded = ch.encode_utf8(&mut scratch[..]);
    push_bytes(decoded, encoded.as_bytes(), max_bytes)
}

/// Turns the decoded bytes into text, refusing invalid UTF-8. The bytes are
/// moved, not copied, and wiped if they are refused.
fn into_text(mut decoded: Zeroizing<Vec<u8>>) -> Result<Zeroizing<String>, WireError> {
    let bytes = mem::take(&mut *decoded);
    match String::from_utf8(bytes) {
        Ok(text) => Ok(Zeroizing::new(text)),
        Err(refused) => {
            drop(Zeroizing::new(refused.into_bytes()));
            Err(WireError::Malformed)
        }
    }
}

/// Moves the text of a value into a wiped byte buffer, without a copy.
fn into_bytes(mut text: Zeroizing<String>) -> Zeroizing<Vec<u8>> {
    Zeroizing::new(mem::take(&mut *text).into_bytes())
}

/// Decodes the escape after a backslash.
fn parse_escape(cursor: &mut Cursor<'_>) -> Result<char, WireError> {
    match cursor.bump().ok_or(WireError::Malformed)? {
        b'"' => Ok('"'),
        b'\\' => Ok('\\'),
        b'/' => Ok('/'),
        b'b' => Ok('\u{8}'),
        b'f' => Ok('\u{c}'),
        b'n' => Ok('\n'),
        b'r' => Ok('\r'),
        b't' => Ok('\t'),
        b'u' => parse_unicode_escape(cursor),
        _ => Err(WireError::Malformed),
    }
}

/// Decodes `XXXX` after `\u`, joining a surrogate pair. A lone surrogate is
/// refused.
fn parse_unicode_escape(cursor: &mut Cursor<'_>) -> Result<char, WireError> {
    let first = read_hex4(cursor)?;
    match first {
        0xD800..=0xDBFF => {
            cursor.expect(b'\\')?;
            cursor.expect(b'u')?;
            let second = read_hex4(cursor)?;
            if !(0xDC00..=0xDFFF).contains(&second) {
                return Err(WireError::Malformed);
            }
            let code = 0x1_0000 + ((first - 0xD800) << 10) + (second - 0xDC00);
            char::from_u32(code).ok_or(WireError::Malformed)
        }
        0xDC00..=0xDFFF => Err(WireError::Malformed),
        _ => char::from_u32(first).ok_or(WireError::Malformed),
    }
}

/// Reads four hexadecimal digits, either case.
fn read_hex4(cursor: &mut Cursor<'_>) -> Result<u32, WireError> {
    let mut unit = 0u32;
    for _ in 0..4 {
        let digit = cursor
            .bump()
            .and_then(|byte| char::from(byte).to_digit(16))
            .ok_or(WireError::Malformed)?;
        unit = unit * 16 + digit;
    }
    Ok(unit)
}

/// Selects the request by its `op` and checks the other keys against that
/// operation's set.
fn build_request(mut fields: Fields) -> Result<Request, WireError> {
    let op_text = fields.take_required(KEY_OP)?;
    let op = Op::from_name(&op_text).ok_or(WireError::UnknownOp)?;
    match op {
        Op::Status => {
            fields.expect_keys(&[], &[])?;
            Ok(Request::Status)
        }
        Op::Finish => {
            fields.expect_keys(&[], &[])?;
            Ok(Request::Finish)
        }
        Op::Catalog => build_catalog(fields),
        Op::Apply => build_apply(fields),
        Op::ChangePassphrase => build_change_passphrase(fields),
        Op::CreateAccount => build_create_account(fields),
        Op::SetPassword => build_set_password(fields),
    }
}

/// Maps a validator's refusal to `BadValue`, dropping its detail.
fn valid<T>(result: Result<T, ValueError>) -> Result<T, WireError> {
    result.map_err(|_| WireError::BadValue)
}

fn build_catalog(mut fields: Fields) -> Result<Request, WireError> {
    let kind_text = fields.get(KEY_KIND).ok_or(WireError::MissingField)?;
    let kind = CatalogName::from_name(kind_text).ok_or(WireError::BadValue)?;
    let required: &[&str] = match kind {
        CatalogName::Variants => &[KEY_KIND, KEY_LAYOUT],
        CatalogName::Languages | CatalogName::Layouts | CatalogName::Zones => &[KEY_KIND],
    };
    fields.expect_keys(required, &[])?;
    let kind = match kind {
        CatalogName::Languages => CatalogKind::Languages,
        CatalogName::Layouts => CatalogKind::Layouts,
        CatalogName::Zones => CatalogKind::Zones,
        CatalogName::Variants => CatalogKind::Variants {
            layout: valid(LayoutName::parse(&fields.take_required(KEY_LAYOUT)?))?,
        },
    };
    Ok(Request::Catalog(kind))
}

fn build_apply(mut fields: Fields) -> Result<Request, WireError> {
    let step_text = fields.get(KEY_STEP).ok_or(WireError::MissingField)?;
    let step = Step::from_name(step_text).ok_or(WireError::BadValue)?;
    let apply = match step {
        Step::Language => {
            fields.expect_keys(&[KEY_STEP, KEY_VALUE], &[])?;
            Apply::Language(valid(LocaleName::parse(&fields.take_required(KEY_VALUE)?))?)
        }
        Step::Timezone => {
            fields.expect_keys(&[KEY_STEP, KEY_VALUE], &[])?;
            Apply::Timezone(valid(ZoneName::parse(&fields.take_required(KEY_VALUE)?))?)
        }
        Step::Hostname => {
            fields.expect_keys(&[KEY_STEP, KEY_VALUE], &[])?;
            Apply::Hostname(valid(Hostname::parse(&fields.take_required(KEY_VALUE)?))?)
        }
        Step::Keyboard => {
            fields.expect_keys(&[KEY_STEP, KEY_LAYOUT], &[KEY_VARIANT])?;
            let layout = valid(LayoutName::parse(&fields.take_required(KEY_LAYOUT)?))?;
            let variant = fields
                .take(KEY_VARIANT)
                .map(|text| valid(VariantName::parse(&text)))
                .transpose()?;
            Apply::Keyboard { layout, variant }
        }
        // The passphrase has its own operation: it is not a setting by value.
        Step::Passphrase => return Err(WireError::BadValue),
    };
    Ok(Request::Apply(apply))
}

fn build_change_passphrase(mut fields: Fields) -> Result<Request, WireError> {
    fields.expect_keys(&[KEY_NEW], &[KEY_OLD])?;
    let new = valid(Secret::new_password(into_bytes(
        fields.take_required(KEY_NEW)?,
    )))?;
    let old = fields
        .take(KEY_OLD)
        .map(|text| valid(Secret::new_old_key(into_bytes(text))))
        .transpose()?;
    Ok(Request::ChangePassphrase { old, new })
}

fn build_create_account(mut fields: Fields) -> Result<Request, WireError> {
    fields.expect_keys(&[KEY_NAME, KEY_FULL_NAME], &[])?;
    let name = valid(UserName::parse(&fields.take_required(KEY_NAME)?))?;
    let full_name = valid(FullName::parse(&fields.take_required(KEY_FULL_NAME)?))?;
    Ok(Request::CreateAccount { name, full_name })
}

fn build_set_password(mut fields: Fields) -> Result<Request, WireError> {
    fields.expect_keys(&[KEY_PASSWORD], &[])?;
    let password = valid(Secret::new_password(into_bytes(
        fields.take_required(KEY_PASSWORD)?,
    )))?;
    Ok(Request::SetPassword { password })
}

/// The code of a refused request or failed operation, as the client sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ErrorCode {
    /// The gate is closed: the machine is already configured.
    AlreadyConfigured,
    /// Another client is being served.
    Busy,
    /// The operation is not allowed in the current phase.
    WrongState,
    /// The request is not in the accepted grammar.
    InvalidRequest,
    /// A value broke the rule of its field.
    InvalidValue,
    /// The account name is taken.
    NameTaken,
    /// The password quality check refused the password.
    PasswordRejected,
    /// `change_passphrase`: no device opens with the old passphrase, or not
    /// every device does.
    WrongPassphrase,
    /// `change_passphrase`: a device has no free keyslot for the new
    /// passphrase.
    NoKeyslot,
    /// The engine failed; the journal has the detail.
    Internal,
}

impl ErrorCode {
    /// Every code.
    pub const ALL: [ErrorCode; 10] = [
        ErrorCode::AlreadyConfigured,
        ErrorCode::Busy,
        ErrorCode::WrongState,
        ErrorCode::InvalidRequest,
        ErrorCode::InvalidValue,
        ErrorCode::NameTaken,
        ErrorCode::PasswordRejected,
        ErrorCode::WrongPassphrase,
        ErrorCode::NoKeyslot,
        ErrorCode::Internal,
    ];

    /// The kebab-case code sent on the wire.
    pub const fn name(self) -> &'static str {
        match self {
            ErrorCode::AlreadyConfigured => "already-configured",
            ErrorCode::Busy => "busy",
            ErrorCode::WrongState => "wrong-state",
            ErrorCode::InvalidRequest => "invalid-request",
            ErrorCode::InvalidValue => "invalid-value",
            ErrorCode::NameTaken => "name-taken",
            ErrorCode::PasswordRejected => "password-rejected",
            ErrorCode::WrongPassphrase => "wrong-passphrase",
            ErrorCode::NoKeyslot => "no-keyslot",
            ErrorCode::Internal => "internal",
        }
    }
}

impl From<&WireError> for ErrorCode {
    fn from(error: &WireError) -> ErrorCode {
        match error {
            WireError::BadValue => ErrorCode::InvalidValue,
            WireError::TooLarge
            | WireError::Malformed
            | WireError::BadType
            | WireError::DuplicateKey
            | WireError::MissingField
            | WireError::UnknownOp
            | WireError::UnknownField => ErrorCode::InvalidRequest,
        }
    }
}

/// The longest reply line the engine sends, in bytes, newline excluded. A
/// reply that would be longer is replaced by the internal error: the client
/// reads a line into a buffer of this size.
pub const MAX_REPLY_BYTES: usize = 256 * 1024;

/// What the engine answers. A reply never carries a secret nor any text of
/// the request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// The operation succeeded and has nothing to report.
    Ok,
    /// The answer to `status`.
    Status {
        /// The phase the machine is in.
        phase: Phase,
        /// The account the state names, if any.
        user: Option<String>,
        /// The steps already applied.
        applied: Vec<Step>,
        /// What the install left for the wizard to fill in, and which of the
        /// answered questions the user must confirm.
        prefill: Prefill,
        /// Whether the passphrase screen applies.
        disk: DiskNeed,
    },
    /// The answer to `catalog`.
    Catalog {
        /// The list that was asked for. For the variants of a layout it
        /// carries the layout, which the reply repeats.
        kind: CatalogKind,
        /// The choices, sorted by `id`.
        items: Vec<Item>,
    },
    /// The operation was refused or failed.
    Error(ErrorCode),
}

/// The reply sent when a reply itself cannot be serialized or is over
/// [`MAX_REPLY_BYTES`].
const INTERNAL_ERROR_LINE: &str = "{\"ok\":false,\"error\":\"internal\"}\n";

#[derive(Serialize)]
struct OkBody {
    ok: bool,
}

#[derive(Serialize)]
struct StatusBody<'a> {
    ok: bool,
    phase: Phase,
    user: Option<&'a str>,
    applied: &'a [Step],
    prefill: PrefillBody<'a>,
    confirm: Vec<&'static str>,
    disk: &'static str,
}

/// The install's answers, with the keys the install did not give left out.
/// The fields are in the order the keys have on the wire.
#[derive(Serialize)]
struct PrefillBody<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    language: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    keyboard: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timezone: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hostname: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    full_name: Option<&'a str>,
}

impl<'a> PrefillBody<'a> {
    fn new(prefill: &'a Prefill) -> PrefillBody<'a> {
        PrefillBody {
            language: prefill.language.as_ref().map(LocaleName::as_str),
            keyboard: prefill.keyboard.as_ref().map(LayoutName::as_str),
            timezone: prefill.timezone.as_ref().map(ZoneName::as_str),
            hostname: prefill.hostname.as_ref().map(Hostname::as_str),
            name: prefill.name.as_ref().map(UserName::as_str),
            full_name: prefill.full_name.as_ref().map(FullName::as_str),
        }
    }
}

#[derive(Serialize)]
struct CatalogBody<'a> {
    ok: bool,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    layout: Option<&'a str>,
    items: Vec<ItemBody<'a>>,
}

#[derive(Serialize)]
struct ItemBody<'a> {
    id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    utc_offset: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    country: Option<&'a str>,
}

#[derive(Serialize)]
struct ErrorBody {
    ok: bool,
    error: ErrorCode,
}

impl CatalogKind {
    /// The name the kind has on the wire.
    fn wire_name(&self) -> CatalogName {
        match self {
            CatalogKind::Languages => CatalogName::Languages,
            CatalogKind::Layouts => CatalogName::Layouts,
            CatalogKind::Variants { .. } => CatalogName::Variants,
            CatalogKind::Zones => CatalogName::Zones,
        }
    }

    /// The layout a request for variants names.
    fn layout(&self) -> Option<&LayoutName> {
        match self {
            CatalogKind::Variants { layout } => Some(layout),
            CatalogKind::Languages | CatalogKind::Layouts | CatalogKind::Zones => None,
        }
    }
}

/// The names of the questions the user must confirm: each one once, in the
/// order of [`Question::ALL`], and only when the install answered it. The
/// reply states that rule itself instead of relying on the list it is given.
fn confirm_names(prefill: &Prefill) -> Vec<&'static str> {
    Question::ALL
        .iter()
        .copied()
        .filter(|question| prefill.confirm.contains(question) && prefill.answered(*question))
        .map(|question| question.name())
        .collect()
}

impl Reply {
    /// The reply as one JSON line, newline included: `{"ok":true,...}` or
    /// `{"ok":false,"error":"<code>"}`. A reply over [`MAX_REPLY_BYTES`] is
    /// the internal error instead.
    pub fn to_line(&self) -> String {
        let json = match self {
            Reply::Ok => serde_json::to_string(&OkBody { ok: true }),
            Reply::Status {
                phase,
                user,
                applied,
                prefill,
                disk,
            } => serde_json::to_string(&StatusBody {
                ok: true,
                phase: *phase,
                user: user.as_deref(),
                applied,
                prefill: PrefillBody::new(prefill),
                confirm: confirm_names(prefill),
                disk: disk.name(),
            }),
            Reply::Catalog { kind, items } => serde_json::to_string(&CatalogBody {
                ok: true,
                kind: kind.wire_name().name(),
                layout: kind.layout().map(LayoutName::as_str),
                items: items
                    .iter()
                    .map(|item| ItemBody {
                        id: &item.id,
                        name: item.name.as_deref(),
                        utc_offset: item.utc_offset,
                        country: item.country.as_deref(),
                    })
                    .collect(),
            }),
            Reply::Error(code) => serde_json::to_string(&ErrorBody {
                ok: false,
                error: *code,
            }),
        };
        match json {
            Ok(mut line) if line.len() <= MAX_REPLY_BYTES => {
                line.push('\n');
                line
            }
            // Over the limit, or (it cannot happen for these plain values)
            // not serializable: the fixed line is the safe answer.
            _ => INTERNAL_ERROR_LINE.to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Request, WireError> {
        parse_request(text.as_bytes())
    }

    fn refused(text: &str) -> WireError {
        match parse(text) {
            Err(error) => error,
            Ok(request) => panic!("{text} was accepted as {request:?}"),
        }
    }

    fn accepted(text: &str) -> Request {
        match parse(text) {
            Ok(request) => request,
            Err(error) => panic!("{text} was refused: {error:?}"),
        }
    }

    fn password_of(request: &Request) -> &[u8] {
        match request {
            Request::SetPassword { password } => password.expose(),
            other => panic!("{other:?}"),
        }
    }

    // One valid request per operation.

    #[test]
    fn status_and_finish_take_no_field() {
        assert!(matches!(accepted(r#"{"op":"status"}"#), Request::Status));
        assert!(matches!(accepted(r#"{"op":"finish"}"#), Request::Finish));
    }

    #[test]
    fn catalog_kinds() {
        let cases = [
            (
                r#"{"op":"catalog","kind":"languages"}"#,
                CatalogKind::Languages,
            ),
            (r#"{"op":"catalog","kind":"layouts"}"#, CatalogKind::Layouts),
            (r#"{"op":"catalog","kind":"zones"}"#, CatalogKind::Zones),
            (
                r#"{"op":"catalog","kind":"variants","layout":"fr"}"#,
                CatalogKind::Variants {
                    layout: LayoutName::parse("fr").unwrap(),
                },
            ),
            (
                r#"{"layout":"us","kind":"variants","op":"catalog"}"#,
                CatalogKind::Variants {
                    layout: LayoutName::parse("us").unwrap(),
                },
            ),
        ];
        for (line, kind) in cases {
            match accepted(line) {
                Request::Catalog(seen) => assert_eq!(seen, kind, "{line}"),
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn apply_steps() {
        let cases = [
            (
                r#"{"op":"apply","step":"language","value":"fr_FR.UTF-8"}"#,
                Apply::Language(LocaleName::parse("fr_FR.UTF-8").unwrap()),
            ),
            (
                r#"{"op":"apply","step":"timezone","value":"Europe/Paris"}"#,
                Apply::Timezone(ZoneName::parse("Europe/Paris").unwrap()),
            ),
            (
                r#"{"op":"apply","step":"hostname","value":"my-host"}"#,
                Apply::Hostname(Hostname::parse("my-host").unwrap()),
            ),
            (
                r#"{"op":"apply","step":"keyboard","layout":"fr"}"#,
                Apply::Keyboard {
                    layout: LayoutName::parse("fr").unwrap(),
                    variant: None,
                },
            ),
            (
                r#"{"op":"apply","step":"keyboard","layout":"fr","variant":"oss"}"#,
                Apply::Keyboard {
                    layout: LayoutName::parse("fr").unwrap(),
                    variant: Some(VariantName::parse("oss").unwrap()),
                },
            ),
        ];
        for (line, apply) in cases {
            match accepted(line) {
                Request::Apply(seen) => assert_eq!(seen, apply, "{line}"),
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn change_passphrase_with_and_without_the_old_key() {
        match accepted(r#"{"op":"change_passphrase","new":"correct horse"}"#) {
            Request::ChangePassphrase { old, new } => {
                assert!(old.is_none());
                assert_eq!(new.expose(), b"correct horse");
            }
            other => panic!("{other:?}"),
        }
        match accepted(r#"{"op":"change_passphrase","old":"x","new":"correct horse"}"#) {
            Request::ChangePassphrase { old, new } => {
                assert_eq!(old.unwrap().expose(), b"x");
                assert_eq!(new.expose(), b"correct horse");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn create_account_allows_an_empty_full_name() {
        match accepted(r#"{"op":"create_account","name":"ada","full_name":"Adèle T"}"#) {
            Request::CreateAccount { name, full_name } => {
                assert_eq!(name.as_str(), "ada");
                assert_eq!(full_name.as_str(), "Adèle T");
            }
            other => panic!("{other:?}"),
        }
        match accepted(r#"{"op":"create_account","name":"ada","full_name":""}"#) {
            Request::CreateAccount { full_name, .. } => assert_eq!(full_name.as_str(), ""),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn set_password() {
        let request = accepted(r#"{"op":"set_password","password":"hunter2hunter2"}"#);
        assert_eq!(password_of(&request), b"hunter2hunter2");
        assert_eq!(request.op(), Op::SetPassword);
    }

    #[test]
    fn request_op_matches_the_wire_op() {
        let lines = [
            (r#"{"op":"status"}"#, Op::Status),
            (r#"{"op":"catalog","kind":"zones"}"#, Op::Catalog),
            (r#"{"op":"apply","step":"hostname","value":"h"}"#, Op::Apply),
            (
                r#"{"op":"change_passphrase","new":"correct horse"}"#,
                Op::ChangePassphrase,
            ),
            (
                r#"{"op":"create_account","name":"jt","full_name":""}"#,
                Op::CreateAccount,
            ),
            (
                r#"{"op":"set_password","password":"12345678"}"#,
                Op::SetPassword,
            ),
            (r#"{"op":"finish"}"#, Op::Finish),
        ];
        assert_eq!(lines.map(|(_, op)| op), Op::ALL);
        for (line, op) in lines {
            assert_eq!(accepted(line).op(), op, "{line}");
        }
    }

    // Whitespace and strings.

    #[test]
    fn whitespace_between_tokens() {
        for line in [
            " \t\r\n{ \n\"op\" \t: \r\"status\" }\n ",
            "{\"op\":\"status\"}   ",
            "{\r\n\t\"op\"\r\n:\r\n\"status\"\r\n}",
        ] {
            assert!(matches!(accepted(line), Request::Status), "{line:?}");
        }
    }

    #[test]
    fn other_whitespace_is_refused() {
        for line in [
            "\u{b}{\"op\":\"status\"}",
            "{\"op\":\"status\"}\u{c}",
            "{\"op\":\u{a0}\"status\"}",
            "\u{feff}{\"op\":\"status\"}",
        ] {
            assert_eq!(refused(line), WireError::Malformed, "{line:?}");
        }
    }

    #[test]
    fn unicode_raw_and_escaped_decode_to_the_same_bytes() {
        let raw = accepted("{\"op\":\"set_password\",\"password\":\"caf\u{e9} pass\"}");
        assert_eq!(password_of(&raw), "café pass".as_bytes());
        let escaped = accepted(r#"{"op":"set_password","password":"caf\u00e9 pass"}"#);
        assert_eq!(password_of(&escaped), "café pass".as_bytes());
        let upper = accepted(r#"{"op":"set_password","password":"caf\u00E9 pass"}"#);
        assert_eq!(password_of(&upper), "café pass".as_bytes());
    }

    #[test]
    fn a_surrogate_pair_decodes_to_one_character() {
        let request = accepted(r#"{"op":"set_password","password":"pass\uD83D\uDE00word"}"#);
        assert_eq!(password_of(&request), "pass😀word".as_bytes());
        let lower = accepted(r#"{"op":"set_password","password":"pass\ud83d\ude00word"}"#);
        assert_eq!(password_of(&lower), "pass😀word".as_bytes());
    }

    #[test]
    fn every_simple_escape_decodes() {
        let request = accepted(r#"{"op":"set_password","password":"a\"b\\c\/d\be\ff\ng\rh\ti"}"#);
        assert_eq!(
            password_of(&request),
            "a\"b\\c/d\u{8}e\u{c}f\ng\rh\ti".as_bytes()
        );
    }

    #[test]
    fn an_escaped_nul_in_a_password_is_a_bad_value() {
        assert_eq!(
            refused(r#"{"op":"set_password","password":"abcd\u0000efgh"}"#),
            WireError::BadValue
        );
    }

    #[test]
    fn keys_may_be_escaped_too() {
        assert!(matches!(
            accepted(r#"{"\u006fp":"status"}"#),
            Request::Status
        ));
    }

    #[test]
    fn bad_escapes_and_bad_bytes_are_malformed() {
        let cases: &[&[u8]] = &[
            br#"{"op":"st\x61tus"}"#,
            br#"{"op":"st\atus"}"#,
            br#"{"op":"status\"}"#,
            br#"{"op":"st\u12"}"#,
            br#"{"op":"st\u12G4"}"#,
            br#"{"op":"st\uZZZZ"}"#,
            br#"{"op":"st\u"}"#,
            br#"{"op":"st\uD83D"}"#,
            br#"{"op":"st\uD83Dx"}"#,
            br#"{"op":"st\uD83D\n"}"#,
            br#"{"op":"st\uD83D\u0041"}"#,
            br#"{"op":"st\uD83D\uD83D"}"#,
            br#"{"op":"st\uDE00"}"#,
            br#"{"op":"st\uDE00\uD83D"}"#,
            b"{\"op\":\"st\x01atus\"}",
            b"{\"op\":\"st\natus\"}",
            b"{\"op\":\"st\tatus\"}",
            b"{\"op\":\"st\xffatus\"}",
            b"{\"op\":\"st\xc3\"}",
            b"{\"op\":\"st\xc3(\"}",
            b"{\"op\":\"st\xe2\x82\"}",
            b"{\"op\":\"st\xed\xa0\x80\"}",
            b"{\"op\":\"st\xc0\x80\"}",
        ];
        for line in cases {
            assert_eq!(
                parse_request(line).unwrap_err(),
                WireError::Malformed,
                "{}",
                String::from_utf8_lossy(line)
            );
        }
    }

    #[test]
    fn a_raw_continuation_after_an_escape_is_not_joined() {
        // `\u00C3` is a complete character; a raw continuation byte after it
        // does not combine with anything.
        assert_eq!(
            parse_request(b"{\"op\":\"st\\u00C3\xa9\"}").unwrap_err(),
            WireError::Malformed
        );
    }

    #[test]
    fn broken_structure_is_malformed() {
        for line in [
            "",
            " ",
            "\n",
            "\t \r\n",
            "{",
            "}",
            "{\"op\"",
            "{\"op\":",
            "{\"op\":\"status\"",
            "{\"op\":\"status",
            "{\"op\":\"status\",}",
            "{,\"op\":\"status\"}",
            "{\"op\" \"status\"}",
            "{\"op\";\"status\"}",
            "{op:\"status\"}",
            "{'op':'status'}",
            "{\"op\":\"status\"} x",
            "{\"op\":\"status\"}{\"op\":\"status\"}",
            "{\"op\":\"status\"},",
            "{\"op\":\"status\"}\0",
            "[\"op\",\"status\"]",
            "\"status\"",
            "status",
            "null",
            "{\"op\":\"status\" \"x\":\"y\"}",
            "{\"op\":x}",
            "{\"op\":}",
            "{\"op\":\"status\":\"x\"}",
        ] {
            assert_eq!(refused(line), WireError::Malformed, "{line:?}");
        }
    }

    // Types and keys.

    #[test]
    fn a_non_string_value_is_a_bad_type() {
        for value in [
            "1",
            "-1",
            "0",
            "1.5",
            "true",
            "false",
            "null",
            "[]",
            "[\"status\"]",
            "{}",
            "{\"a\":\"b\"}",
        ] {
            let line = format!("{{\"op\":{value}}}");
            assert_eq!(refused(&line), WireError::BadType, "{line}");
            let line = format!("{{\"op\":\"status\",\"x\":{value}}}");
            assert_eq!(refused(&line), WireError::BadType, "{line}");
        }
    }

    #[test]
    fn duplicate_keys_are_refused() {
        for line in [
            r#"{"op":"status","op":"status"}"#,
            r#"{"op":"set_password","password":"12345678","password":"87654321"}"#,
            r#"{"op":"set_password","password":"12345678","\u0070assword":"x"}"#,
            r#"{"a":"1","op":"status","a":"2"}"#,
        ] {
            assert_eq!(refused(line), WireError::DuplicateKey, "{line}");
        }
    }

    #[test]
    fn the_first_error_in_reading_order_wins() {
        assert_eq!(
            refused(r#"{"op":"status","op":1}"#),
            WireError::DuplicateKey
        );
        assert_eq!(refused(r#"{"a":1,"a":"x"}"#), WireError::BadType);
    }

    #[test]
    fn missing_op_and_unknown_op() {
        for line in [
            "{}",
            r#"{ }"#,
            r#"{"password":"12345678"}"#,
            r#"{"Op":"status"}"#,
        ] {
            assert_eq!(refused(line), WireError::MissingField, "{line}");
        }
        for line in [
            r#"{"op":"nope"}"#,
            r#"{"op":""}"#,
            r#"{"op":"Status"}"#,
            r#"{"op":"status "}"#,
            r#"{"op":"change-passphrase"}"#,
            r#"{"op":"apply_step"}"#,
        ] {
            assert_eq!(refused(line), WireError::UnknownOp, "{line}");
        }
    }

    #[test]
    fn a_key_outside_the_operations_set_is_unknown() {
        for line in [
            r#"{"op":"status","x":"y"}"#,
            r#"{"op":"finish","x":"y"}"#,
            r#"{"op":"catalog","kind":"zones","layout":"fr"}"#,
            r#"{"op":"catalog","kind":"languages","x":"y"}"#,
            r#"{"op":"catalog","kind":"layouts","layout":"fr"}"#,
            r#"{"op":"apply","step":"language","value":"fr_FR.UTF-8","layout":"fr"}"#,
            r#"{"op":"apply","step":"keyboard","layout":"fr","value":"x"}"#,
            r#"{"op":"apply","step":"hostname","value":"h","variant":"x"}"#,
            r#"{"op":"change_passphrase","new":"correct horse","password":"x"}"#,
            r#"{"op":"create_account","name":"jt","full_name":"","password":"x"}"#,
            r#"{"op":"set_password","password":"12345678","name":"jt"}"#,
        ] {
            assert_eq!(refused(line), WireError::UnknownField, "{line}");
        }
    }

    #[test]
    fn an_unknown_key_is_reported_before_a_missing_one() {
        assert_eq!(
            refused(r#"{"op":"set_password","pw":"12345678"}"#),
            WireError::UnknownField
        );
    }

    #[test]
    fn a_missing_required_key() {
        for line in [
            r#"{"op":"catalog"}"#,
            r#"{"op":"catalog","kind":"variants"}"#,
            r#"{"op":"apply"}"#,
            r#"{"op":"apply","step":"language"}"#,
            r#"{"op":"apply","step":"timezone"}"#,
            r#"{"op":"apply","step":"hostname"}"#,
            r#"{"op":"apply","step":"keyboard"}"#,
            r#"{"op":"apply","step":"keyboard","variant":"oss"}"#,
            r#"{"op":"change_passphrase"}"#,
            r#"{"op":"change_passphrase","old":"x"}"#,
            r#"{"op":"create_account","name":"ada"}"#,
            r#"{"op":"create_account","full_name":"J"}"#,
            r#"{"op":"set_password"}"#,
        ] {
            assert_eq!(refused(line), WireError::MissingField, "{line}");
        }
    }

    #[test]
    fn a_value_that_fails_its_validator_is_a_bad_value() {
        for line in [
            r#"{"op":"catalog","kind":"bogus"}"#,
            r#"{"op":"catalog","kind":""}"#,
            r#"{"op":"catalog","kind":"variants","layout":"FR"}"#,
            r#"{"op":"catalog","kind":"variants","layout":""}"#,
            r#"{"op":"apply","step":"bogus","value":"x"}"#,
            r#"{"op":"apply","step":"passphrase","value":"x"}"#,
            r#"{"op":"apply","step":"language","value":"C.UTF-8"}"#,
            r#"{"op":"apply","step":"language","value":"fr_FR"}"#,
            r#"{"op":"apply","step":"timezone","value":"../etc/passwd"}"#,
            r#"{"op":"apply","step":"hostname","value":"Bad_Host"}"#,
            r#"{"op":"apply","step":"keyboard","layout":"fr-ca"}"#,
            r#"{"op":"apply","step":"keyboard","layout":"fr","variant":""}"#,
            r#"{"op":"apply","step":"keyboard","layout":"fr","variant":"a b"}"#,
            r#"{"op":"change_passphrase","new":"short"}"#,
            r#"{"op":"change_passphrase","new":"correct horse","old":""}"#,
            r#"{"op":"change_passphrase","new":"correct horse","old":"a\u0000b"}"#,
            r#"{"op":"create_account","name":"root","full_name":"x"}"#,
            r#"{"op":"create_account","name":"Ada","full_name":"x"}"#,
            r#"{"op":"create_account","name":"ada","full_name":"a:b"}"#,
            r#"{"op":"create_account","name":"ada","full_name":" x"}"#,
            r#"{"op":"set_password","password":"short"}"#,
            r#"{"op":"set_password","password":""}"#,
        ] {
            assert_eq!(refused(line), WireError::BadValue, "{line}");
        }
    }

    // Sizes.

    #[test]
    fn the_request_size_limit_is_exact() {
        let base = r#"{"op":"status"}"#;
        let at_limit = format!("{base}{}", " ".repeat(MAX_REQUEST_BYTES - base.len()));
        assert_eq!(at_limit.len(), MAX_REQUEST_BYTES);
        assert!(matches!(accepted(&at_limit), Request::Status));
        let over = format!("{at_limit} ");
        assert_eq!(over.len(), MAX_REQUEST_BYTES + 1);
        assert_eq!(refused(&over), WireError::TooLarge);
    }

    #[test]
    fn the_size_check_comes_first() {
        let garbage = vec![0xff; MAX_REQUEST_BYTES + 1];
        assert_eq!(parse_request(&garbage).unwrap_err(), WireError::TooLarge);
    }

    #[test]
    fn the_key_size_limit_is_exact() {
        let at_limit = format!(r#"{{"op":"status","{}":"y"}}"#, "k".repeat(32));
        assert_eq!(refused(&at_limit), WireError::UnknownField);
        let over = format!(r#"{{"op":"status","{}":"y"}}"#, "k".repeat(33));
        assert_eq!(refused(&over), WireError::TooLarge);
        let escaped_over = format!(r#"{{"op":"status","{}":"y"}}"#, r"\u006b".repeat(33));
        assert_eq!(refused(&escaped_over), WireError::TooLarge);
    }

    #[test]
    fn the_value_size_limit_is_exact() {
        let at_limit = format!(r#"{{"op":"{}"}}"#, "v".repeat(1024));
        assert_eq!(refused(&at_limit), WireError::UnknownOp);
        let over = format!(r#"{{"op":"{}"}}"#, "v".repeat(1025));
        assert_eq!(refused(&over), WireError::TooLarge);
    }

    #[test]
    fn the_value_limit_counts_decoded_bytes() {
        let at_limit = format!(r#"{{"op":"{}"}}"#, "é".repeat(512));
        assert_eq!(refused(&at_limit), WireError::UnknownOp);
        let over = format!(r#"{{"op":"{}"}}"#, "é".repeat(513));
        assert_eq!(refused(&over), WireError::TooLarge);
        let escaped_at_limit = format!(r#"{{"op":"{}"}}"#, r"\u00e9".repeat(512));
        assert_eq!(refused(&escaped_at_limit), WireError::UnknownOp);
        let escaped_over = format!(r#"{{"op":"{}"}}"#, r"\u00e9".repeat(513));
        assert_eq!(refused(&escaped_over), WireError::TooLarge);
        let pair_over = format!(r#"{{"op":"{}\uD83D\uDE00"}}"#, "v".repeat(1021));
        assert_eq!(refused(&pair_over), WireError::TooLarge);
        let pair_at_limit = format!(r#"{{"op":"{}\uD83D\uDE00"}}"#, "v".repeat(1020));
        assert_eq!(refused(&pair_at_limit), WireError::UnknownOp);
    }

    // No input text in any error.

    #[test]
    fn no_error_carries_any_text_of_the_request() {
        let lines = [
            r#"{"op":"set_password","password":"hunter2hunter2","x":"y"}"#,
            r#"{"op":"set_password","password":"hunter2hunter2","password":"hunter2hunter2"}"#,
            r#"{"op":"set_password","password":"hunter2hunter2"#,
            r#"{"op":"set_password","password":"hunter2hunter2",}"#,
            r#"{"op":"set_password","password":"hunter2hunter2"} hunter2hunter2"#,
            r#"{"op":"set_password","password":"hunter2hunter2","hunter2hunter2":"y"}"#,
            r#"{"op":"set_password","password":"hunter2hunter2","n":1}"#,
            r#"{"op":"set_password","password":"hunter2hunter2\q"}"#,
            r#"{"op":"set_password","password":"hunter2"}"#,
            r#"{"op":"hunter2hunter2","password":"hunter2hunter2"}"#,
            r#"{"op":"create_account","name":"Hunter2hunter2","full_name":"hunter2hunter2"}"#,
            r#"{"op":"change_passphrase","new":"hunter2hunter2","old":"hunter2hunter2","hunter2hunter2":"y"}"#,
            r#"{"op":"catalog","kind":"hunter2hunter2"}"#,
            r#"{"op":"apply","step":"hunter2hunter2","value":"hunter2hunter2"}"#,
            r#"{"hunter2hunter2":"hunter2hunter2"}"#,
        ];
        for line in lines {
            let error = refused(line);
            assert!(!format!("{error:?}").contains("hunter2"), "{line}");
            assert!(!error.to_string().contains("hunter2"), "{line}");
            assert!(!error.code().contains("hunter2"), "{line}");
        }
    }

    #[test]
    fn an_accepted_request_hides_its_secrets_in_debug_output() {
        let request = accepted(r#"{"op":"set_password","password":"hunter2hunter2"}"#);
        assert!(!format!("{request:?}").contains("hunter2"));
        assert!(!format!("{request:#?}").contains("hunter2"));
        let request =
            accepted(r#"{"op":"change_passphrase","old":"hunter2hunter2","new":"hunter3hunter3"}"#);
        let shown = format!("{request:?}");
        assert!(!shown.contains("hunter"), "{shown}");
    }

    #[test]
    fn wire_error_codes_are_stable() {
        let expected = [
            "too-large",
            "malformed",
            "bad-type",
            "duplicate-key",
            "missing-field",
            "unknown-op",
            "unknown-field",
            "bad-value",
        ];
        assert_eq!(WireError::ALL.map(|error| error.code()), expected);
    }

    // Replies.

    fn as_json(reply: &Reply) -> serde_json::Value {
        let line = reply.to_line();
        assert!(line.ends_with('\n'), "{line:?}");
        assert_eq!(line.matches('\n').count(), 1, "{line:?}");
        serde_json::from_str(&line).unwrap()
    }

    #[test]
    fn error_replies_have_the_documented_shape() {
        for code in ErrorCode::ALL {
            assert_eq!(
                as_json(&Reply::Error(code)),
                serde_json::json!({"ok": false, "error": code.name()})
            );
        }
        assert_eq!(
            Reply::Error(ErrorCode::AlreadyConfigured).to_line(),
            "{\"ok\":false,\"error\":\"already-configured\"}\n"
        );
    }

    #[test]
    fn error_code_names_match_serde() {
        let names = ErrorCode::ALL.map(ErrorCode::name);
        assert_eq!(
            names,
            [
                "already-configured",
                "busy",
                "wrong-state",
                "invalid-request",
                "invalid-value",
                "name-taken",
                "password-rejected",
                "wrong-passphrase",
                "no-keyslot",
                "internal"
            ]
        );
        for code in ErrorCode::ALL {
            assert_eq!(
                serde_json::to_string(&code).unwrap(),
                format!("\"{}\"", code.name())
            );
        }
    }

    #[test]
    fn the_fixed_internal_line_is_the_internal_reply() {
        assert_eq!(
            Reply::Error(ErrorCode::Internal).to_line(),
            INTERNAL_ERROR_LINE
        );
    }

    /// The answers the install recorded in the examples of the protocol.
    fn install_prefill() -> Prefill {
        Prefill {
            language: Some(LocaleName::parse("fr_FR.UTF-8").unwrap()),
            keyboard: Some(LayoutName::parse("fr").unwrap()),
            timezone: Some(ZoneName::parse("Europe/Paris").unwrap()),
            hostname: Some(Hostname::parse("ws001").unwrap()),
            name: Some(UserName::parse("ada").unwrap()),
            full_name: Some(FullName::parse("Ada Admin").unwrap()),
            confirm: vec![Question::Timezone],
        }
    }

    fn fresh_status(prefill: Prefill) -> Reply {
        Reply::Status {
            phase: Phase::Fresh,
            user: None,
            applied: vec![],
            prefill,
            disk: DiskNeed::NotNeeded,
        }
    }

    fn item(id: &str, name: Option<&str>) -> Item {
        Item {
            id: id.to_owned(),
            name: name.map(str::to_owned),
            utc_offset: None,
            country: None,
        }
    }

    /// A time zone with its offset from UTC, in seconds.
    fn zone(id: &str, utc_offset: i32) -> Item {
        Item {
            utc_offset: Some(utc_offset),
            ..item(id, None)
        }
    }

    #[test]
    fn ok_and_status_replies_have_the_documented_shape() {
        assert_eq!(as_json(&Reply::Ok), serde_json::json!({"ok": true}));
        assert_eq!(Reply::Ok.to_line(), "{\"ok\":true}\n");
        let status = Reply::Status {
            phase: Phase::PendingPassword,
            user: Some("ada".into()),
            applied: vec![Step::Language, Step::Timezone],
            prefill: Prefill::default(),
            disk: DiskNeed::NotNeeded,
        };
        assert_eq!(
            as_json(&status),
            serde_json::json!({
                "ok": true,
                "phase": "pending-password",
                "user": "ada",
                "applied": ["language", "timezone"],
                "prefill": {},
                "confirm": [],
                "disk": "not-needed",
            })
        );
        assert_eq!(
            as_json(&fresh_status(Prefill::default())),
            serde_json::json!({
                "ok": true,
                "phase": "fresh",
                "user": null,
                "applied": [],
                "prefill": {},
                "confirm": [],
                "disk": "not-needed",
            })
        );
    }

    #[test]
    fn a_status_without_a_prefill_has_an_empty_object_and_an_empty_list() {
        assert_eq!(
            fresh_status(Prefill::default()).to_line(),
            "{\"ok\":true,\"phase\":\"fresh\",\"user\":null,\"applied\":[],\"prefill\":{},\"confirm\":[],\"disk\":\"not-needed\"}\n"
        );
    }

    #[test]
    fn the_status_line_carries_the_disk_need_last_for_both_values() {
        for (disk, name) in [
            (DiskNeed::NotNeeded, "not-needed"),
            (DiskNeed::Needed, "needed"),
        ] {
            let Reply::Status {
                phase,
                user,
                applied,
                prefill,
                ..
            } = fresh_status(Prefill::default())
            else {
                panic!("a status");
            };
            let reply = Reply::Status {
                phase,
                user,
                applied,
                prefill,
                disk,
            };
            let line = reply.to_line();
            assert!(
                line.ends_with(&format!("\"confirm\":[],\"disk\":\"{name}\"}}\n")),
                "{line}"
            );
            assert_eq!(as_json(&reply)["disk"], serde_json::json!(name));
        }
    }

    #[test]
    fn the_two_disk_error_codes_serialize_to_their_documented_names() {
        assert_eq!(
            Reply::Error(ErrorCode::WrongPassphrase).to_line(),
            "{\"ok\":false,\"error\":\"wrong-passphrase\"}\n"
        );
        assert_eq!(
            Reply::Error(ErrorCode::NoKeyslot).to_line(),
            "{\"ok\":false,\"error\":\"no-keyslot\"}\n"
        );
    }

    #[test]
    fn a_status_with_the_whole_install_record_is_one_line() {
        assert_eq!(
            fresh_status(install_prefill()).to_line(),
            concat!(
                "{\"ok\":true,\"phase\":\"fresh\",\"user\":null,\"applied\":[],",
                "\"prefill\":{\"language\":\"fr_FR.UTF-8\",\"keyboard\":\"fr\",",
                "\"timezone\":\"Europe/Paris\",\"hostname\":\"ws001\",",
                "\"name\":\"ada\",\"full_name\":\"Ada Admin\"},",
                "\"confirm\":[\"timezone\"],\"disk\":\"not-needed\"}\n"
            )
        );
    }

    #[test]
    fn status_keys_and_prefill_keys_come_in_the_documented_order() {
        let line = fresh_status(install_prefill()).to_line();
        let keys = [
            "\"ok\"",
            "\"phase\"",
            "\"user\"",
            "\"applied\"",
            "\"prefill\"",
            "\"language\"",
            "\"keyboard\"",
            "\"timezone\"",
            "\"hostname\"",
            "\"name\"",
            "\"full_name\"",
            "\"confirm\"",
            "\"disk\"",
        ];
        let positions: Vec<usize> = keys
            .iter()
            .map(|key| line.find(key).unwrap_or_else(|| panic!("{key} in {line}")))
            .collect();
        assert!(positions.windows(2).all(|pair| pair[0] < pair[1]), "{line}");
    }

    #[test]
    fn a_prefill_holds_only_the_keys_the_install_gave() {
        let prefill = Prefill {
            language: Some(LocaleName::parse("fr_FR.UTF-8").unwrap()),
            hostname: Some(Hostname::parse("ws001").unwrap()),
            ..Prefill::default()
        };
        assert_eq!(
            as_json(&fresh_status(prefill)),
            serde_json::json!({
                "ok": true,
                "phase": "fresh",
                "user": null,
                "applied": [],
                "prefill": {"language": "fr_FR.UTF-8", "hostname": "ws001"},
                "confirm": [],
                "disk": "not-needed",
            })
        );
    }

    #[test]
    fn a_prefilled_accent_is_sent_as_plain_utf8() {
        let prefill = Prefill {
            full_name: Some(FullName::parse("Adèle").unwrap()),
            ..Prefill::default()
        };
        assert!(fresh_status(prefill)
            .to_line()
            .contains("\"full_name\":\"Adèle\""));
    }

    #[test]
    fn the_confirm_list_has_each_question_once_in_the_order_of_the_questions() {
        let prefill = Prefill {
            confirm: vec![
                Question::Hostname,
                Question::Language,
                Question::Hostname,
                Question::Language,
            ],
            ..install_prefill()
        };
        assert_eq!(
            as_json(&fresh_status(prefill))["confirm"],
            serde_json::json!(["language", "hostname"])
        );
    }

    #[test]
    fn a_confirmed_question_the_install_did_not_answer_is_left_out() {
        let prefill = Prefill {
            timezone: None,
            confirm: vec![Question::Timezone, Question::Keyboard],
            ..install_prefill()
        };
        assert_eq!(
            as_json(&fresh_status(prefill))["confirm"],
            serde_json::json!(["keyboard"])
        );
    }

    #[test]
    fn catalog_replies_have_the_documented_shape() {
        let zones = Reply::Catalog {
            kind: CatalogKind::Zones,
            items: vec![zone("Africa/Abidjan", 0), zone("Europe/Paris", 3600)],
        };
        assert_eq!(
            zones.to_line(),
            "{\"ok\":true,\"kind\":\"zones\",\"items\":[{\"id\":\"Africa/Abidjan\",\"utc_offset\":0},{\"id\":\"Europe/Paris\",\"utc_offset\":3600}]}\n"
        );
        // A zone whose file gives no offset has no `utc_offset`.
        let without = Reply::Catalog {
            kind: CatalogKind::Zones,
            items: vec![zone("America/St_Johns", -12600), item("Factory", None)],
        };
        assert_eq!(
            without.to_line(),
            "{\"ok\":true,\"kind\":\"zones\",\"items\":[{\"id\":\"America/St_Johns\",\"utc_offset\":-12600},{\"id\":\"Factory\"}]}\n"
        );
        // A zone zone.tab names carries its country, after its offset.
        let with_country = Reply::Catalog {
            kind: CatalogKind::Zones,
            items: vec![
                Item {
                    country: Some("FR".to_owned()),
                    ..zone("Europe/Paris", 3600)
                },
                Item {
                    country: Some("GB".to_owned()),
                    ..item("Europe/London", None)
                },
            ],
        };
        assert_eq!(
            with_country.to_line(),
            "{\"ok\":true,\"kind\":\"zones\",\"items\":[{\"id\":\"Europe/Paris\",\"utc_offset\":3600,\"country\":\"FR\"},{\"id\":\"Europe/London\",\"country\":\"GB\"}]}\n"
        );
        let languages = Reply::Catalog {
            kind: CatalogKind::Languages,
            items: vec![item("fr_FR.UTF-8", None)],
        };
        assert_eq!(
            languages.to_line(),
            "{\"ok\":true,\"kind\":\"languages\",\"items\":[{\"id\":\"fr_FR.UTF-8\"}]}\n"
        );
        let layouts = Reply::Catalog {
            kind: CatalogKind::Layouts,
            items: vec![item("fr", Some("French"))],
        };
        assert_eq!(
            layouts.to_line(),
            "{\"ok\":true,\"kind\":\"layouts\",\"items\":[{\"id\":\"fr\",\"name\":\"French\"}]}\n"
        );
    }

    #[test]
    fn a_variants_reply_repeats_the_layout_after_the_kind() {
        let variants = Reply::Catalog {
            kind: CatalogKind::Variants {
                layout: LayoutName::parse("fr").unwrap(),
            },
            items: vec![item("oss", Some("French (alt.)"))],
        };
        assert_eq!(
            variants.to_line(),
            "{\"ok\":true,\"kind\":\"variants\",\"layout\":\"fr\",\"items\":[{\"id\":\"oss\",\"name\":\"French (alt.)\"}]}\n"
        );
    }

    #[test]
    fn an_empty_catalog_is_an_empty_list() {
        let empty = Reply::Catalog {
            kind: CatalogKind::Zones,
            items: vec![],
        };
        assert_eq!(
            empty.to_line(),
            "{\"ok\":true,\"kind\":\"zones\",\"items\":[]}\n"
        );
    }

    #[test]
    fn an_item_name_cannot_break_the_framing_of_the_line() {
        let reply = Reply::Catalog {
            kind: CatalogKind::Layouts,
            items: vec![item("fr", Some("one\ntwo \"three\" \\ \u{1}\r"))],
        };
        let value = as_json(&reply);
        assert_eq!(
            value["items"][0]["name"],
            serde_json::json!("one\ntwo \"three\" \\ \u{1}\r")
        );
    }

    /// A catalog of one item whose name has `name_bytes` bytes.
    fn catalog_with_a_name_of(name_bytes: usize) -> Reply {
        Reply::Catalog {
            kind: CatalogKind::Layouts,
            items: vec![item("fr", Some(&"x".repeat(name_bytes)))],
        }
    }

    #[test]
    fn a_reply_of_exactly_the_limit_is_sent_and_one_byte_more_is_not() {
        let base = catalog_with_a_name_of(0).to_line().len() - 1;
        let at_the_limit = catalog_with_a_name_of(MAX_REPLY_BYTES - base).to_line();
        assert_eq!(at_the_limit.len(), MAX_REPLY_BYTES + 1);
        assert!(at_the_limit.starts_with("{\"ok\":true,\"kind\":\"layouts\""));
        assert!(at_the_limit.ends_with("}\n"));
        assert_eq!(
            catalog_with_a_name_of(MAX_REPLY_BYTES - base + 1).to_line(),
            INTERNAL_ERROR_LINE
        );
    }

    #[test]
    fn a_catalog_of_two_thousand_long_items_is_the_internal_error() {
        let long_name = "n".repeat(128);
        let items = (0..2048)
            .map(|index| item(&format!("layout_{index:04}"), Some(&long_name)))
            .collect();
        let reply = Reply::Catalog {
            kind: CatalogKind::Layouts,
            items,
        };
        assert_eq!(reply.to_line(), INTERNAL_ERROR_LINE);
    }

    #[test]
    fn a_catalog_of_two_thousand_short_items_fits() {
        let items = (0..2048)
            .map(|index| item(&format!("Zone/{index:04}"), None))
            .collect();
        let reply = Reply::Catalog {
            kind: CatalogKind::Zones,
            items,
        };
        let line = reply.to_line();
        assert!(line.len() <= MAX_REPLY_BYTES, "{}", line.len());
        assert_eq!(as_json(&reply)["items"].as_array().unwrap().len(), 2048);
    }

    #[test]
    fn a_catalog_of_two_thousand_zones_of_the_longest_name_with_offsets_fits() {
        let items = (0..2048)
            .map(|index| zone(&format!("{index:04}/{}", "z".repeat(59)), -89_999))
            .collect();
        let reply = Reply::Catalog {
            kind: CatalogKind::Zones,
            items,
        };
        let line = reply.to_line();
        assert!(line.len() <= MAX_REPLY_BYTES, "{}", line.len());
        assert_eq!(as_json(&reply)["items"][2047]["utc_offset"], -89_999);
    }

    #[test]
    fn every_wire_error_but_a_bad_value_is_an_invalid_request() {
        for error in WireError::ALL {
            let expected = if error == WireError::BadValue {
                ErrorCode::InvalidValue
            } else {
                ErrorCode::InvalidRequest
            };
            assert_eq!(ErrorCode::from(&error), expected, "{error:?}");
        }
    }
}

//! What the install left for the wizard: the record the installer writes, read
//! as a provenance note that fills answers in and never opens the gate.
//!
//! Reading never fails. A record that is absent is a normal machine and says
//! nothing. A record that cannot be trusted or understood gives an empty
//! [`Prefill`] and one note for the journal that names the reason. A part of
//! the record that breaks the rule of its field is dropped alone and the rest
//! is kept. A note names a reason or a key, never a value and never a path.

use serde_json::{Map, Value};

use crate::collect::Env;
use crate::error::FileError;
use crate::rootfs;
use crate::state::Step;
use crate::validate::{FullName, Hostname, LayoutName, LocaleName, UserName, ValueError, ZoneName};

/// The most bytes read from the record.
const RECORD_MAX_BYTES: u64 = 16 * 1024;
/// The only version of the record this engine reads.
const RECORD_VERSION: u64 = 1;
/// The key of the version, at the top of the record.
const KEY_VERSION: &str = "version";
/// The key of the object that holds the answers, at the top of the record.
const KEY_ANSWERS: &str = "answers";
/// The key of the list of questions to confirm, at the top of the record.
const KEY_CONFIRM: &str = "confirm";
/// The key of the object that describes the account, at the top of the record.
const KEY_ACCOUNT: &str = "account";
/// The key of the login name, in the account.
const KEY_USERNAME: &str = "username";
/// The key of the full name, in the account.
const KEY_FULL_NAME: &str = "fullName";

/// A question of the wizard the install record can answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Question {
    /// The language of the system.
    Language,
    /// The keyboard layout.
    Keyboard,
    /// The time zone.
    Timezone,
    /// The computer name.
    Hostname,
}

impl Question {
    /// Every question, in the order the wizard asks them.
    pub const ALL: [Question; 4] = [
        Question::Language,
        Question::Keyboard,
        Question::Timezone,
        Question::Hostname,
    ];

    /// The step of the wizard that settles this question.
    pub const fn step(self) -> Step {
        match self {
            Question::Language => Step::Language,
            Question::Keyboard => Step::Keyboard,
            Question::Timezone => Step::Timezone,
            Question::Hostname => Step::Hostname,
        }
    }

    /// The name used in the record, in the status reply and in the requests:
    /// the name of its step.
    pub const fn name(self) -> &'static str {
        self.step().name()
    }

    /// The question called `name`, if there is one.
    pub fn from_name(name: &str) -> Option<Question> {
        Question::ALL
            .into_iter()
            .find(|question| question.name() == name)
    }
}

/// What the install left for the wizard to fill in.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Prefill {
    /// The language the install chose.
    pub language: Option<LocaleName>,
    /// The keyboard layout the install chose.
    pub keyboard: Option<LayoutName>,
    /// The time zone the install chose.
    pub timezone: Option<ZoneName>,
    /// The computer name the install chose.
    pub hostname: Option<Hostname>,
    /// The login name the account screen starts with.
    pub name: Option<UserName>,
    /// The full name the account screen starts with. It is never empty.
    pub full_name: Option<FullName>,
    /// The questions the user must confirm, in [`Question::ALL`] order, each at
    /// most once and each one answered above.
    pub confirm: Vec<Question>,
}

impl Prefill {
    /// Whether the record answered `question`.
    pub fn answered(&self, question: Question) -> bool {
        match question {
            Question::Language => self.language.is_some(),
            Question::Keyboard => self.keyboard.is_some(),
            Question::Timezone => self.timezone.is_some(),
            Question::Hostname => self.hostname.is_some(),
        }
    }
}

/// A [`Prefill`] and the notes its reading left.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Loaded {
    /// What the record gave.
    pub prefill: Prefill,
    /// One line each, for the journal. A note names a reason or a key of the
    /// record and never a value.
    pub notes: Vec<String>,
}

/// Reads the install record, which must be a regular file owned by `owner`,
/// not writable by the group or by others, reached without a symbolic link and
/// at most 16 KiB. A record that is absent gives an empty result and no note;
/// one that is refused gives an empty result and a note. Anything the record
/// lacks or gets wrong is left out of the result.
pub fn load_prefill(env: &Env<'_>, owner: u32) -> Loaded {
    match rootfs::read_root_text(&env.paths.record, owner, RECORD_MAX_BYTES) {
        Ok(Some(text)) => interpret(text.as_bytes()),
        Ok(None) => Loaded::default(),
        Err(error) => set_aside(Reason::of(&error)),
    }
}

/// Why a whole record is not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reason {
    /// The file is not one the engine may trust.
    UnsafeFile,
    /// The file is longer than [`RECORD_MAX_BYTES`].
    TooLarge,
    /// The file could not be read.
    Unreadable,
    /// The content is not JSON.
    NotJson,
    /// The content is JSON but not an object.
    NotAnObject,
    /// The object has no version, or one this engine does not read.
    UnknownVersion,
}

impl Reason {
    /// Every reason.
    #[cfg(test)]
    const ALL: [Reason; 6] = [
        Reason::UnsafeFile,
        Reason::TooLarge,
        Reason::Unreadable,
        Reason::NotJson,
        Reason::NotAnObject,
        Reason::UnknownVersion,
    ];

    /// The words the journal uses for this reason.
    const fn name(self) -> &'static str {
        match self {
            Reason::UnsafeFile => "unsafe file",
            Reason::TooLarge => "too large",
            Reason::Unreadable => "unreadable",
            Reason::NotJson => "not valid JSON",
            Reason::NotAnObject => "not a JSON object",
            Reason::UnknownVersion => "unknown version",
        }
    }

    /// The reason that stands for a refused or failed read. Text that is not
    /// UTF-8 is not JSON.
    fn of(error: &FileError) -> Reason {
        match error {
            FileError::Unsafe { .. } => Reason::UnsafeFile,
            FileError::TooLarge { .. } => Reason::TooLarge,
            FileError::Io { .. } => Reason::Unreadable,
            FileError::NotUtf8 { .. } => Reason::NotJson,
        }
    }
}

/// A part of the record that a note speaks of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// The object of answers.
    Answers,
    /// One answer.
    Answer(Question),
    /// The list of questions to confirm.
    Confirm,
    /// An entry of that list.
    ConfirmEntry,
    /// The object that describes the account.
    Account,
    /// The login name of the account.
    Username,
    /// The full name of the account.
    FullName,
}

impl Part {
    /// Where the part is in the record, as a path of keys.
    fn path(self) -> String {
        match self {
            Part::Answers => KEY_ANSWERS.to_owned(),
            Part::Answer(question) => format!("{KEY_ANSWERS}.{}", question.name()),
            Part::Confirm => KEY_CONFIRM.to_owned(),
            Part::ConfirmEntry => format!("{KEY_CONFIRM}[]"),
            Part::Account => KEY_ACCOUNT.to_owned(),
            Part::Username => format!("{KEY_ACCOUNT}.{KEY_USERNAME}"),
            Part::FullName => format!("{KEY_ACCOUNT}.{KEY_FULL_NAME}"),
        }
    }
}

/// What the journal is told about a record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Note {
    /// The whole record is not used.
    Ignored(Reason),
    /// One part of the record is not used.
    Dropped(Part),
}

impl Note {
    /// The line for the journal.
    fn text(self) -> String {
        match self {
            Note::Ignored(reason) => format!("install record ignored: {}", reason.name()),
            Note::Dropped(part) => format!("install record: {} dropped", part.path()),
        }
    }
}

/// The result for a record that is not used at all.
fn set_aside(reason: Reason) -> Loaded {
    Loaded {
        prefill: Prefill::default(),
        notes: vec![Note::Ignored(reason).text()],
    }
}

/// What the bytes of a record give. Pure: nothing here touches the system.
fn interpret(bytes: &[u8]) -> Loaded {
    // The parser's own error names a position in the record, which the journal
    // has no use for: the class of the failure is all that is kept.
    let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
        return set_aside(Reason::NotJson);
    };
    let Value::Object(record) = value else {
        return set_aside(Reason::NotAnObject);
    };
    if record.get(KEY_VERSION).and_then(Value::as_u64) != Some(RECORD_VERSION) {
        return set_aside(Reason::UnknownVersion);
    }

    let mut notes = Vec::new();
    let mut prefill = Prefill::default();
    let answers = object_under(&record, KEY_ANSWERS, Part::Answers, &mut notes);
    prefill.language = answer(answers, Question::Language, LocaleName::parse, &mut notes);
    prefill.keyboard = answer(answers, Question::Keyboard, LayoutName::parse, &mut notes);
    prefill.timezone = answer(answers, Question::Timezone, ZoneName::parse, &mut notes);
    prefill.hostname = answer(answers, Question::Hostname, Hostname::parse, &mut notes);
    prefill.confirm = confirmed(&record, &prefill, &mut notes);

    let account = object_under(&record, KEY_ACCOUNT, Part::Account, &mut notes);
    prefill.name = field(
        account,
        KEY_USERNAME,
        Part::Username,
        UserName::parse,
        &mut notes,
    );
    let full_name = field(
        account,
        KEY_FULL_NAME,
        Part::FullName,
        FullName::parse,
        &mut notes,
    );
    // An empty full name carries nothing to fill in: it counts as absent.
    prefill.full_name = full_name.filter(|name| !name.as_str().is_empty());

    Loaded {
        prefill,
        notes: notes.into_iter().map(Note::text).collect(),
    }
}

/// The object under `key` of `record`. A key that is absent gives nothing and
/// no note; a value that is not an object gives nothing and a note for `part`.
fn object_under<'a>(
    record: &'a Map<String, Value>,
    key: &str,
    part: Part,
    notes: &mut Vec<Note>,
) -> Option<&'a Map<String, Value>> {
    match record.get(key)? {
        Value::Object(object) => Some(object),
        _ => {
            notes.push(Note::Dropped(part));
            None
        }
    }
}

/// The answer to `question` in `answers`, when it passes `parse`.
fn answer<T>(
    answers: Option<&Map<String, Value>>,
    question: Question,
    parse: impl Fn(&str) -> Result<T, ValueError>,
    notes: &mut Vec<Note>,
) -> Option<T> {
    field(
        answers,
        question.name(),
        Part::Answer(question),
        parse,
        notes,
    )
}

/// The value under `key` of `object` when it is a string that `parse`
/// accepts. A key that is absent gives nothing and no note; a value of another
/// type, or one that breaks its rule, gives nothing and a note for `part`.
fn field<T>(
    object: Option<&Map<String, Value>>,
    key: &str,
    part: Part,
    parse: impl Fn(&str) -> Result<T, ValueError>,
    notes: &mut Vec<Note>,
) -> Option<T> {
    let value = object?.get(key)?;
    match value.as_str().map(parse) {
        Some(Ok(parsed)) => Some(parsed),
        Some(Err(_)) | None => {
            notes.push(Note::Dropped(part));
            None
        }
    }
}

/// The questions the record asks the user to confirm, in [`Question::ALL`]
/// order and each once. An entry is kept only when it names a known question
/// whose answer survived in `prefill`; entries that are not are dropped, with
/// one note for all of them. A `confirm` that is not a list is dropped whole.
fn confirmed(
    record: &Map<String, Value>,
    prefill: &Prefill,
    notes: &mut Vec<Note>,
) -> Vec<Question> {
    let entries = match record.get(KEY_CONFIRM) {
        None => return Vec::new(),
        Some(Value::Array(entries)) => entries,
        Some(_) => {
            notes.push(Note::Dropped(Part::Confirm));
            return Vec::new();
        }
    };
    let mut requested = Vec::new();
    let mut dropped = false;
    for entry in entries {
        match entry.as_str().and_then(Question::from_name) {
            Some(question) if prefill.answered(question) => requested.push(question),
            _ => dropped = true,
        }
    }
    if dropped {
        notes.push(Note::Dropped(Part::ConfirmEntry));
    }
    Question::ALL
        .into_iter()
        .filter(|question| requested.contains(question))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    use super::*;
    use crate::collect::fixtures::{euid, set_mode, Tree};
    use crate::error::UnsafeReason;
    use crate::process::fake::FakeRunner;

    /// The record of an install that answered everything.
    const FULL_RECORD: &str = r#"{"version":1,"answers":{"language":"fr_FR.UTF-8","keyboard":"fr","timezone":"Europe/Paris","hostname":"ws001"},"confirm":["timezone"],"account":{"username":"ada","fullName":"Ada Admin"}}"#;
    /// The journal's lines for the reasons that set a whole record aside.
    const UNSAFE: &str = "install record ignored: unsafe file";
    const TOO_LARGE: &str = "install record ignored: too large";
    const UNREADABLE: &str = "install record ignored: unreadable";
    const NOT_JSON: &str = "install record ignored: not valid JSON";
    const NOT_AN_OBJECT: &str = "install record ignored: not a JSON object";
    const UNKNOWN_VERSION: &str = "install record ignored: unknown version";

    fn locale(text: &str) -> LocaleName {
        LocaleName::parse(text).unwrap()
    }

    fn layout(text: &str) -> LayoutName {
        LayoutName::parse(text).unwrap()
    }

    fn zone(text: &str) -> ZoneName {
        ZoneName::parse(text).unwrap()
    }

    fn host(text: &str) -> Hostname {
        Hostname::parse(text).unwrap()
    }

    fn user(text: &str) -> UserName {
        UserName::parse(text).unwrap()
    }

    fn full(text: &str) -> FullName {
        FullName::parse(text).unwrap()
    }

    /// What `FULL_RECORD` says.
    fn full_prefill() -> Prefill {
        Prefill {
            language: Some(locale("fr_FR.UTF-8")),
            keyboard: Some(layout("fr")),
            timezone: Some(zone("Europe/Paris")),
            hostname: Some(host("ws001")),
            name: Some(user("ada")),
            full_name: Some(full("Ada Admin")),
            confirm: vec![Question::Timezone],
        }
    }

    fn read(json: &str) -> Loaded {
        interpret(json.as_bytes())
    }

    /// The result for a record that is set aside, with the line it leaves.
    fn set_aside_with(note: &str) -> Loaded {
        Loaded {
            prefill: Prefill::default(),
            notes: vec![note.to_owned()],
        }
    }

    // ---- the questions

    #[test]
    fn the_questions_are_in_the_order_the_wizard_asks_them() {
        let names: Vec<&str> = Question::ALL
            .iter()
            .map(|question| question.name())
            .collect();
        assert_eq!(names, ["language", "keyboard", "timezone", "hostname"]);
    }

    #[test]
    fn the_questions_are_the_first_steps_in_the_same_order() {
        let steps: Vec<Step> = Question::ALL
            .iter()
            .map(|question| question.step())
            .collect();
        assert_eq!(steps.as_slice(), &Step::ALL[..Question::ALL.len()]);
    }

    #[test]
    fn a_question_is_found_again_by_its_name() {
        for question in Question::ALL {
            assert_eq!(Question::from_name(question.name()), Some(question));
        }
    }

    #[test]
    fn a_name_that_is_not_a_question_is_not_found() {
        for name in ["", "Language", "passphrase", "username", "language ", "fr"] {
            assert_eq!(Question::from_name(name), None, "{name:?}");
        }
    }

    #[test]
    fn a_prefill_says_which_questions_it_answers() {
        let none = Prefill::default();
        let all = full_prefill();
        for question in Question::ALL {
            assert!(!none.answered(question));
            assert!(all.answered(question));
        }
        let only_keyboard = Prefill {
            keyboard: Some(layout("fr")),
            ..Prefill::default()
        };
        assert!(only_keyboard.answered(Question::Keyboard));
        assert!(!only_keyboard.answered(Question::Language));
        assert!(!only_keyboard.answered(Question::Timezone));
        assert!(!only_keyboard.answered(Question::Hostname));
    }

    // ---- the content of a record

    #[test]
    fn the_full_record_fills_every_field_and_confirms_what_it_names() {
        let loaded = read(FULL_RECORD);
        assert_eq!(loaded.prefill, full_prefill());
        assert!(loaded.notes.is_empty(), "{:?}", loaded.notes);
    }

    #[test]
    fn a_record_with_a_final_newline_is_read_like_one_without() {
        let text = format!("{FULL_RECORD}\n");
        assert_eq!(read(&text).prefill, full_prefill());
    }

    #[test]
    fn a_record_with_only_a_version_gives_an_empty_prefill_and_no_note() {
        let loaded = read(r#"{"version":1}"#);
        assert_eq!(loaded, Loaded::default());
    }

    #[test]
    fn each_key_of_the_record_fills_its_own_field_and_no_other() {
        let cases = [
            (
                r#"{"version":1,"answers":{"language":"fr_FR.UTF-8"}}"#,
                Prefill {
                    language: Some(locale("fr_FR.UTF-8")),
                    ..Prefill::default()
                },
            ),
            (
                r#"{"version":1,"answers":{"keyboard":"fr"}}"#,
                Prefill {
                    keyboard: Some(layout("fr")),
                    ..Prefill::default()
                },
            ),
            (
                r#"{"version":1,"answers":{"timezone":"Europe/Paris"}}"#,
                Prefill {
                    timezone: Some(zone("Europe/Paris")),
                    ..Prefill::default()
                },
            ),
            (
                r#"{"version":1,"answers":{"hostname":"ws001"}}"#,
                Prefill {
                    hostname: Some(host("ws001")),
                    ..Prefill::default()
                },
            ),
            (
                r#"{"version":1,"account":{"username":"ada"}}"#,
                Prefill {
                    name: Some(user("ada")),
                    ..Prefill::default()
                },
            ),
            (
                r#"{"version":1,"account":{"fullName":"Ada Admin"}}"#,
                Prefill {
                    full_name: Some(full("Ada Admin")),
                    ..Prefill::default()
                },
            ),
        ];
        for (json, expected) in cases {
            let loaded = read(json);
            assert_eq!(loaded.prefill, expected, "{json}");
            assert!(loaded.notes.is_empty(), "{json}: {:?}", loaded.notes);
        }
    }

    #[test]
    fn a_value_that_breaks_its_rule_is_dropped_with_a_note_and_the_others_survive() {
        let loaded = read(
            r#"{"version":1,"answers":{"language":"French","keyboard":"fr","timezone":"../etc","hostname":"ws001"},"account":{"username":"root","fullName":"Ada Admin"}}"#,
        );
        assert_eq!(
            loaded.prefill,
            Prefill {
                keyboard: Some(layout("fr")),
                hostname: Some(host("ws001")),
                full_name: Some(full("Ada Admin")),
                ..Prefill::default()
            }
        );
        assert_eq!(
            loaded.notes,
            [
                "install record: answers.language dropped",
                "install record: answers.timezone dropped",
                "install record: account.username dropped",
            ]
        );
    }

    #[test]
    fn an_answer_that_is_not_a_string_is_dropped_with_a_note() {
        for value in ["5", "null", "true", r#"["fr"]"#, "{}", "1.5"] {
            let loaded = read(&format!(
                r#"{{"version":1,"answers":{{"keyboard":{value}}}}}"#
            ));
            assert_eq!(loaded.prefill, Prefill::default(), "{value}");
            assert_eq!(
                loaded.notes,
                ["install record: answers.keyboard dropped"],
                "{value}"
            );
        }
    }

    #[test]
    fn an_account_value_that_is_not_a_string_is_dropped_with_a_note() {
        let loaded = read(r#"{"version":1,"account":{"username":7,"fullName":["Ada Admin"]}}"#);
        assert_eq!(loaded.prefill, Prefill::default());
        assert_eq!(
            loaded.notes,
            [
                "install record: account.username dropped",
                "install record: account.fullName dropped",
            ]
        );
    }

    #[test]
    fn an_answers_or_account_that_is_not_an_object_is_dropped_with_a_note() {
        for value in ["[]", "\"fr\"", "5", "null", "true"] {
            let loaded = read(&format!(
                r#"{{"version":1,"answers":{value},"account":{value}}}"#
            ));
            assert_eq!(loaded.prefill, Prefill::default(), "{value}");
            assert_eq!(
                loaded.notes,
                [
                    "install record: answers dropped",
                    "install record: account dropped"
                ],
                "{value}"
            );
        }
    }

    #[test]
    fn a_full_name_that_is_empty_is_absent_and_says_nothing() {
        let loaded = read(r#"{"version":1,"account":{"username":"ada","fullName":""}}"#);
        assert_eq!(
            loaded.prefill,
            Prefill {
                name: Some(user("ada")),
                ..Prefill::default()
            }
        );
        assert!(loaded.notes.is_empty(), "{:?}", loaded.notes);
    }

    #[test]
    fn a_full_name_with_an_accent_is_kept_and_one_that_breaks_the_rule_is_dropped() {
        let kept = read(r#"{"version":1,"account":{"fullName":"Adèle"}}"#);
        assert_eq!(kept.prefill.full_name, Some(full("Adèle")));
        assert!(kept.notes.is_empty());

        let dropped = read(r#"{"version":1,"account":{"fullName":"Ada: Admin"}}"#);
        assert_eq!(dropped.prefill.full_name, None);
        assert_eq!(dropped.notes, ["install record: account.fullName dropped"]);
    }

    #[test]
    fn a_name_the_engine_reserves_is_dropped() {
        for name in ["root", "systemd-resolve", "hyprnux", "Ada", "ada admin", ""] {
            let loaded = read(&format!(
                r#"{{"version":1,"account":{{"username":"{name}"}}}}"#
            ));
            assert_eq!(loaded.prefill.name, None, "{name:?}");
            assert_eq!(
                loaded.notes,
                ["install record: account.username dropped"],
                "{name:?}"
            );
        }
    }

    #[test]
    fn unknown_keys_anywhere_are_ignored_without_a_note() {
        let loaded = read(
            r#"{"version":1,"extra":{"deep":[1,2,3]},"answers":{"keyboard":"fr","locale":"x","future":null},"confirm":[],"account":{"username":"ada","uid":1000},"also":"ignored"}"#,
        );
        assert_eq!(
            loaded.prefill,
            Prefill {
                keyboard: Some(layout("fr")),
                name: Some(user("ada")),
                ..Prefill::default()
            }
        );
        assert!(loaded.notes.is_empty(), "{:?}", loaded.notes);
    }

    // ---- confirm

    #[test]
    fn a_confirm_that_names_an_answer_that_was_dropped_does_not_keep_it() {
        let loaded = read(
            r#"{"version":1,"answers":{"language":"French","keyboard":"fr"},"confirm":["language","keyboard"]}"#,
        );
        assert_eq!(loaded.prefill.language, None);
        assert_eq!(loaded.prefill.confirm, [Question::Keyboard]);
        assert_eq!(
            loaded.notes,
            [
                "install record: answers.language dropped",
                "install record: confirm[] dropped",
            ]
        );
    }

    #[test]
    fn a_confirm_that_names_a_question_the_record_did_not_answer_does_not_keep_it() {
        let loaded = read(r#"{"version":1,"answers":{"keyboard":"fr"},"confirm":["hostname"]}"#);
        assert!(loaded.prefill.confirm.is_empty());
        assert_eq!(loaded.notes, ["install record: confirm[] dropped"]);
    }

    #[test]
    fn a_confirm_names_each_question_once_in_the_order_of_the_wizard() {
        let loaded = read(
            r#"{"version":1,"answers":{"language":"fr_FR.UTF-8","keyboard":"fr","timezone":"Europe/Paris","hostname":"ws001"},"confirm":["hostname","timezone","hostname","language","timezone","hostname"]}"#,
        );
        assert_eq!(
            loaded.prefill.confirm,
            [Question::Language, Question::Timezone, Question::Hostname]
        );
        assert!(loaded.notes.is_empty(), "{:?}", loaded.notes);
    }

    #[test]
    fn confirm_entries_that_are_not_known_questions_are_dropped_with_one_note() {
        let loaded = read(
            r#"{"version":1,"answers":{"keyboard":"fr"},"confirm":["keyboard",5,null,"passphrase","Keyboard",["keyboard"],"name"]}"#,
        );
        assert_eq!(loaded.prefill.confirm, [Question::Keyboard]);
        assert_eq!(loaded.notes, ["install record: confirm[] dropped"]);
    }

    #[test]
    fn a_confirm_that_is_not_a_list_is_dropped_with_a_note() {
        for value in ["\"timezone\"", "5", "null", "{}", "true"] {
            let loaded = read(&format!(
                r#"{{"version":1,"answers":{{"timezone":"Europe/Paris"}},"confirm":{value}}}"#
            ));
            assert!(loaded.prefill.confirm.is_empty(), "{value}");
            assert_eq!(
                loaded.prefill.timezone,
                Some(zone("Europe/Paris")),
                "{value}"
            );
            assert_eq!(loaded.notes, ["install record: confirm dropped"], "{value}");
        }
    }

    #[test]
    fn a_confirm_without_answers_gives_no_confirm() {
        let loaded = read(r#"{"version":1,"confirm":["language"]}"#);
        assert_eq!(loaded.prefill, Prefill::default());
        assert_eq!(loaded.notes, ["install record: confirm[] dropped"]);
    }

    // ---- a record that is not used

    #[test]
    fn a_version_other_than_one_sets_the_record_aside() {
        let records = [
            r#"{"version":2,"answers":{"keyboard":"fr"}}"#,
            r#"{"version":0}"#,
            r#"{"answers":{"keyboard":"fr"}}"#,
            "{}",
            r#"{"version":"1"}"#,
            r#"{"version":1.0}"#,
            r#"{"version":1.5}"#,
            r#"{"version":1e0}"#,
            r#"{"version":-1}"#,
            r#"{"version":null}"#,
            r#"{"version":true}"#,
            r#"{"version":[1]}"#,
            r#"{"version":{"major":1}}"#,
            r#"{"version":18446744073709551617}"#,
        ];
        for json in records {
            assert_eq!(read(json), set_aside_with(UNKNOWN_VERSION), "{json}");
        }
    }

    #[test]
    fn a_record_that_is_not_an_object_is_set_aside() {
        for json in [
            "[]",
            "[1]",
            "\"version\"",
            "1",
            "null",
            "true",
            r#"[{"version":1}]"#,
        ] {
            assert_eq!(read(json), set_aside_with(NOT_AN_OBJECT), "{json}");
        }
    }

    #[test]
    fn a_record_that_is_not_json_is_set_aside() {
        let records = [
            "",
            "   \n",
            "{",
            r#"{"version":1"#,
            r#"{"version":1,}"#,
            r#"{"version":1}x"#,
            r#"{"version":1}{"version":1}"#,
            "{'version':1}",
            "version: 1",
            "\u{0}",
            "\u{feff}{\"version\":1}",
        ];
        for json in records {
            assert_eq!(read(json), set_aside_with(NOT_JSON), "{json:?}");
        }
    }

    #[test]
    fn a_record_with_bytes_that_are_not_utf8_is_set_aside() {
        let bytes = b"{\"version\":1,\"answers\":{\"keyboard\":\"f\xffr\"}}";
        assert_eq!(interpret(bytes), set_aside_with(NOT_JSON));
    }

    #[test]
    fn a_record_nested_deeper_than_the_parser_allows_is_set_aside_without_a_crash() {
        let depth = usize::try_from(RECORD_MAX_BYTES).unwrap() / 2;
        let text = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
        assert_eq!(read(&text), set_aside_with(NOT_JSON));
        let object = format!(
            r#"{{"version":1,"extra":{}{}}}"#,
            "[".repeat(depth),
            "]".repeat(depth)
        );
        assert_eq!(read(&object), set_aside_with(NOT_JSON));
    }

    #[test]
    fn a_note_never_holds_a_value_of_the_record() {
        let loaded = read(
            r#"{"version":1,"answers":{"language":"Adèle","keyboard":"Adèle","timezone":"Adèle/Adèle","hostname":"Adèle"},"confirm":["Adèle",7],"account":{"username":"Adèle","fullName":"Ada: Admin"}}"#,
        );
        assert!(loaded.notes.len() >= 6, "{:?}", loaded.notes);
        for note in &loaded.notes {
            assert!(!note.contains("Adèle"), "{note}");
            assert!(!note.contains("Admin"), "{note}");
        }
    }

    #[test]
    fn every_note_is_one_line_that_starts_with_the_record() {
        let mut notes: Vec<Note> = Reason::ALL.into_iter().map(Note::Ignored).collect();
        notes.extend(
            [
                Part::Answers,
                Part::Confirm,
                Part::ConfirmEntry,
                Part::Account,
                Part::Username,
                Part::FullName,
            ]
            .into_iter()
            .map(Note::Dropped),
        );
        notes.extend(
            Question::ALL
                .into_iter()
                .map(|question| Note::Dropped(Part::Answer(question))),
        );
        for note in notes {
            let text = note.text();
            assert!(text.starts_with("install record"), "{text}");
            assert!(!text.contains(['\n', '\r']), "{text}");
            assert!(text.is_ascii(), "{text}");
        }
    }

    #[test]
    fn the_words_of_two_reasons_are_never_the_same() {
        for (index, reason) in Reason::ALL.into_iter().enumerate() {
            assert!(!reason.name().is_empty());
            for other in Reason::ALL.into_iter().skip(index + 1) {
                assert_ne!(reason.name(), other.name());
            }
        }
    }

    #[test]
    fn every_way_the_file_can_fail_maps_to_one_reason() {
        let path = PathBuf::from("first-boot.json");
        let cases = [
            (
                FileError::Unsafe {
                    path: path.clone(),
                    reason: UnsafeReason::Symlink,
                },
                Reason::UnsafeFile,
            ),
            (
                FileError::Unsafe {
                    path: path.clone(),
                    reason: UnsafeReason::Permissions { mode: 0o666 },
                },
                Reason::UnsafeFile,
            ),
            (
                FileError::TooLarge {
                    path: path.clone(),
                    limit: 1,
                },
                Reason::TooLarge,
            ),
            (
                FileError::Io {
                    path: path.clone(),
                    source: io::Error::from(io::ErrorKind::PermissionDenied),
                },
                Reason::Unreadable,
            ),
            (FileError::NotUtf8 { path }, Reason::NotJson),
        ];
        for (error, reason) in cases {
            assert_eq!(Reason::of(&error), reason, "{error:?}");
        }
    }

    // ---- damaged records

    /// Checks what `confirm` promises: answered questions only, in the
    /// wizard's order, each once.
    fn assert_coherent(prefill: &Prefill) {
        let order: Vec<usize> = prefill
            .confirm
            .iter()
            .map(|question| {
                Question::ALL
                    .iter()
                    .position(|known| known == question)
                    .unwrap()
            })
            .collect();
        assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{order:?}");
        assert!(prefill
            .confirm
            .iter()
            .all(|question| prefill.answered(*question)));
    }

    #[test]
    fn a_record_cut_short_anywhere_is_set_aside() {
        let record = FULL_RECORD.as_bytes();
        for end in 0..record.len() {
            assert_eq!(interpret(&record[..end]), set_aside_with(NOT_JSON), "{end}");
        }
    }

    #[test]
    fn whatever_byte_of_the_record_is_damaged_the_prefill_stays_coherent() {
        const DAMAGE: [u8; 8] = [b'"', b'\\', b'{', b'[', b',', b':', 0, 0xff];
        let record = FULL_RECORD.as_bytes();
        for at in 0..record.len() {
            for byte in DAMAGE {
                let mut bytes = record.to_vec();
                bytes[at] = byte;
                let loaded = interpret(&bytes);
                assert_coherent(&loaded.prefill);
                assert!(
                    loaded.notes.iter().all(|note| !note.contains('\n')),
                    "{at} {byte}"
                );
            }
        }
    }

    // ---- the file

    /// A tree whose record holds `text` with `mode`.
    fn tree_with_record(text: &str, mode: u32) -> Tree {
        let tree = Tree::new();
        fs::create_dir_all(tree.paths.record.parent().unwrap()).unwrap();
        tree.write_file(&tree.paths.record, text, mode);
        tree
    }

    /// Reads the record of `tree` as a file that belongs to `owner`.
    fn load_as(tree: &Tree, owner: u32) -> Loaded {
        let runner = FakeRunner::new(|call| panic!("reading the record runs no program: {call:?}"));
        let env = tree.env(&runner);
        load_prefill(&env, owner)
    }

    #[test]
    fn a_record_that_is_absent_gives_an_empty_prefill_and_no_note() {
        let tree = Tree::new();
        assert!(!tree.paths.record.exists());
        assert_eq!(load_as(&tree, euid()), Loaded::default());
    }

    #[test]
    fn a_record_whose_directory_is_absent_gives_an_empty_prefill_and_no_note() {
        let tree = Tree::new();
        assert!(!tree.paths.record.parent().unwrap().exists());
        let runner = FakeRunner::new(|call| panic!("reading the record runs no program: {call:?}"));
        let env = tree.env(&runner);
        assert_eq!(load_prefill(&env, euid()), Loaded::default());
    }

    #[test]
    fn a_record_the_installer_wrote_is_read() {
        let tree = tree_with_record(FULL_RECORD, 0o600);
        let loaded = load_as(&tree, euid());
        assert_eq!(loaded.prefill, full_prefill());
        assert!(loaded.notes.is_empty(), "{:?}", loaded.notes);
    }

    #[test]
    fn a_record_readable_by_everyone_is_read() {
        for mode in [0o644, 0o640, 0o444, 0o400] {
            let tree = tree_with_record(FULL_RECORD, mode);
            assert_eq!(load_as(&tree, euid()).prefill, full_prefill(), "{mode:o}");
        }
    }

    #[test]
    fn a_record_that_is_not_valid_json_is_set_aside_when_read_from_the_file() {
        let tree = tree_with_record("{ not json", 0o600);
        assert_eq!(load_as(&tree, euid()), set_aside_with(NOT_JSON));
    }

    #[test]
    fn a_record_that_is_not_utf8_is_set_aside_as_not_json() {
        let tree = Tree::new();
        fs::create_dir_all(tree.paths.record.parent().unwrap()).unwrap();
        fs::write(&tree.paths.record, b"{\"version\":1}\xff").unwrap();
        set_mode(&tree.paths.record, 0o600);
        assert_eq!(load_as(&tree, euid()), set_aside_with(NOT_JSON));
    }

    #[test]
    fn a_record_that_belongs_to_someone_else_is_refused() {
        let tree = tree_with_record(FULL_RECORD, 0o600);
        assert_eq!(load_as(&tree, euid() + 1), set_aside_with(UNSAFE));
    }

    #[test]
    fn a_record_the_group_or_others_can_write_is_refused() {
        for mode in [0o660, 0o620, 0o602, 0o666, 0o642] {
            let tree = tree_with_record(FULL_RECORD, mode);
            assert_eq!(load_as(&tree, euid()), set_aside_with(UNSAFE), "{mode:o}");
        }
    }

    #[test]
    fn a_record_that_is_a_symbolic_link_is_refused_and_its_target_is_not_read() {
        let tree = Tree::new();
        fs::create_dir_all(tree.paths.record.parent().unwrap()).unwrap();
        let target = tree.root().join("elsewhere.json");
        tree.write_file(&target, FULL_RECORD, 0o600);
        symlink(&target, &tree.paths.record).unwrap();
        let loaded = load_as(&tree, euid());
        assert_eq!(loaded, set_aside_with(UNSAFE));
        assert_eq!(loaded.prefill, Prefill::default());
    }

    #[test]
    fn a_record_that_is_a_directory_is_refused() {
        let tree = Tree::new();
        fs::create_dir_all(&tree.paths.record).unwrap();
        assert_eq!(load_as(&tree, euid()), set_aside_with(UNSAFE));
    }

    #[test]
    fn a_record_of_the_largest_accepted_size_is_read_and_one_byte_more_is_refused() {
        let limit = usize::try_from(RECORD_MAX_BYTES).unwrap();
        let padding = limit - FULL_RECORD.len();
        let at_limit = format!("{FULL_RECORD}{}", " ".repeat(padding));
        assert_eq!(at_limit.len(), limit);
        let tree = tree_with_record(&at_limit, 0o600);
        assert_eq!(load_as(&tree, euid()).prefill, full_prefill());

        let over = format!("{at_limit} ");
        let tree = tree_with_record(&over, 0o600);
        assert_eq!(load_as(&tree, euid()), set_aside_with(TOO_LARGE));
    }

    #[test]
    fn a_record_of_seventeen_kibibytes_is_refused() {
        let padding = 17 * 1024 - FULL_RECORD.len();
        let text = format!("{FULL_RECORD}{}", " ".repeat(padding));
        let tree = tree_with_record(&text, 0o600);
        assert_eq!(load_as(&tree, euid()), set_aside_with(TOO_LARGE));
    }

    #[test]
    fn a_record_that_cannot_be_opened_is_unreadable() {
        let tree = Tree::new();
        let runner = FakeRunner::new(|call| panic!("reading the record runs no program: {call:?}"));
        let mut env = tree.env(&runner);
        // A name longer than any file system accepts fails the same way
        // whatever the user the test runs as.
        env.paths.record = tree.root().join("x".repeat(300));
        assert_eq!(load_prefill(&env, euid()), set_aside_with(UNREADABLE));
    }

    #[test]
    fn the_notes_of_a_refused_file_name_neither_the_path_nor_the_content() {
        let tree = tree_with_record(FULL_RECORD, 0o666);
        let loaded = load_as(&tree, euid());
        let root = tree.root().to_string_lossy().into_owned();
        for note in &loaded.notes {
            assert!(!note.contains(&root), "{note}");
            assert!(!note.contains("ada"), "{note}");
            assert!(!note.contains("fr_FR"), "{note}");
        }
    }
}

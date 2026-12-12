//! Checks `tests/vectors/values.json` against the engine's value rules. The
//! same file is read by the greeter's input tests, so a rule that drifts from
//! the engine fails here.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use hyprnux_firstboot::validate::{
    FullName, Hostname, LayoutName, LocaleName, Secret, UserName, ValueError, VariantName, ZoneName,
};
use serde_json::Value;
use zeroize::Zeroizing;

/// The vectors file, relative to the crate.
const VECTORS_PATH: &str = "tests/vectors/values.json";

/// The keys a row may have.
const ROW_KEYS: [&str; 6] = ["field", "value", "repeat", "ok", "error", "note"];

/// A field of the wire protocol that has a value rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Field {
    Username,
    FullName,
    Hostname,
    Language,
    Timezone,
    Layout,
    Variant,
    Password,
    Old,
}

impl Field {
    const ALL: [Field; 9] = [
        Field::Username,
        Field::FullName,
        Field::Hostname,
        Field::Language,
        Field::Timezone,
        Field::Layout,
        Field::Variant,
        Field::Password,
        Field::Old,
    ];

    /// The name the vectors file gives the field.
    const fn name(self) -> &'static str {
        match self {
            Field::Username => "username",
            Field::FullName => "full_name",
            Field::Hostname => "hostname",
            Field::Language => "language",
            Field::Timezone => "timezone",
            Field::Layout => "layout",
            Field::Variant => "variant",
            Field::Password => "password",
            Field::Old => "old",
        }
    }

    fn from_name(name: &str) -> Option<Field> {
        Field::ALL.into_iter().find(|field| field.name() == name)
    }

    /// What the engine says of `text` as a value of this field.
    fn check(self, text: &str) -> Result<(), ValueError> {
        let secret = || Zeroizing::new(text.as_bytes().to_vec());
        match self {
            Field::Username => UserName::parse(text).map(|_| ()),
            Field::FullName => FullName::parse(text).map(|_| ()),
            Field::Hostname => Hostname::parse(text).map(|_| ()),
            Field::Language => LocaleName::parse(text).map(|_| ()),
            Field::Timezone => ZoneName::parse(text).map(|_| ()),
            Field::Layout => LayoutName::parse(text).map(|_| ()),
            Field::Variant => VariantName::parse(text).map(|_| ()),
            Field::Password => Secret::new_password(secret()).map(|_| ()),
            Field::Old => Secret::new_old_key(secret()).map(|_| ()),
        }
    }
}

/// The file's text.
fn vectors_text() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(VECTORS_PATH);
    fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The rows of the file.
fn rows() -> Vec<Value> {
    let vectors: Value = serde_json::from_str(&vectors_text())
        .unwrap_or_else(|error| panic!("{VECTORS_PATH}: {error}"));
    vectors
        .get("values")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("{VECTORS_PATH} has no `values` array"))
        .clone()
}

/// The field a row is about.
fn field_of(row: &Value) -> Field {
    let name = row
        .get("field")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("a row has no `field`: {row}"));
    Field::from_name(name).unwrap_or_else(|| panic!("a row names an unknown field: {row}"))
}

/// The text a row stands for: its `value`, or its `repeat` written out.
fn text_of(row: &Value) -> String {
    if let Some(value) = row.get("value") {
        assert!(
            row.get("repeat").is_none(),
            "a row has both value and repeat: {row}"
        );
        return value
            .as_str()
            .unwrap_or_else(|| panic!("a `value` is not text: {row}"))
            .to_owned();
    }
    let repeat = row
        .get("repeat")
        .unwrap_or_else(|| panic!("a row has neither value nor repeat: {row}"));
    let text = repeat
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("a `repeat` has no text: {row}"));
    let times = repeat
        .get("times")
        .and_then(Value::as_u64)
        .and_then(|times| usize::try_from(times).ok())
        .unwrap_or_else(|| panic!("a `repeat` has no count: {row}"));
    text.repeat(times)
}

#[test]
fn the_file_is_plain_ascii_so_no_control_or_bidirectional_character_hides_in_it() {
    let text = vectors_text();
    assert!(text.is_ascii());
}

#[test]
fn every_row_has_only_the_keys_the_format_defines() {
    for row in rows() {
        let object = row
            .as_object()
            .unwrap_or_else(|| panic!("a row is not an object: {row}"));
        for key in object.keys() {
            assert!(
                ROW_KEYS.contains(&key.as_str()),
                "unknown key {key:?} in {row}"
            );
        }
        assert!(
            object.contains_key("ok") != object.contains_key("error"),
            "a row has exactly one of ok and error: {row}"
        );
        if let Some(ok) = object.get("ok") {
            assert_eq!(ok, &Value::Bool(true), "{row}");
        }
    }
}

#[test]
fn the_engine_decides_every_row_as_the_file_says() {
    for row in rows() {
        let field = field_of(&row);
        let text = text_of(&row);
        let verdict = field.check(&text);
        match row.get("error").and_then(Value::as_str) {
            None => assert_eq!(verdict, Ok(()), "{} should accept {row}", field.name()),
            Some(code) => {
                let error = verdict.expect_err(&format!("{} should refuse {row}", field.name()));
                assert_eq!(error.code(), code, "{} on {row}", field.name());
            }
        }
    }
}

#[test]
fn every_field_has_an_accepted_and_a_refused_row() {
    let rows = rows();
    for field in Field::ALL {
        let of_field = || rows.iter().filter(|row| field_of(row) == field);
        assert!(
            of_field().any(|row| row.get("ok").is_some()),
            "no accepted row for {}",
            field.name()
        );
        assert!(
            of_field().any(|row| row.get("error").is_some()),
            "no refused row for {}",
            field.name()
        );
    }
}

#[test]
fn no_value_is_listed_twice_for_a_field() {
    let mut seen = HashSet::new();
    for row in rows() {
        let key = (field_of(&row), text_of(&row));
        assert!(seen.insert(key), "listed twice: {row}");
    }
}

//! Checks `tests/vectors/wire.json` against the engine's request parser and
//! reply serializer. The same file is read by the greeter's client tests, so a
//! row that drifts from the engine fails here.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use hyprnux_firstboot::catalog::Item;
use hyprnux_firstboot::disk::DiskNeed;
use hyprnux_firstboot::prefill::{Prefill, Question};
use hyprnux_firstboot::state::{Op, Phase, Step};
use hyprnux_firstboot::validate::{
    FullName, Hostname, LayoutName, LocaleName, Secret, UserName, ZoneName,
};
use hyprnux_firstboot::wire::{
    parse_request, Apply, CatalogKind, ErrorCode, Reply, Request, MAX_REQUEST_BYTES,
};
use serde_json::{Map, Value};

/// The vectors file, relative to the crate.
const VECTORS_PATH: &str = "tests/vectors/wire.json";

/// The shortest valid request, which the length tests pad with spaces.
const STATUS_LINE: &str = "{\"op\":\"status\"}";

fn vectors() -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(VECTORS_PATH);
    let text =
        fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The text under `key`, if the object has one.
fn text<'a>(object: &'a Value, key: &str) -> Option<&'a str> {
    object.get(key).and_then(Value::as_str)
}

/// The text under `key`, which the vectors file must hold.
fn string<'a>(object: &'a Value, key: &str) -> &'a str {
    text(object, key).unwrap_or_else(|| panic!("the vector has no text under {key:?}: {object}"))
}

/// The array under `key`, which the vectors file must hold.
fn array<'a>(object: &'a Value, key: &str) -> &'a [Value] {
    object
        .get(key)
        .and_then(Value::as_array)
        .map(|items| items.as_slice())
        .unwrap_or_else(|| panic!("the vector has no array under {key:?}: {object}"))
}

/// The request rows that the engine accepts.
fn accepted_rows(vectors: &Value) -> Vec<&Value> {
    array(vectors, "requests")
        .iter()
        .filter(|row| row.get("fields").is_some())
        .collect()
}

/// The request rows that the engine refuses.
fn refused_rows(vectors: &Value) -> Vec<&Value> {
    array(vectors, "requests")
        .iter()
        .filter(|row| row.get("error").is_some())
        .collect()
}

/// The name a kind of catalog has on the wire.
fn catalog_name(kind: &CatalogKind) -> &'static str {
    match kind {
        CatalogKind::Languages => "languages",
        CatalogKind::Layouts => "layouts",
        CatalogKind::Variants { .. } => "variants",
        CatalogKind::Zones => "zones",
    }
}

/// The text of a secret. The vectors hold fake ones.
fn secret_text(secret: &Secret) -> &str {
    std::str::from_utf8(secret.expose()).expect("a secret in the vectors is valid UTF-8")
}

/// The flat key to string object a client sends for `request`.
fn fields_of(request: &Request) -> Value {
    let mut fields = Map::new();
    let mut put = |key: &str, value: &str| {
        fields.insert(key.to_owned(), Value::String(value.to_owned()));
    };
    put("op", request.op().name());
    match request {
        Request::Status | Request::Finish => {}
        Request::Catalog(kind) => {
            put("kind", catalog_name(kind));
            if let CatalogKind::Variants { layout } = kind {
                put("layout", layout.as_str());
            }
        }
        Request::Apply(Apply::Language(locale)) => {
            put("step", Step::Language.name());
            put("value", locale.as_str());
        }
        Request::Apply(Apply::Keyboard { layout, variant }) => {
            put("step", Step::Keyboard.name());
            put("layout", layout.as_str());
            if let Some(variant) = variant {
                put("variant", variant.as_str());
            }
        }
        Request::Apply(Apply::Timezone(zone)) => {
            put("step", Step::Timezone.name());
            put("value", zone.as_str());
        }
        Request::Apply(Apply::Hostname(hostname)) => {
            put("step", Step::Hostname.name());
            put("value", hostname.as_str());
        }
        Request::ChangePassphrase { old, new } => {
            put("new", secret_text(new));
            if let Some(old) = old {
                put("old", secret_text(old));
            }
        }
        Request::CreateAccount { name, full_name } => {
            put("name", name.as_str());
            put("full_name", full_name.as_str());
        }
        Request::SetPassword { password } => {
            put("password", secret_text(password));
        }
    }
    Value::Object(fields)
}

fn error_code(name: &str) -> ErrorCode {
    ErrorCode::ALL
        .into_iter()
        .find(|code| code.name() == name)
        .unwrap_or_else(|| panic!("no error code is named {name:?}"))
}

fn question(name: &str) -> Question {
    Question::ALL
        .into_iter()
        .find(|question| question.name() == name)
        .unwrap_or_else(|| panic!("no question is named {name:?}"))
}

fn catalog_kind(name: &str, layout: Option<&str>) -> CatalogKind {
    let variants = layout.map(|layout| CatalogKind::Variants {
        layout: LayoutName::parse(layout).expect("the vector holds a valid layout"),
    });
    [
        Some(CatalogKind::Languages),
        Some(CatalogKind::Layouts),
        Some(CatalogKind::Zones),
        variants,
    ]
    .into_iter()
    .flatten()
    .find(|kind| catalog_name(kind) == name)
    .unwrap_or_else(|| panic!("no catalog kind is named {name:?} with this layout"))
}

fn prefill_from(expect: &Value) -> Prefill {
    let prefill = expect
        .get("prefill")
        .unwrap_or_else(|| panic!("the status has no prefill: {expect}"));
    Prefill {
        language: text(prefill, "language")
            .map(|value| LocaleName::parse(value).expect("the vector holds a valid locale")),
        keyboard: text(prefill, "keyboard")
            .map(|value| LayoutName::parse(value).expect("the vector holds a valid layout")),
        timezone: text(prefill, "timezone")
            .map(|value| ZoneName::parse(value).expect("the vector holds a valid zone")),
        hostname: text(prefill, "hostname")
            .map(|value| Hostname::parse(value).expect("the vector holds a valid hostname")),
        name: text(prefill, "name")
            .map(|value| UserName::parse(value).expect("the vector holds a valid name")),
        full_name: text(prefill, "full_name")
            .map(|value| FullName::parse(value).expect("the vector holds a valid full name")),
        confirm: array(expect, "confirm")
            .iter()
            .map(|name| question(name.as_str().expect("a question is a string")))
            .collect(),
    }
}

/// The disk need a status row expects: a row without the key expects
/// `not-needed`, and any other value is a mistake of the file.
fn disk_from(expect: &Value) -> DiskNeed {
    let Some(value) = expect.get("disk") else {
        return DiskNeed::NotNeeded;
    };
    DiskNeed::ALL
        .into_iter()
        .find(|need| value.as_str() == Some(need.name()))
        .unwrap_or_else(|| panic!("no disk need is named {value} in the vector {expect}"))
}

fn status_from(expect: &Value) -> Reply {
    let phase_name = string(expect, "phase");
    let phase = Phase::ALL
        .into_iter()
        .find(|phase| phase.name() == phase_name)
        .unwrap_or_else(|| panic!("no phase is named {phase_name:?}"));
    let applied: Vec<Step> = array(expect, "applied")
        .iter()
        .map(|step| {
            let name = step.as_str().expect("a step is a string");
            Step::from_name(name).unwrap_or_else(|| panic!("no step is named {name:?}"))
        })
        .collect();
    Reply::Status {
        phase,
        user: text(expect, "user").map(str::to_owned),
        applied,
        prefill: prefill_from(expect),
        disk: disk_from(expect),
    }
}

fn catalog_from(expect: &Value) -> Reply {
    let kind = catalog_kind(string(expect, "kind"), text(expect, "layout"));
    let items: Vec<Item> = array(expect, "items")
        .iter()
        .map(|item| Item {
            id: string(item, "id").to_owned(),
            name: text(item, "name").map(str::to_owned),
            utc_offset: item
                .get("utc_offset")
                .and_then(Value::as_i64)
                .map(|offset| i32::try_from(offset).expect("an offset that fits")),
            country: text(item, "country").map(str::to_owned),
        })
        .collect();
    Reply::Catalog { kind, items }
}

/// The reply the engine builds for what a row expects.
fn reply_from(expect: &Value) -> Reply {
    if expect.get("ok").and_then(Value::as_bool) == Some(false) {
        return Reply::Error(error_code(string(expect, "error")));
    }
    if expect.get("phase").is_some() {
        return status_from(expect);
    }
    if expect.get("kind").is_some() {
        return catalog_from(expect);
    }
    Reply::Ok
}

#[test]
fn the_file_is_version_one_and_every_row_has_its_own_name() {
    let vectors = vectors();
    assert_eq!(vectors.get("version").and_then(Value::as_u64), Some(1));
    for key in ["requests", "replies"] {
        let mut names = HashSet::new();
        for row in array(&vectors, key) {
            let name = string(row, "name");
            assert!(names.insert(name), "{key}: the name {name:?} is used twice");
            assert!(
                !string(row, "line").contains('\n'),
                "{name}: a line holds no newline"
            );
        }
    }
}

#[test]
fn a_request_row_either_lists_its_fields_or_names_its_error() {
    let vectors = vectors();
    for row in array(&vectors, "requests") {
        let name = string(row, "name");
        let accepted = row.get("fields").is_some();
        let refused = row.get("error").is_some();
        assert!(accepted != refused, "{name}: needs `fields` or `error`");
        if refused {
            let error = string(row, "error");
            assert!(
                ErrorCode::ALL.iter().any(|code| code.name() == error),
                "{name}: {error:?} is not an error code"
            );
        }
    }
}

#[test]
fn every_operation_and_every_apply_step_has_an_accepted_example() {
    let vectors = vectors();
    let accepted = accepted_rows(&vectors);
    let ops: HashSet<&str> = accepted
        .iter()
        .map(|row| string(&row["fields"], "op"))
        .collect();
    for op in Op::ALL {
        assert!(
            ops.contains(op.name()),
            "no accepted example of {}",
            op.name()
        );
    }
    let steps: HashSet<&str> = accepted
        .iter()
        .filter(|row| string(&row["fields"], "op") == Op::Apply.name())
        .map(|row| string(&row["fields"], "step"))
        .collect();
    for step in Step::ALL {
        // The passphrase is changed by its own operation, never applied by value.
        let expected = step != Step::Passphrase;
        assert_eq!(
            steps.contains(step.name()),
            expected,
            "accepted examples of the step {}",
            step.name()
        );
    }
}

#[test]
fn both_codes_of_a_refused_request_have_an_example() {
    let vectors = vectors();
    let refused = refused_rows(&vectors);
    for code in [ErrorCode::InvalidRequest, ErrorCode::InvalidValue] {
        assert!(
            refused
                .iter()
                .any(|row| string(row, "error") == code.name()),
            "no refused example gets {}",
            code.name()
        );
    }
}

#[test]
fn an_accepted_line_is_parsed_into_the_operation_its_row_names() {
    let vectors = vectors();
    for row in accepted_rows(&vectors) {
        let name = string(row, "name");
        let request = parse_request(string(row, "line").as_bytes())
            .unwrap_or_else(|error| panic!("{name}: refused with {error:?}"));
        assert_eq!(request.op().name(), string(&row["fields"], "op"), "{name}");
    }
}

#[test]
fn the_fields_of_an_accepted_row_are_what_its_line_decodes_to() {
    let vectors = vectors();
    for row in accepted_rows(&vectors) {
        let name = string(row, "name");
        let decoded: Value = serde_json::from_str(string(row, "line"))
            .unwrap_or_else(|error| panic!("{name}: the line is not JSON: {error}"));
        assert_eq!(decoded, row["fields"], "{name}");
    }
}

#[test]
fn the_request_parsed_from_an_accepted_line_carries_the_fields_of_its_row() {
    let vectors = vectors();
    for row in accepted_rows(&vectors) {
        let name = string(row, "name");
        let request = parse_request(string(row, "line").as_bytes())
            .unwrap_or_else(|error| panic!("{name}: refused with {error:?}"));
        assert_eq!(fields_of(&request), row["fields"], "{name}");
    }
}

#[test]
fn a_refused_line_gets_the_code_its_row_names() {
    let vectors = vectors();
    for row in refused_rows(&vectors) {
        let name = string(row, "name");
        match parse_request(string(row, "line").as_bytes()) {
            Ok(request) => panic!("{name}: accepted as {}", request.op().name()),
            Err(error) => assert_eq!(
                ErrorCode::from(&error).name(),
                string(row, "error"),
                "{name}"
            ),
        }
    }
}

#[test]
fn a_request_of_exactly_the_line_limit_is_accepted_and_one_byte_more_is_refused() {
    let mut line = STATUS_LINE.as_bytes().to_vec();
    line.resize(MAX_REQUEST_BYTES, b' ');
    let request = parse_request(&line).expect("a request at the limit is accepted");
    assert_eq!(request.op(), Op::Status);

    line.push(b' ');
    let error = match parse_request(&line) {
        Ok(request) => panic!("accepted as {}", request.op().name()),
        Err(error) => error,
    };
    assert_eq!(ErrorCode::from(&error).name(), "invalid-request");
}

#[test]
fn every_reply_line_decodes_to_the_expectation_of_its_row() {
    let vectors = vectors();
    for row in array(&vectors, "replies") {
        let name = string(row, "name");
        let decoded: Value = serde_json::from_str(string(row, "line"))
            .unwrap_or_else(|error| panic!("{name}: the line is not JSON: {error}"));
        assert_eq!(decoded, row["expect"], "{name}");
    }
}

#[test]
fn the_reply_built_from_an_expectation_is_serialized_to_the_line_of_its_row() {
    let vectors = vectors();
    for row in array(&vectors, "replies") {
        let name = string(row, "name");
        let line = reply_from(&row["expect"]).to_line();
        assert_eq!(line, format!("{}\n", string(row, "line")), "{name}");
    }
}

#[test]
fn every_error_code_and_every_open_phase_has_a_reply_example() {
    let vectors = vectors();
    let replies = array(&vectors, "replies");
    for code in ErrorCode::ALL {
        assert!(
            replies
                .iter()
                .any(|row| text(&row["expect"], "error") == Some(code.name())),
            "no reply example of the error {}",
            code.name()
        );
    }
    for phase in Phase::ALL {
        // The engine answers nothing once the first boot is over.
        if phase == Phase::Done {
            continue;
        }
        assert!(
            replies
                .iter()
                .any(|row| text(&row["expect"], "phase") == Some(phase.name())),
            "no reply example of the phase {}",
            phase.name()
        );
    }
}

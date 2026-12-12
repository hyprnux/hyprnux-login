//! The binding to libpam is the only place the engine has `unsafe` code. The
//! crate denies the lint everywhere and `src/pam.rs` lifts it for that one
//! module; this test fails when any other file says `unsafe` or lifts the
//! lint, so adding a second place is a decision a reviewer sees in the tests.

use std::fs;
use std::path::{Path, PathBuf};

/// The one file with `unsafe` code, from the crate's root.
const BINDING: &str = "src/pam/sys.rs";
/// The file that declares the binding's module and lifts the lint for it.
const DECLARATION: &str = "src/pam.rs";

/// Every `.rs` file under `dir`.
fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
}

/// The code of a line: no comment, and the inside of the string literals left
/// out, so a word in a message or a comment does not count.
fn code_of(line: &str) -> String {
    let mut code = String::new();
    let mut in_string = false;
    let mut escaped = false;
    let mut previous = '\0';
    for character in line.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                in_string = false;
            }
            previous = character;
            continue;
        }
        if character == '/' && previous == '/' {
            code.pop();
            break;
        }
        if character == '"' {
            in_string = true;
        } else {
            code.push(character);
        }
        previous = character;
    }
    code
}

/// Whether `code` has `word` as a whole word.
fn has_word(code: &str, word: &str) -> bool {
    code.match_indices(word).any(|(start, _)| {
        let before = code[..start].chars().next_back();
        let after = code[start + word.len()..].chars().next();
        let part_of_name =
            |character: Option<char>| character.is_some_and(|c| c.is_alphanumeric() || c == '_');
        !part_of_name(before) && !part_of_name(after)
    })
}

#[test]
fn only_the_binding_to_libpam_has_unsafe_code() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    sources(&root.join("src"), &mut files);
    sources(&root.join("tests"), &mut files);
    assert!(files.len() > 10, "found {} sources", files.len());
    for file in files {
        let relative = file
            .strip_prefix(root)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        if relative == BINDING {
            continue;
        }
        let text = fs::read_to_string(&file).unwrap();
        for (number, line) in text.lines().enumerate() {
            let code = code_of(line);
            assert!(
                !has_word(&code, "unsafe"),
                "{relative}:{}: unsafe outside {BINDING}",
                number + 1
            );
            // Only the declaration of the binding's module lifts the lint.
            if relative != DECLARATION {
                assert!(
                    !has_word(&code, "unsafe_code"),
                    "{relative}:{}: the lint is lifted outside {DECLARATION}",
                    number + 1
                );
            }
        }
    }
}

#[test]
fn the_lint_is_lifted_once_and_for_the_binding_alone() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let text = fs::read_to_string(root.join(DECLARATION)).unwrap();
    let lines: Vec<String> = text.lines().map(code_of).collect();
    let lifted: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, code)| has_word(code, "unsafe_code"))
        .map(|(index, _)| index)
        .collect();
    assert_eq!(lifted.len(), 1, "{lifted:?}");
    let next = lines[lifted[0] + 1..]
        .iter()
        .find(|code| !code.trim().is_empty())
        .map(|code| code.trim().to_owned());
    assert_eq!(next.as_deref(), Some("mod sys;"));
}

#[test]
fn the_manifest_denies_the_lint_for_the_rest() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = fs::read_to_string(root.join("Cargo.toml")).unwrap();
    assert!(
        manifest
            .lines()
            .any(|line| line.replace(' ', "") == "unsafe_code=\"deny\""),
        "Cargo.toml must set unsafe_code to deny"
    );
}

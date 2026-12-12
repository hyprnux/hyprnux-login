//! The `sync-resume-offset` command of the binary: what it accepts and what it
//! refuses before it touches the machine. The run itself (the entries, the
//! files, the order of the writes) is tested in `src/resume_offset.rs`.
//!
//! The binary is started against the real system paths, so a test here may only
//! start it where it cannot do anything: with a refused command line, or as a
//! user that is not root.

use std::process::{Command, Output};

/// The binary these tests start.
const BINARY: &str = env!("CARGO_BIN_EXE_hyprnux-firstboot");

#[allow(clippy::disallowed_methods)] // The binary itself is what is under test: no engine runner starts it.
fn run(args: &[&str]) -> Output {
    Command::new(BINARY)
        .args(args)
        .output()
        .unwrap_or_else(|error| panic!("cannot start the binary: {error}"))
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn the_usage_line_names_the_command() {
    let output = run(&[]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("sync-resume-offset"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn an_argument_after_the_command_is_a_usage_error() {
    for args in [
        ["sync-resume-offset", "now"],
        ["sync-resume-offset", "/swap/swapfile"],
        ["sync-resume-offset", ""],
    ] {
        let output = run(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(stderr(&output).starts_with("usage:"), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
    }
}

#[test]
fn a_command_that_is_not_the_one_is_a_usage_error() {
    for command in [
        "sync-resume",
        "sync_resume_offset",
        "SYNC-RESUME-OFFSET",
        "sync-resume-offset ",
        "resume-offset",
    ] {
        assert_eq!(run(&[command]).status.code(), Some(2), "{command:?}");
    }
}

#[test]
fn the_command_refuses_to_run_as_a_user_that_is_not_root() {
    // As root the command would act on this machine's real paths: it is never
    // started as root by a test.
    if rustix::process::geteuid().is_root() {
        return;
    }
    let output = run(&["sync-resume-offset"]);
    assert_eq!(output.status.code(), Some(1));
    let text = stderr(&output);
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(text.contains("root"), "{text}");
    assert!(output.stdout.is_empty());
}

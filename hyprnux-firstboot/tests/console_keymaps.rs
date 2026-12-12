//! The console keymap table against the keyboards it stands for: the rows are
//! measured on this machine's kbd keymaps and xkeyboard-config layouts by
//! `console_keymaps_measure.py`, which fails with a line for each row that
//! types other characters on more positions (a key at its plain or shift level)
//! than the table records.
//!
//! The tests need `python3`, `loadkeys` and kbd's keymaps, and libxkbcommon
//! with xkeyboard-config, so they are ignored by default: run them with
//! `cargo test --test console_keymaps -- --ignored`. A machine that lacks one
//! of them makes the script exit 2 and these tests fail with its words; none
//! of them passes by skipping the measure.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

/// The table, from the crate's root.
const TABLE: &str = "data/console-keymaps";
/// What the script exits with when the measure cannot run.
const CANNOT_MEASURE: i32 = 2;

/// The crate's root.
fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// What the script printed and the exit code it ended with, on the table at
/// `table` (the crate's own when `None`) and with kbd's keymaps in `kbd_dir`
/// (the machine's own when `None`).
#[allow(clippy::disallowed_methods)] // A host script measures the machine's keymaps: no engine runner has it.
fn measure(table: Option<&PathBuf>, kbd_dir: Option<&str>) -> (String, i32) {
    let mut command = Command::new("python3");
    command
        .arg("-I")
        .arg(root().join("tests/console_keymaps_measure.py"))
        .arg("--table")
        .arg(table.cloned().unwrap_or_else(|| root().join(TABLE)));
    if let Some(dir) = kbd_dir {
        command.env("HYPRNUX_KBD_DIR", dir);
    }
    let output = command.output().expect("python3 runs");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        output.status.code().expect("the script ends by itself"),
    )
}

/// The table with the keymap of the row (`layout`, `variant`) replaced, written
/// in this test's own scratch folder; returns its path.
fn table_with(name: &str, layout: &str, variant: &str, keymap: &str) -> PathBuf {
    let text = fs::read_to_string(root().join(TABLE)).expect("the table is readable");
    let mut done = false;
    let lines: Vec<String> = text
        .lines()
        .map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if !line.starts_with('#') && fields.len() == 4 && fields[..2] == [layout, variant] {
                done = true;
                format!("{layout} {variant} {keymap} {}", fields[3])
            } else {
                line.to_owned()
            }
        })
        .collect();
    assert!(done, "the table has no row {layout} {variant}");
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let path = dir.join(format!("console-keymaps-{}-{name}", std::process::id()));
    fs::write(&path, lines.join("\n") + "\n").expect("the scratch table is written");
    path
}

/// Fails with the script's own words when the measure could not run: a green
/// run of these tests means the table was measured.
fn assert_measured(output: &str, code: i32) {
    assert_ne!(
        code, CANNOT_MEASURE,
        "the measure cannot run here: {output}"
    );
}

#[test]
#[ignore = "needs python3, loadkeys, kbd's keymaps, libxkbcommon and xkeyboard-config"]
fn every_row_of_the_table_types_what_its_keyboard_types() {
    let (output, code) = measure(None, None);
    assert_measured(&output, code);
    assert_eq!(code, 0, "{output}");
    assert!(output.ends_with("88 rows, 0 failing\n"), "{output}");
}

#[test]
#[ignore = "needs python3, loadkeys, kbd's keymaps, libxkbcommon and xkeyboard-config"]
fn a_changed_row_breaks_the_measure() {
    // The legacy 7-bit keymaps systemd gives de and fr, the keymap cz-lat2
    // that differs from X11's cz on 42 positions, a keymap kbd does not ship, and
    // the AZERTY keymap on the row of each BÉPO variant.
    for (layout, variant, keymap) in [
        ("fr", "-", "fr"),
        ("de", "-", "de"),
        ("cz", "-", "cz-lat2"),
        ("fr", "-", "fr-pcx"),
        ("fr", "bepo", "fr-pc"),
        ("fr", "bepo_afnor", "fr-pc"),
        ("fr", "bepo_latin9", "fr-pc"),
    ] {
        let table = table_with(
            &format!("{layout}-{variant}-{keymap}"),
            layout,
            variant,
            keymap,
        );
        let (output, code) = measure(Some(&table), None);
        let _ = fs::remove_file(&table);
        assert_measured(&output, code);
        assert_eq!(code, 1, "{layout} {variant} {keymap}: {output}");
        assert!(
            output.contains(&format!("{layout} {variant}: ")),
            "{output}"
        );
        assert!(output.ends_with(", 1 failing\n"), "{output}");
    }
}

#[test]
#[ignore = "needs python3, loadkeys, kbd's keymaps, libxkbcommon and xkeyboard-config"]
fn a_keymap_loadkeys_cannot_read_is_told_so_and_measures_nothing() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("kbd-broken-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("the scratch keymaps folder is made");
    fs::write(dir.join("us.map"), "this is not a keymap\n").expect("the scratch keymap is written");
    let table = dir.join("table");
    fs::write(&table, "us - us 0\n").expect("the scratch table is written");
    let (output, code) = measure(Some(&table), dir.to_str());
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, CANNOT_MEASURE, "{output}");
    assert!(output.starts_with("CANNOT MEASURE: "), "{output}");
    assert!(output.contains("us.map"), "{output}");
}

#[test]
#[ignore = "needs python3, loadkeys, kbd's keymaps, libxkbcommon and xkeyboard-config"]
fn a_machine_without_kbds_keymaps_is_told_so_and_measures_nothing() {
    let (output, code) = measure(None, Some("/nonexistent"));
    assert_eq!(code, CANNOT_MEASURE, "{output}");
    assert!(output.starts_with("CANNOT MEASURE: "), "{output}");
    assert!(output.contains("kbd's keymaps"), "{output}");
}

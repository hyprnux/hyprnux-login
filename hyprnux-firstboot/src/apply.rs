//! Applying one setting: the language, the keyboard layout, the time zone or
//! the computer name.
//!
//! The value is checked against the system's own list before anything is
//! written, the setting is written by a closed set of programs, and the step is
//! recorded only once every one of them has succeeded. All of it happens while
//! the state lock is held and the new state is written once, at the end, so a
//! failure at any point records nothing and the client may send the setting
//! again: every program run here gives the same result when run twice.
//!
//! No error carries a value of the request or the output of a program: a
//! failure names the program and its exit code.

use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::time::Duration;

use crate::catalog::{catalog, Item};
use crate::collect::Env;
use crate::console_keymap;
use crate::error::{ApplyError, CatalogError, FileError};
use crate::process::{Call, Program};
use crate::rootfs::{self, TrustedDir};
use crate::state::{State, Step};
use crate::store::Store;
use crate::validate::{Hostname, LayoutName, LocaleName, VariantName, ZoneName};
use crate::wire::{Apply, CatalogKind};

/// The exit code of a program that did what it was asked.
const EXIT_OK: i32 = 0;
/// The most bytes read from the list of the locales that are generated, 256
/// KiB.
const LOCALE_GEN_MAX_BYTES: u64 = 256 * 1024;
/// How long `locale-gen` may run: it builds every enabled locale.
const LOCALE_GEN_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// The suffix of a locale id, which is also the charmap of its `locale.gen`
/// entry.
const UTF8_SUFFIX: &str = ".UTF-8";
/// The charmap field of a `locale.gen` entry.
const UTF8_CHARMAP: &str = "UTF-8";
/// The characters that separate the fields of a `locale.gen` line, as
/// `locale-gen` reads it.
const FIELD_BLANKS: [char; 3] = [' ', '\t', '\n'];
/// The unit that renders the login screen from the system's keyboard
/// settings. It is started after the layout is set, and a failure to start it
/// fails the whole step: the login screen must show the layout the system has,
/// or the password is typed blind.
const LOGIN_RENDER_UNIT: &str = "hyprnux-login-render.service";
/// How long the login render unit may take to start.
const RENDER_TIMEOUT: Duration = Duration::from_secs(60);
/// The keyboard model `localectl` reads as "unset", given so that a variant
/// can follow it.
const NO_MODEL: &str = "";
/// How long the layout may take to set, and then the console keymap: each a
/// file write by `systemd-localed`. The two add up to the 30 seconds the layout
/// call had alone, so that the limits of a keyboard setting still add up to the
/// figure of `docs/wire-protocol.md`, which the greeter waits for.
const LAYOUT_TIMEOUT: Duration = Duration::from_secs(20);
/// See [`LAYOUT_TIMEOUT`].
const CONSOLE_KEYMAP_TIMEOUT: Duration = Duration::from_secs(10);
/// What the journal says when `localectl` refuses the console keymap of the
/// table (a keymap the system does not have): the conversion it made from the
/// X keyboard stays, and the step goes on.
const CONSOLE_KEYMAP_REFUSED: &str =
    "keyboard: the console keymap of the table was refused, the conversion of localed stays";

/// Applies `setting` and records its step.
///
/// The state lock is held for the whole call (another holder makes it
/// [`StoreError::Busy`](crate::error::StoreError::Busy)) and the state is read
/// under it. The phase must allow `apply`; that is checked before any program
/// runs. A value the system does not list is [`ApplyError::NotListed`] and
/// nothing is written. When any program fails nothing is recorded: the step
/// stays as it was and the same setting may be applied again.
///
/// A keyboard setting also removes the step `passphrase` from the recorded
/// steps, as [`State::apply_step`] says: the passphrase is asked again.
pub fn apply(env: &Env<'_>, store: &Store, setting: &Apply) -> Result<(), ApplyError> {
    let lock = store.lock()?;
    let state = store.read()?.unwrap_or_else(State::fresh);
    let next = state.apply_step(step_of(setting))?;
    match setting {
        Apply::Language(locale) => language(env, store.owner(), locale)?,
        Apply::Keyboard { layout, variant } => keyboard(env, layout, variant.as_ref())?,
        Apply::Timezone(zone) => timezone(env, zone)?,
        Apply::Hostname(name) => hostname(env, name)?,
    }
    store.write(&lock, &next)?;
    Ok(())
}

/// The step `setting` completes.
fn step_of(setting: &Apply) -> Step {
    match setting {
        Apply::Language(_) => Step::Language,
        Apply::Keyboard { .. } => Step::Keyboard,
        Apply::Timezone(_) => Step::Timezone,
        Apply::Hostname(_) => Step::Hostname,
    }
}

/// Runs `call`, which must end with exit code 0. What the program printed is
/// dropped, and wiped, without being read.
fn run_checked(env: &Env<'_>, call: &Call) -> Result<(), ApplyError> {
    let code = env.runner.run(call)?.code;
    if code != EXIT_OK {
        return Err(ApplyError::ProgramFailed {
            program: call.program(),
            code,
        });
    }
    Ok(())
}

/// The list the system gives for `kind`. A layout the system does not list is
/// a value it does not list.
fn listed(env: &Env<'_>, kind: &CatalogKind) -> Result<Vec<Item>, ApplyError> {
    match catalog(env, kind) {
        Ok(items) => Ok(items),
        Err(CatalogError::UnknownLayout) => Err(ApplyError::NotListed),
        Err(error) => Err(ApplyError::Catalog(error)),
    }
}

/// Succeeds when one of `items` has the id `id`.
fn require_listed(items: &[Item], id: &str) -> Result<(), ApplyError> {
    if items.iter().any(|item| item.id == id) {
        Ok(())
    } else {
        Err(ApplyError::NotListed)
    }
}

/// How a locale is spelled where the system expects it.
#[derive(Debug, PartialEq, Eq)]
struct LocaleNames {
    /// The line of `locale.gen` that generates the locale: `<name> UTF-8`,
    /// with the name spelled as the C library's list of supported locales
    /// spells it.
    entry: String,
    /// The value of `LANG`: the charmap comes before the modifier.
    lang: String,
}

impl LocaleNames {
    /// The spellings of the locale id `id`, which is `<head>[@<modifier>].UTF-8`.
    /// A text without the charmap suffix is no locale id and has none.
    fn of(id: &str) -> Option<LocaleNames> {
        let stem = id.strip_suffix(UTF8_SUFFIX)?;
        Some(match stem.split_once('@') {
            Some((head, modifier)) => LocaleNames {
                entry: format!("{stem} {UTF8_CHARMAP}"),
                lang: format!("{head}{UTF8_SUFFIX}@{modifier}"),
            },
            None => LocaleNames {
                entry: format!("{stem}{UTF8_SUFFIX} {UTF8_CHARMAP}"),
                lang: format!("{stem}{UTF8_SUFFIX}"),
            },
        })
    }
}

/// Makes `locale` the system language: it is enabled in `locale.gen`,
/// generated, and set as `LANG`. `owner` is the uid the files must belong to.
fn language(env: &Env<'_>, owner: u32, locale: &LocaleName) -> Result<(), ApplyError> {
    require_listed(&listed(env, &CatalogKind::Languages)?, locale.as_str())?;
    // A listed locale always carries the suffix: a text that does not is not
    // one the system lists.
    let names = LocaleNames::of(locale.as_str()).ok_or(ApplyError::NotListed)?;
    enable_locale(env, owner, &names.entry)?;
    // Always run, even when the entry was already enabled: the locale may
    // never have been generated.
    run_checked(
        env,
        &Call::new(Program::LocaleGen).timeout(LOCALE_GEN_TIMEOUT),
    )?;
    run_checked(
        env,
        &Call::new(Program::Localectl)
            .arg("set-locale")
            .arg(format!("LANG={}", names.lang)),
    )
}

/// Enables `entry` in the list of the locales that are generated. The file is
/// replaced only when it has to change.
fn enable_locale(env: &Env<'_>, owner: u32, entry: &str) -> Result<(), ApplyError> {
    let path = env.paths.locale_gen.as_path();
    let (dir, name) = split_file_path(path)?;
    let text = rootfs::read_root_text(path, owner, LOCALE_GEN_MAX_BYTES)?.unwrap_or_default();
    let Some(enabled) = enabled_in(&text, entry) else {
        return Ok(());
    };
    TrustedDir::open_or_create(dir, owner)?.publish(name, enabled.as_bytes())?;
    Ok(())
}

/// The directory and the file name of `path`; a path that has no directory or
/// no file name is not one a file can be published at.
fn split_file_path(path: &Path) -> Result<(&Path, &OsStr), FileError> {
    let dir = path.parent().filter(|dir| !dir.as_os_str().is_empty());
    match (dir, path.file_name()) {
        (Some(dir), Some(name)) => Ok((dir, name)),
        _ => Err(FileError::Io {
            path: path.to_path_buf(),
            source: io::Error::new(
                io::ErrorKind::InvalidInput,
                "not the path of a file in a directory",
            ),
        }),
    }
}

/// How a line of `locale.gen` names a locale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineKind {
    /// The line is the entry, enabled.
    Enabled,
    /// The line is the entry behind a single `#`.
    Commented,
}

/// A line of `locale.gen` that names the wanted locale.
#[derive(Debug, PartialEq, Eq)]
struct NamedLine {
    /// Whether the line enables the locale or only mentions it.
    kind: LineKind,
    /// The entry as the line spells it, without the `#` and with one blank
    /// between the fields.
    entry: String,
}

/// The fields of `text`, split on the blanks `locale-gen` splits on.
fn fields(text: &str) -> impl Iterator<Item = &str> {
    text.split(FIELD_BLANKS).filter(|field| !field.is_empty())
}

/// The locale an entry names, as its name without the charmap suffix and its
/// charmap: `en_AG UTF-8` and `en_AG.UTF-8 UTF-8` name the same locale, and the
/// C library's own list spells it the first way for some locales and the second
/// for others. `None` when `parts` is not exactly two fields.
fn locale_of<'a>(mut parts: impl Iterator<Item = &'a str>) -> Option<(&'a str, &'a str)> {
    let (name, charmap) = (parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let name = if charmap == UTF8_CHARMAP {
        name.strip_suffix(UTF8_SUFFIX).unwrap_or(name)
    } else {
        name
    };
    Some((name, charmap))
}

/// What `line` says about the locale `wanted` (see [`locale_of`]). A line
/// behind two `#`, a line with another field, another charmap or another
/// locale, and a line that only quotes the entry in a sentence name nothing.
fn named(line: &str, wanted: (&str, &str)) -> Option<NamedLine> {
    let body = line.trim_start_matches(FIELD_BLANKS);
    let (kind, fields_text) = match body.strip_prefix('#') {
        Some(rest) => (LineKind::Commented, rest),
        None => (LineKind::Enabled, body),
    };
    if locale_of(fields(fields_text)) != Some(wanted) {
        return None;
    }
    Some(NamedLine {
        kind,
        entry: fields(fields_text).collect::<Vec<_>>().join(" "),
    })
}

/// The text of `locale.gen` with the locale of `entry` (`<name> UTF-8`)
/// enabled, or `None` when it is enabled already, in either spelling of its
/// name.
///
/// The first commented-out line that names the locale is replaced by the same
/// entry without its `#`, in the spelling that line has; when there is none,
/// `entry` is appended. Every other line is copied byte for byte. An entry
/// that is not two fields names no line and is appended as it is.
fn enabled_in(text: &str, entry: &str) -> Option<String> {
    let Some(wanted) = locale_of(fields(entry)) else {
        return Some(append_line(text, entry));
    };
    let mut commented: Option<(usize, String)> = None;
    for (index, line) in text.split_inclusive('\n').enumerate() {
        let Some(found) = named(line, wanted) else {
            continue;
        };
        match found.kind {
            LineKind::Enabled => return None,
            LineKind::Commented => {
                if commented.is_none() {
                    commented = Some((index, found.entry));
                }
            }
        }
    }
    Some(match commented {
        Some((index, own_entry)) => replace_line(text, index, &own_entry),
        None => append_line(text, entry),
    })
}

/// `text` with its line number `index` (from zero) replaced by `entry`, which
/// keeps the line's own `\n` when it had one.
fn replace_line(text: &str, index: usize, entry: &str) -> String {
    let mut out = String::with_capacity(text.len() + entry.len());
    for (at, line) in text.split_inclusive('\n').enumerate() {
        if at == index {
            out.push_str(entry);
            if line.ends_with('\n') {
                out.push('\n');
            }
        } else {
            out.push_str(line);
        }
    }
    out
}

/// `text` followed by `entry` on a line of its own.
fn append_line(text: &str, entry: &str) -> String {
    let mut out = String::with_capacity(text.len() + entry.len() + 2);
    out.push_str(text);
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(entry);
    out.push('\n');
    out
}

/// Sets the keyboard layout, and its variant when there is one, then the
/// console keymap that goes with them (see [`console_keymap`]), then renders
/// the login screen again. No initramfs is rebuilt here, and the step
/// `passphrase` is dropped when the step is recorded (see
/// [`State::apply_step`]).
///
/// `localectl set-x11-keymap` converts the layout into a console keymap
/// itself, through systemd's table, and that conversion gives `de` and `fr`
/// their legacy 7-bit keymaps. When the table of this engine has a keymap for
/// the layout, `localectl --no-convert set-keymap` writes it over the
/// conversion without touching the X keyboard. A keymap `localectl` refuses
/// leaves the conversion and is said in the journal: the keyboard is set, and
/// failing the step would only ask the person to type the same layout again.
fn keyboard(
    env: &Env<'_>,
    layout: &LayoutName,
    variant: Option<&VariantName>,
) -> Result<(), ApplyError> {
    require_listed(&listed(env, &CatalogKind::Layouts)?, layout.as_str())?;
    if let Some(variant) = variant {
        let kind = CatalogKind::Variants {
            layout: layout.clone(),
        };
        require_listed(&listed(env, &kind)?, variant.as_str())?;
    }
    let mut set = Call::new(Program::Localectl)
        .arg("set-x11-keymap")
        .arg(layout.as_str())
        .timeout(LAYOUT_TIMEOUT);
    if let Some(variant) = variant {
        set = set.arg(NO_MODEL).arg(variant.as_str());
    }
    run_checked(env, &set)?;
    if let Some(keymap) = console_keymap::lookup(layout, variant) {
        let console = Call::new(Program::Localectl)
            .arg("--no-convert")
            .arg("set-keymap")
            .arg(keymap)
            .timeout(CONSOLE_KEYMAP_TIMEOUT);
        if env.runner.run(&console)?.code != EXIT_OK {
            (env.note)(CONSOLE_KEYMAP_REFUSED);
        }
    }
    run_checked(
        env,
        &Call::new(Program::Systemctl)
            .arg("start")
            .arg(LOGIN_RENDER_UNIT)
            .timeout(RENDER_TIMEOUT),
    )
}

/// Sets the time zone.
fn timezone(env: &Env<'_>, zone: &ZoneName) -> Result<(), ApplyError> {
    require_listed(&listed(env, &CatalogKind::Zones)?, zone.as_str())?;
    run_checked(
        env,
        &Call::new(Program::Timedatectl)
            .arg("set-timezone")
            .arg(zone.as_str()),
    )
}

/// Sets the computer name. There is no list to check it against: the rule of
/// the type is the rule.
fn hostname(env: &Env<'_>, name: &Hostname) -> Result<(), ApplyError> {
    run_checked(
        env,
        &Call::new(Program::Hostnamectl)
            .arg("set-hostname")
            .arg(name.as_str()),
    )
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs;
    use std::os::unix::fs::MetadataExt;

    use super::*;
    use crate::collect::fixtures::{set_mode, Tree};
    use crate::error::{ProcessError, StoreError, TransitionError, UnsafeReason};
    use crate::process::fake::{exit, FakeRunner};
    use crate::process::Output;
    use crate::state::{Op, Phase};
    use crate::validate::UserName;

    /// The C library's list of supported locales, an excerpt in its own
    /// spelling: a name that carries the charmap, a name that does not, a
    /// modifier.
    const SUPPORTED: &str = "# Locales the C library can generate.\n\
        ca_ES@valencia UTF-8\n\
        en_US.UTF-8 UTF-8\n\
        en_US ISO-8859-1\n\
        fr_FR.UTF-8 UTF-8\n\
        fr_FR ISO-8859-1\n";

    /// `/etc/locale.gen` as the package ships it: every locale commented out,
    /// with blanks after the charmap.
    const LOCALE_GEN_SHIPPED: &str = "# Configuration file for locale-gen\n\
        #\n\
        #ca_ES@valencia UTF-8  \n\
        #en_US.UTF-8 UTF-8  \n\
        #en_US ISO-8859-1  \n\
        #fr_FR.UTF-8 UTF-8  \n\
        #fr_FR ISO-8859-1  \n";

    /// What a program of a failing test prints, which no error may repeat.
    const LEAK: &str = "leaked-program-output";

    // The pure part: the text of locale.gen and the spellings of a locale.

    const ENTRY: &str = "fr_FR.UTF-8 UTF-8";

    #[test]
    fn an_enabled_locale_changes_nothing() {
        let text = "# header\nen_US.UTF-8 UTF-8\nfr_FR.UTF-8 UTF-8\n#de_DE.UTF-8 UTF-8\n";
        assert_eq!(enabled_in(text, ENTRY), None);
    }

    #[test]
    fn an_enabled_line_may_have_other_blanks_around_its_fields() {
        for text in [
            "  fr_FR.UTF-8\tUTF-8  \n",
            "fr_FR.UTF-8   UTF-8",
            "\tfr_FR.UTF-8 UTF-8\n",
        ] {
            assert_eq!(enabled_in(text, ENTRY), None, "{text:?}");
        }
    }

    #[test]
    fn an_enabled_line_wins_over_a_commented_duplicate_wherever_it_is() {
        for text in [
            "#fr_FR.UTF-8 UTF-8\nfr_FR.UTF-8 UTF-8\n",
            "fr_FR.UTF-8 UTF-8\n#fr_FR.UTF-8 UTF-8\n",
        ] {
            assert_eq!(enabled_in(text, ENTRY), None, "{text:?}");
        }
    }

    #[test]
    fn a_commented_line_is_uncommented_in_place() {
        let cases = [
            ("#fr_FR.UTF-8 UTF-8\n", "fr_FR.UTF-8 UTF-8\n"),
            ("# fr_FR.UTF-8 UTF-8\n", "fr_FR.UTF-8 UTF-8\n"),
            ("  #  fr_FR.UTF-8\tUTF-8  \n", "fr_FR.UTF-8 UTF-8\n"),
            (
                "#en_US.UTF-8 UTF-8\n#fr_FR.UTF-8 UTF-8  \n#fr_FR ISO-8859-1\n",
                "#en_US.UTF-8 UTF-8\nfr_FR.UTF-8 UTF-8\n#fr_FR ISO-8859-1\n",
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(
                enabled_in(text, ENTRY).as_deref(),
                Some(expected),
                "{text:?}"
            );
        }
    }

    #[test]
    fn only_the_first_commented_duplicate_is_uncommented() {
        let text = "#fr_FR.UTF-8 UTF-8\n# fr_FR.UTF-8 UTF-8\n";
        assert_eq!(
            enabled_in(text, ENTRY).as_deref(),
            Some("fr_FR.UTF-8 UTF-8\n# fr_FR.UTF-8 UTF-8\n")
        );
    }

    #[test]
    fn a_commented_last_line_without_a_newline_stays_without_one() {
        assert_eq!(
            enabled_in("# header\n#fr_FR.UTF-8 UTF-8", ENTRY).as_deref(),
            Some("# header\nfr_FR.UTF-8 UTF-8")
        );
    }

    #[test]
    fn an_absent_locale_is_appended_on_a_line_of_its_own() {
        assert_eq!(
            enabled_in("# header\nen_US.UTF-8 UTF-8\n", ENTRY).as_deref(),
            Some("# header\nen_US.UTF-8 UTF-8\nfr_FR.UTF-8 UTF-8\n")
        );
        assert_eq!(
            enabled_in("# header\nen_US.UTF-8 UTF-8", ENTRY).as_deref(),
            Some("# header\nen_US.UTF-8 UTF-8\nfr_FR.UTF-8 UTF-8\n")
        );
    }

    #[test]
    fn an_empty_text_gets_only_the_entry() {
        assert_eq!(
            enabled_in("", ENTRY).as_deref(),
            Some("fr_FR.UTF-8 UTF-8\n")
        );
    }

    #[test]
    fn a_line_that_only_mentions_the_entry_is_not_the_entry() {
        let text = "# fr_FR.UTF-8 UTF-8 for France\n##fr_FR.UTF-8 UTF-8\n\
            #fr_FR.UTF-8 ISO-8859-1\nfr_FR.UTF-8 UTF-8 extra\n#fr_FR ISO-8859-1\n";
        let expected = format!("{text}fr_FR.UTF-8 UTF-8\n");
        assert_eq!(enabled_in(text, ENTRY), Some(expected));
    }

    #[test]
    fn a_line_whose_charmap_carries_a_carriage_return_is_not_the_entry() {
        // `locale-gen` would read the charmap as `UTF-8\r`.
        let text = "fr_FR.UTF-8 UTF-8\r\n#fr_FR.UTF-8 UTF-8\r\n";
        let expected = format!("{text}fr_FR.UTF-8 UTF-8\n");
        assert_eq!(enabled_in(text, ENTRY), Some(expected));
    }

    #[test]
    fn every_other_line_is_copied_byte_for_byte() {
        let before = "# Locales d'Adèle\r\n\tkeep  me\t\n\n#  \n";
        let after = "\r\n#  other   line  \nlast line without newline";
        let text = format!("{before}#fr_FR.UTF-8 UTF-8\n{after}");
        let expected = format!("{before}fr_FR.UTF-8 UTF-8\n{after}");
        assert_eq!(enabled_in(&text, ENTRY), Some(expected));
    }

    #[test]
    fn an_entry_with_a_modifier_is_matched_by_its_whole_name() {
        let text = "#ca_ES ISO-8859-1\n#ca_ES@euro ISO-8859-15\n#ca_ES@valencia UTF-8  \n";
        assert_eq!(
            enabled_in(text, "ca_ES@valencia UTF-8").as_deref(),
            Some("#ca_ES ISO-8859-1\n#ca_ES@euro ISO-8859-15\nca_ES@valencia UTF-8\n")
        );
    }

    #[test]
    fn a_locale_is_enabled_in_either_spelling_of_its_name() {
        for (text, entry) in [
            ("en_AG UTF-8\n", "en_AG.UTF-8 UTF-8"),
            ("en_AG.UTF-8 UTF-8\n", "en_AG UTF-8"),
            ("#en_AG ISO-8859-1\nen_AG.UTF-8 UTF-8\n", "en_AG UTF-8"),
        ] {
            assert_eq!(enabled_in(text, entry), None, "{text:?} {entry}");
        }
    }

    #[test]
    fn a_commented_line_is_uncommented_in_the_spelling_it_has() {
        assert_eq!(
            enabled_in("#aa_ER UTF-8  \n#aa_ER ISO-8859-1\n", "aa_ER.UTF-8 UTF-8").as_deref(),
            Some("aa_ER UTF-8\n#aa_ER ISO-8859-1\n")
        );
        assert_eq!(
            enabled_in("#fr_FR.UTF-8 UTF-8\n", "fr_FR UTF-8").as_deref(),
            Some("fr_FR.UTF-8 UTF-8\n")
        );
    }

    #[test]
    fn another_charmap_of_the_same_name_is_another_locale() {
        let text = "#de_DE ISO-8859-1\nde_DE@euro ISO-8859-15\n";
        assert_eq!(
            enabled_in(text, "de_DE.UTF-8 UTF-8"),
            Some(format!("{text}de_DE.UTF-8 UTF-8\n"))
        );
    }

    #[test]
    fn an_entry_that_is_not_two_fields_names_no_line_and_is_appended() {
        for entry in ["fr_FR.UTF-8", "fr_FR.UTF-8 UTF-8 extra", ""] {
            assert_eq!(
                enabled_in("fr_FR.UTF-8 UTF-8\n", entry),
                Some(format!("fr_FR.UTF-8 UTF-8\n{entry}\n")),
                "{entry:?}"
            );
        }
    }

    #[test]
    fn a_locale_id_gives_its_locale_gen_entry_and_its_lang_value() {
        let table = [
            ("fr_FR.UTF-8", "fr_FR.UTF-8 UTF-8", "fr_FR.UTF-8"),
            (
                "ca_ES@valencia.UTF-8",
                "ca_ES@valencia UTF-8",
                "ca_ES.UTF-8@valencia",
            ),
            (
                "be_BY@latin.UTF-8",
                "be_BY@latin UTF-8",
                "be_BY.UTF-8@latin",
            ),
            ("en.UTF-8", "en.UTF-8 UTF-8", "en.UTF-8"),
        ];
        for (id, entry, lang) in table {
            let names = LocaleNames::of(id).unwrap();
            assert_eq!(names.entry, entry, "{id}");
            assert_eq!(names.lang, lang, "{id}");
        }
    }

    #[test]
    fn the_entry_of_a_locale_is_a_line_of_the_c_librarys_list() {
        for id in ["fr_FR.UTF-8", "en_US.UTF-8", "ca_ES@valencia.UTF-8"] {
            let names = LocaleNames::of(id).unwrap();
            assert!(
                SUPPORTED.lines().any(|line| line == names.entry),
                "{}",
                names.entry
            );
        }
    }

    #[test]
    fn a_text_without_the_charmap_suffix_has_no_spellings() {
        for text in ["fr_FR", "fr_FR.ISO-8859-1", "fr_FR.UTF-8x", ""] {
            assert_eq!(LocaleNames::of(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_path_without_a_directory_or_a_file_name_cannot_be_published_to() {
        for path in ["/", "locale.gen", "", "/etc/.."] {
            let error = split_file_path(Path::new(path)).unwrap_err();
            assert!(
                matches!(
                    &error,
                    FileError::Io { source, .. } if source.kind() == io::ErrorKind::InvalidInput
                ),
                "{path:?}"
            );
        }
        let (dir, name) = split_file_path(Path::new("/etc/locale.gen")).unwrap();
        assert_eq!(dir, Path::new("/etc"));
        assert_eq!(name, "locale.gen");
    }

    // The fixtures: a tree, a system that answers, and the calls it received.

    /// A tree with the C library's list and `locale.gen` as shipped.
    fn shipped_tree() -> Tree {
        tree_with(Some(LOCALE_GEN_SHIPPED))
    }

    /// A tree with the C library's list and `locale_gen` as `locale.gen`, when
    /// there is one.
    fn tree_with(locale_gen: Option<&str>) -> Tree {
        let tree = Tree::new();
        // The engine publishes files in this directory, so it must be closed
        // to the group and to others whatever the umask of the test is.
        set_mode(&tree.root().join("etc"), 0o755);
        let supported = &tree.paths.supported_locales;
        fs::create_dir_all(supported.parent().unwrap()).unwrap();
        tree.write_file(supported, SUPPORTED, 0o644);
        if let Some(text) = locale_gen {
            tree.write_file(&tree.paths.locale_gen, text, 0o644);
        }
        tree
    }

    /// What the programs of a healthy system answer: the lists, and code 0 with
    /// nothing printed for every program that changes the system.
    fn healthy(call: &Call) -> Result<Output, ProcessError> {
        let args: Vec<&str> = call.args().iter().map(String::as_str).collect();
        match (call.program(), args.as_slice()) {
            (Program::Localectl, ["list-x11-keymap-layouts"]) => exit(0, "al\nfr\nus\n"),
            (Program::Localectl, ["list-x11-keymap-variants", "al"]) => exit(0, "plisi\n"),
            (Program::Localectl, ["list-x11-keymap-variants", "fr"]) => {
                exit(0, "azerty\nbepo\nbepo_afnor\nbepo_latin9\noss\n")
            }
            (Program::Localectl, ["list-x11-keymap-variants", "us"]) => exit(0, "intl\n"),
            (Program::Timedatectl, ["list-timezones"]) => exit(0, "Europe/Paris\nUTC\n"),
            _ => exit(0, ""),
        }
    }

    fn system() -> FakeRunner {
        FakeRunner::new(healthy)
    }

    /// How a program ends in a test.
    #[derive(Debug, Clone, Copy)]
    enum Ending {
        /// It exits with this code and prints [`LEAK`].
        Code(i32),
        /// It runs past its time limit.
        TimedOut,
    }

    /// A system where `program`, called with `verb` as its first argument
    /// (`None`: with no argument), ends with `ending`, and every other call is
    /// healthy.
    fn failing(program: Program, verb: Option<&'static str>, ending: Ending) -> FakeRunner {
        FakeRunner::new(move |call| {
            let first = call.args().first().map(String::as_str);
            if call.program() != program || first != verb {
                return healthy(call);
            }
            match ending {
                Ending::Code(code) => exit(code, LEAK),
                Ending::TimedOut => Err(ProcessError::TimedOut { program }),
            }
        })
    }

    /// The call of `program` with `args` and the default time limit.
    fn call(program: Program, args: &[&str]) -> Call {
        let mut call = Call::new(program);
        for arg in args {
            call = call.arg(*arg);
        }
        call
    }

    /// Whether `call` asks a program for a list.
    fn is_listing(call: &Call) -> bool {
        call.args()
            .first()
            .is_some_and(|arg| arg.starts_with("list-"))
    }

    /// The calls the runner received that change the system, in order.
    fn changes(runner: &FakeRunner) -> Vec<Call> {
        runner
            .calls()
            .into_iter()
            .filter(|call| !is_listing(call))
            .collect()
    }

    /// Whether every listing was asked for before the first change.
    fn listings_come_first(runner: &FakeRunner) -> bool {
        let calls = runner.calls();
        let first_change = calls.iter().position(|call| !is_listing(call));
        first_change.is_some_and(|at| calls[..at].iter().all(is_listing))
            && calls.iter().any(is_listing)
    }

    fn language_of(id: &str) -> Apply {
        Apply::Language(LocaleName::parse(id).unwrap())
    }

    fn keyboard_of(layout: &str, variant: Option<&str>) -> Apply {
        Apply::Keyboard {
            layout: LayoutName::parse(layout).unwrap(),
            variant: variant.map(|name| VariantName::parse(name).unwrap()),
        }
    }

    fn timezone_of(zone: &str) -> Apply {
        Apply::Timezone(ZoneName::parse(zone).unwrap())
    }

    fn hostname_of(name: &str) -> Apply {
        Apply::Hostname(Hostname::parse(name).unwrap())
    }

    /// Applies `setting` in `tree` as the test process, which stands for root.
    fn run(tree: &Tree, runner: &FakeRunner, setting: &Apply) -> Result<(), ApplyError> {
        apply(&tree.env(runner), &tree.open_store(), setting)
    }

    fn stored(tree: &Tree) -> Option<State> {
        tree.open_store().read().unwrap()
    }

    fn store_state(tree: &Tree, state: &State) {
        let store = tree.open_store();
        let lock = store.lock().unwrap();
        store.write(&lock, state).unwrap();
    }

    fn applied(tree: &Tree) -> Vec<Step> {
        stored(tree).unwrap().applied().iter().copied().collect()
    }

    /// A state in which a step other than the ones the tests apply is already
    /// recorded, so that "unchanged" says something.
    fn seeded() -> State {
        State::fresh().apply_step(Step::Passphrase).unwrap()
    }

    /// The state of a machine in `phase`, built only by its transitions.
    fn state_in(phase: Phase) -> State {
        let fresh = State::fresh();
        match phase {
            Phase::Fresh => fresh,
            Phase::PendingPassword => fresh
                .begin_account(UserName::parse("ada").unwrap())
                .unwrap(),
            Phase::AccountReady => state_in(Phase::PendingPassword).password_set().unwrap(),
            Phase::Done => state_in(Phase::AccountReady).finish().unwrap(),
        }
    }

    fn locale_gen_text(tree: &Tree) -> String {
        fs::read_to_string(&tree.paths.locale_gen).unwrap()
    }

    // The language.

    #[test]
    fn a_language_is_enabled_generated_set_and_recorded() {
        let tree = shipped_tree();
        let runner = system();
        run(&tree, &runner, &language_of("fr_FR.UTF-8")).unwrap();
        assert_eq!(
            runner.calls(),
            [
                call(Program::LocaleGen, &[]).timeout(Duration::from_secs(300)),
                call(Program::Localectl, &["set-locale", "LANG=fr_FR.UTF-8"]),
            ]
        );
        assert_eq!(
            locale_gen_text(&tree),
            LOCALE_GEN_SHIPPED.replacen("#fr_FR.UTF-8 UTF-8  \n", "fr_FR.UTF-8 UTF-8\n", 1)
        );
        assert_eq!(applied(&tree), [Step::Language]);
    }

    #[test]
    fn a_language_with_a_modifier_is_enabled_by_its_entry_and_set_with_the_modifier_last() {
        let tree = shipped_tree();
        let runner = system();
        run(&tree, &runner, &language_of("ca_ES@valencia.UTF-8")).unwrap();
        assert_eq!(
            changes(&runner),
            [
                call(Program::LocaleGen, &[]).timeout(Duration::from_secs(300)),
                call(
                    Program::Localectl,
                    &["set-locale", "LANG=ca_ES.UTF-8@valencia"]
                ),
            ]
        );
        assert_eq!(
            locale_gen_text(&tree),
            LOCALE_GEN_SHIPPED.replacen("#ca_ES@valencia UTF-8  \n", "ca_ES@valencia UTF-8\n", 1)
        );
    }

    #[test]
    fn a_language_that_is_already_enabled_leaves_the_file_alone_and_is_still_generated() {
        let enabled =
            LOCALE_GEN_SHIPPED.replacen("#fr_FR.UTF-8 UTF-8  \n", "fr_FR.UTF-8 UTF-8\n", 1);
        let tree = tree_with(Some(enabled.as_str()));
        let inode = fs::metadata(&tree.paths.locale_gen).unwrap().ino();
        let runner = system();
        run(&tree, &runner, &language_of("fr_FR.UTF-8")).unwrap();
        assert_eq!(locale_gen_text(&tree), enabled);
        assert_eq!(fs::metadata(&tree.paths.locale_gen).unwrap().ino(), inode);
        assert_eq!(changes(&runner).len(), 2);
        assert_eq!(changes(&runner)[0].program(), Program::LocaleGen);
    }

    #[test]
    fn a_missing_locale_gen_is_created_with_the_entry() {
        let tree = tree_with(None);
        let runner = system();
        run(&tree, &runner, &language_of("fr_FR.UTF-8")).unwrap();
        assert_eq!(locale_gen_text(&tree), "fr_FR.UTF-8 UTF-8\n");
    }

    #[test]
    fn a_language_the_system_does_not_list_is_refused_and_nothing_is_touched() {
        let tree = shipped_tree();
        store_state(&tree, &seeded());
        let runner = system();
        let error = run(&tree, &runner, &language_of("de_DE.UTF-8")).unwrap_err();
        assert!(matches!(error, ApplyError::NotListed), "{error:?}");
        assert!(runner.calls().is_empty());
        assert_eq!(locale_gen_text(&tree), LOCALE_GEN_SHIPPED);
        assert_eq!(stored(&tree), Some(seeded()));
    }

    #[test]
    fn a_locale_gen_that_cannot_be_trusted_stops_before_any_program_runs() {
        let tree = shipped_tree();
        let path = tree.paths.locale_gen.clone();
        let runner = system();
        let setting = language_of("fr_FR.UTF-8");

        fs::write(&path, b"\xff\xfe").unwrap();
        set_mode(&path, 0o644);
        let error = run(&tree, &runner, &setting).unwrap_err();
        assert!(
            matches!(error, ApplyError::File(FileError::NotUtf8 { .. })),
            "{error:?}"
        );

        let too_large = usize::try_from(LOCALE_GEN_MAX_BYTES).unwrap() + 1;
        fs::write(&path, vec![b'#'; too_large]).unwrap();
        set_mode(&path, 0o644);
        let error = run(&tree, &runner, &setting).unwrap_err();
        assert!(
            matches!(
                error,
                ApplyError::File(FileError::TooLarge { limit, .. }) if limit == LOCALE_GEN_MAX_BYTES
            ),
            "{error:?}"
        );

        fs::write(&path, "").unwrap();
        set_mode(&path, 0o664);
        let error = run(&tree, &runner, &setting).unwrap_err();
        assert!(
            matches!(
                error,
                ApplyError::File(FileError::Unsafe {
                    reason: UnsafeReason::Permissions { .. },
                    ..
                })
            ),
            "{error:?}"
        );

        assert!(runner.calls().is_empty());
        assert_eq!(stored(&tree), None);
    }

    // The keyboard.

    #[test]
    fn a_layout_is_set_and_the_login_screen_is_rendered_last() {
        let tree = shipped_tree();
        let runner = system();
        run(&tree, &runner, &keyboard_of("fr", None)).unwrap();
        assert_eq!(
            changes(&runner),
            [
                call(Program::Localectl, &["set-x11-keymap", "fr"])
                    .timeout(Duration::from_secs(20)),
                call(Program::Localectl, &["--no-convert", "set-keymap", "fr-pc"])
                    .timeout(Duration::from_secs(10)),
                call(
                    Program::Systemctl,
                    &["start", "hyprnux-login-render.service"]
                )
                .timeout(Duration::from_secs(60)),
            ]
        );
        assert!(listings_come_first(&runner));
        assert_eq!(applied(&tree), [Step::Keyboard]);
    }

    #[test]
    fn a_variant_follows_an_empty_model() {
        let tree = shipped_tree();
        let runner = system();
        run(&tree, &runner, &keyboard_of("fr", Some("oss"))).unwrap();
        let made = changes(&runner);
        assert_eq!(
            made[0],
            call(Program::Localectl, &["set-x11-keymap", "fr", "", "oss"])
                .timeout(Duration::from_secs(20))
        );
        // The variant has no row of its own: the console keymap is the layout's.
        assert_eq!(made[1].args(), ["--no-convert", "set-keymap", "fr-pc"]);
        assert_eq!(made[2].program(), Program::Systemctl);
        assert_eq!(made.len(), 3);
        assert!(listings_come_first(&runner));
        assert_eq!(applied(&tree), [Step::Keyboard]);
    }

    #[test]
    fn a_layout_the_system_does_not_list_is_refused_before_anything_changes() {
        let tree = shipped_tree();
        store_state(&tree, &seeded());
        let runner = system();
        let error = run(&tree, &runner, &keyboard_of("de", None)).unwrap_err();
        assert!(matches!(error, ApplyError::NotListed), "{error:?}");
        assert!(changes(&runner).is_empty());
        assert_eq!(stored(&tree), Some(seeded()));
    }

    #[test]
    fn the_layout_custom_that_localectl_lists_and_refuses_to_set_is_refused_before_anything_changes(
    ) {
        let tree = shipped_tree();
        store_state(&tree, &seeded());
        // A real `localectl` lists it, and `set-x11-keymap custom` fails.
        let runner = FakeRunner::new(|call| {
            if call.args().first().map(String::as_str) == Some("list-x11-keymap-layouts") {
                return exit(0, "al\ncustom\nfr\nus\n");
            }
            healthy(call)
        });
        let error = run(&tree, &runner, &keyboard_of("custom", None)).unwrap_err();
        assert!(matches!(error, ApplyError::NotListed), "{error:?}");
        assert!(changes(&runner).is_empty());
        assert_eq!(stored(&tree), Some(seeded()));
    }

    #[test]
    fn a_variant_of_another_layout_is_refused_before_anything_changes() {
        let tree = shipped_tree();
        store_state(&tree, &seeded());
        let runner = system();
        // `intl` is a variant of `us`, not of `fr`.
        let error = run(&tree, &runner, &keyboard_of("fr", Some("intl"))).unwrap_err();
        assert!(matches!(error, ApplyError::NotListed), "{error:?}");
        assert!(changes(&runner).is_empty());
        assert_eq!(stored(&tree), Some(seeded()));
    }

    #[test]
    fn a_login_screen_that_cannot_be_rendered_fails_the_step_after_the_layout_was_set() {
        let tree = shipped_tree();
        let runner = failing(Program::Systemctl, Some("start"), Ending::Code(1));
        let error = run(&tree, &runner, &keyboard_of("fr", None)).unwrap_err();
        assert!(
            matches!(
                error,
                ApplyError::ProgramFailed {
                    program: Program::Systemctl,
                    code: 1
                }
            ),
            "{error:?}"
        );
        assert_eq!(changes(&runner).len(), 3);
        assert_eq!(stored(&tree), None);
    }

    /// Applies `setting` as `run` does, with a journal that keeps its lines.
    fn run_noted(
        tree: &Tree,
        runner: &FakeRunner,
        setting: &Apply,
    ) -> (Result<(), ApplyError>, Vec<&'static str>) {
        let notes = RefCell::new(Vec::new());
        let say = |line: &'static str| notes.borrow_mut().push(line);
        let mut env = tree.env(runner);
        env.note = &say;
        let result = apply(&env, &tree.open_store(), setting);
        (result, notes.into_inner())
    }

    #[test]
    fn a_variant_with_a_row_of_its_own_sets_that_console_keymap() {
        let tree = shipped_tree();
        let runner = system();
        run(&tree, &runner, &keyboard_of("us", Some("intl"))).unwrap();
        assert_eq!(
            changes(&runner)[1].args(),
            ["--no-convert", "set-keymap", "us-acentos"]
        );
    }

    #[test]
    fn a_bepo_keyboard_sets_the_bepo_console_keymap_not_the_azerty_one() {
        for (variant, keymap) in [
            ("bepo", "fr-bepo"),
            ("bepo_afnor", "fr-bepo"),
            ("bepo_latin9", "fr-bepo-latin9"),
        ] {
            let tree = shipped_tree();
            let runner = system();
            run(&tree, &runner, &keyboard_of("fr", Some(variant))).unwrap();
            assert_eq!(
                changes(&runner)[1].args(),
                ["--no-convert", "set-keymap", keymap]
            );
        }
    }

    #[test]
    fn a_layout_without_a_row_leaves_the_conversion_and_sets_no_console_keymap() {
        for variant in [None, Some("plisi")] {
            let tree = shipped_tree();
            let runner = system();
            run(&tree, &runner, &keyboard_of("al", variant)).unwrap();
            let made = changes(&runner);
            assert_eq!(made.len(), 2, "{made:?}");
            assert_eq!(made[0].args()[0], "set-x11-keymap");
            assert_eq!(made[1].program(), Program::Systemctl);
        }
    }

    #[test]
    fn the_console_keymap_is_set_after_the_layout_and_before_the_login_screen_is_rendered() {
        let tree = shipped_tree();
        let runner = system();
        run(&tree, &runner, &keyboard_of("fr", None)).unwrap();
        let firsts: Vec<String> = changes(&runner)
            .iter()
            .map(|call| call.args()[0].clone())
            .collect();
        assert_eq!(firsts, ["set-x11-keymap", "--no-convert", "start"]);
    }

    #[test]
    fn a_console_keymap_the_system_refuses_leaves_the_conversion_says_so_and_the_step_goes_on() {
        let tree = shipped_tree();
        let runner = failing(Program::Localectl, Some("--no-convert"), Ending::Code(1));
        let (result, notes) = run_noted(&tree, &runner, &keyboard_of("fr", None));
        result.unwrap();
        assert_eq!(
            notes,
            ["keyboard: the console keymap of the table was refused, the conversion of localed stays"]
        );
        // The login screen was still rendered and the step recorded.
        assert_eq!(changes(&runner).len(), 3);
        assert_eq!(applied(&tree), [Step::Keyboard]);
    }

    #[test]
    fn a_console_keymap_that_is_set_says_nothing() {
        let tree = shipped_tree();
        let runner = system();
        let (result, notes) = run_noted(&tree, &runner, &keyboard_of("fr", None));
        result.unwrap();
        assert!(notes.is_empty(), "{notes:?}");
    }

    #[test]
    fn a_console_keymap_that_runs_out_of_time_fails_the_step_and_records_nothing() {
        let tree = shipped_tree();
        store_state(&tree, &seeded());
        let runner = failing(Program::Localectl, Some("--no-convert"), Ending::TimedOut);
        let error = run(&tree, &runner, &keyboard_of("fr", None)).unwrap_err();
        assert!(
            matches!(
                &error,
                ApplyError::Process(ProcessError::TimedOut {
                    program: Program::Localectl
                })
            ),
            "{error:?}"
        );
        // Nothing after it ran, and the setting can be sent again.
        assert_eq!(changes(&runner).len(), 2);
        assert_eq!(stored(&tree), Some(seeded()));
    }

    #[test]
    fn what_the_console_keymap_call_prints_and_its_keymap_never_reach_the_journal() {
        let tree = shipped_tree();
        let runner = failing(Program::Localectl, Some("--no-convert"), Ending::Code(1));
        let (_, notes) = run_noted(&tree, &runner, &keyboard_of("fr", None));
        for line in notes {
            assert!(!line.contains(LEAK) && !line.contains("fr-pc"), "{line}");
        }
    }

    // The time zone and the computer name.

    #[test]
    fn a_time_zone_is_set_and_recorded() {
        let tree = shipped_tree();
        let runner = system();
        run(&tree, &runner, &timezone_of("Europe/Paris")).unwrap();
        assert_eq!(
            changes(&runner),
            [call(
                Program::Timedatectl,
                &["set-timezone", "Europe/Paris"]
            )]
        );
        assert!(listings_come_first(&runner));
        assert_eq!(applied(&tree), [Step::Timezone]);
    }

    #[test]
    fn a_time_zone_the_system_does_not_list_is_refused_before_anything_changes() {
        let tree = shipped_tree();
        store_state(&tree, &seeded());
        let runner = system();
        let error = run(&tree, &runner, &timezone_of("Mars/Olympus")).unwrap_err();
        assert!(matches!(error, ApplyError::NotListed), "{error:?}");
        assert!(changes(&runner).is_empty());
        assert_eq!(stored(&tree), Some(seeded()));
    }

    #[test]
    fn a_computer_name_is_set_and_recorded() {
        let tree = shipped_tree();
        let runner = system();
        run(&tree, &runner, &hostname_of("ws001")).unwrap();
        assert_eq!(
            runner.calls(),
            [call(Program::Hostnamectl, &["set-hostname", "ws001"])]
        );
        assert_eq!(applied(&tree), [Step::Hostname]);
    }

    // The time limits the protocol documents.

    #[test]
    fn a_setting_never_takes_longer_than_the_time_limit_the_protocol_documents() {
        // The rows of the "Time limits" table of `docs/wire-protocol.md`.
        let documented = [
            (language_of("fr_FR.UTF-8"), "`apply` of a `language`"),
            (keyboard_of("fr", Some("oss")), "`apply` of a `keyboard`"),
            (timezone_of("Europe/Paris"), "`apply` of a `timezone`"),
            (hostname_of("ws001"), "`apply` of a `hostname`"),
        ];
        for (setting, row) in documented {
            let seconds = crate::protocol_doc::seconds(row);
            let tree = shipped_tree();
            let runner = system();
            run(&tree, &runner, &setting).unwrap();
            // A failure ends the work earlier, so the complete run is the
            // longest one.
            let limits: Duration = runner.calls().iter().map(Call::time_limit).sum();
            assert!(
                limits + crate::protocol_doc::MARGIN <= Duration::from_secs(seconds),
                "{setting:?}: the programs may take {limits:?}"
            );
        }
    }

    // Failures and retries.

    /// A setting, the program whose failure a test provokes (`program` called
    /// with `verb` as its first argument) and the texts of the setting that no
    /// error may repeat.
    struct Case {
        setting: Apply,
        program: Program,
        verb: Option<&'static str>,
        values: &'static [&'static str],
    }

    /// Every program that changes the system, once, with the setting that runs
    /// it.
    fn cases() -> Vec<Case> {
        vec![
            Case {
                setting: language_of("fr_FR.UTF-8"),
                program: Program::LocaleGen,
                verb: None,
                values: &["fr_FR"],
            },
            Case {
                setting: language_of("fr_FR.UTF-8"),
                program: Program::Localectl,
                verb: Some("set-locale"),
                values: &["fr_FR"],
            },
            Case {
                setting: keyboard_of("fr", Some("oss")),
                program: Program::Localectl,
                verb: Some("set-x11-keymap"),
                values: &["oss"],
            },
            Case {
                setting: keyboard_of("fr", Some("oss")),
                program: Program::Systemctl,
                verb: Some("start"),
                values: &["oss"],
            },
            Case {
                setting: timezone_of("Europe/Paris"),
                program: Program::Timedatectl,
                verb: Some("set-timezone"),
                values: &["Europe", "Paris"],
            },
            Case {
                setting: hostname_of("zebra-77"),
                program: Program::Hostnamectl,
                verb: Some("set-hostname"),
                values: &["zebra"],
            },
        ]
    }

    #[test]
    fn a_program_that_fails_records_nothing_and_the_setting_can_be_sent_again() {
        for case in cases() {
            for ending in [Ending::Code(1), Ending::TimedOut] {
                let tree = shipped_tree();
                store_state(&tree, &seeded());
                let runner = failing(case.program, case.verb, ending);
                let error = run(&tree, &runner, &case.setting).unwrap_err();
                let as_expected = match ending {
                    Ending::Code(code) => matches!(
                        &error,
                        ApplyError::ProgramFailed { program, code: found }
                            if *program == case.program && *found == code
                    ),
                    Ending::TimedOut => matches!(
                        &error,
                        ApplyError::Process(ProcessError::TimedOut { program })
                            if *program == case.program
                    ),
                };
                assert!(as_expected, "{:?} {ending:?}: {error:?}", case.program);
                assert_eq!(
                    stored(&tree),
                    Some(seeded()),
                    "{:?} {ending:?}",
                    case.program
                );

                let retry = system();
                run(&tree, &retry, &case.setting).unwrap();
                assert!(
                    stored(&tree)
                        .unwrap()
                        .applied()
                        .contains(&step_of(&case.setting)),
                    "{:?}",
                    case.program
                );
            }
        }
    }

    #[test]
    fn a_listing_that_fails_stops_before_any_change() {
        let tree = shipped_tree();
        let runner = failing(
            Program::Timedatectl,
            Some("list-timezones"),
            Ending::Code(1),
        );
        let error = run(&tree, &runner, &timezone_of("Europe/Paris")).unwrap_err();
        assert!(
            matches!(
                error,
                ApplyError::Catalog(CatalogError::ProgramFailed {
                    program: Program::Timedatectl,
                    code: 1
                })
            ),
            "{error:?}"
        );
        assert!(changes(&runner).is_empty());
        assert_eq!(stored(&tree), None);
    }

    #[test]
    fn an_error_never_repeats_a_value_of_the_request_or_the_output_of_a_program() {
        for case in cases() {
            for ending in [Ending::Code(1), Ending::TimedOut] {
                let tree = shipped_tree();
                let runner = failing(case.program, case.verb, ending);
                let error = run(&tree, &runner, &case.setting).unwrap_err();
                for text in [error.to_string(), format!("{error:?}")] {
                    assert!(!text.contains(LEAK), "{text}");
                    for value in case.values {
                        assert!(!text.contains(*value), "{text}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_refusal_never_repeats_the_value_it_refused() {
        let tree = shipped_tree();
        let refused = [
            (language_of("zz_ZZ.UTF-8"), "zz_ZZ"),
            (keyboard_of("qq", None), "qq"),
            (keyboard_of("fr", Some("zzzvariant")), "zzzvariant"),
            (timezone_of("Mars/Olympus"), "Olympus"),
        ];
        for (setting, value) in refused {
            let runner = system();
            let error = run(&tree, &runner, &setting).unwrap_err();
            assert!(matches!(error, ApplyError::NotListed), "{error:?}");
            assert!(!error.to_string().contains(value), "{value}");
        }
    }

    // The phase, the lock and repeats.

    #[test]
    fn a_phase_that_does_not_allow_apply_is_refused_before_any_program_runs() {
        for phase in [Phase::PendingPassword, Phase::AccountReady, Phase::Done] {
            for setting in [
                language_of("fr_FR.UTF-8"),
                keyboard_of("fr", None),
                timezone_of("UTC"),
                hostname_of("ws001"),
            ] {
                let tree = shipped_tree();
                store_state(&tree, &state_in(phase));
                let runner = system();
                let error = run(&tree, &runner, &setting).unwrap_err();
                assert!(
                    matches!(
                        error,
                        ApplyError::Transition(TransitionError::WrongPhase {
                            op: Op::Apply,
                            phase: found
                        }) if found == phase
                    ),
                    "{phase:?}: {error:?}"
                );
                assert!(runner.calls().is_empty(), "{phase:?}");
                assert_eq!(stored(&tree), Some(state_in(phase)));
                assert_eq!(locale_gen_text(&tree), LOCALE_GEN_SHIPPED);
            }
        }
    }

    #[test]
    fn a_state_lock_held_elsewhere_refuses_the_setting_before_any_program_runs() {
        let tree = shipped_tree();
        let holder = tree.open_store();
        let held = holder.lock().unwrap();
        let runner = system();
        let setting = hostname_of("ws001");
        let error = run(&tree, &runner, &setting).unwrap_err();
        assert!(
            matches!(error, ApplyError::Store(StoreError::Busy)),
            "{error:?}"
        );
        assert!(runner.calls().is_empty());
        assert_eq!(stored(&tree), None);

        drop(held);
        run(&tree, &runner, &setting).unwrap();
        assert_eq!(applied(&tree), [Step::Hostname]);
    }

    #[test]
    fn the_same_setting_twice_succeeds_twice_and_the_step_is_recorded_once() {
        let tree = shipped_tree();
        let runner = system();
        let setting = timezone_of("Europe/Paris");
        run(&tree, &runner, &setting).unwrap();
        let once = stored(&tree);
        run(&tree, &runner, &setting).unwrap();
        assert_eq!(stored(&tree), once);
        assert_eq!(applied(&tree), [Step::Timezone]);
        assert_eq!(changes(&runner).len(), 2);
    }

    #[test]
    fn another_value_of_the_same_step_is_applied_too() {
        let tree = shipped_tree();
        let runner = system();
        run(&tree, &runner, &language_of("fr_FR.UTF-8")).unwrap();
        run(&tree, &runner, &language_of("en_US.UTF-8")).unwrap();
        assert_eq!(applied(&tree), [Step::Language]);
        let last = changes(&runner).pop().unwrap();
        assert_eq!(
            last,
            call(Program::Localectl, &["set-locale", "LANG=en_US.UTF-8"])
        );
        assert_eq!(
            locale_gen_text(&tree),
            LOCALE_GEN_SHIPPED
                .replacen("#fr_FR.UTF-8 UTF-8  \n", "fr_FR.UTF-8 UTF-8\n", 1)
                .replacen("#en_US.UTF-8 UTF-8  \n", "en_US.UTF-8 UTF-8\n", 1)
        );
    }

    #[test]
    fn steps_recorded_before_are_kept() {
        let tree = shipped_tree();
        store_state(&tree, &seeded());
        let runner = system();
        run(&tree, &runner, &hostname_of("ws001")).unwrap();
        assert_eq!(applied(&tree), [Step::Hostname, Step::Passphrase]);
    }

    #[test]
    fn a_keyboard_after_the_passphrase_records_the_keyboard_and_drops_the_passphrase() {
        let tree = shipped_tree();
        store_state(&tree, &seeded().apply_step(Step::Hostname).unwrap());
        let runner = system();
        run(&tree, &runner, &keyboard_of("fr", None)).unwrap();
        assert_eq!(applied(&tree), [Step::Keyboard, Step::Hostname]);
        // The keyboard rebuilds nothing: it runs the programs and has the time
        // limit it has when no passphrase was set.
        let plain_tree = shipped_tree();
        let plain = system();
        run(&plain_tree, &plain, &keyboard_of("fr", None)).unwrap();
        assert_eq!(runner.calls(), plain.calls());
        let limits =
            |runner: &FakeRunner| -> Duration { runner.calls().iter().map(Call::time_limit).sum() };
        assert_eq!(limits(&runner), limits(&plain));
    }
}

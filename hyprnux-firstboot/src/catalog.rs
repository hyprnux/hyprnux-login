//! The lists the wizard offers for its questions: languages, time zones,
//! keyboard layouts and the variants of one layout.
//!
//! Each list is built from bytes the system gives, a file or the output of a
//! program of the closed set, by a pure function that keeps the lines whose
//! value passes the rule of the field it feeds and drops the others without a
//! word; the layouts `localectl` lists and refuses to set are dropped too. A
//! list is sorted by id, holds each id once and is never cut: more than
//! [`MAX_ITEMS`] choices is an error. The descriptions of layouts and variants
//! come from the keyboard rules file; a choice that file does not describe is
//! named by its id, so a layout or a variant always has a name. A time zone
//! carries the offset from UTC in force when the list is built, daylight
//! saving time included, when the time zone database gives one, and its
//! country when the database's `zone.tab` names one (see [`zoneinfo`]).

use std::collections::btree_map::Entry;
use std::collections::BTreeMap;
use std::time::Duration;

use crate::collect::Env;
use crate::error::CatalogError;
use crate::process::{Call, Output, Program};
use crate::rootfs;
use crate::validate::{is_bidi_control, LayoutName, LocaleName, ValueError, VariantName, ZoneName};
use crate::wire::CatalogKind;
use crate::zoneinfo;

/// The most items one catalog holds; the wire contract caps a list at this.
pub const MAX_ITEMS: usize = 2048;
/// The most lines read from one source, in lines. Lines that break their rule
/// are dropped later, so this bounds the work and not the list.
const MAX_LINES: usize = MAX_ITEMS * 4;
/// How long a listing program may run.
const LIST_TIMEOUT: Duration = Duration::from_secs(10);
/// The most bytes read from the locale list or from the keyboard rules.
const FILE_MAX_BYTES: u64 = 1024 * 1024;
/// The longest description kept from the keyboard rules, in bytes.
const DESCRIPTION_MAX_BYTES: usize = 128;
/// The most descriptions kept from the keyboard rules, layouts and variants
/// together; the entries after them are ignored.
const DESCRIPTIONS_MAX_ENTRIES: usize = 4096;
/// The exit code of a program that answered.
const EXIT_OK: i32 = 0;
/// The exit code `localectl` ends with when it has no variant to list for a
/// layout, with nothing on its standard output.
const EXIT_NO_VARIANTS: i32 = 1;
/// The charmap of the locales the wizard offers.
const UTF8_CHARMAP: &str = "UTF-8";
/// The suffix a locale name carries once its charmap is part of it.
const LOCALE_SUFFIX: &str = ".UTF-8";
/// The argument of `localectl` that lists the keyboard layouts.
const LIST_LAYOUTS: &str = "list-x11-keymap-layouts";
/// The argument of `localectl` that lists the variants of the layout given
/// after it.
const LIST_VARIANTS: &str = "list-x11-keymap-variants";
/// The layouts `localectl list-x11-keymap-layouts` lists and
/// `localectl set-x11-keymap` refuses ("Specified keymap cannot be compiled"):
/// `custom` stands for a keymap the user writes, and no file gives it one.
/// They are not offered, so the wizard never asks for a keyboard the system
/// would not set.
const UNSETTABLE_LAYOUTS: [&str; 1] = ["custom"];
/// The argument of `timedatectl` that lists the time zones.
const LIST_ZONES: &str = "list-timezones";

/// One choice of a catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// The value the choice stands for. It obeys the rule of the field it
    /// feeds.
    pub id: String,
    /// The system's English description. It is `Some` for a layout and a
    /// variant, and `None` for a language and a time zone.
    pub name: Option<String>,
    /// The offset from UTC in force when the list was built, daylight saving
    /// time included, in seconds east of it: `Some` for a time zone whose
    /// file in the time zone database gives one, `None` for the other zones
    /// and for every other list.
    pub utc_offset: Option<i32>,
    /// The ISO 3166 code of the zone's country, two capital letters: `Some`
    /// for a time zone the database's `zone.tab` lists, `None` for the other
    /// zones (`UTC`, `Etc/...`, the old names) and for every other list.
    pub country: Option<String>,
}

/// Builds the list `kind` asks for, sorted by `id`, each `id` once.
///
/// Asking the variants of a layout the system does not list is
/// [`CatalogError::UnknownLayout`], and the program that lists variants is not
/// run.
pub fn catalog(env: &Env<'_>, kind: &CatalogKind) -> Result<Vec<Item>, CatalogError> {
    catalog_at(env, kind, zoneinfo::now())
}

/// [`catalog`] with the time zones' offsets in force at `at`, in seconds
/// since the epoch.
fn catalog_at(env: &Env<'_>, kind: &CatalogKind, at: i64) -> Result<Vec<Item>, CatalogError> {
    match kind {
        CatalogKind::Languages => languages(env),
        CatalogKind::Layouts => layouts(env),
        CatalogKind::Variants { layout } => variants(env, layout),
        CatalogKind::Zones => zones(env, at),
    }
}

/// The UTF-8 locales the C library can generate.
fn languages(env: &Env<'_>) -> Result<Vec<Item>, CatalogError> {
    let text = rootfs::read_text(&env.paths.supported_locales, FILE_MAX_BYTES)?;
    let locales = parse_languages(text.as_bytes())?;
    Ok(locales
        .iter()
        .map(|locale| plain_item(locale.as_str()))
        .collect())
}

/// The time zones of the system, each with the offset from UTC in force at
/// `at` when its file in the time zone database gives one, and its country
/// when the database's `zone.tab` names one.
fn zones(env: &Env<'_>, at: i64) -> Result<Vec<Item>, CatalogError> {
    let output = run_to_success(env, &listing_call(Program::Timedatectl, LIST_ZONES))?;
    let zones = parse_zones(&output.stdout)?;
    let countries = zoneinfo::countries(&env.paths.zoneinfo);
    Ok(zones
        .iter()
        .map(|zone| Item {
            id: zone.as_str().to_owned(),
            name: None,
            utc_offset: zoneinfo::offset_at(&env.paths.zoneinfo, zone, at),
            country: countries.get(zone.as_str()).cloned(),
        })
        .collect())
}

/// The keyboard layouts of the system, each with its description.
fn layouts(env: &Env<'_>) -> Result<Vec<Item>, CatalogError> {
    let listed = listed_layouts(env)?;
    let descriptions = read_descriptions(env);
    Ok(listed
        .iter()
        .map(|layout| Item {
            id: layout.as_str().to_owned(),
            name: Some(descriptions.layout_name(layout)),
            utc_offset: None,
            country: None,
        })
        .collect())
}

/// The variants of `layout`, each with its description. A layout the system
/// does not list is refused before the variants are asked for.
fn variants(env: &Env<'_>, layout: &LayoutName) -> Result<Vec<Item>, CatalogError> {
    if !listed_layouts(env)?.contains(layout) {
        return Err(CatalogError::UnknownLayout);
    }
    let call = listing_call(Program::Localectl, LIST_VARIANTS).arg(layout.as_str());
    let output = env.runner.run(&call)?;
    let listed = match output.code {
        EXIT_OK => parse_variants(&output.stdout)?,
        // A layout without variants is answered with this code and no output:
        // that is an empty list. The layout is known to exist at this point.
        EXIT_NO_VARIANTS if output.stdout.is_empty() => Vec::new(),
        code => {
            return Err(CatalogError::ProgramFailed {
                program: call.program(),
                code,
            })
        }
    };
    let descriptions = read_descriptions(env);
    Ok(listed
        .iter()
        .map(|variant| Item {
            id: variant.as_str().to_owned(),
            name: Some(descriptions.variant_name(layout, variant)),
            utc_offset: None,
            country: None,
        })
        .collect())
}

/// The layouts `localectl` lists, sorted, each once.
fn listed_layouts(env: &Env<'_>) -> Result<Vec<LayoutName>, CatalogError> {
    let output = run_to_success(env, &listing_call(Program::Localectl, LIST_LAYOUTS))?;
    parse_layouts(&output.stdout)
}

/// An item that has no description to carry.
fn plain_item(id: &str) -> Item {
    Item {
        id: id.to_owned(),
        name: None,
        utc_offset: None,
        country: None,
    }
}

/// A call of `program` with one argument and the time limit of the listings.
fn listing_call(program: Program, argument: &str) -> Call {
    Call::new(program).arg(argument).timeout(LIST_TIMEOUT)
}

/// Runs `call`, which must end with exit code 0.
fn run_to_success(env: &Env<'_>, call: &Call) -> Result<Output, CatalogError> {
    let output = env.runner.run(call)?;
    if output.code != EXIT_OK {
        return Err(CatalogError::ProgramFailed {
            program: call.program(),
            code: output.code,
        });
    }
    Ok(output)
}

/// The descriptions of the keyboard rules file. They only decorate the lists:
/// a file that cannot be read leaves every choice named by its id.
fn read_descriptions(env: &Env<'_>) -> Descriptions {
    match rootfs::read_text(&env.paths.xkb_rules, FILE_MAX_BYTES) {
        Ok(text) => parse_rules(&text),
        // Not an error, as the line above says: the names fall back to ids.
        Err(_) => Descriptions::default(),
    }
}

/// The lines of `out`, without the final newline when there is one. A line
/// that is not valid UTF-8 cannot be a value and is left out; more than
/// [`MAX_LINES`] lines are refused.
fn text_lines(out: &[u8]) -> Result<Vec<&str>, CatalogError> {
    let body = out.strip_suffix(b"\n").unwrap_or(out);
    let mut lines = Vec::new();
    for (index, line) in body.split(|byte| *byte == b'\n').enumerate() {
        if index == MAX_LINES {
            return Err(CatalogError::TooMany { limit: MAX_LINES });
        }
        if let Ok(text) = std::str::from_utf8(line) {
            lines.push(text);
        }
    }
    Ok(lines)
}

/// The candidates that `parse` accepts.
fn accepted<T, S>(
    candidates: impl IntoIterator<Item = S>,
    parse: impl Fn(&str) -> Result<T, ValueError>,
) -> Vec<T>
where
    S: AsRef<str>,
{
    let mut values = Vec::new();
    for candidate in candidates {
        // A candidate that breaks the rule of its value is not one of the
        // system's choices: it is dropped and never reported.
        if let Ok(value) = parse(candidate.as_ref()) {
            values.push(value);
        }
    }
    values
}

/// `values` sorted by their text, each once; more than [`MAX_ITEMS`] of them
/// are refused, never cut.
fn sorted_unique<T: PartialEq>(
    mut values: Vec<T>,
    text: impl Fn(&T) -> &str,
) -> Result<Vec<T>, CatalogError> {
    values.sort_by(|left, right| text(left).cmp(text(right)));
    values.dedup();
    if values.len() > MAX_ITEMS {
        return Err(CatalogError::TooMany { limit: MAX_ITEMS });
    }
    Ok(values)
}

/// The UTF-8 locales of the C library's list: one `<name> <charmap>` per line,
/// `#` for a comment. The id of a locale is its name with the charmap suffix.
fn parse_languages(text: &[u8]) -> Result<Vec<LocaleName>, CatalogError> {
    let ids = text_lines(text)?.into_iter().filter_map(utf8_locale_id);
    sorted_unique(accepted(ids, LocaleName::parse), LocaleName::as_str)
}

/// The candidate id of the locale a line of the C library's list names, when
/// the line is a locale of the UTF-8 charmap: `aa_ER UTF-8` gives
/// `aa_ER.UTF-8`, and a name that already ends with the suffix is kept. A
/// comment, a blank line and a line of another shape give nothing.
fn utf8_locale_id(line: &str) -> Option<String> {
    if line.trim_start().starts_with('#') {
        return None;
    }
    let mut fields = line.split_whitespace();
    let (Some(name), Some(charmap), None) = (fields.next(), fields.next(), fields.next()) else {
        return None;
    };
    if charmap != UTF8_CHARMAP {
        return None;
    }
    if name.ends_with(LOCALE_SUFFIX) {
        Some(name.to_owned())
    } else {
        Some(format!("{name}{LOCALE_SUFFIX}"))
    }
}

/// The time zones of `timedatectl list-timezones`: one name per line.
fn parse_zones(out: &[u8]) -> Result<Vec<ZoneName>, CatalogError> {
    sorted_unique(
        accepted(text_lines(out)?, ZoneName::parse),
        ZoneName::as_str,
    )
}

/// The layouts of `localectl list-x11-keymap-layouts`: one name per line,
/// without the ones in [`UNSETTABLE_LAYOUTS`].
fn parse_layouts(out: &[u8]) -> Result<Vec<LayoutName>, CatalogError> {
    let mut layouts = accepted(text_lines(out)?, LayoutName::parse);
    layouts.retain(|layout| !UNSETTABLE_LAYOUTS.contains(&layout.as_str()));
    sorted_unique(layouts, LayoutName::as_str)
}

/// The variants of `localectl list-x11-keymap-variants <layout>`: one name per
/// line.
fn parse_variants(out: &[u8]) -> Result<Vec<VariantName>, CatalogError> {
    sorted_unique(
        accepted(text_lines(out)?, VariantName::parse),
        VariantName::as_str,
    )
}

/// The English descriptions the keyboard rules file gives.
#[derive(Debug, Default, PartialEq, Eq)]
struct Descriptions {
    /// By layout.
    layouts: BTreeMap<String, String>,
    /// By layout, then by variant: a variant name alone does not say which
    /// layout it belongs to.
    variants: BTreeMap<String, BTreeMap<String, String>>,
}

impl Descriptions {
    /// What `layout` is called: its description, or its id when the file has
    /// none.
    fn layout_name(&self, layout: &LayoutName) -> String {
        name_or_id(self.layouts.get(layout.as_str()), layout.as_str())
    }

    /// What `variant` of `layout` is called: its description, or its id when
    /// the file has none for that variant of that layout.
    fn variant_name(&self, layout: &LayoutName, variant: &VariantName) -> String {
        let described = self
            .variants
            .get(layout.as_str())
            .and_then(|of_layout| of_layout.get(variant.as_str()));
        name_or_id(described, variant.as_str())
    }

    /// Keeps the description of the entry `id` of `section`, whose text after
    /// the id is `rest`. It is true when something was kept; an entry that is
    /// malformed, whose description is not acceptable or whose id has one
    /// already (the first wins) keeps nothing.
    fn keep_entry(&mut self, section: Section, id: &str, rest: &str) -> bool {
        match section {
            Section::Layout => {
                let (Ok(layout), Some(text)) = (LayoutName::parse(id), described(rest)) else {
                    return false;
                };
                insert_first(
                    &mut self.layouts,
                    layout.as_str().to_owned(),
                    text.to_owned(),
                )
            }
            Section::Variant => {
                // A variant entry reads `<variant> <layout>: <description>`.
                let Some((layout, text)) = rest.split_once(':') else {
                    return false;
                };
                let (Ok(variant), Ok(layout), Some(text)) = (
                    VariantName::parse(id),
                    LayoutName::parse(layout.trim()),
                    described(text),
                ) else {
                    return false;
                };
                let of_layout = self.variants.entry(layout.as_str().to_owned()).or_default();
                insert_first(of_layout, variant.as_str().to_owned(), text.to_owned())
            }
        }
    }
}

/// The name of a choice: its description, or its id when there is none. This is
/// the one place that decides it, so a layout and a variant are named alike.
fn name_or_id(description: Option<&String>, id: &str) -> String {
    description.cloned().unwrap_or_else(|| id.to_owned())
}

/// Stores `value` under `key` unless `key` has a value; true when it stored.
fn insert_first<K: Ord, V>(map: &mut BTreeMap<K, V>, key: K, value: V) -> bool {
    match map.entry(key) {
        Entry::Vacant(slot) => {
            slot.insert(value);
            true
        }
        Entry::Occupied(_) => false,
    }
}

/// The sections of the keyboard rules file that hold descriptions. The others
/// (models, options) are not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    /// `! layout`: `<layout> <description>`.
    Layout,
    /// `! variant`: `<variant> <layout>: <description>`.
    Variant,
}

impl Section {
    /// Every section that is read.
    const ALL: [Section; 2] = [Section::Layout, Section::Variant];

    /// The word after `!` that introduces the section.
    const fn name(self) -> &'static str {
        match self {
            Section::Layout => "layout",
            Section::Variant => "variant",
        }
    }

    /// The section called `name`, if it is one that is read.
    fn from_name(name: &str) -> Option<Section> {
        Section::ALL
            .into_iter()
            .find(|section| section.name() == name)
    }
}

/// The descriptions of the keyboard rules file (`base.lst`): sections that a
/// `! <name>` line opens, each entry indented. Only the layout and the variant
/// sections are read. An entry that is not well formed, or whose description is
/// empty, longer than [`DESCRIPTION_MAX_BYTES`] or holds a control character
/// or a bidirectional control, is skipped. Reading stops once
/// [`DESCRIPTIONS_MAX_ENTRIES`] descriptions are kept.
fn parse_rules(text: &str) -> Descriptions {
    let mut found = Descriptions::default();
    let mut kept = 0;
    let mut section = None;
    for line in text.lines() {
        if let Some(heading) = line.strip_prefix('!') {
            section = Section::from_name(heading.trim());
            continue;
        }
        let Some(current) = section else {
            continue;
        };
        if kept == DESCRIPTIONS_MAX_ENTRIES {
            break;
        }
        if !line.starts_with(char::is_whitespace) {
            continue;
        }
        let Some((id, rest)) = line.trim().split_once(char::is_whitespace) else {
            continue;
        };
        if found.keep_entry(current, id, rest.trim()) {
            kept += 1;
        }
    }
    found
}

/// `text` as a description, when it is acceptable: not empty, at most
/// [`DESCRIPTION_MAX_BYTES`] bytes and no control character or bidirectional
/// control.
fn described(text: &str) -> Option<&str> {
    let text = text.trim();
    let acceptable = !text.is_empty()
        && text.len() <= DESCRIPTION_MAX_BYTES
        && !text
            .chars()
            .any(|ch| ch.is_control() || is_bidi_control(ch));
    acceptable.then_some(text)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io;
    use std::path::Path;

    use super::*;
    use crate::collect::fixtures::Tree;
    use crate::error::{FileError, ProcessError};
    use crate::process::fake::{exit, FakeRunner};

    /// What `localectl` and `timedatectl` print on a system, and what each
    /// layout's variants command answers: `(layout, exit code, output)`.
    type VariantAnswers<'a> = &'a [(&'a str, i32, &'a str)];

    /// The layouts of `localectl list-x11-keymap-layouts`, an excerpt.
    const LAYOUTS_OUTPUT: &str = "al\nbt\nby\ncustom\nfr\ngb\nlatam\nus\nza\n";

    /// The whole output of `localectl list-x11-keymap-layouts` (systemd
    /// 262.1-1): 99 layouts, `custom` among them. The file is the package's
    /// own: `tests/vectors/localectl-layouts-systemd-262.1-1`.
    fn real_layouts_output() -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/vectors/localectl-layouts-systemd-262.1-1");
        fs::read_to_string(path).unwrap()
    }

    /// The output of `localectl list-x11-keymap-variants fr`.
    const FR_VARIANTS: &str = "afnor\nazerty\nbepo\nbepo_afnor\nbepo_latin9\nbre\ndvorak\nergol\n\
ergol_iso\ngeo\nlatin9\nlatin9_nodeadkeys\nmac\nnodeadkeys\noci\noss\noss_latin9\n\
oss_nodeadkeys\nus\n";

    /// The output of `localectl list-x11-keymap-variants us`.
    const US_VARIANTS: &str = "alt-intl\naltgr-intl\nchr\ncolemak\ncolemak_dh\ncolemak_dh_iso\n\
colemak_dh_ortho\ncolemak_dh_wide\ncolemak_dh_wide_iso\ndvorak\ndvorak-alt-intl\ndvorak-classic\n\
dvorak-intl\ndvorak-l\ndvorak-mac\ndvorak-mac-iso\ndvorak-r\ndvp\neuro\nhaw\nhbs\nintl\nmac\n\
mac-iso\nnorman\nolpc2\nrus\nsymbolic\nworkman\nworkman-intl\n";

    /// The output of `localectl list-x11-keymap-variants by`.
    const BY_VARIANTS: &str = "intl\nlatin\nlegacy\nphonetic\nru\n";

    /// What the variants command answers for the layouts the tests ask about.
    /// `bt` has no variant: `localectl` exits with code 1 and prints nothing.
    const VARIANT_ANSWERS: VariantAnswers<'static> = &[
        ("fr", 0, FR_VARIANTS),
        ("us", 0, US_VARIANTS),
        ("by", 0, BY_VARIANTS),
        ("bt", 1, ""),
    ];

    /// An excerpt of the keyboard rules file: real entries of its model,
    /// layout, variant and option sections.
    const RULES: &str = "! model
  pc86            Generic 86-key PC
  pc104           Generic 104-key PC

! layout
  al              Albanian
  bt              Dzongkha
  by              Belarusian
  custom          A user-defined custom Layout
  fr              French
  gb              English (UK)
  latam           Spanish (Latin American)
  us              English (US)

! variant
  plisi           al: Albanian (Plisi)
  legacy          by: Belarusian (legacy)
  latin           by: Belarusian (Latin)
  intl            by: Belarusian (intl.)
  intl            gb: English (UK, intl., with dead keys)
  intl            us: English (US, intl., with dead keys)
  nodeadkeys      fr: French (no dead keys)
  oss             fr: French (alt.)
  oss_nodeadkeys  fr: French (alt., no dead keys)
  ergol           fr: French (Ergo\u{2011}L)
  us              fr: French (US)

! option
  grp                  Switching to another layout
  custom               Miscellaneous options
";

    /// The zones of `timedatectl list-timezones`, an excerpt.
    const ZONES_OUTPUT: &str = "Africa/Abidjan\nAfrica/Accra\nAmerica/Argentina/Buenos_Aires\n\
America/Port-au-Prince\nEtc/GMT+5\nEtc/GMT-14\nEurope/Paris\nUTC\n";

    /// Lines of the C library's locale list: real lines, plus the shapes this
    /// machine's list has none of (a comment, a blank line, an uppercase
    /// modifier, a line with a field too many or too few, a name that is
    /// already in both forms).
    const SUPPORTED_EXCERPT: &str = "# Locales the C library can generate.
aa_DJ.UTF-8 UTF-8
aa_DJ ISO-8859-1
aa_ER UTF-8
aa_ER.UTF-8 UTF-8
be_BY@latin UTF-8
C.UTF-8 UTF-8
ca_ES@euro ISO-8859-15
ca_ES@valencia UTF-8
ca_ES@Valencia UTF-8
eo UTF-8
et_EE.ISO-8859-15 ISO-8859-15

fr_FR.UTF-8 UTF-8
fr_FR ISO-8859-1
fr_FR@euro ISO-8859-15
fr_FR UTF-8 extra
malformed
sr_RS@latin UTF-8
zh_CN.GB18030 GB18030
";

    /// A runner that answers like the system the fixtures were captured on.
    fn system(layouts: &str, variants: VariantAnswers<'_>, zones: &str) -> FakeRunner {
        let layouts = layouts.to_owned();
        let zones = zones.to_owned();
        let variants: Vec<(String, i32, String)> = variants
            .iter()
            .map(|(layout, code, out)| ((*layout).to_owned(), *code, (*out).to_owned()))
            .collect();
        FakeRunner::new(move |call| {
            let args: Vec<&str> = call.args().iter().map(String::as_str).collect();
            match (call.program(), args.as_slice()) {
                (Program::Localectl, ["list-x11-keymap-layouts"]) => exit(0, &layouts),
                (Program::Localectl, ["list-x11-keymap-variants", layout]) => {
                    let Some((_, code, out)) = variants.iter().find(|entry| entry.0 == *layout)
                    else {
                        panic!("the engine asked for variants the test has none for: {call:?}");
                    };
                    exit(*code, out)
                }
                (Program::Timedatectl, ["list-timezones"]) => exit(0, &zones),
                _ => panic!("the engine made a call the test did not expect: {call:?}"),
            }
        })
    }

    /// The system the fixtures were captured on.
    fn real_system() -> FakeRunner {
        system(LAYOUTS_OUTPUT, VARIANT_ANSWERS, ZONES_OUTPUT)
    }

    /// A runner for the tests of a list that runs no program.
    fn no_program() -> FakeRunner {
        FakeRunner::new(|call| panic!("the list needs no program: {call:?}"))
    }

    /// The call the engine makes to list with `args`.
    fn call(program: Program, args: &[&str]) -> Call {
        let mut call = Call::new(program).timeout(LIST_TIMEOUT);
        for arg in args {
            call = call.arg(*arg);
        }
        call
    }

    /// Writes `text` to `path`, creating its directories.
    fn put(tree: &Tree, path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        tree.write_file(path, text, 0o644);
    }

    /// A tree that has the rules excerpt and the locale excerpt.
    fn full_tree() -> Tree {
        let tree = Tree::new();
        put(&tree, &tree.paths.xkb_rules, RULES);
        put(&tree, &tree.paths.supported_locales, SUPPORTED_EXCERPT);
        tree
    }

    fn layout(text: &str) -> LayoutName {
        LayoutName::parse(text).unwrap()
    }

    fn variants_of(text: &str) -> CatalogKind {
        CatalogKind::Variants {
            layout: layout(text),
        }
    }

    fn ids(items: &[Item]) -> Vec<&str> {
        items.iter().map(|item| item.id.as_str()).collect()
    }

    /// The `(id, name)` pairs of a list whose items all have a name.
    fn named(items: &[Item]) -> Vec<(&str, &str)> {
        items
            .iter()
            .map(|item| (item.id.as_str(), item.name.as_deref().unwrap()))
            .collect()
    }

    /// The name of the item `id`.
    fn name_of<'a>(items: &'a [Item], id: &str) -> &'a str {
        named(items)
            .into_iter()
            .find(|(candidate, _)| *candidate == id)
            .unwrap()
            .1
    }

    fn list(
        runner: &FakeRunner,
        tree: &Tree,
        kind: &CatalogKind,
    ) -> Result<Vec<Item>, CatalogError> {
        catalog_at(&tree.env(runner), kind, JULY)
    }

    /// 2026-07-15 at 12:00 UTC: summer in the north, winter in the south.
    const JULY: i64 = 1_784_116_800;

    // ---- languages

    #[test]
    fn languages_keep_the_utf8_locales_with_the_charmap_suffix_in_id_order() {
        let tree = full_tree();
        let items = list(&no_program(), &tree, &CatalogKind::Languages).unwrap();
        assert_eq!(
            ids(&items),
            [
                "aa_DJ.UTF-8",
                "aa_ER.UTF-8",
                "be_BY@latin.UTF-8",
                "ca_ES@valencia.UTF-8",
                "eo.UTF-8",
                "fr_FR.UTF-8",
                "sr_RS@latin.UTF-8",
            ]
        );
    }

    #[test]
    fn a_language_has_no_description() {
        let tree = full_tree();
        let items = list(&no_program(), &tree, &CatalogKind::Languages).unwrap();
        assert!(items.iter().all(|item| item.name.is_none()));
    }

    #[test]
    fn a_locale_in_both_of_its_forms_is_listed_once() {
        let locales = parse_languages(b"aa_ER UTF-8\naa_ER.UTF-8 UTF-8\naa_ER UTF-8\n").unwrap();
        assert_eq!(locales, [LocaleName::parse("aa_ER.UTF-8").unwrap()]);
    }

    #[test]
    fn a_locale_that_breaks_the_rule_is_dropped_and_never_an_error() {
        let text = "C UTF-8\nC.UTF-8 UTF-8\nPOSIX UTF-8\nPOSIX.UTF-8 UTF-8\n\
ca_ES@Valencia UTF-8\nfr_FR.UTF-8@euro UTF-8\nfr_FR.ISO-8859-1 UTF-8\nf UTF-8\nFR_FR UTF-8\n\
../etc UTF-8\nfr_FR\\x UTF-8\nfr_FR UTF-8\n";
        let locales = parse_languages(text.as_bytes()).unwrap();
        assert_eq!(locales, [LocaleName::parse("fr_FR.UTF-8").unwrap()]);
    }

    #[test]
    fn a_locale_name_that_is_too_long_is_dropped() {
        let long = format!("fr_FR@{} UTF-8\nfr_FR UTF-8\n", "a".repeat(40));
        let locales = parse_languages(long.as_bytes()).unwrap();
        assert_eq!(locales, [LocaleName::parse("fr_FR.UTF-8").unwrap()]);
    }

    #[test]
    fn a_comment_a_blank_line_and_a_line_of_the_wrong_shape_are_skipped() {
        let text =
            "# fr_FR UTF-8\n   # fr_FR UTF-8\n#fr_FR UTF-8\n\n   \nfr_FR\nfr_FR UTF-8 UTF-8\n\
fr_FR UTF-8\n";
        let locales = parse_languages(text.as_bytes()).unwrap();
        assert_eq!(locales, [LocaleName::parse("fr_FR.UTF-8").unwrap()]);
    }

    #[test]
    fn only_the_utf8_charmap_is_kept() {
        let text = "fr_FR utf8\nfr_FR UTF8\nfr_FR utf-8\nfr_FR ISO-8859-1\nfr_FR UTF-8 \n";
        let locales = parse_languages(text.as_bytes()).unwrap();
        assert_eq!(locales, [LocaleName::parse("fr_FR.UTF-8").unwrap()]);
    }

    #[test]
    fn a_missing_locale_list_is_an_error_naming_the_path() {
        let tree = Tree::new();
        match list(&no_program(), &tree, &CatalogKind::Languages).unwrap_err() {
            CatalogError::File(FileError::Io { path, source }) => {
                assert_eq!(path, tree.paths.supported_locales);
                assert_eq!(source.kind(), io::ErrorKind::NotFound);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_locale_list_over_the_size_limit_is_refused() {
        let tree = Tree::new();
        let limit = usize::try_from(FILE_MAX_BYTES).unwrap();
        put(&tree, &tree.paths.supported_locales, &" ".repeat(limit));
        assert!(list(&no_program(), &tree, &CatalogKind::Languages)
            .unwrap()
            .is_empty());
        put(&tree, &tree.paths.supported_locales, &" ".repeat(limit + 1));
        match list(&no_program(), &tree, &CatalogKind::Languages).unwrap_err() {
            CatalogError::File(FileError::TooLarge { limit, .. }) => {
                assert_eq!(limit, FILE_MAX_BYTES);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_locale_list_that_is_not_text_is_refused() {
        let tree = Tree::new();
        fs::create_dir_all(tree.paths.supported_locales.parent().unwrap()).unwrap();
        fs::write(&tree.paths.supported_locales, b"fr_FR UTF-8\n\xff\xfe\n").unwrap();
        assert!(matches!(
            list(&no_program(), &tree, &CatalogKind::Languages).unwrap_err(),
            CatalogError::File(FileError::NotUtf8 { .. })
        ));
    }

    #[test]
    fn a_locale_list_with_more_lines_than_the_limit_is_refused() {
        let at_limit = "#\n".repeat(MAX_LINES);
        assert!(parse_languages(at_limit.as_bytes()).unwrap().is_empty());
        let over = "#\n".repeat(MAX_LINES + 1);
        assert!(matches!(
            parse_languages(over.as_bytes()).unwrap_err(),
            CatalogError::TooMany { limit: MAX_LINES }
        ));
    }

    // ---- time zones

    #[test]
    fn the_zones_of_the_system_pass_through_intact() {
        let tree = Tree::new();
        let items = list(&real_system(), &tree, &CatalogKind::Zones).unwrap();
        assert_eq!(
            ids(&items),
            [
                "Africa/Abidjan",
                "Africa/Accra",
                "America/Argentina/Buenos_Aires",
                "America/Port-au-Prince",
                "Etc/GMT+5",
                "Etc/GMT-14",
                "Europe/Paris",
                "UTC",
            ]
        );
        assert!(items.iter().all(|item| item.name.is_none()));
        // The tree has no time zone database: no zone has an offset or a
        // country.
        assert!(items.iter().all(|item| item.utc_offset.is_none()));
        assert!(items.iter().all(|item| item.country.is_none()));
    }

    /// Writes the time zone database's file of `zone`, whose footer is `tz`.
    fn put_zone(tree: &Tree, zone: &str, tz: &str) {
        let path = tree.paths.zoneinfo.join(zone);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, crate::zoneinfo::test_file(tz)).unwrap();
    }

    #[test]
    fn each_zone_carries_the_offset_in_force_its_file_gives() {
        let tree = Tree::new();
        // In July Paris is on summer time, Buenos Aires has none.
        put_zone(&tree, "Europe/Paris", "CET-1CEST,M3.5.0,M10.5.0/3");
        put_zone(&tree, "America/Argentina/Buenos_Aires", "<-03>3");
        put_zone(&tree, "Etc/GMT-14", "<+14>-14");
        put_zone(&tree, "UTC", "UTC0");
        // A footer with no offset, a file that is not TZif, a folder.
        put_zone(&tree, "Africa/Abidjan", "");
        fs::write(tree.paths.zoneinfo.join("Africa/Accra"), "GMT0\n").unwrap();
        fs::create_dir_all(tree.paths.zoneinfo.join("Etc/GMT+5")).unwrap();
        let items = list(&real_system(), &tree, &CatalogKind::Zones).unwrap();
        let offsets: Vec<(&str, Option<i32>)> = items
            .iter()
            .map(|item| (item.id.as_str(), item.utc_offset))
            .collect();
        assert_eq!(
            offsets,
            [
                ("Africa/Abidjan", None),
                ("Africa/Accra", None),
                ("America/Argentina/Buenos_Aires", Some(-3 * 3600)),
                ("America/Port-au-Prince", None),
                ("Etc/GMT+5", None),
                ("Etc/GMT-14", Some(14 * 3600)),
                ("Europe/Paris", Some(7200)),
                ("UTC", Some(0)),
            ]
        );
    }

    #[test]
    fn each_zone_carries_the_country_zone_tab_names() {
        let tree = Tree::new();
        fs::create_dir_all(&tree.paths.zoneinfo).unwrap();
        fs::write(
            tree.paths.zoneinfo.join("zone.tab"),
            "# comment\n\
             FR\t+4852+00220\tEurope/Paris\n\
             AR\t-3436-05827\tAmerica/Argentina/Buenos_Aires\tBuenos Aires (BA, CF)\n\
             CI\t+0519-00402\tAfrica/Abidjan\n\
             JP\t+353916+1394441\tAsia/Tokyo\n",
        )
        .unwrap();
        let items = list(&real_system(), &tree, &CatalogKind::Zones).unwrap();
        let countries: Vec<(&str, Option<&str>)> = items
            .iter()
            .map(|item| (item.id.as_str(), item.country.as_deref()))
            .collect();
        // A zone zone.tab does not list (UTC, Etc/..., one this file lacks)
        // has none; a zone.tab line whose zone the system does not list
        // (Asia/Tokyo) adds nothing.
        assert_eq!(
            countries,
            [
                ("Africa/Abidjan", Some("CI")),
                ("Africa/Accra", None),
                ("America/Argentina/Buenos_Aires", Some("AR")),
                ("America/Port-au-Prince", None),
                ("Etc/GMT+5", None),
                ("Etc/GMT-14", None),
                ("Europe/Paris", Some("FR")),
                ("UTC", None),
            ]
        );
    }

    #[test]
    fn the_other_lists_carry_no_offset_or_country() {
        let tree = full_tree();
        let runner = real_system();
        for kind in [
            CatalogKind::Languages,
            CatalogKind::Layouts,
            variants_of("fr"),
        ] {
            let items = list(&runner, &tree, &kind).unwrap();
            assert!(!items.is_empty(), "{kind:?}");
            assert!(
                items.iter().all(|item| item.utc_offset.is_none()),
                "{kind:?}"
            );
            assert!(items.iter().all(|item| item.country.is_none()), "{kind:?}");
        }
    }

    #[test]
    fn the_zones_program_runs_once_with_its_argument_and_the_time_limit() {
        let tree = Tree::new();
        let runner = real_system();
        list(&runner, &tree, &CatalogKind::Zones).unwrap();
        assert_eq!(
            runner.calls(),
            [call(Program::Timedatectl, &["list-timezones"])]
        );
    }

    #[test]
    fn a_zone_that_breaks_the_rule_is_dropped() {
        let text = "Europe/Paris\n../etc/passwd\nEurope/Pa ris\n\n/\na/b/c/d\n-x\nEurope//Paris\n\
Europe/Paris\r\n.\n..\nEurope\\Paris\nEurope/Pàris\n\u{0}\nUTC\n";
        let zones = parse_zones(text.as_bytes()).unwrap();
        assert_eq!(
            zones,
            [
                ZoneName::parse("Europe/Paris").unwrap(),
                ZoneName::parse("UTC").unwrap()
            ]
        );
    }

    #[test]
    fn a_line_that_is_not_text_is_dropped() {
        let zones = parse_zones(b"Europe/Paris\n\xff\xfeEurope\nUTC\n\xc3\n").unwrap();
        assert_eq!(
            zones,
            [
                ZoneName::parse("Europe/Paris").unwrap(),
                ZoneName::parse("UTC").unwrap()
            ]
        );
    }

    #[test]
    fn a_list_is_sorted_by_id_and_holds_each_id_once() {
        let zones = parse_zones(b"UTC\nEurope/Paris\nAfrica/Accra\nUTC\nEurope/Paris\n").unwrap();
        let texts: Vec<&str> = zones.iter().map(ZoneName::as_str).collect();
        assert_eq!(texts, ["Africa/Accra", "Europe/Paris", "UTC"]);
    }

    #[test]
    fn the_output_may_lack_its_final_newline_and_may_be_empty() {
        assert_eq!(parse_zones(b"UTC").unwrap().len(), 1);
        assert_eq!(parse_zones(b"UTC\n").unwrap().len(), 1);
        assert!(parse_zones(b"").unwrap().is_empty());
        assert!(parse_zones(b"\n").unwrap().is_empty());
    }

    #[test]
    fn two_thousand_and_forty_eight_choices_are_listed_and_one_more_is_refused() {
        let zone_lines =
            |count: usize| -> String { (0..count).map(|index| format!("Z{index}\n")).collect() };
        let at_limit = zone_lines(MAX_ITEMS);
        assert_eq!(parse_zones(at_limit.as_bytes()).unwrap().len(), MAX_ITEMS);
        let over = zone_lines(MAX_ITEMS + 1);
        assert!(matches!(
            parse_zones(over.as_bytes()).unwrap_err(),
            CatalogError::TooMany { limit: MAX_ITEMS }
        ));
        let tree = Tree::new();
        let runner = system(LAYOUTS_OUTPUT, VARIANT_ANSWERS, &over);
        assert!(matches!(
            list(&runner, &tree, &CatalogKind::Zones).unwrap_err(),
            CatalogError::TooMany { limit: MAX_ITEMS }
        ));
    }

    #[test]
    fn the_cap_counts_the_choices_left_after_the_duplicates_are_removed() {
        let repeated = "UTC\n".repeat(MAX_LINES);
        assert_eq!(parse_zones(repeated.as_bytes()).unwrap().len(), 1);
    }

    #[test]
    fn an_output_with_more_lines_than_the_limit_is_refused_whatever_the_lines() {
        let over = "UTC\n".repeat(MAX_LINES + 1);
        assert!(matches!(
            parse_zones(over.as_bytes()).unwrap_err(),
            CatalogError::TooMany { limit: MAX_LINES }
        ));
        let junk = "\u{0}\n".repeat(MAX_LINES + 1);
        assert!(matches!(
            parse_zones(junk.as_bytes()).unwrap_err(),
            CatalogError::TooMany { limit: MAX_LINES }
        ));
    }

    #[test]
    fn a_program_that_ends_with_a_failure_code_is_an_error_naming_it() {
        let tree = Tree::new();
        let runner = FakeRunner::new(|_| exit(1, "Europe/Paris\n"));
        match list(&runner, &tree, &CatalogKind::Zones).unwrap_err() {
            CatalogError::ProgramFailed { program, code } => {
                assert_eq!(program, Program::Timedatectl);
                assert_eq!(code, 1);
            }
            other => panic!("{other:?}"),
        }
        let runner = FakeRunner::new(|_| exit(1, ""));
        match list(&runner, &tree, &CatalogKind::Layouts).unwrap_err() {
            CatalogError::ProgramFailed { program, code } => {
                assert_eq!(program, Program::Localectl);
                assert_eq!(code, 1);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_program_that_gave_no_answer_is_a_process_error() {
        let tree = Tree::new();
        let runner = FakeRunner::new(|call| {
            Err(ProcessError::TimedOut {
                program: call.program(),
            })
        });
        for kind in [CatalogKind::Zones, CatalogKind::Layouts] {
            assert!(matches!(
                list(&runner, &tree, &kind).unwrap_err(),
                CatalogError::Process(ProcessError::TimedOut { .. })
            ));
        }
    }

    // ---- layouts

    #[test]
    fn layouts_carry_the_description_of_the_rules_file() {
        let tree = full_tree();
        let items = list(&real_system(), &tree, &CatalogKind::Layouts).unwrap();
        assert_eq!(
            named(&items),
            [
                ("al", "Albanian"),
                ("bt", "Dzongkha"),
                ("by", "Belarusian"),
                ("fr", "French"),
                ("gb", "English (UK)"),
                ("latam", "Spanish (Latin American)"),
                ("us", "English (US)"),
                // The excerpt does not describe `za`.
                ("za", "za"),
            ]
        );
    }

    #[test]
    fn the_layouts_program_runs_once_with_its_argument_and_the_time_limit() {
        let tree = full_tree();
        let runner = real_system();
        list(&runner, &tree, &CatalogKind::Layouts).unwrap();
        assert_eq!(
            runner.calls(),
            [call(Program::Localectl, &["list-x11-keymap-layouts"])]
        );
    }

    #[test]
    fn a_layout_is_named_by_its_id_when_the_rules_file_cannot_be_used() {
        let expected_ids = ["al", "bt", "by", "fr", "gb", "latam", "us", "za"];
        // No rules file.
        let tree = Tree::new();
        let items = list(&real_system(), &tree, &CatalogKind::Layouts).unwrap();
        assert_eq!(named(&items), expected_ids.map(|id| (id, id)));
        // A rules file over the size limit.
        let limit = usize::try_from(FILE_MAX_BYTES).unwrap();
        put(&tree, &tree.paths.xkb_rules, &" ".repeat(limit + 1));
        let items = list(&real_system(), &tree, &CatalogKind::Layouts).unwrap();
        assert_eq!(named(&items), expected_ids.map(|id| (id, id)));
        // A rules file that is not text.
        fs::write(&tree.paths.xkb_rules, b"! layout\n  fr French\xff\n").unwrap();
        let items = list(&real_system(), &tree, &CatalogKind::Layouts).unwrap();
        assert_eq!(named(&items), expected_ids.map(|id| (id, id)));
    }

    #[test]
    fn the_layout_custom_that_localectl_lists_and_refuses_to_set_is_not_offered() {
        let tree = full_tree();
        // The rules file describes it and `localectl` lists it: neither makes
        // it a layout `set-x11-keymap` accepts.
        assert_eq!(
            parse_rules(RULES).layouts["custom"],
            "A user-defined custom Layout"
        );
        let items = list(&real_system(), &tree, &CatalogKind::Layouts).unwrap();
        assert!(!ids(&items).contains(&"custom"));
    }

    #[test]
    fn the_layouts_of_the_real_localectl_are_all_offered_but_custom() {
        let text = real_layouts_output();
        let listed: Vec<&str> = text.lines().collect();
        assert_eq!(listed.len(), 99);
        assert!(listed.contains(&"custom"));
        let tree = full_tree();
        let runner = system(&text, &[], "");
        let items = list(&runner, &tree, &CatalogKind::Layouts).unwrap();
        let offered = ids(&items);
        // The real list is sorted and has no duplicate: nothing else changes.
        let expected: Vec<&str> = listed
            .iter()
            .copied()
            .filter(|id| *id != "custom")
            .collect();
        assert_eq!(offered, expected);
        assert_eq!(offered.len(), 98);
        assert!(offered.contains(&"fr") && offered.contains(&"us"));
        assert!(!offered.contains(&"custom"));
        assert_eq!(
            runner.calls(),
            [call(Program::Localectl, &["list-x11-keymap-layouts"])]
        );
    }

    #[test]
    fn a_layout_that_breaks_the_rule_is_dropped() {
        let tree = Tree::new();
        let runner = system("fr\nUS\na-b\n\nx y\n../fr\nfr\nde\u{0}\nus\n", &[], "");
        let items = list(&runner, &tree, &CatalogKind::Layouts).unwrap();
        assert_eq!(ids(&items), ["fr", "us"]);
    }

    // ---- variants

    #[test]
    fn variants_carry_the_description_matched_on_both_the_variant_and_its_layout() {
        let tree = full_tree();
        let items = list(&real_system(), &tree, &variants_of("fr")).unwrap();
        assert_eq!(items.len(), 19);
        assert_eq!(name_of(&items, "oss"), "French (alt.)");
        assert_eq!(
            name_of(&items, "oss_nodeadkeys"),
            "French (alt., no dead keys)"
        );
        assert_eq!(name_of(&items, "nodeadkeys"), "French (no dead keys)");
        assert_eq!(name_of(&items, "us"), "French (US)");
        assert_eq!(name_of(&items, "ergol"), "French (Ergo\u{2011}L)");
        // The excerpt does not describe it.
        assert_eq!(name_of(&items, "afnor"), "afnor");
        // `intl` exists for several layouts: each one gets its own text.
        let us = list(&real_system(), &tree, &variants_of("us")).unwrap();
        assert_eq!(name_of(&us, "intl"), "English (US, intl., with dead keys)");
        let by = list(&real_system(), &tree, &variants_of("by")).unwrap();
        assert_eq!(name_of(&by, "intl"), "Belarusian (intl.)");
        // A variant `us` of the layout `fr` is not the layout `us`.
        assert_eq!(name_of(&by, "ru"), "ru");
    }

    #[test]
    fn variants_are_listed_in_id_order() {
        let tree = full_tree();
        let items = list(&real_system(), &tree, &variants_of("us")).unwrap();
        assert_eq!(items.len(), 30);
        let listed = ids(&items);
        let mut sorted = listed.clone();
        sorted.sort_unstable();
        assert_eq!(listed, sorted);
    }

    #[test]
    fn the_variants_program_runs_after_the_layouts_one_with_the_layout_as_its_argument() {
        let tree = full_tree();
        let runner = real_system();
        list(&runner, &tree, &variants_of("fr")).unwrap();
        assert_eq!(
            runner.calls(),
            [
                call(Program::Localectl, &["list-x11-keymap-layouts"]),
                call(Program::Localectl, &["list-x11-keymap-variants", "fr"]),
            ]
        );
    }

    #[test]
    fn the_variants_of_a_layout_the_system_does_not_list_are_refused_without_asking_for_them() {
        let tree = full_tree();
        let runner = real_system();
        let error = list(&runner, &tree, &variants_of("zz")).unwrap_err();
        assert!(matches!(error, CatalogError::UnknownLayout), "{error:?}");
        assert_eq!(
            runner.calls(),
            [call(Program::Localectl, &["list-x11-keymap-layouts"])]
        );
    }

    #[test]
    fn the_variants_of_custom_are_refused_although_localectl_lists_it() {
        let tree = full_tree();
        let text = real_layouts_output();
        assert!(text.lines().any(|id| id == "custom"));
        let runner = system(&text, &[], "");
        let error = list(&runner, &tree, &variants_of("custom")).unwrap_err();
        assert!(matches!(error, CatalogError::UnknownLayout), "{error:?}");
        assert_eq!(
            runner.calls(),
            [call(Program::Localectl, &["list-x11-keymap-layouts"])]
        );
    }

    /// The fixture is what `localectl` prints on the machine the tests run
    /// on. Ignored by default because it needs `localectl`; run with
    /// `cargo test -- --ignored`.
    #[test]
    #[ignore = "needs localectl"]
    #[allow(clippy::disallowed_methods)] // measures the host's own program, on purpose
    fn the_fixture_is_what_this_machines_localectl_prints() {
        let out = std::process::Command::new("localectl")
            .arg(LIST_LAYOUTS)
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            real_layouts_output()
        );
    }

    #[test]
    fn the_refusal_of_an_unknown_layout_does_not_say_which_layout_it_was() {
        let tree = full_tree();
        let error = list(&real_system(), &tree, &variants_of("zz")).unwrap_err();
        assert!(!format!("{error} {error:?}").contains("zz"));
    }

    #[test]
    fn a_layout_without_variants_answers_with_code_one_and_gives_an_empty_list() {
        let tree = full_tree();
        let runner = real_system();
        let items = list(&runner, &tree, &variants_of("bt")).unwrap();
        assert!(items.is_empty());
        assert_eq!(runner.calls().len(), 2);
    }

    #[test]
    fn code_one_with_output_and_any_other_failure_code_are_failures() {
        let tree = full_tree();
        let answers: [VariantAnswers<'static>; 3] =
            [&[("fr", 1, "oss\n")], &[("fr", 2, "")], &[("fr", 127, "")]];
        for answer in answers {
            let runner = system(LAYOUTS_OUTPUT, answer, ZONES_OUTPUT);
            match list(&runner, &tree, &variants_of("fr")).unwrap_err() {
                CatalogError::ProgramFailed { program, code } => {
                    assert_eq!(program, Program::Localectl);
                    assert_eq!(code, answer[0].1);
                }
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn a_failure_of_the_layouts_program_ends_the_variants_request_before_the_variants_are_asked() {
        let tree = full_tree();
        let runner = FakeRunner::new(|_| exit(1, ""));
        assert!(matches!(
            list(&runner, &tree, &variants_of("fr")).unwrap_err(),
            CatalogError::ProgramFailed { .. }
        ));
        assert_eq!(runner.calls().len(), 1);
    }

    #[test]
    fn a_variant_that_breaks_the_rule_is_dropped() {
        let variants =
            parse_variants(b"oss\nA b\n../x\n\nnodeadkeys\nx.y\n\xffoss\nAltGr-Intl\n").unwrap();
        let texts: Vec<&str> = variants.iter().map(VariantName::as_str).collect();
        assert_eq!(texts, ["AltGr-Intl", "nodeadkeys", "oss"]);
    }

    #[test]
    fn variants_are_named_by_their_id_when_the_rules_file_is_missing() {
        let tree = Tree::new();
        let items = list(&real_system(), &tree, &variants_of("by")).unwrap();
        assert_eq!(
            named(&items),
            [
                ("intl", "intl"),
                ("latin", "latin"),
                ("legacy", "legacy"),
                ("phonetic", "phonetic"),
                ("ru", "ru"),
            ]
        );
    }

    // ---- the time limit the protocol documents

    #[test]
    fn a_catalog_never_takes_longer_than_the_time_limit_the_protocol_documents() {
        // The slowest kind is the variants: they list the layouts first.
        let kinds = [
            CatalogKind::Languages,
            CatalogKind::Layouts,
            CatalogKind::Zones,
            variants_of("fr"),
        ];
        let seconds = crate::protocol_doc::seconds("`catalog`");
        for kind in kinds {
            let tree = full_tree();
            let runner = real_system();
            list(&runner, &tree, &kind).unwrap();
            // The languages run no program: their sum is zero.
            let limits: Duration = runner.calls().iter().map(Call::time_limit).sum();
            assert!(
                limits + crate::protocol_doc::MARGIN <= Duration::from_secs(seconds),
                "{kind:?}: the programs may take {limits:?}"
            );
        }
    }

    // ---- the rules file

    #[test]
    fn the_rules_file_gives_layout_and_variant_descriptions_and_nothing_else() {
        let rules = parse_rules(RULES);
        assert_eq!(rules.layouts.len(), 8);
        assert_eq!(rules.layouts["fr"], "French");
        // The option section has a `custom` entry that is not the layout.
        assert_eq!(rules.layouts["custom"], "A user-defined custom Layout");
        assert!(!rules.layouts.contains_key("pc104"));
        assert!(!rules.layouts.contains_key("grp"));
        assert_eq!(rules.variants.len(), 5);
        assert_eq!(
            rules.variants["gb"]["intl"],
            "English (UK, intl., with dead keys)"
        );
        assert_eq!(rules.variants["fr"].len(), 5);
    }

    #[test]
    fn a_description_that_breaks_the_rule_is_dropped() {
        let at_limit = "x".repeat(DESCRIPTION_MAX_BYTES);
        let over = "x".repeat(DESCRIPTION_MAX_BYTES + 1);
        let text = format!(
            "! layout\n  aa {at_limit}\n  bb {over}\n  cc French\u{7}\n  dd\n  ee Fren\tch\n  ff French\n\
! variant\n  gg aa: {at_limit}\n  hh aa: {over}\n  ii aa: French\u{1b}[0m\n  jj aa:\n  kk aa: ok\n"
        );
        let rules = parse_rules(&text);
        let layouts: Vec<&str> = rules.layouts.keys().map(String::as_str).collect();
        assert_eq!(layouts, ["aa", "ff"]);
        let variants: Vec<&str> = rules.variants["aa"].keys().map(String::as_str).collect();
        assert_eq!(variants, ["gg", "kk"]);
    }

    #[test]
    fn a_description_with_a_bidirectional_control_is_dropped() {
        let text = "! layout\n  aa French\u{202e}\n  bb Arabic\u{061c}\n  cc Plain\n\
! variant\n  dd aa: Mixed\u{2066}text\n  ee aa: Plain\n";
        let rules = parse_rules(text);
        let layouts: Vec<&str> = rules.layouts.keys().map(String::as_str).collect();
        assert_eq!(layouts, ["cc"]);
        let variants: Vec<&str> = rules.variants["aa"].keys().map(String::as_str).collect();
        assert_eq!(variants, ["ee"]);
    }

    #[test]
    fn a_multibyte_description_is_measured_in_bytes() {
        let sixty_four_pairs = "é".repeat(DESCRIPTION_MAX_BYTES / 2);
        let one_more = format!("{sixty_four_pairs}é");
        let text = format!("! layout\n  aa {sixty_four_pairs}\n  bb {one_more}\n");
        let rules = parse_rules(&text);
        assert!(rules.layouts.contains_key("aa"));
        assert!(!rules.layouts.contains_key("bb"));
    }

    #[test]
    fn a_line_that_is_not_an_entry_is_skipped() {
        let text = "preamble\n  early French\n! layout\nfr French\n  \n  fr\n  FR French\n  \
fr: French\n  ok French\n! variant\n  oss fr French\n  oss fr: \n  .. fr: French\n  \
good fr: French (alt.)\n!\n  after fr: Lost\n! unknown\n  later fr: Lost\n";
        let rules = parse_rules(text);
        let layouts: Vec<&str> = rules.layouts.keys().map(String::as_str).collect();
        assert_eq!(layouts, ["ok"]);
        let variants: Vec<(&str, &str)> = rules
            .variants
            .iter()
            .flat_map(|(layout, of_layout)| {
                of_layout
                    .keys()
                    .map(move |variant| (layout.as_str(), variant.as_str()))
            })
            .collect();
        assert_eq!(variants, [("fr", "good")]);
    }

    #[test]
    fn the_first_description_of_an_id_wins() {
        let text =
            "! layout\n  fr French\n  fr Francais\n! variant\n  oss fr: One\n  oss fr: Two\n";
        let rules = parse_rules(text);
        assert_eq!(rules.layouts["fr"], "French");
        assert_eq!(rules.variants["fr"]["oss"], "One");
    }

    #[test]
    fn descriptions_past_the_limit_are_ignored() {
        let mut text = String::from("! layout\n");
        for index in 0..DESCRIPTIONS_MAX_ENTRIES + 10 {
            text.push_str(&format!("  l{index} Layout {index}\n"));
        }
        let rules = parse_rules(&text);
        assert_eq!(rules.layouts.len(), DESCRIPTIONS_MAX_ENTRIES);
        assert!(rules.layouts.contains_key("l0"));
        assert!(!rules
            .layouts
            .contains_key(&format!("l{DESCRIPTIONS_MAX_ENTRIES}")));
    }

    #[test]
    fn layouts_and_variants_share_the_limit_on_descriptions() {
        let mut text = String::from("! layout\n");
        for index in 0..DESCRIPTIONS_MAX_ENTRIES - 1 {
            text.push_str(&format!("  l{index} Layout {index}\n"));
        }
        text.push_str("! variant\n  one aa: One\n  two aa: Two\n");
        let rules = parse_rules(&text);
        assert_eq!(rules.variants["aa"].len(), 1);
        assert_eq!(rules.variants["aa"]["one"], "One");
    }

    #[test]
    fn a_name_comes_from_one_rule_for_layouts_and_variants() {
        let rules = parse_rules(RULES);
        assert_eq!(rules.layout_name(&layout("fr")), "French");
        assert_eq!(rules.layout_name(&layout("zz")), "zz");
        let oss = VariantName::parse("oss").unwrap();
        assert_eq!(rules.variant_name(&layout("fr"), &oss), "French (alt.)");
        assert_eq!(rules.variant_name(&layout("us"), &oss), "oss");
        assert_eq!(rules.variant_name(&layout("zz"), &oss), "oss");
    }

    // ---- arbitrary input

    /// Pieces that junk lines are made of: separators, controls, path
    /// traversal, shapes close to a valid value and non-ASCII text.
    const JUNK_PIECES: &[&str] = &[
        "",
        " ",
        "\t",
        "\r",
        "\u{0}",
        "\u{7}",
        "\u{7f}",
        "\u{9b}",
        "\u{202e}",
        "../",
        "..",
        "/",
        ".",
        "-",
        "_",
        "+",
        "@",
        "#",
        "!",
        ":",
        "UTF-8",
        ".UTF-8",
        "@latin",
        "fr",
        "FR",
        "fr_FR",
        "Europe",
        "Paris",
        "Z0",
        "us",
        "intl",
        "é",
        "Adèle",
        "日本",
        "😀",
        "C",
        "POSIX",
        "C.UTF-8",
        "a b",
        "12345678901234567890123456789012345",
    ];

    /// A small deterministic generator, so the tests need no other crate and
    /// fail the same way twice.
    struct Junk(u64);

    impl Junk {
        fn draw(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            self.0 >> 33
        }

        fn below(&mut self, bound: usize) -> usize {
            let bound = u64::try_from(bound).unwrap();
            usize::try_from(self.draw() % bound).unwrap()
        }

        /// One line of pieces; one in sixteen is repeated, to be long.
        fn line(&mut self) -> String {
            let mut line = String::new();
            for _ in 0..=self.below(6) {
                line.push_str(JUNK_PIECES[self.below(JUNK_PIECES.len())]);
            }
            if self.below(16) == 0 {
                line = line.repeat(40);
            }
            line
        }

        /// `count` lines joined by newlines, then `known`, a valid line.
        fn text(&mut self, count: usize, known: &str) -> String {
            let mut lines: Vec<String> = (0..count).map(|_| self.line()).collect();
            lines.push(known.to_owned());
            lines.join("\n")
        }
    }

    fn assert_sorted_and_unique(items: &[Item]) {
        assert!(
            items.windows(2).all(|pair| pair[0].id < pair[1].id),
            "{:?}",
            ids(items)
        );
    }

    #[test]
    fn whatever_the_input_every_id_that_comes_out_obeys_the_rule_of_its_field() {
        let mut junk = Junk(7);
        let mut locales: String = junk
            .text(2000, "")
            .lines()
            .enumerate()
            .map(|(index, line)| {
                // Half the lines name the UTF-8 charmap, so locale ids are
                // built from junk too.
                if index % 2 == 0 {
                    format!("{line} UTF-8\n")
                } else {
                    format!("{line}\n")
                }
            })
            .collect();
        locales.push_str("fr_FR UTF-8\n");
        let tree = Tree::new();
        put(&tree, &tree.paths.supported_locales, &locales);
        put(
            &tree,
            &tree.paths.xkb_rules,
            &junk.text(2000, "  fr French"),
        );
        let runner = system(
            &junk.text(2000, "fr"),
            &[("fr", 0, &junk.text(2000, "oss"))],
            &junk.text(2000, "Europe/Paris"),
        );

        let languages = list(&runner, &tree, &CatalogKind::Languages).unwrap();
        assert_sorted_and_unique(&languages);
        assert!(ids(&languages).contains(&"fr_FR.UTF-8"));
        for item in &languages {
            assert!(LocaleName::parse(&item.id).is_ok(), "{:?}", item.id);
            assert!(!["C", "POSIX", "C.UTF-8"].contains(&item.id.as_str()));
            assert_eq!(item.name, None);
        }

        let zones = list(&runner, &tree, &CatalogKind::Zones).unwrap();
        assert_sorted_and_unique(&zones);
        assert!(ids(&zones).contains(&"Europe/Paris"));
        for item in &zones {
            assert!(ZoneName::parse(&item.id).is_ok(), "{:?}", item.id);
            assert_eq!(item.name, None);
        }

        let layouts = list(&runner, &tree, &CatalogKind::Layouts).unwrap();
        assert_sorted_and_unique(&layouts);
        assert!(ids(&layouts).contains(&"fr"));
        for item in &layouts {
            assert!(LayoutName::parse(&item.id).is_ok(), "{:?}", item.id);
            assert!(item.name.is_some());
        }

        let variants = list(&runner, &tree, &variants_of("fr")).unwrap();
        assert_sorted_and_unique(&variants);
        assert!(ids(&variants).contains(&"oss"));
        for item in &variants {
            assert!(VariantName::parse(&item.id).is_ok(), "{:?}", item.id);
            assert!(item.name.is_some());
        }
    }

    #[test]
    fn whatever_the_rules_file_says_every_description_obeys_its_bounds() {
        let mut junk = Junk(11);
        let mut text = String::new();
        for index in 0..3000 {
            match index % 100 {
                0 => text.push_str("! layout\n"),
                50 => text.push_str("! variant\n"),
                _ => {}
            }
            text.push_str("  ");
            text.push_str(&junk.line());
            text.push('\n');
        }
        let rules = parse_rules(&text);
        let described = rules
            .layouts
            .values()
            .chain(rules.variants.values().flat_map(BTreeMap::values));
        for description in described {
            assert!(!description.is_empty());
            assert!(description.len() <= DESCRIPTION_MAX_BYTES);
            assert!(
                !description.chars().any(char::is_control),
                "{description:?}"
            );
        }
        for (layout, of_layout) in &rules.variants {
            assert!(LayoutName::parse(layout).is_ok());
            assert!(of_layout
                .keys()
                .all(|variant| VariantName::parse(variant).is_ok()));
        }
        assert!(rules
            .layouts
            .keys()
            .all(|layout| LayoutName::parse(layout).is_ok()));
    }
}

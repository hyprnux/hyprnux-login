//! The console keymap that goes with an X keyboard.
//!
//! `localectl set-x11-keymap` also writes a console keymap, which it takes
//! from systemd's `kbd-model-map`: for `de` and `fr` that is the legacy 7-bit
//! keymap, which types `\ @ [ ]` on the keys of the umlauts and `{ } / @ |` on
//! those of the accents. The text console, and the disk phrase prompt of a
//! machine that falls back to it, then type other characters than the keyboard
//! the phrase was chosen on. The pairs of `data/console-keymaps` replace that
//! conversion; the installer reads the same file, so the two agree.
//!
//! The file is compiled in: nothing is read from the machine to choose a
//! keymap, and a keymap that is not installed is refused by `localectl`, which
//! leaves the conversion it made.

use crate::initramfs::{KEYMAP_EXTRA, KEYMAP_MAX};
use crate::validate::{LayoutName, VariantName};

/// The pairs, as the installer reads them from the installed package.
const TABLE: &str = include_str!("../data/console-keymaps");
/// The field that stands for "no variant" (and for "not measured").
const NONE_FIELD: &str = "-";

/// The console keymap of the layout `layout` with `variant`: the row of the
/// two, else the row of the layout alone, else `None` (the layout keeps what
/// `localectl` converted).
pub fn lookup(layout: &LayoutName, variant: Option<&VariantName>) -> Option<&'static str> {
    lookup_in(TABLE, layout.as_str(), variant.map(VariantName::as_str))
}

/// [`lookup`] in the rows of `table`. A row that is not well formed, or whose
/// keymap could not be given to a program as a name, is not a row.
fn lookup_in<'a>(table: &'a str, layout: &str, variant: Option<&str>) -> Option<&'a str> {
    let mut alone = None;
    for row in rows(table).filter(|row| row.layout == layout) {
        match (row.variant, variant) {
            (None, _) => alone = Some(row.keymap),
            (Some(own), Some(asked)) if own == asked => return Some(row.keymap),
            _ => {}
        }
    }
    alone
}

/// One row of the table.
struct Row<'a> {
    layout: &'a str,
    variant: Option<&'a str>,
    keymap: &'a str,
}

/// The rows of `table`, in order: the lines that are not blank and not
/// comments, with the four fields and a usable keymap name.
fn rows(table: &str) -> impl Iterator<Item = Row<'_>> {
    table
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let [layout, variant, keymap, _keys] = fields[..] else {
                return None;
            };
            keymap_name_ok(keymap).then_some(Row {
                layout,
                variant: (variant != NONE_FIELD).then_some(variant),
                keymap,
            })
        })
}

/// Whether `name` can be the name of a console keymap: 1 to
/// [`KEYMAP_MAX`] letters, digits or bytes of [`KEYMAP_EXTRA`], starting with a
/// letter or a digit (a name that starts with `-` would be an option of the
/// program it is given to).
fn keymap_name_ok(name: &str) -> bool {
    name.len() <= KEYMAP_MAX
        && name
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || KEYMAP_EXTRA.contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many positions a row can count: the 48 keys of the main block (kbd's
    /// keymaps are compared on these), each at its plain and its shift level.
    const POSITIONS: u32 = 2 * 48;
    /// The number of fields of a row: layout, variant, keymap, measure.
    const FIELDS: usize = 4;

    fn layout(name: &str) -> LayoutName {
        LayoutName::parse(name).unwrap()
    }

    fn variant(name: &str) -> VariantName {
        VariantName::parse(name).unwrap()
    }

    fn found(layout_name: &str, variant_name: Option<&str>) -> Option<&'static str> {
        lookup(&layout(layout_name), variant_name.map(variant).as_ref())
    }

    /// The fields of every line of the shipped table that is not a comment,
    /// as written (a malformed line is a failure of the test that reads it).
    fn shipped() -> Vec<Vec<&'static str>> {
        TABLE
            .lines()
            .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
            .map(|line| line.split_whitespace().collect())
            .collect()
    }

    // The lookup.

    #[test]
    fn a_layout_gets_the_keymap_of_the_installer_not_systemds_legacy_one() {
        assert_eq!(found("de", None), Some("de-latin1-nodeadkeys"));
        assert_eq!(found("fr", None), Some("fr-pc"));
        assert_eq!(found("us", None), Some("us"));
    }

    #[test]
    fn a_variant_without_a_row_takes_the_row_of_its_layout() {
        assert_eq!(found("fr", Some("oss")), found("fr", None));
        assert_eq!(found("de", Some("nodeadkeys")), found("de", None));
    }

    #[test]
    fn a_variant_with_a_row_takes_it() {
        assert_eq!(found("us", Some("intl")), Some("us-acentos"));
        assert_eq!(found("de", Some("dvorak")), Some("dvorak-de"));
        assert_eq!(found("ch", Some("fr")), Some("fr_CH-latin1"));
    }

    #[test]
    fn a_bepo_keyboard_gets_the_bepo_console_keymap_not_the_azerty_one_of_its_layout() {
        assert_eq!(found("fr", Some("bepo")), Some("fr-bepo"));
        assert_eq!(found("fr", Some("bepo_afnor")), Some("fr-bepo"));
        assert_eq!(found("fr", Some("bepo_latin9")), Some("fr-bepo-latin9"));
        assert_ne!(found("fr", Some("bepo")), found("fr", None));
    }

    #[test]
    fn a_layout_without_a_row_keeps_what_localed_converted() {
        assert_eq!(found("zz", None), None);
        assert_eq!(found("zz", Some("intl")), None);
    }

    #[test]
    fn the_variant_row_wins_wherever_it_stands() {
        let table = "us intl us-acentos 0\nus - us 0\n";
        assert_eq!(lookup_in(table, "us", Some("intl")), Some("us-acentos"));
        assert_eq!(lookup_in(table, "us", Some("dvorak")), Some("us"));
        assert_eq!(lookup_in(table, "us", None), Some("us"));
        let reversed = "us - us 0\nus intl us-acentos 0\n";
        assert_eq!(lookup_in(reversed, "us", Some("intl")), Some("us-acentos"));
        assert_eq!(lookup_in(reversed, "us", Some("dvorak")), Some("us"));
    }

    #[test]
    fn a_variant_row_is_not_the_row_of_the_layout_alone() {
        let table = "us intl us-acentos 0\n";
        assert_eq!(lookup_in(table, "us", None), None);
        assert_eq!(lookup_in(table, "us", Some("colemak")), None);
    }

    #[test]
    fn comments_blank_lines_and_other_layouts_are_not_rows() {
        let table = "# fr - never 0\n\n   \nde - de 0\n";
        assert_eq!(lookup_in(table, "fr", None), None);
        assert_eq!(lookup_in(table, "de", None), Some("de"));
    }

    #[test]
    fn a_row_that_is_not_well_formed_is_not_a_row() {
        for bad in [
            "fr - fr-pc\n",
            "fr - fr-pc 0 more\n",
            "fr - -fr 0\n",
            "fr - fr;pc 0\n",
            "fr - fr/pc 0\n",
            "fr - .hidden 0\n",
            "fr - aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 0\n",
        ] {
            assert_eq!(lookup_in(bad, "fr", None), None, "{bad:?}");
        }
        let longest = "a".repeat(KEYMAP_MAX);
        assert_eq!(
            lookup_in(&format!("fr - {longest} 0\n"), "fr", None),
            Some(longest.as_str())
        );
    }

    // The shipped table.

    #[test]
    fn every_line_of_the_shipped_table_is_a_row_with_a_keymap_name_the_engine_reads_back() {
        let lines = shipped();
        assert!(lines.len() > 40, "{} rows", lines.len());
        for fields in &lines {
            assert_eq!(fields.len(), FIELDS, "{fields:?}");
            assert!(LayoutName::parse(fields[0]).is_ok(), "{fields:?}");
            if fields[1] != NONE_FIELD {
                assert!(VariantName::parse(fields[1]).is_ok(), "{fields:?}");
            }
            assert!(keymap_name_ok(fields[2]), "{fields:?}");
        }
        // The parser of the lookup keeps every one of them.
        assert_eq!(rows(TABLE).count(), lines.len());
    }

    #[test]
    fn the_measure_of_a_row_is_a_count_of_positions_or_a_dash() {
        for fields in shipped() {
            if fields[3] != NONE_FIELD {
                let positions: u32 = fields[3].parse().expect("a number of positions");
                assert!(positions <= POSITIONS, "{fields:?}");
            }
        }
    }

    #[test]
    fn the_shipped_table_has_no_pair_twice_and_a_row_of_the_layout_before_its_variants() {
        let lines = shipped();
        let mut seen: Vec<(&str, &str)> = Vec::new();
        for fields in &lines {
            let pair = (fields[0], fields[1]);
            assert!(!seen.contains(&pair), "{pair:?} twice");
            if pair.1 != NONE_FIELD {
                assert!(
                    seen.contains(&(pair.0, NONE_FIELD)),
                    "{pair:?} before its layout"
                );
            }
            seen.push(pair);
        }
    }

    #[test]
    fn the_shipped_table_is_sorted_by_layout_then_variant() {
        let keys: Vec<(&str, &str)> = shipped()
            .iter()
            .map(|fields| {
                (
                    fields[0],
                    if fields[1] == NONE_FIELD {
                        ""
                    } else {
                        fields[1]
                    },
                )
            })
            .collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
    }

    #[test]
    fn the_legacy_keymaps_systemd_gives_de_and_fr_are_not_in_the_table() {
        for fields in shipped() {
            assert!(
                !(["de", "fr"].contains(&fields[2])),
                "{fields:?} is a legacy 7-bit keymap"
            );
        }
    }
}

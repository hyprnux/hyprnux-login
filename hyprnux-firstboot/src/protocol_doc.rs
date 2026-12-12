//! The "Time limits" table of `docs/wire-protocol.md`, read by the tests that
//! hold the engine to it: the document is the one source of the figures.

use std::time::Duration;

/// What an operation may take besides its programs: reading the files and
/// killing a program that ran out of time. The document's figure for an
/// operation holds the sum of the limits of its programs and this margin.
pub(crate) const MARGIN: Duration = Duration::from_secs(10);

/// The protocol document.
const DOCUMENT: &str = include_str!("../docs/wire-protocol.md");
/// The heading of the section that holds the table.
const HEADING: &str = "### Time limits";

/// The seconds the table gives for the row `operation`, written as the first
/// column of the document writes it (for example "`apply` of a `keyboard`").
///
/// # Panics
///
/// When the table has no such row: a test must fail loudly when the document
/// and the test no longer name the same operations.
pub(crate) fn seconds(operation: &str) -> u64 {
    match seconds_in(DOCUMENT, operation) {
        Some(seconds) => seconds,
        None => panic!("the Time limits table has no row {operation:?}"),
    }
}

/// The seconds of the row `operation` of the table in `document`.
fn seconds_in(document: &'static str, operation: &str) -> Option<u64> {
    rows(document)
        .find(|(label, _)| *label == operation)
        .map(|(_, seconds)| seconds)
}

/// The rows of the table in `document`, in its order: the text of the first
/// column and the seconds of the second. The header and the separator are not
/// rows: their second column is not a number.
fn rows(document: &'static str) -> impl Iterator<Item = (&'static str, u64)> {
    document
        .lines()
        .skip_while(|line| *line != HEADING)
        .skip(1)
        .skip_while(|line| !line.starts_with('|'))
        .take_while(|line| line.starts_with('|'))
        .filter_map(row)
}

/// The label and the seconds of one line of a table.
fn row(line: &'static str) -> Option<(&'static str, u64)> {
    let mut cells = line.trim_matches('|').split('|').map(str::trim);
    let label = cells.next()?;
    let seconds = cells.next()?.parse().ok()?;
    Some((label, seconds))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A document with another table before the one that counts, and text
    /// after it.
    const SAMPLE: &str = concat!(
        "| Other | 1 |\n",
        "|---|---|\n",
        "| `x` | 9 |\n",
        "\n",
        "### Time limits\n",
        "\n",
        "Text.\n",
        "\n",
        "| Operation | Seconds |\n",
        "|-----------|---------|\n",
        "| `status` | 10 |\n",
        "| `apply` of a `keyboard` | 130 |\n",
        "\n",
        "Text.\n",
        "\n",
        "| After | 5 |\n",
    );

    #[test]
    fn the_rows_are_those_of_the_table_under_the_heading() {
        let labels: Vec<_> = rows(SAMPLE).collect();
        assert_eq!(labels, [("`status`", 10), ("`apply` of a `keyboard`", 130)]);
    }

    #[test]
    fn a_row_is_found_by_the_text_of_its_first_column() {
        assert_eq!(seconds_in(SAMPLE, "`apply` of a `keyboard`"), Some(130));
        assert_eq!(seconds_in(SAMPLE, "`x`"), None);
        assert_eq!(seconds_in(SAMPLE, "`apply`"), None);
    }

    #[test]
    fn a_line_that_is_not_a_row_gives_none() {
        assert_eq!(row("|-----------|---------|"), None);
        assert_eq!(row("| Operation | Seconds |"), None);
        assert_eq!(row("| `finish` | 40 |"), Some(("`finish`", 40)));
        assert_eq!(row("| `finish` | 40 s |"), None);
    }

    #[test]
    fn the_document_has_one_row_for_each_operation_with_a_limit() {
        let labels: Vec<&str> = rows(DOCUMENT).map(|(label, _)| label).collect();
        assert_eq!(
            labels,
            [
                "`status`",
                "`catalog`",
                "`apply` of a `language`",
                "`apply` of a `keyboard`",
                "`apply` of a `timezone`",
                "`apply` of a `hostname`",
                "`change_passphrase`",
                "`create_account`",
                "`set_password`",
                "`finish`",
            ]
        );
    }

    #[test]
    #[should_panic(expected = "no row")]
    fn a_row_the_table_does_not_have_stops_the_test() {
        assert_eq!(seconds("`no_such_operation`"), 0);
    }
}

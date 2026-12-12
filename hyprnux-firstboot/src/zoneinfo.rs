//! The offset from UTC in force in a time zone at a given time, daylight
//! saving time included, read from the zone's file in the system's time zone
//! database, and the country each zone belongs to, read from the database's
//! `zone.tab`.
//!
//! A zone's file is a TZif file (RFC 8536). From version 2 on, its second data
//! block holds the transitions as 64-bit times, each naming one of the file's
//! local time types (an offset from UTC, east of it), and the file ends with
//! a footer that holds a POSIX TZ string such as `CET-1CEST,M3.5.0,M10.5.0/3`:
//! a standard name and offset, counted west of UTC (`-1` is one hour east),
//! then, for a zone with daylight saving time, its name and optional offset
//! (one hour east of the standard one when absent) and the rule of its dates.
//! A time before the first transition has the first type; a time between two
//! transitions has the type of the earlier one; a time at or after the last
//! transition follows the footer's rule (the last transition's type when the
//! footer is empty). So a zone whose current rule is spelt out as
//! transitions (Africa/Casablanca, whose footer is `<+00>0` but whose
//! transitions run to 2087) gives the offset in use at that time, and a zone
//! whose rule counts summer as standard and winter as daylight saving
//! (Europe/Dublin, `IST-1GMT0,...`) gives each season its own. The footer is
//! found by walking the file's two headers and the data blocks they announce,
//! never by searching the bytes. A file that cannot be read or does not follow
//! the format gives no offset; nothing here is an error.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::rootfs;
use crate::validate::ZoneName;

/// The most bytes read from one zone's file; the database's largest are a few
/// kilobytes.
const FILE_MAX_BYTES: u64 = 64 * 1024;
/// The file of the database that names each zone's country, and the most
/// bytes read from it (it is about 19 kilobytes).
const ZONE_TAB: &str = "zone.tab";
const ZONE_TAB_MAX_BYTES: u64 = 256 * 1024;
/// The first bytes of a TZif file.
const MAGIC: &[u8] = b"TZif";
/// The size of a TZif header: the magic, the version, 15 unused bytes and six
/// four-byte counts.
const HEADER_BYTES: usize = 44;
/// Where the six counts start in a header.
const COUNTS_AT: usize = 20;
/// The first version whose file has the 64-bit data block and the footer.
const FIRST_VERSION_WITH_FOOTER: u8 = b'2';
/// The size of a local time type record.
const TYPE_RECORD_BYTES: usize = 6;
/// The size of a transition time in the version 1 and in the 64-bit block.
const TIME_BYTES_V1: usize = 4;
const TIME_BYTES_V2: usize = 8;
/// The size of a leap second correction, which follows its transition time.
const CORRECTION_BYTES: usize = 4;
/// The fewest characters of a time zone abbreviation in a TZ string.
const MIN_NAME_CHARS: usize = 3;
/// The largest hours, minutes and seconds of an offset in a TZ string.
const MAX_HOURS: i32 = 24;
const MAX_MINUTES: i32 = 59;
const MAX_SECONDS: i32 = 59;
/// The largest hours of the time of day of a rule's change (RFC 8536 allows
/// -167 to 167, so a change can fall on another day than its date).
const MAX_RULE_HOURS: i32 = 167;
/// The time of day of a rule's change when the rule gives none: 02:00.
const DEFAULT_CHANGE_TIME: i32 = 2 * 3600;
/// The largest offset from UTC a local time type may have, in seconds (just
/// under 25 hours, as a TZ string's offsets).
const MAX_TYPE_OFFSET: i32 = 25 * 3600 - 1;
const SECONDS_PER_DAY: i64 = 86_400;

/// How far east of the standard offset daylight saving time is when the TZ
/// string gives no offset for it, in seconds.
const DEFAULT_DAYLIGHT_SHIFT: i32 = 3600;

/// The time now, in seconds since the epoch (0 for a clock set before it).
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        })
}

/// The offset of `zone` at `at` (seconds since the epoch), in seconds east of
/// UTC, daylight saving time included, read from its file under the database
/// `dir`; `None` when the file cannot be read or gives none.
pub fn offset_at(dir: &Path, zone: &ZoneName, at: i64) -> Option<i32> {
    let bytes = rootfs::read_system_bytes(&dir.join(zone.as_str()), FILE_MAX_BYTES).ok()?;
    file_offset_at(&bytes, at)
}

/// The country of each zone the database's `zone.tab` under `dir` lists: its
/// ISO 3166 code, two capital letters. A line is a code, the coordinates, the
/// zone and an optional comment, separated by tabs; `#` starts a comment line.
/// A line that does not have that shape is skipped, and a zone listed twice
/// keeps its first country. A file that cannot be read gives no country.
pub fn countries(dir: &Path) -> BTreeMap<String, String> {
    let Ok(bytes) = rootfs::read_system_bytes(&dir.join(ZONE_TAB), ZONE_TAB_MAX_BYTES) else {
        return BTreeMap::new();
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return BTreeMap::new();
    };
    let mut countries = BTreeMap::new();
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        let mut fields = line.split('\t');
        let (Some(code), Some(_), Some(zone)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let code_ok = code.len() == 2 && code.bytes().all(|byte| byte.is_ascii_uppercase());
        if code_ok && ZoneName::parse(zone).is_ok() {
            countries
                .entry(zone.to_owned())
                .or_insert_with(|| code.to_owned());
        }
    }
    countries
}

/// The counts of a TZif header, in the order of the file.
struct Counts {
    is_ut: usize,
    is_std: usize,
    leap: usize,
    time: usize,
    types: usize,
    chars: usize,
}

impl Counts {
    /// The size of the data block these counts announce, with transition
    /// times of `time_bytes` bytes; `None` on an overflow.
    fn data_bytes(&self, time_bytes: usize) -> Option<usize> {
        let transitions = self.time.checked_mul(time_bytes.checked_add(1)?)?;
        let types = self.types.checked_mul(TYPE_RECORD_BYTES)?;
        let leaps = self
            .leap
            .checked_mul(time_bytes.checked_add(CORRECTION_BYTES)?)?;
        transitions
            .checked_add(types)?
            .checked_add(self.chars)?
            .checked_add(leaps)?
            .checked_add(self.is_std)?
            .checked_add(self.is_ut)
    }
}

/// The version byte and the counts of the header `bytes` starts with.
fn header(bytes: &[u8]) -> Option<(u8, Counts)> {
    let header = bytes.get(..HEADER_BYTES)?;
    if !header.starts_with(MAGIC) {
        return None;
    }
    let count = |index: usize| -> Option<usize> {
        let at = COUNTS_AT + 4 * index;
        let raw: [u8; 4] = header.get(at..at + 4)?.try_into().ok()?;
        usize::try_from(u32::from_be_bytes(raw)).ok()
    };
    let counts = Counts {
        is_ut: count(0)?,
        is_std: count(1)?,
        leap: count(2)?,
        time: count(3)?,
        types: count(4)?,
        chars: count(5)?,
    };
    Some((header[MAGIC.len()], counts))
}

/// The 64-bit part of the TZif file `bytes`, version 2 or later: the counts of
/// its header, its data block, and the TZ string of the footer right after
/// it, a newline before and after the string and nothing after that. The
/// string is ASCII and may be empty.
fn second_part(bytes: &[u8]) -> Option<(Counts, &[u8], &str)> {
    let (version, first) = header(bytes)?;
    if version < FIRST_VERSION_WITH_FOOTER {
        return None;
    }
    let second_at = HEADER_BYTES.checked_add(first.data_bytes(TIME_BYTES_V1)?)?;
    let (_, second) = header(bytes.get(second_at..)?)?;
    let data_at = second_at.checked_add(HEADER_BYTES)?;
    let footer_at = data_at.checked_add(second.data_bytes(TIME_BYTES_V2)?)?;
    let data = bytes.get(data_at..footer_at)?;
    let text = bytes
        .get(footer_at..)?
        .strip_prefix(b"\n")?
        .strip_suffix(b"\n")?;
    if text.contains(&b'\n') || !text.is_ascii() {
        return None;
    }
    Some((second, data, std::str::from_utf8(text).ok()?))
}

/// The TZ string of the footer of the TZif file `bytes` (see [`second_part`]).
#[cfg(test)]
fn footer(bytes: &[u8]) -> Option<&str> {
    second_part(bytes).map(|(_, _, tz)| tz)
}

/// The offset in force at `at` in the TZif file `bytes`, east of UTC: the
/// type of the last transition at or before `at` (the first type before the
/// first transition), or the footer's rule at or after the last one. `None`
/// when the file has no type, a transition names a type it does not have, a
/// type's offset is beyond 25 hours, or the footer's rule is needed and is
/// not one.
fn file_offset_at(bytes: &[u8], at: i64) -> Option<i32> {
    let (counts, data, tz) = second_part(bytes)?;
    if counts.types == 0 {
        return None;
    }
    let times_bytes = counts.time.checked_mul(TIME_BYTES_V2)?;
    let (times, rest) = data.split_at_checked(times_bytes)?;
    let (indices, rest) = rest.split_at_checked(counts.time)?;
    let types = rest.get(..counts.types.checked_mul(TYPE_RECORD_BYTES)?)?;
    let passed = times
        .as_chunks::<TIME_BYTES_V2>()
        .0
        .iter()
        .take_while(|time| i64::from_be_bytes(**time) <= at)
        .count();
    if passed == counts.time && !tz.is_empty() {
        return Some(-PosixTz::parse(tz)?.west_at(at)?);
    }
    let index = match passed {
        0 => 0,
        _ => usize::from(indices[passed - 1]),
    };
    let record = types
        .get(index.checked_mul(TYPE_RECORD_BYTES)?..)?
        .get(..4)?;
    let offset = i32::from_be_bytes(record.try_into().ok()?);
    (offset.checked_abs()? <= MAX_TYPE_OFFSET).then_some(offset)
}

/// A POSIX TZ string as a TZif footer has it: the standard offset, and the
/// daylight saving time with its rule when the zone has one. Offsets are
/// counted west of UTC, as the string writes them.
struct PosixTz {
    standard_west: i32,
    daylight: Option<Daylight>,
}

/// The daylight saving part of a TZ string: its offset (west of UTC), and when
/// it starts (in standard time) and ends (in daylight saving time).
struct Daylight {
    west: i32,
    start: Change,
    end: Change,
}

/// A date of a rule and the time of day of the change, in seconds after the
/// start of that date's day (negative or beyond a day for RFC 8536's
/// extension).
struct Change {
    date: RuleDate,
    time: i32,
}

/// A date of a rule, in any year.
enum RuleDate {
    /// `Jn`: the day `n` of the year, 1 to 365, February 29 never counted.
    Julian(i64),
    /// `n`: the day `n` of the year, 0 to 365, February 29 counted.
    Day(i64),
    /// `Mm.w.d`: the day `d` of the week (0 is Sunday) of week `w` of month
    /// `m`, week 5 being the last such day of the month.
    Weekday { month: i64, week: i64, day: i64 },
}

impl PosixTz {
    /// Parses `tz`: `None` when it does not start with a standard name and an
    /// offset (an empty string, one that starts with `:`, a name too short, an
    /// offset out of range), or when what follows is not the end, or a
    /// daylight saving name, its optional offset, and a rule of two dates
    /// with their optional times. A daylight saving time without a rule is
    /// refused: which rule then applies is not written in the file.
    fn parse(tz: &str) -> Option<PosixTz> {
        let rest = after_name(tz.as_bytes())?;
        let (standard_west, rest) = offset(rest)?;
        if rest.is_empty() {
            return Some(PosixTz {
                standard_west,
                daylight: None,
            });
        }
        let rest = after_name(rest)?;
        let (west, rest) = match rest.first() {
            Some(next) if next.is_ascii_digit() || matches!(next, b'+' | b'-') => offset(rest)?,
            _ => (standard_west - DEFAULT_DAYLIGHT_SHIFT, rest),
        };
        let (start, rest) = change(rest.strip_prefix(b",")?)?;
        let (end, rest) = change(rest.strip_prefix(b",")?)?;
        rest.is_empty().then_some(PosixTz {
            standard_west,
            daylight: Some(Daylight { west, start, end }),
        })
    }

    /// The offset in force at `at`, west of UTC. The year is the one of `at`
    /// in standard time; daylight saving time runs from the start (inclusive)
    /// to the end (exclusive), across the new year when the start comes after
    /// the end (the southern hemisphere, Dublin's winter). `None` only when
    /// the dates overflow.
    fn west_at(&self, at: i64) -> Option<i32> {
        let Some(daylight) = &self.daylight else {
            return Some(self.standard_west);
        };
        let local = at.checked_sub(i64::from(self.standard_west))?;
        let year = year_of_day(local.div_euclid(SECONDS_PER_DAY));
        let instant = |change: &Change, west: i32| -> Option<i64> {
            change
                .date
                .day_in(year)
                .checked_mul(SECONDS_PER_DAY)?
                .checked_add(i64::from(change.time))?
                .checked_add(i64::from(west))
        };
        let start = instant(&daylight.start, self.standard_west)?;
        let end = instant(&daylight.end, daylight.west)?;
        let in_daylight = if start <= end {
            start <= at && at < end
        } else {
            !(end <= at && at < start)
        };
        Some(if in_daylight {
            daylight.west
        } else {
            self.standard_west
        })
    }
}

impl RuleDate {
    /// The day of this date in `year`, in days since the epoch.
    fn day_in(&self, year: i64) -> i64 {
        let january_first = days_from_civil(year, 1, 1);
        match *self {
            RuleDate::Julian(n) => january_first + n - 1 + i64::from(is_leap(year) && n >= 60),
            RuleDate::Day(n) => january_first + n,
            RuleDate::Weekday { month, week, day } => {
                let first = days_from_civil(year, month, 1);
                let first_weekday = weekday(first);
                let mut offset = (day - first_weekday).rem_euclid(7) + 7 * (week - 1);
                if offset >= month_days(year, month) {
                    offset -= 7;
                }
                first + offset
            }
        }
    }
}

/// The change at the start of `text`, a date and an optional `/time`, and
/// what follows it.
fn change(text: &[u8]) -> Option<(Change, &[u8])> {
    let (date, rest) = rule_date(text)?;
    let Some(after) = rest.strip_prefix(b"/") else {
        return Some((
            Change {
                date,
                time: DEFAULT_CHANGE_TIME,
            },
            rest,
        ));
    };
    let (time, rest) = rule_time(after)?;
    Some((Change { date, time }, rest))
}

/// The date `Jn`, `n` or `Mm.w.d` at the start of `text`, and what follows.
fn rule_date(text: &[u8]) -> Option<(RuleDate, &[u8])> {
    if let Some(rest) = text.strip_prefix(b"J") {
        let (n, rest) = digits(rest, 3, 365)?;
        return (n >= 1).then_some((RuleDate::Julian(n), rest));
    }
    if let Some(rest) = text.strip_prefix(b"M") {
        let (month, rest) = digits(rest, 2, 12)?;
        let (week, rest) = digits(rest.strip_prefix(b".")?, 1, 5)?;
        let (day, rest) = digits(rest.strip_prefix(b".")?, 1, 6)?;
        return (month >= 1 && week >= 1).then_some((RuleDate::Weekday { month, week, day }, rest));
    }
    let (n, rest) = digits(text, 3, 365)?;
    Some((RuleDate::Day(n), rest))
}

/// The time `[+-]h[hh][:mm[:ss]]` of a change at the start of `text`, hours
/// up to 167, in seconds, and what follows it.
fn rule_time(text: &[u8]) -> Option<(i32, &[u8])> {
    let (sign, text) = match text.first() {
        Some(b'-') => (-1, &text[1..]),
        Some(b'+') => (1, &text[1..]),
        _ => (1, text),
    };
    let (hours, mut text) = digits(text, 3, i64::from(MAX_RULE_HOURS))?;
    let mut seconds = i32::try_from(hours).ok()? * 3600;
    for (unit, max) in [(60, MAX_MINUTES), (1, MAX_SECONDS)] {
        let Some(after) = text.strip_prefix(b":") else {
            break;
        };
        let (value, rest) = number(after, max)?;
        seconds += value * unit;
        text = rest;
    }
    Some((sign * seconds, text))
}

/// One to `width` digits at the start of `text`, at most `max`, and what
/// follows them.
fn digits(text: &[u8], width: usize, max: i64) -> Option<(i64, &[u8])> {
    let count = text
        .iter()
        .take(width)
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if count == 0 || text.get(count).is_some_and(u8::is_ascii_digit) {
        return None;
    }
    let value = text[..count]
        .iter()
        .fold(0, |sum, digit| sum * 10 + i64::from(digit - b'0'));
    (value <= max).then_some((value, &text[count..]))
}

/// The days since the epoch of the date `year`-`month`-`day` of the proleptic
/// Gregorian calendar (H. Hinnant's `days_from_civil`).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The year of the day `days` since the epoch (H. Hinnant's
/// `civil_from_days`, its year alone).
fn year_of_day(days: i64) -> i64 {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    year_of_era + era * 400 + i64::from(month_index >= 10)
}

/// The day of the week of the day `days` since the epoch, 0 for Sunday (the
/// epoch was a Thursday).
fn weekday(days: i64) -> i64 {
    (days + 4).rem_euclid(7)
}

fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// The number of days of `month` in `year`.
fn month_days(year: i64, month: i64) -> i64 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// What follows the standard name at the start of `tz`: letters, or `<...>`
/// with letters, digits, `+` and `-` inside; at least three characters.
fn after_name(tz: &[u8]) -> Option<&[u8]> {
    if let Some(quoted) = tz.strip_prefix(b"<") {
        let end = quoted.iter().position(|byte| *byte == b'>')?;
        let name = &quoted[..end];
        let allowed = |byte: &u8| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-');
        (name.len() >= MIN_NAME_CHARS && name.iter().all(allowed)).then_some(&quoted[end + 1..])
    } else {
        let end = tz
            .iter()
            .position(|byte| !byte.is_ascii_alphabetic())
            .unwrap_or(tz.len());
        (end >= MIN_NAME_CHARS).then_some(&tz[end..])
    }
}

/// The offset `[+-]hh[:mm[:ss]]` at the start of `text`, in seconds, as
/// written (west of UTC), and what follows it.
fn offset(text: &[u8]) -> Option<(i32, &[u8])> {
    let (sign, text) = match text.first() {
        Some(b'-') => (-1, &text[1..]),
        Some(b'+') => (1, &text[1..]),
        _ => (1, text),
    };
    let (hours, mut text) = number(text, MAX_HOURS)?;
    let mut seconds = hours * 3600;
    for (unit, max) in [(60, MAX_MINUTES), (1, MAX_SECONDS)] {
        let Some(after) = text.strip_prefix(b":") else {
            break;
        };
        let (value, rest) = number(after, max)?;
        seconds += value * unit;
        text = rest;
    }
    Some((sign * seconds, text))
}

/// One or two digits at the start of `text`, at most `max`, and what follows.
fn number(text: &[u8], max: i32) -> Option<(i32, &[u8])> {
    let digits = text
        .iter()
        .take(2)
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if digits == 0 {
        return None;
    }
    let value = text[..digits]
        .iter()
        .fold(0, |sum, digit| sum * 10 + i32::from(digit - b'0'));
    (value <= max).then_some((value, &text[digits..]))
}

/// A version 2 TZif file whose footer holds `tz`, with the fewest records the
/// format allows: for the tests of the lists that read the database.
#[cfg(test)]
pub(crate) fn test_file(tz: &str) -> Vec<u8> {
    tests::tzif(b'2', tests::PLAIN, format!("\n{tz}\n").as_bytes())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use tempfile::TempDir;

    use super::*;

    /// A header of `version` with the counts in the file's order (`isutcnt`,
    /// `isstdcnt`, `leapcnt`, `timecnt`, `typecnt`, `charcnt`).
    fn header_bytes(version: u8, counts: [u32; 6]) -> Vec<u8> {
        let mut bytes = MAGIC.to_vec();
        bytes.push(version);
        bytes.extend_from_slice(&[0; 15]);
        for count in counts {
            bytes.extend_from_slice(&count.to_be_bytes());
        }
        bytes
    }

    /// A TZif file of `version` whose data blocks are newlines (so a reader
    /// that searched for the footer would be misled), then `tail`.
    pub(super) fn tzif(version: u8, counts: [u32; 6], tail: &[u8]) -> Vec<u8> {
        let size = |time_bytes: usize| {
            let [is_ut, is_std, leap, time, types, chars] = counts.map(|count| count as usize);
            time * (time_bytes + 1) + types * 6 + chars + leap * (time_bytes + 4) + is_std + is_ut
        };
        let mut bytes = header_bytes(version, counts);
        bytes.extend(std::iter::repeat_n(b'\n', size(4)));
        bytes.extend(header_bytes(version, counts));
        bytes.extend(std::iter::repeat_n(b'\n', size(8)));
        bytes.extend_from_slice(tail);
        bytes
    }

    /// Counts with every kind of record, so each one's size is counted.
    const COUNTS: [u32; 6] = [1, 1, 1, 2, 1, 4];
    /// The smallest counts a file has: one type and its abbreviation.
    pub(super) const PLAIN: [u32; 6] = [0, 0, 0, 0, 1, 4];

    #[test]
    fn the_footer_comes_after_both_data_blocks() {
        for version in *b"234" {
            for counts in [COUNTS, PLAIN] {
                let file = tzif(version, counts, b"\nCET-1CEST,M3.5.0,M10.5.0/3\n");
                assert_eq!(footer(&file), Some("CET-1CEST,M3.5.0,M10.5.0/3"));
            }
        }
        assert_eq!(footer(&tzif(b'2', COUNTS, b"\n\n")), Some(""));
    }

    #[test]
    fn a_file_with_no_footer_or_a_broken_one_has_none() {
        let good = tzif(b'2', COUNTS, b"\nUTC0\n");
        // Version 1 has no footer, whatever its last line says.
        assert_eq!(footer(&tzif(0, COUNTS, b"\nUTC0\n")), None);
        assert_eq!(footer(&tzif(b'1', COUNTS, b"\nUTC0\n")), None);
        for tail in [
            &b"UTC0\n"[..],
            b"\nUTC0",
            b"\nUTC0\nmore",
            b"\nUTC0\n\n",
            b"\nUT\nC0\n",
            b"\n\xc3\xa9\n",
            b"",
        ] {
            assert_eq!(footer(&tzif(b'2', COUNTS, tail)), None, "{tail:?}");
        }
        for cut in [0, 4, HEADER_BYTES - 1, HEADER_BYTES + 10, good.len() - 1] {
            assert_eq!(footer(&good[..cut]), None, "cut at {cut}");
        }
        let mut bad_magic = good.clone();
        bad_magic[0] = b'X';
        assert_eq!(footer(&bad_magic), None);
        // The second header must be one too.
        let mut bad_second = good.clone();
        let second_at = HEADER_BYTES + 2 * 5 + 6 + 4 + 8 + 1 + 1;
        assert_eq!(&bad_second[second_at..second_at + 4], MAGIC);
        bad_second[second_at] = b'X';
        assert_eq!(footer(&bad_second), None);
    }

    #[test]
    fn counts_beyond_the_file_give_no_footer() {
        let huge = [u32::MAX; 6];
        let mut file = header_bytes(b'2', huge);
        file.extend_from_slice(b"\nUTC0\n");
        assert_eq!(footer(&file), None);
    }

    /// The standard offset of `tz`, east of UTC, as its rule says.
    fn standard(tz: &str) -> Option<i32> {
        PosixTz::parse(tz).map(|rule| -rule.standard_west)
    }

    /// The offset of `tz` at `at`, east of UTC.
    fn at(tz: &str, at: i64) -> Option<i32> {
        PosixTz::parse(tz)?.west_at(at).map(|west| -west)
    }

    // 2026-01-15 and 2026-07-15 at 12:00 UTC, 2026-02-25 at 12:00 UTC.
    const JANUARY: i64 = 1_768_478_400;
    const JULY: i64 = 1_784_116_800;
    const FEBRUARY: i64 = 1_772_020_800;

    #[test]
    fn the_standard_offset_is_the_first_one_with_its_sign_inverted() {
        let cases = [
            ("CET-1CEST,M3.5.0,M10.5.0/3", 3600),
            ("EST5EDT,M3.2.0,M11.1.0", -5 * 3600),
            ("UTC0", 0),
            ("GMT0", 0),
            ("<+0545>-5:45", 5 * 3600 + 45 * 60),
            ("IST-5:30", 5 * 3600 + 30 * 60),
            ("<-03>3", -3 * 3600),
            ("<-05>5", -5 * 3600),
            ("<+14>-14", 14 * 3600),
            ("NZST-12NZDT,M9.5.0,M4.1.0/3", 12 * 3600),
            ("<-0930>9:30", -(9 * 3600 + 30 * 60)),
            ("AAA+1:02:03", -3723),
            ("<-01>1<+00>,M3.5.0/0,M10.5.0/1", -3600),
            ("XYZ24", -24 * 3600),
            ("NST3:30NDT,M3.2.0,M11.1.0", -(3 * 3600 + 30 * 60)),
            ("AEST-10AEDT,M10.1.0,M4.1.0/3", 10 * 3600),
            ("<+1030>-10:30<+11>-11,M10.1.0,M4.1.0", 10 * 3600 + 30 * 60),
            ("<+00>0<+02>-2,M3.5.0/1,M10.5.0/3", 0),
            ("IST-1GMT0,M10.5.0,M3.5.0/1", 3600),
            ("<-04>4<-03>,M9.1.6/24,M4.1.6/24", -4 * 3600),
            ("EST5EDT,0/0,J365/25", -5 * 3600),
            ("AAA3BBB,J60/-1,300/167:59:59", -3 * 3600),
        ];
        for (tz, expected) in cases {
            assert_eq!(standard(tz), Some(expected), "{tz}");
        }
    }

    #[test]
    fn a_tz_string_that_is_not_a_full_rule_has_none() {
        for tz in [
            "",
            ":Europe/Paris",
            "CET",
            "AB-1",
            "<AB>-1",
            "<+05",
            "<+0 5>-5",
            "-1",
            "CET-25",
            "CET-1:60",
            "CET-1:00:60",
            "CET-123",
            "CET-1:",
            "CET-1,M3.5.0",
            "CET-1 CEST",
            "CET-1CE",
            "CET-1CEST-25",
            "CET-1CEST-2:60",
            "CET-1CEST-",
            "CET-1CEST M3.5.0",
            "CET-1CEST-2 ,M3.5.0",
            "CET-1<CEST",
            // Daylight saving time without its rule: which rule applies is not
            // in the file.
            "CET-1CEST",
            "CET-1CEST-2",
            "XYZ24ABC",
            // Broken rules.
            "CET-1CEST,M3.5.0",
            "CET-1CEST,M3.5.0,",
            "CET-1CEST,M3.5.0,M10.5.0,",
            "CET-1CEST,M3.5.0,M10.5.0/3x",
            "CET-1CEST,M13.5.0,M10.5.0",
            "CET-1CEST,M0.5.0,M10.5.0",
            "CET-1CEST,M3.6.0,M10.5.0",
            "CET-1CEST,M3.0.0,M10.5.0",
            "CET-1CEST,M3.5.7,M10.5.0",
            "CET-1CEST,M3.55.0,M10.5.0",
            "CET-1CEST,M3.5,M10.5.0",
            "CET-1CEST,M3.5.0/168,M10.5.0",
            "CET-1CEST,M3.5.0/1:60,M10.5.0",
            "CET-1CEST,M3.5.0/,M10.5.0",
            "CET-1CEST,J0,J365",
            "CET-1CEST,J366,J1",
            "CET-1CEST,366,0",
            "CET-1CEST,1000,0",
            "CET-1CEST,X,0",
        ] {
            assert!(PosixTz::parse(tz).is_none(), "{tz:?}");
        }
    }

    #[test]
    fn a_rule_gives_each_season_its_offset() {
        let cases = [
            // Europe/Paris.
            ("CET-1CEST,M3.5.0,M10.5.0/3", 3600, 7200),
            // America/New_York.
            ("EST5EDT,M3.2.0,M11.1.0", -5 * 3600, -4 * 3600),
            // Europe/Dublin: Irish Standard Time (+01) in summer, GMT as
            // negative daylight saving time in winter.
            ("IST-1GMT0,M10.5.0,M3.5.0/1", 0, 3600),
            // The southern hemisphere: Australia/Sydney, Australia/Lord_Howe
            // (half an hour of daylight saving), America/Santiago (changes at
            // 24:00), Pacific/Auckland.
            ("AEST-10AEDT,M10.1.0,M4.1.0/3", 11 * 3600, 10 * 3600),
            (
                "<+1030>-10:30<+11>-11,M10.1.0,M4.1.0",
                11 * 3600,
                10 * 3600 + 30 * 60,
            ),
            ("<-04>4<-03>,M9.1.6/24,M4.1.6/24", -3 * 3600, -4 * 3600),
            ("NZST-12NZDT,M9.5.0,M4.1.0/3", 13 * 3600, 12 * 3600),
            // No daylight saving time.
            ("<-03>3", -3 * 3600, -3 * 3600),
            ("IST-5:30", 19800, 19800),
            // Daylight saving time all year.
            ("EST5EDT,0/0,J365/25", -4 * 3600, -4 * 3600),
        ];
        for (tz, january, july) in cases {
            assert_eq!(at(tz, JANUARY), Some(january), "{tz} in January");
            assert_eq!(at(tz, JULY), Some(july), "{tz} in July");
        }
    }

    #[test]
    fn the_offset_changes_on_the_second_of_the_change() {
        let paris = "CET-1CEST,M3.5.0,M10.5.0/3";
        // 2026-03-29 01:00:00 UTC and 2026-10-25 01:00:00 UTC.
        let (spring, autumn) = (1_774_746_000, 1_792_890_000);
        assert_eq!(at(paris, spring - 1), Some(3600));
        assert_eq!(at(paris, spring), Some(7200));
        assert_eq!(at(paris, autumn - 1), Some(7200));
        assert_eq!(at(paris, autumn), Some(3600));
        let lord_howe = "<+1030>-10:30<+11>-11,M10.1.0,M4.1.0";
        // 2026-04-04 15:00:00 UTC (02:00 of daylight saving time) and
        // 2026-10-03 15:30:00 UTC (02:00 of standard time).
        let (end, start) = (1_775_314_800, 1_791_041_400);
        assert_eq!(at(lord_howe, end - 1), Some(11 * 3600));
        assert_eq!(at(lord_howe, end), Some(10 * 3600 + 30 * 60));
        assert_eq!(at(lord_howe, start - 1), Some(10 * 3600 + 30 * 60));
        assert_eq!(at(lord_howe, start), Some(11 * 3600));
    }

    #[test]
    fn a_julian_day_skips_february_29_and_a_plain_day_counts_it() {
        // 2028 is a leap year: 2028-02-29 00:00:00 UTC, 2028-03-01 00:00:00
        // UTC; 2027-03-01 00:00:00 UTC.
        let (leap_day, march_first, march_2027) = (1_835_395_200, 1_835_481_600, 1_803_859_200);
        // J60 is March 1 every year.
        let julian = "AAA0BBB,J60/0,J300/0";
        assert_eq!(at(julian, leap_day), Some(0));
        assert_eq!(at(julian, march_first - 1), Some(0));
        assert_eq!(at(julian, march_first), Some(3600));
        assert_eq!(at(julian, march_2027 - 1), Some(0));
        assert_eq!(at(julian, march_2027), Some(3600));
        // Day 59 (from 0) is February 29 in a leap year, March 1 otherwise.
        let plain = "AAA0BBB,59/0,300/0";
        assert_eq!(at(plain, leap_day - 1), Some(0));
        assert_eq!(at(plain, leap_day), Some(3600));
        assert_eq!(at(plain, march_2027 - 1), Some(0));
        assert_eq!(at(plain, march_2027), Some(3600));
    }

    #[test]
    fn week_5_is_the_last_such_day_of_the_month() {
        // The last Sunday of March 2026 is the 29th, of October the 25th; the
        // first Sunday of October is the 4th.
        assert_eq!(
            RuleDate::Weekday {
                month: 3,
                week: 5,
                day: 0
            }
            .day_in(2026),
            days_from_civil(2026, 3, 29)
        );
        assert_eq!(
            RuleDate::Weekday {
                month: 10,
                week: 5,
                day: 0
            }
            .day_in(2026),
            days_from_civil(2026, 10, 25)
        );
        assert_eq!(
            RuleDate::Weekday {
                month: 10,
                week: 1,
                day: 0
            }
            .day_in(2026),
            days_from_civil(2026, 10, 4)
        );
        // February 2026 has four Sundays, the last the 22nd; February 2032, a
        // leap year whose February starts on a Sunday, has five, the last the
        // 29th.
        assert_eq!(
            RuleDate::Weekday {
                month: 2,
                week: 5,
                day: 0
            }
            .day_in(2026),
            days_from_civil(2026, 2, 22)
        );
        assert_eq!(
            RuleDate::Weekday {
                month: 2,
                week: 5,
                day: 0
            }
            .day_in(2032),
            days_from_civil(2032, 2, 29)
        );
    }

    #[test]
    fn the_calendar_counts_from_the_epoch() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(days_from_civil(1969, 12, 31), -1);
        assert_eq!(
            days_from_civil(2026, 1, 15),
            JANUARY.div_euclid(SECONDS_PER_DAY)
        );
        for (days, year) in [
            (0, 1970),
            (-1, 1969),
            (11_016, 2000),
            (11_017, 2000),
            (20_468, 2026),
        ] {
            assert_eq!(year_of_day(days), year, "{days}");
        }
        for year in [1600, 1900, 1999, 2000, 2024, 2026, 2100] {
            assert_eq!(year_of_day(days_from_civil(year, 1, 1)), year);
            assert_eq!(year_of_day(days_from_civil(year, 12, 31)), year);
        }
        // 1970-01-01 was a Thursday, 2026-11-15 a Sunday.
        assert_eq!(weekday(0), 4);
        assert_eq!(weekday(days_from_civil(2026, 11, 15)), 0);
    }

    #[test]
    fn the_far_ends_of_time_do_not_overflow() {
        let paris = "CET-1CEST,M3.5.0,M10.5.0/3";
        // The local time overflows: no offset rather than a wrong one.
        assert_eq!(at(paris, i64::MAX), None);
        // Some 292 billion years ago, on one side of the rule or the other.
        assert!(matches!(at(paris, i64::MIN), None | Some(3600 | 7200)));
        assert_eq!(at("UTC0", i64::MAX), Some(0));
        assert_eq!(at("UTC0", i64::MIN), Some(0));
    }

    /// A version 2 TZif file with real records in its 64-bit block: the
    /// `transitions` (a time and the index of its type), the `types`' offsets,
    /// then the footer `tz`. Its version 1 block holds one type alone.
    fn tzif_with(transitions: &[(i64, u8)], types: &[i32], tz: &str) -> Vec<u8> {
        let mut bytes = header_bytes(b'2', [0, 0, 0, 0, 1, 1]);
        bytes.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0]);
        let count = |n: usize| u32::try_from(n).unwrap();
        bytes.extend(header_bytes(
            b'2',
            [0, 0, 0, count(transitions.len()), count(types.len()), 1],
        ));
        for (time, _) in transitions {
            bytes.extend_from_slice(&time.to_be_bytes());
        }
        bytes.extend(transitions.iter().map(|(_, index)| *index));
        for offset in types {
            bytes.extend_from_slice(&offset.to_be_bytes());
            bytes.extend_from_slice(&[0, 0]);
        }
        bytes.push(0);
        bytes.extend_from_slice(format!("\n{tz}\n").as_bytes());
        bytes
    }

    #[test]
    fn the_transitions_give_the_offset_until_the_last_then_the_footer() {
        // Africa/Casablanca's shape: +01, with spells of +00, written as
        // transitions; the footer, +00, holds after the last one.
        let (a, b, c) = (1_000, 2_000, 3_000);
        let file = tzif_with(&[(a, 1), (b, 0), (c, 1)], &[0, 3600], "<+00>0");
        let cases = [
            (a - 1, 0),
            (a, 3600),
            (b - 1, 3600),
            (b, 0),
            (c - 1, 0),
            (c, 0),
            (i64::MAX, 0),
        ];
        for (time, expected) in cases {
            assert_eq!(file_offset_at(&file, time), Some(expected), "at {time}");
        }
        // With an empty footer the last transition's type holds.
        let file = tzif_with(&[(a, 1)], &[0, 3600], "");
        assert_eq!(file_offset_at(&file, a - 1), Some(0));
        assert_eq!(file_offset_at(&file, i64::MAX), Some(3600));
        // With no transition, the footer's rule holds at every time.
        let file = tzif_with(&[], &[0], "CET-1CEST,M3.5.0,M10.5.0/3");
        assert_eq!(file_offset_at(&file, JANUARY), Some(3600));
        assert_eq!(file_offset_at(&file, JULY), Some(7200));
    }

    #[test]
    fn a_file_whose_records_do_not_hold_together_has_no_offset() {
        // A transition names a type the file does not have.
        let file = tzif_with(&[(1_000, 2)], &[0, 3600], "");
        assert_eq!(file_offset_at(&file, 2_000), None);
        assert_eq!(file_offset_at(&file, 500), Some(0));
        // No type at all.
        let file = tzif_with(&[], &[], "UTC0");
        assert_eq!(file_offset_at(&file, 0), None);
        // A type beyond 25 hours.
        let file = tzif_with(&[], &[25 * 3600], "");
        assert_eq!(file_offset_at(&file, 0), None);
        let file = tzif_with(&[], &[i32::MIN], "");
        assert_eq!(file_offset_at(&file, 0), None);
        let file = tzif_with(&[], &[-(25 * 3600 - 1)], "");
        assert_eq!(file_offset_at(&file, 0), Some(-(25 * 3600 - 1)));
        // The footer is needed and is not a full rule.
        let file = tzif_with(&[(1_000, 0)], &[3600], "CET-1CEST");
        assert_eq!(file_offset_at(&file, 500), Some(3600));
        assert_eq!(file_offset_at(&file, 2_000), None);
    }

    fn database() -> (TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("zoneinfo");
        fs::create_dir_all(path.join("Europe")).unwrap();
        (dir, path)
    }

    fn zone(text: &str) -> ZoneName {
        ZoneName::parse(text).unwrap()
    }

    #[test]
    fn a_zone_reads_its_offset_from_its_file() {
        let (_dir, path) = database();
        fs::write(
            path.join("Europe/Paris"),
            tzif_with(&[], &[3600], "CET-1CEST,M3.5.0,M10.5.0/3"),
        )
        .unwrap();
        assert_eq!(offset_at(&path, &zone("Europe/Paris"), JANUARY), Some(3600));
        assert_eq!(offset_at(&path, &zone("Europe/Paris"), JULY), Some(7200));
    }

    #[test]
    fn a_zone_whose_file_is_missing_or_unreadable_has_no_offset() {
        let (_dir, path) = database();
        fs::write(path.join("Europe/Junk"), b"not a TZif file\nUTC0\n").unwrap();
        fs::write(path.join("Europe/Empty"), tzif(b'2', COUNTS, b"\n\n")).unwrap();
        fs::write(
            path.join("Europe/Huge"),
            tzif(b'2', [0, 0, 0, 0, 1, 70_000], b"\nUTC0\n"),
        )
        .unwrap();
        fs::create_dir(path.join("Europe/Folder")).unwrap();
        for name in [
            "Europe/Missing",
            "Europe/Junk",
            "Europe/Empty",
            "Europe/Huge",
            "Europe/Folder",
        ] {
            assert_eq!(offset_at(&path, &zone(name), JANUARY), None, "{name}");
        }
    }

    #[test]
    fn the_system_database_gives_the_offsets_it_is_known_for() {
        // Only where the machine has the database (it is not part of the tests).
        let system = Path::new("/usr/share/zoneinfo");
        if !system.join("Europe/Paris").is_file() {
            return;
        }
        let cases = [
            ("Europe/Paris", JANUARY, 3600),
            ("Europe/Paris", JULY, 7200),
            ("Europe/Dublin", JANUARY, 0),
            ("Europe/Dublin", JULY, 3600),
            // Ramadan of 2026 falls in February: +00 then, +01 in January.
            ("Africa/Casablanca", JANUARY, 3600),
            ("Africa/Casablanca", FEBRUARY, 0),
            ("Australia/Lord_Howe", JANUARY, 11 * 3600),
            ("Australia/Lord_Howe", JULY, 10 * 3600 + 30 * 60),
            ("Australia/Sydney", JANUARY, 11 * 3600),
            ("Australia/Sydney", JULY, 10 * 3600),
            ("America/Santiago", JANUARY, -3 * 3600),
            ("America/Santiago", JULY, -4 * 3600),
            ("America/Sao_Paulo", JULY, -3 * 3600),
            ("America/New_York", JANUARY, -5 * 3600),
            ("America/New_York", JULY, -4 * 3600),
            ("Asia/Kolkata", JULY, 19800),
            ("UTC", JULY, 0),
        ];
        for (name, time, expected) in cases {
            assert_eq!(
                offset_at(system, &zone(name), time),
                Some(expected),
                "{name} at {time}"
            );
        }
    }

    #[test]
    fn zone_tab_names_each_zone_s_country() {
        let (_dir, path) = database();
        let text = "# tzdb timezone descriptions\n\
                    #\tcomment\tline\n\
                    FR\t+4852+00220\tEurope/Paris\n\
                    US\t+404251-0740023\tAmerica/New_York\tEastern (most areas)\n\
                    CA\t+4339-07923\tAmerica/Toronto\tEastern - ON & QC (most areas)\n\
                    XX\t+0000+00000\tEurope/Paris\n\
                    fr\t+4852+00220\tEurope/Lowercase\n\
                    FRA\t+4852+00220\tEurope/Three\n\
                    DE\t+5230+01322\t../etc\n\
                    DE\t+5230+01322\n\
                    DE Europe/Berlin\n\
                    \n";
        fs::write(path.join("zone.tab"), text).unwrap();
        let countries = countries(&path);
        let pairs: Vec<(&str, &str)> = countries
            .iter()
            .map(|(zone, code)| (zone.as_str(), code.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("America/New_York", "US"),
                ("America/Toronto", "CA"),
                ("Europe/Paris", "FR"),
            ]
        );
    }

    #[test]
    fn a_missing_or_broken_zone_tab_names_no_country() {
        let (_dir, path) = database();
        assert!(countries(&path).is_empty());
        fs::write(
            path.join("zone.tab"),
            b"FR\t+4852+00220\tEurope/Paris\xff\n",
        )
        .unwrap();
        assert!(countries(&path).is_empty());
        fs::remove_file(path.join("zone.tab")).unwrap();
        fs::create_dir(path.join("zone.tab")).unwrap();
        assert!(countries(&path).is_empty());
    }

    #[test]
    fn the_system_zone_tab_names_the_countries_it_is_known_for() {
        let system = Path::new("/usr/share/zoneinfo");
        if !system.join("zone.tab").is_file() {
            return;
        }
        let countries = countries(system);
        for (name, code) in [
            ("Europe/Paris", "FR"),
            ("America/New_York", "US"),
            ("America/Toronto", "CA"),
            ("Australia/Sydney", "AU"),
            ("Asia/Kolkata", "IN"),
        ] {
            assert_eq!(
                countries.get(name).map(String::as_str),
                Some(code),
                "{name}"
            );
        }
        assert_eq!(countries.get("UTC"), None);
    }
}

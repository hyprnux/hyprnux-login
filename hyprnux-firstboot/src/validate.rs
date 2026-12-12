//! Validated values: every text the engine accepts from outside is parsed
//! once into one of these types, and a value that exists is a value that
//! passed its rules. Every `parse` function is pure.

use std::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::Zeroizing;

/// The rule a value broke. The error carries a position or a limit, never any
/// part of the value, so it is safe to log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ValueError {
    /// The value is empty.
    #[error("empty")]
    Empty,
    /// The value is longer than `max` (bytes or characters, as the type says).
    #[error("longer than {max}")]
    TooLong {
        /// The longest accepted length.
        max: usize,
    },
    /// The value is shorter than `min` characters.
    #[error("shorter than {min} characters")]
    TooShort {
        /// The shortest accepted length, in characters.
        min: usize,
    },
    /// The character at the zero-based index `at` is not allowed there.
    #[error("character {at} is not allowed")]
    BadChar {
        /// Zero-based character index of the first offending character.
        at: usize,
    },
    /// The characters are allowed but not arranged as the type requires.
    #[error("wrong shape")]
    BadShape,
    /// The value is well formed but is a name the engine keeps for itself.
    #[error("reserved")]
    Reserved,
    /// The value starts or ends with whitespace.
    #[error("leading or trailing whitespace")]
    LeadingOrTrailingSpace,
    /// The value contains a NUL byte.
    #[error("contains a NUL byte")]
    HasNul,
    /// The bytes are not valid UTF-8.
    #[error("not valid UTF-8")]
    NotUtf8,
}

impl ValueError {
    /// The stable kebab-case code of this error.
    pub fn code(&self) -> &'static str {
        match self {
            ValueError::Empty => "empty",
            ValueError::TooLong { .. } => "too-long",
            ValueError::TooShort { .. } => "too-short",
            ValueError::BadChar { .. } => "bad-char",
            ValueError::BadShape => "bad-shape",
            ValueError::Reserved => "reserved",
            ValueError::LeadingOrTrailingSpace => "leading-or-trailing-space",
            ValueError::HasNul => "has-nul",
            ValueError::NotUtf8 => "not-utf8",
        }
    }
}

/// Longest user name, in characters (the `useradd` limit).
pub const USER_NAME_MAX: usize = 32;
/// Longest full name, in Unicode scalar values.
pub const FULL_NAME_MAX: usize = 64;
/// Longest host name label, in bytes (RFC 1123).
pub const HOSTNAME_MAX: usize = 63;
/// Longest locale name, in bytes.
pub const LOCALE_MAX: usize = 32;
/// Longest time zone name, in bytes.
pub const ZONE_MAX: usize = 64;
/// Most components in a time zone name (`America/Argentina/Buenos_Aires`).
pub const ZONE_MAX_COMPONENTS: usize = 3;
/// Longest keyboard layout or variant name, in bytes.
pub const LAYOUT_MAX: usize = 32;
/// Fewest characters in a new password.
pub const PASSWORD_MIN_CHARS: usize = 8;
/// Most bytes in a password or a disk passphrase.
pub const SECRET_MAX_BYTES: usize = 511;

/// Account names the wizard never creates.
const RESERVED_NAMES: &[&str] = &[
    "root", "nobody", "nogroup", "daemon", "bin", "sys", "sync", "games", "man", "lp", "mail",
    "news", "uucp", "proxy", "backup", "adm", "wheel", "sudo", "users", "dbus", "polkitd",
    "greeter",
];

/// Prefixes of the names the system and the distribution keep for services.
const RESERVED_PREFIXES: &[&str] = &["systemd-", "hyprnux"];

/// Implements `as_str` and `Display` for a validated text newtype.
macro_rules! text_newtype {
    ($name:ident) => {
        impl $name {
            /// The validated text.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

/// Implements the conversions that serde's `try_from`/`into` attributes use,
/// so deserializing re-runs `parse`.
macro_rules! string_conversions {
    ($name:ident) => {
        impl TryFrom<String> for $name {
            type Error = ValueError;

            fn try_from(text: String) -> Result<Self, Self::Error> {
                $name::parse(&text)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> String {
                value.0
            }
        }
    };
}

/// A login name: `^[a-z_][a-z0-9_-]{0,31}$`, none of the names the system or
/// the distribution keep (see [`UserName::parse`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct UserName(String);
text_newtype!(UserName);
string_conversions!(UserName);

impl UserName {
    /// Accepts `^[a-z_][a-z0-9_-]{0,31}$` and refuses the reserved names
    /// (`root`, `wheel`, `dbus`, ...) and every name starting with
    /// `systemd-` or `hyprnux`.
    pub fn parse(text: &str) -> Result<UserName, ValueError> {
        if text.is_empty() {
            return Err(ValueError::Empty);
        }
        if text.chars().count() > USER_NAME_MAX {
            return Err(ValueError::TooLong { max: USER_NAME_MAX });
        }
        for (at, ch) in text.chars().enumerate() {
            let allowed = if at == 0 {
                ch.is_ascii_lowercase() || ch == '_'
            } else {
                ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-'
            };
            if !allowed {
                return Err(ValueError::BadChar { at });
            }
        }
        let reserved = RESERVED_NAMES.contains(&text)
            || RESERVED_PREFIXES
                .iter()
                .any(|prefix| text.starts_with(prefix));
        if reserved {
            return Err(ValueError::Reserved);
        }
        Ok(UserName(text.to_owned()))
    }
}

/// The name of the person, as shown on the login screen (the GECOS field).
/// May be empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullName(String);
text_newtype!(FullName);

impl FullName {
    /// Accepts the empty string, or at most 64 Unicode scalar values without
    /// `:`, `,`, `=`, a control character, a bidirectional control or leading
    /// or trailing whitespace.
    pub fn parse(text: &str) -> Result<FullName, ValueError> {
        if text.chars().count() > FULL_NAME_MAX {
            return Err(ValueError::TooLong { max: FULL_NAME_MAX });
        }
        if let Some(at) = text.chars().position(is_forbidden_in_full_name) {
            return Err(ValueError::BadChar { at });
        }
        let edge_space = text.chars().next().is_some_and(char::is_whitespace)
            || text.chars().next_back().is_some_and(char::is_whitespace);
        if edge_space {
            return Err(ValueError::LeadingOrTrailingSpace);
        }
        Ok(FullName(text.to_owned()))
    }
}

/// True for a character the passwd field cannot hold or that reorders the
/// text it is displayed in.
fn is_forbidden_in_full_name(ch: char) -> bool {
    matches!(ch, ':' | ',' | '=') || ch.is_control() || is_bidi_control(ch)
}

/// True for a character that reorders the text it is displayed in.
pub(crate) fn is_bidi_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// A computer name: one RFC 1123 label, lowercase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hostname(String);
text_newtype!(Hostname);

impl Hostname {
    /// Accepts `^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$`.
    pub fn parse(text: &str) -> Result<Hostname, ValueError> {
        if text.is_empty() {
            return Err(ValueError::Empty);
        }
        if text.len() > HOSTNAME_MAX {
            return Err(ValueError::TooLong { max: HOSTNAME_MAX });
        }
        let allowed = |ch: char| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-';
        if let Some(at) = text.chars().position(|ch| !allowed(ch)) {
            return Err(ValueError::BadChar { at });
        }
        if text.starts_with('-') || text.ends_with('-') {
            return Err(ValueError::BadShape);
        }
        Ok(Hostname(text.to_owned()))
    }
}

/// A UTF-8 locale name such as `fr_FR.UTF-8`. Only the shape is checked here;
/// membership in the system's list is checked where the list is read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocaleName(String);
text_newtype!(LocaleName);

/// The charset suffix every accepted locale name carries.
const LOCALE_SUFFIX: &str = ".UTF-8";
/// The locale that names no language; the wizard never selects it.
const LOCALE_NEUTRAL: &str = "C.UTF-8";

impl LocaleName {
    /// Accepts `^[a-z]{2,3}(_[A-Z]{2})?(@[a-z]+)?\.UTF-8$` up to 32 bytes and
    /// refuses `C.UTF-8`.
    pub fn parse(text: &str) -> Result<LocaleName, ValueError> {
        if text.is_empty() {
            return Err(ValueError::Empty);
        }
        if text.len() > LOCALE_MAX {
            return Err(ValueError::TooLong { max: LOCALE_MAX });
        }
        if text == LOCALE_NEUTRAL {
            return Err(ValueError::Reserved);
        }
        let stem = text
            .strip_suffix(LOCALE_SUFFIX)
            .ok_or(ValueError::BadShape)?;
        let (head, modifier) = match stem.split_once('@') {
            Some((head, modifier)) => (head, Some(modifier)),
            None => (stem, None),
        };
        let (language, territory) = match head.split_once('_') {
            Some((language, territory)) => (language, Some(territory)),
            None => (head, None),
        };
        let language_ok =
            (2..=3).contains(&language.len()) && language.chars().all(|c| c.is_ascii_lowercase());
        let territory_ok =
            territory.is_none_or(|t| t.len() == 2 && t.chars().all(|c| c.is_ascii_uppercase()));
        let modifier_ok =
            modifier.is_none_or(|m| !m.is_empty() && m.chars().all(|c| c.is_ascii_lowercase()));
        if language_ok && territory_ok && modifier_ok {
            Ok(LocaleName(text.to_owned()))
        } else {
            Err(ValueError::BadShape)
        }
    }
}

/// An IANA time zone name such as `Europe/Paris`. Only the shape is checked
/// here; membership in the system's list is checked where the list is read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneName(String);
text_newtype!(ZoneName);

impl ZoneName {
    /// Accepts one to three components of `[A-Za-z0-9_+-]+` joined by `/`, at
    /// most 64 bytes, none empty, none equal to `.` or `..`, none starting
    /// with `-`.
    pub fn parse(text: &str) -> Result<ZoneName, ValueError> {
        if text.is_empty() {
            return Err(ValueError::Empty);
        }
        if text.len() > ZONE_MAX {
            return Err(ValueError::TooLong { max: ZONE_MAX });
        }
        let mut components = 0;
        let mut offset = 0;
        for component in text.split('/') {
            components += 1;
            if components > ZONE_MAX_COMPONENTS {
                return Err(ValueError::BadShape);
            }
            check_zone_component(component, offset)?;
            offset += component.chars().count() + 1;
        }
        Ok(ZoneName(text.to_owned()))
    }
}

/// Checks one component of a zone name. `offset` is the character index of
/// the component's first character in the whole name.
fn check_zone_component(component: &str, offset: usize) -> Result<(), ValueError> {
    if component.is_empty() || component == "." || component == ".." || component.starts_with('-') {
        return Err(ValueError::BadShape);
    }
    let allowed = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '+' | '-');
    match component.chars().position(|ch| !allowed(ch)) {
        Some(at) => Err(ValueError::BadChar { at: offset + at }),
        None => Ok(()),
    }
}

/// A keyboard layout name such as `fr`. Only the shape is checked here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct LayoutName(String);
text_newtype!(LayoutName);
string_conversions!(LayoutName);

impl LayoutName {
    /// Accepts `^[a-z0-9_]{1,32}$`.
    pub fn parse(text: &str) -> Result<LayoutName, ValueError> {
        check_identifier(text, |ch| {
            ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_'
        })?;
        Ok(LayoutName(text.to_owned()))
    }
}

/// A keyboard variant name such as `oss`. Only the shape is checked here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantName(String);
text_newtype!(VariantName);

impl VariantName {
    /// Accepts `^[A-Za-z0-9_-]{1,32}$`.
    pub fn parse(text: &str) -> Result<VariantName, ValueError> {
        check_identifier(text, |ch| {
            ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'
        })?;
        Ok(VariantName(text.to_owned()))
    }
}

/// Shared rule of the layout and variant names: 1 to [`LAYOUT_MAX`] bytes,
/// every character accepted by `allowed`.
fn check_identifier(text: &str, allowed: impl Fn(char) -> bool) -> Result<(), ValueError> {
    if text.is_empty() {
        return Err(ValueError::Empty);
    }
    if text.len() > LAYOUT_MAX {
        return Err(ValueError::TooLong { max: LAYOUT_MAX });
    }
    match text.chars().position(|ch| !allowed(ch)) {
        Some(at) => Err(ValueError::BadChar { at }),
        None => Ok(()),
    }
}

/// A password or a disk passphrase. It is wiped when dropped, cannot be
/// cloned, serialized or displayed, and its `Debug` form hides the content.
pub struct Secret(Zeroizing<Vec<u8>>);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

impl Secret {
    /// A new account password: valid UTF-8, no NUL byte, at least 8
    /// characters, at most 511 bytes.
    pub fn new_password(bytes: Zeroizing<Vec<u8>>) -> Result<Secret, ValueError> {
        let text = check_secret_text(&bytes)?;
        if text.chars().count() < PASSWORD_MIN_CHARS {
            return Err(ValueError::TooShort {
                min: PASSWORD_MIN_CHARS,
            });
        }
        Ok(Secret(bytes))
    }

    /// An existing disk passphrase, whatever it was: valid UTF-8, no NUL
    /// byte, 1 to 511 bytes.
    pub fn new_old_key(bytes: Zeroizing<Vec<u8>>) -> Result<Secret, ValueError> {
        if bytes.is_empty() {
            return Err(ValueError::Empty);
        }
        check_secret_text(&bytes)?;
        Ok(Secret(bytes))
    }

    /// The secret's bytes. The caller must not copy them anywhere that is not
    /// wiped.
    pub fn expose(&self) -> &[u8] {
        &self.0
    }
}

/// The rules every secret shares: at most 511 bytes, valid UTF-8, no NUL.
fn check_secret_text(bytes: &[u8]) -> Result<&str, ValueError> {
    if bytes.len() > SECRET_MAX_BYTES {
        return Err(ValueError::TooLong {
            max: SECRET_MAX_BYTES,
        });
    }
    let text = std::str::from_utf8(bytes).map_err(|_| ValueError::NotUtf8)?;
    if bytes.contains(&0) {
        return Err(ValueError::HasNul);
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(text: &str) -> Zeroizing<Vec<u8>> {
        Zeroizing::new(text.as_bytes().to_vec())
    }

    #[test]
    fn user_name_accepts() {
        for name in [
            "a",
            "_",
            "ada",
            "j_t",
            "a-b",
            "a1",
            "_a",
            "user_name-1",
            "a".repeat(31).as_str(),
            "a".repeat(32).as_str(),
        ] {
            assert_eq!(
                UserName::parse(name).map(|n| n.to_string()),
                Ok(name.into())
            );
        }
    }

    #[test]
    fn user_name_refuses() {
        let cases: Vec<(String, ValueError)> = vec![
            (String::new(), ValueError::Empty),
            ("a".repeat(33), ValueError::TooLong { max: 32 }),
            ("1abc".into(), ValueError::BadChar { at: 0 }),
            ("-abc".into(), ValueError::BadChar { at: 0 }),
            ("Abc".into(), ValueError::BadChar { at: 0 }),
            ("abC".into(), ValueError::BadChar { at: 2 }),
            ("ab c".into(), ValueError::BadChar { at: 2 }),
            ("ab.c".into(), ValueError::BadChar { at: 2 }),
            ("é".into(), ValueError::BadChar { at: 0 }),
            ("ab:c".into(), ValueError::BadChar { at: 2 }),
            ("ab\n".into(), ValueError::BadChar { at: 2 }),
            ("root".into(), ValueError::Reserved),
            ("nobody".into(), ValueError::Reserved),
            ("wheel".into(), ValueError::Reserved),
            ("greeter".into(), ValueError::Reserved),
            ("systemd-foo".into(), ValueError::Reserved),
            ("systemd-".into(), ValueError::Reserved),
            ("hyprnux".into(), ValueError::Reserved),
            ("hyprnux-x".into(), ValueError::Reserved),
            ("hyprnuxer".into(), ValueError::Reserved),
        ];
        for (name, error) in cases {
            assert_eq!(UserName::parse(&name), Err(error), "{name:?}");
        }
    }

    #[test]
    fn every_reserved_name_is_refused() {
        for name in RESERVED_NAMES {
            assert_eq!(UserName::parse(name), Err(ValueError::Reserved), "{name}");
        }
        for prefix in RESERVED_PREFIXES {
            let name = format!("{prefix}x");
            assert_eq!(UserName::parse(&name), Err(ValueError::Reserved), "{name}");
        }
    }

    #[test]
    fn user_name_serde_revalidates() {
        let name = UserName::parse("ada").unwrap();
        assert_eq!(serde_json::to_string(&name).unwrap(), "\"ada\"");
        let back: UserName = serde_json::from_str("\"ada\"").unwrap();
        assert_eq!(back, name);
        assert!(serde_json::from_str::<UserName>("\"root\"").is_err());
        assert!(serde_json::from_str::<UserName>("\"Bad Name\"").is_err());
        assert!(serde_json::from_str::<UserName>("1").is_err());
    }

    #[test]
    fn full_name_accepts() {
        for name in [
            "",
            "Ada T",
            "Adèle Têtu",
            "李小龍",
            "O'Brien-Smith Jr.",
            "a b  c",
            "é".repeat(64).as_str(),
        ] {
            assert_eq!(
                FullName::parse(name).map(|n| n.to_string()),
                Ok(name.into())
            );
        }
    }

    #[test]
    fn full_name_refuses() {
        let cases: Vec<(String, ValueError)> = vec![
            ("é".repeat(65), ValueError::TooLong { max: 64 }),
            ("a:b".into(), ValueError::BadChar { at: 1 }),
            ("a,b".into(), ValueError::BadChar { at: 1 }),
            ("a=b".into(), ValueError::BadChar { at: 1 }),
            ("a\nb".into(), ValueError::BadChar { at: 1 }),
            ("a\tb".into(), ValueError::BadChar { at: 1 }),
            ("a\0b".into(), ValueError::BadChar { at: 1 }),
            ("a\u{7f}b".into(), ValueError::BadChar { at: 1 }),
            ("a\u{9b}b".into(), ValueError::BadChar { at: 1 }),
            ("a\u{061C}b".into(), ValueError::BadChar { at: 1 }),
            ("a\u{200E}b".into(), ValueError::BadChar { at: 1 }),
            ("a\u{200F}b".into(), ValueError::BadChar { at: 1 }),
            ("a\u{202A}b".into(), ValueError::BadChar { at: 1 }),
            ("a\u{202E}b".into(), ValueError::BadChar { at: 1 }),
            ("a\u{2066}b".into(), ValueError::BadChar { at: 1 }),
            ("a\u{2069}b".into(), ValueError::BadChar { at: 1 }),
            (" a".into(), ValueError::LeadingOrTrailingSpace),
            ("a ".into(), ValueError::LeadingOrTrailingSpace),
            (" ".into(), ValueError::LeadingOrTrailingSpace),
            ("\u{3000}a".into(), ValueError::LeadingOrTrailingSpace),
        ];
        for (name, error) in cases {
            assert_eq!(FullName::parse(&name), Err(error), "{name:?}");
        }
    }

    #[test]
    fn full_name_bounds_count_characters_not_bytes() {
        let sixty_four = "é".repeat(FULL_NAME_MAX);
        assert!(sixty_four.len() > FULL_NAME_MAX);
        assert!(FullName::parse(&sixty_four).is_ok());
        assert!(FullName::parse(&format!("{sixty_four}é")).is_err());
    }

    #[test]
    fn hostname_accepts() {
        for name in ["a", "0", "host", "my-host", "a1-b2", "9lives"] {
            assert_eq!(
                Hostname::parse(name).map(|h| h.to_string()),
                Ok(name.into())
            );
        }
        assert!(Hostname::parse(&"a".repeat(63)).is_ok());
        let long_with_dashes = format!("a{}b", "-".repeat(61));
        assert!(Hostname::parse(&long_with_dashes).is_ok());
    }

    #[test]
    fn hostname_refuses() {
        let cases: Vec<(String, ValueError)> = vec![
            (String::new(), ValueError::Empty),
            ("a".repeat(64), ValueError::TooLong { max: 63 }),
            ("-a".into(), ValueError::BadShape),
            ("a-".into(), ValueError::BadShape),
            ("-".into(), ValueError::BadShape),
            ("Host".into(), ValueError::BadChar { at: 0 }),
            ("ho_st".into(), ValueError::BadChar { at: 2 }),
            ("ho st".into(), ValueError::BadChar { at: 2 }),
            ("ho.st".into(), ValueError::BadChar { at: 2 }),
            ("hôst".into(), ValueError::BadChar { at: 1 }),
        ];
        for (name, error) in cases {
            assert_eq!(Hostname::parse(&name), Err(error), "{name:?}");
        }
    }

    #[test]
    fn locale_accepts() {
        for name in [
            "fr_FR.UTF-8",
            "en_US.UTF-8",
            "de.UTF-8",
            "ast_ES.UTF-8",
            "sr_RS@latin.UTF-8",
            "ca_ES@valencia.UTF-8",
            "aa.UTF-8",
        ] {
            assert_eq!(
                LocaleName::parse(name).map(|l| l.to_string()),
                Ok(name.into())
            );
        }
    }

    #[test]
    fn locale_refuses() {
        let cases: Vec<(String, ValueError)> = vec![
            (String::new(), ValueError::Empty),
            ("C.UTF-8".into(), ValueError::Reserved),
            ("a".repeat(33), ValueError::TooLong { max: 32 }),
            ("fr_FR".into(), ValueError::BadShape),
            ("fr_FR.utf8".into(), ValueError::BadShape),
            ("fr_FR.UTF8".into(), ValueError::BadShape),
            ("fr_FR.ISO-8859-1".into(), ValueError::BadShape),
            ("f_FR.UTF-8".into(), ValueError::BadShape),
            ("frxx_FR.UTF-8".into(), ValueError::BadShape),
            ("FR_FR.UTF-8".into(), ValueError::BadShape),
            ("fr_fr.UTF-8".into(), ValueError::BadShape),
            ("fr_FRA.UTF-8".into(), ValueError::BadShape),
            ("fr_F.UTF-8".into(), ValueError::BadShape),
            ("fr_.UTF-8".into(), ValueError::BadShape),
            ("fr@.UTF-8".into(), ValueError::BadShape),
            ("fr@Euro.UTF-8".into(), ValueError::BadShape),
            ("fr@euro_FR.UTF-8".into(), ValueError::BadShape),
            (".UTF-8".into(), ValueError::BadShape),
            ("fr_FR.UTF-8 ".into(), ValueError::BadShape),
            ("../x.UTF-8".into(), ValueError::BadShape),
        ];
        for (name, error) in cases {
            assert_eq!(LocaleName::parse(&name), Err(error), "{name:?}");
        }
        assert!(LocaleName::parse(&format!("{}.UTF-8", "a".repeat(26))).is_err());
    }

    #[test]
    fn locale_length_boundary_is_32_bytes() {
        // 32 bytes: "fr_FR@" + 20 letters + ".UTF-8".
        let at_limit = format!("fr_FR@{}.UTF-8", "a".repeat(20));
        assert_eq!(at_limit.len(), 32);
        assert!(LocaleName::parse(&at_limit).is_ok());
        let over = format!("fr_FR@{}.UTF-8", "a".repeat(21));
        assert_eq!(
            LocaleName::parse(&over),
            Err(ValueError::TooLong { max: 32 })
        );
    }

    #[test]
    fn zone_accepts() {
        for name in [
            "UTC",
            "Europe/Paris",
            "America/Argentina/Buenos_Aires",
            "Etc/GMT+5",
            "Etc/GMT-14",
            "America/Port-au-Prince",
            "America/Indiana/Knox",
            "a",
        ] {
            assert_eq!(
                ZoneName::parse(name).map(|z| z.to_string()),
                Ok(name.into())
            );
        }
        let at_limit = format!("{}/{}", "a".repeat(31), "b".repeat(32));
        assert_eq!(at_limit.len(), 64);
        assert!(ZoneName::parse(&at_limit).is_ok());
    }

    #[test]
    fn zone_refuses() {
        let cases: Vec<(String, ValueError)> = vec![
            (String::new(), ValueError::Empty),
            (
                format!("{}/{}", "a".repeat(32), "b".repeat(32)),
                ValueError::TooLong { max: 64 },
            ),
            ("/".into(), ValueError::BadShape),
            ("/Paris".into(), ValueError::BadShape),
            ("Europe/".into(), ValueError::BadShape),
            ("Europe//Paris".into(), ValueError::BadShape),
            (".".into(), ValueError::BadShape),
            ("..".into(), ValueError::BadShape),
            ("../etc".into(), ValueError::BadShape),
            ("Europe/..".into(), ValueError::BadShape),
            ("a/b/c/d".into(), ValueError::BadShape),
            ("-Europe/Paris".into(), ValueError::BadShape),
            ("Europe/-Paris".into(), ValueError::BadShape),
            ("Europe/Pa ris".into(), ValueError::BadChar { at: 9 }),
            ("Europe/Paris\n".into(), ValueError::BadChar { at: 12 }),
            ("Europe\\Paris".into(), ValueError::BadChar { at: 6 }),
            ("Europe/Pàris".into(), ValueError::BadChar { at: 8 }),
            ("a.b".into(), ValueError::BadChar { at: 1 }),
        ];
        for (name, error) in cases {
            assert_eq!(ZoneName::parse(&name), Err(error), "{name:?}");
        }
    }

    #[test]
    fn layout_accepts_and_refuses() {
        for name in ["us", "fr", "latam", "a1_b", "a".repeat(32).as_str()] {
            assert_eq!(
                LayoutName::parse(name).map(|l| l.to_string()),
                Ok(name.into())
            );
        }
        let cases: Vec<(String, ValueError)> = vec![
            (String::new(), ValueError::Empty),
            ("a".repeat(33), ValueError::TooLong { max: 32 }),
            ("US".into(), ValueError::BadChar { at: 0 }),
            ("a-b".into(), ValueError::BadChar { at: 1 }),
            ("a b".into(), ValueError::BadChar { at: 1 }),
            ("a/b".into(), ValueError::BadChar { at: 1 }),
            ("é".into(), ValueError::BadChar { at: 0 }),
        ];
        for (name, error) in cases {
            assert_eq!(LayoutName::parse(&name), Err(error), "{name:?}");
        }
    }

    #[test]
    fn layout_serde_revalidates() {
        let layout = LayoutName::parse("fr").unwrap();
        assert_eq!(serde_json::to_string(&layout).unwrap(), "\"fr\"");
        assert_eq!(
            serde_json::from_str::<LayoutName>("\"fr\"").unwrap(),
            layout
        );
        assert!(serde_json::from_str::<LayoutName>("\"FR\"").is_err());
    }

    #[test]
    fn variant_accepts_and_refuses() {
        for name in [
            "oss",
            "intl",
            "altgr-intl",
            "Dvorak_1",
            "A".repeat(32).as_str(),
        ] {
            assert_eq!(
                VariantName::parse(name).map(|v| v.to_string()),
                Ok(name.into())
            );
        }
        let cases: Vec<(String, ValueError)> = vec![
            (String::new(), ValueError::Empty),
            ("a".repeat(33), ValueError::TooLong { max: 32 }),
            ("a b".into(), ValueError::BadChar { at: 1 }),
            ("a/b".into(), ValueError::BadChar { at: 1 }),
            ("a.b".into(), ValueError::BadChar { at: 1 }),
            ("é".into(), ValueError::BadChar { at: 0 }),
        ];
        for (name, error) in cases {
            assert_eq!(VariantName::parse(&name), Err(error), "{name:?}");
        }
    }

    #[test]
    fn password_boundaries() {
        assert_eq!(
            Secret::new_password(bytes("1234567")).unwrap_err(),
            ValueError::TooShort { min: 8 }
        );
        assert!(Secret::new_password(bytes("12345678")).is_ok());
        assert!(Secret::new_password(bytes(&"a".repeat(511))).is_ok());
        assert_eq!(
            Secret::new_password(bytes(&"a".repeat(512))).unwrap_err(),
            ValueError::TooLong { max: 511 }
        );
    }

    #[test]
    fn password_length_counts_characters_for_the_minimum_and_bytes_for_the_maximum() {
        // Eight two-byte characters: 8 chars, 16 bytes.
        assert!(Secret::new_password(bytes("éééééééé")).is_ok());
        assert_eq!(
            Secret::new_password(bytes("ééééééé")).unwrap_err(),
            ValueError::TooShort { min: 8 }
        );
        // 256 two-byte characters are 512 bytes.
        assert_eq!(
            Secret::new_password(bytes(&"é".repeat(256))).unwrap_err(),
            ValueError::TooLong { max: 511 }
        );
        assert!(Secret::new_password(bytes(&"é".repeat(255))).is_ok());
    }

    #[test]
    fn password_refuses_nul_and_invalid_utf8() {
        assert_eq!(
            Secret::new_password(bytes("abcd\0efgh")).unwrap_err(),
            ValueError::HasNul
        );
        assert_eq!(
            Secret::new_password(Zeroizing::new(vec![0xff; 12])).unwrap_err(),
            ValueError::NotUtf8
        );
        assert_eq!(
            Secret::new_password(Zeroizing::new(Vec::new())).unwrap_err(),
            ValueError::TooShort { min: 8 }
        );
    }

    #[test]
    fn password_accepts_spaces_and_unicode_untouched() {
        let secret = Secret::new_password(bytes("  pass wörd 🔑 ")).unwrap();
        assert_eq!(secret.expose(), "  pass wörd 🔑 ".as_bytes());
    }

    #[test]
    fn old_key_boundaries() {
        assert_eq!(
            Secret::new_old_key(Zeroizing::new(Vec::new())).unwrap_err(),
            ValueError::Empty
        );
        assert!(Secret::new_old_key(bytes("a")).is_ok());
        assert!(Secret::new_old_key(bytes(&"a".repeat(511))).is_ok());
        assert_eq!(
            Secret::new_old_key(bytes(&"a".repeat(512))).unwrap_err(),
            ValueError::TooLong { max: 511 }
        );
        assert_eq!(
            Secret::new_old_key(bytes("a\0b")).unwrap_err(),
            ValueError::HasNul
        );
        assert_eq!(
            Secret::new_old_key(Zeroizing::new(vec![0xc3])).unwrap_err(),
            ValueError::NotUtf8
        );
    }

    #[test]
    fn secret_debug_hides_the_content() {
        let secret = Secret::new_password(bytes("hunter2hunter2")).unwrap();
        assert_eq!(format!("{secret:?}"), "Secret(<redacted>)");
        assert_eq!(format!("{secret:#?}"), "Secret(<redacted>)");
    }

    #[test]
    fn value_error_codes_are_stable_kebab_case() {
        let cases = [
            (ValueError::Empty, "empty"),
            (ValueError::TooLong { max: 1 }, "too-long"),
            (ValueError::TooShort { min: 1 }, "too-short"),
            (ValueError::BadChar { at: 0 }, "bad-char"),
            (ValueError::BadShape, "bad-shape"),
            (ValueError::Reserved, "reserved"),
            (
                ValueError::LeadingOrTrailingSpace,
                "leading-or-trailing-space",
            ),
            (ValueError::HasNul, "has-nul"),
            (ValueError::NotUtf8, "not-utf8"),
        ];
        for (error, code) in cases {
            assert_eq!(error.code(), code);
        }
    }
}

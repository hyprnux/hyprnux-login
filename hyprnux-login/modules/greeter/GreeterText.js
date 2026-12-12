.pragma library
.import "../../services/keyboard/KeyboardLogic.js" as KeyboardLogic

/**
 * Text hygiene for the login screen. Everything an admin can write
 * (look.message, legal.title/text) or the machine can report (/etc/hostname)
 * is cleaned here, then drawn as Text.PlainText. render-config already cleans
 * these (defence in depth), so this must never trust it. Pure: no QML types,
 * no I/O.
 */

/**
 * Unicode Cf (format) characters: bidi controls, zero-width marks, U+00AD,
 * U+FEFF, the tags block... QML's V4 engine does not know \p{...}, so the
 * general category is spelled out (Unicode 16; astral ranges as surrogate
 * pairs, the whole tags block U+E0000-U+E007F included).
 */
const _CF_RE = new RegExp("[\\u00ad\\u0600-\\u0605\\u061c\\u06dd\\u070f\\u0890\\u0891\\u08e2\\u180e"
    + "\\u200b-\\u200f\\u202a-\\u202e\\u2060-\\u2064\\u2066-\\u206f\\ufeff\\ufff9-\\ufffb]"
    + "|\\ud804[\\udcbd\\udccd]|\\ud80d[\\udc30-\\udc3f]|\\ud82f[\\udca0-\\udca3]"
    + "|\\ud834[\\udd73-\\udd7a]|\\udb40[\\udc00-\\udc7f]", "g");

/**
 * A single-purpose string for display: no format characters, no control
 * characters, trimmed, capped at `max` code points.
 *
 * @param {*} value anything; a non-string gives "".
 * @param {number} max maximum length in code points (never splits a surrogate pair).
 * @param {boolean} keepNewlines keep "\n" (CR and CRLF become "\n"), else "\n" becomes a space.
 * @returns {string}
 */
function clean(value, max, keepNewlines) {
    if (typeof value !== "string") return "";
    let s = value.replace(/\r\n?/g, "\n").replace(_CF_RE, "");
    s = s.replace(/[\u2028\u2029\t]/g, " ");
    if (!keepNewlines) s = s.replace(/\n/g, " ");
    s = s.replace(/[\u0000-\u0009\u000b-\u001f\u007f-\u009f]/g, "");
    s = s.trim();
    return _capCodePoints(s, max);
}

/** The first `max` code points of `s`. */
function _capCodePoints(s, max) {
    let count = 0;
    let i = 0;
    while (i < s.length && count < max) {
        let c = s.charCodeAt(i);
        i += (c >= 0xD800 && c <= 0xDBFF && i + 1 < s.length
              && s.charCodeAt(i + 1) >= 0xDC00 && s.charCodeAt(i + 1) <= 0xDFFF) ? 2 : 1;
        count++;
    }
    return s.slice(0, i).trim();
}

const _HOST_LABEL_RE = /^[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?$/;

/**
 * The machine name from /etc/hostname's text: the first line, trimmed, only
 * when it is a valid RFC 1123 host name (labels of 1-63 [A-Za-z0-9-] not
 * starting or ending with "-", dot-separated, at most 253 characters).
 *
 * @param {*} fileText
 * @returns {string} "" when unusable.
 */
function hostname(fileText) {
    if (typeof fileText !== "string") return "";
    let name = fileText.split(/\r\n|\r|\n/)[0].trim();
    if (name === "" || name.length > 253) return "";
    let labels = name.split(".");
    for (let i = 0; i < labels.length; i++) {
        if (!_HOST_LABEL_RE.test(labels[i])) return "";
    }
    return name;
}

/**
 * Wraps the AM/PM marker in a 12-hour pattern: a quoted literal on each side,
 * so stripMeridiem() can find and remove whatever the locale prints there
 * ("AM", "pm", "午前", "오후"...). Qt only reads `h` as a 12-hour value when
 * the pattern has an AP marker, so the marker has to stay in the pattern.
 */
const _MERIDIEM = "'\u0001'AP'\u0001'";

/**
 * Qt date-format pattern for the big clock. Its result goes to Qt's
 * toString(), then through stripMeridiem().
 *
 * "24h" is "HH:mm"; "12h" is a 12-hour "h:mm" whose AM/PM is dropped after
 * formatting (like the macOS/iOS lock screens); "auto" is the locale's short
 * time format minus seconds and time zone, its AM/PM marker (whatever case Qt
 * spells it in: "AP", "Ap", "ap", "A", "a") dropped after formatting; anything
 * unusable is "HH:mm".
 *
 * @param {string} format "auto" | "24h" | "12h"
 * @param {string} localeShortTimeFormat e.g. "h:mm:ss Ap"
 * @returns {string}
 */
function timePattern(format, localeShortTimeFormat) {
    if (format === "24h") return "HH:mm";
    if (format === "12h") return "h:mm " + _MERIDIEM;
    if (typeof localeShortTimeFormat !== "string") return "HH:mm";
    // Only the parts outside single quotes are pattern letters.
    let parts = localeShortTimeFormat.split("'");
    for (let i = 0; i < parts.length; i += 2) {
        parts[i] = parts[i]
            .replace(/[:.]s{1,2}/g, "")
            .replace(/\s*t{1,4}\s*/g, " ")
            .replace(/\s*(AP|Ap|aP|ap|A|a)\s*/g, " " + _MERIDIEM + " ");
    }
    let p = parts.join("'").replace(/\s+/g, " ").trim();
    return /[hH]/.test(p) && /m/.test(p) && (p.split("'").length % 2) === 1 ? p : "HH:mm";
}

/**
 * The clock's text as Qt formatted it with timePattern(): the AM/PM marker
 * and the blanks around it removed.
 *
 * @param {*} formatted
 * @returns {string}
 */
function stripMeridiem(formatted) {
    if (typeof formatted !== "string") return "";
    return formatted.replace(/\s*\u0001[^\u0001]*\u0001\s*/g, " ").trim();
}

/**
 * A keyboard layout's short name for a chip: the two- or three-letter
 * qualifier in parentheses ("English (US)" -> "US"), else the first two
 * letters of the first word ("French" -> "FR", "French (Bepo)" -> "FR").
 * Always upper case and plain text; "" for an empty or unusable name.
 *
 * @param {*} name hyprctl's active_keymap
 * @returns {string}
 */
function layoutShort(name) {
    // One rule for the login screen's chip and the bar's switcher (KeyboardLogic).
    return KeyboardLogic.layoutShort(name);
}

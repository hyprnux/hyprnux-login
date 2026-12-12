import QtQuick
import QtTest
import "../modules/greeter/GreeterText.js" as GreeterText

/** modules/greeter/GreeterText.js: text hygiene, host name, clock pattern. */
TestCase {
    name: "GreeterText"

    // -- clean() --

    function test_plain_text_passes_through_trimmed() {
        compare(GreeterText.clean("  If found, call 555-0100  ", 200, false), "If found, call 555-0100");
    }

    function test_non_strings_give_empty() {
        compare(GreeterText.clean(null, 10, false), "");
        compare(GreeterText.clean(undefined, 10, false), "");
        compare(GreeterText.clean(42, 10, true), "");
        compare(GreeterText.clean(["a"], 10, true), "");
    }

    function test_soft_hyphen_and_bom_are_removed() {
        // V4 has no \p{Cf}: the format class is an explicit table (see below).
        compare(GreeterText.clean("a­b﻿c", 10, false), "abc");
    }

    function test_every_format_character_of_unicode_16_is_removed() {
        // The Cf code points, as ranges [first, last].
        let ranges = [[0xad, 0xad], [0x600, 0x605], [0x61c, 0x61c], [0x6dd, 0x6dd], [0x70f, 0x70f], [0x890, 0x891], [0x8e2, 0x8e2],
            [0x180e, 0x180e], [0x200b, 0x200f], [0x202a, 0x202e], [0x2060, 0x2064], [0x2066, 0x206f], [0xfeff, 0xfeff], [0xfff9, 0xfffb],
            [0x110bd, 0x110bd], [0x110cd, 0x110cd], [0x13430, 0x1343f], [0x1bca0, 0x1bca3], [0x1d173, 0x1d17a], [0xe0001, 0xe0001], [0xe0020, 0xe007f]];
        for (let i = 0; i < ranges.length; i++)
            for (let cp = ranges[i][0]; cp <= ranges[i][1]; cp++)
                compare(GreeterText.clean("a" + String.fromCodePoint(cp) + "b", 10, false), "ab", "U+" + cp.toString(16));
    }

    function test_bidi_controls_are_removed() {
        compare(GreeterText.clean("a‮b‪c⁦d⁧e⁨f⁩g‎h‏i؜j", 50, false), "abcdefghij");
    }

    function test_zero_width_characters_are_removed() {
        compare(GreeterText.clean("a​b‌c‍d⁠e", 50, false), "abcde");
    }

    function test_the_tags_block_is_removed() {
        compare(GreeterText.clean("a\u{E0001}\u{E0041}\u{E007F}b", 50, false), "ab");
    }

    function test_line_and_paragraph_separators_become_spaces() {
        compare(GreeterText.clean("a b c", 50, true), "a b c");
        compare(GreeterText.clean("a b c", 50, false), "a b c");
    }

    function test_tabs_become_spaces() {
        compare(GreeterText.clean("a\tb", 50, true), "a b");
    }

    function test_c0_and_c1_controls_are_dropped() {
        compare(GreeterText.clean("a\u0000b\u0007c\u001bd\u007fe\u0080f\u0085g\u009fh", 50, true), "abcdefgh");
    }

    function test_newlines_are_kept_or_flattened() {
        compare(GreeterText.clean("a\nb", 50, true), "a\nb");
        compare(GreeterText.clean("a\nb", 50, false), "a b");
    }

    function test_cr_and_crlf_are_normalised() {
        compare(GreeterText.clean("a\r\nb\rc", 50, true), "a\nb\nc");
        compare(GreeterText.clean("a\r\nb\rc", 50, false), "a b c");
    }

    function test_a_raw_control_one_is_not_turned_into_a_newline() {
        compare(GreeterText.clean("a\u0001b", 50, true), "ab");
    }

    function test_the_cap_counts_code_points() {
        compare(GreeterText.clean("abcdef", 3, false), "abc");
        compare(GreeterText.clean("abcdef", 0, false), "");
    }

    function test_the_cap_never_splits_a_surrogate_pair() {
        let s = "\u{1F600}\u{1F601}\u{1F602}";
        compare(GreeterText.clean(s, 2, false), "\u{1F600}\u{1F601}");
        compare(GreeterText.clean(s, 3, false), s);
        compare(GreeterText.clean("a" + s, 2, false), "a\u{1F600}");
        compare(GreeterText.clean(s, 1, false), "\u{1F600}");
    }

    function test_removed_characters_do_not_count_toward_the_cap() {
        compare(GreeterText.clean("a​b​c", 3, false), "abc");
    }

    function test_a_cap_that_ends_on_a_space_is_trimmed() {
        compare(GreeterText.clean("ab cd", 3, false), "ab");
    }

    function test_the_text_of_a_notice_keeps_blank_lines() {
        compare(GreeterText.clean("Line 1\n\nLine 3\n", 4000, true), "Line 1\n\nLine 3");
    }

    // -- hostname() --

    function test_valid_host_names() {
        compare(GreeterText.hostname("hyprnux-laptop"), "hyprnux-laptop");
        compare(GreeterText.hostname("a"), "a");
        compare(GreeterText.hostname("host.example.org"), "host.example.org");
        compare(GreeterText.hostname("9host"), "9host");
    }

    function test_a_trailing_newline_and_spaces_are_trimmed() {
        compare(GreeterText.hostname("box\n"), "box");
        compare(GreeterText.hostname("box\r\n"), "box");
        compare(GreeterText.hostname("  box  \n"), "box");
    }

    function test_only_the_first_line_counts() {
        compare(GreeterText.hostname("box\nother\n"), "box");
        compare(GreeterText.hostname("\nbox"), "");
    }

    function test_invalid_host_names_are_empty() {
        let bad = ["", "\n", "-a", "a-", "a b", "a_b", ".a", "a.", "a..b", "a.-b", "a-.b", "héllo", "主机", "a/b", "a​b", 42, null];
        for (let i = 0; i < bad.length; i++)
            compare(GreeterText.hostname(bad[i]), "", String(bad[i]));
    }

    function test_label_length_limit() {
        let l63 = "a".repeat(63);
        compare(GreeterText.hostname(l63), l63);
        compare(GreeterText.hostname("a".repeat(64)), "");
        compare(GreeterText.hostname("x." + "a".repeat(64)), "");
    }

    function test_total_length_limit() {
        let l = "a".repeat(63);
        let h253 = [l, l, l, "a".repeat(61)].join(".");
        compare(h253.length, 253);
        compare(GreeterText.hostname(h253), h253);
        compare(GreeterText.hostname(h253 + "a"), "");
        let h254 = [l, l, l, "a".repeat(62)].join(".");
        compare(h254.length, 254);
        compare(GreeterText.hostname(h254), "");
    }

    // -- timePattern() and stripMeridiem(): checked on what Qt really renders --

    readonly property var afternoon: new Date(2026, 8, 30, 14, 5, 9)
    readonly property var midnight: new Date(2026, 8, 30, 0, 5, 9)
    readonly property var morning: new Date(2026, 8, 30, 9, 5, 9)

    /** What the big clock shows: the pattern through Qt, then stripMeridiem(). */
    function shown(format, localeName, when) {
        let l = Qt.locale(localeName);
        return GreeterText.stripMeridiem(l.toString(when, GreeterText.timePattern(format, l.timeFormat(Locale.ShortFormat))));
    }

    function test_24h() {
        compare(GreeterText.timePattern("24h", "h:mm AP"), "HH:mm");
        compare(shown("24h", "en_US", afternoon), "14:05");
        compare(shown("24h", "en_US", midnight), "00:05");
    }

    function test_12h_shows_twelve_hour_digits_and_no_am_pm() {
        compare(shown("12h", "en_US", afternoon), "2:05");
        compare(shown("12h", "en_US", midnight), "12:05");
        compare(shown("12h", "en_US", morning), "9:05");
        compare(shown("12h", "fr_FR", afternoon), "2:05");
        compare(shown("12h", "ko_KR", afternoon), "2:05");
        compare(shown("12h", "de_DE", afternoon), "2:05");
    }

    function test_auto_follows_a_12_hour_locale_without_am_pm() {
        // Qt 6 spells the marker "Ap": no stray "p" may stay.
        compare(shown("auto", "en_US", afternoon), "2:05");
        compare(shown("auto", "en_US", midnight), "12:05");
        compare(shown("auto", "ko_KR", afternoon), "2:05");
        compare(shown("auto", "ko_KR", morning), "9:05");
    }

    function test_auto_follows_a_24_hour_locale() {
        compare(shown("auto", "en_GB", afternoon), "14:05");
        compare(shown("auto", "fr_FR", afternoon), "14:05");
        compare(shown("auto", "de_DE", afternoon), "14:05");
        compare(shown("auto", "sv_SE", afternoon), "14:05");
    }

    function test_auto_leaves_no_letter_of_an_am_pm_marker_whatever_the_locale() {
        let names = ["en_US", "en_GB", "en_AU", "en_IN", "ko_KR", "ja_JP", "zh_CN", "zh_TW", "ar_EG", "hi_IN", "es_MX", "es_ES",
                     "fr_FR", "de_DE", "it_IT", "pt_BR", "ru_RU", "tr_TR", "nl_NL", "pl_PL", "th_TH", "he_IL", "fa_IR"];
        for (let i = 0; i < names.length; i++) {
            let text = shown("auto", names[i], afternoon);
            verify(text !== "", names[i]);
            verify(!/[A-Za-z\u0001]/.test(text), names[i] + " -> " + text);
            let pm = shown("auto", names[i], morning);
            verify(!/[A-Za-z\u0001]/.test(pm), names[i] + " -> " + pm);
        }
    }

    function test_the_marker_at_the_start_or_the_end_is_removed_with_its_blanks() {
        compare(GreeterText.stripMeridiem("2:05 \u0001PM\u0001"), "2:05");
        compare(GreeterText.stripMeridiem("\u0001오후\u0001 2:05"), "2:05");
        compare(GreeterText.stripMeridiem("2:05 \u0001PM\u0001"), "2:05");
        compare(GreeterText.stripMeridiem("14:05"), "14:05");
        compare(GreeterText.stripMeridiem(null), "");
    }

    function test_auto_strips_the_marker_in_every_case_and_seconds() {
        let m = "'\u0001'AP'\u0001'";
        compare(GreeterText.timePattern("auto", "h:mm AP"), "h:mm " + m);
        compare(GreeterText.timePattern("auto", "h:mm:ss Ap"), "h:mm " + m);
        compare(GreeterText.timePattern("auto", "hh:mm:ss a"), "hh:mm " + m);
        compare(GreeterText.timePattern("auto", "h:mm:ss ap"), "h:mm " + m);
        compare(GreeterText.timePattern("auto", "h:mm aP"), "h:mm " + m);
        compare(GreeterText.timePattern("auto", "Ap h:mm"), m + " h:mm");
    }

    function test_auto_keeps_a_24h_pattern() {
        compare(GreeterText.timePattern("auto", "HH:mm"), "HH:mm");
        compare(GreeterText.timePattern("auto", "H:mm:ss"), "H:mm");
        compare(GreeterText.timePattern("auto", "HH.mm.ss"), "HH.mm");
    }

    function test_auto_keeps_quoted_literals() {
        compare(GreeterText.timePattern("auto", "H:mm:ss 'Uhr'"), "H:mm 'Uhr'");
        compare(GreeterText.timePattern("auto", "H 'a' mm"), "H 'a' mm");
    }

    function test_auto_drops_a_time_zone() {
        compare(GreeterText.timePattern("auto", "HH:mm:ss t"), "HH:mm");
    }

    function test_unusable_patterns_give_hh_mm() {
        compare(GreeterText.timePattern("auto", ""), "HH:mm");
        compare(GreeterText.timePattern("auto", "AP"), "HH:mm");
        compare(GreeterText.timePattern("auto", "'x"), "HH:mm");
        compare(GreeterText.timePattern("auto", null), "HH:mm");
        compare(GreeterText.timePattern("auto", undefined), "HH:mm");
        compare(GreeterText.timePattern("", ""), "HH:mm");
        // An unknown format acts as "auto".
        compare(GreeterText.timePattern("bogus", "h:mm AP"), GreeterText.timePattern("auto", "h:mm AP"));
        compare(GreeterText.timePattern("bogus", "HH:mm"), "HH:mm");
    }

    // -- layoutShort() --

    function test_layout_short_takes_the_qualifier_in_parentheses() {
        compare(GreeterText.layoutShort("English (US)"), "US");
        compare(GreeterText.layoutShort("English (UK)"), "UK");
        compare(GreeterText.layoutShort("Spanish (Latin American)"), "SP");
    }

    function test_layout_short_falls_back_to_the_first_two_letters() {
        compare(GreeterText.layoutShort("French"), "FR");
        compare(GreeterText.layoutShort("French (Bepo)"), "FR");
        compare(GreeterText.layoutShort("german"), "GE");
    }

    function test_layout_short_is_empty_for_nothing_usable() {
        compare(GreeterText.layoutShort(""), "");
        compare(GreeterText.layoutShort("()"), "");
        compare(GreeterText.layoutShort(null), "");
        compare(GreeterText.layoutShort(undefined), "");
        compare(GreeterText.layoutShort(7), "");
    }
}

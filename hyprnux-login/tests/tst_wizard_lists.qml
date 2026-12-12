import QtQuick
import QtTest
import "../modules/greeter/wizard/WizardLists.mjs" as L
import "../modules/greeter/wizard/WizardProtocol.mjs" as P
import "../services/search/TextFold.mjs" as TextFold

/**
 * modules/greeter/wizard/WizardLists.mjs: what the
 * wizard's lists show (the languages the greeter has a catalogue for, each by
 * its own name or else its id; layouts by the greeter's name or the system's;
 * zones by city under their area, with the UTC offset in force today when
 * the engine gave one, never searched, and the one the language's country
 * preselects), how a query matches (accents, case and
 * separators ignored, every word), how the selection walks, the user name
 * the account screen proposes from a name, and the computer name proposed
 * from the account's names in the language chosen.
 */
TestCase {
    id: testCase
    name: "WizardLists"

    readonly property var names: ({
        "fr_FR.UTF-8": { language: "français", territory: "France" },
        "fr_CA.UTF-8": { language: "français", territory: "Canada" },
        "en_US.UTF-8": { language: "American English", territory: "United States" },
        "en_GB.UTF-8": { language: "British English", territory: "United Kingdom" },
        "de_DE.UTF-8": { language: "Deutsch", territory: "Deutschland" }
    })

    function namesOf(id) {
        return testCase.names[id];
    }

    // -- Searching --

    function test_fold_ignores_case_accents_and_separators() {
        compare(L.fold("Français (Côte d'Ivoire)"), "francais (cote d'ivoire)");
        compare(L.fold("America/Buenos_Aires"), "america buenos aires");
        compare(L.fold("pt-BR"), "pt br");
        compare(L.fold(undefined), "");
    }

    function test_a_query_needs_every_word_and_an_empty_one_keeps_all() {
        const rows = L.zoneRows([{ id: "Europe/Paris" }, { id: "Europe/Zurich" },
                                 { id: "America/Argentina/Buenos_Aires" }]);
        compare(L.filterRows(rows, "").length, 3);
        compare(L.filterRows(rows, "   ").length, 3);
        compare(L.filterRows(rows, "europe").map((r) => r.id), ["Europe/Paris", "Europe/Zurich"]);
        compare(L.filterRows(rows, "EUROPE par").map((r) => r.id), ["Europe/Paris"]);
        compare(L.filterRows(rows, "buenos aires").map((r) => r.id), ["America/Argentina/Buenos_Aires"]);
        compare(L.filterRows(rows, "argentina buenos").length, 1);
        compare(L.filterRows(rows, "nowhere").length, 0);
    }

    function test_accents_do_not_get_in_the_way() {
        const rows = L.languageRows(["fr_FR.UTF-8"], ["fr"], namesOf);
        compare(L.filterRows(rows, "francais").length, 1);
        compare(L.filterRows(rows, "FRANÇAIS").length, 1);
    }

    // -- Languages --

    function test_the_tag_of_a_locale() {
        compare(L.languageTag("fr_FR.UTF-8"), "fr-FR");
        compare(L.languageTag("sr_RS@latin.UTF-8"), "sr-RS");
        compare(L.languageTag("ast_ES.UTF-8"), "ast-ES");
        compare(L.languageTag("C.UTF-8"), "");
        compare(L.languageTag(""), "");
    }

    function test_a_language_needs_a_catalogue_of_its_own() {
        verify(L.hasCatalogue("fr_FR.UTF-8", ["en", "fr"]));
        verify(L.hasCatalogue("fr_CA.UTF-8", ["en", "fr"]), "fr-CA falls back to the French catalogue");
        verify(L.hasCatalogue("fr_FR.UTF-8", ["fr-FR"]));
        verify(L.hasCatalogue("en_GB.UTF-8", ["en"]));
        verify(L.hasCatalogue("pt_BR.UTF-8", ["en", "pt"]));
        verify(!L.hasCatalogue("de_DE.UTF-8", ["en", "fr"]),
               "English is everyone's last fallback, not a catalogue of German");
        verify(!L.hasCatalogue("ja_JP.UTF-8", ["en", "fr"]));
        verify(!L.hasCatalogue("fr_FR.UTF-8", []));
        verify(!L.hasCatalogue("C.UTF-8", ["en"]));
    }

    function test_each_language_is_shown_by_its_own_name_or_else_its_id() {
        const rows = L.languageRows(["en_US.UTF-8", "fr_FR.UTF-8", "fr_BE.UTF-8", "de_DE.UTF-8", "ja_JP.UTF-8"],
                                    ["en", "fr"], namesOf);
        compare(rows.map((r) => r.id), ["en_US.UTF-8", "fr_BE.UTF-8", "fr_FR.UTF-8"],
                "German and Japanese have no catalogue; sorted by label, accents and case ignored");
        compare(rows[0].label, "American English (United States)");
        compare(rows[2].label, "Français (France)", "the first letter is capitalised");
        compare(rows[2].caption, "fr_FR", "the id, without .UTF-8");
        compare(rows[1].label, "fr_BE", "Qt has no name for it: the id");
        compare(rows[1].caption, "");
    }

    function test_the_ui_language_is_selected_first() {
        const rows = L.languageRows(["en_GB.UTF-8", "en_US.UTF-8", "fr_CA.UTF-8", "fr_FR.UTF-8"], ["en", "fr"],
                                    namesOf);
        compare(L.preselectLanguage(rows, "fr-FR"), "fr_FR.UTF-8");
        compare(L.preselectLanguage(rows, "fr-CA"), "fr_CA.UTF-8");
        compare(L.preselectLanguage(rows, "fr"), "fr_CA.UTF-8", "the first of that language");
        compare(L.preselectLanguage(rows, "en"), "en_US.UTF-8");
        compare(L.preselectLanguage(rows, "en-GB"), "en_GB.UTF-8");
        compare(L.preselectLanguage(rows, "de"), "");
        compare(L.preselectLanguage(rows, ""), "");
    }

    // -- Layouts and variants --

    function test_layouts_use_the_greeters_name_else_the_systems() {
        const rows = L.layoutRows([{ id: "fr", name: "French" }, { id: "xx", name: "Xish" }],
                                  (id) => (id === "fr" ? "Français" : ""));
        compare(rows[0].label, "Français");
        compare(rows[1].label, "Xish");
        compare(rows[0].caption, "fr");
        compare(L.filterRows(rows, "french").length, 1, "the system's name still finds it");
        compare(L.filterRows(rows, "fran").length, 1);
    }

    function test_the_variants_start_with_the_layouts_default() {
        const rows = L.variantRows([{ id: "oss", name: "French (alt.)" }], (id) => "", "Default");
        compare(rows.map((r) => r.id), ["", "oss"]);
        compare(rows[0].label, "Default");
        compare(rows[1].label, "French (alt.)");
    }

    // -- Zones --

    function test_a_zone_is_a_city_under_its_area() {
        const rows = L.zoneRows([{ id: "Europe/Paris" }, { id: "America/Argentina/Buenos_Aires" }, { id: "UTC" },
                                 { id: "Etc/GMT+1" }]);
        compare(rows[0].label, "Paris");
        compare(rows[0].group, "Europe");
        compare(rows[0].caption, "");
        compare(rows[1].label, "Buenos Aires");
        compare(rows[1].group, "America");
        compare(rows[1].caption, "Argentina");
        compare(rows[2].label, "UTC");
        compare(rows[2].group, "");
        compare(rows[3].label, "GMT+1");
        compare(rows[3].group, "Etc");
    }

    function test_a_zones_offset_is_shown_as_utc_plus_or_minus_hours_and_minutes() {
        compare(L.utcOffsetText(3600), "UTC+01:00");
        compare(L.utcOffsetText(0), "UTC");
        compare(L.utcOffsetText(-10800), "UTC-03:00");
        compare(L.utcOffsetText(-12600), "UTC-03:30");
        compare(L.utcOffsetText(20700), "UTC+05:45");
        compare(L.utcOffsetText(50400), "UTC+14:00");
        compare(L.utcOffsetText(-3723), "UTC-01:02", "seconds past the minute are not shown");
        compare(L.utcOffsetText(89999), "UTC+24:59");
        compare(L.utcOffsetText(30), "UTC", "under a minute: no offset to show");
        for (const none of [undefined, null, "3600", 1.5, NaN, true])
            compare(L.utcOffsetText(none), "", "nothing shown for " + String(none));
    }

    function test_a_zones_caption_holds_its_offset_after_what_lies_between() {
        const rows = L.zoneRows([{ id: "Europe/Paris", utc_offset: 3600 },
                                 { id: "America/Argentina/Buenos_Aires", utc_offset: -10800 },
                                 { id: "UTC", utc_offset: 0 }, { id: "America/Argentina/Salta" },
                                 { id: "Asia/Tokyo" }]);
        compare(rows.map((r) => r.caption), ["UTC+01:00", "Argentina \u00b7 UTC-03:00", "UTC", "Argentina", ""]);
        compare(rows[0].label, "Paris", "the label stays the city");
    }

    function test_a_zone_is_never_found_by_its_offset() {
        const rows = L.zoneRows([{ id: "Europe/Paris", utc_offset: 3600 }, { id: "UTC", utc_offset: 0 },
                                 { id: "Etc/UTC", utc_offset: 0 }, { id: "Asia/Kolkata", utc_offset: 19800 }]);
        compare(L.filterRows(rows, "utc").map((r) => r.id), ["UTC", "Etc/UTC"]);
        compare(L.filterRows(rows, "01").length, 0);
        compare(L.filterRows(rows, "05:30").length, 0);
        compare(L.filterRows(rows, "paris").map((r) => r.id), ["Europe/Paris"]);
    }

    function test_a_heading_is_on_the_first_row_of_a_group() {
        const rows = L.markHeadings(L.zoneRows([{ id: "Europe/Paris" }, { id: "Europe/Zurich" }, { id: "UTC" },
                                                { id: "Asia/Tokyo" }]));
        compare(rows.map((r) => r.heading), ["Europe", "", "", "Asia"]);
        compare(L.markHeadings([]), []);
    }

    // -- The zone the language's country preselects --

    readonly property var countryZones: [
        { id: "Europe/Paris", country: "FR" }, { id: "America/Guadeloupe", country: "GP" },
        { id: "America/Chicago", country: "US" }, { id: "America/New_York", country: "US" },
        { id: "America/Los_Angeles", country: "US" }, { id: "Europe/Berlin", country: "DE" },
        { id: "Europe/Busingen", country: "DE" }, { id: "Asia/Tokyo", country: "JP" }, { id: "UTC" },
        { id: "Etc/GMT+1" }
    ]

    function test_a_zone_row_keeps_its_country() {
        const rows = L.zoneRows(testCase.countryZones);
        compare(rows[0].country, "FR");
        compare(rows[8].country, "", "a zone of no country");
    }

    function test_the_country_of_a_locale() {
        compare(L.localeCountry("fr_FR.UTF-8"), "FR");
        compare(L.localeCountry("en_US.UTF-8"), "US");
        compare(L.localeCountry("sr_RS@latin.UTF-8"), "RS");
        compare(L.localeCountry("fr-CA"), "CA", "a tag as well as a locale");
        compare(L.localeCountry("es_419.UTF-8"), "", "a region that is no country");
        for (const none of ["fr", "eo.UTF-8", "C.UTF-8", "", undefined, null])
            compare(L.localeCountry(none), "", "no country in " + String(none));
    }

    function test_the_languages_country_preselects_its_zone() {
        const rows = L.zoneRows(testCase.countryZones);
        compare(L.preselectZone(rows, "fr_FR.UTF-8"), "Europe/Paris");
        compare(L.preselectZone(rows, "en_US.UTF-8"), "America/New_York", "the table's zone, not the first");
        compare(L.preselectZone(rows, "de_DE.UTF-8"), "Europe/Berlin");
        compare(L.preselectZone(rows, "ja_JP.UTF-8"), "Asia/Tokyo", "a country of one zone needs no table");
    }

    function test_nothing_is_preselected_without_a_known_country() {
        const rows = L.zoneRows(testCase.countryZones);
        for (const locale of ["fr", "eo.UTF-8", "C.UTF-8", "", undefined, null])
            compare(L.preselectZone(rows, locale), "", "no territory in " + String(locale));
        compare(L.preselectZone(rows, "it_IT.UTF-8"), "", "a country with no zone in the list");
        compare(L.preselectZone(rows, "xx_ZZ.UTF-8"), "", "an unknown country");
        compare(L.preselectZone(L.zoneRows([{ id: "America/Chicago", country: "US" }]), "en_US.UTF-8"), "",
            "a country of several zones whose table zone is missing: never a guess");
        compare(L.preselectZone([], "fr_FR.UTF-8"), "");
    }

    function test_every_country_of_several_zones_names_one_of_its_own() {
        const codes = Object.keys(L.COUNTRY_ZONES);
        compare(codes.length, 31);
        for (const code of codes) {
            verify(/^[A-Z]{2}$/.test(code), code);
            verify(/^[A-Z][A-Za-z_-]+\/[A-Za-z_\/-]+$/.test(L.COUNTRY_ZONES[code]), code + " " + L.COUNTRY_ZONES[code]);
        }
    }

    // -- The selection --

    function test_stepping_through_a_list_is_clamped() {
        const rows = [{ id: "a" }, { id: "b" }, { id: "c" }];
        compare(L.step(rows, "a", 1), "b");
        compare(L.step(rows, "c", 1), "c");
        compare(L.step(rows, "a", -1), "a");
        compare(L.step(rows, "a", 9), "c");
        compare(L.step(rows, "", 1), "a", "nothing selected: down starts at the top");
        compare(L.step(rows, "", -1), "c", "nothing selected: up starts at the bottom");
        compare(L.step(rows, "zz", 1), "a", "a selection that is not listed is none");
        compare(L.step([], "a", 1), "");
    }

    function test_a_shorter_list_keeps_the_selection_or_takes_the_first() {
        const rows = [{ id: "a" }, { id: "b" }];
        compare(L.keepOrFirst(rows, "b"), "b");
        compare(L.keepOrFirst(rows, "z"), "a");
        compare(L.keepOrFirst([], "a"), "");
        compare(L.keepOrFirst([{ id: "" }, { id: "x" }], ""), "", "the empty id is a row of its own");
    }

    // -- The computer name --

    function test_hostname_errors_have_a_key_each_and_never_the_name() {
        for (const code of ["empty", "too-long", "bad-char", "bad-shape"])
            compare(L.hostnameErrorKey(code), "shell.ui.greeter.wizard.hostname.error." + code);
        compare(L.hostnameErrorKey("something-new"), "shell.ui.greeter.wizard.hostname.error.bad-char");
    }

    // -- The account --

    function test_the_first_word_of_a_name_as_a_login_spells_it() {
        compare(L.nameWord("Émilie"), "emilie");
        compare(L.nameWord("Jean Dupont"), "jean", "the first word");
        compare(L.nameWord("  Jean\u00a0Dupont"), "jean", "any space, the leading ones too");
        compare(L.nameWord("Anne-Sophie"), "anne-sophie", "the hyphen is kept");
        compare(L.nameWord("Jean-Pierre"), "jean-pierre", "kept, and the word is not cut at it");
        compare(L.nameWord("Lætitia"), "laetitia");
        compare(L.nameWord("ŒDIPE"), "oedipe");
        compare(L.nameWord("Søren"), "soren", "ø, ł, đ, ß and ı have no accent to drop: each is spelled out");
        compare(L.nameWord("Łukasz"), "lukasz");
        compare(L.nameWord("Bjørn"), "bjorn");
        compare(L.nameWord("BJØRN"), "bjorn", "the capitals too");
        compare(L.nameWord("Đak"), "dak");
        compare(L.nameWord("Straße"), "strasse");
        compare(L.nameWord("Kıvanç"), "kivanc");
        compare(L.nameWord("O’Brien"), "obrien");
        compare(L.nameWord("3D"), "3d", "not cut at its head: each name has its own rule");
        compare(L.nameWord("x".repeat(80)), "x".repeat(80), "nor at its end");
        compare(L.nameWord("王小明"), "");
        compare(L.nameWord(""), "");
        compare(L.nameWord(undefined), "");
    }

    function test_the_user_name_proposed_for_a_name() {
        compare(L.suggestUserName("Émilie"), "emilie");
        compare(L.suggestUserName("Anne-Sophie"), "anne-sophie");
        compare(L.suggestUserName("Jean-Pierre"), "jean-pierre", "the hyphen kept, the word not cut at it");
        compare(L.suggestUserName("Jean Dupont"), "jean");
        compare(L.suggestUserName("3D"), "d", "from its first letter");
        compare(L.suggestUserName("_x"), "_x", "or its first _");
        compare(L.suggestUserName(""), "");
        compare(L.suggestUserName("root"), "", "a reserved name is never proposed");
        compare(L.suggestUserName("Root"), "");
        compare(L.suggestUserName("hyprnux"), "", "nor a reserved prefix");
        compare(L.suggestUserName("Systemd-X"), "");
        compare(L.suggestUserName("Éloïse"), "eloise");
        compare(L.suggestUserName("O’Brien"), "obrien");
        compare(L.suggestUserName("Søren"), "soren");
        compare(L.suggestUserName("Łukasz"), "lukasz");
        compare(L.suggestUserName("Bjørn"), "bjorn");
        compare(L.suggestUserName("王小明"), "", "nothing left");
        compare(L.suggestUserName("123"), "", "no letter to start from");
        compare(L.suggestUserName("a".repeat(40)), "a".repeat(32), "32 characters at most");
    }

    function test_a_proposed_user_name_is_one_the_greeter_takes() {
        for (const name of ["Émilie", "Anne-Sophie", "3D", "_x", "Lætitia", "a".repeat(40), "Zoë-", "Q-9 Z"]) {
            const user = L.suggestUserName(name);
            verify(user !== "", name);
            compare(P.checkName(user), null, name + " gives " + user);
        }
    }

    function test_the_computer_name_proposed_for_the_names() {
        compare(L.suggestHostname("Émilie", "emilie", "fr_FR.UTF-8"), "hyprnux-de-emilie");
        compare(L.suggestHostname("Émilie", "emilie", "en_US.UTF-8"), "hyprnux-emilie");
        compare(L.suggestHostname("Émilie Martin", "lea", "fr_FR.UTF-8"), "hyprnux-de-emilie",
                "the name's first word, not the user name");
        compare(L.suggestHostname("Jean-Pierre", "jean-pierre", "fr_FR.UTF-8"), "hyprnux-de-jean-pierre",
                "the hyphen kept");
        compare(L.suggestHostname("Jean-Pierre", "", "de_DE.UTF-8"), "hyprnux-jean-pierre");
        compare(L.suggestHostname("3D", "d", "fr_FR.UTF-8"), "hyprnux-de-3d", "a digit may follow the prefix");
        compare(L.suggestHostname("Anne_Marie", "", "en_GB.UTF-8"), "hyprnux-annemarie", "no _ in a computer name");
        compare(L.suggestHostname("王小明", "lea", "fr_FR.UTF-8"), "hyprnux-de-lea",
                "nothing left of the name: the user name");
        compare(L.suggestHostname("", "le_a", "fr_FR.UTF-8"), "hyprnux-de-lea");
        compare(L.suggestHostname("-", "lea", "fr_FR.UTF-8"), "hyprnux-de-lea", "a word of hyphens is nothing left");
        compare(L.suggestHostname("-Anne-", "", "fr_FR.UTF-8"), "hyprnux-de-anne", "no hyphen at either end");
        compare(L.suggestHostname("王小明", "", "fr_FR.UTF-8"), "", "nothing left of either: never a bare prefix");
        compare(L.suggestHostname("", "", "en_US.UTF-8"), "");
        compare(L.suggestHostname("", "_", "fr_FR.UTF-8"), "");
    }

    function test_the_computer_name_is_proposed_in_the_base_language() {
        for (const language of ["fr_FR.UTF-8", "fr_CA.UTF-8", "fr_BE.UTF-8", "fr", "fr-CH"])
            compare(L.suggestHostname("Émilie", "", language), "hyprnux-de-emilie", language);
        for (const language of ["en_US.UTF-8", "de_DE.UTF-8", "frr_DE.UTF-8", "en-GB", "", undefined, null, "C.UTF-8",
                                "nonsense!"])
            compare(L.suggestHostname("Émilie", "", language), "hyprnux-emilie", String(language));
    }

    function test_a_proposed_computer_name_is_one_the_greeter_takes_cut_at_63_bytes() {
        const long = L.suggestHostname("a".repeat(80), "", "fr_FR.UTF-8");
        compare(long, "hyprnux-de-" + "a".repeat(52));
        compare(long.length, 63);
        compare(L.suggestHostname("a".repeat(51) + "-b", "", "fr_FR.UTF-8"), "hyprnux-de-" + "a".repeat(51),
                "a cut that ends on a hyphen drops it");
        for (const [name, user, language] of [["Émilie", "", "fr_FR.UTF-8"], ["3D", "", "en_US.UTF-8"],
                                              ["a".repeat(80), "", "fr"], ["Jean-Pierre", "", "fr"],
                                              ["王小明", "le_a", "fr"], ["x".repeat(51) + "--y", "", "fr"]]) {
            const host = L.suggestHostname(name, user, language);
            verify(host !== "", name);
            compare(P.checkHostname(host), null, name + " gives " + host);
        }
    }

    // -- The folding is the library's --

    function test_the_wizards_lists_hand_on_the_same_folding() {
        // services/search/TextFold.mjs (hyprnux-shell) is the one folding of the app library's search and the wizard.
        const rows = [
            { id: "a", search: TextFold.fold("Éditeur d’images") },
            { id: "b", search: TextFold.fold("Visual-Studio Code") },
            { id: "c", search: TextFold.fold("America/Buenos_Aires") }
        ];
        compare(L.fold("America/Buenos_Aires"), TextFold.fold("America/Buenos_Aires"));
        compare(L.filterRows(rows, "visual code").map((row) => row.id), ["b"]);
        // the very functions, not a copy of them: one folding for the library and the wizard
        verify(L.fold === TextFold.fold, "fold is TextFold's");
        verify(L.filterRows === TextFold.filterRows, "filterRows is TextFold's");
    }
}

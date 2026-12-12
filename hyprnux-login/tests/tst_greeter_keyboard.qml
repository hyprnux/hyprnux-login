import QtQuick
import QtTest
import "../services/keyboard/KeyboardLogic.js" as KeyboardLogic

/**
 * services/keyboard/KeyboardLogic.js: the
 * fixed `hyprctl devices -j` probe and its output -> the active layout, Caps
 * Lock, the configured layouts and the one in use; the bounded switch to
 * one of them; xkb's names; when the login screen's switcher shows; the read-back
 * that says the login's compositor runs the keyboard it was handed.
 */
TestCase {
    name: "GreeterKeyboard"

    function devices(keyboards) { return JSON.stringify({ mice: [], keyboards: keyboards, tablets: [] }); }

    function test_the_probe_is_exactly_hyprctl_devices() {
        compare(KeyboardLogic.devicesArgv(), ["/usr/bin/hyprctl", "devices", "-j"]);
        let argv = KeyboardLogic.devicesArgv();
        argv.push("x");
        compare(KeyboardLogic.devicesArgv(), ["/usr/bin/hyprctl", "devices", "-j"], "a fresh copy every time");
    }

    function test_the_main_keyboard_wins() {
        let r = KeyboardLogic.parse(devices([
            { name: "power-button", active_keymap: "Power", capsLock: false, main: false },
            { name: "kbd", active_keymap: "English (US)", capsLock: true, main: true }
        ]));
        compare(r.activeKeymap, "English (US)");
        compare(r.capsLock, true);
    }

    function test_without_a_main_flag_the_first_keyboard_with_a_keymap_wins() {
        let r = KeyboardLogic.parse(devices([
            { name: "odd" },
            { name: "a", active_keymap: "French", capsLock: false },
            { name: "b", active_keymap: "German", capsLock: true }
        ]));
        compare(r.activeKeymap, "French");
        compare(r.capsLock, false);
    }

    function test_caps_lock_is_a_boolean() {
        compare(KeyboardLogic.parse(devices([{ active_keymap: "x", capsLock: 1 }])).capsLock, true);
        compare(KeyboardLogic.parse(devices([{ active_keymap: "x" }])).capsLock, false);
    }

    function test_no_keyboard_is_empty_and_off() {
        compare(KeyboardLogic.parse(devices([])), { activeKeymap: "", capsLock: false, layouts: [], activeIndex: -1 });
        compare(KeyboardLogic.parse("{}"), { activeKeymap: "", capsLock: false, layouts: [], activeIndex: -1 });
        compare(KeyboardLogic.parse(JSON.stringify({ keyboards: "no" })), { activeKeymap: "", capsLock: false, layouts: [], activeIndex: -1 });
    }

    function test_unparsable_output_is_empty_and_off() {
        compare(KeyboardLogic.parse(""), { activeKeymap: "", capsLock: false, layouts: [], activeIndex: -1 });
        compare(KeyboardLogic.parse("not json"), { activeKeymap: "", capsLock: false, layouts: [], activeIndex: -1 });
        compare(KeyboardLogic.parse("null"), { activeKeymap: "", capsLock: false, layouts: [], activeIndex: -1 });
        compare(KeyboardLogic.parse(undefined), { activeKeymap: "", capsLock: false, layouts: [], activeIndex: -1 });
    }

    function test_a_keymap_that_is_not_a_string_is_skipped() {
        let r = KeyboardLogic.parse(devices([{ active_keymap: 5, main: true }, { active_keymap: "ok" }]));
        compare(r.activeKeymap, "ok");
    }

    function test_the_switcher_needs_two_configured_layouts() {
        verify(!KeyboardLogic.showsSwitcher([]));
        verify(!KeyboardLogic.showsSwitcher([{ layout: "us", variant: "" }]));
        verify(KeyboardLogic.showsSwitcher([{ layout: "us" }, { layout: "fr" }]));
        verify(KeyboardLogic.showsSwitcher([{ layout: "us" }, { layout: "fr" }, { layout: "de" }]));
        verify(!KeyboardLogic.showsSwitcher(undefined));
        verify(!KeyboardLogic.showsSwitcher("us,fr"));
    }

    // -- The configured layouts (the bar's switcher) --

    function test_the_configured_layouts_and_the_one_in_use() {
        let r = KeyboardLogic.parse(devices([
            { name: "kbd", active_keymap: "French (AZERTY)", main: true, layout: "us,fr", variant: ",azerty", active_layout_index: 1 }
        ]));
        compare(r.layouts, [{ layout: "us", variant: "" }, { layout: "fr", variant: "azerty" }]);
        compare(r.activeIndex, 1);
        // Hyprland on this machine: one layout with a variant.
        r = KeyboardLogic.parse(devices([{ active_keymap: "English (Macintosh, ABC, ANSI)", main: true, layout: "us", variant: "mac", active_layout_index: 0 }]));
        compare(r.layouts, [{ layout: "us", variant: "mac" }]);
        compare(r.activeIndex, 0);
    }

    function test_odd_layout_lists_are_no_list() {
        let bad = ["", "us,", "us,FR", "us;fr", "us, fr$", "a".repeat(40), Array(18).fill("us").join(",")];
        for (const layout of bad) {
            let r = KeyboardLogic.parse(devices([{ active_keymap: "x", main: true, layout: layout, variant: "", active_layout_index: 0 }]));
            compare(r.layouts, [], JSON.stringify(layout));
            compare(r.activeIndex, -1);
        }
        let r = KeyboardLogic.parse(devices([{ active_keymap: "x", main: true, layout: "us,fr", variant: ",AZ", active_layout_index: 0 }]));
        compare(r.layouts, [], "a variant that isn't a code");
    }

    function test_an_index_out_of_range_is_unknown() {
        for (const i of [2, -1, 1.5, "1", null]) {
            let r = KeyboardLogic.parse(devices([{ active_keymap: "x", main: true, layout: "us,fr", variant: "", active_layout_index: i }]));
            compare(r.activeIndex, -1, JSON.stringify(i));
        }
    }

    function test_the_switch_is_bounded_by_the_layouts() {
        compare(KeyboardLogic.switchArgv(0, 2), ["/usr/bin/hyprctl", "switchxkblayout", "all", "0"]);
        compare(KeyboardLogic.switchArgv(1, 2), ["/usr/bin/hyprctl", "switchxkblayout", "all", "1"]);
        let bad = [[2, 2], [-1, 2], [1.5, 3], ["1", 2], [null, 2], [0, 0], [0, 17], [0, "2"]];
        for (const [i, n] of bad) compare(KeyboardLogic.switchArgv(i, n), null, JSON.stringify([i, n]));
    }

    // -- The read-back after the compositor was handed a keyboard --

    /** One keyboard as `hyprctl devices -j` lists it. */
    function kb(name, layout, variant, model, options) {
        return { name: name, layout: layout, variant: variant, model: model, options: options, rules: "", active_keymap: "x" };
    }

    function three(layout, variant) {
        return devices([kb("power-button", layout, variant, "", ""), kb("at-translated-set-2-keyboard", layout, variant, "", ""),
                        kb("uinput", layout, variant, "", "")]);
    }

    function test_the_read_back_says_yes_when_every_keyboard_runs_it() {
        verify(KeyboardLogic.runsKeyboard(three("fr", "bepo"), "fr", "bepo"));
        verify(KeyboardLogic.runsKeyboard(three("us", ""), "us", ""), "the layout's own variant is an empty one");
        verify(KeyboardLogic.runsKeyboard(devices([kb("only", "de", "", "", "")]), "de", ""));
    }

    function test_the_read_back_says_no_when_one_keyboard_runs_another_layout_or_variant() {
        for (let i = 0; i < 3; i++) {
            let list = [kb("a", "fr", "bepo", "", ""), kb("b", "fr", "bepo", "", ""), kb("c", "fr", "bepo", "", "")];
            list[i] = kb("odd", "us", "bepo", "", "");
            verify(!KeyboardLogic.runsKeyboard(devices(list), "fr", "bepo"), "layout of keyboard " + i);
            list[i] = kb("odd", "fr", "", "", "");
            verify(!KeyboardLogic.runsKeyboard(devices(list), "fr", "bepo"), "variant of keyboard " + i);
            list[i] = kb("odd", "fr", "bepo,oss", "", "");
            verify(!KeyboardLogic.runsKeyboard(devices(list), "fr", "bepo"), "a variant list of keyboard " + i);
        }
        verify(!KeyboardLogic.runsKeyboard(three("fr", "bepo"), "fr", ""), "asked for the layout's own, runs one");
        verify(!KeyboardLogic.runsKeyboard(three("fr", ""), "fr", "bepo"), "asked for one, runs the layout's own");
        verify(!KeyboardLogic.runsKeyboard(three("fr,us", ""), "fr", ""), "a list is not the one layout");
    }

    function test_the_read_back_says_no_for_a_model_or_an_option_on_any_keyboard() {
        // A restart would give the keyboard the engine rendered: no model, no option. Another one is not that keyboard.
        for (let i = 0; i < 3; i++) {
            let list = [kb("a", "fr", "", "", ""), kb("b", "fr", "", "", ""), kb("c", "fr", "", "", "")];
            list[i] = kb("odd", "fr", "", "pc105", "");
            verify(!KeyboardLogic.runsKeyboard(devices(list), "fr", ""), "model of keyboard " + i);
            list[i] = kb("odd", "fr", "", "", "caps:escape");
            verify(!KeyboardLogic.runsKeyboard(devices(list), "fr", ""), "options of keyboard " + i);
            list[i] = kb("odd", "fr", "", "pc105", "caps:escape");
            verify(!KeyboardLogic.runsKeyboard(devices(list), "fr", ""), "both of keyboard " + i);
        }
    }

    function test_the_read_back_says_no_for_a_field_that_is_missing_or_not_a_string() {
        for (const field of ["layout", "variant", "model", "options"]) {
            let missing = kb("odd", "fr", "", "", "");
            delete missing[field];
            verify(!KeyboardLogic.runsKeyboard(devices([kb("a", "fr", "", "", ""), missing]), "fr", ""), "missing " + field);
            verify(!KeyboardLogic.runsKeyboard(devices([missing]), "fr", ""), "missing " + field + ", alone");
            for (const other of [null, 0, false, [], {}, ["fr"]]) {
                let bad = kb("odd", "fr", "", "", "");
                bad[field] = other;
                verify(!KeyboardLogic.runsKeyboard(devices([kb("a", "fr", "", "", ""), bad]), "fr", ""),
                       field + " is " + JSON.stringify(other));
            }
        }
    }

    function test_the_read_back_says_no_for_no_keyboard_and_for_text_that_is_not_a_list() {
        verify(!KeyboardLogic.runsKeyboard(devices([]), "fr", ""), "no keyboard says nothing");
        verify(!KeyboardLogic.runsKeyboard("{}", "fr", ""));
        verify(!KeyboardLogic.runsKeyboard(JSON.stringify({ keyboards: "no" }), "fr", ""));
        verify(!KeyboardLogic.runsKeyboard(JSON.stringify({ keyboards: { a: kb("a", "fr", "", "", "") } }), "fr", ""));
        verify(!KeyboardLogic.runsKeyboard(devices([null]), "fr", ""));
        verify(!KeyboardLogic.runsKeyboard(devices([kb("a", "fr", "", "", ""), null]), "fr", ""));
        verify(!KeyboardLogic.runsKeyboard(devices(["fr"]), "fr", ""));
        for (const text of ["", "not json", "null", "[]", "0", "true", undefined, null, 5, {}, []])
            verify(!KeyboardLogic.runsKeyboard(text, "fr", ""), "text: " + JSON.stringify(text));
    }

    function test_the_read_back_compares_with_strings_only() {
        verify(!KeyboardLogic.runsKeyboard(three("fr", ""), undefined, ""));
        verify(!KeyboardLogic.runsKeyboard(three("fr", ""), "fr", undefined));
        verify(!KeyboardLogic.runsKeyboard(three("fr", ""), "fr", null));
        verify(!KeyboardLogic.runsKeyboard(three("fr", ""), ["fr"], ""));
    }

    function test_xkb_names() {
        let text = "! model\n  pc105           Generic 105-key PC\n\n! layout\n  us              English (US)\n  fr              French\n\n"
            + "! variant\n  azerty          fr: French (AZERTY)\n  mac             us: English (Macintosh)\n  odd line\n\n! option\n  grp             Switching\n";
        let names = KeyboardLogic.namesOf(text);
        compare(names.layouts, { us: "English (US)", fr: "French" });
        compare(names.variants, { "fr:azerty": "French (AZERTY)", "us:mac": "English (Macintosh)" });
        compare(KeyboardLogic.namesOf(null), { layouts: {}, variants: {} });
        compare(KeyboardLogic.displayName({ layout: "fr", variant: "azerty" }, names), "French (AZERTY)");
        compare(KeyboardLogic.displayName({ layout: "us", variant: "" }, names), "English (US)");
        compare(KeyboardLogic.displayName({ layout: "de", variant: "" }, names), "de", "unknown: its code");
        compare(KeyboardLogic.displayName({ layout: "fr", variant: "bepo" }, names), "fr (bepo)");
        compare(KeyboardLogic.displayName(undefined, names), "");
    }

    function test_one_switch_and_one_short_name_for_the_login_screen_and_the_bar() {
        compare(KeyboardLogic.switchLayoutArgv("next"), ["/usr/bin/hyprctl", "switchxkblayout", "all", "next"]);
        compare(KeyboardLogic.switchLayoutArgv(3), ["/usr/bin/hyprctl", "switchxkblayout", "all", "3"]);
        compare(KeyboardLogic.switchLayoutArgv("1;x"), null);
        compare(KeyboardLogic.switchArgv(1, 2), KeyboardLogic.switchLayoutArgv(1), "the bounded switch is the same call");
        compare(KeyboardLogic.layoutShort("English (US)"), "US");
        compare(KeyboardLogic.layoutShort("English (Macintosh, ABC, ANSI)"), "EN", "this machine's layout: the chip and the bar say the same");
        compare(KeyboardLogic.layoutShort("French (AZERTY)"), "FR");
        compare(KeyboardLogic.layoutShort(undefined), "");
        // The login screen's modules hold no second copy: they hand over.
        function read(url) {
            let xhr = new XMLHttpRequest();
            xhr.open("GET", Qt.resolvedUrl(url), false);
            xhr.send();
            if (!xhr.responseText) fail("could not read " + url + " — run through tests/run.sh (QML_XHR_ALLOW_FILE_READ=1)");
            return xhr.responseText;
        }
        let commands = read("../modules/greeter/GreeterCommands.js");
        verify(/function switchLayoutArgv\(target\) \{\s*\/\/[^\n]*\n\s*return KeyboardLogic\.switchLayoutArgv\(target\);\s*\}/.test(commands));
        compare(commands.indexOf('"switchxkblayout"'), -1, "no switch argv of its own");
        let text = read("../modules/greeter/GreeterText.js");
        verify(/function layoutShort\(name\) \{\s*\/\/[^\n]*\n\s*return KeyboardLogic\.layoutShort\(name\);\s*\}/.test(text));
    }
}

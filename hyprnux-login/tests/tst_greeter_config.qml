import QtQuick
import QtTest
import "../modules/greeter/GreeterConfig.js" as GreeterConfig

/**
 * modules/greeter/GreeterConfig.js: greeter.json parsing
 * (docs/hyprnux-login.md, « `greeter.json` ») — whole-file failure on a bad version or
 * unparsable JSON (the caller exits 69), per-field type fallback to the
 * schema's own example otherwise.
 */
TestCase {
    name: "GreeterConfig"

    function test_the_schema_example_parses_to_itself() {
        let r = GreeterConfig.parse(JSON.stringify(GreeterConfig.example()));
        verify(r.ok);
        compare(r.config, GreeterConfig.example());
    }

    function test_missing_version_fails_the_whole_file() {
        let r = GreeterConfig.parse(JSON.stringify({ users: { showList: true } }));
        verify(!r.ok);
    }

    function test_wrong_version_fails_the_whole_file() {
        let r = GreeterConfig.parse(JSON.stringify({ version: 2 }));
        verify(!r.ok);
    }

    function test_unparsable_json_fails_the_whole_file() {
        let r = GreeterConfig.parse("{not json");
        verify(!r.ok);
    }

    function test_a_json_array_fails_the_whole_file() {
        let r = GreeterConfig.parse("[1,2,3]");
        verify(!r.ok);
    }

    function test_empty_object_with_version_1_resolves_every_default() {
        let r = GreeterConfig.parse(JSON.stringify({ version: 1 }));
        verify(r.ok);
        compare(r.config, GreeterConfig.example());
    }

    function test_wrong_type_fields_take_the_example_value() {
        let r = GreeterConfig.parse(JSON.stringify({
            version: 1,
            users: { showList: "yes", uidMin: "1000" },
            screen: { offAfter: "120" },
            look: { theme: "purple", accentColor: 12345 }
        }));
        verify(r.ok);
        compare(r.config.users.showList, true);
        compare(r.config.users.uidMin, 1000);
        compare(r.config.screen.offAfter, 120);
        compare(r.config.look.theme, "dark");
        compare(r.config.look.accentColor, null);
    }

    function test_valid_hex_accent_color_is_kept() {
        let r = GreeterConfig.parse(JSON.stringify({ version: 1, look: { accentColor: "#AABBCC" } }));
        verify(r.ok);
        compare(r.config.look.accentColor, "#AABBCC");
    }

    function test_light_theme_is_kept() {
        let r = GreeterConfig.parse(JSON.stringify({ version: 1, look: { theme: "light" } }));
        verify(r.ok);
        compare(r.config.look.theme, "light");
    }

    function test_background_image_is_null_outside_image_mode() {
        let r = GreeterConfig.parse(JSON.stringify({
            version: 1,
            look: { background: { mode: "color", image: "/usr/share/backgrounds/x.png" } }
        }));
        verify(r.ok);
        compare(r.config.look.background.mode, "color");
        compare(r.config.look.background.image, null);
    }

    function test_background_image_is_kept_in_image_mode() {
        let r = GreeterConfig.parse(JSON.stringify({
            version: 1,
            look: { background: { mode: "image", image: "/usr/share/backgrounds/x.png" } }
        }));
        verify(r.ok);
        compare(r.config.look.background.image, "/usr/share/backgrounds/x.png");
    }

    function test_remember_last_is_always_false_without_a_list() {
        let r = GreeterConfig.parse(JSON.stringify({
            version: 1,
            users: { showList: false, rememberLast: true }
        }));
        verify(r.ok);
        compare(r.config.users.showList, false);
        compare(r.config.users.rememberLast, false);
    }

    function test_keyboard_layouts_with_a_missing_layout_field_falls_back_whole() {
        let r = GreeterConfig.parse(JSON.stringify({
            version: 1,
            keyboard: { layouts: [{ variant: "mac" }] }
        }));
        verify(r.ok);
        compare(r.config.keyboard.layouts, [{ layout: "us", variant: "mac" }]);
    }

    function test_keyboard_layouts_multiple_entries_are_kept_in_order() {
        let r = GreeterConfig.parse(JSON.stringify({
            version: 1,
            keyboard: { layouts: [{ layout: "us" }, { layout: "fr", variant: "" }] }
        }));
        verify(r.ok);
        compare(r.config.keyboard.layouts, [{ layout: "us", variant: "" }, { layout: "fr", variant: "" }]);
    }

    function test_unknown_fields_are_ignored() {
        let r = GreeterConfig.parse(JSON.stringify({ version: 1, somethingElse: 42 }));
        verify(r.ok);
        compare(r.config, GreeterConfig.example());
    }

    function test_unknown_edition_falls_back_to_community() {
        let r = GreeterConfig.parse(JSON.stringify({ version: 1, edition: "hobbyist" }));
        verify(r.ok);
        compare(r.config.edition, "community");
    }

    function test_enterprise_edition_is_kept() {
        let r = GreeterConfig.parse(JSON.stringify({ version: 1, edition: "enterprise" }));
        verify(r.ok);
        compare(r.config.edition, "enterprise");
    }

    // -- users.avatars (« `greeter.json` ») --

    function avatars(map) {
        let r = GreeterConfig.parse(JSON.stringify({ version: 1, users: { avatars: map } }));
        verify(r.ok);
        return r.config.users.avatars;
    }

    function test_a_valid_avatar_entry_is_kept() {
        compare(avatars({ alex: "/run/hyprnux-login/avatars/alex" }),
                { alex: "/run/hyprnux-login/avatars/alex" });
    }

    function test_the_dollar_suffixed_machine_account_name_is_kept() {
        compare(avatars({ "host$": "/run/hyprnux-login/avatars/host$" }), { "host$": "/run/hyprnux-login/avatars/host$" });
    }

    function test_a_wrong_prefix_is_dropped() {
        compare(avatars({ alex: "/var/lib/AccountsService/icons/alex" }), {});
        compare(avatars({ alex: "/run/hyprnux-login/avatars2/alex" }), {});
        compare(avatars({ alex: "run/hyprnux-login/avatars/alex" }), {});
    }

    function test_traversal_is_dropped() {
        compare(avatars({ alex: "/run/hyprnux-login/avatars/../alex" }), {});
        compare(avatars({ alex: "/run/hyprnux-login/avatars/../../etc/passwd" }), {});
        compare(avatars({ "..": "/run/hyprnux-login/avatars/.." }), {});
        compare(avatars({ "../x": "/run/hyprnux-login/avatars/../x" }), {});
    }

    function test_names_that_are_not_account_names_are_dropped() {
        compare(avatars({ "a/b": "/run/hyprnux-login/avatars/a/b" }), {});
        compare(avatars({ "Alex": "/run/hyprnux-login/avatars/Alex" }), {});
        compare(avatars({ "1abc": "/run/hyprnux-login/avatars/1abc" }), {});
        compare(avatars({ "": "/run/hyprnux-login/avatars/" }), {});
        compare(avatars({ "a b": "/run/hyprnux-login/avatars/a b" }), {});
        let long = "a".repeat(33);
        compare(avatars({ [long]: "/run/hyprnux-login/avatars/" + long }), {});
        let ok = "a".repeat(32);
        compare(avatars({ [ok]: "/run/hyprnux-login/avatars/" + ok }), { [ok]: "/run/hyprnux-login/avatars/" + ok });
    }

    function test_a_symlink_looking_value_is_dropped() {
        compare(avatars({ alex: "/run/hyprnux-login/avatars/alex/../other" }), {});
        compare(avatars({ alex: "/run/hyprnux-login/avatars/alex/" }), {});
        compare(avatars({ alex: "/run/hyprnux-login/avatars/alex\n" }), {});
        compare(avatars({ alex: "file:///run/hyprnux-login/avatars/alex" }), {});
    }

    function test_a_name_and_value_that_disagree_are_dropped() {
        compare(avatars({ alex: "/run/hyprnux-login/avatars/alice" }), {});
    }

    function test_non_string_and_null_values_are_dropped() {
        compare(avatars({ a: null, b: 5, c: true, d: ["/run/hyprnux-login/avatars/d"], e: { x: 1 } }), {});
    }

    function test_only_the_valid_entries_of_a_mixed_object_stay() {
        compare(avatars({
            alice: "/run/hyprnux-login/avatars/alice",
            bob: "/etc/passwd",
            carol: "/run/hyprnux-login/avatars/carol"
        }), { alice: "/run/hyprnux-login/avatars/alice", carol: "/run/hyprnux-login/avatars/carol" });
    }

    function test_a_non_object_avatars_field_is_an_empty_map() {
        compare(avatars("nope"), {});
        compare(avatars(["/run/hyprnux-login/avatars/a"]), {});
        compare(avatars(null), {});
        compare(avatars(5), {});
    }

    function test_a_proto_named_entry_never_reaches_the_prototype() {
        let r = GreeterConfig.parse('{"version":1,"users":{"avatars":{"__proto__":"/run/hyprnux-login/avatars/__proto__"}}}');
        verify(r.ok);
        compare(Object.getPrototypeOf(r.config.users.avatars), Object.prototype);
        compare(Object.keys(r.config.users.avatars), ["__proto__"]);
    }

    function test_remember_last_needs_a_list_even_when_asked() {
        let r = GreeterConfig.parse(JSON.stringify({ version: 1, users: { showList: false, rememberLast: true, avatars: {} } }));
        compare(r.config.users.rememberLast, false);
        r = GreeterConfig.parse(JSON.stringify({ version: 1, users: { showList: true, rememberLast: false } }));
        compare(r.config.users.rememberLast, false);
    }

    function test_a_wrong_type_remember_last_takes_the_example_value() {
        let r = GreeterConfig.parse(JSON.stringify({ version: 1, users: { rememberLast: "yes" } }));
        compare(r.config.users.rememberLast, true);
    }

    function test_background_image_outside_the_backgrounds_folder_is_dropped() {
        let bad = ["/etc/shadow", "/usr/share/backgrounds", "/usr/share/backgrounds/", "/usr/share/backgrounds/../../etc/passwd",
            "/usr/share/backgrounds/a/../../x.png", "/usr/share/backgrounds/./x.png", "/usr/share/backgrounds//x.png",
            "/usr/share/backgrounds/x.png#frag", "/usr/share/backgrounds/x%2e.png", "/usr/share/backgrounds/x.png?y", "relative/x.png", 42];
        for (let i = 0; i < bad.length; i++) {
            let r = GreeterConfig.parse(JSON.stringify({ version: 1, look: { background: { mode: "image", image: bad[i] } } }));
            compare(r.config.look.background.image, null, String(bad[i]));
        }
    }

    function test_background_image_in_a_subfolder_is_kept() {
        let r = GreeterConfig.parse(JSON.stringify({ version: 1, look: { background: { mode: "image", image: "/usr/share/backgrounds/hyprnux/dunes-2.jpg" } } }));
        compare(r.config.look.background.image, "/usr/share/backgrounds/hyprnux/dunes-2.jpg");
    }

    function test_hidden_accounts_keep_only_account_names() {
        let r = GreeterConfig.parse(JSON.stringify({ version: 1, users: { hidden: ["bob", "bob", "Root", "../x", 7, "a".repeat(40), "svc_backup$"] } }));
        compare(r.config.users.hidden, ["bob", "svc_backup$"]);
        compare(GreeterConfig.parse(JSON.stringify({ version: 1, users: { hidden: "bob" } })).config.users.hidden, []);
        compare(GreeterConfig.parse(JSON.stringify({ version: 1 })).config.users.hidden, []);
    }

    // -- The keyboard, look, logo, legal, accessibility, screen, power, language and first-boot fields --

    function cfg(part) {
        let r = GreeterConfig.parse(JSON.stringify(Object.assign({ version: 1 }, part)));
        verify(r.ok);
        return r.config;
    }

    function test_keyboard_numlock() {
        compare(cfg({ keyboard: { numlock: true } }).keyboard.numlock, true);
        compare(cfg({ keyboard: { numlock: "yes" } }).keyboard.numlock, false);
        compare(cfg({}).keyboard.numlock, false);
    }

    function test_look_message_is_cleaned_and_capped() {
        compare(cfg({ look: { message: "  If found, call 555  " } }).look.message, "If found, call 555");
        compare(cfg({ look: { message: "a‮b\nc​" } }).look.message, "ab c");
        compare(cfg({ look: { message: "x".repeat(300) } }).look.message.length, 200);
        compare(cfg({ look: { message: 5 } }).look.message, "");
    }

    function test_look_show_hostname_and_glass() {
        compare(cfg({ look: { showHostname: true } }).look.showHostname, true);
        compare(cfg({ look: { showHostname: 1 } }).look.showHostname, false);
        compare(cfg({ look: { glass: false } }).look.glass, false);
        compare(cfg({ look: { glass: "no" } }).look.glass, true);
    }

    function test_look_clock() {
        compare(cfg({ look: { clock: { format: "12h", showDate: false } } }).look.clock, { format: "12h", showDate: false });
        compare(cfg({ look: { clock: { format: "auto" } } }).look.clock, { format: "auto", showDate: true });
        compare(cfg({ look: { clock: { format: "13h", showDate: "no" } } }).look.clock, { format: "24h", showDate: true });
        compare(cfg({ look: { clock: "12h" } }).look.clock, { format: "24h", showDate: true });
    }

    function test_logo_modes() {
        compare(cfg({ look: { logo: { mode: "hyprnux", image: "/usr/share/hyprnux/logos/a.png" } } }).look.logo, { mode: "hyprnux", image: null });
        compare(cfg({ look: { logo: { mode: "none" } } }).look.logo, { mode: "none", image: null });
        compare(cfg({ look: { logo: { mode: "big" } } }).look.logo, { mode: "none", image: null });
        compare(cfg({ look: { logo: 3 } }).look.logo, { mode: "none", image: null });
    }

    function test_logo_image_is_kept_in_image_mode() {
        let ok = ["/usr/share/hyprnux/logos/acme.png", "/usr/share/hyprnux/logos/sub/a.JPG", "/usr/share/hyprnux/logos/a.jpeg", "/usr/share/hyprnux/logos/a.webp", "/usr/share/hyprnux/logos/A.WebP"];
        for (let i = 0; i < ok.length; i++)
            compare(cfg({ look: { logo: { mode: "image", image: ok[i] } } }).look.logo, { mode: "image", image: ok[i] }, ok[i]);
    }

    function test_logo_image_attacks_fall_back_to_none() {
        let bad = ["/usr/share/hyprnux/logos/../../../etc/passwd.png", "/usr/share/hyprnux/logos/a/../b.png", "/usr/share/hyprnux/logos/./a.png",
            "/usr/share/hyprnux/logos//a.png", "/usr/share/hyprnux/logos/%2e%2e/a.png", "/usr/share/hyprnux/logos/a.png#x", "/usr/share/hyprnux/logos/a.png?x",
            "/usr/share/hyprnux/logos/a.svg", "/usr/share/hyprnux/logos/a.gif", "/usr/share/hyprnux/logos/a", "/usr/share/hyprnux/logos/", "/usr/share/hyprnux/logos",
            "/usr/share/hyprnux/logos2/a.png", "/usr/share/backgrounds/a.png", "/etc/a.png", "logos/a.png", "file:///usr/share/hyprnux/logos/a.png",
            "/usr/share/hyprnux/logos/a.png\n", "/usr/share/hyprnux/logos/a\u0000.png", "/usr/share/hyprnux/logos/" + "a".repeat(4100) + ".png", 5, null, ["x"]];
        for (let i = 0; i < bad.length; i++)
            compare(cfg({ look: { logo: { mode: "image", image: bad[i] } } }).look.logo, { mode: "none", image: null }, String(bad[i]).slice(0, 60));
    }

    // Fails closed: a notice asked for stays on even when its texts clean to "" (a generic one shows).
    function test_legal_enabled_fails_closed_on_empty_texts() {
        compare(cfg({ legal: { enabled: true, title: "Notice", text: "Line 1\n\nLine 2" } }).legal, { enabled: true, title: "Notice", text: "Line 1\n\nLine 2" });
        compare(cfg({ legal: { enabled: true, title: "", text: "x" } }).legal, { enabled: true, title: "", text: "x" });
        compare(cfg({ legal: { enabled: true, title: "x", text: "" } }).legal, { enabled: true, title: "x", text: "" });
        compare(cfg({ legal: { enabled: true, title: "​", text: "x" } }).legal.enabled, true);
        compare(cfg({ legal: { enabled: true, title: "x", text: " \n " } }).legal, { enabled: true, title: "x", text: "" });
        compare(cfg({ legal: { enabled: "true", title: "x", text: "y" } }).legal.enabled, false);
        compare(cfg({ legal: { enabled: 1, title: "x", text: "y" } }).legal.enabled, false);
        compare(cfg({ legal: { title: "x", text: "y" } }).legal.enabled, false);
        compare(cfg({ legal: "yes" }).legal, { enabled: false, title: "", text: "" });
    }

    function test_legal_strings_are_cleaned_and_capped() {
        let l = cfg({ legal: { enabled: true, title: "T‮\nitle" + "x".repeat(100), text: "a\r\nb c​d" + "y".repeat(5000) } }).legal;
        compare(l.title.length, 80);
        compare(l.title.indexOf("\n"), -1);
        compare(l.title.indexOf("‮"), -1);
        compare(l.text.length, 4000);
        compare(l.text.slice(0, 6), "a\nb cd");
    }

    function test_a11y() {
        compare(cfg({ a11y: { onScreenKeyboard: "always", reduceMotion: true, highContrast: true } }).a11y,
                { onScreenKeyboard: "always", reduceMotion: true, highContrast: true });
        compare(cfg({ a11y: { onScreenKeyboard: "never" } }).a11y.onScreenKeyboard, "never");
        compare(cfg({ a11y: { onScreenKeyboard: "sometimes", reduceMotion: "y", highContrast: 1 } }).a11y,
                { onScreenKeyboard: "touch", reduceMotion: false, highContrast: false });
        compare(cfg({ a11y: [] }).a11y, { onScreenKeyboard: "touch", reduceMotion: false, highContrast: false });
    }

    function test_screen_ambient_after() {
        compare(cfg({ screen: { offAfter: 120, ambientAfter: 45 } }).screen.ambientAfter, 45);
        compare(cfg({}).screen.ambientAfter, 30);
        compare(cfg({ screen: { ambientAfter: "10" } }).screen.ambientAfter, 30);
        compare(cfg({ screen: { ambientAfter: 1.5 } }).screen.ambientAfter, 30);
        compare(cfg({ screen: { ambientAfter: -5 } }).screen.ambientAfter, 30);
        compare(cfg({ screen: { ambientAfter: null } }).screen.ambientAfter, 30);
    }

    function test_ambient_after_mirrors_off_after() {
        // Later than offAfter, or "never" while the screens turn off: clamp to offAfter.
        compare(cfg({ screen: { offAfter: 20, ambientAfter: 60 } }).screen.ambientAfter, 20);
        compare(cfg({ screen: { offAfter: 20, ambientAfter: 0 } }).screen.ambientAfter, 20);
        compare(cfg({ screen: { offAfter: 20 } }).screen.ambientAfter, 20);
        compare(cfg({ screen: { offAfter: 20, ambientAfter: 20 } }).screen.ambientAfter, 20);
        // offAfter 0 (never): anything goes, 0 included.
        compare(cfg({ screen: { offAfter: 0, ambientAfter: 0 } }).screen.ambientAfter, 0);
        compare(cfg({ screen: { offAfter: 0, ambientAfter: 600 } }).screen.ambientAfter, 600);
        compare(cfg({ screen: { offAfter: 0 } }).screen.ambientAfter, 30);
        // A wrong-type offAfter falls back to 120 first.
        compare(cfg({ screen: { offAfter: "x", ambientAfter: 500 } }).screen.ambientAfter, 120);
    }

    function test_screen_card() {
        compare(cfg({ screen: { card: "primary" } }).screen.card, "primary");
        compare(cfg({ screen: { card: "pointer" } }).screen.card, "pointer");
        compare(cfg({ screen: { card: "all" } }).screen.card, "all");
        compare(cfg({ screen: { card: "second" } }).screen.card, "all");
        compare(cfg({ screen: { card: 1 } }).screen.card, "all");
    }

    function test_power_show_buttons() {
        compare(cfg({ power: { showButtons: false } }).power.showButtons, false);
        compare(cfg({ power: { showButtons: "no" } }).power.showButtons, true);
        compare(cfg({ power: 0 }).power.showButtons, true);
    }

    function test_language() {
        let ok = ["fr", "fr_FR", "fr-FR", "en_US", "zh_Hans_CN", "ast", "sr_RS", "de_DE", "pt_BR"];
        for (let i = 0; i < ok.length; i++)
            compare(cfg({ language: ok[i] }).language, ok[i]);
        let bad = ["", "F", "FR", "fr_", "fr FR", "fr_F", "en_US.UTF-8", "../x", "fr\n", "a".repeat(36), "fr_" + "A".repeat(40), 5, null, ["fr"]];
        for (let j = 0; j < bad.length; j++)
            compare(cfg({ language: bad[j] }).language, "", String(bad[j]));
        compare(cfg({ language: "fr_" + "A".repeat(8) + "_" + "B".repeat(8) + "_" + "C".repeat(8) + "_" + "D".repeat(5) }).language.length, 35);
    }

    // -- firstBoot (« `greeter.json` »): the first-boot engine's socket, present only when the machine is armed --

    readonly property string engineSocket: "/run/hyprnux-firstboot/wizard.sock"

    function test_first_boot_is_absent_unless_the_machine_is_armed() {
        verify(!("firstBoot" in cfg({})));
        verify(!("firstBoot" in GreeterConfig.example()));
        compare(cfg({ firstBoot: { socket: engineSocket } }).firstBoot, { socket: engineSocket });
    }

    function test_first_boot_keeps_the_one_key_the_contract_names() {
        let kept = cfg({ firstBoot: { socket: engineSocket, extra: 1, socketPath: "/other.sock" } }).firstBoot;
        compare(Object.keys(kept), ["socket"]);
        compare(kept.socket, engineSocket);
        verify(!("firstBoot" in cfg({ firstBoot: { socketPath: engineSocket } })), "only `socket` names it");
    }

    function test_first_boot_that_is_not_a_plain_absolute_socket_path_means_no_wizard() {
        let bad = [{}, { socket: "" }, { socket: "/" }, { socket: "wizard.sock" }, { socket: "./wizard.sock" },
                   { socket: "run/wizard.sock" }, { socket: "/run/../wizard.sock" }, { socket: "/run/./wizard.sock" },
                   { socket: "/run//wizard.sock" }, { socket: "/run/wizard.sock/" }, { socket: "/run/wiz\nard.sock" },
                   { socket: "/run/\u0000wizard.sock" }, { socket: "/" + "a".repeat(107) }, { socket: 5 },
                   { socket: null },
                   { socket: ["/run/wizard.sock"] }, { socket: { path: "/run/wizard.sock" } },
                   null, "/run/wizard.sock", 5, true, [], [{ socket: "/run/wizard.sock" }]];
        for (let i = 0; i < bad.length; i++) {
            let r = GreeterConfig.parse(JSON.stringify({ version: 1, firstBoot: bad[i] }));
            verify(r.ok, "the rest of the file stays valid: " + JSON.stringify(bad[i]));
            verify(!("firstBoot" in r.config), JSON.stringify(bad[i]));
        }
    }

    function test_first_boot_leaves_every_other_field_alone() {
        let armed = cfg({ firstBoot: { socket: "/run/hyprnux-firstboot/wizard.sock" }, look: { theme: "light" } });
        compare(armed.look.theme, "light");
        let expected = GreeterConfig.example();
        expected.look.theme = "light";
        expected.firstBoot = { socket: "/run/hyprnux-firstboot/wizard.sock" };
        compare(armed, expected);
    }

    // -- The picture's overshoot, the desktop's panorama on its first workspace --

    function readFile(relativePath) {
        let xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl(relativePath), false);
        xhr.send();
        verify(xhr.responseText.length > 0, "read " + relativePath);
        return xhr.responseText;
    }

    function test_background_overshoot_is_kept() {
        compare(cfg({ look: { background: { overshoot: 35 } } }).look.background.overshoot, 35);
        compare(cfg({ look: { background: { overshoot: 12.35 } } }).look.background.overshoot, 12.35);
        compare(cfg({ look: { background: { mode: "image", image: "/usr/share/backgrounds/a.jpg", overshoot: 0 } } }).look.background,
            { mode: "image", image: "/usr/share/backgrounds/a.jpg", color: "#080A1E", overshoot: 0, fill: "fill" }, "0: the panorama off");
    }

    // The picture fits its frame as the desktop's wallpaper.fillMode does, cropped or stretched.
    function test_background_fill_is_fill_or_stretch() {
        compare(cfg({ look: { background: { fill: "stretch" } } }).look.background.fill, "stretch");
        compare(cfg({ look: { background: { fill: "fill" } } }).look.background.fill, "fill");
        let other = ["fit", "center", "tile", "Stretch", "", null, 5, true, ["stretch"], { v: "stretch" }];
        for (let i = 0; i < other.length; i++)
            compare(cfg({ look: { background: { fill: other[i] } } }).look.background.fill, "fill", JSON.stringify(other[i]));
        compare(cfg({ look: { background: { mode: "color", image: null, color: "#080A1E", overshoot: 20 } } }).look.background.fill, "fill",
            "a greeter.json from before the key: cropped, as before");
        compare(GreeterConfig.example().look.background.fill, "fill");
    }

    function test_a_greeter_json_without_the_overshoot_takes_20() {
        // What an older render-config wrote: the background with no overshoot key.
        compare(cfg({ look: { background: { mode: "color", image: null, color: "#080A1E" } } }).look.background.overshoot, 20);
        compare(cfg({ look: {} }).look.background.overshoot, 20);
        compare(cfg({}).look.background.overshoot, 20);
    }

    function test_a_wrong_type_overshoot_takes_20() {
        let bad = ["35", true, null, [35], { v: 35 }, ""];
        for (let i = 0; i < bad.length; i++)
            compare(cfg({ look: { background: { overshoot: bad[i] } } }).look.background.overshoot, 20, JSON.stringify(bad[i]));
    }

    function test_the_overshoot_is_clamped_to_0_100_like_render_config() {
        compare(cfg({ look: { background: { overshoot: 500 } } }).look.background.overshoot, 100);
        compare(cfg({ look: { background: { overshoot: -5 } } }).look.background.overshoot, 0);
        compare(cfg({ look: { background: { overshoot: 100 } } }).look.background.overshoot, 100);
    }

    function test_the_fallback_is_the_shells_shipped_panorama() {
        let w = JSON.parse(readFile("../config/default.json")).wallpaper;
        compare([w.panoramic.enabled, w.fillMode, w.panoramic.overshoot], [true, "fill", GreeterConfig.example().look.background.overshoot],
            "the shell's defaults draw a panorama of the greeter's fallback overshoot");
        let wallpaper = readFile("../modules/wallpaper/Wallpaper.qml");
        verify(wallpaper.indexOf('Config.get("wallpaper.panoramic.overshoot", 20)') !== -1, "the desktop's own fallback is 20 too");
    }

    // In the source: the backdrop and the frost draw the picture that much wider, from the screen's left edge.
    function test_the_backdrop_and_the_frost_draw_the_picture_wider() {
        let context = readFile("../modules/greeter/GreeterContext.qml");
        verify(context.indexOf("readonly property real pictureWidthFactor: 1 + root.look.background.overshoot / 100") !== -1,
            "GreeterContext: the factor from look.background.overshoot");
        let screen = readFile("../modules/greeter/GreeterScreen.qml");
        verify(/id: _image\s+x: 0\s+y: 0\s+width: parent\.width \* root\.context\.pictureWidthFactor\s+height: parent\.height/.test(screen),
            "GreeterScreen: the picture from the left edge, the factor wider");
        verify(screen.indexOf("sourceSize: Qt.size(Math.round(root.modelData.width * root.context.pictureWidthFactor * root._pixelRatio), "
            + "Math.round(root.modelData.height * root._pixelRatio))") !== -1, "GreeterScreen: loaded at the size it is drawn");
        let card = readFile("../modules/greeter/GreeterCard.qml");
        verify(card.indexOf("widthFactor: root.context !== null ? root.context.pictureWidthFactor : 1") !== -1,
            "GreeterCard: the frost gets the same factor");
        let frost = readFile("../components/auth/AuthFrost.qml");
        verify(/visible: false\s+clip: true/.test(frost), "AuthFrost: its small copy keeps to the screen");
        verify(/id: _image\s+x: 0\s+y: 0\s+width: parent\.width \* root\.widthFactor\s+height: parent\.height/.test(frost),
            "AuthFrost: the picture from the left edge, the factor wider, as the backdrop draws it");
        verify(frost.indexOf("property real widthFactor: 1") !== -1, "AuthFrost: the lock screen's frost keeps the screen's width");
    }

    // The backdrop and the frost fit the picture the same way, from look.background.fill.
    function test_the_backdrop_and_the_frost_fit_the_picture_as_the_desktop() {
        let context = readFile("../modules/greeter/GreeterContext.qml");
        verify(context.indexOf('readonly property int pictureFillMode: root.look.background.fill === "stretch" ? Image.Stretch : Image.PreserveAspectCrop') !== -1,
            "GreeterContext: stretched for stretch, cropped otherwise");
        let screen = readFile("../modules/greeter/GreeterScreen.qml");
        verify(/id: _image[\s\S]*?fillMode: root\.context\.pictureFillMode\n/.test(screen), "GreeterScreen: the picture fits as the context says");
        let card = readFile("../modules/greeter/GreeterCard.qml");
        verify(card.indexOf("fillMode: root.context !== null ? root.context.pictureFillMode : Image.PreserveAspectCrop") !== -1,
            "GreeterCard: the frost fits it the same way");
        let wallpaper = readFile("../modules/wallpaper/Wallpaper.qml");
        verify(wallpaper.indexOf('case "stretch": return Image.Stretch;') !== -1, "the desktop's stretch is Qt's Stretch too");
        verify(wallpaper.indexOf('&& (root.fillMode === "fill" || root.fillMode === "stretch")') !== -1,
            "the desktop keeps its panorama under fill and stretch");
    }
}

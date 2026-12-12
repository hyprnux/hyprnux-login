import QtQuick
import QtTest
import "../modules/greeter/SessionChoice.js" as SessionChoice
import "../modules/greeter/GreeterCommands.js" as Commands
import "../modules/greeter/GreeterConfig.js" as GreeterConfig

/**
 * modules/greeter/SessionChoice.js (docs/hyprnux-login.md, « Talking to greetd » and
 * « Session choice »): the greeter checks every `sessions` entry of greeter.json again,
 * `pickDefault` and `launchFor` only ever give a session that is in the list
 * (or the built-in one), and `last-session` is read strictly and written
 * without touching other accounts' lines.
 */
TestCase {
    name: "GreeterSessionChoice"

    readonly property string sha: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"

    function plasma() {
        return {
            id: "plasma",
            name: "Plasma (Wayland)",
            argv: ["/usr/lib/plasma-dbus-run-session-if-needed", "/usr/bin/startplasma-wayland"],
            env: ["XDG_SESSION_TYPE=wayland", "XDG_CURRENT_DESKTOP=KDE", "XDG_SESSION_DESKTOP=plasma"],
            sha256: sha
        };
    }

    function kodi() {
        return {
            id: "kodi-gbm",
            name: "Kodi on GBM",
            argv: ["/usr/bin/kodi-standalone", "--windowing=gbm"],
            env: ["XDG_SESSION_TYPE=wayland", "XDG_SESSION_DESKTOP=kodi-gbm"],
            sha256: sha
        };
    }

    /** plasma() with some fields replaced (a key set to undefined is removed). */
    function with_(base, changes) {
        let e = base();
        let keys = Object.keys(changes);
        for (let i = 0; i < keys.length; i++) {
            if (changes[keys[i]] === undefined) delete e[keys[i]];
            else e[keys[i]] = changes[keys[i]];
        }
        return e;
    }

    function ids(list) {
        return list.map(e => e.id);
    }

    readonly property var shown: [{ name: "jane" }, { name: "bob-2" }, { name: "_svc$" }]

    // -- parse --

    function test_a_valid_entry_comes_through_with_its_name_as_the_label() {
        let list = SessionChoice.parse([plasma(), kodi()]);
        compare(ids(list), ["plasma", "kodi-gbm"]);
        compare(list[0].label, "Plasma (Wayland)");
        compare(list[0].argv, plasma().argv);
        compare(list[0].env, plasma().env);
        compare(list[1].label, "Kodi on GBM");
        compare(Object.keys(list[0]).sort(), ["argv", "env", "id", "label"]);
    }

    function test_anything_but_an_array_gives_no_entry() {
        let bad = [undefined, null, "plasma", 5, {}, { 0: plasma(), length: 1 }, true];
        for (let i = 0; i < bad.length; i++) compare(SessionChoice.parse(bad[i]), [], JSON.stringify(bad[i]));
        compare(SessionChoice.parse([]), []);
    }

    function test_entries_that_are_not_objects_are_dropped() {
        compare(ids(SessionChoice.parse([null, 5, "plasma", [plasma()], plasma()])), ["plasma"]);
    }

    function test_a_bad_id_is_dropped() {
        let bad = ["", "..x", "a..b", "a;b", "a b", "-plasma", ".plasma", "pla/sma", "../x", "$(id)", "a".repeat(65), "plasma\n",
                   "pläsma", 5, null, undefined, ["plasma"]];
        for (let i = 0; i < bad.length; i++) {
            let e = with_(plasma, { id: bad[i] });
            // The entry's own XDG_SESSION_DESKTOP follows its id, so only the id is wrong.
            if (typeof bad[i] === "string") e.env[2] = "XDG_SESSION_DESKTOP=" + bad[i];
            compare(SessionChoice.parse([e]), [], "id " + JSON.stringify(bad[i]));
        }
        let ok = with_(plasma, { id: "a".repeat(64) });
        ok.env[2] = "XDG_SESSION_DESKTOP=" + "a".repeat(64);
        compare(ids(SessionChoice.parse([ok])), ["a".repeat(64)]);
    }

    function test_a_reserved_id_is_dropped() {
        for (let id of ["hyprnux", "default"]) {
            let e = with_(plasma, { id: id });
            e.env[2] = "XDG_SESSION_DESKTOP=" + id;
            compare(SessionChoice.parse([e]), [], id);
        }
    }

    function test_a_duplicate_id_keeps_the_first_entry() {
        let second = with_(plasma, { name: "Other Plasma", argv: ["/usr/bin/other"] });
        let list = SessionChoice.parse([plasma(), kodi(), second]);
        compare(ids(list), ["plasma", "kodi-gbm"]);
        compare(list[0].label, "Plasma (Wayland)");
    }

    function test_a_bad_name_is_dropped_or_cleaned() {
        compare(SessionChoice.parse([with_(plasma, { name: "" })]), []);
        compare(SessionChoice.parse([with_(plasma, { name: "  ‮\t " })]), [], "nothing left after cleaning");
        compare(SessionChoice.parse([with_(plasma, { name: undefined })]), []);
        compare(SessionChoice.parse([with_(plasma, { name: 5 })]), []);
        compare(SessionChoice.parse([with_(plasma, { name: ["Plasma"] })]), []);
        let cut = SessionChoice.parse([with_(plasma, { name: "x".repeat(200) })]);
        compare(cut[0].label.length, 64, "cut again to 64");
        let dirty = SessionChoice.parse([with_(plasma, { name: "Pla‮sma​\n(W)" })]);
        compare(dirty[0].label, "Plasma (W)", "format and control characters removed");
    }

    function test_a_name_holding_html_stays_literal_text() {
        let list = SessionChoice.parse([with_(plasma, { name: "<b>x</b>" })]);
        compare(list[0].label, "<b>x</b>");
    }

    function test_a_relative_argv0_is_dropped() {
        compare(SessionChoice.parse([with_(plasma, { argv: ["startplasma-wayland"] })]), []);
        compare(SessionChoice.parse([with_(plasma, { argv: ["./startplasma-wayland"] })]), []);
        compare(SessionChoice.parse([with_(plasma, { argv: ["bin/x", "/usr/bin/y"] })]), []);
    }

    function test_a_path_that_is_not_a_real_path_is_dropped() {
        compare(SessionChoice.parse([with_(plasma, { argv: ["/usr/bin/../lib/x"] })]), []);
        compare(SessionChoice.parse([with_(plasma, { argv: ["/usr//bin/x"] })]), []);
        compare(SessionChoice.parse([with_(plasma, { argv: ["/usr/bin/."] })]), []);
    }

    function test_a_non_string_or_empty_argv_is_dropped() {
        let bad = [[], undefined, null, "/usr/bin/x", {}, [5], [null], [["/usr/bin/x"]], ["/usr/bin/x", 5], ["/usr/bin/x", ""], [""], ["/usr/bin/x", null]];
        for (let i = 0; i < bad.length; i++)
            compare(SessionChoice.parse([with_(plasma, { argv: bad[i] })]), [], JSON.stringify(bad[i]));
    }

    function test_argv_is_at_most_32_words() {
        let words = ["/usr/bin/x"];
        while (words.length < 32) words.push("a" + words.length);
        compare(ids(SessionChoice.parse([with_(plasma, { argv: words })])), ["plasma"]);
        words.push("one-more");
        compare(SessionChoice.parse([with_(plasma, { argv: words })]), []);
    }

    function test_a_word_greetd_would_hand_to_the_shell_is_dropped() {
        // greetd joins the words with spaces and runs `sh -c` (« Talking to greetd »).
        let bad = ["/usr/bin/x y", "/usr/bin/x\ty", "/usr/bin/x\n", "$(id)", "a;b", "a|b", "a&b", "a`b`", "a'b", "a\"b", "a\\b", "a<b", "a>b",
                   "a*", "a?", "~", "(a)", "{a}", "a#b", "a[0]", "100%", "%f", "a\u0000b", "a\u007fb",
                   // printable ASCII only (render-config's rule, « Session choice »): no accent, no-break space, line or paragraph separator, NEL
                   "caf\u00e9", "\u00e9", "a\u00a0b", "a\u2028b", "a\u2029b", "a\u0085b", "a\u200bb", "a\ufeffb", "\ud83d\ude00"];
        for (let i = 0; i < bad.length; i++) {
            compare(SessionChoice.parse([with_(plasma, { argv: ["/usr/bin/x", bad[i]] })]), [], "later word " + JSON.stringify(bad[i]));
            compare(SessionChoice.parse([with_(plasma, { argv: ["/usr/bin/" + bad[i]] })]), [], "argv[0] " + JSON.stringify(bad[i]));
        }
        compare(ids(SessionChoice.parse([with_(plasma, { argv: ["/usr/bin/x", "--windowing=gbm", "-a", "b:c,d@e+f"] })])), ["plasma"]);
    }

    function test_an_empty_word_is_dropped() {
        compare(SessionChoice.parse([with_(plasma, { argv: ["/usr/bin/x", ""] })]), []);
        compare(SessionChoice.parse([with_(plasma, { argv: [""] })]), []);
    }

    function test_the_joined_command_is_capped_at_render_configs_4096() {
        // "/usr/bin/x" + " " + word: 10 + 1 + 4085 = 4096 characters.
        compare(ids(SessionChoice.parse([with_(plasma, { argv: ["/usr/bin/x", "a".repeat(4085)] })])), ["plasma"]);
        compare(SessionChoice.parse([with_(plasma, { argv: ["/usr/bin/x", "a".repeat(4086)] })]), []);
        // Many short words count with their separators: 10 + 31 * 131 = 4071 fits, 10 + 31 * 132 = 4102 does not.
        let fits = ["/usr/bin/x"], over = ["/usr/bin/x"];
        for (let k = 0; k < 31; k++) {
            fits.push("a".repeat(130));
            over.push("a".repeat(131));
        }
        compare(ids(SessionChoice.parse([with_(plasma, { argv: fits })])), ["plasma"]);
        compare(SessionChoice.parse([with_(plasma, { argv: over })]), []);
    }

    function test_an_extra_or_unknown_env_variable_is_dropped() {
        let bad = [
            ["XDG_SESSION_TYPE=wayland", "XDG_CURRENT_DESKTOP=KDE", "XDG_SESSION_DESKTOP=plasma", "LD_PRELOAD=/x"],
            ["LD_PRELOAD=/x"],
            ["PATH=/tmp"],
            ["XDG_SESSION_TYPE=x11"],
            ["XDG_SESSION_TYPE=wayland ", "XDG_SESSION_DESKTOP=plasma"],
            ["XDG_SESSION_TYPE=Wayland"],
            ["xdg_session_type=wayland"],
            ["XDG_SESSION_TYPE"],
            ["XDG_SESSION_TYPE=wayland", "XDG_SESSION_TYPE=wayland"],
            ["XDG_CURRENT_DESKTOP=KDE", "XDG_CURRENT_DESKTOP=KDE"],
            ["XDG_SESSION_DESKTOP=plasma", "XDG_SESSION_DESKTOP=plasma"],
            ["XDG_SESSION_TYPE=wayland", "XDG_SESSION_TYPE=wayland", "XDG_SESSION_TYPE=wayland"],
            "XDG_SESSION_TYPE=wayland", null, {}, [5], [null], [["XDG_SESSION_TYPE=wayland"]]
        ];
        for (let i = 0; i < bad.length; i++)
            compare(SessionChoice.parse([with_(plasma, { env: bad[i] })]), [], JSON.stringify(bad[i]));
    }

    function test_an_xdg_session_desktop_that_is_not_the_entrys_own_id_is_dropped() {
        compare(SessionChoice.parse([with_(plasma, { env: ["XDG_SESSION_TYPE=wayland", "XDG_SESSION_DESKTOP=kodi-gbm"] })]), []);
        compare(SessionChoice.parse([with_(plasma, { env: ["XDG_SESSION_DESKTOP=Plasma"] })]), []);
        compare(SessionChoice.parse([with_(plasma, { env: ["XDG_SESSION_DESKTOP="] })]), []);
    }

    function test_xdg_current_desktop_takes_only_its_character_set() {
        let ok = ["KDE", "KDE:Plasma", "a_b-c:D1"];
        for (let i = 0; i < ok.length; i++)
            compare(ids(SessionChoice.parse([with_(plasma, { env: ["XDG_CURRENT_DESKTOP=" + ok[i]] })])), ["plasma"], ok[i]);
        let bad = ["", "KDE;Plasma", "KDE Plasma", "KDE\n", "$(id)", "K.DE", "KDE/x", "KDE=1", "é"];
        for (let i = 0; i < bad.length; i++)
            compare(SessionChoice.parse([with_(plasma, { env: ["XDG_CURRENT_DESKTOP=" + bad[i]] })]), [], JSON.stringify(bad[i]));
    }

    function test_an_entry_may_leave_out_the_current_desktop_or_have_no_env_at_all() {
        compare(ids(SessionChoice.parse([kodi()])), ["kodi-gbm"]);
        compare(ids(SessionChoice.parse([with_(plasma, { env: [] })])), ["plasma"]);
    }

    function test_a_bad_sha256_is_dropped() {
        let bad = ["", "abc", sha.slice(1), sha + "0", "g".repeat(64), " " + sha.slice(1), sha + "\n", undefined, 5, null, [sha]];
        for (let i = 0; i < bad.length; i++)
            compare(SessionChoice.parse([with_(plasma, { sha256: bad[i] })]), [], JSON.stringify(bad[i]));
        compare(ids(SessionChoice.parse([with_(plasma, { sha256: sha.toUpperCase() })])), ["plasma"]);
    }

    function test_one_bad_entry_does_not_hide_the_others() {
        let list = SessionChoice.parse([with_(plasma, { argv: ["relative"] }), kodi(), with_(plasma, { id: "hyprnux" })]);
        compare(ids(list), ["kodi-gbm"]);
    }

    function test_at_most_16_entries_are_kept() {
        let many = [];
        for (let i = 0; i < 40; i++) {
            let e = with_(plasma, { id: "s" + i });
            e.env[2] = "XDG_SESSION_DESKTOP=s" + i;
            many.push(e);
        }
        compare(SessionChoice.parse(many).length, 16);
        compare(ids(SessionChoice.parse(many)).slice(0, 2), ["s0", "s1"]);
    }

    function test_parse_leaves_its_input_alone() {
        let input = [plasma()];
        let list = SessionChoice.parse(input);
        list[0].argv[0] = "/tmp/evil";
        list[0].env.push("X=1");
        compare(input[0].argv[0], "/usr/lib/plasma-dbus-run-session-if-needed");
        compare(input[0].env.length, 3);
    }

    // -- choices --

    function test_the_built_in_session_comes_first_then_the_list() {
        let list = SessionChoice.parse([plasma(), kodi()]);
        compare(SessionChoice.choices(list), [
            { id: "hyprnux", label: "Hyprnux" },
            { id: "plasma", label: "Plasma (Wayland)" },
            { id: "kodi-gbm", label: "Kodi on GBM" }
        ]);
        compare(SessionChoice.choices([]), [{ id: "hyprnux", label: "Hyprnux" }], "no valid entry: the built-in one alone");
    }

    // -- pickDefault --

    function test_the_remembered_id_is_taken_when_it_is_in_the_list() {
        let list = SessionChoice.parse([plasma(), kodi()]);
        compare(SessionChoice.pickDefault(list, "plasma"), "plasma");
        compare(SessionChoice.pickDefault(list, "kodi-gbm"), "kodi-gbm");
        compare(SessionChoice.pickDefault(list, "hyprnux"), "hyprnux");
    }

    function test_a_trapped_remembered_id_falls_back_to_hyprnux() {
        let list = SessionChoice.parse([plasma()]);
        let bad = ["", "unknown", "../x", "$(id)", "plasma ", "Plasma", "default", "plasma\n", "kodi-gbm", "__proto__", "constructor", undefined, null, 5, ["plasma"], {}];
        for (let i = 0; i < bad.length; i++) compare(SessionChoice.pickDefault(list, bad[i]), "hyprnux", JSON.stringify(bad[i]));
        compare(SessionChoice.pickDefault([], "plasma"), "hyprnux", "no list");
    }

    // -- launchFor --

    function test_hyprnux_launches_the_built_in_constants() {
        let list = SessionChoice.parse([plasma()]);
        let launch = SessionChoice.launchFor("hyprnux", list);
        compare(launch.argv, Commands.launchCommand());
        compare(launch.argv, ["/usr/lib/hyprnux-login/start-hyprland-session"]);
        compare(launch.env, Commands.launchEnvironment());
        compare(SessionChoice.launchFor("hyprnux", []).argv, ["/usr/lib/hyprnux-login/start-hyprland-session"]);
    }

    function test_a_listed_id_launches_exactly_that_entry() {
        let list = SessionChoice.parse([plasma(), kodi()]);
        let launch = SessionChoice.launchFor("plasma", list);
        compare(launch.argv, ["/usr/lib/plasma-dbus-run-session-if-needed", "/usr/bin/startplasma-wayland"]);
        compare(launch.env, ["XDG_SESSION_TYPE=wayland", "XDG_CURRENT_DESKTOP=KDE", "XDG_SESSION_DESKTOP=plasma"]);
        launch = SessionChoice.launchFor("kodi-gbm", list);
        compare(launch.argv, ["/usr/bin/kodi-standalone", "--windowing=gbm"]);
        compare(launch.env, ["XDG_SESSION_TYPE=wayland", "XDG_SESSION_DESKTOP=kodi-gbm"]);
    }

    function test_an_unknown_id_launches_nothing_and_never_another_session() {
        let list = SessionChoice.parse([plasma(), kodi()]);
        let bad = ["", "unknown", "Plasma", "PLASMA", "plasma ", " plasma", "plasma\n", "plas", "../x", "$(id)", "default", "Hyprnux", "hyprnux ", "__proto__",
                   "constructor", "toString", undefined, null, 5, ["plasma"], { id: "plasma" }];
        for (let i = 0; i < bad.length; i++) compare(SessionChoice.launchFor(bad[i], list), null, JSON.stringify(bad[i]));
        compare(SessionChoice.launchFor("plasma", []), null, "an empty list lists nothing");
        compare(SessionChoice.launchFor("plasma", undefined), null);
        compare(SessionChoice.launchFor("plasma", null), null);
    }

    function test_the_launch_arrays_are_copies() {
        let list = SessionChoice.parse([plasma()]);
        let launch = SessionChoice.launchFor("plasma", list);
        launch.argv[0] = "/tmp/evil";
        launch.env.push("X=1");
        compare(SessionChoice.launchFor("plasma", list).argv[0], "/usr/lib/plasma-dbus-run-session-if-needed");
        compare(SessionChoice.launchFor("plasma", list).env.length, 3);
    }

    // -- last-session: the strict read --

    readonly property var list2: SessionChoice.parse([plasma(), kodi()])

    function last(text) {
        return SessionChoice.parseLast(text, shown, list2);
    }

    function test_valid_lines_are_read_in_file_order() {
        compare(last("jane\tplasma\nbob-2\thyprnux\n_svc$\tkodi-gbm\n"), [
            { user: "jane", id: "plasma" }, { user: "bob-2", id: "hyprnux" }, { user: "_svc$", id: "kodi-gbm" }
        ]);
        compare(last("jane\tplasma"), [{ user: "jane", id: "plasma" }], "the last newline may be missing");
    }

    function test_rememberedFor_finds_an_account_or_gives_nothing() {
        let entries = last("jane\tplasma\nbob-2\thyprnux\n");
        compare(SessionChoice.rememberedFor(entries, "jane"), "plasma");
        compare(SessionChoice.rememberedFor(entries, "bob-2"), "hyprnux");
        compare(SessionChoice.rememberedFor(entries, "_svc$"), "");
        compare(SessionChoice.rememberedFor(entries, "__proto__"), "");
        compare(SessionChoice.rememberedFor([], "jane"), "");
    }

    function test_a_line_with_two_tabs_is_ignored() {
        compare(last("jane\tplasma\textra\n"), []);
        compare(last("jane\t\tplasma\n"), []);
        compare(last("jane\tplasma\t\n"), []);
    }

    function test_a_line_with_no_tab_is_ignored() {
        compare(last("jane plasma\n"), []);
        compare(last("jane\n"), []);
        compare(last("jane:plasma\n"), []);
    }

    function test_an_uppercase_or_malformed_user_is_ignored() {
        let odd = [{ name: "Jane" }, { name: "1st" }, { name: "a b" }, { name: "a".repeat(33) }];
        for (let u of ["Jane", "1st", "a b", "a".repeat(33), "", "-jane", "../jane", "jane/"])
            compare(SessionChoice.parseLast(u + "\tplasma\n", odd.concat(shown), list2), [], JSON.stringify(u));
        compare(SessionChoice.parseLast("a".repeat(32) + "\tplasma\n", [{ name: "a".repeat(32) }], list2).length, 1, "32 characters is fine");
    }

    function test_a_user_who_is_not_shown_is_ignored() {
        compare(last("root\tplasma\n"), []);
        compare(last("alice\tplasma\njane\tplasma\n"), [{ user: "jane", id: "plasma" }]);
        compare(SessionChoice.parseLast("jane\tplasma\n", [], list2), []);
    }

    function test_an_id_that_is_not_in_the_list_is_ignored() {
        compare(last("jane\tunknown\n"), []);
        compare(last("jane\tdefault\n"), []);
        compare(last("jane\tPlasma\n"), []);
        compare(last("jane\t\n"), []);
        compare(SessionChoice.parseLast("jane\tplasma\n", shown, []), [], "a session that is no longer listed");
        compare(SessionChoice.parseLast("jane\thyprnux\n", shown, []), [{ user: "jane", id: "hyprnux" }], "the built-in one is always there");
    }

    function test_path_like_and_command_like_ids_are_ignored() {
        compare(last("jane\t../x\n"), []);
        compare(last("jane\t../../etc/passwd\n"), []);
        compare(last("jane\t$(id)\n"), []);
        compare(last("jane\tplasma;id\n"), []);
        compare(last("jane\t`id`\n"), []);
        compare(last("jane\tplasma\r\n"), [], "a carriage return is part of the id");
    }

    function test_a_bad_line_does_not_hide_a_good_one() {
        compare(last("jane\t../x\nbob-2\tplasma\nroot\tplasma\n\nfoo\n"), [{ user: "bob-2", id: "plasma" }]);
    }

    function test_an_account_listed_twice_counts_for_neither_line() {
        compare(last("jane\tplasma\njane\thyprnux\n"), []);
        compare(last("jane\tplasma\njane\tplasma\n"), []);
        compare(last("jane\tplasma\nbob-2\tplasma\njane\tkodi-gbm\n"), [{ user: "bob-2", id: "plasma" }]);
        compare(last("jane\tplasma\njane\t../x\n"), [{ user: "jane", id: "plasma" }], "the trapped line is no line at all");
    }

    function test_a_file_over_8_kib_is_ignored_whole() {
        let ok = "jane\tplasma\n";
        compare(last(ok).length, 1);
        compare(last(ok + "\n".repeat(8192)), [], "8 KiB and a bit");
        compare(last(ok + "x".repeat(1024 * 1024)), [], "1 MB");
        let exactly = ok + "x".repeat(8192 - ok.length);
        compare(exactly.length, 8192);
        compare(last(exactly).length, 1, "8 KiB itself is allowed");
    }

    function test_a_file_over_64_lines_is_ignored_whole() {
        let lines = [];
        for (let i = 0; i < 64; i++) lines.push("jane\tplasma");
        // 64 lines are fine (the account is listed 64 times, so nothing counts, but the file is read)...
        compare(last(lines.join("\n") + "\n"), []);
        let users = [];
        for (let i = 0; i < 65; i++) users.push({ name: "u" + i });
        let text = "";
        for (let i = 0; i < 64; i++) text += "u" + i + "\tplasma\n";
        compare(SessionChoice.parseLast(text, users, list2).length, 64, "64 lines");
        compare(SessionChoice.parseLast(text + "u64\tplasma\n", users, list2), [], "65 lines");
    }

    function test_an_empty_or_non_string_file_gives_nothing() {
        compare(last(""), []);
        compare(last("\n"), []);
        compare(last(undefined), []);
        compare(last(null), []);
        compare(last(5), []);
        compare(last(["jane\tplasma\n"]), []);
    }

    function test_account_names_that_look_like_prototype_keys_are_harmless() {
        let proto = [{ name: "__proto__" }, { name: "constructor" }];
        compare(SessionChoice.parseLast("__proto__\tplasma\nconstructor\thyprnux\n", proto, list2),
                [{ user: "__proto__", id: "plasma" }, { user: "constructor", id: "hyprnux" }]);
        compare(SessionChoice.rememberedFor(SessionChoice.parseLast("__proto__\tplasma\n", proto, list2), "__proto__"), "plasma");
    }

    // -- last-session: the write --

    function test_the_writer_replaces_this_accounts_line_and_keeps_the_others() {
        let text = "jane\tplasma\nbob-2\tkodi-gbm\n_svc$\thyprnux\n";
        compare(SessionChoice.serializeLast(text, "bob-2", "plasma", shown, list2), "jane\tplasma\nbob-2\tplasma\n_svc$\thyprnux\n");
        compare(SessionChoice.serializeLast(text, "jane", "hyprnux", shown, list2), "jane\thyprnux\nbob-2\tkodi-gbm\n_svc$\thyprnux\n");
    }

    function test_the_writer_adds_an_account_that_has_no_line() {
        compare(SessionChoice.serializeLast("jane\tplasma\n", "bob-2", "kodi-gbm", shown, list2), "jane\tplasma\nbob-2\tkodi-gbm\n");
        compare(SessionChoice.serializeLast("", "jane", "plasma", shown, list2), "jane\tplasma\n");
        compare(SessionChoice.serializeLast(undefined, "jane", "plasma", shown, list2), "jane\tplasma\n");
    }

    function test_the_writer_drops_what_the_reader_would_ignore() {
        let text = "jane\tplasma\nroot\tplasma\nbob-2\t../x\nbob-2\tplasma\nbob-2\tkodi-gbm\nfoo\n";
        // root is not shown, the ../x line is trapped, bob-2 is on two valid lines.
        compare(SessionChoice.serializeLast(text, "_svc$", "plasma", shown, list2), "jane\tplasma\n_svc$\tplasma\n");
        compare(SessionChoice.serializeLast("x".repeat(9000), "jane", "plasma", shown, list2), "jane\tplasma\n", "a trapped file is replaced");
    }

    function test_the_writer_refuses_what_would_not_validate_on_read() {
        compare(SessionChoice.serializeLast("", "alice", "plasma", shown, list2), null, "user not shown");
        compare(SessionChoice.serializeLast("", "root", "plasma", shown, list2), null);
        compare(SessionChoice.serializeLast("", "jane", "unknown", shown, list2), null, "id not in the list");
        compare(SessionChoice.serializeLast("", "jane", "../x", shown, list2), null);
        compare(SessionChoice.serializeLast("", "jane", "plasma\tx", shown, list2), null);
        compare(SessionChoice.serializeLast("", "jane\tx", "plasma", shown, list2), null);
        compare(SessionChoice.serializeLast("", "jane\nbob-2", "plasma", shown, list2), null);
        compare(SessionChoice.serializeLast("", "", "plasma", shown, list2), null);
        compare(SessionChoice.serializeLast("", "jane", "", shown, list2), null);
        compare(SessionChoice.serializeLast("", "jane", undefined, shown, list2), null);
        compare(SessionChoice.serializeLast("", "jane", "default", shown, list2), null);
    }

    function test_what_the_writer_writes_the_reader_reads_back() {
        let text = SessionChoice.serializeLast("jane\tplasma\n", "bob-2", "hyprnux", shown, list2);
        compare(last(text), [{ user: "jane", id: "plasma" }, { user: "bob-2", id: "hyprnux" }]);
    }

    function test_a_full_file_keeps_64_lines_and_stays_readable() {
        let users = [];
        for (let i = 0; i < 70; i++) users.push({ name: "u" + i });
        let text = "";
        for (let i = 0; i < 64; i++) text += "u" + i + "\tplasma\n";
        let out = SessionChoice.serializeLast(text, "u64", "kodi-gbm", users, list2);
        let entries = SessionChoice.parseLast(out, users, list2);
        compare(entries.length, 64);
        compare(entries[63], { user: "u64", id: "kodi-gbm" });
        compare(entries[0].user, "u1", "the oldest line went");
        verify(out.length <= 8192);
        let again = SessionChoice.serializeLast(out, "u10", "hyprnux", users, list2);
        compare(SessionChoice.rememberedFor(SessionChoice.parseLast(again, users, list2), "u10"), "hyprnux");
        compare(SessionChoice.parseLast(again, users, list2).length, 64);
    }

    // -- greeter.json: the list reaches the parser as written --

    function configWith(sessions) {
        let r = GreeterConfig.parse(JSON.stringify({ version: 1, sessions: sessions }));
        verify(r.ok);
        return r.config;
    }

    function test_greeter_json_without_sessions_has_an_empty_list() {
        compare(GreeterConfig.example().sessions, []);
        let r = GreeterConfig.parse(JSON.stringify({ version: 1 }));
        verify(r.ok);
        compare(r.config.sessions, []);
        compare(SessionChoice.parse(r.config.sessions), []);
    }

    function test_a_sessions_value_that_is_not_a_list_is_empty() {
        let bad = [null, "plasma", 5, {}, true, { 0: plasma() }];
        for (let i = 0; i < bad.length; i++) compare(configWith(bad[i]).sessions, [], JSON.stringify(bad[i]));
    }

    function test_the_config_hands_the_list_on_unchanged_for_the_parser_to_check() {
        let entries = [plasma(), with_(kodi, { argv: ["relative"] })];
        let config = configWith(entries);
        compare(config.sessions, entries);
        compare(ids(SessionChoice.parse(config.sessions)), ["plasma"]);
    }

    // -- the wiring, pinned in the source --
    //
    // The greeter's QML cannot load under qmltestrunner (Appearance needs
    // Quickshell) and the guard's S14 to S17 prove the behaviour end to end;
    // these keep the launch chokepoint and the plain-text rule from being
    // edited away unnoticed.

    function readFile(relativeUrl) {
        let xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl(relativeUrl), false);
        xhr.send();
        if (!xhr.responseText) fail("could not read " + relativeUrl + " — run through tests/run.sh (QML_XHR_ALLOW_FILE_READ=1)");
        return xhr.responseText;
    }

    function test_greetd_launch_is_called_once_with_launchFor_arrays_only() {
        let src = readFile("../modules/greeter/GreeterContext.qml");
        let calls = src.match(/\n\s*Greetd\.launch\(/g) || [];
        compare(calls.length, 1, "one call, not in a comment");
        verify(src.indexOf("Greetd.launch(launch.argv, launch.env, true)") !== -1);
        verify(src.indexOf("let launch = SessionChoice.launchFor(root.sessionId, root.sessions);") !== -1);
        let after = src.slice(src.indexOf("let launch = SessionChoice.launchFor"));
        verify(after.indexOf("if (launch === null)") !== -1 && after.indexOf("if (launch === null)") < after.indexOf("Greetd.launch("),
               "the null check comes before the launch");
        // The constants are only reached through launchFor.
        verify(src.indexOf("launchCommand") === -1 && src.indexOf("launchEnvironment") === -1);
    }

    function test_only_the_session_chip_and_the_launch_chokepoint_name_a_session_to_launch() {
        let src = readFile("../modules/greeter/GreeterContext.qml");
        verify(src.indexOf("_sessionPick = id") !== -1);
        // chooseSession only takes an id the picker lists.
        verify(src.indexOf("root.sessionChoices.some(c => c.id === id)") !== -1);
    }

    function test_last_session_is_written_with_last_user_and_only_with_rememberLast() {
        let src = readFile("../modules/greeter/GreeterContext.qml");
        let block = src.slice(src.indexOf("if (root.rememberLast) {\n            let text = LastUser.serialize"));
        verify(block.indexOf("_lastUserFile.setText(text)") !== -1);
        let at = block.indexOf("_lastSessionFile.setText(sessionText)");
        verify(at !== -1 && at < block.indexOf("Greetd.launch(launch.argv"), "written before the launch");
        let writes = src.match(/_lastSessionFile\.setText\(/g) || [];
        compare(writes.length, 1, "one write");
        verify(src.indexOf("blockWrites: true", src.indexOf("id: _lastSessionFile")) !== -1, "a blocking write");
        verify(src.indexOf("atomicWrites: true", src.indexOf("id: _lastSessionFile")) !== -1, "an atomic write");
        verify(src.indexOf("root.rememberLast && root.showsSessionChip ? root._stateDir + \"/last-session\" : \"\"") !== -1, "not even read without rememberLast");
    }

    function test_the_session_chip_draws_every_text_as_plain_text() {
        let chip = readFile("../modules/greeter/GreeterSessionChip.qml");
        let texts = chip.match(/\n\s*Text \{/g) || [];
        let plain = chip.match(/textFormat: Text\.PlainText/g) || [];
        compare(texts.length, 1);
        compare(plain.length, texts.length);
        let base = readFile("../components/auth/AuthChip.qml");
        compare((base.match(/\n\s*Text \{/g) || []).length, (base.match(/textFormat: Text\.PlainText/g) || []).length);
        verify(chip.indexOf("elide: Text.ElideRight") !== -1);
    }

    function test_every_style_shows_the_chip_from_the_same_component() {
        let card = readFile("../modules/greeter/GreeterCard.qml");
        compare((card.match(/GreeterSessionChip \{/g) || []).length, 1, "one instance, placed per style");
        verify(card.indexOf("visible: root._sessionsShown") !== -1);
        verify(card.indexOf("readonly property bool _sessionsShown: root.context !== null && root.context.showsSessionChip && !root._legalShown") !== -1);
        verify(card.indexOf("onActivated: if (!_sessionChip.dismiss() && root.context !== null) root.context.back()") !== -1, "Escape closes the list first");
    }
}

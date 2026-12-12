import QtQuick
import QtTest
import "../modules/greeter/GreeterCommands.js" as Commands

/**
 * modules/greeter/GreeterCommands.js: the exact argv and
 * dispatch the greeter may run (docs/hyprnux-login.md, « Allowed commands ») and the fixed launch call (« Talking to greetd »).
 * The one `hyprctl eval`: its one form, what it takes and refuses, and the one reply it accepts.
 */
TestCase {
    name: "GreeterCommands"

    function test_power_argv_is_exactly_systemctl() {
        compare(Commands.suspendArgv(), ["systemctl", "suspend"]);
        compare(Commands.rebootArgv(), ["systemctl", "reboot"]);
        compare(Commands.poweroffArgv(), ["systemctl", "poweroff"]);
    }

    function test_the_layout_switcher_forms() {
        compare(Commands.switchLayoutArgv("next"), ["/usr/bin/hyprctl", "switchxkblayout", "all", "next"]);
        compare(Commands.switchLayoutArgv("prev"), ["/usr/bin/hyprctl", "switchxkblayout", "all", "prev"]);
        compare(Commands.switchLayoutArgv(0), ["/usr/bin/hyprctl", "switchxkblayout", "all", "0"]);
        compare(Commands.switchLayoutArgv(3), ["/usr/bin/hyprctl", "switchxkblayout", "all", "3"]);
        compare(Commands.switchLayoutArgv("12"), ["/usr/bin/hyprctl", "switchxkblayout", "all", "12"]);
        compare(Commands.switchLayoutArgv("0"), ["/usr/bin/hyprctl", "switchxkblayout", "all", "0"]);
    }

    function test_the_layout_switcher_refuses_everything_else() {
        let refused = ["", "NEXT", "next ", "-1", "+1", "1.5", "01", "1e3", " 1", "1;reboot", "$(x)", "a", "all", "next\n", -1, 1.5, NaN, Infinity, null, undefined, {}, [], true];
        for (let i = 0; i < refused.length; i++) compare(Commands.switchLayoutArgv(refused[i]), null, "refused: " + String(refused[i]));
    }

    // -- The keyboard the first-boot wizard's engine took, handed to the compositor --

    function test_the_keyboard_eval_is_exactly_one_form() {
        compare(Commands.keyboardEvalArgv("fr", "bepo"),
                ["/usr/bin/hyprctl", "eval", "hl.config({ input = { kb_layout = \"fr\", kb_variant = \"bepo\" } })"]);
        compare(Commands.keyboardEvalArgv("us", ""),
                ["/usr/bin/hyprctl", "eval", "hl.config({ input = { kb_layout = \"us\", kb_variant = \"\" } })"],
                "the layout's own variant is an empty string, not a missing key");
        compare(Commands.keyboardEvalArgv("fr", "bepo").length, 3, "hyprctl, eval, the one Lua line");
    }

    function test_the_keyboard_eval_takes_the_shapes_the_engine_takes() {
        // WizardProtocol.checkLayout / checkVariant, validate.rs: a layout [a-z0-9_]{1,32}, a variant [A-Za-z0-9_-]{1,32}.
        verify(Commands.keyboardEvalArgv("a".repeat(32), "") !== null);
        verify(Commands.keyboardEvalArgv("fr", "A".repeat(32)) !== null);
        verify(Commands.keyboardEvalArgv("latam", "deadtilde") !== null);
        verify(Commands.keyboardEvalArgv("fr", "Dvorak_fr-2") !== null);
        // `--` is allowed by the variant's own shape and means nothing inside a Lua string: it stays accepted.
        compare(Commands.keyboardEvalArgv("fr", "a--b")[2], "hl.config({ input = { kb_layout = \"fr\", kb_variant = \"a--b\" } })");
        verify(Commands.keyboardEvalArgv("fr_2", "x") !== null);
    }

    function test_the_keyboard_eval_refuses_every_other_text() {
        const layouts = ["", "FR", "fr-ca", "f r", "fr ", " fr", "fr\n", "\nfr", "fr\"", "fr\\", "fr]]", "fr,us", "fr;",
                         "fr\" } }) os.execute(\"x\") --", "é", "a".repeat(33), "fr\0", "fr\r"];
        for (const layout of layouts) compare(Commands.keyboardEvalArgv(layout, ""), null, "layout: " + JSON.stringify(layout));
        const variants = ["b epo", "bepo\n", "\nbepo", "bepo\"", "bepo\\", "be]]po", "be,po", "be;po", "é", "A".repeat(33),
                          "bepo\" } }) os.execute(\"x\") --", "bepo\0", "be\tpo", "be po", "be.po", "be(po)"];
        for (const variant of variants) compare(Commands.keyboardEvalArgv("fr", variant), null, "variant: " + JSON.stringify(variant));
    }

    function test_the_keyboard_eval_takes_strings_only() {
        const others = [null, undefined, 0, 1, true, false, {}, [], ["fr"], { toString: () => "fr" }, NaN, Infinity];
        for (const other of others) {
            compare(Commands.keyboardEvalArgv(other, ""), null, "layout: " + String(other));
            compare(Commands.keyboardEvalArgv("fr", other), null, "variant: " + String(other));
        }
        compare(Commands.keyboardEvalArgv("fr"), null, "a variant that is not given is not a variant: \"\" says it");
        compare(Commands.keyboardEvalArgv(), null);
    }

    function test_the_keyboard_eval_has_no_model_no_option_and_no_other_key() {
        const lua = Commands.keyboardEvalArgv("fr", "bepo")[2];
        compare(lua.match(/[a-z_]+ = /g), ["input = ", "kb_layout = ", "kb_variant = "]);
        verify(lua.indexOf("kb_model") < 0 && lua.indexOf("kb_options") < 0 && lua.indexOf("os.") < 0);
        compare(lua.split("\n").length, 1);
    }

    function test_the_keyboard_eval_ok_is_the_exact_reply() {
        verify(Commands.keyboardEvalOk("ok"));
        verify(Commands.keyboardEvalOk("ok\n"));
        const refused = ["", "\n", "OK", "Ok", "ok ", " ok", "ok\n\n", "\nok", "ok\r\n", "ok\nok", "okay", "ok!", "not ok",
                         "error: lua", "ok\nerror", "ok\0", null, undefined, 0, true, {}, [], ["ok"], { toString: () => "ok" }];
        for (const text of refused) verify(!Commands.keyboardEvalOk(text), "refused: " + JSON.stringify(text));
    }

    function test_the_idle_dispatch_is_exactly_dpms_off() {
        compare(Commands.dpmsOffDispatch(), "hl.dsp.dpms({ action = \"off\" })");
    }

    function test_the_launch_call_is_fixed() {
        compare(Commands.launchCommand(), ["/usr/lib/hyprnux-login/start-hyprland-session"]);
        compare(Commands.launchEnvironment(), ["XDG_SESSION_TYPE=wayland", "XDG_CURRENT_DESKTOP=Hyprland", "XDG_SESSION_DESKTOP=Hyprland"]);
    }

    function test_the_launch_builders_take_no_input() {
        compare(Commands.launchCommand.length, 0);
        compare(Commands.launchEnvironment.length, 0);
        compare(Commands.launchCommand("rm", "-rf"), ["/usr/lib/hyprnux-login/start-hyprland-session"]);
        compare(Commands.launchEnvironment("PATH=/x"), ["XDG_SESSION_TYPE=wayland", "XDG_CURRENT_DESKTOP=Hyprland", "XDG_SESSION_DESKTOP=Hyprland"]);
    }

    function test_a_caller_cannot_change_the_arrays_for_the_next_call() {
        let a = Commands.launchCommand();
        a.push("evil");
        compare(Commands.launchCommand(), ["/usr/lib/hyprnux-login/start-hyprland-session"]);
        let e = Commands.launchEnvironment();
        e.push("LD_PRELOAD=/x");
        compare(Commands.launchEnvironment().length, 3);
        let s = Commands.suspendArgv();
        s.push("x");
        compare(Commands.suspendArgv(), ["systemctl", "suspend"]);
    }

    function test_no_shell_wrapper_anywhere() {
        let all = [Commands.suspendArgv(), Commands.rebootArgv(), Commands.poweroffArgv(),
                   Commands.switchLayoutArgv("next"), Commands.switchLayoutArgv(2), Commands.keyboardEvalArgv("fr", "bepo")];
        for (let i = 0; i < all.length; i++) {
            verify(["systemctl", "/usr/bin/hyprctl"].indexOf(all[i][0]) >= 0);
            verify(all[i].indexOf("sh") < 0 && all[i].indexOf("-c") < 0);
        }
    }

    function test_the_module_exposes_only_the_allowlist() {
        let names = Object.keys(Commands).sort();
        compare(names, ["dpmsOffDispatch", "keyboardEvalArgv", "keyboardEvalOk", "launchCommand", "launchEnvironment", "poweroffArgv",
                        "rebootArgv", "suspendArgv", "switchLayoutArgv"]);
    }
}

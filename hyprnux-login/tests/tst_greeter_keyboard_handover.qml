import QtQuick
import QtTest
import Quickshell.Io
import "../modules/greeter"

/**
 * modules/greeter/GreeterKeyboardHandOver.qml against the Process stub: the keyboard the first-boot wizard's
 * engine took is handed to the login's compositor by the one `hyprctl eval`, then read back with `hyprctl devices
 * -j`. `done(true)` only for an eval that exited 0 and said exactly `ok` and a read-back where EVERY keyboard runs
 * the layout and the variant asked, with no model and no option; every other answer is `done(false)` (the wizard then
 * starts the greeter again on the keyboard the engine rendered); no value of another shape reaches a command.
 */
TestCase {
    id: testCase
    name: "GreeterKeyboardHandOver"

    readonly property string hyprctl: "/usr/bin/hyprctl"

    Component {
        id: handOverComponent
        GreeterKeyboardHandOver {}
    }

    SignalSpy { id: answered; signalName: "done" }

    /** What the compositor answers: the eval's reply and code, then each keyboard `devices -j` lists. */
    property var compositor: ({})

    function kb(name, layout, variant, model, options) {
        return { name: name, layout: layout, variant: variant, model: model, options: options, rules: "", active_keymap: "x" };
    }

    function listing(keyboards) { return JSON.stringify({ mice: [], keyboards: keyboards, tablets: [] }); }

    /** Three keyboards (the button-like ones are listed too), all on `layout` / `variant`. */
    function allOn(layout, variant) {
        return listing([kb("power-button", layout, variant, "", ""), kb("at-translated-set-2-keyboard", layout, variant, "", ""),
                        kb("uinput", layout, variant, "", "")]);
    }

    function init() {
        FakeProcs.reset();
        testCase.compositor = { evalOut: "ok\n", evalCode: 0, devicesOut: null, devicesCode: 0 };
        FakeProcs.answers = { hyprctl: (command) => {
            const c = testCase.compositor;
            if (command[1] === "eval") return { out: c.evalOut, code: c.evalCode };
            if (command[1] === "devices") return { out: c.devicesOut(), code: c.devicesCode };
            return { out: "", code: 127 };
        } };
        answered.clear();
    }

    function make() {
        const handOver = createTemporaryObject(handOverComponent, testCase);
        answered.target = handOver;
        return handOver;
    }

    /** Hands `layout` / `variant` over and waits for the answer. */
    function ask(handOver, layout, variant) {
        const before = answered.count;
        handOver.handOver(layout, variant);
        tryCompare(answered, "count", before + 1);
        return answered.signalArguments[before][0];
    }

    function lua(layout, variant) {
        return "hl.config({ input = { kb_layout = \"" + layout + "\", kb_variant = \"" + variant + "\" } })";
    }

    // -- A keyboard the compositor runs --

    function test_one_eval_then_one_read_back_then_yes() {
        testCase.compositor.devicesOut = () => allOn("fr", "bepo");
        const handOver = make();
        compare(ask(handOver, "fr", "bepo"), true);
        compare(FakeProcs.runs, [[testCase.hyprctl, "eval", lua("fr", "bepo")], [testCase.hyprctl, "devices", "-j"]],
                "the one eval, then the read-back, nothing else");
        compare(answered.count, 1, "one answer");
    }

    function test_the_layouts_own_variant_is_an_empty_one() {
        testCase.compositor.devicesOut = () => allOn("us", "");
        compare(ask(make(), "us", ""), true);
        compare(FakeProcs.runs[0], [testCase.hyprctl, "eval", lua("us", "")]);
    }

    function test_a_second_hand_over_is_read_back_against_its_own_keyboard() {
        let on = ["fr", ""];
        testCase.compositor.devicesOut = () => allOn(on[0], on[1]);
        const handOver = make();
        compare(ask(handOver, "fr", ""), true);
        compare(ask(handOver, "us", ""), false, "the compositor still runs the first: not the keyboard of this ask");
        on = ["us", ""];
        compare(ask(handOver, "us", ""), true);
        compare(ask(handOver, "fr", "bepo"), false);
    }

    // -- c2: the eval's answer is `ok`, exactly --

    function test_an_eval_that_does_not_say_ok_is_no_and_reads_nothing_back() {
        testCase.compositor.devicesOut = () => allOn("fr", "");
        const replies = ["", "\n", "OK", "ok junk", "ok\n\n", " ok", "ok ", "okay", "error: lua error", "ok\nerror", "not ok\n"];
        const handOver = make();
        for (const reply of replies) {
            FakeProcs.runs = [];
            testCase.compositor.evalOut = reply;
            compare(ask(handOver, "fr", ""), false, "reply: " + JSON.stringify(reply));
            compare(FakeProcs.runs.length, 1, "no read-back after " + JSON.stringify(reply));
        }
    }

    function test_an_eval_that_exits_with_an_error_is_no_even_when_it_says_ok() {
        testCase.compositor.devicesOut = () => allOn("fr", "");
        testCase.compositor.evalCode = 1;
        compare(ask(make(), "fr", ""), false);
        compare(FakeProcs.runs.length, 1, "no read-back");
    }

    // -- c2: every keyboard, every field --

    function test_one_keyboard_on_another_layout_or_variant_is_no() {
        const handOver = make();
        for (let i = 0; i < 3; i++) {
            for (const odd of [kb("odd", "us", "bepo", "", ""), kb("odd", "fr", "", "", ""), kb("odd", "fr,us", "bepo,", "", "")]) {
                const list = [kb("a", "fr", "bepo", "", ""), kb("b", "fr", "bepo", "", ""), kb("c", "fr", "bepo", "", "")];
                list[i] = odd;
                testCase.compositor.devicesOut = () => listing(list);
                compare(ask(handOver, "fr", "bepo"), false, "keyboard " + i + ": " + odd.layout + "/" + odd.variant);
            }
        }
    }

    function test_a_read_back_that_is_odd_is_no() {
        const handOver = make();
        const odd = [() => "", () => "not json", () => "null", () => "[]", () => "{}", () => listing([]),
                     () => JSON.stringify({ keyboards: "no" }), () => listing([null]), () => listing(["fr"]),
                     () => listing([kb("a", "fr", "", "", ""), null])];
        for (const devicesOut of odd) {
            testCase.compositor.devicesOut = devicesOut;
            compare(ask(handOver, "fr", ""), false, devicesOut());
        }
        testCase.compositor.devicesOut = () => allOn("fr", "");
        testCase.compositor.devicesCode = 1;
        compare(ask(handOver, "fr", ""), false, "a read-back that exits with an error");
    }

    function test_a_field_that_is_missing_or_not_a_string_is_no() {
        const handOver = make();
        for (const field of ["layout", "variant", "model", "options"]) {
            const missing = kb("odd", "fr", "", "", "");
            delete missing[field];
            testCase.compositor.devicesOut = () => listing([kb("a", "fr", "", "", ""), missing]);
            compare(ask(handOver, "fr", ""), false, "missing " + field);
            for (const other of [null, 0, false, [], {}]) {
                const bad = kb("odd", "fr", "", "", "");
                bad[field] = other;
                testCase.compositor.devicesOut = () => listing([kb("a", "fr", "", "", ""), bad]);
                compare(ask(handOver, "fr", ""), false, field + " is " + JSON.stringify(other));
            }
        }
    }

    // -- c3: no model, no option, on any keyboard --

    function test_a_model_or_an_option_on_any_keyboard_is_no() {
        const handOver = make();
        for (let i = 0; i < 3; i++) {
            for (const odd of [kb("odd", "fr", "", "pc105", ""), kb("odd", "fr", "", "", "caps:escape"),
                               kb("odd", "fr", "", "pc105", "caps:escape")]) {
                const list = [kb("a", "fr", "", "", ""), kb("b", "fr", "", "", ""), kb("c", "fr", "", "", "")];
                list[i] = odd;
                testCase.compositor.devicesOut = () => listing(list);
                compare(ask(handOver, "fr", ""), false, "keyboard " + i + ": model " + odd.model + ", options " + odd.options);
            }
        }
    }

    // -- c1: nothing but the two values, checked, reaches a command --

    function test_a_value_of_another_shape_runs_nothing_and_is_no() {
        testCase.compositor.devicesOut = () => allOn("fr", "");
        const handOver = make();
        const layouts = ["", "FR", "fr-ca", "fr\"", "fr\n", "fr\" } }) os.execute(\"x\") --", "a".repeat(33), "fr,us", null, undefined, 0, ["fr"]];
        for (const layout of layouts) compare(ask(handOver, layout, ""), false, "layout: " + JSON.stringify(layout));
        const variants = ["be po", "bepo\"", "bepo\n", "bepo\" } }) os.execute(\"x\") --", "A".repeat(33), "be]]po", null, undefined, 0, ["bepo"]];
        for (const variant of variants) compare(ask(handOver, "fr", variant), false, "variant: " + JSON.stringify(variant));
        compare(FakeProcs.runs, [], "no command was run for any of them");
    }

    function test_only_hyprctl_eval_and_devices_ever_run() {
        testCase.compositor.devicesOut = () => allOn("fr", "bepo");
        const handOver = make();
        ask(handOver, "fr", "bepo");
        ask(handOver, "us", "");
        for (const run of FakeProcs.runs) {
            compare(run[0], testCase.hyprctl);
            verify(run[1] === "eval" ? run.length === 3 : (run[1] === "devices" && run.length === 3 && run[2] === "-j"),
                   JSON.stringify(run));
        }
    }

    // -- One at a time --

    function test_a_hand_over_while_another_runs_is_no_and_runs_nothing() {
        testCase.compositor.devicesOut = () => allOn("fr", "");
        const handOver = make();
        handOver.handOver("fr", "");
        handOver.handOver("fr", "");
        compare(answered.count, 1, "the second one answers at once");
        compare(answered.signalArguments[0][0], false);
        tryCompare(answered, "count", 2);
        compare(answered.signalArguments[1][0], true, "the first one goes through");
        compare(FakeProcs.runs.filter((run) => run[1] === "eval").length, 1, "one eval");
    }

    function test_a_command_that_cannot_start_never_answers() {
        // The wizard's own deadline ends that wait (WizardFlow's keyboardRetargeted(false)).
        FakeProcs.failToStart = ["hyprctl"];
        testCase.compositor.devicesOut = () => allOn("fr", "");
        const handOver = make();
        handOver.handOver("fr", "");
        wait(60);
        compare(answered.count, 0);
        compare(FakeProcs.runs, []);
    }

    // -- The only command text there is --

    function read(url) {
        const xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl(url), false);
        xhr.send();
        if (!xhr.responseText) fail("could not read " + url + " — run through tests/run.sh (QML_XHR_ALLOW_FILE_READ=1)");
        return xhr.responseText;
    }

    function test_the_commands_come_from_the_allowlist_and_nowhere_else() {
        const code = read("../modules/greeter/GreeterKeyboardHandOver.qml");
        compare(code.match(/command\s*=/g), ["command =", "command ="], "two commands are set");
        verify(code.indexOf("root._eval.command = argv;") > 0);
        verify(code.indexOf("root._readBack.command = KeyboardLogic.devicesArgv();") > 0);
        verify(code.indexOf("let argv = Commands.keyboardEvalArgv(layout, variant);") > 0);
        compare(code.match(/\bcommand:/g), null, "no command bound in a Process");
        compare(code.replace(/\/\*[\s\S]*?\*\//g, "").indexOf("hyprctl"), -1, "hyprctl is named in the comment only");
        const bare = code.replace(/\/\*[\s\S]*?\*\//g, "");
        compare(bare.match(/\bCommands\.[a-zA-Z]+\(/g), ["Commands.keyboardEvalArgv(", "Commands.keyboardEvalOk("]);
        compare(bare.match(/\bKeyboardLogic\.[a-zA-Z]+\(/g), ["KeyboardLogic.devicesArgv(", "KeyboardLogic.runsKeyboard("]);
        // The answer to the read-back is judged with the keyboard that was asked, nothing else.
        verify(code.indexOf("KeyboardLogic.runsKeyboard(_readBackOut.text, asked.layout, asked.variant)") > 0);
    }
}

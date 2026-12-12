import QtQuick
import QtTest
import Quickshell.Io
import "../modules/greeter/wizard"
import "../modules/greeter/wizard/WizardProtocol.mjs" as P
import "../modules/greeter/wizard/WizardSteps.mjs" as S
import "../modules/greeter/wizard/WizardLists.mjs" as L

/**
 * modules/greeter/wizard/WizardFlow.qml against the scriptable FakeEngine
 * behind the Socket stub: `status` is the first thing asked and no login
 * conversation may start until it answered (`active`); an engine that is
 * silent, broken or busy twice ends in `giveUp()`; the route skips what the
 * install answered and fills in what it asked to confirm; the screens are shown
 * in the language row last picked as soon as it is (a search leaves it), else the one chosen, else the
 * install's while not applied (`displayLocale`); every apply goes
 * out as one line, is followed by `status`, and a second Next while it is in
 * flight does nothing; the keyboard asks for variants after the layout, and
 * one the compositor does not run is handed to it: the flow waits, goes on when the compositor says it
 * runs it, and ends in a restart with nothing more sent when it cannot, or does not answer in time. The
 * computer name is asked last, after the account: Next on the account sends nothing and keeps its password
 * for the computer name's card, where Finish applies the name, then makes the account (each account test
 * that ends in Finish runs on both cards, `finishCards`).
 */
TestCase {
    id: testCase
    name: "WizardFlow"

    readonly property string sock: "/run/hyprnux-firstboot/wizard.sock"
    readonly property var languages: ["de_DE.UTF-8", "en_GB.UTF-8", "en_US.UTF-8", "fr_FR.UTF-8", "ja_JP.UTF-8"]
    readonly property var zones: ["Africa/Abidjan", "America/Argentina/Buenos_Aires", "Europe/Paris", "Europe/Zurich",
                                  "UTC"]
    readonly property var layouts: [{ id: "de", name: "German" }, { id: "fr", name: "French" },
                                    { id: "us", name: "English (US)" }]
    readonly property var defaultVariants: ({ fr: [{ id: "oss", name: "French (alt.)" }], us: [], de: [] })
    /** The variants each layout has; a test may give another layout some (`init` puts the default back). */
    property var variants: testCase.defaultVariants

    /** The engine's state: what `status` answers and what has been applied. */
    property var engine: ({})

    Component {
        id: flowComponent
        WizardFlow {
            socketPath: testCase.sock
            catalogTags: ["en", "fr", "de"]
            limitScale: 0.04
            currentLayout: "us"
        }
    }

    SignalSpy { id: gaveUp; signalName: "giveUp" }
    SignalSpy { id: restarted; signalName: "restartNeeded" }
    SignalSpy { id: retargeted; signalName: "keyboardRetarget" }

    function status(extra) {
        const base = { ok: true, phase: "fresh", user: null, applied: testCase.engine.applied };
        return JSON.stringify(Object.assign(base, extra || {})) + "\n";
    }

    function init() {
        testCase.variants = testCase.defaultVariants;
        FakeEngine.reset();
        FakeEngine.listenPath = testCase.sock;
        testCase.engine = { applied: [], prefill: undefined, confirm: undefined, statusOverride: null,
                            applyError: null, counts: {}, answers: {} };
        FakeEngine.respond = (line) => testCase.serve(line);
        gaveUp.clear();
        restarted.clear();
        retargeted.clear();
    }

    /** The default engine: honest, and it records what was applied. */
    function serve(line) {
        const request = JSON.parse(line);
        const e = testCase.engine;
        e.counts[request.op] = (e.counts[request.op] || 0) + 1;
        if (request.op === "status") {
            if (e.statusOverride !== null) return e.statusOverride(e.counts.status);
            const extra = {};
            if (e.prefill !== undefined) extra.prefill = e.prefill;
            if (e.confirm !== undefined) extra.confirm = e.confirm;
            if (e.disk !== undefined) extra.disk = e.disk;
            return testCase.status(extra);
        }
        if (request.op === "catalog") {
            const items = request.kind === "languages" ? testCase.languages.map((id) => ({ id: id }))
                : request.kind === "zones" ? testCase.zones.map((id) => ({ id: id }))
                : request.kind === "layouts" ? testCase.layouts
                : testCase.variants[request.layout];
            const reply = { ok: true, kind: request.kind, items: items };
            if (request.kind === "variants") reply.layout = request.layout;
            return JSON.stringify(reply) + "\n";
        }
        if (request.op === "apply") {
            if (e.applyError !== null) return '{"ok":false,"error":"' + e.applyError + '"}\n';
            if (e.applied.indexOf(request.step) < 0) e.applied = e.applied.concat([request.step]);
            // The passphrase was typed on the previous keyboard: the engine asks it again.
            if (request.step === "keyboard") e.applied = e.applied.filter((step) => step !== "passphrase");
            return '{"ok":true}\n';
        }
        // What an operation answers instead of `ok`: a list, one reply per request, the last one repeating.
        const answers = e.answers[request.op];
        const reply = answers !== undefined ? answers[Math.min(e.counts[request.op] - 1, answers.length - 1)]
            : '{"ok":true}\n';
        // The engine records the passphrase once it changed it.
        if (request.op === "change_passphrase" && JSON.parse(reply).ok === true && e.applied.indexOf("passphrase") < 0)
            e.applied = e.applied.concat(["passphrase"]);
        return reply;
    }

    function make(props) {
        const flow = createTemporaryObject(flowComponent, testCase, props || {});
        gaveUp.target = flow;
        restarted.target = flow;
        retargeted.target = flow;
        return flow;
    }

    /** A flow that is showing its first step. */
    function started(props) {
        const flow = make(props);
        tryCompare(flow, "phase", "wizard");
        tryVerify(() => !flow.working);
        return flow;
    }

    function ops() {
        return FakeEngine.requests.map((line) => JSON.parse(line).op);
    }

    function lines() {
        return FakeEngine.requests.slice();
    }

    // -- The gate --

    function test_status_is_the_first_thing_asked_and_the_gate_is_up_meanwhile() {
        FakeEngine.respond = (line) => null;
        const flow = make();
        compare(flow.phase, "start");
        verify(flow.active, "no greetd conversation while the engine has not answered");
        verify(flow.working);
        tryVerify(() => FakeEngine.requests.length === 1);
        compare(FakeEngine.requests, [P.status()], "status, and nothing before it");
    }

    function test_without_an_engine_there_is_no_wizard() {
        const flow = make({ socketPath: "" });
        compare(flow.phase, "login");
        verify(!flow.active);
        compare(FakeEngine.connections, 0);
    }

    function test_already_configured_is_a_normal_login() {
        FakeEngine.respond = (line) => '{"ok":false,"error":"already-configured"}\n';
        const flow = make();
        tryCompare(flow, "phase", "login");
        verify(!flow.active, "the gate is down: the login screen takes over");
        compare(gaveUp.count, 0);
        compare(flow.stepId, "");
    }

    // -- Giving up --

    function test_no_answer_gives_up() {
        FakeEngine.respond = (line) => null;
        const flow = make();
        tryCompare(gaveUp, "count", 1);
        compare(flow.phase, "giveup");
        verify(flow.active, "still gated: nothing starts while the greeter asks for the console");
    }

    function test_a_refused_connection_gives_up() {
        FakeEngine.listenPath = "/elsewhere";
        const flow = make();
        tryCompare(gaveUp, "count", 1);
        compare(flow.phase, "giveup");
    }

    function test_a_broken_reply_gives_up() {
        FakeEngine.respond = (line) => "not json\n";
        const flow = make();
        tryCompare(gaveUp, "count", 1);
        compare(flow.phase, "giveup");
    }

    function test_internal_error_gives_up() {
        FakeEngine.respond = (line) => '{"ok":false,"error":"internal"}\n';
        const flow = make();
        tryCompare(gaveUp, "count", 1);
    }

    function test_busy_once_is_retried_busy_twice_gives_up() {
        let answers = 0;
        FakeEngine.respond = (line) => {
            answers++;
            return answers === 1 ? '{"ok":false,"error":"busy"}\n' : testCase.serve(line);
        };
        const flow = make();
        tryCompare(flow, "phase", "wizard");
        verify(answers >= 2, "status, then status again");
        compare(gaveUp.count, 0);

        FakeEngine.reset();
        FakeEngine.listenPath = testCase.sock;
        FakeEngine.respond = (line) => '{"ok":false,"error":"busy"}\n';
        const second = make();
        tryCompare(gaveUp, "count", 1);
        compare(second.phase, "giveup");
        compare(ops().length, 2, "the same request twice, then the console");
    }

    function test_a_status_that_is_not_one_gives_up() {
        FakeEngine.respond = (line) => '{"ok":true,"phase":"nonsense","user":null,"applied":[]}\n';
        const flow = make();
        tryCompare(gaveUp, "count", 1);
    }

    function test_giving_up_is_said_once() {
        FakeEngine.respond = (line) => '{"ok":false,"error":"internal"}\n';
        const flow = make();
        tryCompare(gaveUp, "count", 1);
        flow.next();
        flow.retry();
        compare(gaveUp.count, 1);
    }

    // -- The route --

    function test_a_fresh_machine_asks_every_question() {
        const flow = started();
        compare(flow.steps.map((s) => s.id), ["language", "keyboard", "timezone", "account", "hostname"]);
        compare(flow.stepId, "language");
        compare(flow.stepNumber, 1);
        compare(flow.stepCount, 5);
        compare(flow.stepState, "ask");
        verify(!flow.isLast);
        compare(ops(), ["status", "catalog"]);
        compare(JSON.parse(lines()[1]), { op: "catalog", kind: "languages" });
    }

    function test_skipped_questions_are_not_on_the_route_and_confirm_ones_arrive_filled_in() {
        testCase.engine.prefill = { language: "fr_FR.UTF-8", keyboard: "fr", hostname: "ws001" };
        testCase.engine.confirm = ["keyboard"];
        const flow = started();
        // language and hostname are skipped (the install applied them); keyboard is confirmed; the zone is asked.
        compare(flow.steps.map((s) => s.id), ["keyboard", "timezone", "account"]);
        compare(flow.stepCount, 3);
        compare(flow.stepId, "keyboard");
        compare(flow.stepState, "confirm");
        compare(flow.selected, "fr", "the prefilled layout is selected");
        tryVerify(() => flow.rows.length === 3);
    }

    function test_a_resumed_machine_starts_at_its_first_undone_step() {
        testCase.engine.applied = ["language", "keyboard"];
        const flow = started();
        compare(flow.stepId, "timezone");
        compare(flow.steps.map((s) => s.id), ["timezone", "account", "hostname"]);
    }

    function test_a_pending_password_shows_the_account_alone() {
        testCase.engine.statusOverride = () =>
            '{"ok":true,"phase":"pending-password","user":"ada","applied":["language"]}\n';
        const flow = started();
        compare(flow.steps.map((s) => s.id), ["account"]);
        verify(!flow.placeholder);
        verify(flow.account.locked, "the account exists: only its password is asked");
        compare(flow.account.name, "ada");
        verify(!flow.canNext);
        verify(!flow.canBack);
    }

    // -- The language --

    function test_the_languages_are_the_ones_the_greeter_has_a_catalogue_for_and_the_ui_language_is_selected() {
        const flow = started({ uiLanguage: "fr" });
        tryVerify(() => flow.rows.length > 0);
        compare(flow.rows.map((r) => r.id), ["de_DE.UTF-8", "en_GB.UTF-8", "en_US.UTF-8", "fr_FR.UTF-8"],
                "Japanese has no catalogue and is not offered");
        compare(flow.selected, "fr_FR.UTF-8");
        verify(flow.canNext);
    }

    function test_search_filters_the_list_and_the_selection_follows() {
        const flow = started({ uiLanguage: "fr" });
        tryVerify(() => flow.rows.length > 0);
        flow.setQuery("en us");
        compare(flow.rows.map((r) => r.id), ["en_US.UTF-8"]);
        compare(flow.selected, "en_US.UTF-8");
        flow.setQuery("zzz");
        compare(flow.rows.length, 0);
        compare(flow.selected, "");
        verify(!flow.canNext, "nothing to apply");
        flow.setQuery("");
        compare(flow.rows.length, 4);
    }

    function test_arrows_move_the_selection_inside_the_list() {
        const flow = started({ uiLanguage: "fr" });
        tryVerify(() => flow.rows.length > 0);
        flow.moveSelection(-1);
        compare(flow.selected, "en_US.UTF-8");
        flow.moveSelection(-10);
        compare(flow.selected, "de_DE.UTF-8", "clamped at the top");
        flow.moveSelection(99);
        compare(flow.selected, "fr_FR.UTF-8", "clamped at the bottom");
    }

    function test_escape_key_clears_the_search_first_then_goes_back() {
        const flow = started({ uiLanguage: "fr" });
        tryVerify(() => flow.rows.length > 0);
        flow.next();
        tryCompare(flow, "stepId", "keyboard");
        flow.setQuery("fr");
        flow.escapeKey();
        compare(flow.query, "");
        compare(flow.stepId, "keyboard");
        flow.escapeKey();
        compare(flow.stepId, "language");
    }

    // -- The language the screens are shown in --

    function test_the_screens_follow_the_language_row_selected_before_next() {
        const flow = started({ uiLanguage: "en" });
        tryVerify(() => flow.rows.length > 0);
        compare(flow.displayLocale, flow.selected, "the row the greeter's language selected");
        flow.select("fr_FR.UTF-8");
        compare(flow.displayLocale, "fr_FR.UTF-8", "at once, before Next");
        compare(ops(), ["status", "catalog"], "nothing is sent for it");
        flow.moveSelection(-1);
        compare(flow.displayLocale, "en_US.UTF-8", "the arrows too");
        flow.select("de_DE.UTF-8");
        flow.next();
        tryCompare(flow, "stepId", "keyboard");
        compare(flow.displayLocale, "de_DE.UTF-8", "the language chosen, on the steps after it");
        flow.back();
        compare(flow.stepId, "language");
        compare(flow.selected, "de_DE.UTF-8");
        flow.select("en_GB.UTF-8");
        compare(flow.displayLocale, "en_GB.UTF-8", "back on the step, the row selected again");
    }

    function test_the_screens_start_in_the_language_the_install_asks_to_confirm() {
        testCase.engine.prefill = { language: "fr_FR.UTF-8" };
        testCase.engine.confirm = ["language"];
        const confirmed = started({ uiLanguage: "en" });
        compare(confirmed.stepId, "language");
        compare(confirmed.stepState, "confirm");
        tryVerify(() => confirmed.rows.length > 0);
        compare(confirmed.selected, "fr_FR.UTF-8", "preselected");
        compare(confirmed.displayLocale, "fr_FR.UTF-8");
    }

    function test_the_screens_are_in_the_language_the_install_applied() {
        testCase.engine.prefill = { language: "fr_FR.UTF-8" };
        const skipped = started({ uiLanguage: "en" });
        compare(skipped.stepId, "keyboard", "the install applied it: the step is not asked");
        compare(skipped.displayLocale, "fr_FR.UTF-8", "the steps that are asked are in it");
    }

    function test_with_no_language_known_the_screens_keep_the_greeters() {
        const flow = make({ uiLanguage: "fr" });
        compare(flow.displayLocale, "", "before the engine answered");
        tryCompare(flow, "phase", "wizard");
    }

    function test_a_language_applied_on_an_earlier_start_leaves_the_greeters() {
        testCase.engine.applied = ["language"];
        const resumed = started({ uiLanguage: "fr" });
        compare(resumed.stepId, "keyboard");
        compare(resumed.displayLocale, "", "applied on an earlier start: the greeter's own, from the system");
    }

    function test_a_language_applied_over_the_installs_leaves_the_greeters() {
        // The prefill stays after the apply, which may have been another language: the system's locale has it.
        testCase.engine.prefill = { language: "fr_FR.UTF-8" };
        testCase.engine.confirm = ["language"];
        testCase.engine.applied = ["language"];
        const resumed = started({ uiLanguage: "de" });
        compare(resumed.stepId, "keyboard");
        compare(resumed.displayLocale, "", "not the install's: the greeter's own, from the system");
    }

    function test_a_search_leaves_the_language_the_screens_are_shown_in() {
        const flow = started({ uiLanguage: "en" });
        tryVerify(() => flow.rows.length > 0);
        flow.select("fr_FR.UTF-8");
        flow.setQuery("zzzz");
        compare(flow.selected, "", "no row matches");
        compare(flow.displayLocale, "fr_FR.UTF-8", "the language picked stays");
        flow.setQuery("de");
        compare(flow.selected, "de_DE.UTF-8", "the first row that matches is selected");
        compare(flow.displayLocale, "fr_FR.UTF-8", "typing does not switch the screens");
        flow.select("de_DE.UTF-8");
        compare(flow.displayLocale, "de_DE.UTF-8", "a click does");
    }

    // -- Applying --

    function test_next_applies_the_language_then_asks_status_then_shows_the_next_step() {
        const flow = started({ uiLanguage: "fr" });
        tryVerify(() => flow.rows.length > 0);
        flow.next();
        verify(flow.working);
        tryCompare(flow, "stepId", "keyboard");
        compare(ops(), ["status", "catalog", "apply", "status", "catalog"]);
        compare(lines()[2], P.applyLanguage("fr_FR.UTF-8"));
        compare(flow.stepNumber, 2);
        compare(flow.steps[0].position, "done");
        compare(flow.phase, "wizard");
    }

    function test_a_second_next_while_applying_does_nothing() {
        const flow = started({ uiLanguage: "fr" });
        tryVerify(() => flow.rows.length > 0);
        flow.next();
        flow.next();
        flow.next();
        verify(!flow.canNext, "Next is disabled while the request is in flight");
        tryCompare(flow, "stepId", "keyboard");
        compare(ops().filter((op) => op === "apply").length, 1, "one apply, not three");
    }

    function test_nothing_but_the_wait_happens_while_applying() {
        const flow = started({ uiLanguage: "fr" });
        tryVerify(() => flow.rows.length > 0);
        // An apply of the language may take 340 s: a test waits for 1.4 s of it.
        flow.limitScale = 0.004;
        const held = FakeEngine.respond;
        FakeEngine.respond = (line) => (JSON.parse(line).op === "apply" ? null : held(line));
        flow.next();
        verify(flow.working);
        verify(!flow.canBack);
        flow.back();
        flow.retry();
        flow.moveSelection(1);
        compare(flow.selected, "fr_FR.UTF-8", "the selection does not move under a request");
        compare(flow.stepId, "language");
        // The deadline ends the wait: giving up, not a hang.
        tryCompare(gaveUp, "count", 1);
    }

    function test_an_apply_the_engine_refuses_stays_with_its_error_and_can_be_retried() {
        const flow = started({ uiLanguage: "fr" });
        tryVerify(() => flow.rows.length > 0);
        testCase.engine.applyError = "invalid-value";
        flow.next();
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.error.invalid-value");
        compare(flow.stepId, "language");
        verify(flow.canRetry);
        verify(!flow.working);
        testCase.engine.applyError = null;
        flow.retry();
        tryCompare(flow, "stepId", "keyboard");
        compare(flow.errorKey, "");
        compare(ops().filter((op) => op === "apply").length, 2);
        const sent = lines().filter((l) => JSON.parse(l).op === "apply");
        compare(sent[0], sent[1], "the same line again");
    }

    function test_a_slow_apply_says_what_it_is_doing_and_has_its_own_deadline() {
        const flow = started({ uiLanguage: "fr" });
        tryVerify(() => flow.rows.length > 0);
        FakeEngine.respond = () => null;
        flow.next();
        verify(flow.working);
        compare(flow.workingOp, "apply");
        compare(flow.workingStep, "language");
        // 340 s * 0.04: far past the 600 ms a catalogue gets, so nothing has given up yet.
        wait(900);
        compare(gaveUp.count, 0, "the apply is held to its own limit, not the catalogue's");
        verify(flow.working);
    }

    function test_the_wait_names_each_step_it_applies() {
        const flow = hostnameScreen();
        flow.setHostname("ws001");
        FakeEngine.respond = () => null;
        flow.next();
        compare(flow.workingOp, "apply");
        compare(flow.workingStep, "hostname");
    }

    function test_a_wait_that_is_not_an_apply_names_no_step() {
        FakeEngine.respond = () => null;
        const flow = make();
        compare(flow.workingOp, "status");
        compare(flow.workingStep, "");
    }

    function test_an_internal_error_on_apply_gives_up() {
        const flow = started({ uiLanguage: "fr" });
        tryVerify(() => flow.rows.length > 0);
        testCase.engine.applyError = "internal";
        flow.next();
        tryCompare(gaveUp, "count", 1);
        compare(flow.phase, "giveup");
    }

    function test_already_configured_in_the_middle_is_a_normal_login() {
        const flow = started({ uiLanguage: "fr" });
        tryVerify(() => flow.rows.length > 0);
        testCase.engine.applyError = "already-configured";
        flow.next();
        tryCompare(flow, "phase", "login");
        verify(!flow.active);
    }

    function test_wrong_state_asks_status_again_and_remakes_the_route() {
        const flow = started({ uiLanguage: "fr" });
        tryVerify(() => flow.rows.length > 0);
        testCase.engine.applyError = "wrong-state";
        testCase.engine.statusOverride = (n) => '{"ok":true,"phase":"pending-password","user":"ada","applied":[]}\n';
        flow.next();
        tryCompare(flow, "stepId", "account");
        compare(flow.steps.map((s) => s.id), ["account"]);
    }

    // -- Going back --

    function test_back_returns_to_the_step_before_with_its_choice_and_asks_nothing() {
        const flow = started({ uiLanguage: "fr" });
        tryVerify(() => flow.rows.length > 0);
        flow.select("de_DE.UTF-8");
        flow.next();
        tryCompare(flow, "stepId", "keyboard");
        const before = ops().length;
        flow.back();
        compare(flow.stepId, "language");
        compare(flow.selected, "de_DE.UTF-8", "the pick is kept");
        compare(ops().length, before, "nothing was asked");
        verify(!flow.canBack, "the first step has nothing before it");
    }

    // -- The keyboard --

    function test_the_keyboard_asks_for_the_variants_of_the_layout_and_applies_both() {
        testCase.engine.applied = ["language"];
        const flow = started({ currentLayout: "fr", currentVariant: "oss" });
        compare(flow.stepId, "keyboard");
        tryVerify(() => flow.rows.length === 3);
        compare(flow.selected, "fr", "the layout the login uses is selected");
        compare(flow.rows.find((r) => r.id === "fr").label, "French");
        flow.next();
        tryCompare(flow, "keyboardPart", "variant");
        compare(JSON.parse(lines()[lines().length - 1]), { op: "catalog", kind: "variants", layout: "fr" });
        compare(flow.rows.map((r) => r.id), ["", "oss"], "the layout's default first");
        flow.select("oss");
        flow.next();
        tryCompare(flow, "stepId", "timezone");
        const applies = lines().filter((l) => JSON.parse(l).op === "apply");
        compare(applies, [P.applyKeyboard("fr", "oss")]);
        compare(flow.keyboardPart, "layout");
        compare(restarted.count, 0, "the compositor runs that keyboard already");
        compare(retargeted.count, 0, "so there is nothing to hand it");
    }

    function test_a_layout_with_no_variants_is_applied_at_once() {
        testCase.engine.applied = ["language"];
        const flow = started({ currentLayout: "us" });
        tryVerify(() => flow.rows.length === 3);
        flow.next();
        tryCompare(flow, "stepId", "timezone");
        compare(lines().filter((l) => JSON.parse(l).op === "apply"), [P.applyKeyboard("us", "")]);
        compare(JSON.parse(lines().filter((l) => JSON.parse(l).op === "apply")[0]).variant, undefined,
                "no variant key");
        compare(restarted.count, 0);
        compare(retargeted.count, 0);
    }

    // -- A keyboard the compositor does not run: it is handed over, and the greeter starts again only when that fails --

    /**
     * The keyboard step shown, with the language applied. The scale is long enough for a test to look at what the
     * flow does while it waits for the compositor (the deadline is 4 s of it); the tests of the deadline use `short`.
     */
    function keyboardFlow(layout, variant, scale) {
        testCase.engine.applied = ["language"];
        return started({ currentLayout: layout, currentVariant: variant || "", limitScale: scale || 0.5 });
    }

    /** Applies `layout` (and `variant`, when the layout has some) on the keyboard step shown. */
    function applyKeyboard(flow, layout, variant) {
        tryVerify(() => flow.rows.length === 3);
        flow.select(layout);
        flow.next();
        if (testCase.variants[layout].length > 0) {
            tryCompare(flow, "keyboardPart", "variant");
            flow.select(variant);
            flow.next();
        }
    }

    /** The engine took the keyboard and the flow handed it to the compositor, once, and waits with nothing more sent. */
    function handedOver(flow, layout, variant, count) {
        tryCompare(retargeted, "count", count || 1);
        compare(retargeted.signalArguments[(count || 1) - 1][0], layout);
        compare(retargeted.signalArguments[(count || 1) - 1][1], variant);
        verify(flow.working, "the flow waits for the compositor");
        compare(flow.phase, "wizard");
        verify(!flow.canNext && !flow.canBack, "nothing to press meanwhile");
        const sent = ops().length;
        wait(40);
        compare(ops().length, sent, "nothing is sent while the compositor is asked");
        compare(ops()[sent - 1], "apply");
        compare(restarted.count, 0);
        compare(retargeted.count, count || 1, "asked once");
    }

    /** The compositor says it runs the keyboard: the flow asks `status`, as after any step, and goes on. */
    function compositorRuns(flow, stepId) {
        flow.keyboardRetargeted(true);
        tryCompare(flow, "stepId", stepId);
        verify(!flow.working);
        const applied = ops().lastIndexOf("apply");
        compare(ops()[applied + 1], "status", "`status` right after the apply, as after any step");
        compare(restarted.count, 0);
        compare(flow.phase, "wizard");
    }

    /** The engine took the keyboard and the flow asked for a restart, once, with nothing sent after the `apply`. */
    function restartedAfterApply(flow, line) {
        tryCompare(flow, "phase", "restart");
        compare(restarted.count, 1);
        verify(!flow.working);
        const sent = ops().length;
        wait(50);
        compare(ops().length, sent, "nothing is sent after the keyboard's ok");
        compare(ops()[sent - 1], "apply", "no status after it: the greeter that starts again asks it");
        compare(lines().filter((l) => JSON.parse(l).op === "apply"), [line]);
        verify(flow.active, "no greetd conversation meanwhile");
        compare(gaveUp.count, 0);
    }

    function test_another_layout_and_variant_are_handed_to_the_compositor_and_the_flow_waits() {
        const flow = keyboardFlow("us");
        applyKeyboard(flow, "fr", "oss");
        handedOver(flow, "fr", "oss");
        compare(lines().filter((l) => JSON.parse(l).op === "apply"), [P.applyKeyboard("fr", "oss")]);
        compositorRuns(flow, "timezone");
        compare(retargeted.count, 1);
    }

    function test_another_layout_with_no_variants_is_handed_over_with_an_empty_variant() {
        const flow = keyboardFlow("fr");
        applyKeyboard(flow, "us", "");
        handedOver(flow, "us", "");
        compositorRuns(flow, "timezone");
    }

    function test_another_variant_of_the_same_layout_is_handed_over() {
        const flow = keyboardFlow("fr");
        applyKeyboard(flow, "fr", "oss");
        handedOver(flow, "fr", "oss");
        compositorRuns(flow, "timezone");
    }

    function test_the_layouts_own_variant_after_another_one_is_handed_over() {
        const flow = keyboardFlow("fr", "oss");
        applyKeyboard(flow, "fr", "");
        handedOver(flow, "fr", "");
        compositorRuns(flow, "timezone");
    }

    function test_what_is_handed_over_is_what_was_sent_to_the_engine_not_what_the_screen_shows() {
        const flow = keyboardFlow("us");
        tryVerify(() => flow.rows.length === 3);
        flow.select("fr");
        flow.next();
        tryCompare(flow, "keyboardPart", "variant");
        flow.select("oss");
        flow.next();
        // Typed while the request is in flight (its reply is still to come): the selection changes, what was sent does not.
        flow.setQuery("zzzzzz");
        compare(flow.selected, "", "the selection did move");
        tryCompare(retargeted, "count", 1);
        compare(retargeted.signalArguments[0][0], "fr");
        compare(retargeted.signalArguments[0][1], "oss");
        compare(lines().filter((l) => JSON.parse(l).op === "apply"), [P.applyKeyboard("fr", "oss")]);
    }

    function test_a_keyboard_the_engine_refuses_is_handed_to_nobody() {
        testCase.engine.applied = ["language"];
        testCase.engine.applyError = "invalid-value";
        const flow = started({ currentLayout: "us" });
        applyKeyboard(flow, "fr", "oss");
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.error.invalid-value");
        wait(30);
        compare(flow.phase, "wizard");
        compare(flow.stepId, "keyboard");
        compare(retargeted.count, 0);
        compare(restarted.count, 0);
        // The same refusal on a retry, and an engine that gives up: still nothing handed over.
        flow.retry();
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.error.invalid-value");
        compare(retargeted.count, 0);
    }

    function test_an_engine_that_fails_on_the_keyboard_hands_nothing_over() {
        testCase.engine.applied = ["language"];
        testCase.engine.applyError = "internal";
        const flow = started({ currentLayout: "us" });
        applyKeyboard(flow, "fr", "oss");
        tryCompare(gaveUp, "count", 1);
        compare(retargeted.count, 0);
        compare(restarted.count, 0);
    }

    function test_the_other_steps_never_hand_anything_to_the_compositor() {
        const flow = started({ uiLanguage: "fr", currentLayout: "us", limitScale: 0.5 });
        tryVerify(() => flow.rows.length > 0);
        flow.next();
        tryCompare(flow, "stepId", "keyboard");
        tryVerify(() => flow.rows.length === 3);
        flow.next();
        tryCompare(flow, "stepId", "timezone");
        flow.select("UTC");
        flow.next();
        tryCompare(flow, "stepId", "account");
        flow.account.setName("ada");
        fill(flow, pw);
        flow.next();
        compare(flow.stepId, "hostname");
        flow.setHostname("ws001");
        flow.next();
        tryCompare(flow, "phase", "login");
        compare(ops().filter((op) => op === "apply").length, 4, "the four steps were applied");
        compare(retargeted.count, 0);
        compare(restarted.count, 0);
    }

    function test_the_layout_part_of_the_keyboard_hands_nothing_over() {
        const flow = keyboardFlow("us");
        tryVerify(() => flow.rows.length === 3);
        flow.select("fr");
        flow.next();
        tryCompare(flow, "keyboardPart", "variant");
        compare(retargeted.count, 0, "the engine has not taken anything yet");
        compare(ops().filter((op) => op === "apply").length, 0);
    }

    function test_a_compositor_that_cannot_run_it_ends_in_a_restart_with_nothing_more_sent() {
        const flow = keyboardFlow("us");
        applyKeyboard(flow, "fr", "oss");
        handedOver(flow, "fr", "oss");
        flow.keyboardRetargeted(false);
        restartedAfterApply(flow, P.applyKeyboard("fr", "oss"));
        compare(retargeted.count, 1);
    }

    function test_an_answer_that_is_not_true_is_a_restart() {
        // c2: only `true` goes on. QML would turn a truthy value into `true` at a typed parameter; this one is untyped.
        const answers = [false, undefined, null, 0, 1, "true", "yes", [], {}, [true]];
        for (const answer of answers) {
            testCase.init();
            const flow = keyboardFlow("us");
            applyKeyboard(flow, "fr", "oss");
            tryCompare(retargeted, "count", 1);
            flow.keyboardRetargeted(answer);
            compare(flow.phase, "restart", JSON.stringify(answer));
            compare(restarted.count, 1, JSON.stringify(answer));
            const sent = ops().length;
            wait(15);
            compare(ops().length, sent, "nothing sent after " + JSON.stringify(answer));
            compare(ops()[sent - 1], "apply");
            flow.destroy();
        }
    }

    function test_a_compositor_that_does_not_answer_in_time_ends_in_a_restart() {
        const flow = keyboardFlow("us", "", 0.04);
        applyKeyboard(flow, "fr", "oss");
        tryCompare(retargeted, "count", 1);
        // The deadline (4 s x 0.04) ends the wait: a restart, not a hang.
        tryCompare(flow, "phase", "restart");
        restartedAfterApply(flow, P.applyKeyboard("fr", "oss"));
        // An answer that comes after it is ignored.
        const sent = ops().length;
        flow.keyboardRetargeted(true);
        wait(30);
        compare(flow.phase, "restart");
        compare(ops().length, sent);
        compare(restarted.count, 1);
    }

    function test_the_deadline_runs_only_while_a_hand_over_is_asked() {
        // Not a poll: the timer is up from the ask to its answer (either one), and down otherwise.
        let flow = keyboardFlow("us");
        verify(!flow._retargetDeadline.running, "nothing asked, no timer");
        applyKeyboard(flow, "fr", "oss");
        tryCompare(retargeted, "count", 1);
        verify(flow._retargetDeadline.running, "asked: the deadline runs");
        flow.keyboardRetargeted(true);
        verify(!flow._retargetDeadline.running, "a yes stops it");
        flow.destroy();

        testCase.init();
        flow = keyboardFlow("us");
        applyKeyboard(flow, "fr", "oss");
        tryCompare(retargeted, "count", 1);
        verify(flow._retargetDeadline.running);
        flow.keyboardRetargeted(false);
        verify(!flow._retargetDeadline.running, "a no stops it");
        flow.destroy();
    }

    function test_an_answer_with_nothing_asked_changes_nothing() {
        const flow = keyboardFlow("us");
        const sent = ops().length;
        flow.keyboardRetargeted(true);
        flow.keyboardRetargeted(false);
        wait(30);
        compare(ops().length, sent);
        compare(flow.phase, "wizard");
        compare(flow.stepId, "keyboard");
        verify(!flow.working);
        compare(restarted.count, 0);
    }

    function test_an_answer_comes_once() {
        const flow = keyboardFlow("us");
        applyKeyboard(flow, "fr", "oss");
        handedOver(flow, "fr", "oss");
        compositorRuns(flow, "timezone");
        const sent = ops().length;
        flow.keyboardRetargeted(true);
        flow.keyboardRetargeted(false);
        wait(30);
        compare(ops().length, sent, "no second status");
        compare(flow.phase, "wizard");
        compare(restarted.count, 0);
    }

    function test_the_flow_offers_nothing_to_press_while_the_compositor_is_asked() {
        const flow = keyboardFlow("us");
        applyKeyboard(flow, "fr", "oss");
        handedOver(flow, "fr", "oss");
        const sent = ops().length;
        for (const name of actionsOf(flow)) {
            flow[name].apply(flow, testCase.actionArguments[name] || []);
            compare(ops().length, sent, name + " sent nothing");
            compare(flow.phase, "wizard", name);
            compare(retargeted.count, 1, name + " asked nothing of the compositor");
        }
        wait(30);
        compare(ops().length, sent);
        compare(flow.takeHandOff(), null);
        verify(flow.working);
    }

    function test_the_keyboard_the_compositor_runs_now_is_the_last_one_handed_over() {
        const flow = keyboardFlow("us");
        applyKeyboard(flow, "fr", "oss");
        handedOver(flow, "fr", "oss");
        compositorRuns(flow, "timezone");
        // Back to the keyboard and "us" again: the compositor runs fr/oss now, not the "us" it started on.
        flow.back();
        compare(flow.stepId, "keyboard");
        applyKeyboard(flow, "us", "");
        handedOver(flow, "us", "", 2);
        compositorRuns(flow, "timezone");
        // And "us" once more: the compositor runs it already.
        flow.back();
        applyKeyboard(flow, "us", "");
        tryCompare(flow, "stepId", "timezone");
        compare(retargeted.count, 2, "nothing to hand over");
        compare(restarted.count, 0);
    }

    function test_a_keyboard_handed_over_before_is_not_handed_over_again() {
        const flow = keyboardFlow("us");
        applyKeyboard(flow, "fr", "oss");
        handedOver(flow, "fr", "oss");
        compositorRuns(flow, "timezone");
        flow.back();
        compare(flow.stepId, "keyboard");
        applyKeyboard(flow, "fr", "oss");
        tryCompare(flow, "stepId", "timezone");
        compare(retargeted.count, 1, "the compositor runs fr/oss since the first time");
        compare(restarted.count, 0);
    }

    function test_a_hand_over_that_failed_leaves_the_flow_to_the_restart_and_nothing_else() {
        const flow = keyboardFlow("us");
        applyKeyboard(flow, "fr", "oss");
        handedOver(flow, "fr", "oss");
        flow.keyboardRetargeted(false);
        tryCompare(flow, "phase", "restart");
        const sent = ops().length;
        verify(!flow.canNext && !flow.canBack);
        for (const name of actionsOf(flow)) {
            flow[name].apply(flow, testCase.actionArguments[name] || []);
            compare(flow.phase, "restart", name);
            compare(ops().length, sent, name + " sent nothing");
        }
        compare(flow.takeHandOff(), null);
        compare(restarted.count, 1, "asked once");
        compare(retargeted.count, 1, "and the compositor is not asked again");
    }

    function test_the_context_hands_the_keyboard_over_and_exits_75_only_when_that_fails() {
        const code = readSource("../modules/greeter/GreeterContext.qml");
        const start = code.indexOf("    WizardFlow {\n");
        verify(start > 0);
        const wizard = code.slice(start, code.indexOf("\n    }\n", start));
        verify(wizard.indexOf("currentLayout: root.layouts.length > 0 ? root.layouts[0].layout : \"\"\n") > 0);
        verify(wizard.indexOf("currentVariant: root.layouts.length > 0 ? root.layouts[0].variant : \"\"\n") > 0);
        compare(wizard.match(/onRestartNeeded:.*/g), ["onRestartNeeded: Qt.exit(75)"]);
        compare(wizard.match(/onKeyboardRetarget:.*/g),
                ["onKeyboardRetarget: (layout, variant) => _keyboardHandOver.handOver(layout, variant)"],
                "what the wizard hands over reaches the hand-over as it is, and nowhere else");
        // The answer goes back to the wizard as it is, and only a yes makes the layout chip read the keyboard again.
        const start2 = code.indexOf("    GreeterKeyboardHandOver {\n");
        verify(start2 > 0);
        const handOver = code.slice(start2, code.indexOf("\n    }\n", start2));
        verify(handOver.indexOf("onDone: ok => {\n            if (ok) root.refreshKeyboard();\n            _wizard.keyboardRetargeted(ok);\n        }") > 0);
        compare(code.match(/GreeterKeyboardHandOver \{/g).length, 1, "one hand-over");
        compare(code.match(/keyboardRetargeted\(/g).length, 1, "one answer to the wizard");
        compare(code.match(/Qt\.exit\(75\)/g).length, 1, "exit 75 is the restart's alone");
        // `layouts` is the config handed over once at start: greeter.json is never read again.
        verify(/readonly property var layouts: root\.config\.keyboard\.layouts\n/.test(code));
        verify(/required property var config\n/.test(code));
    }

    function test_back_from_the_variants_returns_to_the_layouts() {
        testCase.engine.applied = ["language"];
        const flow = started({ currentLayout: "fr" });
        tryVerify(() => flow.rows.length === 3);
        flow.next();
        tryCompare(flow, "keyboardPart", "variant");
        verify(flow.canBack);
        flow.back();
        compare(flow.keyboardPart, "layout");
        compare(flow.stepId, "keyboard");
        compare(flow.selected, "fr");
    }

    /**
     * The keyboard step walked once with the French layout and its "oss" variant (the compositor runs that keyboard,
     * so nothing is handed to it), then left by Back from the time zone: the layouts are shown again.
     */
    function keyboardWalkedAndLeftBy_back() {
        testCase.variants = { fr: [{ id: "oss", name: "French (alt.)" }], us: [],
                              de: [{ id: "nodeadkeys", name: "German (no dead keys)" }] };
        const flow = keyboardFlow("fr", "oss");
        tryVerify(() => flow.rows.length === 3);
        flow.next();
        tryCompare(flow, "keyboardPart", "variant");
        flow.select("oss");
        flow.next();
        tryCompare(flow, "stepId", "timezone");
        flow.back();
        compare(flow.stepId, "keyboard");
        compare(flow.keyboardPart, "layout");
        compare(flow.selected, "fr", "the earlier layout is selected again");
        return flow;
    }

    function test_another_layouts_variants_do_not_open_on_the_variant_of_the_layout_before() {
        const flow = keyboardWalkedAndLeftBy_back();
        flow.select("de");
        flow.next();
        tryCompare(flow, "keyboardPart", "variant");
        compare(flow.rows.map((r) => r.id), ["", "nodeadkeys"], "the German layout's own variants");
        verify(flow.rows.some((r) => r.id === flow.selected),
               "a row of this list is selected, not the French variant (selected: '" + flow.selected + "')");
        compare(flow.selected, "", "the layout's own variant, as for a layout never seen before");
    }

    function test_next_on_another_layouts_variants_untouched_applies_the_layout_alone() {
        const flow = keyboardWalkedAndLeftBy_back();
        flow.select("de");
        flow.next();
        tryCompare(flow, "keyboardPart", "variant");
        const applied = lines().filter((l) => JSON.parse(l).op === "apply").length;
        flow.next();
        tryVerify(() => lines().filter((l) => JSON.parse(l).op === "apply").length === applied + 1);
        const sent = lines().filter((l) => JSON.parse(l).op === "apply").pop();
        compare(sent, P.applyKeyboard("de", ""), "German with its own variant: the 'oss' of the French one stays behind");
        verify(sent.indexOf("oss") < 0, "no variant of another layout goes on the wire");
    }

    function test_the_variants_of_the_same_layout_open_on_the_earlier_pick() {
        const flow = keyboardWalkedAndLeftBy_back();
        flow.next();
        tryCompare(flow, "keyboardPart", "variant");
        compare(flow.selected, "oss", "the same layout again: its earlier variant is still the pick");
    }

    function test_the_typing_test_is_kept_off_the_wire_and_cleared_on_leaving() {
        testCase.engine.applied = ["language"];
        const flow = started({ currentLayout: "us" });
        tryVerify(() => flow.rows.length === 3);
        flow.setTestText("qwerty azerty é");
        compare(flow.testText, "qwerty azerty é");
        flow.next();
        tryCompare(flow, "stepId", "timezone");
        compare(flow.testText, "");
        for (const line of lines()) verify(line.indexOf("qwerty") < 0, "the test text never goes to the engine");
    }

    // -- The time zone --

    function test_the_zones_are_listed_by_city_and_applied() {
        testCase.engine.applied = ["language", "keyboard"];
        const flow = started();
        compare(flow.stepId, "timezone");
        tryVerify(() => flow.rows.length === 5);
        compare(flow.selected, "", "nothing is guessed");
        verify(!flow.canNext);
        flow.setQuery("buenos");
        compare(flow.rows.map((r) => r.id), ["America/Argentina/Buenos_Aires"]);
        compare(flow.rows[0].label, "Buenos Aires");
        flow.setQuery("par");
        verify(flow.canNext);
        flow.next();
        tryCompare(flow, "stepId", "account");
        compare(lines().filter((l) => JSON.parse(l).op === "apply"), [P.applyTimezone("Europe/Paris")]);
    }

    // -- The computer name --

    /**
     * The computer name's card: the account's card before it filled in (the install's names, `pw` twice) and left by
     * Next, which sends nothing. Finish is on it.
     */
    function hostnameScreen(props) {
        testCase.engine.applied = ["language", "keyboard", "timezone"];
        if (testCase.engine.prefill === undefined) testCase.engine.prefill = { name: "ada", full_name: "Ada Admin" };
        const flow = started(props);
        compare(flow.stepId, "account");
        fill(flow, pw);
        flow.next();
        compare(flow.stepId, "hostname");
        return flow;
    }

    function test_the_computer_name_is_checked_as_it_is_typed_and_never_echoed() {
        const flow = hostnameScreen();
        flow.setHostname("");
        verify(!flow.canNext, "empty");
        compare(flow.hostnameErrorKey, "", "nothing is said about an empty field");
        flow.setHostname("My PC");
        compare(flow.hostnameErrorKey, "shell.ui.greeter.wizard.hostname.error.bad-char");
        verify(!flow.canNext);
        flow.setHostname("-pc");
        compare(flow.hostnameErrorKey, "shell.ui.greeter.wizard.hostname.error.bad-shape");
        flow.setHostname("a".repeat(64));
        compare(flow.hostnameErrorKey, "shell.ui.greeter.wizard.hostname.error.too-long");
        flow.setHostname("ws001");
        compare(flow.hostnameErrorKey, "");
        verify(flow.canNext);
        flow.next();
        tryCompare(flow, "phase", "login");
        compare(lines().filter((l) => JSON.parse(l).op === "apply"), [P.applyHostname("ws001")]);
    }

    function test_a_confirmed_computer_name_arrives_filled_in_whatever_the_names() {
        testCase.engine.prefill = { hostname: "ws001", name: "ada", full_name: "Ada Admin" };
        testCase.engine.confirm = ["hostname"];
        const flow = hostnameScreen();
        compare(flow.stepState, "confirm");
        compare(flow.hostname, "ws001", "the install's, not one proposed from the names");
        verify(flow.canNext);
        flow.back();
        flow.account.setFullName("Zoé Martin");
        fill(flow, pw);
        flow.next();
        compare(flow.hostname, "ws001");
    }

    function test_the_computer_name_is_proposed_from_the_account_names() {
        const flow = hostnameScreen();
        compare(flow.hostname, "hyprnux-ada", "from the full name's first word");
        compare(flow.hostnameErrorKey, "");
        verify(flow.canNext);
        const seen = watchHandOff(flow);
        flow.next();
        tryCompare(flow, "phase", "login");
        compare(sentLines("apply"), [P.applyHostname("hyprnux-ada")]);
        compare(seen.handOff, { name: "ada", password: pw });
    }

    function test_the_computer_name_is_proposed_in_the_language_data() {
        return [
            { tag: "the one chosen", applied: ["keyboard", "timezone"], prefill: {}, ui: "en", choose: "fr_FR.UTF-8",
              host: "hyprnux-de-lea" },
            { tag: "the one chosen, not the greeter's", applied: ["keyboard", "timezone"], prefill: {}, ui: "fr",
              choose: "en_US.UTF-8", host: "hyprnux-lea" },
            { tag: "the install's", applied: ["keyboard", "timezone"], prefill: { language: "fr_FR.UTF-8" }, ui: "en",
              choose: "", host: "hyprnux-de-lea" },
            { tag: "the greeter's, once the engine applied one", applied: ["language", "keyboard", "timezone"],
              prefill: {}, ui: "fr", choose: "", host: "hyprnux-de-lea" },
            { tag: "the greeter's in English", applied: ["language", "keyboard", "timezone"], prefill: {}, ui: "en",
              choose: "", host: "hyprnux-lea" }
        ];
    }

    function test_the_computer_name_is_proposed_in_the_language(data) {
        testCase.engine.applied = data.applied;
        testCase.engine.prefill = Object.assign({ name: "lea", full_name: "Léa Martin" }, data.prefill);
        const flow = started({ uiLanguage: data.ui });
        if (data.choose !== "") {
            compare(flow.stepId, "language");
            tryVerify(() => flow.rows.length > 0);
            flow.select(data.choose);
            flow.next();
            tryCompare(flow, "stepId", "account");
        }
        compare(flow.stepId, "account");
        fill(flow, pw);
        flow.next();
        compare(flow.stepId, "hostname");
        compare(flow.hostname, data.host);
    }

    function test_a_computer_name_left_as_proposed_follows_the_names() {
        const flow = hostnameScreen();
        compare(flow.hostname, "hyprnux-ada");
        flow.back();
        flow.account.setFullName("Zoé Martin");
        fill(flow, pw);
        flow.next();
        compare(flow.hostname, "hyprnux-zoe", "proposed again from the names as they are now");
    }

    function test_a_computer_name_typed_is_kept_whatever_the_names_become() {
        const flow = hostnameScreen();
        flow.setHostname("ws001");
        flow.back();
        compare(flow.stepId, "account");
        flow.account.setFullName("Zoé Martin");
        fill(flow, pw);
        flow.next();
        compare(flow.hostname, "ws001");
        flow.setHostname("");
        flow.back();
        fill(flow, pw);
        flow.next();
        compare(flow.hostname, "", "emptied by hand, it stays empty");
    }

    // -- The account --

    /** An obviously fake password: the tests never use a real one. */
    readonly property string pw: "fake-pass-0123"

    function accountScreen(props) {
        testCase.engine.applied = ["language", "keyboard", "timezone", "hostname"];
        testCase.engine.prefill = { name: "ada", full_name: "Ada Admin" };
        const flow = started(props);
        compare(flow.stepId, "account");
        return flow;
    }

    function fill(flow, password, confirm) {
        flow.account.setPassword(password);
        flow.account.setConfirm(confirm === undefined ? password : confirm);
    }

    /** The names of the properties of `object` that hold `secret` (as the value or inside it). */
    function holders(object, secret) {
        const found = [];
        for (const key in object) {
            let value;
            try {
                value = object[key];
            } catch (e) {
                continue;
            }
            if (typeof value === "function" || value === null || value === undefined) continue;
            let text;
            try {
                text = typeof value === "string" ? value : JSON.stringify(value);
            } catch (e) {
                continue;
            }
            if (typeof text === "string" && text.indexOf(secret) >= 0) found.push(key);
        }
        return found;
    }

    /** What the login would see at the moment the wizard says it may take over. */
    function watchHandOff(flow) {
        const seen = { count: 0 };
        flow.loginReady.connect(() => {
            seen.count++;
            seen.phase = flow.phase;
            seen.active = flow.active;
            seen.ops = ops();
            seen.handOff = flow.takeHandOff();
            seen.again = flow.takeHandOff();
        });
        return seen;
    }

    function sentLines(op) {
        return lines().filter((l) => JSON.parse(l).op === op);
    }

    /** Where Finish makes the account: on its own card (the computer name applied), or on the computer name's. */
    readonly property var finishCards: [{ tag: "on the account", hostname: false },
                                        { tag: "on the computer name", hostname: true }]

    /**
     * The card where Finish makes the account (`data` is a row of `finishCards`): the account's with the install's
     * names, filled in by `type` (else `pw` twice), and for `data.hostname` the computer name's after it, reached by
     * Next with nothing sent and given "ws001".
     */
    function lastCard(data, type) {
        testCase.engine.applied = data.hostname ? ["language", "keyboard", "timezone"]
            : ["language", "keyboard", "timezone", "hostname"];
        testCase.engine.prefill = { name: "ada", full_name: "Ada Admin" };
        const flow = started();
        compare(flow.stepId, "account");
        if (type !== undefined) type(flow);
        else fill(flow, pw);
        if (data.hostname) {
            verify(!flow.isLast, "Next: the computer name's card follows");
            const sent = ops().length;
            flow.next();
            compare(flow.stepId, "hostname");
            verify(!flow.working, "nothing is sent on the way");
            compare(ops().length, sent);
            flow.setHostname("ws001");
        }
        verify(flow.isLast, "Finish is here");
        verify(flow.canNext);
        return flow;
    }

    /** What Finish sends from the card `data` names: the computer name first, then the account, in a row. */
    function finishOps(data) {
        return (data.hostname ? ["apply"] : []).concat(["create_account", "set_password", "finish"]);
    }

    function test_the_account_opens_on_the_installs_names() {
        const flow = accountScreen();
        compare(flow.account.name, "ada");
        compare(flow.account.fullName, "Ada Admin");
        verify(!flow.account.locked);
        verify(!flow.placeholder);
        verify(!flow.canNext, "no password yet");
        compare(flow.account.passwordLength, 0);
    }

    function test_the_names_are_checked_as_they_are_typed_with_keys_only() {
        const flow = accountScreen();
        fill(flow, pw);
        verify(flow.canNext);
        flow.account.setName("Ada");
        compare(flow.account.nameErrorKey, "shell.ui.greeter.wizard.account.error.name.bad-char");
        verify(!flow.canNext);
        flow.account.setName("root");
        compare(flow.account.nameErrorKey, "shell.ui.greeter.wizard.account.error.name.reserved");
        flow.account.setName("");
        compare(flow.account.nameErrorKey, "", "an empty name says nothing, Next just waits");
        verify(!flow.canNext);
        flow.account.setName("ada");
        flow.account.setFullName("Ada: Admin");
        compare(flow.account.errorKey, "shell.ui.greeter.wizard.account.error.fullName.bad-char");
        flow.account.setFullName("");
        verify(flow.canNext, "the full name is optional");
        for (const key of [flow.account.nameErrorKey, flow.account.errorKey])
            verify(key.indexOf("ada") < 0 && key.indexOf(pw) < 0, "a key never holds a value");
    }

    function test_the_password_is_checked_and_must_match_its_confirmation() {
        const flow = accountScreen();
        flow.account.setPassword("short");
        compare(flow.account.errorKey, "shell.ui.greeter.wizard.account.error.password.too-short");
        verify(!flow.canNext);
        fill(flow, pw, pw.slice(0, -1));
        compare(flow.account.errorKey, "shell.ui.greeter.wizard.account.error.mismatch");
        verify(!flow.canNext, "the two must match before Next");
        flow.account.setConfirm(pw);
        compare(flow.account.errorKey, "");
        verify(flow.canNext);
        flow.account.setPassword("a".repeat(600));
        compare(flow.account.passwordErrorKey, "shell.ui.greeter.wizard.account.error.password.too-long");
    }

    function test_finish_makes_the_account_sets_the_password_and_finishes_then_the_login_takes_over_data() {
        return testCase.finishCards;
    }

    function test_finish_makes_the_account_sets_the_password_and_finishes_then_the_login_takes_over(data) {
        const flow = lastCard(data, (screen) => {
            screen.account.setFullName("Ada A. Admin");
            fill(screen, pw);
        });
        const seen = watchHandOff(flow);
        const before = ops().length;
        flow.next();
        verify(flow.working);
        tryCompare(flow, "phase", "login");
        compare(ops().slice(before), finishOps(data), "each started by the reply to the one before, no status between");
        compare(sentLines("apply"), data.hostname ? [P.applyHostname("ws001")] : []);
        compare(sentLines("create_account"), [P.createAccount("ada", "Ada A. Admin")]);
        compare(sentLines("set_password"), [P.setPassword(pw)], "the engine got exactly the typed bytes");
        compare(sentLines("finish"), [P.finish()]);
        compare(seen.count, 1);
        compare(seen.phase, "login", "the phase is over before the login hears of it");
        verify(!seen.active, "so a conversation may start");
        compare(seen.ops.slice(-1), ["finish"], "and finish was answered");
        compare(seen.handOff, { name: "ada", password: pw }, "the same name and the same bytes");
        compare(seen.again, null, "once");
        compare(flow.account.passwordLength, 0);
        compare(flow.account.confirmLength, 0);
        compare(gaveUp.count, 0);
        wait(100);
        compare(ops().filter((op) => op === "finish").length, 1, "nothing is asked after the engine ended");
    }

    function test_the_password_is_not_handed_over_before_finish_is_answered_data() {
        return testCase.finishCards;
    }

    function test_the_password_is_not_handed_over_before_finish_is_answered(data) {
        const flow = lastCard(data);
        const seen = watchHandOff(flow);
        const honest = FakeEngine.respond;
        FakeEngine.respond = (line) => (JSON.parse(line).op === "finish" ? null : honest(line));
        flow.next();
        tryVerify(() => ops().indexOf("finish") >= 0);
        wait(100);
        verify(flow.active, "the gate is up: no login conversation");
        compare(flow.phase, "wizard");
        compare(flow.takeHandOff(), null, "nothing to take yet, even after set_password");
        compare(seen.count, 0);
        verify(flow.account.passwordSet === true);
    }

    function test_a_resumed_account_asks_only_for_the_password() {
        testCase.engine.statusOverride = () =>
            '{"ok":true,"phase":"pending-password","user":"ada","applied":["language"]}\n';
        const flow = started();
        const seen = watchHandOff(flow);
        verify(flow.account.locked);
        compare(flow.account.name, "ada");
        flow.account.setName("mallory");
        compare(flow.account.name, "ada", "the name the engine named cannot be edited");
        fill(flow, pw);
        verify(flow.canNext);
        verify(flow.isLast, "Finish is on it");
        flow.next();
        tryCompare(flow, "phase", "login");
        compare(ops(), ["status", "set_password", "finish"], "no second account");
        compare(seen.handOff, { name: "ada", password: pw });
    }

    function test_a_taken_name_brings_the_account_back_to_be_changed_data() {
        return testCase.finishCards;
    }

    /**
     * On the account's card the password stays (what was typed is on the screen); from the computer name's the
     * account's card opens again as any card does, with no password, its names and the computer name kept.
     */
    function test_a_taken_name_brings_the_account_back_to_be_changed(data) {
        testCase.engine.answers.create_account = ['{"ok":false,"error":"name-taken"}\n', '{"ok":true}\n'];
        const flow = lastCard(data);
        flow.next();
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.error.name-taken");
        compare(flow.stepId, "account");
        verify(!flow.working);
        verify(!flow.account.locked);
        compare(flow.account.name, "ada");
        compare(flow.account.fullName, "Ada Admin");
        compare(flow.account.passwordLength, data.hostname ? 0 : pw.length);
        compare(flow.account.confirmLength, data.hostname ? 0 : pw.length);
        if (data.hostname) compare(holders(flow.account, pw), []);
        compare(flow.canRetry, !data.hostname, "a retry only where the password still is");
        compare(ops().filter((op) => op === "set_password").length, 0);
        const seen = watchHandOff(flow);
        flow.account.setName("ada2");
        if (data.hostname) {
            verify(!flow.canNext, "the password is asked again");
            fill(flow, pw);
            flow.next();
            compare(flow.stepId, "hostname");
            compare(flow.hostname, "ws001", "the computer name the engine took");
        }
        flow.next();
        tryCompare(flow, "phase", "login");
        compare(sentLines("create_account"),
                [P.createAccount("ada", "Ada Admin"), P.createAccount("ada2", "Ada Admin")]);
        compare(sentLines("apply"), data.hostname ? [P.applyHostname("ws001"), P.applyHostname("ws001")] : []);
        compare(seen.handOff, { name: "ada2", password: pw });
    }

    function test_an_invalid_value_from_create_account_says_so_data() {
        return testCase.finishCards;
    }

    function test_an_invalid_value_from_create_account_says_so(data) {
        testCase.engine.answers.create_account = ['{"ok":false,"error":"invalid-value"}\n'];
        const flow = lastCard(data);
        flow.next();
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.error.invalid-value");
        compare(flow.stepId, "account");
        compare(flow.canRetry, !data.hostname, "a retry only where the password still is");
        compare(flow.account.passwordLength, data.hostname ? 0 : pw.length);
    }

    /** The engine's `status` once the account exists and its password is not set: its card, locked. */
    readonly property string pendingPassword: '{"ok":true,"phase":"pending-password","user":"ada","applied":[]}\n'

    function test_a_refused_password_clears_both_fields_and_asks_for_another_without_a_second_account_data() {
        return testCase.finishCards;
    }

    /**
     * On the account's card it stays there; from the computer name's the engine's plan is asked, and shows the
     * account's card locked with the name it made, Finish on it.
     */
    function test_a_refused_password_clears_both_fields_and_asks_for_another_without_a_second_account(data) {
        testCase.engine.answers.set_password = ['{"ok":false,"error":"password-rejected"}\n', '{"ok":true}\n'];
        const flow = lastCard(data);
        testCase.engine.statusOverride = () => testCase.pendingPassword;
        flow.next();
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.error.password-rejected");
        compare(flow.stepId, "account");
        compare(ops().slice(-2), data.hostname ? ["set_password", "status"] : ["create_account", "set_password"]);
        compare(flow.account.passwordLength, 0);
        compare(flow.account.confirmLength, 0);
        verify(flow.account.locked, "the account exists now");
        compare(flow.account.name, "ada");
        verify(flow.isLast);
        verify(!flow.canRetry, "there is nothing to send again");
        verify(!flow.canBack, "the account is the point of no return");
        verify(!flow.canNext, "a new password first");
        compare(flow._last, null);
        compare(holders(flow, pw), []);
        compare(holders(flow.account, pw), []);
        const seen = watchHandOff(flow);
        fill(flow, "another-fake-pass");
        const before = ops().length;
        flow.next();
        tryCompare(flow, "phase", "login");
        compare(ops().slice(before), ["set_password", "finish"], "the password alone, then finish");
        compare(ops().filter((op) => op === "create_account").length, 1);
        compare(sentLines("set_password"), [P.setPassword(pw), P.setPassword("another-fake-pass")]);
        compare(seen.handOff, { name: "ada", password: "another-fake-pass" });
    }

    function test_an_invalid_password_from_the_engine_clears_the_fields_too_data() {
        return testCase.finishCards;
    }

    function test_an_invalid_password_from_the_engine_clears_the_fields_too(data) {
        testCase.engine.answers.set_password = ['{"ok":false,"error":"invalid-value"}\n'];
        const flow = lastCard(data);
        testCase.engine.statusOverride = () => testCase.pendingPassword;
        flow.next();
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.error.invalid-value");
        compare(flow.stepId, "account");
        verify(flow.account.locked);
        compare(flow.account.passwordLength, 0);
        compare(flow.account.confirmLength, 0);
        compare(flow._last, null);
    }

    function test_a_wrong_state_reloads_the_status_and_asks_only_for_the_password_data() {
        return testCase.finishCards;
    }

    function test_a_wrong_state_reloads_the_status_and_asks_only_for_the_password(data) {
        testCase.engine.answers.create_account = ['{"ok":false,"error":"wrong-state"}\n'];
        const flow = lastCard(data);
        testCase.engine.statusOverride = () => testCase.pendingPassword;
        flow.next();
        tryVerify(() => flow.account.locked);
        compare(flow.stepId, "account");
        compare(flow.account.passwordLength, 0, "a new status starts the screen over");
        compare(holders(flow.account, pw), []);
    }

    function test_a_failed_login_check_removes_the_account_and_starts_the_screen_over_data() {
        return testCase.finishCards;
    }

    /** From the computer name's card the engine took the name: the account's card comes back the last one. */
    function test_a_failed_login_check_removes_the_account_and_starts_the_screen_over(data) {
        // The engine's own verification failed: it removed the account and is back at fresh.
        testCase.engine.answers.set_password = ['{"ok":false,"error":"internal"}\n'];
        const flow = lastCard(data);
        const seen = watchHandOff(flow);
        flow.next();
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.error.verify-failed");
        compare(gaveUp.count, 0, "this is not the end");
        compare(ops().slice(-3), ["create_account", "set_password", "status"]);
        compare(flow.stepId, "account");
        verify(flow.isLast);
        verify(!flow.account.locked, "the account is gone: the name is asked again");
        compare(flow.account.passwordLength, 0);
        compare(flow.account.confirmLength, 0);
        compare(holders(flow, pw), []);
        compare(holders(flow.account, pw), []);
        compare(flow._last, null);
        compare(seen.count, 0);
        // And the user may go on: a new account, a new password.
        testCase.engine.answers.set_password = ['{"ok":true}\n'];
        fill(flow, "second-fake-pass");
        flow.next();
        tryCompare(flow, "phase", "login");
        compare(seen.handOff, { name: "ada", password: "second-fake-pass" });
    }

    function test_an_engine_that_fails_in_another_way_gives_up_with_nothing_kept_data() {
        return testCase.finishCards;
    }

    function test_an_engine_that_fails_in_another_way_gives_up_with_nothing_kept(data) {
        testCase.engine.answers.create_account = ['{"ok":false,"error":"invalid-request"}\n'];
        const flow = lastCard(data);
        const seen = watchHandOff(flow);
        flow.next();
        tryCompare(gaveUp, "count", 1);
        compare(flow.phase, "giveup");
        compare(flow.account.passwordLength, 0);
        compare(flow.account.confirmLength, 0);
        compare(holders(flow, pw), []);
        compare(holders(flow.account, pw), []);
        compare(seen.count, 0, "a give-up never starts a login");
    }

    function test_a_silent_engine_during_set_password_is_asked_where_it_is_data() {
        return testCase.finishCards;
    }

    function test_a_silent_engine_during_set_password_is_asked_where_it_is(data) {
        const flow = lastCard(data);
        const honest = FakeEngine.respond;
        let silent = true;
        FakeEngine.respond = (line) => {
            if (JSON.parse(line).op === "set_password" && silent) return null;
            if (JSON.parse(line).op === "status" && ops().indexOf("set_password") >= 0) return testCase.pendingPassword;
            return honest(line);
        };
        flow.next();
        tryVerify(() => ops().indexOf("set_password") >= 0);
        // The retry holds no secret, and the password is in one place only.
        compare(JSON.stringify(flow._last).indexOf(pw), -1);
        compare(holders(flow, pw), ["account"]);
        flow.limitScale = 0.001;
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.error.interrupted", 8000);
        compare(gaveUp.count, 0);
        verify(flow.account.locked, "the account exists: only its password is asked");
        compare(flow.account.name, "ada");
        compare(flow.account.passwordLength, 0);
        compare(holders(flow.account, pw), []);
        silent = false;
        flow.limitScale = 0.04;
        const seen = watchHandOff(flow);
        fill(flow, pw);
        flow.next();
        tryCompare(flow, "phase", "login");
        compare(ops().filter((op) => op === "create_account").length, 1, "no second account");
        compare(seen.handOff, { name: "ada", password: pw });
    }

    function test_an_engine_that_went_away_after_the_account_is_asked_once_and_then_given_up_data() {
        return testCase.finishCards;
    }

    function test_an_engine_that_went_away_after_the_account_is_asked_once_and_then_given_up(data) {
        const flow = lastCard(data);
        const honest = FakeEngine.respond;
        FakeEngine.respond = (line) => {
            const answer = honest(line);
            // The engine is gone once it has made the account.
            if (JSON.parse(line).op === "create_account") FakeEngine.listenPath = "/gone.sock";
            return answer;
        };
        flow.next();
        tryCompare(gaveUp, "count", 1, 8000);
        compare(ops().filter((op) => op === "status").length, 1, "one connection for status, which got no answer");
        compare(ops().indexOf("set_password"), -1, "the refused connection carried nothing");
        compare(flow.account.passwordLength, 0);
        compare(holders(flow.account, pw), []);
    }

    function test_a_connection_closed_with_no_answer_is_asked_where_it_is_data() {
        return testCase.finishCards;
    }

    function test_a_connection_closed_with_no_answer_is_asked_where_it_is(data) {
        const flow = lastCard(data);
        const honest = FakeEngine.respond;
        let closed = false;
        FakeEngine.respond = (line) => {
            if (JSON.parse(line).op === "set_password" && !closed) {
                closed = true;
                return { close: true };
            }
            return honest(line);
        };
        flow.next();
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.error.interrupted");
        compare(gaveUp.count, 0);
        compare(ops().slice(-2), ["set_password", "status"]);
        compare(flow.account.passwordLength, 0);
    }

    function test_a_busy_engine_gets_the_same_password_line_again_data() {
        return testCase.finishCards;
    }

    function test_a_busy_engine_gets_the_same_password_line_again(data) {
        testCase.engine.answers.set_password = ['{"ok":false,"error":"busy"}\n', '{"ok":true}\n'];
        const flow = lastCard(data);
        const seen = watchHandOff(flow);
        flow.next();
        tryCompare(flow, "phase", "login");
        compare(sentLines("set_password"), [P.setPassword(pw), P.setPassword(pw)]);
        compare(seen.handOff, { name: "ada", password: pw });
    }

    function test_the_password_lives_in_one_property_and_its_confirmation_in_another() {
        const flow = accountScreen();
        fill(flow, pw, "different-fake-0");
        compare(holders(flow.account, pw), ["_password"]);
        compare(holders(flow.account, "different-fake-0"), ["_confirm"]);
        compare(holders(flow, pw), ["account"], "nothing else of the flow holds it (the account is the one object)");
        compare(holders(flow, "different-fake-0"), ["account"]);
        compare(flow.account.passwordLength, pw.length);
    }

    // -- From the account's card to the computer name's --

    function test_next_on_the_account_goes_to_the_computer_name_with_nothing_sent_and_the_password_kept() {
        testCase.engine.applied = ["language", "keyboard", "timezone"];
        testCase.engine.prefill = { name: "ada", full_name: "Ada Admin" };
        const flow = started();
        compare(flow.stepId, "account");
        verify(!flow.isLast, "Next: the computer name's card follows");
        let cleared = 0;
        flow.account.cleared.connect(() => cleared++);
        fill(flow, pw);
        flow.account.setReveal(true);
        const before = ops().length;
        flow.next();
        compare(flow.stepId, "hostname");
        verify(!flow.working);
        compare(ops().length, before, "nothing is sent");
        compare(cleared, 0, "the account is not cleared nor begun again: its fields keep what was typed");
        compare(flow.account.passwordLength, pw.length);
        compare(flow.account.confirmLength, pw.length);
        verify(!flow.account.reveal, "hidden: its card is not shown");
        compare(holders(flow, pw), ["account"], "the account still is the one object that holds it");
        compare(holders(flow.account, pw).sort(), ["_confirm", "_password"]);
        compare(flow.account.name, "ada");
        compare(flow.account.fullName, "Ada Admin");
        verify(flow.isLast);
        verify(flow.canNext);
        verify(flow.canBack);
        flow.setHostname("ws001");
        flow.next();
        tryCompare(flow, "phase", "login");
        compare(sentLines("set_password"), [P.setPassword(pw)], "the password typed on the account's card");
    }

    function test_back_from_the_computer_name_empties_the_passwords_and_the_names_stay() {
        const flow = hostnameScreen();
        flow.setHostname("ws001");
        const before = ops().length;
        flow.back();
        compare(flow.stepId, "account");
        compare(ops().length, before, "nothing is sent");
        compare(flow.account.passwordLength, 0);
        compare(flow.account.confirmLength, 0);
        compare(holders(flow.account, pw), []);
        compare(flow.account.name, "ada");
        compare(flow.account.fullName, "Ada Admin");
        verify(!flow.canNext, "the passwords are asked again");
        fill(flow, pw);
        flow.next();
        compare(flow.stepId, "hostname");
        compare(flow.hostname, "ws001", "the computer name typed is kept");
    }

    function test_escape_on_the_computer_name_goes_back_and_empties_the_passwords() {
        const flow = hostnameScreen();
        flow.escapeKey();
        compare(flow.stepId, "account");
        compare(flow.account.passwordLength, 0);
        compare(flow.account.confirmLength, 0);
    }

    function test_every_card_opens_with_no_password_held() {
        const flow = started({ uiLanguage: "fr" });
        tryVerify(() => flow.rows.length > 0);
        fill(flow, pw);
        flow.next();
        tryCompare(flow, "stepId", "keyboard");
        compare(flow.account.passwordLength, 0);
        compare(flow.account.confirmLength, 0);
    }

    function test_the_account_card_is_the_last_one_when_no_computer_name_follows() {
        const flow = accountScreen();
        verify(flow.isLast, "the computer name was applied");
        fill(flow, pw);
        flow.next();
        tryVerify(() => ops().indexOf("create_account") >= 0, 5000, "Finish: the account is made");
    }

    function test_finish_on_the_computer_name_waits_for_the_account_it_makes() {
        const flow = hostnameScreen();
        flow.setHostname("ws001");
        verify(flow.canNext);
        flow.account.clear();
        verify(!flow.canNext, "no password: there is no account to make");
        const before = ops().length;
        flow.next();
        compare(ops().length, before, "nothing is sent");
    }

    function test_a_computer_name_the_engine_refuses_stays_on_its_card_with_the_account_kept() {
        const flow = hostnameScreen();
        flow.setHostname("ws001");
        testCase.engine.applyError = "invalid-value";
        flow.next();
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.error.invalid-value");
        compare(flow.stepId, "hostname");
        compare(ops().indexOf("create_account"), -1, "no account without its computer name");
        compare(flow.account.passwordLength, pw.length, "the password is still there for Finish");
        verify(flow.canRetry);
        const seen = watchHandOff(flow);
        testCase.engine.applyError = null;
        flow.retry();
        tryCompare(flow, "phase", "login");
        compare(sentLines("apply"), [P.applyHostname("ws001"), P.applyHostname("ws001")]);
        compare(seen.handOff, { name: "ada", password: pw });
    }

    function test_a_wrong_state_on_the_computer_name_reloads_with_no_password_kept() {
        const flow = hostnameScreen();
        flow.setHostname("ws001");
        testCase.engine.applyError = "wrong-state";
        testCase.engine.statusOverride = () => testCase.pendingPassword;
        flow.next();
        tryVerify(() => flow.stepId === "account" && flow.account.locked);
        compare(ops().indexOf("create_account"), -1);
        compare(flow.account.passwordLength, 0);
        compare(holders(flow.account, pw), []);
    }

    function test_an_engine_that_fails_on_the_computer_name_gives_up_with_no_password_kept() {
        const flow = hostnameScreen();
        const seen = watchHandOff(flow);
        flow.setHostname("ws001");
        testCase.engine.applyError = "internal";
        flow.next();
        tryCompare(gaveUp, "count", 1);
        compare(ops().indexOf("create_account"), -1);
        compare(flow.account.passwordLength, 0);
        compare(holders(flow.account, pw), []);
        compare(seen.count, 0);
    }

    /** The account's card after the time zone's (the zone `UTC` applied), so that Back has somewhere to go. */
    function accountAfterZone() {
        testCase.engine.applied = ["language", "keyboard"];
        const flow = started();
        compare(flow.stepId, "timezone");
        tryVerify(() => flow.rows.length === 5);
        flow.select("UTC");
        flow.next();
        tryCompare(flow, "stepId", "account");
        return flow;
    }

    function test_back_clears_both_passwords_and_the_names_stay() {
        const flow = accountAfterZone();
        flow.account.setName("zed");
        flow.account.setFullName("Zed Z");
        fill(flow, pw);
        flow.account.setReveal(true);
        flow.back();
        compare(flow.stepId, "timezone");
        compare(flow.account.passwordLength, 0);
        compare(flow.account.confirmLength, 0);
        verify(!flow.account.reveal, "hidden again");
        compare(holders(flow.account, pw), []);
        flow.next();
        tryCompare(flow, "stepId", "account");
        compare(flow.account.name, "zed");
        compare(flow.account.fullName, "Zed Z");
        compare(flow.account.passwordLength, 0);
    }

    function test_the_user_name_proposed_is_on_the_screen_before_anything_is_sent() {
        testCase.engine.prefill = { full_name: "Émilie Martin" };
        const flow = accountAfterZone();
        compare(flow.account.name, "emilie", "the install's name proposes the user name");
        flow.account.setName("");
        flow.account.setFullName("Paul");
        compare(flow.account.name, "", "emptied by hand, it stays empty on the screen");
        fill(flow, pw);
        verify(!flow.canNext, "Next waits for a user name");
        const before = ops().length;
        flow.next();
        compare(ops().length, before, "and sends nothing");
        flow.back();
        compare(flow.stepId, "timezone");
        flow.next();
        tryCompare(flow, "stepId", "account");
        compare(flow.account.name, "paul", "coming back by Next, the screen opens on the one proposed");
        compare(ops().slice(before), ["apply", "status"], "the account was not asked for on the way");
        verify(!flow.canNext, "the passwords are asked again: the screen waits with the name shown");
        fill(flow, pw);
        flow.next();
        compare(flow.stepId, "hostname");
        flow.next();
        tryVerify(() => ops().indexOf("create_account") >= 0);
        compare(sentLines("create_account"), [P.createAccount("paul", "Paul")], "the user name shown is the one sent");
    }

    function test_entering_the_step_starts_with_empty_password_fields() {
        const flow = accountScreen();
        let cleared = 0;
        flow.account.cleared.connect(() => cleared++);
        fill(flow, pw);
        flow.account.clear();
        compare(cleared, 1, "the fields are told");
        compare(flow.account.passwordLength, 0);
    }

    function test_nothing_typed_is_taken_while_a_request_is_in_flight_data() {
        return testCase.finishCards;
    }

    function test_nothing_typed_is_taken_while_a_request_is_in_flight(data) {
        const flow = lastCard(data);
        const honest = FakeEngine.respond;
        FakeEngine.respond = (line) => (JSON.parse(line).op === "set_password" ? null : honest(line));
        flow.next();
        tryVerify(() => ops().indexOf("set_password") >= 0);
        flow.account.setPassword("changed-fake-9");
        flow.account.setConfirm("changed-fake-9");
        flow.account.setName("mallory");
        flow.account.setFullName("Mallory");
        compare(flow.account.passwordLength, pw.length, "so the login gets what the engine got");
        compare(flow.account.name, "ada");
        flow.limitScale = 0.001;
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.error.interrupted", 8000);
    }

    function test_a_login_handed_over_by_a_resumed_finish_has_no_password() {
        testCase.engine.statusOverride = () => '{"ok":true,"phase":"account-ready","user":"ada","applied":[]}\n';
        const flow = make();
        const seen = watchHandOff(flow);
        tryCompare(flow, "phase", "login");
        compare(ops(), ["status", "finish"], "the last step is asked at once");
        compare(seen.count, 0, "nothing was typed, so nothing is handed over");
    }

    function test_already_configured_before_the_password_was_set_hands_nothing_over_data() {
        return testCase.finishCards;
    }

    function test_already_configured_before_the_password_was_set_hands_nothing_over(data) {
        testCase.engine.answers.create_account = ['{"ok":false,"error":"already-configured"}\n'];
        const flow = lastCard(data);
        const seen = watchHandOff(flow);
        flow.next();
        tryCompare(flow, "phase", "login");
        compare(seen.count, 0);
        compare(flow.account.passwordLength, 0);
    }

    // -- The disk passphrase --

    /** Obviously fake passphrases: the tests never use a real one. */
    readonly property string np: "fake-disk-pass-1"
    readonly property string oldp: "fake-old-pass-2"

    function passphraseScreen(props) {
        testCase.engine.applied = ["language", "keyboard", "timezone", "hostname"];
        testCase.engine.disk = "needed";
        const flow = started(props);
        compare(flow.stepId, "passphrase");
        return flow;
    }

    /** The passphrase step with the time zone before it, so that Back has somewhere to go. */
    function passphraseAfterZone() {
        testCase.engine.applied = ["language", "keyboard"];
        testCase.engine.disk = "needed";
        const flow = started();
        compare(flow.stepId, "timezone");
        tryVerify(() => flow.rows.length === 5);
        flow.select("UTC");
        flow.next();
        tryCompare(flow, "stepId", "passphrase");
        return flow;
    }

    function typePassphrase(flow, passphrase, confirm, old) {
        flow.passphrase.setPassphrase(passphrase);
        flow.passphrase.setConfirm(confirm === undefined ? passphrase : confirm);
        if (old !== undefined) flow.passphrase.setOld(old);
    }

    function nothingKept(flow) {
        compare(flow.passphrase.passphraseLength, 0);
        compare(flow.passphrase.confirmLength, 0);
        compare(flow.passphrase.oldLength, 0);
        for (const secret of [testCase.np, testCase.oldp]) {
            compare(holders(flow, secret), [], secret);
            compare(holders(flow.passphrase, secret), [], secret);
        }
    }

    function test_the_passphrase_step_has_a_screen_and_comes_before_the_account_when_the_disk_needs_it() {
        const flow = passphraseScreen();
        compare(flow.steps.map((s) => s.id), ["passphrase", "account"]);
        compare(flow.stepState, "ask");
        verify(!flow.placeholder, "it has its own screen");
        verify(!flow.canNext, "no passphrase yet");
        verify(!flow.passphrase.oldAsked);
    }

    function test_a_disk_that_needs_no_passphrase_has_no_such_step() {
        testCase.engine.applied = ["language", "keyboard", "timezone", "hostname"];
        testCase.engine.disk = "not-needed";
        const flow = started();
        compare(flow.stepId, "account");
        compare(flow.steps.map((s) => s.id), ["account"]);
    }

    function test_the_passphrase_is_checked_and_must_match_before_next_may_send() {
        const flow = passphraseScreen();
        typePassphrase(flow, "short");
        compare(flow.passphrase.errorKey, "shell.ui.greeter.wizard.passphrase.error.too-short");
        verify(!flow.canNext);
        typePassphrase(flow, testCase.np, "other");
        compare(flow.passphrase.errorKey, L.PASSPHRASE_MISMATCH_KEY);
        verify(!flow.canNext);
        typePassphrase(flow, testCase.np);
        compare(flow.passphrase.errorKey, "");
        verify(flow.canNext);
        verify(flow.passphrase.errorKey.indexOf(testCase.np) < 0, "a key never holds a value");
    }

    function test_next_sends_the_new_passphrase_alone_then_goes_on_with_nothing_kept() {
        const flow = passphraseScreen();
        typePassphrase(flow, testCase.np);
        flow.next();
        verify(flow.working);
        compare(flow.workingOp, "change_passphrase");
        // The request kept for a retry holds no secret, and the passphrase is in one place.
        compare(JSON.stringify(flow._last).indexOf(testCase.np), -1);
        compare(holders(flow, testCase.np), ["passphrase"]);
        compare(holders(flow.passphrase, testCase.np).sort(), ["_confirm", "_passphrase"]);
        tryCompare(flow, "stepId", "account");
        compare(sentLines("change_passphrase"), [P.changePassphrase(testCase.np)]);
        verify(JSON.parse(sentLines("change_passphrase")[0]).old === undefined, "no old key: the install's is tried");
        compare(ops(), ["status", "change_passphrase", "status"]);
        nothingKept(flow);
        compare(flow._last, null);
        compare(gaveUp.count, 0);
    }

    function test_the_request_has_the_passphrase_deadline_and_the_wait_names_it() {
        const flow = passphraseScreen();
        typePassphrase(flow, testCase.np);
        FakeEngine.respond = () => null;
        flow.next();
        compare(flow.workingOp, "change_passphrase");
        compare(flow.workingStep, "");
        // The passphrase limit * 0.04 is far past the 600 ms a catalogue gets: nothing has given up yet.
        wait(900);
        compare(gaveUp.count, 0, "held to its own limit");
        verify(flow.working);
    }

    function test_nothing_typed_is_taken_while_the_passphrase_is_in_flight() {
        const flow = passphraseScreen();
        typePassphrase(flow, testCase.np);
        FakeEngine.respond = () => null;
        flow.next();
        flow.passphrase.setPassphrase("changed-fake-9");
        flow.passphrase.setConfirm("changed-fake-9");
        flow.passphrase.setOld("changed-fake-9");
        compare(flow.passphrase.passphraseLength, testCase.np.length);
        compare(flow.passphrase.confirmLength, testCase.np.length);
        compare(flow.passphrase.oldLength, 0);
        verify(!flow.canNext && !flow.canBack);
    }

    function test_a_wrong_old_key_asks_for_the_old_one_and_empties_every_field() {
        testCase.engine.answers.change_passphrase = ['{"ok":false,"error":"wrong-passphrase"}\n', '{"ok":true}\n'];
        const flow = passphraseScreen();
        typePassphrase(flow, testCase.np);
        flow.passphrase.setReveal(true);
        let cleared = 0;
        flow.passphrase.cleared.connect(() => cleared++);
        flow.next();
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.error.wrong-passphrase");
        verify(flow.passphrase.oldAsked, "the old field is shown");
        verify(!flow.passphrase.changedBefore, "the engine changed nothing: the old key was checked first");
        compare(cleared, 1, "the fields are told");
        verify(!flow.passphrase.reveal, "hidden again");
        compare(flow.stepId, "passphrase");
        verify(!flow.canRetry, "nothing to send again");
        verify(!flow.canNext, "the old passphrase and a new one first");
        compare(flow._last, null);
        nothingKept(flow);
        // The old one comes with the new one; an old equal to the new one is refused before it is sent.
        typePassphrase(flow, testCase.np, testCase.np, testCase.np);
        compare(flow.passphrase.errorKey, L.PASSPHRASE_SAME_KEY);
        verify(!flow.canNext);
        flow.passphrase.setOld(testCase.oldp);
        verify(flow.canNext);
        flow.next();
        tryCompare(flow, "stepId", "account");
        compare(sentLines("change_passphrase"),
                [P.changePassphrase(testCase.np), P.changePassphrase(testCase.np, testCase.oldp)]);
        compare(JSON.parse(sentLines("change_passphrase")[1]).old, testCase.oldp);
        nothingKept(flow);
        compare(gaveUp.count, 0);
    }

    function test_a_second_wrong_old_key_keeps_the_old_field_and_empties_the_fields_again() {
        testCase.engine.answers.change_passphrase = ['{"ok":false,"error":"wrong-passphrase"}\n'];
        const flow = passphraseScreen();
        typePassphrase(flow, testCase.np);
        flow.next();
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.error.wrong-passphrase");
        typePassphrase(flow, testCase.np, testCase.np, testCase.oldp);
        flow.next();
        tryVerify(() => sentLines("change_passphrase").length === 2 && !flow.working);
        verify(flow.passphrase.oldAsked);
        compare(flow.errorKey, "shell.ui.greeter.wizard.error.wrong-passphrase");
        nothingKept(flow);
    }

    function test_a_disk_with_no_free_keyslot_stays_with_its_error_and_empties_the_fields() {
        testCase.engine.answers.change_passphrase = ['{"ok":false,"error":"no-keyslot"}\n'];
        const flow = passphraseScreen();
        typePassphrase(flow, testCase.np);
        flow.next();
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.error.no-keyslot");
        compare(flow.stepId, "passphrase");
        verify(!flow.passphrase.oldAsked, "another passphrase would not help");
        verify(!flow.canRetry);
        compare(flow._last, null);
        nothingKept(flow);
        compare(gaveUp.count, 0);
    }

    function test_a_refused_value_stays_and_empties_the_fields() {
        testCase.engine.answers.change_passphrase = ['{"ok":false,"error":"invalid-value"}\n'];
        const flow = passphraseScreen();
        typePassphrase(flow, testCase.np);
        flow.next();
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.error.invalid-value");
        compare(flow.stepId, "passphrase");
        verify(!flow.passphrase.oldAsked);
        compare(flow._last, null);
        nothingKept(flow);
    }

    function test_an_internal_error_holds_the_fields_and_retry_sends_the_same_passphrase() {
        testCase.engine.answers.change_passphrase = ['{"ok":false,"error":"internal"}\n', '{"ok":true}\n'];
        const flow = passphraseScreen();
        typePassphrase(flow, testCase.np);
        flow.next();
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.passphrase.partial");
        compare(gaveUp.count, 0, "not the end: the same call finishes the change");
        compare(flow.stepId, "passphrase");
        verify(flow.canRetry);
        verify(!flow.working);
        verify(flow.passphrase.held);
        compare(flow.passphrase.passphraseLength, testCase.np.length, "what was typed is still there");
        compare(JSON.stringify(flow._last).indexOf(testCase.np), -1, "and the retry holds none");
        // Only the same passphrase finishes a change that ran part way: nothing else is taken.
        typePassphrase(flow, "another-fake-7", "another-fake-7", testCase.oldp);
        compare(flow.passphrase.passphraseLength, testCase.np.length);
        compare(flow.passphrase.oldLength, 0);
        flow.retry();
        tryCompare(flow, "stepId", "account");
        compare(sentLines("change_passphrase"), [P.changePassphrase(testCase.np), P.changePassphrase(testCase.np)]);
        nothingKept(flow);
        verify(!flow.passphrase.held);
    }

    function test_leaving_a_held_step_empties_it_and_a_refusal_after_a_change_asks_for_the_chosen_one() {
        testCase.engine.answers.change_passphrase = ['{"ok":false,"error":"internal"}\n',
                                                     '{"ok":false,"error":"wrong-passphrase"}\n'];
        const flow = passphraseAfterZone();
        typePassphrase(flow, testCase.np);
        flow.next();
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.passphrase.partial");
        flow.back();
        compare(flow.stepId, "timezone");
        nothingKept(flow);
        verify(!flow.passphrase.held);
        flow.next();
        tryCompare(flow, "stepId", "passphrase");
        typePassphrase(flow, testCase.np);
        compare(flow.passphrase.passphraseLength, testCase.np.length, "typing is taken again");
        verify(flow.passphrase.changedBefore);
        // Another passphrase: the old one is never asked after a change that may have run, the one chosen then is.
        flow.next();
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.passphrase.retypeChosen");
        verify(!flow.passphrase.oldAsked, "an old one would leave the installer's temporary key on a disk");
        verify(!flow.canRetry);
        nothingKept(flow);
    }

    function test_a_busy_engine_gets_the_same_passphrase_line_again() {
        testCase.engine.answers.change_passphrase = ['{"ok":false,"error":"busy"}\n', '{"ok":true}\n'];
        const flow = passphraseScreen();
        typePassphrase(flow, testCase.np);
        flow.next();
        tryCompare(flow, "stepId", "account");
        compare(sentLines("change_passphrase"), [P.changePassphrase(testCase.np), P.changePassphrase(testCase.np)]);
    }

    function test_a_silent_engine_is_asked_where_it_is_and_the_step_comes_back_held_with_a_retry() {
        const flow = passphraseScreen();
        const honest = FakeEngine.respond;
        let silent = true;
        FakeEngine.respond = (line) => (JSON.parse(line).op === "change_passphrase" && silent ? null : honest(line));
        typePassphrase(flow, testCase.np);
        flow.limitScale = 0.001;
        flow.next();
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.passphrase.interrupted", 8000);
        compare(gaveUp.count, 0);
        compare(ops().slice(-2), ["change_passphrase", "status"]);
        compare(flow.stepId, "passphrase");
        // The disk still needs it: the change may have run part way, and only the same request finishes it.
        verify(flow.passphrase.held);
        verify(flow.passphrase.changedBefore);
        compare(flow.passphrase.passphraseLength, testCase.np.length);
        verify(flow.canRetry);
        compare(JSON.stringify(flow._last).indexOf(testCase.np), -1, "the retry holds no passphrase");
        typePassphrase(flow, "another-fake-7");
        compare(flow.passphrase.passphraseLength, testCase.np.length, "nothing else is taken");
        silent = false;
        flow.retry();
        tryCompare(flow, "stepId", "account");
        compare(sentLines("change_passphrase"), [P.changePassphrase(testCase.np), P.changePassphrase(testCase.np)]);
        nothingKept(flow);
    }

    function test_an_interruption_the_engine_recorded_goes_on_with_no_notice_on_the_next_screen() {
        const flow = passphraseScreen();
        const honest = FakeEngine.respond;
        FakeEngine.respond = (line) => {
            if (JSON.parse(line).op !== "change_passphrase") return honest(line);
            // The engine did the change, and the reply never came.
            testCase.engine.applied = testCase.engine.applied.concat(["passphrase"]);
            testCase.engine.disk = "not-needed";
            return null;
        };
        typePassphrase(flow, testCase.np);
        flow.limitScale = 0.001;
        flow.next();
        tryCompare(flow, "stepId", "account", 8000);
        compare(flow.errorKey, "", "the passphrase's notice is for the passphrase's screen");
        compare(gaveUp.count, 0);
        nothingKept(flow);
    }

    /** The engine runs the change and its reply is lost; `status` is answered `busy` while `busy()` is true. */
    function loseTheReply(busy) {
        const honest = FakeEngine.respond;
        FakeEngine.respond = (line) => {
            const op = JSON.parse(line).op;
            if (op === "change_passphrase") {
                testCase.engine.applied = testCase.engine.applied.concat(["passphrase"]);
                testCase.engine.disk = "not-needed";
                return null;
            }
            if (op === "status" && busy()) return '{"ok":false,"error":"busy"}\n';
            return honest(line);
        };
    }

    function test_a_busy_engine_after_a_lost_reply_is_waited_out_while_the_call_may_run() {
        const flow = passphraseScreen();
        let busy = true;
        loseTheReply(() => busy);
        typePassphrase(flow, testCase.np);
        flow.limitScale = 0.002;
        flow.next();
        tryVerify(() => ops().filter((op) => op === "status").length >= 4, 8000);
        verify(flow.working, "the wizard waits");
        verify(flow.resuming, "for a call that may still run");
        compare(flow.passphrase.passphraseLength, testCase.np.length, "held meanwhile");
        compare(gaveUp.count, 0);
        busy = false;
        tryCompare(flow, "stepId", "account", 8000);
        verify(!flow.resuming);
        compare(gaveUp.count, 0);
        verify(flow.passphrase.changedBefore);
        nothingKept(flow);
    }

    function test_a_busy_engine_past_the_lost_calls_limit_is_given_up_as_usual() {
        const flow = passphraseScreen();
        loseTheReply(() => true);
        typePassphrase(flow, testCase.np);
        flow.limitScale = 0.0005;
        flow.next();
        tryCompare(gaveUp, "count", 1, 8000);
        compare(flow.phase, "giveup");
        nothingKept(flow);
    }

    function test_an_engine_that_went_away_during_the_passphrase_is_asked_once_and_then_given_up() {
        const flow = passphraseScreen();
        const honest = FakeEngine.respond;
        FakeEngine.respond = (line) => {
            if (JSON.parse(line).op === "change_passphrase") {
                FakeEngine.listenPath = "/gone.sock";
                return { close: true };
            }
            return honest(line);
        };
        typePassphrase(flow, testCase.np);
        flow.next();
        tryCompare(gaveUp, "count", 1, 8000);
        compare(ops().filter((op) => op === "status").length, 1, "one connection for status, which got no answer");
        nothingKept(flow);
    }

    function test_the_engine_failing_in_another_way_gives_up_with_nothing_kept() {
        testCase.engine.answers.change_passphrase = ['{"ok":false,"error":"invalid-request"}\n'];
        const flow = passphraseScreen();
        typePassphrase(flow, testCase.np);
        flow.next();
        tryCompare(gaveUp, "count", 1);
        compare(flow.phase, "giveup");
        nothingKept(flow);
    }

    function test_a_wrong_state_reloads_the_status_and_empties_the_fields() {
        testCase.engine.answers.change_passphrase = ['{"ok":false,"error":"wrong-state"}\n'];
        testCase.engine.statusOverride = (n) => (n === 1 ? testCase.status({ disk: "needed" })
            : '{"ok":true,"phase":"pending-password","user":"ada","applied":[]}\n');
        testCase.engine.applied = ["language", "keyboard", "timezone", "hostname"];
        const flow = started();
        typePassphrase(flow, testCase.np);
        flow.next();
        tryVerify(() => flow.stepId === "account" && flow.account.locked);
        nothingKept(flow);
    }

    // -- The passphrase step has no way out but a successful change --

    /**
     * What the flow lets a screen call: its own actions, without the signals, the property change signals, the
     * three decorating functions the greeter sets, the compositor's answer (`keyboardRetargeted`: the greeter's, never a
     * screen's), and what starts with an underscore (the flow's own).
     */
    function actionsOf(flow) {
        const own = ["languageNames", "layoutName", "variantName", "giveUp", "loginReady", "restartNeeded",
                     "keyboardRetarget", "keyboardRetargeted"];
        const names = [];
        for (const key in flow) {
            if (typeof flow[key] !== "function" || key[0] === "_" || /Changed$/.test(key) || own.indexOf(key) >= 0)
                continue;
            names.push(key);
        }
        return names.sort();
    }

    /** What each action is called with when the tests try them all. */
    readonly property var actionArguments: ({ select: ["UTC"], moveSelection: [1], setQuery: ["x"],
                                              setHostname: ["ws001"], setTestText: ["x"] })

    function test_the_flow_has_no_way_to_keep_the_temporary_passphrase() {
        const flow = started();
        verify(flow.keepTemporary === undefined, "the option is gone");
        for (const name of actionsOf(flow)) verify(!/keep|skip/i.test(name), name);
    }

    function test_the_flow_offers_a_closed_list_of_actions() {
        // A new action is a new way to leave a step: it has to be added here, and tried below, on purpose.
        const flow = started();
        compare(actionsOf(flow), ["back", "escapeKey", "finish", "moveSelection", "next", "retry", "select",
                                  "setHostname", "setQuery", "setTestText", "takeHandOff"]);
    }

    /** Every action of the flow tried on the step shown: it stays, and nothing but the first `status` was sent. */
    function tryEveryAction(flow, label) {
        const sentBefore = ops().length;
        for (const name of actionsOf(flow)) {
            flow[name].apply(flow, testCase.actionArguments[name] || []);
            compare(flow.stepId, "passphrase", label + ": " + name);
            compare(flow.phase, "wizard", label + ": " + name);
            compare(ops().length, sentBefore, label + ": " + name + " sent nothing");
        }
    }

    function test_no_action_of_the_flow_leaves_the_passphrase_step_before_a_change() {
        // First in the route, so that Back has nowhere to go: every action is tried, none goes on.
        const flow = passphraseScreen();
        compare(flow.stepNumber, 1);
        tryEveryAction(flow, "nothing typed");
        typePassphrase(flow, "short");
        tryEveryAction(flow, "too short");
        typePassphrase(flow, testCase.np, "other");
        tryEveryAction(flow, "the two differ");
        typePassphrase(flow, "", "");
        flow.passphrase.setOld(testCase.oldp);
        tryEveryAction(flow, "an old one alone");
        compare(flow.steps.map((s) => s.id + ":" + s.position), ["passphrase:current", "account:todo"]);
    }

    function test_next_is_not_available_on_the_passphrase_until_a_change_went_through() {
        testCase.engine.answers.change_passphrase = ['{"ok":false,"error":"no-keyslot"}\n', '{"ok":true}\n'];
        const flow = passphraseScreen();
        verify(!flow.canNext, "nothing typed");
        flow.next();
        compare(flow.stepId, "passphrase");
        compare(ops(), ["status"], "and nothing sent");
        typePassphrase(flow, testCase.np, "other");
        verify(!flow.canNext, "the two differ");
        typePassphrase(flow, testCase.np);
        verify(flow.canNext, "a good new passphrase, typed twice, may be sent");
        // The engine refuses it: still here, nothing typed, no Next.
        flow.next();
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.error.no-keyslot");
        compare(flow.stepId, "passphrase");
        verify(!flow.canNext, "a refusal opens nothing");
        flow.next();
        compare(ops(), ["status", "change_passphrase"], "nothing is sent for a Next that is not available");
        tryEveryAction(flow, "after a refusal");
        // Typed again and taken: only now the account.
        typePassphrase(flow, testCase.np);
        flow.next();
        tryCompare(flow, "stepId", "account");
        compare(sentLines("change_passphrase"), [P.changePassphrase(testCase.np), P.changePassphrase(testCase.np)]);
    }

    function test_back_empties_the_passphrases_and_forgets_the_old_field() {
        testCase.engine.answers.change_passphrase = ['{"ok":false,"error":"wrong-passphrase"}\n'];
        const flow = passphraseAfterZone();
        typePassphrase(flow, testCase.np);
        flow.next();
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.error.wrong-passphrase");
        typePassphrase(flow, testCase.np, testCase.np, testCase.oldp);
        flow.passphrase.setReveal(true);
        flow.back();
        compare(flow.stepId, "timezone");
        nothingKept(flow);
        verify(!flow.passphrase.reveal);
        verify(!flow.passphrase.oldAsked, "entering a step starts it over");
    }

    function test_a_step_that_is_done_is_kept_by_leaving_the_fields_empty() {
        const flow = passphraseScreen();
        typePassphrase(flow, testCase.np);
        flow.next();
        tryCompare(flow, "stepId", "account");
        flow.back();
        compare(flow.stepId, "passphrase");
        compare(flow.stepState, "done");
        verify(flow.canNext, "nothing typed: the passphrase stays");
        flow.passphrase.setPassphrase("half");
        verify(!flow.canNext, "a half typed new one is not nothing");
        flow.passphrase.clear();
        flow.next();
        compare(flow.stepId, "account");
        compare(sentLines("change_passphrase").length, 1, "nothing was sent for it");
    }

    function test_a_keyboard_applied_after_the_passphrase_brings_the_step_back() {
        testCase.engine.applied = ["language"];
        testCase.engine.disk = "needed";
        const flow = started({ currentLayout: "us" });
        tryVerify(() => flow.rows.length === 3);
        compare(flow.stepId, "keyboard");
        flow.next();
        tryCompare(flow, "stepId", "timezone");
        flow.select("UTC");
        flow.next();
        tryCompare(flow, "stepId", "passphrase");
        typePassphrase(flow, testCase.np);
        flow.next();
        tryCompare(flow, "stepId", "account");
        compare(flow.steps.find((s) => s.id === "passphrase").position, "done");
        // Back to the keyboard and apply it again: the engine drops the passphrase from `applied`.
        flow.back();
        flow.back();
        flow.back();
        compare(flow.stepId, "keyboard");
        flow.next();
        tryCompare(flow, "stepId", "timezone");
        flow.next();
        tryCompare(flow, "stepId", "passphrase");
        compare(flow.stepState, "ask", "asked again");
        verify(!flow.canNext, "the old fields are empty");
        nothingKept(flow);
        verify(flow.passphrase.changedBefore, "the disk took a passphrase: the temporary one may not open it");
        // A refusal now asks for the passphrase chosen then, never for an old one.
        testCase.engine.answers.change_passphrase = ['{"ok":true}\n', '{"ok":false,"error":"wrong-passphrase"}\n'];
        typePassphrase(flow, "another-fake-7");
        flow.next();
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.passphrase.retypeChosen");
        verify(!flow.passphrase.oldAsked);
        nothingKept(flow);
    }

    // -- What was sent is what is kept --

    function test_what_the_engine_applied_is_preselected_whatever_was_typed_meanwhile() {
        testCase.engine.answers.create_account = ['{"ok":false,"error":"name-taken"}\n'];
        const flow = hostnameScreen();
        flow.setHostname("ws001");
        flow.next();
        // Typed while the request is in flight (its reply is still to come), not what was sent.
        flow.setHostname("typed-later");
        tryCompare(flow, "stepId", "account");
        fill(flow, pw);
        flow.next();
        compare(flow.stepId, "hostname");
        compare(flow.hostname, "ws001", "the value the engine applied");
    }

    // -- Finishing --

    function resumedAtFinish(answers) {
        testCase.engine.statusOverride = () => '{"ok":true,"phase":"account-ready","user":"ada","applied":[]}\n';
        if (answers !== undefined) testCase.engine.answers.finish = answers;
        return make();
    }

    function test_finish_is_only_asked_on_the_last_step() {
        const flow = started({ uiLanguage: "fr" });
        tryVerify(() => flow.rows.length > 0);
        flow.finish();
        compare(ops().filter((op) => op === "finish").length, 0);
    }

    function test_a_finish_that_goes_through_ends_the_wizard_and_asks_nothing_more() {
        const flow = resumedAtFinish();
        tryCompare(flow, "phase", "login");
        verify(!flow.active, "the normal login takes over");
        wait(150);
        compare(ops(), ["status", "finish"], "no request after the engine ended");
        compare(lines()[1], P.finish());
        compare(gaveUp.count, 0);
    }

    function test_a_second_finish_while_one_runs_is_not_sent() {
        const honest = FakeEngine.respond;
        FakeEngine.respond = (line) => (JSON.parse(line).op === "finish" ? null : honest(line));
        testCase.engine.statusOverride = () => '{"ok":true,"phase":"account-ready","user":"ada","applied":[]}\n';
        const flow = make();
        tryVerify(() => ops().indexOf("finish") >= 0);
        flow.finish();
        flow.finish();
        wait(100);
        compare(ops().filter((op) => op === "finish").length, 1, "one at a time");
    }

    function test_an_internal_error_from_finish_then_already_configured_is_done() {
        let statuses = 0;
        testCase.engine.statusOverride = () => (++statuses === 1
            ? '{"ok":true,"phase":"account-ready","user":"ada","applied":[]}\n'
            : '{"ok":false,"error":"already-configured"}\n');
        testCase.engine.answers.finish = ['{"ok":false,"error":"internal"}\n'];
        const flow = make();
        tryCompare(flow, "phase", "login");
        compare(ops(), ["status", "finish", "status"]);
        compare(gaveUp.count, 0);
    }

    function test_an_internal_error_from_finish_with_the_account_still_ready_sends_it_once_more() {
        const flow = resumedAtFinish(['{"ok":false,"error":"internal"}\n', '{"ok":true}\n']);
        tryCompare(flow, "phase", "login");
        compare(ops(), ["status", "finish", "status", "finish"]);
        compare(gaveUp.count, 0);
    }

    function test_a_second_failure_of_finish_gives_up() {
        const flow = resumedAtFinish(['{"ok":false,"error":"internal"}\n']);
        tryCompare(gaveUp, "count", 1);
        compare(flow.phase, "giveup");
        compare(ops(), ["status", "finish", "status", "finish", "status"], "one retry, never a third finish");
        wait(100);
        compare(ops().filter((op) => op === "finish").length, 2);
    }

    function test_an_internal_error_from_finish_after_a_typed_password_still_hands_over_once_it_closed() {
        testCase.engine.statusOverride = (n) => (n === 1
            ? testCase.status({ prefill: { name: "ada" } })
            : '{"ok":false,"error":"already-configured"}\n');
        testCase.engine.answers.finish = ['{"ok":false,"error":"internal"}\n'];
        testCase.engine.applied = ["language", "keyboard", "timezone", "hostname"];
        const flow = started();
        const seen = watchHandOff(flow);
        fill(flow, pw);
        flow.next();
        tryCompare(flow, "phase", "login");
        compare(seen.handOff, { name: "ada", password: pw }, "the account and its password are there: done");
    }

    // -- A broken list --

    function test_a_catalogue_the_engine_refuses_says_so_and_retries() {
        let refuse = true;
        const honest = FakeEngine.respond;
        FakeEngine.respond = (line) => (JSON.parse(line).op === "catalog" && refuse
            ? '{"ok":false,"error":"invalid-value"}\n' : honest(line));
        const flow = make({ uiLanguage: "fr" });
        tryCompare(flow, "errorKey", "shell.ui.greeter.wizard.error.invalid-value");
        verify(flow.canRetry);
        verify(!flow.loading, "not waiting any more: failed");
        refuse = false;
        flow.retry();
        tryVerify(() => flow.rows.length > 0);
        compare(flow.errorKey, "");
        compare(flow.selected, "fr_FR.UTF-8");
    }

    function readJson(path) {
        const xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl(path), false);
        xhr.send();
        return JSON.parse(xhr.responseText);
    }

    function readSource(path) {
        const xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl(path), false);
        xhr.send();
        if (!xhr.responseText)
            fail("could not read " + path + " — run through tests/run.sh (QML_XHR_ALLOW_FILE_READ=1)");
        return xhr.responseText;
    }

    function test_every_string_the_wizard_names_exists_in_both_catalogues() {
        const keys = Object.values(S.errorKeys());
        for (const code of ["empty", "too-long", "bad-char", "bad-shape"]) keys.push(L.hostnameErrorKey(code));
        for (const step of ["language", "keyboard", "timezone", "hostname"])
            keys.push("shell.ui.greeter.wizard.applyingStep." + step);
        for (const code of ["too-short", "too-long", "has-nul", "not-listed"]) keys.push(L.passphraseErrorKey(code));
        keys.push(L.PASSPHRASE_MISMATCH_KEY, L.PASSPHRASE_SAME_KEY,
                  "shell.ui.greeter.wizard.working.change_passphrase");
        for (const part of ["title", "hint", "hintDone", "note", "new", "confirm", "reveal", "old", "oldHint",
                            "wait", "interrupted"])
            keys.push("shell.ui.greeter.wizard.passphrase." + part);
        for (const file of ["../locales/en.json", "../locales/fr.json"]) {
            const doc = readJson(file);
            for (const key of keys) {
                let at = doc;
                for (const part of key.split(".")) at = at === undefined ? undefined : at[part];
                verify(typeof at === "string" && at !== "", file + ": " + key);
            }
        }
    }
}

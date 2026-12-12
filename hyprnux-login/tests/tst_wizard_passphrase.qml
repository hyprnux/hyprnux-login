import QtQuick
import QtTest
import "../modules/greeter/wizard"
import "../modules/greeter/wizard/WizardLists.mjs" as L

/**
 * modules/greeter/wizard/WizardPassphrase.qml, the one place the disk passphrases live in the greeter, and the
 * passphrase screen's sources: the new passphrase is checked and compared with its confirmation here (the old
 * one is checked, and may not be the new one) and only error keys leave; nothing typed is taken while a request
 * is in flight, nor while they are held after a change that failed part way; the one request line is built from
 * them as typed, with no old key until the old one is asked; clear() empties all three, hides them, ends the hold
 * and tells the fields, but the old one stays asked until begin(), and a change that ran stays known. The sources
 * hold no console output, draw every string as plain text, give the three fields no clipboard path, share the
 * reveal switch with the account screen and name the passphrases in one holder; the screen has no control that
 * keeps the installer's temporary key (the step ends in a successful change or not at all) and neither
 * catalogue has a string for one; no string of the screen names that key, and its hint and the line over the
 * current passphrase's field are one sentence each. (Every passphrase here is an obviously fake one.)
 */
TestCase {
    id: testCase
    name: "WizardPassphrase"

    readonly property string np: "fake-disk-pass-1"
    readonly property string oldp: "fake-old-pass-2"

    Component {
        id: passphraseComponent
        WizardPassphrase {}
    }

    function make() {
        const state = createTemporaryObject(passphraseComponent, testCase);
        state.begin();
        return state;
    }

    function readSource(path) {
        const xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl(path), false);
        xhr.send();
        if (!xhr.responseText)
            fail("could not read " + path + " — run through tests/run.sh (QML_XHR_ALLOW_FILE_READ=1)");
        return xhr.responseText;
    }

    function code(path) {
        return readSource("../" + path).replace(/\/\*[\s\S]*?\*\//g, "").replace(/^\s*\/\/.*$/gm, "");
    }

    // -- State --

    function test_it_starts_empty_and_asks_no_old_passphrase() {
        const state = make();
        compare(state.passphraseLength, 0);
        compare(state.confirmLength, 0);
        compare(state.oldLength, 0);
        verify(state.empty);
        verify(!state.oldAsked);
        verify(!state.reveal);
        verify(!state.valid);
        compare(state.errorKey, "");
        compare(state.requestLine(), null, "nothing typed, nothing to send");
    }

    function test_the_new_passphrase_is_checked_and_compared_with_its_confirmation() {
        const state = make();
        state.setPassphrase("short");
        compare(state.errorKey, "shell.ui.greeter.wizard.passphrase.error.too-short");
        state.setPassphrase("x".repeat(512));
        compare(state.errorKey, "shell.ui.greeter.wizard.passphrase.error.too-long");
        state.setPassphrase("fake-pass\u0000-123");
        compare(state.errorKey, "shell.ui.greeter.wizard.passphrase.error.has-nul");
        state.setPassphrase(np);
        state.setConfirm("x");
        compare(state.errorKey, L.PASSPHRASE_MISMATCH_KEY);
        verify(!state.valid);
        state.setConfirm(np);
        compare(state.errorKey, "");
        verify(state.valid);
    }

    function test_the_passphrases_are_compared_and_sent_as_typed_with_no_trimming() {
        const state = make();
        const padded = " " + np + " ";
        state.setPassphrase(padded);
        state.setConfirm(np);
        verify(!state.valid, "a space is a character");
        state.setConfirm(padded);
        verify(state.valid);
        compare(state.requestLine(), JSON.stringify({ op: "change_passphrase", new: padded }) + "\n");
    }

    function test_an_old_passphrase_is_only_taken_once_it_is_asked() {
        const state = make();
        state.setPassphrase(np);
        state.setConfirm(np);
        state.setOld(oldp);
        compare(state.requestLine(), JSON.stringify({ op: "change_passphrase", new: np }) + "\n",
                "not asked: not sent, whatever is in the field");
        state.askOld();
        verify(state.oldAsked);
        compare(state.requestLine(), JSON.stringify({ op: "change_passphrase", old: oldp, new: np }) + "\n");
        state.setOld("");
        verify(!state.valid, "asked, so it is needed");
        compare(state.requestLine(), null);
        state.setOld(oldp);
        verify(state.valid);
    }

    function test_the_old_passphrase_has_its_own_rule_and_may_not_be_the_new_one() {
        const state = make();
        state.askOld();
        state.setPassphrase(np);
        state.setConfirm(np);
        state.setOld("short");
        compare(state.errorKey, "", "an old passphrase of any length is possible: it is the engine's to judge");
        verify(state.valid);
        state.setOld("x".repeat(512));
        compare(state.errorKey, "shell.ui.greeter.wizard.passphrase.error.too-long");
        verify(!state.valid);
        state.setOld(np);
        compare(state.errorKey, L.PASSPHRASE_SAME_KEY);
        verify(!state.valid);
        compare(state.requestLine(), null);
    }

    function test_an_error_key_never_holds_a_value() {
        const state = make();
        state.askOld();
        state.setOld(oldp);
        state.setPassphrase(np);
        state.setConfirm("other-fake-pass");
        for (const key of [state.passphraseErrorKey, state.oldErrorKey, state.confirmErrorKey, state.sameErrorKey,
                           state.errorKey])
            verify(key === "" || /^shell\.ui\.greeter\.wizard\.passphrase\.error\.[a-z-]+$/.test(key), key);
        verify(state.errorKey.indexOf(np) < 0 && state.errorKey.indexOf(oldp) < 0);
        compare(L.passphraseErrorKey("something-new"), "shell.ui.greeter.wizard.passphrase.error.invalid");
        compare(L.passphraseErrorKey("toString"), "shell.ui.greeter.wizard.passphrase.error.invalid");
    }

    // -- Frozen --

    function test_nothing_is_taken_while_a_request_is_in_flight() {
        const state = make();
        state.askOld();
        state.setPassphrase(np);
        state.frozen = true;
        state.setPassphrase("changed-fake-9");
        state.setConfirm("changed-fake-9");
        state.setOld("changed-fake-9");
        compare(state.passphraseLength, np.length);
        compare(state.confirmLength, 0);
        compare(state.oldLength, 0);
        state.frozen = false;
        state.setConfirm(np);
        compare(state.confirmLength, np.length);
    }

    function test_held_passphrases_take_nothing_and_send_the_same_line_again() {
        const state = make();
        state.askOld();
        state.setPassphrase(np);
        state.setConfirm(np);
        state.setOld(oldp);
        const line = state.requestLine();
        state.hold();
        verify(state.held);
        state.setPassphrase("changed-fake-9");
        state.setConfirm("changed-fake-9");
        state.setOld("changed-fake-9");
        compare(state.passphraseLength, np.length);
        compare(state.confirmLength, np.length);
        compare(state.oldLength, oldp.length);
        compare(state.requestLine(), line, "the same request, unchanged");
    }

    function test_a_change_that_ran_stays_known_whatever_is_cleared() {
        const state = make();
        verify(!state.changedBefore);
        state.markChanged();
        state.clear();
        verify(state.changedBefore);
        state.begin();
        verify(state.changedBefore, "the disk took it: the installer's temporary key may no longer open it");
    }

    // -- Clearing --

    function test_clear_empties_all_three_hides_them_tells_the_fields_and_keeps_the_old_one_asked() {
        const state = make();
        let cleared = 0;
        state.cleared.connect(() => cleared++);
        state.askOld();
        state.setPassphrase(np);
        state.setConfirm(np);
        state.setOld(oldp);
        state.setReveal(true);
        state.hold();
        state.clear();
        compare(cleared, 1);
        verify(state.empty);
        verify(!state.reveal);
        verify(!state.held, "the hold ends with what it held");
        state.setPassphrase(np);
        compare(state.passphraseLength, np.length, "typing is taken again");
        verify(state.oldAsked, "the engine said the install's passphrase does not open the disk: still true");
        compare(state.requestLine(), null);
    }

    function test_beginning_the_screen_clears_whatever_was_typed_and_forgets_the_old_one() {
        const state = make();
        let cleared = 0;
        state.cleared.connect(() => cleared++);
        state.askOld();
        state.setPassphrase(np);
        state.setOld(oldp);
        state.begin();
        compare(cleared, 1);
        verify(state.empty);
        verify(!state.oldAsked);
    }

    function test_the_passphrases_live_in_three_properties_and_nowhere_else() {
        const state = make();
        state.askOld();
        state.setPassphrase(np);
        state.setConfirm("different-fake-0");
        state.setOld(oldp);
        const held = (secret) => {
            const found = [];
            for (const key in state) {
                const value = state[key];
                if (typeof value === "string" && value.indexOf(secret) >= 0) found.push(key);
            }
            return found;
        };
        compare(held(np), ["_passphrase"]);
        compare(held("different-fake-0"), ["_confirm"]);
        compare(held(oldp), ["_old"]);
    }

    // -- The sources --

    readonly property var sources: ["modules/greeter/wizard/WizardPassphrase.qml",
                                    "modules/greeter/GreeterWizardPassphrase.qml"]

    function test_no_source_of_the_passphrase_writes_to_the_console() {
        for (const path of testCase.sources.concat(["modules/greeter/wizard/WizardFlow.qml",
                                                    "modules/greeter/wizard/WizardLists.mjs",
                                                    "modules/greeter/wizard/WizardSteps.mjs"]))
            verify(!/console\.|\bprint\(/.test(code(path)), path + " must not write to the console");
    }

    function test_every_text_of_the_passphrase_screen_is_plain_text() {
        const source = code("modules/greeter/GreeterWizardPassphrase.qml");
        const texts = source.match(/^\s*Text \{/gm) || [];
        const plain = source.match(/textFormat: Text\.PlainText/g) || [];
        verify(texts.length > 0);
        compare(plain.length, texts.length, "every Text is plain text");
    }

    function test_the_three_fields_have_no_clipboard_path_and_echo_off_until_revealed() {
        const screen = readSource("../modules/greeter/GreeterWizardPassphrase.qml");
        const fields = screen.split(/\n\s*AuthField \{/).slice(1);
        compare(fields.length, 3);
        for (const field of fields) {
            const block = field.slice(0, field.indexOf("\n            onAccepted"));
            verify(/clipboard: false/.test(block), "a passphrase field has no clipboard");
            verify(/secret: root\._state === null \|\| !root\._state\.reveal/.test(block), "echo off until revealed");
            verify(/maxLength: 511/.test(block));
        }
    }

    function test_both_secret_screens_share_one_reveal_switch() {
        const toggle = code("modules/greeter/GreeterRevealToggle.qml");
        verify(/signal toggled\(\)/.test(toggle));
        verify(!/\.reveal\b|setReveal/.test(toggle), "it asks, the owner of the fields decides");
        const screens = ["modules/greeter/GreeterWizardPassphrase.qml", "modules/greeter/GreeterWizardAccount.qml"];
        for (const path of screens) {
            const screen = code(path);
            compare((screen.match(/GreeterRevealToggle \{/g) || []).length, 1, path);
            verify(!/Accessible\.CheckBox|TapHandler/.test(screen), path + " draws no switch of its own");
        }
        verify(readSource("../greeter.files").indexOf("modules/greeter/GreeterRevealToggle.qml") >= 0);
    }

    function test_the_screen_never_names_a_value_and_the_placeholder_is_gone() {
        const screen = code("modules/greeter/GreeterWizardPassphrase.qml");
        verify(!/\.(_passphrase|_confirm|_old)\b/.test(screen), "it reads keys, never the holder's strings");
        const files = readSource("../greeter.files");
        verify(files.indexOf("GreeterWizardPlaceholder") < 0);
        verify(files.indexOf("modules/greeter/wizard/WizardPassphrase.qml") >= 0);
        verify(files.indexOf("modules/greeter/GreeterWizardPassphrase.qml") >= 0);
    }

    function test_only_the_passphrase_holder_names_the_passphrases() {
        // The flow and the screens go through setPassphrase/setConfirm/setOld and requestLine, never a typed value.
        for (const path of ["modules/greeter/wizard/WizardFlow.qml", "modules/greeter/GreeterWizard.qml",
                            "modules/greeter/GreeterWizardBody.qml"])
            verify(!/\bpassphrase\._(passphrase|confirm|old)\b/.test(code(path)), path);
        const flow = code("modules/greeter/wizard/WizardFlow.qml");
        verify(!/Protocol\.changePassphrase/.test(flow), "the flow builds no passphrase request itself");
        verify(/build: \(\) => root\.passphrase\.requestLine\(\)/.test(flow), "built when sent, so a retry holds none");
        verify(!/\bpassphrase\b\s*:\s*"/.test(flow), "the flow carries no passphrase string");
    }

    function test_the_passphrase_screen_has_no_control_that_keeps_the_temporary_passphrase() {
        // The screen draws fields, a reveal switch and two lines of text; the way on is the wizard's Next, and Next
        // needs a successful change. It calls nothing on the flow and has no chip, button or click of its own.
        const screen = code("modules/greeter/GreeterWizardPassphrase.qml");
        verify(!/keep/i.test(screen), "nothing in the screen is about keeping the installer's temporary key");
        verify(!/\bAuthChip\b|\bGreeterButton\b|\bGreeterRoundButton\b|\bonClicked\b|\bTapHandler\b|\bMouseArea\b/.test(screen),
               "no chip, button or click handler");
        verify(!/\broot\.flow\.\w+\(/.test(screen), "it asks the flow for nothing");
        verify(!/\.skip|skip[A-Z(]/i.test(screen), "no skip either");
        // What each of its children is: three fields and the reveal switch, nothing else to press.
        compare((screen.match(/^\s*AuthField \{/gm) || []).length, 3);
        compare((screen.match(/GreeterRevealToggle \{/g) || []).length, 1);
    }

    function test_the_flow_has_no_keep_option_in_its_code() {
        const flow = code("modules/greeter/wizard/WizardFlow.qml");
        verify(!/keepTemporary|\bkeep\b|_canKeep|passphrase\.keep/.test(flow), "no keepTemporary() and no keep string");
    }

    function test_neither_catalogue_has_a_string_for_keeping_the_temporary_passphrase() {
        // Every key of the wizard section, however deep: none is named keep... (the strings of the screen's button
        // and of its warning).
        const found = (node, path) => {
            const names = [];
            for (const key of Object.keys(node)) {
                if (/^keep/i.test(key)) names.push(path + "." + key);
                if (typeof node[key] === "object" && node[key] !== null) names.push(...found(node[key], path + "." + key));
            }
            return names;
        };
        for (const file of ["../locales/en.json", "../locales/fr.json"]) {
            const wizard = JSON.parse(readSource(file)).shell.ui.greeter.wizard;
            compare(wizard.passphrase.keep, undefined, file + ": passphrase.keep");
            compare(wizard.passphrase.keepWarning, undefined, file + ": passphrase.keepWarning");
            compare(found(wizard, "wizard"), [], file);
        }
    }

    /** The key of every string the passphrase screen shows: its own, its working line and its errors. */
    function screenKeys() {
        const keys = ["shell.ui.greeter.wizard.working.change_passphrase", L.PASSPHRASE_MISMATCH_KEY,
                      L.PASSPHRASE_SAME_KEY, "shell.ui.greeter.wizard.error.wrong-passphrase",
                      "shell.ui.greeter.wizard.error.no-keyslot"];
        for (const part of ["title", "hint", "hintDone", "note", "safePlace", "new", "confirm", "reveal", "old",
                            "oldHint", "retypeChosen", "wait", "interrupted", "partial"])
            keys.push("shell.ui.greeter.wizard.passphrase." + part);
        for (const c of ["too-short", "too-long", "has-nul", "not-listed"]) keys.push(L.passphraseErrorKey(c));
        return keys;
    }

    /** The string at a dotted key of a catalogue, or undefined. */
    function stringAt(doc, key) {
        let at = doc;
        for (const part of key.split(".")) at = at === undefined ? undefined : at[part];
        return at;
    }

    function test_every_passphrase_string_exists_in_both_catalogues() {
        for (const file of ["../locales/en.json", "../locales/fr.json"]) {
            const doc = JSON.parse(readSource(file));
            for (const key of screenKeys()) {
                const at = stringAt(doc, key);
                verify(typeof at === "string" && at !== "", file + ": " + key);
            }
            verify(doc.shell.ui.greeter.wizard.passphrase.soon === undefined, "the stand-in's string is gone");
        }
    }

    function test_the_screen_says_nothing_of_the_installs_temporary_key() {
        // The screen asks for a passphrase, with a title and one short sentence: the temporary key the install left
        // is the engine's business. The line over the current passphrase's field is one sentence too.
        for (const file of ["../locales/en.json", "../locales/fr.json"]) {
            const doc = JSON.parse(readSource(file));
            for (const key of screenKeys())
                verify(!/temporar|temporair/i.test(stringAt(doc, key)), file + ": " + key + " names no temporary key");
            for (const part of ["hint", "oldHint"]) {
                const line = doc.shell.ui.greeter.wizard.passphrase[part];
                verify(/^[^.!?]+[.!?]$/.test(line), file + ": " + part + " is one sentence: " + line);
            }
        }
    }
}

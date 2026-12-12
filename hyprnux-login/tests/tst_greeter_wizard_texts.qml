import QtQuick
import QtTest
import "stubs/greeterwizard/services"
import "stubs/greeterwizard/modules/greeter"

/**
 * The first-boot wizard's texts as the catalogues write them (locales/en.json and locales/fr.json, read from there):
 * the real modules/greeter/GreeterWizard.qml and GreeterWizardPassphrase.qml (symlinks in tests/stubs/greeterwizard,
 * beside stand-ins of their parts and of Appearance, whose I18n reads the catalogue the test gives it).
 *
 * On every step the panel asks, the line about the step is one line and the panel has the same height: what the
 * step says beyond that line is in its body, whose height is the same on every step (GreeterWizardBody). The disk
 * passphrase screen's note (when it is asked) sits under its fields and its safe-place callout under the error line,
 * both counted in the screen's height with every part shown and shown in every state of the step, the one already
 * set too; with every part shown it fits in the room the six-row list keeps, so it does not make the panel taller.
 * The lines wrap as the bench's font draws them (`sans-serif`, DM Sans here, the greeter's own); the last word is
 * the screen's. Any QML warning fails a test.
 */
TestCase {
    id: testCase
    name: "GreeterWizardTexts"
    when: windowShown
    visible: true
    width: 800
    height: 1000

    /** The steps with a screen, each asked (not filled in by the install). */
    readonly property var steps: ["language", "keyboard", "timezone", "passphrase", "account", "hostname"]

    Component {
        id: _flow
        QtObject {
            property string phase: "wizard"
            property string stepId: "language"
            property var steps: [{ position: "done" }, { position: "current" }, { position: "todo" }]
            property string errorKey: ""
            property bool canRetry: false
            property bool working: false
            property string workingStep: ""
            property string workingOp: ""
            property bool resuming: false
            property bool canBack: true
            property bool canNext: true
            property bool isLast: false
            property int stepNumber: 2
            property string keyboardPart: "layout"
            property var account: ({ locked: false })
            property string stepState: "ask"
            property bool placeholder: false
            property QtObject passphrase: QtObject {
                property bool oldAsked: false
                property bool held: false
                property bool reveal: false
                property string errorKey: ""
                property string oldErrorKey: ""
                property string sameErrorKey: ""
                property string passphraseErrorKey: ""
                property string confirmErrorKey: ""
                signal cleared()
                function setOld(text) {}
                function setPassphrase(text) {}
                function setConfirm(text) {}
                function setReveal(shown) {}
            }
            function next() {}
            function back() {}
            function retry() {}
        }
    }

    Component {
        id: _wizard
        GreeterWizard {}
    }

    Component {
        id: _passphrase
        GreeterWizardPassphrase {}
    }

    function init() {
        failOnWarning(/./);
    }

    function cleanup() {
        I18n.catalog = null;
    }

    function catalogue(file) {
        const xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl(file), false);
        xhr.send();
        if (!xhr.responseText)
            fail("could not read " + file + " — run through tests/run.sh (QML_XHR_ALLOW_FILE_READ=1)");
        return JSON.parse(xhr.responseText);
    }

    /** The wizard's own string `part` ("passphrase.hint") in the catalogue the I18n stand-in reads. */
    function wizardText(part) {
        const text = I18n.tr("shell.ui.greeter.wizard." + part);
        verify(text !== "shell.ui.greeter.wizard." + part, "the catalogue has " + part);
        return text;
    }

    /** The Text under `item` that draws `text`, or null. */
    function textItem(item, text) {
        for (let i = 0; i < item.children.length; i++) {
            const child = item.children[i];
            if (child.text === text && child.lineCount !== undefined)
                return child;
            const found = textItem(child, text);
            if (found !== null)
                return found;
        }
        return null;
    }

    /** The field of `column` whose placeholder is `placeholder`, or null. */
    function fieldOf(column, placeholder) {
        for (let i = 0; i < column.children.length; i++) {
            if (column.children[i].placeholder === placeholder)
                return column.children[i];
        }
        return null;
    }

    /** The panel's body (the stand-in's `visibleRows` tells it from the panel itself). */
    function bodyOf(item) {
        for (let i = 0; i < item.children.length; i++) {
            const child = item.children[i];
            if (typeof child.focusFirst === "function" && child.visibleRows !== undefined)
                return child;
            const found = bodyOf(child);
            if (found !== null)
                return found;
        }
        return null;
    }

    /** A panel on its first step, laid out, its texts from `file`. */
    function panel(file) {
        I18n.catalog = catalogue(file);
        const flow = createTemporaryObject(_flow, testCase);
        const wizard = createTemporaryObject(_wizard, testCase, { flow: flow });
        verify(wizard !== null, "the wizard is made");
        tryVerify(() => wizard._laidOut, 1000, "laid out once the window has drawn the steps");
        return wizard;
    }

    function test_every_step_says_one_line_and_the_panel_keeps_its_height_data() {
        return [{ tag: "en", file: "../locales/en.json" }, { tag: "fr", file: "../locales/fr.json" }];
    }

    function test_every_step_says_one_line_and_the_panel_keeps_its_height(data) {
        const wizard = panel(data.file);
        const heights = [];
        for (const id of testCase.steps) {
            wizard.flow.stepId = id;
            const hint = wizardText(id + ".hint");
            waitForRendering(wizard);
            const line = textItem(wizard, hint);
            verify(line !== null && line.visible, id + ": its line is shown");
            compare(line.lineCount, 1, id + ": « " + hint + " » is one line at " + line.width + " px");
            heights.push(wizard._targetHeight);
        }
        for (let i = 1; i < heights.length; i++)
            compare(heights[i], heights[0], testCase.steps[i] + ": the panel has the height of " + testCase.steps[0]);
    }

    function test_the_passphrase_notes_are_counted_and_shown_in_every_state_data() {
        return [{ tag: "en", file: "../locales/en.json" }, { tag: "fr", file: "../locales/fr.json" }];
    }

    function test_the_passphrase_notes_are_counted_and_shown_in_every_state(data) {
        // The screen at the body's width in the panel.
        const wizard = panel(data.file);
        const width = bodyOf(wizard).width;
        verify(width > 0);
        const flow = createTemporaryObject(_flow, testCase, { stepId: "passphrase" });
        const screen = createTemporaryObject(_passphrase, testCase, { flow: flow, width: width });
        verify(screen !== null, "the screen is made");
        const note = textItem(screen, wizardText("passphrase.note"));
        verify(note !== null, "the note is drawn");
        const column = note.parent;
        const confirm = fieldOf(column, wizardText("passphrase.confirm"));
        verify(confirm !== null, "the confirmation's field");
        const safePlaceText = textItem(screen, wizardText("passphrase.safePlace"));
        verify(safePlaceText !== null, "the safe-place sentence is drawn");
        const safePlace = safePlaceText.parent;
        compare(safePlace.parent, column, "the safe-place callout is one of the screen's parts");
        const states = [
            { tag: "asked", set: () => {} },
            { tag: "the old one asked too", set: () => { flow.passphrase.oldAsked = true; } },
            { tag: "held for Retry", set: () => { flow.passphrase.held = true; } },
            { tag: "the change running", set: () => { flow.working = true; flow.workingOp = "change_passphrase"; } },
            { tag: "already set", set: () => { flow.stepState = "done"; } },
        ];
        for (const state of states) {
            state.set();
            waitForRendering(screen);
            verify(note.visible, state.tag + ": the note is shown");
            verify(note.y >= confirm.y + confirm.height, state.tag + ": under the fields");
            verify(safePlace.visible && safePlaceText.visible, state.tag + ": the safe-place callout is shown");
            verify(safePlace.y >= note.y + note.height, state.tag + ": the callout under the note");
            verify(safePlaceText.y >= 0 && safePlaceText.y + safePlaceText.height <= safePlace.height + 0.5,
                   state.tag + ": its sentence inside the callout");
            verify(column.implicitHeight <= screen.fullHeight + 0.5, state.tag + ": the screen's parts ("
                   + column.implicitHeight + " px) fit its height (" + screen.fullHeight + " px)");
        }
        fuzzyCompare(column.implicitHeight, screen.fullHeight, 0.5, "every part shown: exactly the screen's height");
        // GreeterWizardList's fullHeight with six rows at textGrowth 1 (a 44 px search field, a gap, six 40 px rows and
        // the frame's insets): what the body keeps on a roomy screen, so the panel does not grow for this screen.
        const listFull = 44 + Appearance.spacingXs + 6 * 40 + 2 * Appearance.spacingXxs;
        verify(screen.fullHeight <= listFull, "the screen (" + screen.fullHeight + " px) fits in the six rows' room ("
               + listFull + " px)");
    }
}

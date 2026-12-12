import QtQuick
import QtTest
import "../modules/greeter"

/**
 * The key that turns the screens back on is not typed on the login screen (the lock's
 * tst_lock_wake_key.qml for the greeter). GreeterContext turns the screens off after `screen.offAfter` and raises
 * `screenAsleep`; the real `modules/greeter/GreeterSleepCatcher.qml` then holds the keyboard, so the first key goes
 * nowhere (not into a field, not to a button, not to the window's Escape shortcut), and the next one is typed. Here it
 * runs beside a stand-in context, a field, a button and a window Escape shortcut, as GreeterCard holds them; how the
 * card and the context wire it is read from their source. What is typed is never printed: the tests count characters.
 */
TestCase {
    id: testCase
    name: "GreeterWakeKey"
    when: windowShown
    visible: true
    width: 400
    height: 300

    function readFile(relativePath) {
        let xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl(relativePath), false);
        xhr.send();
        if (!xhr.responseText) fail("could not read " + relativePath + " — run through tests/run.sh (QML_XHR_ALLOW_FILE_READ=1)");
        return xhr.responseText;
    }

    /** A source without its comments. */
    function code(relativePath) {
        return readFile(relativePath).replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/[^\n]*/g, "");
    }

    Component {
        id: sceneComponent

        FocusScope {
            id: scene
            width: 400
            height: 300
            focus: true

            readonly property alias context: _context
            readonly property alias field: _field
            readonly property alias button: _button
            readonly property alias catcher: _catcher
            property int escapes: 0
            property int submits: 0
            property int presses: 0
            property int wokeCount: 0

            // GreeterContext's part of it.
            QtObject {
                id: _context
                property bool screenAsleep: false
                function screensOn() { _context.screenAsleep = false; }
            }

            TextInput {
                id: _field
                width: 200
                height: 30
                focus: true
                Keys.onReturnPressed: scene.submits++
                Keys.onEnterPressed: scene.submits++
            }

            // A power button, the notice's "I agree": Space or Return presses it.
            Item {
                id: _button
                y: 100
                width: 100
                height: 30
                activeFocusOnTab: true
                Keys.onPressed: event => {
                    if (event.key === Qt.Key_Space || event.key === Qt.Key_Return) {
                        scene.presses++;
                        event.accepted = true;
                    }
                }
            }

            // GreeterCard's Escape.
            Shortcut {
                sequence: "Escape"
                context: Qt.WindowShortcut
                onActivated: scene.escapes++
            }

            GreeterSleepCatcher {
                id: _catcher
                context: _context
                // GreeterCard gives the keyboard back through Qt.callLater(_focusField).
                onWoke: { scene.wokeCount++; _field.forceActiveFocus(); }
            }
        }
    }

    function scene() {
        let s = createTemporaryObject(sceneComponent, testCase);
        verify(s !== null, "create the scene");
        s.field.forceActiveFocus();
        verify(s.field.activeFocus, "the field has the keyboard");
        return s;
    }

    // -- The waking key goes nowhere --

    function test_the_key_that_turns_the_screens_on_is_not_typed() {
        let s = scene();
        s.context.screenAsleep = true;
        verify(s.catcher.activeFocus, "asleep, the catcher holds the keyboard");
        keyClick("a");
        compare(s.field.text.length, 0, "the waking key is not in the field");
        verify(!s.context.screenAsleep, "the screens are on");
        compare(s.wokeCount, 1, "the card is told");
        verify(s.field.activeFocus, "the field has the keyboard back");
        keyClick("b");
        compare(s.field.text.length, 1, "the next key is typed");
    }

    function test_whichever_key_it_is() {
        for (let key of [Qt.Key_Shift, Qt.Key_Control, Qt.Key_Return, Qt.Key_Enter, Qt.Key_Escape, Qt.Key_Tab,
                         Qt.Key_Backtab, Qt.Key_Left, Qt.Key_Space, Qt.Key_F5, Qt.Key_CapsLock, Qt.Key_A, Qt.Key_1]) {
            let s = scene();
            s.context.screenAsleep = true;
            keyClick(key);
            compare(s.field.text.length, 0, "key " + key + ": nothing typed");
            compare(s.submits, 0, "key " + key + ": nothing submitted");
            compare(s.escapes, 0, "key " + key + ": the window's Escape did not fire");
            verify(!s.context.screenAsleep, "key " + key + ": the screens are on");
            verify(s.field.activeFocus, "key " + key + ": the keyboard went back to the field, nowhere else");
            keyClick("b");
            compare(s.field.text.length, 1, "key " + key + ": the next key is typed");
        }
    }

    function test_a_button_that_had_the_keyboard_is_not_pressed() {
        // The notice's "I agree" or a power button, focused when the screens went off: the waking Space or Return
        // presses nothing in the dark.
        let s = scene();
        s.button.forceActiveFocus();
        s.context.screenAsleep = true;
        keyClick(Qt.Key_Space);
        compare(s.presses, 0, "the waking Space pressed nothing");
        s.context.screenAsleep = true;
        keyClick(Qt.Key_Return);
        compare(s.presses, 0, "the waking Return pressed nothing");
    }

    function test_the_window_escape_still_works_awake() {
        let s = scene();
        keyClick(Qt.Key_Escape);
        compare(s.escapes, 1, "awake, Escape backs out");
        s.context.screenAsleep = true;
        keyClick(Qt.Key_Escape);
        compare(s.escapes, 1, "the waking Escape does not");
        keyClick(Qt.Key_Escape);
        compare(s.escapes, 2, "the next one does");
    }

    function test_only_the_first_key_is_dropped_and_none_while_awake() {
        let s = scene();
        keyClick("a");
        compare(s.field.text.length, 1, "awake, every key is typed");
        s.context.screenAsleep = true;
        for (let c of "bcd") keyClick(c);
        compare(s.field.text.length, 3, "one key dropped, the two after it typed");
    }

    // -- What else turns the screens on --

    function test_the_keyboard_taken_by_a_click_or_a_touch_turns_them_on() {
        let s = scene();
        s.context.screenAsleep = true;
        s.button.forceActiveFocus();
        verify(!s.context.screenAsleep, "the keyboard went to a button: the screens are on");
        verify(s.button.activeFocus, "and it stays on that button");
        compare(s.wokeCount, 0, "the card is not asked to move it back");
        keyClick(Qt.Key_Space);
        compare(s.presses, 1, "the next key works");
    }

    function test_a_pointer_that_moves_turns_them_on() {
        let s = scene();
        s.context.screenAsleep = true;
        s.catcher.pointerAt(100, 100);
        verify(s.context.screenAsleep, "the first position heard is no movement");
        s.catcher.pointerAt(100, 100);
        verify(s.context.screenAsleep, "the same position is none either");
        s.catcher.pointerAt(110, 104);
        verify(!s.context.screenAsleep, "a pointer that moved turned them on");
        verify(s.field.activeFocus, "the catcher gave the keyboard back");
        s.context.screenAsleep = true;
        s.catcher.pointerLeft();
        s.catcher.pointerAt(300, 200);
        verify(s.context.screenAsleep, "after the pointer left, its return is a first position");
    }

    // -- The wiring, read from the source --

    function test_the_context_raises_it_when_it_turns_the_screens_off() {
        let context = code("../modules/greeter/GreeterContext.qml");
        verify(/property bool screenAsleep: false/.test(context));
        verify(/if \(!isIdle\) return;\s*root\._dropAhead\(\);\s*root\.screenAsleep = true;\s*HyprlandData\.dispatch\(Commands\.dpmsOffDispatch\(\)\);/.test(context),
               "raised as it turns the screens off; input coming back does not lower it");
        verify(/onEnabledChanged: if \(!enabled\) root\.screensOn\(\)/.test(context), "screens off set to never lowers it");
        verify(/function screensOn\(\) \{\s*root\.screenAsleep = false;\s*\}/.test(context), "screensOn sets the flag, nothing else");
    }

    function test_the_card_holds_it() {
        let card = code("../modules/greeter/GreeterCard.qml");
        verify(/function _focusField\(\) \{\s*if \(_sleepCatcher\.asleep\) \{\s*_sleepCatcher\.hold\(\);\s*return;\s*\}/.test(card),
               "while asleep, the card's refocus keeps the keyboard on the catcher (a fold, a page change, a returning window)");
        verify(/GreeterSleepCatcher \{\s*id: _sleepCatcher\s*context: root\.context\s*onWoke: Qt\.callLater\(root\._focusField\)\s*\}/.test(card));
        verify(/HoverHandler \{\s*onPointChanged: if \(hovered\) _sleepCatcher\.pointerAt\(point\.position\.x, point\.position\.y\)\s*onHoveredChanged: if \(!hovered\) _sleepCatcher\.pointerLeft\(\)\s*\}/.test(card));
        verify(/enabled: root\._locked[\s\S]*?onPressed: if \(root\.context !== null && root\.context\.screenAsleep\) root\.context\.screensOn\(\)/.test(card),
               "a click caught while folded turns the screens on");
    }

    function test_the_catcher_only_drops_a_key() {
        let catcher = code("../modules/greeter/GreeterSleepCatcher.qml");
        let calls = catcher.match(/root\.context\.[A-Za-z_]+/g) || [];
        for (let call of calls)
            verify(call === "root.context.screensOn" || call === "root.context.screenAsleep", "it only reads the flag and lowers it: " + call);
        verify(!/console\.|print\(/.test(catcher), "it logs nothing");
    }
}

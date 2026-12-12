import QtQuick
import QtTest

/**
 * The real AuthField's clipboard switch (the login screen's fields, shared
 * with the lock screen), with keys typed into it: a
 * field with `clipboard: false` takes neither Ctrl+A nor a Shift-movement
 * selection, so the next character is appended, never replacing anything; a
 * field with the clipboard keeps both (the control). Ctrl+C, Ctrl+V and the
 * middle button reach the primary selection or the clipboard, which no test
 * can read here: they stay checked in the source (tests/tst_wizard_account.qml).
 *
 * AuthField imports services that need Quickshell, which qmltestrunner
 * lacks (see tests/run.sh): the test loads its real source from
 * tests/stubs/greeter/components/auth, so `../../services` is
 * tests/stubs/greeter/services (the shipped token values) and the frost
 * surface is a stub that draws nothing.
 */
TestCase {
    id: testCase
    name: "AuthField"
    visible: true
    when: windowShown
    width: 400
    height: 200

    property var _made: []

    function cleanup() {
        for (let item of _made)
            item.destroy();
        _made = [];
    }

    function readSource() {
        const xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl("../components/auth/AuthField.qml"), false);
        xhr.send();
        verify(xhr.responseText.length > 0, "read AuthField.qml");
        return xhr.responseText;
    }

    /** A real, focused AuthField holding "abc" with the cursor at its end. */
    function field(clipboard) {
        const item = Qt.createQmlObject(readSource(), testCase,
            Qt.resolvedUrl("stubs/greeter/components/auth/AuthField.qml"));
        verify(item !== null, "create AuthField");
        item.width = 300;
        item.clipboard = clipboard;
        item.text = "abc";
        _made.push(item);
        item.input.forceActiveFocus();
        verify(item.input.activeFocus, "the input has the focus");
        item.input.cursorPosition = item.input.text.length;
        compare(item.input.selectedText, "");
        return item;
    }

    function test_without_a_clipboard_select_all_selects_nothing() {
        const f = field(false);
        keyClick(Qt.Key_A, Qt.ControlModifier);
        compare(f.input.selectedText, "", "Ctrl+A selected nothing");
        keyClick(Qt.Key_X);
        compare(f.text, "abcx", "the character was appended, nothing was replaced");
    }

    function test_without_a_clipboard_shift_left_selects_nothing() {
        const f = field(false);
        keyClick(Qt.Key_Left, Qt.ShiftModifier);
        compare(f.input.selectedText, "", "Shift+Left selected nothing");
        compare(f.input.cursorPosition, 3, "and the cursor did not move");
        keyClick(Qt.Key_X);
        compare(f.text, "abcx");
    }

    function test_without_a_clipboard_a_bare_shift_still_types_capitals() {
        const f = field(false);
        keyClick("X", Qt.ShiftModifier);
        compare(f.text, "abcX");
    }

    function test_without_a_clipboard_a_plain_movement_still_moves() {
        const f = field(false);
        keyClick(Qt.Key_Left);
        compare(f.input.cursorPosition, 2);
        keyClick(Qt.Key_X);
        compare(f.text, "abxc");
    }

    function test_with_the_clipboard_select_all_selects_the_text() {
        const f = field(true);
        keyClick(Qt.Key_A, Qt.ControlModifier);
        compare(f.input.selectedText, "abc", "Ctrl+A selected everything");
        keyClick(Qt.Key_X);
        compare(f.text, "x", "and the next character replaced it");
    }

    function test_with_the_clipboard_shift_left_extends_a_selection() {
        const f = field(true);
        keyClick(Qt.Key_Left, Qt.ShiftModifier);
        compare(f.input.selectedText, "c", "Shift+Left selected one character");
        keyClick(Qt.Key_X);
        compare(f.text, "abx", "and the next character replaced it");
    }
}

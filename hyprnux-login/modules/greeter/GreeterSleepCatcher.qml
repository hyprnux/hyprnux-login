import QtQuick

/**
 * The login screen's catch of the key that turns the screens back on (like the lock's
 * LockContext.screenAsleep). GreeterContext turns the screens off after `screen.offAfter` and raises
 * `screenAsleep`; this item then takes the card's keyboard, so the key a person presses to turn them on lands here
 * and goes nowhere: not into the name or password field, not on the notice's "I agree", not to a wizard page, not to
 * the window's Escape shortcut. That key lowers the flag and `woke` hands the keyboard back (GreeterCard._focusField);
 * the next key is typed. The keyboard going elsewhere (a click or a touch on a field or a button), a click caught by
 * the card while folded, and a pointer that really moved (`pointerAt`, from the card's HoverHandler) lower it too. It
 * never answers greetd, never submits and never starts a session: it only drops a key.
 */
Item {
    id: root

    /** The shared state: `screenAsleep` and `screensOn()` (GreeterContext, or a stand-in with them). */
    property QtObject context: null

    readonly property bool asleep: root.context !== null && root.context.screenAsleep === true

    /**
     * The screens are on again while the catcher still holds the keyboard (the waking key, a pointer that moved):
     * give it back to what should have it. Not when a click or a touch took it: it stays where it went.
     */
    signal woke()

    width: 0
    height: 0
    activeFocusOnTab: false

    onAsleepChanged: {
        if (root.asleep) root.forceActiveFocus();
        else if (root.activeFocus) root.woke();
    }

    /** Take the keyboard again while asleep (the card's refocus asks it instead of a field's). */
    function hold() {
        root.forceActiveFocus();
    }

    // The window's shortcuts (Escape backs out) are asked first: while it holds the keyboard, none fires.
    Keys.onShortcutOverride: event => { event.accepted = true; }
    // Every key, Return and Tab included: dropped. The first one is the one that turned the screens on.
    Keys.onPressed: event => {
        event.accepted = true;
        if (root.asleep) root.context.screensOn();
    }
    Keys.onReleased: event => { event.accepted = true; }

    // The keyboard went elsewhere while asleep (a click or a touch took it for a field or a button): the screens are on.
    onActiveFocusChanged: if (!root.activeFocus && root.asleep) root.context.screensOn()

    /** Where the pointer last was over the card, once `_pointerSeen`. */
    property point _pointerAt: Qt.point(0, 0)
    property bool _pointerSeen: false

    /**
     * The pointer is over the card at (x, y). The first position heard is no movement (the pointer already there);
     * one that differs from the last turns the screens on.
     */
    function pointerAt(x: real, y: real) {
        let moved = root._pointerSeen && (x !== root._pointerAt.x || y !== root._pointerAt.y);
        root._pointerSeen = true;
        root._pointerAt = Qt.point(x, y);
        if (moved && root.asleep) root.context.screensOn();
    }

    /** The pointer left the card: the next position heard is a first one again. */
    function pointerLeft() {
        root._pointerSeen = false;
    }
}

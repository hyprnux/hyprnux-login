import QtQuick
import QtTest
import "stubs/locksurface/components/auth"
import "stubs/locksurface/modules/greeter"

/**
 * The login screen's avatar row goes down with its entries: the real modules/greeter/GreeterAvatarRow.qml
 * and AuthAvatar, on the stand-ins of tests/stubs/locksurface (both are symlinks to the shipped files there).
 *
 * When the login screen quits, Quickshell 0.3.2 deletes its objects with JavaScript stopped. An entry that is not a
 * QObject child of the row, as a Repeater's are, is not marked as going with it: the ink the row hands it goes first
 * and its bindings run again on no ink, which logs "Unable to assign [undefined]" (the load gate's G1). Here the
 * JavaScript still runs, so the same thing shows as a TypeError. Deleting the item that holds the card (here `_outer`),
 * not the card itself, keeps the entries' bindings live as the quit does.
 *
 * The card's power buttons are made the same way; GreeterCard needs Quickshell, which qmltestrunner lacks
 * (tests/run.sh), so they go down for real in the load gate's G1 only.
 */
TestCase {
    id: testCase
    name: "GreeterTeardown"

    property bool _cardGone: false

    Component {
        id: _outer
        Item {}
    }

    /** What the card holds: its shared ink first, then the row it hands it to, on two accounts and "Other…". */
    Component {
        id: _card
        Item {
            property alias row: _row

            Component.onDestruction: testCase._cardGone = true

            AuthInk { id: _ink }

            GreeterAvatarRow {
                id: _row
                ink: _ink
                context: QtObject {
                    readonly property var users: [{ name: "alice", displayName: "Alice Test" }, { name: "bob", displayName: "Bob Test" }]
                    readonly property int selectedIndex: 0
                    readonly property bool otherMode: false
                    function avatarOf(name) { return ""; }
                }
            }
        }
    }

    function test_the_row_goes_down_without_running_its_entries_again() {
        failOnWarning(/./);
        let outer = _outer.createObject(testCase);
        let card = _card.createObject(outer);
        let entries = Array.from(card.row.children).filter(child => child.displayName !== undefined);
        compare(entries.map(entry => entry.displayName), ["Alice Test", "Bob Test", "shell.ui.greeter.user.other"]);

        outer.destroy();
        tryVerify(() => testCase._cardGone, 1000, "the card went");
        // Whatever deletion leaves for the event loop runs here, under failOnWarning.
        wait(0);
    }
}

// The witness window of the keyboard selftest (vkbd_selftest.py): one focused item that logs every key it gets and
// every change of its active focus, and takes every key itself. Only the selftest's fixed strings ever reach it.
import QtQuick
import Quickshell

ShellRoot {
    FloatingWindow {
        implicitWidth: 320
        implicitHeight: 120
        color: "black"

        Item {
            anchors.fill: parent
            focus: true
            onActiveFocusChanged: console.info("witness focus " + activeFocus)
            Keys.onPressed: event => {
                console.info("witness key " + event.key + " " + JSON.stringify(event.text));
                event.accepted = true;
            }
        }
    }
}

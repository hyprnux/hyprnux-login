pragma Singleton
import QtQuick

/** Test stub of services/keyboard/KeyboardLayout.qml: Caps Lock off, nothing to read. */
QtObject {
    property bool capsLock: false
    property string activeKeymap: ""

    function acquire() {}
    function release() {}
    function refresh() {}
}

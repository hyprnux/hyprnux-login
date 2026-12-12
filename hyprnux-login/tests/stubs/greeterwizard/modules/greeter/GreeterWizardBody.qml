import QtQuick

/**
 * modules/greeter/GreeterWizardBody.qml's outside: what it wants is the same on every step (`implicitHeight`), as in
 * the real body, and like the real body's wrapped lines it is known once the panel's layout has given it a width: 240
 * then, less before.
 */
Item {
    property QtObject flow: null
    property Item frost: null
    property bool nested: false
    property int visibleRows: 0
    signal accepted()
    function focusFirst() {
    }
    implicitHeight: width > 0 ? 240 : 160
}

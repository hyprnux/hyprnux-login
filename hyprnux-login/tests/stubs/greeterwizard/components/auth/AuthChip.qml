import QtQuick

/** components/auth/AuthChip.qml's properties, at a fixed size, with no drawing. */
Item {
    property Item frost: null
    property bool nested: false
    property string icon: ""
    property string text: ""
    signal clicked()
    implicitWidth: 88
    implicitHeight: 32
}

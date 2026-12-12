import QtQuick

/** components/Icon.qml's size, with no drawing. */
Item {
    property string name: ""
    property real size: 16
    property color color: "transparent"
    implicitWidth: size
    implicitHeight: size
}

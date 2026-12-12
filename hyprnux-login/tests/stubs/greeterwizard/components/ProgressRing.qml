import QtQuick

/** components/ProgressRing.qml's size, with no drawing. */
Item {
    property real size: 16
    property real value: 0
    property color color: "transparent"
    implicitWidth: size
    implicitHeight: size
}

import QtQuick

/** modules/greeter/GreeterButton.qml's properties, at a fixed size, with no drawing. */
Item {
    property bool primary: false
    property string text: ""
    signal clicked()
    implicitWidth: 96
    implicitHeight: 36
}

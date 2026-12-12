import QtQuick

/**
 * components/auth/FrostSurface.qml's shape without the drawing: its content fills it
 * and is not clipped, as in the real surface.
 */
Item {
    property Item frost: null
    property bool nested: false
    property real radius: 0
    default property alias contentItem: _content.data

    Item {
        id: _content
        anchors.fill: parent
    }
}

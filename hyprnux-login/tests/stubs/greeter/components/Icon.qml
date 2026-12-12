import QtQuick

/**
 * The properties of components/Icon.qml that AuthAvatar sets, with no drawing
 * (the real one reads the icon font through services that need Quickshell),
 * for tests/tst_lock_surface.qml.
 */
Item {
    property string name: ""
    property real size: 0
    property color color: "transparent"
}

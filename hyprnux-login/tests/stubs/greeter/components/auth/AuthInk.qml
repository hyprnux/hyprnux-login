import QtQuick

/**
 * The colours of components/auth/AuthInk.qml, fixed to the dark scheme's
 * (the real one asks Appearance, which needs Quickshell), for
 * tests/tst_lock_surface.qml's AuthAvatar.
 */
QtObject {
    readonly property bool dark: true
    readonly property color primary: "#f0f0f5"
    readonly property color secondary: "#c0c0c8"
    readonly property color danger: "#ff6b6f"
    readonly property color warning: "#f5a524"
    readonly property color shadow: Qt.rgba(0, 0, 0, 0.35)
}

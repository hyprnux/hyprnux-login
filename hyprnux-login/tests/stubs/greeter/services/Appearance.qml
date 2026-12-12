pragma Singleton
import QtQuick

/**
 * The part of services/Appearance.qml that AuthField, AuthAvatar and GreeterHandoff read, with
 * the shipped values, for tests/tst_greeter_field.qml, tests/tst_lock_surface.qml and
 * tests/tst_greeter_handoff.qml. reduceMotion is on, so the motion tokens are 0 (what Appearance
 * gives under reduceMotion).
 */
QtObject {
    readonly property real textGrowth: 1
    readonly property real iconSizeMd: 40
    readonly property int fontWeightSemibold: 600
    readonly property int durationFast: 0
    readonly property color hoverOverlay: Qt.rgba(1, 1, 1, 0.08)
    readonly property real spacingXs: 8
    readonly property real spacingLg: 24
    readonly property real spacingXxl: 48
    readonly property real radiusPill: 999
    readonly property real hairline: 1
    readonly property bool reduceMotion: true
    readonly property int durationNormal: 0
    readonly property int easingType: Easing.OutCubic
    readonly property string fontFamily: "sans-serif"
    readonly property real fontSizeBody: 14
    readonly property color textPrimary: "#f0f0f5"
    readonly property color textDisabled: "#80808a"
    readonly property color accentStrong: "#4d8feb"
    readonly property color textOnAccent: "#ffffff"
    readonly property color danger: "#e5484d"
    readonly property color borderFocus: "#4d8feb"
    readonly property color borderSubtle: "#40404a"
}

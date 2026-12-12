pragma Singleton
import QtQuick

/** The part of services/Appearance.qml the login's context reads (tests/tst_greeter_factors.qml): reduceMotion on, so the hand-off is instant. */
QtObject {
    readonly property bool blurAvailable: false
    readonly property bool reduceMotion: true
    readonly property int durationNormal: 0
    readonly property int easingType: Easing.OutCubic
}

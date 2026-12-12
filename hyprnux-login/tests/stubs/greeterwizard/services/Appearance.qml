pragma Singleton
import QtQuick
import "../../../../services/motion/SpringLogic.js" as SpringLogic
import "../../../../services/motion/BounceLogic.js" as BounceLogic

/**
 * The tokens GreeterWizard and GreeterWizardPassphrase read, for tests/tst_greeter_wizard_height.qml and
 * tests/tst_greeter_wizard_texts.qml: the spacings
 * and type sizes of config/design-tokens.json, made-up colours. Motion is on
 * (`reduceMotion` false; a test may switch it) and the springs are built as
 * services/Appearance.qml builds them with no setting (SpringLogic, the default
 * bounce), so the panel's height moves as it does on screen.
 */
QtObject {
    property bool reduceMotion: false
    readonly property var springSpatial: SpringLogic.profile("spatial",
        { damping: BounceLogic.spatialDamping("subtle") }, reduceMotion)
    readonly property var springFast: SpringLogic.profile("fast", null, reduceMotion)

    readonly property real textGrowth: 1.0
    readonly property real spacingXxs: 4
    readonly property real spacingXs: 8
    readonly property real spacingSm: 12
    readonly property real spacingMd: 16
    readonly property real spacingLg: 24
    readonly property real spacingXl: 32
    readonly property real spacingXxl: 48
    readonly property real radiusMd: 12
    readonly property real radiusLg: 16
    readonly property int durationNormal: 200
    readonly property int easingType: Easing.OutCubic
    readonly property bool darkMode: true
    readonly property color accentStrong: "#3478f6"
    readonly property color borderEmphasis: "#888888"
    readonly property color textPrimary: "#ffffff"
    readonly property color textSecondary: "#bbbbbb"
    readonly property color danger: "#ff453a"
    readonly property color success: "#30d158"
    readonly property color warning: "#ffd60a"
    readonly property string fontFamily: "sans-serif"
    readonly property string fontFamilySmall: "sans-serif"
    readonly property real fontSizeCaption: 12
    readonly property real fontSizeBody: 14
    readonly property real fontSizeHeadingLarge: 20
    readonly property int fontWeightMedium: 500
    readonly property int fontWeightSemibold: 600

    function accentAlpha(a) {
        return Qt.rgba(0.2, 0.47, 0.96, a);
    }
}

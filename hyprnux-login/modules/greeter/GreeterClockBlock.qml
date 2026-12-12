import QtQuick
import "../../services"
import "../../components"
import "../../components/auth"
import "GreeterText.js" as GreeterText

/**
 * The clock and what the admin put around it: the logo, the time and the
 * date (AuthClock, shared with the lock screen; the date above the time when
 * `dateFirst`), the machine's name and the admin's message. It stays when the
 * screen is folded. Every string here is plain text; the admin's own
 * (message, machine name) never sits in a box and is never a placeholder or a
 * label (an admin must not be able to stage a fake password field).
 */
Column {
    id: root

    /** The shared state (GreeterContext, or a stand-in with its properties). */
    property QtObject context: null
    /** Time text size, px. */
    property real timeSize: 96
    property int timeWeight: Font.Light
    /** The date sits above the time (sonoma style), else under it. */
    property bool dateFirst: false
    /** A short screen: no logo. */
    property bool compact: false
    /** The logo's size, px. */
    property real logoSize: 56
    /** The ink of the texts, which sit straight on the backdrop (AuthInk): the theme's until the card gives it the backdrop's. */
    property AuthInk ink: AuthInk {}

    readonly property real _u: Appearance.textGrowth

    spacing: Appearance.spacingXs

    HyprnuxLogo {
        id: _logoMark
        visible: root.context !== null && root.context.logoMode === "hyprnux" && !root.compact
        anchors.horizontalCenter: parent.horizontalCenter
        size: root.logoSize
    }

    // A logo file (already checked by GreeterConfig): shown only once loaded, in a fixed box.
    Image {
        id: _logo
        readonly property real _pixelRatio: Screen.devicePixelRatio > 0 ? Screen.devicePixelRatio : 1
        visible: status === Image.Ready && !root.compact
        anchors.horizontalCenter: parent.horizontalCenter
        width: Math.round(240 * root._u)
        height: Math.round(64 * root._u)
        source: root.context !== null && root.context.logoMode === "image" && root.context.logoImage !== ""
            ? "file://" + root.context.logoImage : ""
        sourceSize: Qt.size(Math.ceil(width * _logo._pixelRatio), Math.ceil(height * _logo._pixelRatio))
        fillMode: Image.PreserveAspectFit
        asynchronous: true
        cache: false
    }

    // The logo's own gap to what follows (the column's spacing on both sides of this: 16 px).
    Item {
        visible: _logoMark.visible || _logo.visible
        width: 1
        height: 0
    }

    // The date and the time, spaced as this column's own lines.
    AuthClock {
        anchors.horizontalCenter: parent.horizontalCenter
        spacing: root.spacing
        ink: root.ink
        timeText: root.context !== null ? GreeterText.stripMeridiem(I18n.locale.toString(Clock.now, root.context.timePattern)) : ""
        showDate: root.context === null || root.context.showDate
        dateFirst: root.dateFirst
        timeSize: root.timeSize
        timeWeight: root.timeWeight
    }

    // The machine's name (look.showHostname): small, one line.
    Text {
        visible: text !== ""
        anchors.horizontalCenter: parent.horizontalCenter
        width: Math.min(implicitWidth, root.parent ? root.parent.width * 0.8 : implicitWidth)
        // Stacked combining marks paint outside the line: never past its box.
        clip: true
        textFormat: Text.PlainText
        text: root.context !== null ? root.context.hostname : ""
        elide: Text.ElideRight
        horizontalAlignment: Text.AlignHCenter
        color: root.ink.primary
        opacity: 0.72
        font.family: Appearance.fontFamilySmall
        font.pixelSize: Appearance.fontSizeCaption + 1
    }

    // The admin's line (look.message): wrapped over at most three lines, 640 px wide at most.
    Text {
        visible: text !== ""
        anchors.horizontalCenter: parent.horizontalCenter
        width: Math.min(640 * root._u, root.parent ? root.parent.width * 0.8 : 640 * root._u)
        // Stacked combining marks paint outside the line: never past its box, never over the user area.
        clip: true
        textFormat: Text.PlainText
        text: root.context !== null ? root.context.message : ""
        wrapMode: Text.Wrap
        maximumLineCount: 3
        elide: Text.ElideRight
        horizontalAlignment: Text.AlignHCenter
        color: root.ink.primary
        font.family: Appearance.fontFamily
        font.pixelSize: Appearance.fontSizeBody
    }
}

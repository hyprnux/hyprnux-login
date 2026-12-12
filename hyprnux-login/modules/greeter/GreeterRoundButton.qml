import QtQuick
import "../../services"
import "../../components/auth"
import "../../components"

/**
 * A round frosted icon button of the login screen (Sleep, Restart, Shut
 * Down). Its label shows either as a caption under the disc (`labelMode`
 * "always") or as a small pill above it while it is hovered or has keyboard
 * focus ("hover"). Takes keyboard focus with Tab and fires `clicked` on a
 * click, Enter, Return or Space. The focus ring only shows for keyboard
 * focus.
 */
Item {
    id: root

    property string icon: ""
    /** The label (also the accessible name). */
    property string text: ""
    property real diameter: 40
    /** A fixed cell width for the "always" caption (buttons in a row then sit evenly); 0 = as wide as the caption. */
    property real cellWidth: 0
    /** "hover": a pill above while hovered or focused; "always": a caption under the disc. */
    property string labelMode: "hover"
    /** AuthFrost of the window (null: plain glass). */
    property Item frost: null
    /** On another surface (the card style). */
    property bool nested: false
    /** The ink of the caption under the disc, which sits straight on the backdrop (AuthInk). The disc and the pill are surfaces: the theme's. */
    property AuthInk ink: AuthInk {}

    /** How wide the "always" caption's text is (a row sizes equal cells to its widest). */
    readonly property real captionWidth: _caption.implicitWidth

    signal clicked()

    readonly property bool _always: root.labelMode === "always"
    readonly property bool _tipShown: !root._always && root.enabled && (_hover.hovered || (root.activeFocus && root._focusReason !== Qt.MouseFocusReason))

    implicitWidth: root._always ? (root.cellWidth > 0 ? root.cellWidth : Math.max(root.diameter, _caption.implicitWidth)) : root.diameter
    implicitHeight: root._always ? root.diameter + Appearance.spacingXs + _caption.implicitHeight : root.diameter

    activeFocusOnTab: root.enabled
    opacity: root.enabled ? 1 : 0.5

    Accessible.role: Accessible.Button
    Accessible.name: root.text
    Accessible.onPressAction: if (root.enabled) root.clicked()

    Keys.onPressed: (event) => {
        if (event.key === Qt.Key_Return || event.key === Qt.Key_Enter || event.key === Qt.Key_Space) {
            event.accepted = true;
            root.clicked();
        }
    }

    property int _focusReason: Qt.OtherFocusReason
    onActiveFocusChanged: if (!root.activeFocus) root._focusReason = Qt.OtherFocusReason

    Item {
        id: _disc
        anchors.horizontalCenter: parent.horizontalCenter
        width: root.diameter
        height: root.diameter

        FrostSurface {
            anchors.fill: parent
            frost: root.frost
            nested: root.nested
            radius: width / 2
            tintAlpha: 0.3
            glassAlpha: 0.5
        }

        Rectangle {
            anchors.fill: parent
            radius: width / 2
            color: _tap.pressed ? Appearance.pressedOverlay : Appearance.hoverOverlay
            opacity: root.enabled && (_hover.hovered || _tap.pressed) ? 1 : 0
            Behavior on opacity { NumberAnimation { duration: Appearance.durationFast; easing.type: Appearance.easingType } }
        }

        Rectangle {
            anchors.fill: parent
            anchors.margins: -2 * Appearance.hairline
            radius: width / 2
            color: "transparent"
            border.width: 2 * Appearance.hairline
            border.color: Appearance.borderFocus
            visible: root.activeFocus && root._focusReason !== Qt.MouseFocusReason
        }

        Icon {
            anchors.centerIn: parent
            name: root.icon
            size: Math.round(root.diameter * 0.45)
            color: Appearance.textPrimary
        }
    }

    // The always-there caption.
    Text {
        id: _caption
        visible: root._always
        anchors.horizontalCenter: parent.horizontalCenter
        anchors.top: _disc.bottom
        anchors.topMargin: Appearance.spacingXs
        width: Math.min(implicitWidth, root.implicitWidth)
        elide: Text.ElideRight
        horizontalAlignment: Text.AlignHCenter
        textFormat: Text.PlainText
        text: root.text
        color: root.ink.primary
        // Drawn on the picture itself: a 1px shadow in the opposite tone keeps it readable over any part of it.
        style: Text.Raised
        styleColor: root.ink.shadow
        font.family: Appearance.fontFamilySmall
        font.pixelSize: Appearance.fontSizeCaption
    }

    // The hover/focus label: a small frosted pill above the disc.
    FrostSurface {
        id: _tip
        anchors.horizontalCenter: _disc.horizontalCenter
        anchors.bottom: _disc.top
        anchors.bottomMargin: Appearance.spacingXs
        width: _tipText.implicitWidth + 2 * Appearance.spacingSm
        height: _tipText.implicitHeight + Appearance.spacingXs
        z: 10
        frost: root.frost
        nested: root.nested
        radius: height / 2
        tintAlpha: 0.45
        tintAlphaLight: 0.65
        glassAlpha: 0.6
        visible: opacity > 0
        opacity: root._tipShown ? 1 : 0
        Behavior on opacity { NumberAnimation { duration: Appearance.durationFast; easing.type: Appearance.easingType } }

        Text {
            id: _tipText
            anchors.centerIn: parent
            textFormat: Text.PlainText
            text: root.text
            color: Appearance.textPrimary
            font.family: Appearance.fontFamilySmall
            font.pixelSize: Appearance.fontSizeCaption
        }
    }

    HoverHandler {
        id: _hover
        enabled: root.enabled
        cursorShape: Qt.PointingHandCursor
    }

    TapHandler {
        id: _tap
        enabled: root.enabled
        gesturePolicy: TapHandler.ReleaseWithinBounds
        onTapped: {
            root._focusReason = Qt.MouseFocusReason;
            root.clicked();
        }
    }
}

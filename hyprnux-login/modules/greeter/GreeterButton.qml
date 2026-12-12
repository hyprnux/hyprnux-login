import QtQuick
import "../../services"
import "../../components"

/**
 * A login screen button: an icon over a short label (Sleep, Restart, Shut
 * Down, the layout switcher). Takes keyboard focus with Tab and fires
 * `clicked` on a click, Enter, Return or Space. The focus ring only shows
 * for keyboard focus.
 *
 * `primary` makes it the screen's one call to action ("I agree"): a pill
 * filled with the accent, the label alone in it, no icon.
 */
Item {
    id: root

    property string icon: ""
    property string text: ""
    /** The accent-filled call to action: label only, on a pill. */
    property bool primary: false

    signal clicked()

    readonly property real _u: Appearance.textGrowth
    readonly property real _radius: root.primary ? Appearance.radiusPill : Appearance.radiusMd

    implicitWidth: root.primary ? _label.implicitWidth + 2 * Appearance.spacingXl
        : Math.max(_label.implicitWidth, Appearance.iconSizeMd) + 2 * Appearance.spacingMd
    implicitHeight: root.primary ? Math.max(Appearance.controlHeightMd * root._u, _label.implicitHeight + 2 * Appearance.spacingSm)
        : Appearance.iconSizeMd + _label.implicitHeight + Appearance.spacingSm + 2 * Appearance.spacingXs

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

    Rectangle {
        anchors.fill: parent
        visible: root.primary
        radius: root._radius
        color: Appearance.accentStrong
    }

    Rectangle {
        anchors.fill: parent
        radius: root._radius
        color: _tap.pressed ? Appearance.pressedOverlay : Appearance.hoverOverlay
        opacity: root.enabled && (_hover.hovered || _tap.pressed) ? 1 : 0
        Behavior on opacity { NumberAnimation { duration: Appearance.durationFast; easing.type: Appearance.easingType } }
    }

    Rectangle {
        anchors.fill: parent
        anchors.margins: -2 * Appearance.hairline
        radius: root._radius + 2 * Appearance.hairline
        color: "transparent"
        border.width: 2 * Appearance.hairline
        border.color: Appearance.borderFocus
        visible: root.activeFocus && root._focusReason !== Qt.MouseFocusReason
    }

    Column {
        anchors.centerIn: parent
        spacing: Appearance.spacingXs

        Icon {
            visible: !root.primary
            anchors.horizontalCenter: parent.horizontalCenter
            name: root.icon
            size: Appearance.iconSizeMd * 0.6
            color: Appearance.textPrimary
        }

        Text {
            id: _label
            anchors.horizontalCenter: parent.horizontalCenter
            textFormat: Text.PlainText
            text: root.text
            color: root.primary ? Appearance.textOnAccent : Appearance.textSecondary
            font.family: root.primary ? Appearance.fontFamily : Appearance.fontFamilySmall
            font.pixelSize: root.primary ? Appearance.fontSizeBody : Appearance.fontSizeCaption
            font.weight: root.primary ? Appearance.fontWeightSemibold : Font.Normal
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

import QtQuick
import "../../services"
import "../../components"

/**
 * The switch that shows what is typed in secret fields: an eye at an AuthField's right end (one of its
 * `trailing` children), as tall as the field. A click, Enter or Space asks for the other state (`toggled`); the
 * owner of the fields decides and sets `shown`. It holds nothing typed and changes nothing itself.
 */
Item {
    id: root

    /** What is typed is shown (the eye is crossed out). */
    property bool shown: false
    /** What the switch is called, for assistive tools. */
    property string label: ""

    /** Asked to show what is typed, or to hide it. */
    signal toggled()

    width: height
    activeFocusOnTab: root.enabled

    Accessible.role: Accessible.CheckBox
    Accessible.name: root.label
    Accessible.checked: root.shown

    Keys.onPressed: (event) => {
        if (event.key === Qt.Key_Return || event.key === Qt.Key_Enter || event.key === Qt.Key_Space) {
            event.accepted = true;
            root.toggled();
        }
    }

    Rectangle {
        anchors.fill: parent
        anchors.margins: -Appearance.hairline
        radius: width / 2
        color: "transparent"
        border.width: 2 * Appearance.hairline
        border.color: Appearance.borderFocus
        visible: root.activeFocus
    }

    Icon {
        anchors.centerIn: parent
        name: root.shown ? "eye-slash" : "eye"
        size: Math.round(18 * Appearance.textGrowth)
        color: Appearance.textSecondary
    }

    HoverHandler { cursorShape: Qt.PointingHandCursor }
    TapHandler {
        gesturePolicy: TapHandler.ReleaseWithinBounds
        onTapped: root.toggled()
    }
}

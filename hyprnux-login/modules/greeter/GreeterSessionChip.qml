pragma ComponentBehavior: Bound

import QtQuick
import "../../services"
import "../../components/auth"
import "../../components"

/**
 * The session picker of the login screen: a chip showing the chosen session
 * (desktop icon, name, caret) that opens a small frosted list of `choices`.
 * The caller shows it only when there is more than one session to choose
 * from, and puts it next to the keyboard-layout chip; it lives in its own
 * file so it drops into any of the three styles.
 *
 * Keyboard: Tab reaches the chip, Enter, Return or Space opens the list, Up
 * and Down (Home, End) move through it, Enter, Return or Space choose,
 * Escape (the card calls dismiss()) and Tab close it without choosing.
 * Mouse: a click opens it, hovering moves the highlight, a click chooses. The
 * list also closes when it loses the focus.
 *
 * It only reports what was chosen (`chosen(id)`): the id is one of `choices`
 * by construction, and the launch re-checks it against the validated list
 * (SessionChoice.launchFor). Every name is drawn as plain text and elided.
 */
Item {
    id: root

    /** SessionChoice.choices()'s list: [{ id, label }], the built-in session first. */
    property var choices: []
    /** The chosen session's id. */
    property string currentId: ""
    /** AuthFrost of the window (null: plain glass). */
    property Item frost: null
    /** The chip is on another surface (the card style). The list never is: it floats above everything. */
    property bool nested: false
    /** The chip is at most this wide, px (0: as wide as its name, up to 140 px): a long name is elided. */
    property real maxChipWidth: 0
    /** The list opens above the chip (a chip at the bottom of the screen), else below it. */
    property bool opensUp: false
    /** The list's right edge lines up with the chip's (a chip at the right of the screen), else its left edge. */
    property bool alignRight: false
    /** The list's tallest height, px; a longer list scrolls. */
    property real maxListHeight: 360
    /** The first input only wakes the screen: the chip does nothing (the card's `_locked`). */
    property bool locked: false

    /** The list is showing. */
    property bool open: false

    /** The user chose a session (by its id, one of `choices`); the list is closed. */
    signal chosen(string id)

    readonly property real _u: Appearance.textGrowth
    readonly property string _label: {
        for (let i = 0; i < root.choices.length; i++) {
            if (root.choices[i].id === root.currentId) return root.choices[i].label;
        }
        return "";
    }

    /** What the chip adds around its name: padding, icon, caret and the gaps between them (AuthChip). */
    readonly property real _chrome: 2 * Appearance.spacingMd + Math.round(16 * root._u) + Math.round(12 * root._u) + 2 * Appearance.spacingXs

    implicitWidth: _chip.implicitWidth
    implicitHeight: _chip.implicitHeight

    /** Open the list on the chosen session. */
    function openList() {
        if (root.open || root.locked || root.choices.length === 0) return;
        let at = root.choices.findIndex(c => c.id === root.currentId);
        _view.currentIndex = Math.max(0, at);
        root.open = true;
        _view.forceActiveFocus();
    }

    /** Close the list, without choosing. */
    function close() {
        if (!root.open) return;
        root.open = false;
        _chip.forceActiveFocus();
    }

    /** Escape: close the list if it is open. True if there was one (the caller then does nothing else). */
    function dismiss(): bool {
        if (!root.open) return false;
        root.close();
        return true;
    }

    function _choose(id: string) {
        root.open = false;
        root.chosen(id);
    }

    onLockedChanged: if (root.locked) root.open = false

    AuthChip {
        id: _chip
        icon: "desktop"
        text: root._label
        maxTextWidth: root.maxChipWidth > 0 ? Math.max(Math.round(40 * root._u), root.maxChipWidth - root._chrome) : Math.round(140 * root._u)
        trailingIcon: root.open ? "caret-up" : "caret-down"
        frost: root.frost
        nested: root.nested
        Accessible.name: I18n.tr("shell.ui.greeter.session.choose", { session: root._label })
        onClicked: if (root.open) root.close(); else root.openList()
    }

    // -- The list --

    FrostSurface {
        id: _box
        visible: root.open
        width: Math.max(_chip.width, Math.round(220 * root._u))
        height: Math.min(_view.contentHeight + 2 * Appearance.spacingXs, root.maxListHeight)
        x: root.alignRight ? root.width - width : 0
        y: root.opensUp ? -height - Appearance.spacingXs : root.height + Appearance.spacingXs
        frost: root.frost
        radius: Appearance.radiusLg
        tintAlpha: 0.42
        tintAlphaLight: 0.66

        ListView {
            id: _view
            anchors.fill: parent
            anchors.margins: Appearance.spacingXs
            clip: true
            model: root.choices
            currentIndex: 0
            boundsBehavior: Flickable.StopAtBounds
            keyNavigationEnabled: true
            keyNavigationWraps: false
            highlightFollowsCurrentItem: false

            Accessible.role: Accessible.List
            Accessible.name: I18n.tr("shell.ui.greeter.session.list")

            onActiveFocusChanged: if (!_view.activeFocus && root.open) root.open = false

            Keys.onPressed: (event) => {
                if (event.key === Qt.Key_Return || event.key === Qt.Key_Enter || event.key === Qt.Key_Space) {
                    event.accepted = true;
                    if (_view.currentIndex >= 0 && _view.currentIndex < root.choices.length)
                        root._choose(root.choices[_view.currentIndex].id);
                } else if (event.key === Qt.Key_Home) {
                    event.accepted = true;
                    _view.currentIndex = 0;
                } else if (event.key === Qt.Key_End) {
                    event.accepted = true;
                    _view.currentIndex = root.choices.length - 1;
                }
            }

            delegate: Item {
                id: _row

                required property var modelData
                required property int index

                readonly property bool _chosen: _row.modelData.id === root.currentId

                width: _view.width
                height: Math.round(36 * root._u)

                Accessible.role: Accessible.ListItem
                Accessible.name: _row.modelData.label
                Accessible.selected: _row._chosen
                Accessible.onPressAction: root._choose(_row.modelData.id)

                Rectangle {
                    anchors.fill: parent
                    radius: Appearance.radiusMd
                    color: _tap.pressed ? Appearance.pressedOverlay : Appearance.hoverOverlay
                    opacity: _row.ListView.isCurrentItem || _tap.pressed ? 1 : 0
                }

                Text {
                    anchors.left: parent.left
                    anchors.leftMargin: Appearance.spacingSm
                    anchors.right: _check.left
                    anchors.rightMargin: Appearance.spacingXs
                    anchors.verticalCenter: parent.verticalCenter
                    textFormat: Text.PlainText
                    text: _row.modelData.label
                    elide: Text.ElideRight
                    color: Appearance.textPrimary
                    font.family: Appearance.fontFamilySmall
                    font.pixelSize: Appearance.fontSizeCaption
                    font.weight: _row._chosen ? Appearance.fontWeightMedium : Font.Normal
                }

                Icon {
                    id: _check
                    anchors.right: parent.right
                    anchors.rightMargin: Appearance.spacingSm
                    anchors.verticalCenter: parent.verticalCenter
                    visible: _row._chosen
                    name: "check"
                    size: Math.round(14 * root._u)
                    color: Appearance.textPrimary
                }

                HoverHandler {
                    cursorShape: Qt.PointingHandCursor
                    onHoveredChanged: if (hovered) _view.currentIndex = _row.index
                }

                TapHandler {
                    id: _tap
                    gesturePolicy: TapHandler.ReleaseWithinBounds
                    onTapped: root._choose(_row.modelData.id)
                }
            }
        }
    }
}

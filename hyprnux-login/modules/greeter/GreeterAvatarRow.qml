import QtQuick
import Qt5Compat.GraphicalEffects
import "../../services"
import "../../components/auth"

/**
 * The avatars and "Other…" in one row, with the chosen account at the
 * centre and the others on each side of it, so the row stays symmetric
 * about the field and the name below: the list is read as a ring, the
 * accounts after the chosen one go to its right, the ones before it to its
 * left (with two others, one on each side). Left and Right therefore move
 * along what is on screen. Choosing another one grows it, shrinks the rest
 * (dimmed) and moves everyone to the new places (250 ms; 0 under
 * reduceMotion). A row wider than `maxWidth` is clipped with a soft fade at
 * both ends, never a hard cut.
 *
 * Choosing "Other…" folds the row towards the name field that takes its
 * place: it folds away whole (height and opacity), or, with `keepAnchor`, it
 * leaves the generic "Other" avatar alone at the chosen size, so the name
 * field keeps something above it.
 *
 * Left and Right move along the row, Tab walks it (in list order), Enter and
 * Space choose: the entries' own keys (AuthAvatar).
 */
Item {
    id: root

    /** The shared state (GreeterContext). */
    property QtObject context: null
    /** The ink of what the avatars draw straight on the backdrop (AuthAvatar). */
    property AuthInk ink: AuthInk {}
    /** The chosen avatar's diameter, px. */
    property real chosen: 80
    /** The others' diameter, px. */
    property real others: 48
    property real gap: Appearance.spacingMd
    /** The widest the row may be, px; a wider one is clipped (with a fade) around the chosen account. */
    property real maxWidth: 640
    /** Folded, keep the "Other" avatar (at the chosen size) instead of collapsing the row. */
    property bool keepAnchor: false

    readonly property var _users: root.context !== null ? root.context.users : []
    readonly property int _count: root._users.length + 1
    readonly property int _selected: root.context !== null ? Math.max(0, root.context.selectedIndex) : 0
    /** "Other…" is chosen: the row folds. */
    readonly property bool _folded: root.context !== null && root.context.otherMode

    /** How many entries sit on each side of the chosen one. */
    readonly property int _right: Math.ceil((root._count - 1) / 2)
    readonly property int _left: root._count - 1 - root._right

    /** Room around the avatars for the keyboard focus ring (it sits just outside the disc, and the row clips). */
    readonly property real _margin: 5 * Appearance.hairline

    /** The width of the room the chosen one and its neighbours need (the wider side, both sides). */
    readonly property real _rowWidth: root.chosen + 2 * Math.max(root._left, root._right) * (root.others + root.gap) + 2 * root._margin
    readonly property bool _clipped: root._rowWidth > root.maxWidth

    /**
     * The centre of entry `index`, px from the row's centre, when `selected`
     * is the chosen one: its place on the right or the left of the ring.
     */
    function _offsetOf(index: int, selected: int): real {
        let ahead = ((index - selected) % root._count + root._count) % root._count;
        if (ahead === 0) return 0;
        let step = root.others + root.gap;
        let first = root.chosen / 2 + root.gap + root.others / 2;
        if (ahead <= root._right) return first + (ahead - 1) * step;
        return -(first + (root._count - ahead - 1) * step);
    }

    /** True once the first layout is done: from then on the row moves instead of jumping. */
    property bool _settled: false

    implicitWidth: Math.min(root._rowWidth, root.maxWidth)
    height: root._folded && !root.keepAnchor ? 0 : root.chosen + 2 * root._margin
    opacity: root._folded && !root.keepAnchor ? 0 : 1
    // Nothing of a folded row is reachable (Tab, pointer).
    visible: !root._folded || root.keepAnchor || height > 0 || opacity > 0
    clip: true

    // A clipped row fades out at both ends.
    layer.enabled: root._clipped
    layer.effect: OpacityMask {
        maskSource: Rectangle {
            width: root.width
            height: root.height
            gradient: Gradient {
                orientation: Gradient.Horizontal
                GradientStop { position: 0.0; color: "transparent" }
                GradientStop { position: Math.min(0.5, 24 / Math.max(1, root.width)); color: "white" }
                GradientStop { position: Math.max(0.5, 1 - 24 / Math.max(1, root.width)); color: "white" }
                GradientStop { position: 1.0; color: "transparent" }
            }
        }
    }

    Behavior on height {
        enabled: root._settled
        NumberAnimation { duration: Appearance.reduceMotion ? 0 : 250; easing.type: Appearance.easingType }
    }
    Behavior on opacity {
        enabled: root._settled
        NumberAnimation { duration: Appearance.reduceMotion ? 0 : 250; easing.type: Appearance.easingType }
    }

    Component.onCompleted: Qt.callLater(() => { root._settled = true; })

    /** Put the keyboard focus on the chosen entry. */
    function focusSelected() {
        let entry = _entries.objectAt(root._selected);
        if (entry) entry.forceActiveFocus(Qt.TabFocusReason);
    }

    // An Instantiator, not a Repeater: the entries are its own QObject children (`parent` puts them on the row), so
    // they go down with the row. A Repeater's have no QObject parent: when the login screen quits, Quickshell 0.3.2
    // runs their bindings again on the ink, which goes first, with JavaScript stopped ("Unable to assign [undefined]").
    Instantiator {
        id: _entries
        model: root._count

        AuthAvatar {
            id: _entry
            required property int index
            readonly property var _user: _entry.index < root._users.length ? root._users[_entry.index] : null
            /** The other accounts fade out when the row keeps only the generic avatar. */
            readonly property bool _away: root._folded && root.keepAnchor && !_entry.selected
            /** Where it belongs, from the row's centre, and where it is (it follows, animated). */
            readonly property real _target: root._offsetOf(_entry.index, root._selected)
            property real _cx: _entry._target
            property bool _jump: false
            /** Which side it was on (-1, 0, 1), last time it was put. */
            property int _side: 0
            Component.onCompleted: _entry._side = Math.sign(_entry._target)

            // An entry that goes round the ring to the other side would slide across the chosen one:
            // it fades out, moves while hidden and fades back in.
            on_TargetChanged: {
                let side = Math.sign(_entry._target);
                if (root._settled && side !== 0 && _entry._side !== 0 && side !== _entry._side) _flip.restart();
                else _entry._cx = _entry._target;
                _entry._side = side;
            }

            SequentialAnimation {
                id: _flip
                NumberAnimation { target: _entry; property: "presence"; to: 0; duration: Appearance.reduceMotion ? 0 : 100; easing.type: Appearance.easingType }
                ScriptAction { script: { _entry._jump = true; _entry._cx = _entry._target; _entry._jump = false; } }
                NumberAnimation { target: _entry; property: "presence"; to: 1; duration: Appearance.reduceMotion ? 0 : 150; easing.type: Appearance.easingType }
            }

            parent: root
            x: Math.round(root.width / 2 + _entry._cx - _entry.width / 2)
            y: Math.round((root.height - _entry.height) / 2)
            other: _entry._user === null
            ink: root.ink
            dimUnselected: true
            visible: !_entry._away || _entry.opacity > 0
            displayName: _entry._user !== null ? _entry._user.displayName : I18n.tr("shell.ui.greeter.user.other")
            imagePath: _entry._user !== null ? root.context.avatarOf(_entry._user.name) : ""
            selected: root.context !== null && _entry.index === root.context.selectedIndex
            diameter: _entry.selected ? root.chosen : root.others
            fadedOut: _entry._away
            onActivated: {
                if (_entry._user === null) root.context.chooseOther();
                else root.context.selectUser(_entry._user.name);
            }
            onNavigate: (delta) => {
                root.context.moveSelection(delta);
                // The ring follows the selection.
                Qt.callLater(root.focusSelected);
            }

            Behavior on _cx {
                enabled: root._settled && !_entry._jump
                NumberAnimation { duration: Appearance.reduceMotion ? 0 : 250; easing.type: Appearance.easingType }
            }
        }
    }
}

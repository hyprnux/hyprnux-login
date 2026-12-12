pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Layouts
import "../../services"
import "../../components"
import "../../components/auth"
import "../../components/osk"
import "TypeAhead.js" as TypeAhead

/**
 * The part of the login screen a person acts in: the avatar row (or a name
 * field), the chosen account's name, the password field and the status
 * lines. It has no surface of its own: the card style lays a card behind it, the
 * others leave it on the backdrop. Sizes come from the style. The avatar, the
 * name, the field, its submit arrow, the status lines and the Caps Lock line
 * are the components the lock screen shares (components/auth).
 *
 * Every string a user, an admin or PAM controls (names, prompts, messages)
 * is drawn as plain text, and the admin's texts never come here (see
 * GreeterClockBlock): an admin must not be able to stage a fake password
 * field.
 *
 * Motion (0 under reduceMotion): the name cross-fades when the account
 * changes, the field clears with a fade, the field fades and shows a
 * progress ring while PAM verifies (nothing moves while the session
 * launches), a failure shakes the field and fades PAM's message in.
 *
 * A factor's wait (context.factorWaiting): a few words with the factor's glyph ("Place your finger", shown
 * once the module listens) and a Password button take the field's place. The field stays there, transparent and
 * focused, so the first key typed is kept and shows it; the button shows it too. A refused factor is the failure line.
 */
FocusScope {
    id: root

    /** The shared state (GreeterContext, or a stand-in with its properties). */
    property QtObject context: null
    /** AuthFrost of the window, for the field (null: plain glass). */
    property Item frost: null
    /** The area sits on a card (card style): its field is only an overlay. */
    property bool nested: false
    /** The chosen avatar's diameter, px. */
    property real chosen: 80
    /** The other avatars' diameter, px. */
    property real others: 48
    /** The password field's width, px. */
    property real fieldWidth: 280
    /** The widest the avatar row may be, px. */
    property real maxRowWidth: 640
    /** "Other…" chosen: the row leaves the generic avatar above the name field instead of folding away. */
    property bool keepAnchor: false
    /** Show the on-screen keyboard's button in the password field. */
    property bool oskButtonShown: false
    /** The card's on-screen keyboard is open (the button reads as pressed). */
    property bool oskOpen: false
    /**
     * The ink of what sits straight on the backdrop: the name, the questions, the status lines (AuthInk). The card
     * style gives it the theme's own, as everything is on the card there; the field and the buttons are surfaces and
     * keep the theme's colours either way.
     */
    property AuthInk ink: AuthInk {}

    /**
     * The text input the on-screen keyboard types into: the field that last
     * had the focus (the name field while it is filled in, else the
     * password field). The keyboard's keys never take the focus.
     */
    readonly property Item oskTarget: root._typingField.input

    /** The keyboard's button was pressed. */
    signal oskToggled()
    /** A finger touched a field (a touchscreen). */
    signal fieldTouched()

    /** The on-screen keyboard's Enter: what Enter does in the field it types into. */
    function oskEnter() {
        root._typingField.accepted();
    }

    implicitWidth: _content.implicitWidth
    implicitHeight: _content.implicitHeight

    readonly property real _u: Appearance.textGrowth
    readonly property bool _list: root.context !== null && root.context.showList
    readonly property bool _nameEntry: root.context !== null && root.context.nameEntry
    readonly property var _users: root.context !== null ? root.context.users : []
    readonly property var _selected: root.context !== null && root.context.selectedIndex >= 0 && root.context.selectedIndex < root._users.length
        ? root._users[root.context.selectedIndex] : null
    /** A factor waits: its words and the Password button stand in the field's place (the field keeps the keyboard). */
    readonly property bool _factorWaiting: root.context !== null && root.context.factorWaiting === true
    /** The password field's placeholder: PAM's question when it asks one, else "Password". */
    readonly property string _placeholder: root.context !== null && root.context.awaiting && root.context.prompt !== ""
        ? root.context.prompt : I18n.tr("shell.ui.greeter.password.placeholder")
    // The password field stays on while a submit waits on greetd (what is typed then is kept, masked: the context's
    // typedAhead); only the session starting or greetd gone turn it off.
    readonly property bool _fieldEnabled: root.context !== null && !root.context.launching
        && root.context.fatalText === ""
    /** The row of avatars is folded away for good (name entry, nothing kept): it takes no room, gap included. */
    readonly property bool _rowGone: root._nameEntry && !root.keepAnchor && _avatars.height <= 0 && _avatars.opacity <= 0
    /** A status line has something to say: the column takes room only then. */
    readonly property bool _hasStatus: root.context !== null && (root.context.fatalText !== "" || root.context.failureText !== ""
        || root.context.pamInfo !== "" || root.context.noticeText !== "" || root.context.busy || root.context.capsLock)
    /** Failure red: lighter in the dark scheme, where the plain one is dim over a picture or a dark colour. */
    readonly property color _danger: root.ink.danger

    /** The field that last had the focus. */
    property Item _typingField: _secretField

    /** Take the keyboard focus for the name field or the password field. */
    function focusField() {
        if (!root._fieldEnabled) return;
        if (root._nameEntry && root.context.typedName === "") _nameField.forceActiveFocus();
        else _secretField.forceActiveFocus();
    }

    Component.onCompleted: {
        // A screen that appears later joins a field that may already hold something.
        if (root.context !== null) {
            _secretField.text = root.context.secret;
            _nameField.text = root.context.typedName;
        }
    }

    Connections {
        target: root.context
        ignoreUnknownSignals: true

        // The context empties the field (another account, a submit): with a fade.
        function onSecretChanged() {
            if (_secretField.text === root.context.secret) return;
            if (root.context.secret === "") _secretField.clearFaded();
            else _secretField.text = root.context.secret;
        }
        function onTypedNameChanged() { if (_nameField.text !== root.context.typedName) _nameField.text = root.context.typedName; }
    }

    ColumnLayout {
        id: _content
        width: parent.width
        spacing: Appearance.spacingMd

        // The generic avatar of the no-list mode.
        AuthAvatar {
            visible: root.context !== null && !root._list
            Layout.alignment: Qt.AlignHCenter
            Layout.preferredWidth: root.chosen
            Layout.preferredHeight: root.chosen
            other: true
            selected: true
            interactive: false
            ink: root.ink
            displayName: I18n.tr("shell.ui.greeter.user.other")
            diameter: root.chosen
        }

        // The avatars and "Other…" (folds when "Other…" is chosen).
        GreeterAvatarRow {
            id: _avatars
            // A row folded away for good takes no room, gap included (while it folds, it shrinks in the layout).
            visible: root._list && !root._rowGone
            Layout.alignment: Qt.AlignHCenter
            Layout.preferredWidth: implicitWidth
            Layout.preferredHeight: height
            context: root.context
            ink: root.ink
            chosen: root.chosen
            others: root.others
            maxWidth: root.maxRowWidth
            keepAnchor: root.keepAnchor
        }

        // The chosen account's name; it cross-fades when the account changes.
        AuthName {
            id: _name
            visible: root._list && !root._nameEntry && root._selected !== null
            Layout.alignment: Qt.AlignHCenter
            Layout.maximumWidth: Math.max(root.fieldWidth, _avatars.implicitWidth)
            ink: root.ink
            displayName: root._selected !== null ? root._selected.displayName : ""
        }

        // "Other…": a way back beside the name field.
        RowLayout {
            visible: root._nameEntry
            Layout.alignment: Qt.AlignHCenter
            spacing: Appearance.spacingXs

            GreeterRoundButton {
                visible: root._list
                Layout.alignment: Qt.AlignVCenter
                Layout.preferredWidth: implicitWidth
                Layout.preferredHeight: implicitHeight
                diameter: Math.round(44 * root._u)
                icon: "arrow-left"
                text: I18n.tr("shell.ui.greeter.user.back")
                frost: root.frost
                nested: root.nested
                onClicked: if (root.context !== null) root.context.back()
            }

            AuthField {
                id: _nameField
                Layout.preferredWidth: root.fieldWidth - (root._list ? Math.round(44 * root._u) + Appearance.spacingXs : 0)
                Layout.preferredHeight: implicitHeight
                enabled: root._fieldEnabled && !root.context.busy
                maxLength: 256
                frost: root.frost
                nested: root.nested
                placeholder: I18n.tr("shell.ui.greeter.name.placeholder")
                onTextChanged: if (root.context !== null && root.context.typedName !== text) root.context.setName(text)
                onAccepted: _secretField.forceActiveFocus()
                onActiveFocusChanged: if (activeFocus) root._typingField = _nameField
                onTouched: root.fieldTouched()
            }
        }

        // A PAM question that waits for an answer (a second factor…).
        AuthStatusText {
            visible: root.context !== null && root.context.awaiting && root.context.prompt !== ""
            Layout.alignment: Qt.AlignHCenter
            Layout.maximumWidth: root.fieldWidth
            text: root.context !== null ? root.context.prompt : ""
            color: root.ink.primary
            font.family: Appearance.fontFamily
            font.pixelSize: Appearance.fontSizeBody
        }

        // The factor's words while it waits: shown once its module listens, their room kept before (nothing jumps).
        Row {
            visible: root._factorWaiting
            Layout.alignment: Qt.AlignHCenter
            spacing: Appearance.spacingXs
            opacity: root.context !== null && root.context.factorListening === true ? 1 : 0
            Behavior on opacity { NumberAnimation { duration: Appearance.durationNormal; easing.type: Appearance.easingType } }

            Icon {
                anchors.verticalCenter: parent.verticalCenter
                name: root.context !== null ? root.context.factorIcon : ""
                size: Appearance.fontSizeBody * 1.5
                color: root.ink.secondary
            }

            Text {
                anchors.verticalCenter: parent.verticalCenter
                width: Math.min(implicitWidth, root.fieldWidth - Appearance.fontSizeBody * 1.5 - Appearance.spacingXs)
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                text: root.context !== null ? root.context.factorText : ""
                color: root.ink.secondary
                font.family: Appearance.fontFamily
                font.pixelSize: Appearance.fontSizeBody
            }
        }

        // The field's place: the field, or, while a factor waits, the Password button over it.
        Item {
            Layout.alignment: Qt.AlignHCenter
            Layout.preferredWidth: root.fieldWidth
            Layout.preferredHeight: _secretField.implicitHeight

            AuthField {
                id: _secretField
                anchors.fill: parent
                enabled: root._fieldEnabled
                // Transparent, not hidden, while a factor waits: it keeps the focus and the first key typed.
                opacity: root._factorWaiting ? 0 : enabled ? 1 : 0.6
                secret: root.context === null
                    || TypeAhead.masked(root.context.awaiting, root.context.promptSecret, root.context.typedAhead)
                failed: root.context !== null && root.context.failureText !== ""
                frost: root.frost
                nested: root.nested
                placeholder: root._placeholder
                // A shown question already names the field.
                showPlaceholder: !(root.context !== null && root.context.awaiting && root.context.prompt !== "")
                onTextChanged: if (root.context !== null && root.context.secret !== text) root.context.setSecret(text)
                onAccepted: if (root.context !== null) root.context.submit()
                onNavigate: (delta) => {
                    if (root.context !== null && !root._nameEntry && !root.context.busy) root.context.moveSelection(delta);
                }
                onActiveFocusChanged: if (activeFocus) root._typingField = _secretField
                onTouched: root.fieldTouched()

                Row {
                    // No hidden button takes a click while the field is transparent.
                    visible: !root._factorWaiting
                    height: parent.height
                    spacing: Appearance.spacingXxs

                    // The on-screen keyboard's button (a11y.onScreenKeyboard not "never"): it opens or hides the card's keyboard.
                    OskToggleButton {
                        visible: root.oskButtonShown
                        anchors.verticalCenter: parent.verticalCenter
                        width: parent.height
                        height: width
                        open: root.oskOpen
                        onToggled: root.oskToggled()
                    }

                    // The submit arrow, or the progress ring while PAM verifies: turning while PAM answers, still while
                    // the session launches.
                    AuthSubmitButton {
                        anchors.verticalCenter: parent.verticalCenter
                        width: parent.height
                        height: width
                        ready: root.context !== null && root.context.secret !== "" && root._fieldEnabled && !root.context.locked
                        busy: root.context !== null && root.context.busy
                        spinning: root.context !== null && !root.context.launching
                        accessibleName: I18n.tr("shell.ui.greeter.submit")
                        onClicked: if (root.context !== null) root.context.submit()
                    }
                }
            }

            AuthChip {
                visible: root._factorWaiting
                anchors.centerIn: parent
                icon: "password"
                text: I18n.tr("shell.ui.greeter.factor.usePassword")
                frost: root.frost
                nested: root.nested
                Accessible.name: text
                onClicked: if (root.context !== null) root.context.choosePassword()
            }
        }

        // Status: what went wrong, PAM's own words, the notice, Caps Lock.
        ColumnLayout {
            // With nothing to say it takes no room, so the layout's rhythm has no phantom gap under the field.
            visible: root._hasStatus
            Layout.alignment: Qt.AlignHCenter
            Layout.preferredWidth: root.fieldWidth
            spacing: Appearance.spacingXs

            AuthStatusText {
                Layout.fillWidth: true
                text: root.context === null ? "" : root.context.fatalText !== "" ? root.context.fatalText
                    : root.context.failureText
                color: root._danger
                font.family: Appearance.fontFamily
                font.pixelSize: Appearance.fontSizeBody
                font.weight: Appearance.fontWeightMedium
            }

            AuthStatusText {
                Layout.fillWidth: true
                text: root.context === null ? "" : root.context.pamInfo
                color: root.context !== null && root.context.pamInfoIsError ? root._danger : root.ink.secondary
                font.family: Appearance.fontFamilySmall
                font.pixelSize: Appearance.fontSizeCaption
            }

            AuthStatusText {
                Layout.fillWidth: true
                text: root.context === null ? "" : root.context.noticeText
                color: root.ink.secondary
                font.family: Appearance.fontFamilySmall
                font.pixelSize: Appearance.fontSizeCaption
            }

            // While PAM answers, and then while the session starts: fixed texts, never animated.
            Text {
                visible: root.context !== null && root.context.busy
                Layout.fillWidth: true
                textFormat: Text.PlainText
                text: root.context !== null && root.context.launching ? I18n.tr("shell.ui.greeter.openingSession")
                    : I18n.tr("shell.ui.greeter.signingIn")
                horizontalAlignment: Text.AlignHCenter
                color: root.ink.secondary
                font.family: Appearance.fontFamilySmall
                font.pixelSize: Appearance.fontSizeCaption
            }

            AuthCapsLock {
                visible: root.context !== null && root.context.capsLock
                Layout.alignment: Qt.AlignHCenter
                ink: root.ink
                text: I18n.tr("shell.ui.greeter.capsLock")
            }
        }
    }
}

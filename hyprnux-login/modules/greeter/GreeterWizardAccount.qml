import QtQuick
import "../../services"
import "../../components/auth"
import "../../components"
import "wizard/WizardLayout.mjs" as WizardLayout

/**
 * The wizard's account screen: the full name (optional, shown as "Name"), the
 * user name (proposed from it until one is typed, WizardAccount), the password
 * typed twice and a switch that shows it. The state is the flow's
 * WizardAccount (`flow.account`): this item only draws it and hands what is
 * typed to it, a name or a password at a time.
 *
 * The password fields are plain text fields in password echo mode, and the
 * reveal switch only changes that echo, in the field itself. They offer no
 * clipboard path (AuthField.clipboard): no copy, cut, paste, select all,
 * middle click or selection. Their text is the field's own and the account's
 * (the one property that keeps it, WizardAccount); it is emptied when the
 * account tells the fields it was cleared. Nothing here shows or says a value:
 * the error line is an error key. Everything is drawn as plain text.
 *
 * When the account exists already (`locked`: a resumed first boot, or the
 * account was just made) its name is shown, not asked, and only the password
 * is: the name is plain text with a lock, never a field.
 *
 * Enter goes from a field to the next, and from the last to Next.
 *
 * Its height is `fullHeight` (the usual spacing, a two-line error line). Given
 * less (`room`, a short screen) it packs: tight spacing, a one-line error line
 * (`compactHeight`); given less than that, it scrolls, and the field that takes
 * the focus is scrolled into view.
 */
FocusScope {
    id: root

    /** The wizard's flow (WizardFlow). */
    property QtObject flow: null
    /** AuthFrost of the window (null: plain glass). */
    property Item frost: null
    /** The screen sits on a card: its surfaces are only overlays. */
    property bool nested: false
    /** The height the screen was given, px: under `fullHeight` it packs, under `compactHeight` it scrolls. */
    property real room: 1e9

    /** Enter in the last field: Next. */
    signal accepted()

    readonly property QtObject _account: root.flow !== null ? root.flow.account : null
    readonly property bool _locked: root._account !== null && root._account.locked
    readonly property bool _working: root.flow !== null && root.flow.working
    readonly property real _u: Appearance.textGrowth
    /** A colour for what went wrong: lighter in the dark theme, where the plain red is dim. */
    readonly property color _danger: Appearance.darkMode ? Qt.lighter(Appearance.danger, 1.25) : Appearance.danger

    /** The error line's height, two lines (the usual) or one (packed). */
    readonly property real _errorFull: Math.round(Appearance.fontSizeCaption * 2.6)
    readonly property real _errorTight: Math.round(Appearance.fontSizeCaption * 1.5)
    /** The rows asked: both names, or the shown name; the two passwords. */
    readonly property int _rows: root._locked ? 3 : 4
    readonly property var _heights: WizardLayout.accountHeights(root._rows, _confirm.implicitHeight,
        Appearance.spacingXs, Appearance.spacingXxs, root._errorFull, root._errorTight)
    /** The height with the usual spacing, and packed, px. */
    readonly property real fullHeight: root._heights.full
    readonly property real compactHeight: root._heights.compact
    readonly property bool _compact: WizardLayout.accountCompact(root.room, root.fullHeight)

    implicitHeight: root._compact ? root.compactHeight : root.fullHeight

    /** Puts the keyboard focus on the first field to fill: the full name, or the password when the name is set. */
    function focusFirst() {
        if (root._account === null) return;
        if (!root._locked && root._account.name === "") _fullName.forceActiveFocus(Qt.TabFocusReason);
        else _password.forceActiveFocus(Qt.TabFocusReason);
    }

    // The names follow the account (it fills them in when the screen opens); the passwords only empty.
    Connections {
        target: root._account
        ignoreUnknownSignals: true

        function onNameChanged() {
            if (_user.text !== root._account.name) _user.text = root._account.name;
        }
        function onFullNameChanged() {
            if (_fullName.text !== root._account.fullName) _fullName.text = root._account.fullName;
        }
        function onCleared() {
            _password.text = "";
            _confirm.text = "";
        }
    }

    Component.onCompleted: {
        if (root._account === null) return;
        _user.text = root._account.name;
        _fullName.text = root._account.fullName;
    }

    // The fields scroll when even the packed screen has no room; clipped only then (a focus ring is not cut otherwise).
    Flickable {
        id: _flick
        anchors.fill: parent
        contentWidth: width
        contentHeight: _column.implicitHeight
        readonly property bool _overflows: contentHeight > height + 0.5
        clip: _flick._overflows
        interactive: _flick._overflows
        boundsBehavior: Flickable.StopAtBounds
    }

    /** Scrolls a field that took the focus into view (only while the screen scrolls). */
    function _reveal(item: Item) {
        if (_flick._overflows)
            _flick.contentY = WizardLayout.revealY(item.y, item.height, _flick.contentY, _flick.height);
    }

    Column {
        id: _column
        parent: _flick.contentItem
        width: _flick.width
        spacing: root._compact ? Appearance.spacingXxs : Appearance.spacingXs

        AuthField {
            id: _fullName
            visible: !root._locked
            width: parent.width
            enabled: !root._working
            maxLength: 64
            frost: root.frost
            nested: root.nested
            failed: root._account !== null && root._account.fullNameErrorKey !== ""
            placeholder: I18n.tr("shell.ui.greeter.wizard.account.fullName")
            onActiveFocusChanged: if (activeFocus) root._reveal(_fullName)
            onTextChanged: {
                if (root._account !== null && root._account.fullName !== text) root._account.setFullName(text);
            }
            onAccepted: _user.forceActiveFocus(Qt.TabFocusReason)
        }

        AuthField {
            id: _user
            visible: !root._locked
            width: parent.width
            enabled: !root._working
            maxLength: 32
            frost: root.frost
            nested: root.nested
            failed: root._account !== null && root._account.nameErrorKey !== ""
            placeholder: I18n.tr("shell.ui.greeter.wizard.account.name")
            onActiveFocusChanged: if (activeFocus) root._reveal(_user)
            onTextChanged: {
                if (root._account !== null && root._account.name !== text) root._account.setName(text);
            }
            onAccepted: _password.forceActiveFocus(Qt.TabFocusReason)
        }

        // The account that exists: its name, plain text with a lock. Not a field.
        Row {
            visible: root._locked
            width: parent.width
            height: Math.round(44 * root._u)
            spacing: Appearance.spacingSm
            leftPadding: Appearance.spacingLg

            Icon {
                anchors.verticalCenter: parent.verticalCenter
                name: "lock"
                size: Math.round(18 * root._u)
                color: Appearance.textSecondary
            }

            Text {
                anchors.verticalCenter: parent.verticalCenter
                width: parent.width - parent.leftPadding - Math.round(18 * root._u) - Appearance.spacingSm
                textFormat: Text.PlainText
                elide: Text.ElideRight
                text: root._account !== null ? root._account.name : ""
                color: Appearance.textPrimary
                font.family: Appearance.fontFamily
                font.pixelSize: Appearance.fontSizeBody
                font.weight: Appearance.fontWeightMedium
            }
        }

        AuthField {
            id: _password
            width: parent.width
            enabled: !root._working
            secret: root._account === null || !root._account.reveal
            clipboard: false
            maxLength: 511
            frost: root.frost
            nested: root.nested
            failed: root._account !== null && root._account.passwordErrorKey !== ""
            placeholder: I18n.tr("shell.ui.greeter.wizard.account.password")
            onActiveFocusChanged: if (activeFocus) root._reveal(_password)
            onTextChanged: if (root._account !== null) root._account.setPassword(text)
            onAccepted: _confirm.forceActiveFocus(Qt.TabFocusReason)

            // The switch that shows what is typed, in the fields only.
            GreeterRevealToggle {
                id: _eye
                height: parent.height
                shown: root._account !== null && root._account.reveal
                label: I18n.tr("shell.ui.greeter.wizard.account.reveal")
                onToggled: root._toggle()
            }
        }

        AuthField {
            id: _confirm
            width: parent.width
            enabled: !root._working
            secret: root._account === null || !root._account.reveal
            clipboard: false
            maxLength: 511
            frost: root.frost
            nested: root.nested
            failed: root._account !== null && root._account.confirmErrorKey !== ""
            placeholder: I18n.tr("shell.ui.greeter.wizard.account.confirm")
            onActiveFocusChanged: if (activeFocus) root._reveal(_confirm)
            onTextChanged: if (root._account !== null) root._account.setConfirm(text)
            onAccepted: root.accepted()
        }

        // What is wrong, from a key: the line keeps its room so the screen does not jump.
        Text {
            width: parent.width
            height: root._compact ? root._errorTight : root._errorFull
            leftPadding: Appearance.spacingLg
            rightPadding: Appearance.spacingLg
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            elide: Text.ElideRight
            maximumLineCount: root._compact ? 1 : 2
            text: root._account !== null && root._account.errorKey !== "" ? I18n.tr(root._account.errorKey) : ""
            color: root._danger
            font.family: Appearance.fontFamilySmall
            font.pixelSize: Appearance.fontSizeCaption
        }
    }

    function _toggle() {
        if (root._account !== null && !root._working) root._account.setReveal(!root._account.reveal);
    }
}

import QtQuick
import "../../services"
import "../../components/auth"
import "../../components"
import "wizard/WizardLayout.mjs" as WizardLayout

/**
 * The wizard's disk passphrase screen: the new passphrase typed twice and a switch that shows it, under them a
 * note (it is asked at every start) and, set apart in the space under the error line, a callout in the theme's
 * warning colour (store it somewhere safe: a forgotten one cannot be recovered), both in every state of the step.
 * When the engine said the installer's temporary key does not open the disk, a field for the old one comes first,
 * with a line saying why (never once a change ran on the disk, or may have). There is nothing else to press: the
 * step is left by a successful change only (the installer's temporary key is never kept), and this
 * item asks the flow for nothing. While the engine works (the startup images are rebuilt, or a change whose reply
 * was lost is waited for) the error line says it can take minutes. After a change that failed part way, or whose
 * reply was lost, the fields are held as they are, for the wizard's Retry. The state is the flow's WizardPassphrase
 * (`flow.passphrase`): this item only draws it and hands what is typed to it.
 *
 * The three fields are plain text fields in password echo mode, and the reveal switch only changes that echo,
 * in the fields themselves. They offer no clipboard path (AuthField.clipboard): no copy, cut, paste, select
 * all, middle click or selection. Their text is the field's own and the passphrase state's; it is emptied when
 * the state tells the fields it was cleared. Nothing here shows or says a value: the error line is an error
 * key. Everything is drawn as plain text.
 *
 * Enter goes from a field to the next, and from the last to Next. Its height is `fullHeight` (with the old
 * passphrase's field, so the panel does not change size when it appears). Given less (`room`, a short screen)
 * it packs its spacing, and when that is not enough it scrolls, the field that takes the focus scrolled into
 * view.
 */
FocusScope {
    id: root

    /** The wizard's flow (WizardFlow). */
    property QtObject flow: null
    /** AuthFrost of the window (null: plain glass). */
    property Item frost: null
    /** The screen sits on a card: its surfaces are only overlays. */
    property bool nested: false
    /** The height the screen was given, px: under `fullHeight` it packs, then it scrolls. */
    property real room: 1e9

    /** Enter in the last field: Next. */
    signal accepted()

    readonly property QtObject _state: root.flow !== null ? root.flow.passphrase : null
    readonly property bool _working: root.flow !== null && root.flow.working
    /** The passphrase itself is being changed, or a lost change is waited for: the wait takes minutes. */
    readonly property bool _waiting: root.flow !== null
        && (root.flow.workingOp === "change_passphrase" || root.flow.resuming)
    readonly property bool _oldAsked: root._state !== null && root._state.oldAsked
    /** What is typed is held for Retry: the fields take nothing. */
    readonly property bool _held: root._state !== null && root._state.held
    /** A colour for what went wrong: lighter in the dark theme, where the plain red is dim. */
    readonly property color _danger: Appearance.darkMode ? Qt.lighter(Appearance.danger, 1.25) : Appearance.danger

    /** The error line's height, two lines (the usual) or one (packed). */
    readonly property real _errorFull: Math.round(Appearance.fontSizeCaption * 2.6)
    readonly property real _errorTight: Math.round(Appearance.fontSizeCaption * 1.5)
    readonly property real _gapFull: Appearance.spacingXs
    readonly property real _gapTight: Appearance.spacingXxs
    /**
     * The height with every part (the old passphrase's field too) and the usual spacing, px: three fields, the line
     * saying why the old one is asked, the note, the error line, the safe-place callout, and six gaps. Summed by hand,
     * so that packing the spacing never changes what the screen wants.
     */
    readonly property real fullHeight: 3 * _confirm.implicitHeight + _oldHint.implicitHeight + _note.implicitHeight
        + root._errorFull + _safePlace.implicitHeight + 6 * root._gapFull
    readonly property bool _compact: root.room < root.fullHeight

    implicitHeight: root.fullHeight

    /** Puts the keyboard focus on the first field to fill: the old passphrase when it is asked, else the new one. */
    function focusFirst() {
        if (root._state === null) return;
        if (root._oldAsked) _old.forceActiveFocus(Qt.TabFocusReason);
        else _passphrase.forceActiveFocus(Qt.TabFocusReason);
    }

    // The passphrases only empty.
    Connections {
        target: root._state
        ignoreUnknownSignals: true

        function onCleared() {
            _old.text = "";
            _passphrase.text = "";
            _confirm.text = "";
        }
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

    function _toggle() {
        if (root._state !== null && !root._working) root._state.setReveal(!root._state.reveal);
    }

    Column {
        id: _column
        parent: _flick.contentItem
        width: _flick.width
        spacing: root._compact ? root._gapTight : root._gapFull

        // The old passphrase, asked only once the engine said the install's temporary key does not open the disk.
        Column {
            id: _oldBlock
            visible: root._oldAsked
            width: parent.width
            spacing: _column.spacing

            Text {
                id: _oldHint
                width: parent.width
                leftPadding: Appearance.spacingLg
                rightPadding: Appearance.spacingLg
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                text: I18n.tr("shell.ui.greeter.wizard.passphrase.oldHint")
                color: Appearance.textSecondary
                font.family: Appearance.fontFamilySmall
                font.pixelSize: Appearance.fontSizeCaption
            }

            AuthField {
                id: _old
                width: parent.width
                enabled: !root._working && !root._held
                secret: root._state === null || !root._state.reveal
                clipboard: false
                maxLength: 511
                frost: root.frost
                nested: root.nested
                failed: root._state !== null && (root._state.oldErrorKey !== "" || root._state.sameErrorKey !== "")
                placeholder: I18n.tr("shell.ui.greeter.wizard.passphrase.old")
                onActiveFocusChanged: if (activeFocus) root._reveal(_oldBlock)
                onTextChanged: if (root._state !== null) root._state.setOld(text)
                onAccepted: _passphrase.forceActiveFocus(Qt.TabFocusReason)
            }
        }

        AuthField {
            id: _passphrase
            width: parent.width
            enabled: !root._working && !root._held
            secret: root._state === null || !root._state.reveal
            clipboard: false
            maxLength: 511
            frost: root.frost
            nested: root.nested
            failed: root._state !== null && root._state.passphraseErrorKey !== ""
            placeholder: I18n.tr("shell.ui.greeter.wizard.passphrase.new")
            onActiveFocusChanged: if (activeFocus) root._reveal(_passphrase)
            onTextChanged: if (root._state !== null) root._state.setPassphrase(text)
            onAccepted: _confirm.forceActiveFocus(Qt.TabFocusReason)

            // The switch that shows what is typed, in the fields only.
            GreeterRevealToggle {
                id: _eye
                height: parent.height
                shown: root._state !== null && root._state.reveal
                label: I18n.tr("shell.ui.greeter.wizard.passphrase.reveal")
                onToggled: root._toggle()
            }
        }

        AuthField {
            id: _confirm
            width: parent.width
            enabled: !root._working && !root._held
            secret: root._state === null || !root._state.reveal
            clipboard: false
            maxLength: 511
            frost: root.frost
            nested: root.nested
            failed: root._state !== null && root._state.confirmErrorKey !== ""
            placeholder: I18n.tr("shell.ui.greeter.wizard.passphrase.confirm")
            onActiveFocusChanged: if (activeFocus) root._reveal(_confirm)
            onTextChanged: if (root._state !== null) root._state.setConfirm(text)
            onAccepted: root.accepted()
        }

        // When the passphrase is asked: in every state of the step.
        Text {
            id: _note
            width: parent.width
            leftPadding: Appearance.spacingLg
            rightPadding: Appearance.spacingLg
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            text: I18n.tr("shell.ui.greeter.wizard.passphrase.note")
            color: Appearance.textSecondary
            font.family: Appearance.fontFamilySmall
            font.pixelSize: Appearance.fontSizeCaption
        }

        // What is wrong, from a key (or, while the engine works, that it takes a while): the line holds its room.
        Text {
            width: parent.width
            height: root._compact ? root._errorTight : root._errorFull
            leftPadding: Appearance.spacingLg
            rightPadding: Appearance.spacingLg
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            elide: Text.ElideRight
            maximumLineCount: root._compact ? 1 : 2
            text: root._waiting ? I18n.tr("shell.ui.greeter.wizard.passphrase.wait")
                : root._state !== null && root._state.errorKey !== "" ? I18n.tr(root._state.errorKey) : ""
            color: root._waiting ? Appearance.textSecondary : root._danger
            font.family: Appearance.fontFamilySmall
            font.pixelSize: Appearance.fontSizeCaption
        }

        // That a forgotten passphrase is lost with the files, set apart: a warning tint and glyph from the theme, the
        // sentence in the primary ink (it reads on the glass at any size). In every state of the step.
        Rectangle {
            id: _safePlace
            width: parent.width
            implicitHeight: Math.max(_safePlaceIcon.size, _safePlaceText.implicitHeight) + 2 * Appearance.spacingXs
            height: implicitHeight
            radius: Appearance.radiusMd
            color: Qt.alpha(Appearance.warning, 0.12)
            border.width: 1
            border.color: Qt.alpha(Appearance.warning, 0.5)

            Icon {
                id: _safePlaceIcon
                x: Appearance.spacingSm
                anchors.verticalCenter: parent.verticalCenter
                name: "warning"
                size: Math.round(Appearance.fontSizeBody * 1.2)
                color: Appearance.warning
            }

            Text {
                id: _safePlaceText
                x: _safePlaceIcon.x + _safePlaceIcon.size + Appearance.spacingXs
                width: parent.width - x - Appearance.spacingSm
                anchors.verticalCenter: parent.verticalCenter
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                text: I18n.tr("shell.ui.greeter.wizard.passphrase.safePlace")
                color: Appearance.textPrimary
                font.family: Appearance.fontFamilySmall
                font.pixelSize: Appearance.fontSizeCaption
                font.weight: Appearance.fontWeightMedium
            }
        }
    }
}

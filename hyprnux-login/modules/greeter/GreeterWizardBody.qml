import QtQuick
import "../../services"
import "../../components/auth"

/**
 * The part of the wizard that changes from step to step: a searchable list
 * (language, keyboard layout and variant, time zone), the computer name's
 * field, the disk passphrase's fields or the account's. Which one is the
 * flow's `stepId`. The body's height is the same for every step (the
 * tallest, the keyboard's list with its typing test), so the frame around
 * it never changes size under the user. When the panel is held to the room it
 * has (a short screen) the body is given less: a list shows fewer rows, the
 * account and passphrase screens pack their fields and then scroll.
 *
 * The typing test of the keyboard step is a plain field: what is typed in it
 * stays in the flow's memory, goes nowhere, and is cleared when the step is
 * left. Every string of the engine or of the user is drawn as plain text.
 */
FocusScope {
    id: root

    /** The wizard's flow (WizardFlow). */
    property QtObject flow: null
    /** AuthFrost of the window (null: plain glass). */
    property Item frost: null
    /** The body sits on a card: its surfaces are only overlays. */
    property bool nested: false
    /** How many rows the lists show at once. */
    property int visibleRows: 6

    /** Enter in a field, or a double click on a row: Next. */
    signal accepted

    /** The id of the step shown. */
    readonly property string _id: root.flow !== null ? root.flow.stepId : ""
    readonly property bool _listStep: root._id === "language" || root._id === "keyboard" || root._id === "timezone"
    readonly property bool _keyboard: root._id === "keyboard"

    /** Puts the keyboard focus on the step's first field. */
    function focusFirst() {
        if (root._listStep)
            _list.focusSearch();
        else if (root._id === "hostname")
            _hostname.forceActiveFocus(Qt.TabFocusReason);
        else if (root._id === "passphrase")
            _passphrase.focusFirst();
        else if (root._id === "account")
            _account.focusFirst();
    }

    readonly property real _u: Appearance.textGrowth

    // The list gives the keyboard's typing test the room it needs: the body is as tall on every step.
    // (The account's and the passphrase's full height, whatever their room: what the body wants never depends on
    // what it was given.)
    implicitHeight: Math.max(_list.fullHeight, _account.fullHeight, _passphrase.fullHeight)


    // -- A list --

    GreeterWizardList {
        id: _list
        visible: root._listStep
        enabled: root._listStep
        anchors.top: parent.top
        anchors.left: parent.left
        anchors.right: parent.right
        flow: root.flow
        frost: root.frost
        nested: root.nested
        visibleRows: root.visibleRows
        // The list takes what the body has (the panel may give it more than `visibleRows`) less the typing test.
        boxHeight: Math.max(_list.rowHeight, root.height - _list.searchHeight - Appearance.spacingXs
            - (root._keyboard ? _test.implicitHeight + Appearance.spacingSm : 0))
        onAccepted: root.accepted()
    }

    // -- The keyboard's typing test --

    AuthField {
        id: _test
        visible: root._keyboard
        enabled: root._keyboard
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.bottom: parent.bottom
        frost: root.frost
        nested: root.nested
        maxLength: 128
        placeholder: I18n.tr("shell.ui.greeter.wizard.keyboard.test")
        onTextChanged: if (root.flow !== null && root.flow.testText !== text)
            root.flow.setTestText(text)
        onAccepted: root.accepted()
    }

    Connections {
        target: root.flow
        ignoreUnknownSignals: true

        // Leaving the step clears it (the flow does); the field follows.
        function onTestTextChanged() {
            if (_test.text !== root.flow.testText)
                _test.text = root.flow.testText;
        }
        function onHostnameChanged() {
            if (_hostname.text !== root.flow.hostname)
                _hostname.text = root.flow.hostname;
        }
    }

    // -- The computer name --

    Column {
        visible: root._id === "hostname"
        enabled: root._id === "hostname"
        // In the middle of the room the lists would take, a little above the centre.
        anchors.verticalCenter: parent.verticalCenter
        anchors.verticalCenterOffset: -Math.round(parent.height * 0.12)
        anchors.left: parent.left
        anchors.right: parent.right
        spacing: Appearance.spacingXs

        AuthField {
            id: _hostname
            width: parent.width
            frost: root.frost
            nested: root.nested
            maxLength: 63
            failed: root.flow !== null && root.flow.hostnameErrorKey !== ""
            placeholder: I18n.tr("shell.ui.greeter.wizard.hostname.placeholder")
            Component.onCompleted: if (root.flow !== null)
                text = root.flow.hostname
            onTextChanged: if (root.flow !== null && root.flow.hostname !== text)
                root.flow.setHostname(text)
            onAccepted: root.accepted()
        }

        // What is wrong with the name, from a key and never from the name itself.
        Text {
            width: parent.width
            leftPadding: Appearance.spacingLg
            rightPadding: Appearance.spacingLg
            visible: root.flow !== null && root.flow.hostnameErrorKey !== ""
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            text: root.flow !== null && root.flow.hostnameErrorKey !== "" ? I18n.tr(root.flow.hostnameErrorKey) : ""
            color: Appearance.darkMode ? Qt.lighter(Appearance.danger, 1.25) : Appearance.danger
            font.family: Appearance.fontFamilySmall
            font.pixelSize: Appearance.fontSizeCaption
        }
    }

    // -- The account --

    GreeterWizardAccount {
        id: _account
        visible: root._id === "account"
        enabled: root._id === "account"
        anchors.verticalCenter: parent.verticalCenter
        anchors.left: parent.left
        anchors.right: parent.right
        // The room the body has: under the account's full height it packs its
        // fields (and scrolls under the packed one).
        room: root.height
        height: Math.min(implicitHeight, root.height)
        flow: root.flow
        frost: root.frost
        nested: root.nested
        onAccepted: root.accepted()
    }

    // -- The disk passphrase --

    GreeterWizardPassphrase {
        id: _passphrase
        visible: root._id === "passphrase"
        enabled: root._id === "passphrase"
        anchors.verticalCenter: parent.verticalCenter
        anchors.left: parent.left
        anchors.right: parent.right
        room: root.height
        height: Math.min(implicitHeight, root.height)
        flow: root.flow
        frost: root.frost
        nested: root.nested
        onAccepted: root.accepted()
    }
}

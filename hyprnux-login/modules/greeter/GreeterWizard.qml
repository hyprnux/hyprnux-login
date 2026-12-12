pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Layouts
import "../../services"
import "../../components/auth"
import "../../components"
import "../../components/motion"
import "wizard/WizardLayout.mjs" as WizardLayout

/**
 * The first-boot wizard's panel (docs/first-boot-wizard.md), shown instead of
 * the user area while the wizard is up: a frosted stepper card with the
 * progress dots of the steps on the route (skipped steps are not counted), the
 * step's round icon badge, its title and one line about it, the step's body
 * (GreeterWizardBody), the error line with its Retry, an "Applying…" line while
 * a request is in flight, and Back and Next. The state is the flow's
 * (WizardFlow), so every screen of a multi-screen login shows the same panel.
 *
 * The panel never grows past `maxHeight`, the room the card has above the
 * greeter's power buttons. On a short screen (720p) it first tightens its
 * padding and the gaps between its parts, then the badge and the body give way:
 * the lists show fewer rows, the account screen packs its fields and, if that
 * is not enough, scrolls. Where it fits (1080p) nothing is tightened.
 *
 * While the flow is not showing steps yet (it asks the engine for its first
 * answer) or has given up (the console takes over), the panel is a small
 * card with one line.
 *
 * Keyboard: the step's first field has the focus (`focusFirst()`), Enter in
 * a field is Next, Tab walks the fields, Retry, Back and Next, and Escape
 * (the card's) clears a search, else goes back. Everything an engine or a
 * user controls (list rows, names) is drawn as plain text.
 */
FrostSurface {
    id: root

    /** The wizard's flow (WizardFlow). */
    property QtObject flow: null
    /** The widest and the tallest the panel may be, px (`maxHeight`: the room above the power buttons). */
    property real maxWidth: Appearance.spacingXxl * 40
    property real maxHeight: Appearance.spacingXxl * 16

    readonly property real _u: Appearance.textGrowth
    readonly property bool _stepsShown: root.flow !== null && root.flow.phase === "wizard"
    readonly property real _pad: Appearance.spacingLg + Appearance.spacingXxs
    readonly property real _rowHeight: Math.round(40 * root._u)
    /** The round badge's size, px: WizardLayout.BADGE_SIZE, smaller on a short screen (down to `_badgeMin`). */
    readonly property real _badge: Math.round(WizardLayout.BADGE_SIZE * root._u)
    readonly property real _badgeMin: Math.round(WizardLayout.BADGE_MIN * root._u)

    // -- Size --

    /**
     * The room the panel's own parts take besides the list's rows, px: the padding, the badge, the header, the
     * search field and the list's frame, the buttons, and one error line (an estimate that errs high).
     */
    readonly property real _chrome: 2 * root._pad + Math.round(347 * root._u)
    /** How many rows the lists show: as many as fit, between three and a few. */
    readonly property int _rows: Math.max(3, Math.min(6, Math.floor((root.maxHeight - root._chrome) / root._rowHeight)))

    // The panel's height (WizardLayout): what its parts want, held to `maxHeight`. The parts are summed by hand
    // (not read from the layout) so that tightening them can never change what the panel wants.
    readonly property bool _errorShown: root.flow !== null && root.flow.errorKey !== ""
    /**
     * The gaps between the visible parts: the dots, the badge, the title, the
     * body, the error line (if any), the buttons.
     */
    readonly property int _gaps: root._errorShown ? 5 : 4
    readonly property real _partsHeight: _dots.implicitHeight + _badgeBox.implicitHeight + _titleBlock.implicitHeight
        + _body.implicitHeight + (root._errorShown ? _errorRow.implicitHeight : 0) + _buttonRow.implicitHeight
    /** What the panel wants, px, at the usual padding and gaps. */
    readonly property real _natural: 2 * root._pad + root._partsHeight + root._gaps * Appearance.spacingMd
    /** The same, with the tightest padding and gaps. */
    readonly property real _tightNatural: 2 * WizardLayout.verticalPad(root._pad, true, Appearance.spacingSm)
        + root._partsHeight + root._gaps * Appearance.spacingXs
    /** The panel wants more than it may have: padding and gaps tighten, then the badge and the body give way. */
    readonly property bool _cramped: root._stepsShown && WizardLayout.isCramped(root._natural, root.maxHeight)
    /**
     * What the tightest panel still wants beyond the room it was given, px:
     * the badge gives it way first, then the body.
     */
    readonly property real _shortage: root._stepsShown ? Math.max(0, root._tightNatural - root._targetHeight) : 0
    readonly property real _badgeHeight: WizardLayout.badgeHeight(root._shortage, root._badge, root._badgeMin)
    readonly property real _bodyHeight:
        WizardLayout.bodyHeight(_body.implicitHeight, root._shortage, root._badge, root._badgeMin)
    /** The body's drawn height: while the edge moves, it takes the difference between the drawn and the panel's height. */
    readonly property real _bodyDrawn: Math.max(0, root._bodyHeight + root.height - root._targetHeight)
    readonly property real _padY: WizardLayout.verticalPad(root._pad, root._cramped, Appearance.spacingSm)
    readonly property real _gap: root._cramped ? Appearance.spacingXs : Appearance.spacingMd

    width: Math.min(468 * root._u, root.maxWidth)
    /** The panel's height: the small card while the steps are prepared, then the steps' panel held to `maxHeight`. */
    readonly property real _targetHeight: !root._stepsShown ? 2 * root._pad + _state.implicitHeight
        : WizardLayout.panelHeight(root._natural, root._tightNatural, root.maxHeight)
    // The drawn height springs to the panel's once the steps have their first panel: « Preparing the setup… » gives way
    // to the first step at once. What is worked out above reads the panel's height, never the drawn one.
    height: root._targetHeight
    HeightSpring on height { ready: root._laidOut }
    // The greeter's radius, as its notice and session chip and the installer card.
    radius: Appearance.radiusLg

    Accessible.role: Accessible.Dialog
    Accessible.name: root._stepsShown ? root._title(root.flow.stepId) : ""

    // -- Focus --

    /** Puts the keyboard focus on the step's first field (Retry while the passphrases are held), else Back. */
    function focusFirst() {
        if (!root._stepsShown)
            return;
        let id = root.flow.stepId;
        if (id === "passphrase" && root.flow.passphrase.held && _retry.visible)
            _retry.forceActiveFocus(Qt.TabFocusReason);
        else if (id === "language" || id === "keyboard" || id === "timezone" || id === "hostname" || id === "passphrase"
                || id === "account")
            _body.focusFirst();
        else if (_back.enabled)
            _back.forceActiveFocus(Qt.TabFocusReason);
    }

    Connections {
        target: root.flow
        ignoreUnknownSignals: true

        function onStepIdChanged() {
            Qt.callLater(root.focusFirst);
        }
        function onKeyboardPartChanged() {
            Qt.callLater(root.focusFirst);
        }
        // A disabled button loses the focus while a request runs: the field takes it back.
        function onWorkingChanged() {
            if (!root.flow.working)
                Qt.callLater(root.focusFirst);
        }
    }

    Component.onCompleted: Qt.callLater(root.focusFirst)

    /** The steps have their first panel: from now on a change of the height springs. */
    property bool _laidOut: false

    // The steps' layouts and rows (the dots, the title, the body, the error line, the buttons) work out their heights
    // when the window prepares a frame: it lays every part out before it, until none moves, then says it is done. The
    // panel takes the height of its first frame with the steps and a width at once (its lines wrap to it). The
    // window's own signal, never a timer.
    Connections {
        target: root._stepsShown && !root._laidOut ? root.Window.window : null
        ignoreUnknownSignals: true

        function onAfterAnimating() {
            if (root.width > 0)
                root._laidOut = true;
        }
    }

    // -- What the step is called and said --

    /** The step's name (the steps list). */
    function _name(id: string): string {
        return id === "" ? "" : I18n.tr("shell.ui.greeter.wizard." + id + ".title");
    }

    /** The title of what is shown: the keyboard's second question has its own. */
    function _title(id: string): string {
        if (id === "keyboard" && root.flow !== null && root.flow.keyboardPart === "variant")
            return I18n.tr("shell.ui.greeter.wizard.keyboard.variantTitle");
        return root._name(id);
    }

    function _hint(id: string): string {
        if (id === "keyboard" && root.flow !== null && root.flow.keyboardPart === "variant")
            return I18n.tr("shell.ui.greeter.wizard.keyboard.variantHint");
        if (id === "account" && root.flow !== null && root.flow.account.locked)
            return I18n.tr("shell.ui.greeter.wizard.account.hintLocked");
        if (id === "passphrase" && root.flow !== null && root.flow.stepState === "done")
            return I18n.tr("shell.ui.greeter.wizard.passphrase.hintDone");
        // A step with no screen yet says so in the body; its hint would only repeat it.
        if (id === "" || (root.flow !== null && root.flow.placeholder)) return "";
        return I18n.tr("shell.ui.greeter.wizard." + id + ".hint");
    }

    function _icon(id: string): string {
        let icons = {
            language: "translate", keyboard: "keyboard", timezone: "clock", hostname: "desktop",
            passphrase: "lock-key", finish: "check-circle"
        };
        return icons[id] !== undefined ? icons[id] : "user";
    }

    /** What the wait says: a request that can take long (an apply) names what it is doing. */
    function _workingText(): string {
        if (root.flow === null) return "";
        let prefix = "shell.ui.greeter.wizard.";
        if (root.flow.workingStep !== "") return I18n.tr(prefix + "applyingStep." + root.flow.workingStep);
        if (["create_account", "set_password", "change_passphrase", "finish"].indexOf(root.flow.workingOp) >= 0)
            return I18n.tr(prefix + "working." + root.flow.workingOp);
        return I18n.tr(prefix + (root.flow.workingOp === "apply" ? "applying" : "loading"));
    }

    /** A colour for text that says something went wrong: lighter in the dark theme, where the plain red is dim. */
    readonly property color _danger: Appearance.darkMode ? Qt.lighter(Appearance.danger, 1.25) : Appearance.danger

    // -- Not showing steps: the first answer is awaited, or the console is next --

    Column {
        id: _state
        visible: !root._stepsShown
        anchors.verticalCenter: parent.verticalCenter
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.leftMargin: root._pad
        anchors.rightMargin: root._pad
        spacing: Appearance.spacingSm

        ProgressRing {
            id: _ring
            visible: root.flow !== null && root.flow.phase !== "giveup"
            anchors.horizontalCenter: parent.horizontalCenter
            size: Math.round(32 * root._u)
            value: 0.3
            color: Appearance.textPrimary

            RotationAnimation on rotation {
                running: _ring.visible && root.visible && !Appearance.reduceMotion
                from: 0
                to: 360
                duration: 900
                loops: Animation.Infinite
            }
        }

        Icon {
            visible: root.flow !== null && root.flow.phase === "giveup"
            anchors.horizontalCenter: parent.horizontalCenter
            name: "warning"
            size: Math.round(32 * root._u)
            color: root._danger
        }

        Text {
            width: parent.width
            horizontalAlignment: Text.AlignHCenter
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            text: root.flow !== null && root.flow.phase === "giveup" ? I18n.tr("shell.ui.greeter.wizard.giveUp")
                : I18n.tr("shell.ui.greeter.wizard.starting")
            color: Appearance.textPrimary
            font.family: Appearance.fontFamily
            font.pixelSize: Appearance.fontSizeBody
        }
    }

    // -- The step --

    ColumnLayout {
        id: _main
        visible: root._stepsShown
        x: root._pad
        y: root._padY
        width: parent.width - 2 * root._pad
        // The panel's height less the padding. Held to `maxHeight`, the badge
        // and the body give way (they alone shrink).
        height: root.height - 2 * root._padY
        spacing: root._gap

        // Every part but the badge and the body keeps its size; those two
        // have the heights worked out above (preferred = minimum: the layout
        // is never asked to shrink anything, which it does not do well when
        // over-constrained).

        // The dots of the steps on the route.
        Row {
            id: _dots
            Layout.alignment: Qt.AlignHCenter
            Layout.minimumHeight: implicitHeight
            spacing: Appearance.spacingXs

            Repeater {
                model: root.flow !== null ? root.flow.steps : []

                Rectangle {
                    id: _dot

                    required property var modelData

                    width: _dot.modelData.position === "current" ? 24 : 8
                    height: 8
                    radius: 4
                    color: _dot.modelData.position === "todo" ? Appearance.borderEmphasis : Appearance.accentStrong

                    Behavior on width {
                        NumberAnimation {
                            duration: Appearance.durationNormal
                            easing.type: Appearance.easingType
                        }
                    }
                }
            }
        }

        // A round badge with the step's icon; on a short screen it shrinks (to `_badgeMin`).
        Item {
            id: _badgeBox
            Layout.alignment: Qt.AlignHCenter
            Layout.minimumHeight: root._badgeHeight
            Layout.preferredHeight: root._badgeHeight
            implicitWidth: root._badge
            implicitHeight: root._badge

            Rectangle {
                anchors.centerIn: parent
                height: parent.height
                width: height
                radius: width / 2
                color: Appearance.accentAlpha(Appearance.darkMode ? 0.34 : 0.26)

                Icon {
                    anchors.centerIn: parent
                    name: root._icon(root.flow !== null ? root.flow.stepId : "")
                    size: parent.width * 0.5
                    color: Appearance.textPrimary
                }
            }
        }

        // The title and the one line about the step.
        ColumnLayout {
            id: _titleBlock
            Layout.fillWidth: true
            Layout.minimumHeight: implicitHeight
            spacing: Appearance.spacingXxs

            Text {
                Layout.fillWidth: true
                horizontalAlignment: Text.AlignHCenter
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                text: root._title(root.flow !== null ? root.flow.stepId : "")
                color: Appearance.textPrimary
                font.family: Appearance.fontFamily
                font.pixelSize: Appearance.fontSizeHeadingLarge
                font.weight: Appearance.fontWeightSemibold
            }

            Text {
                Layout.fillWidth: true
                visible: text !== ""
                horizontalAlignment: Text.AlignHCenter
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                text: root._hint(root.flow !== null ? root.flow.stepId : "")
                color: Appearance.textSecondary
                font.family: Appearance.fontFamily
                font.pixelSize: Appearance.fontSizeBody
            }

            // A step the install filled in: it is shown for a check, not asked.
            Row {
                visible: root.flow !== null && root.flow.stepState === "confirm"
                Layout.alignment: Qt.AlignHCenter
                Layout.topMargin: Appearance.spacingXxs
                spacing: Appearance.spacingXs

                Icon {
                    anchors.verticalCenter: parent.verticalCenter
                    name: "check-circle"
                    size: Appearance.fontSizeCaption * 1.3
                    color: Appearance.success
                }

                Text {
                    anchors.verticalCenter: parent.verticalCenter
                    textFormat: Text.PlainText
                    text: I18n.tr("shell.ui.greeter.wizard.confirm")
                    color: Appearance.textSecondary
                    font.family: Appearance.fontFamilySmall
                    font.pixelSize: Appearance.fontSizeCaption
                }
            }
        }

        // The step itself.
        GreeterWizardBody {
            id: _body
            Layout.fillWidth: true
            Layout.preferredHeight: root._bodyDrawn
            Layout.minimumHeight: root._bodyDrawn
            // Cut at its edge while it is shorter than its height: the parts below it stay inside the panel.
            clip: root._bodyDrawn < root._bodyHeight
            flow: root.flow
            frost: root.frost
            nested: true
            visibleRows: root._rows
            onAccepted: root.flow.next()
        }

        // What went wrong, and a way to try again.
        RowLayout {
            id: _errorRow
            visible: root._errorShown
            Layout.alignment: Qt.AlignHCenter
            Layout.maximumWidth: parent.width
            Layout.minimumHeight: implicitHeight
            spacing: Appearance.spacingSm

            Text {
                Layout.fillWidth: true
                horizontalAlignment: Text.AlignHCenter
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                text: root.flow !== null && root.flow.errorKey !== "" ? I18n.tr(root.flow.errorKey) : ""
                color: root._danger
                font.family: Appearance.fontFamily
                font.pixelSize: Appearance.fontSizeBody
                font.weight: Appearance.fontWeightMedium
            }

            AuthChip {
                id: _retry
                visible: root.flow !== null && root.flow.canRetry
                enabled: root.flow !== null && !root.flow.working
                Layout.alignment: Qt.AlignVCenter
                Layout.preferredWidth: implicitWidth
                Layout.preferredHeight: implicitHeight
                frost: root.frost
                nested: true
                icon: "arrow-clockwise"
                text: I18n.tr("shell.ui.greeter.wizard.retry")
                onClicked: root.flow.retry()
            }
        }

        // Back, what is happening, Next.
        RowLayout {
            id: _buttonRow
            Layout.fillWidth: true
            Layout.minimumHeight: implicitHeight
            spacing: Appearance.spacingSm

            AuthChip {
                id: _back
                // The first step has nothing before it.
                visible: root.flow !== null && (root.flow.stepNumber > 1 || root.flow.keyboardPart === "variant")
                enabled: root.flow !== null && root.flow.canBack
                Layout.alignment: Qt.AlignVCenter
                Layout.preferredWidth: implicitWidth
                Layout.preferredHeight: implicitHeight
                frost: root.frost
                nested: true
                icon: "arrow-left"
                text: I18n.tr("shell.ui.greeter.wizard.back")
                onClicked: root.flow.back()
            }

            // A request is running: the buttons wait.
            Row {
                visible: root.flow !== null && root.flow.working
                Layout.fillWidth: true
                Layout.alignment: Qt.AlignVCenter
                layoutDirection: Qt.LeftToRight
                spacing: Appearance.spacingXs

                ProgressRing {
                    id: _busyRing
                    anchors.verticalCenter: parent.verticalCenter
                    size: Math.round(16 * root._u)
                    value: 0.3
                    color: Appearance.textSecondary

                    RotationAnimation on rotation {
                        running: _busyRing.visible && root.visible && !Appearance.reduceMotion
                        from: 0
                        to: 360
                        duration: 900
                        loops: Animation.Infinite
                    }
                }

                Text {
                    anchors.verticalCenter: parent.verticalCenter
                    textFormat: Text.PlainText
                    text: root._workingText()
                    color: Appearance.textSecondary
                    font.family: Appearance.fontFamilySmall
                    font.pixelSize: Appearance.fontSizeCaption
                }
            }

            Item {
                visible: root.flow === null || !root.flow.working
                Layout.fillWidth: true
            }

            GreeterButton {
                id: _next
                enabled: root.flow !== null && root.flow.canNext
                Layout.alignment: Qt.AlignVCenter
                Layout.preferredWidth: implicitWidth
                Layout.preferredHeight: implicitHeight
                primary: true
                // The last card (the computer name's, else the account's): its button says what it does.
                readonly property bool _last: root.flow !== null && root.flow.isLast
                text: I18n.tr("shell.ui.greeter.wizard." + (_next._last ? "done" : "next"))
                onClicked: root.flow.next()
            }
        }
    }
}

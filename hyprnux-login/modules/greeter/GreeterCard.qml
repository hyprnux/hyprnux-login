pragma ComponentBehavior: Bound

import QtQuick
import Qt5Compat.GraphicalEffects
import "../../services"
import "../../components/auth"
import "../../components/osk"
import "../../components/osk/OskMode.js" as OskMode
import "GreeterText.js" as GreeterText
import "wizard/WizardLayout.mjs" as WizardLayout

/**
 * One screen's login content: the clock on top (with the logo, the machine
 * name and the admin's message around it), the user area (GreeterUserArea:
 * avatars, name, password field, status lines), the power buttons, the
 * layout switcher and, when greeter.json lists other sessions, the session
 * picker (GreeterSessionChip, next to the layout switcher). Fills its window; every screen that shows the card has
 * one, all bound to the same `context` (GreeterContext, or a stand-in with
 * its properties).
 *
 * Three styles, chosen by `context.style` (greeter.json `look.style`):
 *   sonoma  big thin clock, the user area in the lower third (the default)
 *   lock    a smaller clock, the user area mid-screen on the backdrop, the buttons in the corners
 *   card    one frosted card holding the user area and the buttons
 *
 * Until the legal notice is accepted (`legalPending`), GreeterLegal takes the
 * user area's place and the area is not even visible: no field can take a
 * key. The first-boot wizard (`wizardPending`, GreeterWizard) takes it the
 * same way once the notice, if any, is accepted, and the layout is sonoma's
 * while it is up. When the screen is `folded` (ambient), the user area, the notice and
 * the buttons fade out but stay mapped, so a first key both wakes and types;
 * a pointer catcher over everything makes the first click wake the screen and
 * nothing else (it could otherwise press a power button nobody sees).
 *
 * Arrival (once, when the window has shown its first frame (`arrive()`) and the
 * backdrop has begun to fade in from the boot splash's colour (`backdropLit`)):
 * the clock starts 350 ms into the backdrop's 500 ms fade, so the two overlap,
 * and the user area follows it; both fade in and slide up 16 px. Every duration
 * is 0 under reduceMotion.
 *
 * On-screen keyboard (greeter.json a11y.onScreenKeyboard, OskMode): the
 * keyboard button in the password field opens it at the bottom of the
 * screen, a touch on a field opens it too, or it is open from the start.
 * Everything else lays out above it (`_floor`): the user area, the card,
 * the chips and the power buttons rise while it is open. It types into the
 * field that last had the focus, never takes the focus itself, and hides
 * while folded, under the legal notice and once the session launches.
 *
 * The texts and icons drawn straight on the backdrop (the clock block, the
 * account's name, the status lines, the buttons' captions) take the ink the
 * backdrop needs (AuthInk): over the plain colour, light on a dark one and
 * dark on a light one whatever the theme; over a picture, the theme's. What
 * sits on a surface (the field, the chips, the notice, the wizard, and
 * everything on the card in the card style) keeps the theme's.
 *
 * The admin's texts (message, machine name, legal notice) sit on the
 * backdrop and the notice's own panel, in their own style: never in a
 * field-like box, never as a placeholder or a field label, never in the
 * user area (an admin must not be able to stage a fake password field).
 *
 * Every string a user, an admin or PAM controls (names, prompts, messages)
 * is drawn as plain text. Everything is reachable from the keyboard: Left/Right move
 * between avatars (in an empty field, or with the focus on one), Tab walks
 * the avatars, the field and the buttons, Enter submits, Escape backs out.
 */
FocusScope {
    id: root

    /** The shared state (GreeterContext). */
    property QtObject context: null
    /** The backdrop (its own window) has started to fade in from the boot splash's colour: the arrival is timed from here. */
    property bool backdropLit: true
    /** The backdrop shows a picture (loaded), not the plain colour: the ink follows (AuthInk). */
    property bool backdropPicture: false

    implicitWidth: Appearance.spacingXxl * 40
    implicitHeight: Appearance.spacingXxl * 25

    readonly property real _u: Appearance.textGrowth
    /**
     * The style (look.style): "sonoma", "lock" or "card". While the first-boot wizard has the screen the
     * layout is sonoma's whatever the look says: the wizard draws its own panel, and the card's footer
     * is laid out against the user area it replaces.
     */
    readonly property string _style: root._wizardShown ? "sonoma"
        : root.context !== null ? root.context.style : "sonoma"
    readonly property bool _sonoma: root._style === "sonoma"
    readonly property bool _card: root._style === "card"
    /**
     * A short screen (720p, 768p): the logo goes and the clock shrinks, so the
     * user area (and the legal notice) fit between the clock and the bottom. The
     * first-boot wizard always has it so: its lists want the room.
     */
    readonly property bool _compact: root.height < 820 * root._u || root._wizardShown

    // -- The three styles' numbers --

    readonly property real _timeSize: root._sonoma ? 112 : root._card ? 56 : 72
    readonly property int _timeWeight: root._sonoma ? Font.ExtraLight : Font.Light
    /** The chosen avatar and the others, px. */
    readonly property real _chosen: root._sonoma ? 96 : root._card ? 88 : 80
    readonly property real _others: root._sonoma ? 64 : root._card ? 60 : 48
    readonly property real _cardWidth: 360 * root._u
    readonly property real _cardRadius: 28 * Appearance.roundness
    /** Inside the card (card style): the padding, the round buttons' size. */
    readonly property real _pad: Appearance.spacingLg + Appearance.spacingXxs
    /** Card style: the space on each side of the hairline above the footer, and between the clock and the card. */
    readonly property real _footGap: Appearance.spacingMd + Appearance.spacingXxs
    readonly property real _clockGap: 40 * root._u
    readonly property real _cardButton: Math.round(36 * root._u)
    readonly property real _fieldWidth: root._sonoma ? 240 * root._u : root._card ? root._cardWidth - 2 * root._pad : 280 * root._u

    // -- State --

    /** The legal notice is up: it replaces the user area. */
    readonly property bool _legalShown: root.context !== null && root.context.legalPending
    /** The first-boot wizard has the screen (after the legal notice, if any): its panel replaces the user area. */
    readonly property bool _wizardShown: root.context !== null && root.context.wizardPending && !root._legalShown
    /** Not folded away (ambient). */
    readonly property bool _awake: root.context === null || !root.context.folded
    /** Folded, or just woken: the first input only wakes, it never presses a button. */
    readonly property bool _locked: !root._awake || _wakeGrace.running
    /** How far a folded panel has slid down, px: 0 awake, a small drop folded. Instant under reduceMotion (the tokens are 0). */
    property real _shift: root._awake ? 0 : Appearance.spacingMd
    Behavior on _shift { NumberAnimation { duration: Appearance.durationSlow; easing.type: Appearance.easingType } }

    // -- On-screen keyboard --

    readonly property string _oskMode: OskMode.mode(root.context !== null ? root.context.onScreenKeyboard : undefined)
    /** Whether the keyboard is open (shown while the user area is). */
    property bool _oskOpen: OskMode.openAtStart(root._oskMode)
    readonly property bool _oskShown: root._oskOpen && root._awake && !root._legalShown && !root._wizardShown
        && root.context !== null && !root.context.launching
    /** The room the open keyboard takes at the bottom, px (0 closed). */
    property real _oskInset: root._oskShown ? _osk.height + Appearance.spacingLg : 0
    Behavior on _oskInset { NumberAnimation { duration: Appearance.durationNormal; easing.type: Appearance.easingType } }

    // -- Where things are --

    /** The bottom everything else lays out against: the screen's, or the open keyboard's top. */
    readonly property real _floor: root.height - root._oskInset
    /** The lowest the user area or notice may reach: above the bottom buttons, with a gap. */
    readonly property real _bottomLimit: root._floor - Appearance.spacingXl
        - (root._card ? 0 : root._sonoma ? _power.height : Math.max(_power.height, _chip.height)) - Appearance.spacingMd
    /** Under the clock column, with its gap. */
    readonly property real _clockBottom: _clock.y + _clock.height + (root._compact ? Appearance.spacingMd : Appearance.spacingXl)
    /**
     * The open keyboard leaves no room for the clock and the user area
     * (a short screen): the clock steps aside until it closes. The card
     * style keeps it, its card already sits right under it.
     */
    readonly property bool _crowded: root._oskShown && !root._card && root._clockBottom + _area.height > root._bottomLimit
    /** The clock is away: no room for it above the open keyboard. */
    readonly property bool _clockAside: root._crowded
    /** Where the user area, notice or wizard starts at the highest: under the clock column, or the top when aside. */
    readonly property real _belowClock: root._clockAside ? Appearance.spacingXl : root._clockBottom
    property real _clockShown: root._clockAside ? 0 : 1
    Behavior on _clockShown { NumberAnimation { duration: Appearance.durationNormal; easing.type: Appearance.easingType } }
    /** The session picker has something to pick from (and no legal notice is waiting). */
    readonly property bool _sessionsShown: root.context !== null && root.context.showsSessionChip && !root._legalShown
    readonly property bool _hasFooter: root.context !== null && (root.context.showPowerButtons || root.context.showsLayoutSwitcher || root.context.showsSessionChip)
    /**
     * Card style with a picker: the footer has two rows, the chips (layout, session) on
     * top and the power buttons under them, since the card is too narrow for a session
     * name next to both.
     */
    readonly property bool _footerTwoRows: root._card && root.context !== null && root.context.showsSessionChip
    /** Card style: the card's height, and its top (fixed while the content grows: the card grows downwards). */
    readonly property real _panelHeight: 2 * root._pad + _area.height
        + (root._hasFooter ? 2 * root._footGap + Appearance.hairline + root._cardButton : 0)
        + (root._footerTwoRows && root.context.showPowerButtons ? root._cardButton + Appearance.spacingXs : 0)
    /** Card style: the clock sits right above the card, so the card's top only depends on the clock's height, never its place. */
    readonly property real _panelY: Math.max(_clock.height + root._clockGap + Appearance.spacingMd,
                                             Math.min(Math.round(root.height * 0.42), root._bottomLimit - root._panelHeight))
    /** The user area's top: sonoma and lock keep it fixed while the content grows downwards. */
    readonly property real _areaY: root._card ? root._panelY + root._pad
        : Math.max(root._belowClock, Math.min(Math.round(root.height * (root._sonoma ? 0.63 : 0.44)), root._bottomLimit - _area.height))

    // -- Arrival --

    /** 0 to 1: the clock's and the user area's fade in. */
    property real _clockIn: 0
    property real _stageIn: 0
    property bool _arrived: false

    /** The window has its first frame. */
    function arrive() {
        root._windowUp = true;
    }

    property bool _windowUp: false
    readonly property bool _canArrive: root._windowUp && root.backdropLit
    // Once, when both the window and the backdrop's fade are under way.
    on_CanArriveChanged: {
        if (!root._canArrive || root._arrived) return;
        root._arrived = true;
        _arrival.start();
    }

    SequentialAnimation {
        id: _arrival

        // The backdrop's fade from the boot splash's colour (500 ms, GreeterScreen) is already under way: the clock joins it towards its end.
        PauseAnimation { duration: Appearance.reduceMotion ? 0 : 350 }
        ParallelAnimation {
            NumberAnimation {
                target: root; property: "_clockIn"; to: 1
                duration: Appearance.reduceMotion ? 0 : 400; easing.type: Easing.OutCubic
            }
            SequentialAnimation {
                PauseAnimation { duration: Appearance.reduceMotion ? 0 : 80 }
                NumberAnimation {
                    target: root; property: "_stageIn"; to: 1
                    duration: Appearance.reduceMotion ? 0 : 400; easing.type: Easing.OutCubic
                }
            }
        }
    }

    // -- Focus --

    /** Take the keyboard focus for the notice's button, or the user area's field. */
    function takeFocus() {
        root._focusField();
    }

    function _focusField() {
        // The screens are off: the catcher keeps the keyboard until they are on.
        if (_sleepCatcher.asleep) {
            _sleepCatcher.hold();
            return;
        }
        if (root._legalShown) {
            _legal.focusAgree();
            return;
        }
        if (root._wizardShown) {
            _wizard.focusFirst();
            return;
        }
        _area.focusField();
    }

    on_LegalShownChanged: Qt.callLater(root._focusField)
    on_WizardShownChanged: Qt.callLater(root._focusField)
    Component.onCompleted: root._focusField()

    Connections {
        target: root.context
        ignoreUnknownSignals: true

        function onFocusRequested() { root._focusField(); }
        // Woken: the first input only wakes for a moment (_locked).
        function onFoldedChanged() {
            if (root.context.folded) {
                _sessionChip.dismiss();
                // Whatever had the focus (a power button…) hands it back: a key
                // must not press it in the dark.
                Qt.callLater(root._focusField);
            } else {
                _wakeGrace.restart();
            }
        }
    }

    // The field's enabled state changed: it takes the focus back (a disabled item loses it). The password field stays
    // on while a submit waits on greetd, so it keeps the keyboard then.
    readonly property bool _fieldEnabled: root.context !== null && !root.context.launching
        && root.context.fatalText === ""
    on_FieldEnabledChanged: Qt.callLater(root._focusField)
    readonly property bool _nameEntry: root.context !== null && root.context.nameEntry
    on_NameEntryChanged: Qt.callLater(root._focusField)

    // Caps Lock changes its state on the key: the context asks Hyprland again.
    Keys.onPressed: (event) => {
        if (event.key === Qt.Key_CapsLock && root.context !== null) root.context.refreshKeyboard();
    }
    Keys.onReleased: (event) => {
        if (event.key === Qt.Key_CapsLock && root.context !== null) root.context.refreshKeyboard();
    }

    // Escape backs out, wherever the focus is (also when the field is disabled); an open session list closes first.
    Shortcut {
        sequence: "Escape"
        context: Qt.WindowShortcut
        onActivated: if (!_sessionChip.dismiss() && root.context !== null) root.context.back()
    }

    // -- The ink: the clock and the texts on the backdrop take what the backdrop needs, not the theme's --

    AuthInk {
        id: _ink
        backdropColor: root.context !== null ? root.context.look.background.color : ""
        pictureShown: root.backdropPicture
    }

    // The theme's own, for what sits on the card (the card style's user area and buttons).
    AuthInk {
        id: _themeInk
    }

    // -- The blurred copy of the backdrop the frosted surfaces show (nothing without frost) --

    AuthFrost {
        id: _frost
        anchors.fill: parent
        baseColor: root.context !== null ? root.context.look.background.color : "transparent"
        picture: root.context !== null && root.context.look.background.mode === "image" && root.context.look.background.image
            ? "file://" + root.context.look.background.image : ""
        widthFactor: root.context !== null ? root.context.pictureWidthFactor : 1
        fillMode: root.context !== null ? root.context.pictureFillMode : Image.PreserveAspectCrop
        active: root.context !== null && root.context.frost
    }

    // -- Clock, and what the admin put around it: they stay when folded --

    GreeterClockBlock {
        id: _clock
        ink: _ink
        anchors.horizontalCenter: parent.horizontalCenter
        y: root._card ? Math.round(root._panelY - root._clockGap - _clock.height) : Math.round(root.height * (root._sonoma ? 0.06 : 0.12))
        context: root.context
        compact: root._compact
        dateFirst: root._sonoma
        logoSize: Math.round(44 * root._u)
        timeWeight: root._timeWeight
        timeSize: root._compact ? Math.round(Math.min(root._timeSize * root._u * 0.8, root.height * 0.13))
            : Math.round(root._timeSize * root._u)

        opacity: root._clockIn * root._clockShown
        visible: opacity > 0
        transform: Translate { y: (1 - root._clockIn) * 16 }
    }

    // -- Everything else, arriving together --

    Item {
        id: _stage
        anchors.fill: parent
        opacity: root._stageIn
        transform: Translate { y: (1 - root._stageIn) * 16 }

        // The fold and wake: fades and drops a little, with the lock screen's easing.
        Item {
            anchors.fill: parent
            opacity: root._awake ? 1 : 0
            transform: Translate { y: root._shift }
            Behavior on opacity { NumberAnimation { duration: Appearance.durationNormal; easing.type: Appearance.easingType } }

            // Card style: the card, with a soft shadow where nothing else gives it an edge.
            RectangularGlow {
                x: _panel.x
                y: _panel.y + Appearance.spacingXs
                width: _panel.width
                height: _panel.height
                visible: _panel.visible && root.context !== null && root.context.frost
                glowRadius: Appearance.spacingXl
                spread: 0
                cornerRadius: root._cardRadius + glowRadius
                color: Qt.rgba(0, 0, 0, Appearance.darkMode ? 0.45 : 0.18)
            }

            FrostSurface {
                id: _panel
                visible: root._card && !root._legalShown
                x: Math.round((root.width - width) / 2)
                y: root._panelY
                width: root._cardWidth
                height: root._panelHeight
                frost: _frost
                radius: root._cardRadius
                tintAlpha: 0.4
                tintAlphaLight: 0.62
                // Light theme: the card's lower edge would dissolve into the picture, so a bright outer line and a faint inner shade define it.
                borderColor: Appearance.darkMode ? Appearance.borderSubtle : Qt.rgba(1, 1, 1, 0.55)

                Rectangle {
                    anchors.fill: parent
                    anchors.margins: Appearance.hairline
                    radius: root._cardRadius - Appearance.hairline
                    color: "transparent"
                    border.width: Appearance.hairline
                    border.color: Qt.rgba(0, 0, 0, 0.06)
                    visible: !Appearance.darkMode
                }
            }

            // Card style: the hairline between the user area and the footer.
            Rectangle {
                visible: _panel.visible && root._hasFooter
                x: _panel.x + root._pad
                y: _area.y + _area.height + root._footGap
                width: _panel.width - 2 * root._pad
                height: Appearance.hairline
                color: Appearance.borderSubtle
            }

            // -- The user area: not visible under the legal notice (no field may take a key then) --

            GreeterUserArea {
                id: _area
                ink: root._card ? _themeInk : _ink
                visible: !root._legalShown && !root._wizardShown
                x: Math.round((root.width - width) / 2)
                y: root._areaY
                width: root._card ? root._fieldWidth : Math.max(root._fieldWidth, Math.min(root.width * 0.8, Appearance.spacingXxl * 14))
                context: root.context
                frost: _frost
                nested: root._card
                chosen: root._chosen * root._u
                others: root._others * root._u
                fieldWidth: root._fieldWidth
                maxRowWidth: root._card ? root._fieldWidth : root.width * 0.8
                keepAnchor: !root._card
                oskButtonShown: OskMode.buttonShown(root._oskMode)
                oskOpen: root._oskShown
                onOskToggled: if (!root._locked) root._oskOpen = !root._oskOpen
                onFieldTouched: if (OskMode.opensOnTouch(root._oskMode)) root._oskOpen = true
            }

            // -- The legal notice: instead of the user area, until accepted --

            GreeterLegal {
                id: _legal
                x: Math.round((root.width - width) / 2)
                y: Math.max(root._belowClock, Math.min(Math.round((root.height - height) / 2 + root.height * 0.04), root._bottomLimit - height))
                frost: _frost
                // Card style: the notice is the card changing its content.
                radius: root._card ? root._cardRadius : Appearance.radiusLg
                tintAlpha: root._card ? 0.4 : 0.38
                tintAlphaLight: root._card ? 0.62 : 0.58
                title: root.context !== null ? root.context.legalTitle : ""
                text: root.context !== null ? root.context.legalText : ""
                maxWidth: root.width * 0.9
                // 45% of the screen at most, and never so tall that "I agree" reaches
                // the bottom buttons (nor shorter than about three lines).
                maxTextHeight: Math.max(Appearance.fontSizeBody * 4.5,
                                        Math.min(root.height * 0.45, root._bottomLimit - root._belowClock - _legal.chromeHeight))
                locked: root._locked

                // Fades out on acceptance; folded it only turns transparent (the fold above), and the button keeps the focus.
                visible: root._legalShown || opacity > 0
                opacity: root._legalShown ? 1 : 0
                Behavior on opacity { NumberAnimation { duration: Appearance.durationNormal; easing.type: Appearance.easingType } }

                onAccepted: if (root.context !== null) root.context.acceptLegal()
            }

            // -- The first-boot wizard: instead of the user area, until the machine is set up --

            GreeterWizard {
                id: _wizard
                visible: root._wizardShown
                x: Math.round((root.width - width) / 2)
                y: Math.max(root._belowClock, Math.min(Math.round((root.height - height) / 2 + root.height * 0.04),
                                                       root._bottomLimit - height))
                flow: root.context !== null ? root.context.wizard : null
                frost: _frost
                maxWidth: root.width * 0.92
                maxHeight: WizardLayout.maxHeight(root._bottomLimit, root._belowClock, Appearance.spacingXxl * 5)
            }

            // -- Keyboard layout: bottom left (lock), the card's footer (card), top right (sonoma) --

            AuthChip {
                id: _chip
                // In the card's footer it goes with the card: not under the legal notice.
                visible: root.context !== null && root.context.showsLayoutSwitcher && !(root._card && root._legalShown)
                // Sonoma: top right, the session chip (if any) in the corner and this one left of it. The
                // slot is kept while the legal notice hides the session chip, so this one never jumps.
                x: root._card ? _panel.x + root._pad
                    : root._sonoma ? root.width - Appearance.spacingXl - width
                        - (root.context !== null && root.context.showsSessionChip ? _sessionChip.width + Appearance.spacingXs : 0)
                    : Appearance.spacingXl
                y: root._card ? _area.y + _area.height + 2 * root._footGap + Appearance.hairline + (root._cardButton - height) / 2
                    : root._sonoma ? Appearance.spacingXl : root._floor - Appearance.spacingXl - height
                frost: _frost
                nested: root._card
                icon: "keyboard"
                text: root.context !== null ? GreeterText.layoutShort(root.context.activeLayout) : ""
                Accessible.name: I18n.tr("shell.ui.greeter.keyboard.switch", { layout: root.context !== null ? root.context.activeLayout : "" })
                onClicked: if (!root._locked) root.context.switchLayout()
            }

            // -- Session picker: right of the layout chip in all three styles, so Tab (layout chip first) goes left to right --

            // A click anywhere else closes an open list (and does nothing more).
            MouseArea {
                anchors.fill: parent
                z: 10
                enabled: _sessionChip.open
                acceptedButtons: Qt.AllButtons
                onPressed: _sessionChip.dismiss()
            }

            GreeterSessionChip {
                id: _sessionChip
                z: 11
                visible: root._sessionsShown
                // Card: the first footer row, after the layout chip. Sonoma: the top right corner. Lock: after the layout chip (bottom left).
                x: root._card ? _panel.x + root._pad + (_chip.visible ? _chip.width + Appearance.spacingXs : 0)
                    : root._sonoma ? root.width - Appearance.spacingXl - width
                    : Appearance.spacingXl + (_chip.visible ? _chip.width + Appearance.spacingXs : 0)
                y: root._card ? _area.y + _area.height + 2 * root._footGap + Appearance.hairline + (root._cardButton - height) / 2
                    : root._sonoma ? Appearance.spacingXl : root._floor - Appearance.spacingXl - height
                choices: root.context !== null ? root.context.sessionChoices : []
                currentId: root.context !== null ? root.context.sessionId : ""
                frost: _frost
                nested: root._card
                opensUp: !root._sonoma && !root._card
                alignRight: root._sonoma
                maxChipWidth: root._card ? _panel.width - 2 * root._pad - (_chip.visible ? _chip.width + Appearance.spacingXs : 0) : 0
                maxListHeight: Math.max(Math.round(120 * root._u), Math.min(root.height * 0.6,
                    opensUp ? y - Appearance.spacingXl - Appearance.spacingXs : root._floor - y - height - Appearance.spacingXl - Appearance.spacingXs))
                locked: root._locked
                onChosen: (id) => root.context.chooseSession(id)
            }

            // -- Power: bottom right (lock), the card's footer (card), bottom centre with labels (sonoma) --

            Row {
                id: _power
                visible: root.context !== null && root.context.showPowerButtons && !(root._card && root._legalShown)
                spacing: root._sonoma ? Appearance.spacingXs : root._card ? Appearance.spacingXs : Appearance.spacingSm
                x: root._card ? (root._footerTwoRows ? Math.round(_panel.x + (_panel.width - width) / 2) : _panel.x + _panel.width - root._pad - width)
                    : root._sonoma ? Math.round((root.width - width) / 2) : root.width - Appearance.spacingXl - width
                y: root._card ? _area.y + _area.height + 2 * root._footGap + Appearance.hairline + (root._footerTwoRows ? root._cardButton + Appearance.spacingXs : 0)
                    : root._floor - Appearance.spacingXl - height

                // Sonoma: equal cells as wide as the widest caption in this language (80 at least), so the buttons
                // sit evenly and no caption is cut.
                readonly property real _cell: {
                    let w = Math.round(80 * root._u);
                    for (let i = 0; i < _powerButtons.count; i++) {
                        let button = _powerButtons.objectAt(i);
                        if (button) w = Math.max(w, Math.ceil(button.captionWidth) + Appearance.spacingSm);
                    }
                    return w;
                }

                // An Instantiator, not a Repeater: the buttons are its own QObject children (`parent` puts them in the
                // row), so they go down with the card. A Repeater's have no QObject parent: when the login screen quits,
                // Quickshell 0.3.2 runs their bindings again on the ink and the frost, which go first, with JavaScript
                // stopped ("Unable to assign [undefined]").
                Instantiator {
                    id: _powerButtons
                    model: [
                        { icon: "moon", key: "sleep" },
                        { icon: "arrow-clockwise", key: "restart" },
                        { icon: "power", key: "shutdown" }
                    ]

                    GreeterRoundButton {
                        id: _button
                        required property var modelData
                        parent: _power
                        icon: _button.modelData.icon
                        text: I18n.tr("shell.ui.greeter.power." + _button.modelData.key)
                        ink: root._card ? _themeInk : _ink
                        diameter: root._sonoma ? Math.round(44 * root._u) : root._card ? root._cardButton : Math.round(40 * root._u)
                        labelMode: root._sonoma ? "always" : "hover"
                        cellWidth: root._sonoma ? _power._cell : 0
                        frost: _frost
                        nested: root._card
                        onClicked: if (!root._locked) root.context.power(_button.modelData.key)
                    }
                }
            }
        }
    }

    // -- The on-screen keyboard: bottom centre, on the screen's frost --

    Item {
        id: _oskBox
        anchors.horizontalCenter: parent.horizontalCenter
        anchors.bottom: parent.bottom
        anchors.bottomMargin: Appearance.spacingLg
        width: _osk.width
        height: _osk.height
        // Arrives with the user area (open from the start), then fades as it opens and hides.
        property real _shown: root._oskShown ? 1 : 0
        Behavior on _shown { NumberAnimation { duration: Appearance.durationNormal; easing.type: Appearance.easingType } }
        visible: opacity > 0
        opacity: _oskBox._shown * root._stageIn

        FrostSurface {
            anchors.fill: parent
            frost: _frost
            radius: Appearance.radiusLg
        }

        OnScreenKeyboard {
            id: _osk
            enabled: root._oskShown
            width: Math.min(implicitWidth, root.width - 2 * Appearance.spacingLg)
            height: implicitHeight
            target: _area.oskTarget
            layout: root.context !== null && root.context.activeLayout !== "" ? root.context.activeLayout : "us"
            onSubmitted: _area.oskEnter()
            onDismissed: root._oskOpen = false
        }
    }

    // -- Waking --

    // The key that turns the screens back on goes nowhere: the catcher holds the keyboard while they are
    // off, and gives it back to the field (the notice's button, the wizard's page) when they are on.
    GreeterSleepCatcher {
        id: _sleepCatcher
        context: root.context
        onWoke: Qt.callLater(root._focusField)
    }

    // A pointer that moves over the card turns the screens on; the first position heard is no movement.
    HoverHandler {
        onPointChanged: if (hovered) _sleepCatcher.pointerAt(point.position.x, point.position.y)
        onHoveredChanged: if (!hovered) _sleepCatcher.pointerLeft()
    }

    // Right after a wake-up the pointer catcher and the buttons still refuse
    // input for a moment (see _locked).
    Timer {
        id: _wakeGrace
        interval: 400
    }

    // Topmost: while folded, and just after, a click reaches nothing below
    // (it could press a power button nobody sees); it only wakes the screen.
    MouseArea {
        anchors.fill: parent
        z: 100
        enabled: root._locked
        acceptedButtons: Qt.AllButtons
        hoverEnabled: true
        // A click turns the screens on (it takes no focus, so the catcher would keep the keyboard).
        onPressed: if (root.context !== null && root.context.screenAsleep) root.context.screensOn()
    }
}

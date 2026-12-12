import QtQuick
import Quickshell
import Quickshell.Io
import Quickshell.Hyprland
import Quickshell.Wayland
import Quickshell.Services.Greetd
import "../../services"
import "../../components/auth/LockPamLogic.js" as LockPamLogic
import "../../components/auth/FailureMessage.js" as FailureMessage
import "TypeAhead.js" as TypeAhead
import "CardScreen.js" as CardScreen
import "GreeterCommands.js" as Commands
import "GreeterText.js" as GreeterText
import "../../services/keyboard/KeyboardLogic.js" as KeyboardLogic
import "../../components/osk/OskMode.js" as OskMode
import "LastUser.js" as LastUser
import "SessionChoice.js" as SessionChoice
import "UserList.js" as UserList
import "LoginFactors.js" as LoginFactors
import "wizard"
import "wizard/WizardLists.mjs" as WizardLists

/**
 * The login screen's shared state (docs/hyprnux-login.md, « The greeter contract »): one instance
 * for every screen's card. It owns the user list, the selected user, the
 * secret buffer, the greetd conversation (answers and prompts through
 * LockPamLogic, shared with the lock screen), the 10 s silence watchdog,
 * the readiness file, `last-user`, the launch call (the built-in constant or
 * one validated listed entry, SessionChoice.launchFor), made once the screens
 * have faded to the boot splash's colour (`blackout`, GreeterHandoff), the keyboard
 * state, the idle screen-off, the ambient fold, the legal notice gate, the
 * session choice and the power buttons. The only files written are « What it may write »'s
 * (ready, `last-user`, `last-session`, the factors' skip flags); the only commands run come from
 * GreeterCommands.
 *
 * Conversation:
 *   - a session opens on submit and the typed password answers PAM's first
 *     secret question; a later question is shown (`prompt`) and answered by
 *     the next submit;
 *   - a failure never restarts anything: the next conversation starts on the
 *     user's next submit.
 *
 * Factors (LoginFactors.js, docs/hyprnux-login.md « Signing in with a finger »): an account chosen in the list that a
 * factor's users file names gets a conversation opened for that factor at once, with no password; the field steps
 * aside for a few words and a Password button (`factorWaiting`). Before every createSession each factor's skip flag
 * is written and read back: empty for the factor's own conversation, the account's name for one opened by a typed
 * password. greetd stays deaf while the module waits (measured: a cancel or a new createSession gets no answer until
 * its delay), so nothing is sent to it then: a wait the login no longer wants (another account, Escape) is
 * `_abandoned` and cancelled at its next word, the next conversation waiting for that (`_pendingUser`), the watchdog
 * meanwhile bounded by the module's delay and a margin. The Password button, or any key, shows the field; what is
 * typed answers the password question PAM asks in the same conversation once the factor is over. At that question a
 * refused factor says so and leaves the field; a wait that timed out starts again unless the password was chosen; one
 * that ended at once (no reader, nothing enrolled) never does: the password it is.
 *
 * Legal notice (`legal.enabled`): until acceptLegal(), no greetd conversation
 * starts: every action returns early and _create(),
 * the only createSession call, refuses. The acceptance lives in memory only:
 * it is never written, never logged, and asked again at every start.
 *
 * First-boot wizard (greeter.json `firstBoot`, only on a machine the engine is
 * armed on): the screen asks the engine for `status` before anything else, and
 * while the wizard is asking, showing or giving up (`wizardPending`) it is
 * gated exactly like the legal notice: no greetd conversation starts, every
 * action returns early and _create() refuses. The flow (WizardFlow) says
 * when the machine needs no wizard (already configured: the normal login
 * takes over) and when the engine failed (`giveUp`: the greeter shows a line,
 * then exits 69, which asks for the console assistant, « Exit codes of `qs` »). When the engine took a
 * keyboard other than the compositor's (greeter.json's first layout and variant, read once at start, then the last
 * one handed over), the compositor is handed it (`keyboardRetarget`, GreeterKeyboardHandOver: one `hyprctl eval`,
 * read back) and the wizard goes on with no restart. When it cannot be (`restartNeeded`), the greeter exits 75 at
 * once, writing and sending nothing more: the launcher starts the login again on the keyboard the engine rendered,
 * and the new greeter asks `status` where the wizard is. When the last
 * request, `finish`, goes through the engine has ended: the flow leaves
 * wizard mode, the normal login takes over and, if the wizard made the
 * account, opens its session with the name and the password the user typed
 * (_wizardHandOff). The legal notice, when there
 * is one, comes first: the wizard's panel waits for it.
 *
 * Ambient fold ("veille", like the lock screen): after `screen.ambientAfter`
 * seconds without input the cards fold away (`folded`) and only the clock and
 * the message stay. The conversation is kept; a half-typed password is not.
 *
 * Session choice: with a `sessions` list in greeter.json, every entry checked
 * again (SessionChoice.parse), the picker offers Hyprnux and those;
 * `sessionId` is the one chosen on screen, else the account's remembered one
 * (`last-session`, only while `users.rememberLast`), else Hyprnux. The launch
 * takes its arguments from SessionChoice.launchFor() only. In name entry
 * ("Other…", or no list) no remembered session applies and none is written: a
 * typed name never touches an account's `last-session` line.
 *
 * Nothing here logs a response, the secret or a name.
 *
 * `secret` and `typedName` are what the fields show: cards write them
 * through setSecret()/setName().
 */
Scope {
    id: root

    /** GreeterConfig.parse()'s config (greeter.json, already valid). */
    required property var config

    // -- Config --

    readonly property bool showList: root.config.users.showList
    readonly property bool rememberLast: root.config.users.rememberLast
    readonly property var avatars: root.config.users.avatars
    readonly property var layouts: root.config.keyboard.layouts
    readonly property var look: root.config.look
    /**
     * How much wider than the screen the backdrop's picture is drawn, its left edge on the screen's: the desktop's
     * panorama on its first workspace (look.background.overshoot), so signing in moves nothing.
     */
    readonly property real pictureWidthFactor: 1 + root.look.background.overshoot / 100
    /** How the backdrop's picture fits that frame, as the desktop's fill (look.background.fill): cropped or stretched. */
    readonly property int pictureFillMode: root.look.background.fill === "stretch" ? Image.Stretch : Image.PreserveAspectCrop
    readonly property int offAfter: root.config.screen.offAfter
    readonly property int ambientAfter: root.config.screen.ambientAfter

    // -- Look: what the card shows around the clock (all plain text, admin-controlled) --

    /** look.message: one line of admin text under the clock ("" for none). */
    readonly property string message: root.look.message
    /** The machine's name, when look.showHostname asks for it and /etc/hostname holds a valid one. */
    readonly property string hostname: root.look.showHostname ? GreeterText.hostname(_hostnameFile.text()) : ""
    /** The big clock's Qt date-format pattern. */
    readonly property string timePattern: GreeterText.timePattern(root.look.clock.format, I18n.locale.timeFormat(Locale.ShortFormat))
    readonly property bool showDate: root.look.clock.showDate
    readonly property string logoMode: root.look.logo.mode
    /** The validated logo file (image mode), or "". */
    readonly property string logoImage: root.look.logo.image !== null ? root.look.logo.image : ""
    readonly property bool showPowerButtons: root.config.power.showButtons

    // -- Session choice --

    /** The extra sessions greeter.json lists, each checked again (SessionChoice.parse); empty: no picker. */
    readonly property var sessions: SessionChoice.parse(root.config.sessions)
    /** The picker is shown: at least one session besides Hyprnux. */
    readonly property bool showsSessionChip: root.sessions.length > 0
    /** What the picker lists: [{ id, label }], Hyprnux first. */
    readonly property var sessionChoices: SessionChoice.choices(root.sessions)
    /**
     * The session that would open: the one chosen on screen, else the selected
     * account's remembered one, else Hyprnux. Always an id SessionChoice.launchFor() accepts.
     */
    readonly property string sessionId: root._sessionPick !== "" ? root._sessionPick
        : SessionChoice.pickDefault(root.sessions, root.nameEntry ? "" : SessionChoice.rememberedFor(root._lastSessions, root.selectedUser))

    // -- Style --

    /** look.style: the screen's layout, "sonoma" (default), "lock" or "card" (GreeterCard draws it). */
    readonly property string style: root.look.style
    /**
     * The surfaces draw their own frosted copy of the backdrop: nothing else
     * blurs behind them (no hyprglass). With the plugin loaded this is off
     * and the real glass draws under the alpha-masked shapes.
     */
    readonly property bool frost: !Appearance.blurAvailable

    // -- Which screen shows the card (screen.card) --

    readonly property string cardMode: root.config.screen.card
    /**
     * The output that shows the card, or "" for every output (also while
     * Hyprland's monitors are not known, or none has a Quickshell screen:
     * never zero cards).
     */
    readonly property string cardScreenName: CardScreen.pick(root.cardMode,
        Hyprland.monitors.values.map(m => ({ name: m.name, id: m.id })),
        Hyprland.focusedMonitor ? Hyprland.focusedMonitor.name : "",
        root._screenNames())

    /** The names of the outputs Quickshell has a screen for (a list property: index and length only). */
    function _screenNames(): var {
        let names = [];
        let screens = Quickshell.screens;
        for (let i = 0; i < screens.length; i++) names.push(screens[i].name);
        return names;
    }

    // -- Legal notice (legal.*) --

    /** The notice's title and text; a generic one when greeter.json left either empty (fails closed). */
    readonly property string legalTitle: root.config.legal.title !== "" ? root.config.legal.title : I18n.tr("shell.ui.greeter.legal.genericTitle")
    readonly property string legalText: root.config.legal.text !== "" ? root.config.legal.text : I18n.tr("shell.ui.greeter.legal.genericText")
    /** The notice is enabled and not accepted yet: nothing else may happen. */
    readonly property bool legalPending: root.config.legal.enabled && !root._legalAccepted

    // -- First-boot wizard (firstBoot.*) --

    /** The wizard's flow: inactive (no `firstBoot` in greeter.json) on a machine that is set up. */
    readonly property QtObject wizard: _wizard
    /** The wizard is asking the engine, showing its steps or giving up: nothing else may happen. */
    readonly property bool wizardPending: _wizard.active
    /** No greetd conversation may start: the legal notice or the wizard has the screen. */
    readonly property bool conversationBlocked: root.legalPending || root.wizardPending

    /** A locale's own name for the language list ("Français", "France"), from Qt's locale data. */
    function _languageNames(id: string): var {
        let tag = WizardLists.languageTag(id);
        if (tag === "") return ({});
        let locale = Qt.locale(tag);
        return { language: locale.nativeLanguageName, territory: locale.nativeTerritoryName };
    }

    /** The greeter's own name for a keyboard layout, "" when its catalogue has none. */
    function _layoutName(id: string): string {
        let key = "shell.ui.greeter.wizard.layoutName." + id;
        return I18n.has(key) ? I18n.tr(key) : "";
    }

    WizardFlow {
        id: _wizard
        socketPath: root.config.firstBoot !== undefined ? root.config.firstBoot.socket : ""
        catalogTags: I18n.catalogTags
        uiLanguage: I18n.language
        currentLayout: root.layouts.length > 0 ? root.layouts[0].layout : ""
        currentVariant: root.layouts.length > 0 ? root.layouts[0].variant : ""
        defaultVariantLabel: I18n.tr("shell.ui.greeter.wizard.keyboard.defaultVariant")
        languageNames: id => root._languageNames(id)
        layoutName: id => root._layoutName(id)
        // The engine did not answer as it should: a line on screen, then exit 69 (the console assistant).
        onGiveUp: _giveUp.start()
        // The engine took another keyboard than the compositor runs: hand it over (no restart)...
        onKeyboardRetarget: (layout, variant) => _keyboardHandOver.handOver(layout, variant)
        // ... and when that does not go through, start again on it (exit 75, a relaunch).
        onRestartNeeded: Qt.exit(75)
        // The first boot is over, its phase with it: the login takes the new account's name and password.
        onLoginReady: root._wizardHandOff()
    }

    // The wizard's language is the whole greeter's while it is known (the row selected on its language step, then the
    // one chosen there, or the one the install recorded): every text, number and date follows it at once. Until then,
    // the greeter's own.
    Binding {
        target: I18n
        property: "sessionLocale"
        value: _wizard.displayLocale
        when: _wizard.displayLocale !== ""
    }

    // The keyboard handed to the login's compositor: the answer goes back to the wizard, and the layout chip reads it again.
    GreeterKeyboardHandOver {
        id: _keyboardHandOver
        onDone: ok => {
            if (ok) root.refreshKeyboard();
            _wizard.keyboardRetargeted(ok);
        }
    }

    /**
     * The hand-off of the first boot: the wizard's phase is over (`wizardPending` is false, so a conversation
     * may start) and its account has its password. The login opens its one greetd session for that name and
     * answers PAM's first question with that password, exactly as a typed submit does (`_typed`, which PAM's
     * answer or a failure empties); the wizard holds nothing afterwards. The user list read at start does not
     * have the new account, so the name is entered, not picked. The password is never kept here besides `_typed`.
     */
    function _wizardHandOff() {
        let handOff = _wizard.takeHandOff();
        if (handOff === null) return;
        if (root.showList) root.otherMode = true;
        root.typedName = handOff.name;
        root._openFor(handOff.name, handOff.password, "");
        handOff = null;
    }

    // -- Users --

    readonly property var users: UserList.parse(_passwdFile.text(), _shellsFile.text(),
                                                root.config.users.uidMin, root.config.users.uidMax, root.config.users.hidden)

    /** The selected user's account name ("" while none is, or in name entry). */
    property string selectedUser: ""
    /** "Other…" was chosen (showList only): a name field takes the list's place. */
    property bool otherMode: false
    property string typedName: ""

    /** A name field is shown: no list, or "Other…". */
    readonly property bool nameEntry: !root.showList || root.otherMode
    readonly property string targetUser: root.nameEntry ? root.typedName.trim() : root.selectedUser
    /** Index of the selected user in `users`; users.length for "Other…". */
    readonly property int selectedIndex: root.otherMode ? root.users.length : root.users.findIndex(u => u.name === root.selectedUser)

    /** The validated avatar file of an account, or "". */
    function avatarOf(name: string): string {
        return UserList.avatarPath(root.avatars, name);
    }

    // -- What the cards show --

    /** The shared field content. */
    property string secret: ""
    /** A submitted password waits on PAM. */
    readonly property bool busy: root._submitted
    /**
     * Something was typed while a submit waited on greetd (the field stays on and keeps the focus, so no key is
     * lost): the field shows it masked, whatever greetd asks next, until it is sent or dropped.
     */
    readonly property bool typedAhead: root._ahead
    /** PAM asks a question that waits for the user's answer. */
    readonly property bool awaiting: root._conv.awaiting
    /** That question as PAM words it ("" for the password itself). */
    readonly property string prompt: root._conv.prompt
    readonly property bool promptSecret: root._conv.promptSecret
    /** PAM's last information or error ("The account is locked…"). */
    readonly property string pamInfo: root._conv.info
    readonly property bool pamInfoIsError: root._conv.infoIsError
    /**
     * Why the last attempt failed (our own wording, never greetd's). A locked account (pam_faillock) says so, with
     * the minutes left, for as long as that account is chosen and the lock lasts, whatever is typed meanwhile.
     */
    readonly property string failureText: root._lockShown
        ? (root._lockMinutes > 0 ? I18n.tr("shell.ui.greeter.failure.locked", { count: root._lockMinutes })
            : I18n.tr("shell.ui.greeter.failure.lockedNoEnd"))
        : root._failureKey === "" ? "" : I18n.tr(root._failureKey)
    /** The chosen account is locked for some minutes more (an estimate from PAM's own count): no attempt is sent. */
    readonly property bool locked: root._lockShown && root._lockMinutes > 0
    /**
     * The chosen account signs in with a factor (LoginFactors) and the login waits for it: the password field steps
     * aside for the factor's words and a Password button, until the password is chosen (the button, a key, a refused
     * factor or one that could not wait).
     */
    readonly property bool factorWaiting: root._factorRow !== null && !root._passwordMode && !root.locked
        && !root._launching && !root._fatal && !root.conversationBlocked
    /** The factor's module said it waits, for this account: the reader listens now. */
    readonly property bool factorListening: root.factorWaiting && root._factorHeld && root._factorListened
        && root._conversationUser === root.selectedUser
    /** The factor's few words ("Place your finger") and its glyph. */
    readonly property string factorText: root._factorRow !== null ? I18n.tr(root._factorRow.waitingKey) : ""
    readonly property string factorIcon: root._factorRow !== null ? root._factorRow.icon : ""
    /** The previous session ended right after it started (shown once, at start). */
    readonly property string noticeText: !root._noticeShown ? ""
        : root._noticeName !== "" ? I18n.tr("shell.ui.greeter.notice.sessionEnded", { name: root._noticeName })
        : I18n.tr("shell.ui.greeter.notice.sessionEndedGeneric")
    /** The session is being started: nothing moves any more (« Talking to greetd »). */
    readonly property bool launching: root._launching
    /** How far the screens have faded to the boot splash's colour, 0 to 1: before the session starts, and back if the start fails (GreeterHandoff). */
    readonly property real blackout: _handoff.level
    /** Greetd went silent: the screen is about to hand over to the text login. */
    readonly property string fatalText: root._fatal ? I18n.tr("shell.ui.greeter.silent") : ""

    readonly property bool capsLock: KeyboardLayout.capsLock
    readonly property string activeLayout: KeyboardLayout.activeKeymap
    readonly property bool showsLayoutSwitcher: KeyboardLogic.showsSwitcher(root.layouts)
    /** When the cards offer the on-screen keyboard (a11y.onScreenKeyboard: "never", "touch" or "always", OskMode). */
    readonly property string onScreenKeyboard: OskMode.mode(root.config.a11y.onScreenKeyboard)

    /**
     * The ambient fold: idle for `screen.ambientAfter` seconds and nothing new
     * to read (a legal notice waiting for its "I agree", or the first-boot
     * wizard, is never folded away under the reader's eyes). The cards fade out (they stay mapped, so a first key both
     * wakes and types); the clock and the message stay.
     */
    readonly property bool folded: root.ambientAfter > 0 && _ambient.isIdle && !_holdAwake.running
        && !root.busy && !root._launching && !root._fatal && !root.legalPending && !root.wizardPending

    /** A card asks its field to take the focus back. */
    signal focusRequested()

    /**
     * The screens went off after `screen.offAfter` (the IdleMonitor below): the key that turns them on again is
     * dropped (GreeterSleepCatcher). Input coming back does not lower it, since that news may come before
     * or after the key; only the card does, with `screensOn`, at that first key, a click, a touch or a pointer that
     * moved. It only drops a key: it never answers greetd nor starts anything.
     */
    property bool screenAsleep: false

    /** The screens are on: the next key is typed. */
    function screensOn() {
        root.screenAsleep = false;
    }

    // -- Actions --

    /** The picker's choice: only an id the picker lists is taken (anything else changes nothing). */
    function chooseSession(id: string) {
        if (root.conversationBlocked || root._launching) return;
        if (!root.sessionChoices.some(c => c.id === id)) return;
        root._sessionPick = id;
        root.focusRequested();
    }

    /** "I agree": lifts the legal notice, once, and lets the first conversation start. */
    function acceptLegal() {
        if (!root.legalPending) return;
        root._legalAccepted = true;
        root._hold();
        root.focusRequested();
    }

    function selectUser(name: string) {
        if (root.conversationBlocked || !root.showList || root._launching) return;
        if (name === root.selectedUser && !root.otherMode) {
            // The chosen account again: back to its factor when the password had been chosen.
            if (root._factorRow !== null && root._passwordMode) {
                root._toFactor();
                root.focusRequested();
            }
            return;
        }
        root._reset();
        root.otherMode = false;
        root.selectedUser = name;
        root._passwordMode = false;
        // Each account has its own default session.
        root._sessionPick = "";
        root._maybeOpenFactor();
        root.focusRequested();
    }

    function chooseOther() {
        if (root.conversationBlocked || !root.showList || root._launching || root.otherMode) return;
        root._reset();
        root.otherMode = true;
        root.typedName = "";
        root._passwordMode = false;
        root._sessionPick = "";
        root.focusRequested();
    }

    /** The Password button under a factor's words: the field, at once; the factor's conversation goes on. */
    function choosePassword() {
        if (root.conversationBlocked || root._launching || root._factorRow === null) return;
        root._passwordMode = true;
        root.focusRequested();
    }

    /** One step along the avatars and "Other…" (clamped). */
    function moveSelection(delta: int) {
        if (root.conversationBlocked || !root.showList) return;
        let target = UserList.step(root.users.length + 1, Math.max(0, root.selectedIndex), delta);
        if (target < 0) return;
        if (target === root.users.length) root.chooseOther();
        else root.selectUser(root.users[target].name);
    }

    /**
     * Escape: the wizard's own Back while it is up (a search first); for an account with a factor, back to the factor
     * (it goes on waiting if it still does); else drop a running conversation, else leave "Other…", else clear the field.
     */
    function back() {
        if (root.legalPending || root._launching) return;
        if (root.wizardPending) {
            _wizard.escapeKey();
            return;
        }
        if (root._factorRow !== null) {
            if (root._passwordMode) {
                root._toFactor();
            } else {
                // Already waiting for the factor: only the field empties.
                root._dropAhead();
                root.secret = "";
            }
            root.focusRequested();
            return;
        }
        if (root._conversationOpen() || root._conv.awaiting || root._submitted) {
            root._reset();
        } else if (root.otherMode) {
            root._reset();
            root.otherMode = false;
        } else {
            root.secret = "";
        }
        root.focusRequested();
    }

    function setSecret(text: string) {
        if (root.conversationBlocked || text === root.secret) return;
        root.secret = text;
        if (text === "") {
            root._ahead = false;
            return;
        }
        // A key during a factor's wait chooses the password: the field shows what was typed.
        if (root.factorWaiting) root._passwordMode = true;
        if (root._submitted) root._ahead = true;
        root._noticeShown = false;
        root._failureKey = "";
    }

    function setName(text: string) {
        if (root.conversationBlocked || text === root.typedName) return;
        root.typedName = text;
        root._noticeShown = false;
        root._failureKey = "";
    }

    /**
     * Enter on the password field. An empty field is never sent (it would count as a failed attempt). While a submit
     * still waits on greetd, Enter is only held (once) for greetd's next question (_answerAhead).
     */
    function submit() {
        if (root.conversationBlocked || root._launching || root.secret === "") return;
        if (root._submitted) {
            root._heldSubmit = true;
            return;
        }
        root._ahead = false;
        if (root._conv.awaiting) {
            let r = LockPamLogic.answer(root._conv, root.secret);
            root._conv = r.state;
            root.secret = "";
            root._submitted = true;
            Greetd.respond(r.respond);
            return;
        }
        // A try during the lock is refused before the password and leaves the lock as it is: it would only say so again.
        if (root.locked) return;
        let user = root.targetUser;
        if (user === "") return;
        root._noticeShown = false;
        root._failureKey = "";
        // A password sent is the password chosen: the next conversation for this account skips the factor.
        root._passwordMode = true;
        if (Greetd.state === GreetdState.Authenticating && root._conversationUser === user && !root._abandoned) {
            // A conversation is already running (a factor's wait included): PAM's password question takes it when it comes.
            root._typed = root.secret;
            root.secret = "";
            root._submitted = true;
            return;
        }
        let typed = root.secret;
        root.secret = "";
        root._openFor(user, typed, "");
    }

    function power(kind: string) {
        let argv = kind === "sleep" ? Commands.suspendArgv()
            : kind === "restart" ? Commands.rebootArgv()
            : kind === "shutdown" ? Commands.poweroffArgv() : null;
        if (argv === null || _power.running) return;
        _power.command = argv;
        _power.running = true;
    }

    /** Next keyboard layout (only shown with 2 or more). */
    function switchLayout() {
        let argv = Commands.switchLayoutArgv("next");
        if (argv === null || _switch.running) return;
        _switch.command = argv;
        _switch.running = true;
    }

    /** Re-read Caps Lock and the active layout (KeyboardLayout). */
    function refreshKeyboard() {
        KeyboardLayout.refresh();
    }

    /**
     * A card drew its first frame and takes input: write the readiness file
     * (once). The launcher only waits for it to appear.
     */
    function markReady() {
        if (root._readyWritten) return;
        root._readyWritten = true;
        _readyFile.setText("ready\n");
    }

    // -- Conversation state --

    property var _conv: LockPamLogic.initial()
    /** The password typed to open the conversation, or null once PAM took it. */
    property var _typed: null
    property bool _submitted: false
    /** The field holds what was typed while a submit waited on greetd (typedAhead). */
    property bool _ahead: false
    /** Enter was pressed while that submit waited: its text answers greetd's next question, when that one is secret. */
    property bool _heldSubmit: false
    property string _conversationUser: ""
    /** A user to open a session for once the cancelled one has settled. */
    property string _pendingUser: ""
    /** An authMessage came in this conversation: only then can a success be a login. */
    property bool _sawMessage: false
    property string _failureKey: ""
    /** What PAM said in this conversation before its result (FailureMessage.note). */
    property var _notes: FailureMessage.noNotes()
    /** The account pam_faillock said is locked ("" for none), when that lock should end (ms, 0: no end given) and
     *  the whole minutes still shown. */
    property string _lockUser: ""
    property real _lockUntil: 0
    property int _lockMinutes: 0
    readonly property bool _lockShown: root._lockUser !== "" && root._lockUser === root.targetUser
    property bool _fatal: false
    property bool _launching: false
    property bool _readyWritten: false
    property bool _noticeShown: false
    property string _noticeName: ""
    /** The legal notice was accepted in this run (memory only; never written or logged). */
    property bool _legalAccepted: false
    /** The session chosen on the picker ("" until one is: the default then applies). */
    property string _sessionPick: ""
    /** `last-session`'s valid lines ([{ user, id }]), read once at start (only while `users.rememberLast`). */
    property var _lastSessions: []

    // -- Factors (LoginFactors.js) --

    readonly property var _factors: LoginFactors.FACTORS
    /** Each factor's users file, in the table's order, read once at start (list mode only; missing: ""). */
    property var _factorUsers: []
    /** The chosen account's factor (a listed account only, never a typed name), or null: the password alone. */
    readonly property var _factorRow: root.nameEntry ? null : LoginFactors.factorFor(root._factors, root._factorUsers, root.selectedUser)
    /** The password was chosen for the chosen account (the button, a key, a submit, a refused factor, one that could
     *  not wait): no factor conversation opens by itself, the next one skips the factor. Another account, the same
     *  account clicked again, or Escape clear it. */
    property bool _passwordMode: false
    /** The factor the conversation (running or pending) was opened for ("": a typed password). */
    property string _convFactor: ""
    /** The factor of the conversation before it ("" for none): its delay still counts for the next watchdog. */
    property string _previousFactor: ""
    /** greetd is held by the factor's module: no question yet in this factor conversation. Nothing may be sent then. */
    property bool _factorHeld: false
    property real _factorStartedAt: 0
    /** When the module last said something (ms, 0: nothing yet). */
    property real _factorLastWordAt: 0
    /** The module said it waits ("place your finger"), its plain information. */
    property bool _factorListened: false
    /** The module refused (an error line after it waited). */
    property bool _factorRefused: false
    /** The stack holds the factor after too many refusals (LoginFactors.isTooMany: its own line). */
    property bool _factorTooMany: false
    /**
     * A factor's wait the login no longer wants (another account, Escape): greetd would not hear a cancel before the
     * module's delay, so it is left to run, nothing it says is shown or answered, and it is cancelled at its next
     * question or success; the next conversation (`_pendingUser`) waits for that. The watchdog stays bounded meanwhile.
     */
    property bool _abandoned: false
    property string _abandonedUser: ""
    property string _abandonedFactor: ""
    property bool _abandonedSaw: false

    /**
     * Cancel a conversation still open at greetd (never one already launching); true if one was, or still is. A factor's
     * wait is not cancelled but abandoned (greetd is deaf until the module's delay): it ends at its next word.
     */
    function _cancelAtGreetd(): bool {
        if (Greetd.state !== GreetdState.Authenticating && Greetd.state !== GreetdState.ReadyToLaunch) return false;
        if (root._abandoned) {
            root._watchHeld();
            return true;
        }
        if (root._factorHeld) {
            root._abandoned = true;
            root._abandonedUser = root._conversationUser;
            root._abandonedFactor = root._convFactor;
            root._abandonedSaw = root._sawMessage;
            root._factorHeld = false;
            root._watchHeld();
            return true;
        }
        // greetd answers a cancel with a plain "success": Quickshell would take
        // it for the next session's login if createSession followed at once, so
        // the next session waits a moment for that answer (_settle). Started first:
        // the cancel changes Greetd.state at once (onStateChanged).
        _settle.restart();
        Greetd.cancelSession();
        return true;
    }

    /** The abandoned wait said its last word (a question, a success, a failure, an error): end it, let the next one open. */
    function _endAbandoned(cancel: bool) {
        root._abandoned = false;
        _watchdog.stop();
        _settle.restart();
        // At a question or after a success greetd hears the cancel at once.
        if (cancel) Greetd.cancelSession();
    }

    /** The abandoned wait was for this account and factor: it goes on (greetd was never told otherwise). */
    function _resume(user: string, factorId: string): bool {
        if (!root._abandoned || factorId === "" || root._abandonedUser !== user || root._abandonedFactor !== factorId) return false;
        _settle.stop();
        root._abandoned = false;
        root._pendingUser = "";
        root._conv = LockPamLogic.initial();
        root._typed = null;
        root._submitted = false;
        root._sawMessage = root._abandonedSaw;
        root._conversationUser = user;
        root._convFactor = factorId;
        root._failureKey = "";
        root._notes = FailureMessage.noNotes();
        root._factorHeld = true;
        root._watchHeld();
        return true;
    }

    /** While a factor holds greetd (ours or abandoned): the watchdog waits for the module's delay and a margin, never more. */
    function _watchHeld() {
        let row = LoginFactors.byId(root._factors, root._abandoned ? root._abandonedFactor : root._convFactor);
        if (row === null) return;
        _watchdog.interval = LoginFactors.heldMs(row, root._factorStartedAt, root._factorLastWordAt, Date.now());
        _watchdog.restart();
    }

    /** Open the chosen account's factor conversation, unless one is open or coming, or LoginFactors.mayOpen says no. */
    function _maybeOpenFactor() {
        let row = root._factorRow;
        if (!LoginFactors.mayOpen({ row: row, passwordMode: root._passwordMode, blocked: root.conversationBlocked,
                                    locked: root.locked, launching: root._launching, fatal: root._fatal })) return;
        let user = root.selectedUser;
        if (root._pendingUser === user) return;
        if (!root._abandoned && Greetd.state !== GreetdState.Inactive && root._conversationUser === user) return;
        root._openFor(user, null, row.id);
    }

    /** Back to the chosen account's factor: a wait still running goes on, else a new one opens. */
    function _toFactor() {
        root._passwordMode = false;
        root._failureKey = "";
        if (root._factorHeld && root._conversationUser === root.selectedUser) {
            // Only what was typed for the password goes.
            root._typed = null;
            root._submitted = false;
            root._dropAhead();
            root.secret = "";
            return;
        }
        root._reset();
        root._maybeOpenFactor();
    }

    /** The module said something while it holds greetd (Quickshell acknowledged it): never shown raw, never answered. */
    function _factorSaid(message: string, error: bool) {
        let n = FailureMessage.note(root._notes, message);
        if (n.recognised) {
            // pam_faillock's own words: the failure that follows says it in ours.
            root._notes = n.notes;
            root._dropAhead();
        } else if (!error && LoginFactors.isTooMany(LoginFactors.byId(root._factors, root._convFactor), message)) {
            // The finger rests: our words at the question, never a new wait.
            root._factorTooMany = true;
        } else if (error) {
            // An error after the module said it waits: a refused factor (an error before it: it could not wait).
            if (root._factorListened) root._factorRefused = true;
        } else {
            root._factorListened = true;
        }
        root._factorLastWordAt = Date.now();
        root._watchHeld();
    }

    /**
     * PAM's first question in a factor conversation: the factor is over (LoginFactors.atQuestion). True when it was
     * handled here (the wait starts again), false when the question goes on to LockPamLogic.
     */
    function _factorAsked(secret: bool): bool {
        let row = LoginFactors.byId(root._factors, root._convFactor);
        let same = row !== null && root._factorRow !== null && root._factorRow.id === row.id
            && root._conversationUser === root.selectedUser;
        let step = LoginFactors.atQuestion({
            typed: root._typed !== null,
            secret: secret,
            tooMany: root._factorTooMany,
            refused: root._factorRefused,
            passwordMode: root._passwordMode,
            listened: root._factorListened,
            lastedMs: Date.now() - root._factorStartedAt,
            mayRelaunch: same && !root.conversationBlocked && !root.locked && !root._launching && !root._fatal
        });
        if (step === "relaunch") {
            let user = root._conversationUser;
            root._conv = LockPamLogic.initial();
            // At a question greetd hears the cancel at once.
            root._cancelAtGreetd();
            root._openFor(user, null, row.id);
            return true;
        }
        root._passwordMode = true;
        if (step === "tooMany" && row !== null) root._failureKey = row.tooManyKey;
        if (step === "refused" && row !== null) root._failureKey = row.refusedKey;
        return false;
    }

    /** Each factor's skip flag for the next conversation (LoginFactors.skipText), written and read back. */
    function _writeSkips(user: string, factorId: string) {
        for (let i = 0; i < root._factors.length; i++) {
            let row = root._factors[i];
            // Never the name in the log: the factor's id only.
            if (!root._writeFlag(LoginFactors.skipPath(row, root._readyPath), LoginFactors.skipText(row, factorId, user)))
                console.warn("greeter: the " + row.id + " skip flag was not written");
        }
    }

    /** Write `text` to `path` unless it already holds it, then read it back: true when it holds it. */
    function _writeFlag(path: string, text: string): bool {
        _factorFile.path = path;
        _factorFile.reload();
        if (_factorFile.text() !== text) _factorFile.setText(text);
        _factorFile.reload();
        return _factorFile.text() === text;
    }

    /** A factor's users file ("" when missing or unreadable). */
    function _readFactorFile(path: string): string {
        _factorFile.path = path;
        _factorFile.reload();
        return _factorFile.text();
    }

    function _conversationOpen(): bool {
        return Greetd.state !== GreetdState.Inactive || root._pendingUser !== "";
    }

    /** Forget the conversation and what it showed; cancel it at greetd if open. */
    function _reset() {
        _watchdog.stop();
        _settle.stop();
        root._pendingUser = "";
        root._cancelAtGreetd();
        root._conv = LockPamLogic.initial();
        root._typed = null;
        root._submitted = false;
        root._sawMessage = false;
        root._failureKey = "";
        root._noticeShown = false;
        root._dropAhead();
        root.secret = "";
    }

    /** Forget what was typed while a submit waited, and a held Enter: nothing typed blind carries over. */
    function _dropAhead() {
        if (root._ahead) root.secret = "";
        root._ahead = false;
        root._heldSubmit = false;
    }

    /** Greetd asks its next question after a submit: what was typed meanwhile answers it, stays or goes (TypeAhead). */
    function _answerAhead(secret: bool) {
        let step = TypeAhead.next(root._ahead, root._heldSubmit, secret, root.secret !== "");
        root._heldSubmit = false;
        if (step === "drop") root._dropAhead();
        else if (step === "send") root.submit();
    }

    /**
     * Start a conversation for `user`; `typed` is the password to answer with (null: none yet), `factorId` the factor
     * it is opened for ("" for a typed password).
     */
    function _openFor(user: string, typed, factorId: string) {
        if (root.conversationBlocked) return;
        if (typed === null && root._resume(user, factorId)) return;
        // Before the new conversation's state: an abandoned wait keeps the account it was for.
        let waits = root._cancelAtGreetd() || _settle.running;
        root._conv = LockPamLogic.initial();
        root._typed = typed;
        root._submitted = typed !== null;
        root._sawMessage = false;
        root._conversationUser = user;
        root._convFactor = factorId;
        root._failureKey = "";
        root._notes = FailureMessage.noNotes();
        if (root._lockUser === user) root._clearLock();
        if (waits) {
            root._pendingUser = user;
            // An abandoned wait lets it open when it ends (_endAbandoned).
            if (!root._abandoned) _settle.restart();
            return;
        }
        root._create(user);
    }

    function _create(user: string) {
        // The chokepoint: the one createSession call. No conversation opens
        // while the legal notice or the first-boot wizard is up.
        if (root.conversationBlocked) return;
        root._pendingUser = "";
        let row = LoginFactors.byId(root._factors, root._convFactor);
        // The skip flags first, written and read back: greetd's PAM stack reads them for this conversation.
        root._writeSkips(user, root._convFactor);
        root._factorHeld = row !== null;
        root._factorStartedAt = Date.now();
        root._factorLastWordAt = 0;
        root._factorListened = false;
        root._factorRefused = false;
        root._factorTooMany = false;
        // Bounded: 10 s, or a factor's delay and a margin when this conversation or the one before was a factor's.
        _watchdog.interval = LoginFactors.watchdogMs(row, LoginFactors.byId(root._factors, root._previousFactor));
        root._previousFactor = root._convFactor;
        Greetd.createSession(user);
        _watchdog.restart();
    }

    /** pam_faillock refused `user` for about `minutes` (<= 0: it gave no end). */
    function _startLock(user: string, minutes: int) {
        root._lockUser = user;
        root._lockUntil = minutes > 0 ? Date.now() + minutes * 60000 : 0;
        root._lockMinutes = minutes > 0 ? minutes : 0;
        root._tickLock();
    }

    function _clearLock() {
        _lockTick.stop();
        root._lockUser = "";
        root._lockUntil = 0;
        root._lockMinutes = 0;
    }

    /** The shown minutes follow the clock; at the end the lock and its text go. */
    function _tickLock() {
        if (root._lockUntil === 0) return;
        let now = Date.now();
        root._lockMinutes = FailureMessage.minutesLeft(root._lockUntil, now);
        if (root._lockMinutes === 0) {
            root._clearLock();
            // The account may use its factor again.
            Qt.callLater(root._maybeOpenFactor);
            return;
        }
        _lockTick.interval = FailureMessage.nextChangeMs(root._lockUntil, now);
        _lockTick.restart();
    }

    function _ended() {
        root._factorHeld = false;
        root._conv = LockPamLogic.ended(root._conv);
        root._notes = FailureMessage.noNotes();
        root._typed = null;
        root._submitted = false;
        root._sawMessage = false;
        root._dropAhead();
        root.secret = "";
    }

    function _launch() {
        // A success with no question before it answers the cancel that came ahead
        // of it, or comes from a PAM stack that asks nothing: never a login here.
        if (!root._sawMessage || root._launching) return;
        // The one source of the launch's arguments (« Talking to greetd »): the built-in constants or
        // exactly one validated entry. Anything else launches nothing, and nothing
        // is remembered: the session PAM opened is cancelled and the screen says so.
        let launch = SessionChoice.launchFor(root.sessionId, root.sessions);
        if (launch === null) {
            _watchdog.stop();
            root._failureKey = FailureMessage.launchKey();
            root._cancelAtGreetd();
            root._ended();
            root.focusRequested();
            return;
        }
        root._launching = true;
        root._dropAhead();
        _watchdog.stop();
        if (root.rememberLast) {
            let text = LastUser.serialize(root._conversationUser, root.users);
            if (text !== null) _lastUserFile.setText(text);
            // The same step: this account's session, the others' lines kept. Only with a picker,
            // and only for a listed account: name entry never applies a remembered session (sessionId
            // is then the default or the one picked), so it must not overwrite that account's line.
            if (root.showsSessionChip && !root.nameEntry) {
                let sessionText = SessionChoice.serializeLast(_lastSessionRead.text(), root._conversationUser,
                                                              root.sessionId, root.users, root.sessions);
                if (sessionText !== null) _lastSessionFile.setText(sessionText);
            }
        }
        // The screens fade to the splash's colour first; the one Greetd.launch call runs when that has ended (_handoff.onProceed).
        _handoff.begin(launch);
    }

    // The hand-off to the session: the splash's colour first, then the start, once. It starts at once under reduceMotion.
    GreeterHandoff {
        id: _handoff

        onProceed: launch => {
            Greetd.launch(launch.argv, launch.env, true);
        }
    }

    Connections {
        target: Greetd

        // Quickshell acknowledges a message that needs no answer by itself (its own post_auth_message_response, sent
        // right after this signal): nothing here responds to one, and a factor's wait goes on.
        function onAuthMessage(message, error, responseRequired, echoResponse) {
            _watchdog.stop();
            // An abandoned wait: nothing it says is shown or answered; its question ends it.
            if (root._abandoned) {
                if (responseRequired) {
                    root._endAbandoned(true);
                } else {
                    // Kept for a return to that account (_resume): no new conversation has started meanwhile.
                    root._abandonedSaw = true;
                    if (!error && LoginFactors.isTooMany(LoginFactors.byId(root._factors, root._abandonedFactor), message))
                        root._factorTooMany = true;
                    else if (!error) root._factorListened = true;
                    else if (root._factorListened) root._factorRefused = true;
                    root._factorLastWordAt = Date.now();
                    root._watchHeld();
                }
                return;
            }
            root._sawMessage = true;
            if (root._factorHeld) {
                if (!responseRequired) {
                    root._factorSaid(message, error);
                    return;
                }
                root._factorHeld = false;
                if (root._factorAsked(!echoResponse)) return;
            }
            if (!responseRequired) {
                let n = FailureMessage.note(root._notes, message);
                root._notes = n.notes;
                if (n.recognised) {
                    // pam_faillock's own words: the failure that follows says it in ours.
                    root._dropAhead();
                    return;
                }
            }
            let r = LockPamLogic.message(root._conv, {
                message: message,
                isError: error,
                responseRequired: responseRequired,
                responseVisible: echoResponse
            }, root._typed);
            root._conv = r.state;
            if (r.respond !== null) {
                root._typed = null;
                Greetd.respond(r.respond);
            } else if (r.state.awaiting) {
                root._submitted = false;
                root._answerAhead(r.state.promptSecret);
                root.focusRequested();
            } else {
                // Words only, no question: nothing typed meanwhile is kept for a later one.
                root._dropAhead();
            }
        }

        function onAuthFailure(message) {
            _watchdog.stop();
            // Another account's wait: Quickshell has cancelled it; the next conversation follows.
            if (root._abandoned) {
                root._endAbandoned(false);
                return;
            }
            // A factor conversation that failed before the password question: the password, no new wait (no storm).
            if (root._factorHeld) root._passwordMode = true;
            let f = FailureMessage.failureFor(message, root.showList, root._notes, root._conv.passwordUsed);
            if (f.key === "shell.ui.greeter.failure.locked" || f.key === "shell.ui.greeter.failure.lockedNoEnd") {
                root._failureKey = "";
                root._startLock(root._conversationUser, f.minutes);
            } else {
                root._failureKey = f.key;
            }
            // Quickshell cancels at greetd by itself here (see _cancelAtGreetd).
            _settle.restart();
            root._ended();
            // PAM refused before asking for the password, in words not recognised: they stay, raw, under our text.
            if (f.raw !== "") root._conv = Object.assign({}, root._conv, { info: f.raw, infoIsError: false });
            root.focusRequested();
        }

        function onError(message) {
            _watchdog.stop();
            if (root._abandoned) {
                root._endAbandoned(false);
                return;
            }
            // The password then: nothing opens by itself after an error.
            root._passwordMode = true;
            // A refused launch leaves the screen usable for another try.
            root._failureKey = root._launching ? FailureMessage.launchKey() : FailureMessage.genericKey();
            root._launching = false;
            // Nothing starts for a login that failed; the layer fades out and the screen is usable again.
            _handoff.cancel();
            root._ended();
            root.focusRequested();
        }

        function onReadyToLaunch() {
            // Another account's factor matched after it was abandoned: never a login, it is cancelled.
            if (root._abandoned) {
                root._endAbandoned(true);
                return;
            }
            root._factorHeld = false;
            root._launch();
        }

        function onStateChanged() {
            // Only a settled cancel (a stray state change never opens anything).
            if (Greetd.state === GreetdState.Inactive && root._pendingUser !== "" && !_settle.running) root._create(root._pendingUser);
        }
    }

    // greetd never reports a dead socket: every createSession must get an
    // answer within 10 s, else the text login takes over (« Talking to greetd », exit 69). Around a factor
    // (LoginFactors.watchdogMs, heldMs) it waits for the module's own delay and a margin: greetd is deaf then by design.
    // Always bounded; every start sets its interval.
    Timer {
        id: _watchdog
        interval: LoginFactors.WATCHDOG_MS
        onTriggered: {
            root._fatal = true;
            _giveUp.start();
        }
    }

    Timer {
        id: _giveUp
        interval: 1500
        onTriggered: Qt.exit(69)
    }

    // The locked account's minutes: one tick when the shown number changes, none without a lock.
    Timer {
        id: _lockTick
        repeat: false
        onTriggered: root._tickLock()
    }

    // Lets greetd's answer to a cancel arrive before the next createSession (_cancelAtGreetd). With nothing pending,
    // the chosen account's factor may listen again.
    Timer {
        id: _settle
        interval: 100
        onTriggered: {
            if (root._abandoned) return;
            if (root._pendingUser !== "") {
                if (Greetd.state === GreetdState.Inactive) root._create(root._pendingUser);
            } else {
                root._maybeOpenFactor();
            }
        }
    }

    // -- Files: « What it may read », « What it may write » --

    component InputFile: FileView {
        preload: false
        blockAllReads: true
        printErrors: false
    }

    InputFile { id: _passwdFile; path: "/etc/passwd" }
    InputFile { id: _shellsFile; path: "/etc/shells" }
    // Only read when look.showHostname asks for it.
    InputFile { id: _hostnameFile; path: root.look.showHostname ? "/etc/hostname" : "" }

    readonly property string _stateDir: Quickshell.env("HYPRNUX_GREETER_STATE") || "/var/lib/hyprnux-login/state"

    InputFile { id: _lastUserRead; path: root._stateDir + "/last-user" }
    // Only read when a picker is shown and users.rememberLast asks for it.
    InputFile { id: _lastSessionRead; path: root.rememberLast && root.showsSessionChip ? root._stateDir + "/last-session" : "" }

    FileView {
        id: _lastUserFile
        path: root._stateDir + "/last-user"
        preload: false
        printErrors: false
        atomicWrites: true
        // The write is over before Greetd.launch() runs.
        blockWrites: true
    }

    FileView {
        id: _lastSessionFile
        path: root._stateDir + "/last-session"
        preload: false
        printErrors: false
        atomicWrites: true
        // Written in the same step as last-user, before Greetd.launch() runs.
        blockWrites: true
    }

    readonly property string _readyPath: Quickshell.env("HYPRNUX_GREETER_READY") || "/run/hyprnux-login/greeter/ready"

    FileView {
        id: _readyFile
        path: root._readyPath
        preload: false
        printErrors: false
        atomicWrites: true
        blockWrites: true
    }

    // The factors' files: each users file read once at start, each skip flag written before every createSession and
    // read back (LoginFactors). One view, its path set for each.
    FileView {
        id: _factorFile
        preload: false
        blockAllReads: true
        printErrors: false
        atomicWrites: true
        // The flag is on disk before Greetd.createSession() runs.
        blockWrites: true
    }

    // -- Start: last user, notice, keyboard, factors --

    Component.onCompleted: {
        let last = LastUser.validate(_lastUserRead.text(), root.users);
        if (Quickshell.env("HYPRNUX_GREETER_NOTICE") === "session-ended") {
            root._noticeShown = true;
            let match = last === null ? null : root.users.find(u => u.name === last);
            root._noticeName = match ? match.displayName : "";
        }
        if (root.showList) {
            if (root.rememberLast && last !== null) root.selectedUser = last;
            else if (root.users.length > 0) root.selectedUser = root.users[0].name;
            else root.otherMode = true;
        }
        if (root.rememberLast && root.showsSessionChip)
            root._lastSessions = SessionChoice.parseLast(_lastSessionRead.text(), root.users, root.sessions);
        // Factors are for accounts chosen in the list only.
        if (root.showList) root._factorUsers = root._factors.map(row => root._readFactorFile(row.usersFile));
        Qt.callLater(root._maybeOpenFactor);
        // Keyboard state (KeyboardLayout): at start, on layout changes and on the Caps Lock key (cards); never a timer.
        KeyboardLayout.acquire();
    }

    Component.onDestruction: KeyboardLayout.release()

    // The legal notice accepted, the first-boot wizard gone: the chosen account's factor may listen.
    onConversationBlockedChanged: if (!root.conversationBlocked) Qt.callLater(root._maybeOpenFactor)

    Process {
        id: _switch
        onExited: root.refreshKeyboard()
    }

    // -- Power: GreeterCommands' argv only --

    Process { id: _power }

    // -- Idle: the ambient fold after screen.ambientAfter, then screens off after screen.offAfter (0 = never); input wakes both (« The login compositor ») --

    // Something new to read (a failure, PAM's words, a question, the end of a
    // wait, the notice accepted) holds the cards up for another ambientAfter,
    // so a fresh message is never folded away at once.
    function _hold() {
        if (root.ambientAfter > 0) _holdAwake.restart();
    }

    Timer {
        id: _holdAwake
        interval: root.ambientAfter * 1000
    }

    onBusyChanged: if (!root.busy) root._hold()
    onFailureTextChanged: if (root.failureText !== "") root._hold()
    onPamInfoChanged: if (root.pamInfo !== "") root._hold()
    onAwaitingChanged: if (root.awaiting) root._hold()
    onPromptChanged: if (root.prompt !== "") root._hold()

    // A half-typed password does not survive the fold (like the lock screen); the conversation does.
    onFoldedChanged: {
        if (!root.folded) return;
        root._dropAhead();
        root.secret = "";
    }

    IdleMonitor {
        id: _ambient
        enabled: root.ambientAfter > 0
        timeout: root.ambientAfter
        respectInhibitors: false
    }

    // Never while the first-boot wizard has the screen: a new user reads it unhurried.
    IdleMonitor {
        enabled: root.offAfter > 0 && !root.wizardPending
        timeout: root.offAfter
        respectInhibitors: false

        // HyprlandData only reads Hyprland IPC besides dispatch(), so it is safe here.
        onIsIdleChanged: {
            if (!isIdle) return;
            root._dropAhead();
            root.screenAsleep = true;
            HyprlandData.dispatch(Commands.dpmsOffDispatch());
        }
        // No more screens off: nothing to drop.
        onEnabledChanged: if (!enabled) root.screensOn()
    }
}

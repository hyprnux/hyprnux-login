import QtQuick
import "WizardProtocol.mjs" as Protocol
import "WizardSteps.mjs" as Steps
import "WizardLists.mjs" as Lists

/**
 * The first-boot wizard's flow (docs/first-boot-wizard.md, "Flow"): what the
 * screens show and what a press of Next, Back or Retry asks of the engine.
 * Every engine call goes through one WizardClient, and what a reply means
 * is WizardSteps.afterReply's call, never decided here. The screens only
 * read its properties and call its functions, so every screen of a
 * multi-screen login shows the same state.
 *
 * `phase`:
 *   - "start": `status` is asked and nothing is shown yet;
 *   - "wizard": the steps are shown (`stepId`, `rows`, ...);
 *   - "login": the machine needs no wizard (already configured, or the
 *     greeter was not given an engine): the normal login screen;
 *   - "giveup": the engine did not answer as it should; `giveUp()` was
 *     emitted and the greeter asks for the console assistant;
 *   - "restart": the engine took a keyboard and the login's compositor could not be handed it
 *     (see "The keyboard" below); `restartNeeded()` was emitted and the greeter starts again on it,
 *     nothing more sent.
 * `active` is true in every phase but "login": while it is, the greeter
 * starts no greetd conversation (the same gate as the legal notice).
 *
 * The route is the steps the user walks, fixed when the plan is first made
 * (WizardSteps.plan: skipped and applied steps are not on it, `confirm`
 * steps are, filled in). A step is applied when the user moves on from it;
 * the engine's `status` is asked again after each apply (but the computer
 * name's, see the account below), and a route is only remade when the
 * engine's phase changed under it. Going back never asks the engine anything:
 * a step already applied is applied again if the user changes it (the engine
 * accepts that while the account does not exist).
 *
 * The keyboard: what comes after the keyboard step is typed on the keyboard the engine just took, so the login's
 * compositor must run it too. A keyboard the engine took (`ok`) that differs from the one the compositor runs
 * (`currentLayout` and `currentVariant` at start, then the last one handed over) is handed to it: `keyboardRetarget(layout,
 * variant)` is emitted with exactly what was sent to the engine, the flow keeps working (`working`) and nothing more is
 * asked, and the greeter answers with `keyboardRetargeted(ok)` once the compositor runs it, read back. `true` goes on
 * (`status`, as after any step); `false`, or no answer within `_retargetMs`, ends in the restart: the greeter starts again
 * on the keyboard the engine rendered (`restartNeeded()`, the phase "restart") and asks `status` there.
 *
 * One request at a time: `working` is true from a request to its reply, and
 * Next, Back and Retry do nothing meanwhile. A reply `stay`s with an error
 * key (`errorKey`), shown with a Retry; one that cannot be recovered
 * (WizardSteps' `console`) ends in `giveUp()`.
 *
 * Every request has the deadline of its operation (WizardProtocol.timeLimitMs).
 *
 * `finish()` ends the first boot (the last step, asked once the account is
 * ready): `ok` means the engine has ended and its socket is gone, so nothing
 * more is sent and the normal login takes over (`phase` "login"). `internal`
 * is not the end of the story: `status` says whether it closed
 * (`already-configured`: done) or not (`account-ready`: `finish` is idempotent
 * and is sent once more); a second failure gives up.
 *
 * The account step (`account`, WizardAccount holds what it needs, the password
 * only there) comes last but for the computer name (`hostname`), which is
 * proposed from its names. Next on the account, when the computer name's card
 * follows, sends nothing: that one pass (`_accountToHostname`) is the only way
 * the password typed outlives the card it was typed on; every other way onto a
 * card starts it with none (`_enterStep`). Finish on the computer name's card
 * is four requests in a row, each started by the reply to the one before: its
 * `apply`, then `create_account` at once (no `status` between), then
 * `set_password`, then `finish`. A refused name brings the account's card back
 * with no password, and a refused password the engine's plan for an account
 * that exists (`pending-password`: the account's card, locked, Finish on it).
 * With no computer name's card (applied, or answered by the install) Finish is
 * on the account's card: three requests, `create_account` (skipped when the
 * account exists), then `set_password`, then `finish`. When `finish` is
 * answered `ok` the phase becomes "login" FIRST, then `loginReady()` is
 * emitted: the greeter's login takes the name and the password once
 * through takeHandOff() (and clears them), and opens its greetd session only
 * then. No other path starts a login: a wizard that gives up, an engine that
 * says "already configured" before the password was set, and every error end
 * with the passwords cleared and nothing handed over. The last step `finish`
 * of a resumed machine (the account was made and its password set before) is
 * asked at once.
 *
 * The disk passphrase step (`passphrase`, WizardPassphrase holds what it needs, the passphrases only there) is one
 * request, `change_passphrase`, sent with Next and held to its own limit (a few minutes: the startup images are
 * rebuilt). `ok` goes on; `wrong-passphrase` (the installer's temporary key does not open the disk) asks for
 * the old one too and empties the fields; `no-keyslot` and `invalid-value` stay and empty them; `internal` (the
 * change may have run part way, the disk still opens with one of the two) stays with the fields held as they are
 * and a Retry that sends them again unchanged; an engine that does not answer is asked `status` once, like the
 * account's, with the fields held the same way: when the disk still needs its passphrase the step comes back with
 * them and a Retry, else they are dropped and the wizard goes on. The step has no way out but a successful change:
 * no skip, no keeping the installer's temporary key (it never stays on the disk), and Next is
 * not available before the change went through (a step the engine already recorded as done goes on with the
 * fields left empty). The step is on the route only when the engine's `status` says `disk: needed` (or the change
 * is recorded). Once a change ran on the disk, or may have, the old passphrase is never asked: a `wrong-passphrase`
 * then asks for the passphrase chosen earlier, typed again as the new one (the one request that finishes the change
 * everywhere, the installer's temporary key removed with it).
 *
 * A call whose reply was lost may still be running: the engine serves one connection at a time and answers others
 * `busy`. Until that call's own time limit has passed, the `status` that follows is asked again every
 * `_pauseMs` while the engine is busy, instead of giving up.
 */
QtObject {
    id: root

    /** The engine's socket (greeter.json `firstBoot.socket`); "" means there is no wizard. */
    property string socketPath: ""
    /**
     * What every deadline, and the pause between two asks while a lost call runs, is multiplied by: 1. The
     * deadlines are the engine's own time limits (WizardProtocol.TIME_LIMITS); only a test shortens them.
     */
    property real limitScale: 1

    // -- What the screens decorate the lists with (set by the greeter context) --

    /** The catalogue files' tags: the languages offered are the ones the greeter has a catalogue for. */
    property var catalogTags: []
    /** `(id) => { language, territory }`: a locale's own name, "" for what Qt has none of. */
    property var languageNames: id => ({})
    /** `(id) => string`: the greeter's name for a keyboard layout, "" when it has none. */
    property var layoutName: id => ""
    /** The same for a variant of the layout `layout`. */
    property var variantName: (layout, id) => ""
    /** The label of the layout's own default variant. */
    property string defaultVariantLabel: ""
    /** The UI language's tag ("fr", "en-GB"): the language list opens on it. */
    property string uiLanguage: ""
    /** The layout the login already uses (greeter.json keyboard.layouts[0]): the keyboard list opens on it. */
    property string currentLayout: ""
    /**
     * Its variant ("" for the layout's own). With `currentLayout`, the keyboard the login's compositor runs, as the
     * greeter read it at start: a keyboard step the engine took with another layout or variant is handed to the
     * compositor (`keyboardRetarget`), which then runs that one.
     */
    property string currentVariant: ""

    // -- What the screens read --

    /** "start" | "wizard" | "login" | "giveup". */
    readonly property string phase: root._phase
    /** The greeter must not talk to greetd: the wizard is asking, showing or giving up. */
    readonly property bool active: root._phase !== "login"
    /** A request is in flight: Next, Back and Retry wait. */
    readonly property bool working: root._working
    /** The operation in flight ("apply", "catalog", "status"), "" when none. */
    readonly property string workingOp: root._working && root._last !== null ? root._last.op : ""
    /** The engine may still be running a call whose reply was lost, and the wizard waits for it. */
    readonly property bool resuming: root._working && root._lostCallUntil > 0
    /** The step an `apply` in flight is for ("language", ...), "" otherwise: what a slow wait says it is doing. */
    readonly property string workingStep: root.workingOp === "apply" ? root._last.step : ""
    /** The id of the step shown ("language", "keyboard", "timezone", "account", "hostname", ...), "" before any. */
    readonly property string stepId: root._phase === "wizard" && root._index < root._route.length
        ? root._route[root._index] : ""
    /** `confirm` when the step arrived filled in from the install, else `ask`. */
    readonly property string stepState: root._stepState(root.stepId)
    /** The steps shown, in order: [{ id, position: "done" | "current" | "todo" }]. */
    readonly property var steps: root._route.map((id, i) => ({
        id: id, position: i < root._index ? "done" : i === root._index ? "current" : "todo"
    }))
    /** How many steps there are to walk, and the one shown (1 based). */
    readonly property int stepCount: root._route.length
    readonly property int stepNumber: root._index + 1
    /** Keyboard only: "layout" while the layout is chosen, "variant" once it is. */
    readonly property string keyboardPart: root._keyboardPart
    /** The step has no screen of its own yet (finish). */
    readonly property bool placeholder: root.stepId !== "" && root._screens.indexOf(root.stepId) < 0

    /** The string key of the error to show, or "". */
    readonly property string errorKey: root._errorKey
    /** The error can be retried (the last request is sent again). */
    readonly property bool canRetry: root._errorKey !== "" && root._last !== null

    /** What was typed in the search field of the list shown. */
    readonly property string query: root._query
    /** The rows of the list shown, filtered by `query`. */
    readonly property var rows: Lists.markHeadings(Lists.filterRows(root._allRows, root._query))
    /** The id of the selected row ("" for none): the language, the layout, the variant or the zone. */
    readonly property string selected: root._selected
    /**
     * The locale the screens show their texts in ("fr_FR.UTF-8"), "" for the greeter's own: on the language step the
     * row last picked (clicked, moved to with the arrows, or selected when the list opened; typing a search does not
     * change it), as soon as it is (nothing is sent for it); else the language chosen there, else the one the install
     * recorded while it is not applied (once applied, the system's language, which the greeter starts in, is it).
     */
    readonly property string displayLocale: (root.stepId === "language" ? root._previewLanguage : "")
        || root._chosen.language || root._installLanguage()
    /** The list has not been received yet. */
    readonly property bool loading: root._phase === "wizard" && root._allRows.length === 0
        && !root._listFailed && root._listKind !== ""

    /** The computer name as typed, and the key of what is wrong with it ("" while it is fine or empty). */
    readonly property string hostname: root._hostname
    readonly property string hostnameErrorKey: root._hostnameCode === null || root._hostname === ""
        ? "" : Lists.hostnameErrorKey(root._hostnameCode)
    /** What was typed to try the keyboard: never sent anywhere, cleared when the step is left. */
    readonly property string testText: root._testText

    /** Next would do something now. */
    readonly property bool canNext: root._phase === "wizard" && !root._working && root._nextOk()
    /** Back would do something now. */
    readonly property bool canBack: root._phase === "wizard" && !root._working
        && (root._keyboardPart === "variant" || root._index > 0)
        && !(root.stepId === "account" && root.account.locked)
    /**
     * The card shown is the last one, and its button finishes: the computer name's (it follows the account), or
     * the account's when no computer name's card follows it.
     */
    readonly property bool isLast: root.stepId === "hostname" || root.stepId === "account" && !root._hostnameNext

    /** The engine did not answer as it should: the greeter asks for the console assistant (the context exits 69). */
    signal giveUp()
    /**
     * The engine took a keyboard other than the compositor's: hand it to the compositor and answer
     * `keyboardRetargeted(ok)`. The values are exactly what was sent to the engine, once it answered `ok`; nothing else
     * is ever asked of the compositor (the context checks them again, GreeterCommands.keyboardEvalArgv).
     */
    signal keyboardRetarget(string layout, string variant)
    /**
     * The compositor could not be handed the keyboard the engine took (or did not answer in time): the phase is
     * "restart", nothing more is sent, and the greeter starts again on the new keyboard (the context exits 75).
     */
    signal restartNeeded()
    /**
     * The first boot is over and the password was set: the phase is "login" and the login may take the name and
     * the password through takeHandOff(), which only works from here, once.
     */
    signal loginReady()

    /** The account step's state: the names, the passwords (the only place), their checks. */
    readonly property WizardAccount account: WizardAccount {
        frozen: root._working
    }

    /** The disk passphrase step's state: the passphrases (the only place). */
    readonly property WizardPassphrase passphrase: WizardPassphrase {
        frozen: root._working
    }

    /** The login's turn, once: `{name, password}`, or null when there is nothing to hand over. */
    function takeHandOff(): var {
        return root._handOver ? root.account.takeHandOff() : null;
    }

    /**
     * The compositor's answer to `keyboardRetarget`: true when it runs the keyboard handed over (read back), false
     * when it does not or could not be asked; anything but `true` is a no (the parameter is not typed: QML would turn
     * another value into a boolean first). One answer per ask: one that comes with nothing asked, or twice, or after
     * the deadline, is ignored.
     */
    function keyboardRetargeted(ok) {
        let target = root._retargeting;
        if (target === null) return;
        root._retargetDeadline.stop();
        root._retargeting = null;
        if (ok !== true) {
            root._restart();
            return;
        }
        root._live = target;
        root._working = false;
        root._status("next");
    }

    // -- Actions --

    /** Next: apply the step, then move on. Nothing while a request is in flight. */
    function next() {
        if (!root.canNext) return;
        root._errorKey = "";
        let id = root.stepId;
        if (id === "keyboard" && root._keyboardPart === "layout") {
            root._leaveLayout();
            return;
        }
        if (id === "account") {
            if (root._hostnameNext) root._accountToHostname();
            else root._submitAccount();
            return;
        }
        if (id === "passphrase") {
            root._submitPassphrase();
            return;
        }
        // What is sent is what is kept as the user's choice once the engine took it, never what the screen
        // shows when the reply comes.
        let line = null;
        let sent = {};
        if (id === "language") {
            line = Protocol.applyLanguage(root._selected);
            sent = { language: root._selected };
        } else if (id === "keyboard") {
            line = Protocol.applyKeyboard(root._chosen.layout, root._selected);
            sent = { layout: root._chosen.layout, variant: root._selected };
        } else if (id === "timezone") {
            line = Protocol.applyTimezone(root._selected);
            sent = { timezone: root._selected };
        } else if (id === "hostname") {
            line = Protocol.applyHostname(root._hostname);
            sent = { hostname: root._hostname };
        }
        if (line === null) {
            root._errorKey = Steps.errorKey("invalid-value");
            root._last = null;
            return;
        }
        // The computer name is the last card, after the account's: once the engine took it, the account is made.
        root._send({ op: "apply", step: id, line: line, want: null, sent: sent,
                     then: id === "hostname" ? "hostnameThenAccount" : "applied" });
    }

    /** Back: the previous step (or the keyboard's layout). */
    function back() {
        if (!root.canBack) return;
        root._errorKey = "";
        root.account.clear();
        root.passphrase.clear();
        if (root._keyboardPart === "variant") {
            root._keyboardPart = "layout";
            root._beginList();
            return;
        }
        root._remember();
        root._index--;
        root._enterStep();
    }

    /** Escape: clears the search, else goes back. */
    function escapeKey() {
        if (root._phase !== "wizard") return;
        if (root._query !== "") root.setQuery("");
        else root.back();
    }

    /** Sends the last request again (after an error, or a broken list). */
    function retry() {
        if (root._phase !== "wizard" || root._working || root._last === null) return;
        root._errorKey = "";
        root._send(root._last);
    }

    /** Finish: close the first boot. Only on the last step (the account is ready); nothing while a request runs. */
    function finish() {
        if (root._phase !== "wizard" || root._working || root.stepId !== "finish") return;
        root._errorKey = "";
        root._finishRetried = false;
        root._sendFinish();
    }

    function setQuery(text: string) {
        if (root._query === text) return;
        root._query = text;
        root._selected = Lists.keepOrFirst(root.rows, root._selected);
    }

    /** Select a row by id (only one of the shown rows). */
    function select(id: string) {
        if (root._phase !== "wizard" || root._working || !root.rows.some(row => row.id === id)) return;
        root._selected = id;
        root._errorKey = "";
        root._pickPreview();
    }

    /** One row up or down in the list shown. */
    function moveSelection(delta: int) {
        if (root._phase !== "wizard" || root._working) return;
        root._selected = Lists.step(root.rows, root._selected, delta);
        root._errorKey = "";
        root._pickPreview();
    }

    function setHostname(text: string) {
        if (root._phase !== "wizard" || root._hostname === text) return;
        root._hostname = text;
        root._errorKey = "";
    }

    function setTestText(text: string) {
        root._testText = text;
    }

    Component.onCompleted: {
        if (root._phase === "start") root._status("plan");
    }

    // -- State --

    property string _phase: root.socketPath === "" ? "login" : "start"
    property bool _working: false
    property var _plan: null
    property var _route: []
    property int _index: 0
    property string _keyboardPart: "layout"
    property string _errorKey: ""
    /** What a reload says once the plan is back (an error key), shown on the step that opens. */
    property string _notice: ""
    /** The step the notice is for ("" for any): a notice about the passphrase is not shown on the account. */
    property string _noticeStep: ""
    property string _query: ""
    property string _selected: ""
    /** The language row last picked on the language step, "" for none: what the screens are shown in there. */
    property string _previewLanguage: ""
    property string _hostname: ""
    property string _testText: ""
    property bool _listFailed: false
    /** On the account's card, Next goes on to the computer name's (it follows, and the account is not made yet). */
    readonly property bool _hostnameNext: root.stepId === "account" && !root.account.locked
        && root._route[root._index + 1] === "hostname"
    /** The steps that have a screen of their own. */
    readonly property var _screens: ["language", "keyboard", "timezone", "hostname", "passphrase", "account"]
    readonly property var _hostnameCode: Protocol.checkHostname(root._hostname)
    /**
     * The catalogues received: { languages: [{id}], layouts: [{id, name}], zones: [{id}],
     * variants: { layout: [{id, name}] } }.
     */
    property var _catalogs: ({ variants: {} })
    /**
     * What the user chose on the steps already walked: { language, layout, variant, timezone, hostname,
     * hostnameProposed (what the computer name's card opened on when the user did not type it), accountName,
     * fullName }.
     */
    property var _chosen: ({})
    /** The request to send again (after an error), and what happens when its reply is good. */
    property var _last: null
    property int _busyStreak: 0
    /** When a call whose reply was lost has passed its time limit, ms since the epoch; 0 when there is none. */
    property real _lostCallUntil: 0
    /** The lost passphrase request, kept until the plan is back (no secret: it builds its line when sent). */
    property var _resend: null
    readonly property real _pauseMs: 2000 * root.limitScale
    /** The first boot is over and its password was set: takeHandOff() works, during `loginReady()` only. */
    property bool _handOver: false
    /** `finish` was sent a second time after the engine failed on it. */
    property bool _finishRetried: false
    /** The keyboard the compositor runs once a retarget went through ({ layout, variant }); null: `currentLayout`, `currentVariant`. */
    property var _live: null
    /** The keyboard handed to the compositor and not answered yet ({ layout, variant }); null when none is. */
    property var _retargeting: null
    readonly property real _retargetMs: 4000 * root.limitScale
    property string _listKind: root._kindOf(root.stepId, root._keyboardPart)

    readonly property var _allRows: root._buildRows(root._listKind, root._catalogs, root._chosen, root.catalogTags)

    /** Keeps `value` for `key` in what the user chose (a new object, so what reads it is told). */
    function _choose(key: string, value: string) {
        let next = Object.assign({}, root._chosen);
        next[key] = value;
        root._chosen = next;
    }

    function _kindOf(id: string, part: string): string {
        if (id === "language") return "languages";
        if (id === "timezone") return "zones";
        if (id === "keyboard") return part === "variant" ? "variants" : "layouts";
        return "";
    }

    function _stepState(id: string): string {
        let step = root._plan === null ? undefined : root._plan.steps.find(s => s.id === id);
        return step === undefined ? "" : step.state;
    }

    function _buildRows(kind: string, catalogs: var, chosen: var, tags: var): var {
        if (kind === "languages") {
            if (catalogs.languages === undefined) return [];
            return Lists.languageRows(catalogs.languages.map(item => item.id), tags, root.languageNames);
        }
        if (kind === "layouts") {
            return catalogs.layouts === undefined ? [] : Lists.layoutRows(catalogs.layouts, root.layoutName);
        }
        if (kind === "variants") {
            let items = catalogs.variants[chosen.layout];
            if (items === undefined) return [];
            return Lists.variantRows(items, id => root.variantName(chosen.layout, id), root.defaultVariantLabel);
        }
        if (kind === "zones") return catalogs.zones === undefined ? [] : Lists.zoneRows(catalogs.zones);
        return [];
    }

    function _nextOk(): bool {
        let id = root.stepId;
        if (id === "language" || id === "timezone") return root._selected !== "" && root._allRows.length > 0;
        if (id === "keyboard") return root._keyboardPart === "variant" || root._selected !== "";
        // Finish there makes the account: what its card took must still be there.
        if (id === "hostname") return root._hostnameCode === null && root.account.valid;
        if (id === "account") return root.account.valid;
        // A passphrase already set is kept by leaving the fields empty.
        if (id === "passphrase") return root.passphrase.valid || (root.stepState === "done" && root.passphrase.empty);
        return false;
    }

    // -- The requests --

    readonly property WizardClient _client: WizardClient {
        socketPath: root.socketPath
        onReplied: (op, result) => root._onReply(op, result)
    }

    // The pause before the same request again, while the engine is busy with a lost call: the wizard is working.
    readonly property Timer _pause: Timer {
        interval: root._pauseMs
        onTriggered: {
            root._working = false;
            root._send(root._last);
        }
    }

    /**
     * Sends `request` ({ op, step?, line or build, want, sent?, then }): the request itself is kept for a retry,
     * so it never holds a secret: a request that carries one has a `build()` that makes its line when it is sent.
     */
    function _send(request: var) {
        if (root._working) return;
        let line = request.build !== undefined ? request.build() : request.line;
        if (line === null) {
            root._errorKey = Steps.errorKey("invalid-value");
            root._last = null;
            return;
        }
        root._last = request;
        root._working = true;
        let limit = Protocol.timeLimitMs(request.op, request.step);
        if (limit !== null) limit *= root.limitScale;
        if (!root._client.request(request.op, line, request.want, limit)) {
            root._working = false;
            root._giveUpNow();
        }
    }

    /** Does the compositor run this keyboard already? */
    function _compositorRuns(layout: string, variant: string): bool {
        let live = root._live !== null ? root._live : { layout: root.currentLayout, variant: root.currentVariant };
        return live.layout === layout && live.variant === variant;
    }

    /** Hands the keyboard the engine took to the compositor: the flow waits (no request meanwhile), against a deadline. */
    function _retarget(layout: string, variant: string) {
        root._retargeting = { layout: layout, variant: variant };
        root._working = true;
        root._retargetDeadline.restart();
        root.keyboardRetarget(layout, variant);
    }

    /** The compositor does not run the keyboard the engine took: the greeter starts again on it, nothing more sent. */
    function _restart() {
        root._working = false;
        root._phase = "restart";
        root.restartNeeded();
    }

    // The compositor's deadline (a stuck hyprctl): not a poll, it only runs while one ask does.
    readonly property Timer _retargetDeadline: Timer {
        interval: root._retargetMs
        onTriggered: root.keyboardRetargeted(false)
    }

    function _sendFinish() {
        root._send({ op: "finish", line: Protocol.finish(), want: null, then: "finish" });
    }

    function _status(then: string) {
        root._send({ op: "status", line: Protocol.status(), want: null, then: then });
    }

    function _onReply(op: string, result: var) {
        let request = root._last;
        let reaction = Steps.afterReply(op, result, root._busyStreak, Date.now() < root._lostCallUntil);
        root._busyStreak = reaction.busy;
        if (reaction.action === Steps.ACTIONS.wait) {
            root._pause.restart();
            return;
        }
        root._lostCallUntil = 0;
        root._working = false;
        // The engine was serving someone else: the same request once more (the second time afterReply says console).
        if (reaction.action === Steps.ACTIONS.retry) root._send(request);
        else if (reaction.action === Steps.ACTIONS.advance) root._onGood(request, result);
        else if (reaction.action === Steps.ACTIONS.stay) root._stay(request, reaction.key);
        else if (reaction.action === Steps.ACTIONS.reload) root._reload(request, result);
        else if (reaction.action === Steps.ACTIONS.recheck) root._status("finishcheck");
        else if (reaction.action === Steps.ACTIONS.login) root._toLogin();
        else root._giveUpNow();
    }

    /**
     * The engine's phase moved under us, or the account was taken away, or the engine went away: nothing typed is
     * kept (but a passphrase change whose reply was lost, held for the same request again), `status` says where it
     * is, and the screen says what happened (a notice, shown when the plan is back).
     */
    function _reload(request: var, result: var) {
        root.account.clear();
        let lostChange = request.op === "change_passphrase" && result.client === true;
        if (lostChange) {
            // It may have run part way: only the same request finishes it, if the disk still needs it.
            root.passphrase.markChanged();
            root.passphrase.hold();
            root._resend = request;
        } else {
            root.passphrase.clear();
        }
        // The call may still be running in the engine, to the end of its own time limit.
        if (result.client === true) {
            let limit = Protocol.timeLimitMs(request.op, request.step);
            if (limit !== null) root._lostCallUntil = Date.now() + limit * root.limitScale;
        }
        if (request.op === "create_account" || request.op === "set_password") {
            if (result.client === true) root._notice = "shell.ui.greeter.wizard.error.interrupted";
            else if (result.error === "internal") root._notice = "shell.ui.greeter.wizard.error.verify-failed";
            root._noticeStep = "";
        } else if (lostChange) {
            root._notice = "shell.ui.greeter.wizard.passphrase.interrupted";
            root._noticeStep = "passphrase";
        }
        root._status("replan");
    }

    function _stay(request: var, key: string) {
        root._errorKey = key;
        if (request.op === "catalog") root._listFailed = true;
        // Finish on the computer name's card made no account: its card comes back, with no password.
        if (request.op === "create_account" && root.stepId === "hostname") root._backToAccount(key);
        // A password the engine refused is gone, both fields, and there is nothing to send again.
        if (request.op === "set_password") {
            root.account.clear();
            root._last = null;
        }
        // From the computer name's card: the account exists now, and the engine's plan shows its card locked with
        // the name it made (the plan the route was made from would open it as a new one, and make it again).
        if (request.op === "set_password" && root.stepId === "hostname") {
            root._errorKey = "";
            root._notice = key;
            root._noticeStep = "account";
            root._status("replan");
        }
        // `internal`: the change may have run part way, and only the same request finishes it. The passphrases are
        // held as they are for Retry, and the screen says the disk still opens.
        // Anything else the engine refused about them is gone, and so is the request (the screen asks again).
        if (request.op === "change_passphrase" && key === Steps.errorKey("internal")) {
            root._errorKey = "shell.ui.greeter.wizard.passphrase.partial";
            root.passphrase.markChanged();
            root.passphrase.hold();
        } else if (request.op === "change_passphrase") {
            // After a change that ran, or may have, the old passphrase is never asked: the one chosen then, typed
            // again as the new one, is what finishes it (an old one would leave the installer's temporary key behind).
            if (key === Steps.errorKey("wrong-passphrase") && root.passphrase.changedBefore)
                root._errorKey = "shell.ui.greeter.wizard.passphrase.retypeChosen";
            else if (key === Steps.errorKey("wrong-passphrase"))
                root.passphrase.askOld();
            root.passphrase.clear();
            root._last = null;
        }
    }

    function _onGood(request: var, result: var) {
        root._last = null;
        if (request.then === "plan" || request.then === "replan") {
            root._takePlan(result, request.then === "replan");
        } else if (request.then === "applied") {
            // The engine applied it: what was sent is the choice, then ask what it thinks and go on. A keyboard
            // the compositor does not run would type the next answers wrong: it is handed over first (and the
            // greeter starts again on it when that does not go through).
            for (let key of Object.keys(request.sent)) root._choose(key, request.sent[key]);
            if (request.step === "keyboard" && !root._compositorRuns(request.sent.layout, request.sent.variant)) {
                root._retarget(request.sent.layout, request.sent.variant);
            } else {
                root._status("next");
            }
        } else if (request.then === "hostnameThenAccount") {
            // The computer name went through: the account is made at once, nothing asked in between.
            root._choose("hostname", request.sent.hostname);
            root._submitAccount();
        } else if (request.then === "created") {
            // The account exists: its name is fixed, and the password is the next request.
            root.account.lock();
            root._sendSetPassword();
        } else if (request.then === "passphraseChanged") {
            root.passphrase.markChanged();
            root.passphrase.clear();
            root._status("next");
        } else if (request.then === "passwordSet") {
            root.account.markSet();
            root._finishRetried = false;
            root._sendFinish();
        } else if (request.then === "next") {
            if (!root._takePlan(result, false)) root._advance();
        } else if (request.then === "finishcheck") {
            root._afterFinishCheck(result);
        } else if (request.then === "catalog") {
            root._takeCatalog(result);
        } else if (request.then === "variants") {
            root._takeVariants(result);
        }
    }

    /** Takes the engine's `status` as the plan; true when the route was made again (its first step is shown). */
    function _takePlan(status: var, remake: bool): bool {
        let plan = Steps.plan(status);
        if (plan === null) {
            root._giveUpNow();
            return true;
        }
        let before = root._plan;
        root._plan = plan;
        if (plan.steps.some(step => step.id === "passphrase" && step.state === "done")) root.passphrase.markChanged();
        if (root._phase === "wizard" && !remake && before !== null && before.phase === plan.phase) return false;
        root._route = plan.pending;
        root._index = 0;
        root._phase = "wizard";
        root._enterStep();
        return true;
    }

    /** `finish` failed inside the engine and `status` still answers: nothing closed, so once more, then give up. */
    function _afterFinishCheck(status: var) {
        let plan = Steps.plan(status);
        if (plan !== null && plan.phase !== "account-ready") {
            root._takePlan(status, true);
        } else if (plan === null || root._finishRetried) {
            root._giveUpNow();
        } else {
            root._finishRetried = true;
            root._sendFinish();
        }
    }

    function _advance() {
        if (root._plan === null) return;
        if (root._index + 1 < root._route.length) {
            root._index++;
        } else {
            // Past the last step the route has: what the engine still wants.
            root._route = root._plan.pending;
            root._index = 0;
        }
        root._enterStep();
    }

    function _toLogin() {
        root._handOver = root.account.passwordSet;
        root._phase = "login";
        root._plan = null;
        root._route = [];
        // The phase is over before the login hears of it; whatever it did not take does not outlive it.
        if (root._handOver) root.loginReady();
        root._handOver = false;
        root._resend = null;
        root.account.clear();
        root.passphrase.clear();
    }

    function _giveUpNow() {
        if (root._phase === "giveup") return;
        root._phase = "giveup";
        root._errorKey = "";
        root._resend = null;
        root.account.clear();
        root.passphrase.clear();
        root.giveUp();
    }

    // -- A step shown --

    /** Keeps what the user picked on the step being left. */
    function _remember() {
        let id = root.stepId;
        if (id === "language") root._choose("language", root._selected);
        else if (id === "keyboard" && root._keyboardPart === "variant") root._choose("variant", root._selected);
        else if (id === "keyboard" && root._selected !== "") root._choose("layout", root._selected);
        else if (id === "timezone") root._choose("timezone", root._selected);
        else if (id === "hostname") root._choose("hostname", root._hostname);
        else if (id === "account") {
            root._choose("accountName", root.account.name);
            root._choose("fullName", root.account.fullName);
        }
    }

    /** A step is entered: no password is held from the card before (but by `_accountToHostname`). */
    function _enterStep() {
        root.account.clear();
        root._openStep();
    }

    /**
     * Next on the account's card when the computer name's follows: nothing is sent, and the password typed goes on
     * to that card, held by the account alone, for Finish there. The one pass that does not clear it.
     */
    function _accountToHostname() {
        root._remember();
        root.account.setReveal(false);
        root._index++;
        root._openStep();
    }

    /**
     * Finish on the computer name's card made no account (the engine refused it): its card opens again as any step
     * does, with no password, and says why. The names stay, and so does what the engine took for the computer name.
     */
    function _backToAccount(key: string) {
        root._notice = key;
        root._noticeStep = "account";
        root._last = null;
        root._index = root._route.indexOf("account");
        root._enterStep();
    }

    /** The step shown starts: its list, its field or its names. */
    function _openStep() {
        // A passphrase change whose reply was lost comes back held, with its request, on the passphrase step only.
        let resend = root.stepId === "passphrase" ? root._resend : null;
        root._resend = null;
        if (resend === null) root.passphrase.begin();
        root._query = "";
        root._testText = "";
        root._errorKey = root._noticeStep === "" || root._noticeStep === root.stepId ? root._notice : "";
        root._notice = "";
        root._noticeStep = "";
        root._keyboardPart = "layout";
        root._beginList();
        if (resend !== null) root._last = resend;
        let step = root._plan === null ? undefined : root._plan.steps.find(s => s.id === root.stepId);
        if (root.stepId === "hostname") {
            root._hostname = root._openHostname(step);
        } else if (root.stepId === "account" && step !== undefined) {
            root._beginAccount(step);
        } else if (root.stepId === "finish") {
            // A resumed machine: the account and its password are there already, nothing to type.
            root.finish();
        }
    }

    /** The account screen opens on `step` (the plan's): the install's names, or the user's own coming back. */
    function _beginAccount(step: var) {
        let fixed = step.nameLocked === true;
        let name = fixed || root._chosen.accountName === undefined ? step.name : root._chosen.accountName;
        let fullName = fixed ? "" : root._chosen.fullName !== undefined ? root._chosen.fullName : step.fullName;
        root.account.begin(name, fullName, fixed);
    }

    /**
     * What the computer name's card opens on: what the user typed there, else the install's (`confirm`), else the
     * one proposed from the account's names (WizardLists.suggestHostname). A proposal left as it was is made again,
     * from the names as they are now.
     */
    function _openHostname(step: var): string {
        let kept = root._chosen.hostname;
        if (kept !== undefined && kept !== root._chosen.hostnameProposed) return kept;
        let proposed = step !== undefined && step.state === "confirm" ? step.value
            : Lists.suggestHostname(root.account.fullName, root.account.name, root._language());
        root._choose("hostnameProposed", proposed);
        return proposed;
    }

    /** The language chosen, else the install's, else the greeter's own: the one the computer name is proposed in. */
    function _language(): string {
        return root._chosen.language || root._installLanguage() || root.uiLanguage;
    }

    /**
     * The language the install recorded (the plan's) while it is still to apply (`confirm`) or left as the install
     * set it (`skip`); "" when it recorded none or the step is applied: the prefill stays after an apply, and the
     * language applied may be another one, which the system's locale (the greeter's own) already carries.
     */
    function _installLanguage(): string {
        let step = root._plan === null ? undefined : root._plan.steps.find(s => s.id === "language");
        return step !== undefined && (step.state === "confirm" || step.state === "skip") ? step.value : "";
    }

    /** On the language step, the row selected becomes the one the screens are shown in (a search leaves it). */
    function _pickPreview() {
        if (root.stepId === "language" && root._selected !== "") root._previewLanguage = root._selected;
    }

    /** Next on the account: the account is made (unless it is), then its password is set, then it is finished. */
    function _submitAccount() {
        if (root.account.locked) {
            root._sendSetPassword();
            return;
        }
        let line = Protocol.createAccount(root.account.name, root.account.fullName);
        root._send({ op: "create_account", line: line, want: null, then: "created" });
    }

    /**
     * Next on the passphrase: the old and the new one go to the engine, built when sent so the request kept for a
     * retry holds none. Fields left empty on a step that is done send nothing: it goes on.
     */
    function _submitPassphrase() {
        if (root.passphrase.empty) {
            root._advance();
            return;
        }
        root._send({ op: "change_passphrase", build: () => root.passphrase.requestLine(), want: null,
                     then: "passphraseChanged" });
    }

    function _sendSetPassword() {
        root._send({ op: "set_password", build: () => root.account.passwordLine(), want: null, then: "passwordSet" });
    }

    /** A list starts (the step's, or the keyboard's part): its catalogue is asked for if missing, else opened. */
    function _beginList() {
        root._query = "";
        root._listFailed = false;
        let kind = root._kindOf(root.stepId, root._keyboardPart);
        if (kind === "") return;
        if (kind === "variants") {
            // The earlier pick, if this layout has it: a variant of another layout is not a row here.
            let pick = root._chosen.variant !== undefined ? root._chosen.variant : "";
            root._selected = root._allRows.some(row => row.id === pick) ? pick : "";
        } else if (root._catalogs[kind] === undefined) {
            root._selected = "";
            root._send({ op: "catalog", line: Protocol.catalog(kind), want: { kind: kind }, then: "catalog" });
        } else {
            root._openSelection(kind);
        }
    }

    function _takeCatalog(result: var) {
        let catalogs = Object.assign({}, root._catalogs);
        catalogs[result.kind] = result.items;
        root._catalogs = catalogs;
        root._listFailed = false;
        root._openSelection(result.kind);
    }

    /** What is selected when a list opens: the earlier pick, else what the install filled in, else a default. */
    function _openSelection(kind: string) {
        let rows = root._allRows;
        let step = root._plan === null ? undefined : root._plan.steps.find(s => s.id === root.stepId);
        let filled = step !== undefined && step.state === "confirm" ? step.value : "";
        let want = "";
        if (kind === "languages") {
            want = root._chosen.language || filled || Lists.preselectLanguage(rows, root.uiLanguage);
        }
        else if (kind === "layouts") want = root._chosen.layout || filled || root.currentLayout;
        else if (kind === "zones") want = root._chosen.timezone || filled || Lists.preselectZone(rows, root._language());
        root._selected = rows.some(row => row.id === want) ? want : "";
        if (kind === "languages") root._previewLanguage = root._selected;
    }

    /** Next on the keyboard's layout list: the layout's variants, if it has any, are the next question. */
    function _leaveLayout() {
        let layout = root._selected;
        root._choose("layout", layout);
        if (root._catalogs.variants[layout] !== undefined) {
            root._afterVariants(layout);
            return;
        }
        let want = { kind: "variants", layout: layout };
        root._send({ op: "catalog", line: Protocol.catalogVariants(layout), want: want, then: "variants" });
    }

    function _takeVariants(result: var) {
        let variants = Object.assign({}, root._catalogs.variants);
        variants[result.layout] = result.items;
        let catalogs = Object.assign({}, root._catalogs);
        catalogs.variants = variants;
        root._catalogs = catalogs;
        root._listFailed = false;
        root._afterVariants(result.layout);
    }

    function _afterVariants(layout: string) {
        if (root._catalogs.variants[layout].length === 0) {
            // Nothing to choose: the layout alone is applied.
            root._choose("variant", "");
            root._selected = "";
            let line = Protocol.applyKeyboard(layout, "");
            let sent = { layout: layout, variant: "" };
            root._send({ op: "apply", step: "keyboard", line: line, want: null, sent: sent, then: "applied" });
            return;
        }
        root._keyboardPart = "variant";
        root._beginList();
    }
}

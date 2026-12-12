import QtQuick
import "WizardProtocol.mjs" as Protocol
import "WizardLists.mjs" as Lists

/**
 * The account screen's state (docs/first-boot-wizard.md, "The password"): the
 * user name, the full name and the password typed twice. It is the only
 * place a password lives in the greeter before the hand-off.
 *
 * The user name follows the full name (WizardLists.suggestUserName) until one
 * is typed; what was typed then stays, even emptied. When the screen opens
 * (begin), a name it is given (the install's, or the user's coming back)
 * counts as typed, unless it is empty or the very one proposed.
 *
 * The password:
 *   - is in `_password` (and its confirmation in `_confirm`), written by
 *     setPassword() and setConfirm() from the fields and read by exactly two
 *     functions: passwordLine() (builds the one `set_password` request) and
 *     takeHandOff() (gives it to the login once, see below). It is never
 *     copied into another property, a model or a log, and never trimmed or
 *     changed: the bytes sent to the engine are the bytes the login gets;
 *   - is checked (WizardProtocol.checkPassword) and compared with its
 *     confirmation here, and only error keys leave this file, never a value;
 *   - is dropped by clear(): when a step is entered or left (but for the one
 *     pass from this card to the computer name's by Next, which only hides
 *     it: Finish is there, WizardFlow._accountToHostname), on Back, when the
 *     engine refuses it or the account, when the wizard gives up, and right
 *     after the hand-off. `cleared` tells the fields to empty themselves. (A
 *     QML string cannot be wiped: the greeter's swap must be encrypted or
 *     zram.)
 *
 * While a request is in flight (`frozen`) nothing typed is taken, so what the
 * engine got is what the login gets.
 *
 * The hand-off: once the engine has set the password (`markSet()`), the login
 * that follows the wizard takes `{name, password}` through takeHandOff(),
 * which gives it once and clears it.
 */
QtObject {
    id: root

    /** The user name as typed, or proposed from the full name (or the one the engine named, `locked`). */
    property string name: ""
    /** The full name as typed; may be empty. */
    property string fullName: ""
    /** The account exists: its name is shown, not asked. */
    property bool locked: false
    /** The password fields show what is typed (a switch of the fields' echo; nothing else). */
    property bool reveal: false
    /** A request is in flight: the names and the passwords do not change (the flow sets it). */
    property bool frozen: false

    /** How many characters are typed, never which. */
    readonly property int passwordLength: root._password.length
    readonly property int confirmLength: root._confirm.length
    /** The engine has set the password: the login may take it. */
    readonly property bool passwordSet: root._set

    /** The string key of what is wrong with each part, "" for nothing (an empty part says nothing, Next waits). */
    readonly property string nameErrorKey: root.locked || root.name === "" || root._nameCode === null
        ? "" : Lists.accountErrorKey("name", root._nameCode)
    readonly property string fullNameErrorKey: root._fullNameCode === null
        ? "" : Lists.accountErrorKey("fullName", root._fullNameCode)
    readonly property string passwordErrorKey: root._password === "" || root._passwordCode === null
        ? "" : Lists.accountErrorKey("password", root._passwordCode)
    readonly property string confirmErrorKey: root._confirm !== "" && root._confirm !== root._password
        ? Lists.ACCOUNT_MISMATCH_KEY : ""
    /** The first of them: the one line the screen shows. */
    readonly property string errorKey: root.nameErrorKey !== "" ? root.nameErrorKey
        : root.fullNameErrorKey !== "" ? root.fullNameErrorKey
        : root.passwordErrorKey !== "" ? root.passwordErrorKey : root.confirmErrorKey
    /** Every part is fine and the two passwords are the same: Next may go. */
    readonly property bool valid: (root.locked || root._nameCode === null) && root._fullNameCode === null
        && root._passwordCode === null && root._confirm === root._password

    /** The fields empty themselves. */
    signal cleared()

    /** The screen opens, no password typed: the user name given counts as typed unless "" or the one proposed. */
    function begin(name: string, fullName: string, locked: bool) {
        root.clear();
        let proposed = Lists.suggestUserName(fullName);
        root._nameTyped = name !== "" && name !== proposed;
        root.name = root._nameTyped ? name : proposed;
        root.fullName = fullName;
        root.locked = locked;
    }

    function setName(text: string) {
        if (root.locked || root.frozen) return;
        root._nameTyped = true;
        root.name = text;
    }

    function setFullName(text: string) {
        if (root.locked || root.frozen) return;
        root.fullName = text;
        if (!root._nameTyped) root.name = Lists.suggestUserName(text);
    }

    function setPassword(text: string) {
        if (!root.frozen) root._password = text;
    }

    function setConfirm(text: string) {
        if (!root.frozen) root._confirm = text;
    }

    function setReveal(shown: bool) {
        root.reveal = shown;
    }

    /** The account was made: its name is fixed from here. */
    function lock() {
        root.locked = true;
    }

    /** The engine set the password. */
    function markSet() {
        root._set = true;
    }

    /** The `set_password` request line, or null when the password is not one the engine would take. */
    function passwordLine(): var {
        return Protocol.setPassword(root._password);
    }

    /** The login's turn: `{name, password}` once, only after the engine set the password, else null. Clears. */
    function takeHandOff(): var {
        if (!root._set) return null;
        let handOff = { name: root.name, password: root._password };
        root.clear();
        return handOff;
    }

    /** Forget both passwords (and that one was set), hide them, and tell the fields. */
    function clear() {
        root._password = "";
        root._confirm = "";
        root._set = false;
        root.reveal = false;
        root.cleared();
    }

    property string _password: ""
    property string _confirm: ""
    property bool _set: false
    /** A user name was typed: the full name no longer changes it. */
    property bool _nameTyped: false

    readonly property var _nameCode: Protocol.checkName(root.name)
    readonly property var _fullNameCode: Protocol.checkFullName(root.fullName)
    readonly property var _passwordCode: Protocol.checkPassword(root._password)
}

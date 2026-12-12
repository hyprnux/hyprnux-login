import QtQuick
import "WizardProtocol.mjs" as Protocol
import "WizardLists.mjs" as Lists

/**
 * The disk passphrase screen's state (docs/first-boot-wizard.md, "The disk passphrase"): the new passphrase,
 * its confirmation and, once the engine said the installer's temporary key does not open the disk, the
 * old one. It is the only place these three live in the greeter.
 *
 * They:
 *   - are in `_passphrase`, `_confirm` and `_old`, written by setPassphrase(), setConfirm() and setOld() from
 *     the fields and read by exactly one function: requestLine() (builds the one `change_passphrase` request).
 *     Never copied into another property, a model or a log, never trimmed or changed: the bytes sent to the
 *     engine are the bytes typed;
 *   - are checked (WizardProtocol.checkPassword, checkOldKey) and compared here, and only error keys leave
 *     this file, never a value;
 *   - are dropped by clear(): when a step is entered or left, on Back, when the engine refuses them or does
 *     not answer, when the wizard gives up and after the engine took them. `cleared` tells the fields to empty
 *     themselves. (A QML string cannot be wiped: the greeter's swap must be encrypted or zram.)
 *
 * While a request is in flight (`frozen`) nothing typed is taken. After a change that failed part way (`held`)
 * nothing typed is taken either, until clear(): the only way on is the same request again.
 */
QtObject {
    id: root

    /** The fields show what is typed (a switch of the fields' echo; nothing else). */
    property bool reveal: false
    /** A request is in flight: nothing typed changes (the flow sets it). */
    property bool frozen: false

    /** The old passphrase is asked too: the installer's temporary key did not open the disk. */
    readonly property bool oldAsked: root._oldAsked
    /** A change failed part way: what is typed stays as it is, to be sent again unchanged. */
    readonly property bool held: root._held
    /**
     * A change ran on the disk, or may have, since the greeter started (taken, failed part way, or its reply lost):
     * the installer's temporary key may no longer open it. Neither clear() nor begin() forgets it.
     */
    readonly property bool changedBefore: root._changedBefore
    /** How many characters are typed, never which. */
    readonly property int passphraseLength: root._passphrase.length
    readonly property int confirmLength: root._confirm.length
    readonly property int oldLength: root._old.length
    /** Nothing is typed in any field. */
    readonly property bool empty: root._passphrase === "" && root._confirm === "" && root._old === ""

    /** The string key of what is wrong with each part, "" for nothing (an empty part says nothing, Next waits). */
    readonly property string passphraseErrorKey: root._passphrase === "" || root._passphraseCode === null
        ? "" : Lists.passphraseErrorKey(root._passphraseCode)
    readonly property string oldErrorKey: !root._oldAsked || root._old === "" || root._oldCode === null
        ? "" : Lists.passphraseErrorKey(root._oldCode)
    readonly property string confirmErrorKey: root._confirm !== "" && root._confirm !== root._passphrase
        ? Lists.PASSPHRASE_MISMATCH_KEY : ""
    /** The engine refuses a new passphrase equal to the old one. */
    readonly property string sameErrorKey: root._oldAsked && root._old !== "" && root._old === root._passphrase
        ? Lists.PASSPHRASE_SAME_KEY : ""
    /** The first of them: the one line the screen shows. */
    readonly property string errorKey: root.oldErrorKey !== "" ? root.oldErrorKey
        : root.passphraseErrorKey !== "" ? root.passphraseErrorKey
        : root.confirmErrorKey !== "" ? root.confirmErrorKey : root.sameErrorKey
    /** Every asked part is fine and the two passphrases are the same: Next may send. */
    readonly property bool valid: root._passphraseCode === null && root._confirm === root._passphrase
        && (!root._oldAsked || (root._oldCode === null && root.sameErrorKey === ""))

    /** The fields empty themselves. */
    signal cleared()

    /** The screen opens: nothing typed, the old passphrase not asked. */
    function begin() {
        root._oldAsked = false;
        root.clear();
    }

    function setPassphrase(text: string) {
        if (!root.frozen && !root._held) root._passphrase = text;
    }

    function setConfirm(text: string) {
        if (!root.frozen && !root._held) root._confirm = text;
    }

    function setOld(text: string) {
        if (!root.frozen && !root._held) root._old = text;
    }

    function setReveal(shown: bool) {
        root.reveal = shown;
    }

    /** The engine said the temporary key does not open the disk: the old one is asked from now on. */
    function askOld() {
        root._oldAsked = true;
    }

    /** A change failed part way: what is typed is kept as it is, for the same request again. */
    function hold() {
        root._held = true;
    }

    /** A change ran on the disk, or may have (see `changedBefore`). */
    function markChanged() {
        root._changedBefore = true;
    }

    /** The `change_passphrase` request line, or null when what is typed is not what the engine would take. */
    function requestLine() {
        if (!root.valid) return null;
        return Protocol.changePassphrase(root._passphrase, root._oldAsked ? root._old : undefined);
    }

    /**
     * Forget the three passphrases, hide them, end the hold and tell the fields. The old one stays asked (begin()
     * resets that).
     */
    function clear() {
        root._held = false;
        root._passphrase = "";
        root._confirm = "";
        root._old = "";
        root.reveal = false;
        root.cleared();
    }

    property string _passphrase: ""
    property string _confirm: ""
    property string _old: ""
    property bool _oldAsked: false
    property bool _held: false
    property bool _changedBefore: false

    readonly property var _passphraseCode: Protocol.checkPassword(root._passphrase)
    readonly property var _oldCode: Protocol.checkOldKey(root._old)
}

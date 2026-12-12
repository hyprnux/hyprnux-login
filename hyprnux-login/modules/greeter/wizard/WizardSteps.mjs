import { CLIENT_ERRORS, ENGINE_ERRORS } from "./WizardProtocol.mjs";

/**
 * The first-boot wizard's plan and its reaction to replies
 * (docs/first-boot-wizard.md "What it asks"). Pure: takes what
 * WizardProtocol.parseReply returned, does no I/O.
 *
 * `plan(status)` turns a parsed `status` into the ordered steps and the one to
 * show. `afterReply(op, result, busyBefore)` says what the screen does with
 * a reply, and `errorKey(code)` names the string it shows: the keys are
 * `shell.ui.greeter.wizard.error.<code>`; the strings live in the catalogues.
 */

/**
 * The four settings the install config may answer. The first three are asked in this order, before the disk and the
 * account; the computer name is asked last, after the account (it is proposed from the account's names).
 */
export const SETTINGS = Object.freeze(["language", "keyboard", "timezone", "hostname"]);

/** Prefix of every error string key. */
export const ERROR_KEY_PREFIX = "shell.ui.greeter.wizard.error.";

/** What the screen does with a reply. */
export const ACTIONS = Object.freeze({
    advance: "advance",     // the step went through: go on (ask `status` again to see the engine's own view)
    stay: "stay",           // stay on the step and show `key`
    reload: "reload",       // the phase moved: ask `status` again and resume
    login: "login",         // the machine is configured (or finished): show the normal login
    recheck: "recheck",     // `finish` failed inside the engine: ask `status` to see whether it closed
    retry: "retry",         // the engine was busy: send the same request again, once
    wait: "wait",           // the engine is still on a call whose reply was lost: ask again a little later
    console: "console"      // give up: the console assistant takes over
});

const _own = (object, key) => Object.prototype.hasOwnProperty.call(object, key);

/** The key of the string shown for an error code; a code nobody knows reads as `internal`. */
export function errorKey(code) {
    const known = typeof code === "string"
        && (ENGINE_ERRORS.indexOf(code) >= 0 || CLIENT_ERRORS.indexOf(code) >= 0);
    return ERROR_KEY_PREFIX + (known ? code : "internal");
}

/** Every error code the screen can name, each with its string key. */
export function errorKeys() {
    const keys = {};
    for (const code of ENGINE_ERRORS.concat(CLIENT_ERRORS)) keys[code] = errorKey(code);
    return keys;
}

function _setting(id, status) {
    const answered = _own(status.prefill, id);
    const value = answered ? status.prefill[id] : "";
    let state = "ask";
    if (status.applied.indexOf(id) >= 0) state = "done";
    else if (answered) state = status.confirm.indexOf(id) >= 0 ? "confirm" : "skip";
    return { id: id, state: state, value: value };
}

function _plan(status, steps) {
    const shown = steps.filter((step) => step.state === "ask" || step.state === "confirm" || step.state === "password");
    return {
        phase: status.phase,
        user: status.user,
        steps: steps,
        pending: shown.map((step) => step.id),
        current: shown.length > 0 ? shown[0].id : ""
    };
}

/**
 * The wizard's plan for a parsed `status` (`{ok: true, phase, user, applied,
 * disk, prefill, confirm}`), or `null` for anything else.
 *
 * `steps` lists every step in order, each `{id, state, value}`:
 *   - language, keyboard, timezone: `state` is `done` (applied), `skip` (the
 *     install answered it, to apply nothing more), `confirm` (shown filled in
 *     with `value`, applied on Next) or `ask`;
 *   - passphrase, only when the disk needs it (or it is applied): `ask` or
 *     `done`;
 *   - account: always shown, `ask` with `name`, `fullName` (the prefill, ""
 *     when none) and `nameLocked: false`;
 *   - hostname, last, the same four states as the first three: when it is
 *     shown (`ask` or `confirm`) it follows the account, and Finish is on it.
 * In `pending-password` the plan is the account step alone, `state:
 * "password"`, `name` the account the engine named and `nameLocked: true`
 * (the password is all that is asked). In `account-ready` it is one `finish`
 * step.
 *
 * `pending` lists the ids still to show, in order, and `current` the first of
 * them (never empty: the account, the password or `finish` always remains).
 */
export function plan(status) {
    if (status === null || typeof status !== "object" || status.ok !== true) return null;
    if (status.phase === "pending-password") {
        return _plan(status, [{ id: "account", state: "password", name: status.user, fullName: "", nameLocked: true }]);
    }
    if (status.phase === "account-ready") {
        return _plan(status, [{ id: "finish", state: "ask", value: "" }]);
    }
    if (status.phase !== "fresh") return null;
    const steps = SETTINGS.filter((id) => id !== "hostname").map((id) => _setting(id, status));
    if (status.disk === "needed" || status.applied.indexOf("passphrase") >= 0) {
        steps.push({ id: "passphrase", state: status.applied.indexOf("passphrase") >= 0 ? "done" : "ask", value: "" });
    }
    steps.push({
        id: "account",
        state: "ask",
        name: _own(status.prefill, "name") ? status.prefill.name : "",
        fullName: _own(status.prefill, "full_name") ? status.prefill.full_name : "",
        nameLocked: false
    });
    steps.push(_setting("hostname", status));
    return _plan(status, steps);
}

/**
 * The operations that change something for good: when the engine goes away under them, `status` finds out
 * where it is (the account step's two, and the disk passphrase).
 */
const _LOSS_OPS = Object.freeze(["create_account", "set_password", "change_passphrase"]);

/** Which code is legitimate for which operation: a code outside its operations is a broken engine. */
const _STAY_OPS = Object.freeze({
    "invalid-value": ["catalog", "apply", "change_passphrase", "create_account", "set_password"],
    "name-taken": ["create_account"],
    "password-rejected": ["set_password"],
    "wrong-passphrase": ["change_passphrase"],
    "no-keyslot": ["change_passphrase"]
});

function _reaction(action, code, busy) {
    const needsKey = action === ACTIONS.stay || action === ACTIONS.console;
    return { action: action, key: needsKey ? errorKey(code) : "", busy: busy };
}

/**
 * What the screen does with the result of `op` (a WizardProtocol result).
 * `busyBefore` counts the `busy` replies just before this one (0 after any
 * other reply). Returns `{action, key, busy}`:
 *   - `ok`: `advance`, except from `finish`: the engine has ended and its
 *     socket is gone, so `login` (no further request);
 *   - `already-configured`, from ANY operation: `login`;
 *   - `internal` from `finish`: `recheck` (ask `status`: `already-configured`
 *     means it closed, `account-ready` means nothing did and `finish` is sent
 *     once more, being idempotent; the caller gives up if that fails too);
 *   - `internal` from `set_password`: `reload` (the engine's login check failed,
 *     it removed the account and went back to `fresh`: ask `status`, follow
 *     the new plan, the user types again);
 *   - `internal` from `change_passphrase`: `stay` (the change may have run part way: the disk still opens
 *     with one of the two passphrases, and the same call sent again finishes it);
 *   - a client failure (no answer, a refused or closed connection, a reply
 *     that is not the protocol's) from `create_account`, `set_password` or `change_passphrase`:
 *     `reload` (the engine may have gone away and come back: ONE new
 *     connection asks `status`; if that gets no answer either, `console`);
 *   - `busy` while `lostCall` (a call whose reply was lost may still be running in the engine, within its time
 *     limit): `wait`, the streak unchanged;
 *   - `busy`: `retry` the first time, `console` the second time in a row;
 *   - `wrong-state`: `reload` (from `status` itself it cannot be: `console`);
 *   - `invalid-value`, `name-taken`, `password-rejected`, `wrong-passphrase`,
 *     `no-keyslot`: `stay` with that code's key, for the operations that can
 *     answer it, else `console`;
 *   - `internal`, `invalid-request`, `invalid-reply`, `timeout`, anything
 *     else, or a result that is not a result: `console`.
 * `key` is set for `stay` and `console` only; `busy` is the new count.
 */
export function afterReply(op, result, busyBefore, lostCall) {
    if (result === null || typeof result !== "object" || typeof result.ok !== "boolean") {
        return _reaction(ACTIONS.console, "invalid-reply", 0);
    }
    if (result.ok) return _reaction(op === "finish" ? ACTIONS.login : ACTIONS.advance, "", 0);
    const code = errorKey(result.error).slice(ERROR_KEY_PREFIX.length);
    if (code === "already-configured") return _reaction(ACTIONS.login, code, 0);
    if (code === "internal" && op === "finish") return _reaction(ACTIONS.recheck, code, 0);
    if (code === "internal" && op === "set_password") return _reaction(ACTIONS.reload, code, 0);
    if (code === "internal" && op === "change_passphrase") return _reaction(ACTIONS.stay, code, 0);
    if (result.client === true && _LOSS_OPS.indexOf(op) >= 0) return _reaction(ACTIONS.reload, code, 0);
    if (code === "busy") {
        const before = Number.isInteger(busyBefore) && busyBefore > 0 ? busyBefore : 0;
        if (lostCall === true) return _reaction(ACTIONS.wait, code, before);
        const streak = before + 1;
        return _reaction(streak >= 2 ? ACTIONS.console : ACTIONS.retry, code, streak);
    }
    if (code === "wrong-state") return _reaction(op === "status" ? ACTIONS.console : ACTIONS.reload, code, 0);
    if (_own(_STAY_OPS, code)) {
        return _reaction(_STAY_OPS[code].indexOf(op) >= 0 ? ACTIONS.stay : ACTIONS.console, code, 0);
    }
    return _reaction(ACTIONS.console, code, 0);
}

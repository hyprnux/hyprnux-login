.pragma library

.import "GreeterCommands.js" as Commands
.import "GreeterText.js" as GreeterText
.import "LastUser.js" as LastUser

/**
 * The session picker's rules (docs/hyprnux-login.md, « Talking to greetd » and « Session choice »).
 *
 * greeter.json may carry a frozen `sessions` list that render-config (root)
 * built from root-owned .desktop files. The property kept here: the argv of
 * `Greetd.launch` is either the built-in constant or one entry of that list,
 * found by exact id equality after this file checked it again. Nothing from
 * the keyboard, PAM text or a user-writable file reaches it: `last-session`
 * only ever selects an id that is already in the list.
 *
 * Pure: takes the file's text and the parsed lists, does no I/O.
 */

/** The built-in session's id (reserved: no listed entry may use it). */
const BUILTIN_ID = "hyprnux";

const _ID_RE = /^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/;
const _RESERVED = ["hyprnux", "default"];
const _SHA256_RE = /^[0-9A-Fa-f]{64}$/;
const _DESKTOP_RE = /^[A-Za-z0-9_:-]+$/;
/** A word is printable ASCII with no blank (U+0021..U+007E): what render-config keeps from Exec (« Session choice »). */
const _WORD_ASCII_RE = /^[\x21-\x7e]+$/;
/**
 * greetd joins `cmd` with spaces and hands it to /bin/sh -c (« Talking to greetd »): a word
 * holding one of the characters render-config refuses in Exec (« Session choice ») is never
 * launched, even if it came from the list.
 */
const _WORD_REFUSED_RE = /["'\\$`;|&<>*?~(){}#\[\]%]/;
/** A `.` or `..` segment, or an empty one (`//`): not a real path. */
const _PATH_ODD_RE = /(^|\/)\.\.?(\/|$)|\/\//;

const _MAX_ENTRIES = 16;
/** How many elements of the list are looked at (render-config writes at most 16). */
const _MAX_SCANNED = 64;
const _MAX_NAME = 64;
const _MAX_ARGV = 32;
/** The joined argv, as greetd hands it to the shell (render-config's cap on Exec). */
const _MAX_COMMAND = 4096;
const _MAX_ENV = 3;
const _MAX_LAST_LINES = 64;
/** characters (UTF-16 units), not bytes: a line holding any other character never counts anyway. */
const _MAX_LAST_CHARS = 8192;

function _isPlainObject(v) {
    return v !== null && typeof v === "object" && !Array.isArray(v);
}

function _idOk(id) {
    return typeof id === "string" && _ID_RE.test(id) && id.indexOf("..") === -1 && _RESERVED.indexOf(id) === -1;
}

function _argvOk(argv) {
    if (!Array.isArray(argv) || argv.length === 0 || argv.length > _MAX_ARGV) return false;
    let joined = argv.length - 1;
    for (let i = 0; i < argv.length; i++) {
        let word = argv[i];
        if (typeof word !== "string" || !_WORD_ASCII_RE.test(word) || _WORD_REFUSED_RE.test(word)) return false;
        joined += word.length;
    }
    if (joined > _MAX_COMMAND) return false;
    return argv[0].charAt(0) === "/" && !_PATH_ODD_RE.test(argv[0]);
}

/** At most three strings, each one of the three forms render-config writes, none twice. */
function _envOk(env, id) {
    if (!Array.isArray(env) || env.length > _MAX_ENV) return false;
    let kinds = [];
    for (let i = 0; i < env.length; i++) {
        let item = env[i];
        if (typeof item !== "string") return false;
        let kind;
        if (item === "XDG_SESSION_TYPE=wayland") kind = "type";
        else if (item.startsWith("XDG_CURRENT_DESKTOP=") && _DESKTOP_RE.test(item.slice("XDG_CURRENT_DESKTOP=".length))) kind = "desktop";
        else if (item === "XDG_SESSION_DESKTOP=" + id) kind = "session";
        else return false;
        if (kinds.indexOf(kind) !== -1) return false;
        kinds.push(kind);
    }
    return true;
}

/** One entry, checked again: { id, label, argv, env } or null. */
function _entry(raw) {
    if (!_isPlainObject(raw) || !_idOk(raw.id)) return null;
    let label = GreeterText.clean(raw.name, _MAX_NAME, false);
    if (label === "" || !_argvOk(raw.argv) || !_envOk(raw.env, raw.id)) return null;
    if (typeof raw.sha256 !== "string" || !_SHA256_RE.test(raw.sha256)) return null;
    return { id: raw.id, label: label, argv: raw.argv.slice(), env: raw.env.slice() };
}

/**
 * greeter.json's `sessions`: every entry checked again, whatever render-config
 * did. An entry that fails any rule is dropped; so is a second one with an
 * id already kept. At most 16 are kept (render-config's own cap).
 *
 * @param {*} sessions greeter.json's `sessions` (anything: not an array gives [])
 * @returns {Array<{id: string, label: string, argv: Array<string>, env: Array<string>}>}
 *          `label` is the name root resolved for the login language.
 */
function parse(sessions) {
    if (!Array.isArray(sessions)) return [];
    let out = [];
    let ids = [];
    let scanned = Math.min(sessions.length, _MAX_SCANNED);
    for (let i = 0; i < scanned && out.length < _MAX_ENTRIES; i++) {
        let entry = _entry(sessions[i]);
        if (entry === null || ids.indexOf(entry.id) !== -1) continue;
        ids.push(entry.id);
        out.push(entry);
    }
    return out;
}

/**
 * What the picker lists: the built-in Hyprnux session first, then `list`
 * (parse()'s result) in its order.
 *
 * @returns {Array<{id: string, label: string}>}
 */
function choices(list) {
    let out = [{ id: BUILTIN_ID, label: "Hyprnux" }];
    for (let i = 0; i < list.length; i++) out.push({ id: list[i].id, label: list[i].label });
    return out;
}

/**
 * The session preselected: the remembered id when it is in `list`, else the
 * built-in one. Whatever `remembered` holds (a trapped file line included), the
 * result is always an id that launchFor() accepts.
 *
 * @param {Array} list parse()'s result
 * @param {*} remembered an account's `last-session` id, or anything
 * @returns {string}
 */
function pickDefault(list, remembered) {
    if (typeof remembered !== "string") return BUILTIN_ID;
    for (let i = 0; i < list.length; i++) {
        if (list[i].id === remembered) return remembered;
    }
    return BUILTIN_ID;
}

/**
 * The one place `Greetd.launch`'s arguments come from (« Talking to greetd »). The built-in id
 * gives the constants; an id of `list` gives exactly that entry's argv and
 * env; anything else gives null, and the greeter shows the launch error and
 * launches nothing. There is no fallback to another session.
 *
 * @param {*} id the session chosen on screen (or the validated remembered one)
 * @param {Array} list parse()'s result
 * @returns {?{argv: Array<string>, env: Array<string>}}
 */
function launchFor(id, list) {
    if (id === BUILTIN_ID) return { argv: Commands.launchCommand(), env: Commands.launchEnvironment() };
    if (typeof id !== "string" || !Array.isArray(list)) return null;
    for (let i = 0; i < list.length; i++) {
        if (list[i].id === id) return { argv: list[i].argv.slice(), env: list[i].env.slice() };
    }
    return null;
}

// -- last-session: "user<TAB>id\n" per account, in the greeter's state folder --

/** `user` is an account name the greeter is showing, by `last-user`'s own rule (LastUser.validate: a bare name, no newline). */
function _userShown(user, shownUsers) {
    return typeof user === "string" && LastUser.validate(user, shownUsers) === user;
}

/** `id` is the built-in session or in `list`. */
function _idKnown(id, list) {
    if (id === BUILTIN_ID) return true;
    for (let i = 0; i < list.length; i++) {
        if (list[i].id === id) return true;
    }
    return false;
}

/**
 * Strict read of `last-session`. A line counts only with exactly one TAB, an
 * account the greeter shows, and an id that is the built-in one or in `list`;
 * any other line is ignored. An account on two counting lines is ignored on
 * both. A file over 64 lines or 8192 characters is ignored whole.
 *
 * @param {*} text the file's content ("" or missing gives [])
 * @param {Array<{name: string}>} shownUsers UserList.parse()'s result
 * @param {Array} list parse()'s result
 * @returns {Array<{user: string, id: string}>} One entry per account, in file order.
 */
function parseLast(text, shownUsers, list) {
    if (typeof text !== "string" || text === "" || text.length > _MAX_LAST_CHARS) return [];
    let lines = text.split("\n");
    if (lines[lines.length - 1] === "") lines.pop();
    if (lines.length > _MAX_LAST_LINES) return [];
    let entries = [];
    for (let i = 0; i < lines.length; i++) {
        let parts = lines[i].split("\t");
        if (parts.length !== 2) continue;
        if (!_userShown(parts[0], shownUsers) || !_idKnown(parts[1], list)) continue;
        entries.push({ user: parts[0], id: parts[1], twice: false });
    }
    // Both lines of an account listed twice are dropped.
    for (let i = 0; i < entries.length; i++) {
        for (let j = i + 1; j < entries.length; j++) {
            if (entries[i].user === entries[j].user) entries[i].twice = entries[j].twice = true;
        }
    }
    return entries.filter(e => !e.twice).map(e => ({ user: e.user, id: e.id }));
}

/**
 * The session remembered for an account.
 *
 * @param {Array<{user: string, id: string}>} entries parseLast()'s result
 * @param {string} user
 * @returns {string} The id, or "" when the account has none.
 */
function rememberedFor(entries, user) {
    for (let i = 0; i < entries.length; i++) {
        if (entries[i].user === user) return entries[i].id;
    }
    return "";
}

/**
 * The `last-session` file's text after `user` logged in with `id`: the other
 * accounts' valid lines kept as they are, this account's line replaced (or
 * added at the end). Null unless both would pass the strict read.
 *
 * @param {*} text the file's current content
 * @param {string} user the account PAM accepted
 * @param {string} id the session launched
 * @param {Array<{name: string}>} shownUsers
 * @param {Array} list parse()'s result
 * @returns {?string}
 */
function serializeLast(text, user, id, shownUsers, list) {
    if (!_userShown(user, shownUsers) || typeof id !== "string" || !_idKnown(id, list)) return null;
    let entries = parseLast(text, shownUsers, list);
    let at = entries.findIndex(e => e.user === user);
    if (at >= 0) entries[at] = { user: user, id: id };
    else entries.push({ user: user, id: id });
    // A full file drops its oldest lines (the top ones).
    while (entries.length > _MAX_LAST_LINES) entries.shift();
    return entries.map(e => e.user + "\t" + e.id + "\n").join("");
}

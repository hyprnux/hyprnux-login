/**
 * The first-boot wizard's wire protocol, greeter side: the ONLY place the
 * request grammar lives (hyprnux-firstboot's docs/wire-protocol.md is the
 * reference, src/wire.rs and src/validate.rs the engine's own check).
 *
 * Requests. One builder per operation. Each returns the request line (a flat
 * JSON object of strings, the keys in the documented order, then "\n") or
 * `null` when a value breaks the client-side rule: the greeter never sends
 * what the engine would refuse. The engine checks everything again.
 *
 * Replies. `parseReply` reads one reply line strictly and returns a plain
 * object, never the raw line: `{ok: true, ...}` or
 * `{ok: false, error: <code>, client: <bool>}`. A reply that is not what the
 * protocol allows is the client-side result `invalid-reply`; an error code the
 * client does not know reads as `internal`; reply keys it does not know are
 * ignored.
 *
 * Secrets. A password, a passphrase or any request text is never put in a
 * returned diagnostic, an error or a log: a failed check says which rule
 * broke, by a stable code, never what the value was. The values are sent as
 * typed: no trimming, no normalisation. This module prints nothing.
 *
 * Lengths in bytes are UTF-8 bytes, counted here (`measure`); lengths in
 * characters are Unicode code points, as the engine counts them.
 *
 * Pure: tests/tst_wizard_protocol.qml.
 */

/**
 * A request line is at most this many bytes, its newline excluded. (The engine
 * also refuses a value over 1024 bytes; every value rule below is far under it.)
 */
export const MAX_REQUEST_BYTES = 4096;
/** A reply line is at most this many bytes, its newline excluded. */
export const MAX_REPLY_BYTES = 262144;
/** A catalog holds at most this many items; more is `invalid-reply`. */
export const MAX_ITEMS = 2048;
/** A catalog item's description is at most this many characters. */
export const MAX_NAME_CHARS = 256;
/** A zone's `utc_offset` is a whole number of seconds at most this far from 0 (24:59:59, POSIX's widest offset). */
export const MAX_UTC_OFFSET = 89999;

/** The five steps `status` may list as applied, in the order the wizard asks them. */
export const STEPS = Object.freeze(["language", "keyboard", "timezone", "hostname", "passphrase"]);

/** The error codes the engine sends today, and the ones it plans (a reply holding any other reads as `internal`). */
export const ENGINE_ERRORS = Object.freeze([
    "already-configured", "busy", "wrong-state", "invalid-request", "invalid-value", "internal",
    "name-taken", "password-rejected", "wrong-passphrase", "no-keyslot"
]);
/** The results the client itself makes: no engine sends them. */
export const CLIENT_ERRORS = Object.freeze(["invalid-reply", "timeout"]);

/** The operations a reply is read for. */
export const OPERATIONS = Object.freeze([
    "status", "catalog", "apply", "change_passphrase", "create_account", "set_password", "finish"
]);

const _own = (object, key) => Object.prototype.hasOwnProperty.call(object, key);

/**
 * How long the engine may take to answer, in seconds, per operation: the
 * longest it guarantees (the source is the engine's docs/wire-protocol.md,
 * "Time limits"). The only place these numbers live. `apply` has one limit
 * per step. The keyboard's figure will grow when the initramfs rebuild comes. `status` asks the disk itself
 * (the engine tries the install's temporary key on up to three disks), hence its 100. `change_passphrase` is
 * the longest: the engine adds the new passphrase on up to three disks, rebuilds both initramfs images and
 * removes the old keys, hence its 1925.
 */
export const TIME_LIMITS = Object.freeze({
    status: 100,
    catalog: 30,
    apply: Object.freeze({ language: 340, keyboard: 130, timezone: 50, hostname: 40 }),
    create_account: 150,
    set_password: 180,
    change_passphrase: 1925,
    finish: 40
});

/**
 * The time limit of one request, in milliseconds: `op` is one of OPERATIONS,
 * `step` the step of an `apply`. `null` for an operation or step the table
 * does not know (the client then keeps its own default).
 */
export function timeLimitMs(op, step) {
    if (!_own(TIME_LIMITS, op)) return null;
    const limit = op === "apply" ? (_own(TIME_LIMITS.apply, step) ? TIME_LIMITS.apply[step] : null) : TIME_LIMITS[op];
    return typeof limit === "number" ? limit * 1000 : null;
}

/**
 * Account names the wizard never creates: the engine's own list
 * (hyprnux-firstboot src/validate.rs, RESERVED_NAMES). It is a client-side
 * pre-filter, NOT exhaustive: a name the system already uses comes back from
 * the engine as `name-taken`.
 */
export const RESERVED_NAMES = Object.freeze([
    "root", "nobody", "nogroup", "daemon", "bin", "sys", "sync", "games", "man", "lp", "mail",
    "news", "uucp", "proxy", "backup", "adm", "wheel", "sudo", "users", "dbus", "polkitd",
    "greeter"
]);
/** Prefixes of the names the system and the distribution keep (same source). */
export const RESERVED_PREFIXES = Object.freeze(["systemd-", "hyprnux"]);

const _USER_MAX_CHARS = 32;
const _FULL_NAME_MAX_CHARS = 64;
const _HOSTNAME_MAX_BYTES = 63;
const _LANGUAGE_MAX_BYTES = 32;
const _ZONE_MAX_BYTES = 64;
const _ZONE_MAX_COMPONENTS = 3;
const _LAYOUT_MAX_BYTES = 32;
const _PASSWORD_MIN_CHARS = 8;
const _SECRET_MAX_BYTES = 511;
/** A unix socket address holds this many bytes of path (sun_path, its NUL excluded). */
const _SOCKET_PATH_MAX_BYTES = 107;

const _LANGUAGE_RE = /^[a-z]{2,3}(_[A-Z]{2})?(@[a-z]+)?\.UTF-8$/;
const _NEUTRAL_LANGUAGE = "C.UTF-8";

const _isObject = (v) => v !== null && typeof v === "object" && !Array.isArray(v);

/**
 * Byte and character counts of `text`, or `null` when it is not valid text
 * (a lone surrogate has no UTF-8 form). Counted by hand: bytes are UTF-8
 * bytes, characters are code points.
 */
export function measure(text) {
    let bytes = 0;
    let chars = 0;
    for (let i = 0; i < text.length; i++) {
        const unit = text.charCodeAt(i);
        chars++;
        if (unit < 0x80) {
            bytes += 1;
        } else if (unit < 0x800) {
            bytes += 2;
        } else if (unit >= 0xD800 && unit <= 0xDBFF) {
            const next = text.charCodeAt(i + 1);
            if (!(next >= 0xDC00 && next <= 0xDFFF)) return null;
            bytes += 4;
            i++;
        } else if (unit >= 0xDC00 && unit <= 0xDFFF) {
            return null;
        } else {
            bytes += 3;
        }
    }
    return { bytes: bytes, chars: chars };
}

// ---------------------------------------------------------------- value rules
// Each check returns null when the value passes, else the stable code of the
// rule it breaks: the engine's ValueError codes (empty, too-long, too-short,
// bad-char, bad-shape, reserved, leading-or-trailing-space, has-nul,
// not-utf8), plus `bad-type` for a value that is not a string. Never any part
// of the value.

function _begin(text) {
    if (typeof text !== "string") return { code: "bad-type" };
    const size = measure(text);
    if (size === null) return { code: "not-utf8" };
    return size;
}

function _failed(size) {
    return typeof size.code === "string" ? size.code : null;
}

/** `^[a-z_][a-z0-9_-]{0,31}$`, not a reserved name, not starting with `systemd-` or `hyprnux`. */
export function checkName(text) {
    const size = _begin(text);
    if (_failed(size)) return size.code;
    if (size.chars === 0) return "empty";
    if (size.chars > _USER_MAX_CHARS) return "too-long";
    for (let i = 0; i < text.length; i++) {
        const c = text[i];
        const lower = c >= "a" && c <= "z";
        const ok = i === 0 ? (lower || c === "_") : (lower || (c >= "0" && c <= "9") || c === "_" || c === "-");
        if (!ok) return "bad-char";
    }
    if (RESERVED_NAMES.indexOf(text) >= 0) return "reserved";
    for (const prefix of RESERVED_PREFIXES) {
        if (text.startsWith(prefix)) return "reserved";
    }
    return null;
}

/** Characters White_Space (what the engine's `char::is_whitespace` means). */
function _isSpace(cp) {
    return (cp >= 0x09 && cp <= 0x0D) || cp === 0x20 || cp === 0x85 || cp === 0xA0 || cp === 0x1680
        || (cp >= 0x2000 && cp <= 0x200A) || cp === 0x2028 || cp === 0x2029 || cp === 0x202F
        || cp === 0x205F || cp === 0x3000;
}

/** `:` `,` `=`, a control character, or a bidirectional control. */
function _forbiddenInFullName(cp) {
    return cp === 0x3A || cp === 0x2C || cp === 0x3D
        || cp <= 0x1F || (cp >= 0x7F && cp <= 0x9F)
        || cp === 0x061C || cp === 0x200E || cp === 0x200F
        || (cp >= 0x202A && cp <= 0x202E) || (cp >= 0x2066 && cp <= 0x2069);
}

/**
 * Empty, or at most 64 characters, none of `:` `,` `=`, no control or bidirectional control, no leading or
 * trailing space.
 */
export function checkFullName(text) {
    const size = _begin(text);
    if (_failed(size)) return size.code;
    if (size.chars > _FULL_NAME_MAX_CHARS) return "too-long";
    const points = Array.from(text, (c) => c.codePointAt(0));
    if (points.some(_forbiddenInFullName)) return "bad-char";
    if (points.length > 0 && (_isSpace(points[0]) || _isSpace(points[points.length - 1])))
        return "leading-or-trailing-space";
    return null;
}

/** One lowercase RFC 1123 label: `^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$`, at most 63 bytes. */
export function checkHostname(text) {
    const size = _begin(text);
    if (_failed(size)) return size.code;
    if (size.bytes === 0) return "empty";
    if (size.bytes > _HOSTNAME_MAX_BYTES) return "too-long";
    if (!/^[a-z0-9-]+$/.test(text)) return "bad-char";
    if (text.startsWith("-") || text.endsWith("-")) return "bad-shape";
    return null;
}

/** `^[a-z]{2,3}(_[A-Z]{2})?(@[a-z]+)?\.UTF-8$`, at most 32 bytes, never `C.UTF-8`. */
export function checkLanguage(text) {
    const size = _begin(text);
    if (_failed(size)) return size.code;
    if (size.bytes === 0) return "empty";
    if (size.bytes > _LANGUAGE_MAX_BYTES) return "too-long";
    if (text === _NEUTRAL_LANGUAGE) return "reserved";
    return _LANGUAGE_RE.test(text) ? null : "bad-shape";
}

/** One to three `/`-joined components of `[A-Za-z0-9_+-]+`, at most 64 bytes, none starting with `-`. */
export function checkTimezone(text) {
    const size = _begin(text);
    if (_failed(size)) return size.code;
    if (size.bytes === 0) return "empty";
    if (size.bytes > _ZONE_MAX_BYTES) return "too-long";
    const parts = text.split("/");
    if (parts.length > _ZONE_MAX_COMPONENTS) return "bad-shape";
    for (const part of parts) {
        if (part === "" || part === "." || part === ".." || part.startsWith("-")) return "bad-shape";
        if (!/^[A-Za-z0-9_+-]+$/.test(part)) return "bad-char";
    }
    return null;
}

function _identifier(text, pattern) {
    const size = _begin(text);
    if (_failed(size)) return size.code;
    if (size.bytes === 0) return "empty";
    if (size.bytes > _LAYOUT_MAX_BYTES) return "too-long";
    return pattern.test(text) ? null : "bad-char";
}

/** `^[a-z0-9_]{1,32}$`. */
export function checkLayout(text) {
    return _identifier(text, /^[a-z0-9_]+$/);
}

/** `^[A-Za-z0-9_-]{1,32}$`. */
export function checkVariant(text) {
    return _identifier(text, /^[A-Za-z0-9_-]+$/);
}

function _secret(text) {
    const size = _begin(text);
    if (_failed(size)) return size;
    if (size.bytes > _SECRET_MAX_BYTES) return { code: "too-long" };
    if (text.indexOf("\u0000") >= 0) return { code: "has-nul" };
    return size;
}

/** A new password or passphrase: no NUL, at least 8 characters, at most 511 bytes. No trimming, no normalisation. */
export function checkPassword(text) {
    const size = _secret(text);
    if (_failed(size)) return size.code;
    return size.chars < _PASSWORD_MIN_CHARS ? "too-short" : null;
}

/** The current disk passphrase, whatever it was: no NUL, 1 to 511 bytes. */
export function checkOldKey(text) {
    const size = _secret(text);
    if (_failed(size)) return size.code;
    return size.bytes === 0 ? "empty" : null;
}

/**
 * Whether `path` may name the engine's socket: absolute, no `.` or `..`
 * segment, no empty segment, no trailing `/`, no control character, and a
 * length a unix socket address holds (107 bytes). A relative name would be
 * looked up under the temporary folder by the socket class, so it never
 * passes.
 */
export function isSocketPath(path) {
    if (typeof path !== "string" || path.length < 2 || path[0] !== "/") return false;
    const size = measure(path);
    if (size === null || size.bytes > _SOCKET_PATH_MAX_BYTES) return false;
    if (/[\u0000-\u001f\u007f]/.test(path)) return false;
    return !/(^|\/)\.\.?(\/|$)|\/\/|\/$/.test(path);
}

// ------------------------------------------------------------ request builders

/** Serialises one request: `fields` is an array of [key, value], in order. */
function _line(fields) {
    const object = {};
    for (const [key, value] of fields) object[key] = value;
    const json = JSON.stringify(object);
    const size = measure(json);
    if (size === null || size.bytes > MAX_REQUEST_BYTES) return null;
    return json + "\n";
}

function _checked(code) {
    return code === null;
}

/** `{"op":"status"}` */
export function status() {
    return _line([["op", "status"]]);
}

/** `catalog` of `languages`, `layouts` or `zones`; the variants of a layout have their own builder. */
export function catalog(kind) {
    if (kind !== "languages" && kind !== "layouts" && kind !== "zones") return null;
    return _line([["op", "catalog"], ["kind", kind]]);
}

/** The variants of one keyboard layout. */
export function catalogVariants(layout) {
    if (!_checked(checkLayout(layout))) return null;
    return _line([["op", "catalog"], ["kind", "variants"], ["layout", layout]]);
}

/** Apply the system language (a locale name such as `fr_FR.UTF-8`). */
export function applyLanguage(value) {
    if (!_checked(checkLanguage(value))) return null;
    return _line([["op", "apply"], ["step", "language"], ["value", value]]);
}

/**
 * Apply the keyboard. No `variant` key goes out for `undefined`, `null` or
 * `""` (the layout's default variant).
 */
export function applyKeyboard(layout, variant) {
    if (!_checked(checkLayout(layout))) return null;
    const fields = [["op", "apply"], ["step", "keyboard"], ["layout", layout]];
    if (variant !== undefined && variant !== null && variant !== "") {
        if (!_checked(checkVariant(variant))) return null;
        fields.push(["variant", variant]);
    }
    return _line(fields);
}

/** Apply the time zone. */
export function applyTimezone(value) {
    if (!_checked(checkTimezone(value))) return null;
    return _line([["op", "apply"], ["step", "timezone"], ["value", value]]);
}

/** Apply the computer name. */
export function applyHostname(value) {
    if (!_checked(checkHostname(value))) return null;
    return _line([["op", "apply"], ["step", "hostname"], ["value", value]]);
}

/**
 * Replace the disk passphrase. `oldPass` is left out of the request for
 * `undefined` or `null` (the installer's temporary key is tried); an
 * empty string is not a passphrase and is refused.
 */
export function changePassphrase(newPass, oldPass) {
    if (!_checked(checkPassword(newPass))) return null;
    const fields = [["op", "change_passphrase"]];
    if (oldPass !== undefined && oldPass !== null) {
        if (!_checked(checkOldKey(oldPass))) return null;
        fields.push(["old", oldPass]);
    }
    fields.push(["new", newPass]);
    return _line(fields);
}

/** Create the first account, locked. `fullName` is always sent, and may be `""`. */
export function createAccount(name, fullName) {
    if (!_checked(checkName(name)) || !_checked(checkFullName(fullName))) return null;
    return _line([["op", "create_account"], ["name", name], ["full_name", fullName]]);
}

/** Set and verify the new account's password. */
export function setPassword(password) {
    if (!_checked(checkPassword(password))) return null;
    return _line([["op", "set_password"], ["password", password]]);
}

/** Close the first boot. */
export function finish() {
    return _line([["op", "finish"]]);
}

// ---------------------------------------------------------------------- replies

/** The result of a reply that cannot be used, or that never came (`code` is `invalid-reply` or `timeout`). */
export function failure(code) {
    return { ok: false, error: code, client: true };
}

function _engineError(code) {
    return { ok: false, error: ENGINE_ERRORS.indexOf(code) >= 0 ? code : "internal", client: false };
}

const _invalid = () => failure("invalid-reply");

/** The fields of `prefill`, each with the check its value must pass. */
const _PREFILL_CHECKS = Object.freeze({
    language: checkLanguage,
    keyboard: checkLayout,
    timezone: checkTimezone,
    hostname: checkHostname,
    name: checkName,
    full_name: checkFullName
});
const _PREFILL_KEYS = Object.freeze(["language", "keyboard", "timezone", "hostname", "name", "full_name"]);
const _CONFIRM_KEYS = Object.freeze(["language", "keyboard", "timezone", "hostname"]);
const _PHASES = Object.freeze(["fresh", "pending-password", "account-ready"]);

/** `list` as an array of distinct strings, each one of `allowed`, or `null`. */
function _subset(list, allowed) {
    if (!Array.isArray(list) || list.length > allowed.length) return null;
    const seen = [];
    for (const item of list) {
        if (typeof item !== "string" || allowed.indexOf(item) < 0 || seen.indexOf(item) >= 0) return null;
        seen.push(item);
    }
    return seen;
}

function _parseStatus(reply) {
    if (typeof reply.phase !== "string" || _PHASES.indexOf(reply.phase) < 0) return null;
    if (!_own(reply, "user")) return null;
    const user = reply.user;
    if (user !== null && (typeof user !== "string" || checkName(user) !== null)) return null;
    // The account the state names exists from `pending-password` on, never before.
    if ((reply.phase === "fresh") !== (user === null)) return null;
    const applied = _subset(reply.applied, STEPS);
    if (applied === null) return null;

    let disk = null;
    if (_own(reply, "disk")) {
        if (reply.disk !== "needed" && reply.disk !== "not-needed") return null;
        disk = reply.disk;
    }

    const prefill = {};
    if (_own(reply, "prefill")) {
        if (!_isObject(reply.prefill)) return null;
        // `prefill` may gain keys: only the six known ones are read, the
        // others are ignored.
        for (const key of _PREFILL_KEYS) {
            if (!_own(reply.prefill, key)) continue;
            const value = reply.prefill[key];
            if (typeof value !== "string" || _PREFILL_CHECKS[key](value) !== null) return null;
            prefill[key] = value;
        }
    }

    let confirm = [];
    if (_own(reply, "confirm")) {
        confirm = _subset(reply.confirm, _CONFIRM_KEYS);
        if (confirm === null || confirm.some((key) => !_own(prefill, key))) return null;
    }
    return {
        ok: true, phase: reply.phase, user: user, applied: applied, disk: disk, prefill: prefill, confirm: confirm
    };
}

/** A catalog item's description: 1 to 256 characters, no control character. */
function _checkItemName(name) {
    if (typeof name !== "string") return false;
    const size = measure(name);
    if (size === null || size.chars < 1 || size.chars > MAX_NAME_CHARS) return false;
    return !/[\u0000-\u001f\u007f-\u009f]/.test(name);
}

/** A zone's offset from UTC: whole seconds east of it, within MAX_UTC_OFFSET. */
function _checkUtcOffset(offset) {
    return Number.isInteger(offset) && Math.abs(offset) <= MAX_UTC_OFFSET;
}

/** A zone's country: its ISO 3166 alpha-2 code, two capital letters, as the system's zone.tab writes it. */
function _checkCountry(code) {
    return typeof code === "string" && /^[A-Z]{2}$/.test(code);
}

const _ITEM_CHECKS = Object.freeze({
    languages: checkLanguage,
    layouts: checkLayout,
    variants: checkVariant,
    zones: checkTimezone
});

function _parseCatalog(reply, want) {
    if (!_isObject(want) || typeof want.kind !== "string" || !_own(_ITEM_CHECKS, want.kind)) return null;
    if (reply.kind !== want.kind) return null;
    if (want.kind === "variants" && (typeof want.layout !== "string" || reply.layout !== want.layout)) return null;
    if (!Array.isArray(reply.items) || reply.items.length > MAX_ITEMS) return null;
    const named = want.kind === "layouts" || want.kind === "variants";
    const check = _ITEM_CHECKS[want.kind];
    const items = [];
    for (const item of reply.items) {
        if (!_isObject(item) || typeof item.id !== "string" || check(item.id) !== null) return null;
        if (named) {
            if (!_checkItemName(item.name)) return null;
            items.push({ id: item.id, name: item.name });
        } else if (want.kind === "zones") {
            const zone = { id: item.id };
            // Shown beside the zone: an offset that is not one refuses the whole list, as a bad id does.
            if (_own(item, "utc_offset")) {
                if (!_checkUtcOffset(item.utc_offset)) return null;
                zone.utc_offset = item.utc_offset;
            }
            // What the language's country preselects (WizardLists.preselectZone): a code that is not one refuses it too.
            if (_own(item, "country")) {
                if (!_checkCountry(item.country)) return null;
                zone.country = item.country;
            }
            items.push(zone);
        } else {
            items.push({ id: item.id });
        }
    }
    const result = { ok: true, kind: want.kind, items: items };
    if (want.kind === "variants") result.layout = want.layout;
    return result;
}

/**
 * Reads one reply line (without its newline) to the request of operation
 * `op` (one of OPERATIONS). For `catalog`, `want` is `{kind}` or, for the
 * variants of a layout, `{kind: "variants", layout}`: the reply must answer
 * exactly that list.
 *
 * Returns `{ok: true, ...}` (`status`: phase, user, applied, disk, prefill,
 * confirm; `catalog`: kind, items (`{id}`, with `name` for layouts and
 * variants, `utc_offset` and `country` for a zone that has them), layout for variants; other
 * operations nothing more) or `{ok: false, error, client}`.
 */
export function parseReply(line, op, want) {
    if (typeof line !== "string" || OPERATIONS.indexOf(op) < 0) return _invalid();
    if (line.length > MAX_REPLY_BYTES) return _invalid();
    const size = measure(line);
    if (size === null || size.bytes > MAX_REPLY_BYTES) return _invalid();
    let reply;
    try {
        reply = JSON.parse(line);
    } catch (e) {
        return _invalid();
    }
    if (!_isObject(reply) || typeof reply.ok !== "boolean") return _invalid();
    if (!reply.ok) {
        return typeof reply.error === "string" ? _engineError(reply.error) : _invalid();
    }
    let result = { ok: true };
    if (op === "status") result = _parseStatus(reply);
    else if (op === "catalog") result = _parseCatalog(reply, want);
    return result === null ? _invalid() : result;
}

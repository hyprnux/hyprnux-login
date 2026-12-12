.pragma library

.import "GreeterText.js" as GreeterText
.import "wizard/WizardProtocol.mjs" as WizardProtocol

/**
 * greeter.json parsing (contract version 1, docs/hyprnux-login.md, « `greeter.json` »).
 * A bad version or unparsable JSON fails the whole file (the caller exits
 * 69, « Exit codes of `qs` »); otherwise a wrong-type field takes the schema example's value
 * and unknown fields are ignored. Pure: takes the file's text.
 */

/**
 * The schema's own example (docs/hyprnux-login.md, « `greeter.json` ») — also this parser's per-field fallback.
 * `firstBoot` is not in it: the key is absent unless the machine is armed.
 */
function example() {
    return {
        version: 1,
        edition: "community",
        users: { showList: true, rememberLast: true, uidMin: 1000, uidMax: 60000, avatars: {}, hidden: [] },
        keyboard: { layouts: [{ layout: "us", variant: "mac" }], model: "", options: "", numlock: false },
        look: {
            theme: "dark",
            style: "sonoma",
            accentColor: null,
            background: { mode: "color", image: null, color: "#080A1E", overshoot: 20, fill: "fill" },
            message: "",
            showHostname: false,
            clock: { format: "24h", showDate: true },
            logo: { mode: "none", image: null },
            glass: true
        },
        legal: { enabled: false, title: "", text: "" },
        a11y: { onScreenKeyboard: "touch", reduceMotion: false, highContrast: false },
        screen: { offAfter: 120, ambientAfter: 30, card: "all" },
        power: { showButtons: true },
        sessions: [],
        language: ""
    };
}

function _isPlainObject(v) {
    return v !== null && typeof v === "object" && !Array.isArray(v);
}

function _bool(v, fallback) {
    return typeof v === "boolean" ? v : fallback;
}

function _int(v, fallback) {
    return (typeof v === "number" && isFinite(v) && Math.floor(v) === v) ? v : fallback;
}

function _str(v, fallback) {
    return typeof v === "string" ? v : fallback;
}

function _enum(v, allowed, fallback) {
    return (typeof v === "string" && allowed.indexOf(v) >= 0) ? v : fallback;
}

const _HEX_RE = /^#[0-9A-Fa-f]{6}$/;

/** A "#rrggbb" string, `null`, or `fallback` (which may itself be null). */
function _hexOrNull(v, fallback) {
    if (v === null) return null;
    if (typeof v === "string" && _HEX_RE.test(v)) return v;
    return fallback;
}

function _hex(v, fallback) {
    return (typeof v === "string" && _HEX_RE.test(v)) ? v : fallback;
}

const _ACCOUNT_RE = /^[a-z_][a-z0-9_-]*\$?$/;
const _AVATAR_DIR = "/run/hyprnux-login/avatars/";

/**
 * `users.hidden`: account names kept out of the list (they can still log in
 * through "Other…"). Only account-shaped names are kept, deduplicated;
 * anything else is dropped.
 */
function _hidden(v) {
    if (!Array.isArray(v)) return [];
    let out = [];
    for (let i = 0; i < v.length && out.length < 1000; i++) {
        let name = v[i];
        if (typeof name !== "string" || name.length > 32 || !_ACCOUNT_RE.test(name)) continue;
        if (out.indexOf(name) === -1) out.push(name);
    }
    return out;
}
const _BACKGROUNDS_DIR = "/usr/share/backgrounds/";

/**
 * `look.background.image`: render-config already checked it is a regular
 * file under /usr/share/backgrounds/ (« `greeter.json` »); this keeps only a plain path
 * there (no `.`/`..` segment, no `//`, nothing a file:// URL would read as
 * something else). Anything else is null, so the colour shows.
 */
function _backgroundImage(v) {
    if (typeof v !== "string" || v.length > 4096 || !v.startsWith(_BACKGROUNDS_DIR)) return null;
    let rest = v.slice(_BACKGROUNDS_DIR.length - 1);
    if (rest === "/" || /(^|\/)\.\.?(\/|$)|\/\/|[#?%\u0000-\u001f\u007f]/.test(rest)) return null;
    return v;
}

const _LOGOS_DIR = "/usr/share/hyprnux/logos/";
const _LOGO_EXT_RE = /\.(jpe?g|png|webp)$/i;

/**
 * `look.logo.image`: render-config already checked it resolves under
 * /usr/share/hyprnux/logos/ (« `greeter.json` »); this keeps only a plain path there (same
 * segment rules as the background) that names a JPEG, PNG or WebP file.
 */
function _logoImage(v) {
    if (typeof v !== "string" || v.length > 4096 || !v.startsWith(_LOGOS_DIR)) return null;
    let rest = v.slice(_LOGOS_DIR.length - 1);
    if (rest === "/" || /(^|\/)\.\.?(\/|$)|\/\/|[#?%\u0000-\u001f\u007f]/.test(rest)) return null;
    return _LOGO_EXT_RE.test(v) ? v : null;
}

const _LANGUAGE_RE = /^[a-z]{2,3}([_-][A-Za-z0-9]{2,8})*$/;

/** `language`: information only; a locale-shaped tag or "". */
function _language(v) {
    return (typeof v === "string" && v.length <= 35 && _LANGUAGE_RE.test(v)) ? v : "";
}

/**
 * `firstBoot`: present only on a machine the first-boot engine is armed on
 * (docs/hyprnux-login.md, « `greeter.json` »). Its one key, `socket`, is the engine's socket;
 * it stays only when it is a plain absolute path (WizardProtocol.isSocketPath:
 * no `..`, no empty segment, no control character, short enough for a unix
 * socket). Anything else is no wizard, never an error.
 */
function _firstBoot(v) {
    if (!_isPlainObject(v) || !WizardProtocol.isSocketPath(v.socket)) return null;
    return { socket: v.socket };
}

/**
 * `look.background.overshoot`: how much wider than the screen the picture is drawn, in percent of its width (the
 * desktop's panorama on its first workspace, « `greeter.json` »). A number, clamped to 0-100 like render-config;
 * anything else, or no key (a greeter.json from before it), takes the example's.
 */
function _overshoot(v, fallback) {
    if (typeof v !== "number" || !isFinite(v)) return fallback;
    return Math.min(100, Math.max(0, v));
}

/** `screen.ambientAfter`: never later than a non-zero `offAfter` (mirrors render-config). */
function _ambientAfter(v, offAfter, fallback) {
    let n = _int(v, fallback);
    if (n < 0) n = fallback;
    if (offAfter > 0 && (n === 0 || n > offAfter)) n = offAfter;
    return n;
}

/**
 * `users.avatars`: account name -> path. An entry stays only when the name
 * is an account name (<= 32 chars) and the value is exactly
 * `_AVATAR_DIR + name`; nothing is computed from the value (« `greeter.json` »).
 */
function _avatars(v) {
    let out = {};
    if (!_isPlainObject(v)) return out;
    let names = Object.keys(v);
    for (let i = 0; i < names.length; i++) {
        let name = names[i];
        if (name.length > 32 || !_ACCOUNT_RE.test(name)) continue;
        if (v[name] !== _AVATAR_DIR + name) continue;
        Object.defineProperty(out, name, { value: v[name], enumerable: true, writable: true, configurable: true });
    }
    return out;
}

/** `keyboard.layouts`: a non-empty array of { layout: non-empty string, variant: string }. */
function _layouts(v, fallback) {
    if (!Array.isArray(v) || v.length === 0) return fallback;
    let out = [];
    for (let i = 0; i < v.length; i++) {
        let item = v[i];
        if (!_isPlainObject(item) || typeof item.layout !== "string" || item.layout === "") return fallback;
        out.push({ layout: item.layout, variant: typeof item.variant === "string" ? item.variant : "" });
    }
    return out;
}

/**
 * Parse greeter.json's text.
 *
 * @param {string} text
 * @returns {{ok: true, config: object}|{ok: false, reason: string}} `reason` is for the journal only, never shown on screen.
 */
function parse(text) {
    let raw;
    try {
        raw = JSON.parse(text);
    } catch (e) {
        return { ok: false, reason: "invalid JSON: " + e };
    }
    if (!_isPlainObject(raw)) return { ok: false, reason: "not a JSON object" };
    if (raw.version !== 1) return { ok: false, reason: "unsupported version: " + JSON.stringify(raw.version) };

    let ex = example();
    let users = _isPlainObject(raw.users) ? raw.users : {};
    let keyboard = _isPlainObject(raw.keyboard) ? raw.keyboard : {};
    let look = _isPlainObject(raw.look) ? raw.look : {};
    let background = _isPlainObject(look.background) ? look.background : {};
    let screen = _isPlainObject(raw.screen) ? raw.screen : {};
    let clock = _isPlainObject(look.clock) ? look.clock : {};
    let logo = _isPlainObject(look.logo) ? look.logo : {};
    let legal = _isPlainObject(raw.legal) ? raw.legal : {};
    let a11y = _isPlainObject(raw.a11y) ? raw.a11y : {};
    let power = _isPlainObject(raw.power) ? raw.power : {};

    let bgMode = _enum(background.mode, ["image", "color"], ex.look.background.mode);

    let logoMode = _enum(logo.mode, ["none", "hyprnux", "image"], ex.look.logo.mode);
    let logoImage = logoMode === "image" ? _logoImage(logo.image) : null;
    if (logoMode === "image" && logoImage === null) logoMode = "none";
    let legalTitle = GreeterText.clean(legal.title, 80, false);
    let legalText = GreeterText.clean(legal.text, 4000, true);
    let offAfter = _int(screen.offAfter, ex.screen.offAfter);

    let showList = _bool(users.showList, ex.users.showList);
    let config = {
        version: 1,
        edition: _enum(raw.edition, ["community", "pro", "enterprise"], ex.edition),
        users: {
            showList: showList,
            // Always false without a list to remember a selection from (« `greeter.json` »).
            rememberLast: showList ? _bool(users.rememberLast, ex.users.rememberLast) : false,
            uidMin: _int(users.uidMin, ex.users.uidMin),
            uidMax: _int(users.uidMax, ex.users.uidMax),
            avatars: _avatars(users.avatars),
            hidden: _hidden(users.hidden)
        },
        keyboard: {
            layouts: _layouts(keyboard.layouts, ex.keyboard.layouts),
            model: _str(keyboard.model, ex.keyboard.model),
            options: _str(keyboard.options, ex.keyboard.options),
            numlock: _bool(keyboard.numlock, ex.keyboard.numlock)
        },
        look: {
            theme: _enum(look.theme, ["dark", "light"], ex.look.theme),
            // The screen's layout; an unknown value takes the default, like render-config.
            style: _enum(look.style, ["sonoma", "lock", "card"], ex.look.style),
            accentColor: _hexOrNull(look.accentColor, ex.look.accentColor),
            background: {
                mode: bgMode,
                // Only meaningful in "image" mode (« `greeter.json` »'s own field note).
                image: bgMode === "image" ? _backgroundImage(background.image) : null,
                color: _hex(background.color, ex.look.background.color),
                overshoot: _overshoot(background.overshoot, ex.look.background.overshoot),
                // How the picture fits its frame, as the desktop's wallpaper.fillMode: cropped, or "stretch".
                fill: _enum(background.fill, ["fill", "stretch"], ex.look.background.fill)
            },
            message: GreeterText.clean(look.message, 200, false),
            showHostname: _bool(look.showHostname, ex.look.showHostname),
            clock: {
                format: _enum(clock.format, ["auto", "24h", "12h"], ex.look.clock.format),
                showDate: _bool(clock.showDate, ex.look.clock.showDate)
            },
            logo: { mode: logoMode, image: logoImage },
            glass: _bool(look.glass, ex.look.glass)
        },
        legal: {
            // Fails closed: a notice asked for with a title or text that is
            // missing after cleaning shows a generic one (GreeterContext).
            enabled: legal.enabled === true,
            title: legalTitle,
            text: legalText
        },
        a11y: {
            onScreenKeyboard: _enum(a11y.onScreenKeyboard, ["never", "touch", "always"], ex.a11y.onScreenKeyboard),
            reduceMotion: _bool(a11y.reduceMotion, ex.a11y.reduceMotion),
            highContrast: _bool(a11y.highContrast, ex.a11y.highContrast)
        },
        screen: {
            offAfter: offAfter,
            ambientAfter: _ambientAfter(screen.ambientAfter, offAfter, ex.screen.ambientAfter),
            card: _enum(screen.card, ["all", "primary", "pointer"], ex.screen.card)
        },
        power: {
            showButtons: _bool(power.showButtons, ex.power.showButtons)
        },
        // Handed over as written: SessionChoice.parse() checks every entry before anything shows or launches.
        sessions: Array.isArray(raw.sessions) ? raw.sessions : ex.sessions,
        language: _language(raw.language)
    };

    // Absent, like in the example, unless the machine is armed (« `greeter.json` »).
    let firstBoot = _firstBoot(raw.firstBoot);
    if (firstBoot !== null) config.firstBoot = firstBoot;

    return { ok: true, config: config };
}

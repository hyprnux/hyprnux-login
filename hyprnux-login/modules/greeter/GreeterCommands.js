.pragma library
.import "../../services/keyboard/KeyboardLogic.js" as KeyboardLogic
.import "../../services/hyprland/Hyprctl.mjs" as Hyprctl

/**
 * The greeter's command allowlist (docs/hyprnux-login.md, « Allowed commands »): every
 * Process argv and Hyprland dispatch it may run is built here and nowhere
 * else, so code calling only these functions cannot run anything outside
 * the list. Pure: the QML callers (GreeterContext, GreeterCard) run them.
 * Two fixed probes live with the services that run them, already exactly
 * that form: `hyprctl plugin list -j` (services/Hyprglass.qml) and
 * `hyprctl devices -j` (services/keyboard/KeyboardLogic.js, run by
 * services/KeyboardLayout.qml). The layout switch is built by
 * KeyboardLogic too (shared with the bar's switcher) and only returned
 * from here. The one `hyprctl eval` (the keyboard the first-boot wizard's engine
 * took) is built here, and its answer judged here. hyprctl runs by its absolute
 * path (services/hyprland/Hyprctl.mjs); systemctl by name, from the PATH greetd
 * gives the login screen.
 */

/** Power buttons (services/session/actions.mjs's stepFor, minus "lock" and "logout"). */
function suspendArgv() { return ["systemctl", "suspend"]; }
function rebootArgv() { return ["systemctl", "reboot"]; }
function poweroffArgv() { return ["systemctl", "poweroff"]; }

/**
 * The layout switcher. `target` must be "next", "prev", or a layout index
 * (a non-negative integer, as a number, or a numeric string with no sign,
 * decimal point, or leading zero) — anything else is refused.
 *
 * @param {string|number} target
 * @returns {?Array<string>} The argv, or null when `target` isn't one of the allowed forms.
 */
function switchLayoutArgv(target) {
    // Built once, with the keyboard service the bar's switcher shares (KeyboardLogic).
    return KeyboardLogic.switchLayoutArgv(target);
}

/**
 * The keyboard the first-boot wizard's engine took, handed to the login's own compositor so it types on it with no
 * restart (docs/hyprnux-login.md, « Allowed commands »): the one `hyprctl eval` there is, exactly
 * `hl.config({ input = { kb_layout = "<layout>", kb_variant = "<variant>" } })`, the layout and the variant checked
 * here against the shapes the engine itself accepts (wizard/WizardProtocol.mjs, hyprnux-firstboot's validate.rs) and
 * the whole line checked once more against the one form. Only the wizard's flow asks, for a keyboard the engine
 * answered `ok` to, and no other text ever reaches it. The model and the options are not in it: the compositor keeps
 * the ones it has (the read-back, KeyboardLogic.runsKeyboard, refuses a compositor whose model or options are not empty).
 */
const _KEYBOARD_LAYOUT = /^[a-z0-9_]{1,32}$/;
const _KEYBOARD_VARIANT = /^[A-Za-z0-9_-]{0,32}$/;
const _KEYBOARD_EVAL = /^hl\.config\(\{ input = \{ kb_layout = "[a-z0-9_]{1,32}", kb_variant = "[A-Za-z0-9_-]{0,32}" \} \}\)$/;

/**
 * @param {string} layout - the engine's layout code, e.g. "fr"
 * @param {string} variant - its variant, "" for the layout's own
 * @returns {?Array<string>} The argv (three elements: hyprctl, "eval", the Lua line), or null when either is not a string of the allowed shape.
 * No relist_errors eval after it, unlike the session's (HyprOption.evalLuaArgv): the login's compositor has no
 * base errors to keep, and the line stays the one form _KEYBOARD_EVAL allows.
 */
function keyboardEvalArgv(layout, variant) {
    if (typeof layout !== "string" || typeof variant !== "string") return null;
    if (!_KEYBOARD_LAYOUT.test(layout) || !_KEYBOARD_VARIANT.test(variant)) return null;
    let lua = "hl.config({ input = { kb_layout = \"" + layout + "\", kb_variant = \"" + variant + "\" } })";
    if (!_KEYBOARD_EVAL.test(lua)) return null;
    return [Hyprctl.HYPRCTL, "eval", lua];
}

/**
 * Did `hyprctl eval` take it? Exactly "ok", with at most the one line end hyprctl prints after it: a Lua error, an
 * empty answer or anything else is a no (hyprctl's exit code says nothing about the Lua; the caller checks both).
 *
 * @param {*} text - the stdout
 * @returns {bool}
 */
function keyboardEvalOk(text) {
    return text === "ok" || text === "ok\n";
}

/**
 * Turn the screens off after `screen.offAfter`. There is no "on": input
 * wakes them through Hyprland's own *_enables_dpms (docs/hyprnux-login.md, « The login compositor »).
 */
function dpmsOffDispatch() {
    return "hl.dsp.dpms({ action = \"off\" })";
}

/**
 * The built-in session's launch (docs/hyprnux-login.md, « Talking to greetd »): constants, no parameters. The other
 * thing Greetd.launch may get is one listed session's own argv and env, found
 * by exact id and checked again (SessionChoice.launchFor, the only caller of
 * these two besides the tests). Nothing from the keyboard, PAM/greetd text or
 * a file a user can write may reach the arguments. The command is hyprnux-login's
 * wrapper, which starts start-hyprland with its output sent to the journal
 * (systemd-cat) rather than to the console the session starts on, so its startup
 * lines never show between the login screen and the desktop.
 */
function launchCommand() { return ["/usr/lib/hyprnux-login/start-hyprland-session"]; }
function launchEnvironment() {
    return ["XDG_SESSION_TYPE=wayland", "XDG_CURRENT_DESKTOP=Hyprland", "XDG_SESSION_DESKTOP=Hyprland"];
}

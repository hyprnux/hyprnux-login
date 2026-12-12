.pragma library
.import "../../components/auth/AccountName.js" as AccountName

/**
 * The greeter's user list (docs/hyprnux-login.md, « `greeter.json` »): /etc/passwd entries
 * with uid in [uidMin, uidMax], a shell listed in /etc/shells and not
 * `nologin`, `false` or `git-shell`, sorted by display name (GECOS's first
 * field, else the name). NSS-only users are not listed: they use "Other...".
 * Pure: takes the two files' text.
 */

/** /etc/shells' text -> the set of allowed shell paths (comments and blank lines dropped). */
function parseShells(text) {
    let set = {};
    let lines = (text || "").split("\n");
    for (let i = 0; i < lines.length; i++) {
        let line = lines[i].trim();
        if (line === "" || line.charAt(0) === "#") continue;
        set[line] = true;
    }
    return set;
}

function _basename(path) {
    let slash = path.lastIndexOf("/");
    return slash >= 0 ? path.substring(slash + 1) : path;
}

const _DENIED_SHELL_BASENAMES = { "nologin": true, "false": true, "git-shell": true };

/** GECOS's first comma-separated field, else `name` (« `greeter.json` »'s "display name"; AccountName.displayName). */
function displayName(name, gecos) {
    return AccountName.displayName(name, gecos);
}

/**
 * Parse /etc/passwd's text into the shown user list, per « `greeter.json` ».
 *
 * @param {string} passwdText
 * @param {string} shellsText - /etc/shells' text
 * @param {int} uidMin
 * @param {int} uidMax
 * @param {Array<string>} [hidden] - greeter.json `users.hidden`: accounts left out of the list
 * @returns {Array<{name: string, uid: int, shell: string, displayName: string}>} sorted by displayName
 */
function parse(passwdText, shellsText, uidMin, uidMax, hidden) {
    // A Set: a plain object would choke on a name like "__proto__".
    let hide = new Set(Array.isArray(hidden) ? hidden : []);
    let shells = parseShells(shellsText);
    let lines = (passwdText || "").split("\n");
    let out = [];
    for (let i = 0; i < lines.length; i++) {
        let line = lines[i];
        if (line === "") continue;
        let fields = line.split(":");
        if (fields.length < 7) continue;
        let name = fields[0];
        let uid = parseInt(fields[2], 10);
        let gecos = fields[4];
        let shell = fields[6];
        if (name === "" || isNaN(uid)) continue;
        if (hide.has(name)) continue;
        if (uid < uidMin || uid > uidMax) continue;
        if (!shells[shell]) continue;
        if (_DENIED_SHELL_BASENAMES[_basename(shell)]) continue;
        out.push({ name: name, uid: uid, shell: shell, displayName: displayName(name, gecos) });
    }
    // Case-insensitive, the account name breaking ties, so the order is stable.
    let key = u => u.displayName.toLowerCase();
    out.sort((a, b) => key(a) < key(b) ? -1 : key(a) > key(b) ? 1 : (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
    return out;
}

/** The validated avatar path of `name`, or "" (own keys only: "constructor" is not an account). */
function avatarPath(avatars, name) {
    if (!avatars || !Object.prototype.hasOwnProperty.call(avatars, name)) return "";
    return typeof avatars[name] === "string" ? avatars[name] : "";
}

/** Up to two initials of a display name, uppercased ("Jane Q. Doe" -> "JQ"; AccountName.initials). */
function initials(displayName) {
    return AccountName.initials(displayName);
}

/** The index `delta` steps from `index` in a list of `count`, clamped at both ends (-1 for an empty list). */
function step(count, index, delta) {
    if (count <= 0) return -1;
    return Math.max(0, Math.min(count - 1, index + delta));
}

.pragma library

/**
 * The login screen's other ways in besides the password, pure: one row per factor, and the decisions
 * GreeterContext.qml takes around a factor's greetd conversation (docs/hyprnux-login.md, « Signing in with a
 * finger »). Nothing here names a factor: a new one (the face, say) is a new row.
 *
 * A row:
 *   id          the factor's name ("finger")
 *   usersFile   the accounts that may use it, one name per line, root's (render-config, login.json auth.*);
 *               missing or unreadable: nobody
 *   skipName    the skip flag, beside the greeter's readiness file: the PAM stack skips the factor for the account
 *               it lists. Written before every createSession: the account's name and a newline for a conversation
 *               opened by a typed password, empty for one opened for the factor. It can only take the factor away,
 *               never the password
 *   waitingKey  what the screen says while the factor waits (a few words)
 *   refusedKey  what it says when the factor refused (a few words)
 *   tooManyText the line the PAM stack says when it holds the factor after too many refusals (pam_echo in
 *               hyprnux-login, exactly this text): never shown raw
 *   tooManyKey  what the screen says then, before the password field
 *   icon        the glyph beside the waiting words
 *   timeoutMs   the PAM module's own wait (pam_fprintd timeout=10): how long greetd may stay deaf
 *
 * Measured with greetd 0.10.3 and pam_fprintd 1.94.5 (max-tries=1, at timeout=30): greetd runs one PAM conversation at
 * a time; while the module waits, a cancel_session or a create_session gets no answer until the module's delay; a
 * refused finger is an error line, then pam_unix's "Password:" in the same conversation; at the delay an information
 * line, then that same "Password:". Without a reader, fprintd or an enrolled finger, the module ends at once and the
 * password is asked straight away.
 */

const FACTORS = [
    Object.freeze({
        id: "finger",
        usersFile: "/run/hyprnux-login/finger-users",
        skipName: "finger-skip",
        waitingKey: "shell.ui.greeter.factor.finger.waiting",
        refusedKey: "shell.ui.greeter.factor.finger.refused",
        tooManyText: "Too many fingerprint tries. Use your password.",
        tooManyKey: "shell.ui.greeter.factor.finger.tooMany",
        icon: "fingerprint",
        timeoutMs: 10000
    })
];

/** Every createSession gets an answer within this, else greetd is taken for dead (« Talking to greetd », exit 69). */
const WATCHDOG_MS = 10000;
/** Added to a factor's own wait before greetd is taken for dead: the module's start (fprintd's activation) and PAM's own steps. */
const MARGIN_MS = 5000;
/** A factor conversation that waited at least this long before PAM's password question timed out: it may start again. */
const MIN_LISTEN_MS = 5000;

/** The account names the files may list: the same rule as `last-user` (LastUser.js). */
const _NAME_RE = /^[a-z_][a-z0-9_-]*\$?$/;
/** What a skip flag may hold: one name, no blank, no control character (pam_listfile compares whole lines). */
const _SKIP_RE = /^[^\s\x00-\x1f\x7f]{1,256}$/;

/**
 * Whether a users file lists `user`. Blank lines and `#` comments are skipped, every other line is trimmed and must be
 * a valid account name (at most 32 characters); anything else counts for nobody.
 * @param {?string} text - The file's content ("" or null: missing)
 * @param {string} user
 */
function listed(text, user) {
    if (typeof text !== "string" || typeof user !== "string" || user === "") return false;
    let lines = text.split("\n");
    for (let i = 0; i < lines.length; i++) {
        let line = lines[i].trim();
        if (line === "" || line.charAt(0) === "#") continue;
        if (line.length > 32 || !_NAME_RE.test(line)) continue;
        if (line === user) return true;
    }
    return false;
}

/**
 * The first factor `user` has, or null.
 * @param {Array} rows - FACTORS
 * @param {Array<?string>} texts - Each row's users file, in the rows' order
 * @param {string} user - The account chosen in the list ("" for none, or a typed name: never a factor)
 */
function factorFor(rows, texts, user) {
    if (!Array.isArray(rows) || !Array.isArray(texts)) return null;
    for (let i = 0; i < rows.length; i++) {
        if (listed(texts[i], user)) return rows[i];
    }
    return null;
}

/** The row with this id, or null ("" is the password: no row). */
function byId(rows, id) {
    if (!Array.isArray(rows) || typeof id !== "string" || id === "") return null;
    for (let i = 0; i < rows.length; i++) {
        if (rows[i].id === id) return rows[i];
    }
    return null;
}

/** Whether the module's information line is the stack's « too many tries » line for this row (tooManyText). */
function isTooMany(row, message) {
    return !!row && typeof row.tooManyText === "string" && row.tooManyText !== ""
        && typeof message === "string" && message.trim() === row.tooManyText;
}

/** A row's skip flag: in the folder of the readiness file (`/run/hyprnux-login/greeter/finger-skip`). */
function skipPath(row, readyPath) {
    let path = String(readyPath || "");
    let cut = path.lastIndexOf("/");
    let dir = cut > 0 ? path.slice(0, cut) : cut === 0 ? "" : ".";
    return dir + "/" + row.skipName;
}

/**
 * What a row's skip flag holds for the next conversation: empty when it is opened for that factor, else the account's
 * name and a newline (a typed password: the stack goes straight to it). A name that is not one line of one word
 * writes nothing to skip: the stack's own users file still decides, and the password follows the factor.
 * @param {object} row
 * @param {string} openedBy - The factor the conversation is opened for ("" for a typed password)
 * @param {string} user
 */
function skipText(row, openedBy, user) {
    if (openedBy === row.id) return "";
    let name = String(user || "");
    return _SKIP_RE.test(name) ? name + "\n" : "";
}

/**
 * The watchdog of one createSession: the plain 10 s, or the factor's own wait and a margin when the conversation is
 * a factor's or follows one (greetd may still be deaf for it). Always bounded.
 * @param {?object} row - The new conversation's factor, or null
 * @param {?object} previous - The factor of the conversation before it, or null
 */
function watchdogMs(row, previous) {
    let ms = WATCHDOG_MS;
    if (row) ms = Math.max(ms, row.timeoutMs + MARGIN_MS);
    if (previous) ms = Math.max(ms, previous.timeoutMs + MARGIN_MS);
    return ms;
}

/**
 * How long greetd may stay deaf while a factor waits: until the module's delay after its last word (or the
 * conversation's start) and a margin. Bounded by the delay and the margin, at least 1 s.
 * @param {object} row
 * @param {number} startedAt - When createSession went (ms)
 * @param {number} lastWordAt - When the module last said something (ms, 0: nothing yet)
 * @param {number} now
 */
function heldMs(row, startedAt, lastWordAt, now) {
    let cap = row.timeoutMs + MARGIN_MS;
    let from = Math.max(startedAt || 0, lastWordAt || 0);
    let left = from + cap - now;
    if (!isFinite(left)) return cap;
    return Math.max(1000, Math.min(cap, left));
}

/**
 * Whether the login opens a factor conversation by itself for the chosen account.
 * @param {object} o - { row: the account's factor or null, passwordMode: the password was chosen (or the factor
 *   refused, or ended at once), blocked: conversationBlocked (legal notice, first-boot wizard), locked: faillock,
 *   launching, fatal: greetd went silent }
 */
function mayOpen(o) {
    return !!o.row && !o.passwordMode && !o.blocked && !o.locked && !o.launching && !o.fatal;
}

/**
 * PAM asks its first question in a factor conversation (the factor is over: matched elsewhere, refused or timed
 * out): what the login does.
 * @param {object} o - { typed: a password was typed and sent in the wait, secret: the question is a secret one,
 *   tooMany: the stack said it holds the factor (isTooMany), refused: the module refused a finger, passwordMode,
 *   listened: the module said it waits, lastedMs: since createSession, mayRelaunch: nothing forbids a new
 *   conversation (blocked, locked, launching, fatal) }
 * @returns {string} "answer" (the typed password answers it) | "tooMany" (say the factor rests, then the field) |
 *   "refused" (say so, then the field) | "password" (the field, waiting for the password) | "relaunch" (cancel at
 *   once and listen again)
 */
function atQuestion(o) {
    if (o.typed) return "answer";
    // Held, or the refusal that started the hold: never a relaunch, the stack would only say it again.
    if (o.tooMany) return "tooMany";
    if (o.refused) return "refused";
    if (o.passwordMode || !o.secret) return "password";
    // A wait that ended at once (no reader, nothing enrolled) never starts again by itself: no storm.
    if (o.listened && o.lastedMs >= MIN_LISTEN_MS && o.mayRelaunch) return "relaunch";
    return "password";
}

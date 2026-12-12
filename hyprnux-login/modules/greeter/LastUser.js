.pragma library

/**
 * Validates `last-user`'s content (docs/hyprnux-login.md, « What it may write »): trusted only if it is an account
 * name (<= 32 chars) that the greeter is actually showing. Pure.
 */

const _NAME_RE = /^[a-z_][a-z0-9_-]*\$?$/;

/**
 * @param {string} rawText - The file's content ("name\n" or "name"; "" or missing -> null)
 * @param {Array<{name: string}>} shownUsers - UserList.parse()'s result
 * @returns {?string} The validated user name, or null
 */
function validate(rawText, shownUsers) {
    if (typeof rawText !== "string") return null;
    let name = rawText.replace(/\r?\n$/, "");
    if (name === "" || name.length > 32) return null;
    if (!_NAME_RE.test(name)) return null;
    for (let i = 0; i < shownUsers.length; i++) {
        if (shownUsers[i].name === name) return name;
    }
    return null;
}

/** The `last-user` file's text for `name` ("name\n"), or null unless it would validate on the next read. */
function serialize(name, shownUsers) {
    let text = String(name) + "\n";
    return validate(text, shownUsers) === null ? null : text;
}

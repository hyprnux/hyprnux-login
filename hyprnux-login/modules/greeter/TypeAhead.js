.pragma library

/**
 * What the login card does with keys typed while a submit waits on greetd (the field keeps the keyboard then, so
 * nothing is lost): they are shown masked whatever greetd asks next, and they answer greetd's next question only
 * when it is a secret one and Enter was typed in the wait, once. Typed before a visible question was seen, they are
 * most likely a password: never sent there, never shown, dropped.
 */

/** Whether the password field masks what it holds. */
function masked(awaiting, promptSecret, typedAhead) {
    return !awaiting || promptSecret || typedAhead;
}

/**
 * What greetd's next question does with what was typed in the wait: "send" (answer it with the field, as if Enter
 * were pressed now), "keep" (leave it in the field, masked), "drop" (forget it and a held Enter) or "none" (nothing
 * was typed in the wait).
 *
 * @param {bool} typedAhead - Something was typed in the wait
 * @param {bool} held - Enter was typed in the wait
 * @param {bool} secretQuestion - The next question is a secret one
 * @param {bool} hasText - The field is not empty
 */
function next(typedAhead, held, secretQuestion, hasText) {
    if (!typedAhead) return "none";
    if (!secretQuestion) return "drop";
    return held && hasText ? "send" : "keep";
}

import QtQuick
import QtTest
import "../modules/greeter/LoginFactors.js" as LoginFactors

/**
 * modules/greeter/LoginFactors.js, pure: the factors' table and the login's decisions around a factor's
 * greetd conversation. Each row names its own files, words and delay (nothing hard-coded for the finger); a users file
 * lists valid account names only; the skip flag is empty for a conversation opened for the factor and holds the
 * account's name (one line) for a typed password, beside the readiness file; the watchdog is always bounded (10 s, the
 * module's delay and a 5 s margin around a factor); a factor opens only when nothing forbids it; PAM's first question
 * in a factor conversation is answered by a typed password, says a refusal, shows the field, or listens again only
 * after a real wait (no storm when the module ends at once).
 */
TestCase {
    name: "LoginFactors"

    readonly property var finger: LoginFactors.byId(LoginFactors.FACTORS, "finger")

    function at(over) {
        return Object.assign({ typed: false, secret: true, tooMany: false, refused: false, passwordMode: false, listened: true,
                               lastedMs: 10500, mayRelaunch: true }, over || {});
    }

    function may(over) {
        return Object.assign({ row: finger, passwordMode: false, blocked: false, locked: false, launching: false,
                               fatal: false }, over || {});
    }

    // -- The table --

    function test_each_row_names_its_files_words_and_delay() {
        verify(LoginFactors.FACTORS.length >= 1);
        const ids = {};
        for (const row of LoginFactors.FACTORS) {
            verify(/^[a-z]+$/.test(row.id), row.id);
            verify(!ids[row.id], "one row per id");
            ids[row.id] = true;
            verify(row.usersFile.startsWith("/run/hyprnux-login/"), row.usersFile);
            verify(/^[a-z-]+$/.test(row.skipName), row.skipName);
            verify(row.waitingKey.startsWith("shell.ui.greeter.factor."), row.waitingKey);
            verify(row.refusedKey.startsWith("shell.ui.greeter.factor."), row.refusedKey);
            verify(row.tooManyKey.startsWith("shell.ui.greeter.factor."), row.tooManyKey);
            verify(typeof row.tooManyText === "string" && row.tooManyText.trim() === row.tooManyText && row.tooManyText !== "");
            verify(row.icon !== "");
            verify(row.timeoutMs > 0 && row.timeoutMs <= 30000, "a bounded delay");
            verify(Object.isFrozen(row));
        }
        compare(finger.usersFile, "/run/hyprnux-login/finger-users");
        compare(finger.skipName, "finger-skip");
        compare(finger.timeoutMs, 10000, "pam_fprintd timeout=10");
    }

    function test_by_id() {
        compare(LoginFactors.byId(LoginFactors.FACTORS, ""), null, "the password has no row");
        compare(LoginFactors.byId(LoginFactors.FACTORS, "face"), null);
        compare(LoginFactors.byId(null, "finger"), null);
        compare(LoginFactors.byId(LoginFactors.FACTORS, "finger").id, "finger");
    }

    // -- Users files --

    function test_a_users_file_lists_valid_names() {
        verify(LoginFactors.listed("alice\n", "alice"));
        verify(LoginFactors.listed("# who\n\n  alice  \nbob\n", "bob"), "comments, blanks and spaces");
        verify(LoginFactors.listed("machine$\n", "machine$"));
        verify(!LoginFactors.listed("alice\n", "bob"));
        verify(!LoginFactors.listed("alice\n", ""), "no account chosen");
        verify(!LoginFactors.listed("", "alice"), "an empty file: nobody");
        verify(!LoginFactors.listed(null, "alice"), "missing: nobody");
        verify(!LoginFactors.listed("Alice\n", "Alice"), "not a valid account name");
        verify(!LoginFactors.listed("alice bob\n", "alice bob"));
        verify(!LoginFactors.listed("#alice\n", "#alice"));
        verify(!LoginFactors.listed("a".repeat(33) + "\n", "a".repeat(33)), "longer than 32");
        verify(LoginFactors.listed("a".repeat(32) + "\n", "a".repeat(32)));
        verify(!LoginFactors.listed("alicex\n", "alice"), "whole lines only");
    }

    function test_the_first_listed_factor_is_the_accounts() {
        const rows = [finger, Object.freeze(Object.assign({}, finger, { id: "face" }))];
        compare(LoginFactors.factorFor(rows, ["", "alice\n"], "alice").id, "face");
        compare(LoginFactors.factorFor(rows, ["alice\n", "alice\n"], "alice").id, "finger");
        compare(LoginFactors.factorFor(rows, ["bob\n", ""], "alice"), null);
        compare(LoginFactors.factorFor(rows, [], "alice"), null, "files not read: nobody");
        compare(LoginFactors.factorFor(rows, ["alice\n"], ""), null);
    }

    // -- Skip flags --

    function test_the_skip_flag_sits_beside_the_readiness_file() {
        compare(LoginFactors.skipPath(finger, "/run/hyprnux-login/greeter/ready"), "/run/hyprnux-login/greeter/finger-skip");
        compare(LoginFactors.skipPath(finger, "/srv/bench/ready"), "/srv/bench/finger-skip");
        compare(LoginFactors.skipPath(finger, "/ready"), "/finger-skip");
    }

    function test_the_skip_flag_is_empty_for_the_factor_and_the_name_for_a_password() {
        compare(LoginFactors.skipText(finger, "finger", "alice"), "", "opened for the finger");
        compare(LoginFactors.skipText(finger, "", "alice"), "alice\n", "a typed password");
        compare(LoginFactors.skipText(finger, "face", "alice"), "alice\n", "another factor's conversation");
        compare(LoginFactors.skipText(finger, "", "Jean.Dupont@corp"), "Jean.Dupont@corp\n", "a typed name as typed");
        compare(LoginFactors.skipText(finger, "", ""), "");
        compare(LoginFactors.skipText(finger, "", "alice\nbob"), "", "never two lines");
        compare(LoginFactors.skipText(finger, "", "alice bob"), "", "never a blank");
        compare(LoginFactors.skipText(finger, "", "a\u0000"), "");
        compare(LoginFactors.skipText(finger, "", "a".repeat(257)), "");
    }

    // -- The watchdog --

    function test_the_watchdog_is_always_bounded() {
        compare(LoginFactors.WATCHDOG_MS, 10000);
        compare(LoginFactors.watchdogMs(null, null), 10000, "a password conversation");
        compare(LoginFactors.watchdogMs(finger, null), 15000, "the module's delay and the margin");
        compare(LoginFactors.watchdogMs(null, finger), 15000, "after a factor's conversation: greetd may still be deaf");
        compare(LoginFactors.watchdogMs(finger, finger), 15000);
    }

    function test_a_held_wait_is_watched_from_its_last_word() {
        compare(LoginFactors.heldMs(finger, 1000, 0, 1000), 15000, "at the start");
        compare(LoginFactors.heldMs(finger, 1000, 0, 6000), 10000, "5 s later");
        compare(LoginFactors.heldMs(finger, 1000, 9000, 10000), 14000, "from the module's last word");
        compare(LoginFactors.heldMs(finger, 1000, 0, 30000), 1000, "overdue: 1 s, never 0 nor disabled");
        compare(LoginFactors.heldMs(finger, 50000, 0, 1000), 15000, "a clock that went back: still bounded");
        compare(LoginFactors.heldMs(finger, NaN, NaN, 1000), 14000, "no start known: from 0, still bounded");
        compare(LoginFactors.heldMs(finger, 1000, 0, Infinity), 15000, "a clock that cannot be read: the bound");
    }

    // -- Opening --

    function test_a_factor_opens_only_when_nothing_forbids_it() {
        verify(LoginFactors.mayOpen(may()));
        verify(!LoginFactors.mayOpen(may({ row: null })), "no factor for the account");
        verify(!LoginFactors.mayOpen(may({ passwordMode: true })), "the password was chosen");
        verify(!LoginFactors.mayOpen(may({ blocked: true })), "the legal notice or the wizard");
        verify(!LoginFactors.mayOpen(may({ locked: true })), "faillock");
        verify(!LoginFactors.mayOpen(may({ launching: true })));
        verify(!LoginFactors.mayOpen(may({ fatal: true })));
    }

    // -- PAM's first question --

    function test_a_typed_password_answers_the_question() {
        compare(LoginFactors.atQuestion(at({ typed: true })), "answer");
        compare(LoginFactors.atQuestion(at({ typed: true, refused: true })), "answer");
    }

    function test_the_stacks_too_many_line_is_recognised() {
        // hyprnux-login's pam_echo line, exactly (tests/test_pam.sh checks the stack says this text).
        compare(finger.tooManyText, "Too many fingerprint tries. Use your password.");
        verify(LoginFactors.isTooMany(finger, finger.tooManyText));
        verify(LoginFactors.isTooMany(finger, finger.tooManyText + "\n"), "a trailing newline");
        verify(!LoginFactors.isTooMany(finger, "Failed to match fingerprint"));
        verify(!LoginFactors.isTooMany(finger, "Too many fingerprint tries."), "the whole line only");
        verify(!LoginFactors.isTooMany(finger, ""));
        verify(!LoginFactors.isTooMany(null, finger.tooManyText), "no factor");
        verify(!LoginFactors.isTooMany(Object.freeze({ id: "x" }), finger.tooManyText), "a row without the line");
    }

    function test_too_many_tries_says_so_and_never_listens_again() {
        compare(LoginFactors.atQuestion(at({ tooMany: true })), "tooMany", "held: even after a long wait, no relaunch");
        compare(LoginFactors.atQuestion(at({ tooMany: true, refused: true })), "tooMany", "the refusal that started the hold");
        compare(LoginFactors.atQuestion(at({ tooMany: true, passwordMode: true })), "tooMany");
        compare(LoginFactors.atQuestion(at({ tooMany: true, listened: false, lastedMs: 30 })), "tooMany", "held at once");
        compare(LoginFactors.atQuestion(at({ tooMany: true, typed: true })), "answer", "a typed password still answers");
    }

    function test_a_refused_factor_says_so() {
        compare(LoginFactors.atQuestion(at({ refused: true })), "refused");
        compare(LoginFactors.atQuestion(at({ refused: true, passwordMode: true })), "refused");
    }

    function test_a_timeout_listens_again() {
        compare(LoginFactors.atQuestion(at()), "relaunch");
        compare(LoginFactors.atQuestion(at({ lastedMs: LoginFactors.MIN_LISTEN_MS })), "relaunch");
    }

    function test_no_storm() {
        compare(LoginFactors.atQuestion(at({ listened: false, lastedMs: 30 })), "password", "no reader: ended at once");
        compare(LoginFactors.atQuestion(at({ listened: false })), "password", "never said it waits");
        compare(LoginFactors.atQuestion(at({ lastedMs: LoginFactors.MIN_LISTEN_MS - 1 })), "password", "a short wait");
    }

    function test_the_field_otherwise() {
        compare(LoginFactors.atQuestion(at({ passwordMode: true })), "password", "the password was chosen");
        compare(LoginFactors.atQuestion(at({ secret: false })), "password", "a visible question is PAM's own");
        compare(LoginFactors.atQuestion(at({ mayRelaunch: false })), "password", "blocked, locked, another account");
    }
}

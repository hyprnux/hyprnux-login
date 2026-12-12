import QtQuick
import QtTest
import "../components/auth/FailureMessage.js" as FailureMessage

/**
 * components/auth/FailureMessage.js: greetd's failure text -> the key of our own
 * wording (docs/hyprnux-login.md, « Talking to greetd »); greetd's text is never
 * shown. A locked account (pam_faillock's lines before the failure) has its own
 * text with the minutes left; other lines PAM sends before refusing without the
 * password stay raw under the generic text.
 */
TestCase {
    name: "GreeterFailureMessage"

    readonly property string p: "shell.ui.greeter.failure."

    function test_any_pam_authenticate_failure_is_the_wrong_password_text() {
        compare(FailureMessage.keyFor("pam_authenticate: AUTH_ERR", true), p + "wrongPassword");
        compare(FailureMessage.keyFor("pam_authenticate: USER_UNKNOWN", true), p + "wrongPassword");
        compare(FailureMessage.keyFor("pam_authenticate: MAXTRIES", true), p + "wrongPassword");
    }

    function test_without_a_list_the_wording_does_not_name_the_account() {
        compare(FailureMessage.keyFor("pam_authenticate: AUTH_ERR", false), p + "wrongNameOrPassword");
        compare(FailureMessage.keyFor("pam_authenticate: USER_UNKNOWN", false), p + "wrongNameOrPassword");
    }

    function test_an_unknown_user_and_a_wrong_password_are_the_same_text() {
        compare(FailureMessage.keyFor("pam_authenticate: USER_UNKNOWN", false), FailureMessage.keyFor("pam_authenticate: AUTH_ERR", false));
    }

    function test_an_expired_password_has_its_own_text() {
        compare(FailureMessage.keyFor("pam_acct_mgmt: NEW_AUTHTOK_REQD", true), p + "passwordExpired");
        compare(FailureMessage.keyFor("pam_acct_mgmt: NEW_AUTHTOK_REQD", false), p + "passwordExpired");
    }

    function test_an_expired_account_has_its_own_text() {
        compare(FailureMessage.keyFor("pam_acct_mgmt: ACCT_EXPIRED", true), p + "accountExpired");
    }

    function test_any_other_acct_mgmt_code_is_the_denied_text() {
        compare(FailureMessage.keyFor("pam_acct_mgmt: PERM_DENIED", true), p + "accountDenied");
        compare(FailureMessage.keyFor("pam_acct_mgmt: AUTH_ERR", true), p + "accountDenied");
        compare(FailureMessage.keyFor("pam_acct_mgmt: NEW_AUTHTOK_REQDX", true), p + "accountDenied");
    }

    function test_anything_else_is_the_generic_text() {
        compare(FailureMessage.keyFor("pam_open_session: SESSION_ERR", true), p + "generic");
        compare(FailureMessage.keyFor("pam_setcred: CRED_ERR", true), p + "generic");
        compare(FailureMessage.keyFor("something went wrong", true), p + "generic");
        compare(FailureMessage.keyFor("", true), p + "generic");
        compare(FailureMessage.keyFor(undefined, true), p + "generic");
        compare(FailureMessage.keyFor(null, false), p + "generic");
    }

    function test_the_pam_call_must_open_the_message() {
        compare(FailureMessage.keyFor("x pam_authenticate: AUTH_ERR", true), p + "generic");
        compare(FailureMessage.keyFor("PAM_AUTHENTICATE: AUTH_ERR", true), p + "generic");
    }

    function test_surrounding_whitespace_is_tolerated() {
        compare(FailureMessage.keyFor("  pam_authenticate: AUTH_ERR\n", true), p + "wrongPassword");
    }

    function test_transport_errors_are_the_generic_text() {
        compare(FailureMessage.genericKey(), p + "generic");
    }

    function test_a_session_that_cannot_be_opened_has_its_own_text() {
        compare(FailureMessage.launchKey(), p + "launch");
        verify(FailureMessage.launchKey() !== FailureMessage.genericKey());
    }

    function test_a_key_is_always_returned_never_the_raw_text() {
        let raw = "pam_authenticate: <img src=x onerror=1>";
        verify(FailureMessage.keyFor(raw, true).indexOf("<") < 0);
        verify(FailureMessage.keyFor("<b>hi</b>", true).indexOf("<") < 0);
    }

    // -- A locked account (pam_faillock) --

    readonly property string lockedEn: "The account is locked due to 3 failed logins."
    readonly property string lockedFr: "Le compte est temporairement verrouillé dû aux 3 connexions échouées."

    /** note() over `lines`, in order. */
    function notesOf(lines) {
        let n = FailureMessage.noNotes();
        for (let i = 0; i < lines.length; i++) n = FailureMessage.note(n, lines[i]).notes;
        return n;
    }

    function test_faillock_lines_are_recognised_and_never_kept_raw() {
        let r = FailureMessage.note(FailureMessage.noNotes(), lockedEn);
        verify(r.recognised);
        verify(r.notes.locked);
        r = FailureMessage.note(r.notes, "(10 minutes left to unlock)");
        verify(r.recognised);
        compare(r.notes.minutes, 10);
        compare(r.notes.lines.length, 0);
    }

    function test_a_locked_account_shows_the_minutes_left() {
        let f = FailureMessage.failureFor("pam_authenticate: AUTH_ERR", true, notesOf([lockedEn, "(10 minutes left to unlock)"]), false);
        compare(f.key, p + "locked");
        compare(f.minutes, 10);
        compare(f.raw, "");
        f = FailureMessage.failureFor("pam_authenticate: AUTH_ERR", false, notesOf([lockedEn, "(1 minute left to unlock)"]), false);
        compare(f.key, p + "locked");
        compare(f.minutes, 1);
    }

    function test_the_french_catalog_is_recognised_too() {
        let f = FailureMessage.failureFor("pam_authenticate: AUTH_ERR", true,
            notesOf([lockedFr, "(4 minutes restantes pour déverrouiller)"]), false);
        compare(f.key, p + "locked");
        compare(f.minutes, 4);
        compare(FailureMessage.failureFor("pam_authenticate: AUTH_ERR", true,
            notesOf([lockedFr, "(1 minute restante pour déverrouiller)"]), false).minutes, 1);
    }

    function test_a_lock_without_an_end_has_its_own_text() {
        let f = FailureMessage.failureFor("pam_authenticate: AUTH_ERR", true, notesOf([lockedEn]), false);
        compare(f.key, p + "lockedNoEnd");
        verify(f.minutes <= 0);
    }

    function test_a_minutes_line_alone_is_not_a_lock() {
        let n = notesOf(["(10 minutes left to unlock)"]);
        verify(!n.locked);
        compare(FailureMessage.failureFor("pam_authenticate: AUTH_ERR", true, n, true).key, p + "wrongPassword");
    }

    function test_near_misses_are_not_a_lock() {
        verify(!notesOf(["The account is locked due to many failed logins."]).locked);
        verify(!notesOf(["x " + lockedEn]).locked);
        verify(!notesOf([lockedEn + " Call 555"]).locked);
    }

    function test_a_lock_only_counts_for_a_pam_authenticate_failure() {
        compare(FailureMessage.failureFor("pam_acct_mgmt: ACCT_EXPIRED", true, notesOf([lockedEn]), false).key, p + "accountExpired");
    }

    function test_unknown_lines_before_a_refusal_without_the_password_stay_raw() {
        let f = FailureMessage.failureFor("pam_authenticate: AUTH_ERR", true,
            notesOf(["Das Konto ist gesperrt.", "(10 Minuten)"]), false);
        compare(f.key, p + "generic");
        compare(f.raw, "Das Konto ist gesperrt.\n(10 Minuten)");
    }

    function test_after_the_password_was_asked_the_lines_are_not_kept() {
        let f = FailureMessage.failureFor("pam_authenticate: AUTH_ERR", true, notesOf(["Some module said this."]), true);
        compare(f.key, p + "wrongPassword");
        compare(f.raw, "");
    }

    function test_without_any_line_nothing_changes() {
        compare(FailureMessage.failureFor("pam_authenticate: AUTH_ERR", true, FailureMessage.noNotes(), false).key, p + "wrongPassword");
        compare(FailureMessage.failureFor("pam_authenticate: AUTH_ERR", false, undefined, false).key, p + "wrongNameOrPassword");
        compare(FailureMessage.failureFor("pam_open_session: SESSION_ERR", true, FailureMessage.noNotes(), true).key, p + "generic");
    }

    function test_raw_lines_are_bounded() {
        let lines = [];
        for (let i = 0; i < 10; i++) lines.push("line " + i + " " + "x".repeat(500));
        let n = notesOf(lines);
        compare(n.lines.length, 4);
        verify(n.lines[0].length <= 200);
        verify(!notesOf(["", "   "]).lines.length);
    }

    function test_the_minutes_follow_the_clock() {
        compare(FailureMessage.minutesLeft(600000, 0), 10);
        compare(FailureMessage.minutesLeft(600000, 1), 10);
        compare(FailureMessage.minutesLeft(600000, 60000), 9);
        compare(FailureMessage.minutesLeft(600000, 599999), 1);
        compare(FailureMessage.minutesLeft(600000, 600000), 0);
        compare(FailureMessage.minutesLeft(600000, 700000), 0);
        compare(FailureMessage.nextChangeMs(600000, 0), 60000);
        compare(FailureMessage.nextChangeMs(600000, 1500), 58500);
        compare(FailureMessage.nextChangeMs(600000, 599999), 1000);
        compare(FailureMessage.nextChangeMs(600000, 600000), 0);
    }

    // -- The wiring (GreeterContext needs Quickshell, which qmltestrunner lacks: its source is read) --

    function readSource(relative) {
        let xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl(relative), false);
        xhr.send();
        verify(xhr.responseText.length > 0, "read " + relative);
        return xhr.responseText;
    }

    /** `src` without its comments (so a word in a comment never counts as code). */
    function code(src) {
        return src.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/[^\n]*/g, "");
    }

    function test_the_greeter_maps_failures_with_what_pam_said() {
        let src = code(readSource("../modules/greeter/GreeterContext.qml"));
        verify(/FailureMessage\.failureFor\(message, root\.showList, root\._notes, root\._conv\.passwordUsed\)/.test(src),
            "onAuthFailure maps through failureFor, with the conversation's notes");
        verify(/FailureMessage\.note\(root\._notes, message\)/.test(src), "information lines are noted");
        verify(!/FailureMessage\.keyFor\(message/.test(src), "no failure mapped without the notes");
    }

    function test_no_attempt_is_sent_while_locked() {
        let src = code(readSource("../modules/greeter/GreeterContext.qml"));
        let submit = src.slice(src.indexOf("function submit()"), src.indexOf("function power("));
        let guard = submit.indexOf("if (root.locked) return;");
        verify(guard > 0, "submit refuses while locked");
        verify(guard < submit.indexOf("root._openFor("), "before any conversation opens");
        let area = code(readSource("../modules/greeter/GreeterUserArea.qml"));
        verify(/ready:[^\n]*!root\.context\.locked/.test(area), "the submit arrow is off while locked");
    }

    function test_both_languages_have_the_lock_texts() {
        let en = JSON.parse(readSource("../locales/en.json")).shell.ui.greeter.failure;
        let fr = JSON.parse(readSource("../locales/fr.json")).shell.ui.greeter.failure;
        for (let k of ["locked_one", "locked_other", "lockedNoEnd"]) {
            verify(typeof en[k] === "string" && en[k] !== "", "en " + k);
            verify(typeof fr[k] === "string" && fr[k] !== "", "fr " + k);
        }
        verify(typeof fr.locked_many === "string", "fr locked_many");
        for (let k of ["locked_one", "locked_other"]) {
            verify(en[k].indexOf("{{count}}") >= 0, "en " + k + " names the minutes");
            verify(fr[k].indexOf("{{count}}") >= 0, "fr " + k + " names the minutes");
        }
    }
}

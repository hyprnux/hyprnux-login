import QtQuick
import QtTest
import "../modules/greeter/wizard"
import "../modules/greeter/wizard/WizardLists.mjs" as L

/**
 * modules/greeter/wizard/WizardAccount.qml, the one place a password lives in the greeter before the
 * hand-off, and the account screen's sources: the password is checked and compared with its confirmation
 * here and only error keys leave; the user name follows the full name until one is typed, and what was
 * typed is never written over; nothing typed is taken while a request is in flight; the names of an
 * account that exists cannot be edited; clear() empties both passwords, hides them and tells the fields;
 * takeHandOff() gives {name, password} once and only after the engine set the password. The sources hold no
 * console output, draw every string as plain text and give the password fields no clipboard path.
 * (Every password here is an obviously fake one.)
 */
TestCase {
    id: testCase
    name: "WizardAccount"

    readonly property string pw: "fake-pass-0123"

    Component {
        id: accountComponent
        WizardAccount {}
    }

    function make() {
        const account = createTemporaryObject(accountComponent, testCase);
        account.begin("ada", "Ada Admin", false);
        return account;
    }

    function readSource(path) {
        const xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl(path), false);
        xhr.send();
        if (!xhr.responseText)
            fail("could not read " + path + " — run through tests/run.sh (QML_XHR_ALLOW_FILE_READ=1)");
        return xhr.responseText;
    }

    // -- State --

    function test_it_starts_empty_with_the_names_it_is_given() {
        const account = make();
        compare(account.name, "ada");
        compare(account.fullName, "Ada Admin");
        verify(!account.locked);
        verify(!account.reveal);
        compare(account.passwordLength, 0);
        compare(account.confirmLength, 0);
        verify(!account.valid);
        compare(account.errorKey, "");
    }

    function test_every_part_is_checked_and_the_first_error_is_the_line() {
        const account = make();
        account.setPassword("short");
        compare(account.errorKey, "shell.ui.greeter.wizard.account.error.password.too-short");
        account.setName("Bad Name");
        compare(account.errorKey, "shell.ui.greeter.wizard.account.error.name.bad-char", "the name comes first");
        account.setName("ada");
        account.setFullName(" Ada");
        compare(account.errorKey, "shell.ui.greeter.wizard.account.error.fullName.leading-or-trailing-space");
        account.setFullName("Ada");
        account.setPassword(pw);
        account.setConfirm("x");
        compare(account.errorKey, L.ACCOUNT_MISMATCH_KEY);
        verify(!account.valid);
        account.setConfirm(pw);
        compare(account.errorKey, "");
        verify(account.valid);
    }

    function test_the_passwords_are_compared_and_sent_as_typed_with_no_trimming() {
        const account = make();
        const padded = " " + pw + " ";
        account.setPassword(padded);
        account.setConfirm(pw);
        verify(!account.valid, "a space is a character");
        account.setConfirm(padded);
        verify(account.valid);
        compare(account.passwordLine(), JSON.stringify({ op: "set_password", password: padded }) + "\n");
        account.markSet();
        compare(account.takeHandOff().password, padded, "the same bytes");
    }

    function test_a_password_the_engine_would_refuse_has_no_line() {
        const account = make();
        account.setPassword("short");
        compare(account.passwordLine(), null);
        account.setPassword(pw);
        verify(account.passwordLine() !== null);
    }

    function test_an_error_key_never_holds_a_value() {
        const account = make();
        account.setName("a-name-with-Bad-chars");
        account.setPassword(pw);
        account.setConfirm("other");
        for (const key of [account.nameErrorKey, account.passwordErrorKey, account.confirmErrorKey, account.errorKey])
            verify(key === "" || /^shell\.ui\.greeter\.wizard\.account\.error\.[A-Za-z.-]+$/.test(key), key);
        verify(account.errorKey.indexOf(pw) < 0 && account.errorKey.indexOf("a-name") < 0);
    }

    function test_the_error_keys_are_one_per_code_and_unknown_codes_read_as_invalid() {
        compare(L.accountErrorKey("name", "reserved"), "shell.ui.greeter.wizard.account.error.name.reserved");
        compare(L.accountErrorKey("password", "has-nul"), "shell.ui.greeter.wizard.account.error.password.has-nul");
        compare(L.accountErrorKey("name", "something-new"), "shell.ui.greeter.wizard.account.error.name.invalid");
        compare(L.accountErrorKey("toString", "x"), "shell.ui.greeter.wizard.account.error.toString.invalid");
        compare(L.accountErrorKey("fullName", "too-long"), "shell.ui.greeter.wizard.account.error.fullName.too-long");
    }

    function test_every_account_string_exists_in_both_catalogues() {
        const keys = [L.ACCOUNT_MISMATCH_KEY];
        for (const field of ["name", "fullName", "password"]) {
            const codes = { name: ["empty", "too-long", "bad-char", "bad-shape", "reserved"],
                            fullName: ["too-long", "bad-char", "leading-or-trailing-space"],
                            password: ["too-short", "too-long", "has-nul"] }[field];
            for (const code of codes.concat(["not-listed"])) keys.push(L.accountErrorKey(field, code));
        }
        for (const part of ["hint", "hintLocked", "fullName", "name", "password", "confirm", "reveal"])
            keys.push("shell.ui.greeter.wizard.account." + part);
        for (const part of ["done", "working.create_account", "working.set_password", "working.finish",
                            "error.verify-failed", "error.interrupted"])
            keys.push("shell.ui.greeter.wizard." + part);
        for (const file of ["../locales/en.json", "../locales/fr.json"]) {
            const doc = JSON.parse(readSource(file));
            for (const key of keys) {
                let at = doc;
                for (const part of key.split(".")) at = at === undefined ? undefined : at[part];
                verify(typeof at === "string" && at !== "", file + ": " + key);
            }
        }
    }

    // -- The user name proposed --

    function test_the_user_name_follows_the_full_name_until_one_is_typed() {
        const account = createTemporaryObject(accountComponent, testCase);
        account.begin("", "", false);
        account.setFullName("Émilie");
        compare(account.name, "emilie");
        account.setFullName("Jean Dupont");
        compare(account.name, "jean");
        account.setFullName("Anne-Sophie");
        compare(account.name, "anne-sophie");
        account.setFullName("");
        compare(account.name, "", "nothing proposed for no name");
    }

    function test_what_is_typed_wins_and_is_never_written_over_even_emptied() {
        const account = createTemporaryObject(accountComponent, testCase);
        account.begin("", "", false);
        account.setFullName("Émilie");
        account.setName("lea");
        account.setFullName("Paul");
        compare(account.name, "lea");
        account.setName("");
        account.setFullName("Marie");
        compare(account.name, "", "emptied by hand, it stays empty");
        compare(account.fullName, "Marie");
    }

    function test_a_name_the_screen_opens_with_counts_as_typed_unless_it_is_the_one_proposed() {
        const account = createTemporaryObject(accountComponent, testCase);
        account.begin("lea", "Émilie Martin", false);
        compare(account.name, "lea", "the install's name is kept");
        account.setFullName("Paul");
        compare(account.name, "lea", "and never written over");
        account.begin("emilie", "Émilie Martin", false);
        account.setFullName("Paul");
        compare(account.name, "paul", "the one proposed goes on following");
        account.setName("typed");
        account.begin("", "Émilie Martin", false);
        compare(account.name, "emilie", "an empty one is proposed again, typed or not before");
        account.setFullName("Paul");
        compare(account.name, "paul");
    }

    function test_a_proposal_never_shows_an_error() {
        const account = createTemporaryObject(accountComponent, testCase);
        account.begin("", "", false);
        for (const name of ["Émilie", "3D", "Root", "hyprnux", "王小明", "123", "a".repeat(60), "O’Brien"]) {
            account.setFullName(name);
            compare(account.nameErrorKey, "", name);
            compare(account.errorKey, "", name);
        }
    }

    function test_no_proposal_for_an_account_that_exists_or_while_a_request_is_in_flight() {
        const account = createTemporaryObject(accountComponent, testCase);
        account.begin("ada", "Zed Z", true);
        compare(account.name, "ada", "the engine's name, not the one proposed");
        account.setFullName("Bob");
        compare(account.name, "ada");
        account.begin("", "", false);
        account.frozen = true;
        account.setFullName("Bob");
        compare(account.name, "");
        compare(account.fullName, "");
        account.frozen = false;
        account.setFullName("Bob");
        compare(account.name, "bob");
    }

    // -- Frozen and locked --

    function test_nothing_is_taken_while_a_request_is_in_flight() {
        const account = make();
        account.setPassword(pw);
        account.frozen = true;
        account.setPassword("changed-fake-9");
        account.setConfirm("changed-fake-9");
        account.setName("mallory");
        account.setFullName("Mallory");
        compare(account.passwordLength, pw.length);
        compare(account.confirmLength, 0);
        compare(account.name, "ada");
        compare(account.fullName, "Ada Admin");
        account.frozen = false;
        account.setName("ada2");
        compare(account.name, "ada2");
    }

    function test_the_names_of_an_account_that_exists_cannot_be_edited() {
        const account = make();
        account.lock();
        account.setName("mallory");
        account.setFullName("Mallory");
        compare(account.name, "ada");
        compare(account.fullName, "Ada Admin");
        compare(account.nameErrorKey, "", "its name is not asked, so not judged");
        account.begin("ada", "", true);
        account.setPassword(pw);
        account.setConfirm(pw);
        verify(account.valid, "only the password is asked");
    }

    // -- Clearing --

    function test_clear_empties_both_passwords_hides_them_and_tells_the_fields() {
        const account = make();
        let cleared = 0;
        account.cleared.connect(() => cleared++);
        account.setPassword(pw);
        account.setConfirm(pw);
        account.setReveal(true);
        account.markSet();
        account.clear();
        compare(cleared, 1);
        compare(account.passwordLength, 0);
        compare(account.confirmLength, 0);
        verify(!account.reveal);
        verify(!account.passwordSet);
        compare(account.takeHandOff(), null, "nothing left to take");
    }

    function test_beginning_the_screen_clears_whatever_was_typed() {
        const account = make();
        account.setPassword(pw);
        account.begin("zed", "", false);
        compare(account.passwordLength, 0);
        compare(account.name, "zed");
    }

    // -- The hand-off --

    function test_the_hand_off_is_given_once_and_only_after_the_password_was_set() {
        const account = make();
        account.setPassword(pw);
        account.setConfirm(pw);
        compare(account.takeHandOff(), null, "the engine has not set it");
        compare(account.passwordLength, pw.length, "and a refused take clears nothing");
        account.markSet();
        compare(account.takeHandOff(), { name: "ada", password: pw });
        compare(account.takeHandOff(), null);
        compare(account.passwordLength, 0);
        compare(account.confirmLength, 0);
    }

    // -- The sources --

    readonly property var sources: ["modules/greeter/wizard/WizardAccount.qml", "modules/greeter/wizard/WizardFlow.qml",
                                    "modules/greeter/wizard/WizardLists.mjs", "modules/greeter/wizard/WizardLayout.mjs",
                                    "modules/greeter/GreeterWizardAccount.qml", "modules/greeter/GreeterWizardBody.qml",
                                    "modules/greeter/GreeterWizard.qml", "modules/greeter/GreeterWizardList.qml",
                                    "components/auth/AuthField.qml"]

    function test_no_source_of_the_account_writes_to_the_console() {
        for (const path of testCase.sources) {
            const code = readSource("../" + path).replace(/\/\*[\s\S]*?\*\//g, "").replace(/^\s*\/\/.*$/gm, "");
            verify(!/console\.|\bprint\(/.test(code), path + " must not write to the console");
        }
    }

    function test_the_context_logs_nothing_about_the_hand_off() {
        const code = readSource("../modules/greeter/GreeterContext.qml");
        const start = code.indexOf("function _wizardHandOff()");
        const body = code.slice(start, code.indexOf("\n    }\n", start));
        verify(start > 0);
        verify(!/console\./.test(body));
    }

    function test_every_text_of_the_account_screen_is_plain_text() {
        for (const path of ["modules/greeter/GreeterWizardAccount.qml", "modules/greeter/GreeterWizard.qml",
                            "modules/greeter/GreeterWizardBody.qml", "modules/greeter/GreeterWizardList.qml"]) {
            const code = readSource("../" + path);
            const texts = code.match(/^\s*Text \{/gm) || [];
            const plain = code.match(/textFormat: Text\.PlainText/g) || [];
            compare(plain.length, texts.length, path + ": every Text is plain text");
        }
    }

    function test_the_password_fields_have_no_clipboard_path_and_no_other_field_loses_it() {
        const screen = readSource("../modules/greeter/GreeterWizardAccount.qml");
        const fields = screen.split(/\n\s*AuthField \{/).slice(1);
        compare(fields.length, 4);
        for (const field of fields) {
            const block = field.slice(0, field.indexOf("\n        }\n"));
            if (/id: _(password|confirm)\b/.test(block)) {
                verify(/clipboard: false/.test(block), "a password field has no clipboard");
                verify(/secret: root\._account === null \|\| !root\._account\.reveal/.test(block),
                       "echo off until revealed");
            }
        }
        const field = readSource("../components/auth/AuthField.qml");
        for (const piece of ["StandardKey.Copy", "StandardKey.Cut", "StandardKey.Paste", "StandardKey.SelectAll",
                             "Qt.ShiftModifier", "acceptedButtons: Qt.MiddleButton"])
            verify(field.indexOf(piece) >= 0, piece);
        verify(/property bool clipboard: true/.test(field), "the other fields keep what they had");
    }

    function test_the_password_is_not_a_context_property() {
        const flow = readSource("../modules/greeter/wizard/WizardFlow.qml");
        const code = flow.replace(/\/\*[\s\S]*?\*\//g, "");
        verify(!/\bpassword\b\s*:/.test(code), "the flow carries no password property");
    }
}

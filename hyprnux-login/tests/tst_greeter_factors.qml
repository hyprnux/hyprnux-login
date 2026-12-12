import QtQuick
import QtTest
import Quickshell.Io
import Quickshell.Services.Greetd
import "../modules/greeter/GreeterConfig.js" as GreeterConfig
import "stubs/greetercontext/modules/greeter"
import "../modules/greeter/LoginFactors.js" as LoginFactors

/**
 * Signing in with a finger at the login: the real GreeterContext (modules/greeter/GreeterContext.qml, its
 * imports on tests/stubs/greetercontext: the real logic files beside stubbed services) against the Greetd stub, which
 * follows Quickshell 0.3.2's connection (a cancel is Inactive at once, info and error lines are acknowledged by
 * Quickshell itself) and records every request, and FakeDisk for /etc/passwd, the users file and the skip flag.
 *
 * greetd is played as measured with pam_fprintd 1.94.5 (max-tries=1 timeout=10, docs/hyprnux-login.md, « Signing in
 * with a finger »): while the module waits nothing the login sends may reach greetd, so the tests check that nothing
 * is sent then, and greetd's next words come from the test: the module's information, its refusal, then pam_unix's
 * "Password:" in the same conversation.
 *
 * What runs here: a listed account chosen in the list opens its finger conversation at once, the skip flag empty
 * (written before createSession); an unlisted account, or a typed name, opens nothing; a typed password writes the
 * account's name to the flag before its createSession; the Password button or a key shows the field at once, and the
 * password then answers the "Password:" that follows, in the same conversation; a refused finger shows our words, then
 * the field; a wait that timed out listens again, one that ended at once does not; another account chosen during the
 * wait sends nothing to greetd, never trips the watchdog (bounded meanwhile) and never hands its password to the
 * abandoned conversation; coming back resumes the wait; a match of an abandoned wait is never a login; Escape goes
 * back to the finger; nothing opens while the legal notice is up. As text (GreeterUserArea needs the whole card): the
 * card's words once the module listens, its transparent field that keeps the first key, its Password button, and every
 * factor word in both catalogues.
 */
TestCase {
    id: testCase
    name: "GreeterFactors"

    readonly property string skipPath: "/run/hyprnux-login/greeter/finger-skip"
    readonly property string usersPath: "/run/hyprnux-login/finger-users"

    property var ctx: null
    /** The skip flag as it was each time greetd went Authenticating (null: missing). */
    property var skipsAtCreate: []

    Component {
        id: contextComponent
        GreeterContext {}
    }

    Connections {
        target: Greetd
        function onStateChanged() {
            if (Greetd.state === GreetdState.Authenticating) {
                const text = FakeDisk.read(testCase.skipPath);
                testCase.skipsAtCreate = testCase.skipsAtCreate.concat([text === undefined ? null : text]);
            }
        }
    }

    function init() {
        FakeDisk.reset();
        Greetd.reset();
        skipsAtCreate = [];
        FakeDisk.write("/etc/passwd", "root:x:0:0:root:/root:/bin/bash\n"
            + "alice:x:1000:1000:Alice:/home/alice:/bin/bash\n"
            + "bob:x:1001:1001:Bob:/home/bob:/bin/bash\n");
        FakeDisk.write("/etc/shells", "/bin/bash\n");
        // A name left from an earlier typed password: a finger conversation must empty it.
        FakeDisk.write(skipPath, "alice\n");
    }

    function cleanup() {
        // createTemporaryObject's: destroyed after this.
        ctx = null;
    }

    /** The login's context, alice chosen at start; `extra` merges into greeter.json. */
    function make(fingerUsers, extra) {
        if (fingerUsers !== null) FakeDisk.write(usersPath, fingerUsers);
        const json = Object.assign({ version: 1, screen: { offAfter: 0, ambientAfter: 0 } }, extra || {});
        const parsed = GreeterConfig.parse(JSON.stringify(json));
        verify(parsed.ok, "greeter.json parses");
        // The FileView stub's text() is QML (its read is a dependency the read itself changes), the real one C++:
        // `users` reading /etc/passwd and /etc/shells is a binding loop here only.
        for (let i = 0; i < 2; i++) ignoreWarning(/Binding loop detected for property "users"/);
        ctx = createTemporaryObject(contextComponent, testCase, { config: parsed.config });
        verify(ctx !== null, "create GreeterContext");
        compare(ctx.selectedUser, "alice");
        wait(0);
        return ctx;
    }

    function types() {
        return Greetd.types();
    }

    function count(type) {
        return types().filter(t => t === type).length;
    }

    /** The responses that answered a question (Quickshell's own acknowledgements left out). */
    function answers() {
        return Greetd.requests.filter(r => r.type === "post_auth_message_response" && r.response !== undefined)
            .map(r => r.response);
    }

    /** The running watchdog (the context's only running timer of 1 s or more besides its 1.5 s exit delay), or null. */
    function watchdog() {
        const data = ctx.data;
        for (let i = 0; i < data.length; i++) {
            const o = data[i];
            if (o && o.running === true && o.triggeredOnStart !== undefined && o.interval >= 1000 && o.interval !== 1500)
                return o;
        }
        return null;
    }

    /** alice's finger conversation is open, and the module says it waits. */
    function listening() {
        make("alice\n");
        tryCompare(Greetd, "state", GreetdState.Authenticating);
        compare(types(), ["create_session"]);
        Greetd.say("info", "Place your finger on the fingerprint reader");
        verify(ctx.factorListening, "the reader listens");
    }

    // -- Opening --

    function test_a_listed_account_opens_its_finger_with_an_empty_skip_flag() {
        make("# fingers\nalice\n");
        tryCompare(Greetd, "state", GreetdState.Authenticating);
        compare(Greetd.requests, [{ type: "create_session", username: "alice" }]);
        compare(skipsAtCreate, [""], "the flag emptied before createSession");
        verify(ctx.factorWaiting, "the factor's words, no field");
        compare(ctx.factorText, "shell.ui.greeter.factor.finger.waiting");
        compare(ctx.factorIcon, "fingerprint");
        verify(!ctx.factorListening, "not before the module says so");
        const dog = watchdog();
        verify(dog !== null, "the watchdog runs");
        compare(dog.interval, 15000, "the module's delay and the margin");
    }

    function test_an_unlisted_account_opens_nothing() {
        make("bob\n");
        wait(150);
        compare(types(), [], "alice has no finger");
        verify(!ctx.factorWaiting);
        compare(FakeDisk.read(skipPath), "alice\n", "nothing written either");
    }

    function test_no_users_file_opens_nothing() {
        make(null);
        wait(150);
        compare(types(), []);
        verify(!ctx.factorWaiting);
    }

    function test_a_typed_name_never_opens_a_finger() {
        make("bob\n");
        ctx.chooseOther();
        ctx.setName("bob");
        wait(150);
        compare(types(), [], "name entry is the password alone");
        verify(!ctx.factorWaiting);
        ctx.setSecret("pw");
        ctx.submit();
        tryCompare(Greetd, "state", GreetdState.Authenticating);
        compare(skipsAtCreate, ["bob\n"], "the name, then createSession");
    }

    function test_a_typed_password_writes_the_name_before_create_session() {
        make("");
        ctx.selectUser("bob");
        ctx.setSecret("pw");
        ctx.submit();
        tryCompare(Greetd, "state", GreetdState.Authenticating);
        compare(Greetd.requests, [{ type: "create_session", username: "bob" }]);
        compare(skipsAtCreate, ["bob\n"]);
        Greetd.say("secret", "Password:");
        compare(answers(), ["pw"]);
    }

    function test_nothing_opens_while_the_legal_notice_is_up() {
        make("alice\n", { legal: { enabled: true, title: "Notice", text: "Read me" } });
        wait(150);
        compare(types(), [], "blocked");
        verify(!ctx.factorWaiting, "no factor words over the notice");
        ctx.acceptLegal();
        tryCompare(Greetd, "state", GreetdState.Authenticating);
        compare(Greetd.requests, [{ type: "create_session", username: "alice" }]);
        compare(skipsAtCreate, [""]);
    }

    // -- The password instead --

    function test_the_button_shows_the_field_and_the_password_answers_the_next_question() {
        listening();
        ctx.choosePassword();
        verify(!ctx.factorWaiting, "the field at once");
        ctx.setSecret("pw");
        ctx.submit();
        verify(ctx.busy, "busy while the module still holds greetd");
        compare(types(), ["create_session", "post_auth_message_response"], "nothing sent: greetd is deaf");
        Greetd.say("info", "Verification timed out");
        compare(ctx.pamInfo, "", "the module's English never shows");
        Greetd.say("secret", "Password:");
        compare(answers(), ["pw"], "the same conversation takes the password");
        compare(count("create_session"), 1);
        compare(count("cancel_session"), 0);
        Greetd.succeed();
        tryVerify(() => types().indexOf("start_session") >= 0, 1000, "the session starts");
        verify(!ctx._fatal);
    }

    function test_a_key_during_the_wait_shows_the_field() {
        listening();
        ctx.setSecret("p");
        verify(!ctx.factorWaiting, "the field shows what was typed");
        compare(ctx.secret, "p");
        compare(types(), ["create_session", "post_auth_message_response"]);
    }

    function test_a_refused_finger_shows_our_words_then_the_field() {
        listening();
        Greetd.say("error", "Failed to match fingerprint");
        compare(ctx.pamInfo, "", "never the module's words");
        verify(ctx.factorWaiting, "the field waits for the question");
        Greetd.say("secret", "Password:");
        compare(ctx.failureText, "shell.ui.greeter.factor.finger.refused");
        verify(!ctx.factorWaiting, "the field");
        verify(ctx.awaiting, "PAM's question is the field's");
        compare(count("cancel_session"), 0, "no new wait by itself");
        ctx.setSecret("wrong");
        ctx.submit();
        compare(answers(), ["wrong"], "the same conversation");
        // A refused password: the next conversation is the password's, the factor skipped.
        Greetd.authError("Authentication failed");
        ctx.setSecret("pw");
        ctx.submit();
        tryVerify(() => count("create_session") === 2, 1000, "a new conversation");
        compare(skipsAtCreate, ["", "alice\n"]);
    }

    function test_the_fifth_refusal_says_the_finger_rests_then_the_field() {
        listening();
        Greetd.say("error", "Failed to match fingerprint");
        // hyprnux-login's pam_echo line after the fifth refused finger.
        Greetd.say("info", "Too many fingerprint tries. Use your password.");
        compare(ctx.pamInfo, "", "never the stack's English");
        verify(ctx.factorWaiting, "the field waits for the question");
        Greetd.say("secret", "Password:");
        compare(ctx.failureText, "shell.ui.greeter.factor.finger.tooMany", "our words, not the refusal's");
        verify(!ctx.factorWaiting, "the field");
        verify(ctx.awaiting, "PAM's question is the field's");
        compare(count("cancel_session"), 0, "no new wait by itself");
        ctx.setSecret("pw");
        ctx.submit();
        compare(answers(), ["pw"], "the same conversation takes the password");
    }

    function test_while_the_finger_rests_the_field_comes_at_once() {
        listening();
        // As long as a timeout: without the line, this question would listen again.
        ctx._factorStartedAt = Date.now() - 20000;
        Greetd.say("info", "Too many fingerprint tries. Use your password.");
        Greetd.say("secret", "Password:");
        wait(150);
        compare(ctx.failureText, "shell.ui.greeter.factor.finger.tooMany");
        compare(count("cancel_session"), 0, "never a relaunch while the finger rests");
        compare(count("create_session"), 1, "no storm");
        verify(!ctx.factorWaiting, "the field");
        verify(ctx.awaiting);
        compare(ctx.pamInfo, "");
    }

    function test_escape_goes_back_to_the_finger() {
        listening();
        ctx.choosePassword();
        ctx.setSecret("pw");
        ctx.submit();
        ctx.back();
        verify(ctx.factorWaiting, "the factor's words again");
        verify(!ctx.busy, "the typed password dropped");
        compare(ctx.secret, "");
        compare(types(), ["create_session", "post_auth_message_response"], "the wait goes on, nothing sent");
        // The module's delay: the password typed before Escape never answers.
        ctx._factorStartedAt = Date.now() - 11000;
        Greetd.say("info", "Verification timed out");
        Greetd.say("secret", "Password:");
        compare(answers(), []);
        tryVerify(() => count("create_session") === 2, 1000, "listens again");
    }

    function test_escape_after_a_refused_password_opens_the_finger_again() {
        listening();
        ctx.choosePassword();
        Greetd.say("secret", "Password:");
        ctx.setSecret("wrong");
        ctx.submit();
        Greetd.authError("Authentication failed");
        compare(Greetd.state, GreetdState.Inactive);
        wait(150);
        compare(count("create_session"), 1, "the password stays chosen");
        ctx.back();
        tryVerify(() => count("create_session") === 2, 1000, "a finger conversation again");
        compare(skipsAtCreate, ["", ""]);
        verify(ctx.factorWaiting);
    }

    function test_the_same_avatar_again_goes_back_to_the_finger() {
        listening();
        ctx.choosePassword();
        verify(!ctx.factorWaiting);
        ctx.selectUser("alice");
        verify(ctx.factorWaiting);
        compare(types(), ["create_session", "post_auth_message_response"]);
    }

    // -- The wait's end --

    function test_a_timeout_without_a_choice_listens_again() {
        listening();
        ctx._factorStartedAt = Date.now() - 11000;
        Greetd.say("info", "Verification timed out");
        Greetd.say("secret", "Password:");
        compare(count("cancel_session"), 1, "cancelled at once: greetd hears it at a question");
        compare(answers(), []);
        verify(ctx.factorWaiting, "still the factor's words");
        tryVerify(() => count("create_session") === 2, 1000, "a new wait");
        compare(skipsAtCreate, ["", ""]);
        compare(Greetd.requests[Greetd.requests.length - 1], { type: "create_session", username: "alice" });
        compare(watchdog().interval, 15000);
        verify(!ctx._fatal);
    }

    function test_an_immediate_end_does_not_listen_again() {
        make("alice\n");
        tryCompare(Greetd, "state", GreetdState.Authenticating);
        // No reader: pam_fprintd fails at once, pam_unix asks.
        Greetd.say("secret", "Password:");
        wait(150);
        compare(count("cancel_session"), 0);
        compare(count("create_session"), 1, "no storm");
        verify(!ctx.factorWaiting, "the field");
        verify(ctx.awaiting);
        compare(ctx.failureText, "", "nothing refused");
        ctx.setSecret("pw");
        ctx.submit();
        compare(answers(), ["pw"]);
    }

    function test_a_short_wait_does_not_listen_again() {
        listening();
        Greetd.say("info", "Verification timed out");
        Greetd.say("secret", "Password:");
        wait(150);
        compare(count("create_session"), 1, "under MIN_LISTEN_MS: no new wait");
        verify(!ctx.factorWaiting);
    }

    function test_a_finger_that_matches_logs_in() {
        listening();
        Greetd.succeed();
        tryVerify(() => types().indexOf("start_session") >= 0, 1000);
        compare(answers(), []);
    }

    // -- Another account during the wait --

    function test_another_account_during_the_wait_never_trips_the_watchdog() {
        listening();
        ctx.selectUser("bob");
        compare(types(), ["create_session", "post_auth_message_response"], "no cancel: greetd would not hear it");
        verify(!ctx.factorWaiting, "bob has no finger");
        let dog = watchdog();
        verify(dog !== null, "the watchdog still runs");
        verify(dog.interval > 0 && dog.interval <= 15000, "bounded by the module's delay and the margin: " + dog.interval);
        ctx.setSecret("bobpw");
        ctx.submit();
        verify(ctx.busy);
        compare(types(), ["create_session", "post_auth_message_response"], "bob waits for alice's wait to end");
        // alice's wait ends: nothing it says shows, its question is never answered.
        Greetd.say("info", "Verification timed out");
        compare(ctx.pamInfo, "");
        dog = watchdog();
        verify(dog !== null && dog.interval <= 15000);
        Greetd.say("secret", "Password:");
        compare(answers(), [], "bob's password never reaches alice's conversation");
        compare(count("cancel_session"), 1);
        tryVerify(() => count("create_session") === 2, 1000, "bob's conversation");
        compare(Greetd.requests[Greetd.requests.length - 1], { type: "create_session", username: "bob" });
        compare(skipsAtCreate, ["", "bob\n"]);
        compare(watchdog().interval, 15000, "after a factor's conversation");
        Greetd.say("secret", "Password:");
        compare(answers(), ["bobpw"]);
        verify(!ctx._fatal);
    }

    function test_coming_back_resumes_the_wait() {
        make("alice\n");
        tryCompare(Greetd, "state", GreetdState.Authenticating);
        ctx.selectUser("bob");
        // The module's words arrive while alice's wait is abandoned.
        Greetd.say("info", "Place your finger on the fingerprint reader");
        ctx.selectUser("alice");
        verify(ctx.factorListening, "the same wait goes on");
        compare(types(), ["create_session", "post_auth_message_response"]);
        Greetd.succeed();
        tryVerify(() => types().indexOf("start_session") >= 0, 1000, "a login");
    }

    function test_a_match_after_leaving_is_never_a_login() {
        listening();
        ctx.selectUser("bob");
        Greetd.succeed();
        compare(Greetd.state, GreetdState.Inactive, "cancelled");
        compare(count("cancel_session"), 1);
        wait(150);
        compare(count("start_session"), 0);
        compare(count("create_session"), 1, "bob has no finger: nothing opens");
    }

    function test_another_finger_account_opens_after_the_wait() {
        make("alice\nbob\n");
        tryCompare(Greetd, "state", GreetdState.Authenticating);
        Greetd.say("info", "Place your finger on the fingerprint reader");
        ctx.selectUser("bob");
        verify(ctx.factorWaiting, "bob's finger words");
        verify(!ctx.factorListening, "not alice's reader");
        compare(count("create_session"), 1);
        Greetd.say("error", "Failed to match fingerprint");
        Greetd.say("secret", "Password:");
        tryVerify(() => count("create_session") === 2, 1000);
        compare(Greetd.requests[Greetd.requests.length - 1], { type: "create_session", username: "bob" });
        compare(skipsAtCreate, ["", ""]);
        compare(ctx.failureText, "", "alice's refusal is not bob's");
    }

    // -- The card and the words (as text: GreeterUserArea needs the whole card) --

    function readSource(relative) {
        const xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl(relative), false);
        xhr.send();
        verify(xhr.responseText.length > 0, "read " + relative);
        return xhr.responseText;
    }

    /** `src` without its comments. */
    function code(src) {
        return src.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/[^\n]*/g, "");
    }

    function test_the_card_shows_the_words_and_the_password_button_while_the_factor_waits() {
        const src = code(readSource("../modules/greeter/GreeterUserArea.qml"));
        verify(/_factorWaiting:\s*root\.context !== null && root\.context\.factorWaiting === true/.test(src));
        verify(/opacity:\s*root\.context !== null && root\.context\.factorListening === true \? 1 : 0/.test(src),
               "the words once the module listens");
        verify(/text:\s*root\.context !== null \? root\.context\.factorText : ""/.test(src));
        verify(/textFormat:\s*Text\.PlainText[\s\S]{0,120}root\.context\.factorText/.test(src), "plain text");
        verify(/opacity:\s*root\._factorWaiting \? 0 :/.test(src), "the field transparent, never hidden: it keeps the first key");
        verify(/visible:\s*!root\._factorWaiting/.test(src), "its buttons take no click meanwhile");
        verify(/AuthChip \{[\s\S]*?visible:\s*root\._factorWaiting[\s\S]*?I18n\.tr\("shell\.ui\.greeter\.factor\.usePassword"\)[\s\S]*?onClicked:[^\n]*root\.context\.choosePassword\(\)/.test(src),
               "the Password button chooses the password");
    }

    function test_every_factor_word_is_in_both_catalogues() {
        const en = JSON.parse(readSource("../locales/en.json"));
        const fr = JSON.parse(readSource("../locales/fr.json"));
        const lookup = (catalogue, key) => key.split(".").reduce((o, k) => o !== undefined && o !== null ? o[k] : undefined, catalogue);
        const keys = ["shell.ui.greeter.factor.usePassword"];
        for (const row of LoginFactors.FACTORS) keys.push(row.waitingKey, row.refusedKey, row.tooManyKey);
        for (const key of keys) {
            verify(typeof lookup(en, key) === "string" && lookup(en, key) !== "", "en " + key);
            verify(typeof lookup(fr, key) === "string" && lookup(fr, key) !== "", "fr " + key);
        }
        compare(lookup(fr, "shell.ui.greeter.factor.finger.waiting"), "Posez le doigt");
        compare(lookup(fr, "shell.ui.greeter.factor.finger.refused"), "Empreinte non reconnue");
        compare(lookup(en, "shell.ui.greeter.factor.finger.tooMany"), "Too many fingerprint tries. Use your password.");
        compare(lookup(fr, "shell.ui.greeter.factor.finger.tooMany"), "Trop d’essais au doigt. Utilisez votre mot de passe.");
        compare(lookup(fr, "shell.ui.greeter.factor.usePassword"), "Mot de passe");
    }
}

import QtQuick
import QtTest
import Quickshell.Io
import "../modules/greeter/wizard"
import "../modules/greeter/wizard/WizardProtocol.mjs" as P

/**
 * modules/greeter/wizard/WizardClient.qml against the Socket stub and its
 * scriptable engine (tests/stubs/Quickshell/Io): one request in flight, one
 * line written, ONE line read, one `replied`, a fresh socket per request.
 * The engine answers well, badly, late, never, in pieces, with a line that
 * is too long, or closes without a word; the client reports each as the
 * result the design says.
 */
TestCase {
    id: testCase
    name: "WizardClient"

    readonly property string sock: "/run/hyprnux-firstboot/wizard.sock"

    Component {
        id: clientComponent
        WizardClient {}
    }

    SignalSpy { id: replies; signalName: "replied" }

    function init() {
        FakeEngine.reset();
        FakeEngine.listenPath = testCase.sock;
        replies.clear();
    }

    function make(path) {
        const client = createTemporaryObject(clientComponent, testCase,
            { socketPath: path === undefined ? testCase.sock : path });
        replies.target = client;
        return client;
    }

    function result(index) {
        return replies.signalArguments[index][1];
    }

    function opOf(index) {
        return replies.signalArguments[index][0];
    }

    function engineSays(code) {
        return '{"ok":false,"error":"' + code + '"}\n';
    }

    // -- A request that works --

    function test_one_request_one_line_one_reply() {
        const client = make();
        const line = P.finish();
        verify(client.request("finish", line));
        verify(client.busy);
        tryCompare(replies, "count", 1);
        compare(opOf(0), "finish");
        compare(FakeEngine.requests, [line], "the line went out exactly as built, once");
        compare(FakeEngine.connections, 1);
        compare(result(0).ok, true);
        verify(!client.busy);
        compare(FakeEngine.earlyWrites, 0);
    }

    function test_a_status_reply_is_parsed() {
        const line = '{"ok":true,"phase":"pending-password","user":"ada","applied":["language"],"unknown":1}\n';
        FakeEngine.respond = () => line;
        const client = make();
        verify(client.request("status", P.status()));
        tryCompare(replies, "count", 1);
        compare(result(0), { ok: true, phase: "pending-password", user: "ada", applied: ["language"],
                             disk: null, prefill: {}, confirm: [] });
    }

    function test_a_catalog_reply_is_read_for_the_list_that_was_asked() {
        const line = '{"ok":true,"kind":"variants","layout":"fr","items":[{"id":"oss","name":"French (alt.)"}]}\n';
        FakeEngine.respond = () => line;
        const client = make();
        verify(client.request("catalog", P.catalogVariants("fr"), { kind: "variants", layout: "fr" }));
        tryCompare(replies, "count", 1);
        compare(result(0).items, [{ id: "oss", name: "French (alt.)" }]);
        // The same answer to another question is not an answer.
        verify(client.request("catalog", P.catalogVariants("us"), { kind: "variants", layout: "us" }));
        tryCompare(replies, "count", 2);
        compare(result(1).error, "invalid-reply");
        compare(result(1).client, true);
    }

    function test_a_catalog_request_without_the_list_asked_cannot_be_answered() {
        FakeEngine.respond = () => '{"ok":true,"kind":"zones","items":[{"id":"UTC"}]}\n';
        const client = make();
        verify(client.request("catalog", P.catalog("zones")));
        tryCompare(replies, "count", 1);
        compare(result(0).error, "invalid-reply");
    }

    function test_every_engine_error_comes_through() {
        const client = make();
        for (const code of ["already-configured", "busy", "wrong-state", "invalid-request", "invalid-value", "internal",
                            "name-taken", "password-rejected", "wrong-passphrase", "no-keyslot"]) {
            replies.clear();
            FakeEngine.respond = () => engineSays(code);
            verify(client.request("apply", P.applyHostname("ws001")), code);
            tryCompare(replies, "count", 1);
            compare(result(0).ok, false);
            compare(result(0).error, code);
            compare(result(0).client, false);
        }
    }

    function test_an_unknown_error_code_reads_as_internal() {
        FakeEngine.respond = () => engineSays("brand-new");
        const client = make();
        verify(client.request("finish", P.finish()));
        tryCompare(replies, "count", 1);
        compare(result(0).error, "internal");
    }

    function test_a_reply_may_arrive_in_pieces() {
        FakeEngine.respond = () => ({ chunks: ['{"ok"', ':tr', "ue}", "\n"] });
        const client = make();
        verify(client.request("finish", P.finish()));
        tryCompare(replies, "count", 1);
        compare(result(0).ok, true);
    }

    function test_only_the_first_line_is_read() {
        FakeEngine.respond = () => '{"ok":true}\n{"ok":false,"error":"internal"}\n';
        const client = make();
        verify(client.request("finish", P.finish()));
        tryCompare(replies, "count", 1);
        compare(result(0).ok, true);
        wait(50);
        compare(replies.count, 1, "one reply per request, whatever follows");
    }

    function test_a_reply_followed_by_a_close_is_still_one_reply() {
        FakeEngine.respond = () => ({ chunks: ['{"ok":true}\n'], close: true });
        const client = make();
        verify(client.request("finish", P.finish()));
        tryCompare(replies, "count", 1);
        wait(50);
        compare(replies.count, 1);
        compare(result(0).ok, true);
    }

    function test_a_reply_that_is_not_json_is_invalid() {
        FakeEngine.respond = () => "hello\n";
        const client = make();
        verify(client.request("finish", P.finish()));
        tryCompare(replies, "count", 1);
        compare(result(0).error, "invalid-reply");
        compare(result(0).client, true);
    }

    // -- A request that fails --

    function test_no_answer_within_the_deadline_is_a_timeout() {
        FakeEngine.respond = () => null;
        const client = make();
        client.timeoutMs = 60;
        verify(client.request("status", P.status()));
        compare(replies.count, 0);
        tryCompare(replies, "count", 1);
        compare(result(0).error, "timeout");
        compare(result(0).client, true);
        compare(FakeEngine.requests.length, 1, "the request did go out");
        verify(!client.busy);
    }

    function test_the_default_deadline_is_ten_seconds() {
        compare(make().timeoutMs, 10000);
    }

    function test_a_request_may_name_its_own_shorter_deadline() {
        FakeEngine.respond = () => null;
        const client = make();
        client.timeoutMs = 5000;
        verify(client.request("status", P.status(), null, 120));
        tryCompare(replies, "count", 1, 2000);
        compare(result(0).error, "timeout", "the request's 120 ms, not the 5 s default");
    }

    function test_a_request_may_name_a_longer_deadline_than_the_default() {
        FakeEngine.respond = () => null;
        const client = make();
        client.timeoutMs = 60;
        verify(client.request("apply", P.applyHostname("ws001"), null, 5000));
        tryVerify(() => FakeEngine.requests.length === 1);
        wait(300);
        compare(replies.count, 0, "past the 60 ms default and still waiting");
        verify(client.busy);
    }

    function test_a_deadline_that_is_not_a_positive_number_falls_back_to_the_default() {
        FakeEngine.respond = () => null;
        const client = make();
        client.timeoutMs = 90;
        for (const bad of [undefined, null, 0, -5, "100000", NaN]) {
            replies.clear();
            verify(client.request("status", P.status(), null, bad), String(bad));
            tryCompare(replies, "count", 1, 2000);
            compare(result(0).error, "timeout", String(bad));
        }
    }

    function test_each_request_has_its_own_deadline_one_after_the_other() {
        let answers = 0;
        FakeEngine.respond = () => (++answers === 1 ? null : '{"ok":true}\n');
        const client = make();
        client.timeoutMs = 5000;
        verify(client.request("status", P.status(), null, 100));
        tryCompare(replies, "count", 1, 2000);
        compare(result(0).error, "timeout");
        verify(client.request("finish", P.finish(), null, 100));
        tryCompare(replies, "count", 2, 2000);
        compare(result(1).ok, true, "the second request is not held to the first one's deadline");
    }

    function test_a_connection_that_is_refused_is_a_timeout_and_nothing_is_written() {
        FakeEngine.listenPath = "/somewhere/else.sock";
        const client = make();
        verify(client.request("status", P.status()));
        tryCompare(replies, "count", 1);
        compare(result(0).error, "timeout");
        compare(FakeEngine.requests, []);
        compare(FakeEngine.earlyWrites, 0);
        compare(client._pending, "");
    }

    function test_a_close_with_no_reply_is_an_invalid_reply() {
        FakeEngine.respond = () => ({ close: true });
        const client = make();
        verify(client.request("status", P.status()));
        tryCompare(replies, "count", 1);
        compare(result(0).error, "invalid-reply");
        compare(result(0).client, true);
        compare(FakeEngine.requests.length, 1);
    }

    function test_a_close_in_the_middle_of_a_line_is_an_invalid_reply() {
        FakeEngine.respond = () => ({ chunks: ['{"ok":tr'], close: true });
        const client = make();
        verify(client.request("status", P.status()));
        tryCompare(replies, "count", 1);
        compare(result(0).error, "invalid-reply");
    }

    function test_a_line_over_256_kib_with_its_newline_is_an_invalid_reply() {
        FakeEngine.respond = () => '{"ok":true,"pad":"' + "a".repeat(P.MAX_REPLY_BYTES) + '"}\n';
        const client = make();
        verify(client.request("finish", P.finish()));
        tryCompare(replies, "count", 1);
        compare(result(0).error, "invalid-reply");
    }

    function test_data_past_256_kib_with_no_newline_ends_the_request_at_once() {
        FakeEngine.respond = () => "a".repeat(P.MAX_REPLY_BYTES + 1);
        const client = make();
        client.timeoutMs = 5000;
        verify(client.request("finish", P.finish()));
        tryCompare(replies, "count", 1, 2000);
        compare(result(0).error, "invalid-reply", "refused on size, without waiting for a newline or the deadline");
        compare(result(0).client, true);
    }

    function test_the_limit_without_a_newline_is_counted_in_bytes() {
        // 100000 two-byte characters are 200000 bytes: under the limit, so the client waits...
        FakeEngine.respond = () => ({ chunks: ["\u00e9".repeat(100000), "\u00e9".repeat(40000)] });
        const client = make();
        client.timeoutMs = 5000;
        verify(client.request("finish", P.finish()));
        // ...and the next 40000 take it to 280000, over it, long before any newline or deadline.
        tryCompare(replies, "count", 1, 2000);
        compare(result(0).error, "invalid-reply");
    }

    function test_a_long_reply_without_a_newline_that_stays_under_the_limit_waits() {
        FakeEngine.respond = () => "a".repeat(P.MAX_REPLY_BYTES);
        const client = make();
        client.timeoutMs = 150;
        verify(client.request("finish", P.finish()));
        tryCompare(replies, "count", 1, 2000);
        compare(result(0).error, "timeout", "only the deadline ends it");
    }

    // -- One request at a time --

    function test_a_second_call_while_busy_is_refused_not_queued() {
        FakeEngine.respond = () => null;
        const client = make();
        client.timeoutMs = 150;
        verify(client.request("status", P.status()));
        verify(!client.request("finish", P.finish()), "refused");
        verify(!client.request("status", P.status()), "refused again");
        tryVerify(() => FakeEngine.requests.length === 1);
        wait(30);
        compare(FakeEngine.requests, [P.status()], "the refused ones never went out");
        compare(FakeEngine.connections, 1);
        compare(replies.count, 0);
        tryCompare(replies, "count", 1);
        compare(replies.count, 1, "only the first request answers");
        compare(opOf(0), "status");
        verify(client.request("finish", P.finish()), "free again once it has answered");
    }

    function test_a_new_request_may_start_from_the_reply_handler() {
        let first = true;
        FakeEngine.respond = () => {
            const reply = first ? engineSays("busy") : '{"ok":true}\n';
            first = false;
            return reply;
        };
        const client = make();
        let accepted = null;
        client.replied.connect((op, answer) => {
            if (answer.error === "busy") accepted = client.request("finish", P.finish());
        });
        verify(client.request("finish", P.finish()));
        tryCompare(replies, "count", 2);
        compare(accepted, true);
        compare(result(0).error, "busy");
        compare(result(1).ok, true);
        compare(FakeEngine.connections, 2);
    }

    function test_every_request_has_its_own_socket_that_is_gone_after_the_reply() {
        const client = make();
        for (let i = 0; i < 3; i++) {
            verify(client.request("finish", P.finish()));
            tryCompare(replies, "count", i + 1);
        }
        compare(FakeEngine.connections, 3);
        tryCompare(FakeEngine, "live", 0);
    }

    function test_a_socket_does_not_outlive_a_timeout() {
        FakeEngine.respond = () => null;
        const client = make();
        client.timeoutMs = 40;
        verify(client.request("finish", P.finish()));
        tryCompare(replies, "count", 1);
        tryCompare(FakeEngine, "live", 0);
    }

    // -- What the client will not start --

    function test_it_never_defaults_or_computes_a_path() {
        const client = make("");
        verify(!client.request("status", P.status()));
        compare(FakeEngine.connections, 0);
        compare(client.socketPath, "");
        verify(!client.busy);
    }

    function test_a_path_that_is_not_plain_and_absolute_is_refused() {
        const client = make();
        for (const path of ["wizard.sock", "./wizard.sock", "run/x.sock", "/run/../x.sock", "/run//x.sock",
            "/run/x.sock/", "/"]) {
            client.socketPath = path;
            verify(!client.request("status", P.status()), path);
        }
        compare(FakeEngine.connections, 0);
        verify(!client.busy);
    }

    function test_the_path_is_taken_as_given() {
        FakeEngine.listenPath = "/run/other/place.sock";
        const client = make("/run/other/place.sock");
        verify(client.request("finish", P.finish()));
        tryCompare(replies, "count", 1);
        compare(result(0).ok, true);
    }

    function test_a_line_that_is_not_a_built_line_is_refused() {
        const client = make();
        for (const line of ["", '{"op":"status"}', undefined, null, 5])
            verify(!client.request("status", line), String(line));
        compare(FakeEngine.connections, 0);
        compare(replies.count, 0);
    }

    // -- The request is not kept --

    function test_the_pending_request_is_cleared_when_the_line_is_written() {
        const line = P.setPassword("correct horse battery");
        let seenWhileWriting = "unset";
        const client = make();
        FakeEngine.respond = (written) => {
            seenWhileWriting = client._pending;
            return '{"ok":true}\n';
        };
        verify(client.request("set_password", line));
        compare(client._pending, line, "held from the call until the connection is up");
        tryCompare(replies, "count", 1);
        compare(seenWhileWriting, "", "already empty when the line reaches the socket");
        compare(client._pending, "");
        compare(FakeEngine.requests, [line]);
    }

    function test_nothing_of_the_request_stays_after_any_ending() {
        const line = P.setPassword("correct horse battery");
        const client = make();
        const endings = [
            () => '{"ok":true}\n',
            () => engineSays("password-rejected"),
            () => ({ close: true }),
            () => "x".repeat(P.MAX_REPLY_BYTES + 1),
            () => null
        ];
        client.timeoutMs = 50;
        for (const ending of endings) {
            replies.clear();
            FakeEngine.respond = ending;
            verify(client.request("set_password", line));
            tryCompare(replies, "count", 1);
            compare(client._pending, "");
            compare(client._op, "");
            compare(client._want, null);
            for (const key of ["ok", "error", "client"]) {
                const value = result(0)[key];
                verify(value === undefined || typeof value === "boolean" || String(value).indexOf("correct") < 0, key);
            }
        }
        // A refused connection never wrote it, and clears it all the same.
        FakeEngine.listenPath = "/nowhere";
        replies.clear();
        verify(client.request("set_password", line));
        tryCompare(replies, "count", 1);
        compare(client._pending, "");
    }

    function test_a_result_never_carries_the_request() {
        const client = make();
        FakeEngine.respond = () => engineSays("password-rejected");
        verify(client.request("set_password", P.setPassword("correct horse battery")));
        tryCompare(replies, "count", 1);
        verify(JSON.stringify(result(0)).indexOf("correct horse") < 0);
    }

    function readSource(path) {
        const xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl(path), false);
        xhr.send();
        if (!xhr.responseText)
            fail("could not read " + path + " — run through tests/run.sh (QML_XHR_ALLOW_FILE_READ=1)");
        return xhr.responseText;
    }

    function test_a_handler_reads_the_lists_and_objects_of_a_reply_the_way_the_wizard_does() {
        // Qt hands a JS object through a signal as a converted copy: its keys come out sorted and
        // its lists may fail Array.isArray. What the wizard reads from a reply (indexOf on a list,
        // own keys of an object, items by index) must hold in a handler, which is not what a
        // SignalSpy records.
        const lines = [
            ["status", null, '{"ok":true,"phase":"fresh","user":null,"applied":["language","keyboard"],"disk":"needed","prefill":{"hostname":"ada-pc","language":"fr_FR.UTF-8"},"confirm":["language"],"unknown":1}'],
            ["catalog", { kind: "variants", layout: "fr" },
                '{"ok":true,"kind":"variants","layout":"fr","items":[{"name":"French (alt.)","id":"oss"},{"id":"bepo","name":"Bepo"}]}'],
        ];
        for (const [op, want, line] of lines) {
            const client = make();
            let answer = null;
            client.replied.connect((_op, result) => { answer = result; });
            FakeEngine.respond = () => line + "\n";
            replies.clear();
            verify(client.request(op, op === "status" ? P.status() : P.catalogVariants("fr"), want || undefined));
            tryCompare(replies, "count", 1);
            verify(answer !== null && answer.ok === true, op);
            if (op === "status") {
                compare(answer.applied.length, 2);
                compare(answer.applied.indexOf("language"), 0);
                compare(answer.applied.indexOf("keyboard"), 1);
                compare(answer.applied.indexOf("hostname"), -1);
                compare(answer.confirm.indexOf("language"), 0);
                verify(Object.prototype.hasOwnProperty.call(answer.prefill, "hostname"));
                verify(!Object.prototype.hasOwnProperty.call(answer.prefill, "name"));
                compare(answer.prefill.language, "fr_FR.UTF-8");
                compare(answer.disk, "needed");
                compare(answer.user, null);
            } else {
                compare(answer.items.length, 2);
                compare(answer.items[0].id, "oss");
                compare(answer.items[1].name, "Bepo");
            }
        }
    }

    function test_no_consumer_of_a_reply_depends_on_what_a_signal_does_to_it() {
        // The files that read a reply after the signal use neither Array.isArray nor the order of an
        // object's keys; WizardProtocol.mjs, which checks the parsed line before the signal, may.
        for (const file of ["WizardFlow.qml", "WizardSteps.mjs", "WizardLists.mjs", "WizardLayout.mjs",
                            "WizardAccount.qml", "WizardPassphrase.qml"]) {
            const text = readSource("../modules/greeter/wizard/" + file)
                .replace(/\/\*[\s\S]*?\*\//g, "").replace(/^\s*\/\/.*$/gm, "");
            verify(!/Array\.isArray/.test(text), file + " uses Array.isArray on what may be a reply");
        }
    }
}

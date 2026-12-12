import QtQuick
import QtTest
import "../modules/greeter/wizard/WizardProtocol.mjs" as P

/**
 * modules/greeter/wizard/WizardProtocol.mjs: the first-boot wizard's request
 * grammar and the strict reading of the engine's replies, against
 * hyprnux-firstboot's docs/wire-protocol.md. The doc's own example lines
 * come out byte for byte; every value rule is tried at its edges (bytes
 * against characters included); a reply that is not what the protocol
 * allows is the client-side `invalid-reply`.
 */
TestCase {
    name: "WizardProtocol"

    // -- Helpers --

    /** `fn` accepts every `accepted` value and names the broken rule of each `refused` one (code -> values). */
    function check(fn, accepted, refused) {
        for (const value of accepted) compare(fn(value), null, "accepted: " + JSON.stringify(value));
        for (const code of Object.keys(refused)) {
            for (const value of refused[code]) compare(fn(value), code, "refused: " + JSON.stringify(value));
        }
    }

    function invalid(result, message) {
        compare(JSON.stringify(result), JSON.stringify({ ok: false, error: "invalid-reply", client: true }), message);
    }

    function reply(object, op, want) {
        return P.parseReply(JSON.stringify(object), op, want);
    }

    function statusReply(extra) {
        return Object.assign({ ok: true, phase: "fresh", user: null, applied: [] }, extra || {});
    }

    function readSource(name) {
        const xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl("../modules/greeter/wizard/" + name), false);
        xhr.send();
        if (!xhr.responseText) fail("could not read " + name + " (run through tests/run.sh)");
        return xhr.responseText;
    }

    // -- Requests: the doc's examples, byte for byte --

    function test_every_example_line_of_the_doc_comes_out_exactly() {
        compare(P.status(), '{"op":"status"}\n');
        compare(P.catalog("zones"), '{"op":"catalog","kind":"zones"}\n');
        compare(P.catalogVariants("fr"), '{"op":"catalog","kind":"variants","layout":"fr"}\n');
        compare(P.applyLanguage("fr_FR.UTF-8"), '{"op":"apply","step":"language","value":"fr_FR.UTF-8"}\n');
        compare(P.applyKeyboard("fr", "oss"), '{"op":"apply","step":"keyboard","layout":"fr","variant":"oss"}\n');
        compare(P.applyTimezone("Europe/Paris"), '{"op":"apply","step":"timezone","value":"Europe/Paris"}\n');
        compare(P.applyHostname("ws001"), '{"op":"apply","step":"hostname","value":"ws001"}\n');
        compare(P.changePassphrase("correct horse battery"),
                '{"op":"change_passphrase","new":"correct horse battery"}\n');
        compare(P.changePassphrase("correct horse battery", "the old one"),
                '{"op":"change_passphrase","old":"the old one","new":"correct horse battery"}\n');
        compare(P.createAccount("ada", "Ada Admin"), '{"op":"create_account","name":"ada","full_name":"Ada Admin"}\n');
        compare(P.setPassword("correct horse battery"), '{"op":"set_password","password":"correct horse battery"}\n');
        compare(P.finish(), '{"op":"finish"}\n');
    }

    function test_the_other_catalog_kinds() {
        compare(P.catalog("languages"), '{"op":"catalog","kind":"languages"}\n');
        compare(P.catalog("layouts"), '{"op":"catalog","kind":"layouts"}\n');
    }

    function test_variants_have_their_own_builder() {
        compare(P.catalog("variants"), null);
        compare(P.catalog("bogus"), null);
        compare(P.catalog(""), null);
        compare(P.catalog(undefined), null);
        compare(P.catalog(7), null);
        compare(P.catalogVariants("FR"), null);
        compare(P.catalogVariants(""), null);
        compare(P.catalogVariants(undefined), null);
    }

    function test_the_variant_key_is_left_out_when_there_is_none() {
        const bare = '{"op":"apply","step":"keyboard","layout":"fr"}\n';
        compare(P.applyKeyboard("fr"), bare);
        compare(P.applyKeyboard("fr", undefined), bare);
        compare(P.applyKeyboard("fr", null), bare);
        compare(P.applyKeyboard("fr", ""), bare);
        compare(P.applyKeyboard("fr", "bad variant"), null);
        compare(P.applyKeyboard("FR", "oss"), null);
        compare(P.applyKeyboard("", "oss"), null);
    }

    function test_the_old_passphrase_key_is_left_out_when_absent() {
        const bare = '{"op":"change_passphrase","new":"correct horse battery"}\n';
        compare(P.changePassphrase("correct horse battery", undefined), bare);
        compare(P.changePassphrase("correct horse battery", null), bare);
        compare(P.changePassphrase("correct horse battery", ""), null, "an empty old passphrase is not one");
        compare(P.changePassphrase("short", "old"), null);
        compare(P.changePassphrase("correct horse battery", "a\u0000b"), null);
    }

    function test_the_full_name_key_is_always_there() {
        compare(P.createAccount("ada", ""), '{"op":"create_account","name":"ada","full_name":""}\n');
        compare(P.createAccount("ada", undefined), null);
        compare(P.createAccount("ada", null), null);
        compare(P.createAccount("root", "Root"), null);
        compare(P.createAccount("ada", "A:da"), null);
    }

    function test_a_value_that_breaks_its_rule_makes_no_line() {
        compare(P.applyLanguage("C.UTF-8"), null);
        compare(P.applyLanguage(undefined), null);
        compare(P.applyTimezone("../etc"), null);
        compare(P.applyHostname("WS"), null);
        compare(P.setPassword("short"), null);
        compare(P.setPassword(12345678), null);
    }

    function test_a_line_is_one_flat_object_of_strings_ending_in_one_newline() {
        const lines = [P.status(), P.applyKeyboard("fr", "oss"), P.createAccount("ada", ""), P.setPassword("12345678")];
        for (const line of lines) {
            verify(line.endsWith("\n") && line.indexOf("\n") === line.length - 1, line);
            const object = JSON.parse(line);
            for (const key of Object.keys(object)) compare(typeof object[key], "string", line);
        }
    }

    function test_values_are_escaped_and_sent_as_typed() {
        const wide = "\ud83d\ude00";
        compare(P.setPassword('pa"ss\\wo\nrd\ttab'), '{"op":"set_password","password":"pa\\"ss\\\\wo\\nrd\\ttab"}\n');
        compare(P.setPassword("\u00e9t\u00e9 \u00e9t\u00e9!"),
            '{"op":"set_password","password":"\u00e9t\u00e9 \u00e9t\u00e9!"}\n');
        compare(P.setPassword(wide.repeat(8)),
                '{"op":"set_password","password":"' + "\ud83d\ude00".repeat(8) + '"}\n');
        // No trimming: the spaces go out.
        compare(P.setPassword("  abcd  "), '{"op":"set_password","password":"  abcd  "}\n');
        compare(P.setPassword("        "), '{"op":"set_password","password":"        "}\n');
        compare(P.setPassword("a/b\u007fcdefg"), '{"op":"set_password","password":"a/b\u007fcdefg"}\n');
    }

    function test_the_request_line_stays_within_4096_bytes() {
        const noise = "\u0001".repeat(511); // 6 bytes each once escaped
        compare(P.changePassphrase("a".repeat(511), "b".repeat(511)).length,
                '{"op":"change_passphrase","old":"","new":""}\n'.length + 1022);
        verify(P.changePassphrase("abcdefgh", noise) !== null, "3066 bytes of escapes and a short key fit");
        compare(P.changePassphrase(noise.slice(0, 400) + "abcdefgh", noise), null, "too many bytes once escaped");
        compare(P.setPassword("\u0001".repeat(511)).length, '{"op":"set_password","password":""}\n'.length + 3066);
    }

    // -- Value rules --

    function test_name() {
        check(P.checkName, ["a", "_", "ada", "a-b", "a1", "_a", "user_name-1", "a".repeat(31), "a".repeat(32),
                            "systemd", "hyprnu"], {
            "empty": [""],
            "too-long": ["a".repeat(33)],
            "bad-char": ["1abc", "-abc", "Abc", "abC", "a b", "a.b", "a$", "\u00e9", "a\n"],
            "not-utf8": ["\ud800"],
            "bad-type": [undefined, 5, null]
        });
    }

    function test_the_reserved_names_are_the_engines() {
        compare(P.RESERVED_NAMES.slice(), ["root", "nobody", "nogroup", "daemon", "bin", "sys", "sync", "games", "man",
            "lp", "mail", "news", "uucp", "proxy", "backup", "adm", "wheel", "sudo", "users", "dbus", "polkitd",
                "greeter"]);
        compare(P.RESERVED_PREFIXES.slice(), ["systemd-", "hyprnux"]);
        for (const name of P.RESERVED_NAMES) compare(P.checkName(name), "reserved", name);
        for (const name of ["systemd-foo", "systemd-", "hyprnux", "hyprnux-x", "hyprnuxer"])
            compare(P.checkName(name), "reserved", name);
        // The shape is checked before the list, as the engine does.
        compare(P.checkName("Root"), "bad-char");
    }

    function test_full_name() {
        const wide = "\ud83d\ude00";
        check(P.checkFullName, ["", "Ada Admin", "A", "Jos\u00e9 Mar\u00eda", "a".repeat(64), wide.repeat(64),
                                "\u00e9".repeat(64), "A \u2013 B", "O'Neil"], {
            "too-long": ["a".repeat(65), wide.repeat(65)],
            "bad-char": ["A:da", "A,da", "A=da", "Ada\u0007", "A\tda", "A\nda", "A\u007fda", "A\u0085da", "A\u202eda",
                         "A\u061cda", "A\u200eda", "A\u200fda", "A\u2066da", "A\u2069da"],
            "leading-or-trailing-space": [" Ada", "Ada ", "\u00a0Ada", "Ada\u3000", " "],
            "not-utf8": ["\ud800"],
            "bad-type": [undefined]
        });
        // The bidirectional controls end at U+2069; U+206A (a deprecated format character) is not one of them.
        compare(P.checkFullName("A\u206ada"), null);
    }

    function test_hostname() {
        check(P.checkHostname, ["ws001", "a", "a-b", "0", "a".repeat(63), "my-laptop-2"], {
            "empty": [""],
            "too-long": ["a".repeat(64), "\u00e9".repeat(32)],
            "bad-shape": ["-a", "a-", "-"],
            "bad-char": ["A", "WS001", "a.b", "a_b", "a b", "\u00e9"],
            "bad-type": [undefined]
        });
    }

    function test_language() {
        const long33 = "ab_CD@" + "a".repeat(21) + ".UTF-8";
        const long32 = "ab_CD@" + "a".repeat(20) + ".UTF-8";
        compare(long33.length, 33);
        check(P.checkLanguage, ["fr_FR.UTF-8", "en_US.UTF-8", "fr.UTF-8", "fil_PH.UTF-8", "sr_RS@latin.UTF-8",
                                "ca_ES@valencia.UTF-8", long32], {
            "empty": [""],
            "too-long": [long33],
            "reserved": ["C.UTF-8"],
            "bad-shape": ["fr_FR", "fr_FR.utf8", "fr_FR.UTF8", "FR_fr.UTF-8", "f.UTF-8", "frxx.UTF-8", "fr_F.UTF-8",
                          "fr_FRA.UTF-8", "fr_FR@.UTF-8", "fr_FR@Latin.UTF-8", "fr_FR@a1.UTF-8", "fr_FR.UTF-8\n",
                          "c.UTF-8", " fr_FR.UTF-8"],
            "bad-type": [undefined]
        });
    }

    function test_timezone() {
        check(P.checkTimezone, ["Europe/Paris", "UTC", "America/Argentina/Buenos_Aires", "Etc/GMT+5", "Etc/GMT-14",
                                "a".repeat(64), "a/b/c"], {
            "empty": [""],
            "too-long": ["a".repeat(65)],
            "bad-shape": ["a/b/c/d", "a//b", "/a", "a/", "../x", "a/..", ".", "-a", "a/-b"],
            "bad-char": ["Europe/Pa ris", "Europe/Par\u00efs", "a.b", "Europe/Paris\n"],
            "bad-type": [undefined]
        });
    }

    function test_layout_and_variant() {
        check(P.checkLayout, ["fr", "us", "a_b1", "0", "a".repeat(32)], {
            "empty": [""],
            "too-long": ["a".repeat(33)],
            "bad-char": ["FR", "a-b", "fr ", "f\u00e9"],
            "bad-type": [undefined]
        });
        check(P.checkVariant, ["oss", "dvorak-alt-intl", "mac", "Ab_1", "a".repeat(32)], {
            "empty": [""],
            "too-long": ["a".repeat(33)],
            "bad-char": ["a b", "\u00e9", "a.b"],
            "bad-type": [undefined]
        });
    }

    function test_a_new_password_counts_characters_and_bytes() {
        const wide = "\ud83d\ude00";
        const bytes511 = "\u00e9".repeat(255) + "a";
        const bytes512 = "\u00e9".repeat(256);
        compare(bytes511.length, 256);
        check(P.checkPassword, ["12345678", "\u00e9".repeat(8), wide.repeat(8), "        ", "  abcd  ", "a".repeat(511),
                                bytes511, wide.repeat(127) + "abc"], {
            "too-short": ["1234567", "", "\u00e9".repeat(7), wide.repeat(7)],
            "too-long": ["a".repeat(512), bytes512, wide.repeat(128)],
            "has-nul": ["abcdefg\u0000", "\u0000".repeat(8)],
            "not-utf8": ["\ud800abcdefgh", "abcdefgh\udc00"],
            "bad-type": [undefined, 12345678]
        });
    }

    function test_eight_bytes_are_not_eight_characters() {
        // 4 characters, 8 bytes: long enough in bytes, too short in characters.
        compare(P.checkPassword("\u00e9\u00e9\u00e9\u00e9"), "too-short");
        compare(P.checkPassword("\u00e9".repeat(8)), null);
        compare(P.setPassword("\u00e9\u00e9\u00e9\u00e9"), null);
    }

    function test_the_old_passphrase_is_one_to_511_bytes() {
        check(P.checkOldKey, ["a", "old one", "a".repeat(511), "\u00e9".repeat(255)], {
            "empty": [""],
            "too-long": ["a".repeat(512), "\u00e9".repeat(256)],
            "has-nul": ["a\u0000"],
            "not-utf8": ["\ud800"],
            "bad-type": [undefined]
        });
    }

    function test_a_failed_check_never_says_what_the_value_was() {
        const codes = ["empty", "too-long", "too-short", "bad-char", "bad-shape", "reserved",
            "leading-or-trailing-space",
                       "has-nul", "not-utf8", "bad-type"];
        const secret = "hunter2\u0000";
        for (const check of [P.checkPassword, P.checkOldKey, P.checkName, P.checkFullName, P.checkHostname,
                             P.checkLanguage, P.checkTimezone, P.checkLayout, P.checkVariant]) {
            const code = check(secret);
            verify(codes.indexOf(code) >= 0, String(code));
        }
    }

    function test_the_engine_socket_path() {
        for (const ok of ["/run/hyprnux-firstboot/wizard.sock", "/a", "/tmp/x/y.sock", "/" + "a".repeat(106)])
            verify(P.isSocketPath(ok), ok);
        for (const bad of ["", "/", "wizard.sock", "./wizard.sock", "run/x", "/run/../x", "/run/./x", "/run//x",
            "/run/x/", "/..",
                           "/run/x\n", "/run/\u0000x", "/" + "a".repeat(107), "/run/\ud800", 5, null, undefined])
            verify(!P.isSocketPath(bad), String(bad));
    }

    // -- Replies --

    function test_a_plain_success() {
        for (const op of ["apply", "change_passphrase", "create_account", "set_password", "finish"])
            compare(JSON.stringify(P.parseReply('{"ok":true}', op)), '{"ok":true}', op);
    }

    function test_every_engine_code_comes_through() {
        for (const code of ["already-configured", "busy", "wrong-state", "invalid-request", "invalid-value", "internal",
                            "name-taken", "password-rejected", "wrong-passphrase", "no-keyslot"])
            compare(JSON.stringify(P.parseReply('{"ok":false,"error":"' + code + '"}', "apply")),
                    JSON.stringify({ ok: false, error: code, client: false }), code);
    }

    function test_an_unknown_code_reads_as_internal() {
        for (const code of ["bogus", "", "INTERNAL", "invalid-reply", "timeout", "name_taken", "toString", "__proto__"])
            compare(JSON.stringify(P.parseReply(JSON.stringify({ ok: false, error: code }), "apply")),
                    JSON.stringify({ ok: false, error: "internal", client: false }), code);
    }

    function test_unknown_reply_keys_are_ignored() {
        compare(JSON.stringify(P.parseReply('{"ok":true,"later":[1,2],"x":{"y":1}}', "finish")), '{"ok":true}');
        compare(JSON.stringify(P.parseReply('{"ok":false,"error":"busy","detail":"another client"}', "status")),
                JSON.stringify({ ok: false, error: "busy", client: false }));
        const seen = reply(statusReply({ extra: 1, more: { a: 1 } }), "status");
        compare(seen.phase, "fresh");
        verify(!("extra" in seen));
    }

    function test_a_reply_that_is_not_one_json_object_with_a_boolean_ok_is_invalid() {
        const lines = ["", " ", "not json", "{", "{\"ok\":true", "[]", "[{\"ok\":true}]", "null", "true", "1", "\"ok\"",
                       "{}", "{\"ok\":\"true\"}", "{\"ok\":1}", "{\"ok\":null}", "{\"error\":\"busy\"}",
                       "{\"ok\":true}{\"ok\":true}", "{\"ok\":true} x", "{'ok':true}", "{\"ok\":true,}"];
        for (const line of lines) invalid(P.parseReply(line, "finish"), JSON.stringify(line));
        invalid(P.parseReply(undefined, "finish"));
        invalid(P.parseReply(null, "finish"));
        invalid(P.parseReply(7, "finish"));
    }

    function test_an_error_reply_needs_a_string_error() {
        for (const line of ['{"ok":false}', '{"ok":false,"error":5}', '{"ok":false,"error":null}',
            '{"ok":false,"error":["busy"]}',
                            '{"ok":false,"error":{"code":"busy"}}'])
            invalid(P.parseReply(line, "apply"), line);
    }

    function test_an_unknown_operation_is_invalid() {
        invalid(P.parseReply('{"ok":true}', "bogus"));
        invalid(P.parseReply('{"ok":true}', undefined));
        invalid(P.parseReply('{"ok":true}', "__proto__"));
    }

    function test_a_reply_line_of_256_kib_passes_and_one_byte_more_does_not() {
        const head = '{"ok":true,"pad":"';
        const tail = '"}';
        const fill = P.MAX_REPLY_BYTES - head.length - tail.length;
        compare(JSON.stringify(P.parseReply(head + "a".repeat(fill) + tail, "finish")), '{"ok":true}');
        invalid(P.parseReply(head + "a".repeat(fill + 1) + tail, "finish"));
        invalid(P.parseReply("x".repeat(P.MAX_REPLY_BYTES + 1), "finish"));
    }

    function test_the_limit_counts_utf8_bytes_not_characters() {
        const head = '{"ok":true,"pad":"';
        const tail = '"}';
        // 140000 characters are under the limit as UTF-16 units and over it as bytes.
        const wide = head + "\u00e9".repeat(140000) + tail;
        verify(wide.length < P.MAX_REPLY_BYTES);
        invalid(P.parseReply(wide, "finish"));
        verify(P.parseReply(head + "\u00e9".repeat(100000) + tail, "finish").ok);
    }

    function test_a_status_without_extras() {
        const result = P.parseReply('{"ok":true,"phase":"fresh","user":null,"applied":["language","keyboard"]}',
            "status");
        compare(JSON.stringify(result), JSON.stringify({ ok: true, phase: "fresh", user: null, applied: ["language",
            "keyboard"],
                                                         disk: null, prefill: {}, confirm: [] }));
    }

    function test_the_docs_status_with_a_prefill() {
        const line = '{"ok":true,"phase":"fresh","user":null,"applied":[],\n "disk":"needed",\n "prefill":'
            + '{"language":"fr_FR.UTF-8","keyboard":"fr","timezone":"Europe/Paris",\n "hostname":"ws001","name":"ada",'
            + '"full_name":"Ada Admin"},\n "confirm":["timezone"]}';
        const result = P.parseReply(line.replace(/\n/g, " "), "status");
        compare(JSON.stringify(result), JSON.stringify({
            ok: true, phase: "fresh", user: null, applied: [], disk: "needed",
            prefill: { language: "fr_FR.UTF-8", keyboard: "fr", timezone: "Europe/Paris", hostname: "ws001",
                name: "ada",
                       full_name: "Ada Admin" },
            confirm: ["timezone"]
        }));
    }

    function test_status_phases() {
        const pending = reply(statusReply({ phase: "pending-password", user: "ada", applied: ["language"] }), "status");
        compare(pending.phase, "pending-password");
        compare(pending.user, "ada");
        const ready = reply(statusReply({ phase: "account-ready", user: "ada", applied: P.STEPS.slice() }), "status");
        compare(ready.phase, "account-ready");
        compare(ready.applied, P.STEPS.slice());
        for (const phase of ["done", "", "Fresh", "pending", undefined, null,
            1]) invalid(reply(statusReply({ phase: phase }), "status"), String(phase));
    }

    function test_the_user_follows_the_phase_and_is_a_valid_name() {
        invalid(reply(statusReply({ user: "ada" }), "status"), "fresh with a user");
        invalid(reply(statusReply({ phase: "pending-password", user: null }), "status"), "pending with no user");
        invalid(reply(statusReply({ phase: "account-ready", user: null }), "status"), "ready with no user");
        for (const user of ["Root", "root", "", "a b", 5, "a".repeat(33), "hyprnux-x"])
            invalid(reply(statusReply({ phase: "pending-password", user: user }), "status"), JSON.stringify(user));
        const noKey = { ok: true, phase: "fresh", applied: [] };
        invalid(reply(noKey, "status"), "no user key");
    }

    function test_applied_is_a_set_of_the_five_steps() {
        for (const applied of [["account"], ["language", "language"], "language", null, undefined, [1], [["language"]],
                               ["language", "keyboard", "timezone", "hostname", "passphrase", "language"],
                                   ["Language"]])
            invalid(reply(statusReply({ applied: applied }), "status"), JSON.stringify(applied));
        compare(reply(statusReply({ applied: ["passphrase", "language"] }), "status").applied, ["passphrase",
            "language"]);
    }

    function test_disk_is_needed_or_not_needed_when_present() {
        compare(reply(statusReply({ disk: "needed" }), "status").disk, "needed");
        compare(reply(statusReply({ disk: "not-needed" }), "status").disk, "not-needed");
        compare(reply(statusReply(), "status").disk, null);
        for (const disk of ["maybe", "", null, true, 1, ["needed"]]) invalid(reply(statusReply({ disk: disk }),
            "status"), JSON.stringify(disk));
    }

    function test_every_prefill_value_passes_its_rule() {
        const good = { language: "fr_FR.UTF-8", keyboard: "fr", timezone: "Europe/Paris", hostname: "ws001",
            name: "ada", full_name: "" };
        compare(reply(statusReply({ prefill: good }), "status").prefill, good);
        compare(reply(statusReply({ prefill: {} }), "status").prefill, {});
        const bad = { language: "C.UTF-8", keyboard: "FR", timezone: "../x", hostname: "WS", name: "root",
            full_name: "A:B" };
        for (const key of Object.keys(bad)) {
            const prefill = {};
            prefill[key] = bad[key];
            invalid(reply(statusReply({ prefill: prefill }), "status"), key);
            const typed = {};
            typed[key] = 5;
            invalid(reply(statusReply({ prefill: typed }), "status"), key + " number");
        }
        for (const prefill of [null, "x", ["language"], 5]) invalid(reply(statusReply({ prefill: prefill }), "status"),
            JSON.stringify(prefill));
    }

    function test_a_prefill_key_outside_the_six_is_ignored() {
        compare(reply(statusReply({ prefill: { language: "fr_FR.UTF-8", variant: "oss" } }), "status").prefill,
            { language: "fr_FR.UTF-8" });
        compare(reply(statusReply({ prefill: { passphrase: 5 } }), "status").prefill, {});
        const parsed = P.parseReply('{"ok":true,"phase":"fresh","user":null,"applied":[],"prefill":{"__proto__":"x"}}',
            "status");
        verify(parsed.ok);
        verify(!Object.prototype.hasOwnProperty.call(parsed.prefill, "__proto__"));
        compare(Object.keys(parsed.prefill).length, 0);
        // `confirm` still names known settings only.
        invalid(reply(statusReply({ prefill: { variant: "oss" }, confirm: ["variant"] }), "status"));
    }

    function test_confirm_names_prefilled_settings_only() {
        const prefill = { language: "fr_FR.UTF-8", timezone: "Europe/Paris", name: "ada" };
        compare(reply(statusReply({ prefill: prefill, confirm: ["language", "timezone"] }), "status").confirm,
            ["language", "timezone"]);
        compare(reply(statusReply({ prefill: prefill, confirm: [] }), "status").confirm, []);
        invalid(reply(statusReply({ prefill: prefill, confirm: ["hostname"] }), "status"), "not in prefill");
        invalid(reply(statusReply({ prefill: prefill, confirm: ["name"] }), "status"), "name is not a question");
        invalid(reply(statusReply({ prefill: prefill, confirm: ["full_name"] }), "status"), "full_name");
        invalid(reply(statusReply({ prefill: prefill, confirm: ["language", "language"] }), "status"), "duplicate");
        invalid(reply(statusReply({ prefill: prefill, confirm: "language" }), "status"), "not a list");
        invalid(reply(statusReply({ prefill: prefill, confirm: null }), "status"), "null");
        invalid(reply(statusReply({ confirm: ["language"] }), "status"), "no prefill at all");
    }

    function test_an_error_reply_to_status_is_an_error_not_a_status() {
        compare(JSON.stringify(P.parseReply('{"ok":false,"error":"already-configured"}', "status")),
                JSON.stringify({ ok: false, error: "already-configured", client: false }));
    }

    // -- Catalogs --

    function items(ids, named) {
        return ids.map((id) => named ? { id: id, name: "Name of " + id } : { id: id });
    }

    function test_the_docs_catalog_lines() {
        const zones = '{"ok":true,"kind":"zones","items":[{"id":"Africa/Abidjan","utc_offset":0,"country":"CI"},'
            + '{"id":"Europe/Paris","utc_offset":3600,"country":"FR"}]}';
        const layouts = '{"ok":true,"kind":"layouts","items":[{"id":"fr","name":"French"}]}';
        const variants = '{"ok":true,"kind":"variants","layout":"fr","items":[{"id":"oss","name":"French (alt.)"}]}';
        compare(P.parseReply(zones, "catalog", { kind: "zones" }),
                { ok: true, kind: "zones", items: [{ id: "Africa/Abidjan", utc_offset: 0, country: "CI" },
                    { id: "Europe/Paris", utc_offset: 3600, country: "FR" }] });
        compare(P.parseReply(layouts, "catalog", { kind: "layouts" }),
                { ok: true, kind: "layouts", items: [{ id: "fr", name: "French" }] });
        compare(P.parseReply(variants, "catalog", { kind: "variants", layout: "fr" }),
                { ok: true, kind: "variants", layout: "fr", items: [{ id: "oss", name: "French (alt.)" }] });
    }

    function test_languages_and_zones_carry_ids_only() {
        const withNames = { ok: true, kind: "languages", items: [{ id: "fr_FR.UTF-8", name: "French" },
            { id: "en_US.UTF-8" }] };
        compare(reply(withNames, "catalog", { kind: "languages" }).items, [{ id: "fr_FR.UTF-8" },
            { id: "en_US.UTF-8" }]);
        compare(reply({ ok: true, kind: "languages", items: [] }, "catalog", { kind: "languages" }).items, []);
    }

    function test_a_zone_carries_its_offset_when_it_is_a_whole_number_of_seconds_within_a_day() {
        const zones = (offsets) => ({ ok: true, kind: "zones", items: offsets.map((offset, i) => offset === undefined
            ? { id: "Etc/Zone" + i } : { id: "Etc/Zone" + i, utc_offset: offset }) });
        compare(P.MAX_UTC_OFFSET, 89999);
        compare(reply(zones([3600, undefined, -12600, 0, 89999, -89999]), "catalog", { kind: "zones" }).items, [
            { id: "Etc/Zone0", utc_offset: 3600 }, { id: "Etc/Zone1" }, { id: "Etc/Zone2", utc_offset: -12600 },
            { id: "Etc/Zone3", utc_offset: 0 }, { id: "Etc/Zone4", utc_offset: 89999 },
            { id: "Etc/Zone5", utc_offset: -89999 }]);
        // One offset that is not one refuses the whole list, as a bad id does.
        for (const bad of ["3600", 1.5, null, true, 90000, -90000, 1e300, [3600], { s: 3600 }])
            invalid(reply(zones([3600, bad]), "catalog", { kind: "zones" }), "offset " + JSON.stringify(bad));
    }

    function test_a_zone_carries_its_country_when_it_is_two_capital_letters() {
        const zones = (countries) => ({ ok: true, kind: "zones", items: countries.map((country, i) =>
            country === undefined ? { id: "Etc/Zone" + i } : { id: "Etc/Zone" + i, country: country }) });
        compare(reply(zones(["FR", undefined, "US"]), "catalog", { kind: "zones" }).items, [
            { id: "Etc/Zone0", country: "FR" }, { id: "Etc/Zone1" }, { id: "Etc/Zone2", country: "US" }]);
        compare(reply({ ok: true, kind: "zones", items: [{ id: "Europe/Paris", utc_offset: 3600, country: "FR" }] },
            "catalog", { kind: "zones" }).items, [{ id: "Europe/Paris", utc_offset: 3600, country: "FR" }]);
        // One country that is not one refuses the whole list, as a bad offset does.
        for (const bad of ["fr", "FRA", "F", "", "F1", null, 33, true, ["FR"], { c: "FR" }])
            invalid(reply(zones(["FR", bad]), "catalog", { kind: "zones" }), "country " + JSON.stringify(bad));
    }

    function test_only_zones_carry_a_country() {
        const languages = { ok: true, kind: "languages", items: [{ id: "fr_FR.UTF-8", country: "FR" }] };
        compare(reply(languages, "catalog", { kind: "languages" }).items, [{ id: "fr_FR.UTF-8" }]);
        const layouts = { ok: true, kind: "layouts", items: [{ id: "fr", name: "French", country: "x" }] };
        compare(reply(layouts, "catalog", { kind: "layouts" }).items, [{ id: "fr", name: "French" }]);
    }

    function test_only_zones_carry_an_offset() {
        const languages = { ok: true, kind: "languages", items: [{ id: "fr_FR.UTF-8", utc_offset: 3600 }] };
        compare(reply(languages, "catalog", { kind: "languages" }).items, [{ id: "fr_FR.UTF-8" }]);
        const layouts = { ok: true, kind: "layouts", items: [{ id: "fr", name: "French", utc_offset: "x" }] };
        compare(reply(layouts, "catalog", { kind: "layouts" }).items, [{ id: "fr", name: "French" }]);
    }

    function test_the_reply_must_answer_the_list_that_was_asked() {
        const zones = { ok: true, kind: "zones", items: items(["UTC"]) };
        verify(reply(zones, "catalog", { kind: "zones" }).ok);
        invalid(reply(zones, "catalog", { kind: "languages" }), "kind mismatch");
        invalid(reply(zones, "catalog", { kind: "layouts" }), "kind mismatch");
        invalid(reply(zones, "catalog"), "nothing asked");
        invalid(reply(zones, "catalog", null), "nothing asked");
        invalid(reply(zones, "catalog", { kind: "bogus" }), "unknown kind");
        invalid(reply(zones, "catalog", { kind: "__proto__" }), "unknown kind");
        invalid(reply({ ok: true, items: items(["UTC"]) }, "catalog", { kind: "zones" }), "no kind");
        const variants = { ok: true, kind: "variants", layout: "fr", items: items(["oss"], true) };
        verify(reply(variants, "catalog", { kind: "variants", layout: "fr" }).ok);
        invalid(reply(variants, "catalog", { kind: "variants", layout: "us" }), "other layout");
        invalid(reply(variants, "catalog", { kind: "variants" }), "no layout asked");
        invalid(reply({ ok: true, kind: "variants", items: items(["oss"], true) }, "catalog", { kind: "variants",
            layout: "fr" }),
                "no layout in the reply");
        invalid(reply(variants, "catalog", { kind: "layouts" }), "variants for layouts");
    }

    function test_every_item_id_passes_its_own_rule() {
        const cases = [
            ["languages", ["C.UTF-8"], false], ["languages", ["fr_FR"], false], ["languages", ["fr_FR.UTF-8", "bad"],
                false],
            ["zones", ["Not Valid"], false], ["zones", ["a/b/c/d"], false], ["zones", ["../x"], false],
            ["layouts", ["FR"], true], ["layouts", ["a-b"], true],
            ["variants", ["a b"], true], ["variants", [""], true]
        ];
        for (const [kind, ids, named] of cases) {
            const body = { ok: true, kind: kind, items: items(ids, named) };
            const want = { kind: kind };
            if (kind === "variants") {
                body.layout = "fr";
                want.layout = "fr";
            }
            invalid(reply(body, "catalog", want), kind + " " + JSON.stringify(ids));
        }
    }

    function test_items_are_objects_with_a_string_id() {
        for (const item of [null, "UTC", 5, [], {}, { id: 5 }, { id: null }, { name: "UTC" }, [{ id: "UTC" }]])
            invalid(reply({ ok: true, kind: "zones", items: [item] }, "catalog", { kind: "zones" }),
                JSON.stringify(item));
        for (const list of [null, "UTC", {}, 5, undefined])
            invalid(reply({ ok: true, kind: "zones", items: list }, "catalog", { kind: "zones" }),
                JSON.stringify(list));
    }

    function test_layouts_and_variants_need_a_description() {
        for (const name of [undefined, null, 5, "", "a\nb", "a\u0007b", "a\u007fb", "a\u0085b", "x".repeat(257), {}]) {
            const item = { id: "fr" };
            if (name !== undefined) item.name = name;
            invalid(reply({ ok: true, kind: "layouts", items: [item] }, "catalog", { kind: "layouts" }),
                JSON.stringify(name));
        }
        const fine = ["French", "x".repeat(256), "\u010ce\u0161tina", "English (US, Dvorak\u2019s)",
            "\ud83d\ude00".repeat(256)];
        for (const name of fine)
            compare(reply({ ok: true, kind: "layouts", items: [{ id: "fr", name: name }] }, "catalog",
                { kind: "layouts" }).items[0].name, name);
    }

    function test_a_catalog_holds_at_most_2048_items() {
        compare(P.MAX_ITEMS, 2048);
        const ids = (n) => Array.from({ length: n }, (_, i) => "Zone/Z" + i);
        compare(reply({ ok: true, kind: "zones", items: items(ids(2048)) }, "catalog", { kind: "zones" }).items.length,
            2048);
        invalid(reply({ ok: true, kind: "zones", items: items(ids(2049)) }, "catalog", { kind: "zones" }),
            "2049 items");
        compare(reply({ ok: true, kind: "zones", items: [] }, "catalog", { kind: "zones" }).items.length, 0);
    }

    function test_an_error_reply_to_a_catalog_is_an_error() {
        compare(JSON.stringify(P.parseReply('{"ok":false,"error":"invalid-value"}', "catalog", { kind: "variants",
            layout: "xx" })),
                JSON.stringify({ ok: false, error: "invalid-value", client: false }));
    }

    // -- Hygiene --

    function test_the_client_side_failures() {
        compare(JSON.stringify(P.failure("timeout")), JSON.stringify({ ok: false, error: "timeout", client: true }));
        compare(P.CLIENT_ERRORS.slice(), ["invalid-reply", "timeout"]);
        for (const code of P.CLIENT_ERRORS) verify(P.ENGINE_ERRORS.indexOf(code) < 0, code);
    }

    function test_measure_counts_utf8_bytes_and_code_points() {
        compare(P.measure(""), { bytes: 0, chars: 0 });
        compare(P.measure("a"), { bytes: 1, chars: 1 });
        compare(P.measure("\u00e9"), { bytes: 2, chars: 1 });
        compare(P.measure("\u20ac"), { bytes: 3, chars: 1 });
        compare(P.measure("\ud83d\ude00"), { bytes: 4, chars: 1 });
        compare(P.measure("a\u00e9\u20ac\ud83d\ude00"), { bytes: 10, chars: 4 });
        compare(P.measure("\ud83d"), null);
        compare(P.measure("\ude00"), null);
        compare(P.measure("\ude00\ud83d"), null);
    }

    // -- Time limits --

    /** The rows of the doc's "Time limits" table: [{ op, step, seconds }] (`apply` rows name their step). */
    function docLimits() {
        const xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl("../../hyprnux-firstboot/docs/wire-protocol.md"), false);
        xhr.send();
        if (!xhr.responseText) fail("could not read the engine's wire-protocol.md (run through tests/run.sh)");
        const doc = xhr.responseText;
        const start = doc.indexOf("### Time limits");
        verify(start >= 0, "the doc has a Time limits section");
        const end = doc.indexOf("\n## ", start);
        const rows = [];
        for (const line of doc.slice(start, end < 0 ? doc.length : end).split("\n")) {
            const m = /^\|\s*`([a-z_]+)`(?: of a `([a-z]+)`)?\s*\|\s*(\d+)\s*\|\s*$/.exec(line);
            if (m) rows.push({ op: m[1], step: m[2], seconds: Number(m[3]) });
        }
        return rows;
    }

    function test_the_time_limits_are_the_engines_in_milliseconds() {
        const rows = docLimits();
        verify(rows.length > 0, "the table was read");
        for (const row of rows) {
            const label = row.op + (row.step ? " of a " + row.step : "");
            const limit = P.timeLimitMs(row.op, row.step);
            verify(limit !== null, "the greeter has no limit for " + label);
            compare(limit, row.seconds * 1000, label);
        }
    }

    function test_status_may_take_100_seconds_because_the_engine_asks_the_disk() {
        // `status` runs the engine's own passphrase test on up to three disks (docs/wire-protocol.md, "Time limits").
        compare(P.TIME_LIMITS.status, 100);
        compare(P.timeLimitMs("status"), 100000);
    }

    function test_every_limit_the_greeter_has_is_a_row_of_the_doc() {
        const rows = docLimits();
        const has = (op, step) => rows.some((row) => row.op === op && row.step === step);
        for (const op of Object.keys(P.TIME_LIMITS)) {
            if (op !== "apply") verify(has(op, undefined), "the doc has no row for " + op);
            else for (const step of Object.keys(P.TIME_LIMITS.apply)) verify(has("apply", step), "apply of a " + step);
        }
    }

    function test_every_operation_has_a_limit_and_every_applied_step_has_one() {
        for (const op of P.OPERATIONS) {
            if (op === "apply") continue;
            verify(P.timeLimitMs(op) > 0, op);
        }
        for (const step of ["language", "keyboard", "timezone", "hostname"])
            verify(P.timeLimitMs("apply", step) > 0, step);
        compare(Object.keys(P.TIME_LIMITS).sort(), P.OPERATIONS.slice().sort());
    }

    function test_an_unknown_operation_or_step_has_no_limit() {
        compare(P.timeLimitMs("nope"), null);
        compare(P.timeLimitMs("apply"), null, "an apply names its step");
        compare(P.timeLimitMs("apply", "passphrase"), null, "the passphrase is its own operation");
        compare(P.timeLimitMs("apply", "toString"), null);
        compare(P.timeLimitMs("toString"), null);
        compare(P.timeLimitMs(undefined), null);
    }

    function test_the_numbers_live_in_that_table_only() {
        // The client, the steps and the flow carry no deadline of their own besides the client's default.
        for (const name of ["WizardSteps.mjs", "WizardFlow.qml"])
            verify(!/\b(10000|15000|340|130|300000|55000)\b/.test(readSource(name)), name);
    }

    function test_the_modules_log_nothing() {
        for (const name of ["WizardProtocol.mjs", "WizardSteps.mjs", "WizardClient.qml"])
            verify(!/console\./.test(readSource(name)), name + " must not write to the console");
    }
}

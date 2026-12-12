import QtQuick
import QtTest
import "../modules/greeter/GreeterConfig.js" as GreeterConfig
import "../modules/greeter/SessionChoice.js" as SessionChoice

/**
 * The greeter.json contract end to end (docs/hyprnux-login.md,
 * « `greeter.json` », "Contract fixture"): hyprnux-login's greeter-all-fields.json is a real
 * render-config output with every field off its default, and its own
 * test_render_config.sh keeps it equal to render-config. Here the same file
 * goes through GreeterConfig.parse: every leaf must come through as written,
 * and render-config and the parser must name the same leaves, so a key added
 * or renamed on either side, or a value the parser drops back to its
 * default, fails. The `sessions` list goes one step further: the greeter checks
 * every entry again (SessionChoice.parse), so each entry render-config emits
 * must survive that check, else the login screen would silently lose a session
 * that root listed (the drift once fixed on the root side).
 */
TestCase {
    name: "GreeterContract"

    // version, uidMin and uidMax are the only leaves the fixture keeps at
    // their default (test_render_config.sh's own exception list).
    readonly property var defaultLeaves: ["version", "users.uidMin", "users.uidMax"]
    // Maps and lists compare whole: their keys are data, not schema.
    readonly property var wholeLeaves: ["users.avatars", "users.hidden", "keyboard.layouts"]

    property var fixture: null

    function readFile(relativeUrl) {
        let url = Qt.resolvedUrl(relativeUrl);
        let xhr = new XMLHttpRequest();
        xhr.open("GET", url, false);
        xhr.send();
        if (!xhr.responseText) fail("could not read " + relativeUrl + " — run through tests/run.sh (QML_XHR_ALLOW_FILE_READ=1)");
        return xhr.responseText;
    }

    function initTestCase() {
        fixture = readFile("fixtures/greeter-all-fields.json");
    }

    /** Leaf paths of `obj` ("look.clock.format"), with `wholeLeaves` kept whole. */
    function leafPaths(obj, prefix) {
        let out = [];
        let keys = Object.keys(obj).sort();
        for (let i = 0; i < keys.length; i++) {
            let path = prefix ? prefix + "." + keys[i] : keys[i];
            let v = obj[keys[i]];
            if (v !== null && typeof v === "object" && !Array.isArray(v) && wholeLeaves.indexOf(path) === -1)
                out = out.concat(leafPaths(v, path));
            else
                out.push(path);
        }
        return out;
    }

    function valueAt(obj, path) {
        let parts = path.split(".");
        for (let i = 0; i < parts.length; i++) obj = obj[parts[i]];
        return obj;
    }

    function test_the_fixture_parses() {
        verify(GreeterConfig.parse(fixture).ok);
    }

    function test_render_config_and_the_parser_name_the_same_leaves() {
        let emitted = leafPaths(JSON.parse(fixture), "");
        let read = leafPaths(GreeterConfig.parse(fixture).config, "");
        compare(emitted.filter(p => read.indexOf(p) === -1), [], "emitted by render-config, unknown to GreeterConfig");
        compare(read.filter(p => emitted.indexOf(p) === -1), [], "read by GreeterConfig, never emitted by render-config");
    }

    function test_every_leaf_comes_through_as_written() {
        let raw = JSON.parse(fixture);
        let config = GreeterConfig.parse(fixture).config;
        let paths = leafPaths(raw, "");
        for (let i = 0; i < paths.length; i++)
            compare(JSON.stringify(valueAt(config, paths[i])), JSON.stringify(valueAt(raw, paths[i])), paths[i]);
    }

    function test_every_leaf_is_off_its_default() {
        // Otherwise a parser falling back to the default would pass the test above.
        let raw = JSON.parse(fixture);
        let ex = GreeterConfig.example();
        let paths = leafPaths(raw, "").filter(p => defaultLeaves.indexOf(p) === -1);
        for (let i = 0; i < paths.length; i++)
            verify(JSON.stringify(valueAt(raw, paths[i])) !== JSON.stringify(valueAt(ex, paths[i])), paths[i] + " still holds its default");
    }

    function test_every_session_render_config_emits_survives_the_greeters_own_check() {
        let raw = JSON.parse(fixture).sessions;
        verify(raw.length > 0, "the fixture lists no session: this test would prove nothing");
        let kept = SessionChoice.parse(GreeterConfig.parse(fixture).config.sessions);
        compare(kept.map(e => e.id), raw.map(e => e.id), "a session emitted by render-config is dropped by SessionChoice.parse");
        for (let i = 0; i < raw.length; i++) {
            compare(kept[i].argv, raw[i].argv, raw[i].id + " argv");
            compare(kept[i].env, raw[i].env, raw[i].id + " env");
            compare(kept[i].label, raw[i].name, raw[i].id + " label");
        }
    }

    function test_first_boot_is_the_one_optional_object() {
        // render-config adds `firstBoot` only on an armed machine, so the fixture of an unarmed one has none and
        // the parser makes none up; once present, its one key comes through as written.
        verify(!("firstBoot" in JSON.parse(fixture)));
        verify(!("firstBoot" in GreeterConfig.parse(fixture).config));
        let armed = JSON.parse(fixture);
        armed.firstBoot = { socket: "/run/hyprnux-firstboot/wizard.sock" };
        let config = GreeterConfig.parse(JSON.stringify(armed)).config;
        compare(config.firstBoot, armed.firstBoot);
        compare(leafPaths(config, "").filter(p => p.indexOf("firstBoot") === 0), ["firstBoot.socket"]);
    }
}

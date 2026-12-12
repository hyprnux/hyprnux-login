import QtQuick
import QtTest
import "../modules/greeter/wizard/WizardProtocol.mjs" as P

/**
 * The engine's value vectors (packages/hyprnux-firstboot/tests/vectors/values.json, read from there, never
 * copied): every row says whether a value of one field is accepted or refused, and with which of the engine's
 * stable codes. The greeter's own checks (WizardProtocol.check*) must agree with the engine on every row, so the
 * greeter never sends what the engine refuses and never refuses what it accepts. A row has a `value` or a
 * `repeat` ({text, times}) and either `ok` or `error`.
 */
TestCase {
    id: testCase
    name: "WizardValueVectors"

    readonly property string path: "../../hyprnux-firstboot/tests/vectors/values.json"

    /** The vectors' field names and the greeter's check of each (`username` is the request's `name`). */
    readonly property var checks: ({
        "username": P.checkName,
        "full_name": P.checkFullName,
        "hostname": P.checkHostname,
        "language": P.checkLanguage,
        "timezone": P.checkTimezone,
        "layout": P.checkLayout,
        "variant": P.checkVariant,
        "password": P.checkPassword,
        "old": P.checkOldKey
    })

    function readVectors() {
        const xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl(testCase.path), false);
        xhr.send();
        if (!xhr.responseText)
            fail("could not read " + testCase.path + " — run through tests/run.sh (QML_XHR_ALLOW_FILE_READ=1)");
        return JSON.parse(xhr.responseText);
    }

    function valueOf(row) {
        return row.repeat !== undefined ? row.repeat.text.repeat(row.repeat.times) : row.value;
    }

    function show(value) {
        const text = JSON.stringify(value);
        return text.length > 60 ? text.slice(0, 57) + "...\"" : text;
    }

    function test_every_row_has_the_answer_the_engine_gives() {
        const doc = readVectors();
        compare(doc.version, 1);
        const rows = doc.values;
        verify(rows.length >= 150, "the vectors are there (" + rows.length + " rows)");
        const wrong = [];
        for (const row of rows) {
            const check = testCase.checks[row.field];
            if (check === undefined) {
                wrong.push("unknown field " + row.field);
                continue;
            }
            const value = testCase.valueOf(row);
            const got = check(value);
            const want = row.ok === true ? null : row.error;
            if (got !== want) wrong.push(row.field + " " + show(value) + ": greeter " + got + ", engine " + want);
        }
        compare(wrong, [], "rows the greeter's check does not agree with the engine on");
    }

    function test_the_vectors_cover_every_field_the_wizard_types() {
        const seen = {};
        const kinds = {};
        for (const row of readVectors().values) {
            seen[row.field] = true;
            kinds[row.field + ":" + (row.ok === true ? "ok" : "error")] = true;
        }
        compare(Object.keys(seen).sort(), Object.keys(testCase.checks).sort());
        for (const field of Object.keys(testCase.checks)) {
            verify(kinds[field + ":ok"], field + " has an accepted row");
            verify(kinds[field + ":error"], field + " has a refused row");
        }
    }

    function test_every_code_in_the_vectors_is_one_the_checks_know() {
        const known = ["empty", "too-long", "too-short", "bad-char", "bad-shape", "reserved", "has-nul",
                       "leading-or-trailing-space", "not-utf8", "bad-type"];
        for (const row of readVectors().values) {
            if (row.error !== undefined) verify(known.indexOf(row.error) >= 0, row.field + ": " + row.error);
        }
    }
}

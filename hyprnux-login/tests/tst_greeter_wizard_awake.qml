import QtQuick
import QtTest

/**
 * The screens stay on while the first-boot wizard has the screen. GreeterContext turns them off after
 * `screen.offAfter` through an IdleMonitor, which qmltestrunner cannot load (Quickshell links it into qs): the
 * monitor's `enabled` binding is read from the source, without its comments, and evaluated against stand-ins of the
 * context. The normal login screen keeps its timeout; the wizard turns it off; never stays never. A screen already
 * off when the wizard comes up is turned back on: the monitor's onEnabledChanged calls screensOn.
 */
TestCase {
    id: testCase
    name: "GreeterWizardAwake"

    function readFile(relativePath) {
        let xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl(relativePath), false);
        xhr.send();
        if (!xhr.responseText) fail("could not read " + relativePath + " — run through tests/run.sh (QML_XHR_ALLOW_FILE_READ=1)");
        return xhr.responseText;
    }

    /** A source without its comments. */
    function code(relativePath) {
        return readFile(relativePath).replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/[^\n]*/g, "");
    }

    /** The body of every `IdleMonitor { ... }` of `text` (they hold no nested braces but their handlers' blocks). */
    function idleMonitors(text) {
        let bodies = [];
        let at = 0;
        for (;;) {
            let start = text.indexOf("IdleMonitor {", at);
            if (start < 0) return bodies;
            let i = start + "IdleMonitor {".length;
            let depth = 1;
            while (depth > 0 && i < text.length) {
                if (text[i] === "{") depth++;
                else if (text[i] === "}") depth--;
                i++;
            }
            bodies.push(text.slice(start, i));
            at = i;
        }
    }

    /** The screens-off monitor: the one whose timeout is `root.offAfter`. */
    function screenOffMonitor() {
        let found = idleMonitors(code("../modules/greeter/GreeterContext.qml"))
            .filter(body => /\btimeout:\s*root\.offAfter\s*\n/.test(body));
        compare(found.length, 1, "one IdleMonitor turns the screens off");
        return found[0];
    }

    /** Its `enabled` binding, as a function of a stand-in `root`. */
    function enabledFor(body) {
        let match = body.match(/\benabled:\s*([^\n]+)\n/);
        verify(match !== null, "the screens-off monitor has an enabled binding");
        return new Function("root", "return (" + match[1].trim() + ");");
    }

    function test_the_wizard_keeps_the_screens_on() {
        let enabled = enabledFor(screenOffMonitor());
        compare(enabled({ offAfter: 120, wizardPending: true }), false, "screens off while the wizard has the screen");
        compare(enabled({ offAfter: 3600, wizardPending: true }), false, "screens off while the wizard has the screen");
    }

    function test_the_login_screen_keeps_its_timeout() {
        let enabled = enabledFor(screenOffMonitor());
        compare(enabled({ offAfter: 120, wizardPending: false }), true, "no screens off on the login screen");
        compare(enabled({ offAfter: 30, wizardPending: false }), true, "no screens off on the login screen");
    }

    function test_never_stays_never() {
        let enabled = enabledFor(screenOffMonitor());
        compare(enabled({ offAfter: 0, wizardPending: false }), false, "screens off with offAfter 0");
        compare(enabled({ offAfter: 0, wizardPending: true }), false, "screens off with offAfter 0");
    }

    function test_screens_already_off_come_back_on() {
        let body = screenOffMonitor();
        verify(/onEnabledChanged:\s*if\s*\(\s*!enabled\s*\)\s*root\.screensOn\(\)/.test(body),
               "a disabled screens-off monitor turns the screens on");
        verify(/readonly property bool wizardPending:/.test(code("../modules/greeter/GreeterContext.qml")),
               "GreeterContext has wizardPending");
    }
}

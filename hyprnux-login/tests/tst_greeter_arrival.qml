import QtQuick
import QtTest
import "../modules/greeter/GreeterConfig.js" as GreeterConfig

/**
 * The login screen's arrival (modules/greeter/GreeterScreen.qml): the backdrop fades in from the boot splash's colour,
 * the colour the screen already shows (Plymouth's last frame, then the login's Hyprland before the greeter draws), so
 * the screen never goes through black on its way in. That colour is the plain background's default,
 * `GreeterConfig.example()`'s, the one place the shell writes it; the hand-off to the session fades to it as well
 * (tst_greeter_handoff.qml).
 *
 * GreeterScreen needs Quickshell, which qmltestrunner lacks (tests/run.sh): its arrival curtain and its hand-off layer are
 * read in its source, and the login's Hyprland colour in hyprnux-login's hyprland.lua. The agreement with the boot
 * splash's own colours is checked outside this package.
 */
TestCase {
    id: testCase
    name: "GreeterArrival"

    function readSource(relative) {
        const xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl(relative), false);
        xhr.send();
        verify(xhr.responseText.length > 0, "read " + relative + " (run through tests/run.sh: QML_XHR_ALLOW_FILE_READ=1)");
        return xhr.responseText;
    }

    /** `src` without its comments (so a word in a comment never counts as code). */
    function code(src) {
        return src.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/[^\n]*/g, "");
    }

    /** The item around `marker` in `src` (or opened by it, when it ends with its brace), brace to brace. */
    function itemAround(src, marker) {
        const at = src.indexOf(marker);
        verify(at >= 0, "find " + marker);
        verify(src.indexOf(marker, at + 1) < 0, marker + " once");
        let open = at + marker.length - 1, depth = 0;
        for (; open >= 0; open--) {
            if (src[open] === "}") depth++;
            else if (src[open] === "{" && depth-- === 0) break;
        }
        verify(open >= 0, "the item that holds " + marker);
        depth = 0;
        for (let i = open; i < src.length; i++) {
            if (src[i] === "{") depth++;
            else if (src[i] === "}" && --depth === 0) return src.slice(open, i + 1);
        }
        fail("the item that holds " + marker + " is not closed");
    }

    /** The one `color:` value an item sets for itself (not one of its children's: the item is read at depth 1). */
    function ownColour(item) {
        let depth = 0, values = [];
        for (const line of item.split("\n")) {
            const m = depth === 1 ? /^\s*color:\s*(.+?)\s*$/.exec(line) : null;
            if (m) values.push(m[1]);
            depth += (line.match(/\{/g) || []).length - (line.match(/\}/g) || []).length;
        }
        compare(values.length, 1, "one colour of its own");
        return values[0];
    }

    /** The colour Hyprland clears the login screen to before the greeter draws (hyprnux-login's base config). */
    function loginCompositorColour() {
        const m = /background_color\s*=\s*"rgba\(([0-9A-Fa-f]{6})FF\)"/.exec(readSource("../hyprland/hyprland.lua"));
        verify(m !== null, "hyprland.lua sets an opaque background_color");
        return "#" + m[1].toUpperCase();
    }

    readonly property string defaultColour: GreeterConfig.example().look.background.color

    // -- The colour --

    function test_the_plain_backgrounds_default_is_the_login_compositors_colour() {
        compare(defaultColour.toUpperCase(), loginCompositorColour(), "the login's Hyprland's, under the greeter's first frame");
    }

    function test_the_colour_is_not_black() {
        verify(!Qt.colorEqual(defaultColour, "black"), defaultColour + " is not black");
    }

    // -- GreeterScreen --

    function test_the_arrival_curtain_wears_the_plain_backgrounds_default() {
        const src = code(readSource("../modules/greeter/GreeterScreen.qml"));
        verify(/^import "GreeterConfig\.js" as GreeterConfig$/m.test(src), "GreeterScreen reads GreeterConfig");
        // The curtain is the item whose opacity follows _lit; its colour is read from the one place the shell writes it.
        compare(ownColour(itemAround(src, "property bool _lit:")), "GreeterConfig.example().look.background.color");
    }

    function test_the_hand_off_layer_takes_the_backdrop_colour() {
        const src = code(readSource("../modules/greeter/GreeterScreen.qml"));
        // The layer the screen fades to before the session starts is that same colour, never black: it is read from the same place.
        compare(ownColour(itemAround(src, "component Blackout: Rectangle {")), "GreeterConfig.example().look.background.color");
    }
}

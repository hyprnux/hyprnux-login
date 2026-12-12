import QtQuick
import QtTest
import "../modules/greeter/GreeterConfig.js" as GreeterConfig

/**
 * greeter.json `look.style` (docs/hyprnux-login.md, « `greeter.json` »): which of
 * the login screen's three layouts to draw. "sonoma" is the default; a missing,
 * unknown or wrong-typed value takes it too, like render-config does.
 */
TestCase {
    name: "GreeterStyle"

    function style(look) {
        let r = GreeterConfig.parse(JSON.stringify({ version: 1, look: look }));
        verify(r.ok);
        return r.config.look.style;
    }

    function test_the_three_styles_are_parsed() {
        compare(style({ style: "sonoma" }), "sonoma");
        compare(style({ style: "lock" }), "lock");
        compare(style({ style: "card" }), "card");
    }

    function test_the_default_is_sonoma() {
        compare(GreeterConfig.example().look.style, "sonoma");
        compare(style({}), "sonoma");
        let r = GreeterConfig.parse(JSON.stringify({ version: 1 }));
        verify(r.ok);
        compare(r.config.look.style, "sonoma", "no look object at all");
        r = GreeterConfig.parse(JSON.stringify({ version: 1, look: "lock" }));
        verify(r.ok);
        compare(r.config.look.style, "sonoma", "a look that is not an object");
    }

    function test_an_unknown_value_is_sonoma() {
        let bad = ["", "Lock", "CARD", " card", "A", "B", "C", "glass", "sonoma2", 1, true, null, ["card"], { style: "card" }];
        for (let i = 0; i < bad.length; i++)
            compare(style({ style: bad[i] }), "sonoma", JSON.stringify(bad[i]));
    }

    function test_the_style_does_not_touch_the_other_look_fields() {
        let r = GreeterConfig.parse(JSON.stringify({ version: 1, look: { style: "card", theme: "light", glass: false } }));
        verify(r.ok);
        compare(r.config.look.style, "card");
        compare(r.config.look.theme, "light");
        compare(r.config.look.glass, false);
    }

    // -- From look.style to the layout --
    //
    // The greeter's QML cannot load under qmltestrunner (Appearance needs
    // Quickshell), and the guard's S13 only proves that each layout runs
    // clean, not which one it drew. So the wiring is pinned in the source:
    // a constant, a typo in a style name or swapped branches fail here.

    function readFile(relativeUrl) {
        let xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl(relativeUrl), false);
        xhr.send();
        if (!xhr.responseText) fail("could not read " + relativeUrl + " — run through tests/run.sh (QML_XHR_ALLOW_FILE_READ=1)");
        return xhr.responseText;
    }

    function test_the_context_hands_the_parsed_style_to_the_card() {
        let ctx = readFile("../modules/greeter/GreeterContext.qml");
        verify(/^\s*readonly property string style: root\.look\.style\s*$/m.test(ctx),
               "GreeterContext.style must be look.style, as parsed");
        let card = readFile("../modules/greeter/GreeterCard.qml");
        // While the first-boot wizard has the screen the layout is sonoma's whatever the look says;
        // otherwise the style is the context's.
        let wired = /readonly property string _style: root\._wizardShown \? "sonoma"\s+/.source
            + /: root\.context !== null \? root\.context\.style : "sonoma"/.source;
        verify(new RegExp(wired).test(card),
               "GreeterCard._style must read context.style (sonoma without a context, and while the wizard is shown)");
    }

    function test_the_card_names_its_styles_as_the_parser_does() {
        let card = readFile("../modules/greeter/GreeterCard.qml");
        compare(card.match(/readonly property bool _sonoma: root\._style === "sonoma"$/m) !== null, true, "_sonoma");
        compare(card.match(/readonly property bool _card: root\._style === "card"$/m) !== null, true, "_card");
        // Every name the card compares the style to is one the parser can return.
        let names = GreeterConfig.example().look.style;
        let allowed = ["sonoma", "lock", "card"];
        verify(allowed.indexOf(names) !== -1);
        let re = /_style\s*[!=]==\s*"([^"]*)"/g, m, n = 0;
        while ((m = re.exec(card)) !== null) {
            n++;
            verify(allowed.indexOf(m[1]) !== -1, "the card compares the style to \"" + m[1] + "\", which the parser never returns");
        }
        compare(n, 2, "only _sonoma and _card compare the style; lock is what is left");
    }
}

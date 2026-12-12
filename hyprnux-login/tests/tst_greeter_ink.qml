import QtQuick
import QtTest
import "../components/auth/BackdropInk.js" as BackdropInk
import "../services/theme/ContrastMath.js" as ContrastMath
import "../services/theme/SolidScheme.js" as SolidScheme

/**
 * The login screen's text on its own backdrop: the clock, the date, the names and the status lines are
 * drawn straight on the backdrop, so they take the ink the backdrop needs, not the theme's. On a plain colour that is
 * the ink of the scheme the colour's lightness picks (`BackdropInk.darkInk`, the rule of a "Solid color" desktop
 * background, `SolidScheme.isDark`); under a picture it is the theme's, whatever the picture (nothing looks at its
 * pixels, nothing is laid over it). What sits on a surface of its own (the field, the chips, the buttons' discs, the
 * notice, the wizard, the card) keeps the theme's text, and the surface over a plain colour moves until that text
 * reads on it (`BackdropInk.surfaceOver`).
 *
 * The files that draw (AuthInk, FrostSurface, the components) cannot load under qmltestrunner (Appearance needs
 * Quickshell, tests/run.sh): the decisions are the pure functions of BackdropInk.js, checked here with the shipped
 * text tokens; the wiring is pinned in the source; the screen itself runs in the load gate and the greeter bench.
 */
TestCase {
    name: "GreeterInk"

    readonly property string dark_colour: "#080A1E"
    readonly property string light_colour: "#F2F2F2"

    function readFile(relativePath) {
        let xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl(relativePath), false);
        xhr.send();
        if (!xhr.responseText) fail("could not read " + relativePath + " — run through tests/run.sh (QML_XHR_ALLOW_FILE_READ=1)");
        return xhr.responseText;
    }

    readonly property var modes: JSON.parse(readFile("../config/design-tokens.json")).modes

    /** "#RRGGBBAA" (design-tokens.json) to a colour. */
    function token(hex) {
        return Qt.rgba(parseInt(hex.substring(1, 3), 16) / 255, parseInt(hex.substring(3, 5), 16) / 255,
                       parseInt(hex.substring(5, 7), 16) / 255, 1);
    }

    /** The primary text of the theme (true = dark). */
    function themeText(dark) {
        return token((dark ? modes.dark : modes.light).text.primary);
    }

    /** Its disabled text, which a field's placeholder uses. */
    function themeHint(dark) {
        return token((dark ? modes.dark : modes.light).text.disabled);
    }

    /** The primary text the login draws on the backdrop: the scheme BackdropInk picks. */
    function inkText(themeDark, pictureShown, hex) {
        return themeText(BackdropInk.darkInk(themeDark, pictureShown, hex));
    }

    function isLight(color) {
        return ContrastMath.relativeLuminance(color) > 0.5;
    }

    function grey(v) {
        let h = v.toString(16).padStart(2, "0").toUpperCase();
        return "#" + h + h + h;
    }

    // -- The text on the backdrop --

    function test_the_default_dark_colour_gets_light_text_in_the_light_theme() {
        verify(isLight(inkText(false, false, dark_colour)), "light text on #080A1E, light theme");
        verify(ContrastMath.contrastRatio(token("#080A1EFF"), inkText(false, false, dark_colour)) >= 4.5);
    }

    function test_a_light_colour_gets_dark_text_in_the_dark_theme() {
        verify(!isLight(inkText(true, false, light_colour)), "dark text on #F2F2F2, dark theme");
        verify(ContrastMath.contrastRatio(token("#F2F2F2FF"), inkText(true, false, light_colour)) >= 4.5);
    }

    function test_the_themes_ink_stays_where_it_already_reads() {
        verify(isLight(inkText(true, false, dark_colour)), "dark theme on a dark colour");
        verify(!isLight(inkText(false, false, light_colour)), "light theme on a light colour");
    }

    function test_all_four_combinations_read() {
        for (let themeDark of [false, true]) {
            for (let hex of [dark_colour, light_colour, "#000000", "#FFFFFF", "#1E3A5F", "#F5E6C8"]) {
                let backdrop = token(hex + "FF");
                let ratio = ContrastMath.contrastRatio(backdrop, inkText(themeDark, false, hex));
                verify(ratio >= 4.5, hex + (themeDark ? " in the dark" : " in the light") + " theme: " + ratio.toFixed(2));
            }
        }
    }

    // -- The threshold is the shared helper's --

    function test_the_threshold_is_the_solid_backgrounds() {
        let first = -1;
        for (let v = 0; v < 256; v++) {
            let hex = grey(v);
            for (let themeDark of [false, true])
                compare(BackdropInk.darkInk(themeDark, false, hex), SolidScheme.isDark(themeDark, "custom", hex, 1.0), hex);
            if (first < 0 && !BackdropInk.darkInk(false, false, hex)) first = v;
        }
        // The grey where the light ink takes over sits right at the helper's crossover luminance.
        verify(first > 0 && first < 255);
        verify(SolidScheme.luminanceOfHex(grey(first)) >= SolidScheme.INK_CROSSOVER_LUMINANCE);
        verify(SolidScheme.luminanceOfHex(grey(first - 1)) < SolidScheme.INK_CROSSOVER_LUMINANCE);
    }

    function test_the_module_has_no_threshold_of_its_own() {
        let src = readFile("../components/auth/BackdropInk.js").replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/[^\n]*/g, "");
        verify(src.indexOf("SolidScheme.isDark") >= 0, "the rule is SolidScheme's");
        verify(!/0?\.17\d*/.test(src), "no luminance literal of its own");
    }

    // -- Under a picture the ink is the theme's, whatever the picture --

    function test_a_picture_keeps_the_themes_ink() {
        compare(BackdropInk.darkInk(false, true, dark_colour), false, "light theme, dark text, even on a dark picture");
        compare(BackdropInk.darkInk(true, true, light_colour), true, "dark theme, light text, even on a light picture");
        compare(BackdropInk.darkInk(false, true, ""), false);
    }

    function test_a_colour_that_cannot_be_read_keeps_the_themes_ink() {
        for (let bad of ["", "red", "#12345", "#GGGGGG", null, undefined, 12]) {
            compare(BackdropInk.darkInk(false, false, bad), false, JSON.stringify(bad));
            compare(BackdropInk.darkInk(true, false, bad), true, JSON.stringify(bad));
        }
    }

    // -- What sits on a surface keeps the theme's text, and the surface makes it read --

    /** The surface over the plain colour and what shows of it, as one opaque colour. */
    function shown(hex, themeDark) {
        let base = token(hex + "FF");
        let fill = BackdropInk.surfaceOver(base, themeDark, themeText(themeDark), themeHint(themeDark));
        return ContrastMath.compositeOver(fill.a, fill, base);
    }

    function test_a_surface_on_a_plain_colour_reads_with_the_themes_text() {
        for (let themeDark of [false, true]) {
            for (let hex of [dark_colour, light_colour, "#000000", "#FFFFFF", "#777777", "#1E3A5F", "#F5E6C8", "#808080"]) {
                let ratio = ContrastMath.contrastRatio(shown(hex, themeDark), themeText(themeDark));
                verify(ratio >= 4.5, hex + (themeDark ? " in the dark" : " in the light") + " theme: " + ratio.toFixed(2));
            }
        }
    }

    function test_a_surface_on_a_plain_colour_tells_the_placeholder_apart() {
        // The placeholder is the theme's mid grey: a surface that is mid grey too would lose it (the light theme on #080A1E).
        for (let themeDark of [false, true]) {
            for (let hex of [dark_colour, light_colour, "#000000", "#FFFFFF", "#777777", "#1E3A5F", "#F5E6C8", "#808080"]) {
                let ratio = ContrastMath.contrastRatio(shown(hex, themeDark), themeHint(themeDark));
                verify(ratio >= 3, hex + (themeDark ? " in the dark" : " in the light") + " theme: " + ratio.toFixed(2));
            }
        }
    }

    function test_the_shipped_login_surface_does_not_change() {
        // Dark theme on the default colour (and light on light): a lifted (dark) or paler (light) version of the
        // colour at 0.6, what FrostSurface drew before.
        let base = token("#080A1EFF");
        let fill = BackdropInk.surfaceOver(base, true, themeText(true), themeHint(true));
        fuzzyCompare(fill.a, 0.6, 0.0001);
        let lifted = ContrastMath.compositeOver(0.14, Qt.rgba(1, 1, 1, 1), base);
        fuzzyCompare(fill.r, lifted.r, 0.0001);
        fuzzyCompare(fill.g, lifted.g, 0.0001);
        fuzzyCompare(fill.b, lifted.b, 0.0001);

        base = token("#F2F2F2FF");
        fill = BackdropInk.surfaceOver(base, false, themeText(false), themeHint(false));
        fuzzyCompare(fill.a, 0.6, 0.0001);
        let paler = ContrastMath.compositeOver(0.5, Qt.rgba(1, 1, 1, 1), base);
        fuzzyCompare(fill.r, paler.r, 0.0001);
        fuzzyCompare(fill.b, paler.b, 0.0001);
    }

    function test_a_surface_the_text_could_not_read_on_moves_toward_the_texts_opposite() {
        // Light theme on the dark default: paler than the lifted colour.
        let base = token("#080A1EFF");
        let lifted = ContrastMath.compositeOver(0.6, ContrastMath.compositeOver(0.5, Qt.rgba(1, 1, 1, 1), base), base);
        verify(ContrastMath.relativeLuminance(shown("#080A1E", false)) > ContrastMath.relativeLuminance(lifted));
        // Dark theme on a light colour: darker than the colour.
        verify(ContrastMath.relativeLuminance(shown("#F2F2F2", true)) < ContrastMath.relativeLuminance(token("#F2F2F2FF")));
    }

    // -- The wiring, in the source --

    function code(path) {
        return readFile(path).replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/[^\n]*/g, "");
    }

    function test_the_ink_object_asks_the_helper_with_the_themes_scheme() {
        let src = code("../components/auth/AuthInk.qml");
        verify(/BackdropInk\.darkInk\(Appearance\.darkMode, root\.pictureShown, root\.backdropColor\)/.test(src),
               "the helper decides, from the theme, the picture and the colour");
        verify(/Appearance\.textPrimaryFor\(root\.dark\)/.test(src), "the ink's text is that scheme's");
        verify(/Appearance\.textSecondaryFor\(root\.dark\)/.test(src));
    }

    function test_the_frost_surface_makes_the_themes_text_read_on_a_plain_colour() {
        let src = code("../components/auth/FrostSurface.qml");
        verify(/BackdropInk\.surfaceOver\(root\.frost\.baseColor, Appearance\.darkMode, Appearance\.textPrimary, Appearance\.textDisabled\)/.test(src));
    }

    function test_the_text_on_the_backdrop_takes_the_ink() {
        // The clock block: every text sits on the backdrop. The date and the time are the shared clock's.
        let clock = code("../modules/greeter/GreeterClockBlock.qml");
        verify(!/Appearance\.text(Primary|Secondary|Tertiary|Disabled)/.test(clock), "no theme text colour left in the clock block");
        compare((clock.match(/root\.ink\.primary/g) || []).length, 2, "the machine name and the admin's line");
        verify(/AuthClock\s*\{[^}]*ink: root\.ink/.test(clock), "the date and the time take the block's ink");
        let shared = code("../components/auth/AuthClock.qml");
        verify(!/Appearance\.text(Primary|Secondary|Tertiary|Disabled)/.test(shared), "no theme text colour in the clock");
        compare((shared.match(/root\.ink\.primary/g) || []).length, 2, "the date and the time");
        // The user area: the name, the question, the status lines, Caps Lock.
        let area = code("../modules/greeter/GreeterUserArea.qml");
        verify(/color: root\.ink\.primary/.test(area));
        verify(/root\.ink\.secondary/.test(area));
        verify(/root\.ink\.danger/.test(area));
        verify(/AuthName\s*\{[^}]*ink: root\.ink/.test(area), "the name takes the area's ink");
        verify(/AuthCapsLock\s*\{[^}]*ink: root\.ink/.test(area), "so does the Caps Lock line");
        verify(/color: root\.ink\.primary/.test(code("../components/auth/AuthName.qml")));
        let caps = code("../components/auth/AuthCapsLock.qml");
        verify(/root\.ink\.warning/.test(caps) && /root\.ink\.primary/.test(caps));
        // The buttons' caption and the "Other…" avatar are drawn on the backdrop; the discs and the tip are surfaces.
        let button = code("../modules/greeter/GreeterRoundButton.qml");
        verify(/styleColor: root\.ink\.shadow/.test(button));
        let avatar = code("../components/auth/AuthAvatar.qml");
        verify(/root\.ink\.dark/.test(avatar));
    }

    function test_what_sits_on_a_surface_keeps_the_themes_text() {
        for (let file of ["../components/auth/AuthField", "../components/auth/AuthChip", "../components/auth/AuthSubmitButton",
                          "../components/auth/FrostSurface", "../modules/greeter/GreeterSessionChip",
                          "../modules/greeter/GreeterLegal", "../modules/greeter/GreeterWizard",
                          "../modules/greeter/GreeterWizardList", "../modules/greeter/GreeterWizardAccount",
                          "../modules/greeter/GreeterWizardPassphrase", "../modules/greeter/GreeterWizardBody",
                          "../modules/greeter/GreeterButton"]) {
            verify(!/\bink\b|AuthInk/.test(code(file + ".qml")), file + " has the theme's colours");
        }
    }

    function test_the_card_style_keeps_the_user_area_on_its_card() {
        let card = code("../modules/greeter/GreeterCard.qml");
        verify(/AuthInk\s*\{\s*id: _ink\s+backdropColor: root\.context !== null \? root\.context\.look\.background\.color : ""\s+pictureShown: root\.backdropPicture\s*\}/.test(card),
               "the backdrop's ink: the configured colour, and whether a picture shows");
        verify(/AuthInk\s*\{\s*id: _themeInk\s*\}/.test(card), "the theme's own ink for what sits on the card");
        verify(/GreeterUserArea\s*\{[^}]*ink: root\._card \? _themeInk : _ink/.test(card), "the card style's user area is on the card");
        verify(/GreeterClockBlock\s*\{[^}]*ink: _ink/.test(card), "the clock is on the backdrop in every style");
    }

    function test_the_screen_says_whether_its_picture_shows() {
        let screen = code("../modules/greeter/GreeterScreen.qml");
        verify(/backdropPicture: _image\.visible/.test(screen), "a picture that failed to load leaves the colour, so the colour's ink");
    }

    // The picture shows as it is: nothing readability-driven sits in front of it, on the screen or in the frost's copy.
    function test_nothing_sits_in_front_of_the_backdrop_picture() {
        for (let file of ["../modules/greeter/GreeterScreen.qml", "../components/auth/AuthFrost.qml"]) {
            let src = code(file);
            verify(!/\bAuthVeil\b/.test(src), file + ": no veil in front of the picture");
            verify(!/\bGradient(Stop)?\b|\bgradient:/.test(src), file + ": no gradient in front of the picture");
        }
    }
}

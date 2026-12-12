import QtQuick
import QtTest

/**
 * The login screen's hand-off to the session: modules/greeter/GreeterHandoff.qml, the real source (its
 * imports on tests/stubs/greeter, where reduceMotion is on and the motion tokens are 0), and the places that wire it.
 *
 * The session is not started before the fade to black has ended, and then exactly once, with what begin() was given;
 * under reduceMotion (or a zero duration) it starts at once with the screen black; a start that failed, or a
 * conversation that ended, takes the launch back: nothing starts for it and the black fades out again, so the
 * screen is usable and a later login starts normally. No Timer waits for the fade.
 *
 * GreeterContext and GreeterScreen need Quickshell, which qmltestrunner lacks (tests/run.sh): their wiring is checked
 * in the source (the one Greetd.launch call sits in `onProceed`, a refused start cancels the hand-off, every screen
 * draws the black layer from the context), and runs for real in the load gate's login (tests/load-gate).
 */
TestCase {
    id: testCase
    name: "GreeterHandoff"

    property var _made: []

    function cleanup() {
        for (let item of _made)
            item.destroy();
        _made = [];
    }

    function readSource(relative) {
        const xhr = new XMLHttpRequest();
        xhr.open("GET", Qt.resolvedUrl(relative), false);
        xhr.send();
        verify(xhr.responseText.length > 0, "read " + relative);
        return xhr.responseText;
    }

    /** `src` without its comments (so a word in a comment never counts as code). */
    function code(src) {
        return src.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/[^\n]*/g, "");
    }

    /**
     * The real component. With `fade` it is set up like a user with motion: reduceMotion off and that many ms;
     * without, as the stub's Appearance gives it (reduceMotion on, tokens 0).
     */
    function make(fade) {
        const item = Qt.createQmlObject(readSource("../modules/greeter/GreeterHandoff.qml"), testCase,
            Qt.resolvedUrl("stubs/greeter/modules/greeter/GreeterHandoff.qml"));
        verify(item !== null, "create GreeterHandoff");
        if (fade !== undefined) {
            item.reduceMotion = false;
            item.duration = fade;
        }
        _made.push(item);
        return item;
    }

    /** Count the `proceed` signals and keep what each carried and the level at that moment. */
    function watch(handoff) {
        const seen = { launches: [], levels: [] };
        handoff.proceed.connect(launch => {
            seen.launches.push(launch);
            seen.levels.push(handoff.level);
        });
        return seen;
    }

    readonly property var launch: ({ argv: ["/usr/lib/hyprnux-login/start-hyprland-session"], env: ["XDG_SESSION_TYPE=wayland"] })

    // -- The fade --

    function test_the_session_does_not_start_before_the_fade_ends() {
        const h = make(300);
        const seen = watch(h);
        compare(h.level, 0);
        h.begin(launch);
        compare(seen.launches.length, 0, "not at begin()");
        tryVerify(() => h.level > 0, 1000, "the black comes in");
        verify(h.level < 1, "still fading");
        compare(seen.launches.length, 0, "not while the screen still shows through");
        tryCompare(h, "level", 1, 3000);
        tryCompare(seen.launches, "length", 1, 3000);
        compare(h.level, 1, "started once the fade ended");
    }

    function test_it_starts_exactly_once_with_what_it_was_given_and_the_screen_black() {
        const h = make(60);
        const seen = watch(h);
        h.begin(launch);
        tryCompare(seen.launches, "length", 1, 3000);
        wait(150);
        compare(seen.launches.length, 1, "no second start after the fade");
        compare(seen.launches[0], launch);
        compare(seen.levels[0], 1, "black when it started");
        compare(h.level, 1, "and it stays black");
        h.begin(launch);
        h.begin(launch);
        wait(150);
        compare(seen.launches.length, 1, "a second begin() while handed over starts nothing");
        compare(h.level, 1);
    }

    function test_a_begin_during_the_fade_does_not_start_a_second_time() {
        const h = make(200);
        const seen = watch(h);
        h.begin(launch);
        tryVerify(() => h.level > 0);
        h.begin({ argv: ["other"], env: [] });
        tryCompare(seen.launches, "length", 1, 3000);
        wait(250);
        compare(seen.launches.length, 1);
        compare(seen.launches[0], launch, "the first launch is the one that starts");
    }

    function test_nothing_to_start_does_nothing() {
        const h = make(60);
        const seen = watch(h);
        h.begin(null);
        h.begin(undefined);
        wait(150);
        compare(h.level, 0);
        compare(seen.launches.length, 0);
    }

    // -- reduceMotion and a fade that cannot run --

    function test_under_reduce_motion_it_is_black_and_started_at_once() {
        const h = make();
        verify(h.reduceMotion, "the stub's Appearance has reduceMotion on");
        const seen = watch(h);
        h.begin(launch);
        compare(seen.launches.length, 1, "started before begin() returned: no wait");
        compare(seen.levels[0], 1, "black first");
        compare(h.level, 1);
    }

    function test_with_reduce_motion_the_duration_is_not_waited_for_either() {
        const h = make(500);
        h.reduceMotion = true;
        const seen = watch(h);
        h.begin(launch);
        compare(seen.launches.length, 1);
        compare(h.level, 1);
    }

    function test_a_zero_duration_never_holds_a_login_up() {
        const h = make(0);
        verify(!h.reduceMotion);
        const seen = watch(h);
        h.begin(launch);
        compare(seen.launches.length, 1);
        compare(h.level, 1);
    }

    // -- A fade that is stopped from outside (never a login left black) --

    function test_a_fade_stopped_from_outside_still_starts_the_session_exactly_once() {
        const h = make(400);
        const seen = watch(h);
        h.begin(launch);
        tryVerify(() => h.level > 0);
        verify(h.level < 1, "stopped half way");
        compare(seen.launches.length, 0);
        h._fade.stop();
        tryCompare(seen.launches, "length", 1, 3000);
        compare(seen.levels[0], 1, "black when it started: never half way");
        compare(h.level, 1);
        wait(500);
        compare(seen.launches.length, 1, "once, not again");
        compare(seen.launches[0], launch);
    }

    function test_a_fade_that_ends_by_itself_starts_the_session_exactly_once() {
        // The animation says both `finished` and `stopped` at its natural end: still one start.
        const h = make(80);
        const seen = watch(h);
        let stops = 0;
        h._fade.stopped.connect(() => { stops += 1; });
        h.begin(launch);
        tryCompare(seen.launches, "length", 1, 3000);
        tryCompare(h._fade, "running", false, 3000);
        wait(300);
        verify(stops >= 1, "the animation did stop at its end");
        compare(seen.launches.length, 1);
        compare(seen.levels[0], 1);
    }

    function test_a_retarget_never_starts_the_session() {
        // cancel() stops the fade itself and heads back: that stop is ours, not an end.
        const h = make(300);
        const seen = watch(h);
        h.begin(launch);
        tryVerify(() => h.level > 0);
        verify(h.level < 1);
        const before = h.level;
        h.cancel();
        compare(seen.launches.length, 0, "not even for a moment");
        verify(h.level <= before && h.level < 1, "it heads back from where it is: no jump to black");
        tryCompare(h, "level", 0, 3000);
        tryCompare(h._fade, "running", false, 3000);
        wait(300);
        compare(seen.launches.length, 0);
        compare(h.level, 0);
    }

    function test_a_fade_back_stopped_from_outside_is_clear_and_starts_nothing() {
        const h = make(300);
        const seen = watch(h);
        h.begin(launch);
        tryCompare(seen.launches, "length", 1, 3000);
        h.cancel();
        tryVerify(() => h.level < 1);
        verify(h.level > 0, "back, half way");
        h._fade.stop();
        tryCompare(h, "level", 0, 3000);
        wait(300);
        compare(seen.launches.length, 1, "nothing more");
        h.begin(launch);
        tryCompare(seen.launches, "length", 2, 3000);
        compare(h.level, 1);
    }

    // -- A start that failed --

    function test_a_start_that_failed_brings_the_screen_back_and_a_new_login_starts() {
        const h = make(60);
        const seen = watch(h);
        h.begin(launch);
        tryCompare(seen.launches, "length", 1, 3000);
        h.cancel();
        tryCompare(h, "level", 0, 3000);
        wait(100);
        compare(seen.launches.length, 1, "taking it back starts nothing");
        h.begin(launch);
        tryCompare(seen.launches, "length", 2, 3000);
        compare(seen.levels[1], 1);
    }

    function test_an_error_during_the_fade_starts_nothing_and_fades_back() {
        const h = make(300);
        const seen = watch(h);
        h.begin(launch);
        tryVerify(() => h.level > 0);
        verify(h.level < 1);
        h.cancel();
        tryCompare(h, "level", 0, 3000);
        wait(350);
        compare(seen.launches.length, 0, "the launch of a cancelled login never starts");
        compare(h.level, 0);
    }

    function test_a_new_login_while_the_screen_fades_back_goes_black_again() {
        const h = make(200);
        const seen = watch(h);
        h.begin(launch);
        tryCompare(seen.launches, "length", 1, 3000);
        h.cancel();
        tryVerify(() => h.level < 1);
        tryVerify(() => h.level < 0.95);
        const before = h.level;
        h.begin(launch);
        verify(h.level >= before && h.level > 0, "it turns round where it is: no jump to clear");
        tryCompare(seen.launches, "length", 2, 3000);
        compare(seen.levels[1], 1);
        compare(h.level, 1);
    }

    function test_under_reduce_motion_a_failed_start_clears_the_screen_at_once() {
        const h = make();
        const seen = watch(h);
        h.begin(launch);
        compare(h.level, 1);
        h.cancel();
        compare(h.level, 0, "usable again without a pause");
        h.begin(launch);
        compare(seen.launches.length, 2);
    }

    function test_cancel_with_nothing_started_changes_nothing() {
        const h = make(60);
        const seen = watch(h);
        h.cancel();
        compare(h.level, 0);
        wait(100);
        compare(seen.launches.length, 0);
        compare(h.level, 0);
    }

    // -- The wiring --

    function test_the_hand_off_has_no_timer() {
        const src = code(readSource("../modules/greeter/GreeterHandoff.qml"));
        verify(!/\bTimer\b|setTimeout|setInterval|callLater/.test(src), "the fade's own end starts the session");
        verify(/onFinished/.test(src), "and it is that animation's end");
        verify(/onStopped/.test(src), "or its being stopped, which must not leave the screen black");
    }

    function test_the_one_launch_call_waits_for_the_hand_off() {
        const src = code(readSource("../modules/greeter/GreeterContext.qml"));
        compare(src.split("Greetd.launch(").length - 1, 1, "exactly one Greetd.launch call");
        verify(/onProceed:\s*launch\s*=>\s*\{\s*Greetd\.launch\(launch\.argv, launch\.env, true\);\s*\}/.test(src),
               "and it runs when the fade has ended, with the arguments begin() was given");
        verify(/GreeterHandoff\s*\{/.test(src), "from the hand-off");
        verify(/_handoff\.begin\(/.test(src), "begun once PAM accepted");
    }

    function test_a_refused_start_or_a_dead_conversation_takes_the_hand_off_back() {
        const src = code(readSource("../modules/greeter/GreeterContext.qml"));
        const error = /function onError[\s\S]*?\n        }\n/.exec(src);
        verify(error !== null, "find the error handler");
        verify(/_handoff\.cancel\(\)/.test(error[0]), "greetd's error brings the screen back");
        verify(/readonly property real blackout: _handoff\.level/.test(src), "the screens draw what the hand-off holds");
    }

    function test_every_screen_draws_the_black_layer_from_the_one_context() {
        const src = code(readSource("../modules/greeter/GreeterScreen.qml"));
        // The card window (above the backdrop) where the card shows, the backdrop window where it does not:
        // one layer per screen, at the top of what the screen shows.
        compare(src.split("context.blackout").length - 1, 2, "the card window's and the backdrop's black layer");
        verify(/root\.showsCard/.test(src));
    }
}

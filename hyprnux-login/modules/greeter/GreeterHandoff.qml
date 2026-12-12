import QtQuick
import "../../services"

/**
 * The login screen's hand-off to the session (docs/hyprnux-login.md, « Talking to greetd »): once PAM has accepted the
 * login, the screen fades to the boot splash's colour and only then does the session start, so the cut to the console
 * (and to the session's own start) is a fade and not a jump. One instance, in GreeterContext, drives every
 * screen: each screen draws a layer of that colour at `level`, so all of them fade together, and `proceed` fires once.
 *
 *   begin(launch)   fade in the layer, then `proceed(launch)` once. Instant (no fade, `proceed` before `begin` returns)
 *                   under reduceMotion or with a zero duration: a login is never held up by a fade that cannot run.
 *   cancel()        the start failed (or the conversation ended): the launch is forgotten, `proceed` never fires for
 *                   it, and the layer fades back out (at once when instant), so the screen is usable again.
 *
 * Nothing waits on a Timer: the fade's own animation ends the wait (`finished`, or `stopped` when something else
 * stops it: the level then goes where it was heading, so the login is never left half faded). The duration and the
 * easing are the shell's motion tokens (Appearance.durationNormal and easingType), 0 under reduceMotion.
 *
 * Never drawn: it only holds the level, the animation and the one pending launch (every screen's layer is
 * in GreeterScreen).
 */
QtObject {
    id: root

    /** Reduce motion: covered at once, the start without a pause (Appearance.reduceMotion). */
    property bool reduceMotion: Appearance.reduceMotion
    /** The fade's length (ms) between clear and the splash's colour. */
    property int duration: Appearance.durationNormal
    property int easingType: Appearance.easingType

    /** 0 the screen as it is, 1 the splash's colour. Each screen's layer takes its opacity from here. */
    property real level: 0
    /** The fade has ended: start the session with `launch` (what begin() was given), exactly once per begin(). */
    signal proceed(var launch)

    /** "idle", "leaving" (fading to the splash's colour), "black" (handed over) or "returning" (fading back). */
    property string _phase: "idle"
    property var _launch: null
    /** _go() is stopping the fade to give it a new goal: that stop is not an end. */
    property bool _retargeting: false

    readonly property bool _instant: root.reduceMotion || root.duration <= 0

    function begin(launch) {
        if (launch === null || launch === undefined || root._launch !== null) return;
        root._launch = launch;
        root._go(1, "leaving");
    }

    function cancel() {
        root._launch = null;
        root._go(0, "returning");
    }

    /** Head for `goal` (0 or 1): at once when instant or already there, else along the fade. */
    function _go(goal: real, phase: string) {
        root._retargeting = true;
        _fade.stop();
        root._retargeting = false;
        root._phase = phase;
        if (root._instant || root.level === goal) {
            root.level = goal;
            root._arrived();
            return;
        }
        _fade.from = root.level;
        _fade.to = goal;
        // The rest of the way takes its share of the duration.
        _fade.duration = Math.max(1, Math.round(root.duration * Math.abs(goal - root.level)));
        _fade.start();
    }

    /**
     * The fade is over: it ran out by itself, or something else stopped it (a stop of _go()'s own is no end).
     * Either way the level goes to where the phase was heading, so the screen is never left half way, and a login
     * is never left covered without its start. The animation says `finished` and then `stopped` at its natural end:
     * the second finds the phase already settled (_arrived), so the start still happens once.
     */
    function _ended() {
        if (root._retargeting) return;
        if (root._phase === "leaving") root.level = 1;
        else if (root._phase === "returning") root.level = 0;
        root._arrived();
    }

    /** The level reached the goal of the current phase. */
    function _arrived() {
        if (root._phase === "leaving") {
            let launch = root._launch;
            root._phase = "black";
            if (launch !== null) root.proceed(launch);
        } else if (root._phase === "returning") {
            root._phase = "idle";
        }
    }

    property NumberAnimation _fade: NumberAnimation {
        id: _fade
        target: root
        property: "level"
        easing.type: root.easingType

        onFinished: root._ended()
        onStopped: root._ended()
    }
}

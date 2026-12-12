import QtQuick
import QtTest
import "stubs/greeterwizard/services"
import "stubs/greeterwizard/modules/greeter"

/**
 * The first-boot wizard's panel height: the real modules/greeter/GreeterWizard.qml (a symlink in
 * tests/stubs/greeterwizard, beside stand-ins of its parts and of Appearance, with motion on and the springs built as
 * the shell builds them), in a real window, frame by frame.
 *
 * When what the panel holds changes size (the error line shown or gone), its edge moves on the spatial spring and rests
 * on the height its room allows; in every frame the window draws on the way, the parts stay inside the panel (the body
 * is cut at the edge while the panel is short of its height) and the badge has its height at rest (worked out from the
 * panel's height, never the drawn one), and nothing is cut at rest. « Preparing the setup… »
 * gives way to the first step at once, roomy or cramped, and a wizard made on its first step has its height at once:
 * its first height comes once the window has laid the parts out, and a frame drawn before the panel has a width does
 * not count. The return to the small card springs too. Under reduceMotion a new height is taken on the next frames.
 * Any QML warning fails a test.
 */
TestCase {
    id: testCase
    name: "GreeterWizardHeight"
    when: windowShown
    visible: true
    width: 800
    height: 1000

    readonly property string errorKey: "shell.ui.greeter.wizard.error.x"

    Component {
        id: _flow
        QtObject {
            property string phase: "start"
            property string stepId: "hostname"
            property var steps: [{ position: "done" }, { position: "current" }, { position: "todo" }]
            property string errorKey: ""
            property bool canRetry: true
            property bool working: false
            property string workingStep: ""
            property string workingOp: ""
            property bool canBack: true
            property bool canNext: true
            property bool isLast: false
            property int stepNumber: 2
            property string keyboardPart: ""
            property var account: ({ locked: false })
            property var passphrase: ({ held: false })
            property string stepState: ""
            property bool placeholder: false
            function next() {}
            function back() {}
            function retry() {}
        }
    }

    Component {
        id: _wizard
        GreeterWizard {}
    }

    function init() {
        failOnWarning(/./);
    }

    function cleanup() {
        Appearance.reduceMotion = false;
    }

    // -- Helpers --

    /** A wizard on « Preparing the setup… », drawn, in a room of `maxHeight` (its own when 0). */
    function makeWizard(maxHeight) {
        const wizard = createWizard(maxHeight, "start");
        waitForRendering(wizard);
        return wizard;
    }

    /** A wizard made on `phase`, in a room of `maxHeight` (its own when 0), before any frame. */
    function createWizard(maxHeight, phase) {
        const flow = createTemporaryObject(_flow, testCase, { phase: phase });
        const properties = { flow: flow };
        if (maxHeight > 0)
            properties.maxHeight = maxHeight;
        const wizard = createTemporaryObject(_wizard, testCase, properties);
        verify(wizard !== null, "the wizard is made");
        return wizard;
    }

    /** A wizard on its first step, laid out. */
    function laidOutWizard(maxHeight) {
        const wizard = makeWizard(maxHeight);
        wizard.flow.phase = "wizard";
        tryVerify(() => wizard._laidOut, 1000, "laid out once the window has drawn the steps");
        return wizard;
    }

    /** A room between the steps' tight and natural heights: the first step is cramped in it. */
    function crampedRoom() {
        const wizard = laidOutWizard(0);
        const room = Math.round((wizard._tightNatural + wizard._natural) / 2);
        wizard.destroy();
        return room;
    }

    /** The step's body (the stand-in's `visibleRows` tells it from the panel itself). */
    function bodyOf(item) {
        for (let i = 0; i < item.children.length; i++) {
            const child = item.children[i];
            if (typeof child.focusFirst === "function" && child.visibleRows !== undefined)
                return child;
            const found = bodyOf(child);
            if (found !== null)
                return found;
        }
        return null;
    }

    /** Where the step's parts end, in the panel. */
    function contentBottom(wizard) {
        const column = bodyOf(wizard).parent;
        let bottom = 0;
        for (let i = 0; i < column.children.length; i++) {
            const part = column.children[i];
            if (part.visible)
                bottom = Math.max(bottom, part.y + part.height);
        }
        return column.mapToItem(wizard, 0, bottom).y;
    }

    /**
     * Follows the panel's height until it rests (8 reads 16 ms apart with no move) on `to`, keeping each frame the
     * window draws on the way as it draws it: read on the window's afterAnimating, once the layouts have laid the parts
     * out (between two frames the height has already moved and the layouts not yet). With `parts`, checks that in every
     * frame the step's parts stay inside the panel, the body is cut while it is short, and the badge has its height at
     * rest (a badge worked out from the drawn height would shrink on the way in a cramped room). Returns the number of
     * frames on the way (away from both ends).
     */
    function follow(wizard, from, to, parts) {
        const body = bodyOf(wizard);
        const frames = [];
        const record = () => frames.push({
            height: wizard.height,
            bottom: contentBottom(wizard),
            body: body.height,
            clip: body.clip,
            bodyHeight: wizard._bodyHeight,
            badge: wizard._badgeHeight,
        });
        const window = testCase.Window.window;
        window.afterAnimating.connect(record);
        let still = 0, last = wizard.height;
        const t0 = Date.now();
        while (still < 8 && Date.now() - t0 < 2000) {
            wait(16);
            still = Math.abs(wizard.height - last) < 0.01 ? still + 1 : 0;
            last = wizard.height;
        }
        window.afterAnimating.disconnect(record);
        fuzzyCompare(wizard.height, to, 0.25, "it rests on the panel's height");
        let moving = 0;
        for (let i = 0; i < frames.length; i++) {
            const frame = frames[i];
            if (Math.abs(frame.height - from) > 0.25 && Math.abs(frame.height - to) > 0.25)
                moving += 1;
            if (parts) {
                verify(frame.bottom <= frame.height + 0.01, "frame " + i + ": the parts end at " + frame.bottom
                       + ", past the panel's edge at " + frame.height);
                if (frame.body < frame.bodyHeight - 0.5)
                    verify(frame.clip, "frame " + i + ": the body is cut while it is short of its height");
                compare(frame.badge, wizard._badgeHeight, "frame " + i + ": the badge has its height at rest");
            }
        }
        return moving;
    }

    /** Each of the next `frames` frames has the panel at its height. */
    function everyFrameAtTheTarget(wizard, frames) {
        for (let i = 0; i < frames; i++) {
            wait(16);
            compare(wizard.height, wizard._targetHeight, "frame " + i + ": no spring to the first step's panel");
        }
    }

    // -- The first step --

    function test_the_first_step_is_taken_at_once_data() {
        return [
            { tag: "roomy, after « Preparing the setup… »", cramped: false, made: false },
            { tag: "cramped, after « Preparing the setup… »", cramped: true, made: false },
            { tag: "roomy, made on it", cramped: false, made: true },
            { tag: "cramped, made on it", cramped: true, made: true },
        ];
    }

    function test_the_first_step_is_taken_at_once(data) {
        const room = data.cramped ? crampedRoom() : 0;
        let wizard;
        if (data.made) {
            wizard = createWizard(room, "wizard");
        } else {
            wizard = makeWizard(room);
            verify(!wizard._laidOut, "the small card is not the steps' panel");
            wizard.flow.phase = "wizard";
            compare(wizard.height, wizard._targetHeight, "the steps' panel at the change");
        }
        everyFrameAtTheTarget(wizard, 12);
        verify(wizard._laidOut, "laid out once the window has drawn the steps");
        compare(wizard._cramped, data.cramped);
    }

    // The panel's corners are the greeter's own, not a radius no other screen draws.
    function test_the_panel_has_the_greeter_radius() {
        const wizard = makeWizard(0);
        compare(wizard.radius, Appearance.radiusLg, "the small card's radius");
        wizard.flow.phase = "wizard";
        compare(wizard.radius, Appearance.radiusLg, "the steps' panel radius");
    }

    function test_a_frame_drawn_before_the_panel_has_a_width_does_not_lay_it_out() {
        const wizard = makeWizard(0);
        const maxWidth = wizard.maxWidth;
        wizard.maxWidth = 0;
        wizard.flow.phase = "wizard";
        wait(100);
        verify(!wizard._laidOut, "no width: its frames do not lay it out");
        wizard.maxWidth = maxWidth;
        everyFrameAtTheTarget(wizard, 12);
        verify(wizard._laidOut, "laid out once a frame is drawn with its width");
    }

    // -- A change of height --

    function test_a_change_moves_the_edge_with_the_parts_inside_data() {
        return [
            { tag: "roomy, the error line shown", cramped: false, shown: true },
            { tag: "roomy, the error line gone", cramped: false, shown: false },
            { tag: "cramped, the error line shown", cramped: true, shown: true },
            { tag: "cramped, the error line gone", cramped: true, shown: false },
        ];
    }

    function test_a_change_moves_the_edge_with_the_parts_inside(data) {
        const wizard = laidOutWizard(data.cramped ? crampedRoom() : 0);
        if (!data.shown) {
            wizard.flow.errorKey = testCase.errorKey;
            follow(wizard, wizard.height, wizard._targetHeight, false);
        }
        const from = wizard.height;
        wizard.flow.errorKey = data.shown ? testCase.errorKey : "";
        const to = wizard._targetHeight;
        verify(Math.abs(to - from) > 8, "the panel's height changes (" + from + " to " + to + ")");
        verify(follow(wizard, from, to, true) >= 5, "the edge moves over frames, not in one");
        const body = bodyOf(wizard);
        verify(!body.clip, "nothing is cut at rest");
        compare(body.height, wizard._bodyHeight, "the body has its height at rest");
    }

    function test_the_return_to_the_small_card_springs_too() {
        const wizard = laidOutWizard(0);
        const from = wizard.height;
        wizard.flow.phase = "start";
        const to = wizard._targetHeight;
        verify(to < from - 8, "the small card is shorter");
        verify(follow(wizard, from, to, false) >= 5, "the edge moves over frames, not in one");
    }

    // -- reduceMotion --

    function test_under_reduce_motion_a_new_height_is_taken_on_the_next_frames() {
        const wizard = laidOutWizard(0);
        Appearance.reduceMotion = true;
        wizard.flow.errorKey = testCase.errorKey;
        const to = wizard._targetHeight;
        tryVerify(() => Math.abs(wizard.height - to) < 0.01, 100, "at the panel's height within 100 ms");
    }
}

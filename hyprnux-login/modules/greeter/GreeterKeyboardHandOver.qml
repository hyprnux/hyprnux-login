import QtQuick
import Quickshell.Io
import "GreeterCommands.js" as Commands
import "../../services/keyboard/KeyboardLogic.js" as KeyboardLogic

/**
 * The keyboard the first-boot wizard's engine took, handed to the login's own compositor so it types on it with no
 * restart (docs/hyprnux-login.md, « Allowed commands »). `handOver(layout, variant)` runs the one `hyprctl eval`
 * there is (GreeterCommands.keyboardEvalArgv, which refuses anything but a layout and a variant of the shapes the
 * engine takes) and reads `hyprctl devices -j` back (KeyboardLogic.runsKeyboard); `done(ok)` follows, once per
 * `handOver`: true only when the eval exited 0 and answered exactly `ok`, and every keyboard the compositor lists now
 * runs that layout and variant with no model and no option. A value refused, a hand-over already running, an exit
 * code, an answer or a read-back that is anything else: false, and the wizard starts the greeter again on the
 * keyboard the engine rendered. A command that cannot start never answers: the wizard's own deadline ends the wait.
 * Nothing else runs here, and no text but the two values given reaches a command.
 */
QtObject {
    id: root

    /** The answer to a `handOver`: the compositor runs the keyboard handed over (true), or does not (false). */
    signal done(bool ok)

    /**
     * Hands the compositor `layout` / `variant` (the wizard's values, sent to the engine and accepted by it). The
     * parameters are not typed: QML would turn a value that is not a string into one before it is checked.
     */
    function handOver(layout, variant) {
        let argv = Commands.keyboardEvalArgv(layout, variant);
        if (argv === null || root._asked !== null) {
            root.done(false);
            return;
        }
        root._asked = { layout: layout, variant: variant };
        root._eval.command = argv;
        root._eval.running = true;
    }

    // -- Internal --

    /** The keyboard handed over and not answered yet ({ layout, variant }); null when no hand-over runs. */
    property var _asked: null

    function _answer(ok: bool) {
        root._asked = null;
        root.done(ok);
    }

    readonly property Process _eval: Process {
        stdout: StdioCollector { id: _evalOut }

        onExited: (exitCode, exitStatus) => {
            if (exitCode !== 0 || !Commands.keyboardEvalOk(_evalOut.text)) {
                root._answer(false);
                return;
            }
            root._readBack.command = KeyboardLogic.devicesArgv();
            root._readBack.running = true;
        }
    }

    readonly property Process _readBack: Process {
        stdout: StdioCollector { id: _readBackOut }

        onExited: (exitCode, exitStatus) => {
            let asked = root._asked;
            root._answer(exitCode === 0 && asked !== null && KeyboardLogic.runsKeyboard(_readBackOut.text, asked.layout, asked.variant));
        }
    }
}

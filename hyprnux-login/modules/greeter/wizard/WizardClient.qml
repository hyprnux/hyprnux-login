import QtQuick
import Quickshell.Io
import "WizardProtocol.mjs" as Protocol

/**
 * The wizard's socket client (docs/first-boot-wizard.md, "Channel"; the
 * format is WizardProtocol's). One request in flight at a time: `request()`
 * connects to `socketPath`, writes the request line, reads ONE reply line,
 * disconnects, and emits one `replied(op, result)` with the parsed result
 * (WizardProtocol.parseReply, or its `invalid-reply` and `timeout` failures).
 *
 * The deadline is `timeoutMs`, or the one a request names (`request()`'s
 * `limitMs`: each operation has its own, WizardProtocol.timeLimitMs).
 *
 * `socketPath` comes from the caller (greeter.json `firstBoot.socket`); this
 * component never computes or defaults one, and refuses to run without a
 * plain absolute path.
 *
 * The request is built by WizardProtocol and arrives as a line; a password
 * in it lives in memory the few moments it takes to connect and write.
 * QML strings cannot be wiped, so the line sits in one property until the
 * write, which clears it at once, and nowhere else (the engine's own copy
 * is wiped; the greeter's swap must be encrypted or zram). Nothing is
 * logged, trimmed or kept after the reply.
 *
 * The reply is read before it is complete: the socket's data is looked at as
 * it arrives, and more than WizardProtocol.MAX_REPLY_BYTES without a newline
 * ends the request with `invalid-reply` instead of waiting for one. Bytes
 * after the first newline are never read. A fresh socket serves each request,
 * so no state outlives it.
 */
QtObject {
    id: root

    /** The engine's socket (greeter.json `firstBoot.socket`). */
    property string socketPath: ""
    /** The deadline from the call to the reply, in ms, for a request that names none. The design says 10 s. */
    property int timeoutMs: 10000
    /** True from an accepted `request()` until its `replied`. */
    readonly property bool busy: root._active

    /** The one answer of a request: `op` as given, `result` as WizardProtocol makes it. */
    signal replied(string op, var result)

    /**
     * Starts one request: `op` is one of WizardProtocol.OPERATIONS, `line` the
     * request line a WizardProtocol builder returned, `want` what a `catalog`
     * reply must answer (`{kind}` or `{kind: "variants", layout}`), `limitMs`
     * the deadline of this request (a number over 0; else `timeoutMs`).
     * Returns false, and does nothing, when a request is in flight (a second
     * call is refused, never queued), when `line` is not a line, or when
     * `socketPath` is not a plain absolute path.
     */
    function request(op: string, line: string, want: var, limitMs: var): bool {
        if (root._active || typeof line !== "string" || line.length === 0 || line[line.length - 1] !== "\n")
            return false;
        if (!Protocol.isSocketPath(root.socketPath)) return false;
        root._active = true;
        root._op = op;
        root._want = want === undefined ? null : want;
        root._pending = line;
        root._up = false;
        root._timer.interval = typeof limitMs === "number" && limitMs > 0 ? limitMs : root.timeoutMs;
        root._timer.restart();
        const socket = root._socketComponent.createObject(root, { path: root.socketPath });
        if (socket === null) {
            root._clear();
            return false;
        }
        root._socket = socket;
        socket.connected = true;
        return true;
    }

    // -- Internal --

    property bool _active: false
    property string _op: ""
    property var _want: null
    /** The request line from `request()` to its write. Empty the rest of the time. */
    property string _pending: ""
    /** True once the socket reported it was connected. */
    property bool _up: false
    property var _socket: null

    function _write(socket) {
        const line = root._pending;
        root._pending = "";
        socket.write(line);
        socket.flush();
    }

    function _onState(socket) {
        if (socket !== root._socket) return;
        if (socket.connected) {
            root._up = true;
            if (root._pending !== "") root._write(socket);
        } else if (root._up) {
            // Closed after connecting and before a whole reply: nothing answered.
            root._finish(Protocol.failure("invalid-reply"));
        }
    }

    function _onError(socket) {
        // Before the connection, nobody is there to answer. After it, the
        // disconnect (or the deadline) ends the request.
        if (socket === root._socket && !root._up) root._finish(Protocol.failure("timeout"));
    }

    function _onData(socket, text) {
        if (socket !== root._socket) return;
        const end = text.indexOf("\n");
        if (end >= 0) {
            root._finish(Protocol.parseReply(text.slice(0, end), root._op, root._want));
            return;
        }
        // No newline yet: bytes are at least the UTF-16 units and at most three times as many.
        const limit = Protocol.MAX_REPLY_BYTES;
        if (text.length > limit) {
            root._finish(Protocol.failure("invalid-reply"));
        } else if (text.length * 3 > limit) {
            const size = Protocol.measure(text);
            if (size === null || size.bytes > limit) root._finish(Protocol.failure("invalid-reply"));
        }
    }

    /** Forgets the request: its line, its socket (closed and destroyed), its deadline. */
    function _clear() {
        root._timer.stop();
        const socket = root._socket;
        root._active = false;
        root._op = "";
        root._want = null;
        root._pending = "";
        root._up = false;
        root._socket = null;
        if (socket !== null) {
            socket.connected = false;
            socket.destroy();
        }
    }

    function _finish(result) {
        if (!root._active) return;
        const op = root._op;
        root._clear();
        root.replied(op, result);
    }

    property Timer _timer: Timer {
        repeat: false
        onTriggered: root._finish(Protocol.failure("timeout"))
    }

    /** One socket per request: a failed connection leaves a Quickshell socket unusable. */
    property Component _socketComponent: Component {
        Socket {
            id: socket
            onConnectedChanged: root._onState(socket)
            onError: root._onError(socket)
            parser: StdioCollector {
                waitForEnd: false
                onDataChanged: root._onData(socket, text)
            }
        }
    }
}

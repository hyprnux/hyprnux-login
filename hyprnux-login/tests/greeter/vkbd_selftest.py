#!/usr/bin/env python3
"""Self-test of vkbd.py on a real compositor, with no greeter: sway (the container bench's), a witness window.

    python3 -I vkbd_selftest.py --wayland /run/user/1000/wayland-1 --sway-ipc /run/user/1000/sway-ipc.1000.N.sock

Run by tests/greeter-bench/entrypoint.sh before guard.sh, its lines in the TAP output as comments; a failure stops
the bench before any scenario. tests/run.sh runs the part that needs no compositor (test_vkbd.py).

It starts `vkbd.py serve`, then the witness (`qs -p fixtures/keyboard-witness.qml`, a focused item that logs each
key and each change of its focus), sends the batches the driver sends (an answer and its Return, the next answer
right after, the named keys, Caps Lock twice, every character of the keymap), a batch holding a character outside
the keymap, then one more answer. It proves: sway lists exactly one keyboard more from the start of the sequence
to its end and drops none in between (its input list, and its input events: sway sends "removed" for a virtual
keyboard, not "added"), the witness got every key in order and never lost the focus, the batch outside the keymap
was refused and nothing of it typed, and the keyboard went once stopped. Everything typed is a fixed test string.
One line per check, `ok NAME` or `FAIL NAME: detail`; exit 1 on any failure. The scratch folder is under
$XDG_RUNTIME_DIR.
"""
import argparse
import json
import os
import re
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import threading

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import vkbd  # noqa: E402

WITNESS = os.path.join(HERE, "fixtures", "keyboard-witness.qml")
WAIT = 30.0

SEQUENCE = [
    [["text", "user"], ["key", "Return"]],
    [["text", "9"], ["key", "Return"]],
    [["key", "Tab"], ["key", "Down"], ["key", "Up"], ["key", "Escape"], ["key", "BackSpace"]],
    [["key", "Caps_Lock"]],
    [["key", "Caps_Lock"]],
    [["text", vkbd.TEXT]],
]
OUTSIDE = [["text", "us"], ["text", "!"]]
AFTER = [["text", "9"], ["key", "Return"]]
QT_KEY = {"Return": 0x01000004, "Tab": 0x01000001, "Down": 0x01000015, "Up": 0x01000013, "Escape": 0x01000000,
          "BackSpace": 0x01000003, "Caps_Lock": 0x01000024}

IPC = struct.Struct("=6sII")
IPC_SUBSCRIBE = 2
IPC_GET_INPUTS = 100
IPC_INPUT_EVENT = 0x80000015
ANSI = re.compile(r"\x1b\[[0-9;]*m")

failures = 0


def report(name, good, detail=""):
    global failures
    if good:
        print("ok %s" % name, flush=True)
    else:
        failures += 1
        print("FAIL %s%s" % (name, ": " + detail if detail else ""), flush=True)


class Lines:
    """Collects what a reader gives, in a thread; wait(pred) blocks until pred(items) holds or WAIT passes."""

    def __init__(self, read):
        self.items = []
        self.cond = threading.Condition()
        threading.Thread(target=self._run, args=(read,), daemon=True).start()

    def _run(self, read):
        for item in read():
            with self.cond:
                self.items.append(item)
                self.cond.notify_all()

    def wait(self, pred):
        with self.cond:
            return self.cond.wait_for(lambda: pred(self.items), WAIT)

    def snapshot(self):
        with self.cond:
            return list(self.items)


def stream_lines(stream):
    return lambda: (ANSI.sub("", line.rstrip("\n")) for line in stream)


def _exact(sock, n):
    data = b""
    while len(data) < n:
        chunk = sock.recv(n - len(data))
        if not chunk:
            raise ConnectionError("sway closed its IPC socket")
        data += chunk
    return data


def sway_keyboards(path):
    """The identifiers of the keyboards sway lists now, sorted (one entry per keyboard)."""
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
        sock.connect(path)
        sock.sendall(IPC.pack(b"i3-ipc", 0, IPC_GET_INPUTS))
        _, n, _ = IPC.unpack(_exact(sock, IPC.size))
        inputs = json.loads(_exact(sock, n))
    return sorted(i.get("identifier", "") for i in inputs if i.get("type") == "keyboard")


def sway_input_events(path):
    """Subscribes to sway's input events; gives a reader of their payloads, once sway confirmed the subscription."""
    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    sock.connect(path)
    payload = b'["input"]'
    sock.sendall(IPC.pack(b"i3-ipc", len(payload), IPC_SUBSCRIBE) + payload)

    def message():
        _, n, kind = IPC.unpack(_exact(sock, IPC.size))
        return kind, json.loads(_exact(sock, n))

    kind, reply = message()
    if kind != IPC_SUBSCRIBE or not reply.get("success"):
        raise ConnectionError("sway refused the subscription: %r" % reply)

    def read():
        try:
            while True:
                kind, event = message()
                if kind == IPC_INPUT_EVENT:
                    yield event
        except (OSError, ValueError):
            return
    return read


def expected_keys():
    out = []
    for steps in SEQUENCE + [AFTER]:
        for kind, value in steps:
            out += [("text", c) for c in value] if kind == "text" else [("key", QT_KEY[value])]
    return out


def witness_keys(lines):
    """The witness's keys as the expectation names them: a character by its text, a named key by its Qt code."""
    out = []
    for line in lines:
        m = re.search(r"witness key (\d+) (\".*\")$", line)
        if m:
            code, text = int(m.group(1)), json.loads(m.group(2))
            out.append(("key", code) if code in QT_KEY.values() else ("text", text))
    return out


def changes(events, change):
    return [e for e in events if e.get("change") == change]


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--wayland", required=True, help="absolute compositor socket path")
    ap.add_argument("--sway-ipc", required=True, help="sway's IPC socket")
    ap.add_argument("--qs", default="qs")
    a = ap.parse_args()
    runtime = os.environ.get("XDG_RUNTIME_DIR")
    if not runtime:
        sys.exit("XDG_RUNTIME_DIR is not set: no scratch folder")
    work = tempfile.mkdtemp(prefix="vkbd-selftest-", dir=runtime)
    control = os.path.join(work, "kbd.sock")
    sway = Lines(sway_input_events(a.sway_ipc))
    before = sway_keyboards(a.sway_ipc)
    server = subprocess.Popen([sys.executable, "-I", os.path.join(HERE, "vkbd.py"), "serve", "--wayland", a.wayland,
                               "--control", control], stdin=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
    witness = None
    try:
        said = Lines(stream_lines(server.stderr))
        started = said.wait(lambda ls: any(l.startswith(("vkbd: ready:", "vkbd: stopped:")) for l in ls))
        report("the keyboard starts on the compositor", started and os.path.exists(control),
               " / ".join(said.snapshot()) or "no word from vkbd.py")
        if failures:
            return 1
        at_start = sway_keyboards(a.sway_ipc)
        new = list(at_start)
        for k in before:
            if k in new:
                new.remove(k)
        report("sway lists one keyboard more once it is ready", len(new) == 1 and len(at_start) == len(before) + 1,
               "before %r, after %r" % (before, at_start))
        if failures:
            return 1
        env = {"PATH": os.environ.get("PATH", "/usr/bin"), "HOME": os.environ.get("HOME", work),
               "XDG_RUNTIME_DIR": runtime, "WAYLAND_DISPLAY": a.wayland, "QT_QPA_PLATFORM": "wayland",
               "QS_DISABLE_CRASH_HANDLER": "1", "LANG": "C.UTF-8"}
        witness = subprocess.Popen([a.qs, "-p", WITNESS], env=env, stdin=subprocess.DEVNULL,
                                   stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        seen = Lines(stream_lines(witness.stdout))
        focused = seen.wait(lambda ls: any(l.endswith("witness focus true") for l in ls))
        report("the witness window gets the keyboard focus", focused, " / ".join(seen.snapshot()[-5:]))
        if failures:
            return 1

        client = vkbd.Client(control)
        counts = [client.send(steps) for steps in SEQUENCE]
        try:
            client.send(OUTSIDE)
            refused = "typed"
        except vkbd.Refused as e:
            refused = str(e)
        counts.append(client.send(AFTER))
        client.close()
        want = expected_keys()
        report("every batch is typed", sum(counts) == len(want), "%d keys, expected %d" % (sum(counts), len(want)))
        report("a character outside the keymap refuses its whole batch",
               refused == "character 1 of step 2 is outside the keymap", refused)
        seen.wait(lambda ls: len(witness_keys(ls)) >= len(want))
        lines = seen.snapshot()
        got = witness_keys(lines)
        report("the keys reach the witness in order, nothing of the refused batch", got == want,
               "got %r, expected %r" % (got, want))
        first = next((i for i, l in enumerate(lines) if l.endswith("witness focus true")), len(lines))
        lost = [l for l in lines[first:] if l.endswith("witness focus false")]
        report("the witness keeps the focus for the whole sequence", not lost, "%d focus losses" % len(lost))
        events = sway.snapshot()
        at_end = sway_keyboards(a.sway_ipc)
        report("one virtual keyboard for the whole sequence: none dropped, none added (sway)",
               at_end == at_start and not changes(events, "removed") and len(changes(events, "added")) <= 1,
               "keyboards at the start %r, at the end %r, input events %r" % (at_start, at_end, events))

        server.send_signal(signal.SIGTERM)
        code = server.wait(timeout=WAIT)
        gone = sway.wait(lambda es: changes(es, "removed"))
        removed = changes(sway.snapshot(), "removed")
        report("the keyboard goes once stopped",
               code == 0 and gone and len(removed) == 1 and removed[0].get("input", {}).get("identifier") == new[0]
               and sway_keyboards(a.sway_ipc) == before, "exit %s, removed %r" % (code, removed))
    except vkbd.KeyboardError as e:
        report("the keyboard answers every batch", False, str(e))
    finally:
        for proc in (witness, server):
            if proc is not None and proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
        shutil.rmtree(work, ignore_errors=True)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())

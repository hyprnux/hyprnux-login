#!/usr/bin/env python3
"""Fake first-boot engine socket for the greeter guard test (python3 stdlib only).

Speaks the wizard wire protocol (hyprnux-firstboot docs/wire-protocol.md):
one JSON object per line, UTF-8, a request of at most 4096 bytes, a closed set
of operations, every value a string, no unknown or duplicate key. One client
at a time: another one gets {"ok":false,"error":"busy"} and is closed. A
client idle for 60 s is dropped.

Replies come from a JSON script given on the command line, keyed by operation
(`catalog` by kind too: "catalog:zones", "catalog:variants"); an operation with
no entry answers {"ok":true}:

  {"status":  [ {"ok":true,"phase":"fresh","user":null,"applied":[]},
                {"ok":true,"phase":"pending-password","user":"ada","applied":[]} ],
   "catalog:zones": {"ok":true,"kind":"zones","items":[{"id":"Europe/Paris"}]},
   "apply":   {"ok":false,"error":"invalid-value"},
   "finish":  [ {"raw":"not json\\n"} ]}

An entry is a reply object, sent as one line; or {"raw": text} sent as written;
or {"close": true} (close with no reply); or {"silent": true} (no reply, the
connection stays open). A list is used in order, one entry per request of that
operation, over every connection, the last one repeating.

The log holds operation names and result codes only, never a value, a key or
any text of a request: one line per request, "op=<name> reply=<code>", where
<code> is ok, an error code, raw, close or silent. A request the grammar
refuses is logged as "op=? reply=invalid-request" and answered so.

Usage: fake-engine.py --sock PATH --script FILE --log FILE
"""
import argparse
import json
import os
import signal
import socket
import sys
import threading

MAX_REQUEST = 4096
IDLE_SECONDS = 60
LOCK = threading.Lock()
BUSY = threading.Lock()

# op -> (required keys, optional keys); `apply` and `catalog` are refined below.
GRAMMAR = {
    "status": ((), ()),
    "catalog": (("kind",), ("layout",)),
    "apply": (("step",), ("value", "layout", "variant")),
    "change_passphrase": (("new",), ("old",)),
    "create_account": (("name", "full_name"), ()),
    "set_password": (("password",), ()),
    "finish": ((), ()),
}
APPLY_KEYS = {"language": ("value",), "timezone": ("value",), "hostname": ("value",), "keyboard": ("layout", "variant")}


def log(path, op, reply):
    with LOCK, open(path, "a", encoding="utf-8") as f:
        f.write("op=%s reply=%s\n" % (op, reply))


def pairs(items):
    keys = [k for k, _ in items]
    if len(set(keys)) != len(keys):
        raise ValueError("duplicate key")
    return dict(items)


def parse(line):
    """The operation name and, for catalog, its kind; None when the grammar refuses the line."""
    if len(line) > MAX_REQUEST:
        return None
    try:
        obj = json.loads(line.decode("utf-8"), object_pairs_hook=pairs)
    except ValueError:
        return None
    if not isinstance(obj, dict) or not all(isinstance(v, str) for v in obj.values()):
        return None
    op = obj.get("op")
    if op not in GRAMMAR:
        return None
    required, optional = GRAMMAR[op]
    keys = set(obj) - {"op"}
    if op == "apply":
        step = obj.get("step")
        if step not in APPLY_KEYS:
            return None
        allowed = set(APPLY_KEYS[step]) | {"step"}
        required = {k for k in allowed if k != "variant"}
        optional = {"variant"} if step == "keyboard" else set()
        if keys - allowed:
            return None
    if op == "catalog":
        kind = obj.get("kind")
        if kind not in ("languages", "layouts", "zones", "variants"):
            return None
        required = ("kind", "layout") if kind == "variants" else ("kind",)
        optional = ()
    if not set(required) <= keys or keys - set(required) - set(optional):
        return None
    return "catalog:" + obj["kind"] if op == "catalog" else op


def entry_for(script, state, key):
    entry = script.get(key, {"ok": True})
    if isinstance(entry, list):
        index = state.get(key, 0)
        state[key] = index + 1
        entry = entry[min(index, len(entry) - 1)] if entry else {"ok": True}
    return entry


def answer(conn, entry):
    """Plays one script entry. Returns (code, keep_open)."""
    if entry.get("close"):
        return "close", False
    if entry.get("silent"):
        return "silent", True
    if "raw" in entry:
        conn.sendall(entry["raw"].encode("utf-8"))
        return "raw", True
    conn.sendall((json.dumps(entry, ensure_ascii=False, separators=(",", ":")) + "\n").encode("utf-8"))
    return ("ok" if entry.get("ok") is True else str(entry.get("error", "error"))), True


def serve(conn, script, state, logpath):
    conn.settimeout(IDLE_SECONDS)
    buf = b""
    try:
        while True:
            while b"\n" not in buf:
                if len(buf) > MAX_REQUEST:
                    break
                chunk = conn.recv(8192)
                if not chunk:
                    return
                buf += chunk
            line, _, buf = buf.partition(b"\n")
            key = parse(line)
            if key is None:
                conn.sendall(b'{"ok":false,"error":"invalid-request"}\n')
                log(logpath, "?", "invalid-request")
                return
            code, keep = answer(conn, entry_for(script, state, key))
            log(logpath, key.split(":")[0], code)
            if not keep:
                return
    except (OSError, socket.timeout):
        return


def handle(conn, script, state, logpath):
    with conn:
        if not BUSY.acquire(blocking=False):
            try:
                conn.sendall(b'{"ok":false,"error":"busy"}\n')
            except OSError:
                pass
            log(logpath, "?", "busy")
            return
        try:
            serve(conn, script, state, logpath)
        finally:
            BUSY.release()


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--sock", required=True)
    ap.add_argument("--script", required=True)
    ap.add_argument("--log", required=True)
    a = ap.parse_args()
    with open(a.script, encoding="utf-8") as f:
        script = json.load(f)
    if os.path.exists(a.sock):
        os.unlink(a.sock)
    srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    old = os.open(".", os.O_RDONLY)  # bind via the folder: long paths are fine here
    try:
        os.chdir(os.path.dirname(os.path.abspath(a.sock)))
        srv.bind(os.path.basename(a.sock))
    finally:
        os.fchdir(old)
        os.close(old)
    srv.listen(8)
    state = {}  # replies used so far per key, over every connection
    stop = threading.Event()
    for sig in (signal.SIGTERM, signal.SIGINT):
        signal.signal(sig, lambda *_: stop.set())

    def acceptor():
        while True:
            try:
                conn, _ = srv.accept()
            except OSError:
                return
            threading.Thread(target=handle, args=(conn, script, state, a.log), daemon=True).start()

    threading.Thread(target=acceptor, daemon=True).start()
    stop.wait()
    srv.close()
    os.unlink(a.sock)
    sys.exit(0)


if __name__ == "__main__":
    main()

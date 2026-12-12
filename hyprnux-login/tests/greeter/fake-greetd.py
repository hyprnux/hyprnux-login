#!/usr/bin/env python3
"""Fake greetd socket for the greeter guard test (python3 stdlib only).

Speaks the real greetd-ipc framing: a native-endian u32 length, then that many
bytes of JSON (see greetd_ipc/src/codec/sync.rs). Requests look like
  {"type":"create_session","username":"user"}
  {"type":"post_auth_message_response","response":"..."}
  {"type":"start_session","cmd":[...],"env":[...]}
  {"type":"cancel_session"}

Every request is logged as one JSON line: {"t": <epoch>, "req": {...}}.

Modes
  silent (default)  reads requests and NEVER answers. Used to prove the
                    greeter's 10 s silence rule (contract 6.6) and to observe
                    which user it asks for first.
  echo              answers create_session with a visible "Test:" prompt and
                    everything else with success. Only for self-checks.
  script            plays --script, a comma list of steps, one conversation:
                    create_session starts it, each answer goes on to the next
                    question. Steps: secret:TEXT and visible:TEXT ask a
                    question (and wait for its answer), wait:SECONDS pauses
                    before what follows (the greeter waits on greetd then),
                    success and error end it. cancel_session is answered with
                    success and ends it. Each question sent is logged
                    ({"sent": "secret"|"visible"}).

Usage: fake-greetd.py --sock PATH --log FILE [--mode silent|echo|script] [--script STEPS]
"""
import argparse
import json
import os
import signal
import socket
import struct
import sys
import threading
import time

LOCK = threading.Lock()


def log(path, **kw):
    kw["t"] = time.time()
    with LOCK, open(path, "a", encoding="utf-8") as f:
        f.write(json.dumps(kw, ensure_ascii=True) + "\n")


def read_exact(conn, n):
    buf = b""
    while len(buf) < n:
        chunk = conn.recv(n - len(buf))
        if not chunk:
            return None
        buf += chunk
    return buf


def send(conn, obj):
    body = json.dumps(obj).encode()
    conn.sendall(struct.pack("=I", len(body)) + body)  # "=": native order


def play(conn, logpath, steps, at):
    """Plays the steps from `at` until a question waits or the conversation ends; returns where it stopped."""
    while at < len(steps):
        kind, _, arg = steps[at].partition(":")
        at += 1
        if kind == "wait":
            time.sleep(float(arg))
        elif kind in ("secret", "visible"):
            send(conn, {"type": "auth_message", "auth_message_type": kind, "auth_message": arg})
            log(logpath, sent=kind)
            return at
        elif kind == "success":
            send(conn, {"type": "success"})
            return len(steps)
        elif kind == "error":
            send(conn, {"type": "error", "error_type": "auth_error", "description": "authentication failed"})
            return len(steps)
        else:
            raise ValueError("bad step: " + steps[at - 1])
    send(conn, {"type": "success"})
    return at


def handle(conn, logpath, mode, steps):
    at = None  # where the scripted conversation is (None: none open)
    with conn:
        while True:
            head = read_exact(conn, 4)
            if head is None:
                return
            (length,) = struct.unpack("=I", head)
            body = read_exact(conn, length)
            if body is None:
                return
            try:
                req = json.loads(body)
            except ValueError:
                log(logpath, bad_json=body.decode("utf-8", "replace"))
                continue
            log(logpath, req=req)
            if mode == "silent":
                continue
            if mode == "script":
                kind = req.get("type")
                if kind == "create_session":
                    at = play(conn, logpath, steps, 0)
                elif kind == "post_auth_message_response" and at is not None:
                    at = play(conn, logpath, steps, at)
                else:
                    send(conn, {"type": "success"})
                    at = None
                continue
            if req.get("type") == "create_session":
                send(conn, {"type": "auth_message",
                            "auth_message_type": "visible",
                            "auth_message": "Test:"})
            else:
                send(conn, {"type": "success"})


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--sock", required=True)
    ap.add_argument("--log", required=True)
    ap.add_argument("--mode", choices=("silent", "echo", "script"), default="silent")
    ap.add_argument("--script", default="", help="the steps of --mode script, comma separated")
    a = ap.parse_args()
    steps = [s for s in a.script.split(",") if s]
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
    log(a.log, note="listening", mode=a.mode)
    stop = threading.Event()
    for sig in (signal.SIGTERM, signal.SIGINT):
        signal.signal(sig, lambda *_: stop.set())

    def acceptor():
        while True:
            try:
                conn, _ = srv.accept()
            except OSError:
                return
            threading.Thread(target=handle, args=(conn, a.log, a.mode, steps),
                             daemon=True).start()

    threading.Thread(target=acceptor, daemon=True).start()
    stop.wait()
    sys.exit(0)


if __name__ == "__main__":
    main()

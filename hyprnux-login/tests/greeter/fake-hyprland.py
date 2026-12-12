#!/usr/bin/env python3
"""Fake Hyprland IPC for the greeter guard test (python3 stdlib only).

Serves the two sockets Quickshell.Hyprland looks for, in
  <dir> = $XDG_RUNTIME_DIR/hypr/$HYPRLAND_INSTANCE_SIGNATURE/
    .socket.sock   request socket: one request per connection, one reply, close
    .socket2.sock  event socket: newline-separated "name>>data" lines (read only)

Every request is logged VERBATIM as one JSON line, so the test can prove the
greeter sent nothing but read-only queries and the one allowed dpms dispatch:
    {"t": 1712.5, "sock": "req", "request": "dispatch hl.dsp.dpms({ action = \"off\" })"}

Quickshell sends "j/status" first (to see whether the config is Lua), then
"j/monitors", "j/workspaces", "j/clients", and "dispatch <expr>" for
Hyprland.dispatch(). It writes the request and waits, without closing its
side, so we read once and answer at once. The greeter's /usr/bin/hyprctl
calls come here too: "j/devices" (one fake keyboard), "j/plugin list",
"/switchxkblayout all <target>", and the one eval the first-boot wizard hands a keyboard over with,
"/eval hl.config({ input = { kb_layout = \"fr\", kb_variant = \"\" } })": answered "ok", and the keyboard
"devices" lists is that one from then on (its model and options empty), as the compositor's is.

Usage: fake-hyprland.py --dir DIR --log FILE [--emit LINE ...] [--emit-delay S]
                        [--witness TOKEN] [--plugin NAME ...] [--refuse-eval]
  --emit LINE   event line to send to each event client after it connects
                (e.g. 'activelayout>>fake-kbd,English (US)')
  --witness TOKEN
                answer "version" with TOKEN as its "commit", so the guard can
                tell this fake's answer from any real Hyprland's
  --plugin NAME answer "plugin list" with a plugin of that name (lowercase letters,
                digits and "-"), as the Hyprland that really draws the greeter
                has it (a capture whose compositor loads hyprglass); none by default
  --refuse-eval answer the keyboard eval "unknown request" and leave the keyboard as it is: the
                compositor that cannot be handed a keyboard (the greeter then starts again on it)
Stops on SIGTERM/SIGINT.
"""
import argparse
import json
import os
import re
import signal
import socket
import sys
import threading
import time

LOG_LOCK = threading.Lock()
WITNESS = None
REFUSE_EVAL = False
PLUGINS = []
PLUGIN_NAME = re.compile(r"[a-z0-9-]{1,64}")

# The one eval the greeter may send (hyprnux-shell GreeterCommands.keyboardEvalArgv): nothing else is taken.
EVAL_RE = re.compile(r'eval hl\.config\(\{ input = \{ kb_layout = "([a-z0-9_]{1,32})", '
                     r'kb_variant = "([A-Za-z0-9_-]{0,32})" \} \}\)')
KEYBOARD_LOCK = threading.Lock()

# The greeter's keyboard: two layouts, the first in use, Caps Lock off.
KEYBOARD = {"address": "0x1", "name": "fake-kbd", "rules": "", "model": "",
            "layout": "us,fr", "variant": ",", "options": "",
            "active_keymap": "English (US)", "capsLock": False, "numLock": False,
            "main": True}


def log(path, **kw):
    kw["t"] = time.time()
    with LOG_LOCK, open(path, "a", encoding="utf-8") as f:
        f.write(json.dumps(kw, ensure_ascii=True) + "\n")


def reply_for(request):
    """Plausible answers. Empty lists on purpose: no real screen data."""
    if request.startswith("dispatch "):
        return "ok"
    cmd = request.split("/", 1)[1] if "/" in request else request
    cmd = cmd.strip()
    if cmd == "status":
        return json.dumps({"configProvider": "lua"})
    if cmd == "version":
        answer = {"branch": "fake", "version": "0.0.0", "tag": "fake"}
        if WITNESS is not None:
            answer["commit"] = WITNESS
        return json.dumps(answer)
    if cmd == "devices":
        with KEYBOARD_LOCK:
            keyboard = dict(KEYBOARD)
        return json.dumps({"mice": [], "keyboards": [keyboard], "tablets": [],
                           "touch": [], "switches": []})
    taken = None if REFUSE_EVAL else EVAL_RE.fullmatch(cmd)
    if taken:
        with KEYBOARD_LOCK:
            KEYBOARD.update(layout=taken.group(1), variant=taken.group(2), model="", options="",
                            active_keymap=taken.group(1))
        return "ok"
    if cmd.startswith("switchxkblayout "):
        return "ok"
    if cmd == "plugin list":
        return json.dumps([{"name": name, "author": "fake", "handle": "0", "version": "0.0.0",
                            "description": "stand-in"} for name in PLUGINS])
    if cmd in ("monitors", "monitors all", "workspaces", "clients", "layers",
               "binds", "layouts"):
        return "[]"
    if cmd in ("activewindow", "activeworkspace"):
        return "{}"
    return "unknown request"


def serve_requests(srv, logpath):
    while True:
        try:
            conn, _ = srv.accept()
        except OSError:
            return
        threading.Thread(target=handle_request, args=(conn, logpath),
                         daemon=True).start()


def handle_request(conn, logpath):
    with conn:
        conn.settimeout(1.0)
        data = b""
        try:
            data = conn.recv(65536)
            conn.settimeout(0.05)  # gather a split request, if any
            while True:
                more = conn.recv(65536)
                if not more:
                    break
                data += more
        except (socket.timeout, OSError):
            pass
        request = data.decode("utf-8", "replace")
        log(logpath, sock="req", request=request)
        try:
            conn.sendall(reply_for(request).encode())
        except OSError:
            pass


def serve_events(srv, logpath, emits, delay):
    while True:
        try:
            conn, _ = srv.accept()
        except OSError:
            return
        log(logpath, sock="event", note="client connected")
        threading.Thread(target=handle_event_client,
                         args=(conn, logpath, emits, delay), daemon=True).start()


def handle_event_client(conn, logpath, emits, delay):
    # The event socket is read only for the client. Anything it writes is
    # logged as a violation-worthy request.
    time.sleep(delay)
    for line in emits:
        try:
            conn.sendall((line + "\n").encode())
        except OSError:
            return
        log(logpath, sock="event", note="emitted", line=line)
    conn.settimeout(None)
    try:
        while True:
            data = conn.recv(4096)
            if not data:
                return
            log(logpath, sock="req", request=data.decode("utf-8", "replace"),
                via="event-socket")
    except OSError:
        return


def listen(path):
    if os.path.exists(path):
        os.unlink(path)
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    # bind through the folder so a long absolute path (sun_path is 108 bytes)
    # does not stop the fake; clients still need a short enough path.
    old = os.open(".", os.O_RDONLY)
    try:
        os.chdir(os.path.dirname(path))
        s.bind(os.path.basename(path))
    finally:
        os.fchdir(old)
        os.close(old)
    s.listen(16)
    return s


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--dir", required=True)
    ap.add_argument("--log", required=True)
    ap.add_argument("--emit", action="append", default=[])
    ap.add_argument("--emit-delay", type=float, default=1.0)
    ap.add_argument("--witness")
    ap.add_argument("--plugin", action="append", default=[])
    ap.add_argument("--refuse-eval", action="store_true")
    a = ap.parse_args()
    for name in a.plugin:
        if not PLUGIN_NAME.fullmatch(name):
            ap.error("--plugin takes a plugin name: lowercase letters, digits and -")
    global WITNESS, REFUSE_EVAL
    WITNESS = a.witness
    REFUSE_EVAL = a.refuse_eval
    PLUGINS[:] = a.plugin
    os.makedirs(a.dir, exist_ok=True)
    req = listen(os.path.join(a.dir, ".socket.sock"))
    evt = listen(os.path.join(a.dir, ".socket2.sock"))
    threading.Thread(target=serve_requests, args=(req, a.log), daemon=True).start()
    threading.Thread(target=serve_events, args=(evt, a.log, a.emit, a.emit_delay),
                     daemon=True).start()
    log(a.log, sock="req-meta", note="listening")
    stop = threading.Event()
    for sig in (signal.SIGTERM, signal.SIGINT):
        signal.signal(sig, lambda *_: stop.set())
    stop.wait()
    sys.exit(0)


if __name__ == "__main__":
    main()

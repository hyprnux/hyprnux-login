#!/usr/bin/env python3
"""Keyboard driver for the greeter guard test (python3 stdlib only).

Types into the greeter through the scenario's one virtual keyboard
(`vkbd.py serve`, reached on its control socket, --keyboard): each answer, key
or step is one batch, and the driver goes on once the compositor has handled
it. It paces itself on the greetd stand-in's log instead of fixed sleeps.
Every wait sits on inotify (the log's folder) and on a pidfd of the greeter:
the kernel wakes the driver when a log line comes or the greeter ends, never a
poll.

  --format fakegreet   LOG is fakegreet's stdout ("req: ..." / "resp: ...").
                       Answers each prompt when it arrives:
                         Secret  prompt -> the password for this attempt + Return
                         Visible prompt -> --answer + Return
                       "Attempt" = number of CreateSession requests seen; the
                       password list is indexed by it (last one repeats).
                       With --greeter-answers N, the first N Secret prompts
                       are the greeter's own (the first-boot wizard handed it
                       the password): the driver never types for them and
                       never nudges. It says so on stderr ("drive: answering
                       prompts", "drive: Secret prompt K is the greeter's"),
                       so the guard can check that nothing else was typed.
  --script STEPS       No log watching: types the steps ("text:abc,key:Return")
                       once and exits. For scenarios that type before any
                       conversation exists (the legal notice, S12).
  --format json        LOG is fake-greetd's JSON log. Only nudges the greeter
                       until the first create_session shows up, then stops.
  --await-focus        Waits until the card has the keyboard focus, then exits.
                       The ready file comes before the compositor gives it,
                       and keys typed in between are lost. The probe is Caps
                       Lock: the card answers it by running `hyprctl devices
                       -j` (fake-hyprland logs each "j/devices", --hypr-log)
                       and types nothing; once answered, a second press turns
                       Caps Lock off again. The greeter's own startup calls end
                       first: the layout event was sent and no "j/devices" came
                       for QUIET seconds.

The UI flow is not fixed by the contract, so the driver "nudges": when nothing
is pending for a few seconds it presses Return (starts the conversation of the
preselected account). After two plain nudges it also types the password first,
for a card that takes the password before it starts the conversation: the
greeter then answers that conversation's password question with it, so the
driver never types for that question. The nudge is a deadline of the wait,
not a poll of the log.

An answer can be lost: the greeter keeps its field off from a submit until it
has taken greetd's next question, and keys that come in between go nowhere
(the driver types as soon as the log shows the question, and nothing outside
the greeter says when it has taken it). So when the question the driver
answered is still the one greetd waits on at the next nudge's deadline, the
driver types the same answer again, at most --retypes times per question, of
the same kind (a visible answer into a visible question, a password into a
password question): a lost answer leaves the field empty, so the answer typed
again is the whole of it.
Assumption A1 in EXPECTATIONS.md says what the card must do for this to work.

Exit: 0 = finished (target gone, goal reached, focus seen), 3 = deadline hit
(or, with --await-focus, the target gone before the focus), 4 = a nudge
refused to type the password into a visible question (its answer typed again
--retypes times first), 5 = the keyboard refused
a batch (something outside its keymap) or could not be reached.
"""
import argparse
import ctypes
import ctypes.util
import json
import os
import re
import select
import struct
import sys
import time

import vkbd

IN_MODIFY = 0x00000002
IN_CLOSE_WRITE = 0x00000008
IN_MOVED_TO = 0x00000080
IN_CREATE = 0x00000100
FOLDER_EVENTS = IN_MODIFY | IN_CLOSE_WRITE | IN_MOVED_TO | IN_CREATE
EVENT_HEADER = struct.Struct("iIII")


def alive(pid):
    try:
        with open("/proc/%d/stat" % pid) as f:
            return f.read().rsplit(")", 1)[1].split()[0] != "Z"
    except (OSError, IndexError):
        return False


class Watcher:
    """Wakes on a change of one of `paths` (inotify on their folders, events for other files ignored) or on the
    end of process `pid` (a pidfd). wait(secs) returns after one of those, or when secs are up."""

    def __init__(self, paths, pid=None):
        libc = ctypes.CDLL(ctypes.util.find_library("c") or None, use_errno=True)
        libc.inotify_init1.argtypes = [ctypes.c_int]
        libc.inotify_add_watch.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_uint32]
        self.fd = libc.inotify_init1(os.O_NONBLOCK | os.O_CLOEXEC)
        if self.fd < 0:
            raise OSError(ctypes.get_errno(), "inotify_init1")
        self.names = {os.fsencode(os.path.basename(p)) for p in paths}
        for folder in {os.path.dirname(os.path.abspath(p)) for p in paths}:
            if libc.inotify_add_watch(self.fd, os.fsencode(folder), FOLDER_EVENTS) < 0:
                error = ctypes.get_errno()
                raise OSError(error, os.strerror(error), folder)
        self.pidfd = None
        self.ended = False
        if pid is not None:
            try:
                self.pidfd = os.pidfd_open(pid)
            except ProcessLookupError:
                self.ended = True

    def _ours(self):
        """Reads the pending events: true if one is about a watched file."""
        hit = False
        while True:
            try:
                buf = os.read(self.fd, 65536)
            except BlockingIOError:
                return hit
            off = 0
            while off + EVENT_HEADER.size <= len(buf):
                _, _, _, length = EVENT_HEADER.unpack_from(buf, off)
                name = buf[off + EVENT_HEADER.size:off + EVENT_HEADER.size + length].rstrip(b"\0")
                hit = hit or name in self.names
                off += EVENT_HEADER.size + length

    def wait(self, secs):
        """Blocks until a watched file changed, the process ended or `secs` passed."""
        end = time.monotonic() + max(0.0, secs)
        while not self.ended:
            remaining = end - time.monotonic()
            if remaining <= 0:
                return
            fds = [self.fd] + ([self.pidfd] if self.pidfd is not None else [])
            ready, _, _ = select.select(fds, [], [], remaining)
            if self.pidfd is not None and self.pidfd in ready:
                self.ended = True
            if self.fd in ready and self._ours():
                return


class Typer:
    """Types through the scenario's one virtual keyboard: each call is one batch, and returns once the compositor
    has handled its keys. vkbd.KeyboardError when the keyboard refuses the batch or cannot be reached."""

    def __init__(self, control):
        self.keyboard = vkbd.Client(control)

    def text(self, s):
        print("drive: typed %d chars" % len(s), file=sys.stderr, flush=True)
        self.keyboard.send([["text", s]])

    def key(self, name):
        print("drive: key %s" % name, file=sys.stderr, flush=True)
        self.keyboard.send([["key", name]])

    def enter(self, s):
        """`s` then Return, in one batch."""
        print("drive: typed %d chars and Return" % len(s), file=sys.stderr, flush=True)
        self.keyboard.send([["text", s], ["key", "Return"]])


def pending_question(lines):
    """The index of the last question greetd asked when it still waits for its answer, else None."""
    for i in range(len(lines) - 1, -1, -1):
        l = lines[i]
        if l.startswith(("req: PostAuthMessageResponse", "req: CancelSession", "req: CreateSession",
                         "resp: Error", "resp: Success")):
            return None
        if l.startswith("resp: AuthMessage"):
            return i
    return None


def pending_visible(lines):
    """Whether the last question greetd asked is a visible one still waiting for its answer."""
    i = pending_question(lines)
    return i is not None and "auth_message_type: Visible" in lines[i]


def read_lines(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            return f.read().splitlines()
    except OSError:
        return []


DEVICES_REQUEST = "j/devices"  # what `hyprctl devices -j` sends
QUIET = 1.0
PROBE_WAIT = 2.0


def await_focus(a, typer):
    t_end = time.monotonic() + a.deadline
    watcher = Watcher([a.hypr_log], a.pid)

    def calls():
        n = 0
        for l in read_lines(a.hypr_log):
            try:
                e = json.loads(l)
            except ValueError:
                continue
            if e.get("sock") == "req" and e.get("request") == DEVICES_REQUEST:
                n += 1
        return n

    def wait_until(check, until):
        """Waits (on the log) until check() is true or the time `until`; returns check()'s last answer."""
        while True:
            if check():
                return True
            if watcher.ended or time.monotonic() >= until:
                return False
            watcher.wait(until - time.monotonic())

    # 1. The greeter's startup reads of the keyboard are over: the layout
    #    event went out (bounded: a greeter that never listens is no reason
    #    to wait), then no new call for QUIET seconds.
    wait_until(lambda: any('"emitted"' in l for l in read_lines(a.hypr_log)), min(t_end, time.monotonic() + 10.0))
    if watcher.ended:
        return 3
    seen, since = calls(), time.monotonic()
    while time.monotonic() - since < QUIET and time.monotonic() < t_end and not watcher.ended:
        watcher.wait(since + QUIET - time.monotonic())
        n = calls()
        if n != seen:
            seen, since = n, time.monotonic()

    # 2. Caps Lock until the card answers it.
    while time.monotonic() < t_end:
        if watcher.ended or not alive(a.pid):
            return 3
        base = calls()
        typer.key("Caps_Lock")
        if wait_until(lambda: calls() > base, time.monotonic() + PROBE_WAIT):
            print("drive: the card has the keyboard focus", file=sys.stderr, flush=True)
            # The press it answered turned Caps Lock on: once more turns it off
            # (the presses before went nowhere), and its answer is awaited too.
            base = calls()
            typer.key("Caps_Lock")
            wait_until(lambda: calls() > base, time.monotonic() + PROBE_WAIT)
            return 0
    print("drive: deadline reached, the card never had the keyboard focus", file=sys.stderr)
    return 3


def main():
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--format", choices=("fakegreet", "json"))
    ap.add_argument("--log")
    ap.add_argument("--script", help="type a fixed sequence and exit, e.g. "
                    "'text:password,key:Return' (needs no log or pid)")
    ap.add_argument("--await-focus", action="store_true")
    ap.add_argument("--hypr-log", help="fake-hyprland's log (--await-focus)")
    ap.add_argument("--keyboard", required=True, help="the control socket of the scenario's keyboard (vkbd.py serve)")
    ap.add_argument("--pid", type=int, help="stop when this pid is gone")
    ap.add_argument("--passwords-stdin", action="store_true",
                    help="read the attempts' passwords from stdin's first line, comma separated (never on the "
                         "command line, which every process can read); without it the one password is \"password\"")
    ap.add_argument("--answer", default="9")
    ap.add_argument("--greeter-answers", type=int, default=0,
                    help="the first N Secret prompts are the greeter's own: never typed for, and no nudges")
    ap.add_argument("--deadline", type=float, default=60.0)
    ap.add_argument("--nudge-every", type=float, default=4.0)
    ap.add_argument("--max-nudges", type=int, default=6)
    ap.add_argument("--retypes", type=int, default=2,
                    help="how many times an answer greetd never got is typed again, per question")
    a = ap.parse_args()

    typer = Typer(a.keyboard)
    try:
        return run(ap, a, typer)
    except vkbd.KeyboardError as e:
        print("drive: keyboard: %s" % e, file=sys.stderr, flush=True)
        return 5


def run(ap, a, typer):
    if a.script:
        for step in a.script.split(","):
            kind, _, arg = step.partition(":")
            if kind == "text":
                typer.text(arg)
            elif kind == "key":
                typer.key(arg)
            else:
                ap.error("bad --script step: " + step)
        return 0
    if a.await_focus:
        if not (a.hypr_log and a.pid):
            ap.error("--await-focus needs --hypr-log and --pid")
        return await_focus(a, typer)
    if not (a.format and a.log and a.pid):
        ap.error("--format, --log and --pid are required without --script")
    passwords = sys.stdin.readline().rstrip("\n").split(",") if a.passwords_stdin else ["password"]
    t_end = time.monotonic() + a.deadline
    handled = 0
    last_progress = time.monotonic()
    nudges = 0
    creates = 0
    secrets = 0
    # Password questions the greeter answers itself: --greeter-answers, then one per password a nudge typed.
    own = a.greeter_answers
    max_nudges = 0 if a.greeter_answers > 0 else a.max_nudges
    # The answers typed, by the log line of their question: [what was typed, times typed again, its kind].
    answered = {}
    watcher = Watcher([a.log], a.pid)
    if a.format == "fakegreet":
        print("drive: answering prompts", file=sys.stderr, flush=True)

    while time.monotonic() < t_end:
        if watcher.ended or not alive(a.pid):
            return 0
        lines = read_lines(a.log)
        if a.format == "json":
            for l in lines:
                try:
                    r = json.loads(l).get("req", {})
                except ValueError:
                    continue
                if r.get("type") == "create_session":
                    return 0
        else:
            creates = sum(1 for l in lines if l.startswith("req: CreateSession"))
            if any(l.startswith("req: StartSession") for l in lines):
                # Nothing more to type: wait for qs to exit.
                watcher.wait(t_end - time.monotonic())
                continue
            for i in range(handled, len(lines)):
                l = lines[i]
                handled = i + 1
                if l.startswith("resp: AuthMessage"):
                    m = re.search(r"auth_message_type: (\w+)", l)
                    kind = m.group(1) if m else ""
                    if kind == "Secret":
                        secrets += 1
                        if secrets <= own:
                            print("drive: Secret prompt %d is the greeter's" % secrets, file=sys.stderr, flush=True)
                            continue
                    if any(x.startswith(("req: PostAuthMessageResponse", "req: CancelSession"))
                           for x in lines[i + 1:]):
                        continue  # the greeter already answered this prompt itself
                    if kind == "Secret":
                        answer = passwords[min(max(creates, 1) - 1, len(passwords) - 1)]
                    elif kind == "Visible":
                        answer = a.answer
                    else:  # Info / Error: Quickshell acknowledges these itself
                        continue
                    typer.enter(answer)
                    answered[i] = [answer, 0, kind]
                    last_progress = time.monotonic()
                elif l.startswith("resp: Error"):
                    last_progress = time.monotonic()
                    nudges = 0  # a failed attempt: nudge again for the next one
        nudge_at = last_progress + a.nudge_every
        waiting = pending_question(lines) if a.format == "fakegreet" else None
        retype = waiting is not None and waiting in answered and answered[waiting][1] < a.retypes
        if retype and time.monotonic() >= nudge_at:
            # The answer to the question greetd still waits on never reached it: typed again, never anything else.
            answered[waiting][1] += 1
            print("drive: %s question %d still waits: its answer again (%d of %d)"
                  % (answered[waiting][2], waiting + 1, answered[waiting][1], a.retypes), file=sys.stderr, flush=True)
            typer.enter(answered[waiting][0])
            last_progress = time.monotonic()
            continue
        if nudges < max_nudges and time.monotonic() >= nudge_at:
            if nudges >= 2:
                if pending_visible(lines):
                    # A nudge types the password: never into a visible question's field, where it would be sent
                    # as that question's answer. The scenario fails here, readably, instead of on an AuthError.
                    print("drive: refused: a nudge would type the password into a visible question",
                          file=sys.stderr, flush=True)
                    return 4
                typer.enter(passwords[min(creates, len(passwords) - 1)])
                # The greeter takes this password and answers the next password question with it itself.
                own = secrets + 1
            else:
                typer.key("Return")
            nudges += 1
            last_progress = time.monotonic()
            continue
        until = t_end if nudges >= max_nudges and not retype else min(t_end, nudge_at)
        watcher.wait(until - time.monotonic())
    print("drive: deadline reached", file=sys.stderr)
    return 3


if __name__ == "__main__":
    sys.exit(main())

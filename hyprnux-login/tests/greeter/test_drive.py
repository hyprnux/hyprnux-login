#!/usr/bin/env python3
"""drive.py against a fakegreet log written step by step, with a stand-in for the scenario's keyboard (vkbd.py
serve) that records each batch and answers it. With --greeter-answers 1 a password question the greeter has not
answered yet in the log is never typed for, even while it is the log's last line (the race of a loaded bench), and
only the visible question's answer is typed. Without it, the same question is typed for at once. Each answer goes
with its Return in one batch, all of a run's batches through one connection to the one keyboard. An answer greetd
never got (the question is still the one it waits on at the next nudge's deadline) is typed again, at most --retypes
times, and nothing else is. A nudge never types the password while a visible question waits: it refuses and the
driver fails. A batch the keyboard refuses, or a
keyboard that cannot be reached, fails the driver (exit 5). The driver wakes on the log (inotify), never on a timer.
The scratch folder is under $XDG_RUNTIME_DIR. Run by tests/run.sh."""
import json
import os
import select
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
RUNTIME = os.environ.get("XDG_RUNTIME_DIR")


class FakeKeyboard:
    """Listens where vkbd.py serve would, records every batch and the connection it came on, answers ok (or refuses
    every batch with `refuse`)."""

    def __init__(self, path, refuse=False):
        self.server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.server.bind(path)
        self.server.listen(1)
        self.refuse = refuse
        self.batches = []       # (connection number, steps)
        self.connections = 0
        self.thread = threading.Thread(target=self._serve, daemon=True)
        self.thread.start()

    def _serve(self):
        while True:
            try:
                conn, _ = self.server.accept()
            except OSError:
                return
            self.connections += 1
            with conn, conn.makefile("rwb") as f:
                for line in f:
                    self.batches.append((self.connections, json.loads(line)["steps"]))
                    f.write(b'{"refused": "character 1 of step 1 is outside the keymap"}\n' if self.refuse
                            else json.dumps({"ok": 1}).encode() + b"\n")
                    f.flush()

    def close(self):
        self.server.close()


class Driver(unittest.TestCase):
    def setUp(self):
        if not RUNTIME:
            self.skipTest("XDG_RUNTIME_DIR is not set: no scratch folder")
        self.tmp = tempfile.TemporaryDirectory(dir=RUNTIME)
        self.dir = self.tmp.name
        self.log = os.path.join(self.dir, "fakegreet.log")
        self.control = os.path.join(self.dir, "kbd.sock")
        self.keyboard = FakeKeyboard(self.control)
        open(self.log, "w").close()
        self.target = subprocess.Popen(["sleep", "60"])
        self.drive = None

    def tearDown(self):
        self.target.kill()
        self.target.wait()
        if self.drive is not None:
            try:
                self.drive.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.drive.kill()
                self.drive.wait()
            self.drive.stderr.close()
        self.keyboard.close()
        self.tmp.cleanup()

    def start(self, *extra):
        self.drive = subprocess.Popen(
            [sys.executable, os.path.join(HERE, "drive.py"), "--format", "fakegreet", "--log", self.log,
             "--keyboard", self.control, "--pid", str(self.target.pid),
             "--deadline", "20", "--passwords-stdin", *extra],
            stdin=subprocess.PIPE, stderr=subprocess.PIPE)
        self.drive.stdin.write(b"password\n")
        self.drive.stdin.close()
        self.err = b""
        self.assertEqual(self.said(5), "drive: answering prompts")

    def said(self, secs):
        """The driver's next stderr line, or "" when it says nothing within secs. Read raw: a line already read with
        the one before it is not waited for again (select never sees what a reader buffered)."""
        end = time.monotonic() + secs
        while b"\n" not in self.err:
            remaining = end - time.monotonic()
            if remaining <= 0 or not select.select([self.drive.stderr], [], [], remaining)[0]:
                return ""
            chunk = os.read(self.drive.stderr.fileno(), 4096)
            if not chunk:
                return ""
            self.err += chunk
        line, _, self.err = self.err.partition(b"\n")
        return line.decode()

    def write(self, *lines):
        with open(self.log, "a") as f:
            f.write("".join(line + "\n" for line in lines))

    def typed(self):
        """The batches the stand-in got, once the driver is done (the greeter ends): all on one connection."""
        self.target.kill()
        self.drive.wait(timeout=10)
        self.assertLessEqual({n for n, _ in self.keyboard.batches}, {1}, "one connection to the keyboard per run")
        return [steps for _, steps in self.keyboard.batches]

    def test_the_greeters_own_password_question_is_never_typed_for(self):
        self.start("--greeter-answers", "1")
        self.write("req: CreateSession { username: \"user\" }",
                   "resp: AuthMessage { auth_message_type: Secret, auth_message: \"Password:\" }")
        self.assertEqual(self.said(5), "drive: Secret prompt 1 is the greeter's")
        # Still the log's last line, unanswered: nothing is typed, and no nudge comes (the default is every 4 s).
        self.assertEqual(self.said(6), "")
        self.assertEqual(self.keyboard.batches, [], "nothing typed for it")
        self.write("req: PostAuthMessageResponse { response: Some(\"password\") }",
                   "resp: AuthMessage { auth_message_type: Visible, auth_message: \"7 + 2:\" }")
        self.assertEqual(self.said(5), "drive: typed 1 chars and Return")
        self.assertEqual(self.typed(), [[["text", "9"], ["key", "Return"]]])

    def test_without_it_a_password_question_is_typed_for_at_once(self):
        self.start()
        self.write("req: CreateSession { username: \"user\" }",
                   "resp: AuthMessage { auth_message_type: Secret, auth_message: \"Password:\" }")
        self.assertEqual(self.said(5), "drive: typed 8 chars and Return")
        self.assertEqual(self.typed(), [[["text", "password"], ["key", "Return"]]])

    def test_a_password_typed_by_a_nudge_is_the_greeters_to_answer_with(self):
        # A card that takes the password before the conversation: two plain nudges, then the password with the third.
        self.start("--nudge-every", "0.3")
        self.assertEqual(self.said(5), "drive: key Return")
        self.assertEqual(self.said(5), "drive: key Return")
        self.assertEqual(self.said(5), "drive: typed 8 chars and Return")
        # The greeter opens the conversation with it; its password question is the log's last line for a moment.
        self.write("req: CreateSession { username: \"user\" }",
                   "resp: AuthMessage { auth_message_type: Secret, auth_message: \"Password:\" }")
        self.assertEqual(self.said(5), "drive: Secret prompt 1 is the greeter's")
        self.write("req: PostAuthMessageResponse { response: Some(\"password\") }",
                   "resp: AuthMessage { auth_message_type: Visible, auth_message: \"7 + 2:\" }")
        self.assertEqual(self.said(5), "drive: typed 1 chars and Return")
        self.assertEqual(self.typed(), [[["key", "Return"]], [["key", "Return"]],
                                        [["text", "password"], ["key", "Return"]], [["text", "9"], ["key", "Return"]]])

    def test_a_nudge_never_types_the_password_into_a_visible_question(self):
        # The visible question's answer was lost (the bench's keyboard): the nudge that would type the password refuses.
        self.start("--nudge-every", "0.3")
        self.assertEqual(self.said(5), "drive: key Return")
        self.assertEqual(self.said(5), "drive: key Return")
        self.assertEqual(self.said(5), "drive: typed 8 chars and Return")
        self.write("req: CreateSession { username: \"user\" }",
                   "resp: AuthMessage { auth_message_type: Secret, auth_message: \"Password:\" }")
        self.assertEqual(self.said(5), "drive: Secret prompt 1 is the greeter's")
        self.write("req: PostAuthMessageResponse { response: Some(\"password\") }",
                   "resp: AuthMessage { auth_message_type: Visible, auth_message: \"7 + 2:\" }")
        self.assertEqual(self.said(5), "drive: typed 1 chars and Return")
        # The answer never reaches greetd: it is typed again twice, then the next nudge would type the password into
        # the visible question.
        for n in (1, 2):
            self.assertEqual(self.said(5), "drive: Visible question 4 still waits: its answer again (%d of 2)" % n)
            self.assertEqual(self.said(5), "drive: typed 1 chars and Return")
        self.assertEqual(self.said(5), "drive: refused: a nudge would type the password into a visible question")
        self.drive.wait(timeout=10)
        self.assertEqual(self.drive.returncode, 4)
        self.assertEqual(self.typed()[-3:], [[["text", "9"], ["key", "Return"]]] * 3, "only the answer, again")

    def test_a_lost_answer_is_typed_again_once_the_question_still_waits(self):
        # The greeter answers the password question itself; the visible answer's keys come before its field is on.
        self.start("--greeter-answers", "1", "--nudge-every", "1")
        self.write("req: CreateSession { username: \"user\" }",
                   "resp: AuthMessage { auth_message_type: Secret, auth_message: \"Password:\" }")
        self.assertEqual(self.said(5), "drive: Secret prompt 1 is the greeter's")
        self.write("req: PostAuthMessageResponse { response: Some(\"password\") }",
                   "resp: AuthMessage { auth_message_type: Visible, auth_message: \"7 + 2:\" }")
        self.assertEqual(self.said(5), "drive: typed 1 chars and Return")
        self.assertEqual(self.said(5), "drive: Visible question 4 still waits: its answer again (1 of 2)")
        self.assertEqual(self.said(5), "drive: typed 1 chars and Return")
        # This time greetd gets it (before the next deadline, a second away): nothing more is typed.
        self.write("req: PostAuthMessageResponse { response: Some(\"9\") }")
        self.assertEqual(self.said(2.5), "")
        self.assertEqual(self.typed(), [[["text", "9"], ["key", "Return"]]] * 2)

    def test_a_batch_the_keyboard_refuses_fails_the_driver(self):
        self.keyboard.refuse = True
        self.start()
        self.write("req: CreateSession { username: \"user\" }",
                   "resp: AuthMessage { auth_message_type: Secret, auth_message: \"Password:\" }")
        self.assertEqual(self.said(5), "drive: typed 8 chars and Return")
        self.assertEqual(self.said(5), "drive: keyboard: character 1 of step 1 is outside the keymap")
        self.drive.wait(timeout=10)
        self.assertEqual(self.drive.returncode, 5)

    def test_a_keyboard_that_cannot_be_reached_fails_the_driver(self):
        self.keyboard.close()
        os.unlink(self.control)
        done = subprocess.run([sys.executable, os.path.join(HERE, "drive.py"), "--keyboard", self.control,
                               "--script", "key:Return"], capture_output=True, text=True, timeout=10)
        self.assertEqual(done.returncode, 5)
        self.assertIn("drive: keyboard: the keyboard cannot be reached", done.stderr)

    def test_the_driver_stops_when_the_greeter_ends(self):
        self.start("--greeter-answers", "1")
        started = time.monotonic()
        self.target.kill()
        self.drive.wait(timeout=5)
        self.assertEqual(self.drive.returncode, 0)
        self.assertLess(time.monotonic() - started, 5)


if __name__ == "__main__":
    unittest.main()

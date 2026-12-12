#!/usr/bin/env python3
"""analyze.py's socket rule (contract 6.7): every connect(2) of the strace log
is checked per address family. The run's scratch folder is under
$XDG_RUNTIME_DIR (the tests write nothing else anywhere). Run by tests/run.sh."""
import contextlib
import io
import json
import os
import re
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import analyze as a  # noqa: E402
import types  # noqa: E402

RUNTIME = os.environ.get("XDG_RUNTIME_DIR")
GREETD = "/run/greetd-1.sock"
WAYLAND = "/run/user/1000/wayland-1"
XDG = "/run/user/1001"
ENGINE = "/run/hyprnux-firstboot/wizard.sock"


def unix(path, ret="0", pid=100, fd="3<socket:[1]>"):
    return '%d connect(%s, {sa_family=AF_UNIX, sun_path="%s"}, 110) = %s' % (pid, fd, path, ret)


INET = ('100 connect(5<TCP:[1]>, {sa_family=AF_INET, sin_port=htons(53), sin_addr=inet_addr("1.1.1.1")}, 16) = '
        '-1 ENETUNREACH')
INET6 = ('100 connect(5<TCP:[1]>, {sa_family=AF_INET6, sin6_port=htons(443), sin6_flowinfo=htonl(0), '
         'inet_pton(AF_INET6, "::1", &sin6_addr), sin6_scope_id=0}, 28) = 0')
NETLINK = "100 connect(5<NETLINK:[1]>, {sa_family=AF_NETLINK, nl_pid=0, nl_groups=00000000}, 12) = 0"
ABSTRACT = '100 connect(5<socket:[1]>, {sa_family=AF_UNIX, sun_path=@"/tmp/.X11-unix/X0"}, 20) = 0'
OTHER_LINE = '100 openat(AT_FDCWD</>, "/etc/passwd", O_RDONLY|O_CLOEXEC) = 3'


class Connect(unittest.TestCase):
    def setUp(self):
        if not RUNTIME:
            self.skipTest("XDG_RUNTIME_DIR is not set: no scratch folder")
        self.tmp = tempfile.TemporaryDirectory(dir=RUNTIME)
        self.addCleanup(self.tmp.cleanup)
        self.dir = self.tmp.name

    def config(self, firstboot):
        path = os.path.join(self.dir, "greeter.json")
        body = {"version": 1}
        if firstboot is not None:
            body["firstBoot"] = firstboot
        with open(path, "w", encoding="utf-8") as f:
            json.dump(body, f)
        return path

    def run_analyzer(self, lines, firstboot=None, extra=(), with_config=True):
        log = os.path.join(self.dir, "strace.log")
        with open(log, "w", encoding="utf-8") as f:
            f.write("\n".join(lines) + "\n")
        argv = [sys.executable, os.path.join(HERE, "analyze.py"), "strace", "--log", log,
                "--ready", XDG + "/ready", "--state-dir", XDG + "/state", "--xdg", XDG, "--home", XDG + "/home",
                "--shim-dir", XDG + "/shims", "--greetd-sock", GREETD, "--wayland", WAYLAND]
        if with_config:
            argv += ["--config", self.config(firstboot)]
        proc = subprocess.run(argv + list(extra), capture_output=True, text=True, check=False)
        out = proc.stdout.splitlines()
        violations = [l for l in out if l.startswith("VIOLATION")]
        return proc.returncode, violations, [l for l in out if l.startswith("CONNECT")]

    def test_the_four_kinds_of_allowed_socket_pass_and_are_named(self):
        lines = [unix(GREETD), unix(WAYLAND), unix(XDG + "/hypr/fake-S5/.socket.sock"),
                 unix(XDG + "/hypr/fake-S5/.socket2.sock", pid=101), unix(ENGINE)]
        rc, violations, seen = self.run_analyzer(lines, firstboot={"socket": ENGINE})
        self.assertEqual((rc, violations), (0, []))
        self.assertEqual(seen, ["CONNECT " + p for p in sorted(
            [GREETD, WAYLAND, XDG + "/hypr/fake-S5/.socket.sock", XDG + "/hypr/fake-S5/.socket2.sock", ENGINE])])

    def test_the_engine_socket_is_allowed_only_when_the_config_names_it(self):
        for firstboot in (None, {}, {"socket": "/run/other.sock"}, {"socketPath": ENGINE}, {"socket": 5},
                          {"socket": "run/hyprnux-firstboot/wizard.sock"}, {"socket": "/run/../" + ENGINE}):
            rc, violations, _ = self.run_analyzer([unix(ENGINE)], firstboot=firstboot)
            self.assertEqual(rc, 1, firstboot)
            self.assertEqual(len(violations), 1, firstboot)
            self.assertIn("AF_UNIX", violations[0])
        rc, violations, _ = self.run_analyzer([unix(ENGINE)], with_config=False)
        self.assertEqual((rc, len(violations)), (1, 1), "no --config at all")

    def test_what_the_config_allows_is_that_path_only(self):
        rc, violations, _ = self.run_analyzer([unix(ENGINE + "x"), unix("/run/hyprnux-firstboot/other.sock")],
                                              firstboot={"socket": ENGINE})
        self.assertEqual((rc, len(violations)), (1, 2))

    def test_a_network_address_always_fails(self):
        for line in (INET, INET6):
            rc, violations, _ = self.run_analyzer([line], firstboot={"socket": ENGINE})
            self.assertEqual(rc, 1, line)
            self.assertEqual(len(violations), 1, line)
            self.assertIn("no network", violations[0])
        self.assertIn("AF_INET6", self.run_analyzer([INET6])[1][0])
        self.assertIn("[failed: -1]", self.run_analyzer([INET])[1][0], "a refused attempt counts too")

    def test_any_other_family_fails(self):
        rc, violations, _ = self.run_analyzer([NETLINK])
        self.assertEqual((rc, len(violations)), (1, 1))
        self.assertIn("AF_NETLINK", violations[0])
        rc, violations, _ = self.run_analyzer(['100 connect(5, {sa_family=AF_UNSPEC, sa_data="\\0\\0"}, 16) = 0'])
        self.assertEqual((rc, len(violations)), (1, 1))

    def test_a_unix_socket_off_the_list_fails(self):
        for path in ("/var/run/nscd/socket", "/run/dbus/system_bus_socket", XDG + "/bus", "/run/greetd-2.sock",
                     WAYLAND + "-1", XDG + "/hypr/fake/.socket3.sock", XDG + "/hypr/.socket.sock",
                     XDG + "/hypr/a/b/.socket.sock", "/run/user/1002/hypr/fake/.socket.sock",
                         XDG + "/hypr/fake/.socket.sock/x",
                     XDG + "/quickshell/by-id/x/ipc.sock"):
            rc, violations, _ = self.run_analyzer([unix(path)])
            self.assertEqual((rc, len(violations)), (1, 1), path)
            self.assertIn("AF_UNIX", violations[0], path)

    def test_an_abstract_socket_fails(self):
        rc, violations, _ = self.run_analyzer([ABSTRACT])
        self.assertEqual((rc, len(violations)), (1, 1))
        self.assertIn("@", violations[0])

    def test_a_path_that_walks_out_does_not_pass_as_an_allowed_one(self):
        rc, violations, _ = self.run_analyzer([unix(XDG + "/hypr/fake/../../../../etc/x.sock"), unix(GREETD + "/../x")])
        self.assertEqual((rc, len(violations)), (1, 2))

    def test_a_failed_connect_to_a_forbidden_path_counts(self):
        rc, violations, _ = self.run_analyzer([unix("/var/run/nscd/socket",
            ret="-1 ENOENT (No such file or directory)")])
        self.assertEqual(rc, 1)
        self.assertIn("[failed: -1]", violations[0])

    def test_an_allowed_connect_that_failed_is_still_allowed(self):
        rc, violations, _ = self.run_analyzer([unix(GREETD, ret="-1 ECONNREFUSED (Connection refused)")])
        self.assertEqual((rc, violations), (0, []))

    def test_the_line_shapes_strace_prints(self):
        lines = ['100 connect(3, {sa_family=AF_UNIX, sun_path="%s"}, 110 <unfinished ...>' % GREETD,
                 "100 <... connect resumed>) = 0",
                 unix(WAYLAND, fd="4<UNIX:[1->2]>"), unix(WAYLAND, fd="AT_FDCWD")]
        rc, violations, seen = self.run_analyzer(lines)
        self.assertEqual((rc, violations), (0, []))
        self.assertEqual(seen, ["CONNECT " + p for p in sorted([GREETD, WAYLAND])])

    def test_every_connect_of_a_run_is_judged_and_the_other_checks_go_on(self):
        lines = [unix(GREETD), INET, OTHER_LINE,
            '100 openat(AT_FDCWD</>, "/etc/shadow", O_WRONLY|O_CREAT, 0600) = -1 EACCES']
        rc, violations, _ = self.run_analyzer(lines)
        self.assertEqual(rc, 1)
        self.assertEqual([v.split(":")[0] for v in violations], ["VIOLATION connect not allowed by 6.7",
            "VIOLATION write outside 6.4"])

    def test_a_trace_without_any_connect_has_nothing_to_judge(self):
        rc, violations, seen = self.run_analyzer([OTHER_LINE])
        self.assertEqual((rc, violations, seen), (0, [], []))

    def test_the_positive_control(self):
        lines = [unix(GREETD), unix(WAYLAND)]
        rc, violations, _ = self.run_analyzer(lines, extra=["--expect-connect", GREETD, "--expect-connect", WAYLAND])
        self.assertEqual((rc, violations), (0, []))
        rc, violations, _ = self.run_analyzer(lines, extra=["--expect-connect", XDG + "/hypr/fake/.socket2.sock"])
        self.assertEqual(rc, 1)
        self.assertIn("connect control", violations[0])
        rc, violations, _ = self.run_analyzer([OTHER_LINE], extra=["--expect-connect", GREETD])
        self.assertEqual(rc, 1, "a trace that holds no connect proves nothing")

    def test_a_connect_to_a_forbidden_socket_is_not_a_seen_one(self):
        rc, violations, _ = self.run_analyzer([unix("/run/x.sock")], extra=["--expect-connect", "/run/x.sock"])
        self.assertEqual(rc, 1)
        self.assertEqual(len(violations), 2)


class Parsing(unittest.TestCase):
    def test_connect_target(self):
        self.assertEqual(a.connect_target('connect(3, {sa_family=AF_UNIX, sun_path="/a//b/../c"}, 110) = 0'),
            ("AF_UNIX", "/a/c"))
        self.assertEqual(a.connect_target('connect(3, {sa_family=AF_UNIX, sun_path=@"x"}, 8) = 0'), ("AF_UNIX", "@x"))
        self.assertEqual(a.connect_target("connect(3, {sa_family=AF_UNIX}, 2) = 0"), ("AF_UNIX", ""))
        self.assertEqual(a.connect_target(INET), ("AF_INET", None))
        self.assertEqual(a.connect_target("connect(3, NULL, 0) = -1 EFAULT"), (None, None))

    def test_engine_socket(self):
        self.assertIsNone(a.engine_socket(None))
        self.assertIsNone(a.engine_socket("/nonexistent/greeter.json"))


class SkipFlags(unittest.TestCase):
    """The login factors' skip flags are a 6.4 write beside the ready file, by their names in
    modules/greeter/LoginFactors.js and nowhere else."""

    READY = "/run/hyprnux-login/greeter/ready"

    def setUp(self):
        if not RUNTIME:
            self.skipTest("XDG_RUNTIME_DIR is not set: no scratch folder")
        self.tmp = tempfile.TemporaryDirectory(dir=RUNTIME)
        self.addCleanup(self.tmp.cleanup)

    def violations(self, lines):
        log = os.path.join(self.tmp.name, "strace.log")
        with open(log, "w", encoding="utf-8") as f:
            f.write("\n".join(lines) + "\n")
        argv = [sys.executable, os.path.join(HERE, "analyze.py"), "strace", "--log", log,
                "--ready", self.READY, "--state-dir", XDG + "/state", "--xdg", XDG, "--home", XDG + "/home",
                "--shim-dir", XDG + "/shims", "--greetd-sock", GREETD, "--wayland", WAYLAND]
        proc = subprocess.run(argv, capture_output=True, text=True, check=False)
        return [l for l in proc.stdout.splitlines() if l.startswith("VIOLATION")]

    @staticmethod
    def write(path):
        return '100 openat(AT_FDCWD</>, "%s", O_WRONLY|O_CREAT|O_TRUNC|O_CLOEXEC, 0666) = 3' % path

    def test_the_flags_follow_the_factor_table(self):
        with open(os.path.join(HERE, "..", "..", "modules", "greeter", "LoginFactors.js"), encoding="utf-8") as f:
            names = tuple(sorted(set(re.findall(r'skipName:\s*"([^"]+)"', f.read()))))
        self.assertEqual(names, tuple(sorted(a.SKIP_FLAGS)))

    def test_a_flag_beside_the_ready_file_passes(self):
        self.assertEqual(self.violations([self.write("/run/hyprnux-login/greeter/finger-skip"),
                                          '100 openat(AT_FDCWD</>, "/run/hyprnux-login/greeter", O_RDWR|O_TMPFILE|O_CLOEXEC, 0600) = 3',
                                          '100 linkat(AT_FDCWD</>, "/proc/self/fd/3", AT_FDCWD</>, '
                                          '"/run/hyprnux-login/greeter/finger-skip", AT_SYMLINK_FOLLOW) = 0']), [])

    def test_any_other_name_or_folder_fails(self):
        for path in ("/run/hyprnux-login/greeter/face-skip", "/run/hyprnux-login/finger-skip",
                     "/run/hyprnux-login/finger-users", "/run/hyprnux-login/greeter/finger-skip/x"):
            self.assertEqual(len(self.violations([self.write(path)])), 1, path)


HYPRCTL = "/usr/bin/hyprctl"


def lua(layout="fr", variant="bepo"):
    return 'hl.config({ input = { kb_layout = "%s", kb_variant = "%s" } })' % (layout, variant)


class KeyboardEval(unittest.TestCase):
    """The one `hyprctl eval` the greeter may run (GreeterCommands.keyboardEvalArgv): the keyboard the first-boot
    wizard's engine took, handed to the login's compositor. Its one form passes, as the process and as the request the
    compositor gets; every other eval, and every other way to write it, fails."""

    def test_the_one_form_passes_as_a_process(self):
        for layout, variant in (("fr", "bepo"), ("us", ""), ("latam", "deadtilde"), ("fr_2", "Dvorak_fr-2"), ("fr", "a--b"),
                                ("a" * 32, "A" * 32)):
            self.assertTrue(a.exec_ok(HYPRCTL, [HYPRCTL, "eval", lua(layout, variant)]), (layout, variant))

    def test_any_other_eval_fails_as_a_process(self):
        bad = [
            lua("FR"), lua("fr-ca"), lua("a" * 33), lua("", "bepo"), lua("fr", "b epo"), lua("fr", "A" * 33),
            lua("fr", "bepo") + "\n", "\n" + lua(), lua() + " ", " " + lua(), lua("fr\"", ""),
            lua("fr\" } }) os.execute(\"x\") --", ""), lua("fr", "x\" } }) os.execute(\"x\") --"),
            'hl.config({ input = { kb_layout = "fr", kb_variant = "bepo", kb_model = "pc105" } })',
            'hl.config({ input = { kb_layout = "fr", kb_variant = "bepo", kb_options = "caps:escape" } })',
            'hl.config({ input = { kb_layout = "fr" } })',
            'hl.config({ input = { kb_variant = "bepo", kb_layout = "fr" } })',
            'hl.config({ general = { kb_layout = "fr", kb_variant = "bepo" } })',
            'hl.config({ input = { kb_layout = "fr", kb_variant = "bepo" } }); os.execute("x")',
            'hl.dsp.exec_cmd("x")', 'os.execute("x")', "",
        ]
        for text in bad:
            self.assertFalse(a.exec_ok(HYPRCTL, [HYPRCTL, "eval", text]), text)

    def test_the_arguments_around_the_eval_are_fixed_too(self):
        self.assertFalse(a.exec_ok(HYPRCTL, [HYPRCTL, "eval"]))
        self.assertFalse(a.exec_ok(HYPRCTL, [HYPRCTL, "eval", lua(), "x"]))
        self.assertFalse(a.exec_ok(HYPRCTL, [HYPRCTL, "-j", "eval", lua()]))
        self.assertFalse(a.exec_ok(HYPRCTL, [HYPRCTL, "--batch", "eval " + lua()]))
        self.assertFalse(a.exec_ok(HYPRCTL, [HYPRCTL, "EVAL", lua()]))
        for other in ("keyword", "reload", "dispatch", "exec"):
            self.assertFalse(a.exec_ok(HYPRCTL, [HYPRCTL, other, lua()]), other)

    def test_hyprctl_runs_only_as_its_absolute_path(self):
        self.assertFalse(a.exec_ok("/usr/local/bin/hyprctl", ["/usr/local/bin/hyprctl", "eval", lua()]))
        self.assertFalse(a.exec_ok(HYPRCTL, ["hyprctl", "eval", lua()]))
        self.assertFalse(a.exec_ok("/usr/bin/env", ["/usr/bin/env", "hyprctl", "eval", lua()]))

    def hypr_run(self, requests):
        folder = tempfile.mkdtemp(dir=RUNTIME)
        log = os.path.join(folder, "hypr.jsonl")
        with open(log, "w", encoding="utf-8") as f:
            for request in requests:
                f.write(json.dumps({"sock": "req", "request": request}) + "\n")
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            rc = a.cmd_hypr(types.SimpleNamespace(log=log))
        return rc, out.getvalue()

    def test_the_request_the_compositor_gets_passes(self):
        rc, out = self.hypr_run(["/eval " + lua("fr", "bepo"), "/eval " + lua("us", ""), "j/devices"])
        self.assertEqual(rc, 0, out)
        self.assertIn("2 keyboard evals", out)

    def test_any_other_request_of_that_kind_fails(self):
        for request in ("/eval " + lua("FR"), "/eval " + lua() + "\n", "eval " + lua(), "j/eval " + lua(), "/eval  " + lua(),
                        '/eval hl.config({ input = { kb_layout = "fr" } })', "/eval os.execute(\"x\")", "/eval ",
                        "/keyword input:kb_layout fr", "/reload", "dispatch hl.dsp.exec_cmd(\"x\")"):
            rc, out = self.hypr_run([request])
            self.assertEqual(rc, 1, request)
            self.assertIn("VIOLATION", out)


if __name__ == "__main__":
    unittest.main()

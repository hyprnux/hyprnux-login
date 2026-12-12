#!/usr/bin/env python3
"""Log analysers for the greeter guard test (python3 stdlib only).

  analyze.py strace  --log F --ready P --state-dir D --xdg D --home D
                     --shim-dir D [--allow-write GLOB ...] [--forbid TOKEN ...]
      Reads an `strace -f -o F` log (needs -y, -s 4096 and the %file class,
      see guard.sh) and checks contract 6.4 (writes) and 6.7 (processes).
      Prints one "VIOLATION ..." line per problem; exit 1 if any.
      --forbid TOKEN: also violation if ANY traced file syscall names a path
      containing TOKEN (used by S10 for avatar paths, S15 for last-session).
      Prints "SEEN <token>" for tokens given with --seen (positive control).
      --forbid-write TOKEN: violation "forbidden write" if a path-changing
      syscall (the ones the write check looks at) names a path containing
      TOKEN, allowed or not (S17: nothing is written before PAM succeeds).
      Prints "SEENWRITE <token>" / "NOTSEENWRITE <token>" for --seen-write.
      Sockets (contract 6.7): with `connect` in the trace, every connect(2) is
      checked per address family. AF_UNIX only to --greetd-sock, --wayland,
      Hyprland's two instance sockets (<--xdg>/hypr/<signature>/.socket.sock and
      .socket2.sock) and the engine socket named by `firstBoot.socket` in
      --config (the greeter.json of the run); an abstract or any other path
      fails. AF_INET and AF_INET6 always fail (the greeter has no network),
      and so does any other family. A failed attempt counts. Prints
      "CONNECT <allowed path>" once per allowed socket seen, and one
      "VIOLATION connect not allowed by 6.7: ..." per problem.
      --expect-connect PATH: violation unless the trace holds an allowed connect
      to PATH (the positive control: a connect rule that sees nothing proves
      nothing).

  analyze.py hypr --log F
      Checks the fake-hyprland request log against contract 6.7.

  analyze.py creates LOG        usernames of create_session, one per line
  analyze.py first-create-ts LOG  epoch of the first create_session (or exit 1)
  analyze.py fakegreet LOG      summary of a fakegreet stdout log (key=value)
  analyze.py delta A B          B - A in seconds, e.g. 10.42
  analyze.py accounts --passwd F --shells F [--uid-min N --uid-max N]
      The accounts the greeter lists (same rules as modules/greeter/UserList.js),
      in its order, one per line. Used when there is no bwrap and the bench's
      own /etc/passwd is the user list. --valid-only keeps the names that
      last-user and avatars accept (lowercase account names, at most 32 chars).
  analyze.py avatars-config --template F --out F --map OLD=NEW ...
      Copies greeter.avatars-bad.json with its account keys renamed (a path
      that ends in the old name or old name + ".png" follows the key).
"""
import argparse
import fnmatch
import json
import os
import re
import sys

# --- strace line parsing ----------------------------------------------------

LINE_RE = re.compile(r"^(\d+)\s+(\+\+\+ exited|[a-z_0-9]+\()(.*)$")


def split_args(s):
    """Split a strace argument string at top-level commas."""
    out, cur, depth, i, n = [], [], 0, 0, len(s)
    while i < n:
        c = s[i]
        if c == '"':
            j = i + 1
            while j < n and s[j] != '"':
                j += 2 if s[j] == "\\" else 1
            j += 1
            while j < n and s[j] == ".":  # "..." truncation marker
                j += 1
            cur.append(s[i:j])
            i = j
            continue
        if c == "<" and cur and cur[-1:] and (cur[-1][-1:].isalnum() or cur[-1][-1:] == "_") and depth == 0:
            j = s.find(">", i)  # -y fd annotation: 3</path>
            if j != -1:
                cur.append(s[i:j + 1])
                i = j + 1
                continue
        if c in "[{(":
            depth += 1
        elif c in "]})":
            depth -= 1
        if c == "," and depth == 0:
            out.append("".join(cur).strip())
            cur = []
        else:
            cur.append(c)
        i += 1
    if cur or out:
        out.append("".join(cur).strip())
    return out


def unquote(a):
    """'"abc\\n"' -> 'abc\n'. Returns None for NULL or non-strings."""
    if not a.startswith('"'):
        return None
    end = a.rfind('"')
    body = a[1:end]
    try:
        return bytes(body, "latin-1").decode("unicode_escape")
    except Exception:
        return body


def parse_list(a):
    """'["a", "b"]' -> ['a', 'b']."""
    a = a.strip()
    if not (a.startswith("[") and "]" in a):
        return []
    inner = a[1:a.rfind("]")]
    return [unquote(x) for x in split_args(inner) if x.startswith('"')]


def ret_of(rest):
    m = re.search(r"\)\s+=\s+(-?\d+|\?)", rest)
    return m.group(1) if m else None


def args_of(rest):
    k = rest.find(" <unfinished ...>")
    if k != -1:
        return rest[:k]
    k = rest.rfind(") = ")
    return rest[:k] if k != -1 else rest.rstrip(")")


# --- what mutates a path ----------------------------------------------------
# name -> (list of (dirfd_index or None, path_index), flag_index or None)
MUTATORS = {
    "open": ([(None, 0)], 1), "openat": ([(0, 1)], 2), "openat2": ([(0, 1)], 2),
    "creat": ([(None, 0)], None),
    "mkdir": ([(None, 0)], None), "mkdirat": ([(0, 1)], None),
    "rename": ([(None, 0), (None, 1)], None),
    "renameat": ([(0, 1), (2, 3)], None), "renameat2": ([(0, 1), (2, 3)], None),
    "unlink": ([(None, 0)], None), "unlinkat": ([(0, 1)], None),
    "rmdir": ([(None, 0)], None),
    "link": ([(None, 1)], None), "linkat": ([(2, 3)], None),
    "symlink": ([(None, 1)], None), "symlinkat": ([(1, 2)], None),
    "truncate": ([(None, 0)], None),
    "chmod": ([(None, 0)], None), "fchmodat": ([(0, 1)], None),
    "fchmodat2": ([(0, 1)], None),
    "chown": ([(None, 0)], None), "lchown": ([(None, 0)], None),
    "fchownat": ([(0, 1)], None),
    "mknod": ([(None, 0)], None), "mknodat": ([(0, 1)], None),
    "setxattr": ([(None, 0)], None), "lsetxattr": ([(None, 0)], None),
    "removexattr": ([(None, 0)], None), "lremovexattr": ([(None, 0)], None),
    "utimensat": ([(0, 1)], None), "futimesat": ([(0, 1)], None),
    "utimes": ([(None, 0)], None), "utime": ([(None, 0)], None),
    "mount": ([(None, 1)], None), "umount2": ([(None, 0)], None),
}
WRITE_FLAGS = re.compile(r"\bO_(WRONLY|RDWR|CREAT|TRUNC|APPEND|TMPFILE)\b")
DIRFD_RE = re.compile(r"^(?:-?\d+|AT_FDCWD)<(.*)>$")  # strace -y prints 3</dir> and AT_FDCWD</cwd>


def resolve(args, dirfd_idx, path_idx, cwd):
    if path_idx >= len(args):
        return None
    p = unquote(args[path_idx])
    if p is None:
        return None
    if p.startswith("/"):
        return os.path.normpath(p)
    base = cwd
    if dirfd_idx is not None and dirfd_idx < len(args):
        d = args[dirfd_idx]
        m = DIRFD_RE.match(d)
        if m:
            base = m.group(1)
        elif d != "AT_FDCWD":
            return "<unresolved dirfd %s>/%s" % (d, p)
    return os.path.normpath(os.path.join(base, p))


# --- sockets (contract 6.7) -------------------------------------------------

FAMILY_RE = re.compile(r"\bsa_family=(AF_[A-Z0-9_]+)")
SUN_PATH_RE = re.compile(r'\bsun_path=(@?)("(?:[^"\\]|\\.)*")')


def connect_target(rest):
    """(family, path) of a connect(2) line's address: `path` is the AF_UNIX
    filesystem path, "@name" for an abstract one, None for another family (or
    an address strace did not print)."""
    m = FAMILY_RE.search(rest)
    if not m:
        return None, None
    family = m.group(1)
    if family != "AF_UNIX":
        return family, None
    p = SUN_PATH_RE.search(rest)
    if not p:
        return family, ""
    name = unquote(p.group(2)) or ""
    if p.group(1):
        return family, "@" + name
    return family, os.path.normpath(name) if name else ""


def engine_socket(config_path):
    """`firstBoot.socket` of the run's greeter.json when it is an absolute
    path without `..`, else None (no wizard: nothing is allowed in its place)."""
    if not config_path:
        return None
    try:
        with open(config_path, encoding="utf-8") as f:
            cfg = json.load(f)
        path = cfg["firstBoot"]["socket"]
    except (OSError, ValueError, KeyError, TypeError):
        return None
    if not isinstance(path, str) or not path.startswith("/") or ".." in path.split("/"):
        return None
    return os.path.normpath(path)


def connect_allowed(path, allowed, hypr_re):
    return path in allowed or bool(hypr_re.match(path))


# --- the strace check -------------------------------------------------------

ALLOWED_EXEC_BASENAMES = {"qs", "quickshell"}
SYSTEMCTL_OK = {("suspend",), ("reboot",), ("poweroff",)}
HYPRCTL = "/usr/bin/hyprctl"
HYPRCTL_FIXED = {("devices", "-j"), ("plugin", "list", "-j")}
SWITCH_RE = re.compile(r"^(next|prev|\d+)$")
# The one eval (the keyboard the first-boot wizard's engine took, handed to the login's compositor; GreeterCommands.keyboardEvalArgv):
# exactly this Lua line, with these two values and nothing else.
EVAL_LUA = r'hl\.config\(\{ input = \{ kb_layout = "[a-z0-9_]{1,32}", kb_variant = "[A-Za-z0-9_-]{0,32}" \} \}\)'
EVAL_RE = re.compile(EVAL_LUA)  # always fullmatch(): Python's "$" also matches before a trailing newline


def exec_ok(path, argv):
    """Contract 6.7: the exact process argv list, from the execve itself.
    hyprctl only as /usr/bin/hyprctl, both the file run and argv[0]: no
    PATH lookup, no other copy."""
    if not argv:
        return False
    name = os.path.basename(argv[0])
    rest = tuple(argv[1:])
    if name in ALLOWED_EXEC_BASENAMES:
        return True
    if name == "systemctl":
        return rest in SYSTEMCTL_OK
    if name == "hyprctl":
        if path != HYPRCTL or argv[0] != HYPRCTL:
            return False
        if rest in HYPRCTL_FIXED:
            return True
        if len(rest) == 2 and rest[0] == "eval":
            return bool(EVAL_RE.fullmatch(rest[1]))
        return len(rest) == 3 and rest[:2] == ("switchxkblayout", "all") \
            and bool(SWITCH_RE.match(rest[2]))
    return False


# The login factors' skip flags (modules/greeter/LoginFactors.js `skipName`), written beside the ready file before
# every createSession.
SKIP_FLAGS = ("finger-skip",)


def cmd_strace(a):
    root_allowed_exact = {a.ready, os.path.join(a.state_dir, "last-user"),
                          os.path.join(a.state_dir, "last-session")} \
        | {os.path.join(os.path.dirname(a.ready), name) for name in SKIP_FLAGS}
    # Quickshell 0.3.1's atomic write (QSaveFile) of those files: mkdir of
    # their folder (already there: EEXIST), an anonymous O_TMPFILE file in
    # it, then linkat() of that file to the allowed name (checked as a write
    # like any other link target). Seen on the OS bench, run 5.
    allowed_dirs = {os.path.normpath(os.path.dirname(p)) for p in root_allowed_exact}
    temp_re = [re.compile("^" + re.escape(p) + r"\.[A-Za-z0-9]{6}$")
               for p in root_allowed_exact]
    globs = ["/dev/dri/*", "/dev/null"] + (a.allow_write or [])
    xdg = os.path.normpath(a.xdg)
    shim_dirs = {os.path.normpath(a.shim_dir)} | {os.path.normpath(d) for d in (a.shim_alias or [])}

    def write_allowed(p):
        if p in root_allowed_exact or any(r.match(p) for r in temp_re):
            return True
        if p == xdg or p.startswith(xdg + "/"):
            return True
        return any(fnmatch.fnmatchcase(p, g) for g in globs)

    allowed_sockets = {os.path.normpath(p) for p in (a.greetd_sock, a.wayland, engine_socket(a.config)) if p}
    hypr_re = re.compile("^" + re.escape(xdg) + r"/hypr/[^/]+/\.socket2?\.sock$")
    connects = set()

    violations, notes = [], []
    ignore_pids = set()  # shim processes: their own log writes are not the greeter's
    seen_tokens = set()
    seen_writes = set()
    n_lines = 0
    with open(a.log, encoding="utf-8", errors="replace") as f:
        for raw in f:
            raw = raw.rstrip("\n")
            m = LINE_RE.match(raw)
            if not m:
                continue
            pid, head, rest = m.group(1), m.group(2), m.group(3)
            if head.startswith("+++"):
                ignore_pids.discard(pid)
                continue
            if rest.startswith("<... "):
                continue
            name = head[:-1]
            n_lines += 1
            if pid in ignore_pids:
                continue
            args = split_args(args_of(rest))
            ret = ret_of(rest)
            failed = ret is not None and ret.startswith("-")

            # every path any traced file syscall names (for --forbid / --seen)
            for tok in (a.forbid or []) + (a.seen or []):
                if tok in raw and name not in ("execve",):
                    if tok in (a.seen or []):
                        seen_tokens.add(tok)
                    if tok in (a.forbid or []):
                        violations.append("forbidden path %r touched: %s(%s)"
                                          % (tok, name, args_of(rest)[:200]))

            if name in ("execve", "execveat"):
                off = 1 if name == "execveat" else 0
                path = unquote(args[off]) if len(args) > off else None
                argv = parse_list(args[off + 1]) if len(args) > off + 1 else []
                if not exec_ok(path, argv):
                    violations.append("process not allowed by 6.7: argv=%r path=%r"
                                      % (argv, path))
                else:
                    # hyprctl is the real one, kept off the real Hyprland by the
                    # environment (guard.sh's witness): its syscalls are checked
                    # like the greeter's own.
                    base = os.path.basename(argv[0])
                    if base == "systemctl":
                        if path and os.path.dirname(path) not in shim_dirs:
                            notes.append("ran %s from %s, not the shim dir "
                                         "(contained only by the fake IPC)"
                                         % (base, path))
                        elif not failed:
                            ignore_pids.add(pid)  # shim's own bash builtin writes
                continue

            if name == "connect":
                family, path = connect_target(rest)
                where = " [failed: %s]" % ret if failed else ""
                if family == "AF_UNIX" and path and connect_allowed(path, allowed_sockets, hypr_re):
                    connects.add(path)
                elif family == "AF_UNIX":
                    violations.append("connect not allowed by 6.7: AF_UNIX %r%s" % (path or "<no path>", where))
                else:
                    violations.append("connect not allowed by 6.7: %s (the greeter has no network and "
                                      "talks to no other socket family)%s" % (family or "unknown address", where))
                continue

            if name in MUTATORS:
                targets, flag_idx = MUTATORS[name]
                if flag_idx is not None:
                    flags = args[flag_idx] if flag_idx < len(args) else ""
                    if name == "openat2":
                        flags = ",".join(args[flag_idx:])
                    if not WRITE_FLAGS.search(flags):
                        continue
                for d_idx, p_idx in targets:
                    p = resolve(args, d_idx, p_idx, a.home)
                    if p is None:
                        continue
                    for tok in (a.forbid_write or []):
                        if tok in p:
                            violations.append("forbidden write %r: %s(%s)%s"
                                              % (tok, name, p, " [failed: %s]" % ret if failed else ""))
                    for tok in (a.seen_write or []):
                        if tok in p:
                            seen_writes.add(tok)
                    if p in allowed_dirs and (name in ("mkdir", "mkdirat")
                                              or (flag_idx is not None and "O_TMPFILE" in flags)):
                        continue
                    if not write_allowed(p):
                        violations.append("write outside 6.4: %s(%s)%s"
                                          % (name, p, " [failed: %s]" % ret if failed else ""))
    for p in sorted(connects):
        print("CONNECT", p)
    for p in (a.expect_connect or []):
        if os.path.normpath(p) not in connects:
            violations.append("connect control: no connect to %s was traced, so the socket rule proves nothing" % p)
    for tok in (a.seen or []):
        print("SEEN" if tok in seen_tokens else "NOTSEEN", tok)
    for tok in (a.seen_write or []):
        print("SEENWRITE" if tok in seen_writes else "NOTSEENWRITE", tok)
    for n in sorted(set(notes)):
        print("NOTE", n)
    for v in violations:
        print("VIOLATION", v)
    print("INFO parsed %d syscalls" % n_lines)
    if n_lines == 0:
        print("VIOLATION empty or unparsable strace log (nothing was traced)")
        return 1
    return 1 if violations else 0


# --- Hyprland IPC check -----------------------------------------------------

READ_CMDS = {"monitors", "monitors all", "workspaces", "clients", "devices",
             "activewindow", "activeworkspace", "version", "status", "layers",
             "layouts", "binds", "splash", "cursorpos", "workspacerules",
             "globalshortcuts", "descriptions", "systeminfo", "configerrors",
             "animations", "instances"}
READ_RE = re.compile(r"^(?:-?j|\[[a-z]*\])?/?([a-z]+(?: all)?)$")
DPMS = 'dispatch hl.dsp.dpms({ action = "off" })'
# What /usr/bin/hyprctl sends for the 6.7 argv (devices -j is a READ_CMDS read).
HYPRCTL_REQS = {"j/plugin list"}
SWITCH_REQ_RE = re.compile(r"^/switchxkblayout all (next|prev|\d+)$")
# What /usr/bin/hyprctl sends for the 6.7 eval argv: the same Lua line, after "/eval ".
EVAL_REQ_RE = re.compile("/eval " + EVAL_LUA)


def cmd_hypr(a):
    bad, reqs = [], []
    if os.path.exists(a.log):
        with open(a.log, encoding="utf-8") as f:
            for line in f:
                try:
                    e = json.loads(line)
                except ValueError:
                    continue
                if e.get("sock") == "req":
                    reqs.append(e["request"])
    for r in reqs:
        if r == DPMS or r in HYPRCTL_REQS or SWITCH_REQ_RE.match(r) or EVAL_REQ_RE.fullmatch(r):
            continue
        m = READ_RE.match(r)
        if m and m.group(1) in READ_CMDS:
            continue
        bad.append(r)
    for r in bad:
        print("VIOLATION Hyprland IPC request not allowed by 6.7: %r" % r)
    print("INFO %d IPC requests, %d dpms dispatches, %d keyboard evals"
          % (len(reqs), sum(1 for r in reqs if r == DPMS), sum(1 for r in reqs if EVAL_REQ_RE.fullmatch(r))))
    return 1 if bad else 0


# --- small log helpers ------------------------------------------------------

def greetd_reqs(path):
    out = []
    if not os.path.exists(path):
        return out
    with open(path, encoding="utf-8") as f:
        for line in f:
            try:
                e = json.loads(line)
            except ValueError:
                continue
            if "req" in e:
                out.append((e["t"], e["req"]))
    return out


def cmd_creates(a):
    for _, r in greetd_reqs(a.log):
        if r.get("type") == "create_session":
            print(r.get("username", ""))
    return 0


def cmd_first_create_ts(a):
    for t, r in greetd_reqs(a.log):
        if r.get("type") == "create_session":
            print("%.3f" % t)
            return 0
    return 1


def cmd_fakegreet(a):
    creates, starts, errors, cmds, envs, prompts = [], 0, 0, None, None, []
    if os.path.exists(a.log):
        for line in open(a.log, encoding="utf-8", errors="replace"):
            line = line.rstrip("\n")
            m = re.match(r'^req: CreateSession \{ username: (".*") \}$', line)
            if m:
                creates.append(json.loads(m.group(1)))
            m = re.match(r"^req: StartSession \{ cmd: (\[.*?\]), env: (\[.*\]) \}$", line)
            if m:
                starts += 1
                cmds, envs = json.loads(m.group(1)), json.loads(m.group(2))
            if line.startswith("resp: Error"):
                errors += 1
    print("creates=" + json.dumps(creates))
    print("starts=%d" % starts)
    print("errors=%d" % errors)
    print("start_cmd=" + json.dumps(cmds))
    print("start_env=" + json.dumps(envs))
    return 0


def cmd_delta(a):
    print("%.2f" % (float(a.b) - float(a.a)))
    return 0


# --- the greeter's user list (modules/greeter/UserList.js, LastUser.js) -------

ACCOUNT_RE = re.compile(r"^[a-z_][a-z0-9_-]*\$?$")  # LastUser.js, GreeterConfig.js
DENIED_SHELLS = {"nologin", "false", "git-shell"}


def eligible_accounts(passwd_text, shells_text, uid_min, uid_max):
    """UserList.parse(): uid in range, a shell listed in /etc/shells and not
    nologin/false/git-shell, sorted by lowercase display name, then name."""
    shells = {l.strip() for l in shells_text.splitlines()
              if l.strip() and not l.strip().startswith("#")}
    out = []
    for line in passwd_text.split("\n"):
        f = line.split(":")
        if line == "" or len(f) < 7:
            continue
        name, shell = f[0], f[6]
        try:
            uid = int(f[2])
        except ValueError:
            continue
        if name == "" or not uid_min <= uid <= uid_max:
            continue
        if shell not in shells or os.path.basename(shell) in DENIED_SHELLS:
            continue
        gecos = f[4].split(",")[0] if f[4] else ""
        out.append(((gecos or name).lower(), name))
    return [n for _, n in sorted(out)]


def cmd_accounts(a):
    with open(a.passwd, encoding="utf-8", errors="replace") as f:
        p = f.read()
    with open(a.shells, encoding="utf-8", errors="replace") as f:
        sh = f.read()
    for name in eligible_accounts(p, sh, a.uid_min, a.uid_max):
        if a.valid_only and not (len(name) <= 32 and ACCOUNT_RE.match(name)):
            continue
        print(name)
    return 0


def cmd_avatars_config(a):
    with open(a.template, encoding="utf-8") as f:
        cfg = json.load(f)
    ren = dict(m.split("=", 1) for m in a.map)
    old = cfg["users"]["avatars"]
    new = {}
    for key, val in old.items():
        nk = ren.get(key, key)
        for suffix in ("/" + key, "/" + key + ".png"):
            if val.endswith(suffix):
                val = val[:-len(suffix)] + suffix.replace(key, nk)
                break
        new[nk] = val
    if len(new) != len(old):
        print("avatars-config: --map made two keys collide", file=sys.stderr)
        return 1
    cfg["users"]["avatars"] = new
    with open(a.out, "w", encoding="utf-8") as f:
        json.dump(cfg, f, indent=2)
        f.write("\n")
    return 0


def main():
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("strace")
    s.add_argument("--log", required=True)
    s.add_argument("--ready", required=True)
    s.add_argument("--state-dir", required=True)
    s.add_argument("--xdg", required=True)
    s.add_argument("--home", required=True)
    s.add_argument("--shim-dir", required=True)
    s.add_argument("--shim-alias", action="append",
                   help="extra dir where a shim is bind-mounted (bwrap: /usr/bin)")
    s.add_argument("--allow-write", action="append")
    s.add_argument("--forbid", action="append")
    s.add_argument("--seen", action="append")
    s.add_argument("--forbid-write", action="append")
    s.add_argument("--seen-write", action="append")
    s.add_argument("--greetd-sock", help="GREETD_SOCK of the run: an allowed connect")
    s.add_argument("--wayland", help="the Wayland display socket (absolute): an allowed connect")
    s.add_argument("--config", help="the run's greeter.json: firstBoot.socket is an allowed connect")
    s.add_argument("--expect-connect", action="append", metavar="PATH",
                   help="violation unless an allowed connect to PATH is traced")
    s.set_defaults(fn=cmd_strace)
    h = sub.add_parser("hypr")
    h.add_argument("--log", required=True)
    h.set_defaults(fn=cmd_hypr)
    for name, fn in (("creates", cmd_creates), ("first-create-ts", cmd_first_create_ts),
                     ("fakegreet", cmd_fakegreet)):
        p = sub.add_parser(name)
        p.add_argument("log")
        p.set_defaults(fn=fn)
    ac = sub.add_parser("accounts")
    ac.add_argument("--passwd", required=True)
    ac.add_argument("--shells", required=True)
    ac.add_argument("--uid-min", type=int, default=1000)
    ac.add_argument("--uid-max", type=int, default=60000)
    ac.add_argument("--valid-only", action="store_true")
    ac.set_defaults(fn=cmd_accounts)
    av = sub.add_parser("avatars-config")
    av.add_argument("--template", required=True)
    av.add_argument("--out", required=True)
    av.add_argument("--map", action="append", default=[], metavar="OLD=NEW")
    av.set_defaults(fn=cmd_avatars_config)
    d = sub.add_parser("delta")
    d.add_argument("a")
    d.add_argument("b")
    d.set_defaults(fn=cmd_delta)
    args = ap.parse_args()
    sys.exit(args.fn(args))


if __name__ == "__main__":
    main()

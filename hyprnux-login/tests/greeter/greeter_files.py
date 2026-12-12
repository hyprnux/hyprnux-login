#!/usr/bin/env python3
"""The files the login screen (greeter.qml) needs at run time: greeter.files.

hyprnux-login installs exactly the paths listed in greeter.files, so the
list must follow greeter.qml. It is greeter.qml's closure. greeter.qml and
modules/greeter/ are this package's; every other file is one of hyprnux-shell,
followed from its folder (--shell, HYPRNUX_SHELL_DIR, a packages/hyprnux-shell
folder beside this one, else the installed /usr/share/hyprnux/shell), and
must be in the list that package guarantees (its greeter-export.files):
  - `import "<file>"` / `.import "<file>"` / `from "<file>"` / `import("<file>")`;
  - `import "<dir>"`: the <Type>.qml files of <dir> the importing file names
    (`Type {`, `Type.member`, `property Type x`), and the same for the
    importing file's own folder;
  - `Qt.resolvedUrl("<path>")` and relative string literals naming a file
    (config, fonts, icons, the logo);
plus every locales/*.json (I18n lists that folder and loads whole
catalogues) and READ_OUTSIDE_QML. Absolute paths (/etc, /run, /usr/share)
are what the login reads from the system, never shipped.

A `Loader`'s or `LazyLoader`'s own `source:` that names no QML file in a string literal (a
path built at run time) can't be followed: the check fails and says where,
rather than leave a file out of the list. Comments are dropped before the
scan, never a "//" inside a string ("file://…").

  greeter_files.py [--shell DIR] --write   rewrite greeter.files
  greeter_files.py [--shell DIR] --check   exit 1 if greeter.files differs, or lists a
                                           shell file greeter-export.files does not (tests/run.sh)

greeter.files: one path per line, relative to the login screen's root (the shell's
folder as installed), sorted, no comment, no blank line, no glob, no "..", no absolute path.
"""
import glob
import os
import re
import sys

LOGIN = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
LIST = os.path.join(LOGIN, "greeter.files")
EXPORT = "greeter-export.files"
INSTALLED_SHELL = "/usr/share/hyprnux/shell"


def find_shell():
    """The hyprnux-shell folder the login screen borrows from: HYPRNUX_SHELL_DIR; this folder itself when it
    already holds a shell (the view tests/greeter-view.sh assembles); a packages/hyprnux-shell folder beside this
    one, or components/hyprnux-shell/hyprnux-shell in a checkout of the Hyprnux repository above it; else the
    installed package."""
    if os.environ.get("HYPRNUX_SHELL_DIR"):
        return os.path.abspath(os.environ["HYPRNUX_SHELL_DIR"])
    if os.path.isfile(os.path.join(LOGIN, EXPORT)):
        return LOGIN
    here = LOGIN
    while True:
        for rel in ("packages/hyprnux-shell", "components/hyprnux-shell/hyprnux-shell"):
            if os.path.isfile(os.path.join(here, rel, EXPORT)):
                return os.path.join(here, rel)
        up = os.path.dirname(here)
        if up == here:
            return INSTALLED_SHELL
        here = up


SHELL = find_shell()

# Files of the shell read by something other than Quickshell. None today: the
# login card's glass rules, which the login's own Hyprland reads, ship in
# hyprnux-glass (packages/hyprnux-glass/greeter-glass.lua), not here.
READ_OUTSIDE_QML = []


def owned(rel):
    """Whether `rel` is the login screen's own file (greeter.qml, modules/greeter), not the shell's."""
    return rel == "greeter.qml" or rel == "modules/greeter" or rel.startswith("modules/greeter/")


def where(rel):
    """The file `rel` is, in this package or in the shell's folder."""
    return os.path.join(LOGIN if owned(rel) else SHELL, rel)


def guaranteed():
    """The shell files hyprnux-shell guarantees to the login screen (its greeter-export.files), or None."""
    path = os.path.join(SHELL, EXPORT)
    if not os.path.isfile(path):
        return None
    with open(path, encoding="utf-8") as f:
        return {p for p in f.read().split("\n") if p}


def unguaranteed(paths):
    """The shell files among `paths` that hyprnux-shell does not guarantee (all of them when it lists none)."""
    have = guaranteed() or set()
    return sorted(p for p in paths if not owned(p) and p not in have)

TYPE_USE = re.compile(r"(?<![\w.])([A-Z][A-Za-z0-9_]*)\s*(?:\{|\.|\s+on\b|\))")
TYPE_DECL = re.compile(r"\bproperty\s+([A-Z][A-Za-z0-9_]*)\b")
IMPORT = re.compile(r'(?m)^\s*\.?import\s+"([^"]+)"')
ES_IMPORT = re.compile(r'\bfrom\s+"([^"]+)"|\bimport\s*\(\s*"([^"]+)"')
RESOLVED = re.compile(r'resolvedUrl\(\s*"([^"]+)"')
LITERAL = re.compile(r'"((?:\.\./|\./)?[A-Za-z0-9_./-]+\.(?:qml|js|mjs|json|svg|png|ttf|otf|frag|vert|qsb))"')


LOADER = re.compile(r"(?<![\w.])(?:Lazy)?Loader\s*\{")
QML_LITERAL = re.compile(r'"[^"]+\.qml"|\'[^\']+\.qml\'')


def _strip_comments(src):
    """`src` without its // and /* */ comments, strings kept whole (a "//"
    in one is not a comment) and every line where it was: a block comment
    leaves its newlines. A string left open ends with its line, except a
    template literal. Regular expression literals aren't told apart from
    division (none of the login's files has one holding a quote)."""
    out, i, n, quote = [], 0, len(src), None
    while i < n:
        c = src[i]
        if quote:
            out.append(c)
            if c == "\\" and i + 1 < n:
                out.append(src[i + 1])
                i += 2
                continue
            if c == quote or (c == "\n" and quote != "`"):
                quote = None
            i += 1
            continue
        if c in "\"'`":
            quote = c
        elif src.startswith("//", i):
            end = src.find("\n", i)
            i = n if end < 0 else end
            continue
        elif src.startswith("/*", i):
            end = src.find("*/", i + 2)
            end = n if end < 0 else end + 2
            out.append("\n" * src.count("\n", i, end))
            i = end
            continue
        out.append(c)
        i += 1
    return "".join(out)


def _loader_sources(code):
    """(line, expression) of each `source:` set on a Loader itself (not on
    an item inside it), in comment-free `code`."""
    found = []
    for m in LOADER.finditer(code):
        depth, i, line_start = 0, m.end(), m.end()
        while i < len(code):
            c = code[i]
            if c == "{":
                depth += 1
            elif c == "}":
                if depth == 0:
                    break
                depth -= 1
            elif c == "\n":
                line_start = i + 1
            elif depth == 0 and c == "s" and code.startswith("source", i) and code[line_start:i].strip() == "":
                prop = re.match(r"source\s*:\s*(.*)", code[i:code.find("\n", i) if code.find("\n", i) >= 0 else len(code)])
                if prop:
                    found.append((code.count("\n", 0, i) + 1, _expression(prop.group(1))))
            i += 1
    return found


def _expression(text):
    """A property's value on its line: up to the first ";" or "}" outside a
    string (`Loader { source: "a.qml"; active: x }`)."""
    quote = None
    for i, c in enumerate(text):
        if quote:
            if c == quote:
                quote = None
        elif c in "\"'`":
            quote = c
        elif c in ";}":
            return text[:i].strip()
    return text.strip()


def _followable(expression):
    """Whether a Loader source names whole QML files in string literals
    (nothing joined onto one at run time, every branch of a `?:` one), or
    is empty."""
    if expression in ('""', "''"):
        return True
    literals = len(QML_LITERAL.findall(expression))
    return literals > 0 and "+" not in expression and literals == expression.count("?") + 1


def closure(start="greeter.qml", dynamic=None, outside=READ_OUTSIDE_QML):
    """The files `start` needs, sorted, with `outside` (files read by
    something other than QML). `dynamic`, a list, gets each Loader source
    that can't be followed, as "file:line: expression"."""
    seen, queue = set(), [start]

    def add(rel):
        if os.path.isabs(rel):
            return False
        rel = os.path.normpath(rel)
        if rel.startswith("..") or rel in seen or not os.path.isfile(where(rel)):
            return False
        queue.append(rel)
        return True

    while queue:
        rel = queue.pop()
        if rel in seen:
            continue
        seen.add(rel)
        if not rel.endswith((".qml", ".js", ".mjs")):
            continue
        here = os.path.dirname(rel)
        with open(where(rel), encoding="utf-8") as f:
            code = _strip_comments(f.read())
        dirs = [here]
        for line, expression in _loader_sources(code):
            if dynamic is not None and not _followable(expression):
                dynamic.append(f"{rel}:{line}: {expression}")
        for m in IMPORT.finditer(code):
            p = os.path.normpath(os.path.join(here, m.group(1)))
            if os.path.isdir(where(p)):
                dirs.append(p)
            else:
                add(p)
        for m in ES_IMPORT.finditer(code):
            add(os.path.join(here, m.group(1) or m.group(2)))
        for m in RESOLVED.finditer(code):
            add(os.path.join(here, m.group(1)))
        for m in LITERAL.finditer(code):
            if not add(os.path.join(here, m.group(1))):
                add(m.group(1))
        names = set(TYPE_USE.findall(code)) | set(TYPE_DECL.findall(code))
        for d in dirs:
            for n in names:
                add(os.path.join(d, n + ".qml"))
    seen |= {os.path.relpath(p, SHELL) for p in glob.glob(os.path.join(SHELL, "locales", "*.json"))}
    seen |= set(outside)
    return sorted(seen)


def main():
    global SHELL
    args = sys.argv[1:]
    if args[:1] == ["--shell"] and len(args) > 1:
        SHELL = os.path.abspath(args[1])
        args = args[2:]
    mode = args[0] if args else "--check"
    missing = [p for p in READ_OUTSIDE_QML if not os.path.isfile(where(p))]
    if missing:
        print("greeter.files: missing file read outside QML: " + ", ".join(missing), file=sys.stderr)
        return 1
    dynamic = []
    want = "\n".join(closure(dynamic=dynamic)) + "\n"
    if dynamic:
        print("greeter.files: a Loader's source is built at run time, so the files it loads can't be listed;"
              " name them in string literals (source: cond ? \"A.qml\" : \"B.qml\"):", file=sys.stderr)
        for d in dynamic:
            print("  " + d, file=sys.stderr)
        return 1
    bad = unguaranteed(want.split())
    if bad:
        print(f"greeter.files: hyprnux-shell ({SHELL}) does not guarantee these files in {EXPORT}:", file=sys.stderr)
        for p in bad:
            print("  " + p, file=sys.stderr)
        return 1
    if mode == "--write":
        with open(LIST, "w", encoding="utf-8") as f:
            f.write(want)
        return 0
    have = open(LIST, encoding="utf-8").read() if os.path.isfile(LIST) else ""
    if have == want:
        return 0
    a, b = set(have.split()), set(want.split())
    print("greeter.files is out of date (run tests/greeter/greeter_files.py --write, with --shell DIR unless a packages/hyprnux-shell folder sits beside this one):", file=sys.stderr)
    for p in sorted(b - a):
        print("  + " + p, file=sys.stderr)
    for p in sorted(a - b):
        print("  - " + p, file=sys.stderr)
    if a == b:
        print("  (same paths, order or format differs)", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main())

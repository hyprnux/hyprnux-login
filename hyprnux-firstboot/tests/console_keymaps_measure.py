#!/usr/bin/env python3
"""Measures the console keymap table (data/console-keymaps) against the X keyboards it stands for.

For each row that has a count, how many of the 96 positions (the 48 keys of the main block, each at its plain and its shift level)
type another character on the row's console keymap (kbd, read through `loadkeys -u --tkeymap=8`, which only parses) than on the
X11 layout and variant (xkeyboard-config, through libxkbcommon)? A position where the X11 layout types a dead key is not counted.
The count must not exceed the row's recorded count by more than --tolerance (a newer xkeyboard-config may move a key or two). A row with `-` is not
measured (its layout is not written in Latin letters, or its keymap is the `us` that stands for one kbd lacks), but its keymap
must still be one kbd ships.

Usage: console_keymaps_measure.py [--table PATH] [--tolerance N]
Environment: HYPRNUX_KBD_DIR (default /usr/share/kbd/keymaps).
Exit: 0 every row is as recorded;
      1 a row types more other characters than recorded, or names a keymap kbd does not ship once;
      2 the measure cannot run: loadkeys, kbd's keymaps or libxkbcommon is missing, loadkeys cannot read a keymap, or the table is
        not readable;
      64 usage.
Output: one line per row that fails (and one summary line); nothing of the machine.
"""
import ctypes
import ctypes.util
import glob
import os
import re
import shutil
import subprocess
import sys
import unicodedata

HERE = os.path.dirname(os.path.abspath(__file__))
DEFAULT_TABLE = os.path.join(HERE, "..", "data", "console-keymaps")
KBD_DIR = os.environ.get("HYPRNUX_KBD_DIR", "/usr/share/kbd/keymaps")
KEYS = 48
LEVELS = 2  # plain and shift
POSITIONS = KEYS * LEVELS
# The keys of the main block, as evdev keycodes: the digit row, the three letter rows, and the key next to the left shift.
KEYCODES = list(range(2, 14)) + list(range(16, 28)) + list(range(30, 42)) + list(range(43, 54)) + [86]
PLAIN, SHIFT = 0, 1
DIGITS = {"zero": "0", "one": "1", "two": "2", "three": "3", "four": "4", "five": "5", "six": "6", "seven": "7", "eight": "8", "nine": "9"}


def cannot_measure(why):
    print("CANNOT MEASURE: %s" % why)
    sys.exit(2)


def load_xkb():
    name = ctypes.util.find_library("xkbcommon")
    if not name:
        cannot_measure("libxkbcommon is not installed")
    xkb = ctypes.CDLL(name)
    xkb.xkb_context_new.restype = ctypes.c_void_p
    xkb.xkb_keymap_new_from_names.restype = ctypes.c_void_p
    xkb.xkb_keymap_new_from_names.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_int]
    xkb.xkb_state_new.restype = ctypes.c_void_p
    xkb.xkb_state_new.argtypes = [ctypes.c_void_p]
    xkb.xkb_state_unref.argtypes = [ctypes.c_void_p]
    xkb.xkb_keymap_unref.argtypes = [ctypes.c_void_p]
    xkb.xkb_keymap_mod_get_index.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
    xkb.xkb_state_update_mask.argtypes = [ctypes.c_void_p] + [ctypes.c_uint32] * 6
    xkb.xkb_state_key_get_one_sym.argtypes = [ctypes.c_void_p, ctypes.c_uint32]
    xkb.xkb_state_key_get_one_sym.restype = ctypes.c_uint32
    xkb.xkb_keysym_to_utf32.argtypes = [ctypes.c_uint32]
    xkb.xkb_keysym_to_utf32.restype = ctypes.c_uint32
    xkb.xkb_keysym_from_name.argtypes = [ctypes.c_char_p, ctypes.c_int]
    xkb.xkb_keysym_from_name.restype = ctypes.c_uint32
    xkb.xkb_keysym_get_name.argtypes = [ctypes.c_uint32, ctypes.c_char_p, ctypes.c_size_t]
    return xkb


class RuleNames(ctypes.Structure):
    _fields_ = [(n, ctypes.c_char_p) for n in ("rules", "model", "layout", "variant", "options")]


class Xkb:
    def __init__(self):
        self.lib = load_xkb()
        self.ctx = ctypes.c_void_p(self.lib.xkb_context_new(0))

    def value(self, sym):
        """A keysym as something comparable: the character, 'dead:name', 'key:name' for a key that is no character, None for none."""
        if sym == 0:
            return None
        buf = ctypes.create_string_buffer(64)
        self.lib.xkb_keysym_get_name(sym, buf, 64)
        name = buf.value.decode()
        if name.startswith("dead_"):
            return "dead:" + name[5:]
        cp = self.lib.xkb_keysym_to_utf32(sym)
        return chr(cp) if cp else "key:" + name

    def matrix(self, layout, variant):
        """{(keycode, level): value} of the plain and shift levels, or None when xkbcommon cannot compile the layout."""
        names = RuleNames(b"evdev", b"", layout.encode(), variant.encode(), b"")
        keymap = self.lib.xkb_keymap_new_from_names(self.ctx, ctypes.byref(names), 0)
        if not keymap:
            return None
        shift = self.lib.xkb_keymap_mod_get_index(keymap, b"Shift")
        state = self.lib.xkb_state_new(keymap)
        out = {}
        for level, mask in ((PLAIN, 0), (SHIFT, 1 << shift)):
            self.lib.xkb_state_update_mask(state, mask, 0, 0, 0, 0, 0)
            for kc in KEYCODES:
                out[(kc, level)] = self.value(self.lib.xkb_state_key_get_one_sym(state, kc + 8))
        self.lib.xkb_state_unref(state)
        self.lib.xkb_keymap_unref(keymap)
        return out

    def kbd_value(self, token):
        token = token.strip().lstrip("+")
        if token == "VoidSymbol":
            return None
        if re.fullmatch(r"U\+[0-9A-Fa-f]{4,6}", token):
            return chr(int(token[2:], 16))
        if token.startswith("dead_"):
            return "dead:" + token[5:]
        if token == "euro":
            return "€"
        if token in DIGITS:
            return DIGITS[token]
        sym = self.lib.xkb_keysym_from_name(token.encode(), 0)
        if sym:
            return self.value(sym)
        try:
            return unicodedata.lookup(token.replace("_", " ").upper())
        except KeyError:
            return "key:" + token


def kbd_files(keymap):
    return sorted(glob.glob(KBD_DIR + "/**/" + keymap + ".map*", recursive=True))


def kbd_matrix(xkb, path):
    """{(keycode, level): value} of the plain and shift levels of the kbd keymap file at `path`."""
    try:
        raw = subprocess.run(["loadkeys", "-u", "--tkeymap=8", path], capture_output=True, check=True).stdout.decode("latin-1")
    except subprocess.CalledProcessError:
        cannot_measure("loadkeys cannot read the keymap %s" % os.path.basename(path))
    modifiers = {frozenset(): PLAIN, frozenset(["shift"]): SHIFT}
    out = {}
    for line in raw.split("\n"):
        m = re.match(r"^((?:\t?(?:plain|shift|altgr|control|alt|shiftl|shiftr|ctrll|ctrlr|capsshift))*)\s*keycode\s+(\d+)\s*=\s*(\S+)", line)
        if not m:
            continue
        mods = frozenset(t for t in re.split(r"\s+", m.group(1).replace("plain", "").strip()) if t)
        if mods in modifiers and int(m.group(2)) in KEYCODES:
            out[(int(m.group(2)), modifiers[mods])] = xkb.kbd_value(m.group(3))
    return out


def other_keys(x11, console):
    """How many positions the console types another character than the X11 layout: a dead key or a key that is no character of the
    X11 layout is not counted."""
    count = 0
    for key, value in x11.items():
        if value is None or value.startswith(("key:", "dead:")):
            continue
        if console.get(key) != value:
            count += 1
    return count


def read_rows(path):
    rows = []
    with open(path, encoding="utf-8") as f:
        for number, line in enumerate(f, 1):
            if not line.strip() or line.startswith("#"):
                continue
            fields = line.split()
            if len(fields) != 4 or not (fields[3] == "-" or (fields[3].isdigit() and int(fields[3]) <= POSITIONS)):
                print("the table line %d is not a row" % number)
                sys.exit(1)
            rows.append(fields)
    return rows


def main(argv):
    table, tolerance, i = DEFAULT_TABLE, 2, 1
    while i < len(argv):
        if argv[i] == "--table" and i + 1 < len(argv):
            table, i = argv[i + 1], i + 2
        elif argv[i] == "--tolerance" and i + 1 < len(argv) and argv[i + 1].isdigit():
            tolerance, i = int(argv[i + 1]), i + 2
        else:
            print(__doc__.split("\n\n")[0], file=sys.stderr)
            return 64
    if shutil.which("loadkeys") is None:
        cannot_measure("loadkeys (kbd) is not installed")
    if not os.path.isdir(KBD_DIR) or not glob.glob(KBD_DIR + "/**/us.map*", recursive=True):
        cannot_measure("kbd's keymaps are not installed under the keymaps directory")
    try:
        rows = read_rows(table)
    except OSError as e:
        cannot_measure("the table cannot be read (%s)" % e.strerror)
    xkb = Xkb()
    if xkb.matrix("us", "") is None:
        cannot_measure("libxkbcommon cannot compile the layout us: xkeyboard-config is missing")
    failures = 0
    for layout, variant, keymap, recorded in rows:
        files = kbd_files(keymap)
        if len(files) != 1:
            print("%s %s: kbd ships %s file(s) for the keymap %s, not one" % (layout, variant, len(files), keymap))
            failures += 1
            continue
        if recorded == "-":
            continue
        x11 = xkb.matrix(layout, "" if variant == "-" else variant)
        if x11 is None:
            print("%s %s: xkbcommon cannot compile this keyboard" % (layout, variant))
            failures += 1
            continue
        found = other_keys(x11, kbd_matrix(xkb, files[0]))
        if found > int(recorded) + tolerance:
            print("%s %s: the keymap %s types another character on %d positions, the table records %s (tolerance %d)"
                  % (layout, variant, keymap, found, recorded, tolerance))
            failures += 1
    print("%d rows, %d failing" % (len(rows), failures))
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))

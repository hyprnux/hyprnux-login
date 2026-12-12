#!/usr/bin/env bash
# Assembles the login screen's view: the whole hyprnux-shell folder (components, services, config,
# locales, tests/stubs, the guard's keyboard tests/greeter/vkbd.py, ...) with this package's greeter files laid
# over it: greeter.qml, greeter.files, modules/greeter, hyprland/hyprland.lua, tests/greeter, tests/stubs,
# tests/fixtures and tests/tst_*.qml. It is what the login screen ran in before it had its own folder, so it
# runs the same way there: `qs -p VIEW/greeter.qml`, tests/greeter/guard.sh, the QML tests and the greeter bench
# (tests/greeter-bench) all take it as the shell folder. A COPY on purpose: the stand-ins and links of tests/stubs
# point up into components/ and services/, and a QML import resolves from the path it was written under.
#
#   tests/greeter-view.sh [--shell DIR] [--no-shell-tests] DEST
#
# DEST must not exist. --shell: the hyprnux-shell folder (else tests/lib/shell-dir.sh finds it).
# --no-shell-tests: the shell's own tests/tst_*.qml are left out (tests/run.sh runs only the login's).
# Writes nothing outside DEST.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
pkg=$(dirname "$here")
# shellcheck source=lib/shell-dir.sh
. "$here/lib/shell-dir.sh"

shell_arg=
with_shell_tests=1
while (( $# )); do
    case $1 in
        --shell) shell_arg=${2:?--shell needs a folder}; shift 2 ;;
        --no-shell-tests) with_shell_tests=0; shift ;;
        -*) echo "greeter-view.sh: unknown option $1" >&2; exit 2 ;;
        *) break ;;
    esac
done
dest=${1:?usage: tests/greeter-view.sh [--shell DIR] [--no-shell-tests] DEST}
if [[ -e $dest ]]; then
    echo "greeter-view.sh: $dest exists" >&2
    exit 2
fi
shell=$(greeter_shell_dir "$pkg" "$shell_arg")

mkdir -p -- "$dest"
cp -a -- "$shell/." "$dest/"
if (( ! with_shell_tests )); then
    rm -f -- "$dest"/tests/tst_*.qml
fi
# The shell has no modules/greeter of its own; an older tree that has one gives it up.
rm -rf -- "$dest/modules/greeter"

for rel in greeter.qml greeter.files hyprland/hyprland.lua; do
    mkdir -p -- "$dest/$(dirname "$rel")"
    cp -a -- "$pkg/$rel" "$dest/$rel"
done
for rel in modules/greeter tests/greeter tests/stubs tests/fixtures; do
    mkdir -p -- "$dest/$rel"
    cp -a -- "$pkg/$rel/." "$dest/$rel/"
done
mkdir -p -- "$dest/tests"
cp -a -- "$pkg"/tests/tst_*.qml "$dest/tests/"

#!/usr/bin/env bash
# hyprnux-login installs the login screen from its greeter.files: greeter.qml and modules/greeter from its own
# folder, every other line from the installed shell package, and only a file that package guarantees in its
# greeter-export.files. Runs the PKGBUILD's package() against a copy of the login package and a made-up installed
# shell (the PKGBUILD's _greeter_shell_root, which release builds never set), and checks that a good list installs
# and that every entry leaving a folder, naming no file, or not guaranteed by the shell stops the build, as does a
# shell with no list. Writes only in a temporary folder.
#
#   tests/check-greeter-files.sh
set -euo pipefail

pkg=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
# The copy must sit outside any checkout: a .git above it, even an empty
# folder (/tmp/.git), makes the PKGBUILD guard refuse it before any check.
_d=$tmp
while [[ -n $_d && $_d != / ]]; do
    if [[ -e $_d/.git ]]; then
        echo "STOP: the temporary folder $tmp is under $_d/.git, so the PKGBUILD guard refuses the copy: run again with TMPDIR set to a folder outside any checkout (e.g. TMPDIR=/var/tmp/\$USER-guards)" >&2
        exit 2
    fi
    _d=${_d%/*}
done
unset _d

mkdir -p "$tmp/packages" "$tmp/outside"
cp -r "$pkg" "$tmp/packages/hyprnux-login"
rm -rf "$tmp/packages/hyprnux-login"/{pkg,src} "$tmp/packages/hyprnux-login"/*.pkg.tar.*
login="$tmp/packages/hyprnux-login"
# The recipe is not in the folder of the hyprnux-login component: it is laid in the copy, as a build tree has it.
# shellcheck source=lib/recipe.sh
. "$pkg/tests/lib/recipe.sh"
recipe=$(login_recipe "$pkg") || exit 2
cp -- "$recipe" "$login/PKGBUILD"
# The login screen's own side: a link and a missing file next to the real ones.
echo 'secret' >"$tmp/outside/Clock.qml"
ln -s "$tmp/outside/Clock.qml" "$login/modules/greeter/Linked.qml"
# The installed shell: the files it has, and the list it guarantees (written by each case).
shell="$tmp/shell"
mkdir -p "$shell/services"
echo 'import QtQuick' >"$shell/services/Clock.qml"
echo 'import QtQuick' >"$shell/services/Other.qml"
ln -s "$tmp/outside" "$shell/linked"
ln -s "$tmp/outside/Clock.qml" "$shell/services/Linked.qml"

fail=0
# package <greeter.files content> <greeter-export.files content, or "-" for none>: 0 when package() succeeds.
package() {
    printf '%s' "$1" >"$login/greeter.files"
    if [[ $2 == - ]]; then rm -f "$shell/greeter-export.files"; else printf '%s' "$2" >"$shell/greeter-export.files"; fi
    rm -rf "$tmp/pkg"
    (cd "$login" && startdir=$PWD pkgdir="$tmp/pkg" _greeter_shell_root="$shell" \
        bash -c 'source ./PKGBUILD && package' >"$tmp/log" 2>&1)
}
export_all=$'services/Clock.qml\nservices/Other.qml\nlinked/Clock.qml\nservices/Linked.qml\nservices/Missing.qml\nservices\n'
good=$'greeter.qml\nmodules/greeter/GreeterRoot.qml\nservices/Clock.qml\n'
if package "$good" "$export_all" && [[ -f $tmp/pkg/usr/share/hyprnux-login/shell/services/Clock.qml \
        && -f $tmp/pkg/usr/share/hyprnux-login/shell/greeter.qml \
        && -f $tmp/pkg/usr/share/hyprnux-login/shell/modules/greeter/GreeterRoot.qml ]]; then
    echo "ok   - a good list installs under /usr/share/hyprnux-login/shell"
else
    echo "FAIL - a good list: $(tail -3 "$tmp/log")"; fail=1
fi
# Same bytes (sha256sum, coreutils: the minimal test image has no cmp).
same() { [[ $(sha256sum <"$1") == "$(sha256sum <"$2")" ]]; }
if same "$tmp/pkg/usr/share/hyprnux-login/shell/greeter.qml" "$login/greeter.qml" \
        && same "$tmp/pkg/usr/share/hyprnux-login/shell/services/Clock.qml" "$shell/services/Clock.qml"; then
    echo "ok   - greeter.qml comes from the login package, the shell file from the installed shell"
else
    echo "FAIL - the files do not come from the right side"; fail=1
fi
refused() {  # refused <what> <greeter.files content> [<greeter-export.files content>]
    if package "$2" "${3-$export_all}"; then echo "FAIL - installed: $1"; fail=1
    elif grep -q 'greeter.files' "$tmp/log"; then echo "ok   - refused: $1"
    else echo "FAIL - refused, but not by the greeter.files check: $1: $(tail -2 "$tmp/log")"; fail=1; fi
}
refused "a folder link leaving the shell" $'greeter.qml\nlinked/Clock.qml\n'
refused "a shell file link" $'greeter.qml\nservices/Linked.qml\n'
refused "a login file link" $'greeter.qml\nmodules/greeter/Linked.qml\n'
refused "a path with .." $'greeter.qml\nservices/../../outside/Clock.qml\n'
refused "an absolute path" "greeter.qml"$'\n'"$tmp/outside/Clock.qml"$'\n'
refused "a missing shell file" $'greeter.qml\nservices/Missing.qml\n'
refused "a missing login file" $'greeter.qml\nmodules/greeter/Missing.qml\n'
refused "a folder" $'greeter.qml\nservices\n'
refused "an empty line" $'greeter.qml\n\nservices/Clock.qml\n'
refused "a list without greeter.qml" $'services/Clock.qml\n'
refused "a shell file the shell does not guarantee" $'greeter.qml\nservices/Other.qml\n' $'services/Clock.qml\n'
refused "a shell that guarantees nothing" $'greeter.qml\nservices/Clock.qml\n' ""
refused "a shell with no list at all" $'greeter.qml\nservices/Clock.qml\n' "-"
refused "a name that only starts like greeter.qml" $'greeter.qml\nmodules/greeter/GreeterRoot.qml\nservices/Clock.qml\ngreeter.qml.bak\n'

exit "$fail"

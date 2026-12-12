#!/bin/bash
# hyprnux-login tests: hyprnux-login-render.path watches every file the
# login screen is rendered from, so a change made while the login screen is
# up re-renders it (render-config --runtime). The keyboard ones matter most:
# `localectl set-x11-keymap` (the first-boot wizard) writes 00-keyboard.conf
# after greetd has started. The container has no systemd running,
# so this checks the unit's lines and what a --runtime run makes of a
# change; systemd-analyze verify in run-tests.sh checks the unit parses.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

RENDER=/usr/lib/hyprnux-login/render-config
UNIT=/usr/lib/systemd/system/hyprnux-login-render.path
RUN_DIR=/run/hyprnux-login

# shell_const <NAME>: the value of render-config's top-level NAME=... line.
shell_const() { sed -n "s/^$1=\\(.*\\)\$/\\1/p" "$RENDER"; }
watched() { grep -qxF "PathChanged=$1" "$UNIT"; }

echo "-- every source render-config reads is watched --"
sources=("$(shell_const LOGIN_JSON)" "$(shell_const AVATARS_SRC_DIR)" /etc/passwd
    "$(shell_const X11_KEYBOARD)" "$(shell_const VCONSOLE_CONF)" "$(shell_const DEFAULT_BACKGROUND)"
    "$(shell_const SHELL_DEFAULTS)" "$(shell_const SHELL_SYSTEM_CONFIG)"
    "$(shell_const GLASS_STACK)" "$(shell_const HYPRLAND_VERSION_H)")
read -ra session_dirs <<<"$(sed -n 's/^SESSION_DIRS=(\(.*\))$/\1/p' "$RENDER")"
sources+=("${session_dirs[@]}")
assert_eq "${#session_dirs[@]}" "2" "render-config's SESSION_DIRS found"
for src in "${sources[@]}"; do
    assert_true "[[ '$src' == /* ]]" "a source is an absolute path (got '$src')"
    assert_true "watched '$src'" "the path unit watches $src"
done
assert_true "grep -q '\"\$X11_KEYBOARD\"' '$RENDER'" "render-config reads the keyboard through X11_KEYBOARD"
assert_true "grep -q '\"\$VCONSOLE_CONF\"' '$RENDER'" "render-config reads the console keymap through VCONSOLE_CONF"

# What a re-render makes of a keyboard change, as the path unit would run it.
x11=$(shell_const X11_KEYBOARD) vconsole=$(shell_const VCONSOLE_CONF)
saved=$(mktemp -d)
for f in "$x11" "$vconsole"; do [[ -e $f ]] && cp -a "$f" "$saved/$(basename "$f")"; done
rm -rf "$RUN_DIR" /etc/hyprnux-login
rm -f "$x11" "$vconsole"
mkdir -p "$(dirname "$x11")"

rerender() { "$RENDER" --runtime >/tmp/render-path.log 2>&1; echo $?; }
source_now() { jq -r .keyboardSource "$RUN_DIR/status.json"; }
layouts_now() { jq -c '[.keyboard.layouts[] | .layout + ":" + .variant]' "$RUN_DIR/greeter.json"; }

echo "-- localectl writes 00-keyboard.conf after the login screen started --"
assert_eq "$(rerender)" "0" "render-config --runtime exits 0 with no keyboard file"
assert_eq "$(source_now)" "default" "no keyboard file: the default layout"
cat > "$x11" <<'KB'
Section "InputClass"
        Identifier "system-keyboard"
        MatchIsKeyboard "on"
        Option "XkbLayout" "fr,us"
        Option "XkbVariant" "oss,"
        Option "XkbOptions" "grp:alt_shift_toggle"
EndSection
KB
assert_eq "$(rerender)" "0" "render-config --runtime exits 0 after the change"
assert_eq "$(source_now)" "localectl" "the keyboard comes from 00-keyboard.conf"
assert_eq "$(layouts_now)" '["fr:oss","us:"]' "greeter.json offers the new layouts"
assert_true "grep -qF \"kb_layout = 'fr,us'\" '$RUN_DIR/hyprland.lua'" "the login screen's Hyprland gets the new layout"
assert_true "grep -qF \"kb_options = 'grp:alt_shift_toggle'\" '$RUN_DIR/hyprland.lua'" "and its options"
assert_false "[[ -e '$RUN_DIR/greetd.toml' ]]" "--runtime leaves greetd.toml alone"

echo "-- the console keymap, when no X11 file names a layout --"
rm -f "$x11"
if [[ -r /usr/share/systemd/kbd-model-map ]]; then
    echo "KEYMAP=de-latin1" > "$vconsole"
    assert_eq "$(rerender)" "0" "render-config --runtime exits 0 after a console keymap change"
    assert_eq "$(source_now)" "vconsole" "the keyboard comes from vconsole.conf"
    assert_eq "$(layouts_now)" '["de:"]' "greeter.json offers the console's layout"
else
    fail "/usr/share/systemd/kbd-model-map is missing from the container"
fi

rm -f "$x11" "$vconsole"
for f in "$x11" "$vconsole"; do [[ -e "$saved/$(basename "$f")" ]] && cp -a "$saved/$(basename "$f")" "$f"; done
rm -rf "$saved" "$RUN_DIR"

summary

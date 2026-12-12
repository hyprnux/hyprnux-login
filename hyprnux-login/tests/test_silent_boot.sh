#!/bin/bash
# hyprnux-login tests: the way from the Plymouth splash to the login screen
# shows no black frame and no Hyprland default look. plymouth-quit
# keeps the splash on screen (--retain-splash) when greetd is the display
# manager and quits plainly otherwise, and the login Hyprland's
# first frame is the splash colour, not Hyprland's grey; an output with no
# physical size gets scale 1, as on the desktop. The container has no
# systemd running and no Plymouth: this checks the shipped files and what the
# base config sets.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

DROPIN=/usr/lib/systemd/system/plymouth-quit.service.d/hyprnux-login.conf
BASE_CONFIG=/usr/share/hyprnux-login/hyprland.lua
SPLASH_COLOUR="rgba(080A1EFF)"

echo "-- plymouth-quit.service drop-in --"
assert_file_exists "$DROPIN" "the package installs the plymouth-quit drop-in"
assert_eq "$(stat -c %a "$DROPIN" 2>/dev/null)" "644" "the drop-in is 0644"
# Everything but comments and blank lines.
body=$(grep -vE '^[[:space:]]*([;#].*)?$' "$DROPIN" 2>/dev/null)
assert_eq "$(grep -c '^ExecStart' <<<"$body")" "2" "exactly two ExecStart lines"
assert_eq "$(sed -n 1p <<<"$body")" "[Service]" "the only section is [Service]"
assert_eq "$(sed -n 2p <<<"$body")" "ExecStart=" "the first line clears the stock ExecStart"
cmd_line=$(sed -n 3p <<<"$body")
[[ "$cmd_line" == "ExecStart=-/usr/bin/sh -c '"*"'" ]] \
    && pass "the second is one sh -c script, and a failure stays harmless (-)" \
    || fail "the second is one sh -c script, and a failure stays harmless (-) (got [$cmd_line])"
# The script as sh gets it: systemd turns "$$" into "$".
script=${cmd_line#"ExecStart=-/usr/bin/sh -c '"}
script=${script%"'"}
script=${script//'$$'/'$'}
[[ "$script" != *"'"* && "$script" != *";"* ]] \
    && pass "the script has no quote or ';' that systemd would split on" \
    || fail "the script has no quote or ';' that systemd would split on"
# Run it against stand-ins: a plymouth that prints its arguments, and a
# display-manager.service link in a folder of its own.
sb=$(mktemp -d)
mkdir -p "$sb/bin" "$sb/etc"
printf '#!/bin/sh\necho "plymouth $*"\n' >"$sb/bin/plymouth"
chmod +x "$sb/bin/plymouth"
run_script() {
    local s=${script//\/usr\/bin\/plymouth/$sb\/bin\/plymouth}
    s=${s//\/etc\/systemd\/system\/display-manager.service/$sb\/etc\/display-manager.service}
    sh -c "$s"
}
rm -f "$sb/etc/display-manager.service"
assert_eq "$(run_script)" "plymouth quit" "no display manager: a plain plymouth quit"
ln -s /usr/lib/systemd/system/sddm.service "$sb/etc/display-manager.service"
assert_eq "$(run_script)" "plymouth quit" "another display manager (sddm): a plain plymouth quit"
ln -sf /usr/lib/systemd/system/greetd.service "$sb/etc/display-manager.service"
assert_eq "$(run_script)" "plymouth quit --retain-splash" "greetd is the display manager: the splash is retained"
ln -sf /usr/lib/systemd/system/not-greetd.service "$sb/etc/display-manager.service"
assert_eq "$(run_script)" "plymouth quit" "a unit that only ends in greetd.service is not greetd"
rm -rf "$sb"
assert_eq "$(wc -l <<<"$body")" "3" "nothing else in the drop-in"
assert_true "grep -qF 'install -Dm644 systemd/plymouth-quit.conf \"\$pkgdir/usr/lib/systemd/system/plymouth-quit.service.d/hyprnux-login.conf\"' '$PKG_ROOT/PKGBUILD'" \
    "the PKGBUILD installs it at plymouth-quit.service.d/hyprnux-login.conf"
assert_true "diff -q '$PKG_ROOT/systemd/plymouth-quit.conf' '$DROPIN' >/dev/null" "the installed file is the source file"

echo "-- greetd keeps its fallback --"
assert_true "grep -qx 'OnFailure=getty@tty1.service' /usr/lib/systemd/system/greetd.service.d/hyprnux-login.conf" "greetd's drop-in still has OnFailure=getty@tty1.service"

echo "-- login Hyprland: first frame --"
assert_file_exists "$BASE_CONFIG" "the base login config is installed"
assert_true "grep -qF 'background_color = \"$SPLASH_COLOUR\"' '$BASE_CONFIG'" "misc.background_color is the splash colour #080A1E"
for opt in disable_hyprland_logo disable_splash_rendering; do
    assert_true "grep -qE '^[[:space:]]*$opt = true,' '$BASE_CONFIG'" "misc.$opt is on"
done
if command -v lua5.4 >/dev/null 2>&1; then LUA=lua5.4
elif command -v lua5.1 >/dev/null 2>&1; then LUA=lua5.1
elif command -v lua >/dev/null 2>&1; then LUA=lua
else LUA=""
fi
if [[ -n "$LUA" ]]; then
    # A stand-in for Hyprland's hl table: hl.config keeps its argument.
    got=$("$LUA" -e '
        hl = { monitor = function() end, on = function() end,
               config = function(t) cfg = t end }
        dofile("'"$BASE_CONFIG"'")
        print(cfg.misc.background_color)' 2>&1)
    assert_eq "$got" "$SPLASH_COLOUR" "the loaded base config sets misc.background_color to the splash colour"
fi

echo "-- login Hyprland: an output with no physical size gets scale 1 --"
if [[ -n "$LUA" ]]; then
    # A stand-in for hl that keeps the monitor rules and the event handlers,
    # then adds two outputs: a virtual one (no physical size) and a screen.
    got=$("$LUA" -e '
        rules, handlers = {}, {}
        hl = { config = function() end,
               monitor = function(r) rules[#rules + 1] = r end,
               on = function(event, fn) handlers[event] = handlers[event] or {}; table.insert(handlers[event], fn) end }
        dofile("'"$BASE_CONFIG"'")
        local out = { #rules .. ":" .. rules[1].output .. "=" .. tostring(rules[1].scale) }
        local first = #rules
        for _, fn in ipairs(handlers["monitor.added"] or {}) do
            fn({ name = "Virtual-1", physical_width = 0, physical_height = 0 })
            fn({ name = "eDP-1", physical_width = 300, physical_height = 190 })
        end
        for i = first + 1, #rules do out[#out + 1] = rules[i].output .. "=" .. tostring(rules[i].scale) end
        print(table.concat(out, " "))' 2>&1)
    assert_eq "$got" "1:=auto Virtual-1=1" \
        "every output starts on scale auto; one added with no physical size gets scale 1, a screen nothing more"
fi

summary

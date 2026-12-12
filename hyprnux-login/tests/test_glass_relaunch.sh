#!/bin/bash
# hyprnux-login tests: the glass plugin and the launcher's relaunches. A plugin that takes the login Hyprland down after
# the 60 s that count a failure would be started again, and fail again, for ever. After a failed attempt greeter-session
# writes a marker in its own state folder (/run/hyprnux-login/greeter/no-glass); every launch that follows, until the
# next boot, tells Hyprland (HYPRNUX_GREETER_NO_GLASS, in the env -i list) and the hyprland.lua that render-config wrote
# skips the plugin. Against fake Hyprland/agreety binaries, as test_launcher.sh does: the fake Hyprland writes what it
# was started with, one launch per line. The launcher's clock is a shim where a test would else wait for the real one.
# Runs as root inside the throwaway test container, against the package as installed.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

LAUNCHER=/usr/lib/hyprnux-login/greeter-session
RENDER=/usr/lib/hyprnux-login/render-config
RUN_DIR=/run/hyprnux-login
STATE_DIR="$RUN_DIR/greeter"
MARKER="$STATE_DIR/no-glass"
PLUGIN_DIR=/usr/lib/hyprglass
GLASS_RULES=/usr/share/hyprnux-glass/greeter-glass.lua
HEADER_DIR=/usr/include/hyprland/src
MODE_FILE=/tmp/glass-relaunch-mode
SEEN=/tmp/glass-relaunch-seen            # one line per launch: the value of HYPRNUX_GREETER_NO_GLASS, or "unset"
COUNT=/tmp/glass-relaunch-count          # the number of launches
OFFSET=/tmp/glass-relaunch-offset        # seconds the shimmed clock is ahead
JUMP=/tmp/glass-relaunch-jump            # present: the shimmed clock runs ahead at each call until the marker exists
CALLS=/tmp/glass-relaunch-calls
TERM_MARKER=/tmp/glass-relaunch-got-term
AGREETY_RAN=/tmp/glass-relaunch-agreety
FAKE_BIN=/tmp/glass-relaunch-bin
DATE_BIN=/tmp/glass-relaunch-date-bin
LOGGER_LINES=/tmp/glass-relaunch-logger
OUT=/tmp/glass-relaunch-stdout
ERR=/tmp/glass-relaunch-stderr

cat > /usr/bin/Hyprland <<'FAKE'
#!/bin/bash
trap 'echo term >> /tmp/glass-relaunch-got-term; exit 143' TERM
n=$(cat /tmp/glass-relaunch-count 2>/dev/null || echo 0)
n=$(( n + 1 ))
echo "$n" > /tmp/glass-relaunch-count
env | sort > "/tmp/glass-relaunch-env.$n"
echo "${HYPRNUX_GREETER_NO_GLASS-unset}" >> /tmp/glass-relaunch-seen
raw=$(cat /tmp/glass-relaunch-mode 2>/dev/null || echo ready-exit0)
mode="${raw%%,*}"
rest="${raw#*,}"
[[ "$rest" != "$raw" ]] && echo "$rest" > /tmp/glass-relaunch-mode
qs_status_file=/run/hyprnux-login/greeter/qs-status
case "$mode" in
    ready-exit0)   touch "$HYPRNUX_GREETER_READY"; echo 0   > "$qs_status_file"; exit 0 ;;
    ready-crash)   touch "$HYPRNUX_GREETER_READY"; echo 137 > "$qs_status_file"; exit 0 ;;
    ready-exit69)  touch "$HYPRNUX_GREETER_READY"; echo 69  > "$qs_status_file"; exit 0 ;;
    ready-exit75)  touch "$HYPRNUX_GREETER_READY"; echo 75  > "$qs_status_file"; exit 0 ;;
    # A crash that comes late: the shimmed clock is 100 s further when the launcher reads it again.
    slow-crash)    sleep 1 & wait $!
                   echo $(( $(cat /tmp/glass-relaunch-offset 2>/dev/null || echo 0) + 100 )) > /tmp/glass-relaunch-offset
                   touch "$HYPRNUX_GREETER_READY"; echo 137 > "$qs_status_file"; exit 0 ;;
    no-ready-hang) sleep 60 & wait $! ;;
    *) exit 1 ;;
esac
FAKE
chmod +x /usr/bin/Hyprland

cat > /usr/bin/agreety <<'FAKE'
#!/bin/bash
echo ran > /tmp/glass-relaunch-agreety
exit 0
FAKE
chmod +x /usr/bin/agreety

mkdir -p "$FAKE_BIN" "$DATE_BIN"
cat > "$FAKE_BIN/logger" <<'FAKE'
#!/bin/bash
# One line per call that has a message; a call without one reads its stdin, as the real logger does
# (that is how the launcher sends Hyprland's output).
[[ ${1:-} == -t ]] && { tag=$2; shift 2; }
[[ ${1:-} == -- ]] && shift
if (( $# > 0 )); then echo "${tag:-}: $*" >> /tmp/glass-relaunch-logger; else cat > /dev/null; fi
FAKE
chmod +x "$FAKE_BIN/logger"

cat > "$DATE_BIN/date" <<'FAKE'
#!/bin/bash
# `date +%s` is the launcher's clock: the real time plus an offset that a fake Hyprland raises (a late crash), and, while
# the jump file is there and the launcher has not yet written its marker, 100 s more at each call than at the one before
# (a readiness wait that is over at once). Anything else is the real date.
[[ "$*" == "+%s" ]] || exec /bin/date "$@"
t=$(/bin/date +%s)
off=$(cat /tmp/glass-relaunch-offset 2>/dev/null || echo 0)
if [[ -f /tmp/glass-relaunch-jump && ! -e /run/hyprnux-login/greeter/no-glass ]]; then
    c=$(cat /tmp/glass-relaunch-calls 2>/dev/null || echo 0)
    c=$(( c + 1 ))
    echo "$c" > /tmp/glass-relaunch-calls
    off=$(( off + 100 * c ))
fi
echo $(( t + off ))
FAKE
chmod +x "$DATE_BIN/date"

# reset_state is also what a reboot does: /run starts empty.
reset_state() {
    rm -rf "$RUN_DIR" /run/hyprnux-firstboot /tmp/glass-relaunch-env.*
    mkdir -p "$STATE_DIR"
    rm -f "$MODE_FILE" "$SEEN" "$COUNT" "$OFFSET" "$JUMP" "$CALLS" "$TERM_MARKER" "$AGREETY_RAN" "$LOGGER_LINES" "$OUT" "$ERR"
    echo '{"version":1}' > "$RUN_DIR/greeter.json"
    echo '-- fake' > "$RUN_DIR/hyprland.lua"
}

failures() { cat "$STATE_DIR/failures" 2>/dev/null || echo 0; }
# seen: the launches so far, as "unset,1,1"
seen() { [[ -f "$SEEN" ]] && paste -sd, "$SEEN"; }
glass_lines() { local n; n=$(grep -c 'without the glass plugin' "$LOGGER_LINES" 2>/dev/null); echo "${n:-0}"; }

# launch <fake Hyprland modes> [shimmed clock]: one launch of the launcher, with its output in $OUT and $ERR and its exit code in $code
launch() {
    local path="$FAKE_BIN:$PATH"
    [[ "${2:-}" == clock ]] && path="$DATE_BIN:$path"
    [[ -n "${1:-}" ]] && echo "$1" > "$MODE_FILE"
    PATH="$path" timeout 120 "$LAUNCHER" > "$OUT" 2> "$ERR" < /dev/null
    code=$?
}
silent() { [[ ! -s "$OUT" && ! -s "$ERR" ]]; }

echo "-- a first launch: the marker is not there, Hyprland is not told --"
reset_state
launch ready-exit0
assert_eq "$code" "0" "the launcher exits 0 on a clean greeter"
assert_eq "$(seen)" "unset" "HYPRNUX_GREETER_NO_GLASS is not in Hyprland's environment"
assert_file_absent "$MARKER" "no marker"
assert_eq "$(glass_lines)" "0" "nothing about the glass in the journal"
assert_true "silent" "nothing reaches the launcher's stdout or stderr"

echo "-- the marker decides, never the launcher's own environment (env -i) --"
reset_state
echo ready-exit0 > "$MODE_FILE"
HYPRNUX_GREETER_NO_GLASS=1 PATH="$FAKE_BIN:$PATH" "$LAUNCHER" > "$OUT" 2> "$ERR" < /dev/null
assert_eq "$(seen)" "unset" "a variable set around the launcher does not reach Hyprland"
assert_file_absent "$MARKER" "and writes no marker"

echo "-- a crash, then success: the relaunch is without the glass --"
reset_state
launch "ready-crash,ready-exit0"
assert_eq "$code" "0" "the launcher exits 0 once the relaunch succeeds"
assert_eq "$(seen)" "unset,1" "the first launch is told nothing, the second is told no glass"
assert_file_exists "$MARKER" "the marker is written"
assert_eq "$(failures)" "0" "failures reset to 0 once the relaunch succeeds"
assert_file_absent "$AGREETY_RAN" "one crash alone never reaches agreety"
assert_eq "$(glass_lines)" "1" "the journal says once that the next launches go without the glass"
assert_true "grep -q '^greeter-session: greeter exited 137 (failure #1)' $LOGGER_LINES" "the failure is in the journal as before"
assert_true "silent" "nothing reaches the launcher's stdout or stderr"
assert_eq "$(diff /tmp/glass-relaunch-env.1 /tmp/glass-relaunch-env.2 | grep -c '^[<>]')" "1" "the two environments differ by one line"
assert_true "{ diff /tmp/glass-relaunch-env.1 /tmp/glass-relaunch-env.2 || true; } | grep -qx '> HYPRNUX_GREETER_NO_GLASS=1'" "that line is HYPRNUX_GREETER_NO_GLASS=1"

echo "-- the marker stays for the launches that follow, even after a clean one (the next greeter after a logout) --"
launch ready-exit0
assert_eq "$code" "0" "a later start of the launcher exits 0"
assert_eq "$(seen)" "unset,1,1" "and it is still without the glass"
assert_eq "$(glass_lines)" "1" "the journal said it once"

echo "-- until the next boot: /run starts empty --"
reset_state
launch ready-exit0
assert_file_absent "$MARKER" "the marker is gone"
assert_eq "$(seen)" "unset" "the glass is back"

echo "-- two crashes in a row: the second launch is already without the glass, agreety as before --"
reset_state
launch "ready-crash,ready-crash"
assert_eq "$code" "0" "the launcher ends with agreety's exit code"
assert_file_exists "$AGREETY_RAN" "agreety ran"
assert_eq "$(seen)" "unset,1" "only two launches, the second without the glass"
assert_eq "$(failures)" "0" "failures reset to 0 once agreety has run"
assert_eq "$(glass_lines)" "1" "said once"

echo "-- a late crash (over 60 s, counted as failure #1 each time): still no loop with the glass --"
reset_state
launch "slow-crash,slow-crash,ready-exit0" clock
assert_eq "$code" "0" "the launcher exits 0"
assert_eq "$(seen)" "unset,1,1" "after the first late crash every launch is without the glass"
assert_true "grep -q '^greeter-session: greeter exited 137 (failure #1)' $LOGGER_LINES" "the late crash is failure #1"
assert_false "grep -q 'failure #2' $LOGGER_LINES" "a late crash never makes failure #2"
assert_file_absent "$AGREETY_RAN" "no agreety"
assert_eq "$(glass_lines)" "1" "said once, not at each failure"
assert_eq "$(failures)" "0" "failures reset once the greeter runs"

echo "-- a late crash, then a fast one: agreety as before, the second launch without the glass --"
reset_state
launch "slow-crash,ready-crash" clock
assert_eq "$(seen)" "unset,1" "two launches"
assert_file_exists "$AGREETY_RAN" "the fast crash after the late one is failure #2: agreety"

echo "-- Hyprland never says it is ready: the next launch is without the glass --"
reset_state
: > "$JUMP"
launch "no-ready-hang,ready-exit0" clock
assert_eq "$code" "0" "the launcher exits 0 once the relaunch succeeds"
assert_eq "$(seen)" "unset,1" "the second launch is without the glass"
assert_file_exists "$TERM_MARKER" "the hung Hyprland received SIGTERM"
assert_true "grep -q 'greeter never signalled ready within 30s' $LOGGER_LINES" "the timeout is in the journal"
assert_eq "$(glass_lines)" "1" "said once"

echo "-- not failures: a relaunch (exit 75), the fallback request (exit 69) --"
reset_state
launch "ready-exit75,ready-exit75,ready-exit0"
assert_eq "$(seen)" "unset,unset,unset" "relaunches (exit 75) keep the glass"
assert_file_absent "$MARKER" "no marker"
reset_state
launch ready-exit69
assert_file_exists "$AGREETY_RAN" "exit 69 goes to agreety"
assert_eq "$(seen)" "unset" "one launch"
assert_file_absent "$MARKER" "no marker: it is not a crash"

echo "-- exit 75 past the ceiling is a failure: the launches after it are without the glass --"
reset_state
launch ready-exit75
assert_eq "$(seen)" "unset,unset,unset,unset,unset,unset,1" "five relaunches, the sixth past the ceiling, then the one without the glass"
assert_file_exists "$AGREETY_RAN" "then agreety"
assert_file_exists "$MARKER" "the marker is written"

echo "-- a marker that cannot be written: no message, no change in what the launcher does --"
reset_state
ln -s /nonexistent-folder/no-glass "$MARKER"
launch "ready-crash,ready-exit0"
assert_eq "$code" "0" "the launcher exits 0"
assert_eq "$(seen)" "unset,unset" "nothing changes: the glass is tried again"
assert_eq "$(glass_lines)" "0" "no journal line for a marker that was not written"
assert_true "silent" "nothing reaches the launcher's stdout or stderr"
assert_eq "$(failures)" "0" "the failure count works as before"
reset_state
ln -s /nonexistent-folder/no-glass "$MARKER"
launch "ready-crash,ready-crash"
assert_file_exists "$AGREETY_RAN" "two fast crashes still reach agreety"
assert_eq "$(seen)" "unset,unset" "two launches"

echo "-- hyprland.lua: the plugin, its theme and its rules are skipped when Hyprland is told no glass --"
if command -v lua5.4 >/dev/null 2>&1; then LUA=lua5.4
elif command -v lua5.1 >/dev/null 2>&1; then LUA=lua5.1
elif command -v lua >/dev/null 2>&1; then LUA=lua
else LUA=""
fi
if [[ -n "$LUA" ]]; then
    mkdir -p /etc/hyprnux-login "$PLUGIN_DIR" "$HEADER_DIR" "${GLASS_RULES%/*}"
    : > "$PLUGIN_DIR/hyprglass.so"
    : > "$GLASS_RULES"
    commit=11cbc6c577b84ffb1edf4df3fc5b6128c3ae6947
    printf '#define GIT_COMMIT_HASH    "%s"\n' "$commit" > "$HEADER_DIR/version.h"
    printf 'format=1\nhyprland=0.57.2-1\nhyprland-commit=%s\nhyprland-tag=v0.57.2\n' "$commit" > "$PLUGIN_DIR/stack"
    rm -rf "$RUN_DIR"
    "$RENDER" > /dev/null 2>&1
    assert_eq "$?" "0" "render-config exits 0"
    assert_true "grep -qF \"hl.plugin.load('$PLUGIN_DIR/hyprglass.so')\" $RUN_DIR/hyprland.lua" "the load line is written (the plugin fits)"
    cat > /tmp/glass-relaunch-stub.lua <<'LUASTUB'
local loads, themes, rules = 0, 0, 0
hl = { bind = function() end, config = function() end,
       plugin = { load = function() loads = loads + 1; hl.plugin.hyprglass = { config = function() themes = themes + 1 end } end },
       dsp = { no_op = function() end } }
dofile = function(path) if path:find("greeter%-glass") then rules = rules + 1 end end
assert(loadfile(arg[1]))()
print(loads .. " " .. themes .. " " .. rules)
LUASTUB
    assert_eq "$(env -u HYPRNUX_GREETER_NO_GLASS "$LUA" /tmp/glass-relaunch-stub.lua "$RUN_DIR/hyprland.lua" 2>&1)" "1 1 1" \
        "not told: the plugin is loaded, its theme set, its rules run"
    assert_eq "$(HYPRNUX_GREETER_NO_GLASS=1 "$LUA" /tmp/glass-relaunch-stub.lua "$RUN_DIR/hyprland.lua" 2>&1)" "0 0 0" \
        "told no glass: no load, no theme, no rules, no error"
    # Without the plugin's stack to compare, the guard is the same.
    rm -f "$PLUGIN_DIR/stack"
    "$RENDER" > /dev/null 2>&1
    assert_eq "$(HYPRNUX_GREETER_NO_GLASS=1 "$LUA" /tmp/glass-relaunch-stub.lua "$RUN_DIR/hyprland.lua" 2>&1)" "0 0 0" \
        "no witness, told no glass: still skipped"
    assert_eq "$(env -u HYPRNUX_GREETER_NO_GLASS "$LUA" /tmp/glass-relaunch-stub.lua "$RUN_DIR/hyprland.lua" 2>&1)" "1 1 1" \
        "no witness, not told: loaded"
    # look.glass off: no plugin line at all, and nothing the guard leaves open.
    echo '{"version":1,"look":{"glass":false}}' > /etc/hyprnux-login/login.json
    chmod 0644 /etc/hyprnux-login/login.json
    "$RENDER" > /dev/null 2>&1
    assert_false "grep -q hyprglass $RUN_DIR/hyprland.lua" "look.glass off: nothing about the plugin"
    assert_eq "$(env -u HYPRNUX_GREETER_NO_GLASS "$LUA" /tmp/glass-relaunch-stub.lua "$RUN_DIR/hyprland.lua" 2>&1)" "0 0 0" "look.glass off: the file loads, nothing is loaded"
    rm -rf /etc/hyprnux-login "$PLUGIN_DIR" /usr/include/hyprland "${GLASS_RULES%/*}" /tmp/glass-relaunch-stub.lua
else
    echo "  SKIP - no lua interpreter available to run this check"
fi

rm -rf "$FAKE_BIN" "$DATE_BIN" /tmp/glass-relaunch-env.* "$OUT" "$ERR" "$LOGGER_LINES" "$SEEN" "$COUNT" "$OFFSET" "$JUMP" "$CALLS" "$TERM_MARKER" "$AGREETY_RAN" "$MODE_FILE"
rm -f /usr/bin/Hyprland /usr/bin/agreety
summary

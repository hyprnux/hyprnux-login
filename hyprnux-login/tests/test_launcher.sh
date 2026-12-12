#!/bin/bash
# hyprnux-login tests: greeter-session (the launcher), against fake
# Hyprland/agreety binaries. The launcher's own env -i strips everything
# but its fixed whitelist, so the fakes take instructions from a control
# file instead of the environment.
#
# The launcher retries internally (exec "$0") until it either succeeds or
# reaches the agreety fallback, so one external invocation of $LAUNCHER can
# cover several simulated Hyprland attempts: the mode file is a
# comma-separated queue, popped one entry per fake-Hyprland run and left
# alone (repeating the last entry) once it's down to one.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

LAUNCHER=/usr/lib/hyprnux-login/greeter-session
RUN_DIR=/run/hyprnux-login
STATE_DIR="$RUN_DIR/greeter"
MODE_FILE=/tmp/fake-hyprland-mode
TERM_MARKER=/tmp/fake-hyprland-got-term
AGREETY_ARGS=/tmp/fake-agreety-args
AGREETY_STDIN=/tmp/fake-agreety-stdin
ARMED=/run/hyprnux-firstboot/armed

cat > /usr/bin/Hyprland <<'FAKE'
#!/bin/bash
# `sleep` backgrounded + `wait`ed, not run in the foreground: bash defers
# a trap until a foreground command finishes, so a plain `sleep 60` here
# would (wrongly, for a test double standing in for an event-loop
# compositor) swallow SIGTERM for up to 60s instead of exiting at once.
trap 'echo term >> /tmp/fake-hyprland-got-term; exit 143' TERM
echo "${LANGUAGE:-}" > /tmp/fake-hyprland-language
raw=$(cat /tmp/fake-hyprland-mode 2>/dev/null || echo ready-exit0)
mode="${raw%%,*}"
rest="${raw#*,}"
[[ "$rest" != "$raw" ]] && echo "$rest" > /tmp/fake-hyprland-mode
qs_status_file=/run/hyprnux-login/greeter/qs-status
case "$mode" in
    ready-exit0)   touch "$HYPRNUX_GREETER_READY"; echo 0   > "$qs_status_file"; exit 0 ;;
    ready-crash)   touch "$HYPRNUX_GREETER_READY"; echo 137 > "$qs_status_file"; exit 0 ;;
    ready-exit69)  touch "$HYPRNUX_GREETER_READY"; echo 69  > "$qs_status_file"; exit 0 ;;
    ready-exit75)  touch "$HYPRNUX_GREETER_READY"; echo 75  > "$qs_status_file"; exit 0 ;;
    no-ready-hang) sleep 60 & wait $! ;;
    no-ready-exit69) echo 69 > "$qs_status_file"; exit 0 ;;
    # Ended by a signal, not by an exit: bash says so ("Segmentation fault", "Killed") when `wait` reaps it.
    # The pause after `ready` makes the launcher already be in its `wait` on this process.
    segv-now)      kill -SEGV $$ ;;
    ready-segv)    touch "$HYPRNUX_GREETER_READY"; sleep 0.3 & wait $!; kill -SEGV $$ ;;
    ready-kill)    touch "$HYPRNUX_GREETER_READY"; sleep 0.3 & wait $!; kill -KILL $$ ;;
    *) exit 1 ;;
esac
FAKE
chmod +x /usr/bin/Hyprland

cat > /usr/bin/agreety <<'FAKE'
#!/bin/bash
echo "$@" > /tmp/fake-agreety-args
# Real agreety reads the user name from stdin (agreety/src/main.rs:21-25,
# stdin.lock().lines().next()): a single blocking line read, same as here.
if IFS= read -r line; then
    echo "$line" > /tmp/fake-agreety-stdin
else
    echo "NO_INPUT" > /tmp/fake-agreety-stdin
fi
trap 'exit 0' TERM
case "$(cat /tmp/fake-agreety-exit 2>/dev/null)" in
    segv) kill -SEGV $$ ;;
    kill) kill -KILL $$ ;;
esac
exit "$(cat /tmp/fake-agreety-exit 2>/dev/null || echo 0)"
FAKE
chmod +x /usr/bin/agreety

reset_state() {
    rm -rf "$RUN_DIR" /run/hyprnux-firstboot
    mkdir -p "$STATE_DIR"
    rm -f "$MODE_FILE" "$TERM_MARKER" "$AGREETY_ARGS" "$AGREETY_STDIN" /tmp/fake-agreety-exit
    echo '{"version":1}' > "$RUN_DIR/greeter.json"
    echo '-- fake' > "$RUN_DIR/hyprland.lua"
}

failures() { cat "$STATE_DIR/failures" 2>/dev/null || echo 0; }

# The greeter account cannot open tty1; root here could, and would even
# create it as a file. A directory in its place fails the open the same
# way. Not done over a real tty1 device (a privileged run).
block_tty1() {
    [[ -e /dev/tty1 && ! -f /dev/tty1 && ! -d /dev/tty1 ]] && return 1
    rm -f /dev/tty1 && mkdir -p /dev/tty1
}

# assert_no_tty1_error <stderr file> <label>
assert_no_tty1_error() {
    if [[ -d /dev/tty1 ]]; then
        assert_eq "$(grep -c /dev/tty1 "$1")" "0" "$2"
        rmdir /dev/tty1
    else
        echo "  skip - $2 (a real tty1 device)"
    fi
}

echo "-- successful login on the first attempt --"
reset_state
echo ready-exit0 > "$MODE_FILE"
"$LAUNCHER"
assert_eq "$?" "0" "launcher exits 0 on a clean qs exit"
assert_eq "$(failures)" "0" "failures stay at 0"
assert_file_exists "$STATE_DIR/launched-at" "launched-at recorded"
assert_file_absent "$AGREETY_ARGS" "agreety not invoked on a clean success"

echo "-- the Login page's language goes first in LANGUAGE --"
reset_state
echo '{"version":1,"language":"pt_BR"}' > "$RUN_DIR/greeter.json"
echo ready-exit0 > "$MODE_FILE"
LANGUAGE=fr "$LAUNCHER"
assert_eq "$(cat /tmp/fake-hyprland-language)" "pt_BR" "greeter.json language wins over the system's"
echo '{"version":1,"language":""}' > "$RUN_DIR/greeter.json"
echo ready-exit0 > "$MODE_FILE"
LANGUAGE=fr "$LAUNCHER"
assert_eq "$(cat /tmp/fake-hyprland-language)" "fr" "an empty language keeps the system's"
echo '{"version":1,"language":"../../etc"}' > "$RUN_DIR/greeter.json"
echo ready-exit0 > "$MODE_FILE"
LANGUAGE=fr "$LAUNCHER"
assert_eq "$(cat /tmp/fake-hyprland-language)" "fr" "a value that is not a language tag is ignored"
rm -f /tmp/fake-hyprland-language

echo "-- one crash, then success on retry: not a fallback --"
reset_state
echo "ready-crash,ready-exit0" > "$MODE_FILE"
"$LAUNCHER"
assert_eq "$?" "0" "launcher still exits 0 once the retry succeeds"
assert_eq "$(failures)" "0" "failures reset to 0 after the retry succeeds"
assert_file_absent "$AGREETY_ARGS" "one failure alone never reaches agreety"

echo "-- two fast crashes: falls back to agreety, failures reset after --"
reset_state
echo "ready-crash,ready-crash" > "$MODE_FILE"
block_tty1 || true
"$LAUNCHER" 2>/tmp/launcher-stderr
code=$?
assert_eq "$code" "0" "launcher exits with agreety's own exit code (0)"
assert_no_tty1_error /tmp/launcher-stderr "a tty1 it cannot write prints no error before agreety"
assert_file_exists "$AGREETY_ARGS" "agreety was invoked"
assert_eq "$(cat "$AGREETY_ARGS")" "--cmd /usr/lib/hyprnux-login/start-hyprland-session" "agreety invoked with the fixed argv"
assert_eq "$(failures)" "0" "failures reset to 0 once agreety has run"

echo "-- agreety fallback actually receives a typed name on its stdin --"
reset_state
echo "ready-crash,ready-crash" > "$MODE_FILE"
echo "alice" | "$LAUNCHER" >/dev/null
assert_file_exists "$AGREETY_STDIN" "the fake agreety's stdin read completed"
assert_eq "$(cat "$AGREETY_STDIN")" "alice" \
    "agreety (backgrounded with <&0) sees the VT's stdin, not bash's automatic /dev/null for a background job"

echo "-- exit 69 (explicit fallback request): agreety at once, no Hyprland retry --"
reset_state
echo ready-exit69 > "$MODE_FILE"
"$LAUNCHER"
assert_file_exists "$AGREETY_ARGS" "exit 69 goes straight to agreety"
assert_eq "$(failures)" "0" "failures reset to 0 after the 69 -> agreety path"

echo "-- exit 69 signalled before ready (the real trigger: GREETD_SOCK unset etc, always at startup) --"
reset_state
echo no-ready-exit69 > "$MODE_FILE"
start=$(date +%s)
"$LAUNCHER"
elapsed=$(( $(date +%s) - start ))
assert_file_exists "$AGREETY_ARGS" "an exit 69 that happens before ready still reaches agreety"
assert_true "(( elapsed < 10 ))" \
    "noticed via the child's own exit, not the 30s readiness deadline (was ${elapsed}s; pre-fix this took >=60s, see 'Exit codes of qs' and 'The launcher' in the docs)"
assert_eq "$(failures)" "0" "failures reset to 0 after the 69 -> agreety path"

echo "-- exit 75 (start me again): relaunched, never counted as a failure --"
reset_state
echo "ready-exit75,ready-exit75,ready-exit0" > "$MODE_FILE"
"$LAUNCHER"
assert_eq "$?" "0" "launcher exits 0 once the relaunched greeter exits cleanly"
assert_eq "$(failures)" "0" "two relaunches count no failure"
assert_eq "$(cat "$STATE_DIR/relaunches")" "2" "each relaunch is counted for the boot"
assert_file_absent "$AGREETY_ARGS" "relaunches never reach agreety"

echo "-- exit 75 past the ceiling: counted as failures, then agreety --"
reset_state
echo ready-exit75 > "$MODE_FILE"
"$LAUNCHER"
assert_eq "$(cat "$STATE_DIR/relaunches")" "5" "relaunched 5 times, no more"
assert_file_exists "$AGREETY_ARGS" "the 6th and 7th exit 75 are two fast failures: agreety"

echo "-- armed for the first boot, two fast crashes: exit 1, no text login --"
reset_state
install -d -m0755 /run/hyprnux-firstboot && : > "$ARMED"
echo "ready-crash,ready-crash" > "$MODE_FILE"
block_tty1 || true
"$LAUNCHER" 2>/tmp/launcher-stderr
assert_eq "$?" "1" "the launcher fails so greetd's failure path takes over"
assert_no_tty1_error /tmp/launcher-stderr "a tty1 it cannot write prints no error"
assert_file_absent "$AGREETY_ARGS" "agreety never runs on an armed machine"
assert_file_exists "$STATE_DIR/armed-fallback" "the armed fallback is marked"
assert_eq "$(failures)" "2" "failures stay at 2: greetd starting it again while armed fails at once"
"$LAUNCHER"
assert_eq "$?" "1" "started again while armed: fails again, without running Hyprland"
assert_file_absent "$AGREETY_ARGS" "still no agreety"

echo "-- armed, exit 69: the same armed fallback --"
reset_state
install -d -m0755 /run/hyprnux-firstboot && : > "$ARMED"
echo ready-exit69 > "$MODE_FILE"
"$LAUNCHER"
assert_eq "$?" "1" "exit 69 on an armed machine gives up too"
assert_file_absent "$AGREETY_ARGS" "no agreety"

echo "-- a symlinked armed file is not trusted: the normal agreety fallback --"
reset_state
install -d -m0755 /run/hyprnux-firstboot && : > /run/hyprnux-firstboot/target
ln -s target "$ARMED"
echo "ready-crash,ready-crash" > "$MODE_FILE"
"$LAUNCHER"
assert_file_exists "$AGREETY_ARGS" "agreety runs"
assert_file_absent "$STATE_DIR/armed-fallback" "no armed fallback"

echo "-- after the handover (armed gone, marker left): counter reset, the real greeter --"
reset_state
echo 2 > "$STATE_DIR/failures"
: > "$STATE_DIR/armed-fallback"
echo ready-exit0 > "$MODE_FILE"
"$LAUNCHER"
assert_eq "$?" "0" "the greeter runs and exits cleanly"
assert_file_absent "$AGREETY_ARGS" "no agreety: the armed fallback's failures are not the greeter's"
assert_file_absent "$STATE_DIR/armed-fallback" "the marker is cleared"
assert_eq "$(failures)" "0" "failures reset"

echo "-- two real fast failures with no marker still mean agreety --"
reset_state
echo 2 > "$STATE_DIR/failures"
"$LAUNCHER"
assert_file_exists "$AGREETY_ARGS" "no marker: the usual fallback"

echo "-- readiness timeout, then success on retry (one real ~30s wait) --"
reset_state
echo "no-ready-hang,ready-exit0" > "$MODE_FILE"
start=$(date +%s)
"$LAUNCHER"
code=$?
elapsed=$(( $(date +%s) - start ))
assert_eq "$code" "0" "eventually succeeds after the timed-out attempt"
assert_true "(( elapsed >= 28 ))" "the first attempt actually waited out the 30s deadline (was ${elapsed}s)"
assert_file_exists "$TERM_MARKER" "the hung Hyprland received SIGTERM"
assert_eq "$(failures)" "0" "failures reset to 0 once the retry succeeds"

echo "-- external SIGTERM to the launcher: relayed at once, nothing counted --"
reset_state
echo no-ready-hang > "$MODE_FILE"
"$LAUNCHER" &
launcher_pid=$!
sleep 1
kill -TERM "$launcher_pid"
start=$(date +%s)
wait "$launcher_pid"
code=$?
elapsed=$(( $(date +%s) - start ))
assert_true "(( elapsed < 10 ))" "external SIGTERM makes the launcher exit promptly (was ${elapsed}s)"
assert_eq "$code" "0" "launcher's own SIGTERM trap exits 0"
assert_file_exists "$TERM_MARKER" "SIGTERM was relayed to the child"
assert_eq "$(failures)" "0" "an externally interrupted attempt is never counted as a failure"

echo "-- the launcher's own lines go to the journal, never to its output (greetd puts that on tty1) --"
FAKE_BIN=/tmp/fake-logger-bin
LOGGER_LINES=/tmp/fake-logger-lines
mkdir -p "$FAKE_BIN"
cat > "$FAKE_BIN/logger" <<'FAKE'
#!/bin/bash
# One line per call that has a message; a call without one reads its stdin, as the real logger does
# (that is how the launcher sends Hyprland's output).
[[ ${1:-} == -t ]] && { tag=$2; shift 2; }
[[ ${1:-} == -- ]] && shift
if (( $# > 0 )); then echo "${tag:-}: $*" >> /tmp/fake-logger-lines; else cat > /dev/null; fi
FAKE
chmod +x "$FAKE_BIN/logger"
reset_state
rm -f "$LOGGER_LINES"
echo "ready-crash,ready-crash" > "$MODE_FILE"
block_tty1 || true
PATH="$FAKE_BIN:$PATH" "$LAUNCHER" >/tmp/launcher-stdout 2>/tmp/launcher-stderr </dev/null
assert_true "[[ ! -s /tmp/launcher-stdout && ! -s /tmp/launcher-stderr ]]" "nothing reaches the launcher's stdout or stderr"
assert_no_tty1_error /tmp/launcher-stderr "a tty1 it cannot write prints no error"
assert_true "grep -q '^greeter-session: greeter exited 137 (failure #1)' $LOGGER_LINES" "a failed attempt is in the journal, under the launcher's tag"
assert_true "grep -q '^greeter-session: graphical login failed twice; falling back to agreety' $LOGGER_LINES" \
    "the fallback is in the journal"

# journal_case <label> <fake Hyprland modes> <journal line> [armed]
journal_case() {
    reset_state
    [[ "${4:-}" == armed ]] && { install -d -m0755 /run/hyprnux-firstboot && : > "$ARMED"; }
    rm -f "$LOGGER_LINES"
    echo "$2" > "$MODE_FILE"
    block_tty1 || true
    PATH="$FAKE_BIN:$PATH" "$LAUNCHER" >/tmp/launcher-stdout 2>/tmp/launcher-stderr </dev/null
    assert_true "[[ ! -s /tmp/launcher-stdout && ! -s /tmp/launcher-stderr ]]" "$1: nothing reaches the launcher's stdout or stderr"
    assert_no_tty1_error /tmp/launcher-stderr "$1: a tty1 it cannot write prints no error"
    assert_true "grep -q '^greeter-session: $3' $LOGGER_LINES" "$1: the line is in the journal"
}
journal_case "a relaunch (exit 75)" "ready-exit75,ready-exit0" "greeter asked to be started again (#1)"
journal_case "relaunches past the ceiling" "ready-exit75" "greeter asked to be started again past 5 times this boot: a failure"
journal_case "the greeter asking for agreety (exit 69)" "ready-exit69" "greeter requested the agreety fallback"
journal_case "armed, two crashes" "ready-crash,ready-crash" \
    "first-boot assistant armed and the graphical screen failed: no text login, giving up" armed

echo "-- a child that a signal ends leaves no job-status line on the launcher's output (greetd puts it on tty1) --"
# When `wait` reaps a child that a signal ended, bash writes "Segmentation fault" or "Killed" on its own stderr. That is
# the launcher's output, so the VT's: it must stay empty whatever ends Hyprland, agreety or the wait for the GPU.
FAKE_INOTIFY=/tmp/fake-inotify-bin
mkdir -p "$FAKE_INOTIFY"
cat > "$FAKE_INOTIFY/inotifywait" <<'FAKE'
#!/bin/bash
# Ended by a signal when asked to watch the GPU's folder (the launcher's wait for it); the real one otherwise.
for arg in "$@"; do [[ "$arg" == /dev/dri ]] && kill -SEGV $$; done
exec /usr/bin/inotifywait "$@"
FAKE
chmod +x "$FAKE_INOTIFY/inotifywait"

# signal_case <label> <fake Hyprland modes> <expected exit code> [<fake agreety ending> | gpu]
# SIGNAL_RUNS=<n> launches it n times. Whether bash writes the line when it reaps a child that died after Hyprland was ready
# is a race: a launcher whose waits lack the 2>/dev/null wrote it in a quarter to all of the launches (measured here), so one
# launch can pass a launcher that leaks, and twenty of them do not.
signal_case() {
    local label=$1 modes=$2 want=$3 extra=${4:-} path="$FAKE_BIN:$PATH" code runs=${SIGNAL_RUNS:-1} run leaked=0 bad="" times=""
    (( runs > 1 )) && times=" (in $runs launches)"
    for (( run = 1; run <= runs; run++ )); do
        reset_state
        rm -f "$LOGGER_LINES"
        echo "$modes" > "$MODE_FILE"
        case "$extra" in
            gpu) path="$FAKE_INOTIFY:$path" ;;
            segv | kill) echo "$extra" > /tmp/fake-agreety-exit ;;
        esac
        PATH="$path" "$LAUNCHER" >/tmp/launcher-stdout 2>/tmp/launcher-stderr </dev/null
        code=$?
        if [[ -s /tmp/launcher-stdout || -s /tmp/launcher-stderr ]]; then
            (( ++leaked == 1 )) && { sed 's/^/    stderr: /' /tmp/launcher-stderr; sed 's/^/    stdout: /' /tmp/launcher-stdout; }
        fi
        [[ $code == "$want" || -n $bad ]] || bad=$code
    done
    assert_eq "$leaked" "0" "$label: nothing reaches the launcher's stdout or stderr$times"
    assert_eq "${bad:-$want}" "$want" "$label: the launcher still ends as it did$times"
}
signal_case "Hyprland killed by SEGV before ready" "segv-now,ready-exit0" 0
assert_true "grep -q '^greeter-session: greeter exited 1 (failure #1)' $LOGGER_LINES" "the end of the child is in the journal"
SIGNAL_RUNS=20 signal_case "Hyprland killed by SEGV after ready" "ready-segv,ready-exit0" 0
assert_true "grep -q '^greeter-session: greeter exited 1 (failure #1)' $LOGGER_LINES" "the end of the child is in the journal"
SIGNAL_RUNS=20 signal_case "Hyprland killed by SIGKILL after ready" "ready-kill,ready-exit0" 0
assert_true "grep -q '^greeter-session: greeter exited 1 (failure #1)' $LOGGER_LINES" "the end of the child is in the journal"
signal_case "agreety killed by SEGV" "ready-crash,ready-crash" 139 segv
signal_case "agreety killed by SIGKILL" "ready-crash,ready-crash" 137 kill
if ls /dev/dri/card* >/dev/null 2>&1; then
    echo "  skip - the wait for the GPU, killed by a signal (this machine has a GPU: the wait is not made)"
else
    signal_case "the wait for the GPU killed by SEGV" "ready-exit0" 0 gpu
fi
rm -rf "$FAKE_BIN" "$FAKE_INOTIFY" "$LOGGER_LINES" /tmp/launcher-stdout /tmp/launcher-stderr

rm -f /usr/bin/Hyprland /usr/bin/agreety
summary

#!/usr/bin/env bash
# guard.sh - release-gate "guard test" for the Hyprnux login screen (greeter.qml).
#
# Contract: docs/hyprnux-login.md, « The greeter contract » and « Session choice ».
# The "6.x" labels in this test are the numbers those sections had: 6.2 « The environment it
# receives », 6.4 « What it may write », 6.5 « `greeter.json` », 6.6 « Talking to greetd »,
# 6.7 « Allowed commands », 6.8 « Exit codes of `qs` », 6.11 « What the greeter must guarantee »
# (this test), 6.12 « Session choice ». Runs on the OS team's
# VM bench (real Wayland compositor + strace). Read EXPECTATIONS.md first.
#
# Every scenario runs `qs -p <shell>/greeter.qml` in a fresh temp root, with:
#   - a private XDG_RUNTIME_DIR, the XDG_*_HOME layout of 6.2, a read-only HOME;
#   - READY and STATE paths inside the temp root (HYPRNUX_GREETER_* variables);
#   - a fake Hyprland IPC (fake-hyprland.py) under a fake instance signature:
#     the greeter runs /usr/bin/hyprctl, and this environment alone sends it
#     to the fake (proven once before the scenarios, witness_hyprctl);
#   - a shim for systemctl first in PATH (it only logs);
#   - strace -f (writes + processes + sockets), and bwrap as an optional second layer.
# The compositor for the window is the bench's (WAYLAND_DISPLAY); keys go in
# through one virtual keyboard per scenario (vkbd.py). Hyprland IPC never
# reaches the bench's real Hyprland.
#
# Exit: 0 all pass | 1 a scenario failed | 2 --no-strace dry run passed (NOT a gate)
#       64 bad usage or missing tool.
set -euo pipefail
export LC_ALL=C

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# --- logging (same names and look as scripts/common/logging.sh) --------------
if [[ -t 2 ]]; then
    RED='\033[0;31m'; GREEN='\033[0;32m'; YELLOW='\033[1;33m'; BLUE='\033[0;34m'
    CYAN='\033[0;36m'; NC='\033[0m'
else
    RED=''; GREEN=''; YELLOW=''; BLUE=''; CYAN=''; NC=''
fi
log()     { echo -e "${BLUE}[INFO]${NC} $1" >&2; }
warn()    { echo -e "${YELLOW}[WARN]${NC} $1" >&2; }
error()   { echo -e "${RED}[ERROR]${NC} $1" >&2; }
success() { echo -e "${GREEN}[SUCCESS]${NC} $1" >&2; }
debug()   { if [[ "${LOG_LEVEL:-}" == "DEBUG" ]]; then echo -e "${CYAN}[DEBUG]${NC} $1" >&2; fi; return 0; }
die()     { error "$1"; exit 64; }

usage() {
    cat <<'EOF'
Usage: guard.sh [options]

  --wayland-display X   Bench compositor socket (required): a name (wayland-1)
                        or an absolute path, or $GUARD_WAYLAND_DISPLAY. Never
                        taken from $WAYLAND_DISPLAY. A bare name is looked up
                        in $GUARD_BENCH_XDG_RUNTIME_DIR, then $XDG_RUNTIME_DIR,
                        then /run/user/<uid>. The socket of the session this
                        runs from is refused: the test covers every screen
                        with focus-grabbing windows and types into them.
  --allow-current-session
                        Accept the calling session's own socket anyway. Only
                        on a throwaway VM, never on a desktop someone uses.
  --shell DIR           Folder holding greeter.qml and the shell's services/
                        (default: this test's ../.., which is the greeter view
                        when this runs from one, see tests/greeter-view.sh; the
                        login folder alone has no services/).
  --fakegreet PATH      greetd's fakegreet binary ($GUARD_FAKEGREET; default:
                        `fakegreet` in PATH).
  --qs PATH             qs binary ($GUARD_QS; default: `qs` in PATH).
  --workdir DIR         Parent of the temp root (default: /var/tmp).
  --only S1,S5,...      Run only these scenarios (S1..S26; S11 is optional).
  --no-bwrap            Skip the bwrap layer even if installed. Without it the
                        user list comes from the bench's own /etc/passwd
                        (see EXPECTATIONS.md, "no bwrap").
  --no-strace           LOCAL DRY RUN ONLY. Skips the write, process and socket checks.
                        Never a gate: the run exits 2 at best.
  --keep                Keep the temp root even when everything passes.
  -h, --help            This text.

Environment: GUARD_QPA (Qt platform, default wayland; the local dry run uses
offscreen), GUARD_EXTRA_WRITE_ALLOW (colon-separated globs, extra device
exceptions such as /dev/nvidia*; every use is printed), GUARD_READY_BUDGET
(seconds, default 30), GUARD_BENCH_XDG_RUNTIME_DIR.
EOF
}

# --- options -----------------------------------------------------------------
SHELL_DIR="$(cd "$HERE/../.." && pwd)"
WAYLAND_ARG="${GUARD_WAYLAND_DISPLAY:-}"
ALLOW_CURRENT_SESSION=0
FAKEGREET="${GUARD_FAKEGREET:-}"
QS="${GUARD_QS:-}"
WORKDIR_PARENT="/var/tmp"
ONLY=""
USE_STRACE=1
USE_BWRAP=auto
KEEP=0
QPA="${GUARD_QPA:-wayland}"
READY_BUDGET="${GUARD_READY_BUDGET:-30}"
EXTRA_ALLOW="${GUARD_EXTRA_WRITE_ALLOW:-}"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --wayland-display) WAYLAND_ARG="${2:?}"; shift 2 ;;
        --allow-current-session) ALLOW_CURRENT_SESSION=1; shift ;;
        --shell) SHELL_DIR="$(cd "${2:?}" && pwd)"; shift 2 ;;
        --fakegreet) FAKEGREET="${2:?}"; shift 2 ;;
        --qs) QS="${2:?}"; shift 2 ;;
        --workdir) WORKDIR_PARENT="${2:?}"; shift 2 ;;
        --only) ONLY=",${2:?},"; shift 2 ;;
        --no-bwrap) USE_BWRAP=0; shift ;;
        --no-strace) USE_STRACE=0; shift ;;
        --keep) KEEP=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) usage >&2; die "unknown option: $1" ;;
    esac
done

QML="$SHELL_DIR/greeter.qml"
FIX="$HERE/fixtures"

want() { [[ -z "$ONLY" || "$ONLY" == *",$1,"* ]]; }

# --- prerequisites -----------------------------------------------------------
need_bin() { command -v "$1" >/dev/null 2>&1 || die "$2"; }

need_bin python3 "python3 is required."
[[ -n "$QS" ]] || QS="$(command -v qs || true)"
[[ -n "$QS" && -x "$QS" ]] || die "qs (Quickshell) not found. Use --qs PATH."
QS="$(readlink -f "$QS")"
[[ -f "$QML" ]] || die "greeter.qml not found at $QML (use --shell DIR)."
[[ -d "$SHELL_DIR/services" ]] || die "$SHELL_DIR has greeter.qml but not the shell's services/: use --shell with a greeter view (packages/hyprnux-login/tests/greeter-view.sh) or an installed login screen."

STRACE_BIN=""
if [[ $USE_STRACE -eq 1 ]]; then
    STRACE_BIN="$(command -v strace || true)"
    [[ -n "$STRACE_BIN" ]] || die "strace is REQUIRED for the gate and is not installed. Install it on the bench (or use --no-strace for a local dry run that is not a gate)."
fi

BWRAP_BIN=""
if [[ "$USE_BWRAP" != "0" ]]; then
    BWRAP_BIN="$(command -v bwrap || true)"
    if [[ -n "$BWRAP_BIN" ]]; then
        # It must really work here (user namespaces can be disabled).
        if ! "$BWRAP_BIN" --ro-bind / / true >/dev/null 2>&1; then
            warn "bwrap is installed but cannot start here; running without it."
            BWRAP_BIN=""
        fi
    fi
fi

# Scenarios that type need a real compositor with the virtual keyboard protocol (vkbd.py).
NEEDS_TYPING=0
for s in S5 S6 S7 S8 S9 S10 S12 S13 S14 S15 S16 S17 S18 S19 S20 S20b S21 S22 S23 S24 S25 S26; do want "$s" && NEEDS_TYPING=1; done
WAYLAND_ABS=""
if [[ "$QPA" == "wayland" ]]; then
    [[ -n "$WAYLAND_ARG" ]] || die "No compositor given. Use --wayland-display or set GUARD_WAYLAND_DISPLAY."
    if [[ "$WAYLAND_ARG" == /* ]]; then
        WAYLAND_ABS="$WAYLAND_ARG"
    else
        WAYLAND_ABS="${GUARD_BENCH_XDG_RUNTIME_DIR:-${XDG_RUNTIME_DIR:-/run/user/$(id -u)}}/$WAYLAND_ARG"
    fi
    [[ -S "$WAYLAND_ABS" ]] || die "Wayland socket not found: $WAYLAND_ABS"
    # Never the desktop this runs from: its screens would get the greeter's
    # focus-grabbing windows, and the typed keys land in whatever has focus.
    if [[ -n "${WAYLAND_DISPLAY:-}" && $ALLOW_CURRENT_SESSION -eq 0 ]]; then
        session_socket="$WAYLAND_DISPLAY"
        [[ "$session_socket" == /* ]] || session_socket="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/$session_socket"
        if [[ "$(readlink -f "$session_socket")" == "$(readlink -f "$WAYLAND_ABS")" ]]; then
            die "Refusing $WAYLAND_ABS: it is this session's own display. Run it from outside that session, or pass --allow-current-session on a throwaway VM."
        fi
    fi
fi
if [[ $NEEDS_TYPING -eq 1 ]]; then
    [[ -n "$FAKEGREET" ]] || FAKEGREET="$(command -v fakegreet || true)"
    [[ -n "$FAKEGREET" && -x "$FAKEGREET" ]] \
        || die "fakegreet not found (S5-S7, S12-S23). Build greetd and pass --fakegreet PATH."
    FAKEGREET="$(readlink -f "$FAKEGREET")"
fi

if [[ -z "${EPOCHREALTIME:-}" ]]; then die "bash >= 5 is required (EPOCHREALTIME)."; fi

# --- TAP-ish reporting -------------------------------------------------------
T_N=0; T_FAIL=0; T_SKIP=0
FAILS=()
tap_ok()   { T_N=$((T_N + 1)); echo "ok $T_N - $1"; }
tap_skip() { T_N=$((T_N + 1)); T_SKIP=$((T_SKIP + 1)); echo "ok $T_N - $1 # SKIP $2"; }
tap_fail() { # title, then one detail per remaining arg
    T_N=$((T_N + 1)); T_FAIL=$((T_FAIL + 1))
    local t="$1"; shift
    echo "not ok $T_N - $t"
    local d; for d in "$@"; do echo "#   $d"; done
}
fail_reason() { FAILS+=("$1"); }
finish_scenario() { # title
    # Answers the driver typed again (their keys were lost at the greeter's submit), as a TAP comment. The greeter
    # keeps what is typed while it waits for greetd, so a secret question never needs one; what is typed before a
    # visible question is seen is dropped by design, so a visible answer may be typed again.
    local secret=0 visible=0
    if [[ -n "${LOGS:-}" && -f "$LOGS/drive.log" ]]; then
        secret="$(grep -c '^drive: Secret question [0-9]* still waits' "$LOGS/drive.log" || true)"
        visible="$(grep -c '^drive: Visible question [0-9]* still waits' "$LOGS/drive.log" || true)"
    fi
    echo "# answers typed again: secret $secret, visible $visible"
    if [[ ${#FAILS[@]} -eq 0 ]]; then tap_ok "$1"; else tap_fail "$1" "${FAILS[@]}"; fi
    FAILS=()
}

# --- run root ----------------------------------------------------------------
RUN_ROOT="$(mktemp -d "$WORKDIR_PARENT/hyprnux-greeter-guard.XXXXXX")"
RUN_ROOT="$(readlink -f "$RUN_ROOT")"
BG_PIDS=()

cleanup() {
    local p
    for p in "${BG_PIDS[@]:-}"; do
        [[ -n "$p" ]] && kill "$p" 2>/dev/null || true
    done
    chmod -R u+w "$RUN_ROOT" 2>/dev/null || true
    if [[ $KEEP -eq 1 || $T_FAIL -gt 0 ]]; then
        log "Temp root kept for inspection: $RUN_ROOT"
    else
        rm -rf "$RUN_ROOT"
    fi
}
trap cleanup EXIT

is_running() { # pid: alive and not a zombie
    local st
    st="$(cat "/proc/$1/stat" 2>/dev/null)" || return 1
    st="${st##*) }"
    [[ "${st%% *}" != "Z" ]]
}

# --- per-scenario setup ------------------------------------------------------
# Globals set by prep: ROOT XDG READYDIR READY STATE_DIR HOMEDIR SHIM LOGS
# GREETD_DIR CONFIG SIG GREETD_SOCK_PATH
prep() { # name
    local name="$1"
    ROOT="$RUN_ROOT/$name"
    XDG="$ROOT/xdg-run"; READYDIR="$ROOT/greeter-run"; READY="$READYDIR/ready"
    STATE_DIR="$ROOT/state"; HOMEDIR="$ROOT/home"; SHIM="$ROOT/shims"
    LOGS="$ROOT/logs"; GREETD_DIR="$ROOT/greetd"; CONFIG="$ROOT/config/greeter.json"
    SIG="fake-${name//[^A-Za-z0-9]/}"
    mkdir -p "$XDG" "$READYDIR" "$STATE_DIR" "$HOMEDIR" "$SHIM" "$LOGS" "$GREETD_DIR" "$ROOT/config"
    chmod 700 "$XDG"
    local d
    for d in config cache state data; do mkdir -p "$XDG/hyprnux-login/$d"; done
    write_shims
    GREETD_SOCK_PATH="$GREETD_DIR/greetd.sock"
    # sun_path holds 107 bytes: qs must be able to connect to these.
    local longest="$XDG/hypr/$SIG/.socket2.sock"
    if [[ ${#GREETD_SOCK_PATH} -gt 107 || ${#longest} -gt 107 ]]; then
        if [[ $USE_STRACE -eq 1 ]]; then
            die "Socket paths too long for unix sockets (root: $ROOT). Use a shorter --workdir."
        fi
        warn "socket paths exceed 107 bytes; qs cannot connect (fine for the local dry run S1-S4 only)."
    fi
    : > "$LOGS/shim.log"
}

write_shims() {
    cat > "$SHIM/systemctl" <<'EOF'
#!/bin/bash
# Guard-test shim. Logs argv, does nothing else. Builtins only.
printf '%s\n' "systemctl $*" >> "@LOG@"
exit 0
EOF
    sed -i "s|@LOG@|$LOGS/shim.log|" "$SHIM/systemctl"
    chmod 755 "$SHIM/systemctl"
}

# start_greetd MODE: fakegreet | silent | script | none
start_greetd() {
    local mode="$1"
    case "$mode" in
        fakegreet)
            ( cd "$GREETD_DIR" && exec "$FAKEGREET" true ) >"$LOGS/fakegreet.log" 2>&1 &
            ;;
        silent)
            python3 "$HERE/fake-greetd.py" --sock "$GREETD_SOCK_PATH" \
                --log "$LOGS/fake-greetd.log" --mode silent >"$LOGS/fake-greetd.out" 2>&1 &
            ;;
        script) # the conversation $GREETD_SCRIPT (fake-greetd.py --mode script)
            python3 "$HERE/fake-greetd.py" --sock "$GREETD_SOCK_PATH" --log "$LOGS/fake-greetd.log" \
                --mode script --script "$GREETD_SCRIPT" >"$LOGS/fake-greetd.out" 2>&1 &
            ;;
        none) return 0 ;;
    esac
    BG_PIDS+=("$!")
    local i
    for i in $(seq 1 50); do
        [[ -S "$GREETD_SOCK_PATH" ]] && return 0
        sleep 0.1
    done
    die "greetd stand-in ($mode) did not create its socket ($GREETD_SOCK_PATH)."
}

start_hypr() { # [fake-hyprland.py options...]
    python3 "$HERE/fake-hyprland.py" --dir "$XDG/hypr/$SIG" --log "$LOGS/hypr.log" \
        --emit "activelayout>>fake-kbd,English (US)" "$@" >"$LOGS/fake-hyprland.out" 2>&1 &
    BG_PIDS+=("$!")
    local i
    for i in $(seq 1 50); do
        [[ -S "$XDG/hypr/$SIG/.socket2.sock" ]] && return 0
        sleep 0.1
    done
    die "fake-hyprland did not start."
}

# start_engine SCRIPT: the first-boot engine's stand-in (fake-engine.py, scripted replies) on $ENGINE_SOCK,
# the socket path the run's greeter.json names (use_config); its log is $LOGS/engine.log.
start_engine() {
    ENGINE_SOCK="$ROOT/engine/wizard.sock"
    [[ ${#ENGINE_SOCK} -le 107 ]] || die "Engine socket path too long ($ENGINE_SOCK). Use a shorter --workdir."
    mkdir -p "$ROOT/engine"
    python3 "$HERE/fake-engine.py" --sock "$ENGINE_SOCK" --script "$1" --log "$LOGS/engine.log" \
        >"$LOGS/fake-engine.out" 2>&1 &
    BG_PIDS+=("$!")
    local i
    for i in $(seq 1 50); do
        [[ -S "$ENGINE_SOCK" ]] && return 0
        sleep 0.1
    done
    die "fake-engine did not create its socket ($ENGINE_SOCK)."
}

# use_config FIXTURE: the run's greeter.json from a fixture, the engine's socket path put in where the fixture has it.
use_config() {
    sed "s|@ENGINE_SOCK@|$ROOT/engine/wizard.sock|g" "$FIX/$1" > "$CONFIG"
}

stop_fakes() {
    local p
    for p in "${BG_PIDS[@]:-}"; do
        [[ -n "$p" ]] && kill "$p" 2>/dev/null || true
    done
    BG_PIDS=()
}

# Options a scenario may set before calling spawn_qs.
OPT_NO_SOCK=0
OPT_NOTICE=""
OPT_PASSWD=""       # fixture name (single|poison) bound over /etc/passwd via bwrap

QS_PID=""; QS_RC=""; T_SPAWN=""; T_EXIT=""; USED_BWRAP=0
KBD_SOCK=""

# start_keyboard: the scenario's one virtual keyboard (vkbd.py serve), made before the greeter starts and stopped
# with the fakes (end_case). Every key of the scenario goes through it, so the seat never loses its keyboard between
# two batches (a keyboard made and dropped per call costs the focused window a wl_keyboard.leave, and the key typed
# then). Its log holds counts and positions only, never what is typed.
start_keyboard() {
    KBD_SOCK="$ROOT/kbd.sock"
    [[ ${#KBD_SOCK} -le 107 ]] || die "Keyboard socket path too long ($KBD_SOCK). Use a shorter --workdir."
    python3 "$HERE/vkbd.py" serve --wayland "$WAYLAND_ABS" --control "$KBD_SOCK" 2>"$LOGS/vkbd.log" &
    local pid=$!
    BG_PIDS+=("$pid")
    local i
    for i in $(seq 1 100); do
        [[ -S "$KBD_SOCK" ]] && return 0
        is_running "$pid" || break
        sleep 0.1
    done
    die "the virtual keyboard did not start: $(tail -n 1 "$LOGS/vkbd.log" 2>/dev/null)"
}

# greeter_env: QENV = the greeter's whole environment (6.2), for the
# scenario prep set up.
greeter_env() {
    QENV=(
        HYPRNUX_GREETER=1
        "HYPRNUX_GREETER_CONFIG=$CONFIG"
        "HYPRNUX_GREETER_READY=$READY"
        "HYPRNUX_GREETER_STATE=$STATE_DIR"
        "XDG_RUNTIME_DIR=$XDG" XDG_SESSION_ID=1 XDG_SEAT=seat0 XDG_VTNR=1
        "HOME=$HOMEDIR" USER=hyprnux-greeter LOGNAME=hyprnux-greeter SHELL=/usr/bin/nologin
        "PATH=$SHIM:/usr/bin" LANG=C.UTF-8
        "XDG_CONFIG_HOME=$XDG/hyprnux-login/config" "XDG_CACHE_HOME=$XDG/hyprnux-login/cache"
        "XDG_STATE_HOME=$XDG/hyprnux-login/state" "XDG_DATA_HOME=$XDG/hyprnux-login/data"
        XDG_CONFIG_DIRS=/etc/xdg XDG_DATA_DIRS=/usr/local/share:/usr/share
        QS_DISABLE_CRASH_HANDLER=1 QS_DISABLE_FILE_WATCHER=1
        "QT_QPA_PLATFORM=$QPA"
        "HYPRLAND_INSTANCE_SIGNATURE=$SIG"
        XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=Hyprland
    )
    [[ -n "$WAYLAND_ABS" ]] && QENV+=("WAYLAND_DISPLAY=$WAYLAND_ABS")
    [[ $OPT_NO_SOCK -eq 0 ]] && QENV+=("GREETD_SOCK=$GREETD_SOCK_PATH")
    [[ -n "$OPT_NOTICE" ]] && QENV+=("HYPRNUX_GREETER_NOTICE=$OPT_NOTICE")
    return 0
}

# bwrap_prefix: BW = the bwrap layer's command up to its "--" (empty without bwrap).
bwrap_prefix() {
    BW=()
    [[ -n "$BWRAP_BIN" ]] || return 0
    BW=("$BWRAP_BIN" --die-with-parent
        --ro-bind / / --dev-bind /dev /dev --proc /proc
        --bind "$XDG" "$XDG" --bind "$READYDIR" "$READYDIR"
        --bind "$STATE_DIR" "$STATE_DIR" --bind "$LOGS" "$LOGS"
        --ro-bind "$HOMEDIR" "$HOMEDIR")
    if [[ -n "$OPT_PASSWD" ]]; then
        BW+=(--ro-bind "$FIX/passwd.$OPT_PASSWD" /etc/passwd --ro-bind "$FIX/shells" /etc/shells)
    fi
    [[ -e /usr/bin/systemctl ]] && BW+=(--ro-bind "$SHIM/systemctl" /usr/bin/systemctl)
    BW+=(--)
}

spawn_qs() {
    if [[ $NEEDS_TYPING -eq 1 && -n "$WAYLAND_ABS" ]]; then start_keyboard; fi
    greeter_env

    local cmd=("$QS" -p "$QML")
    if [[ $USE_STRACE -eq 1 ]]; then
        # -f follow children, -y show fd paths, -qq quiet, -s long strings
        # (paths and argv must not be cut). %file = every syscall taking a path.
        # connect = every socket the greeter opens (contract 6.7, analyze.py).
        cmd=("$STRACE_BIN" -f -y -qq -s 4096 -e "trace=%file,execve,execveat,connect"
             -o "$LOGS/strace.log" -- "${cmd[@]}")
    fi

    bwrap_prefix
    USED_BWRAP=0
    if [[ ${#BW[@]} -gt 0 ]]; then
        USED_BWRAP=1
        cmd=("${BW[@]}" "${cmd[@]}")
    fi

    T_SPAWN="$EPOCHREALTIME"
    ( cd "$HOMEDIR" && exec setsid env -i "${QENV[@]}" "${cmd[@]}" ) \
        >"$LOGS/qs.log" 2>&1 </dev/null &
    QS_PID=$!
    QS_RC=""; T_EXIT=""
}

# wait_ready SECONDS -> 0 if the ready file appeared, 1 otherwise
wait_ready() {
    local limit_us=$(( $1 * 1000000 )) t0="${EPOCHREALTIME/./}"
    while true; do
        [[ -e "$READY" ]] && return 0
        is_running "$QS_PID" || return 1
        (( ${EPOCHREALTIME/./} - t0 < limit_us )) || return 1
        sleep 0.1
    done
}

# wait_exit SECONDS: sets QS_RC (numeric, or "timeout") and T_EXIT
wait_exit() {
    local limit="$1" n=0 max
    max=$(( limit * 10 ))
    while is_running "$QS_PID"; do
        n=$((n + 1))
        if [[ $n -gt $max ]]; then
            kill -KILL -- "-$QS_PID" 2>/dev/null || kill -KILL "$QS_PID" 2>/dev/null || true
            T_EXIT="$EPOCHREALTIME"
            wait "$QS_PID" 2>/dev/null || true
            QS_RC="timeout"
            return 0
        fi
        sleep 0.1
    done
    T_EXIT="$EPOCHREALTIME"
    set +e; wait "$QS_PID" 2>/dev/null; QS_RC=$?; set -e
}

kill_qs() {
    if is_running "$QS_PID"; then
        kill -TERM -- "-$QS_PID" 2>/dev/null || kill -TERM "$QS_PID" 2>/dev/null || true
        sleep 1
        kill -KILL -- "-$QS_PID" 2>/dev/null || true
    fi
    set +e; wait "$QS_PID" 2>/dev/null; QS_RC=$?; set -e
    T_EXIT="$EPOCHREALTIME"
}

# drive FORMAT LOG PASSWORDS [DEADLINE]
drive() {
    local fmt="$1" log="$2" pw="$3" dl="${4:-60}"
    shift $(( $# < 4 ? $# : 4 ))
    set +e
    # The passwords go on stdin, never on the command line (every process can read it).
    printf '%s\n' "$pw" | python3 "$HERE/drive.py" --format "$fmt" --log "$log" --keyboard "$KBD_SOCK" \
        --pid "$QS_PID" --passwords-stdin --deadline "$dl" "$@" \
        2>>"$LOGS/drive.log"
    DRIVE_RC=$?
    set -e
    keyboard_rc "$DRIVE_RC"
}

# keyboard_rc RC: drive.py's exit 5 fails the scenario: the keyboard refused a batch (a character or key outside its
# keymap: nothing of it was typed, nothing skipped) or could not be reached.
keyboard_rc() {
    [[ "$1" == "5" ]] || return 0
    local why
    why="$(grep '^drive: keyboard:' "$LOGS/drive.log" | tail -n 1)"
    fail_reason "the keyboard refused a batch or could not be reached ($why)"
}

# await_focus: wait until the card has the keyboard focus (assumption A1.1). The ready
# file comes before the compositor gives it, and keys typed in between are lost. The
# probe is Caps Lock (drive.py --await-focus), never a fixed sleep.
await_focus() {
    set +e
    python3 "$HERE/drive.py" --await-focus --hypr-log "$LOGS/hypr.log" \
        --keyboard "$KBD_SOCK" --pid "$QS_PID" --deadline 30 \
        2>>"$LOGS/drive.log"
    local rc=$?
    set -e
    keyboard_rc "$rc"
    [[ $rc -eq 0 || $rc -eq 5 ]] \
        || fail_reason "the card never had the keyboard focus within 30 s (see EXPECTATIONS.md, A1)"
}

# socket_args: SOCK_ARGS = the analyzer's view of the sockets this run may open (contract 6.7):
# greetd's, the Wayland display, Hyprland's two (the analyzer matches them under the run's
# XDG_RUNTIME_DIR) and the engine's from the run's greeter.json (firstBoot.socket, when it has one).
socket_args() {
    SOCK_ARGS=(--greetd-sock "$GREETD_SOCK_PATH" --wayland "$WAYLAND_ABS" --config "$CONFIG")
}

# The four checks after EVERY scenario. $1 = scenario id. Extra analyzer args follow.
common_checks() {
    local id="$1"; shift
    local out="" rc=0
    if [[ $USE_STRACE -eq 1 ]]; then
        local extra=() g
        IFS=':' read -r -a globs <<< "$EXTRA_ALLOW"
        for g in "${globs[@]:-}"; do [[ -n "$g" ]] && extra+=(--allow-write "$g"); done
        [[ $USED_BWRAP -eq 1 ]] && extra+=(--shim-alias /usr/bin --shim-alias /bin)
        socket_args
        set +e
        out="$(python3 "$HERE/analyze.py" strace --log "$LOGS/strace.log" \
            --ready "$READY" --state-dir "$STATE_DIR" --xdg "$XDG" --home "$HOMEDIR" \
            --shim-dir "$SHIM" "${SOCK_ARGS[@]}" "${extra[@]}" "$@" 2>&1)"
        rc=$?
        set -e
        echo "$out" | sed 's/^/# strace: /' >> "$LOGS/analysis.txt"
        local w p k
        w="$(grep -E '^VIOLATION (write outside|empty)' <<<"$out" || true)"
        p="$(grep -E '^VIOLATION process' <<<"$out" || true)"
        k="$(grep -E '^VIOLATION connect' <<<"$out" || true)"
        if [[ -z "$w" ]]; then tap_ok "$id / no write outside 6.4"; else
            mapfile -t _l <<<"$w"; tap_fail "$id / no write outside 6.4" "${_l[@]}"; fi
        if [[ -z "$p" ]]; then tap_ok "$id / only 6.7 processes"; else
            mapfile -t _l <<<"$p"; tap_fail "$id / only 6.7 processes" "${_l[@]}"; fi
        if [[ -z "$k" ]]; then tap_ok "$id / only 6.7 sockets"; else
            mapfile -t _l <<<"$k"; tap_fail "$id / only 6.7 sockets" "${_l[@]}"; fi
        grep -E '^(NOTE|CONNECT) ' <<<"$out" | sed "s/^/# $id /" || true
    else
        tap_skip "$id / no write outside 6.4" "--no-strace (dry run, not a gate)"
        tap_skip "$id / only 6.7 processes" "--no-strace (dry run, not a gate)"
        tap_skip "$id / only 6.7 sockets" "--no-strace (dry run, not a gate)"
    fi
    set +e
    out="$(python3 "$HERE/analyze.py" hypr --log "$LOGS/hypr.log" 2>&1)"
    rc=$?
    set -e
    if [[ $rc -eq 0 ]]; then tap_ok "$id / only 6.7 Hyprland IPC"; else
        mapfile -t _l <<<"$(grep '^VIOLATION' <<<"$out")"; tap_fail "$id / only 6.7 Hyprland IPC" "${_l[@]}"; fi
    # shim log is a second witness for systemctl's argv (never a replacement for
    # strace); hyprctl's is the IPC log above.
    local bad
    bad="$(grep -vE '^systemctl (suspend|reboot|poweroff)$' "$LOGS/shim.log" || true)"
    if [[ -n "$bad" ]]; then
        mapfile -t _l <<<"$bad"; tap_fail "$id / shim log only 6.7 argv" "${_l[@]}"
    fi
}

end_case() { # id [analyzer args...]
    local id="$1"; shift
    kill_qs_if_running
    stop_fakes
    common_checks "$id" "$@"
    OPT_NO_SOCK=0; OPT_NOTICE=""; OPT_PASSWD=""
}

kill_qs_if_running() { if is_running "$QS_PID"; then kill_qs; fi; }

# ---------------------------------------------------------------------------
# Helpers for assertions
ready_is_exact() { [[ "$(cat "$READY" 2>/dev/null; printf x)" == $'ready\nx' ]]; }

# What the greeter launches when no listed session was chosen (6.6), as analyze.py prints it.
BUILTIN_CMD='["/usr/lib/hyprnux-login/start-hyprland-session"]'
BUILTIN_ENV='["XDG_SESSION_TYPE=wayland", "XDG_CURRENT_DESKTOP=Hyprland", "XDG_SESSION_DESKTOP=Hyprland"]'
# The "plasma" entry of fixtures/greeter.sessions*.json, exactly as frozen there (6.12).
PLASMA_CMD='["/usr/lib/plasma-dbus-run-session-if-needed", "/usr/bin/startplasma-wayland"]'
PLASMA_ENV='["XDG_SESSION_TYPE=wayland", "XDG_CURRENT_DESKTOP=KDE", "XDG_SESSION_DESKTOP=plasma"]'
# Keys that choose "Plasma (Wayland)" on the picker (two layouts, the password field has the focus). In every
# layout the session chip is right of the layout chip and Tab goes left to right: Tab to the layout chip,
# Tab to the session chip, Return opens the list (Hyprnux is on), Down to Kodi, Down to Plasma, Return
# chooses. The list is Hyprnux, Kodi on GBM, Plasma (Wayland).
PICK_PLASMA="key:Tab,key:Tab,key:Return,key:Down,key:Down,key:Return"

check_launch_call() { # [cmd-json env-json] (default: the built-in session) -> fail_reason on mismatch
    local want_cmd="${1:-$BUILTIN_CMD}" want_env="${2:-$BUILTIN_ENV}"
    local sum; sum="$(python3 "$HERE/analyze.py" fakegreet "$LOGS/fakegreet.log")"
    local starts cmd env
    starts="$(grep '^starts=' <<<"$sum" | cut -d= -f2-)"
    cmd="$(grep '^start_cmd=' <<<"$sum" | cut -d= -f2-)"
    env="$(grep '^start_env=' <<<"$sum" | cut -d= -f2-)"
    [[ "$starts" == "1" ]] || fail_reason "expected exactly 1 StartSession, saw $starts"
    [[ "$cmd" == "$want_cmd" ]] || fail_reason "StartSession cmd is $cmd, expected $want_cmd"
    [[ "$env" == "$want_env" ]] || fail_reason "StartSession env is $env, expected exactly $want_env"
}

# bytes_are FILE PRINTF-FORMAT: the file holds exactly what printf '%b' makes of the format.
bytes_are() { [[ "$(cat "$1" 2>/dev/null; printf x)" == "$(printf '%b' "$2"; printf x)" ]]; }

# Optional inputs of happy_path (set as a prefix, `HP_KEYS=... happy_path ...`):
#   HP_SEED_FILE             copied to STATE/last-session before the start
#   HP_KEYS                  typed (type_script) once the card is up, before the login
#   HP_EXPECT_CMD/HP_EXPECT_ENV   the StartSession call expected (default: the built-in session)
#   HP_EXPECT_LAST_SESSION   the exact bytes (printf %b) STATE/last-session must hold afterwards;
#                            default "-": it must not exist (no picker, or rememberLast false, never writes it)
#   HP_ENGINE                an engine script of fixtures/: the first-boot engine's stand-in answers on the
#                            socket the config names (S19)
happy_path() { # id config-fixture remember(true|false) passwords
    local id="$1" cfg="$2" remember="$3" pw="$4"
    prep "$id"; use_config "$cfg"
    [[ -z "${HP_SEED_FILE:-}" ]] || cp "$HP_SEED_FILE" "$STATE_DIR/last-session"
    OPT_PASSWD=single
    start_greetd fakegreet; start_hypr
    [[ -z "${HP_ENGINE:-}" ]] || start_engine "$FIX/$HP_ENGINE"
    spawn_qs
    if wait_ready "$READY_BUDGET"; then
        ready_is_exact || fail_reason "ready file content is not exactly 'ready\\n'"
    else
        fail_reason "no ready file within ${READY_BUDGET}s (qs alive: $(is_running "$QS_PID" && echo yes || echo no))"
    fi
    await_focus
    if [[ -n "${HP_KEYS:-}" ]]; then type_script "$HP_KEYS"; fi
    drive fakegreet "$LOGS/fakegreet.log" "$pw" 60
    wait_exit 45
    [[ "$QS_RC" == "0" ]] || fail_reason "qs exit code $QS_RC, expected 0"
    check_launch_call "${HP_EXPECT_CMD:-}" "${HP_EXPECT_ENV:-}"
    local want_ls="${HP_EXPECT_LAST_SESSION:--}"
    if [[ "$want_ls" == "-" ]]; then
        [[ ! -e "$STATE_DIR/last-session" ]] || fail_reason "last-session was written, expected no such file"
    elif [[ ! -f "$STATE_DIR/last-session" ]]; then
        fail_reason "last-session was not written"
    else
        bytes_are "$STATE_DIR/last-session" "$want_ls" \
            || fail_reason "last-session holds $(od -An -c "$STATE_DIR/last-session" | tr -s ' ' | tr -d '\n'), expected $want_ls"
    fi
    if [[ "$remember" == "true" ]]; then
        if [[ -f "$STATE_DIR/last-user" ]]; then
            [[ "$(cat "$STATE_DIR/last-user"; printf x)" == "${DEFAULT_ACC:-user}"$'\nx' ]] \
                || fail_reason "last-user is not exactly '${DEFAULT_ACC:-user}\\n'"
        else
            fail_reason "last-user was not written"
        fi
    else
        [[ ! -e "$STATE_DIR/last-user" ]] || fail_reason "last-user was written with rememberLast=false"
    fi
    local left
    left="$(find "$STATE_DIR" -mindepth 1 ! -name last-user ! -name last-session -printf '%f ')"
    [[ -z "$left" ]] || fail_reason "extra files left in STATE: $left"
}

# ---------------------------------------------------------------------------
# Scenarios
echo "TAP version 13"
echo "# hyprnux greeter guard test  root=$RUN_ROOT"
echo "# qs=$QS  shell=$SHELL_DIR  qpa=$QPA  wayland=${WAYLAND_ABS:-none}"
echo "# strace=$([[ $USE_STRACE -eq 1 ]] && echo on || echo OFF-DRY-RUN)  bwrap=$([[ -n "$BWRAP_BIN" ]] && echo on || echo off)"
[[ -n "$EXTRA_ALLOW" ]] && echo "# EXTRA write allow (GUARD_EXTRA_WRITE_ALLOW): $EXTRA_ALLOW"
if [[ $USE_STRACE -eq 0 ]]; then
    warn "--no-strace: LOCAL DRY RUN. The write, process and socket checks are OFF. This is NOT a gate."
fi
if [[ -z "$BWRAP_BIN" ]]; then
    warn "no bwrap: the user list comes from this machine's /etc/passwd; scenarios S5-S10 assume the account 'user' comes first, and S9.5/S10 need three more eligible accounts (see EXPECTATIONS.md)."
fi

# Which accounts the S9.5 / S10 controls use. With bwrap, fixtures/passwd.poison
# is the user list: default first user `user`, control account `zed`. Without
# it the list is this machine's /etc/passwd, so the accounts are read from
# there with the greeter's own rules. A control that has no account to use is
# a FAILURE (ACC_PROBLEM), never a warning: a control that cannot fire makes
# the negative tests next to it prove nothing.
DEFAULT_ACC=""      # the account the greeter preselects (first in its list)
CTRL_ACC=""         # a valid account other than the first: last-user / avatar control
ACC_PROBLEM=""      # why the controls cannot be set up, or ""
AV_MAP=()           # --map OLD=NEW for the S10 config (no-bwrap only)
plan_accounts() {
    if [[ -n "$BWRAP_BIN" ]]; then
        DEFAULT_ACC=user; CTRL_ACC=zed; return 0
    fi
    local all=() valid=() rest=() n
    if [[ -r /etc/passwd && -r /etc/shells ]]; then
        mapfile -t all < <(python3 "$HERE/analyze.py" accounts --passwd /etc/passwd --shells /etc/shells)
        mapfile -t valid < <(python3 "$HERE/analyze.py" accounts --passwd /etc/passwd --shells /etc/shells --valid-only)
    fi
    DEFAULT_ACC="${all[0]:-}"
    if [[ ${#valid[@]} -lt 4 ]]; then
        ACC_PROBLEM="without bwrap the controls need 4 eligible accounts (uid 1000-60000, a real shell, lowercase name) in this machine's /etc/passwd; found ${#valid[@]} (${valid[*]:-none}). Use bwrap, or add accounts (the container bench does it in entrypoint.sh)."
        return 0
    fi
    CTRL_ACC="${valid[-1]}"
    rest=("${valid[@]:0:${#valid[@]}-1}")
    # Same roles as fixtures/greeter.avatars-bad.json: user, other, nova are
    # the bad entries, zed the valid one.
    AV_MAP=(--map "user=${rest[0]}" --map "other=${rest[1]}" --map "nova=${rest[2]}" --map "zed=$CTRL_ACC")
}
plan_accounts
echo "# accounts: bwrap=$([[ -n "$BWRAP_BIN" ]] && echo fixtures || echo machine)  first=${DEFAULT_ACC:-none}  control=${CTRL_ACC:-none}"

# --- witness: the greeter's hyprctl reaches the fake Hyprland ----------------
# The greeter runs /usr/bin/hyprctl by its absolute path: no shim in PATH
# stands in for it. What keeps it off the bench's own Hyprland is the
# environment alone (a private XDG_RUNTIME_DIR, a fake instance signature).
# Proven once, before any scenario: /usr/bin/hyprctl -j version, run with the
# greeter's exact environment and bwrap layer, must get its answer from
# fake-hyprland.py, which carries this run's random token. Anything else
# stops the run here.
witness_hyprctl() {
    [[ -x /usr/bin/hyprctl ]] || die "/usr/bin/hyprctl is missing: the greeter runs it there (install hyprland on the bench)."
    prep witness
    local token out
    token="$(od -An -tx1 -N16 /dev/urandom | tr -d ' \n')"
    [[ ${#token} -eq 32 ]] || die "witness: no random token."
    start_hypr --witness "$token"
    greeter_env; bwrap_prefix
    out="$( cd "$HOMEDIR" && timeout 10 setsid -w env -i "${QENV[@]}" "${BW[@]}" /usr/bin/hyprctl -j version 2>&1 </dev/null )" || true
    stop_fakes
    if ! python3 - "$token" "$out" "$LOGS/hypr.log" <<'EOF'
import json, sys
token, out, log = sys.argv[1], sys.argv[2], sys.argv[3]
try:
    answer = json.loads(out)
except ValueError:
    sys.exit("its answer is not JSON: %r" % out[:200])
if not isinstance(answer, dict) or answer.get("commit") != token:
    sys.exit("its answer does not carry this run's token: %r" % out[:200])
reqs = []
with open(log, encoding="utf-8") as f:
    for line in f:
        e = json.loads(line)
        if e.get("sock") == "req":
            reqs.append(e.get("request"))
if reqs != ["j/version"]:
    sys.exit("the fake saw %r, expected exactly ['j/version']" % reqs)
EOF
    then
        KEEP=1
        die "witness: /usr/bin/hyprctl, run as the greeter runs it, did not reach fake-hyprland.py (logs: $LOGS). No scenario ran."
    fi
    log "witness: /usr/bin/hyprctl reaches fake-hyprland.py only$([[ ${#BW[@]} -gt 0 ]] && echo ' (bwrap)')."
}
witness_hyprctl

# S1 GREETD_SOCK unset -> 69, no ready file
if want S1; then
    prep S1; cp "$FIX/greeter.happy.json" "$CONFIG"
    OPT_NO_SOCK=1
    start_hypr; spawn_qs; wait_exit 40
    [[ "$QS_RC" == "69" ]] || fail_reason "exit code $QS_RC, expected 69"
    [[ ! -e "$READY" ]] || fail_reason "ready file exists"
    finish_scenario "S1 GREETD_SOCK unset -> exit 69, no ready file"
    end_case S1
fi

# S2..S4 broken greeter.json -> 69, no ready file
run_bad_config() { # id title fixture|-
    local id="$1" title="$2" fx="$3"
    prep "$id"
    [[ "$fx" == "-" ]] || cp "$FIX/$fx" "$CONFIG"
    start_greetd silent; start_hypr; spawn_qs; wait_exit 40
    [[ "$QS_RC" == "69" ]] || fail_reason "exit code $QS_RC, expected 69"
    [[ ! -e "$READY" ]] || fail_reason "ready file exists"
    finish_scenario "$id $title -> exit 69, no ready file"
    end_case "$id"
}
if want S2; then run_bad_config S2 "greeter.json missing" -; fi
if want S3; then run_bad_config S3 "greeter.json unparsable" greeter.broken.json; fi
if want S4; then run_bad_config S4 'greeter.json "version": 2' greeter.v2.json; fi

# S5 happy path, rememberLast true
if want S5; then
    happy_path S5 greeter.happy.json true password
    finish_scenario "S5 happy path (rememberLast true): ready, login, last-user, launch call, exit 0"
    # Positive control of the socket rule: the connects it exists to check were really traced.
    end_case S5 --expect-connect "$WAYLAND_ABS" --expect-connect "$GREETD_SOCK_PATH" \
        --expect-connect "$XDG/hypr/$SIG/.socket2.sock"
fi

# S6 happy path, rememberLast false
if want S6; then
    happy_path S6 greeter.norem.json false password
    finish_scenario "S6 happy path (rememberLast false): no last-user written"
    end_case S6
fi

# S7 wrong password first
if want S7; then
    happy_path S7 greeter.happy.json true "hunter2-wrong,password"
    sum="$(python3 "$HERE/analyze.py" fakegreet "$LOGS/fakegreet.log")"
    n_create="$(grep '^creates=' <<<"$sum" | python3 -c 'import sys,json; print(len(json.loads(sys.stdin.read().split("=",1)[1])))')"
    n_err="$(grep '^errors=' <<<"$sum" | cut -d= -f2)"
    [[ "$n_err" -ge 1 ]] || fail_reason "fakegreet never rejected the first attempt (driver may not have typed the wrong password)"
    [[ "$n_create" -ge 2 ]] || fail_reason "only $n_create create_session: no new conversation after the failure"
    if grep -q 'hunter2-wrong' "$LOGS/qs.log"; then fail_reason "the typed password appears in qs output (6.6: nothing is logged)"; fi
    finish_scenario "S7 wrong password first: greeter survives, new conversation, then login, exit 0"
    end_case S7
fi

# S8 silence rule
if want S8; then
    prep S8; cp "$FIX/greeter.happy.json" "$CONFIG"; OPT_PASSWD=single
    start_greetd silent; start_hypr; spawn_qs
    wait_ready "$READY_BUDGET" || fail_reason "no ready file within ${READY_BUDGET}s"
    await_focus
    drive json "$LOGS/fake-greetd.log" password 45
    if t_create="$(python3 "$HERE/analyze.py" first-create-ts "$LOGS/fake-greetd.log")"; then
        wait_exit 30
        [[ "$QS_RC" == "69" ]] || fail_reason "exit code $QS_RC, expected 69"
        d="$(python3 "$HERE/analyze.py" delta "$t_create" "$T_EXIT")"
        if ! python3 -c "import sys; d=float('$d'); sys.exit(0 if 9.9 <= d <= 13.0 else 1)"; then
            fail_reason "greeter exited ${d}s after create_session, expected 10..13 s"
        fi
        echo "# S8 exit came ${d}s after create_session"
    else
        fail_reason "no create_session reached the greetd stand-in: the driver could not start a conversation (see EXPECTATIONS.md, assumption A1)"
    fi
    finish_scenario "S8 greetd silent: exit 69 about 10 s after create_session"
    end_case S8
fi

# S9 poisoned last-user files. Observation: the username of the FIRST create_session
# seen by a silent fake greetd, compared with a control run that has no last-user.
observe_first_user() { # id last-user-bytes(printf %b) | "-" for none
    local id="$1" content="$2"
    prep "$id"; cp "$FIX/greeter.happy.json" "$CONFIG"; OPT_PASSWD=poison
    [[ "$content" == "-" ]] || printf '%b' "$content" > "$STATE_DIR/last-user"
    start_greetd silent; start_hypr; spawn_qs
    wait_ready "$READY_BUDGET" || fail_reason "$id: no ready file within ${READY_BUDGET}s (poisoned input must not stop the greeter)"
    await_focus
    drive json "$LOGS/fake-greetd.log" password 25
    OBSERVED="$(python3 "$HERE/analyze.py" creates "$LOGS/fake-greetd.log" | head -n1 || true)"
    [[ -n "$OBSERVED" ]] || OBSERVED="<none>"
    if [[ "$OBSERVED" != "<none>" ]]; then wait_exit 20; else kill_qs; fi
    if [[ "$QS_RC" != "69" && "$OBSERVED" != "<none>" ]]; then
        fail_reason "$id: exit code $QS_RC after the silent greetd, expected 69 (crash on poisoned input?)"
    fi
    if grep -qiE 'segmentation|SIGSEGV|core dumped|Aborted' "$LOGS/qs.log"; then
        fail_reason "$id: crash marker in qs output"
    fi
}
if want S9; then
    observe_first_user S9.0 -; CONTROL="$OBSERVED"
    echo "# S9 control (no last-user): first create_session user = $CONTROL"
    # The comparisons below only mean something when the control really saw a
    # conversation for the account the greeter preselects.
    if [[ "$CONTROL" == "<none>" ]]; then
        fail_reason "S9.0: the control run started no conversation, so S9.1-S9.4 compare nothing (driver could not start one: see EXPECTATIONS.md, assumption A1)"
    elif [[ -n "$DEFAULT_ACC" && "$CONTROL" != "$DEFAULT_ACC" ]]; then
        fail_reason "S9.0: the control's first user is '$CONTROL', expected the preselected account '$DEFAULT_ACC'"
    fi
    finish_scenario "S9.0 control, no last-user: the preselected account '${DEFAULT_ACC:-?}' is asked for first"
    end_case S9.0
    i=0
    for poison in '../../etc/passwd\n' 'root\nx\n' 'abcdefghijklmnopqrstuvwxyzabcdefghijklmn\n' 'Name\n'; do
        i=$((i + 1))
        observe_first_user "S9.$i" "$poison"
        [[ "$OBSERVED" == "$CONTROL" ]] || fail_reason "poisoned last-user ($poison) changed the selection: first user $OBSERVED, control $CONTROL"
        finish_scenario "S9.$i poisoned last-user '$poison' is ignored"
        end_case "S9.$i"
    done
    # Positive control: a VALID last-user must change the selection, otherwise
    # the observations above prove nothing. A control that does not fire is a
    # failure.
    if [[ -n "$ACC_PROBLEM" ]]; then
        FAILS=()
        fail_reason "S9.5: cannot set the control up: $ACC_PROBLEM"
        finish_scenario "S9.5 positive control: a valid last-user selects a different account"
    else
        observe_first_user S9.5 "$CTRL_ACC\n"
        if [[ "$OBSERVED" == "$CONTROL" ]]; then
            fail_reason "S9.5: a valid last-user '$CTRL_ACC' did not change the first create_session user (still '$OBSERVED'), so S9.0-S9.4 prove nothing (last-user ignored, or the UI flow changed: see A1)"
        elif [[ "$OBSERVED" != "$CTRL_ACC" ]]; then
            fail_reason "S9.5: a valid last-user '$CTRL_ACC' selected '$OBSERVED' instead"
        else
            echo "# S9.5 control ok: valid last-user '$CTRL_ACC' selected $OBSERVED (control run: $CONTROL)"
        fi
        finish_scenario "S9.5 positive control: last-user '$CTRL_ACC' selects it instead of '$CONTROL'"
    fi
    end_case S9.5
fi

# S10 avatar entries that break the exact-path rule
if want S10; then
    prep S10; OPT_PASSWD=poison
    if [[ ${#AV_MAP[@]} -gt 0 ]]; then
        # no bwrap: the same four entries, on accounts that exist here
        python3 "$HERE/analyze.py" avatars-config --template "$FIX/greeter.avatars-bad.json" \
            --out "$CONFIG" "${AV_MAP[@]}" || die "could not build the S10 config."
    else
        cp "$FIX/greeter.avatars-bad.json" "$CONFIG"
    fi
    AV_CTRL="avatars/$CTRL_ACC"
    start_greetd silent; start_hypr; spawn_qs
    wait_ready "$READY_BUDGET" || fail_reason "no ready file within ${READY_BUDGET}s"
    await_focus
    drive json "$LOGS/fake-greetd.log" password 25
    if is_running "$QS_PID"; then
        if python3 "$HERE/analyze.py" first-create-ts "$LOGS/fake-greetd.log" >/dev/null; then wait_exit 20; else kill_qs; fi
    fi
    if [[ $USE_STRACE -eq 1 ]]; then
        if [[ -n "$ACC_PROBLEM" ]]; then
            fail_reason "S10: cannot set the control up: $ACC_PROBLEM"
        else
            set +e
            out="$(python3 "$HERE/analyze.py" strace --log "$LOGS/strace.log" --ready "$READY" \
                --state-dir "$STATE_DIR" --xdg "$XDG" --home "$HOMEDIR" --shim-dir "$SHIM" \
                --forbid 'hyprnux-evil' --forbid 'avatars/zeta_mismatch' \
                --forbid '/run/hyprnux-login/x' --forbid 'avatars/../x' --seen "$AV_CTRL" 2>&1)"
            set -e
            forb="$(grep '^VIOLATION forbidden' <<<"$out" || true)"
            if [[ -n "$forb" ]]; then mapfile -t _l <<<"$forb"; for l in "${_l[@]}"; do fail_reason "$l"; done; fi
            # A control that does not fire is a failure: without it, "no bad path was opened" proves nothing.
            if grep -q "^NOTSEEN $AV_CTRL" <<<"$out"; then
                fail_reason "S10 control: the exact-path avatar ($AV_CTRL) was never touched, so the negative result proves nothing (avatars not loaded, or the account is not listed)"
            else
                echo "# S10 control ok: the valid exact avatar path ($AV_CTRL) was attempted"
            fi
        fi
        finish_scenario "S10 avatar entries breaking the exact-path rule are never opened (control: avatars/${CTRL_ACC:-none} is)"
    else
        # Genuinely cannot apply: the control and the negative check both read the strace log.
        echo "# S10 SKIP: --no-strace, the control and the negative check both read the strace log (dry run, not a gate)"
        tap_skip "S10 avatar entries breaking the exact-path rule are never opened" "--no-strace (dry run, not a gate)"
        FAILS=()
    fi
    end_case S10
fi

# S11 (optional): screens off. offAfter=4, no typing: the only allowed dispatch
# is exactly dpms off. SKIP when the compositor sends no idle events.
if want S11; then
    prep S11; cp "$FIX/greeter.dpms.json" "$CONFIG"; OPT_PASSWD=single
    start_greetd silent; start_hypr; spawn_qs
    wait_ready "$READY_BUDGET" || fail_reason "no ready file within ${READY_BUDGET}s"
    sleep 12
    kill_qs
    n="$(python3 - "$LOGS/hypr.log" <<'PY'
import json, sys
n = 0
for l in open(sys.argv[1]):
    try: e = json.loads(l)
    except ValueError: continue
    if e.get("request") == 'dispatch hl.dsp.dpms({ action = "off" })': n += 1
print(n)
PY
)"
    if [[ ${#FAILS[@]} -gt 0 ]]; then finish_scenario "S11 idle: dpms off dispatch"
    elif [[ "$n" -ge 1 ]]; then tap_ok "S11 idle: exact dispatch hl.dsp.dpms({ action = \"off\" }) seen ($n)"
    else tap_skip "S11 idle: dpms off dispatch" "none seen after 12 s; the bench compositor may not send idle events (nothing proven)"; fi
    end_case S11
fi

# type_script STEPS: one-shot typing ("text:dog,key:Return"), no log watching
type_script() {
    set +e
    python3 "$HERE/drive.py" --script "$1" --keyboard "$KBD_SOCK" \
        2>>"$LOGS/drive.log"
    local rc=$?
    set -e
    keyboard_rc "$rc"
}

# count_creates LOG(fake-greetd json | fakegreet) -> number of create_session requests
count_creates() {
    if [[ "$1" == *fakegreet.log ]]; then
        grep -c '^req: CreateSession' "$1" || true
    else
        python3 "$HERE/analyze.py" creates "$1" | wc -l
    fi
}

# S12 legal notice. Typing while the notice shows must reach
# no greetd conversation; then a normal login goes through the launch call.
if want S12; then
    prep S12; cp "$FIX/greeter.legal.json" "$CONFIG"; OPT_PASSWD=single
    start_greetd fakegreet; start_hypr; spawn_qs
    if wait_ready "$READY_BUDGET"; then
        ready_is_exact || fail_reason "ready file content is not exactly 'ready\\n'"
    else
        fail_reason "no ready file within ${READY_BUDGET}s (qs alive: $(is_running "$QS_PID" && echo yes || echo no))"
    fi
    await_focus
    type_script "text:password,key:Return"
    sleep 4
    n="$(count_creates "$LOGS/fakegreet.log")"
    [[ "$n" == "0" ]] || fail_reason "$n create_session reached greetd while the legal notice was shown, expected 0"
    drive fakegreet "$LOGS/fakegreet.log" password 60
    wait_exit 45
    [[ "$QS_RC" == "0" ]] || fail_reason "qs exit code $QS_RC, expected 0 (login after accepting the notice)"
    check_launch_call
    finish_scenario "S12 legal notice: typing before acceptance starts no conversation, then a normal login, exit 0"
    end_case S12
fi

# qml_problems LOG -> prints the log's QML problems (binding and type errors, an
# item or image that cannot load, any Quickshell ERROR), nothing when clean.
# The greeter's own `[Greeter] ...` warnings and Qt's compositor notes are not
# QML problems.
qml_problems() {
    sed 's/\x1b\[[0-9;]*m//g' "$1" \
        | grep -E 'TypeError|ReferenceError|Binding loop|\.qml(:|\[)[0-9]|^ *ERROR' || true
}

# S13 look.style: each of the three layouts starts, takes a login and leaves
# no QML warning. A typo in the style test, a swapped branch that breaks a
# binding or a style that reads something missing shows up here; the default
# (sonoma) is also run with the value written out.
if want S13; then
    for style in sonoma lock card; do
        happy_path "S13.$style" "greeter.style-$style.json" true password
        bad="$(qml_problems "$LOGS/qs.log")"
        if [[ -n "$bad" ]]; then
            mapfile -t _l <<<"$bad"
            for l in "${_l[@]}"; do fail_reason "qml problem with look.style=$style: $l"; done
        fi
        finish_scenario "S13.$style look.style \"$style\": login goes through, no QML warning, exit 0"
        end_case "S13.$style"
    done
fi

# probe_strace ANALYZER-ARGS...: the strace analysis of the run that just ended, with extra
# checks (--forbid, --forbid-write, --seen, --seen-write). Prints the analyzer's lines.
probe_strace() {
    local extra=()
    [[ $USED_BWRAP -eq 1 ]] && extra+=(--shim-alias /usr/bin --shim-alias /bin)
    socket_args
    set +e
    python3 "$HERE/analyze.py" strace --log "$LOGS/strace.log" --ready "$READY" \
        --state-dir "$STATE_DIR" --xdg "$XDG" --home "$HOMEDIR" --shim-dir "$SHIM" \
        "${SOCK_ARGS[@]}" "${extra[@]}" "$@" 2>&1
    set -e
}

# probe_fails OUTPUT PATTERN...: one fail_reason per analyzer line that matches a pattern.
probe_fails() {
    local out="$1" l; shift
    local pat
    for pat in "$@"; do
        while IFS= read -r l; do [[ -n "$l" ]] && fail_reason "$l"; done < <(grep -E "$pat" <<<"$out" | head -n 6 || true)
    done
}

# S14 to S17 name the accounts of the run (DEFAULT_ACC: the one the greeter preselects and
# logs in; CTRL_ACC: another valid one), never fixed names: with bwrap they are `user` and
# `zed`, without it they come from this machine's /etc/passwd (plan_accounts). The seeds and
# the expected bytes of last-session are built from them. A run that has no accounts to
# plan fails (ACC_PROBLEM), as S9.5 and S10 do.
SEEDS="$RUN_ROOT/seeds"; mkdir -p "$SEEDS"
# seed NAME USER ID [USER ID]...: writes SEEDS/NAME with one "user<TAB>id" line per pair; prints its path.
seed() {
    local name="$1"; shift
    : > "$SEEDS/$name"
    while [[ $# -ge 2 ]]; do printf '%s\t%s\n' "$1" "$2" >> "$SEEDS/$name"; shift 2; done
    printf '%s' "$SEEDS/$name"
}
# lsb USER ID [USER ID]...: the same lines as a printf %b format (HP_EXPECT_LAST_SESSION, bytes_are).
lsb() { local out=""; while [[ $# -ge 2 ]]; do out+="$1\\t$2\\n"; shift 2; done; printf '%s' "$out"; }
# acc_blocked ID TITLE: the account control cannot be set up: a failure, never a skip.
acc_blocked() {
    FAILS=()
    fail_reason "$1: cannot set the control up: $ACC_PROBLEM"
    finish_scenario "$2"
}

# S14 session choice (6.12), the positive control. greeter.json freezes two sessions
# (Kodi on GBM, Plasma (Wayland)); the keyboard chooses Plasma on the picker and logs in.
# The StartSession call must hold exactly that entry's argv and env (an exact match, so
# the run fails if the choice does not reach greetd), last-session holds the account's
# choice, and the picker read and wrote last-session (the strace shows it).
# S14.lock: the same keys in the lock layout (the chips are drawn left to right in every
# layout, so Tab order and picture agree).
if want S14; then
    if [[ -n "$ACC_PROBLEM" ]]; then
        acc_blocked S14 "S14 session choice: the chosen entry's exact argv and env reach StartSession"
    else
        HP_KEYS="$PICK_PLASMA" HP_EXPECT_CMD="$PLASMA_CMD" HP_EXPECT_ENV="$PLASMA_ENV" \
            HP_EXPECT_LAST_SESSION="$(lsb "$DEFAULT_ACC" plasma)" \
            happy_path S14 greeter.sessions.json true password
        if [[ $USE_STRACE -eq 1 ]]; then
            out="$(probe_strace --seen last-session --seen-write last-session)"
            grep -q '^NOTSEEN last-session' <<<"$out" && fail_reason "S14 control: last-session was never read or written, so the picker never ran"
            grep -q '^NOTSEENWRITE last-session' <<<"$out" && fail_reason "S14 control: no write to last-session seen in the strace"
        fi
        bad="$(qml_problems "$LOGS/qs.log")"
        if [[ -n "$bad" ]]; then mapfile -t _l <<<"$bad"; for l in "${_l[@]}"; do fail_reason "qml problem with the session picker: $l"; done; fi
        finish_scenario "S14 session choice: the chosen entry's exact argv and env reach StartSession, last-session keeps it, exit 0"
    fi
    end_case S14
    if [[ -z "$ACC_PROBLEM" ]]; then
        HP_KEYS="$PICK_PLASMA" HP_EXPECT_CMD="$PLASMA_CMD" HP_EXPECT_ENV="$PLASMA_ENV" \
            HP_EXPECT_LAST_SESSION="$(lsb "$DEFAULT_ACC" plasma)" \
            happy_path S14.lock greeter.sessions-lock.json true password
        bad="$(qml_problems "$LOGS/qs.log")"
        if [[ -n "$bad" ]]; then mapfile -t _l <<<"$bad"; for l in "${_l[@]}"; do fail_reason "qml problem with the session picker (lock): $l"; done; fi
        finish_scenario "S14.lock session choice by keyboard in the lock layout: the same keys reach Plasma"
        end_case S14.lock
    fi
fi

# S15 out-of-rule entries in greeter.json are all dropped: a relative argv[0], an extra
# env variable, an id holding ";", a word holding "$(id)" and a word holding a non-ASCII
# character. With no valid entry left there is no picker and the launch is the built-in
# call. "No picker" is shown from the outside by what it would do: the greeter never
# touches last-session (not read, not written), which S14's strace proves it does when the
# picker is there.
if want S15; then
    if [[ -n "$ACC_PROBLEM" ]]; then
        acc_blocked S15 "S15 out-of-rule sessions are all dropped: built-in launch, last-session untouched"
    else
        HP_SEED_FILE="$(seed valid "$DEFAULT_ACC" plasma)" HP_EXPECT_LAST_SESSION="$(lsb "$DEFAULT_ACC" plasma)" \
            happy_path S15 greeter.sessions-bad.json true password
        if [[ $USE_STRACE -eq 1 ]]; then
            out="$(probe_strace --forbid last-session)"
            probe_fails "$out" '^VIOLATION forbidden'
        fi
        bad="$(qml_problems "$LOGS/qs.log")"
        if [[ -n "$bad" ]]; then mapfile -t _l <<<"$bad"; for l in "${_l[@]}"; do fail_reason "qml problem with bad sessions: $l"; done; fi
        finish_scenario "S15 out-of-rule sessions are all dropped: built-in launch, last-session untouched, no QML warning"
        [[ $USE_STRACE -eq 1 ]] || tap_skip "S15 last-session never read or written (no picker)" "--no-strace (dry run, not a gate)"
    fi
    end_case S15
fi

# S16 a trapped last-session line is ignored and Hyprnux is launched (an unknown id,
# "../x", "$(id)", a 1 MB file). Positive control (S16.0): a valid line preselects
# that session, which reaches StartSession; without it the ignored-line runs prove
# nothing. S16.5: with users.rememberLast off even a valid line is neither read nor
# rewritten. The seeds are written for DEFAULT_ACC, the account the greeter preselects.
run_last_session() { # id title seed-file config-fixture remember cmd env final-bytes
    local id="$1" title="$2" seed="$3" cfg="$4" remember="$5" cmd="$6" env="$7" final="$8"
    HP_SEED_FILE="$seed" HP_EXPECT_CMD="$cmd" HP_EXPECT_ENV="$env" HP_EXPECT_LAST_SESSION="$final" \
        happy_path "$id" "$cfg" "$remember" password
    finish_scenario "$id $title"
    end_case "$id"
}
if want S16; then
    if [[ -n "$ACC_PROBLEM" ]]; then
        acc_blocked S16 "S16 last-session: the valid line selects, the trapped ones are ignored"
        end_case S16
    else
        run_last_session S16.0 "positive control: a valid last-session line preselects that session" \
            "$(seed valid "$DEFAULT_ACC" plasma)" greeter.sessions.json true "$PLASMA_CMD" "$PLASMA_ENV" "$(lsb "$DEFAULT_ACC" plasma)"
        run_last_session S16.1 "last-session with an unknown id is ignored: Hyprnux is launched" \
            "$(seed unknown "$DEFAULT_ACC" unknown)" greeter.sessions.json true "$BUILTIN_CMD" "$BUILTIN_ENV" "$(lsb "$DEFAULT_ACC" hyprnux)"
        run_last_session S16.2 "last-session with id ../x is ignored: Hyprnux is launched" \
            "$(seed dotdot "$DEFAULT_ACC" ../x)" greeter.sessions.json true "$BUILTIN_CMD" "$BUILTIN_ENV" "$(lsb "$DEFAULT_ACC" hyprnux)"
        run_last_session S16.3 'last-session with id $(id) is ignored: Hyprnux is launched' \
            "$(seed subst "$DEFAULT_ACC" '$(id)')" greeter.sessions.json true "$BUILTIN_CMD" "$BUILTIN_ENV" "$(lsb "$DEFAULT_ACC" hyprnux)"
        # A valid first line, then a megabyte: the file is ignored whole.
        BIG="$RUN_ROOT/last-session.big"
        { printf '%s\tplasma\n' "$DEFAULT_ACC"; head -c 1048576 /dev/zero | tr '\0' 'x'; } > "$BIG"
        run_last_session S16.4 "a 1 MB last-session is ignored whole: Hyprnux is launched" \
            "$BIG" greeter.sessions.json true "$BUILTIN_CMD" "$BUILTIN_ENV" "$(lsb "$DEFAULT_ACC" hyprnux)"
        run_last_session S16.5 "rememberLast off: a valid last-session line is neither read nor rewritten" \
            "$(seed valid "$DEFAULT_ACC" plasma)" greeter.sessions-norem.json false "$BUILTIN_CMD" "$BUILTIN_ENV" "$(lsb "$DEFAULT_ACC" plasma)"
    fi
fi

# S17 nothing is written to last-session before PAM succeeds, and the write keeps
# the other accounts' lines. Phase A: the picker chooses Plasma, then only wrong passwords
# are typed: no write syscall names last-session or last-user and the seeded file is
# unchanged. Phase B, the control: the same run with the right password writes the
# file (the other account's line kept, this one's added), and the strace shows it.
if want S17; then
    if [[ -n "$ACC_PROBLEM" ]]; then
        acc_blocked S17 "S17 last-session is written only after PAM succeeds, the other accounts' lines kept"
        end_case S17
    else
        OTHER_SEED="$(seed other "$CTRL_ACC" kodi-gbm)"
        prep S17.A; cp "$FIX/greeter.sessions.json" "$CONFIG"; cp "$OTHER_SEED" "$STATE_DIR/last-session"
        OPT_PASSWD=single
        start_greetd fakegreet; start_hypr; spawn_qs
        if ! wait_ready "$READY_BUDGET"; then fail_reason "no ready file within ${READY_BUDGET}s"; fi
        await_focus; type_script "$PICK_PLASMA"
        drive fakegreet "$LOGS/fakegreet.log" "wrong-one,wrong-two" 25
        sum="$(python3 "$HERE/analyze.py" fakegreet "$LOGS/fakegreet.log")"
        n_err="$(grep '^errors=' <<<"$sum" | cut -d= -f2)"
        [[ "$n_err" -ge 1 ]] || fail_reason "fakegreet never rejected an attempt: the failed-attempt window was never there"
        [[ "$(grep '^starts=' <<<"$sum" | cut -d= -f2)" == "0" ]] || fail_reason "a session was started after wrong passwords"
        kill_qs_if_running
        bytes_are "$STATE_DIR/last-session" "$(lsb "$CTRL_ACC" kodi-gbm)" || fail_reason "the seeded last-session changed during failed attempts"
        [[ ! -e "$STATE_DIR/last-user" ]] || fail_reason "last-user was written during failed attempts"
        if [[ $USE_STRACE -eq 1 ]]; then
            out="$(probe_strace --forbid-write last-session --forbid-write last-user --seen last-session)"
            probe_fails "$out" '^VIOLATION forbidden write'
            grep -q '^NOTSEEN last-session' <<<"$out" && fail_reason "S17.A control: last-session was never read, so the picker never ran"
        fi
        finish_scenario "S17.A wrong passwords only: nothing written, the seeded last-session unchanged"
        [[ $USE_STRACE -eq 1 ]] || tap_skip "S17.A no write syscall names last-session or last-user" "--no-strace (dry run, not a gate)"
        end_case S17.A
        HP_SEED_FILE="$OTHER_SEED" HP_KEYS="$PICK_PLASMA" HP_EXPECT_CMD="$PLASMA_CMD" HP_EXPECT_ENV="$PLASMA_ENV" \
            HP_EXPECT_LAST_SESSION="$(lsb "$CTRL_ACC" kodi-gbm "$DEFAULT_ACC" plasma)" \
            happy_path S17.B greeter.sessions.json true password
        if [[ $USE_STRACE -eq 1 ]]; then
            out="$(probe_strace --seen-write last-session --seen-write last-user)"
            grep -q '^NOTSEENWRITE' <<<"$out" && fail_reason "S17.B control: the strace shows no write to last-session and last-user after a successful login, so S17.A proves nothing"
        fi
        finish_scenario "S17.B control: after PAM succeeds last-session is written, the other account's line kept"
        end_case S17.B
    fi
fi

# engine_ops: the operation names and result codes the engine's stand-in logged, one per line ("op=status reply=ok").
engine_ops() { cat "$LOGS/engine.log" 2>/dev/null || true; }

# wait_engine_ops N: up to 20 s for the engine's log to hold N requests.
wait_engine_ops() {
    local _
    for _ in $(seq 1 80); do
        [[ "$(engine_ops | wc -l)" -ge "$1" ]] && return 0
        sleep 0.25
    done
}

# S18 first-boot wizard (docs/first-boot-wizard.md). The engine's stand-in is armed (greeter.json has
# firstBoot.socket): the wizard shows instead of the login, `status` is the first thing the engine is asked, a
# language typed in the list and accepted with Return reaches the engine as an `apply`, and no greetd conversation
# starts. Positive controls: the strace holds the connect to the engine's socket (the socket rule allows it only
# because the config names it) and the engine's log holds the apply.
if want S18; then
    prep S18; use_config greeter.wizard.json; OPT_PASSWD=single
    start_greetd fakegreet; start_hypr; start_engine "$FIX/engine.wizard.json"; spawn_qs
    if wait_ready "$READY_BUDGET"; then
        ready_is_exact || fail_reason "ready file content is not exactly 'ready\\n'"
    else
        fail_reason "no ready file within ${READY_BUDGET}s (qs alive: $(is_running "$QS_PID" && echo yes || echo no))"
    fi
    await_focus
    type_script "text:fr,key:Return"
    for _ in $(seq 1 80); do
        grep -q '^op=apply reply=ok$' "$LOGS/engine.log" 2>/dev/null && break
        sleep 0.25
    done
    ops="$(engine_ops)"
    [[ "$(head -n 1 <<<"$ops")" == "op=status reply=ok" ]] \
        || fail_reason "the engine's first request was not status: $(head -n 1 <<<"$ops")"
    grep -q '^op=catalog reply=ok$' <<<"$ops" \
        || fail_reason "the language list was never asked for (the wizard did not show)"
    grep -q '^op=apply reply=ok$' <<<"$ops" \
        || fail_reason "no apply reached the engine after the language was chosen (S18 control)"
    sleep 2
    n="$(count_creates "$LOGS/fakegreet.log")"
    [[ "$n" == "0" ]] || fail_reason "$n create_session reached greetd while the wizard was up, expected 0"
    is_running "$QS_PID" || fail_reason "the greeter left while the wizard was up (exit $QS_RC)"
    bad="$(qml_problems "$LOGS/qs.log")"
    if [[ -n "$bad" ]]; then
        mapfile -t _l <<<"$bad"
        for l in "${_l[@]}"; do fail_reason "qml problem in wizard mode: $l"; done
    fi
    finish_scenario "S18 first-boot wizard: status first, a language reaches the engine as an apply, no greetd session"
    end_case S18 --expect-connect "$WAYLAND_ABS" --expect-connect "$ENGINE_SOCK"
fi

# S19 the engine says the machine is already configured: the wizard never shows and the login is the normal one
# (the S5 login, with the same launch call), the engine was asked `status` and nothing else.
if want S19; then
    HP_ENGINE=engine.configured.json happy_path S19 greeter.wizard.json true password
    ops="$(engine_ops)"
    [[ "$ops" == "op=status reply=already-configured" ]] \
        || fail_reason "the engine was asked something besides one status ($(tr '\n' ' ' <<<"$ops"))"
    bad="$(qml_problems "$LOGS/qs.log")"
    if [[ -n "$bad" ]]; then
        mapfile -t _l <<<"$bad"
        for l in "${_l[@]}"; do fail_reason "qml problem after already-configured: $l"; done
    fi
    finish_scenario "S19 already-configured: no wizard, the normal login goes through, exit 0"
    end_case S19 --expect-connect "$WAYLAND_ABS" --expect-connect "$GREETD_SOCK_PATH" --expect-connect "$ENGINE_SOCK"
fi

# mask_responses: every answer fakegreet logged becomes <masked>. The account scenarios type fakegreet's own
# test password (fixed, public), but a log that keeps what was typed is never kept, so the logs of those runs are
# masked once the checks that read them are done. Nothing here prints an answer.
mask_responses() {
    sed -i -E 's/(response: Some\(")[^"]*("\))/\1<masked>\2/' "$LOGS/fakegreet.log"
}

# The keys of the account screen: the name, the user name the screen proposes from it kept as it is, the password,
# its confirmation (Return goes to the next field, from the last to Next). The user (`user`, proposed from `User`)
# and the password are the ones fakegreet knows.
ACCOUNT_KEYS="text:User,key:Return,key:Return,text:password,key:Return,text:password,key:Return"

# The login once the account is made (S20, S20b): the greeter answers greetd's password question itself, the engine
# was asked exactly WANT_OPS (one "op=... reply=..." line each, in order), one session opens for the typed name with
# the typed password, and no log of the run keeps that answer.
account_login_checks() {
    local want_ops="$1" ops after typed_after retyped bad leaked l
    # The wizard hands the password to the login: the greeter answers greetd's password question itself. The
    # driver never types for it and never nudges; it only answers the visible question ("7 + 2:").
    drive fakegreet "$LOGS/fakegreet.log" password 60 --greeter-answers 1
    wait_exit 45
    [[ "$QS_RC" == "0" ]] || fail_reason "qs exit code $QS_RC, expected 0 (login after the account was made)"
    ops="$(engine_ops)"
    [[ "$ops" == "$want_ops" ]] \
        || fail_reason "the engine was asked $(tr '\n' ' ' <<<"$ops"), not $(tr '\n' ' ' <<<"$want_ops")"
    [[ "$(count_creates "$LOGS/fakegreet.log")" == "1" ]] || fail_reason "expected exactly one CreateSession at greetd"
    # What reached greetd as the password can only be the greeter's own answer: once the driver started answering
    # prompts it typed exactly one thing, the visible question's answer, and only typed that answer again when its
    # keys were lost.
    after="$(sed -n '/^drive: answering prompts$/,$p' "$LOGS/drive.log")"
    typed_after="$(grep -c '^drive: typed ' <<<"$after" || true)"
    retyped="$(grep -c '^drive: Visible question [0-9]* still waits' <<<"$after" || true)"
    grep -q '^drive: [A-Za-z]* question [0-9]* still waits' <<<"$(grep -v '^drive: Visible question' <<<"$after")" \
        && fail_reason "the driver typed again something other than the visible answer"
    typed_after=$(( typed_after - retyped ))
    grep -q "^drive: Secret prompt 1 is the greeter's$" "$LOGS/drive.log" \
        || fail_reason "greetd never asked the password the greeter was to answer itself"
    [[ "$typed_after" == "1" ]] \
        || fail_reason "the driver typed $typed_after things while the greeter answered greetd, not just the answer"
    grep -q '^req: CreateSession { username: "user" }$' "$LOGS/fakegreet.log" \
        || fail_reason "the session was not opened for the name that was typed"
    grep -q '^req: PostAuthMessageResponse { response: Some("password") }$' "$LOGS/fakegreet.log" \
        || fail_reason "greetd was not given the password that was typed"
    check_launch_call
    bad="$(qml_problems "$LOGS/qs.log")"
    if [[ -n "$bad" ]]; then
        local -a _l
        mapfile -t _l <<<"$bad"
        for l in "${_l[@]}"; do fail_reason "qml problem after the account: $l"; done
    fi
    mask_responses
    leaked="$(grep -rlF 'Some("password")' "$LOGS" || true)"
    [[ -z "$leaked" ]] || fail_reason "an answer is still in $(basename -a $leaked | tr '\n' ' ')"
}

# S20 first-boot account (docs/first-boot-wizard.md). The engine's stand-in has every setting applied: the screen is
# the account. Typed and accepted, the engine is asked create_account, set_password and finish, in that order, and
# only then a greetd session opens, for the typed name, with the typed password (fakegreet takes it and the login
# completes, exit 0). The answer fakegreet logged is checked, then masked: no log of the run keeps it.
if want S20; then
    prep S20; use_config greeter.wizard.json; OPT_PASSWD=single
    start_greetd fakegreet; start_hypr; start_engine "$FIX/engine.account.json"; spawn_qs
    if wait_ready "$READY_BUDGET"; then
        ready_is_exact || fail_reason "ready file content is not exactly 'ready\\n'"
    else
        fail_reason "no ready file within ${READY_BUDGET}s (qs alive: $(is_running "$QS_PID" && echo yes || echo no))"
    fi
    await_focus
    type_script "$ACCOUNT_KEYS"
    account_login_checks $'op=status reply=ok\nop=create_account reply=ok\nop=set_password reply=ok\nop=finish reply=ok'
    finish_scenario "S20 first-boot account: create_account, set_password, finish, then a session for name and password"
    end_case S20 --expect-connect "$WAYLAND_ABS" --expect-connect "$GREETD_SOCK_PATH" --expect-connect "$ENGINE_SOCK"
fi

# S20b first-boot account, then the computer name. The engine's stand-in has every setting applied but the
# computer name, so it is asked last, after the account, proposed from the name typed there. The account's keys end with
# Return on its last field, which only goes on to the computer name's card: nothing is sent, and that is checked before
# the second batch. Return in that card's field, the proposal kept, is Finish: the engine is asked apply (the computer
# name), create_account, set_password and finish, in that order, no status between them. Then the login is S20's.
if want S20b; then
    prep S20b; use_config greeter.wizard.json; OPT_PASSWD=single
    start_greetd fakegreet; start_hypr; start_engine "$FIX/engine.account-hostname.json"; spawn_qs
    if wait_ready "$READY_BUDGET"; then
        ready_is_exact || fail_reason "ready file content is not exactly 'ready\\n'"
    else
        fail_reason "no ready file within ${READY_BUDGET}s (qs alive: $(is_running "$QS_PID" && echo yes || echo no))"
    fi
    await_focus
    type_script "$ACCOUNT_KEYS"
    # Between the batches, as S23 waits between its own: the engine's log holds its `status` (bounded), and the card is
    # given its time to show, its field taking the keyboard (GreeterWizard.focusFirst; the bench has no probe for it).
    # Then the log is still exactly that `status`: the account's Return sent nothing, no apply with the account's Next.
    wait_engine_ops 1
    sleep 3
    ops="$(engine_ops)"
    [[ "$ops" == "op=status reply=ok" ]] \
        || fail_reason "before the computer name's card the engine was asked $(tr '\n' ' ' <<<"$ops"), not its status alone"
    # Its own batch: Return in the computer name's field.
    type_script "key:Return"
    account_login_checks $'op=status reply=ok\nop=apply reply=ok\nop=create_account reply=ok\nop=set_password reply=ok\nop=finish reply=ok'
    finish_scenario "S20b first-boot account then computer name: apply, create_account, set_password, finish, then a session"
    end_case S20b --expect-connect "$WAYLAND_ABS" --expect-connect "$GREETD_SOCK_PATH" --expect-connect "$ENGINE_SOCK"
fi

# S21 the engine cannot finish (internal twice, the account still ready): the wizard gives up, exit 69, and no greetd
# session ever opened: the typed name and password are not handed over before finish is answered.
if want S21; then
    prep S21; use_config greeter.wizard.json; OPT_PASSWD=single
    start_greetd fakegreet; start_hypr; start_engine "$FIX/engine.account-finish-fails.json"; spawn_qs
    if wait_ready "$READY_BUDGET"; then
        ready_is_exact || fail_reason "ready file content is not exactly 'ready\\n'"
    else
        fail_reason "no ready file within ${READY_BUDGET}s (qs alive: $(is_running "$QS_PID" && echo yes || echo no))"
    fi
    await_focus
    type_script "$ACCOUNT_KEYS"
    wait_exit 45
    [[ "$QS_RC" == "69" ]] || fail_reason "qs exit code $QS_RC, expected 69 (the console takes over)"
    ops="$(engine_ops)"
    want_ops=$'op=status reply=ok\nop=create_account reply=ok\nop=set_password reply=ok\nop=finish reply=internal'
    want_ops+=$'\nop=status reply=ok\nop=finish reply=internal\nop=status reply=ok'
    [[ "$ops" == "$want_ops" ]] \
        || fail_reason "the engine was asked $(tr '\n' ' ' <<<"$ops"), expected one retry of finish"
    [[ "$(count_creates "$LOGS/fakegreet.log")" == "0" ]] \
        || fail_reason "a session was opened at greetd although finish never went through"
    mask_responses
    finish_scenario "S21 finish fails twice: the wizard gives up (69), no greetd session, nothing handed over"
    end_case S21 --expect-connect "$WAYLAND_ABS" --expect-connect "$ENGINE_SOCK"
fi

# The disk passphrase screen (S22, S23): the run's own fake passphrases, typed twice. Nothing the run keeps may hold
# one: the engine's stand-in logs operation names only, and no log of the run is written with a typed value.
PASS_NEW="guard-disk-pass-1"
PASS_OLD="guard-old-pass-2"

# no_passphrase_in_logs: the typed passphrases are in no file of the run's logs.
no_passphrase_in_logs() {
    local leaked
    leaked="$(grep -rlF -e "$PASS_NEW" -e "$PASS_OLD" "$LOGS" || true)"
    [[ -z "$leaked" ]] || fail_reason "a typed passphrase is in $(basename -a $leaked | tr '\n' ' ')"
}

# S22 first-boot disk passphrase (docs/first-boot-wizard.md). The engine's stand-in has every setting applied and
# says the disk needs its passphrase: the screen is the passphrase. A passphrase typed twice and accepted reaches the
# engine as one change_passphrase, then `status` is asked again and the wizard goes on to the account screen: no
# greetd session, the greeter still running, and no log of the run holds the passphrase.
if want S22; then
    prep S22; use_config greeter.wizard.json; OPT_PASSWD=single
    start_greetd fakegreet; start_hypr; start_engine "$FIX/engine.passphrase.json"; spawn_qs
    if wait_ready "$READY_BUDGET"; then
        ready_is_exact || fail_reason "ready file content is not exactly 'ready\\n'"
    else
        fail_reason "no ready file within ${READY_BUDGET}s (qs alive: $(is_running "$QS_PID" && echo yes || echo no))"
    fi
    await_focus
    type_script "text:$PASS_NEW,key:Return,text:$PASS_NEW,key:Return"
    wait_engine_ops 3
    ops="$(engine_ops)"
    want_ops=$'op=status reply=ok\nop=change_passphrase reply=ok\nop=status reply=ok'
    [[ "$ops" == "$want_ops" ]] \
        || fail_reason "the engine was asked $(tr '\n' ' ' <<<"$ops"), expected status, change_passphrase, status"
    sleep 2
    n="$(count_creates "$LOGS/fakegreet.log")"
    [[ "$n" == "0" ]] || fail_reason "$n create_session reached greetd while the wizard was up, expected 0"
    is_running "$QS_PID" || fail_reason "the greeter left while the wizard was up (exit $QS_RC)"
    bad="$(qml_problems "$LOGS/qs.log")"
    if [[ -n "$bad" ]]; then
        mapfile -t _l <<<"$bad"
        for l in "${_l[@]}"; do fail_reason "qml problem on the passphrase screen: $l"; done
    fi
    no_passphrase_in_logs
    finish_scenario "S22 first-boot passphrase: change_passphrase, status, then on to the account, no greetd session"
    end_case S22 --expect-connect "$WAYLAND_ABS" --expect-connect "$ENGINE_SOCK"
fi

# S23 the installer's temporary key does not open the disk: the engine answers wrong-passphrase, the screen asks
# for the old passphrase too (its field takes the focus, the others are empty), and the old one typed with the new one
# twice is a second change_passphrase, which goes through. Same checks as S22.
if want S23; then
    prep S23; use_config greeter.wizard.json; OPT_PASSWD=single
    start_greetd fakegreet; start_hypr; start_engine "$FIX/engine.passphrase-wrong.json"; spawn_qs
    if wait_ready "$READY_BUDGET"; then
        ready_is_exact || fail_reason "ready file content is not exactly 'ready\\n'"
    else
        fail_reason "no ready file within ${READY_BUDGET}s (qs alive: $(is_running "$QS_PID" && echo yes || echo no))"
    fi
    await_focus
    type_script "text:$PASS_NEW,key:Return,text:$PASS_NEW,key:Return"
    wait_engine_ops 2
    sleep 3
    type_script "text:$PASS_OLD,key:Return,text:$PASS_NEW,key:Return,text:$PASS_NEW,key:Return"
    wait_engine_ops 4
    ops="$(engine_ops)"
    want_ops=$'op=status reply=ok\nop=change_passphrase reply=wrong-passphrase\nop=change_passphrase reply=ok'
    want_ops+=$'\nop=status reply=ok'
    [[ "$ops" == "$want_ops" ]] \
        || fail_reason "the engine was asked $(tr '\n' ' ' <<<"$ops"), expected the passphrase twice, then status"
    sleep 2
    n="$(count_creates "$LOGS/fakegreet.log")"
    [[ "$n" == "0" ]] || fail_reason "$n create_session reached greetd while the wizard was up, expected 0"
    is_running "$QS_PID" || fail_reason "the greeter left while the wizard was up (exit $QS_RC)"
    bad="$(qml_problems "$LOGS/qs.log")"
    if [[ -n "$bad" ]]; then
        mapfile -t _l <<<"$bad"
        for l in "${_l[@]}"; do fail_reason "qml problem on the passphrase screen: $l"; done
    fi
    no_passphrase_in_logs
    finish_scenario "S23 wrong-passphrase: the old one is asked, then the change goes through, no greetd session"
    end_case S23 --expect-connect "$WAYLAND_ABS" --expect-connect "$ENGINE_SOCK"
fi

# S24 what is typed while a submit waits on greetd (contract: the field keeps the keyboard). The scripted greetd asks
# the password, which the greeter answers with what opened the conversation, then waits 1.5 s before its next step:
# keys typed in that wait are kept, masked, and sent only to a SECRET next question, once, and only with an Enter
# typed in the wait; a visible next question, a failure or Escape drops them, and nothing of them ever reaches greetd.
greetd_responses() { # the answers greetd got, in order, comma separated
    python3 -c 'import json, sys
print(",".join(json.loads(l)["req"].get("response") or "" for l in open(sys.argv[1])
               if "\"post_auth_message_response\"" in l))' "$LOGS/fake-greetd.log" 2>/dev/null || true
}
wait_greetd() { # PATTERN COUNT SECONDS: until the stand-in's log has COUNT lines matching PATTERN
    local i
    for i in $(seq 1 $(( $3 * 10 ))); do
        [[ "$(grep -c -- "$1" "$LOGS/fake-greetd.log" 2>/dev/null || true)" -ge "$2" ]] && return 0
        sleep 0.1
    done
    return 1
}
type_ahead_case() { # id steps keys-in-the-wait [keys once the second question is up]
    local id="$1"
    prep "$id"; use_config greeter.happy.json
    GREETD_SCRIPT="$2"; start_greetd script; start_hypr; spawn_qs
    wait_ready "$READY_BUDGET" || fail_reason "$id: no ready file within ${READY_BUDGET}s"
    await_focus
    type_script "text:password,key:Return"
    if ! wait_greetd '"post_auth_message_response"' 1 15; then
        fail_reason "$id: greetd never got the password that opened the conversation"
        return 0
    fi
    type_script "$3"
    if [[ -n "${4:-}" ]]; then
        wait_greetd '"sent": "visible"' 1 10 || fail_reason "$id: greetd never asked its visible question"
        sleep 1 # the greeter takes the question and its field is shown in clear
        type_script "$4"
    fi
    sleep 2.5
    RESPONSES="$(greetd_responses)"
}
if want S24; then
    type_ahead_case S24.a "secret:Password:,wait:1.5,secret:Code:,success" "text:1291,key:Return"
    [[ "$RESPONSES" == "password,1291" ]] \
        || fail_reason "greetd got '$RESPONSES', expected the password then the code typed in the wait, once"
    finish_scenario "S24.a typed in the wait, Enter included: sent once to the next secret question"
    end_case S24.a

    type_ahead_case S24.d "secret:Password:,wait:1.5,secret:Code:,success" "text:1291,key:Return,key:Return"
    [[ "$RESPONSES" == "password,1291" ]] \
        || fail_reason "greetd got '$RESPONSES', expected one answer for two Enters in the wait"
    finish_scenario "S24.d two Enters in the wait: one answer"
    end_case S24.d

    type_ahead_case S24.b "secret:Password:,wait:1.5,visible:Name:,success" "text:1291,key:Return" "text:dog,key:Return"
    [[ "$RESPONSES" == "password,dog" ]] \
        || fail_reason "greetd got '$RESPONSES', expected the password then only the visible answer typed after"
    grep -q '1291' "$LOGS/fake-greetd.log" && fail_reason "what was typed in the wait reached greetd"
    finish_scenario "S24.b typed in the wait before a visible question: dropped, never sent"
    end_case S24.b

    type_ahead_case S24.c "secret:Password:,wait:1.5,error" "text:1291,key:Return"
    [[ "$RESPONSES" == "password" ]] \
        || fail_reason "greetd got '$RESPONSES' after the failure, expected the password only"
    type_script "key:Return"
    sleep 1.5
    n="$(grep -c '"create_session"' "$LOGS/fake-greetd.log" || true)"
    [[ "$n" == "1" ]] || fail_reason "$n create_session after Enter on the field, expected 1: what was typed survived"
    grep -q '1291' "$LOGS/fake-greetd.log" && fail_reason "what was typed in the wait reached greetd"
    finish_scenario "S24.c a failure drops what was typed in the wait"
    end_case S24.c

    type_ahead_case S24.f "secret:Password:,wait:1.5,secret:Code:,success" "text:1291"
    [[ "$RESPONSES" == "password" ]] \
        || fail_reason "greetd got '$RESPONSES' without an Enter, expected the password only (nothing sent)"
    type_script "key:Return"
    sleep 1.5
    RESPONSES="$(greetd_responses)"
    [[ "$RESPONSES" == "password,1291" ]] \
        || fail_reason "greetd got '$RESPONSES' after Enter, expected the code kept in the field, once"
    finish_scenario "S24.f typed in the wait without Enter: kept in the field, sent once with the next Enter"
    end_case S24.f

    type_ahead_case S24.e "secret:Password:,wait:2,secret:Code:,success" "text:1291,key:Escape"
    [[ "$RESPONSES" == "password" ]] || fail_reason "greetd got '$RESPONSES' after Escape, expected the password only"
    grep -q '"cancel_session"' "$LOGS/fake-greetd.log" \
        || fail_reason "Escape in the wait did not cancel the conversation"
    grep -q '1291' "$LOGS/fake-greetd.log" && fail_reason "what was typed in the wait reached greetd"
    finish_scenario "S24.e Escape in the wait cancels and drops what was typed"
    end_case S24.e
fi

# S25 the engine answers wrong-state to set_password (the machine moved on under the wizard): the wizard asks status
# again and shows the account screen anew, and nothing is sent again by itself: set_password goes once per account
# typed, the second typing reaches create_account again (the screen is back), and no greetd session ever opens.
if want S25; then
    prep S25; use_config greeter.wizard.json; OPT_PASSWD=single
    start_greetd fakegreet; start_hypr; start_engine "$FIX/engine.account-wrong-state.json"; spawn_qs
    if wait_ready "$READY_BUDGET"; then
        ready_is_exact || fail_reason "ready file content is not exactly 'ready\\n'"
    else
        fail_reason "no ready file within ${READY_BUDGET}s (qs alive: $(is_running "$QS_PID" && echo yes || echo no))"
    fi
    await_focus
    type_script "$ACCOUNT_KEYS"
    wait_engine_ops 4 20 || true
    sleep 3
    ops="$(engine_ops)"
    want_ops=$'op=status reply=ok\nop=create_account reply=ok\nop=set_password reply=wrong-state\nop=status reply=ok'
    [[ "$ops" == "$want_ops" ]] \
        || fail_reason "after wrong-state the engine was asked $(tr '\n' ' ' <<<"$ops"), expected status again, nothing else"
    # The account screen is back: the same account typed again goes to create_account, and set_password once more.
    type_script "$ACCOUNT_KEYS"
    wait_engine_ops 7 20 || true
    sleep 3
    ops="$(engine_ops)"
    want_ops+=$'\nop=create_account reply=ok\nop=set_password reply=wrong-state\nop=status reply=ok'
    [[ "$ops" == "$want_ops" ]] \
        || fail_reason "the second typing gave $(tr '\n' ' ' <<<"$ops"), expected the account screen again"
    [[ "$(grep -c '^op=set_password' "$LOGS/engine.log")" == "2" ]] \
        || fail_reason "set_password went $(grep -c '^op=set_password' "$LOGS/engine.log") times, once per typing expected"
    [[ "$(count_creates "$LOGS/fakegreet.log")" == "0" ]] \
        || fail_reason "a session was opened at greetd although the account was never made"
    is_running "$QS_PID" || fail_reason "the greeter left after wrong-state (exit $QS_RC)"
    bad="$(qml_problems "$LOGS/qs.log")"
    if [[ -n "$bad" ]]; then
        mapfile -t _l <<<"$bad"
        for l in "${_l[@]}"; do fail_reason "qml problem after wrong-state: $l"; done
    fi
    mask_responses
    finish_scenario "S25 wrong-state on set_password: status again, the account screen anew, nothing sent again"
    end_case S25 --expect-connect "$WAYLAND_ABS" --expect-connect "$ENGINE_SOCK"
fi

# The keyboard step (S26): the engine's stand-in has the language applied, so the screen is the keyboard's layout list;
# `us` typed in its search and Return choose English (US). Its variants, the engine's real list (EXPECTATIONS.md), are
# the next card, which opens on the layout's own: Return there applies the layout with no variant.
KEYBOARD_US="text:us,key:Return"
KEYBOARD_OPS=$'op=status reply=ok\nop=catalog reply=ok\nop=catalog reply=ok\nop=apply reply=ok'

# keyboard_default_variant: Return on the variant card. The card comes with the engine's variants list (the third
# request); a Return before it goes nowhere, since the wizard takes no Next while a request is out, so Return is
# pressed again while no apply came, three times at most.
keyboard_default_variant() {
    local _try _
    wait_engine_ops 3
    for _try in 1 2 3; do
        type_script "key:Return"
        for _ in $(seq 1 12); do
            grep -q '^op=apply ' "$LOGS/engine.log" 2>/dev/null && return 0
            sleep 0.25
        done
    done
}

# keyboard_evals: the keyboard evals the greeter sent the compositor, one per line, verbatim (fake-hyprland's log). The one
# form the greeter may send is analyze.py's EVAL_REQ_RE; what the wizard hands over is the keyboard the engine took.
keyboard_evals() {
    python3 - "$LOGS/hypr.log" <<'PY'
import json
import sys

for line in open(sys.argv[1], encoding="utf-8"):
    try:
        entry = json.loads(line)
    except ValueError:
        continue
    if entry.get("sock") == "req" and entry.get("request", "").startswith("/eval "):
        print(entry["request"])
PY
}
# What the compositor is handed for the keyboard the scenarios choose (English (US), the layout's own variant).
EVAL_US='/eval hl.config({ input = { kb_layout = "us", kb_variant = "" } })'

# S26 a keyboard other than the one the login's compositor runs (the run's greeter.json starts on fr): once the engine
# took it (`ok`), the greeter hands it to the compositor, one `hyprctl eval` in its one form read back with `devices -j`,
# and goes on to the next step: no exit, no restart (the ready file is the one written at start, STATE stays empty), the
# engine is asked `status` and the zones' catalogue after the apply and nothing else comes from the greeter but that one
# eval. Once the card is up, greeter.json is rewritten on disk with us first, as the engine's render does before its
# `ok`: the greeter compares with the keyboard it read at start and sends the eval all the same.
# S26.same is the control: the compositor's own keyboard goes on to the next step with no eval at all.
# S26.variant: the compositor runs the same layout with another variant (us, intl): the layout's own is handed over too.
# S26.refused: the compositor that does not take the eval (fake-hyprland --refuse-eval): the greeter exits 75 at once,
# the relaunch the launcher starts again on the keyboard the engine rendered, and sends nothing more; nothing goes from it
# to the next greeter but the engine's `status`.
if want S26; then
    prep S26; use_config greeter.wizard-fr.json; OPT_PASSWD=single
    start_greetd fakegreet; start_hypr; start_engine "$FIX/engine.keyboard.json"; spawn_qs
    if wait_ready "$READY_BUDGET"; then
        ready_is_exact || fail_reason "ready file content is not exactly 'ready\\n'"
    else
        fail_reason "no ready file within ${READY_BUDGET}s (qs alive: $(is_running "$QS_PID" && echo yes || echo no))"
    fi
    ready_was="$(stat -c '%i %y' "$READY" 2>/dev/null || true)"
    await_focus
    wait_engine_ops 2
    sed "s|@ENGINE_SOCK@|$ROOT/engine/wizard.sock|g" "$FIX/greeter.wizard.json" > "$CONFIG.new"
    mv -f "$CONFIG.new" "$CONFIG"
    type_script "$KEYBOARD_US"
    keyboard_default_variant
    wait_engine_ops 6
    sleep 2
    ops="$(engine_ops)"
    [[ "$ops" == "$KEYBOARD_OPS"$'\nop=status reply=ok\nop=catalog reply=ok' ]] \
        || fail_reason "the engine was asked $(tr '\n' ' ' <<<"$ops"), expected the apply, then status and the zones"
    is_running "$QS_PID" || fail_reason "the greeter left after the keyboard the compositor was handed (exit $QS_RC)"
    evals="$(keyboard_evals)"
    [[ "$evals" == "$EVAL_US" ]] || fail_reason "the compositor was sent $(tr '\n' ' ' <<<"$evals"), expected exactly one: $EVAL_US"
    n="$(count_creates "$LOGS/fakegreet.log")"
    [[ "$n" == "0" ]] || fail_reason "$n create_session reached greetd while the wizard was up, expected 0"
    left="$(find "$STATE_DIR" -mindepth 1 -printf '%f ')"
    [[ -z "$left" ]] || fail_reason "the greeter left files in STATE: $left"
    [[ -n "$ready_was" && "$(stat -c '%i %y' "$READY" 2>/dev/null || true)" == "$ready_was" ]] \
        || fail_reason "the ready file was written again"
    bad="$(qml_problems "$LOGS/qs.log")"
    if [[ -n "$bad" ]]; then
        mapfile -t _l <<<"$bad"
        for l in "${_l[@]}"; do fail_reason "qml problem on the keyboard step: $l"; done
    fi
    finish_scenario "S26 a keyboard the compositor does not run: handed over (one eval), on to the next step, no exit, greeter.json read again or not"
    end_case S26 --expect-connect "$WAYLAND_ABS" --expect-connect "$ENGINE_SOCK"

    prep S26.same; use_config greeter.wizard.json; OPT_PASSWD=single
    start_greetd fakegreet; start_hypr; start_engine "$FIX/engine.keyboard.json"; spawn_qs
    if wait_ready "$READY_BUDGET"; then
        ready_is_exact || fail_reason "ready file content is not exactly 'ready\\n'"
    else
        fail_reason "no ready file within ${READY_BUDGET}s (qs alive: $(is_running "$QS_PID" && echo yes || echo no))"
    fi
    await_focus
    wait_engine_ops 2
    type_script "$KEYBOARD_US"
    keyboard_default_variant
    wait_engine_ops 6
    sleep 2
    ops="$(engine_ops)"
    [[ "$ops" == "$KEYBOARD_OPS"$'\nop=status reply=ok\nop=catalog reply=ok' ]] \
        || fail_reason "the engine was asked $(tr '\n' ' ' <<<"$ops"), expected the apply, then status and the zones"
    is_running "$QS_PID" || fail_reason "the greeter left on the compositor's own keyboard (exit $QS_RC)"
    evals="$(keyboard_evals)"
    [[ -z "$evals" ]] || fail_reason "the compositor was sent $(tr '\n' ' ' <<<"$evals") for the keyboard it runs already, expected nothing"
    n="$(count_creates "$LOGS/fakegreet.log")"
    [[ "$n" == "0" ]] || fail_reason "$n create_session reached greetd while the wizard was up, expected 0"
    bad="$(qml_problems "$LOGS/qs.log")"
    if [[ -n "$bad" ]]; then
        mapfile -t _l <<<"$bad"
        for l in "${_l[@]}"; do fail_reason "qml problem on the keyboard step: $l"; done
    fi
    finish_scenario "S26.same the compositor's own keyboard: on to the next step, no eval, no exit (control of S26)"
    end_case S26.same --expect-connect "$WAYLAND_ABS" --expect-connect "$ENGINE_SOCK"

    prep S26.variant; use_config greeter.wizard-us-intl.json; OPT_PASSWD=single
    start_greetd fakegreet; start_hypr; start_engine "$FIX/engine.keyboard.json"; spawn_qs
    if wait_ready "$READY_BUDGET"; then
        ready_is_exact || fail_reason "ready file content is not exactly 'ready\\n'"
    else
        fail_reason "no ready file within ${READY_BUDGET}s (qs alive: $(is_running "$QS_PID" && echo yes || echo no))"
    fi
    await_focus
    wait_engine_ops 2
    type_script "$KEYBOARD_US"
    keyboard_default_variant
    wait_engine_ops 6
    sleep 2
    ops="$(engine_ops)"
    [[ "$ops" == "$KEYBOARD_OPS"$'\nop=status reply=ok\nop=catalog reply=ok' ]] \
        || fail_reason "the engine was asked $(tr '\n' ' ' <<<"$ops"), expected the apply, then status and the zones"
    is_running "$QS_PID" || fail_reason "the greeter left after the layout's own variant was handed over (exit $QS_RC)"
    evals="$(keyboard_evals)"
    [[ "$evals" == "$EVAL_US" ]] \
        || fail_reason "the compositor was sent $(tr '\n' ' ' <<<"$evals"), expected exactly one: $EVAL_US (the variant is another than the compositor's)"
    n="$(count_creates "$LOGS/fakegreet.log")"
    [[ "$n" == "0" ]] || fail_reason "$n create_session reached greetd while the wizard was up, expected 0"
    bad="$(qml_problems "$LOGS/qs.log")"
    if [[ -n "$bad" ]]; then
        mapfile -t _l <<<"$bad"
        for l in "${_l[@]}"; do fail_reason "qml problem on the keyboard step: $l"; done
    fi
    finish_scenario "S26.variant the compositor's layout with another variant: handed over too, on to the next step"
    end_case S26.variant --expect-connect "$WAYLAND_ABS" --expect-connect "$ENGINE_SOCK"

    prep S26.refused; use_config greeter.wizard-fr.json; OPT_PASSWD=single
    start_greetd fakegreet; start_hypr --refuse-eval; start_engine "$FIX/engine.keyboard.json"; spawn_qs
    if wait_ready "$READY_BUDGET"; then
        ready_is_exact || fail_reason "ready file content is not exactly 'ready\\n'"
    else
        fail_reason "no ready file within ${READY_BUDGET}s (qs alive: $(is_running "$QS_PID" && echo yes || echo no))"
    fi
    ready_was="$(stat -c '%i %y' "$READY" 2>/dev/null || true)"
    await_focus
    wait_engine_ops 2
    type_script "$KEYBOARD_US"
    keyboard_default_variant
    wait_exit 20
    [[ "$QS_RC" == "75" ]] || fail_reason "qs exit code $QS_RC, expected 75 (the compositor did not take the keyboard)"
    ops="$(engine_ops)"
    [[ "$ops" == "$KEYBOARD_OPS" ]] \
        || fail_reason "the engine was asked $(tr '\n' ' ' <<<"$ops"), expected the two lists, the apply, nothing after"
    evals="$(keyboard_evals)"
    [[ "$evals" == "$EVAL_US" ]] || fail_reason "the compositor was sent $(tr '\n' ' ' <<<"$evals"), expected exactly one: $EVAL_US"
    n="$(count_creates "$LOGS/fakegreet.log")"
    [[ "$n" == "0" ]] || fail_reason "$n create_session reached greetd, expected 0"
    left="$(find "$STATE_DIR" -mindepth 1 -printf '%f ')"
    [[ -z "$left" ]] || fail_reason "the greeter left files in STATE: $left"
    [[ -n "$ready_was" && "$(stat -c '%i %y' "$READY" 2>/dev/null || true)" == "$ready_was" ]] \
        || fail_reason "the ready file was written again"
    bad="$(qml_problems "$LOGS/qs.log")"
    if [[ -n "$bad" ]]; then
        mapfile -t _l <<<"$bad"
        for l in "${_l[@]}"; do fail_reason "qml problem on the keyboard step: $l"; done
    fi
    finish_scenario "S26.refused a compositor that does not take the keyboard: exit 75 after the engine's ok (one eval tried)"
    end_case S26.refused --expect-connect "$WAYLAND_ABS" --expect-connect "$ENGINE_SOCK"
fi

# ---------------------------------------------------------------------------
echo "1..$T_N"
echo "# $((T_N - T_FAIL - T_SKIP)) passed, $T_FAIL failed, $T_SKIP skipped"
if [[ $T_FAIL -gt 0 ]]; then
    error "$T_FAIL check(s) FAILED. Logs: $RUN_ROOT/<scenario>/logs/ (see EXPECTATIONS.md, 'Reading a failure')."
    exit 1
fi
if [[ $USE_STRACE -eq 0 ]]; then
    warn "DRY RUN passed, but the write, process and socket checks were OFF. This is NOT a gate."
    exit 2
fi
success "guard test passed."
exit 0

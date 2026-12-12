#!/bin/bash
# hyprnux-login tests: the pacman hook that renders the login screen's config again once a transaction has put the glass
# plugin's stack file or Hyprland's header in place (hyprnux-login-render.hook, whose command is render-hook). The path unit
# can fire while only some of a transaction's files are written; the hook runs after all of them. The container has no systemd
# running: a fake systemctl, a fake timeout and a fake logger record the calls render-hook makes, and the files are read as the
# package installs them. No real transaction, no real unit.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

HOOK=/usr/share/libalpm/hooks/hyprnux-login-render.hook
SCRIPT=/usr/lib/hyprnux-login/render-hook
RENDER=/usr/lib/hyprnux-login/render-config
PATH_UNIT=/usr/lib/systemd/system/hyprnux-login-render.path
SERVICE=/usr/lib/systemd/system/hyprnux-login-render.service
PKGBUILD="$PKG_ROOT/PKGBUILD"
UNIT=hyprnux-login-render.service
RUN_DIR=/run/hyprnux-login

work=$(mktemp -d)
BASH_BIN=$(command -v bash)

# shell_const <NAME>: the value of render-config's top-level NAME=... line.
shell_const() { sed -n "s/^$1=\\(.*\\)\$/\\1/p" "$RENDER"; }
# values <section> <key>: the value of every "key = value" line of that section of the hook, in file order.
values() {
    awk -v sec="[$1]" -v key="$2" '
        /^[[:space:]]*(#|$)/ { next }
        /^\[/ { cur = $0; next }
        cur == sec {
            k = $0; sub(/[[:space:]]*=.*/, "", k)
            v = $0; sub(/^[^=]*=[[:space:]]*/, "", v); sub(/[[:space:]]+$/, "", v)
            if (k == key) print v
        }' "$HOOK"
}
# code <file>: the file without its comment lines
code() { grep -v '^[[:space:]]*#' "$1"; }
pkgbuild_has() { grep -qF -- "$1" "$PKGBUILD"; }
lines() { paste -sd'|'; }

echo "-- the PKGBUILD installs the hook and its command --"
install_dir=$(sed -n 's#.*install -Dm755 "\$f" "\$pkgdir/\(usr/lib/hyprnux-login\)/\$(basename "\$f")".*#/\1#p' "$PKGBUILD")
assert_eq "${install_dir#/}" "usr/lib/hyprnux-login" "the PKGBUILD installs every bin/* under /usr/lib/hyprnux-login, mode 755"
assert_true "pkgbuild_has 'for f in bin/*; do'" "from the bin folder"
assert_file_exists "$PKG_ROOT/bin/render-hook" "bin/render-hook is in the package"
assert_file_exists "$PKG_ROOT/pacman/hyprnux-login-render.hook" "pacman/hyprnux-login-render.hook is in the package"
hook_line='install -Dm644 pacman/hyprnux-login-render.hook "$pkgdir/usr/share/libalpm/hooks/hyprnux-login-render.hook"'
assert_true 'pkgbuild_has "$hook_line"' "the PKGBUILD installs the hook, mode 644, in /usr/share/libalpm/hooks"
assert_file_exists "$HOOK" "the hook is installed"
assert_file_exists "$SCRIPT" "render-hook is installed"
assert_eq "$(stat -c %a "$HOOK")" "644" "the hook is 644"
assert_eq "$(stat -c %a "$SCRIPT")" "755" "render-hook is 755"
if [[ $(id -u) == 0 ]]; then
    assert_eq "$(stat -c %U:%G "$HOOK" "$SCRIPT" | sort -u)" "root:root" "both are root's"
fi

echo "-- the hook's shape --"
assert_eq "$(grep '^\[' "$HOOK" | lines)" "[Trigger]|[Action]" "one [Trigger] and one [Action]"
unknown=$(grep -vE '^[[:space:]]*(#|$)|^\[(Trigger|Action)\]$|^(Operation|Type|Target|Description|When|Exec) = ' "$HOOK")
assert_eq "$unknown" "" "no other key or line: no NeedsTargets, no AbortOnFail, no Depends"
assert_false "grep -qE '^(NeedsTargets|AbortOnFail|Depends)' '$HOOK'" "the hook neither needs the targets nor aborts a transaction"
assert_eq "$(values Trigger Operation | sort | lines)" "Install|Remove|Upgrade" "the three operations: install, upgrade, remove"
assert_eq "$(values Trigger Type | lines)" "Path" "a Path trigger"
glass_stack=$(shell_const GLASS_STACK) header=$(shell_const HYPRLAND_VERSION_H)
assert_true "[[ '$glass_stack' == /* && '$header' == /* ]]" "render-config's two sources are absolute paths"
want_targets=$(printf '%s\n' "${glass_stack#/}" "${header#/}" | sort | lines)
assert_eq "$(values Trigger Target | sort | lines)" "$want_targets" "exactly two targets: render-config's GLASS_STACK and HYPRLAND_VERSION_H, without the leading slash"
while IFS= read -r target; do
    assert_true "[[ '$target' != /* ]]" "a Target has no leading slash ($target)"
    assert_eq "$(grep -cxF "PathChanged=/$target" "$PATH_UNIT")" "1" "the path unit watches the target too: /$target"
done < <(values Trigger Target)
assert_eq "$(values Action When | lines)" "PostTransaction" "When = PostTransaction"
exec_line=$(values Action Exec)
assert_eq "$(values Action Exec | wc -l)" "1" "one Exec"
assert_eq "$exec_line" "$SCRIPT" "Exec is the path the PKGBUILD installs render-hook at"
assert_true "[[ '$SCRIPT' == *'$install_dir/render-hook' ]]" "and that is the folder the PKGBUILD's bin loop installs into"
assert_true "[[ -n \"\$(values Action Description)\" ]]" "the hook has a description"
assert_true "[[ '$(basename "$HOOK")' == [a-z]*.hook ]]" "its name sorts after systemd's numbered hooks (the daemon-reload runs first)"
for f in "$SCRIPT" "$HOOK"; do
    assert_false "code '$f' | grep -Eiq 'restart|stop|kill|reset-failed|greetd'" "$(basename "$f"): no restart, stop, kill, reset-failed or greetd outside its comments"
done
assert_false "code '$SCRIPT' | grep -Eiq 'no-block|pidfile|\\.pid|pgrep|pidof'" "render-hook waits for the unit and reads no pid file"

echo "-- the service the hook starts stays a oneshot that does not remain --"
assert_eq "$(grep -cE '^[[:space:]]*Type[[:space:]]*=' "$SERVICE")" "1" "the service has one Type= line"
assert_true "grep -qE '^[[:space:]]*Type[[:space:]]*=[[:space:]]*oneshot[[:space:]]*\$' '$SERVICE'" "Type=oneshot"
assert_false "grep -qiE '^[[:space:]]*RemainAfterExit[[:space:]]*=[[:space:]]*(yes|true|1|on)([[:space:]]|\$)' '$SERVICE'" "no RemainAfterExit= with yes, true, 1 or on"
assert_eq "$(grep -iE '^[[:space:]]*RemainAfterExit[[:space:]]*=' "$SERVICE" | grep -viE '=[[:space:]]*(0|no|false|off)[[:space:]]*$')" "" "no RemainAfterExit= line says anything but no, false, 0 or off (y and t count as yes too)"
assert_true "grep -q 'pacman hook' '$SERVICE'" "the service says the hook depends on both"

echo "-- the service's start limit: twelve sources and the hook start it, the default five in ten seconds would fail the path unit --"
# in [Unit] (systemd.unit(5)), not in [Service]: the keys of a limit on the unit's own starts
section_of() { awk -v key="$1" '/^\[/ { sec = $0 } $0 ~ "^[[:space:]]*" key "[[:space:]]*=" { print sec }' "$SERVICE"; }
limit_of() { sed -n "s/^[[:space:]]*$1[[:space:]]*=[[:space:]]*\\([^[:space:]]*\\)[[:space:]]*\$/\\1/p" "$SERVICE"; }
for key in StartLimitIntervalSec StartLimitBurst; do
    assert_eq "$(section_of "$key")" "[Unit]" "$key is set once, in [Unit]"
done
assert_eq "$(limit_of StartLimitIntervalSec)" "10" "StartLimitIntervalSec=10"
assert_eq "$(limit_of StartLimitBurst)" "30" "StartLimitBurst=30"
burst=$(limit_of StartLimitBurst)
sources=$(grep -c '^PathChanged=.' "$PATH_UNIT")
assert_eq "$sources" "12" "the path unit has the twelve sources the service's comment counts"
assert_true "(( burst > 5 && burst >= sources ))" "the burst allows a start for each source, and is over the default five"
assert_false "grep -qE '^(TriggerLimit|StartLimit)' '$PATH_UNIT'" "the path unit keeps its own limit: no TriggerLimit or StartLimit key of its own"
assert_false "grep -qE '^StartLimitAction' '$SERVICE'" "hitting the limit takes no action"

# --- render-hook against fakes ---
cat >"$work/systemctl.fake" <<'FAKE'
#!/bin/bash
echo "$*" >>"$FAKE_DIR/systemctl.calls"
case ${1:-} in
    is-active)
        echo "systemctl: noise on stderr" >&2
        echo "${FAKE_STATE-inactive}"
        [[ ${FAKE_STATE-inactive} == active ]]
        ;;
    start)
        echo "systemctl: noise on stdout"
        echo "systemctl: noise on stderr" >&2
        n=0
        [[ -r $FAKE_DIR/start.n ]] && read -r n <"$FAKE_DIR/start.n"
        echo $((n + 1)) >"$FAKE_DIR/start.n"
        read -ra rcs <<<"${FAKE_START_RCS:-0}"
        exit "${rcs[$n]:-${rcs[-1]}}"
        ;;
    *) exit 3 ;;
esac
FAKE
cat >"$work/timeout.fake" <<'FAKE'
#!/bin/bash
echo "$*" >>"$FAKE_DIR/timeout.calls"
shift
# FAKE_TIMEOUT=1: a start that outlasts its limit (the command never ends: timeout's status 124)
if [[ ${FAKE_TIMEOUT:-0} == 1 && ${1:-} == systemctl && ${2:-} == start ]]; then exit 124; fi
exec "$@"
FAKE
cat >"$work/logger.fake" <<'FAKE'
#!/bin/bash
printf '%s\n' "$*" >>"$FAKE_DIR/logger.calls"
echo "logger: noise"
exit "${FAKE_LOGGER_RC:-0}"
FAKE
mkdir -p "$work/bin" "$work/bin-nologger"
for t in systemctl timeout logger; do
    cp "$work/$t.fake" "$work/bin/$t"
    chmod 755 "$work/bin/$t"
done
for t in systemctl timeout; do cp "$work/bin/$t" "$work/bin-nologger/$t"; done

# hook_run [VAR=value...]: render-hook as pacman runs it, in an empty environment with only the fakes on its PATH (a PATH= given
# overrides); its output, stdout and stderr, is in $hook_out and its exit status in $hook_rc; the calls are in $work/*.calls
# and added to $work/all.*.
hook_run() {
    rm -f "$work"/*.calls "$work/start.n"
    hook_out=$(env -i PATH="$work/bin" FAKE_DIR="$work" "$@" "$BASH_BIN" "$SCRIPT" 2>&1 </dev/null)
    hook_rc=$?
    local k
    for k in systemctl timeout logger; do
        [[ -e "$work/$k.calls" ]] && cat "$work/$k.calls" >>"$work/all.$k"
    done
    return 0
}
calls() { lines 2>/dev/null <"$work/$1.calls"; }
IS="is-active $UNIT"
ST="start $UNIT"
touch "$work/all.systemctl" "$work/all.timeout" "$work/all.logger"

had_systemd=false
[[ -d /run/systemd/system ]] && had_systemd=true
had_run_systemd=false
[[ -d /run/systemd ]] && had_run_systemd=true

echo "-- systemd not running (pacstrap, arch-chroot) --"
if $had_systemd; then
    echo "  SKIP - systemd runs here"
else
    hook_run
    assert_eq "$hook_rc" "0" "render-hook exits 0"
    assert_eq "$hook_out" "" "and prints nothing"
    assert_eq "$(cat "$work"/*.calls 2>/dev/null)" "" "no systemctl, no timeout, no logger"
fi

echo "-- systemd running --"
mkdir -p /run/systemd/system
for state in inactive failed active deactivating ""; do
    hook_run FAKE_STATE="$state"
    assert_eq "$hook_rc" "0" "state '$state': exits 0"
    assert_eq "$hook_out" "" "state '$state': prints nothing"
    assert_eq "$(calls systemctl)" "$IS|$ST" "state '$state': one is-active and one start, nothing else"
    assert_eq "$(calls timeout)" "10 systemctl $IS|30 systemctl $ST" "state '$state': each call bounded (10 s to read, 30 s to start)"
    assert_eq "$(calls logger)" "" "state '$state': nothing in the journal"
done

echo "-- a render already running (the unit is activating): a second start, which runs after the transaction --"
hook_run FAKE_STATE=activating
assert_eq "$hook_rc" "0" "activating: exits 0"
assert_eq "$hook_out" "" "activating: prints nothing"
assert_eq "$(calls systemctl)" "$IS|$ST|$ST" "activating: is-active, then a start that waits for the running render, then a second start"
assert_eq "$(calls timeout)" "10 systemctl $IS|30 systemctl $ST|30 systemctl $ST" "activating: both starts bounded"
assert_eq "$(calls logger)" "" "activating: nothing in the journal"
hook_run FAKE_STATE=activating FAKE_START_RCS="1 0"
assert_eq "$(calls systemctl)" "$IS|$ST|$ST" "the running render failed, the second start worked: still two starts"
assert_eq "$(calls logger)" "" "and the transaction's own render worked: nothing in the journal"
assert_eq "$hook_out" "" "and nothing printed"

echo "-- a start that fails, or outlasts its limit: exit 0, one line in the journal, nothing on pacman's output --"
hook_run FAKE_STATE=inactive FAKE_START_RCS=1
assert_eq "$hook_rc" "0" "failing start => exit 0"
assert_eq "$hook_out" "" "failing start: prints nothing (the fakes are noisy)"
assert_eq "$(calls systemctl)" "$IS|$ST" "failing start: one start"
assert_eq "$(calls logger | grep -c '')" "1" "failing start: one journal line"
assert_true "[[ \"\$(calls logger)\" == *'-t hyprnux-login '* && \"\$(calls logger)\" == *'status 1,'* ]]" "failing start: tagged hyprnux-login, with the status"
hook_run FAKE_STATE=activating FAKE_START_RCS=1
assert_eq "$hook_rc" "0" "activating, both starts fail => exit 0"
assert_eq "$hook_out" "" "activating, both starts fail: prints nothing"
assert_eq "$(calls systemctl)" "$IS|$ST|$ST" "activating, both starts fail: two starts"
assert_eq "$(calls logger | grep -c '')" "1" "activating, both starts fail: still one journal line"
hook_run FAKE_STATE=inactive FAKE_TIMEOUT=1
assert_eq "$hook_rc" "0" "timeout exceeded => exit 0"
assert_eq "$hook_out" "" "timeout exceeded: prints nothing"
assert_eq "$(calls timeout)" "10 systemctl $IS|30 systemctl $ST" "timeout exceeded: the start was bounded at 30 s"
assert_eq "$(calls logger | grep -c '')" "1" "timeout exceeded: one journal line"
assert_true "[[ \"\$(calls logger)\" == *'status 124,'* ]]" "timeout exceeded: the line says 124"
hook_run FAKE_STATE=activating FAKE_TIMEOUT=1
assert_eq "$hook_rc" "0" "activating and both starts time out => exit 0"
assert_eq "$hook_out" "" "activating and both starts time out: prints nothing"
assert_eq "$(calls logger | grep -c '')" "1" "activating and both starts time out: one journal line"
hook_run FAKE_STATE=inactive FAKE_START_RCS=1 PATH="$work/bin-nologger"
assert_eq "$hook_rc" "0" "no logger command => exit 0"
assert_eq "$hook_out" "" "no logger command: prints nothing"
hook_run FAKE_STATE=inactive FAKE_START_RCS=1 FAKE_LOGGER_RC=1
assert_eq "$hook_rc" "0" "a logger that fails => exit 0"
assert_eq "$hook_out" "" "a logger that fails: prints nothing"
hook_run FAKE_STATE=inactive FAKE_START_RCS=7 PATH="$work/bin-nologger"
assert_eq "$hook_rc" "0" "a start that fails with 7 and no logger => exit 0, the status never escapes"

echo "-- the only calls: is-active and start of the one unit, and the word greetd nowhere --"
assert_eq "$(grep -cvxE "(is-active|start) hyprnux-login-render\\.service" "$work/all.systemctl")" "0" "every systemctl call is is-active or start of $UNIT"
assert_eq "$(grep -cvxE "(10 systemctl is-active|30 systemctl start) hyprnux-login-render\\.service" "$work/all.timeout")" "0" "every timeout call wraps one of them"
assert_true "[[ -s '$work/all.systemctl' && -s '$work/all.timeout' && -s '$work/all.logger' ]]" "the fakes did record calls (the check above reads something)"
assert_eq "$(cat "$work"/all.* | grep -ci 'greetd')" "0" "the word greetd is in no call"
assert_eq "$(cat "$work"/all.* | grep -ciE 'restart|stop|kill|reset-failed|show|no-block')" "0" "no restart, stop, kill, reset-failed, show or no-block in any call"
$had_systemd || rmdir /run/systemd/system
$had_run_systemd || rmdir /run/systemd 2>/dev/null

echo "-- two renders in a row give the same files --"
# The hook renders on top of a render the path unit may have made: render-config --runtime must leave the same files whatever
# the number of runs. test_glass_stack.sh holds hyprland.lua and status.json for the same state; here every file render-config
# leaves in /run/hyprnux-login, with its type, mode and size.
PLUGIN_DIR=/usr/lib/hyprglass
HEADER_DIR=/usr/include/hyprland/src
COMMIT=11cbc6c577b84ffb1edf4df3fc5b6128c3ae6947   # the Hyprland the greeter starts
OTHER=0123456789abcdef0123456789abcdef01234567    # another one
reset_state() {
    rm -rf "$RUN_DIR" /etc/hyprnux-login "$PLUGIN_DIR" /usr/include/hyprland
    mkdir -p /etc/hyprnux-login "$PLUGIN_DIR" "$HEADER_DIR"
    rm -f /run/greetd.run
    : >"$PLUGIN_DIR/hyprglass.so"
    printf '#pragma once\n#define GIT_COMMIT_HASH    "%s"\n#define GIT_BRANCH         "v0.57.2"\n#define GIT_TAG            "v0.57.2"\n' "$COMMIT" >"$HEADER_DIR/version.h"
}
write_stack() { printf 'format=1\nhyprland=0.57.2-1\nhyprland-commit=%s\nhyprland-tag=v0.57.2\n' "$1" >"$PLUGIN_DIR/stack"; }
render() { timeout 60 "$RENDER" --runtime >"$work/render.log" 2>&1; echo $?; }
snapshot() { (cd "$RUN_DIR" && find . -printf '%p %y %m %s %l\n' | sort && find . -type f -print0 | sort -z | xargs -0 sha256sum); }
for state in "the glass plugin fits" "the plugin is left out (another Hyprland)"; do
    reset_state
    if [[ $state == "the glass plugin fits" ]]; then write_stack "$COMMIT"; else write_stack "$OTHER"; fi
    assert_eq "$(render)" "0" "$state: the first render exits 0"
    snapshot >"$work/render.a"
    assert_eq "$(render)" "0" "$state: the second render exits 0"
    snapshot >"$work/render.b"
    assert_true "[[ \$(wc -l <'$work/render.a') -gt 4 ]]" "$state: the first render left files to compare"
    assert_true "cmp -s '$work/render.a' '$work/render.b'" "$state: every file of $RUN_DIR is the same twice (name, type, mode, size, bytes)"
done
rm -rf "$RUN_DIR" "$PLUGIN_DIR" /usr/include/hyprland

rm -rf "$work"
summary

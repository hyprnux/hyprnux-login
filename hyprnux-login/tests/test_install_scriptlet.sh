#!/bin/bash
# hyprnux-login tests: hyprnux-login.install renders the login screen's
# config again after an install or an update, only when systemd runs, and
# never fails the transaction; the first install waits for
# /run/hyprnux-login. A fake systemctl records its arguments; the
# container has no systemd running.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

SCRIPTLET="$PKG_ROOT/hyprnux-login.install"
work=$(mktemp -d)
mkdir -p "$work/bin"
cat >"$work/bin/systemctl" <<FAKE
#!/bin/bash
echo "\$*" >>"$work/calls"
exit "\${FAKE_SYSTEMCTL_STATUS:-0}"
FAKE
chmod 755 "$work/bin/systemctl"

# run <function>: the scriptlet's function as pacman runs it (sourced, then
# called), with the fake systemctl first in PATH; prints its exit status.
run() {
    rm -f "$work/calls"
    PATH="$work/bin:$PATH" bash -c 'source "$1" && "$2"' _ "$SCRIPTLET" "$1"
    echo $?
}
calls() { cat "$work/calls" 2>/dev/null; }

assert_true "grep -qx 'install=hyprnux-login.install' '$PKG_ROOT/PKGBUILD'" "the PKGBUILD names the scriptlet"

had_systemd=false
[[ -d /run/systemd/system ]] && had_systemd=true

echo "-- systemd not running (pacstrap, arch-chroot) --"
$had_systemd || {
    assert_eq "$(run post_install)" "0" "post_install exits 0"
    assert_eq "$(calls)" "" "post_install starts nothing"
    assert_eq "$(run post_upgrade)" "0" "post_upgrade exits 0"
    assert_eq "$(calls)" "" "post_upgrade starts nothing"
}

echo "-- systemd running --"
mkdir -p /run/systemd/system
had_run_dir=false
[[ -d /run/hyprnux-login ]] && had_run_dir=true

echo "-- first install: /run/hyprnux-login not made yet --"
$had_run_dir || {
    assert_eq "$(run post_install)" "0" "post_install exits 0"
    assert_eq "$(calls)" "" "post_install starts nothing"
    assert_eq "$(run post_upgrade)" "0" "post_upgrade exits 0"
    assert_eq "$(calls)" "start --no-block hyprnux-login-render.service" "post_upgrade starts the render service"
}

echo "-- /run/hyprnux-login there --"
mkdir -p /run/hyprnux-login
for fn in post_install post_upgrade; do
    assert_eq "$(run $fn)" "0" "$fn exits 0"
    assert_eq "$(calls)" "start --no-block hyprnux-login-render.service" "$fn starts the render service"
done
assert_eq "$(FAKE_SYSTEMCTL_STATUS=1 run post_upgrade)" "0" "a failing systemctl does not fail the upgrade"
$had_run_dir || rmdir /run/hyprnux-login
$had_systemd || rmdir /run/systemd/system

rm -rf "$work"
summary

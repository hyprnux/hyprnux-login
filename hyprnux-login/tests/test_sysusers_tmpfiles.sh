#!/bin/bash
# hyprnux-login tests: sysusers.d and tmpfiles.d produce the right account
# and directories. Runs directly against this (throwaway, disposable)
# container's real /run and /var/lib: systemd-tmpfiles --root=<dir> looks
# up owner names in THAT tree's own /etc/passwd, so it can never resolve
# hyprnux-greeter against a bare scratch directory (--root is for
# preparing a real OS tree, not a directory with no user database).
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

CONF=/usr/lib/sysusers.d/hyprnux-login.conf
assert_file_exists "$CONF" "sysusers.d conf installed"
assert_true "grep -qE '^u\s+hyprnux-greeter\s' '$CONF'" "declares a normal user, not a system-reserved one some other way"
assert_true "grep -q '/usr/bin/nologin' '$CONF'" "shell is nologin"
assert_true "grep -q '/var/lib/hyprnux-login' '$CONF'" "home is /var/lib/hyprnux-login"

echo "-- the account itself (created by pacman's systemd-sysusers hook) --"
if getent passwd hyprnux-greeter >/dev/null; then
    shell=$(getent passwd hyprnux-greeter | cut -d: -f7)
    home=$(getent passwd hyprnux-greeter | cut -d: -f6)
    uid=$(getent passwd hyprnux-greeter | cut -d: -f3)
    assert_eq "$shell" "/usr/bin/nologin" "hyprnux-greeter's shell is nologin"
    assert_eq "$home" "/var/lib/hyprnux-login" "hyprnux-greeter's home is /var/lib/hyprnux-login"
    assert_true "(( $uid < 60000 && $uid != 0 ))" "hyprnux-greeter has an ordinary (non-root) uid"
    groups=$(id -nG hyprnux-greeter)
    assert_false "grep -qw video <<<'$groups'" "hyprnux-greeter is not in the video group"
    assert_false "grep -qw input <<<'$groups'" "hyprnux-greeter is not in the input group"
else
    echo "  (running systemd-sysusers directly, pacman hook didn't run in this container)"
    systemd-sysusers "$CONF"
    shell=$(getent passwd hyprnux-greeter | cut -d: -f7)
    assert_eq "$shell" "/usr/bin/nologin" "hyprnux-greeter's shell is nologin (systemd-sysusers run directly)"
fi

echo "-- tmpfiles.d --"
CONF=/usr/lib/tmpfiles.d/hyprnux-login.conf
assert_file_exists "$CONF" "tmpfiles.d conf installed"

# `--root=<scratch dir>` resolves owner names against THAT tree's own
# /etc/passwd, not the container's, so an empty scratch dir can never
# resolve hyprnux-greeter (systemd-tmpfiles(8) is for preparing a real OS
# tree, not a bare directory). This container's real /run and /var/lib are
# already throwaway, so exercise the real conf file there directly instead.
rm -rf /run/hyprnux-login /var/lib/hyprnux-login
systemd-tmpfiles --create "$CONF"
assert_eq "$(stat -c '%a' /run/hyprnux-login)" "755" "/run/hyprnux-login is 0755"
assert_eq "$(stat -c '%U' /run/hyprnux-login)" "root" "/run/hyprnux-login is root-owned"
assert_eq "$(stat -c '%a' /run/hyprnux-login/greeter)" "700" "greeter/ is 0700"
assert_eq "$(stat -c '%U' /run/hyprnux-login/greeter)" "hyprnux-greeter" "greeter/ is owned by hyprnux-greeter"
assert_eq "$(stat -c '%a %U:%G' /var/lib/hyprnux-login/finger-faillock)" "755 root:root" \
    "finger-faillock/ (the finger's own failure count) is 0755, root's: no one else writes in it"
assert_eq "$(stat -c '%a %U:%G' /var/lib/hyprnux-login/face-faillock)" "755 root:root" \
    "face-faillock/ (the face's own failure count) is 0755, root's: no one else writes in it"
assert_eq "$(stat -c '%a' /var/lib/hyprnux-login)" "755" "/var/lib/hyprnux-login is 0755"
assert_eq "$(stat -c '%U' /var/lib/hyprnux-login)" "root" "/var/lib/hyprnux-login is root-owned"
assert_eq "$(stat -c '%a' /var/lib/hyprnux-login/state)" "700" "state/ is 0700"
assert_eq "$(stat -c '%U' /var/lib/hyprnux-login/state)" "hyprnux-greeter" "state/ is owned by hyprnux-greeter"

echo "-- state/ survives a second run (a real reboot re-runs tmpfiles) --"
touch /var/lib/hyprnux-login/state/last-user
systemd-tmpfiles --create "$CONF"
assert_file_exists /var/lib/hyprnux-login/state/last-user "last-user survives a second systemd-tmpfiles --create"

echo "-- the factors' counts live under /var/lib and survive a reboot (/run emptied, tmpfiles run again) --"
assert_false "grep -E '^[^#]' '$CONF' | grep -q '^d /run/.*faillock'" "no faillock folder under /run any more"
for d in finger-faillock face-faillock; do : > "/var/lib/hyprnux-login/$d/tmpfiles-probe"; done
rm -rf /run/hyprnux-login
systemd-tmpfiles --create --clean "$CONF"
for d in finger-faillock face-faillock; do
    assert_file_exists "/var/lib/hyprnux-login/$d/tmpfiles-probe" "$d/: an account's file survives /run emptied and tmpfiles --create --clean (no age)"
    rm -f "/var/lib/hyprnux-login/$d/tmpfiles-probe"
done

summary

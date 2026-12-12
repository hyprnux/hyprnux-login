#!/bin/bash
# The vendor `other` in /usr/lib/pam.d: refuse and log, Arch's own lines, and
# what it is for: a PAM start whose only config directory is /usr/lib/pam.d
# (pam_start_confdir, as the lock screen starts its stacks) writes nothing to
# syslog, and an unknown service is refused. Proven by moving the file aside
# once: then libpam does write to syslog. /etc/pam.d/other stays Arch's.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

OTHER=/usr/lib/pam.d/other
START=/usr/lib/hyprnux-pam-test/confdir_start
T=/run/hyprnux-pam-other-test
lines() { grep -vE '^[[:space:]]*(#|$)' "$1"; }
# syslog_calls SERVICE [auth]: how many times a confdir start of SERVICE
# connects to /dev/log (syslog), from strace; its output lines go to $T/out.
syslog_calls() {
    strace -f -qq -e trace=connect -o "$T/strace" "$START" /usr/lib/pam.d "$1" root "${@:2}" > "$T/out" 2>&1
    grep -c '"/dev/log"' "$T/strace"
}
mkdir -p -m 0700 "$T"

echo "-- the file --"
assert_file_exists "$OTHER" "$OTHER installed"
assert_eq "$(stat -c '%a %U:%G' "$OTHER" 2>/dev/null)" "644 root:root" "$OTHER: 0644, root's"
want="auth required pam_deny.so
auth required pam_warn.so
account required pam_deny.so
account required pam_warn.so
password required pam_deny.so
password required pam_warn.so
session required pam_deny.so
session required pam_warn.so"
assert_eq "$(lines "$OTHER" | tr -s ' ')" "$want" "$OTHER: pam_deny then pam_warn in every phase, nothing else"
assert_eq "$(lines /etc/pam.d/other | tr -s ' ')" "$want" "/etc/pam.d/other (Arch's) has the same lines"
assert_false "pacman -Qlq hyprnux-login | grep -qx /etc/pam.d/other" "hyprnux-login does not ship /etc/pam.d/other"

echo "-- a start in /usr/lib/pam.d alone --"
assert_eq "$(syslog_calls hyprnux-lock)" "0" "starting hyprnux-lock writes nothing to syslog"
assert_eq "$(cat "$T/out")" "start 0" "hyprnux-lock starts"
syslog_calls hyprnux-no-such-service auth >/dev/null
assert_eq "$(tail -n 1 "$T/out")" "auth 7" "an unknown service is refused (PAM_AUTH_ERR, by pam_deny)"

echo "-- the same start without the file (moved aside, then back) --"
cp -p "$OTHER" "$T/other.saved"
rm -f -- "$OTHER"
n=$(syslog_calls hyprnux-lock)
cp -p "$T/other.saved" "$OTHER"
assert_true "(( $n > 0 ))" "without it, starting hyprnux-lock writes to syslog ($n connect to /dev/log)"
assert_true "cmp -s '$T/other.saved' '$OTHER'" "$OTHER is back, byte for byte"
assert_eq "$(stat -c '%a %U:%G' "$OTHER" 2>/dev/null)" "644 root:root" "$OTHER is back, 0644, root's"

rm -rf -- "$T"
summary

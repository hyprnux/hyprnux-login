#!/bin/bash
# The lock screen's two PAM services, hyprnux-lock (password) and
# hyprnux-lock-fingerprint (a finger): their lines, then their auth lines run
# for real. Quickshell's lock calls pam_authenticate only, so only auth is run.
# Driver: su as root, which runs pam_authenticate on the service named su and
# reads a password from its standard input, then pam_acct_mgmt; /etc/pam.d/su
# is replaced for each run by the service's auth and account lines plus
# pam_permit for session (su opens one; the lock never does), put
# back after each run (also from a trap) and compared byte for byte at the end.
# Fingerprint cases: fprintd from Arch, a system bus started here, and
# libfprint's virtual reader (FP_VIRTUAL_IMAGE) for "a reader, no finger"; no
# real reader is used (FP_DRIVERS_ALLOWLIST). A match is not run: no finger is
# ever enrolled, so every case must fail.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

LOCK=/usr/lib/pam.d/hyprnux-lock
FP=/usr/lib/pam.d/hyprnux-lock-fingerprint
lines() { grep -vE '^[[:space:]]*(#|$)' "$1"; }
auth_of() { lines "$1" | grep -E '^-?auth[[:space:]]'; }

echo "-- the lock's two services are installed, with every phase --"
for f in "$LOCK" "$FP"; do
    assert_file_exists "$f" "$f installed"
    assert_eq "$(stat -c '%a %U' "$f" 2>/dev/null)" "644 root" "$f: mode 644, root's"
    assert_eq "$(lines "$f" | grep -E '^-?account[[:space:]]' | tr -s ' ')" "account required pam_unix.so" \
        "$f: account is pam_unix only (an unexpired account; a lock that calls pam_acct_mgmt still unlocks)"
    for phase in password session; do
        assert_eq "$(lines "$f" | grep -E "^-?$phase[[:space:]]" | tr -s ' ')" "$phase required pam_deny.so" \
            "$f: $phase is pam_deny only (a lock opens no session and changes no password)"
    done
    assert_false "lines '$f' | grep -qE '[[:space:]](include|substack)[[:space:]]|^@include'" \
        "$f: written in full, no include or substack"
    assert_false "lines '$f' | grep -q nullok" "$f: no nullok"
    assert_false "lines '$f' | grep -qE 'pam_gnome_keyring|pam_exec|pam_nologin'" "$f: no keyring, no pam_exec, no pam_nologin"
done

echo "-- hyprnux-lock: hyprnux-login's password lines, nothing else --"
want_lock='auth required pam_shells.so
auth requisite pam_faillock.so preauth
-auth [success=2 default=ignore] pam_systemd_home.so
auth [success=1 conv_err=die authtok_err=die default=bad] pam_unix.so try_first_pass
auth [default=die] pam_faillock.so authfail
auth optional pam_permit.so
auth required pam_env.so
auth required pam_faillock.so authsucc
auth [default=ignore] pam_faillock.so authsucc silent conf=/dev/null dir=/var/lib/hyprnux-login/finger-faillock deny=0
auth [default=ignore] pam_faillock.so authsucc silent conf=/dev/null dir=/var/lib/hyprnux-login/face-faillock deny=0'
assert_eq "$(auth_of "$LOCK" | tr -s ' ')" "$want_lock" "hyprnux-lock's auth lines, in this order (the last two clear the finger's and the face's own counts)"
assert_eq "$(auth_of /usr/lib/pam.d/hyprnux-login | grep -vE 'pam_(listfile|gaze|fprintd|u2f|echo)\.so|\[default=3\][[:space:]]+pam_permit|(finger|face)-faillock deny=5' | head -n 10 | tr -s ' ')" \
    "$(sed 's/pam_unix.so try_first_pass/pam_unix.so/' <<<"$want_lock")" \
    "the same as hyprnux-login's password lines (the face, finger and key blocks come before them there, the keyring lines after; the login's pam_unix has no try_first_pass)"
assert_false "lines '$LOCK' | grep -q pam_fprintd" "hyprnux-lock never asks for a finger"

echo "-- hyprnux-lock-fingerprint: preauth, the finger's own count, the finger, a refusal --"
# The finger's count is run for real in test_pam_finger_tries.sh.
want_fp='auth requisite pam_faillock.so preauth
auth requisite pam_faillock.so preauth silent conf=/dev/null dir=/var/lib/hyprnux-login/finger-faillock deny=5 unlock_time=0
auth [success=2 maxtries=bad default=die] pam_fprintd.so max-tries=1 timeout=30
auth [default=die] pam_faillock.so authfail silent conf=/dev/null dir=/var/lib/hyprnux-login/finger-faillock deny=5 unlock_time=0
auth requisite pam_deny.so
auth [default=ignore] pam_faillock.so authsucc silent conf=/dev/null dir=/var/lib/hyprnux-login/finger-faillock deny=0
auth [default=ignore] pam_faillock.so authsucc silent conf=/dev/null dir=/var/lib/hyprnux-login/face-faillock deny=0'
assert_eq "$(auth_of "$FP" | tr -s ' ')" "$want_fp" "hyprnux-lock-fingerprint's auth lines, in this order (a match clears the finger's and the face's counts)"
assert_false "lines '$FP' | grep -E 'authfail|authsucc' | grep -qvE 'dir=/var/lib/hyprnux-login/(finger|face)-faillock'" \
    "a finger never writes the password's failure count (only the finger's own, and clears the face's)"
assert_false "lines '$FP' | grep -E 'authfail|preauth' | grep -q 'face-faillock'" "the face's count: cleared by a match, never read or counted here"
for f in "$FP" /usr/lib/pam.d/hyprnux-lock-face /usr/lib/pam.d/hyprnux-lock-key; do
    assert_eq "$(auth_of "$f" | tail -n 2 | tr -s ' ')" "$(auth_of "$LOCK" | tail -n 2 | tr -s ' ')" \
        "$(basename "$f") ends on hyprnux-lock's last two lines: any unlock clears both factors' counts"
done
assert_false "lines '$FP' | grep -E 'pam_fprintd' | grep -qE '^-|sufficient|optional'" \
    "pam_fprintd has no dash and is neither sufficient nor optional"
assert_false "auth_of '$FP' | grep -qE 'pam_unix|pam_permit'" "no password line, no pam_permit in auth"

echo "-- every line of the factors' own counts, in every stack, carries the same settings --"
# deny and unlock_time are read once, from the login's first line of the face's count, then compared everywhere:
# a change of either is made in the stacks and in that one assertion below.
opt() { grep -oE "(^|[[:space:]])$1=[^[:space:]]*" | head -n1 | sed 's/.*=//'; }
first=$(lines /usr/lib/pam.d/hyprnux-login | grep -E 'pam_faillock\.so[[:space:]]+preauth.*dir=/var/lib/hyprnux-login/face-faillock' | head -n1)
DENY=$(opt deny <<<"$first"); UT=$(opt unlock_time <<<"$first")
assert_eq "$DENY $UT" "5 0" "the factors' counts: 5 refusals, then held with no end of its own (unlock_time=0) until a success"
bad=""; per=""
for f in /usr/lib/pam.d/hyprnux-login "$LOCK" "$FP" /usr/lib/pam.d/hyprnux-lock-face /usr/lib/pam.d/hyprnux-lock-key; do
    n=0
    while IFS= read -r l; do
        n=$((n + 1))
        [[ $l == *" silent "* && $l == *" conf=/dev/null "* ]] || bad+="$(basename "$f") (not silent, conf=/dev/null): $l; "
        case $l in
            *" authsucc "*) [[ $(opt deny <<<"$l") == 0 && -z $(opt unlock_time <<<"$l") ]] || bad+="$(basename "$f") (authsucc): $l; " ;;
            *" preauth "*|*" authfail "*) [[ $(opt deny <<<"$l") == "$DENY" && $(opt unlock_time <<<"$l") == "$UT" ]] || bad+="$(basename "$f"): $l; " ;;
            *) bad+="$(basename "$f") (neither preauth, authfail nor authsucc): $l; " ;;
        esac
    done < <(lines "$f" | grep -E 'pam_faillock\.so.*[[:space:]]dir=')
    per+="$(basename "$f")=$n "
    assert_false "lines '$f' | grep -E 'pam_faillock\\.so.*[[:space:]]dir=' | grep -qvE 'dir=/var/lib/hyprnux-login/(finger|face)-faillock '" \
        "$(basename "$f"): every pam_faillock dir= is one of the two folders under /var/lib (none under /run, which a reboot empties)"
done
echo "     lines of the factors' counts per stack: $per"
assert_eq "$bad" "" "preauth and authfail carry deny=$DENY unlock_time=$UT, authsucc deny=0 and no unlock_time, all silent with conf=/dev/null"
assert_true "[[ '$per' != *=0* ]]" "every stack has lines of the factors' counts ($per)"

echo "-- run for real --"
SU_SAVED=$(mktemp); cp -p /etc/pam.d/su "$SU_SAVED"; SU_MODE=$(stat -c '%a %U:%G' /etc/pam.d/su)
# Every run happens in a $( ) subshell: the file is put back from the saved copy whenever this script stops.
restore_su() { [[ -s $SU_SAVED ]] && cp -p "$SU_SAVED" /etc/pam.d/su; }
FPD_PID=""
stop_fprintd() { [[ -n $FPD_PID ]] && kill "$FPD_PID" 2>/dev/null; wait "$FPD_PID" 2>/dev/null; FPD_PID=""; }
trap 'restore_su; stop_fprintd' EXIT
trap 'exit 130' INT TERM HUP

U=pamlockuser
useradd -m -s /bin/bash "$U" 2>/dev/null || true
echo "$U:lockpw-right" | chpasswd
grep -q '^/bin/bash$' /etc/shells || echo /bin/bash >> /etc/shells
install -d -m 0755 /run/faillock
OUT=/run/lock-run.out

# run SERVICE_FILE PASSWORD -> the exit status of pam_authenticate's run; what su printed is in $OUT
run() {
    local rc
    { echo '#%PAM-1.0'; auth_of "$1"; lines "$1" | grep -E '^-?account[[:space:]]'; echo 'session required pam_permit.so'; } > /etc/pam.d/su
    printf '%s\n' "$2" | su -s /bin/true "$U" >"$OUT" 2>&1; rc=$?
    restore_su
    echo "$rc"
}
failures() { faillock --user "$U" 2>/dev/null | grep -cE '[[:space:]]V$'; }
asked() { grep -q 'Password:' "$OUT"; }

echo "-- hyprnux-lock, run for real --"
faillock --user "$U" --reset
assert_eq "$(run "$LOCK" lockpw-right)" "0" "the right password unlocks (pam_authenticate, then pam_acct_mgmt)"
chage -E 1 "$U"
assert_true "[[ \$(run '$LOCK' lockpw-right) != 0 ]]" "an expired account: the account line is run, and refuses"
chage -E -1 "$U"
assert_eq "$(failures)" "0" "an expired account's right password is not a failure"
rc=$(run "$LOCK" lockpw-wrong)
assert_true "[[ '$rc' != 0 ]]" "a wrong password is refused (exit $rc)"
assert_eq "$(failures)" "1" "and counted"
run "$LOCK" lockpw-wrong >/dev/null; run "$LOCK" lockpw-wrong >/dev/null
assert_eq "$(failures)" "3" "three wrong passwords: the account is locked"
rc=$(run "$LOCK" lockpw-right)
assert_true "[[ '$rc' != 0 ]]" "locked: even the right password is refused (exit $rc)"
assert_false "asked" "locked: the password is never asked (pam_unix not reached)"
assert_eq "$(failures)" "3" "locked: the try is not counted"
assert_true "grep -qxE 'The account is locked due to 3 failed logins?\\.' '$OUT'" "locked: PAM says why"
faillock --user "$U" --reset
assert_eq "$(run "$LOCK" lockpw-right)" "0" "after the count is reset the right password unlocks again"
assert_eq "$(failures)" "0" "and a success leaves no failure"

echo "-- hyprnux-lock-fingerprint, run for real: it never succeeds without a match --"
# The finger line's control field, with stand-ins: a match ends the stack with success, anything else refuses.
SF=$(mktemp)
sed 's/pam_fprintd\.so.*/pam_permit.so/' "$FP" > "$SF"
assert_eq "$(run "$SF" x)" "0" "stand-in: a match (pam_permit in its place) unlocks (pam_authenticate, then pam_acct_mgmt)"
sed 's/pam_fprintd\.so.*/pam_deny.so/' "$FP" > "$SF"
assert_true "[[ \$(run '$SF' x) != 0 ]]" "stand-in: no match (pam_deny in its place) refuses"
sed 's/pam_fprintd\.so.*/pam_hyprnux_no_such_module.so/' "$FP" > "$SF"
assert_true "[[ \$(run '$SF' x) != 0 ]]" "the module missing: refused"
# A lock from the password count also refuses a finger, at once, and a finger writes nothing in it.
for _ in 1 2 3; do run "$LOCK" lockpw-wrong >/dev/null; done
sed 's/pam_fprintd\.so.*/pam_permit.so/' "$FP" > "$SF"
assert_true "[[ \$(run '$SF' x) != 0 ]]" "locked: even a match (pam_permit in its place) is refused"
assert_eq "$(failures)" "3" "locked: the finger's try is not counted"
faillock --user "$U" --reset
sed 's/pam_fprintd\.so.*/pam_deny.so/' "$FP" > "$SF"
for _ in 1 2 3 4; do run "$SF" x >/dev/null; done
assert_eq "$(failures)" "0" "four failed fingers write nothing in the password's failure count"
rm -f "$SF"

if [[ -f /usr/lib/security/pam_fprintd.so ]] && command -v dbus-daemon >/dev/null && [[ -x /usr/lib/fprintd ]]; then
    assert_true "[[ \$(run '$FP' x) != 0 ]]" "the real module, no system bus: refused"
    install -d /run/dbus
    if dbus-daemon --system --fork --nopidfile 2>/dev/null; then
        # No reader: fprintd with no driver allowed (never the machine's own reader).
        FP_DRIVERS_ALLOWLIST=hyprnux-none /usr/lib/fprintd -t >/run/fprintd-none.log 2>&1 & FPD_PID=$!
        sleep 2
        assert_true "[[ \$(run '$FP' x) != 0 ]]" "the real module, fprintd up, no reader: refused"
        stop_fprintd
        # A reader, no finger: libfprint's virtual reader only.
        FP_DRIVERS_ALLOWLIST=virtual_image FP_VIRTUAL_IMAGE=/run/hyprnux-vimg /usr/lib/fprintd -t >/run/fprintd-virt.log 2>&1 & FPD_PID=$!
        sleep 2
        assert_true "fprintd-list '$U' 2>&1 | grep -q 'no fingers enrolled'" "the virtual reader is there, no finger enrolled"
        assert_true "[[ \$(run '$FP' x) != 0 ]]" "the real module, a reader, no finger enrolled: refused"
        assert_eq "$(failures)" "0" "and nothing written in the password's failure count"
        stop_fprintd
    else
        echo "SKIP: no system bus could be started: fprintd cases not run"
    fi
else
    echo "SKIP: fprintd or dbus not installed: the real module's cases not run"
fi

restore_su
assert_true "cmp -s '$SU_SAVED' /etc/pam.d/su" "/etc/pam.d/su is the file it was, byte for byte"
assert_eq "$(stat -c '%a %U:%G' /etc/pam.d/su)" "$SU_MODE" "/etc/pam.d/su keeps its mode and owner"
rm -f "$SU_SAVED" "$OUT"
faillock --user "$U" --reset

summary

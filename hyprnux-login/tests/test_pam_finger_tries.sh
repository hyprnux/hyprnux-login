#!/bin/bash
# The finger's own failure count, its auth lines run for real: a second pam_faillock with its own folder
# (/var/lib/hyprnux-login/finger-faillock) and its settings on the line (conf=/dev/null deny=5 unlock_time=0 silent), in
# hyprnux-login and hyprnux-lock-fingerprint; any success clears it (hyprnux-lock's password too).
# pam_fprintd is replaced by tests/pam/fake_factor.so name=finger, which gives what pam_fprintd 1.94.5 gives (measured
# with fprintd and libfprint's virtual_device reader, max-tries=1): PAM_MAXTRIES (11) for a refused finger;
# PAM_AUTHINFO_UNAVAIL (9) for no finger before the delay, no reader, no fprintd, nothing enrolled, a reader error or
# a reader already in use; PAM_SUCCESS for a match. PAM_AUTH_ERR, PAM_USER_UNKNOWN and a missing module are run too.
# Each call is written to /run/hyprnux-pam-test/calls: a try that never asks the finger shows there.
# Drivers: the login's lines through su as root (/etc/pam.d/su swapped, put back after each run and from a trap,
# compared byte for byte at the end), as in test_pam_login_finger.sh; the lock's through confdir_start
# (pam_start_confdir, as Quickshell starts them), which prints PAM's code, as root and as the account (runuser): the
# lock runs as the account. confdir_start answers every question with PAM_CONV_ERR, as greetd does on a cancel: the
# login's lines run through it too. The face has its own count: test_pam_face_tries.sh. A cancel at the greeter reaches the module only at its delay (PAM_AUTHINFO_UNAVAIL),
# then ends the question; the lock's abort kills its PAM process, so no later line runs.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

LOGIN=/usr/lib/pam.d/hyprnux-login
FP=/usr/lib/pam.d/hyprnux-lock-fingerprint
LOCK=/usr/lib/pam.d/hyprnux-lock
FD=/var/lib/hyprnux-login/finger-faillock
USERS=/run/hyprnux-login/finger-users
SKIP_DIR=/run/hyprnux-login/greeter
SKIP=$SKIP_DIR/finger-skip
T=/run/hyprnux-pam-test
FAKE=/usr/lib/hyprnux-pam-test/fake_factor.so
START=/usr/lib/hyprnux-pam-test/confdir_start
CONFDIR=/run/finger-tries-confdir
OUT=/run/finger-tries.out
TOO_MANY='Too many fingerprint tries. Use your password.'
lines() { grep -vE '^[[:space:]]*(#|$)' "$1"; }
auth_of() { lines "$1" | grep -E '^-?auth[[:space:]]'; }

U=pamtriesuser
G=pamtriesgroup
SU_SAVED=$(mktemp); cp -p /etc/pam.d/su "$SU_SAVED"; SU_MODE=$(stat -c '%a %U:%G' /etc/pam.d/su)
FC=/etc/security/faillock.conf
FC_SAVED=$(mktemp); cp -p "$FC" "$FC_SAVED"
# Every run happens in a $( ) subshell: the files are put back from the saved copies whenever this script stops.
restore_su() { [[ -s $SU_SAVED ]] && cp -p "$SU_SAVED" /etc/pam.d/su; }
restore_fc() { [[ -s $FC_SAVED ]] && cp -p "$FC_SAVED" "$FC"; }
# Its account has a known password: it goes with everything else, however the script stops.
drop_user() { userdel -r "$U" >/dev/null 2>&1 || true; groupdel "$G" >/dev/null 2>&1 || true; faillock --user "$U" --reset >/dev/null 2>&1 || true; rm -f "$FD/$U"; }
trap 'restore_su; restore_fc; rm -f "$USERS" "$SKIP" "$OUT"; rm -rf "$CONFDIR"; drop_user' EXIT
trap 'exit 130' INT TERM HUP

for f in "$LOGIN" "$FP" "$LOCK" "$FAKE" "$START"; do assert_file_exists "$f" "$f installed"; done
groupadd "$G" 2>/dev/null || true
useradd -m -s /bin/bash -G "$G" "$U" 2>/dev/null || true
echo "$U:triespw-right" | chpasswd
grep -q '^/bin/bash$' /etc/shells || echo /bin/bash >> /etc/shells
install -d -m 0755 /run/faillock
install -d -m 0755 -o root -g root /run/hyprnux-login "$FD"
install -d -m 0755 "$T"
GREETER=root; id hyprnux-greeter >/dev/null 2>&1 && GREETER=hyprnux-greeter
install -d -m 0700 -o "$GREETER" -g "$GREETER" "$SKIP_DIR"
printf '%s\n' "$U" > "$USERS"; chown root:root "$USERS"; chmod 0644 "$USERS"
: > "$SKIP"; chown "$GREETER:$GREETER" "$SKIP"; chmod 0644 "$SKIP"

# stand_in SOURCE OUT [SED ARGS]: SOURCE's auth lines, pam_fprintd's module name replaced by the stand-in (its control
# field and arguments kept), then pam_permit for account and session.
stand_in() {
    local src=$1 out=$2; shift 2
    {
        echo '#%PAM-1.0'
        auth_of "$src" | sed -e "s#pam_fprintd\\.so#$FAKE name=finger#" "$@"
        echo 'account required pam_permit.so'
        echo 'session required pam_permit.so'
    } > "$out"
}
fp() { printf '%s\n' "$1" > "$T/finger.rc"; chmod 0644 "$T/finger.rc"; }   # what the stand-in answers from now on
calls() { local n; n=$(grep -cx "finger $U" "$T/calls" 2>/dev/null); echo "${n:-0}"; }
finger_count() { faillock --dir "$FD" --user "$U" 2>/dev/null | grep -cE '[[:space:]]V$'; }
password_count() { faillock --user "$U" 2>/dev/null | grep -cE '[[:space:]]V$'; }
reset_all() { faillock --user "$U" --reset; faillock --dir "$FD" --user "$U" --reset; rm -f "$T/calls"; }
told() { grep -qxF "$TOO_MANY" "$OUT"; }
asked() { grep -q 'Password:' "$OUT"; }
loud() { grep -qiE 'account is locked|left to unlock' "$OUT"; }

# run STACK PASSWORD -> su's exit status; what su printed is in $OUT
run() {
    local rc
    cp "$1" /etc/pam.d/su
    printf '%s\n' "$2" | su -s /bin/true "$U" >"$OUT" 2>&1; rc=$?
    restore_su
    echo "$rc"
}
# run_cancel STACK: "Password:" left unanswered (su reads /dev/null: no password, PAM_AUTHTOK_ERR), as the greeter
# cancels it to listen again; never counted by the password's count (test_pam_login_finger.sh). Bounded.
run_cancel() {
    local rc
    cp "$1" /etc/pam.d/su
    timeout -k 2 30 su -s /bin/true "$U" </dev/null >"$OUT" 2>&1; rc=$?
    restore_su
    echo "$rc"
}
# lock_run STACK [as_user] -> "auth <code>": STACK started from its own folder by confdir_start, as the lock starts it
lock_run() {
    install -d -m 0755 "$CONFDIR"; cp "$1" "$CONFDIR/t-lock"; chmod 0644 "$CONFDIR/t-lock"
    if [[ ${2:-} == as_user ]]; then
        runuser -u "$U" -- timeout -k 2 30 "$START" "$CONFDIR" t-lock "$U" auth 2>&1 | grep '^auth '
    else
        timeout -k 2 30 "$START" "$CONFDIR" t-lock "$U" auth 2>&1 | grep '^auth '
    fi
}

LS=$(mktemp); stand_in "$LOGIN" "$LS"
LS_NOMOD=$(mktemp); stand_in "$LOGIN" "$LS_NOMOD" -e "s#$FAKE name=finger#pam_hyprnux_no_such_module.so#"
LS_CONF=$(mktemp); stand_in "$LOGIN" "$LS_CONF" -e 's# conf=/dev/null##g'
FS=$(mktemp); stand_in "$FP" "$FS"
FS_NOMOD=$(mktemp); stand_in "$FP" "$FS_NOMOD" -e "s#$FAKE name=finger#pam_hyprnux_no_such_module.so#"
LK=$(mktemp); { echo '#%PAM-1.0'; auth_of "$LOCK"; echo 'account required pam_permit.so'; echo 'session required pam_permit.so'; } > "$LK"
assert_eq "$(grep -c "$FAKE name=finger" "$LS") $(grep -c "$FAKE name=finger" "$FS")" "1 1" "each stand-in copy has the stand-in in pam_fprintd's place"
assert_eq "$(grep -c pam_fprintd "$LS" "$FS" | cut -d: -f2 | tr '\n' ' ')" "0 0 " "and no pam_fprintd left"

# cycle STACK: one « finger + "Password:" cancelled » through su; prints its trace word: F (the finger asked) or -,
# then t (the stack's « too many » line) or -, then P ("Password:" asked) or -.
cycle() {
    local before w=""
    before=$(calls)
    run_cancel "$1" >/dev/null
    (( $(calls) > before )) && w+=F || w+=-
    told && w+=t || w+=-
    asked && w+=P || w+=-
    echo "$w"
}

echo "-- hyprnux-login: six cycles « finger refused + \"Password:\" cancelled », then the finger is no longer asked --"
reset_all; fp maxtries
trace=""
for _ in 1 2 3 4 5 6; do trace+="$(cycle "$LS") "; done
echo "     six cycles: $trace"
assert_eq "$trace" "F-P F-P F-P F-P FtP -tP " \
    "five refusals, each then \"Password:\"; the fifth says why; the sixth goes to \"Password:\" at once, the finger not asked"
then=$(cycle "$LS"); echo "     then: $then"
assert_eq "$then" "-tP" "after the six cycles: the finger is not offered, \"Password:\" at once"
assert_eq "$(calls) $(finger_count) $(password_count)" "5 5 0" \
    "the finger asked five times; five in its own count; nothing in the password's (seven questions left unanswered)"
echo "-- the same six cycles with greetd's cancel (PAM_CONV_ERR at \"Password:\") --"
reset_all; fp maxtries
codes=""; asks=""
for _ in 1 2 3 4 5 6; do before=$(calls); codes+="$(lock_run "$LS")|"; asks+="$(( $(calls) - before ))"; done
echo "     codes: $codes finger asked per cycle: $asks"
assert_eq "$asks" "111110" "the finger asked in the first five cycles, not in the sixth"
assert_true "[[ '$codes' =~ ^(auth (19|20)\\|){6}\$ ]]" "each cycle ends at the question: PAM_CONV_ERR or PAM_AUTHTOK_ERR, never a success"
assert_eq "$(finger_count) $(password_count)" "5 0" "five in the finger's own count, nothing in the password's"

echo "-- hyprnux-login: five refused fingers, then the password at once, with a line that says why --"
reset_all; fp maxtries
n_told=0; n_asked=0
for _ in 1 2 3 4; do
    run_cancel "$LS" >/dev/null
    told && n_told=$((n_told + 1)); asked && n_asked=$((n_asked + 1))
done
assert_eq "$(calls)" "4" "four tries: the finger asked four times"
assert_eq "$n_asked $n_told" "4 0" "each refusal goes on to the password; no line before the fifth"
assert_eq "$(finger_count)" "4" "four refused fingers: four in the finger's own count"
run_cancel "$LS" >/dev/null
assert_eq "$(calls)" "5" "the fifth try asks the finger"
assert_true "told" "the fifth refusal: the stack says \"$TOO_MANY\" in the same conversation"
assert_true "asked" "then asks the password"
assert_false "loud" "never pam_faillock's own words (silent): the greeter would take them for a locked account"
assert_eq "$(finger_count)" "5" "five refusals counted"
assert_eq "$(password_count)" "0" "the password's count: nothing (five refused fingers, five questions left unanswered)"
run_cancel "$LS" >/dev/null
assert_eq "$(calls)" "5" "the sixth try: the finger is not asked"
assert_true "told && asked" "the line, then the password at once"
assert_false "loud" "still not pam_faillock's own words"
assert_eq "$(finger_count)" "5" "a try that never asks the finger counts nothing"
rc=$(run "$LS" triespw-wrong)
assert_true "[[ '$rc' != 0 ]] && asked" "during the hold, a wrong password is refused (exit $rc)"
assert_eq "$(calls) $(password_count) $(finger_count)" "5 1 5" "the finger not asked; the wrong password counted once, by the password's count only"
assert_eq "$(run "$LS" triespw-right)" "0" "during the hold, the right password signs in"
assert_eq "$(finger_count) $(password_count)" "0 0" "and clears both counts (the finger's though it held: deny=0 on its line)"
run_cancel "$LS" >/dev/null
assert_eq "$(calls)" "6" "after that sign-in the finger is asked again"
assert_false "told" "with no line"

echo "-- refused fingers followed by wrong passwords: each count counts its own --"
reset_all; fp maxtries
for _ in 1 2; do run "$LS" triespw-wrong >/dev/null; done
assert_eq "$(finger_count) $(password_count)" "2 2" "two refused fingers and two wrong passwords: two in each count, never four in one"

echo "-- what is not a refused finger is never counted --"
for word in unavail unknown err; do
    reset_all; fp "$word"
    n_told=0
    for _ in 1 2 3 4 5 6; do run_cancel "$LS" >/dev/null; told && n_told=$((n_told + 1)); done
    assert_eq "$(calls) $(finger_count) $n_told" "6 0 0" "pam_fprintd's stand-in says $word six times: asked six times, nothing counted, no line"
done
reset_all
for _ in 1 2 3 4 5 6; do run_cancel "$LS_NOMOD" >/dev/null; done
assert_eq "$(finger_count) $(password_count)" "0 0" "pam_fprintd missing, six tries: nothing counted"
assert_eq "$(run "$LS_NOMOD" triespw-right)" "0" "pam_fprintd missing: the right password signs in (su runs pam_setcred after pam_authenticate)"
# Why a pam_permit line jumps past the count rather than pam_fprintd's own failure codes: pam_setcred replays the
# jumps with each module's code from pam_authenticate, and a missing module's code (PAM_MODULE_UNKNOWN) becomes its
# result. Control: the same copy with pam_fprintd's other codes jumping straight to the key's line.
CTL=$(mktemp); stand_in "$LOGIN" "$CTL" -e "s#$FAKE name=finger#pam_hyprnux_no_such_module.so#" -e 's/maxtries=1 default=ignore/maxtries=1 default=4/'
rc=$(run "$CTL" triespw-right)
sed 's/^/     control su: /' "$OUT"
assert_true "[[ '$rc' != 0 ]]" "control, a jump on pam_fprintd's other codes: with the module missing the right password fails (exit $rc)"
assert_eq "$(password_count)" "0" "control: in pam_setcred, not as a wrong password"
rm -f "$CTL"
reset_all; fp maxtries; printf '%s\n' "$U" > "$SKIP"
for _ in 1 2 3 4 5 6; do run_cancel "$LS" >/dev/null; done
assert_eq "$(calls) $(finger_count)" "0 0" "the password chosen (the skip flag names the account): the finger is never asked nor counted"
: > "$SKIP"

echo "-- a success clears the finger's count --"
reset_all; fp maxtries
for _ in 1 2 3; do run_cancel "$LS" >/dev/null; done
assert_eq "$(finger_count)" "3" "three refused fingers"
fp success
assert_eq "$(run "$LS" '')" "0" "a match signs in"
assert_eq "$(finger_count)" "0" "and clears the finger's count"
fp maxtries
for _ in 1 2 3; do run_cancel "$LS" >/dev/null; done
assert_eq "$(run "$LS" triespw-right)" "0" "three refused fingers, then the right password: signed in"
assert_eq "$(finger_count)" "0" "the password clears the finger's count too"

echo "-- the hold has no end of its own (unlock_time=0): an hour later the finger still rests; the password reopens it --"
# The count's records are moved an hour back (faillock_backdate): past the 60 s hold shipped before and past
# fail_interval's 15 minutes, with no sleep. The face and the key reopen it too: test_pam_face_tries.sh.
reset_all; fp maxtries
for _ in 1 2 3 4 5 6; do run_cancel "$LS" >/dev/null; done
assert_eq "$(calls)" "5" "five refusals hold the finger"
faillock_backdate "$FD/$U" 3600; age=$(faillock_age "$FD" "$U")
assert_true "(( ${age:-0} >= 3500 ))" "the finger's records are an hour old now (${age:-none} s)"
run_cancel "$LS" >/dev/null
assert_eq "$(calls) $(finger_count)" "5 5" "an hour later the finger is still not asked"
assert_true "told && asked" "the line is still said, then \"Password:\""
assert_eq "$(run "$LS" triespw-right) $(finger_count)" "0 0" "the right password signs in and reopens it"
run_cancel "$LS" >/dev/null
assert_eq "$(calls)" "6" "then the finger is asked again"
assert_false "told" "with no line"

echo "-- the machine's faillock.conf changes nothing on the finger's lines (conf=/dev/null) --"
# Read, these would end the hold at once (fail_interval: the runs are seconds apart), take this account out of it
# (admin_group, handled as root, never held) and hold at the first refusal (deny = 1).
printf 'deny = 1\nfail_interval = 1\nunlock_time = 0\nadmin_group = %s\n' "$G" >> "$FC"
reset_all; fp maxtries
for _ in 1 2 3 4 5 6; do run_cancel "$LS" >/dev/null; done
assert_eq "$(calls)" "5" "with that faillock.conf: held at the fifth refusal, as shipped"
reset_all
for _ in 1 2 3 4 5 6; do run_cancel "$LS_CONF" >/dev/null; done
assert_eq "$(calls)" "6" "control, the same lines without conf=/dev/null: the file applies, the finger is never held"
restore_fc
assert_true "cmp -s '$FC_SAVED' '$FC'" "faillock.conf is the file it was, byte for byte"

echo "-- an account the password's count holds is refused before the finger --"
reset_all; fp maxtries
for _ in 1 2 3; do run "$LS" triespw-wrong >/dev/null; done
assert_eq "$(password_count)" "3" "three wrong passwords: the account is locked (deny 3 in this container)"
fp success; before=$(calls)
rc=$(run "$LS" triespw-right)
assert_true "[[ '$rc' != 0 ]]" "locked: refused, even with a match and the right password (exit $rc)"
assert_eq "$(calls)" "$before" "the finger is not asked"

echo "-- hyprnux-lock-fingerprint: five refused fingers, then the stack ends at once until a success --"
reset_all; fp maxtries
codes=""
for _ in 1 2 3 4 5; do codes+="$(lock_run "$FS")|"; done
assert_eq "$codes" "auth 11|auth 11|auth 11|auth 11|auth 11|" \
    "five refusals, each PAM_MAXTRIES as before (the lock's own cap counts it a refusal)"
assert_eq "$(finger_count) $(password_count)" "5 0" "five in the finger's count, none in the password's"
assert_eq "$(lock_run "$FS")" "auth 7" "the sixth: PAM_AUTH_ERR at once with no word (the lock takes it for an end without listening: no count, no loop)"
assert_eq "$(calls)" "5" "the finger is not asked"
assert_eq "$(run "$LK" triespw-right)" "0" "during the hold the password unlocks (hyprnux-lock)"
assert_eq "$(finger_count)" "0" "and clears the finger's count"
fp success
assert_eq "$(lock_run "$FS")" "auth 0" "then a match unlocks"

echo "-- hyprnux-lock-fingerprint: what is not a refused finger is never counted --"
for pair in unavail:9 unknown:10 err:7; do
    reset_all; fp "${pair%%:*}"
    codes=""
    for _ in 1 2 3 4 5 6; do codes+="$(lock_run "$FS")|"; done
    want=""; for _ in 1 2 3 4 5 6; do want+="auth ${pair##*:}|"; done
    assert_eq "$codes" "$want" "the stand-in says ${pair%%:*}: the module's own code each time (Quickshell: an error or a failure, never MaxTries)"
    assert_eq "$(calls) $(finger_count)" "6 0" "${pair%%:*}: asked six times, nothing counted"
done
reset_all
for _ in 1 2 3 4 5 6; do rc=$(lock_run "$FS_NOMOD"); done
assert_true "[[ '$rc' != 'auth 0' ]]" "pam_fprintd missing: refused ($rc)"
assert_eq "$(finger_count)" "0" "and nothing counted"

echo "-- hyprnux-lock-fingerprint: a match clears the count; the hold has no end of its own; the password's count comes first --"
reset_all; fp maxtries
for _ in 1 2 3; do lock_run "$FS" >/dev/null; done
fp success
assert_eq "$(lock_run "$FS") $(finger_count)" "auth 0 0" "three refusals, then a match: unlocked, the count cleared"
reset_all; fp maxtries
for _ in 1 2 3 4 5; do lock_run "$FS" >/dev/null; done
faillock_backdate "$FD/$U" 3600
assert_eq "$(lock_run "$FS") $(calls) $(finger_count)" "auth 7 5 5" "an hour later the lock's finger still rests: PAM_AUTH_ERR at once, not asked"
assert_eq "$(run "$LK" triespw-right) $(finger_count)" "0 0" "the password unlocks (hyprnux-lock) and reopens it"
assert_eq "$(lock_run "$FS") $(calls)" "auth 11 6" "then the finger is asked again"
reset_all; fp maxtries
for _ in 1 2 3; do run "$LK" triespw-wrong >/dev/null; done
fp success; before=$(calls)
rc=$(lock_run "$FS")
assert_true "[[ '$rc' != 'auth 0' ]]" "the password's count holds the account: a match is refused ($rc)"
assert_eq "$(calls)" "$before" "before the finger is asked"

echo "-- hyprnux-lock-fingerprint as the account (the lock is not root) --"
reset_all; fp maxtries; rm -f "$FD/$U"
assert_eq "$(stat -c '%a %U:%G' "$FD")" "755 root:root" "the folder is root's, 0755"
assert_eq "$(lock_run "$FS" as_user)" "auth 11" "a refusal with no file yet: PAM_MAXTRIES"
assert_file_absent "$FD/$U" "the account cannot make its file in root's folder: that refusal is not counted"
lock_run "$FS" >/dev/null
assert_eq "$(stat -c '%a %U:%G' "$FD/$U")" "660 $U:root" "the first count written as root makes the file the account's own (pam_faillock), as in /run/faillock"
for _ in 1 2 3 4; do lock_run "$FS" as_user >/dev/null; done
assert_eq "$(finger_count)" "5" "then the account's own refusals count"
assert_eq "$(lock_run "$FS" as_user)" "auth 7" "and the hold applies to it"
reset_all; fp maxtries
for _ in 1 2; do lock_run "$FS" as_user >/dev/null; done
fp success
assert_eq "$(lock_run "$FS" as_user) $(finger_count)" "auth 0 0" "the account's own match clears its count"

rm -f "$LS" "$LS_NOMOD" "$LS_CONF" "$FS" "$FS_NOMOD" "$LK" "$OUT"
reset_all
restore_su
assert_true "cmp -s '$SU_SAVED' /etc/pam.d/su" "/etc/pam.d/su is the file it was, byte for byte"
assert_eq "$(stat -c '%a %U:%G' /etc/pam.d/su)" "$SU_MODE" "/etc/pam.d/su keeps its mode and owner"
rm -f "$SU_SAVED" "$FC_SAVED"

summary

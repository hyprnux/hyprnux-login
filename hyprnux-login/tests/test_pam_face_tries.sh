#!/bin/bash
# The face's own failure count, its auth lines run for real: a second pam_faillock with its own folder
# (/var/lib/hyprnux-login/face-faillock) and its settings on the line (conf=/dev/null deny=5 unlock_time=0 silent), in
# hyprnux-login and hyprnux-lock-face; any success clears it (hyprnux-lock's password and hyprnux-lock-key's key too,
# pam_u2f replaced by the stand-in name=key). The finger keeps its own (test_pam_finger_tries.sh): one count per
# factor, but a match of either, or a key, clears both, at the login and at the lock.
# pam_gaze is replaced by tests/pam/fake_factor.so name=face, which gives what pam_gaze gives (hyprnux-gaze bb56b3c,
# measured with `local` as root against a stand-in gazed): PAM_AUTH_ERR (7) for a face not recognised;
# PAM_AUTHINFO_UNAVAIL (9) for no face, too dark, the camera unused, its own timeout, no gazed or a gazed error;
# PAM_IGNORE with no face enrolled; PAM_SUCCESS for a match. PAM_USER_UNKNOWN, PAM_MAXTRIES and a missing module are
# run too. Each call is written to /run/hyprnux-pam-test/calls: a try that never asks the face shows there.
# Drivers: the login's lines through su as root (/etc/pam.d/su swapped, put back after each run and from a trap,
# compared byte for byte at the end) and through confdir_start, whose conversation answers "Password:" with
# PAM_CONV_ERR as greetd does on a cancel; the lock's through confdir_start, as root and as the account (runuser).
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

LOGIN=/usr/lib/pam.d/hyprnux-login
FL=/usr/lib/pam.d/hyprnux-lock-face
LOCK=/usr/lib/pam.d/hyprnux-lock
VD=/var/lib/hyprnux-login/face-faillock
FD=/var/lib/hyprnux-login/finger-faillock
USERS=/run/hyprnux-login/face-users
FUSERS=/run/hyprnux-login/finger-users
SKIP_DIR=/run/hyprnux-login/greeter
SKIP=$SKIP_DIR/finger-skip
T=/run/hyprnux-pam-test
FAKE=/usr/lib/hyprnux-pam-test/fake_factor.so
START=/usr/lib/hyprnux-pam-test/confdir_start
CONFDIR=/run/face-tries-confdir
OUT=/run/face-tries.out
TOO_MANY='Too many face tries. Use your password.'
FINGER_TOO_MANY='Too many fingerprint tries. Use your password.'
lines() { grep -vE '^[[:space:]]*(#|$)' "$1"; }
auth_of() { lines "$1" | grep -E '^-?auth[[:space:]]'; }

U=pamfaceuser
G=pamfacegroup
SU_SAVED=$(mktemp); cp -p /etc/pam.d/su "$SU_SAVED"; SU_MODE=$(stat -c '%a %U:%G' /etc/pam.d/su)
FC=/etc/security/faillock.conf
FC_SAVED=$(mktemp); cp -p "$FC" "$FC_SAVED"
restore_su() { [[ -s $SU_SAVED ]] && cp -p "$SU_SAVED" /etc/pam.d/su; }
restore_fc() { [[ -s $FC_SAVED ]] && cp -p "$FC_SAVED" "$FC"; }
drop_user() { userdel -r "$U" >/dev/null 2>&1 || true; groupdel "$G" >/dev/null 2>&1 || true; faillock --user "$U" --reset >/dev/null 2>&1 || true; rm -f "$VD/$U" "$FD/$U"; }
trap 'restore_su; restore_fc; rm -f "$USERS" "$FUSERS" "$SKIP" "$OUT"; rm -rf "$CONFDIR"; drop_user' EXIT
trap 'exit 130' INT TERM HUP

for f in "$LOGIN" "$FL" "$LOCK" "$FAKE" "$START"; do assert_file_exists "$f" "$f installed"; done
groupadd "$G" 2>/dev/null || true
useradd -m -s /bin/bash -G "$G" "$U" 2>/dev/null || true
echo "$U:facepw-right" | chpasswd
grep -q '^/bin/bash$' /etc/shells || echo /bin/bash >> /etc/shells
install -d -m 0755 /run/faillock
install -d -m 0755 -o root -g root /run/hyprnux-login "$VD" "$FD"
install -d -m 0755 "$T"
GREETER=root; id hyprnux-greeter >/dev/null 2>&1 && GREETER=hyprnux-greeter
# lists_up: the lists the login's lines read in /run/hyprnux-login (the face for this account only), made again after
# a simulated reboot empties /run.
lists_up() {
    install -d -m 0700 -o "$GREETER" -g "$GREETER" "$SKIP_DIR"
    printf '%s\n' "$U" > "$USERS"; chown root:root "$USERS"; chmod 0644 "$USERS"
    : > "$FUSERS"; chown root:root "$FUSERS"; chmod 0644 "$FUSERS"
    : > "$SKIP"; chown "$GREETER:$GREETER" "$SKIP"; chmod 0644 "$SKIP"
}
lists_up

# stand_in SOURCE OUT [SED ARGS]: SOURCE's auth lines, pam_gaze and pam_fprintd replaced by the stand-in (their control
# fields and arguments kept: the stand-in reads name= only), then pam_permit for account and session.
stand_in() {
    local src=$1 out=$2; shift 2
    {
        echo '#%PAM-1.0'
        auth_of "$src" | sed -e "s#pam_gaze\\.so#$FAKE name=face#" -e "s#pam_fprintd\\.so#$FAKE name=finger#" "$@"
        echo 'account required pam_permit.so'
        echo 'session required pam_permit.so'
    } > "$out"
}
face() { printf '%s\n' "$1" > "$T/face.rc"; chmod 0644 "$T/face.rc"; }      # what the face's stand-in answers
finger() { printf '%s\n' "$1" > "$T/finger.rc"; chmod 0644 "$T/finger.rc"; }
key() { printf '%s\n' "$1" > "$T/key.rc"; chmod 0644 "$T/key.rc"; }
calls() { local n; n=$(grep -cx "face $U" "$T/calls" 2>/dev/null); echo "${n:-0}"; }
finger_calls() { local n; n=$(grep -cx "finger $U" "$T/calls" 2>/dev/null); echo "${n:-0}"; }
face_count() { faillock --dir "$VD" --user "$U" 2>/dev/null | grep -cE '[[:space:]]V$'; }
finger_count() { faillock --dir "$FD" --user "$U" 2>/dev/null | grep -cE '[[:space:]]V$'; }
password_count() { faillock --user "$U" 2>/dev/null | grep -cE '[[:space:]]V$'; }
reset_all() { faillock --user "$U" --reset; faillock --dir "$VD" --user "$U" --reset; faillock --dir "$FD" --user "$U" --reset; rm -f "$T/calls"; }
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
# run_cancel STACK: "Password:" left unanswered (su reads /dev/null: no password, PAM_AUTHTOK_ERR). Bounded.
run_cancel() {
    local rc
    cp "$1" /etc/pam.d/su
    timeout -k 2 30 su -s /bin/true "$U" </dev/null >"$OUT" 2>&1; rc=$?
    restore_su
    echo "$rc"
}
# start STACK [as_user] -> "auth <code>": STACK started from its own folder by confdir_start, whose conversation
# answers every question with PAM_CONV_ERR (greetd's answer when the greeter cancels; the lock's stacks ask none)
start() {
    install -d -m 0755 "$CONFDIR"; cp "$1" "$CONFDIR/t-face"; chmod 0644 "$CONFDIR/t-face"
    if [[ ${2:-} == as_user ]]; then
        runuser -u "$U" -- timeout -k 2 30 "$START" "$CONFDIR" t-face "$U" auth 2>&1 | grep '^auth '
    else
        timeout -k 2 30 "$START" "$CONFDIR" t-face "$U" auth 2>&1 | grep '^auth '
    fi
}
# cycle STACK: one « face + "Password:" cancelled » through su; prints its trace word: F (the face asked) or -, then
# t (the stack's « too many » line) or -, then P ("Password:" asked) or -.
cycle() {
    local before w=""
    before=$(calls)
    run_cancel "$1" >/dev/null
    (( $(calls) > before )) && w+=F || w+=-
    told && w+=t || w+=-
    asked && w+=P || w+=-
    echo "$w"
}

LS=$(mktemp); stand_in "$LOGIN" "$LS"
LS_NOMOD=$(mktemp); stand_in "$LOGIN" "$LS_NOMOD" -e "s#$FAKE name=face#pam_hyprnux_no_such_module.so#"
LS_CONF=$(mktemp); stand_in "$LOGIN" "$LS_CONF" -e 's# conf=/dev/null##g'
VS=$(mktemp); stand_in "$FL" "$VS"
VS_NOMOD=$(mktemp); stand_in "$FL" "$VS_NOMOD" -e "s#$FAKE name=face#pam_hyprnux_no_such_module.so#"
LK=$(mktemp); { echo '#%PAM-1.0'; auth_of "$LOCK"; echo 'account required pam_permit.so'; echo 'session required pam_permit.so'; } > "$LK"
assert_eq "$(grep -c "$FAKE name=face" "$LS") $(grep -c "$FAKE name=face" "$VS")" "1 1" "each stand-in copy has the stand-in in pam_gaze's place"
assert_eq "$(grep -c pam_gaze "$LS" "$VS" | cut -d: -f2 | tr '\n' ' ')" "0 0 " "and no pam_gaze left"

echo "-- hyprnux-login: six cycles « face not recognised + \"Password:\" cancelled », then the face is no longer asked --"
# Each trace word: F the face asked (- not), t the stack's line « $TOO_MANY », P "Password:" asked.
reset_all; face err
trace=""
for _ in 1 2 3 4 5 6; do trace+="$(cycle "$LS") "; done
echo "     six cycles: $trace"
assert_eq "$trace" "F-P F-P F-P F-P FtP -tP " \
    "five refusals, each then \"Password:\"; the fifth says why; the sixth goes to \"Password:\" at once, the face not asked"
then=$(cycle "$LS"); echo "     then: $then"
assert_eq "$then" "-tP" "after the six cycles: the face is not offered, \"Password:\" at once"
assert_false "loud" "never pam_faillock's own words (silent): the greeter would take them for a locked account"
assert_eq "$(calls) $(face_count) $(password_count)" "5 5 0" \
    "the face asked five times; five in the face's own count; nothing in the password's (seven questions left unanswered)"

echo "-- the same six cycles with greetd's cancel (PAM_CONV_ERR at \"Password:\") --"
reset_all; face err
codes=""; asks=""
for _ in 1 2 3 4 5 6; do before=$(calls); codes+="$(start "$LS")|"; asks+="$(( $(calls) - before ))"; done
echo "     codes: $codes face asked per cycle: $asks"
assert_eq "$asks" "111110" "the face asked in the first five cycles, not in the sixth"
assert_true "[[ '$codes' =~ ^(auth (19|20)\\|){6}\$ ]]" "each cycle ends at the question: PAM_CONV_ERR or PAM_AUTHTOK_ERR, never a success"
assert_eq "$(face_count) $(password_count)" "5 0" "five in the face's own count, nothing in the password's"

echo "-- hyprnux-login: during the hold, the password as usual --"
rc=$(run "$LS" facepw-wrong)
assert_true "[[ '$rc' != 0 ]] && asked && told" "a wrong password is refused (exit $rc), after the line"
assert_eq "$(calls) $(password_count) $(face_count)" "5 1 5" "the face not asked; the wrong password counted once, by the password's count only"
assert_eq "$(run "$LS" facepw-right)" "0" "the right password signs in"
assert_eq "$(face_count) $(password_count)" "0 0" "and clears both counts (the face's though it held: deny=0 on its line)"
assert_eq "$(cycle "$LS")" "F-P" "after that sign-in the face is asked again, with no line"

echo "-- refused faces followed by wrong passwords: each count counts its own --"
reset_all; face err
for _ in 1 2; do run "$LS" facepw-wrong >/dev/null; done
assert_eq "$(face_count) $(password_count)" "2 2" "two refused faces and two wrong passwords: two in each count, never four in one"
reset_all; face err
assert_eq "$(run "$LS" facepw-right)" "0" "a refused face, then the right password: signed in (su runs pam_setcred, which replays the face's jump)"

echo "-- what is not a refused face is never counted --"
for word in unavail ignore unknown maxtries; do
    reset_all; face "$word"
    trace=""
    for _ in 1 2 3 4 5 6; do trace+="$(cycle "$LS") "; done
    assert_eq "$trace $(face_count)" "F-P F-P F-P F-P F-P F-P  0" "the stand-in says $word six times: asked six times, nothing counted, no line"
done
reset_all
for _ in 1 2 3 4 5 6; do run_cancel "$LS_NOMOD" >/dev/null; done
assert_eq "$(face_count) $(password_count)" "0 0" "pam_gaze missing, six tries: nothing counted"
assert_eq "$(run "$LS_NOMOD" facepw-right)" "0" "pam_gaze missing: the right password signs in (su runs pam_setcred after pam_authenticate)"

echo "-- a success clears the face's count --"
reset_all; face err
for _ in 1 2 3; do run_cancel "$LS" >/dev/null; done
assert_eq "$(face_count)" "3" "three refused faces"
face success
assert_eq "$(run "$LS" '')" "0" "a match signs in"
assert_eq "$(face_count)" "0" "and clears the face's count"
face err
for _ in 1 2 3; do run_cancel "$LS" >/dev/null; done
assert_eq "$(run "$LS" facepw-right) $(face_count)" "0 0" "three refused faces, then the right password: signed in, the count cleared"

echo "-- one count per factor: a held face never holds the finger, nor the other way round --"
printf '%s\n' "$U" > "$FUSERS"
reset_all; face err; finger unavail
trace=""
for _ in 1 2 3 4 5 6; do trace+="$(cycle "$LS") "; done
assert_eq "$trace" "F-P F-P F-P F-P FtP -tP " "five refused faces hold the face"
assert_eq "$(finger_calls) $(finger_count)" "6 0" "the finger is asked at every cycle all the same, and counts nothing"
finger success
assert_eq "$(run "$LS" '') $(face_count) $(finger_count)" "0 0 0" "a finger that matches during the face's hold signs in, and clears the face's count"
reset_all; face unavail; finger maxtries
for _ in 1 2 3 4; do run_cancel "$LS" >/dev/null; done
face success
assert_eq "$(finger_count) $(run "$LS" '') $(finger_count)" "4 0 0" "four refused fingers, then a face that matches: signed in, the finger's count cleared"
reset_all; face unavail; finger maxtries
for _ in 1 2 3 4 5 6; do run_cancel "$LS" >/dev/null; done
assert_eq "$(calls) $(face_count) $(finger_calls) $(finger_count)" "6 0 5 5" "five refused fingers hold the finger, never the face"
assert_true "grep -qxF '$FINGER_TOO_MANY' '$OUT' && ! told" "the line then is the finger's, not the face's"
reset_all; face err; finger maxtries
for _ in 1 2 3 4 5; do run_cancel "$LS" >/dev/null; done
assert_eq "$(face_count) $(finger_count)" "5 5" "a face and a finger refused at each cycle: five in each count"
assert_true "told && grep -qxF '$FINGER_TOO_MANY' '$OUT' && asked" "the fifth says both lines, then asks the password"
: > "$FUSERS"

echo "-- the hold has no end of its own (unlock_time=0): an hour later the face still rests; only a success reopens it --"
# The count's records are moved an hour back (faillock_backdate): past the 60 s hold shipped before and past
# fail_interval's 15 minutes, with no sleep.
reset_all; face err
trace=""
for _ in 1 2 3 4 5 6; do trace+="$(cycle "$LS") "; done
assert_eq "$trace" "F-P F-P F-P F-P FtP -tP " "five refusals hold the face"
faillock_backdate "$VD/$U" 3600; age=$(faillock_age "$VD" "$U")
assert_true "(( ${age:-0} >= 3500 ))" "the face's records are an hour old now (${age:-none} s)"
assert_eq "$(cycle "$LS") $(face_count)" "-tP 5" "an hour later the face is still not asked, the line still said"
assert_eq "$(run "$LS" facepw-right) $(face_count)" "0 0" "the right password signs in and reopens it"
assert_eq "$(cycle "$LS")" "F-P" "then the face is asked again, with no line"
printf '%s\n' "$U" > "$FUSERS"
reset_all; face err; finger unavail
for _ in 1 2 3 4 5; do run_cancel "$LS" >/dev/null; done
faillock_backdate "$VD/$U" 3600
finger success
assert_eq "$(face_count) $(run "$LS" '') $(face_count)" "5 0 0" "the face held an hour, then a finger that matches: signed in, the face reopened"
reset_all; face unavail; finger maxtries
for _ in 1 2 3 4 5; do run_cancel "$LS" >/dev/null; done
faillock_backdate "$FD/$U" 3600
before=$(finger_calls); run_cancel "$LS" >/dev/null
assert_eq "$(( $(finger_calls) - before )) $(finger_count)" "0 5" "five refused fingers an hour back: the finger still rests"
face success
assert_eq "$(run "$LS" '') $(finger_count)" "0 0" "then a face that matches signs in and reopens the finger"
: > "$FUSERS"

echo "-- a reboot keeps the face's count (/var/lib): /run emptied, tmpfiles run again, the face still held --"
reset_all; face err
for _ in 1 2 3 4 5; do run_cancel "$LS" >/dev/null; done
rm -rf /run/hyprnux-login /run/faillock
systemd-tmpfiles --create /usr/lib/tmpfiles.d/hyprnux-login.conf
install -d -m 0755 /run/faillock
lists_up
assert_file_exists "$VD/$U" "the account's file in $VD is still there"
assert_eq "$(face_count) $(cycle "$LS")" "5 -tP" "the face is still held after the reboot: not asked, the line said"
assert_eq "$(run "$LS" facepw-right) $(face_count) $(cycle "$LS")" "0 0 F-P" "the password signs in and reopens it: the face is asked again"

echo "-- the machine's faillock.conf changes nothing on the face's lines (conf=/dev/null) --"
printf 'deny = 1\nfail_interval = 1\nunlock_time = 0\nadmin_group = %s\n' "$G" >> "$FC"
reset_all; face err
for _ in 1 2 3 4 5 6; do run_cancel "$LS" >/dev/null; done
assert_eq "$(calls)" "5" "with that faillock.conf: held at the fifth refusal, as shipped"
reset_all
for _ in 1 2 3 4 5 6; do run_cancel "$LS_CONF" >/dev/null; done
assert_eq "$(calls)" "6" "control, the same lines without conf=/dev/null: the file applies, the face is never held"
restore_fc
assert_true "cmp -s '$FC_SAVED' '$FC'" "faillock.conf is the file it was, byte for byte"

echo "-- an account the password's count holds is refused before the face --"
reset_all; face err
for _ in 1 2 3; do run "$LS" facepw-wrong >/dev/null; done
assert_eq "$(password_count)" "3" "three wrong passwords: the account is locked (deny 3 in this container)"
face success; before=$(calls)
rc=$(run "$LS" facepw-right)
assert_true "[[ '$rc' != 0 ]]" "locked: refused, even with a match and the right password (exit $rc)"
assert_eq "$(calls)" "$before" "the face is not asked"

echo "-- hyprnux-lock-face: five refused faces, then the stack ends at once until a success --"
reset_all; face err
codes=""
for _ in 1 2 3 4 5; do codes+="$(start "$VS")|"; done
assert_eq "$codes" "auth 7|auth 7|auth 7|auth 7|auth 7|" "five refusals, each PAM_AUTH_ERR as before (the lock's own cap counts it a refusal)"
assert_eq "$(face_count) $(password_count)" "5 0" "five in the face's count, none in the password's"
assert_eq "$(start "$VS")" "auth 7" "the sixth: PAM_AUTH_ERR at once with no word (the lock takes it for a try that never looked: no count, no loop)"
assert_eq "$(calls)" "5" "the face is not asked"
assert_eq "$(run "$LK" facepw-right)" "0" "during the hold the password unlocks (hyprnux-lock)"
assert_eq "$(face_count)" "0" "and clears the face's count"
face success
assert_eq "$(start "$VS")" "auth 0" "then a match unlocks"

echo "-- hyprnux-lock-face: what is not a refused face is never counted --"
for pair in unavail:9 ignore:6 unknown:10 maxtries:11; do
    reset_all; face "${pair%%:*}"
    codes=""
    for _ in 1 2 3 4 5 6; do codes+="$(start "$VS")|"; done
    want=""; for _ in 1 2 3 4 5 6; do want+="auth ${pair##*:}|"; done
    assert_eq "$codes" "$want" "the stand-in says ${pair%%:*}: the same code each time (Quickshell: an error, never Failed)"
    assert_eq "$(calls) $(face_count)" "6 0" "${pair%%:*}: asked six times, nothing counted"
done
reset_all
for _ in 1 2 3 4 5 6; do rc=$(start "$VS_NOMOD"); done
assert_true "[[ '$rc' != 'auth 0' ]]" "pam_gaze missing: refused ($rc)"
assert_eq "$(face_count)" "0" "and nothing counted"

echo "-- hyprnux-lock-face: a match clears the count; the hold has no end of its own; the password's count comes first --"
reset_all; face err
for _ in 1 2 3; do start "$VS" >/dev/null; done
face success
assert_eq "$(start "$VS") $(face_count)" "auth 0 0" "three refusals, then a match: unlocked, the count cleared"
reset_all; face err
for _ in 1 2 3 4 5; do start "$VS" >/dev/null; done
faillock_backdate "$VD/$U" 3600
assert_eq "$(start "$VS") $(calls) $(face_count)" "auth 7 5 5" "an hour later the lock's face still rests: PAM_AUTH_ERR at once, not asked"
reset_all; face err
for _ in 1 2 3; do run "$LK" facepw-wrong >/dev/null; done
face success; before=$(calls)
rc=$(start "$VS")
assert_true "[[ '$rc' != 'auth 0' ]]" "the password's count holds the account: a match is refused ($rc)"
assert_eq "$(calls)" "$before" "before the face is asked"

echo "-- hyprnux-lock-face as the account (the lock is not root) --"
reset_all; face err; rm -f "$VD/$U"
# A refusal and the hold give the lock the same code: the stand-in's calls tell them apart, so the account writes them too.
: > "$T/calls"; chmod 0666 "$T/calls"
assert_eq "$(stat -c '%a %U:%G' "$VD")" "755 root:root" "the folder is root's, 0755"
assert_eq "$(start "$VS" as_user)" "auth 7" "a refusal with no file yet: PAM_AUTH_ERR"
assert_file_absent "$VD/$U" "the account cannot make its file in root's folder: that refusal is not counted"
start "$VS" >/dev/null
assert_eq "$(stat -c '%a %U:%G' "$VD/$U")" "660 $U:root" "the first count written as root makes the file the account's own (pam_faillock)"
for _ in 1 2 3 4; do start "$VS" as_user >/dev/null; done
assert_eq "$(face_count) $(calls)" "5 6" "then the account's own refusals count (six asked, the first not counted)"
assert_eq "$(start "$VS" as_user) $(calls)" "auth 7 6" "and the hold applies to it: the face not asked"
reset_all; face err
for _ in 1 2; do start "$VS" as_user >/dev/null; done
face success
assert_eq "$(start "$VS" as_user) $(face_count)" "auth 0 0" "the account's own match clears its count"

echo "-- the login makes both factors' files as root, at the first sign-in already (authsucc deny=0) --"
reset_all; rm -f "$VD/$U" "$FD/$U"; face unavail; finger unavail; printf '%s\n' "$U" > "$FUSERS"
assert_eq "$(run "$LS" facepw-right)" "0" "the password signs in, no face or finger refused"
assert_eq "$(stat -c '%a %U:%G %s' "$VD/$U" "$FD/$U" 2>&1 | tr '\n' ' ')" "660 $U:root 0 660 $U:root 0 " \
    "the face's and the finger's files are made, empty, 0660, the account's (pam_faillock fchowns them)"

echo "-- the lock: a match of either factor clears both counts (a face the finger's, a finger the face's) --"
FPS=$(mktemp); stand_in /usr/lib/pam.d/hyprnux-lock-fingerprint "$FPS"
for who in root as_user; do
    as=""; [[ $who == as_user ]] && as=as_user
    reset_all; : > "$T/calls"; chmod 0666 "$T/calls"; face unavail; finger maxtries
    for _ in 1 2 3 4; do start "$FPS" $as >/dev/null; done
    assert_eq "$(finger_count) $(face_count)" "4 0" "$who: four refused fingers at the lock"
    face success
    assert_eq "$(start "$VS" $as) $(finger_count)" "auth 0 0" "$who: then a face unlocks, and clears the finger's count"
    face unavail; before=$(finger_calls)
    start "$FPS" $as >/dev/null; start "$FPS" $as >/dev/null
    assert_eq "$(( $(finger_calls) - before )) $(finger_count)" "2 2" "$who: so the next two refused fingers are asked and counted from zero, no hold"
    reset_all; : > "$T/calls"; chmod 0666 "$T/calls"; face err; finger unavail
    for _ in 1 2 3 4; do start "$VS" $as >/dev/null; done
    assert_eq "$(face_count) $(finger_count)" "4 0" "$who: four refused faces at the lock"
    finger success
    assert_eq "$(start "$FPS" $as) $(face_count)" "auth 0 0" "$who: then a finger unlocks, and clears the face's count"
done

echo "-- the lock: a key that unlocks clears both counts too; a refused key touches neither --"
# hyprnux-lock-key with pam_u2f replaced by the stand-in (name=key): every other line is the shipped one.
KS=$(mktemp); stand_in /usr/lib/pam.d/hyprnux-lock-key "$KS" -e "s#pam_u2f\\.so[[:space:]].*\$#$FAKE name=key#"
assert_eq "$(grep -c "$FAKE name=key" "$KS")" "1" "the key stack's copy has its stand-in"
for who in root as_user; do
    as=""; [[ $who == as_user ]] && as=as_user
    reset_all; : > "$T/calls"; chmod 0666 "$T/calls"; face unavail; finger maxtries; key err
    for _ in 1 2 3 4; do start "$FPS" $as >/dev/null; done
    assert_eq "$(finger_count) $(face_count)" "4 0" "$who: four refused fingers at the lock"
    key success
    assert_eq "$(start "$KS" $as) $(finger_count) $(password_count)" "auth 0 0 0" "$who: then a key unlocks, and clears the finger's count"
    reset_all; : > "$T/calls"; chmod 0666 "$T/calls"; face err; finger unavail; key err
    for _ in 1 2 3 4; do start "$VS" $as >/dev/null; done
    assert_eq "$(face_count) $(finger_count)" "4 0" "$who: four refused faces at the lock"
    key success
    assert_eq "$(start "$KS" $as) $(face_count)" "auth 0 0" "$who: then a key unlocks, and clears the face's count"
    reset_all; : > "$T/calls"; chmod 0666 "$T/calls"; face err; finger maxtries
    for _ in 1 2 3 4; do start "$FPS" $as >/dev/null; start "$VS" $as >/dev/null; done
    codes=""
    for pair in err:7 unavail:9 ignore:6; do key "${pair%%:*}"; codes+="$(start "$KS" $as)|"; done
    assert_eq "$codes" "auth 7|auth 9|auth 6|" "$who: a refused key ends the stack with its own code, as before"
    assert_eq "$(finger_count) $(face_count) $(password_count)" "4 4 0" "$who: and leaves both counts, and the password's, as they were"
done

echo "-- the lock: a factor held for an hour reopens only with a success: the password, the other factor or a key --"
hcalls() { if [[ $1 == face ]]; then calls; else finger_calls; fi; }
hcount() { if [[ $1 == face ]]; then face_count; else finger_count; fi; }
for held in face finger; do
    for how in password other key; do
        reset_all; : > "$T/calls"; chmod 0666 "$T/calls"; face unavail; finger unavail; key err
        if [[ $held == face ]]; then face err; hs=$VS; hd=$VD; os=$FPS; code=7; else finger maxtries; hs=$FPS; hd=$FD; os=$VS; code=11; fi
        for _ in 1 2 3 4 5; do start "$hs" >/dev/null; done
        faillock_backdate "$hd/$U" 3600
        n=$(hcalls $held)
        assert_eq "$(start "$hs") $(( $(hcalls $held) - n )) $(hcount $held)" "auth 7 0 5" "$held held an hour: still PAM_AUTH_ERR at once, not asked"
        case $how in
            password) got=$(run "$LK" facepw-right); want=0 ;;
            other) if [[ $held == face ]]; then finger success; else face success; fi; got=$(start "$os"); want="auth 0" ;;
            key) key success; got=$(start "$KS"); want="auth 0" ;;
        esac
        n=$(hcalls $held)
        assert_eq "$got $(hcount $held) $(start "$hs") $(( $(hcalls $held) - n ))" "$want 0 auth $code 1" \
            "$held held an hour, then the $how unlocks: its count cleared, the $held asked again"
    done
done
reset_all; : > "$T/calls"; chmod 0666 "$T/calls"; rm -f "$FD/$U"; face success
assert_eq "$(start "$VS" as_user)" "auth 0" "as the account, with no finger file yet: a face still unlocks (the finger's authsucc is ignored)"
assert_file_absent "$FD/$U" "and the account cannot make that file in root's folder"
: > "$FUSERS"

rm -f "$LS" "$LS_NOMOD" "$LS_CONF" "$VS" "$VS_NOMOD" "$LK" "$FPS" "$KS" "$OUT" "$T/key.rc"
reset_all
restore_su
assert_true "cmp -s '$SU_SAVED' /etc/pam.d/su" "/etc/pam.d/su is the file it was, byte for byte"
assert_eq "$(stat -c '%a %U:%G' /etc/pam.d/su)" "$SU_MODE" "/etc/pam.d/su keeps its mode and owner"
rm -f "$SU_SAVED" "$FC_SAVED"

summary

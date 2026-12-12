#!/bin/bash
# hyprnux-login's finger at the login, its auth lines run for real.
# A copy of the installed service's auth lines with pam_fprintd replaced by a
# stand-in: pam_permit (a match), pam_deny (no match: PAM_AUTH_ERR, which the
# finger's own count leaves alone) or a module that does not exist. A refused
# finger's own code (PAM_MAXTRIES) and the finger's own count are
# run in test_pam_finger_tries.sh; here, the password's. Everything else is the
# shipped line (the face and key blocks skip this test's accounts, which no
# list names): the finger's two pam_listfile lines read the real paths
# (/run/hyprnux-login/finger-users and /run/hyprnux-login/greeter/finger-skip),
# pam_unix checks a real password, pam_faillock counts for real.
# Driver: su as root, as in test_pam_lock.sh: it runs pam_authenticate on the
# service named su and reads the password from its standard input;
# /etc/pam.d/su is replaced for each run by the copy's auth lines plus
# pam_permit for account and session, put back after each run (also from a
# trap) and compared byte for byte at the end. "Password:" in su's output is
# the password being asked.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

LOGIN=/usr/lib/pam.d/hyprnux-login
USERS=/run/hyprnux-login/finger-users
SKIP_DIR=/run/hyprnux-login/greeter
SKIP=$SKIP_DIR/finger-skip
auth_of() { grep -vE '^[[:space:]]*(#|$)' "$1" | grep -E '^-?auth[[:space:]]'; }

assert_file_exists "$LOGIN" "hyprnux-login installed"
assert_eq "$(auth_of "$LOGIN" | grep -c 'pam_fprintd\.so')" "1" "one pam_fprintd line to replace"

SU_SAVED=$(mktemp); cp -p /etc/pam.d/su "$SU_SAVED"; SU_MODE=$(stat -c '%a %U:%G' /etc/pam.d/su)
# Every run happens in a $( ) subshell: the file is put back from the saved copy whenever this script stops.
restore_su() { [[ -s $SU_SAVED ]] && cp -p "$SU_SAVED" /etc/pam.d/su; }
U=pamfingeruser
O=pamfingerother
# Its two accounts have known passwords: they go with everything else, however the script stops
# (lib/common.sh already refuses to run anywhere but run-tests.sh's container).
drop_users() { for a in "$U" "$O"; do userdel -r "$a" >/dev/null 2>&1 || true; faillock --user "$a" --reset >/dev/null 2>&1 || true; done; }
trap 'restore_su; rm -f "$USERS" "$SKIP"; drop_users' EXIT
trap 'exit 130' INT TERM HUP

for a in "$U" "$O"; do useradd -m -s /bin/bash "$a" 2>/dev/null || true; done
echo "$U:fingerpw-right" | chpasswd
echo "$O:otherpw-right" | chpasswd
grep -q '^/bin/bash$' /etc/shells || echo /bin/bash >> /etc/shells
install -d -m 0755 /run/faillock
install -d -m 0755 -o root -g root /run/hyprnux-login
# The greeter's folder as tmpfiles makes it; the flag as the greeter writes it (its own, 0644).
GREETER=root; id hyprnux-greeter >/dev/null 2>&1 && GREETER=hyprnux-greeter
install -d -m 0700 -o "$GREETER" -g "$GREETER" "$SKIP_DIR"
OUT=/run/finger-run.out

# stand_in MODULE OUTFILE: the shipped auth lines, pam_fprintd and its arguments replaced by MODULE
stand_in() {
    {
        echo '#%PAM-1.0'
        auth_of "$LOGIN" | sed "s#pam_fprintd\\.so.*#$1#"
        echo 'account required pam_permit.so'
        echo 'session required pam_permit.so'
    } > "$2"
}
# run STACKFILE USER PASSWORD -> the exit status of the login's auth phase; what su printed is in $OUT
run() {
    local rc
    cp "$1" /etc/pam.d/su
    printf '%s\n' "$3" | su -s /bin/true "$2" >"$OUT" 2>&1; rc=$?
    restore_su
    echo "$rc"
}
# run_unanswered STACKFILE USER: as run, but "Password:" gets no answer: su reads /dev/null, which ends at
# once (no password: pam_unix gives PAM_AUTHTOK_ERR, "Authentication token manipulation error"). Bounded.
run_unanswered() {
    local rc
    cp "$1" /etc/pam.d/su
    timeout -k 2 30 su -s /bin/true "$2" </dev/null >"$OUT" 2>&1; rc=$?
    restore_su
    echo "$rc"
}
# run_conv_err STACKFILE USER -> "auth <code>": the stack started from its own folder by the test driver
# confdir_start, whose conversation answers every question with PAM_CONV_ERR, as greetd's does when the
# greeter cancels at "Password:" (the journal then says "pam_unix(...): conversation failed"). What the
# stack gives back is pam_unix's code: 19 (PAM_CONV_ERR) or 20 (PAM_AUTHTOK_ERR), the two the line ends on.
START=/usr/lib/hyprnux-pam-test/confdir_start
CONFDIR=/run/finger-confdir
run_conv_err() {
    install -d -m 0755 "$CONFDIR"; cp "$1" "$CONFDIR/t-conv"
    timeout -k 2 30 "$START" "$CONFDIR" t-conv "$2" auth 2>&1 | grep '^auth '
    rm -rf "$CONFDIR"
}
failures() { faillock --user "$1" 2>/dev/null | grep -cE '[[:space:]]V$'; }
asked() { grep -q 'Password:' "$OUT"; }
put_users() {  # put_users [NAME...]: the list as render-config writes it, root 0644, empty for nobody
    if (( $# )); then printf '%s\n' "$@" > "$USERS"; else : > "$USERS"; fi
    chown root:root "$USERS"; chmod 0644 "$USERS"
}
put_skip() {  # put_skip [NAME]: the flag as the greeter writes it, empty or one name and a newline
    if (( $# )); then printf '%s\n' "$1" > "$SKIP"; else : > "$SKIP"; fi
    chown "$GREETER:$GREETER" "$SKIP"; chmod 0644 "$SKIP"
}
reset_count() { faillock --user "$U" --reset; faillock --user "$O" --reset; }

MATCH=$(mktemp); stand_in pam_permit.so "$MATCH"
NOMATCH=$(mktemp); stand_in pam_deny.so "$NOMATCH"
NOMOD=$(mktemp); stand_in pam_hyprnux_no_such_module.so "$NOMOD"
assert_eq "$(auth_of "$MATCH" | grep -c pam_fprintd)" "0" "the copy has no pam_fprintd left"
FP_LINE=$(auth_of "$LOGIN" | grep -n 'pam_fprintd\.so' | cut -d: -f1)
assert_eq "$(auth_of "$MATCH" | sed -n "${FP_LINE}p" | tr -s ' ')" "-auth [success=9 maxtries=1 default=ignore] pam_permit.so" \
    "the stand-in keeps the finger's place and control field"

echo "-- a listed account, the flag empty: a match signs in without the password, and clears the count --"
reset_count; put_users "$O" "$U"; put_skip
run "$NOMATCH" "$U" fingerpw-wrong >/dev/null
run "$NOMATCH" "$U" fingerpw-wrong >/dev/null
assert_eq "$(failures "$U")" "2" "two wrong passwords first: counted twice"
assert_eq "$(run "$MATCH" "$U" '')" "0" "a match (pam_permit in pam_fprintd's place): signed in"
assert_false "asked" "a match: the password is never asked"
assert_eq "$(failures "$U")" "0" "a match: authsucc clears the count, as after a password"

echo "-- a listed account, the flag missing: the same --"
rm -f "$SKIP"
assert_eq "$(run "$MATCH" "$U" '')" "0" "no flag: a match signs in"
assert_false "asked" "no flag: the password is never asked"

echo "-- a refused finger: the password, in the same conversation; a wrong one counted once --"
reset_count; put_users "$U"; put_skip
rc=$(run "$NOMATCH" "$U" fingerpw-wrong)
assert_true "[[ '$rc' != 0 ]]" "no match, a wrong password: refused (exit $rc)"
assert_true "asked" "no match: the password is asked"
assert_eq "$(failures "$U")" "1" "no match and a wrong password: one failure, not two"
assert_eq "$(run "$NOMATCH" "$U" fingerpw-right)" "0" "no match, the right password: signed in"
assert_true "asked" "and it was asked"
assert_eq "$(failures "$U")" "0" "the right password clears the count"
for _ in 1 2; do rc=$(run "$NOMATCH" "$U" fingerpw-wrong); done
assert_eq "$(failures "$U")" "2" "two refused fingers, each followed by a wrong password: two failures, the passwords' only (four, or a lock at 3, if a finger counted there)"

echo "-- \"Password:\" left unanswered (the greeter listening again, Escape, another account): never counted --"
# Three times each way, six questions: above faillock's deny (3), one counted per question would lock the account.
for who in listed "not listed"; do
    reset_count; put_skip
    if [[ $who == listed ]]; then put_users "$U"; else put_users "$O"; fi
    n=0; m=0
    for _ in 1 2 3; do
        rc=$(run_unanswered "$NOMATCH" "$U")
        [[ $rc != 0 && $rc != 124 && $rc != 137 ]] && asked && grep -q 'Authentication token manipulation error' "$OUT" && n=$((n + 1))
        got=$(run_conv_err "$NOMATCH" "$U"); echo "     $who, a failed conversation: $got"
        [[ $got == "auth 19" || $got == "auth 20" ]] && m=$((m + 1))
    done
    assert_eq "$n" "3" "$who, no finger, su reading /dev/null: \"Password:\" asked three times, no password, PAM_AUTHTOK_ERR each time"
    assert_eq "$m" "3" "$who, no finger, a conversation that fails at the question: refused three times, PAM_CONV_ERR or PAM_AUTHTOK_ERR"
    assert_eq "$(failures "$U")" "0" "$who: six unanswered questions, no failure written"
    assert_eq "$(run "$NOMATCH" "$U" fingerpw-right)" "0" "$who: the right password still signs in (not locked)"
done

echo "-- an empty password (Enter with nothing typed) is a wrong one: counted --"
reset_count; put_users "$O"; put_skip
rc=$(run "$NOMATCH" "$U" '')
assert_true "[[ '$rc' != 0 ]] && asked" "an empty answer to \"Password:\": refused (exit $rc)"
assert_eq "$(failures "$U")" "1" "and counted once, as a wrong password (no nullok: pam_unix compares it)"

echo "-- an account missing from finger-users: the password at once --"
reset_count; put_users "$O"; put_skip
rc=$(run "$MATCH" "$U" fingerpw-wrong)
assert_true "[[ '$rc' != 0 ]]" "not listed, a wrong password: refused, the finger's stand-in never ran (exit $rc)"
assert_true "asked" "not listed: the password is asked"
assert_eq "$(failures "$U")" "1" "not listed: the wrong password counted once"
assert_eq "$(run "$MATCH" "$U" fingerpw-right)" "0" "not listed, the right password: signed in (the jump changes nothing else)"
put_users
rc=$(run "$MATCH" "$U" fingerpw-wrong)
assert_true "[[ '$rc' != 0 ]] && asked" "an empty finger-users: the password at once (exit $rc)"

echo "-- an account the skip flag lists: the password at once --"
reset_count; put_users "$U"; put_skip "$U"
rc=$(run "$MATCH" "$U" fingerpw-wrong)
assert_true "[[ '$rc' != 0 ]]" "flagged, a wrong password: refused, the finger's stand-in never ran (exit $rc)"
assert_true "asked" "flagged: the password is asked"
assert_eq "$(failures "$U")" "1" "flagged: the wrong password counted once"
assert_eq "$(run "$MATCH" "$U" fingerpw-right)" "0" "flagged, the right password: signed in"
# The flag names another account: it takes nothing from this one.
put_skip "$O"
assert_eq "$(run "$MATCH" "$U" '')" "0" "the flag names another account: a match signs this one in"
assert_false "asked" "and the password is not asked"

echo "-- no files at all: the password at once --"
reset_count; rm -f "$USERS" "$SKIP"
rc=$(run "$MATCH" "$U" fingerpw-wrong)
assert_true "[[ '$rc' != 0 ]]" "no files, a wrong password: refused, the finger's stand-in never ran (exit $rc)"
assert_true "asked" "no files: the password is asked"
assert_eq "$(failures "$U")" "1" "no files: the wrong password counted once"
assert_eq "$(run "$MATCH" "$U" fingerpw-right)" "0" "no files, the right password: signed in"

echo "-- a finger-users anyone can write: pam_listfile refuses it, the password at once --"
reset_count; put_users "$U"; chmod 0666 "$USERS"; put_skip
rc=$(run "$MATCH" "$U" fingerpw-wrong)
assert_true "[[ '$rc' != 0 ]] && asked" "a world-writable list counts for nobody (exit $rc)"

echo "-- pam_fprintd missing: the password, and nothing else changes --"
reset_count; put_users "$U"; put_skip
rc=$(run "$NOMOD" "$U" fingerpw-wrong)
assert_true "[[ '$rc' != 0 ]] && asked" "no module, a wrong password: asked, refused (exit $rc)"
assert_eq "$(failures "$U")" "1" "no module: the wrong password counted once"
assert_eq "$(run "$NOMOD" "$U" fingerpw-right)" "0" "no module, the right password: signed in"

echo "-- a locked account: refused before the finger --"
reset_count; put_users "$U"; put_skip
for _ in 1 2 3; do run "$NOMATCH" "$U" fingerpw-wrong >/dev/null; done
assert_eq "$(failures "$U")" "3" "three wrong passwords: locked"
rc=$(run "$MATCH" "$U" '')
assert_true "[[ '$rc' != 0 ]]" "locked: even a match is refused (exit $rc)"
assert_false "asked" "locked: nothing is asked"
assert_eq "$(failures "$U")" "3" "locked: the try is not counted"
assert_true "grep -qxE 'The account is locked due to 3 failed logins?\\.' '$OUT'" "locked: PAM says why, in the words the greeter recognises"

rm -f "$MATCH" "$NOMATCH" "$NOMOD" "$USERS" "$SKIP" "$OUT"
reset_count
restore_su
assert_true "cmp -s '$SU_SAVED' /etc/pam.d/su" "/etc/pam.d/su is the file it was, byte for byte"
assert_eq "$(stat -c '%a %U:%G' /etc/pam.d/su)" "$SU_MODE" "/etc/pam.d/su keeps its mode and owner"
rm -f "$SU_SAVED"

summary

#!/bin/bash
# The face and the security key: the lock's two stacks (hyprnux-lock-face,
# hyprnux-lock-key) and the login's face and key blocks (hyprnux-login; its
# finger block between them is run by test_pam_login_finger.sh, and skips
# this test's accounts, which no finger-users list names).
# Their lines first, then the stacks run with pamtester. The factors are
# stand-ins (tests/pam/fake_factor.c, whose result is a word in a file), except
# pam_u2f, which is also run for real with no key plugged in.
# tests/pam/probe_authtok.c takes the place of the keyring lines and says
# whether PAM_AUTHTOK is null, empty or set there, never its value.
# Test stacks go to /etc/pam.d/t-* in the throwaway container only.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

FACE=/usr/lib/pam.d/hyprnux-lock-face
KEY=/usr/lib/pam.d/hyprnux-lock-key
LOGIN=/usr/lib/pam.d/hyprnux-login
T=/run/hyprnux-pam-test
FAKE=/usr/lib/hyprnux-pam-test/fake_factor.so
PROBE=/usr/lib/hyprnux-pam-test/probe_authtok.so
U2F_OPTS='conf=/usr/share/hyprnux-login/pam_u2f.conf authfile=/etc/hyprnux/u2f/%u expand origin=pam://hyprnux appid=pam://hyprnux userpresence=1 pinverification=1 cue'
lines() { grep -vE '^[[:space:]]*(#|$)' "$1"; }
auth_of() { lines "$1" | grep -E '^-?auth[[:space:]]'; }

echo "-- the lock's face and key stacks: installed, every phase, written in full --"
for f in "$FACE" "$KEY"; do
    assert_file_exists "$f" "$f installed"
    assert_eq "$(stat -c '%a %U' "$f" 2>/dev/null)" "644 root" "$f: mode 644, root's"
    assert_eq "$(lines "$f" | grep -E '^-?account[[:space:]]' | tr -s ' ')" "account required pam_unix.so" "$f: account is pam_unix only (R1e)"
    for phase in password session; do
        assert_eq "$(lines "$f" | grep -E "^-?$phase[[:space:]]" | tr -s ' ')" "$phase required pam_deny.so" "$f: $phase is pam_deny only (R1e)"
    done
    assert_false "lines '$f' | grep -qE '[[:space:]](include|substack)[[:space:]]|^@include'" "$f: no include or substack"
    assert_false "lines '$f' | grep -E 'authfail|authsucc' | grep -qv 'dir='" "$f: a factor never writes the password's failure count"
    assert_false "auth_of '$f' | grep -qE 'pam_unix|pam_permit|pam_exec|pam_gnome_keyring|pam_oo7'" "$f: no password, permit, script or keyring line in auth"
done
assert_eq "$(auth_of "$FACE" | tr -s ' ')" "auth requisite pam_faillock.so preauth
auth requisite pam_faillock.so preauth silent conf=/dev/null dir=/var/lib/hyprnux-login/face-faillock deny=5 unlock_time=0
auth [success=2 auth_err=bad default=die] pam_gaze.so
auth [default=die] pam_faillock.so authfail silent conf=/dev/null dir=/var/lib/hyprnux-login/face-faillock deny=5 unlock_time=0
auth requisite pam_deny.so
auth [default=ignore] pam_faillock.so authsucc silent conf=/dev/null dir=/var/lib/hyprnux-login/finger-faillock deny=0
auth [default=ignore] pam_faillock.so authsucc silent conf=/dev/null dir=/var/lib/hyprnux-login/face-faillock deny=0" "hyprnux-lock-face's auth lines, in this order (no local: the lock is not root; the face's own count; a match clears the finger's too)"
assert_eq "$(auth_of "$KEY" | tr -s ' ')" "auth requisite pam_faillock.so preauth
auth [success=1 default=die] pam_u2f.so $U2F_OPTS
auth required pam_deny.so
auth [default=ignore] pam_faillock.so authsucc silent conf=/dev/null dir=/var/lib/hyprnux-login/finger-faillock deny=0
auth [default=ignore] pam_faillock.so authsucc silent conf=/dev/null dir=/var/lib/hyprnux-login/face-faillock deny=0" "hyprnux-lock-key's auth lines, in this order (PIN and touch; a key that unlocks clears the finger's and the face's counts)"

echo "-- hyprnux-login: the face, then the finger, then the key, then the password --"
want_login="auth required pam_shells.so
auth requisite pam_faillock.so preauth
auth [success=ok default=6] pam_listfile.so item=user sense=allow onerr=fail file=/run/hyprnux-login/face-users
auth [success=ok auth_err=4 default=5] pam_faillock.so preauth silent conf=/dev/null dir=/var/lib/hyprnux-login/face-faillock deny=5 unlock_time=0
-auth [success=17 auth_err=1 default=ignore] pam_gaze.so local
auth [default=3] pam_permit.so
auth [default=ignore] pam_faillock.so authfail silent conf=/dev/null dir=/var/lib/hyprnux-login/face-faillock deny=5 unlock_time=0
auth [auth_err=ignore default=1] pam_faillock.so preauth silent conf=/dev/null dir=/var/lib/hyprnux-login/face-faillock deny=5 unlock_time=0
auth [default=ignore] pam_echo.so Too many face tries. Use your password.
auth [success=7 default=ignore] pam_listfile.so item=user sense=allow onerr=fail file=/run/hyprnux-login/greeter/finger-skip quiet
auth [success=ok default=6] pam_listfile.so item=user sense=allow onerr=fail file=/run/hyprnux-login/finger-users quiet
auth [success=ok auth_err=4 default=5] pam_faillock.so preauth silent conf=/dev/null dir=/var/lib/hyprnux-login/finger-faillock deny=5 unlock_time=0
-auth [success=9 maxtries=1 default=ignore] pam_fprintd.so max-tries=1 timeout=10
auth [default=3] pam_permit.so
auth [default=ignore] pam_faillock.so authfail silent conf=/dev/null dir=/var/lib/hyprnux-login/finger-faillock deny=5 unlock_time=0
auth [auth_err=ignore default=1] pam_faillock.so preauth silent conf=/dev/null dir=/var/lib/hyprnux-login/finger-faillock deny=5 unlock_time=0
auth [default=ignore] pam_echo.so Too many fingerprint tries. Use your password.
auth [success=ok default=1] pam_listfile.so item=user sense=allow onerr=fail file=/run/hyprnux-login/key-users
-auth [success=3 default=ignore] pam_u2f.so $U2F_OPTS
-auth [success=2 default=ignore] pam_systemd_home.so
auth [success=1 conv_err=die authtok_err=die default=bad] pam_unix.so
auth [default=die] pam_faillock.so authfail
auth optional pam_permit.so
auth required pam_env.so
auth required pam_faillock.so authsucc
auth [default=ignore] pam_faillock.so authsucc silent conf=/dev/null dir=/var/lib/hyprnux-login/finger-faillock deny=0
auth [default=ignore] pam_faillock.so authsucc silent conf=/dev/null dir=/var/lib/hyprnux-login/face-faillock deny=0"
assert_eq "$(auth_of "$LOGIN" | head -n 27 | tr -s ' ')" "$want_login" "hyprnux-login's auth lines up to the three authsucc, in this order"

echo "-- guards: every Hyprnux stack, and the system's own --"
for f in /usr/lib/pam.d/hyprnux-*; do
    assert_false "lines '$f' | grep -qE '(^|[[:space:]])(nouserok|alwaysok|nodetect|openasuser)([[:space:]]|$)'" \
        "$f: no nouserok, alwaysok, nodetect or openasuser"
    assert_false "lines '$f' | grep -E 'pam_(u2f|gaze)\\.so' | grep -qE 'sufficient|optional'" "$f: no factor line is sufficient or optional"
    assert_false "lines '$f' | grep -q simultaneous" "$f: pam_gaze never runs alongside the password"
done
assert_eq "$(grep -lE 'pam_gaze\.so.*[[:space:]]local' /usr/lib/pam.d/hyprnux-* | tr '\n' ' ')" "$LOGIN " "local only on the login's face line (greetd runs it as root)"
for s in sudo polkit-1 su su-l login system-auth system-local-login system-login system-remote-login passwd; do
    for d in /etc/pam.d /usr/lib/pam.d; do
        [[ -e $d/$s ]] || continue
        assert_false "lines '$d/$s' | grep -qE 'pam_(u2f|gaze|fprintd|howdy)\\.so'" "$d/$s: no face, key or finger"
    done
done
assert_false "pacman -Qlq hyprnux-login | grep -qE '/etc/security/pam_u2f\\.conf\$'" "hyprnux-login ships no /etc/security/pam_u2f.conf"
CONF=/usr/share/hyprnux-login/pam_u2f.conf
assert_eq "$(stat -c '%a %U %G' "$CONF" 2>/dev/null)" "644 root root" "$CONF: root's, 0644 (pam_u2f refuses it otherwise)"
assert_eq "$(grep -cvE '^[[:space:]]*(#|$)' "$CONF")" "0" "$CONF: comments only, no option"
assert_eq "$(stat -c '%a %U %G' "${CONF%/*}" 2>/dev/null)" "755 root root" "${CONF%/*}: root's, 0755 (only root writes our conf=)"
for f in /usr/lib/pam.d/hyprnux-*; do
    assert_false "lines '$f' | grep 'pam_u2f\\.so' | grep -vq 'pam_u2f\\.so[[:space:]]\\+conf=$CONF '" "$f: every pam_u2f line names conf=$CONF first"
done
assert_eq "$(stat -c '%U:%G %a' /etc/hyprnux/u2f 2>/dev/null)" "root:root 755" "/etc/hyprnux/u2f is root's, 0755"
gaze_conf=$(ls /etc/gaze/*.toml /usr/share/gaze/*.toml 2>/dev/null | head -n1)
if [[ -n $gaze_conf ]]; then
    assert_false "grep -hE '^[[:space:]]*unlock_(gnome_keyring|kwallet)[[:space:]]*=[[:space:]]*true' /etc/gaze/*.toml /usr/share/gaze/*.toml 2>/dev/null | grep -q ." \
        "the Gaze config never unlocks a keyring"
else
    echo "SKIP: no Gaze config installed: its keyring settings are not checked"
fi

if ! command -v pamtester >/dev/null || [[ ! -f $FAKE || ! -f $PROBE ]]; then
    echo "SKIP: pamtester or the test modules are missing: no stack is run"
    summary; exit $?
fi

U=factoruser; O=otheruser
for a in "$U" "$O"; do useradd -m -s /bin/bash "$a" 2>/dev/null || true; done
echo "$U:fpw-right" | chpasswd; echo "$O:opw-right" | chpasswd
grep -q '^/bin/bash$' /etc/shells || echo /bin/bash >> /etc/shells
install -d -m 0755 /run/faillock "$T" /run/hyprnux-login /var/lib/hyprnux-login/face-faillock /var/lib/hyprnux-login/finger-faillock
OUT=$T/out
trap 'rm -f /etc/pam.d/t-* /etc/security/pam_u2f.conf' EXIT

# pt STACKFILE INPUT OPS... -> pamtester's exit status for $U; its lines in $OUT.
pt() {
    local f=$1 in=$2 rc; shift 2
    cp "$f" /etc/pam.d/t-run
    printf '%s\n' "$in" | timeout 60 pamtester -v t-run "$U" "$@" >"$OUT" 2>&1; rc=$?
    rm -f /etc/pam.d/t-run
    echo "$rc"
}
# pt_unanswered STACKFILE -> as pt with authenticate, but "Password:" gets no answer: pamtester reads
# /dev/null, which ends at once (no password: pam_unix gives PAM_AUTHTOK_ERR).
pt_unanswered() {
    local rc
    cp "$1" /etc/pam.d/t-run
    timeout 60 pamtester -v t-run "$U" authenticate </dev/null >"$OUT" 2>&1; rc=$?
    rm -f /etc/pam.d/t-run
    echo "$rc"
}
# conv_err STACKFILE -> "auth <code>": the stack run by confdir_start, whose conversation answers every
# question with PAM_CONV_ERR, as greetd's does when the greeter cancels at "Password:". The stack gives back
# pam_unix's code: 19 (PAM_CONV_ERR) or 20 (PAM_AUTHTOK_ERR), the two its line ends on.
conv_err() {
    install -d -m 0755 "$T/confdir"; cp "$1" "$T/confdir/t-conv"
    timeout 60 /usr/lib/hyprnux-pam-test/confdir_start "$T/confdir" t-conv "$U" auth 2>&1 | grep '^auth '
    rm -rf "$T/confdir"
}
failures() { faillock --user "$U" 2>/dev/null | grep -cE '[[:space:]]V$'; }
prompts() { grep -o 'Password:' "$OUT" | wc -l; }
calls() { tr '\n' ' ' < "$T/calls" 2>/dev/null | sed 's/ $//'; }
probe() { tr '\n' ' ' < "$T/probe" 2>/dev/null | sed 's/ $//'; }
# The factors' own counts (test_pam_face_tries.sh and test_pam_finger_tries.sh) start over with the rest.
fresh() {
    rm -f "$T/calls" "$T/probe" "$T"/*.rc; faillock --user "$U" --reset
    faillock --dir /var/lib/hyprnux-login/face-faillock --user "$U" --reset; faillock --dir /var/lib/hyprnux-login/finger-faillock --user "$U" --reset
}
rc_of() { echo "$2" > "$T/$1.rc"; }
# lock_account: three wrong passwords through the login copy, no list naming the account.
lock_account() { lists "" ""; for _ in 1 2 3; do pt "$LC" fpw-wrong authenticate >/dev/null; done; rm -f "$T/calls"; }
ms() { local s e; s=$(date +%s%N); "$@" >/dev/null; e=$(date +%s%N); echo $(( (e - s) / 1000000 )); }

# The login's stack with stand-ins: the factors become fake_factor, the two
# keyring lines become the probe, account is pam_permit. Every other line is
# the shipped one, so every jump is the shipped one.
login_copy() {
    {
        echo '#%PAM-1.0'
        auth_of "$LOGIN" | sed -E \
            -e "s#pam_gaze\\.so[[:space:]]+local\$#$FAKE name=face#" \
            -e "s#pam_u2f\\.so[[:space:]].*\$#$FAKE name=key#" \
            -e "s#pam_gnome_keyring\\.so.*\$#$PROBE tag=keyring#"
        echo 'account required pam_permit.so'
        echo "-session optional $PROBE tag=keyring"
        # libpam refuses a stack where every module ignores: one line succeeds.
        echo 'session required pam_permit.so'
    } > "$1"
}
LC=$T/login-copy; login_copy "$LC"
assert_eq "$(grep -c "$FAKE" "$LC") $(grep -c "$PROBE" "$LC")" "2 2" "the login copy has its two stand-ins and its two probes"
OPS=(authenticate setcred open_session close_session)
lists() { printf '%s' "$1" > /run/hyprnux-login/face-users; printf '%s' "$2" > /run/hyprnux-login/key-users; chmod 0644 /run/hyprnux-login/{face,key}-users; }

echo "-- the login, run: no list names the account: the password alone --"
lists "" ""; fresh
assert_eq "$(pt "$LC" fpw-right "${OPS[@]}")" "0" "the right password signs in"
assert_eq "$(calls)" "" "neither factor is called"
assert_eq "$(prompts)" "1" "the password is asked once (no try_first_pass: nothing reused)"
assert_eq "$(probe)" "keyring auth set keyring session null" "the keyring auth line gets the typed password (libpam clears it before the session)"
assert_true "[[ \$(pt '$LC' fpw-wrong authenticate) != 0 ]] && grep -q 'Authentication failure' '$OUT'" "a wrong password is refused"
assert_eq "$(failures)" "1" "and counted once"

echo "-- the login, run: the face --"
lists "$U"$'\n' ""; fresh
pt "$LC" fpw-wrong authenticate >/dev/null
rc_of face success; rm -f "$T/probe" "$T/calls"
assert_eq "$(pt "$LC" "" "${OPS[@]}")" "0" "a face signs in"
assert_eq "$(prompts)" "0" "no password asked"
assert_eq "$(calls)" "face $U" "the face is asked, the key never"
assert_eq "$(failures)" "0" "authsucc ran: the earlier failure is cleared"
assert_eq "$(probe)" "keyring auth null keyring session null" "the keyring lines run, with PAM_AUTHTOK null"
for r in err unavail ignore; do
    fresh; rc_of face "$r"
    assert_eq "$(pt "$LC" fpw-right "${OPS[@]}")" "0" "face '$r': the password still signs in"
    assert_eq "$(prompts)" "1" "face '$r': the password is asked"
    fresh; rc_of face "$r"
    pt "$LC" fpw-wrong authenticate >/dev/null
    assert_eq "$(failures)" "1" "face '$r' then a wrong password: one failure, the password's"
done

echo "-- the login, run: a face not recognised, then \"Password:\" left unanswered (Escape, another account, listening again): never counted --"
# Three times each way, six questions: above faillock's deny (3), one counted per question would lock the account.
# The face's own count is cleared at each turn: it would hold the face at its fifth refusal (test_pam_face_tries.sh).
lists "$U"$'\n' ""; fresh; rc_of face err
n=0; m=0
for _ in 1 2 3; do
    faillock --dir /var/lib/hyprnux-login/face-faillock --user "$U" --reset
    rm -f "$T/calls"
    rc=$(pt_unanswered "$LC")
    [[ $rc != 0 && $rc != 124 && $(prompts) == 1 && $(calls) == "face $U" ]] \
        && grep -q 'Authentication token manipulation error' "$OUT" && n=$((n + 1))
    rm -f "$T/calls"
    got=$(conv_err "$LC"); echo "     a failed conversation: $got"
    [[ ( $got == "auth 19" || $got == "auth 20" ) && $(calls) == "face $U" ]] && m=$((m + 1))
done
assert_eq "$n" "3" "a refused face, then pamtester reading /dev/null: the password asked, no password, PAM_AUTHTOK_ERR, three times"
assert_eq "$m" "3" "a refused face, then a conversation that fails at the question: refused three times, PAM_CONV_ERR or PAM_AUTHTOK_ERR"
assert_eq "$(failures)" "0" "six unanswered questions after a refused face: no failure written"
assert_eq "$(pt "$LC" fpw-right authenticate)" "0" "the right password still signs in (not locked)"

echo "-- the login, run: the key --"
lists "" "$U"$'\n'; fresh; rc_of key success
assert_eq "$(pt "$LC" "" "${OPS[@]}")" "0" "a key signs in"
assert_eq "$(prompts)" "0" "no password asked"
assert_eq "$(calls)" "key $U" "the key is asked, the face never"
assert_eq "$(probe)" "keyring auth null keyring session null" "the keyring lines run, with PAM_AUTHTOK null"
fresh; rc_of key err
pt "$LC" fpw-wrong authenticate >/dev/null
assert_eq "$(failures)" "1" "a failed key then a wrong password: one failure, the password's"
fresh; rc_of key err
assert_eq "$(pt "$LC" fpw-right "${OPS[@]}")" "0" "a failed key: the password still signs in"

echo "-- the login, run: both lists --"
lists "$U"$'\n' "$U"$'\n'; fresh; rc_of face err; rc_of key success
assert_eq "$(pt "$LC" "" authenticate)" "0" "a failed face, then a key: signed in"
assert_eq "$(calls)" "face $U key $U" "the face, then the key"
fresh; rc_of face success; rc_of key success
pt "$LC" "" authenticate >/dev/null
assert_eq "$(calls)" "face $U" "a face that matches: the key is never asked"
fresh; lists "$O"$'\n' "$O"$'\n'; rc_of face success; rc_of key success
assert_eq "$(pt "$LC" fpw-right authenticate)" "0" "lists naming another account: the password signs in"
assert_eq "$(calls)" "" "and no factor is asked for this one"

echo "-- the login, run: a list missing, unsafe or not a file skips its factor --"
for how in missing world-writable directory; do
    lists "$U"$'\n' "$U"$'\n'
    case $how in
        missing) rm -f /run/hyprnux-login/face-users /run/hyprnux-login/key-users ;;
        world-writable) chmod 0666 /run/hyprnux-login/face-users /run/hyprnux-login/key-users ;;
        directory) rm -f /run/hyprnux-login/face-users /run/hyprnux-login/key-users
                   mkdir /run/hyprnux-login/face-users /run/hyprnux-login/key-users ;;
    esac
    fresh; rc_of face success; rc_of key success
    assert_eq "$(pt "$LC" fpw-right authenticate)" "0" "lists $how: the password signs in"
    assert_eq "$(calls)" "" "lists $how: no factor is asked"
    rm -rf /run/hyprnux-login/face-users /run/hyprnux-login/key-users
done

echo "-- the login, run: a dashed module missing keeps every jump right --"
# Each dashed line in turn names a module that is not there, then all of them.
for gone in face key home all; do
    f=$T/login-gone; cp "$LC" "$f"
    [[ $gone == face || $gone == all ]] && sed -i "s#$FAKE name=face#pam_hyprnux_gone_face.so#" "$f"
    [[ $gone == key || $gone == all ]] && sed -i "s#$FAKE name=key#pam_hyprnux_gone_key.so#" "$f"
    [[ $gone == home || $gone == all ]] && sed -i 's#pam_systemd_home\.so#pam_hyprnux_gone_home.so#' "$f"
    lists "$U"$'\n' "$U"$'\n'
    fresh; rc_of face err; rc_of key err
    assert_eq "$(pt "$f" fpw-right "${OPS[@]}")" "0" "$gone missing: the right password signs in"
    assert_eq "$(probe)" "keyring auth set keyring session null" "$gone missing: the keyring auth line gets the password"
    fresh; rc_of face err; rc_of key err
    pt "$f" fpw-wrong authenticate >/dev/null
    assert_eq "$(failures)" "1" "$gone missing: a wrong password is counted once"
    assert_true "[[ \$(pt '$f' fpw-wrong authenticate) != 0 ]]" "$gone missing: a wrong password is refused"
    if [[ $gone == face || $gone == home ]]; then
        fresh; rc_of key success
        assert_eq "$(pt "$f" "" authenticate)" "0" "$gone missing: a key still signs in"
        assert_eq "$(prompts)" "0" "$gone missing: the key path asks no password"
    fi
    if [[ $gone == key || $gone == home ]]; then
        fresh; rc_of face success
        assert_eq "$(pt "$f" "" authenticate)" "0" "$gone missing: a face still signs in"
    fi
    rm -f "$f"
done

echo "-- the login, run: a locked account is refused before any factor --"
lists "$U"$'\n' "$U"$'\n'; fresh
rc_of face err; rc_of key err
for _ in 1 2 3; do pt "$LC" fpw-wrong authenticate >/dev/null; done
assert_eq "$(failures)" "3" "three wrong passwords lock the account"
rm -f "$T/calls"; rc_of face success; rc_of key success
assert_true "[[ \$(pt '$LC' '' authenticate) != 0 ]]" "locked: a face or a key that would match is refused"
assert_eq "$(calls)" "" "locked: neither factor is asked"

echo "-- the login, run: the keyring setting says closed: the keyring auth line is skipped whatever the factor --"
install -d -o "$U" -g "$U" "/home/$U/.config/hyprnux-shell"
printf '%s' '{"keyring":{"openAtLogin":false}}' > "/home/$U/.config/hyprnux-shell/config.json"
chown "$U:$U" "/home/$U/.config/hyprnux-shell/config.json"
for how in password face key; do
    lists "$U"$'\n' "$U"$'\n'; fresh
    case $how in password) rc_of face err; rc_of key err; in=fpw-right ;; face) rc_of face success; in="" ;; key) rc_of face err; rc_of key success; in="" ;; esac
    assert_eq "$(pt "$LC" "$in" "${OPS[@]}")" "0" "closed, $how: signed in"
    assert_eq "$(probe)" "keyring session null" "closed, $how: the keyring auth line never runs (the session line gets no password)"
done
echo "-- R1e: no account, setcred or session module sets PAM_AUTHTOK: the session line reads null on every path --"
# libpam clears PAM_AUTHTOK when pam_authenticate returns; the session line
# must find it null after account and setcred too: every factor, the keyring
# open or closed, each dashed module missing and all of them.
for keyring in open closed; do
    if [[ $keyring == closed ]]; then
        printf '%s' '{"keyring":{"openAtLogin":false}}' > "/home/$U/.config/hyprnux-shell/config.json"
        chown "$U:$U" "/home/$U/.config/hyprnux-shell/config.json"
    else
        rm -f "/home/$U/.config/hyprnux-shell/config.json"
    fi
    for gone in none face key home all; do
        f=$T/login-r1e; cp "$LC" "$f"
        [[ $gone == face || $gone == all ]] && sed -i "s#$FAKE name=face#pam_hyprnux_gone_face.so#" "$f"
        [[ $gone == key || $gone == all ]] && sed -i "s#$FAKE name=key#pam_hyprnux_gone_key.so#" "$f"
        [[ $gone == home || $gone == all ]] && sed -i 's#pam_systemd_home\.so#pam_hyprnux_gone_home.so#' "$f"
        for how in password face key; do
            [[ $how == face && ( $gone == face || $gone == all ) ]] && continue
            [[ $how == key && ( $gone == key || $gone == all ) ]] && continue
            lists "$U"$'\n' "$U"$'\n'; fresh
            case $how in password) rc_of face err; rc_of key err; in=fpw-right ;; face) rc_of face success; in="" ;; key) rc_of face err; rc_of key success; in="" ;; esac
            assert_eq "$(pt "$f" "$in" authenticate acct_mgmt setcred open_session close_session)" "0" "R1e, keyring $keyring, $gone missing, $how: signed in, account and session run"
            assert_eq "$(grep ' session ' "$T/probe" 2>/dev/null)" "keyring session null" "R1e, keyring $keyring, $gone missing, $how: PAM_AUTHTOK is null at the session line"
        done
        rm -f "$f"
    done
done
rm -rf "/home/$U/.config"
echo "SKIP: auto-login runs no auth line (greetd's initial_session): nothing to run here"

echo "-- the lock's face stack, run --"
FC=$T/face-copy
sed "s#pam_gaze\\.so#$FAKE name=face#" "$FACE" > "$FC"
fresh
assert_true "[[ \$(pt '$FACE' '' authenticate) != 0 ]]" "the real stack with no pam_gaze installed: refused"
for r in err unavail ignore; do
    fresh; rc_of face "$r"
    assert_true "[[ \$(pt '$FC' '' authenticate acct_mgmt) != 0 ]]" "face '$r': refused"
    assert_eq "$(failures)" "0" "face '$r': no failure written"
done
fresh; rc_of face success
assert_eq "$(pt "$FC" "" authenticate acct_mgmt)" "0" "a face that matches unlocks"
lock_account; rc_of face success
assert_true "[[ \$(pt '$FC' '' authenticate) != 0 ]]" "locked: a face that matches is refused"
assert_eq "$(calls)" "" "locked: the face is never asked"
echo "SKIP: a face asked for another account than the caller's: Gaze's own check, run with the Gaze package"

echo "-- the lock's key stack and the login's key line, run with the real pam_u2f and no key plugged in --"
if [[ ! -f /usr/lib/security/pam_u2f.so ]]; then
    echo "SKIP: pam-u2f is not installed"
else
    # A well-formed line for no real key: an ES256 public point and a random handle.
    pub=$(openssl ecparam -name prime256v1 -genkey -noout | openssl ec -pubout -outform DER 2>/dev/null | tail -c 65 | base64 -w0)
    kh=$(head -c 64 /dev/urandom | base64 -w0)
    KF=/etc/hyprnux/u2f/$U
    put_key() { printf '%s:%s,%s,es256,+presence+pin\n' "$1" "$kh" "$pub" > "$KF"; chown root:root "$KF"; chmod 0644 "$KF"; }
    # The same stack with pam_u2f's own debug lines on stderr, to read why it refused.
    KD=$T/key-debug; sed 's#pam_u2f\.so .*#& debug debug_file=stderr#' "$KEY" > "$KD"
    reason() { grep -E 'debug\(pam_u2f\)' "$OUT" | grep -qF "$1"; }

    fresh; rm -f "$KF"
    assert_true "[[ \$(pt '$KEY' x authenticate) != 0 ]]" "no key file for the account: refused"
    pt "$KD" x authenticate >/dev/null
    assert_true "reason 'Cannot open authentication file'" "no key file: pam_u2f says it cannot open it (no nouserok)"
    put_key "$U"
    t=$(ms pt "$KEY" x authenticate)
    assert_true "[[ \$(pt '$KEY' x authenticate) != 0 ]]" "a key file, no key plugged in: refused"
    echo "  MEASURE  - pam_u2f with a key file and no key plugged in returns after ${t} ms"
    assert_true "(( $t < 3000 ))" "no key plugged in: pam_u2f does not wait for one (${t} ms)"
    assert_eq "$(prompts)" "0" "no key plugged in: no PIN or password asked"
    pt "$KD" x authenticate >/dev/null
    assert_true "reason 'Found 1 device(s) for user $U'" "no key plugged in: the account's line was read"
    put_key "$O"
    pt "$KD" x authenticate >/dev/null
    assert_true "reason 'Found 0 device(s) for user $U'" "a file naming another account: no key for this one"
    assert_true "[[ \$(pt '$KEY' x authenticate) != 0 ]]" "a file naming another account: refused"
    echo "garbage:::" > "$KF"
    assert_true "[[ \$(pt '$KEY' x authenticate) != 0 ]]" "a malformed key file: refused"
    put_key "$U"; chmod 0666 "$KF"
    pt "$KD" x authenticate >/dev/null
    assert_true "reason 'are too open'" "a key file others can write: pam_u2f 1.4.0 only warns (the folder, root's 0755, is what keeps it safe)"
    put_key "$U"; chown "$U" "$KF"
    pt "$KD" x authenticate >/dev/null
    assert_true "reason 'Found 1 device(s) for user $U'" "a key file owned by the account: pam_u2f 1.4.0 reads it (the folder, root's 0755, is what keeps it safe)"
    put_key "$U"
    fresh; lock_account
    pt "$KD" x authenticate >/dev/null
    assert_false "grep -q 'debug(pam_u2f)' '$OUT'" "locked: pam_u2f is never called"
    fresh

    echo "-- PAM_AUTHTOK after pam_u2f fails --"
    PC=$T/u2f-probe
    printf '#%%PAM-1.0\nauth optional pam_u2f.so %s\nauth optional %s tag=after-u2f\nauth required pam_deny.so\n' "$U2F_OPTS" "$PROBE" > "$PC"
    for how in no-file no-key; do
        rm -f "$T/probe"; [[ $how == no-file ]] && rm -f "$KF" || put_key "$U"
        pt "$PC" x authenticate >/dev/null
        assert_eq "$(probe)" "after-u2f auth null" "pam_u2f failed ($how): PAM_AUTHTOK stays null"
    done
    echo "SKIP: a wrong PIN and a matching key need a real key: not run here"

    echo "-- the login's real key line, no key plugged in: the password takes over --"
    RL=$T/login-real-u2f
    sed -e "s#$FAKE name=face#pam_hyprnux_gone_face.so#" -e "s#$FAKE name=key#pam_u2f.so $U2F_OPTS#" "$LC" > "$RL"
    lists "" "$U"$'\n'; put_key "$U"; fresh
    assert_eq "$(pt "$RL" fpw-right "${OPS[@]}")" "0" "a key file, no key: the password signs in"
    assert_eq "$(prompts)" "1" "the password is asked once"
    fresh; rm -f "$KF"
    assert_eq "$(pt "$RL" fpw-right authenticate)" "0" "listed but no key file: the password signs in (no nouserok, no pass)"
    pt "$RL" fpw-wrong authenticate >/dev/null
    assert_eq "$(failures)" "1" "listed but no key file, wrong password: one failure"

    echo "-- an opted-in account with no key: listed, never let in without a factor --"
    # key-users never proves a key exists: the stacks hold on their own.
    # Each authfile state, then each again under a planted
    # /etc/security/pam_u2f.conf: our conf= keeps it unread.
    keyfile() {
        case $1 in
            absent) rm -f "$KF" ;;
            empty) : > "$KF" ;;
            name-only) printf '%s\n' "$U" > "$KF" ;;
            name-colon) printf '%s:\n' "$U" > "$KF" ;;
            malformed) printf '%s:%s\n' "$U" 'not,a,key,line' > "$KF" ;;
            other) put_key "$O" ;;
        esac
        [[ -e $KF ]] && { chown root:root "$KF"; chmod 0644 "$KF"; }
        return 0
    }
    for planted in "" nouserok alwaysok "userpresence=0" "authfile=/etc/passwd"; do
        tag=""; [[ -z $planted ]] || tag="planted '$planted', "
        if [[ -n $planted ]]; then printf '%s\n' "$planted" > /etc/security/pam_u2f.conf; chmod 0644 /etc/security/pam_u2f.conf; fi
        for st in absent empty name-only name-colon malformed other; do
            lists "" "$U"$'\n'
            fresh; keyfile "$st"
            assert_true "[[ \$(pt '$KEY' x authenticate) != 0 ]]" "${tag}key file $st: the lock refuses"
            assert_eq "$(failures)" "0" "${tag}key file $st: the lock writes no failure"
            fresh; keyfile "$st"
            assert_true "[[ \$(pt '$RL' '' authenticate) != 0 ]]" "${tag}key file $st: the login refuses with no password"
            assert_eq "$(prompts)" "1" "${tag}key file $st: the login asks the password"
            fresh; keyfile "$st"
            assert_true "[[ \$(pt '$RL' fpw-wrong authenticate) != 0 ]]" "${tag}key file $st: the login refuses a wrong password"
            fresh; keyfile "$st"
            assert_eq "$(pt "$RL" fpw-right authenticate)" "0" "${tag}key file $st: the right password signs in"
        done
        rm -f /etc/security/pam_u2f.conf
    done
    echo "SKIP: another account's key plugged in needs a real key: its file case ('other') is run above"

    echo "-- our conf= file missing, unreadable or unsafe: never back to /etc/security/pam_u2f.conf --"
    # pam_u2f 1.4.0 (cfg.c): only the default file may be missing; a conf= it
    # cannot open safely (missing, unreadable, not root's, writable by others)
    # fails the line before any option is read, alwaysok included.
    # pt_user: the same run as the account, as the lock runs.
    pt_user() {
        local f=$1 in=$2 rc; shift 2
        cp "$f" /etc/pam.d/t-run
        printf '%s\n' "$in" | timeout 60 setpriv --reuid="$U" --regid="$U" --init-groups pamtester -v t-run "$U" "$@" >"$OUT" 2>&1; rc=$?
        rm -f /etc/pam.d/t-run
        echo "$rc"
    }
    cp -p "$CONF" "$T/conf.saved"
    printf 'alwaysok\n' > /etc/security/pam_u2f.conf; chmod 0644 /etc/security/pam_u2f.conf
    for how in missing mode-0000 mode-0666 account-owned; do
        cp -p "$T/conf.saved" "$CONF"
        case $how in
            missing) rm -f "$CONF" ;;
            mode-0000) chmod 0000 "$CONF" ;;
            mode-0666) chmod 0666 "$CONF" ;;
            account-owned) chown "$U" "$CONF" ;;
        esac
        for st in absent other; do
            lists "" "$U"$'\n'; fresh; keyfile "$st"
            assert_true "[[ \$(pt '$KEY' x authenticate) != 0 ]]" "conf $how, alwaysok planted, key file $st: the lock refuses (as root)"
            assert_true "[[ \$(pt_user '$KEY' x authenticate) != 0 ]]" "conf $how, alwaysok planted, key file $st: the lock refuses (as the account)"
            fresh; keyfile "$st"
            assert_true "[[ \$(pt '$RL' '' authenticate) != 0 ]]" "conf $how, alwaysok planted, key file $st: the login refuses with no password"
            assert_eq "$(prompts)" "1" "conf $how, alwaysok planted, key file $st: the login asks the password"
            fresh; keyfile "$st"
            assert_eq "$(pt "$RL" fpw-right authenticate)" "0" "conf $how, alwaysok planted, key file $st: the right password signs in"
        done
    done
    cp -p "$T/conf.saved" "$CONF"; rm -f /etc/security/pam_u2f.conf
    assert_eq "$(stat -c '%a %U %G' "$CONF")" "644 root root" "$CONF restored after the conf= cases"
    rm -f /etc/security/pam_u2f.conf "$KF"
fi

rm -rf "$T" /run/hyprnux-login/face-users /run/hyprnux-login/key-users
for a in "$U" "$O"; do faillock --user "$a" --reset; done
summary

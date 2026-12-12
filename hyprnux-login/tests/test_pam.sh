#!/bin/bash
# hyprnux-login tests: the three PAM services parse, and the account-phase
# checks actually deny who they should. Uses pamtester when available;
# always checks syntax by hand too so a missing pamtester doesn't skip
# everything.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

echo "-- every stack has non-empty auth/account/password/session --"
for svc in hyprnux-login hyprnux-login-greeter; do
    f="/usr/lib/pam.d/$svc"
    assert_file_exists "$f" "$svc installed"
    for phase in auth account password session; do
        assert_true "grep -qE '^${phase}[[:space:]]' '$f'" "$svc has at least one $phase line"
    done
    # Every module line names a module that either resolves via the
    # linker's own search path or is a bare filename PAM resolves itself;
    # this just guards against an obvious typo breaking the stack.
    while read -r phase control module _; do
        [[ "$phase" =~ ^# ]] && continue
        [[ "$module" == include ]] && continue
        assert_true "[[ -n '$module' ]]" "$svc: $phase line names a module"
    done < <(grep -vE '^\s*#|^\s*$' "$f")
done

echo "-- hyprnux-login: account denies uid < 1000 --"
assert_true "grep -qE 'account\s+required\s+pam_succeed_if.so\s+uid >= 1000' /usr/lib/pam.d/hyprnux-login" \
    "hyprnux-login account stage requires uid >= 1000"

echo "-- hyprnux-login has no nullok (as an actual pam_unix.so argument, not just the word in a comment) --"
assert_false "grep -vE '^\s*#' /usr/lib/pam.d/hyprnux-login | grep -q nullok" "no nullok in hyprnux-login"

echo "-- hyprnux-login-greeter is restricted to hyprnux-greeter --"
assert_true "grep -qE 'user = hyprnux-greeter' /usr/lib/pam.d/hyprnux-login-greeter" \
    "hyprnux-login-greeter checks user = hyprnux-greeter"
assert_true "grep -q pam_systemd.so /usr/lib/pam.d/hyprnux-login-greeter" \
    "hyprnux-login-greeter opens a logind session (pam_systemd)"

echo "-- hyprnux-login-greeter reaps on close, hyprnux-login reaps on open --"
assert_true "grep -q 'type=open_session.*reap-greeter' /usr/lib/pam.d/hyprnux-login" \
    "hyprnux-login runs reap-greeter at open_session"
assert_true "grep -q 'type=close_session.*reap-greeter' /usr/lib/pam.d/hyprnux-login-greeter" \
    "hyprnux-login-greeter runs reap-greeter at close_session"

echo "-- a session pam_exec line starts its script through clean-exec --"
# pam_exec hands its child the whole PAM environment; at open_session that
# is what the greeter sent with start_session. The session phase only: a
# pam_exec line of another phase (auth) is not behind clean-exec. The program
# is the first word after pam_exec.so that starts with a slash (its options
# are bare flags or key=value), the script the word after it.
for svc in hyprnux-login hyprnux-login-greeter; do
    lines=0
    behind=0
    while IFS= read -r line; do
        read -ra w <<<"$line"
        [[ "${w[0]}" == session || "${w[0]}" == -session ]] || continue
        for ((i = 1; i < ${#w[@]}; i++)); do
            [[ "${w[i]}" == *pam_exec.so ]] && break
        done
        (( i < ${#w[@]} )) || continue
        lines=$((lines + 1))
        prog="" script=""
        for ((j = i + 1; j < ${#w[@]}; j++)); do
            if [[ "${w[j]}" == /* ]]; then
                prog="${w[j]}"
                script="${w[j + 1]:-}"
                break
            fi
        done
        if [[ "$prog" == /usr/lib/hyprnux-login/clean-exec \
              && "$script" == /usr/lib/hyprnux-login/* && "$script" != *..* ]]; then
            behind=$((behind + 1))
        fi
    done < <(grep -vE '^[[:space:]]*(#|$)' "/usr/lib/pam.d/$svc")
    assert_eq "$lines" "1" "$svc has exactly one session pam_exec line"
    assert_eq "$behind" "1" "$svc: its session pam_exec line runs /usr/lib/hyprnux-login/clean-exec, then a script of /usr/lib/hyprnux-login"
done

echo "-- the package installs clean-exec, root-owned and executable --"
assert_file_exists /usr/lib/hyprnux-login/clean-exec "clean-exec installed"
assert_eq "$(stat -c '%a %u' /usr/lib/hyprnux-login/clean-exec 2>/dev/null)" "755 0" \
    "clean-exec is mode 0755 and owned by root (uid 0)"

echo "-- hyprnux-login opens the login keyring with the typed password --"
# auth ends with the keyring module and session ends with it, with auto_start;
# the greeter's own stack has no keyring module (no password is typed there).
assert_true "grep -qE '^-?auth[[:space:]]+optional[[:space:]]+pam_gnome_keyring\\.so[[:space:]]*\$' /usr/lib/pam.d/hyprnux-login" \
    "hyprnux-login auth has an optional pam_gnome_keyring line"
assert_true "grep -qE '^-?session[[:space:]]+optional[[:space:]]+pam_gnome_keyring\\.so[[:space:]]+auto_start[[:space:]]*\$' /usr/lib/pam.d/hyprnux-login" \
    "hyprnux-login session has an optional pam_gnome_keyring line with auto_start"
assert_true "grep -vE '^\\s*(#|\$)' /usr/lib/pam.d/hyprnux-login | grep -E '^-?session' | tail -n1 | grep -qE 'pam_gnome_keyring\\.so'" \
    "the keyring module is the last session line (system-local-login, hence pam_systemd, comes before it)"
assert_true "grep -vE '^\\s*(#|\$)' /usr/lib/pam.d/hyprnux-login | grep -E '^-?auth' | tail -n1 | grep -qE 'pam_gnome_keyring\\.so'" \
    "the keyring module is the last auth line (after the password was checked)"
assert_false "grep -q pam_gnome_keyring /usr/lib/pam.d/hyprnux-login-greeter" \
    "hyprnux-login-greeter has no keyring module"
assert_false "grep -vE '^\\s*(#|\$)' /usr/lib/pam.d/hyprnux-login | grep -qE '^-?auth[[:space:]].*pam_gnome_keyring\\.so.*auto_start'" \
    "no auth line of hyprnux-login starts the keyring daemon (auto_start belongs to session only)"

echo "-- hyprnux-login asks the account's setting before the keyring line --"
PAMF=/usr/lib/pam.d/hyprnux-login
KAL=/usr/lib/hyprnux-login/keyring-at-login
auth_lines() { grep -vE '^\s*(#|$)' "$PAMF" | grep -E '^-?auth[[:space:]]'; }
assert_true "auth_lines | tail -n2 | head -n1 | grep -qE '^auth[[:space:]]+\\[success=1 default=ignore\\][[:space:]]+pam_exec\\.so[[:space:]]+quiet[[:space:]]+quiet_log[[:space:]]+type=auth[[:space:]]+$KAL[[:space:]]*\$'" \
    "the second-to-last auth line is the setting check, with quiet quiet_log and type=auth"
assert_true "auth_lines | tail -n1 | grep -qE '^-auth[[:space:]]+optional[[:space:]]+pam_gnome_keyring\\.so[[:space:]]*\$'" \
    "right after it comes the keyring line, optional, last: nothing, no pam_permit either, follows the jump"
assert_false "grep -vE '^\\s*#' '$PAMF' | grep -q expose_authtok" "no pam_exec line is given the typed password"
assert_false "grep -vE '^\\s*#' '$PAMF' | grep -E 'keyring-at-login' | grep -qE 'seteuid|stdout|log='" \
    "the check runs with pam_exec's defaults (no seteuid, stdout and stderr thrown away)"
assert_true "[[ -x $KAL && \$(stat -c %U $KAL) == root ]]" "the script the stack names is there, executable, root's"
assert_eq "$(grep -vE "^\s*#" "$PAMF" | grep -c keyring-at-login)" "1" "the script is named on one line of the stack"
# Every jump of the auth stack lands where it should: line n with success=N or
# default=N lands on the module N+1 lines further. A dashed line counts like any
# other (the dash only keeps a missing module out of the log, pam.conf(5)).
mapfile -t AL < <(auth_lines)
jumps_ok=1
# The module of a line: its first word that ends in .so (the control field,
# "optional" or "[success=1 default=ignore]", never does; the type is 1st).
mod_of() { awk '{ for (i = 1; i <= NF; i++) if ($i ~ /\.so$/) { print $i; exit } }' <<<"$1"; }
# Every value=N of a control field is a jump (success=2, default=1, ...).
# No jump made before the setting check lands past it: the keyring lines are
# run together or skipped together, by that check alone.
check_at=-1
for i in "${!AL[@]}"; do [[ ${AL[i]} == *keyring-at-login* ]] && check_at=$i; done
for i in "${!AL[@]}"; do
    ctl=${AL[i]#*\[}; [[ ${AL[i]} == *\[*\]* ]] || ctl=""; ctl=${ctl%%\]*}
    for kv in $ctl; do
        [[ $kv =~ ^([a-z_]+)=([0-9]+)$ ]] || continue
        n=${BASH_REMATCH[2]}; t=$((i + n + 1))
        if (( t >= ${#AL[@]} )); then land=END_OF_STACK; else land=$(mod_of "${AL[t]}"); fi
        # Three pam_permit lines: the optional one every success lands on, and the face's and the finger's jumps past
        # their counts.
        [[ $land == pam_permit.so && $(awk '{ print $2 }' <<<"${AL[t]}") != optional ]] && land=pam_permit.so:jump
        echo "     auth line $((i + 1)) ${BASH_REMATCH[1]} jumps $n: lands on: $land"
        case "$(mod_of "${AL[i]}"):$land" in
            pam_systemd_home.so:pam_permit.so | pam_unix.so:pam_permit.so) ;;
            pam_gaze.so:pam_permit.so | pam_fprintd.so:pam_permit.so | pam_u2f.so:pam_permit.so) ;;   # a face, a finger or a key: the password lines are skipped
            pam_listfile.so:pam_listfile.so | pam_listfile.so:pam_systemd_home.so) ;;   # not in the list, or the finger skipped: its factor only is skipped
            pam_gaze.so:pam_faillock.so | pam_fprintd.so:pam_faillock.so | pam_permit.so:pam_listfile.so) ;;   # a refused face or finger to its count; anything else past it
            pam_faillock.so:pam_echo.so | pam_faillock.so:pam_listfile.so) ;;   # the factor held: the line that says so; else on to the next factor
            pam_exec.so:END_OF_STACK) ;;   # the check jumps over the keyring line, the last of the stack
            *) jumps_ok=0 ;;
        esac
        if (( i < check_at && t > check_at )); then echo "     auth line $((i + 1)) jumps past the setting check"; jumps_ok=0; fi
    done
done
assert_true "(( check_at > 0 ))" "the setting check is in the auth stack"
assert_eq "$jumps_ok" "1" "every jump lands where it should: a factor and the password on pam_permit, a list on the next block, a factor's count on its lines or the next factor, the check over the last line only; none crosses the check"

echo "-- a locked account is refused before the password: pam_faillock preauth is requisite --"
assert_eq "$(auth_lines | grep -cE '^auth[[:space:]]+requisite[[:space:]]+pam_faillock\.so[[:space:]]+preauth[[:space:]]*$')" "1" \
    "one auth line: requisite pam_faillock.so preauth"
FDIR=/var/lib/hyprnux-login/finger-faillock
VDIR=/var/lib/hyprnux-login/face-faillock
assert_eq "$(auth_lines | grep 'pam_faillock\.so' | grep -vc 'dir=')" "3" "the password's pam_faillock: preauth, authfail and authsucc, nothing else"
assert_eq "$(auth_lines | grep 'pam_faillock\.so' | grep -c "dir=$FDIR ")" "4" \
    "the finger's own: preauth, authfail, preauth again and authsucc, each with its own folder"
assert_eq "$(auth_lines | grep 'pam_faillock\.so' | grep -c "dir=$VDIR ")" "4" \
    "the face's own: preauth, authfail, preauth again and authsucc, in another folder"
assert_eq "$(auth_lines | grep 'pam_faillock\.so' | grep -c 'dir=')" "8" "no other folder"
assert_false "auth_lines | grep 'pam_faillock\.so' | grep -vE 'dir=($FDIR|$VDIR) ' | grep -qE 'dir=|conf=|deny=|silent'" \
    "the password's lines keep faillock.conf's settings and words"
assert_true "auth_lines | grep -qE '^auth[[:space:]]+\\[default=die\\][[:space:]]+pam_faillock\\.so[[:space:]]+authfail[[:space:]]*$'" \
    "authfail stays [default=die]"
assert_true "auth_lines | grep -qE '^auth[[:space:]]+\\[success=1 conv_err=die authtok_err=die default=bad\\][[:space:]]+pam_unix\\.so[[:space:]]*$'" \
    "a password question left unanswered (conv_err, authtok_err) ends the stack before authfail; a wrong password still reaches it"
assert_true "auth_lines | grep -qE '^auth[[:space:]]+required[[:space:]]+pam_faillock\\.so[[:space:]]+authsucc[[:space:]]*$'" \
    "authsucc stays required"
pre=$(auth_lines | grep -nE 'pam_faillock\.so[[:space:]]+preauth[[:space:]]*$' | cut -d: -f1)
unix=$(auth_lines | grep -n 'pam_unix\.so' | cut -d: -f1)
assert_true "[[ -n '$pre' && -n '$unix' && '$pre' -lt '$unix' ]]" "preauth comes before the password line"

echo "-- a face at the login, per account, with its own count --"
# Right after preauth: the account list, the face's count, the face. A match
# jumps to pam_permit (checked with every jump above), so authsucc clears the
# counts; a face not recognised (PAM_AUTH_ERR) is counted in the face's own
# folder, anything else jumps past that count; then the finger. Run for real
# in test_pam_face_tries.sh.
want_face='auth [success=ok default=6] pam_listfile.so item=user sense=allow onerr=fail file=/run/hyprnux-login/face-users
auth [success=ok auth_err=4 default=5] pam_faillock.so preauth silent conf=/dev/null dir=/var/lib/hyprnux-login/face-faillock deny=5 unlock_time=0
-auth [success=17 auth_err=1 default=ignore] pam_gaze.so local
auth [default=3] pam_permit.so
auth [default=ignore] pam_faillock.so authfail silent conf=/dev/null dir=/var/lib/hyprnux-login/face-faillock deny=5 unlock_time=0
auth [auth_err=ignore default=1] pam_faillock.so preauth silent conf=/dev/null dir=/var/lib/hyprnux-login/face-faillock deny=5 unlock_time=0
auth [default=ignore] pam_echo.so Too many face tries. Use your password.'
gaze=$(auth_lines | grep -n 'pam_gaze\.so' | cut -d: -f1)
assert_eq "$(auth_lines | sed -n "$((gaze - 2)),$((gaze + 4))p" | tr -s ' ')" "$want_face" "the face's seven lines, exactly, in this order"
assert_eq "$((gaze - 2))" "$((pre + 1))" "right after preauth (a locked account is refused before any factor)"
assert_eq "$(grep -vE '^\s*(#|$)' "$PAMF" | grep -c pam_gaze)" "1" "one pam_gaze line in the whole service"
assert_false "auth_lines | grep -E 'pam_gaze' | grep -qE 'sufficient|optional'" \
    "pam_gaze is neither sufficient nor optional: only its jump lets an account in"
assert_false "auth_lines | sed -n '$((pre + 1)),${gaze}p' | grep -qE 'authfail|authsucc'" "no authfail or authsucc between preauth and the face"

echo "-- a finger at the login, per account, with its own count --"
# Between the face and the key: the greeter's skip flag, the account list, the
# finger's count, the finger (docs/hyprnux-login.md, "Signing in with a
# finger"). A match jumps to pam_permit (checked with every jump above), so
# authsucc clears both counts; a refused finger (PAM_MAXTRIES) is counted in
# the finger's own folder, anything else jumps past that count; then the key
# and the password, and only a wrong password reaches the password's authfail.
# Run for real in test_pam_finger_tries.sh.
want_finger='auth [success=7 default=ignore] pam_listfile.so item=user sense=allow onerr=fail file=/run/hyprnux-login/greeter/finger-skip quiet
auth [success=ok default=6] pam_listfile.so item=user sense=allow onerr=fail file=/run/hyprnux-login/finger-users quiet
auth [success=ok auth_err=4 default=5] pam_faillock.so preauth silent conf=/dev/null dir=/var/lib/hyprnux-login/finger-faillock deny=5 unlock_time=0
-auth [success=9 maxtries=1 default=ignore] pam_fprintd.so max-tries=1 timeout=10
auth [default=3] pam_permit.so
auth [default=ignore] pam_faillock.so authfail silent conf=/dev/null dir=/var/lib/hyprnux-login/finger-faillock deny=5 unlock_time=0
auth [auth_err=ignore default=1] pam_faillock.so preauth silent conf=/dev/null dir=/var/lib/hyprnux-login/finger-faillock deny=5 unlock_time=0
auth [default=ignore] pam_echo.so Too many fingerprint tries. Use your password.'
fp=$(auth_lines | grep -n 'pam_fprintd\.so' | cut -d: -f1)
u2f=$(auth_lines | grep -n 'pam_u2f\.so' | cut -d: -f1)
permit=$(auth_lines | grep -nE '^auth[[:space:]]+optional[[:space:]]+pam_permit\.so' | cut -d: -f1)
assert_eq "$(auth_lines | sed -n "$((fp - 3)),$((fp + 4))p" | tr -s ' ')" "$want_finger" "the finger's eight lines, exactly, in this order"
assert_true "[[ -n '$pre' && -n '$gaze' && -n '$u2f' && '$pre' -lt '$gaze' && '$gaze' -lt '$((fp - 3))' && '$((fp + 4))' -lt '$u2f' ]]" \
    "after preauth (a locked account is refused before any factor) and the face, before the key"
assert_eq "$(grep -vE '^\s*(#|$)' "$PAMF" | grep -c pam_echo)" "2" \
    "two pam_echo lines: the face's and the finger's"
# The greeter knows the finger's line by its exact text: it shows its own words for it, and never listens again then.
echo_text=$(auth_lines | sed -n "$((fp + 4))p" | sed -nE 's/^auth[[:space:]]+\[default=ignore\][[:space:]]+pam_echo\.so[[:space:]]+//p')
assert_true "[[ -n '$echo_text' ]] && grep -qF 'tooManyText: \"$echo_text\",' /usr/share/hyprnux-login/shell/modules/greeter/LoginFactors.js" \
    "the finger's text is the shipped greeter's tooManyText, exactly"
assert_eq "$(grep -vE '^\s*(#|$)' "$PAMF" | grep -c pam_fprintd)" "1" "one pam_fprintd line in the whole service"
assert_eq "$(grep -vE '^\s*(#|$)' "$PAMF" | grep -c pam_listfile)" "4" "four pam_listfile lines in the whole service (face, finger skip, finger, key)"
assert_false "auth_lines | grep -E 'pam_fprintd' | grep -qE 'sufficient|optional'" \
    "pam_fprintd is neither sufficient nor optional: only its jump lets an account in"
# No authfail or authsucc runs between preauth and the finger, nor between the
# finger and pam_permit but the finger's authfail a refused finger reaches and
# the one a wrong password reaches; after pam_permit, both authsucc.
assert_eq "$(auth_lines | sed -n "$((pre + 1)),${fp}p" | grep -E 'authfail|authsucc' | sed -E "s#^.*(authfail|authsucc).*dir=$VDIR .*\$#\\1 face#" | tr '\n' ' ')" \
    "authfail face " "between preauth and the finger, only the face's authfail (a refused face reaches it)"
assert_eq "$(auth_lines | sed -n "$((fp + 1)),$((permit - 1))p" | grep -E 'authfail|authsucc' | sed -E 's/^.*(authfail|authsucc).*dir=.*$/\1 finger/; s/^.*(authfail|authsucc)[[:space:]]*$/\1 password/' | tr '\n' ' ')" \
    "authfail finger authfail password " "between the finger and pam_permit, authfail only: the finger's, then the password's (a match jumps over both)"
assert_true "auth_lines | sed -n '$((permit + 1)),\$p' | grep -qE 'pam_faillock\\.so[[:space:]]+authsucc[[:space:]]*$'" \
    "authsucc comes after pam_permit: a finger clears the count as a password does"
assert_true "auth_lines | sed -n '$((permit + 1)),\$p' | grep -qE '^auth[[:space:]]+\\[default=ignore\\][[:space:]]+pam_faillock\\.so[[:space:]]+authsucc silent conf=/dev/null dir=$FDIR deny=0$'" \
    "and the finger's own authsucc, deny=0 (with deny=5 it keeps a held count), ignored whatever it says"
assert_true "auth_lines | sed -n '$((permit + 1)),\$p' | grep -qE '^auth[[:space:]]+\\[default=ignore\\][[:space:]]+pam_faillock\\.so[[:space:]]+authsucc silent conf=/dev/null dir=$VDIR deny=0$'" \
    "and the face's own, deny=0 too"
assert_false "[[ -e /usr/lib/pam.d/hyprnux-login-fingerprint || -e $PKG_ROOT/pam.d/hyprnux-login-fingerprint ]]" \
    "no hyprnux-login-fingerprint service"
# pam_fprintd in the package's services: hyprnux-login and hyprnux-lock-fingerprint only.
mapfile -t PKG_PAM < <( { pacman -Qlq hyprnux-login 2>/dev/null | grep -E '^/usr/lib/pam\.d/[^/]+$'; \
                          ls -1d "$PKG_ROOT"/pam.d/* 2>/dev/null; } | sort -u)
assert_true "(( ${#PKG_PAM[@]} >= 4 ))" "the package's PAM services are found (${#PKG_PAM[@]} files)"
with_fp=$(for f in "${PKG_PAM[@]}"; do grep -vE '^\s*(#|$)' "$f" | grep -q pam_fprintd && basename "$f"; done | sort -u | tr '\n' ' ')
assert_eq "$with_fp" "hyprnux-lock-fingerprint hyprnux-login " "pam_fprintd only in hyprnux-login and hyprnux-lock-fingerprint"

echo "-- hyprnux-login's auth stack, run for real: a stand-in for the keyring line leaves a mark --"
# A copy of the shipped auth lines: pam_unix becomes pam_permit (same control
# field, so the same jump), or pam_deny for the refusal case; the keyring module
# becomes a script that leaves a mark. Driven by pamtester when it exists (it is
# not in Arch's repositories), else by su as root: it runs pam_authenticate and
# pam_setcred on the service named su. NOT ESTABLISHED, to check on the first
# run: that su as root calls pam_authenticate once /etc/pam.d/su has no
# pam_rootok (the "mark expected" cases and the pam_deny case fail loudly if it
# does not). Neither driver: SKIP.
# This block replaces /etc/pam.d/su for a moment: it runs only in the throwaway
# container (the same guard as tests/lib/common.sh, repeated here because the
# damage would be a machine's own su), puts the file back after every login
# (also from a trap), and checks at the end, byte for byte with cmp, that it is
# the file it was.
SU_SAVED=""; SU_REPLACED=0
restore_su() {
    if (( SU_REPLACED == 1 )) && [[ -n $SU_SAVED && -s $SU_SAVED ]]; then
        cp -p "$SU_SAVED" /etc/pam.d/su && SU_REPLACED=0
    fi
}
trap restore_su EXIT
trap 'exit 130' INT TERM HUP
if [[ ! -f /.dockerenv || -z "${HYPRNUX_LOGIN_TEST_TOKEN:-}" \
      || "$(cat /run/hyprnux-login-test.token 2>/dev/null)" != "$HYPRNUX_LOGIN_TEST_TOKEN" ]]; then
    echo "SKIP: not in the throwaway container: the real-stack cases replace /etc/pam.d/su"
else
    DRIVER=""
    if command -v pamtester >/dev/null 2>&1; then DRIVER=pamtester
    elif command -v su >/dev/null 2>&1 && [[ -f /etc/pam.d/su ]]; then
        DRIVER=su
        SU_SAVED=$(mktemp)
        cp -p /etc/pam.d/su "$SU_SAVED"
        SU_MODE=$(stat -c '%a %U:%G' /etc/pam.d/su)
    fi
    if [[ -z $DRIVER ]]; then
        echo "SKIP: neither pamtester nor su (with /etc/pam.d/su) can drive a stack"
    else
        MARK=/run/keyring-line-ran
        MARKMOD="pam_exec.so quiet /usr/local/bin/keyring-mark"
        install -d /usr/local/bin
        cat > /usr/local/bin/keyring-mark <<'EOS'
#!/bin/sh
: > "/run/keyring-line-ran.$PAM_USER"
exit 0
EOS
        chmod 755 /usr/local/bin/keyring-mark
        build_stack() {   # build_stack OUTFILE CHECK_PATH KEYRING_MODULE_REPLACEMENT [PASSWORD_MODULE]
            {
                echo '#%PAM-1.0'
                auth_lines | sed -e "s#pam_unix\\.so.*#${4:-pam_permit.so}#" \
                                 -e "s#/usr/lib/hyprnux-login/keyring-at-login#$2#" \
                                 -e "s#pam_gnome_keyring\\.so#$3#"
                echo 'account required pam_permit.so'
                echo 'session required pam_permit.so'
            } > "$1"
        }
        drive() {  # drive STACKFILE USER -> the exit status of one login's auth phase
            local rc=1
            if [[ $DRIVER == pamtester ]]; then
                cp "$1" /etc/pam.d/keytest; pamtester keytest "$2" authenticate setcred >/dev/null 2>&1; rc=$?
                rm -f /etc/pam.d/keytest
            else
                cp "$1" /etc/pam.d/su
                su -s /bin/true "$2" </dev/null >/dev/null 2>&1; rc=$?
                restore_su
            fi
            echo "$rc"
        }
        useradd -m -s /bin/bash pamkruser 2>/dev/null || true
        grep -q '^/bin/bash$' /etc/shells || echo /bin/bash >> /etc/shells
        stack_run() {  # stack_run LABEL CHECK_SCRIPT KEYRING_MODULE EXPECT_RC(0|refused) EXPECT_MARK(yes|no) [PASSWORD_MODULE] [STOP_MESSAGE]
            local label=$1 check=$2 module=$3 want_rc=$4 want_mark=$5 pwmod=${6:-pam_permit.so} stop=${7:-} f rc
            faillock --user pamkruser --reset 2>/dev/null || true
            f=$(mktemp); build_stack "$f" "$check" "$module" "$pwmod"; rm -f "$MARK.pamkruser"
            # drive runs in a subshell ($( )): the flag that arms the trap is set here, in the parent
            [[ $DRIVER == su ]] && SU_REPLACED=1
            rc=$(drive "$f" pamkruser); restore_su; rm -f "$f"
            faillock --user pamkruser --reset 2>/dev/null || true
            if [[ $want_rc == 0 ]]; then
                [[ -n $stop && $rc != 0 ]] && echo "  STOP  - $stop"
                assert_eq "$rc" "0" "$label: the login's auth phase ends with 0"
            else
                assert_true "[[ '$rc' != 0 ]]" "$label: the login's auth phase is refused (exit $rc)"
            fi
            if [[ $want_mark == yes ]]; then assert_file_exists "$MARK.pamkruser" "$label: the keyring line ran"
            else assert_file_absent "$MARK.pamkruser" "$label: the keyring line was jumped over or never reached"; fi
        }
        put_check() { printf '#!/bin/sh\nexit %s\n' "$1" > /usr/local/bin/keyring-check; chmod 755 /usr/local/bin/keyring-check; }
        # The check answers 1 (no setting): the line runs. 0: it is jumped over. Anything else: it runs.
        put_check 1;  stack_run "the check answers 1"   /usr/local/bin/keyring-check "$MARKMOD" 0 yes
        put_check 0;  stack_run "the check answers 0"   /usr/local/bin/keyring-check "$MARKMOD" 0 no
        put_check 70; stack_run "the check answers 70"  /usr/local/bin/keyring-check "$MARKMOD" 0 yes
        printf '#!/bin/sh\nkill -9 $$\n' > /usr/local/bin/keyring-check; chmod 755 /usr/local/bin/keyring-check
        stack_run "the check is killed"                 /usr/local/bin/keyring-check "$MARKMOD" 0 yes
        stack_run "the check is missing"                /usr/local/bin/no-such-check "$MARKMOD" 0 yes
        # gnome-keyring not installed: the dashed line names a module that is not there. A login must still
        # pass, with the check answering 0 (the jump goes past the end of the stack) and answering 1.
        STOPMSG="a [success=1] jump over a -auth line whose module is missing refuses the login: this stack would lock out every login on a machine without gnome-keyring: DO NOT SHIP"
        put_check 0; stack_run "no keyring module, the check answers 0" /usr/local/bin/keyring-check pam_no_such_module.so 0 no pam_permit.so "$STOPMSG"
        put_check 1; stack_run "no keyring module, the check answers 1" /usr/local/bin/keyring-check pam_no_such_module.so 0 no pam_permit.so "$STOPMSG"
        # A refused password stays refused: pam_unix is replaced by pam_deny (same control field), and a check
        # that answers 0 or 1 changes nothing; the check line is after the die and is never reached.
        put_check 0; stack_run "pam_deny in place of pam_unix, the check answers 0" /usr/local/bin/keyring-check "$MARKMOD" refused no pam_deny.so
        put_check 1; stack_run "pam_deny in place of pam_unix, the check answers 1" /usr/local/bin/keyring-check "$MARKMOD" refused no pam_deny.so
        # The real script, through the real stack: no setting, then a false. (No /etc tier file in the container.)
        rm -f /etc/hyprnux-shell/config.json; rmdir /etc/hyprnux-shell 2>/dev/null || true
        rm -rf /home/pamkruser/.config; install -d -o pamkruser -g pamkruser /home/pamkruser/.config/hyprnux-shell
        stack_run "the real script, no setting"                  "$KAL" "$MARKMOD" 0 yes
        printf '%s' '{"keyring":{"openAtLogin":false}}' > /home/pamkruser/.config/hyprnux-shell/config.json
        chown pamkruser:pamkruser /home/pamkruser/.config/hyprnux-shell/config.json
        stack_run "the real script, the setting says closed"     "$KAL" "$MARKMOD" 0 no
        # A locked account (pam_faillock: deny = 3, unlock_time = 600 by default): the shipped auth lines, the
        # password line a script that leaves a mark and refuses. Three wrong passwords lock the account; the
        # fourth try is refused by preauth before the password line and says why in the two lines the greeter
        # recognises (components/auth/FailureMessage.js). The same stack with preauth back to required (the
        # mutant) still reaches the password line. Neither counts the try: authfail writes nothing while the
        # account is locked.
        echo "-- a locked account, run for real: refused before the password --"
        PWMARK=/run/password-line-ran.pamkruser
        printf '#!/bin/sh\n: > "/run/password-line-ran.$PAM_USER"\nexit 1\n' > /usr/local/bin/pw-mark
        chmod 755 /usr/local/bin/pw-mark
        install -d -m 0755 /run/faillock
        put_check 1
        lock_try() {  # lock_try STACKFILE -> the exit status; what the driver printed is in /run/lock-try.out
            local rc=1
            rm -f "$PWMARK"
            if [[ $DRIVER == pamtester ]]; then
                cp "$1" /etc/pam.d/keytest; pamtester keytest pamkruser authenticate >/run/lock-try.out 2>&1; rc=$?
                rm -f /etc/pam.d/keytest
            else
                SU_REPLACED=1; cp "$1" /etc/pam.d/su
                su -s /bin/true pamkruser </dev/null >/run/lock-try.out 2>&1; rc=$?
                restore_su
            fi
            echo "$rc"
        }
        failures() { faillock --user pamkruser 2>/dev/null | grep -cE '[[:space:]]V$'; }
        faillock --user pamkruser --reset 2>/dev/null || true
        LF=$(mktemp); build_stack "$LF" /usr/local/bin/keyring-check "$MARKMOD" "pam_exec.so quiet /usr/local/bin/pw-mark"
        for n in 1 2 3; do
            rc=$(lock_try "$LF")
            assert_true "[[ '$rc' != 0 && -e '$PWMARK' ]]" "wrong password $n: the password line ran and refused"
        done
        assert_eq "$(failures)" "3" "three failures counted: the account is locked"
        rc=$(lock_try "$LF")
        assert_true "[[ '$rc' != 0 ]]" "locked: the fourth try is refused (exit $rc)"
        assert_file_absent "$PWMARK" "locked: the password line is never reached"
        assert_eq "$(failures)" "3" "locked: the try is not counted"
        assert_true "grep -qxE 'The account is locked due to 3 failed logins?\\.' /run/lock-try.out" \
            "PAM says the account is locked, in the words the greeter recognises"
        assert_true "grep -qxE '\\(([0-9]+) minutes? left to unlock\\)' /run/lock-try.out" \
            "and the minutes left, in the words the greeter recognises"
        sed -i -E 's/^auth[[:space:]]+requisite([[:space:]]+pam_faillock\.so[[:space:]]+preauth)/auth required\1/' "$LF"
        assert_true "grep -qE '^auth required[[:space:]]+pam_faillock\.so[[:space:]]+preauth' '$LF'" "mutant: preauth is required again"
        rc=$(lock_try "$LF")
        assert_true "[[ '$rc' != 0 && -e '$PWMARK' ]]" \
            "mutant caught: with required, the locked account is still asked for the password"
        assert_eq "$(failures)" "3" "mutant: that try is not counted either (authfail writes nothing while locked)"
        rm -f "$LF" "$PWMARK" /run/lock-try.out /usr/local/bin/pw-mark
        faillock --user pamkruser --reset 2>/dev/null || true
        rm -f /usr/local/bin/keyring-check /usr/local/bin/keyring-mark "$MARK.pamkruser"
        restore_su
        if [[ $DRIVER == su ]]; then
            assert_true "cmp -s '$SU_SAVED' /etc/pam.d/su" "/etc/pam.d/su is the file it was before the block, byte for byte (cmp)"
            assert_eq "$(stat -c '%a %U:%G' /etc/pam.d/su)" "$SU_MODE" "/etc/pam.d/su keeps its mode and owner"
            rm -f "$SU_SAVED"; SU_SAVED=""
        fi
    fi
fi

if command -v pamtester >/dev/null 2>&1; then
    useradd -m -s /bin/bash pamtestuser 2>/dev/null || true
    echo 'pamtestuser:pamtestuserpw' | chpasswd
    faillock --user pamtestuser --reset 2>/dev/null || true

    echo "-- pamtester: hyprnux-login account phase denies root (uid 0) --"
    assert_false "pamtester hyprnux-login root acct_mgmt >/tmp/pt-root.log 2>&1" \
        "account phase denies root"

    echo "-- pamtester: hyprnux-login account phase allows a uid>=1000 account --"
    assert_true "pamtester hyprnux-login pamtestuser acct_mgmt >/tmp/pt-user.log 2>&1" \
        "account phase allows pamtestuser"

    echo "-- pamtester: hyprnux-login-greeter account phase denies a non-greeter user --"
    assert_false "pamtester hyprnux-login-greeter pamtestuser acct_mgmt >/tmp/pt-notgreeter.log 2>&1" \
        "hyprnux-login-greeter denies a non-greeter account"
else
    echo "SKIP: pamtester not installed, syntax-only checks above still ran"
fi

summary

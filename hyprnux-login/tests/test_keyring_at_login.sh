#!/bin/bash
# hyprnux-login tests: keyring-at-login, the script pam_exec runs in
# the auth stack. Exit 0 only when the account's own setting (or, failing
# that, the computer's default) says the login keyring stays closed; every
# other input gives 1. Runs as root in the throwaway container
# (tests/lib/common.sh refuses to start anywhere else).
#
# The script is always run by its path, as pam_exec does, never as
# "bash keyring-at-login": its first line is "#!/bin/bash -p" and only a run by
# path keeps that option.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

S=/usr/lib/hyprnux-login/keyring-at-login
USERFILE=/home/ktuser/.config/hyprnux-shell/config.json
SYSFILE=/etc/hyprnux-shell/config.json

# Run the script the way pam_exec does: by its path, PAM_USER set, nothing else
# of use, stdin and outputs thrown away. Prints its exit status.
run() { env -i PATH=/usr/bin PAM_USER="$1" "$S" </dev/null >/dev/null 2>&1; echo $?; }
put() {  # put FILE CONTENT [OWNER]: a settings file, written by root, handed to OWNER
    install -d -m 755 "$(dirname "$1")"
    printf '%s' "$2" > "$1"
    chown "${3:-ktuser}:${3:-ktuser}" "$1"
}
reset_user() { rm -rf /home/ktuser/.config /home/ktuser/other; install -d -o ktuser -g ktuser /home/ktuser/.config /home/ktuser/other; rm -rf /etc/hyprnux-shell; }
# want LABEL CODE [ACCOUNT]: ktuser when ACCOUNT is not given; an ACCOUNT given empty ("") stays empty.
want() { assert_eq "$(run "${3-ktuser}")" "$2" "$1"; }
code() { grep -vE '^[[:space:]]*#' "$S"; }   # the script without its comment lines

# >>> writes_found
# writes_found TRACE: prints, whole, every line of a strace -f output that
# creates, writes, renames, removes or changes a file; rc 0 when it printed one.
# execve lines are traced only to tell which program made a line: their
# arguments are free text, so they are left out by the call, never by a path.
# One more line is left out, whole, anchored from the pid to the errno: the
# probe of the controlling terminal that every bash makes when it starts
# (openat of /dev/tty, O_RDWR|O_NONBLOCK), FAILED with ENXIO (no terminal,
# stdin is /dev/null): it opens nothing. The same call that succeeds, or with
# any other flag, or on any other path, is still found.
writes_found() {
    grep -v -E '^[0-9]+ +execve\(' "$1" \
        | grep -v -E '^[0-9]+ +openat\(AT_FDCWD, "/dev/tty", O_RDWR\|O_NONBLOCK\) += -1 ENXIO ' \
        | grep -E 'O_(WRONLY|RDWR|CREAT)|unlink|rename|mkdir|symlink|link|chmod|chown|truncate' \
        | grep -v '/dev/null' | grep -v '/dev/log'
}
# <<< writes_found

echo "-- the script is shipped as root's, executable, with the privileged-mode first line --"
assert_file_exists "$S" "keyring-at-login installed"
assert_eq "$(stat -c '%a %U' "$S")" "755 root" "mode 755, owned by root"
assert_true "bash -n '$S'" "it parses"
assert_eq "$(head -n1 "$S")" '#!/bin/bash -p' "the first line is exactly #!/bin/bash -p"
assert_eq "$(code | grep -c 'exit 0')" "1" "one place in the code exits 0"
assert_eq "$(code | grep -c '&& closed$')" "1" "one line reaches it, when the answer is off"
assert_eq "$(code | grep -c '/usr/bin/timeout -k 1 "\$NSS_WAIT" /usr/bin/getent passwd')" "1" "getent runs under timeout -k 1 2"
assert_eq "$(code | grep '/usr/bin/getent' | grep -vc '/usr/bin/timeout')" "0" "no getent outside timeout"
assert_eq "$(code | grep -c '/usr/bin/timeout -k 1 "\$NSS_WAIT" /usr/bin/logger')" "1" "logger runs under timeout -k 1 2"
assert_eq "$(code | grep '/usr/bin/logger' | grep -vc '/usr/bin/timeout')" "0" "no logger outside timeout"
assert_eq "$(code | grep -c 'NSS_WAIT=2')" "1" "that timeout is 2 seconds"

useradd -m -s /bin/bash ktuser 2>/dev/null || true
useradd -r -u 997 -m -s /bin/bash ktsys 2>/dev/null || true
useradd -M -d /home/ktnohome -s /bin/bash ktnohome 2>/dev/null || true
assert_true "(( \$(id -u ktuser) >= 1000 ))" "the test account has a uid of 1000 or more"
assert_eq "$(id -u ktsys 2>/dev/null)" "997" "the system test account has uid 997"
assert_true "(( \$(id -u ktnohome) >= 1000 )) && [[ ! -e /home/ktnohome ]]" "the third test account has a uid of 1000 or more and no home folder (a home not mounted yet)"

echo "-- the account's own child: setpriv with the script's own options, read back from /proc --"
# The options are taken from the script's text, not typed again here, so a change
# there is what this checks. Only "$uid" and "$gid" are replaced, by the account's.
assert_eq "$(code | grep -c '/usr/bin/setpriv')" "1" "the script names setpriv once"
raw=$(code | awk '/\/usr\/bin\/setpriv/ { f = 1 } f { print } f && /--no-new-privs/ { exit }' \
        | sed -e 's#/usr/bin/setpriv##' -e 's/\\$//' | tr -s ' \n' '  ')
raw=$(echo $raw)   # trims and squeezes
assert_eq "$raw" '--reuid="$uid" --regid="$gid" --clear-groups --inh-caps=-all --no-new-privs' \
    "the options are --reuid --regid --clear-groups --inh-caps=-all --no-new-privs"
kuid=$(id -u ktuser); kgid=$(id -g ktuser)
opts=${raw//'"$uid"'/$kuid}; opts=${opts//'"$gid"'/$kgid}
status=$(env -i PATH=/usr/bin /usr/bin/setpriv $opts /usr/bin/cat /proc/self/status 2>&1)
field() { awk -F'\t' -v k="$1:" '$1 == k { print $2 (NF > 2 ? " " $3 : "") (NF > 3 ? " " $4 : "") (NF > 4 ? " " $5 : "") }' <<<"$status"; }
assert_eq "$(field Uid)" "$kuid $kuid $kuid $kuid" "the four uid fields are the account's"
assert_eq "$(field Gid)" "$kgid $kgid $kgid $kgid" "the four gid fields are the account's"
assert_eq "$(field CapInh)" "0000000000000000" "no inheritable capability"
assert_eq "$(field CapPrm)" "0000000000000000" "no permitted capability"
assert_eq "$(field CapEff)" "0000000000000000" "no effective capability"
assert_eq "$(field CapAmb)" "0000000000000000" "no ambient capability"
assert_eq "$(field NoNewPrivs)" "1" "no_new_privs is set"
assert_eq "$(field Groups | tr -d ' ')" "" "no supplementary group"

echo "-- no file, or nothing that says closed: the keyring stays open (exit 1) --"
reset_user
want "no file at all" 1
put "$USERFILE" '{"keyring":{"openAtLogin":true}}'
want "explicit true" 1
put "$USERFILE" '{"bar":{"height":32}}'
want "the key is absent" 1
put "$USERFILE" '{"keyring":{"openAtLogin":"false"}}'
want "the text \"false\" is not false" 1
put "$USERFILE" '{"keyring":{"openAtLogin":0}}'
want "0 is not false" 1
put "$USERFILE" '{"keyring":{"openAtLogin":null}}'
want "null is not false" 1
put "$USERFILE" '{"keyring":"closed"}'
want "keyring is a text" 1
put "$USERFILE" '[{"keyring":{"openAtLogin":false}}]'
want "the top level is a list" 1
put "$USERFILE" 'false'
want "the top level is the value false" 1
put "$USERFILE" '{"keyring":{"openAtLogin":false}'
want "malformed JSON (a brace is missing)" 1
put "$USERFILE" ''
want "an empty file" 1
put "$USERFILE" $'\xff\xfe{"keyring":{"openAtLogin":false}}'
want "bytes that are no JSON" 1
put "$USERFILE" '{"keyring":{"openAtLogin":false}} x'
want "a closed setting followed by junk (Settings reads the file as invalid)" 1
put "$USERFILE" '{"keyring":{"openAtLogin":false}}{"keyring":{"openAtLogin":false}}'
want "two objects one after the other" 1
chmod 000 "$USERFILE"
want "a file the account cannot read (mode 000)" 1
rm -f "$USERFILE"   # put rewrites in place and would keep mode 000 for the cases below

echo "-- closed: only an explicit false (exit 0) --"
put "$USERFILE" '{"keyring":{"openAtLogin":false}}'
want "explicit false" 0
put "$USERFILE" '{
  "bar": { "height": 32 },
  "keyring": { "openAtLogin": false }
}'
want "false next to other keys, indented" 0

echo "-- the size cap (1 MiB): a bigger file is not read, even when it says false first --"
{ printf '{"keyring":{"openAtLogin":false},"pad":"'; head -c 1100000 /dev/zero | tr '\0' 'a'; printf '"}'; } > "$USERFILE"
chown ktuser:ktuser "$USERFILE"
want "a file over the cap" 1
{ printf '{"keyring":{"openAtLogin":false},"pad":"'; head -c 900000 /dev/zero | tr '\0' 'a'; printf '"}'; } > "$USERFILE"
want "a file under the cap" 0

echo "-- links: followed only when they end inside the account's home --"
reset_user
put /home/ktuser/other/real.json '{"keyring":{"openAtLogin":false}}'
install -d -o ktuser -g ktuser /home/ktuser/.config/hyprnux-shell
ln -s /home/ktuser/other/real.json "$USERFILE"; chown -h ktuser:ktuser "$USERFILE"
want "a link to a file in the home" 0
rm -f "$USERFILE"
printf '%s' '{"keyring":{"openAtLogin":false}}' > /tmp/outside.json; chmod 644 /tmp/outside.json
# Owned by the account itself: only the "ends inside the home" check may refuse it, not the owner check.
chown ktuser:ktuser /tmp/outside.json
ln -s /tmp/outside.json "$USERFILE"; chown -h ktuser:ktuser "$USERFILE"
want "a link to a readable file outside the home" 1
rm -f "$USERFILE"
ln -s "$USERFILE" "$USERFILE"
want "a link to itself" 1
rm -f "$USERFILE"
rm -rf /home/ktuser/.config
mkdir -p /tmp/elsewhere/hyprnux-shell; printf '%s' '{"keyring":{"openAtLogin":false}}' > /tmp/elsewhere/hyprnux-shell/config.json
chmod -R a+rX /tmp/elsewhere
chown -R ktuser:ktuser /tmp/elsewhere   # the account's own files: only the home-prefix check may refuse them
ln -s /tmp/elsewhere /home/ktuser/.config; chown -h ktuser:ktuser /home/ktuser/.config
want ".config itself is a link out of the home" 1
rm -f /home/ktuser/.config

echo "-- things that are no regular file, and files of someone else --"
reset_user
install -d -o ktuser -g ktuser /home/ktuser/.config/hyprnux-shell
mkdir "$USERFILE"; chown ktuser:ktuser "$USERFILE"
want "a folder" 1
rmdir "$USERFILE"
mkfifo "$USERFILE"; chown ktuser:ktuser "$USERFILE"
start=$SECONDS
want "a pipe nobody writes to" 1
assert_true "(( SECONDS - start <= 5 ))" "a pipe does not hold the login (took $((SECONDS - start)) s)"
rm -f "$USERFILE"
put "$USERFILE" '{"keyring":{"openAtLogin":false}}' root
want "a file owned by root in the account's folder" 1

echo "-- the computer's tier (an administrator's default, root's file, read only when the account's has no say) --"
reset_user
put "$SYSFILE" '{"keyring":{"openAtLogin":false}}' root
want "the computer's file says false, the account's file is absent" 0
put "$USERFILE" '{"keyring":{"openAtLogin":true}}'
want "the account says true: it wins" 1
put "$USERFILE" '{"bar":{}}'
want "the account's file has no say: the computer's false counts" 0
put "$SYSFILE" '{"keyring":{"openAtLogin":false}}' ktuser
want "the computer's file owned by the account is ignored" 1
rm -rf /etc/hyprnux-shell

echo "-- a home that is not there (not mounted yet at the auth step) --"
reset_user
want "no home folder, no setting anywhere: open" 1 ktnohome
put "$SYSFILE" '{"keyring":{"openAtLogin":false}}' root
want "no home folder, the administrator's default says false: the default counts" 0 ktnohome
rm -rf /etc/hyprnux-shell

echo "-- who it answers for --"
reset_user
put "$USERFILE" '{"keyring":{"openAtLogin":false}}'
put /root/.config/hyprnux-shell/config.json '{"keyring":{"openAtLogin":false}}' root
want "root, with a false file of its own" 1 root
want "an account under uid 1000" 1 ktsys
want "an unknown account" 1 nosuchaccount
want "an empty name" 1 ""
want "a name with a slash" 1 "../ktuser"
want "a name with a space" 1 "kt user"
want "a name with a capital" 1 "Ktuser"
want "a name that starts with a dash" 1 "-ktuser"
want "a name of 33 letters" 1 "$(printf 'a%.0s' {1..33})"
want "the same file, the right account" 0 ktuser
assert_eq "$(env -i PATH=/usr/bin "$S" </dev/null >/dev/null 2>&1; echo $?)" 1 "PAM_USER unset"

echo "-- it writes nothing --"
if command -v strace >/dev/null 2>&1; then
    # One trace per way through the script, each with the same check: the setting
    # says false (closed: the journal line through logger, exit 0), and no file at
    # all (keep_open, exit 1). execve is traced too, so that a line found can be put
    # down to its program: the lines found, and the execve lines of their pids, are
    # printed whole before the check.
    trace_case() {  # trace_case LABEL CODE
        local out found pid rc
        out=$(mktemp)
        env -i PATH=/usr/bin PAM_USER=ktuser strace -f -qq -o "$out" \
            -e trace=execve,openat,open,creat,unlink,unlinkat,rename,renameat,renameat2,mkdir,mkdirat,symlink,symlinkat,link,linkat,chmod,fchmodat,chown,fchownat,truncate \
            "$S" </dev/null >/dev/null 2>&1
        rc=$?
        assert_eq "$rc" "$2" "$1: the script answers $2 under strace"
        assert_eq "$(grep -E '^[0-9]+ +<\.\.\. execve resumed>' "$out" | grep -c -v -E '^[0-9]+ +<\.\.\. execve resumed>\) += ')" "0" \
            "$1: no '<... execve resumed>' line carries arguments"
        found=$(writes_found "$out")
        if [[ -n $found ]]; then
            printf '%s\n' "$found" | sed 's/^/  trace: /'
            for pid in $(printf '%s\n' "$found" | awk '{ print $1 }' | sort -u); do
                grep -E "^$pid +(execve\(|<\.\.\. execve resumed>)" "$out" | sed 's/^/  execve: /'
            done
        fi
        assert_eq "$(printf '%s' "$found" | grep -c .)" "0" "$1: no file is created, written, renamed, removed or changed"
        rm -f "$out"
    }
    reset_user
    put "$USERFILE" '{"keyring":{"openAtLogin":false}}'
    trace_case "the setting says false (closed, the journal line)" 0
    reset_user
    trace_case "no file at all (open)" 1
else
    echo "SKIP: strace not installed"
fi

# Leave the container as the next test expects it.
rm -rf /etc/hyprnux-shell

summary

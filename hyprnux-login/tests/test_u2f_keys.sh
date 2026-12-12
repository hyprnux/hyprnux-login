#!/bin/bash
# hyprnux-login tests: u2f-keys, the root helper that writes
# /etc/hyprnux/u2f/<account> for the Security key page. Run as root in the
# test container: every refusal leaves the file as it was, every write is
# root:root 0644 and one line pam_u2f reads.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

H=/usr/lib/hyprnux-login/u2f-keys
POLICY=/usr/share/polkit-1/actions/org.hyprnux.login.u2f-keys.policy
D=/etc/hyprnux/u2f
A=keyalice; B=keybob; S=keysys
for a in "$A" "$B"; do useradd -m -s /bin/bash "$a" 2>/dev/null || true; done
useradd -r -s /usr/bin/nologin "$S" 2>/dev/null || true
uid_a=$(id -u "$A"); uid_b=$(id -u "$B")
F=$D/$A

# key: a fresh credential, "<kh> <pk>": a 64-byte handle and an ES256 point x||y.
key() {
    local pk
    pk=$(openssl ecparam -name prime256v1 -genkey -noout | openssl ec -pubout -outform DER 2>/dev/null | tail -c 64 | base64 -w0)
    echo "$(head -c 64 /dev/urandom | base64 -w0) $pk"
}
# h ARGS...: the helper's exit status (its stderr in $OUT).
OUT=/tmp/u2f-keys.err
h() { "$H" "$@" 2>"$OUT"; echo $?; }
add() { h u2f-v1 add "$A" "$1" "$2" es256 +presence+pin; }
sum() { if [[ -e $F || -L $F ]]; then sha256sum < "$F" 2>/dev/null || echo unreadable; else echo absent; fi; }
temps() { find "$D" -maxdepth 1 -name '.u2f-keys.*' | wc -l; }
reset() { rm -f "$D"/* "$D"/.u2f-keys.* 2>/dev/null; chown root:root "$D" /etc/hyprnux; chmod 0755 "$D" /etc/hyprnux; }

echo "-- installed --"
assert_eq "$(stat -c '%a %U:%G' "$H")" "755 root:root" "the helper is root's, 755"
assert_eq "$(stat -c '%a %U:%G' "$POLICY")" "644 root:root" "its polkit action is installed"
assert_true "grep -q '<allow_active>auth_self</allow_active>' $POLICY" "the caller's own password, every time (auth_self)"
assert_false "grep -qE 'auth_self_keep|auth_admin_keep|>yes<' $POLICY" "never kept, never without a password"
assert_eq "$(grep -c '<allow_any>no</allow_any>\|<allow_inactive>no</allow_inactive>' "$POLICY")" "2" "no remote or inactive caller"
assert_true "grep -q 'exec.path\">/usr/lib/hyprnux-login/u2f-keys<' $POLICY" "bound to the helper's path"
assert_eq "$(stat -c '%a %U:%G' "$D")" "755 root:root" "$D is root's, 0755"

read -r kh1 pk1 <<<"$(key)"; read -r kh2 pk2 <<<"$(key)"; read -r kh3 pk3 <<<"$(key)"

echo "-- arguments --"
reset
assert_eq "$(h)" "2" "no argument: 2"
assert_eq "$(h u2f-v2 add "$A" "$kh1" "$pk1" es256 +presence+pin)" "2" "another contract tag: 2"
assert_eq "$(h u2f-v1 add "$A" "$kh1" "$pk1" es256)" "2" "add with a missing argument: 2"
assert_eq "$(h u2f-v1 add "$A" "$kh1" "$pk1" es256 +presence+pin x)" "2" "add with one too many: 2"
assert_eq "$(h u2f-v1 remove "$A")" "2" "remove with no key: 2"
assert_eq "$(h u2f-v1 list "$A")" "2" "an unknown operation: 2"
assert_eq "$(setpriv --reuid="$A" --regid="$A" --init-groups "$H" u2f-v1 add "$A" "$kh1" "$pk1" es256 +presence+pin 2>/dev/null; echo $?)" "3" "not root: 3"

echo "-- the account --"
for bad in Bad '../etc' 'a:b' '' 'x y' "$(printf 'a%.0s' {1..33})"; do
    assert_eq "$(h u2f-v1 add "$bad" "$kh1" "$pk1" es256 +presence+pin)" "4" "account '$bad': 4"
done
assert_eq "$(h u2f-v1 add nosuchaccount "$kh1" "$pk1" es256 +presence+pin)" "4" "an account that doesn't exist: 4"
assert_eq "$(h u2f-v1 add root "$kh1" "$pk1" es256 +presence+pin)" "4" "root: 4"
assert_eq "$(h u2f-v1 add "$S" "$kh1" "$pk1" es256 +presence+pin)" "4" "a system account: 4"
assert_eq "$(PKEXEC_UID=$uid_b h u2f-v1 add "$A" "$kh1" "$pk1" es256 +presence+pin)" "4" "under pkexec, another account than the caller's: 4"
assert_eq "$(PKEXEC_UID=0 h u2f-v1 add "$A" "$kh1" "$pk1" es256 +presence+pin)" "4" "under pkexec from root, still the caller's account only: 4"
assert_eq "$(PKEXEC_UID=$uid_b h u2f-v1 remove "$A" "$kh1")" "4" "under pkexec, removing another account's key: 4"
assert_eq "$(sum)" "absent" "nothing written by a refused account"

echo "-- the new key --"
short=$(head -c 15 /dev/urandom | base64 -w0); long=$(head -c 1024 /dev/urandom | base64 -w0)
urlsafe=$(tr '+/' '-_' <<<"$kh1"); [[ $urlsafe == "$kh1" ]] && urlsafe="${kh1%?}-"
for bad in "$short" "$long" "${kh1%=}" "$urlsafe" "not base64!" "$kh1 " "AAAAAAAAAAAAAAAAAAAAAB=="; do
    assert_eq "$(add "$bad" "$pk1")" "5" "key handle '${bad:0:12}…' (${#bad} chars): 5"
done
pk65=$( (printf '\x04'; printf '%s' "$pk1" | base64 -d) | base64 -w0)
pk63=$(printf '%s' "$pk1" | base64 -d | head -c 63 | base64 -w0)
for bad in "$pk65" "$pk63" "x$pk1" ""; do
    assert_eq "$(add "$kh1" "$bad")" "6" "public key of ${#bad} chars (65 bytes with 04, 63 bytes, junk): 6"
done
for cose in eddsa rs256 ES256 ""; do
    assert_eq "$(h u2f-v1 add "$A" "$kh1" "$pk1" "$cose" +presence+pin)" "7" "type '$cose': 7"
done
for o in +presence+verification+pin +presence+verification +presence +pin +pin+presence "" "+presence+pin "; do
    assert_eq "$(h u2f-v1 add "$A" "$kh1" "$pk1" es256 "$o")" "8" "options '$o': 8"
done
assert_eq "$(sum)" "absent" "nothing written by a refused key"

echo "-- add, then add again, then remove --"
reset
assert_eq "$(PKEXEC_UID=$uid_a add "$kh1" "$pk1")" "0" "the caller adds a key to their own account"
assert_eq "$(stat -c '%F %a %U:%G' "$F")" "regular file 644 root:root" "the file is root:root 0644"
assert_eq "$(cat "$F")" "$A:$kh1,$pk1,es256,+presence+pin" "one line: account, then the key's four fields"
assert_eq "$(wc -l < "$F") $(tail -c 1 "$F" | od -An -c | tr -d ' ')" '1 \n' "one line, ending with a line break"
assert_eq "$(add "$kh2" "$pk2")" "0" "a second key"
assert_eq "$(cat "$F")" "$A:$kh1,$pk1,es256,+presence+pin:$kh2,$pk2,es256,+presence+pin" "appended at the end of the line"
s=$(sum)
assert_eq "$(add "$kh1" "$pk3")" "9" "the same key handle again: 9"
assert_eq "$(sum)" "$s" "and the file is unchanged"
assert_eq "$(h u2f-v1 remove "$A" "$kh3")" "11" "removing a key that isn't there: 11"
assert_eq "$(sum)" "$s" "and the file is unchanged"
assert_eq "$(add "$kh3" "$pk3")" "0" "a third key"
assert_eq "$(h u2f-v1 remove "$A" "$kh2")" "0" "removing the middle one"
assert_eq "$(cat "$F")" "$A:$kh1,$pk1,es256,+presence+pin:$kh3,$pk3,es256,+presence+pin" "the others stay, in order"
assert_eq "$(h u2f-v1 remove "$A" "$kh1")$(h u2f-v1 remove "$A" "$kh3")" "00" "removing the last two"
assert_eq "$(sum)" "absent" "the last key gone: the file is gone"
assert_eq "$(h u2f-v1 remove "$A" "$kh1")" "11" "removing from no file: 11"
assert_eq "$(temps)" "0" "no temporary file left"

echo "-- 24 keys at most --"
reset
for i in $(seq 24); do read -r k p <<<"$(key)"; r=$(add "$k" "$p"); [[ $r == 0 ]] || break; done
assert_eq "$r" "0" "24 keys are added"
assert_eq "$(tr ':' '\n' < "$F" | tail -n +2 | wc -l)" "24" "24 keys in the file"
s=$(sum)
assert_eq "$(add "$kh1" "$pk1")" "10" "a 25th: 10"
assert_eq "$(sum)" "$s" "and the file is unchanged"

echo "-- keys already there are kept byte for byte, whatever their options --"
reset
ed=$(head -c 32 /dev/urandom | base64 -w0)
planted="$A:$kh2,$pk2,es256,+presence+verification:$kh3,$ed,eddsa,:$kh1,$pk1,es256,+verification+pin"
printf '%s' "$planted" > "$F"; chmod 0644 "$F"
read -r k4 p4 <<<"$(key)"
assert_eq "$(add "$k4" "$p4")" "0" "add next to +verification and EdDSA keys (no line break at the end)"
assert_eq "$(cat "$F")" "$planted:$k4,$p4,es256,+presence+pin" "they are kept as they were, the new key last"
assert_eq "$(h u2f-v1 remove "$A" "$kh3")" "0" "remove the EdDSA one"
assert_eq "$(cat "$F")" "$A:$kh2,$pk2,es256,+presence+verification:$kh1,$pk1,es256,+verification+pin:$k4,$p4,es256,+presence+pin" "the others kept byte for byte"

echo "-- a file it can't trust is refused, never rewritten --"
good="$A:$kh1,$pk1,es256,+presence+pin"
plant() { reset; printf '%s\n' "$good" > "$F"; chmod 0644 "$F"; }
read -r k5 p5 <<<"$(key)"
check13() { # WHAT
    local s; s=$(sum)
    assert_eq "$(add "$k5" "$p5")" "13" "$1: add refused, 13"
    assert_eq "$(h u2f-v1 remove "$A" "$kh1")" "13" "$1: remove refused, 13"
    assert_eq "$(sum)" "$s" "$1: left as it was"
}
plant; chown "$A" "$F"; check13 "owned by the account"
plant; chmod 0664 "$F"; check13 "writable by its group"
plant; chmod 0666 "$F"; check13 "writable by others"
plant; rm -f "$F"; echo "$good" > /root/u2f-elsewhere; chmod 0644 /root/u2f-elsewhere; ln -s /root/u2f-elsewhere "$F"
s2=$(sha256sum < /root/u2f-elsewhere)
check13 "a symbolic link"
assert_eq "$(sha256sum < /root/u2f-elsewhere)" "$s2" "the link's target is untouched"
assert_true "[[ -L $F ]]" "the link is still a link"
plant; rm -f "$F"; mkdir "$F"; assert_eq "$(add "$k5" "$p5")" "13" "a folder in its place: 13"; rmdir "$F"
plant; printf '%s\n%s\n' "$good" "$good" > "$F"; check13 "two lines"
plant; printf '%s\r\n' "$good" > "$F"; check13 "a carriage return"
plant; printf '%s\n' "$B:$kh1,$pk1,es256,+presence+pin" > "$F"; check13 "another account's line"
plant; printf '%s\n' "$A:$kh1,$pk1,es256" > "$F"; check13 "a key with three fields"
plant; printf '%s\n' "$A:$kh1,$pk1,es256,+presence+pin,x" > "$F"; check13 "a key with five fields"
plant; printf '%s\n' "$A:$kh1,$pk1,es256,+pin+presence" > "$F"; check13 "options out of order"
plant; printf '%s\n' "$A:$kh1,$pk1,p256,+presence" > "$F"; check13 "an unknown type"
plant; printf '%s\n' "$A:$kh1,$pk65,es256,+presence" > "$F"; check13 "an ES256 key of 65 bytes"
plant; printf '%s\n' "$A:$kh1,$pk1,es256,+presence+pin:" > "$F"; check13 "an empty key at the end"
plant; printf '%s\n' "$A:" > "$F"; check13 "the account's name alone"
plant; printf '%s\n' "$A" > "$F"; check13 "the account's name with no colon"
plant; printf '%s\n' "garbage:::" > "$F"; check13 "garbage"
plant; head -c 70000 /dev/zero | tr '\0' 'A' > "$F"; check13 "bigger than 64 KiB"
plant; { printf '%s' "$A"; for i in $(seq 25); do read -r k p <<<"$(key)"; printf ':%s,%s,es256,+presence+pin' "$k" "$p"; done; echo; } > "$F"; check13 "25 keys"
plant; : > "$F"
assert_eq "$(add "$k5" "$p5")" "0" "an empty file is no key: add writes the first"

echo "-- an unsafe folder is refused --"
check12() { # WHAT
    assert_eq "$(add "$k5" "$p5")" "12" "$1: 12"
}
plant; chmod 0775 "$D"; check12 "$D writable by its group"
plant; chmod 0777 "$D"; check12 "$D writable by everyone"
plant; chown "$A" "$D"; check12 "$D owned by an account"
plant; chmod 0777 /etc/hyprnux; check12 "/etc/hyprnux writable by everyone"
reset; mv "$D" /etc/hyprnux/u2f.real; check12 "$D missing"
ln -s /etc/hyprnux/u2f.real "$D"; check12 "$D a symbolic link"
rm "$D"; mv /etc/hyprnux/u2f.real "$D"
assert_eq "$(ls -A /etc/hyprnux/u2f.real 2>/dev/null | wc -l)" "0" "nothing written through the link"

echo "-- a write that fails leaves the old file --"
plant; s=$(sum)
assert_eq "$(ulimit -f 0; add "$k5" "$p5")" "14" "no room to write: 14"
assert_eq "$(sum)" "$s" "the old file is untouched"
assert_eq "$(temps)" "0" "no temporary file left"

echo "-- one change at a time --"
plant
flock "$D" sleep 13 &
lk=$!
sleep 0.5
assert_eq "$(add "$k5" "$p5")" "15" "another change holds the lock past 10 s: 15"
wait "$lk"
assert_eq "$(add "$k5" "$p5")" "0" "the lock released: the add goes through"

echo "-- pam_u2f reads what it wrote --"
reset
read -r k6 p6 <<<"$(key)"; read -r k7 p7 <<<"$(key)"
add "$k6" "$p6" >/dev/null; add "$k7" "$p7" >/dev/null
opts=$(sed -n 's/.*pam_u2f\.so[[:space:]]\+//p' /usr/lib/pam.d/hyprnux-lock-key)
printf '#%%PAM-1.0\nauth required pam_u2f.so %s debug debug_file=stderr\naccount required pam_permit.so\n' "$opts" > /etc/pam.d/t-u2fkeys
out=$(printf 'x\n' | timeout 60 setpriv --reuid="$A" --regid="$A" --init-groups pamtester -v t-u2fkeys "$A" authenticate 2>&1)
assert_true "grep -q 'Found 2 device(s) for user $A' <<<\"\$out\"" "pam_u2f, as the account, finds its two keys"
assert_false "grep -qiE 'too open|unable to parse|invalid|malformed' <<<\"\$out\"" "with no warning about the file"
assert_true "grep -q 'Authentication failure' <<<\"\$out\"" "and, with no key plugged in, refuses"
rm -f /etc/pam.d/t-u2fkeys
reset; rm -f /root/u2f-elsewhere

summary

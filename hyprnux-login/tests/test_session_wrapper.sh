#!/bin/bash
# hyprnux-login tests: start-hyprland-session, the user's session command.
# With the journal's socket present, Hyprland's output goes to the
# journal through systemd-cat (no banner on tty1); without it, the session
# starts as before. The greeter's built-in launch, the auto-login and the
# agreety fallback all name it. Fake start-hyprland and systemd-cat stand in
# for the real ones and are put back after.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

WRAPPER=/usr/lib/hyprnux-login/start-hyprland-session
SOCKET=/run/systemd/journal/stdout
HYPR_ARGS=/tmp/fake-start-hyprland-args
CAT_ARGS=/tmp/fake-systemd-cat-args
SAVED=$(mktemp -d)

for f in /usr/bin/start-hyprland /usr/bin/systemd-cat; do
    [[ -e "$f" ]] && cp -a "$f" "$SAVED/"
done
if [[ -e "$SOCKET" ]]; then mv "$SOCKET" "$SAVED/journal-stdout"; fi

cat > /usr/bin/start-hyprland <<'FAKE'
#!/bin/bash
echo "$*" > /tmp/fake-start-hyprland-args
FAKE
cat > /usr/bin/systemd-cat <<'FAKE'
#!/bin/bash
echo "$*" > /tmp/fake-systemd-cat-args
while [[ $# -gt 0 && "$1" != "--" ]]; do shift; done
shift
exec "$@"
FAKE
chmod 755 /usr/bin/start-hyprland /usr/bin/systemd-cat

echo "-- installed as root's, 755 --"
assert_eq "$(stat -c '%U:%G %a' "$WRAPPER")" "root:root 755" "the wrapper is root-owned, mode 755"

echo "-- without the journal's socket: the session starts as before --"
rm -f "$HYPR_ARGS" "$CAT_ARGS"
"$WRAPPER" one two
assert_eq "$(cat "$HYPR_ARGS" 2>/dev/null)" "one two" "start-hyprland runs with the same arguments"
assert_file_absent "$CAT_ARGS" "systemd-cat is not used"

echo "-- with the journal's socket: the output goes to the journal --"
mkdir -p "$(dirname "$SOCKET")"
perl -MIO::Socket::UNIX -e 'IO::Socket::UNIX->new(Type => SOCK_STREAM(), Local => $ARGV[0], Listen => 1) or die "$!\n"' "$SOCKET"
assert_true "[[ -S '$SOCKET' ]]" "a stand-in journal socket exists"
rm -f "$HYPR_ARGS" "$CAT_ARGS"
"$WRAPPER" one two
assert_eq "$(cat "$CAT_ARGS" 2>/dev/null)" "--identifier=hyprland -- /usr/bin/start-hyprland one two" "systemd-cat tags the output 'hyprland' and runs start-hyprland"
assert_eq "$(cat "$HYPR_ARGS" 2>/dev/null)" "one two" "start-hyprland runs with the same arguments"
rm -f "$SOCKET"

echo "-- every launch site names it --"
# has <file> <text>: the installed file holds <text> as is.
has() { grep -qF -- "$2" "$1"; }
RENDER=/usr/lib/hyprnux-login/render-config
LAUNCHER=/usr/lib/hyprnux-login/greeter-session
if has "$RENDER" "echo \"command = \\\"$WRAPPER\\\"\""; then pass "the auto-login [initial_session] runs the wrapper"; else fail "the auto-login [initial_session] runs the wrapper"; fi
if has "$LAUNCHER" "/usr/bin/agreety --cmd $WRAPPER <&0 &"; then pass "the agreety fallback runs the wrapper"; else fail "the agreety fallback runs the wrapper"; fi
if grep -qE 'command = .*"start-hyprland|agreety --cmd start-hyprland' "$RENDER" "$LAUNCHER"; then
    fail "no launch site runs a bare start-hyprland"
else
    pass "no launch site runs a bare start-hyprland"
fi

rm -f /usr/bin/start-hyprland /usr/bin/systemd-cat "$HYPR_ARGS" "$CAT_ARGS"
for f in start-hyprland systemd-cat; do [[ -e "$SAVED/$f" ]] && cp -a "$SAVED/$f" "/usr/bin/$f"; done
[[ -e "$SAVED/journal-stdout" ]] && mv "$SAVED/journal-stdout" "$SOCKET"
rm -rf "$SAVED"

summary

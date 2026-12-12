#!/bin/bash
# hyprnux-login tests: the greeter's polkit rule loads in the real polkitd
# (Duktape), so a syntax error can never silently drop it. The container has
# no logind, so no subject is "local" here: the allow paths are checked by
# reading the rule, the refusals by pkcheck.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

RULES=/usr/share/polkit-1/rules.d/10-hyprnux-login.rules

echo "-- the rule loads in polkitd --"
mkdir -p /run/dbus
dbus-daemon --system --fork --nopidfile >/dev/null 2>&1
/usr/lib/polkit-1/polkitd --log-level=info >/tmp/polkitd.log 2>&1 &
pk=$!
for _ in $(seq 50); do
    grep -q 'Finished loading, compiling and executing' /tmp/polkitd.log && break
    sleep 0.1
done
assert_true "grep -q 'Finished loading, compiling and executing' /tmp/polkitd.log" "polkitd finished loading its rules"
assert_false "grep -q 'Error compiling script\|Error executing script' /tmp/polkitd.log" \
    "without a script error (a missing optional rules folder is not one)"

echo "-- what the rule allows --"
assert_true "grep -q 'org.freedesktop.login1.chvt' $RULES" "console switching is handled"
assert_true "grep -q '\"/usr/bin/test\", \"-e\", \"/run/hyprnux-login/text-consoles\"' $RULES" \
    "only while render-config's marker exists"

echo "-- pkcheck: a greeter process is refused a console switch without a local session --"
touch /run/hyprnux-login/text-consoles 2>/dev/null || { mkdir -p /run/hyprnux-login && touch /run/hyprnux-login/text-consoles; }
setpriv --reuid=hyprnux-greeter --regid=hyprnux-greeter --clear-groups sleep 30 &
greeter_pid=$!
sleep 0.2
assert_eq "$(stat -c %U /proc/$greeter_pid)" "hyprnux-greeter" "the probe process runs as the greeter account"
assert_false "pkcheck --action-id org.freedesktop.login1.chvt --process $greeter_pid >/dev/null 2>&1" \
    "not local: refused even with the marker"
assert_false "pkcheck --action-id org.freedesktop.login1.set-self-linger --process $greeter_pid >/dev/null 2>&1" \
    "any other action: refused"
kill "$greeter_pid" "$pk" 2>/dev/null
rm -f /run/hyprnux-login/text-consoles

summary

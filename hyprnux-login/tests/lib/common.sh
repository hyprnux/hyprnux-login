#!/bin/bash
# hyprnux-login tests: shared assertion helpers. Sourced by every test_*.sh,
# run as root inside the throwaway test container (see run-tests.sh).
set -uo pipefail

# These tests add accounts to /etc/passwd and delete /etc/hyprnux-login,
# /run/hyprnux-login and /run/greetd.run: they must never run on a real
# machine. run-tests.sh writes a per-run token inside its container only and
# passes the same value to every test; anything else refuses to start.
if [[ ! -f /.dockerenv || -z "${HYPRNUX_LOGIN_TEST_TOKEN:-}" \
      || "$(cat /run/hyprnux-login-test.token 2>/dev/null)" != "$HYPRNUX_LOGIN_TEST_TOKEN" ]]; then
    echo "refusing to run: hyprnux-login tests only run inside the container run-tests.sh creates" >&2
    exit 2
fi

PKG_ROOT="${PKG_ROOT:-/opt/hyprnux-login}"
TESTS_PASSED=0
TESTS_FAILED=0

pass() { TESTS_PASSED=$((TESTS_PASSED + 1)); echo "  ok   - $*"; }
fail() { TESTS_FAILED=$((TESTS_FAILED + 1)); echo "  FAIL - $*"; }

assert_eq() {
    local actual="$1" expected="$2" msg="$3"
    [[ "$actual" == "$expected" ]] && pass "$msg" || fail "$msg (got [$actual], want [$expected])"
}

assert_true() {
    local msg="$2"
    eval "$1" && pass "$msg" || fail "$msg (condition: $1)"
}

assert_false() {
    local msg="$2"
    eval "$1" && fail "$msg (condition unexpectedly true: $1)" || pass "$msg"
}

assert_file_exists() {
    [[ -e "$1" ]] && pass "$2" || fail "$2 (missing: $1)"
}

assert_file_absent() {
    [[ -e "$1" ]] && fail "$2 (should not exist: $1)" || pass "$2"
}

# faillock_backdate FILE SECONDS: moves every record of a pam_faillock tally file back by SECONDS, as if that long had
# passed, with no sleep and no clock change (faillock.h's struct tally: 64 bytes, the time a little-endian uint64 at
# offset 56).
faillock_backdate() {
    perl -e 'my ($f, $s) = @ARGV; open(my $h, "+<", $f) or die "$f: $!"; binmode $h; local $/; my $d = <$h>;
        for (my $o = 0; $o + 64 <= length $d; $o += 64) { my $t = unpack("Q<", substr($d, $o + 56, 8));
            substr($d, $o + 56, 8) = pack("Q<", $t - $s); }
        seek($h, 0, 0) or die; print $h $d or die; close $h or die' "$1" "$2"
}
# faillock_age DIR USER -> seconds since the newest record `faillock` prints for USER in DIR (empty: none)
faillock_age() {
    local newest
    newest=$(faillock --dir "$1" --user "$2" 2>/dev/null | grep -oE '^[0-9]{4}-[0-9]{2}-[0-9]{2} [0-9:]{8}' | sort | tail -n1)
    [[ -n $newest ]] && echo $(( $(date +%s) - $(date -d "$newest" +%s) ))
}

summary() {
    echo
    echo "== $(basename "$0"): $TESTS_PASSED passed, $TESTS_FAILED failed"
    (( TESTS_FAILED == 0 ))
}

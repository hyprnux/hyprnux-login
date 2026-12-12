#!/bin/bash
# hyprnux-login tests: the first-boot paths the login side names are the
# engine's own. A rename on the engine side must break this test: otherwise
# every machine would quietly read as not armed (render-config writes no
# firstBoot, the launcher falls back to a text login with no account).
# run-tests.sh copies the engine's sources to /opt/hyprnux-firstboot-src.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

SRC=/opt/hyprnux-firstboot-src

# rust_const <file> <NAME>: the string value of `const NAME: &str = "...";`.
rust_const() { sed -n "s/^.*const $2: &str = \"\\([^\"]*\\)\";.*\$/\\1/p" "$1"; }
# shell_const <file> <NAME>: the value of a top-level NAME=... line.
shell_const() { sed -n "s/^$2=\\(.*\\)\$/\\1/p" "$1"; }

run_dir=$(rust_const "$SRC/collect.rs" RUN_DIR)
flag=$(rust_const "$SRC/arm.rs" FLAG_NAME)
socket=$(rust_const "$SRC/server.rs" SOCKET_NAME)

echo "-- the engine's names are found --"
assert_true "[[ '$run_dir' == /* ]]" "collect.rs RUN_DIR is an absolute path (got '$run_dir')"
assert_true "[[ -n '$flag' ]]" "arm.rs FLAG_NAME found (got '$flag')"
assert_true "[[ -n '$socket' ]]" "server.rs SOCKET_NAME found (got '$socket')"

echo "-- the login scripts name the same files --"
for script in /usr/lib/hyprnux-login/render-config /usr/lib/hyprnux-login/greeter-session; do
    assert_eq "$(shell_const "$script" FIRSTBOOT_ARMED)" "$run_dir/$flag" "$(basename "$script"): armed flag"
done
assert_eq "$(shell_const /usr/lib/hyprnux-login/render-config FIRSTBOOT_SOCKET)" "$run_dir/$socket" \
    "render-config: wizard socket"

summary

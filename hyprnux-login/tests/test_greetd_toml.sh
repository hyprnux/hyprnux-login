#!/bin/bash
# hyprnux-login tests: the rendered greetd.toml is accepted by the real
# greetd 0.10 binary. greetd prints the parsed config's Debug form to
# stderr right after a successful parse (main.rs) and exits 1 with an
# error before that line on a bad config, so that line's presence is the
# parse-acceptance signal; `--vt none` skips real VT setup so this runs
# without a tty.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

if ! command -v greetd >/dev/null 2>&1; then
    echo "SKIP: greetd not installed in this container"
    exit 0
fi

RENDER=/usr/lib/hyprnux-login/render-config
LOGIN_JSON=/etc/hyprnux-login/login.json
RUN_DIR=/run/hyprnux-login

try_parse() {
    # try_parse <config path>: prints "accepted" or "rejected".
    local out
    out=$(timeout 2 greetd --config "$1" --vt none 2>&1 >/dev/null || true)
    if grep -q '^config: Config {' <<<"$out"; then
        echo accepted
    else
        echo rejected
    fi
}

reset_state() {
    rm -rf "$RUN_DIR" /etc/hyprnux-login
    mkdir -p /etc/hyprnux-login
    rm -f /run/greetd.run
}

echo "-- default rendering (no login.json) --"
reset_state
"$RENDER" >/dev/null 2>&1
assert_eq "$(try_parse "$RUN_DIR/greetd.toml")" "accepted" "default greetd.toml parses"

echo "-- rendering with auto-login enabled --"
reset_state
useradd -m -s /bin/bash greetdparsetest 2>/dev/null || true
echo 'greetdparsetest:pw' | chpasswd
cat > "$LOGIN_JSON" <<'EOF'
{ "version": 1, "autoLogin": { "enabled": true, "user": "greetdparsetest" } }
EOF
chmod 644 "$LOGIN_JSON"
"$RENDER" >/dev/null 2>&1
# The disk isn't LUKS-encrypted in this container, so auto-login won't be
# active — this still checks the file parses with just [default_session].
assert_eq "$(try_parse "$RUN_DIR/greetd.toml")" "accepted" "greetd.toml still parses when auto-login was requested but refused"

echo "-- negative control: a deliberately broken file is rejected --"
echo "this is not a greetd config at all" > /tmp/broken.toml
assert_eq "$(try_parse /tmp/broken.toml)" "rejected" "a broken config is rejected (proves try_parse can tell the difference)"

echo "-- negative control: missing [default_session] is rejected --"
printf '[terminal]\nvt = 1\n' > /tmp/no-session.toml
assert_eq "$(try_parse /tmp/no-session.toml)" "rejected" "a config with no default_session is rejected"

summary

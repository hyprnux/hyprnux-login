#!/bin/bash
# hyprnux-login tests: render-config against valid/invalid/hostile
# login.json. Runs as root inside the throwaway test container, against the
# package as actually installed (pacman -U by run-tests.sh).
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

RENDER=/usr/lib/hyprnux-login/render-config
LOGIN_JSON=/etc/hyprnux-login/login.json
RUN_DIR=/run/hyprnux-login

reset_state() {
    rm -rf "$RUN_DIR" /etc/hyprnux-login
    mkdir -p /etc/hyprnux-login
    rm -f /run/greetd.run
}

run_render() { "$RENDER" >/tmp/render.log 2>&1; echo $?; }

echo "-- absent login.json: safe defaults, exit 0 --"
reset_state
code=$(run_render)
assert_eq "$code" "0" "render-config exits 0 with no login.json"
assert_file_exists "$RUN_DIR/greetd.toml" "greetd.toml written"
assert_file_exists "$RUN_DIR/hyprland.lua" "hyprland.lua written"
assert_file_exists "$RUN_DIR/greeter.json" "greeter.json written"
assert_file_exists "$RUN_DIR/status.json" "status.json written"
assert_false "grep -q initial_session $RUN_DIR/greetd.toml" "no [initial_session] with no login.json"
assert_eq "$(jq -r .loginJson "$RUN_DIR/status.json")" "missing" "status.json reports loginJson=missing"
assert_eq "$(stat -c '%U:%a' "$RUN_DIR")" "root:755" "run dir is root:root 0755"
assert_eq "$(stat -c '%a' "$RUN_DIR/greetd.toml")" "644" "greetd.toml is 0644"
assert_eq "$(jq -r '.users.avatars | type' "$RUN_DIR/greeter.json")" "object" "users.avatars is always an object, even with no avatars"

echo "-- valid login.json: fields applied --"
reset_state
cat > "$LOGIN_JSON" <<'EOF'
{
  "version": 1,
  "users": { "showList": false },
  "keyboard": { "layout": "fr", "variant": "", "model": "", "options": "" },
  "look": { "theme": "light", "accentColor": "#336699", "background": { "mode": "color", "color": "#ABCDEF" } },
  "screen": { "offAfter": 45 }
}
EOF
chmod 644 "$LOGIN_JSON"
code=$(run_render)
assert_eq "$code" "0" "render-config exits 0 with valid login.json"
assert_eq "$(jq -r .loginJson "$RUN_DIR/status.json")" "ok" "status.json reports loginJson=ok"
assert_eq "$(jq -r .users.showList "$RUN_DIR/greeter.json")" "false" "users.showList applied"
assert_eq "$(jq -r .look.theme "$RUN_DIR/greeter.json")" "light" "look.theme applied"
assert_eq "$(jq -r .look.accentColor "$RUN_DIR/greeter.json")" "#336699" "look.accentColor applied"
assert_eq "$(jq -r .screen.offAfter "$RUN_DIR/greeter.json")" "45" "screen.offAfter applied"
assert_eq "$(jq -r '.keyboard.layouts[0].layout' "$RUN_DIR/greeter.json")" "fr" "keyboard.layout applied (known xkb layout)"

echo "-- wrong version: whole file ignored --"
reset_state
echo '{"version": 2, "look": {"theme": "light"}}' > "$LOGIN_JSON"
code=$(run_render)
assert_eq "$code" "0" "render-config exits 0 with wrong version"
assert_eq "$(jq -r .loginJson "$RUN_DIR/status.json")" "ignored" "status.json reports loginJson=ignored"
assert_eq "$(jq -r .look.theme "$RUN_DIR/greeter.json")" "dark" "falls back to default theme, not the ignored file's value"

echo "-- missing version key: defaults to 1, file still applied (Settings' elevated save never writes it) --"
reset_state
echo '{"look": {"theme": "light"}}' > "$LOGIN_JSON"
chmod 644 "$LOGIN_JSON"
code=$(run_render)
assert_eq "$code" "0" "render-config exits 0 with no version key"
assert_eq "$(jq -r .loginJson "$RUN_DIR/status.json")" "ok" "status.json reports loginJson=ok (version defaults to 1, see 'Rules for the whole file' in 3-configuration.md)"
assert_eq "$(jq -r .look.theme "$RUN_DIR/greeter.json")" "light" "a login.json with no version key is still applied"

echo "-- not valid JSON: never fails --"
reset_state
echo '{ not json at all' > "$LOGIN_JSON"
code=$(run_render)
assert_eq "$code" "0" "render-config exits 0 with garbage JSON"
assert_eq "$(jq -r .loginJson "$RUN_DIR/status.json")" "ignored" "garbage JSON reported as ignored"

echo "-- group-writable login.json: ignored (hostile: could be edited by a non-root group) --"
reset_state
echo '{"version": 1, "autoLogin": {"enabled": true, "user": "root"}}' > "$LOGIN_JSON"
chmod 664 "$LOGIN_JSON"
code=$(run_render)
assert_eq "$code" "0" "render-config exits 0 with group-writable login.json"
assert_eq "$(jq -r .loginJson "$RUN_DIR/status.json")" "ignored" "group-writable file ignored"
assert_false "grep -q initial_session $RUN_DIR/greetd.toml" "no auto-login from a group-writable file"

echo "-- not owned by root: ignored --"
reset_state
echo '{"version": 1}' > "$LOGIN_JSON"
chown nobody:nobody "$LOGIN_JSON" 2>/dev/null || chown 65534:65534 "$LOGIN_JSON"
code=$(run_render)
assert_eq "$(jq -r .loginJson "$RUN_DIR/status.json")" "ignored" "non-root-owned file ignored"
chown root:root "$LOGIN_JSON"

echo "-- oversized login.json (> 64 KiB): ignored --"
reset_state
{ echo '{"version": 1, "padding": "'; head -c 70000 /dev/zero | tr '\0' 'a'; echo '"}'; } > "$LOGIN_JSON"
chmod 644 "$LOGIN_JSON"
code=$(run_render)
assert_eq "$code" "0" "render-config exits 0 with an oversized file"
assert_eq "$(jq -r .loginJson "$RUN_DIR/status.json")" "ignored" "oversized file ignored"

echo "-- auto-login requested but no matching account: never active --"
reset_state
echo '{"version": 1, "autoLogin": {"enabled": true, "user": "no-such-user-xyz"}}' > "$LOGIN_JSON"
chmod 644 "$LOGIN_JSON"
code=$(run_render)
assert_eq "$code" "0" "render-config exits 0"
assert_false "grep -q initial_session $RUN_DIR/greetd.toml" "no [initial_session] for a nonexistent account"
assert_eq "$(jq -r .autoLogin.active "$RUN_DIR/status.json")" "false" "status.json: autoLogin.active=false"
assert_file_absent "$RUN_DIR/autologin-attempt" "no autologin-attempt marker"

echo "-- auto-login requested for root: never active (uid < UID_MIN) --"
reset_state
echo '{"version": 1, "autoLogin": {"enabled": true, "user": "root"}}' > "$LOGIN_JSON"
chmod 644 "$LOGIN_JSON"
code=$(run_render)
assert_false "grep -q initial_session $RUN_DIR/greetd.toml" "no [initial_session] for root"
assert_eq "$(jq -r .autoLogin.reason "$RUN_DIR/status.json")" "uid-out-of-range" "reason is uid-out-of-range for root"

echo "-- auto-login: account exists, no disk encryption tooling present --"
reset_state
useradd -m -s /bin/bash autologintest 2>/dev/null || true
echo 'autologintest:autologinpw' | chpasswd
faillock --user autologintest --reset 2>/dev/null || true
echo '{"version": 1, "autoLogin": {"enabled": true, "user": "autologintest"}}' > "$LOGIN_JSON"
chmod 644 "$LOGIN_JSON"
code=$(run_render)
assert_eq "$code" "0" "render-config exits 0"
# The container's root filesystem is never LUKS-encrypted, so the disk gate
# must refuse regardless of every other condition being satisfied.
assert_false "grep -q initial_session $RUN_DIR/greetd.toml" "no [initial_session] when / isn't LUKS"
assert_eq "$(jq -r .autoLogin.reason "$RUN_DIR/status.json")" "disk-not-passphrase-gated" "reason names the disk gate"

echo "-- second boot marker (/run/greetd.run present): auto-login refused --"
reset_state
echo '{"version": 1, "autoLogin": {"enabled": true, "user": "autologintest"}}' > "$LOGIN_JSON"
chmod 644 "$LOGIN_JSON"
touch /run/greetd.run
code=$(run_render)
assert_eq "$(jq -r .autoLogin.reason "$RUN_DIR/status.json")" "not-first-boot" "greetd.run present blocks auto-login"
rm -f /run/greetd.run

echo "-- injection attempt in keyboard fields: never reaches hyprland.lua/greetd.toml unescaped --"
reset_state
cat > "$LOGIN_JSON" <<'EOF'
{
  "version": 1,
  "keyboard": { "layout": "us'); os.execute('touch /tmp/pwned'); --", "variant": "", "model": "", "options": "" }
}
EOF
chmod 644 "$LOGIN_JSON"
run_render >/dev/null
assert_eq "$(jq -r '.keyboard.layouts[0].layout' "$RUN_DIR/greeter.json")" "us" \
    "malicious keyboard.layout rejected by the evdev.lst check, falls back to system/default"
assert_false "grep -q 'os.execute' $RUN_DIR/hyprland.lua" "no raw Lua injected into hyprland.lua"

echo "-- injection attempt via accentColor / TOML break-out: rejected, greetd.toml stays well-formed --"
reset_state
cat > "$LOGIN_JSON" <<'EOF'
{
  "version": 1,
  "look": { "accentColor": "\"\n[initial_session]\ncommand = \"evil\"\nuser = \"root" }
}
EOF
chmod 644 "$LOGIN_JSON"
run_render >/dev/null
assert_false "grep -q initial_session $RUN_DIR/greetd.toml" "hostile accentColor cannot add [initial_session]"
assert_eq "$(jq -r .look.accentColor "$RUN_DIR/greeter.json")" "null" "hostile accentColor rejected by the hex check"

echo "-- multiple keyboard layouts: one {layout,variant} object per layout, paired in order --"
reset_state
cat > "$LOGIN_JSON" <<'EOF'
{
  "version": 1,
  "keyboard": { "layout": "us,fr", "variant": "mac,", "model": "", "options": "" }
}
EOF
chmod 644 "$LOGIN_JSON"
run_render >/dev/null
assert_eq "$(jq -c '.keyboard.layouts' "$RUN_DIR/greeter.json")" \
    '[{"layout":"us","variant":"mac"},{"layout":"fr","variant":""}]' \
    "layout/variant comma lists split into one paired entry per layout (contract, 'greeter.json': the switcher needs 2+ entries)"

echo "-- hyprglass plugin line: hl.plugin.load(...), the real Hyprland 0.56 API (hl.plugin is a table, not callable) --"
reset_state
run_render >/dev/null
assert_false "grep -q 'hyprglass' $RUN_DIR/hyprland.lua" "no plugin installed: no plugin line"
mkdir -p /usr/lib/hyprland/plugins
touch /usr/lib/hyprland/plugins/libhyprglass.so
run_render >/dev/null
assert_false "grep -q 'hyprglass' $RUN_DIR/hyprland.lua" "a .so elsewhere than the package's path is never loaded"
mkdir -p /usr/lib/hyprglass
touch /usr/lib/hyprglass/hyprglass.so
run_render >/dev/null
assert_true "grep -qF \"hl.plugin.load('/usr/lib/hyprglass/hyprglass.so')\" $RUN_DIR/hyprland.lua" "hl.plugin.load(...) of the packaged plugin"
assert_false "grep -qF 'hl.plugin(' $RUN_DIR/hyprland.lua" "the old hl.plugin(...) form (calling a table) is never emitted"
if command -v lua5.4 >/dev/null 2>&1; then LUA=lua5.4
elif command -v lua5.1 >/dev/null 2>&1; then LUA=lua5.1
elif command -v lua >/dev/null 2>&1; then LUA=lua
else LUA=""
fi
if [[ -n "$LUA" ]]; then
    # A minimal stand-in for Hyprland's real hl table shape
    # (LuaBindingsConfigRules.cpp: hl.plugin is a table whose only entry
    # is load); dofile is stubbed out so this only exercises
    # render-config's own generated lines, not the packaged base config.
    stub="hl = { bind = function(...) end, config = function(...) end,
                  plugin = { load = function(...) end },
                  dsp = { no_op = function() end } }
          dofile = function(...) end"
    "$LUA" -e "$stub" "$RUN_DIR/hyprland.lua" 2>/tmp/lua-plugin-check.err
    assert_eq "$?" "0" "rendered hyprland.lua loads against a real hl.plugin={load=...} table without error"
    assert_false "grep -q 'call a table value' /tmp/lua-plugin-check.err" \
        "no 'attempt to call a table value' error (the exact failure hl.plugin(...) used to throw)"
else
    echo "  SKIP - no lua interpreter available to run this check"
fi

echo "-- the login card's glass: hyprnux-glass's rules, themed from look.theme, only with look.glass --"
GLASS_RULES=/usr/share/hyprnux-glass/greeter-glass.lua
mkdir -p "${GLASS_RULES%/*}"
echo '-- test rules' > "$GLASS_RULES"
echo '{"version": 1, "look": {"theme": "light"}}' > "$LOGIN_JSON"; chmod 644 "$LOGIN_JSON"
run_render >/dev/null
assert_true "grep -qF \"hl.plugin.hyprglass.config({ default_theme = 'light' })\" $RUN_DIR/hyprland.lua" "the plugin's theme follows look.theme"
assert_true "grep -qF \"pcall(dofile, '$GLASS_RULES')\" $RUN_DIR/hyprland.lua" "hyprnux-glass's glass rules are loaded"
assert_true "[[ \$(grep -n 'hl.plugin.load' $RUN_DIR/hyprland.lua | cut -d: -f1) -lt \$(grep -n 'pcall(dofile' $RUN_DIR/hyprland.lua | cut -d: -f1) ]]" \
    "after the plugin is loaded"
echo '{"version": 1, "look": {"glass": false}}' > "$LOGIN_JSON"
run_render >/dev/null
assert_false "grep -q 'hyprglass' $RUN_DIR/hyprland.lua" "look.glass off: neither the plugin nor its rules"
rm -f "$GLASS_RULES" "$LOGIN_JSON"
run_render >/dev/null
assert_true "grep -qF 'hl.plugin.load(' $RUN_DIR/hyprland.lua" "without hyprnux-glass's rules, the plugin still loads"
assert_false "grep -q 'pcall(dofile' $RUN_DIR/hyprland.lua" "and no rules file is named"
rm -rf /usr/lib/hyprland/plugins /usr/lib/hyprglass "${GLASS_RULES%/*}" /tmp/lua-plugin-check.err

echo "-- avatars: valid PNG copied, owned root:root 0644, exact path in users.avatars --"
reset_state
mkdir -p /var/lib/AccountsService/icons
useradd -m -s /bin/bash avatarpng 2>/dev/null || true
printf '\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x01\x02\x03\x04' > /var/lib/AccountsService/icons/avatarpng
code=$(run_render)
assert_eq "$code" "0" "render-config exits 0 with a valid PNG avatar present"
assert_file_exists "$RUN_DIR/avatars/avatarpng" "PNG avatar copied into place"
assert_eq "$(stat -c '%U:%G:%a' "$RUN_DIR/avatars/avatarpng" 2>/dev/null)" "root:root:644" "avatar file is root:root 0644"
assert_eq "$(jq -r '.users.avatars.avatarpng' "$RUN_DIR/greeter.json")" "/run/hyprnux-login/avatars/avatarpng" \
    "users.avatars has the exact /run/hyprnux-login/avatars/<user> path, nothing else"

echo "-- avatars: AccountsService's own 0775 root:root dir is trusted --"
reset_state
mkdir -p /var/lib/AccountsService/icons
useradd -m -s /bin/bash avatarpng 2>/dev/null || true
printf '\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x01\x02\x03\x04' > /var/lib/AccountsService/icons/avatarpng
chown root:root /var/lib/AccountsService/icons
chmod 0775 /var/lib/AccountsService/icons
code=$(run_render)
assert_eq "$code" "0" "render-config exits 0 with a 0775 root:root avatar dir"
assert_eq "$(jq -r '.users.avatars.avatarpng' "$RUN_DIR/greeter.json")" "/run/hyprnux-login/avatars/avatarpng" \
    "an avatar is taken from a dir only root (owner and group) can write"
chmod 0755 /var/lib/AccountsService/icons

echo "-- avatars: a source dir another group or everyone can write is not trusted at all --"
reset_state
mkdir -p /var/lib/AccountsService/icons
useradd -m -s /bin/bash avatarpng 2>/dev/null || true
printf '\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x01\x02\x03\x04' > /var/lib/AccountsService/icons/avatarpng
groupadd -f avatarwriters
chgrp avatarwriters /var/lib/AccountsService/icons
chmod 0775 /var/lib/AccountsService/icons
code=$(run_render)
assert_eq "$code" "0" "render-config still exits 0 with an unsafe avatar dir"
assert_eq "$(jq -r '.users.avatars | length' "$RUN_DIR/greeter.json")" "0" "no avatar is taken from a dir another group can write"
chgrp root /var/lib/AccountsService/icons
chmod 0757 /var/lib/AccountsService/icons
code=$(run_render)
assert_eq "$(jq -r '.users.avatars | length' "$RUN_DIR/greeter.json")" "0" "no avatar is taken from a world-writable dir"
chmod 0755 /var/lib/AccountsService/icons

echo "-- users.hidden: only account-shaped names reach greeter.json, and hidden accounts get no avatar --"
reset_state
mkdir -p /var/lib/AccountsService/icons
useradd -m -s /bin/bash avatarpng 2>/dev/null || true
useradd -m -s /bin/bash hiddenpng 2>/dev/null || true
printf '\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x01\x02\x03\x04' > /var/lib/AccountsService/icons/avatarpng
printf '\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x01\x02\x03\x04' > /var/lib/AccountsService/icons/hiddenpng
cat > "$LOGIN_JSON" <<'JSON'
{"version": 1, "users": {"hidden": ["hiddenpng", "svc$", "hiddenpng", "Bad", "../etc", 3, "abcdefghijklmnopqrstuvwxyzabcdefg"]}}
JSON
chmod 0644 "$LOGIN_JSON"
code=$(run_render)
assert_eq "$code" "0" "render-config exits 0 with users.hidden"
assert_eq "$(jq -c .users.hidden "$RUN_DIR/greeter.json")" '["hiddenpng","svc$"]' \
    "users.hidden keeps only valid account names, deduplicated"
assert_eq "$(jq -r '.users.avatars.hiddenpng // "none"' "$RUN_DIR/greeter.json")" "none" "a hidden account gets no avatar"
assert_eq "$(jq -r '.users.avatars.avatarpng // "none"' "$RUN_DIR/greeter.json")" "/run/hyprnux-login/avatars/avatarpng" \
    "a shown account keeps its avatar"
assert_file_absent "$RUN_DIR/avatars/hiddenpng" "no avatar copy is made for a hidden account"

echo "-- users.hidden: a value that is not a list gives an empty list --"
reset_state
echo '{"version": 1, "users": {"hidden": "hiddenpng"}}' > "$LOGIN_JSON"
chmod 0644 "$LOGIN_JSON"
code=$(run_render)
assert_eq "$(jq -c .users.hidden "$RUN_DIR/greeter.json")" '[]' "a non-list users.hidden is ignored"

echo "-- auth.faceUsers / auth.keyUsers: the lists the login's PAM stack reads --"
reset_state
code=$(run_render)
for l in face key; do
    assert_file_exists "$RUN_DIR/$l-users" "no login.json: $l-users is written"
    assert_eq "$(stat -c '%U:%G %a %s' "$RUN_DIR/$l-users")" "root:root 644 0" "no login.json: $l-users is root's, 0644 and empty"
done
useradd -m -s /bin/bash faceone 2>/dev/null || true
useradd -m -s /bin/bash keyone 2>/dev/null || true
useradd -r -s /bin/bash sysauth 2>/dev/null || true
cat > "$LOGIN_JSON" <<'JSON'
{"version": 1, "auth": {
  "faceUsers": ["keyone", "faceone", "faceone", "root", "sysauth", "nosuchuser", "Bad", "../etc", 3, "a\nfaceone"],
  "keyUsers": ["keyone"]}}
JSON
chmod 0644 "$LOGIN_JSON"
code=$(run_render)
assert_eq "$code" "0" "render-config exits 0 with auth lists"
assert_eq "$(cat "$RUN_DIR/face-users")" "$(printf 'faceone\nkeyone')" \
    "face-users keeps existing accounts with a uid in UID_MIN..UID_MAX, sorted, deduplicated"
assert_eq "$(tail -c1 "$RUN_DIR/face-users" | od -An -c | tr -d ' ')" '\n' "face-users ends with a newline"
assert_eq "$(cat "$RUN_DIR/key-users")" "keyone" "key-users applied"
assert_false "grep -qxE 'root|sysauth' '$RUN_DIR/face-users'" "root and system accounts never reach a list"
assert_eq "$(stat -c '%U:%G %a' "$RUN_DIR/face-users")" "root:root 644" "face-users is root's, 0644"
echo '{"version": 1, "auth": {"faceUsers": "faceone", "keyUsers": {"keyone": true}}}' > "$LOGIN_JSON"
code=$(run_render)
assert_eq "$(stat -c %s "$RUN_DIR/face-users") $(stat -c %s "$RUN_DIR/key-users")" "0 0" "lists that are not arrays give empty files"
echo '{"version": 1, "auth": {"faceUsers": ["faceone"]}}' > "$LOGIN_JSON"
chmod 0666 "$LOGIN_JSON"
code=$(run_render)
assert_eq "$(stat -c %s "$RUN_DIR/face-users")" "0" "a login.json others can write is ignored: empty list"
chmod 0644 "$LOGIN_JSON"
code=$(run_render)
assert_eq "$(cat "$RUN_DIR/face-users")" "faceone" "the list comes back once login.json is root's again"
echo '{"version": 1}' > "$LOGIN_JSON"
code=$(run_render)
assert_eq "$(stat -c %s "$RUN_DIR/face-users")" "0" "a key removed from login.json empties its list"
userdel -r faceone 2>/dev/null; userdel -r keyone 2>/dev/null; userdel sysauth 2>/dev/null
reset_state
code=$(run_render)
assert_eq "$(jq -c .users.hidden "$RUN_DIR/greeter.json")" '[]' "users.hidden is [] with no login.json"

# auth.fingerUsers becomes /run/hyprnux-login/finger-users, read
# by the PAM stack's pam_listfile and by the greeter, with the same rules as
# faceUsers and keyUsers above: root 0644, always written (empty for nobody),
# one existing account per line with a uid in UID_MIN..UID_MAX, sorted and
# deduplicated; anything else in the list is left out, never the safe config.
echo "-- auth.fingerUsers: /run/hyprnux-login/finger-users, as face-users and key-users --"
FU="$RUN_DIR/finger-users"
fu_render() {  # fu_render LOGIN_JSON_TEXT: renders it ("" = no login.json)
    reset_state
    if [[ -n "$1" ]]; then printf '%s\n' "$1" > "$LOGIN_JSON"; chmod 0644 "$LOGIN_JSON"; fi
    run_render
}
fu_file_ok() {  # fu_file_ok LABEL: a regular file, root:root 0644, not a link
    assert_true "[[ -f '$FU' && ! -L '$FU' ]]" "$1: finger-users is written, a regular file"
    assert_eq "$(stat -c '%a %U:%G' "$FU" 2>/dev/null)" "644 root:root" "$1: finger-users is root:root 0644"
}
fu_safe() { grep -q 'falling back to the safe config' /tmp/render.log; }
useradd -m -s /bin/bash fingerone 2>/dev/null || true
useradd -m -s /bin/bash fingertwo 2>/dev/null || true
useradd -m -s /bin/bash fingerhidden 2>/dev/null || true
useradd -r -s /bin/bash fingersys 2>/dev/null || true

code=$(fu_render '')
assert_eq "$code" "0" "no login.json: exit 0"
fu_file_ok "no login.json"
assert_eq "$(stat -c %s "$FU" 2>/dev/null)" "0" "no login.json: finger-users is empty (nobody)"
code=$(fu_render '{"version": 1}')
assert_eq "$(stat -c %s "$FU" 2>/dev/null)" "0" "no auth key: finger-users is empty"
code=$(fu_render '{"version": 1, "users": {"hidden": ["fingerhidden"]}, "auth": {"fingerUsers": ["fingertwo", "fingerone", "fingerone", "fingerhidden", "root", "fingersys", "nosuchuser", "Bad", "../etc", 3, "a\nfingerone"]}}')
assert_eq "$code" "0" "a list: exit 0"
fu_file_ok "a list"
assert_eq "$(cat "$FU")" "$(printf 'fingerhidden\nfingerone\nfingertwo')" \
    "existing accounts with a uid in UID_MIN..UID_MAX, sorted, deduplicated; a hidden account stays allowed"
assert_eq "$(tail -c1 "$FU" | od -An -c | tr -d ' ')" '\n' "the last name ends with a newline"
assert_false "grep -qxE 'root|fingersys' '$FU'" "root and system accounts never sign in with a finger"
assert_false "fu_safe" "a list with bad names: not the safe config"
assert_eq "$(jq -c .users.hidden "$RUN_DIR/greeter.json")" '["fingerhidden"]' "users.hidden is untouched by the finger list"
fu_in_greeter_json() { jq -e '[paths | map(tostring) | join(".") | select(test("finger"; "i"))] | length > 0' "$RUN_DIR/greeter.json" >/dev/null; }
assert_false "fu_in_greeter_json" "greeter.json carries no finger key (the greeter reads finger-users)"
for bad in '"fingerone"' '{"fingerone": true}' 'null' '7'; do
    code=$(fu_render "{\"version\": 1, \"look\": {\"theme\": \"light\"}, \"auth\": {\"fingerUsers\": $bad}}")
    assert_eq "$code" "0" "fingerUsers $bad: exit 0"
    fu_file_ok "fingerUsers $bad"
    assert_eq "$(stat -c %s "$FU" 2>/dev/null)" "0" "fingerUsers $bad: nobody (finger-users is empty)"
    assert_false "fu_safe" "fingerUsers $bad: not the safe config"
    assert_eq "$(jq -r .look.theme "$RUN_DIR/greeter.json")" "light" "fingerUsers $bad: the other keys still apply"
done
code=$(fu_render '{"version": 1, "auth": "fingerone"}')
assert_eq "$(stat -c %s "$FU" 2>/dev/null)" "0" "auth that is not an object: nobody"

# Rewritten on every render, --runtime too: a name taken out of the list is out at once.
code=$(fu_render '{"version": 1, "auth": {"fingerUsers": ["fingerone"]}}')
assert_eq "$(cat "$FU")" "fingerone" "one name"
printf '%s\n' '{"version": 1, "auth": {"fingerUsers": []}}' > "$LOGIN_JSON"
"$RENDER" --runtime >/tmp/render.log 2>&1
assert_eq "$(stat -c %s "$FU" 2>/dev/null)" "0" "--runtime rewrites finger-users: the name is gone"
printf '%s\n' '{"version": 1, "auth": {"fingerUsers": ["fingertwo"]}}' > "$LOGIN_JSON"
"$RENDER" --runtime >/tmp/render.log 2>&1
assert_eq "$(cat "$FU")" "fingertwo" "--runtime writes a new list"
fu_file_ok "--runtime"
# login.json ignored whole (group-writable): nobody, even a name it lists.
printf '%s\n' '{"version": 1, "auth": {"fingerUsers": ["fingerone"]}}' > "$LOGIN_JSON"; chmod 0664 "$LOGIN_JSON"
run_render >/dev/null
assert_eq "$(stat -c %s "$FU" 2>/dev/null)" "0" "an ignored login.json: nobody"
# A stale or planted file is replaced, never followed: a link in its place is renamed over.
reset_state; install -d -m 0755 "$RUN_DIR"; echo keep > /run/fu-link-target; ln -s /run/fu-link-target "$FU"
run_render >/dev/null
fu_file_ok "a link in its place"
assert_eq "$(cat /run/fu-link-target)" "keep" "the link's target is untouched"
rm -f /run/fu-link-target
assert_eq "$(grep -c 'auth_face_users=""; auth_finger_users=""; auth_key_users=""' "$RENDER")" "1" "the safe config's three lists are empty (read as text)"
for a in fingerone fingertwo fingerhidden; do userdel -r "$a" 2>/dev/null || true; done
userdel fingersys 2>/dev/null || true

echo "-- avatars: valid JPEG copied, owned root:root 0644 --"
reset_state
mkdir -p /var/lib/AccountsService/icons
useradd -m -s /bin/bash avatarjpg 2>/dev/null || true
printf '\xff\xd8\xff\xe0\x00\x10\x4a\x46\x49\x46' > /var/lib/AccountsService/icons/avatarjpg
code=$(run_render)
assert_eq "$code" "0" "render-config exits 0 with a valid JPEG avatar present"
assert_file_exists "$RUN_DIR/avatars/avatarjpg" "JPEG avatar copied into place"
assert_eq "$(stat -c '%U:%G:%a' "$RUN_DIR/avatars/avatarjpg" 2>/dev/null)" "root:root:644" "avatar file is root:root 0644"
assert_eq "$(jq -r '.users.avatars.avatarjpg' "$RUN_DIR/greeter.json")" "/run/hyprnux-login/avatars/avatarjpg" \
    "users.avatars has the exact /run/hyprnux-login/avatars/<user> path"

echo "-- avatars: symlinked source ignored, never followed, omitted from users.avatars --"
reset_state
mkdir -p /var/lib/AccountsService/icons
useradd -m -s /bin/bash avatarsymlink 2>/dev/null || true
printf '\x89\x50\x4e\x47\x0d\x0a\x1a\x0a' > /root/real-avatar-src.png
ln -sf /root/real-avatar-src.png /var/lib/AccountsService/icons/avatarsymlink
code=$(run_render)
assert_eq "$code" "0" "render-config exits 0 with a symlinked avatar source"
assert_file_absent "$RUN_DIR/avatars/avatarsymlink" "symlinked avatar source never copied"
assert_eq "$(jq -r '.users.avatars.avatarsymlink // "absent"' "$RUN_DIR/greeter.json")" "absent" \
    "symlinked avatar omitted from users.avatars (not even null)"
rm -f /var/lib/AccountsService/icons/avatarsymlink /root/real-avatar-src.png

echo "-- avatars: oversized source (1 MiB + 1 byte), even with a valid PNG header, ignored --"
reset_state
mkdir -p /var/lib/AccountsService/icons
useradd -m -s /bin/bash avataroversize 2>/dev/null || true
{ printf '\x89\x50\x4e\x47\x0d\x0a\x1a\x0a'; head -c 1048569 /dev/zero; } > /var/lib/AccountsService/icons/avataroversize
assert_eq "$(stat -c '%s' /var/lib/AccountsService/icons/avataroversize)" "1048577" "test fixture is exactly 1 MiB + 1 byte"
code=$(run_render)
assert_eq "$code" "0" "render-config exits 0 with an oversized avatar source"
assert_file_absent "$RUN_DIR/avatars/avataroversize" "oversized avatar never copied"
assert_eq "$(jq -r '.users.avatars.avataroversize // "absent"' "$RUN_DIR/greeter.json")" "absent" \
    "oversized avatar omitted from users.avatars"

echo "-- avatars: non-image content ignored --"
reset_state
mkdir -p /var/lib/AccountsService/icons
useradd -m -s /bin/bash avatarnotimg 2>/dev/null || true
echo "not an image, just text" > /var/lib/AccountsService/icons/avatarnotimg
code=$(run_render)
assert_eq "$code" "0" "render-config exits 0 with a non-image avatar source"
assert_file_absent "$RUN_DIR/avatars/avatarnotimg" "non-image avatar never copied"
assert_eq "$(jq -r '.users.avatars.avatarnotimg // "absent"' "$RUN_DIR/greeter.json")" "absent" \
    "non-image avatar omitted from users.avatars"

echo "-- avatars: a stale avatar from a previous render disappears once its source does --"
reset_state
mkdir -p /var/lib/AccountsService/icons
useradd -m -s /bin/bash avatarstale 2>/dev/null || true
printf '\x89\x50\x4e\x47\x0d\x0a\x1a\x0a' > /var/lib/AccountsService/icons/avatarstale
run_render >/dev/null
assert_file_exists "$RUN_DIR/avatars/avatarstale" "avatar present after the first render"
rm -f /var/lib/AccountsService/icons/avatarstale
run_render >/dev/null
assert_file_absent "$RUN_DIR/avatars/avatarstale" "stale avatar removed once its source disappears"
assert_eq "$(jq -r '.users.avatars.avatarstale // "absent"' "$RUN_DIR/greeter.json")" "absent" \
    "stale avatar omitted from users.avatars on the next render"

echo "-- avatars: hostile account names ('/' or a leading '.') never escape the avatars dir --"
reset_state
mkdir -p /var/lib/AccountsService/icons
base_uid=$(awk -F: '$3>=1000 && $3<60000 {print $3}' /etc/passwd | sort -n | tail -1)
base_uid=$(( ${base_uid:-999} + 1 ))
echo "evil/name:x:${base_uid}:${base_uid}:Evil:/home/evilname:/bin/bash" >> /etc/passwd
echo ".hidden:x:$((base_uid + 1)):$((base_uid + 1)):Hidden:/home/hidden:/bin/bash" >> /etc/passwd
code=$(run_render)
assert_eq "$code" "0" "render-config exits 0 with hostile account names in /etc/passwd"
assert_false "[[ -e '$RUN_DIR/avatars/evil' ]]" "no 'evil' path segment created from the '/'-containing name"
assert_false "[[ -e '$RUN_DIR/avatars/.hidden' ]]" "no avatar created for the leading-dot name"
assert_eq "$(jq -r '.users.avatars | keys | any(test("/"))' "$RUN_DIR/greeter.json")" "false" \
    "no users.avatars key contains a slash"
sed -i -e '/^evil\/name:/d' -e '/^\.hidden:/d' /etc/passwd

echo "-- runtime mode (--runtime): never touches greetd.toml --"
reset_state
run_render >/dev/null
before_sum=$(sha256sum "$RUN_DIR/greetd.toml" | cut -d' ' -f1)
echo '{"version": 1, "look": {"theme": "light"}}' > "$LOGIN_JSON"
chmod 644 "$LOGIN_JSON"
"$RENDER" --runtime >/dev/null 2>&1
after_sum=$(sha256sum "$RUN_DIR/greetd.toml" | cut -d' ' -f1)
assert_eq "$before_sum" "$after_sum" "--runtime mode leaves greetd.toml untouched"
assert_eq "$(jq -r .look.theme "$RUN_DIR/greeter.json")" "light" "--runtime mode still updates greeter.json"

echo "-- look, legal, a11y, screen and power keys: defaults when login.json says nothing --"
reset_state
run_render >/dev/null
G="$RUN_DIR/greeter.json"
assert_eq "$(jq -c '[.look.message, .look.showHostname, .look.clock.format, .look.clock.showDate, .look.logo.mode, .look.logo.image, .look.glass]' "$G")" \
    '["",false,"24h",true,"none",null,true]' "look: no message, no hostname, a 24-hour clock with the date, no logo, glass on"
assert_eq "$(jq -c '.legal' "$G")" '{"enabled":false,"title":"","text":""}' "legal notice off"
assert_eq "$(jq -c '[.a11y.onScreenKeyboard, .a11y.reduceMotion, .a11y.highContrast]' "$G")" '["touch",false,false]' "a11y defaults"
assert_eq "$(jq -c '[.screen.offAfter, .screen.ambientAfter, .screen.card, .power.showButtons, .language, .keyboard.numlock]' "$G")" \
    '[120,30,"all",true,"",false]' "screen, power, language and Num Lock defaults"
assert_true "grep -q 'numlock_by_default = false,' $RUN_DIR/hyprland.lua" "hyprland.lua sets Num Lock off"
assert_false "[[ -e $RUN_DIR/text-consoles ]]" "text consoles are not allowed by default"

echo "-- look, legal, a11y, screen and power keys: valid values applied --"
reset_state
mkdir -p /usr/share/hyprnux/logos
printf '\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x01\x02\x03\x04' > /usr/share/hyprnux/logos/acme.png
chmod 644 /usr/share/hyprnux/logos/acme.png
cat > "$LOGIN_JSON" <<'EOF'
{
  "version": 1,
  "users": { "rememberLast": false },
  "keyboard": { "numlock": true },
  "look": { "message": "If found, call 06 00 00 00 00", "showHostname": true,
            "clock": { "format": "24h", "showDate": false },
            "logo": { "mode": "image", "image": "/usr/share/hyprnux/logos/acme.png" }, "glass": false },
  "legal": { "enabled": true, "title": "Notice", "text": "Line one\u2029Line two" },
  "a11y": { "onScreenKeyboard": "always", "reduceMotion": true, "highContrast": true },
  "screen": { "offAfter": 300, "ambientAfter": 60, "card": "pointer" },
  "power": { "showButtons": false },
  "security": { "textConsoles": true },
  "language": "pt_BR"
}
EOF
chmod 644 "$LOGIN_JSON"
run_render >/dev/null
assert_eq "$(jq -r .users.rememberLast "$G")" "false" "users.rememberLast applied"
assert_eq "$(jq -c '[.look.message, .look.showHostname, .look.clock.format, .look.clock.showDate, .look.logo.mode, .look.logo.image, .look.glass]' "$G")" \
    '["If found, call 06 00 00 00 00",true,"24h",false,"image","/usr/share/hyprnux/logos/acme.png",false]' "look keys applied"
assert_eq "$(jq -c '.legal' "$G")" '{"enabled":true,"title":"Notice","text":"Line one\nLine two"}' "legal notice applied, its paragraph break kept as a line break"
assert_eq "$(jq -c '[.a11y.onScreenKeyboard, .a11y.reduceMotion, .a11y.highContrast]' "$G")" '["always",true,true]' "a11y applied"
assert_eq "$(jq -c '[.screen.offAfter, .screen.ambientAfter, .screen.card, .power.showButtons, .language, .keyboard.numlock]' "$G")" \
    '[300,60,"pointer",false,"pt_BR",true]' "screen, power, language and Num Lock applied"
assert_true "grep -q 'numlock_by_default = true,' $RUN_DIR/hyprland.lua" "hyprland.lua turns Num Lock on"
assert_true "[[ -f $RUN_DIR/text-consoles ]]" "security.textConsoles creates the marker the polkit rule reads"

echo "-- look, legal, a11y, screen and power keys: hostile or wrong values fall back --"
reset_state
ln -sf /etc/shadow /usr/share/hyprnux/logos/evil.png
cat > "$LOGIN_JSON" <<'EOF'
{
  "version": 1,
  "look": { "message": "  A\u0000B\u202eC\nD\tE\u2028F\u2060\u061c\u180eG  ", "clock": { "format": "25h", "showDate": "yes" },
            "logo": { "mode": "image", "image": "/usr/share/hyprnux/logos/evil.png" }, "glass": "no" },
  "legal": { "enabled": true, "title": "Only a title", "text": "   " },
  "a11y": { "onScreenKeyboard": "sometimes" },
  "screen": { "offAfter": 60, "ambientAfter": 0, "card": "left" },
  "language": "fr; rm -rf /"
}
EOF
chmod 644 "$LOGIN_JSON"
run_render >/dev/null
assert_eq "$(jq -r .look.message "$G")" "ABC D E FG" "controls and format characters are dropped, line breaks (U+2028 too) and tabs become spaces, trimmed"
assert_eq "$(jq -c '[.look.clock.format, .look.clock.showDate, .look.glass]' "$G")" '["24h",true,true]' "bad clock and glass values take the defaults"
assert_eq "$(jq -c '[.look.logo.mode, .look.logo.image]' "$G")" '["none",null]' "a logo that resolves outside the logos folder is refused"
assert_eq "$(jq -r .legal.enabled "$G")" "false" "a legal notice without text is not shown"
assert_eq "$(jq -r .a11y.onScreenKeyboard "$G")" "touch" "unknown on-screen keyboard mode takes the default"
assert_eq "$(jq -c '[.screen.ambientAfter, .screen.card]' "$G")" '[60,"all"]' "the card never stays up after the screens go dark; unknown card screen -> all"
assert_eq "$(jq -r .language "$G")" "" "a language that is not a tag is dropped"
rm -f /usr/share/hyprnux/logos/evil.png

echo "-- look, legal, a11y, screen and power keys: long texts are cut --"
reset_state
long=$(printf 'x%.0s' $(seq 1 300)); longer=$(printf 'y%.0s' $(seq 1 5000))
jq -n --arg m "$long" --arg t "$longer" '{version: 1, look: {message: $m}, legal: {enabled: true, title: $m, text: $t}}' > "$LOGIN_JSON"
chmod 644 "$LOGIN_JSON"
run_render >/dev/null
assert_eq "$(jq -c '[(.look.message | length), (.legal.title | length), (.legal.text | length)]' "$G")" '[200,80,4000]' \
    "message 200, legal title 80, legal text 4000 characters at most"

echo "-- look.style: sonoma by default, an unknown or wrong-typed value falls back to it --"
reset_state
run_render >/dev/null
assert_eq "$(jq -r .look.style "$G")" "sonoma" "no login.json: sonoma"
for v in '"lock"' '"card"' '"sonoma"'; do
    echo "{\"version\": 1, \"look\": {\"style\": $v}}" > "$LOGIN_JSON"; chmod 644 "$LOGIN_JSON"
    run_render >/dev/null
    assert_eq "$(jq -c .look.style "$G")" "$v" "look.style $v is kept"
done
for v in '"Card"' '"left"' '""' '1' 'true' '["card"]' '{"card": true}'; do
    echo "{\"version\": 1, \"look\": {\"style\": $v}}" > "$LOGIN_JSON"; chmod 644 "$LOGIN_JSON"
    run_render >/dev/null
    assert_eq "$(jq -r .look.style "$G")" "sonoma" "look.style $v falls back to sonoma"
done

echo "-- text consoles: the marker follows the setting in runtime mode --"
reset_state
echo '{"version": 1, "security": {"textConsoles": true}}' > "$LOGIN_JSON"; chmod 644 "$LOGIN_JSON"
"$RENDER" --runtime >/dev/null 2>&1
assert_true "[[ -f $RUN_DIR/text-consoles ]]" "--runtime creates it"
echo '{"version": 1, "security": {"textConsoles": false}}' > "$LOGIN_JSON"
"$RENDER" --runtime >/dev/null 2>&1
assert_false "[[ -e $RUN_DIR/text-consoles ]]" "--runtime removes it"

# The frozen session list. Every trap below must be absent from the
# list and logged; the positive controls fail the run if a valid entry is
# missing, so an over-strict check can't pass for a safe one.
echo "-- session choice --"
SD=/usr/share/wayland-sessions
SLD=/usr/local/share/wayland-sessions
SESSION_FIXTURES=/opt/hyprnux-login/tests/fixtures/sessions
FAKE_BINS=(/usr/bin/start-hyprland /usr/bin/kodi-standalone /usr/lib/plasma-dbus-run-session-if-needed
           /usr/bin/startplasma-wayland /usr/bin/fake-ok /usr/local/bin/fake-local /usr/bin/fake-ww
           /usr/bin/fake-nobody /usr/bin/fake-local-shadow /usr/local/bin/fake-local-shadow /usr/bin/fake-spacelink)
mkbin() { printf '#!/bin/sh\nexit 0\n' > "$1"; chmod 755 "$1"; chown root:root "$1"; }
desk() { printf '%s\n' "$3" > "$1/$2.desktop"; chmod 644 "$1/$2.desktop"; chown root:root "$1/$2.desktop"; }
sessions_reset() {
    reset_state
    rm -rf "$SD" "$SLD"; rm -f "${FAKE_BINS[@]}"
    install -d -m0755 -o root -g root "$SD" /usr/local/bin /usr/local/share
    mkbin /usr/bin/fake-ok
}
allow() {
    local extra=${1:-'{}'}
    jq -n --argjson extra "$extra" '{version: 1, sessions: {allowChoice: true}} * $extra' > "$LOGIN_JSON"
    chmod 644 "$LOGIN_JSON"
}
# left_out <file>: render-config logged that this file is not in the list
# (it quotes the name the way printf %q does).
left_out() { grep -qF -- "session $(printf '%q' "$1") left out" /tmp/render.log; }
ids() { jq -c '[(.sessions // [])[] | .id]' "$G"; }
logged() { grep -qF -- "$1" /tmp/render.log; }
ok_entry() { printf '[Desktop Entry]\nName=%s\nExec=/usr/bin/fake-ok\n' "$1"; }

echo "-- session choice: the positive control, from a real machine's four session files (uwsm absent) --"
sessions_reset
cp "$SESSION_FIXTURES"/*.desktop "$SD/"; chown root:root "$SD"/*.desktop; chmod 644 "$SD"/*.desktop
for b in /usr/bin/start-hyprland /usr/bin/kodi-standalone /usr/lib/plasma-dbus-run-session-if-needed /usr/bin/startplasma-wayland; do mkbin "$b"; done
rm -f /usr/bin/uwsm /usr/local/bin/uwsm
allow '{"language": "fr_FR"}'
run_render >/dev/null
assert_eq "$(ids)" '["kodi-gbm","plasma"]' "exactly Kodi and Plasma, by name (Hyprland is the built-in, uwsm is not installed)"
assert_eq "$(jq -c '.sessions[0]' "$G")" \
    "$(jq -cn --arg sha "$(sha256sum "$SD/kodi-gbm.desktop" | cut -d' ' -f1)" '{id: "kodi-gbm", name: "Kodi on GBM", argv: ["/usr/bin/kodi-standalone", "--windowing=gbm"], env: ["XDG_SESSION_TYPE=wayland", "XDG_SESSION_DESKTOP=kodi-gbm"], sha256: $sha}')" \
    "Kodi: bare name resolved in /usr/bin, no DesktopNames so no XDG_CURRENT_DESKTOP, sha256 of the file"
assert_eq "$(jq -c '.sessions[1]' "$G")" \
    "$(jq -cn --arg sha "$(sha256sum "$SD/plasma.desktop" | cut -d' ' -f1)" '{id: "plasma", name: "Plasma (Wayland)", argv: ["/usr/lib/plasma-dbus-run-session-if-needed", "/usr/bin/startplasma-wayland"], env: ["XDG_SESSION_TYPE=wayland", "XDG_CURRENT_DESKTOP=KDE", "XDG_SESSION_DESKTOP=plasma"], sha256: $sha}')" \
    "Plasma: exact argv, env and sha256"
assert_true "logged 'hyprland.desktop left out: the built-in Hyprnux session already starts it'" "the start-hyprland entry is dropped as a duplicate, and logged"
assert_true "logged 'hyprland-uwsm.desktop left out: TryExec'" "the uwsm entry is dropped for its missing TryExec, and logged"

echo "-- session choice: the setting off (default, or not a bool) writes no sessions key --"
echo '{"version": 1}' > "$LOGIN_JSON"; chmod 644 "$LOGIN_JSON"
run_render >/dev/null
assert_eq "$(jq -r 'has("sessions")' "$G")" "false" "no sessions key with the setting absent"
echo '{"version": 1, "sessions": {"allowChoice": "yes"}}' > "$LOGIN_JSON"
run_render >/dev/null
assert_eq "$(jq -r 'has("sessions")' "$G")" "false" "no sessions key with a non-bool setting"

echo "-- session choice: Name follows the login language: Name[ll_CC], then Name[ll], then Name --"
sessions_reset
desk "$SD" lang $'[Desktop Entry]\nName=Plain\nName[de]=Deutsch\nName[pt]=Portugues\nName[pt_BR]=Brasil\nExec=/usr/bin/fake-ok'
for pair in "pt_BR:Brasil" "pt:Portugues" "de_AT:Deutsch" "it:Plain"; do
    allow "{\"language\": \"${pair%%:*}\"}"; run_render >/dev/null
    assert_eq "$(jq -r '.sessions[0].name' "$G")" "${pair#*:}" "language ${pair%%:*} shows ${pair#*:}"
done

echo "-- session choice: every trapped session file is left out and logged --"
sessions_reset
mkbin /usr/bin/fake-ww; chmod 777 /usr/bin/fake-ww
mkbin /usr/bin/fake-nobody; chown nobody /usr/bin/fake-nobody
desk "$SD" good "$(ok_entry Good)"
desk "$SD" ww "$(ok_entry WW)"; chmod 666 "$SD/ww.desktop"
desk "$SD" gw "$(ok_entry GW)"; chmod 664 "$SD/gw.desktop"
desk "$SD" notroot "$(ok_entry NotRoot)"; chown nobody "$SD/notroot.desktop"
install -d /opt/elsewhere; desk /opt/elsewhere target "$(ok_entry Link)"; ln -s /opt/elsewhere/target.desktop "$SD/link.desktop"
desk "$SD" fieldf $'[Desktop Entry]\nName=F\nExec=/usr/bin/fake-ok %f'
desk "$SD" fieldu $'[Desktop Entry]\nName=U\nExec=/usr/bin/fake-ok %U'
desk "$SD" subst $'[Desktop Entry]\nName=Subst\nExec=/usr/bin/fake-ok $(id)'
desk "$SD" semi $'[Desktop Entry]\nName=Semi\nExec=/usr/bin/fake-ok ; id'
desk "$SD" quote $'[Desktop Entry]\nName=Quote\nExec=/usr/bin/fake-ok "a b"'
desk "$SD" relbin $'[Desktop Entry]\nName=RelBin\nExec=fake-nowhere'
desk "$SD" relpath $'[Desktop Entry]\nName=RelPath\nExec=bin/fake-ok'
desk "$SD" binww $'[Desktop Entry]\nName=BinWW\nExec=/usr/bin/fake-ww'
desk "$SD" binnobody $'[Desktop Entry]\nName=BinNobody\nExec=fake-nobody'
desk "$SD" '..x' "$(ok_entry DotDot)"
desk "$SD" 'a;b' "$(ok_entry Semi)"
desk "$SD" hyprnux "$(ok_entry Reserved)"
desk "$SD" default "$(ok_entry Reserved2)"
desk "$SD" html $'[Desktop Entry]\nName=<b>x</b>\nExec=/usr/bin/fake-ok'
printf '[Desktop Entry]\nName=Bad\xff\nExec=/usr/bin/fake-ok\n' > "$SD/notutf8.desktop"; chmod 644 "$SD/notutf8.desktop"
printf '[Desktop Entry]\nName=Nul\nExec=/usr/bin/fake-ok\n\0\n' > "$SD/nul.desktop"; chmod 644 "$SD/nul.desktop"
{ ok_entry Big; head -c 70000 /dev/zero | tr '\0' '#'; echo; } > "$SD/big.desktop"; chmod 644 "$SD/big.desktop"
desk "$SD" hidden $'[Desktop Entry]\nName=Hidden\nExec=/usr/bin/fake-ok\nHidden=true'
desk "$SD" nodisplay $'[Desktop Entry]\nName=NoDisplay\nExec=/usr/bin/fake-ok\nNoDisplay=true'
desk "$SD" tryexec $'[Desktop Entry]\nName=TryExec\nExec=/usr/bin/fake-ok\nTryExec=fake-not-installed'
desk "$SD" twice $'[Desktop Entry]\nName=Twice\nExec=/usr/bin/fake-ok\nExec=/usr/bin/fake-ok --other'
desk "$SD" twogroups $'[Desktop Entry]\nName=Two\nExec=/usr/bin/fake-ok\n[Desktop Entry]\nTryExec=fake-ok'
desk "$SD" 'a..b' "$(ok_entry DotDotInside)"
desk "$SD" hash $'[Desktop Entry]\nName=Hash\nExec=/usr/bin/fake-ok #x'
desk "$SD" glob $'[Desktop Entry]\nName=Glob\nExec=/usr/bin/fake-ok a[b]'
desk "$SD" nonascii $'[Desktop Entry]\nName=NonAscii\nExec=/usr/bin/fake-ok --title=Café'
install -d -m0755 '/opt/Vendor App'; mkbin '/opt/Vendor App/start'; ln -sf '/opt/Vendor App/start' /usr/bin/fake-spacelink
desk "$SD" spacelink $'[Desktop Entry]\nName=SpaceLink\nExec=fake-spacelink'
desk "$SD" $'nl\n' "$(ok_entry Newline)"
desk "$SD" link-type $'[Desktop Entry]\nType=Link\nName=Link type\nExec=/usr/bin/fake-ok'
desk "$SD" noname $'[Desktop Entry]\nName=‮​\nExec=/usr/bin/fake-ok'
mkfifo "$SD/fifo.desktop"
desk "$SD" badnames $'[Desktop Entry]\nName=BadNames\nExec=/usr/bin/fake-ok\nDesktopNames=KDE;x$y;'
allow
timeout 30 "$RENDER" >/tmp/render.log 2>&1
assert_eq "$(ids)" '["html","badnames","good"]' "only the three valid entries are listed (a fifo never blocks the render)"
assert_eq "$(jq -r '.sessions[] | select(.id == "html") | .name' "$G")" "<b>x</b>" "a Name holding HTML stays literal text"
assert_eq "$(jq -c '.sessions[] | select(.id == "badnames") | .env' "$G")" '["XDG_SESSION_TYPE=wayland","XDG_SESSION_DESKTOP=badnames"]' \
    "DesktopNames with a refused character: no XDG_CURRENT_DESKTOP"
for f in ww gw notroot link fieldf fieldu subst semi quote relbin relpath binww binnobody ..x 'a;b' a..b hyprnux default \
         notutf8 nul big hidden nodisplay tryexec twice twogroups link-type noname fifo hash glob nonascii spacelink $'nl\n'; do
    if left_out "$SD/$f.desktop"; then pass "trap $f.desktop is left out and logged"; else fail "trap $f.desktop is left out and logged"; fi
done
rm -rf /opt/elsewhere '/opt/Vendor App'

echo "-- session choice: the checks mean ASCII in a UTF-8 locale too (the service inherits the system's) --"
sessions_reset
desk "$SD" café "$(ok_entry Cafe)"
desk "$SD" kde $'[Desktop Entry]\nName=KDE-ish\nExec=/usr/bin/fake-ok\nDesktopNames=KDÉ;'
if localedef -i en_US -f UTF-8 en_US.UTF-8 >/dev/null 2>&1; then
    allow; LANG=en_US.UTF-8 LC_ALL=en_US.UTF-8 "$RENDER" >/tmp/render.log 2>&1
    assert_eq "$(ids)" '["kde"]' "under en_US.UTF-8, café.desktop is not a valid id"
    assert_eq "$(jq -c '.sessions[0].env' "$G")" '["XDG_SESSION_TYPE=wayland","XDG_SESSION_DESKTOP=kde"]' \
        "under en_US.UTF-8, DesktopNames=KDÉ sets no XDG_CURRENT_DESKTOP"
else
    fail "could not generate en_US.UTF-8 in the container, so the UTF-8 locale case did not run"
fi

echo "-- session choice: a quoted value in /etc/locale.conf still picks the names' language --"
sessions_reset
desk "$SD" lang $'[Desktop Entry]\nName=Plain\nName[de]=Deutsch\nExec=/usr/bin/fake-ok'
locale_backup=$(mktemp); cp -a /etc/locale.conf "$locale_backup" 2>/dev/null || : > "$locale_backup"
printf "LANG='de_DE.UTF-8'\n" > /etc/locale.conf
allow; run_render >/dev/null
assert_eq "$(jq -r '.sessions[0].name' "$G")" "Deutsch" "LANG='de_DE.UTF-8' in locale.conf gives Name[de]"
cp "$locale_backup" /etc/locale.conf; rm -f "$locale_backup"

echo "-- session choice: a folder that is not root-only is left out whole --"
sessions_reset
desk "$SD" good "$(ok_entry Good)"
chmod 777 "$SD"
allow; run_render >/dev/null
assert_eq "$(jq -r 'has("sessions")' "$G")" "false" "a world-writable session folder gives no list"
assert_true "logged 'session folder $SD left out'" "and is logged"
chmod 755 "$SD"
install -d -m0755 "$SLD"; desk "$SLD" local "$(ok_entry Local)"
chown nobody /usr/local/share
run_render >/dev/null
assert_eq "$(ids)" '["good"]' "a /usr/local parent not owned by root: that folder is left out, /usr still listed"
chown root /usr/local/share

echo "-- session choice: /usr/local wins on the same id, even when its entry is refused --"
sessions_reset
install -d -m0755 "$SLD"
desk "$SD" same "$(ok_entry FromUsr)"
desk "$SLD" same "$(ok_entry FromLocal)"
mkbin /usr/local/bin/fake-local
desk "$SLD" onlylocal $'[Desktop Entry]\nName=OnlyLocal\nExec=fake-local'
desk "$SLD" masked $'[Desktop Entry]\nName=Masked\nExec=/usr/bin/fake-ok\nHidden=true'
desk "$SD" masked "$(ok_entry Unmasked)"
mkbin /usr/bin/fake-local-shadow; mkbin /usr/local/bin/fake-local-shadow; chmod 777 /usr/local/bin/fake-local-shadow
desk "$SD" shadow $'[Desktop Entry]\nName=Shadow\nExec=fake-local-shadow'
allow; run_render >/dev/null
assert_eq "$(jq -c '[.sessions[] | [.id, .name]]' "$G")" '[["same","FromLocal"],["onlylocal","OnlyLocal"]]' \
    "same id: only the /usr/local entry; a hidden /usr/local entry masks the /usr one"
assert_eq "$(jq -c '.sessions[] | select(.id == "onlylocal") | .argv' "$G")" '["/usr/local/bin/fake-local"]' "a bare name is found in /usr/local/bin first"
assert_true "left_out $SD/shadow.desktop" "a refused /usr/local/bin program never falls back to /usr/bin"

echo "-- session choice: the caps: 32 files read, 16 entries kept --"
sessions_reset
for i in $(seq -w 0 32); do desk "$SD" "s$i" "$(ok_entry "Name $i")"; done
allow; run_render >/dev/null
assert_eq "$(jq -r '.sessions | length' "$G")" "16" "16 entries at most"
assert_eq "$(jq -r '[.sessions[] | .id] | join(" ")' "$G")" "$(seq -w 0 15 | sed 's/^/s/' | paste -sd' ')" "the first 16 by name are kept"
assert_true "logged '$SD/s32.desktop left out: more than 32 session files'" "the 33rd file is not read, and is logged"
assert_true "logged 'sessions left out (more than 16)'" "the entries past 16 are logged"
rm -rf "$SD" "$SLD"; rm -f "${FAKE_BINS[@]}"

echo "-- first boot: firstBoot only while the root engine's armed file is there --"
reset_state
rm -rf /run/hyprnux-firstboot
run_render >/dev/null
assert_eq "$(jq -r 'has("firstBoot")' "$RUN_DIR/greeter.json")" "false" "no firstBoot key when the machine is not armed"
install -d -m0755 /run/hyprnux-firstboot
: > /run/hyprnux-firstboot/armed
run_render >/dev/null
assert_eq "$(jq -c .firstBoot "$RUN_DIR/greeter.json")" '{"socket":"/run/hyprnux-firstboot/wizard.sock"}' \
    "armed: firstBoot names the wizard socket"
echo '{ not json at all' > "$LOGIN_JSON"
run_render >/dev/null
assert_eq "$(jq -r .firstBoot.socket "$RUN_DIR/greeter.json")" "/run/hyprnux-firstboot/wizard.sock" \
    "armed: firstBoot kept when login.json is ignored"
rm -f /run/hyprnux-firstboot/armed "$LOGIN_JSON"
: > /run/hyprnux-firstboot/target
ln -s target /run/hyprnux-firstboot/armed
run_render >/dev/null
assert_eq "$(jq -r 'has("firstBoot")' "$RUN_DIR/greeter.json")" "false" "a symlinked armed file is not trusted"
rm -rf /run/hyprnux-firstboot

# When login.json says nothing about look.background, the
# background is the Hyprnux picture the backgrounds package installs at one
# fixed path, if it passes the checks a chosen picture passes; else the
# colour, with no warning. Anything login.json says about it wins, as before.
echo "-- the default background is the Hyprnux picture, when it is installed --"
DEFAULT_BG=/usr/share/backgrounds/hyprnux/default.jpg
MINE_BG=/usr/share/backgrounds/hyprnux-login/mine.png
PICTURE='{"mode":"image","image":"/usr/share/backgrounds/hyprnux/default.jpg","color":"#080A1E"}'
COLOUR='{"mode":"color","image":null,"color":"#080A1E"}'
# The picture, its mode and its colour (the overshoot has its own checks, further down).
bg() { jq -c '.look.background | {mode, image, color}' "$G"; }
# quiet: the last render logged no warning or error and wrote no safe config.
quiet() { ! grep -qE '\[render-config\] (warning|error):' /tmp/render.log; }
bg_reset() {
    reset_state
    rm -rf /usr/share/backgrounds/hyprnux /opt/elsewhere-bg "$MINE_BG"
    install -d -m0755 -o root -g root /usr/share/backgrounds /usr/share/backgrounds/hyprnux /usr/share/backgrounds/hyprnux-login
}
put_jpeg() { printf '\xff\xd8\xff\xe0\x00\x10\x4a\x46\x49\x46' > "$1"; chown root:root "$1"; chmod 0644 "$1"; }
login() { echo "$1" > "$LOGIN_JSON"; chmod 644 "$LOGIN_JSON"; }
# check_bg <want> <what>: one render, then its exit code, background and log.
check_bg() {
    local code
    code=$(run_render)
    assert_eq "$code $(bg)" "0 $1" "$2"
    quiet && pass "$2: nothing logged as a warning or an error" || fail "$2: nothing logged as a warning or an error ($(cat /tmp/render.log))"
}

bg_reset
check_bg "$COLOUR" "no Hyprnux picture installed, no login.json: the plain colour"
login '{"version": 1, "look": {"theme": "light"}}'
check_bg "$COLOUR" "no Hyprnux picture installed, nothing about the background: the plain colour"

bg_reset
put_jpeg "$DEFAULT_BG"
check_bg "$PICTURE" "the Hyprnux picture installed, no login.json: that picture"
for lj in '{"version": 1}' '{"look": {"theme": "light"}}' '{"look": {"background": null}}' '{"look": {"background": {}}}' \
          '{"look": {"background": ""}}' '{"look": {"background": {"mode": null, "image": "", "color": null}}}' \
          '{"look": {"background": {"other": 1}}}' '{"look": "dark"}' '{"version": 2, "look": {"background": {"mode": "color"}}}'; do
    login "$lj"
    check_bg "$PICTURE" "the Hyprnux picture installed, login.json $lj: that picture"
done

echo "-- default background: anything login.json says about the background wins, as before --"
put_jpeg "$MINE_BG"
login '{"look": {"background": {"mode": "color"}}}'
check_bg "$COLOUR" "mode color: the colour"
login '{"look": {"background": {"color": "#224466"}}}'
check_bg '{"mode":"color","image":null,"color":"#224466"}' "a colour alone (the Login page writes only the key it changed): that colour"
login "{\"look\": {\"background\": {\"mode\": \"image\", \"image\": \"$MINE_BG\"}}}"
check_bg "{\"mode\":\"image\",\"image\":\"$MINE_BG\",\"color\":\"#080A1E\"}" "a chosen picture: that picture"
login '{"look": {"background": {"mode": "image", "image": "/etc/shadow"}}}'
check_bg "$COLOUR" "a refused picture: the colour, never the Hyprnux picture"
login '{"look": {"background": {"mode": "image"}}}'
check_bg "$COLOUR" "mode image with no picture: the colour"
login "{\"look\": {\"background\": {\"image\": \"$MINE_BG\"}}}"
check_bg "{\"mode\":\"image\",\"image\":\"$MINE_BG\",\"color\":\"#080A1E\"}" "a picture with no mode: that picture"
login "{\"look\": {\"background\": {\"image\": \"$MINE_BG\", \"color\": \"#224466\"}}}"
check_bg "{\"mode\":\"image\",\"image\":\"$MINE_BG\",\"color\":\"#224466\"}" "a picture and a colour with no mode: that picture"
login "{\"look\": {\"background\": {\"mode\": \"color\", \"image\": \"$MINE_BG\"}}}"
check_bg "$COLOUR" "mode color with a picture: the colour"
login '{"look": {"background": {"image": "/etc/shadow"}}}'
check_bg "$COLOUR" "a refused picture with no mode: the colour, never the Hyprnux picture"
login '{"look": {"background": {"mode": "picture"}}}'
check_bg "$COLOUR" "an unknown mode: the colour"

echo "-- default background: a Hyprnux picture that fails a check gives the colour, quietly --"
rm -f "$LOGIN_JSON"
chmod 0600 "$DEFAULT_BG"
check_bg "$COLOUR" "not readable by everyone (0600)"
rm -f "$DEFAULT_BG"; mkdir "$DEFAULT_BG"
check_bg "$COLOUR" "a folder"
rmdir "$DEFAULT_BG"; truncate -s $((32 * 1024 * 1024 + 1)) "$DEFAULT_BG"; chmod 0644 "$DEFAULT_BG"
check_bg "$COLOUR" "larger than 32 MiB"
rm -f "$DEFAULT_BG"; install -d -m0755 /opt/elsewhere-bg; put_jpeg /opt/elsewhere-bg/pic.jpg
ln -s /opt/elsewhere-bg/pic.jpg "$DEFAULT_BG"
check_bg "$COLOUR" "a symlink out of /usr/share/backgrounds"
useradd -m -s /bin/bash bghome 2>/dev/null || true
put_jpeg /home/bghome/pic.jpg
rm -f "$DEFAULT_BG"; ln -s /home/bghome/pic.jpg "$DEFAULT_BG"
check_bg "$COLOUR" "a symlink into a home folder"
rm -f "$DEFAULT_BG"; ln -s /usr/share/backgrounds/hyprnux/gone.jpg "$DEFAULT_BG"
check_bg "$COLOUR" "a dangling symlink"
rm -f "$DEFAULT_BG"; ln -s ../hyprnux-login/mine.png "$DEFAULT_BG"
check_bg "{\"mode\":\"image\",\"image\":\"$MINE_BG\",\"color\":\"#080A1E\"}" \
    "a symlink to a picture in /usr/share/backgrounds passes, as a chosen picture does, under its real path"
rm -f "$DEFAULT_BG"
DEFAULT_BACKGROUND="$MINE_BG" "$RENDER" >/tmp/render.log 2>&1
assert_eq "$(bg)" "$COLOUR" "the path is fixed: an environment variable cannot name another picture"

# The colour's default is the boot splash's (#080A1E), the first
# frame's, wherever it is written. The safe config (write_safe_config, only
# reached when render-config fails part-way, which no input here causes) is
# read as text.
echo "-- one colour default, the boot splash's #080A1E --"
assert_eq "$(grep -oE 'look_bg_color="#[0-9A-Fa-f]{6}"' "$RENDER" | sort -u)" 'look_bg_color="#080A1E"' \
    "the safe config's colour is the same default"
assert_eq "$(jq -r '.. | objects | select(.key? == "look.background.color") | .default' /usr/share/hyprnux/settings.d/hyprnux-login/page.json)" \
    "#080A1E" "the Login page shows the same default"
assert_true "grep -qF 'background: { mode: \"color\", image: null, color: \"#080A1E\", overshoot: 20, fill: \"fill\" }' /usr/share/hyprnux-login/shell/modules/greeter/GreeterConfig.js" \
    "the greeter's own fallback (GreeterConfig.js's example) is the same colour"

# The clock's default is 24-hour, as on the desktop, wherever it is written ("auto", the language's habit, stays
# an option). The safe config is read as text, as above; on the Login page, the control is the object that names the
# key and has a default (the page's summary names the key too).
echo "-- one clock default, 24-hour --"
assert_eq "$(grep -oE 'look_clock_format=[0-9a-z]+' "$RENDER" | sort -u)" 'look_clock_format=24h' \
    "the safe config's clock is the same default"
assert_eq "$(jq -r '.. | objects | select(.key? == "look.clock.format" and has("default")) | .default' /usr/share/hyprnux/settings.d/hyprnux-login/page.json)" \
    "24h" "the Login page shows the same default"
assert_true "grep -qF 'clock: { format: \"24h\", showDate: true }' /usr/share/hyprnux-login/shell/modules/greeter/GreeterConfig.js" \
    "the greeter's own fallback (GreeterConfig.js's example) is the same format"
reset_state
echo '{"version": 1, "look": {"clock": {"format": "auto"}}}' >"$LOGIN_JSON"
chmod 644 "$LOGIN_JSON"
run_render >/dev/null
assert_eq "$(jq -r .look.clock.format "$RUN_DIR/greeter.json")" "auto" "auto, asked for, is kept"

# The login screen frames its picture as the desktop frames its
# panorama on the first workspace: wider than the screen by the shell's
# wallpaper.panoramic.overshoot percent, read from the shell's defaults and
# its /etc tier (never a home folder), 0 when the panorama is off or the fill
# is neither fill nor stretch (stretch keeps it, and the login screen
# stretches its picture too). Untrusted shell files are skipped, quietly.
echo "-- the picture's overshoot follows the desktop's panorama --"
SHELL_DEFAULTS=/usr/share/hyprnux/shell/config/default.json
SHELL_SYSTEM=/etc/hyprnux-shell/config.json
overshoot() { jq -c '.look.background.overshoot' "$G"; }
fill() { jq -r '.look.background.fill' "$G"; }
shell_reset() {
    rm -rf /usr/share/hyprnux/shell /etc/hyprnux-shell
    install -d -m0755 -o root -g root /usr/share/hyprnux/shell /usr/share/hyprnux/shell/config /etc/hyprnux-shell
}
# shell_file <path> <json>: a root-owned 0644 shell config file.
shell_file() { echo "$2" > "$1"; chown root:root "$1"; chmod 0644 "$1"; }
# check_overshoot <want> <what>: one render, then its exit code, overshoot and log.
check_overshoot() {
    local code
    code=$(run_render)
    assert_eq "$code $(overshoot)" "0 $1" "$2"
    quiet && pass "$2: nothing logged as a warning or an error" || fail "$2: nothing logged as a warning or an error ($(cat /tmp/render.log))"
}

reset_state
rm -rf /usr/share/hyprnux/shell /etc/hyprnux-shell
check_overshoot 20 "no shell config at all: the shell's default, 20"
shell_reset
check_overshoot 20 "the shell's config folders, empty: 20"
shell_file "$SHELL_DEFAULTS" '{"wallpaper": {"fillMode": "fill", "panoramic": {"enabled": true, "overshoot": 30}}}'
check_overshoot 30 "the shell's defaults say 30: 30"
shell_file "$SHELL_SYSTEM" '{"wallpaper": {"panoramic": {"overshoot": 35}}}'
check_overshoot 35 "the /etc tier says 35 over the defaults' 30: 35"
shell_file "$SHELL_SYSTEM" '{"wallpaper": {"panoramic": {"enabled": false}}}'
check_overshoot 0 "the /etc tier turns the panorama off: 0"
for off in null 0 '""'; do
    shell_file "$SHELL_SYSTEM" "{\"wallpaper\": {\"panoramic\": {\"enabled\": $off}}}"
    check_overshoot 0 "the /etc tier sets the panorama's enabled to $off (off for the shell): 0"
done
# Fill and stretch: the desktop draws its panorama under both, and
# the login screen crops or stretches its picture as the desktop does. Under
# any other fill the desktop has no panorama: 0, and the login screen crops.
shell_file "$SHELL_SYSTEM" '{"wallpaper": {"fillMode": "fill"}}'
check_overshoot 30 "the /etc tier's fill is fill: the defaults' 30"
assert_eq "$(fill)" "fill" "the /etc tier's fill is fill: the login screen crops"
shell_file "$SHELL_SYSTEM" '{"wallpaper": {"fillMode": "stretch"}}'
check_overshoot 30 "the /etc tier's fill is stretch: the defaults' 30, the desktop's panorama"
assert_eq "$(fill)" "stretch" "the /etc tier's fill is stretch: the login screen stretches too"
shell_file "$SHELL_SYSTEM" '{"wallpaper": {"fillMode": "stretch", "panoramic": {"enabled": false}}}'
check_overshoot 0 "stretch with the panorama off: 0"
assert_eq "$(fill)" "stretch" "stretch with the panorama off: still stretched, as the desktop"
for fill in '"fit"' '"center"' '"tile"' '"cover"' '"Fill"' '"Stretch"' '""' null 5; do
    shell_file "$SHELL_SYSTEM" "{\"wallpaper\": {\"fillMode\": $fill}}"
    check_overshoot 0 "the /etc tier's fill is $fill, neither fill nor stretch: 0"
    assert_eq "$(fill)" "fill" "the /etc tier's fill is $fill: the login screen crops"
done
shell_file "$SHELL_SYSTEM" '{}'
shell_file "$SHELL_DEFAULTS" '{"wallpaper": {"panoramic": {"overshoot": 30}}}'
check_overshoot 30 "no fill in either file: the shell's own default fill, 30"
shell_file "$SHELL_DEFAULTS" '{"wallpaper": {"fillMode": "fill", "panoramic": {"enabled": true, "overshoot": 30}}}'
for v in '"35":20' 'true:20' '[35]:20' 'null:20' '500:100' '-5:0' '12.345:12.35' '0.000001:0' '0:0' '100:100'; do
    shell_file "$SHELL_SYSTEM" "{\"wallpaper\": {\"panoramic\": {\"overshoot\": ${v%:*}}}}"
    check_overshoot "${v##*:}" "the /etc tier's overshoot ${v%:*}: ${v##*:}"
done
shell_file "$SHELL_SYSTEM" '{"wallpaper": 5}'
check_overshoot 20 "the /etc tier's wallpaper is no object (the shell's lookup falls back): 20"
shell_file "$SHELL_SYSTEM" '{"wallpaper": {"panoramic": [35]}}'
check_overshoot 20 "the /etc tier's panoramic is no object (the shell's lookup falls back): 20"
for sys in '[{"wallpaper": {"panoramic": {"overshoot": 35}}}]' '{ not json'; do
    shell_file "$SHELL_SYSTEM" "$sys"
    check_overshoot 30 "the /etc tier $sys, no JSON object: skipped, the defaults' 30"
done

# Each file reaches jq as a file, never as an argument (at most 128 KiB,
# MAX_ARG_STRLEN): one up to 1 MiB is read whole. One that does not come
# through as exactly one JSON value gives 20, never a half-read file.
echo "-- shell config: a large shell config file is read; one that is not one JSON value gives 20 --"
# big_file <path> <bytes>: a root-owned 0644 shell config file of exactly <bytes> bytes that says 35.
big_file() {
    local open='{"wallpaper": {"panoramic": {"overshoot": 35}}, "pad": "' close='"}'
    { printf '%s' "$open"; head -c "$(( $2 - ${#open} - ${#close} ))" /dev/zero | tr '\0' 'x'; printf '%s' "$close"; } > "$1"
    chown root:root "$1"; chmod 0644 "$1"
}
big_file "$SHELL_SYSTEM" 204800
assert_eq "$(stat -c '%s' "$SHELL_SYSTEM")" "204800" "the /etc tier fixture is 200 KiB, past an argument's 128 KiB"
check_overshoot 35 "the /etc tier of 200 KiB, root, 0644: its 35"
big_file "$SHELL_SYSTEM" 1048576
assert_eq "$(stat -c '%s' "$SHELL_SYSTEM")" "1048576" "the /etc tier fixture is exactly 1 MiB"
check_overshoot 35 "the /etc tier of exactly 1 MiB, the largest accepted: its 35"
shell_file "$SHELL_SYSTEM" ''
check_overshoot 20 "the /etc tier empty, no JSON value: 20"
shell_file "$SHELL_SYSTEM" '{"wallpaper": {"panoramic": {"overshoot": 35}}} {}'
check_overshoot 20 "the /etc tier with two JSON values: 20, never the first one's 35"
shell_file "$SHELL_SYSTEM" '{"wallpaper": {"panoramic": {"overshoot": 35}}} { not json'
check_overshoot 20 "the /etc tier with a JSON value, then no JSON: 20, never the first one's 35"
rm -f "$SHELL_SYSTEM"

echo "-- shell config: an untrusted shell config file is skipped --"
shell_file "$SHELL_SYSTEM" '{"wallpaper": {"panoramic": {"overshoot": 35}}}'
chmod 0664 "$SHELL_SYSTEM"
check_overshoot 30 "the /etc tier group-writable (0664): skipped, the defaults' 30"
chmod 0646 "$SHELL_SYSTEM"
check_overshoot 30 "the /etc tier world-writable (0646): skipped, the defaults' 30"
chmod 0644 "$SHELL_SYSTEM"
useradd -M -s /usr/bin/nologin shellcfg 2>/dev/null || true
chown shellcfg "$SHELL_SYSTEM"
check_overshoot 30 "the /etc tier owned by another user: skipped, the defaults' 30"
chown root:root "$SHELL_SYSTEM"
mv "$SHELL_SYSTEM" /etc/hyprnux-shell/real.json
ln -s real.json "$SHELL_SYSTEM"
check_overshoot 30 "the /etc tier a symlink: skipped, the defaults' 30"
rm -f "$SHELL_SYSTEM" /etc/hyprnux-shell/real.json
mkdir "$SHELL_SYSTEM"
check_overshoot 30 "the /etc tier a folder: skipped, the defaults' 30"
rmdir "$SHELL_SYSTEM"
{ printf '{"wallpaper": {"panoramic": {"overshoot": 35}}, "pad": "'; head -c 1048576 /dev/zero | tr '\0' 'x'; printf '"}\n'; } > "$SHELL_SYSTEM"
chown root:root "$SHELL_SYSTEM"; chmod 0644 "$SHELL_SYSTEM"
check_overshoot 30 "the /etc tier larger than 1 MiB: skipped, the defaults' 30"
rm -f "$SHELL_SYSTEM"
chmod 0664 "$SHELL_DEFAULTS"
check_overshoot 20 "the shell's defaults group-writable: skipped, the shell's default, 20"
chmod 0644 "$SHELL_DEFAULTS"

echo "-- shell config: a home folder's shell config is never read --"
useradd -m -s /bin/bash shellhome 2>/dev/null || true
for home in /root /home/shellhome; do
    install -d -m0755 "$home/.config/hyprnux-shell"
    echo '{"wallpaper": {"panoramic": {"overshoot": 50}}}' > "$home/.config/hyprnux-shell/config.json"
done
check_overshoot 30 "a user's own overshoot (50, in ~/.config): not followed, the defaults' 30"
assert_eq "$(SHELL_DEFAULTS=/root/.config/hyprnux-shell/config.json SHELL_SYSTEM_CONFIG=/root/.config/hyprnux-shell/config.json \
    "$RENDER" >/tmp/render.log 2>&1; overshoot)" "30" "the paths are fixed: an environment variable cannot name another file"
rm -rf /root/.config/hyprnux-shell
userdel -r shellhome 2>/dev/null || true
userdel shellcfg 2>/dev/null || true

# login.json's look.background.overshoot, the admin's word, comes
# before the shell's tiers, clamped and rounded the same way; anything but a
# number leaves the shell's. The fill stays the desktop's.
echo "-- login.json's overshoot comes first --"
shell_file "$SHELL_DEFAULTS" '{"wallpaper": {"fillMode": "fill", "panoramic": {"enabled": true, "overshoot": 30}}}'
rm -f "$SHELL_SYSTEM"
for v in '45:45' '0:0' '100:100' '500:100' '-5:0' '12.345:12.35' '0.000001:0' '1e400:100'; do
    reset_state
    echo "{\"version\": 1, \"look\": {\"background\": {\"overshoot\": ${v%:*}}}}" > "$LOGIN_JSON"
    check_overshoot "${v##*:}" "login.json's overshoot ${v%:*}, over the shell's 30: ${v##*:}"
done
for v in '"45"' true null '[45]' '{"v": 45}' '""'; do
    reset_state
    echo "{\"version\": 1, \"look\": {\"background\": {\"overshoot\": $v}}}" > "$LOGIN_JSON"
    check_overshoot 30 "login.json's overshoot $v, no number: the shell's 30"
done
for v in '{"version": 1, "look": 5}' '{"version": 1, "look": {"background": "x"}}' '{"version": 1}'; do
    reset_state
    echo "$v" > "$LOGIN_JSON"
    check_overshoot 30 "login.json $v: the shell's 30"
done
reset_state
echo '{"version": 1, "look": {"background": {"overshoot": 45}}}' > "$LOGIN_JSON"
shell_file "$SHELL_SYSTEM" '{"wallpaper": {"panoramic": {"enabled": false}}}'
check_overshoot 45 "login.json's 45 with the desktop's panorama off: the admin's 45"
shell_file "$SHELL_SYSTEM" '{"wallpaper": {"fillMode": "stretch"}}'
check_overshoot 45 "login.json's 45 under the desktop's stretch: 45"
assert_eq "$(fill)" "stretch" "login.json's overshoot leaves the desktop's stretch"
shell_file "$SHELL_SYSTEM" '{ not json'
check_overshoot 45 "login.json's 45 with a broken /etc tier: still 45"
chmod 0666 "$LOGIN_JSON"
check_overshoot 30 "a world-writable login.json is ignored whole: the shell's 30"
rm -f "$SHELL_SYSTEM"
reset_state

echo "-- the safe config and the greeter's fallback say 20 --"
assert_eq "$(grep -oE 'look_bg_overshoot=[0-9]+' "$RENDER" | sort -u)" 'look_bg_overshoot=20' \
    "the safe config's overshoot is the shell's default"
assert_true "grep -qF 'overshoot: _overshoot(background.overshoot, ex.look.background.overshoot)' /usr/share/hyprnux-login/shell/modules/greeter/GreeterConfig.js" \
    "the greeter reads the key, with its example's 20 when greeter.json lacks it"
assert_eq "$(grep -oE 'look_bg_fill=[a-z]+' "$RENDER" | sort -u)" 'look_bg_fill=fill' "the safe config crops"
assert_true "grep -qF 'fill: _enum(background.fill, [\"fill\", \"stretch\"], ex.look.background.fill)' /usr/share/hyprnux-login/shell/modules/greeter/GreeterConfig.js" \
    "the greeter reads the fill, cropped when greeter.json lacks it"
rm -rf /usr/share/hyprnux/shell /etc/hyprnux-shell

echo "-- default background: file access, traced: only the fixed path, nothing in a home folder --"
if ! command -v strace >/dev/null 2>&1; then
    fail "strace is missing (run-tests.sh installs it), so the file-access checks did not run"
elif ! strace -f -qq -o /dev/null true 2>/dev/null; then
    echo "  SKIP - this container cannot ptrace, so the file-access checks did not run"
else
    # traced_render: one render under strace (file syscalls, every child).
    # HOME=/ keeps jq's own start-up file, ~/.jq, out of /root.
    # TRACED_RC is strace's own exit status (render-config's: it exits 0 always).
    traced_render() {
        HOME=/ strace -f -qq -s 4096 -e trace=%file -o /tmp/render.strace "$RENDER" >/tmp/render.log 2>&1
        TRACED_RC=$?
    }
    # Every quoted absolute path in the trace. A string holding an escaped
    # quote is no path: jq's --argjson '"/usr/…/default.jpg"', for one.
    traced_paths() { grep -oE '"/[^"\\]*"' /tmp/render.strace | tr -d '"' | sort -u; }
    # check_lookup <what>: the fixed path is among the traced paths. No pipe
    # into `grep -q`: under pipefail an early exit could fail the pipeline.
    # A miss prints what tells a flake apart: strace's exit status, the trace
    # size, render-config's own log (a "falling back to the safe config"
    # warning means it died part-way and never looked at the picture) and the
    # trace lines that name the path.
    check_lookup() {
        local paths; paths=$(traced_paths)
        if grep -qxF "$DEFAULT_BG" <<<"$paths"; then
            pass "$1"
        else
            fail "$1 (strace exit $TRACED_RC; $(wc -l </tmp/render.strace) trace lines; render.log: $(tr '\n' ' ' </tmp/render.log); trace: $(grep -E 'default\.jpg|readlink|stat' /tmp/render.strace | head -8 | cut -c1-220 | paste -sd'|'))"
        fi
    }
    # not_safe_config: render-config ran to its end, not into its fallback.
    not_safe_config() { ! grep -q 'falling back to the safe config' /tmp/render.log; }
    # Under /usr/share/backgrounds/, only the fixed path and its own folder.
    other_bg_paths() { traced_paths | grep -E '^/usr/share/backgrounds/' | grep -vxE '/usr/share/backgrounds/hyprnux(/default\.jpg)?' | paste -sd' '; }
    home_paths() { traced_paths | grep -E '^/(home|root)(/|$)' | paste -sd' '; }
    bg_reset
    put_jpeg "$MINE_BG"
    traced_render
    assert_eq "$(bg)" "$COLOUR" "traced, no Hyprnux picture: the colour"
    assert_true not_safe_config "traced, no Hyprnux picture: render-config ran to its end (no safe-config fallback)"
    check_lookup "traced, no Hyprnux picture: the fixed path is looked up"
    assert_eq "$(other_bg_paths)" "" "traced, no Hyprnux picture: nothing else under /usr/share/backgrounds is touched"
    assert_eq "$(home_paths)" "" "traced, no Hyprnux picture: no path under /home or /root"
    put_jpeg "$DEFAULT_BG"
    traced_render
    assert_eq "$(bg)" "$PICTURE" "traced, the Hyprnux picture: that picture"
    assert_true not_safe_config "traced, the Hyprnux picture: render-config ran to its end (no safe-config fallback)"
    check_lookup "traced, the Hyprnux picture: the fixed path is looked up"
    assert_eq "$(other_bg_paths)" "" "traced, the Hyprnux picture: nothing else under /usr/share/backgrounds is touched"
    assert_eq "$(home_paths)" "" "traced, the Hyprnux picture: no path under /home or /root"
    assert_false "grep -E '(open|openat|openat2|creat)\\(' /tmp/render.strace | grep -qF '\"$DEFAULT_BG\"'" \
        "traced, the Hyprnux picture: render-config never opens it (the greeter reads it)"
    rm -f "$DEFAULT_BG"; ln -s /home/bghome/pic.jpg "$DEFAULT_BG"
    traced_render
    assert_eq "$(bg)" "$COLOUR" "traced, a symlink into a home folder: the colour"
    assert_false "grep -E '(open|openat|openat2|creat|execve|execveat)\\(' /tmp/render.strace | grep -qE '\"/home/'" \
        "traced, a symlink into a home folder: nothing there is opened or run"
    rm -f /tmp/render.strace
fi
rm -rf /usr/share/backgrounds/hyprnux /opt/elsewhere-bg "$MINE_BG" "$LOGIN_JSON"
userdel -r bghome 2>/dev/null || true

# The greeter.json contract fixture. Every login.json field below
# holds a valid NON-default value; the shell's tst_greeter_contract.qml parses
# the committed greeter.json and checks each leaf came through, so a key
# renamed on either side breaks one of the two tests. Regenerate it with
# `tests/run-tests.sh --update-fixtures` after a deliberate change.
echo "-- the greeter.json contract fixture --"
FIXTURE=/opt/hyprnux-login/tests/fixtures/greeter-all-fields.json
os_release_backup=$(mktemp)
cp -a /usr/lib/os-release "$os_release_backup"
rm -rf /var/lib/AccountsService/icons /usr/share/backgrounds/hyprnux-login/fixture.png /usr/share/hyprnux/logos/fixture.png
reset_state
run_render >/dev/null
defaults=$(jq -c . "$RUN_DIR/greeter.json")

useradd -m -s /bin/bash fixtureuser 2>/dev/null || true
install -d -m0755 /var/lib/AccountsService/icons /usr/share/backgrounds/hyprnux-login /usr/share/hyprnux/logos
png='\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x01\x02\x03\x04'
printf "$png" > /var/lib/AccountsService/icons/fixtureuser
printf "$png" > /usr/share/backgrounds/hyprnux-login/fixture.png
printf "$png" > /usr/share/hyprnux/logos/fixture.png
chmod 644 /var/lib/AccountsService/icons/fixtureuser /usr/share/backgrounds/hyprnux-login/fixture.png \
    /usr/share/hyprnux/logos/fixture.png
sed -i '/^VARIANT_ID=/d' /usr/lib/os-release && echo 'VARIANT_ID=pro' >> /usr/lib/os-release
install -d -m0755 /usr/share/wayland-sessions
printf '#!/bin/sh\nexit 0\n' > /usr/bin/fake-fixture-session; chmod 755 /usr/bin/fake-fixture-session
printf '[Desktop Entry]\nName=Fixture desktop\nName[fr]=Bureau fixture\nExec=/usr/bin/fake-fixture-session --wayland\nDesktopNames=Fixture;Test;\n' \
    > /usr/share/wayland-sessions/fixture.desktop
chmod 644 /usr/share/wayland-sessions/fixture.desktop
# The desktop's panorama: the shell's /etc tier stretches its picture,
# not the default fill; login.json's own overshoot (40) comes before
# the tier's 35, and both differ from the default 20.
install -d -m0755 /etc/hyprnux-shell
echo '{"wallpaper": {"fillMode": "stretch", "panoramic": {"overshoot": 35}}}' > /etc/hyprnux-shell/config.json
chmod 644 /etc/hyprnux-shell/config.json
cat > "$LOGIN_JSON" <<'EOF'
{
  "version": 1,
  "users": { "showList": false, "rememberLast": false, "hidden": ["guest"] },
  "sessions": { "allowChoice": true },
  "keyboard": { "layout": "de", "variant": "nodeadkeys", "model": "pc105", "options": "caps:escape", "numlock": true },
  "look": { "theme": "light", "style": "card", "accentColor": "#336699",
            "background": { "mode": "image", "image": "/usr/share/backgrounds/hyprnux-login/fixture.png", "color": "#224466",
                            "overshoot": 40 },
            "message": "If found, please call 06 00 00 00 00", "showHostname": true,
            "clock": { "format": "12h", "showDate": false },
            "logo": { "mode": "image", "image": "/usr/share/hyprnux/logos/fixture.png" }, "glass": false },
  "legal": { "enabled": true, "title": "Terms of use", "text": "Authorised users only. Activity may be logged." },
  "a11y": { "onScreenKeyboard": "always", "reduceMotion": true, "highContrast": true },
  "screen": { "offAfter": 300, "ambientAfter": 45, "card": "pointer" },
  "power": { "showButtons": false },
  "language": "fr_FR"
}
EOF
chmod 644 "$LOGIN_JSON"
run_render >/dev/null
jq . "$RUN_DIR/greeter.json" > /tmp/greeter-all-fields.json
cp -a "$os_release_backup" /usr/lib/os-release && rm -f "$os_release_backup"
rm -f /usr/share/backgrounds/hyprnux-login/fixture.png /usr/share/hyprnux/logos/fixture.png
rm -rf /var/lib/AccountsService/icons /usr/share/wayland-sessions /usr/bin/fake-fixture-session /etc/hyprnux-shell
userdel -r fixtureuser 2>/dev/null || true

# Only what describes the machine itself may equal the defaults.
same=$(jq -rn --argjson d "$defaults" --slurpfile f /tmp/greeter-all-fields.json '
    $f[0] | [paths(scalars) as $p | select(getpath($p) == ($d | getpath($p))) | $p | map(tostring) | join(".")]
    - ["version", "users.uidMin", "users.uidMax"] | join(" ")')
assert_eq "$same" "" "every greeter.json leaf in the fixture differs from its default (a new key needs a value above)"
assert_eq "$(jq -r '[.users.avatars.fixtureuser, .look.background.image, .look.logo.image, .edition] | join(" ")' /tmp/greeter-all-fields.json)" \
    "/run/hyprnux-login/avatars/fixtureuser /usr/share/backgrounds/hyprnux-login/fixture.png /usr/share/hyprnux/logos/fixture.png pro" \
    "avatar, background, logo and edition all came through"
if [[ "${HYPRNUX_LOGIN_UPDATE_FIXTURES:-0}" == "1" ]]; then
    echo "  (fixture regenerated: run-tests.sh copies it back to tests/fixtures/)"
else
    assert_true "[[ -f $FIXTURE ]] && diff <(jq -S . $FIXTURE) <(jq -S . /tmp/greeter-all-fields.json) >/dev/null" \
        "tests/fixtures/greeter-all-fields.json matches render-config (else: run-tests.sh --update-fixtures)"
fi

summary

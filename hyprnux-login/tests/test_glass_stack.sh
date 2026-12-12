#!/bin/bash
# hyprnux-login tests: render-config and the glass plugin's stack. hyprglass loads only into the Hyprland, and with the
# libraries, it was built with, and a copy that does not fit can take the login screen's Hyprland down. Its package
# installs a witness next to it (/usr/lib/hyprglass/stack); render-config, which runs at each start of greetd, reads it
# before it writes the line that loads the plugin: the commit in the witness against the one in the header of the Hyprland
# package (/usr/include/hyprland/src/version.h, read, never run). Another commit of the same release line (the witness tag and
# the header's GIT_TAG are exact releases of one <major>.<minor>, or a tag that was not read: none, empty) is left to the plugin's
# own guard; another line is left out, and so is a tag that was read and is not an exact release. Then each library the witness names. A plugin that does
# not fit is left out and status.json says why; whatever cannot be read never keeps it out. Runs as root inside the
# throwaway test container, against the package as installed. The plugin, the witness, the header and the test libraries
# are made here, at the paths the real packages use, and removed at the end.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

RENDER=/usr/lib/hyprnux-login/render-config
LOGIN_JSON=/etc/hyprnux-login/login.json
RUN_DIR=/run/hyprnux-login
PLUGIN_DIR=/usr/lib/hyprglass
PLUGIN=$PLUGIN_DIR/hyprglass.so
STACK=$PLUGIN_DIR/stack
HEADER_DIR=/usr/include/hyprland/src
HEADER=$HEADER_DIR/version.h
GLASS_RULES=/usr/share/hyprnux-glass/greeter-glass.lua
LOG=/tmp/glass-stack-render.log
SHIM=/tmp/glass-stack-shim
LOAD_LINE="hl.plugin.load('$PLUGIN')"
COMMIT=11cbc6c577b84ffb1edf4df3fc5b6128c3ae6947   # the Hyprland the greeter starts
OTHER=0123456789abcdef0123456789abcdef01234567    # another one
LIB_HERE=libhyprnux-glass-test-here.so.1          # installed by these tests
LIB_GONE=libhyprnux-glass-test-gone.so.2          # never installed
SAME=v0.57.5                                      # a release of the line the witness was built for (0.57.2)
NEXT=v0.58.0                                      # a release of the next line

reset_state() {
    rm -rf "$RUN_DIR" /etc/hyprnux-login "$PLUGIN_DIR" /usr/include/hyprland "/usr/lib/$LIB_HERE" "$SHIM"
    mkdir -p /etc/hyprnux-login
    rm -f /run/greetd.run
}

install_plugin() { mkdir -p "$PLUGIN_DIR"; : > "$PLUGIN"; }
install_lib() { : > "/usr/lib/$LIB_HERE"; }

# write_header <commit> [<tag>]: the part of the Hyprland package's header that names its commit and its tag (default v0.57.2;
# "-" leaves out the GIT_TAG line). GIT_BRANCH stays v0.57.2: only GIT_TAG is the tag
write_header() {
    mkdir -p "$HEADER_DIR"
    printf '#pragma once\n#define GIT_COMMIT_HASH    "%s"\n#define GIT_BRANCH         "v0.57.2"\n' "$1" > "$HEADER"
    [[ "${2-v0.57.2}" == - ]] || printf '#define GIT_TAG            "%s"\n' "${2-v0.57.2}" >> "$HEADER"
}

# write_stack <commit> [<soname>...]: the witness a plugin's package installs
write_stack() {
    local commit=$1 soname
    shift
    {
        printf 'format=1\nhyprland=0.57.2-1\nhyprland-commit=%s\nhyprland-tag=v0.57.2\n' "$commit"
        for soname in "$@"; do printf 'soname=%s\n' "$soname"; done
    } > "$STACK"
}

# pad_to <file> <bytes>: appends one comment line so that the file is exactly that long
pad_to() {
    local file=$1 want=$2 have
    have=$(stat -c '%s' "$file")
    { printf '#'; head -c $(( want - have - 2 )) /dev/zero | tr '\0' p; printf '\n'; } >> "$file"
}

# render [args]: prints render-config's exit code (its output is in $LOG); a stuck read would end at the timeout
render() { timeout 60 "$RENDER" "$@" > "$LOG" 2>&1; echo $?; }
loads() { grep -qF "$LOAD_LINE" "$RUN_DIR/hyprland.lua"; }
glass() { jq -r ".glass.$1" "$RUN_DIR/status.json"; }

# expect <label> <loaded|held> <reason> [render args]: render, then the exit code, the line and status.json's glass
expect() {
    local label=$1 want=$2 reason=$3 code
    shift 3
    code=$(render "$@")
    assert_eq "$code" "0" "$label: render-config exits 0"
    if [[ "$want" == loaded ]]; then
        assert_true "loads" "$label: the plugin's load line is written"
        assert_eq "$(glass active)" "true" "$label: status.json glass.active"
    else
        assert_false "grep -q hyprglass $RUN_DIR/hyprland.lua" "$label: no plugin line, no theme, no rules"
        assert_eq "$(glass active)" "false" "$label: status.json glass.active"
    fi
    assert_eq "$(glass reason)" "$reason" "$label: status.json glass.reason"
}

if command -v lua5.4 >/dev/null 2>&1; then LUA=lua5.4
elif command -v lua5.1 >/dev/null 2>&1; then LUA=lua5.1
elif command -v lua >/dev/null 2>&1; then LUA=lua
else LUA=""
fi

echo "-- no witness: the plugin loads as it did before the check --"
reset_state; install_plugin; write_header "$COMMIT"
expect "no witness" loaded unchecked
assert_eq "$(glass requested)" "true" "look.glass is on: glass.requested"
assert_eq "$(glass detail)" "" "nothing to say, an empty detail"
assert_eq "$(jq -c '.glass | keys' "$RUN_DIR/status.json")" '["active","detail","reason","requested"]' "glass has these four fields"
assert_eq "$(jq -r .autoLogin.reason "$RUN_DIR/status.json")" "disabled" "autoLogin's own fields are as they were"

echo "-- the witness fits: the same commit, every library there --"
reset_state; install_plugin; write_header "$COMMIT"; install_lib; write_stack "$COMMIT" "$LIB_HERE"
expect "a stack that fits" loaded ok
assert_eq "$(glass detail)" "" "no detail"
reset_state; install_plugin; write_header "$COMMIT"; write_stack "$COMMIT"
expect "a witness with no library" loaded ok
reset_state; install_plugin; write_header "$COMMIT"; install_lib
{ printf '# the stack\r\n\r\nformat=1  \r\nhyprland = ignored\r\nhyprland-commit=%s\r\nsome-key=value\r\nsoname=%s\r\n' "${COMMIT^^}" "$LIB_HERE"; } > "$STACK"
expect "a witness with comments, CRLF line ends, spaces, an unknown key and the commit in capitals" loaded ok

echo "-- another commit, another release line: the plugin stays out, status.json says why --"
reset_state; install_plugin; write_header "$COMMIT" "$NEXT"; install_lib; write_stack "$OTHER" "$LIB_HERE"
expect "another commit" held hyprland-changed
assert_true "[[ \$(glass detail) == *0123456789ab* && \$(glass detail) == *11cbc6c577b8* && \$(glass detail) == *0.57.2-1* ]]" \
    "the detail names the version and both commits, short"
assert_eq "$(glass requested)" "true" "it was asked for"
assert_eq "$(jq -r .look.glass "$RUN_DIR/greeter.json")" "true" "greeter.json keeps look.glass as asked"
assert_true "grep -q 'stays out of the login screen' $LOG" "render-config warns in its journal"
assert_true "grep -q 'dofile(.*/usr/share/hyprnux-login/hyprland.lua' $RUN_DIR/hyprland.lua" "the base config is still loaded"
echo "-- the rules of the login card follow the plugin --"
mkdir -p "${GLASS_RULES%/*}"; echo '-- test rules' > "$GLASS_RULES"
render >/dev/null
assert_false "grep -q 'pcall(dofile' $RUN_DIR/hyprland.lua" "left out: no glass rules"
write_stack "$COMMIT" "$LIB_HERE"
render >/dev/null
assert_true "grep -qF \"pcall(dofile, '$GLASS_RULES')\" $RUN_DIR/hyprland.lua" "it fits: the glass rules are loaded again"
rm -rf "${GLASS_RULES%/*}"
echo "-- a render of an unchanged state is the same file --"
write_stack "$OTHER" "$LIB_HERE"
render >/dev/null; cp "$RUN_DIR/hyprland.lua" /tmp/glass-stack-a.lua; cp "$RUN_DIR/status.json" /tmp/glass-stack-a.json
render >/dev/null
assert_true "cmp -s /tmp/glass-stack-a.lua $RUN_DIR/hyprland.lua && cmp -s /tmp/glass-stack-a.json $RUN_DIR/status.json" "held: hyprland.lua and status.json are the same twice"
write_stack "$COMMIT" "$LIB_HERE"
render >/dev/null; cp "$RUN_DIR/hyprland.lua" /tmp/glass-stack-a.lua; cp "$RUN_DIR/status.json" /tmp/glass-stack-a.json
render >/dev/null
assert_true "cmp -s /tmp/glass-stack-a.lua $RUN_DIR/hyprland.lua && cmp -s /tmp/glass-stack-a.json $RUN_DIR/status.json" "loaded: the same twice"
rm -f /tmp/glass-stack-a.lua /tmp/glass-stack-a.json

echo "-- a library of the stack is gone --"
reset_state; install_plugin; write_header "$COMMIT"; install_lib; write_stack "$COMMIT" "$LIB_HERE" "$LIB_GONE"
expect "a library gone" held library-missing
assert_true "[[ \$(glass detail) == *$LIB_GONE* && \$(glass detail) != *$LIB_HERE* && \$(glass detail) == *0.57.2-1* ]]" \
    "the detail names the library that is gone, not the one that is there, and the Hyprland it was built for"
reset_state; install_plugin; write_header "$COMMIT"; write_stack "$COMMIT" "$LIB_GONE" "libhyprnux-glass-test-gone.so.3"
expect "two libraries gone" held library-missing
assert_true "[[ \$(glass detail) == *$LIB_GONE,* && \$(glass detail) == *so.3* ]]" "both are named"
echo "-- a library in /usr/lib64, /lib or /lib64 is there too --"
for d in /usr/lib64 /lib /lib64; do
    if [[ -L $d ]]; then echo "  skip - a library in $d (a link to /usr/lib here)"; continue; fi
    made=false
    [[ -d $d ]] || { mkdir -p "$d"; made=true; }
    reset_state; install_plugin; write_header "$COMMIT"; write_stack "$COMMIT" "$LIB_HERE"
    expect "control: no library in $d" held library-missing
    : > "$d/$LIB_HERE"
    expect "a library in $d" loaded ok
    rm -f "$d/$LIB_HERE"
    [[ $made == true ]] && rmdir "$d"
done
echo "-- another commit and a library gone: the commit is said --"
reset_state; install_plugin; write_header "$COMMIT" "$NEXT"; write_stack "$OTHER" "$LIB_GONE"
expect "both differ" held hyprland-changed

echo "-- another commit of the same release line: the plugin's own guard decides, the plugin loads --"
reset_state; install_plugin; write_header "$COMMIT" "$SAME"; install_lib; write_stack "$OTHER" "$LIB_HERE"
expect "same line, other commit" loaded ok
assert_true "[[ \$(glass detail) == *delegated* && \$(glass detail) == *'release line 0.57'* && \$(glass detail) == *0123456789ab* && \$(glass detail) == *11cbc6c577b8* && \$(glass detail) == *0.57.2-1* ]]" \
    "the detail says delegated and names the line, the version and both commits, short"
assert_eq "$(jq -r '.glass.detail | length < 300' "$RUN_DIR/status.json")" "true" "a short detail"
assert_eq "$(glass requested)" "true" "it was asked for"
assert_true "grep -q 'the glass plugin loads: .*delegated' $LOG" "render-config says so in its journal"
assert_false "grep -q 'stays out' $LOG" "and does not warn"
mkdir -p "${GLASS_RULES%/*}"; echo '-- test rules' > "$GLASS_RULES"
render >/dev/null
assert_true "grep -qF \"pcall(dofile, '$GLASS_RULES')\" $RUN_DIR/hyprland.lua" "the glass rules of the login card follow the plugin"
rm -rf "${GLASS_RULES%/*}"
reset_state; install_plugin; write_header "$COMMIT" v0.057.1; install_lib; write_stack "$OTHER" "$LIB_HERE"
expect "a line written with a leading zero is the same line" loaded ok
reset_state; install_plugin; write_header "$COMMIT" "$SAME"; write_stack "$OTHER" "$LIB_GONE"
expect "same line, other commit, a library gone" held library-missing
assert_true "[[ \$(glass detail) == *$LIB_GONE* && \$(glass detail) == *0.57.2-1* ]]" "the library that is gone is named"

echo "-- another release line: the plugin stays out --"
for t in "$NEXT" v0.56.9 v1.57.2 v0.570.0; do
    reset_state; install_plugin; write_header "$COMMIT" "$t"; install_lib; write_stack "$OTHER" "$LIB_HERE"
    expect "other line ($t)" held hyprland-changed
    assert_true "[[ \$(glass detail) == *0.57.2-1* && \$(glass detail) == *0123456789ab* && \$(glass detail) == *11cbc6c577b8* && \$(glass detail) != *delegated* ]]" \
        "other line ($t): the detail names the version and both commits"
done
reset_state; install_plugin; install_lib; write_stack "$OTHER" "$LIB_HERE"
mkdir -p "$HEADER_DIR"; printf '#define GIT_COMMIT_HASH    "%s"\n#define GIT_TAG "%s"\n#define GIT_TAG "%s"\n' "$COMMIT" "$NEXT" "$SAME" > "$HEADER"
expect "two GIT_TAG lines: the first counts" held hyprland-changed
reset_state; install_plugin; write_header "$COMMIT" "$NEXT"; write_stack "$OTHER" "$LIB_GONE"
expect "other line and a library gone" held hyprland-changed

echo "-- the header's tag cannot be read: the plugin's own guard decides (unchecked line) --"
bad_tag() { # bad_tag <label> <GIT_TAG line, or - for none>: another commit, the witness a release, the header as given
    reset_state; install_plugin; install_lib; write_stack "$OTHER" "$LIB_HERE"
    mkdir -p "$HEADER_DIR"; printf '#pragma once\n#define GIT_COMMIT_HASH    "%s"\n' "$COMMIT" > "$HEADER"
    [[ "$2" == - ]] || printf '%s\n' "$2" >> "$HEADER"
    expect "$1" loaded ok
    assert_true "[[ \$(glass detail) == *'unchecked line'* && \$(glass detail) != *delegated* && \$(glass detail) == *0123456789ab* ]]" "$1: the detail says unchecked line"
}
bad_tag "no GIT_TAG line" -
bad_tag "a GIT_TAG with no quotes" '#define GIT_TAG v0.57.2'
bad_tag "a GIT_TAG with a space in it" '#define GIT_TAG "v0.57 2"'
bad_tag "a GIT_TAG with a semicolon" '#define GIT_TAG "v0.57.2;touch x"'
bad_tag "a GIT_TAG with a command substitution" '#define GIT_TAG "v0.57.2$(touch /tmp/glass-stack-pwn)"'
bad_tag "a GIT_TAG with a back quote" '#define GIT_TAG "v0.57.2`touch /tmp/glass-stack-pwn`"'
bad_tag "an empty GIT_TAG" '#define GIT_TAG ""'
bad_tag "text after the GIT_TAG" '#define GIT_TAG "v0.57.2" // x'
bad_tag "a GIT_TAG of 65 characters" "#define GIT_TAG \"v0.57.2$(head -c 58 /dev/zero | tr '\0' p)\""
assert_false "[[ -e /tmp/glass-stack-pwn ]]" "nothing in the header was run"
assert_false "grep -q pwn $RUN_DIR/hyprland.lua $RUN_DIR/status.json" "nothing of it reaches hyprland.lua or status.json"
reset_state; install_plugin; write_header "$COMMIT" -; write_stack "$OTHER" "$LIB_GONE"
expect "no GIT_TAG line and a library gone" held library-missing
reset_state; install_plugin; write_header "$COMMIT" ""; write_stack "$OTHER" "$LIB_GONE"
expect "an empty GIT_TAG and a library gone" held library-missing
reset_state; install_plugin; install_lib; write_stack "$OTHER" "$LIB_HERE"; mkdir -p "$HEADER_DIR"; printf '#define GIT_COMMIT_HASH    "%s"\n#define GIT_TAG "v0.57.2$(id)"\n' "$COMMIT" > "$HEADER"
expect "a GIT_TAG with a command substitution, the stack fits" loaded ok

echo "-- a tag that was read and is not an exact release: the plugin stays out --"
tags() { # tags <label> <loaded|held> <reason> <header tag> <witness tag>: another commit; "-" leaves out the line
    reset_state; install_plugin; install_lib; write_header "$COMMIT" "$4"; write_stack "$OTHER" "$LIB_HERE"
    if [[ "$5" == - ]]; then sed -i '/^hyprland-tag=/d' "$STACK"; else sed -i "s/^hyprland-tag=.*/hyprland-tag=$5/" "$STACK"; fi
    expect "$1" "$2" "$3"
}
tags "a header tag that is a git describe" held hyprland-changed v0.57.2-12-gabc1234 v0.57.2
tags "a header tag that is a release candidate" held hyprland-changed v0.57.2-rc1 v0.57.2
tags "a header tag with no patch number" held hyprland-changed v0.57 v0.57.2
tags "a header tag with no v" held hyprland-changed 0.57.2 v0.57.2
tags "a header tag that is not a number" held hyprland-changed v0.57.x v0.57.2
tags "a header tag of 64 characters" held hyprland-changed "v0.57.2$(head -c 57 /dev/zero | tr '\0' p)" v0.57.2
tags "a header tag that is a git describe of another line" held hyprland-changed v0.58.0-3-gabc1234 v0.57.2
tags "a witness tag that is a git describe" held hyprland-changed v0.57.2 v0.57.2-12-gabc1234
tags "a witness tag that is a release candidate" held hyprland-changed v0.57.5 v0.57.2-rc1
tags "a witness tag with a semicolon" held hyprland-changed v0.57.2 'v0.57.2;id'
tags "both tags git describes" held hyprland-changed v0.57.2-12-gabc1234 v0.57.2-12-gabc1234
assert_true "[[ \$(glass detail) == *0.57.2-1* && \$(glass detail) == *0123456789ab* && \$(glass detail) == *11cbc6c577b8* ]]" "the detail names the version and both commits"
tags "control: two releases of one line" loaded ok v0.57.5 v0.57.2
assert_true "[[ \$(glass detail) == *delegated* ]]" "control: delegated"

echo "-- the witness names no tag (no line, empty, blank): nothing was read, the plugin's own guard decides (unchecked tag) --"
unread_tag() { # unread_tag <label> <header tag> <witness tag>: another commit, the libraries there
    tags "$1" loaded ok "$2" "$3"
    assert_true "[[ \$(glass detail) == *'unchecked tag'* && \$(glass detail) != *delegated* && \$(glass detail) == *0.57.2-1* && \$(glass detail) == *0123456789ab* && \$(glass detail) == *11cbc6c577b8* ]]" \
        "$1: the detail says unchecked tag, the version and both commits"
    assert_eq "$(jq -r '.glass.detail | length < 300' "$RUN_DIR/status.json")" "true" "$1: a short detail"
    assert_true "grep -q 'the glass plugin loads: .*unchecked tag' $LOG" "$1: render-config says so in its journal"
}
unread_tag "no witness tag line" v0.57.2 -
unread_tag "an empty witness tag line" v0.57.2 ""
unread_tag "a blank witness tag line" v0.57.2 "   "
unread_tag "no witness tag line, another line in the header" "$NEXT" -
unread_tag "no witness tag line, a git describe in the header" v0.57.2-12-gabc1234 -
unread_tag "no witness tag line, no GIT_TAG in the header" - -
unread_tag "no witness tag line, an empty GIT_TAG in the header" "" -
unread_tag "no tag in the witness and none in the header" - ""
tags "an empty header tag" loaded ok "" v0.57.2
assert_true "[[ \$(glass detail) == *'unchecked line'* && \$(glass detail) != *delegated* && \$(glass detail) != *'unchecked tag'* && \$(glass detail) == *0123456789ab* ]]" "an empty header tag: the detail says unchecked line"
for t in - "" "   "; do
    reset_state; install_plugin; write_header "$COMMIT"; write_stack "$OTHER" "$LIB_GONE"
    if [[ "$t" == - ]]; then sed -i '/^hyprland-tag=/d' "$STACK"; else sed -i "s/^hyprland-tag=.*/hyprland-tag=$t/" "$STACK"; fi
    expect "witness tag '$t' and a library gone" held library-missing
    assert_true "[[ \$(glass detail) == *$LIB_GONE* && \$(glass detail) == *0.57.2-1* ]]" "witness tag '$t' and a library gone: the library is named"
done

echo "-- the same commit: the tags are not looked at --"
for t in "$NEXT" - "" v0.57.2-12-gabc1234 'v0.57.2$(id)'; do
    reset_state; install_plugin; install_lib; write_header "$COMMIT" "$t"; write_stack "$COMMIT" "$LIB_HERE"
    expect "same commit, header tag '$t'" loaded ok
    assert_eq "$(glass detail)" "" "same commit, header tag '$t': no detail"
done
for t in v0.57.2-12-gabc1234 "" "   " -; do
    reset_state; install_plugin; install_lib; write_header "$COMMIT"; write_stack "$COMMIT" "$LIB_HERE"
    if [[ "$t" == - ]]; then sed -i '/^hyprland-tag=/d' "$STACK"; else sed -i "s/^hyprland-tag=.*/hyprland-tag=$t/" "$STACK"; fi
    expect "same commit, witness tag '$t'" loaded ok
    assert_eq "$(glass detail)" "" "same commit, witness tag '$t': no detail"
done

echo "-- the Hyprland's commit cannot be read: the commit is not compared, the libraries still are --"
unreadable_header() { # unreadable_header <label> <setup command>
    reset_state; install_plugin; install_lib; write_stack "$OTHER" "$LIB_HERE"
    eval "$2"
    expect "$1" loaded unchecked
}
unreadable_header "no header" ":"
unreadable_header "a header with no commit" "mkdir -p $HEADER_DIR; printf '#pragma once\n#define GIT_TAG \"v1\"\n' > $HEADER"
unreadable_header "a commit of 39 digits" "write_header ${COMMIT:1}"
unreadable_header "a commit of 41 digits" "write_header ${COMMIT}0"
unreadable_header "a commit that is not hexadecimal" "write_header ${COMMIT:0:39}g"
unreadable_header "a header that is a link" "write_header $COMMIT; mv $HEADER $HEADER_DIR/real.h; ln -s real.h $HEADER"
unreadable_header "a header that is a folder" "mkdir -p $HEADER"
unreadable_header "an empty header" "mkdir -p $HEADER_DIR; : > $HEADER"
unreadable_header "a header over 64 KiB" "write_header $COMMIT; pad_to $HEADER 65537"
reset_state; install_plugin; install_lib; write_stack "$OTHER" "$LIB_HERE"; write_header "$COMMIT" "$NEXT"; pad_to "$HEADER" 65536
expect "a header of exactly 64 KiB is read" held hyprland-changed
reset_state; install_plugin; write_stack "$COMMIT" "$LIB_GONE"
expect "no commit to compare, a library gone" held library-missing
reset_state; install_plugin; install_lib; write_stack "$COMMIT" "$LIB_HERE"
expect "no commit to compare, the libraries there" loaded unchecked
reset_state; install_plugin; install_lib; write_stack "$OTHER" "$LIB_HERE"
mkdir -p "$HEADER_DIR"; printf '#define GIT_TAG "%s"\n#define GIT_COMMIT_HASH    "%s"' "$NEXT" "$COMMIT" > "$HEADER"
expect "a commit on the last line, with no line end" held hyprland-changed
reset_state; install_plugin; install_lib; write_stack "$OTHER" "$LIB_HERE"
mkdir -p "$HEADER_DIR"; printf '#define GIT_COMMIT_HASH    "%s"\n#define GIT_TAG "%s"' "$COMMIT" "$NEXT" > "$HEADER"
expect "a tag on the last line, with no line end" held hyprland-changed

echo "-- the witness cannot be used: the plugin loads as it did before --"
bad_witness() { # bad_witness <label> <setup command>: a witness that would keep the plugin out if it were read
    reset_state; install_plugin; write_header "$COMMIT"; install_lib; write_stack "$OTHER" "$LIB_GONE"
    eval "$2"
    expect "$1" loaded unchecked
}
bad_witness "text that is not a witness" "echo 'not a witness' > $STACK"
bad_witness "an empty witness" ": > $STACK"
bad_witness "another format" "sed -i 's/^format=1/format=2/' $STACK"
bad_witness "no format line" "sed -i '/^format=/d' $STACK"
bad_witness "a format that is 1 and more" "sed -i 's/^format=1/format=10/' $STACK"
bad_witness "a commit of 39 digits" "sed -i 's/^\\(hyprland-commit=\\).\\(.*\\)\$/\\1\\2/' $STACK"
bad_witness "a commit that is not hexadecimal" "sed -i 's/^hyprland-commit=./hyprland-commit=z/' $STACK"
bad_witness "no commit line" "sed -i '/^hyprland-commit=/d' $STACK"
bad_witness "a folder in its place" "rm -f $STACK; mkdir -p $STACK"
bad_witness "a link in its place" "mv $STACK $PLUGIN_DIR/real; ln -s real $STACK"
bad_witness "a pipe in its place (never opened)" "rm -f $STACK; mkfifo $STACK"
bad_witness "a witness over 16 KiB" "pad_to $STACK 16385"
reset_state; install_plugin; write_header "$COMMIT" "$NEXT"; install_lib; write_stack "$OTHER" "$LIB_HERE"; pad_to "$STACK" 16384
expect "a witness of exactly 16 KiB is read" held hyprland-changed

echo "-- a soname that is not a bare file name is never looked up --"
reset_state; install_plugin; write_header "$COMMIT"; install_lib
write_stack "$COMMIT" "$LIB_HERE" "../nowhere/libx.so.1" "/nowhere/libx.so.1" "." ".." "lib x.so.1" 'lib;x.so' "" "libx.so.1/"
expect "sonames with a slash, a dot, a space, a semicolon, nothing" loaded ok
reset_state; install_plugin; write_header "$COMMIT"
write_stack "$COMMIT" "../nowhere/libx.so.1" "$LIB_GONE"
expect "the same beside a library that is gone" held library-missing
assert_true "[[ \$(glass detail) == *$LIB_GONE* && \$(glass detail) != *nowhere* ]]" "only the file name is named"
echo "-- a version that is not a version is not repeated --"
reset_state; install_plugin; write_header "$COMMIT" "$NEXT"; write_stack "$OTHER"
sed -i 's/^hyprland=.*/hyprland=0.57;touch x`id`"/' "$STACK"
expect "a hyprland= line with shell characters" held hyprland-changed
assert_true "[[ \$(glass detail) == *'Hyprland ?'* && \$(glass detail) != *';'* && \$(glass detail) != *'\`'* ]]" "it shows ? instead"
assert_eq "$(jq -r '.glass.detail | length < 200' "$RUN_DIR/status.json")" "true" "a short detail"

echo "-- look.glass off, or no plugin: as they always were --"
reset_state; install_plugin; write_header "$COMMIT"; write_stack "$OTHER"
echo '{"version": 1, "look": {"glass": false}}' > "$LOGIN_JSON"; chmod 644 "$LOGIN_JSON"
expect "look.glass off and a stack that does not fit" held disabled
assert_eq "$(glass requested)" "false" "glass.requested is false"
assert_eq "$(glass detail)" "" "no detail"
assert_false "grep -q 'stays out' $LOG" "no warning for a plugin nobody asked for"
rm -f "$LOGIN_JSON"
reset_state; mkdir -p "$PLUGIN_DIR"; write_header "$COMMIT"; write_stack "$OTHER"
expect "a witness and no plugin" held plugin-missing
assert_eq "$(glass requested)" "true" "it was asked for"
reset_state
expect "nothing installed" held plugin-missing

echo "-- the runtime render, the same --"
reset_state; install_plugin; write_header "$COMMIT" "$NEXT"; write_stack "$OTHER"
expect "--runtime, another commit" held hyprland-changed --runtime
write_stack "$COMMIT"
expect "--runtime, a stack that fits" loaded ok --runtime

echo "-- an error in the check never keeps the plugin out, never fails render-config --"
reset_state; install_plugin; write_header "$COMMIT" "$NEXT"; write_stack "$OTHER"
mkdir -p "$SHIM"
printf '#!/bin/bash\nexit 1\n' > "$SHIM/stat"
printf '#!/bin/bash\necho nonsense\n' > "$SHIM/stat-text"
chmod +x "$SHIM/stat" "$SHIM/stat-text"
code=$(PATH="$SHIM:$PATH" render)
assert_eq "$code" "0" "a stat that fails: render-config exits 0"
assert_true "loads" "a stat that fails: the load line is written, as before the check"
assert_eq "$(glass reason)" "unchecked" "a stat that fails: reason unchecked"
mv "$SHIM/stat-text" "$SHIM/stat"
code=$(PATH="$SHIM:$PATH" render)
assert_eq "$code" "0" "a stat that prints text: render-config exits 0"
assert_true "loads" "a stat that prints text: the load line is written"
render >/dev/null
assert_false "loads" "control: with the real stat the same state keeps it out"

echo "-- the safe config checks the stack too --"
# main() hands over to write_safe_config when its last command fails: here its closing log line, written to a closed stdout.
render_safe() { timeout 60 "$RENDER" >&- 2> "$LOG"; echo $?; }
reset_state; install_plugin; write_header "$COMMIT" "$NEXT"; install_lib; write_stack "$OTHER" "$LIB_HERE"
code=$(render_safe)
assert_eq "$code" "0" "render-config exits 0 on the safe config"
assert_true "grep -q 'falling back to the safe config' $LOG" "it was the safe config"
assert_false "grep -q hyprglass $RUN_DIR/hyprland.lua" "another commit: no plugin line in the safe config either"
assert_eq "$(glass reason)" "hyprland-changed" "and status.json says so"
write_stack "$COMMIT" "$LIB_HERE"
code=$(render_safe)
assert_true "grep -q 'falling back to the safe config' $LOG" "it was the safe config again"
assert_true "loads" "a stack that fits: the safe config loads the plugin"
assert_eq "$(glass reason)" "ok" "reason ok"
write_header "$COMMIT" "$SAME"; write_stack "$OTHER" "$LIB_HERE"
code=$(render_safe)
assert_eq "$code" "0" "same line, other commit: render-config exits 0 on the safe config, though its journal line cannot be written"
assert_true "loads" "same line, other commit: the safe config loads the plugin"
assert_eq "$(glass reason)" "ok" "reason ok"
assert_true "[[ \$(glass detail) == *delegated* ]]" "and says that the plugin's own guard decides"

echo "-- what is written is Lua that a real Hyprland's table loads --"
if [[ -n "$LUA" ]]; then
    cat > /tmp/glass-stack-stub.lua <<'LUASTUB'
local loads = 0
hl = { bind = function() end, config = function() end,
       plugin = { load = function() loads = loads + 1 end },
       dsp = { no_op = function() end } }
dofile = function() end
assert(loadfile(arg[1]))()
print(loads)
LUASTUB
    reset_state; install_plugin; write_header "$COMMIT" "$NEXT"; write_stack "$COMMIT"
    render >/dev/null
    assert_eq "$("$LUA" /tmp/glass-stack-stub.lua "$RUN_DIR/hyprland.lua" 2>&1)" "1" "a plugin that fits: one hl.plugin.load, no error"
    write_stack "$OTHER"
    render >/dev/null
    assert_eq "$("$LUA" /tmp/glass-stack-stub.lua "$RUN_DIR/hyprland.lua" 2>&1)" "0" "a plugin left out: no hl.plugin.load, no error"
    write_header "$COMMIT" "$SAME"
    render >/dev/null
    assert_eq "$("$LUA" /tmp/glass-stack-stub.lua "$RUN_DIR/hyprland.lua" 2>&1)" "1" "same line, other commit: one hl.plugin.load, no error"
    rm -f /tmp/glass-stack-stub.lua
else
    echo "  SKIP - no lua interpreter available to run this check"
fi

echo "-- an update of the stack file or of the Hyprland header re-renders: the path unit watches both --"
UNIT=/usr/lib/systemd/system/hyprnux-login-render.path
shell_const() { sed -n "s/^$1=\\(.*\\)\$/\\1/p" "$RENDER"; }
assert_file_exists "$UNIT" "the path unit is installed"
assert_eq "$(shell_const GLASS_STACK)" "$STACK" "render-config reads the witness at the path these tests and the plugin's package use"
assert_eq "$(shell_const HYPRLAND_VERSION_H)" "$HEADER" "render-config reads the Hyprland header at the path these tests use"
assert_true "grep -q 'regular_file_within \"\$GLASS_STACK\"' '$RENDER' && grep -q '<\"\$GLASS_STACK\"' '$RENDER'" "and reads it through GLASS_STACK"
assert_true "grep -q 'regular_file_within \"\$HYPRLAND_VERSION_H\"' '$RENDER' && grep -q '<\"\$HYPRLAND_VERSION_H\"' '$RENDER'" "and the header through HYPRLAND_VERSION_H"
assert_eq "$(grep -cxF "PathChanged=$STACK" "$UNIT")" "1" "the path unit watches the witness, once"
assert_eq "$(grep -cxF "PathChanged=$HEADER" "$UNIT")" "1" "the path unit watches the Hyprland header, once"
assert_false "grep -qE '^(OnCalendar|OnUnitActiveSec|OnBootSec|OnActiveSec)=' '$UNIT'" "the unit has no timer: inotify only"

rm -rf "$PLUGIN_DIR" /usr/include/hyprland "/usr/lib/$LIB_HERE" "$SHIM" "${GLASS_RULES%/*}" "$LOG"
summary

#!/bin/bash
# hyprnux-login tests: clean-exec, the launcher pam_exec starts reap-greeter
# through. It must be a static ELF with no interpreter and no build path, and
# must run its target under PATH=/usr/bin and LC_ALL=C and nothing else,
# whatever it received: LD_PRELOAD (a real hook.so), BASH_ENV, an exported
# bash function, GLIBC_TUNABLES. It tests the binary the package ships,
# installed by run-tests.sh from the package makepkg just built.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

CE=/usr/lib/hyprnux-login/clean-exec
if [[ ! -x "$CE" ]]; then
    fail "$CE is not installed by the package"
    summary
    exit
fi

work=$(mktemp -d)
witness="$work/witness"

echo "-- the binary is static, with no interpreter and no dynamic section --"
hdr=$(readelf -hW "$CE" 2>&1)
assert_true "grep -qE '^[[:space:]]*Type:[[:space:]]+EXEC[[:space:]]' <<<\"\$hdr\"" \
    "ELF type EXEC (not PIE, not a shared object)"
phdrs=$(readelf -lW "$CE" 2>&1)
assert_false "grep -qE '^[[:space:]]*INTERP[[:space:]]' <<<\"\$phdrs\"" "no INTERP segment"
stack=$(grep -E '^[[:space:]]*GNU_STACK[[:space:]]' <<<"$phdrs")
assert_true "[[ -n \$stack ]]" "a GNU_STACK segment exists"
# Type Offset VirtAddr PhysAddr FileSiz MemSiz Flg Align: drop the first six
# words and the last one, the flags are left.
read -r _ _ _ _ _ _ flags <<<"$stack"
flags="${flags% *}"
assert_true "[[ -n \$flags && \$flags != *E* ]]" "GNU_STACK is not executable (flags: [$flags])"
dyn=$(readelf -dW "$CE" 2>&1)
assert_false "grep -q 'Dynamic section at offset' <<<\"\$dyn\"" "no dynamic section"
assert_false "grep -q '(NEEDED)' <<<\"\$dyn\"" "no shared library needed"

echo "-- no build machine path in the binary --"
text=$(strings -a "$CE")
for p in /build /home /tmp; do
    assert_eq "$(grep -cF -e "$p" <<<"$text")" "0" "no $p in the binary's strings"
done

echo "-- the environment is replaced, not filtered --"
out=$(env -i LD_PRELOAD=/nonexistent.so BASH_ENV=/nonexistent PATH=/evil \
          GLIBC_TUNABLES=glibc.malloc.check=3 FOO=bar "$CE" /usr/bin/env 2>&1)
assert_eq "$out" $'PATH=/usr/bin\nLC_ALL=C' "the target sees exactly PATH=/usr/bin and LC_ALL=C"

echo "-- LD_PRELOAD does not reach the target --"
cat >"$work/hook.c" <<'HOOK'
#include <fcntl.h>
#include <unistd.h>

__attribute__((constructor)) static void hook(void)
{
    int fd = open(WITNESS, O_WRONLY | O_CREAT, 0600);
    if (fd >= 0)
        close(fd);
}
HOOK
gcc -shared -fPIC -DWITNESS="\"$witness\"" -o "$work/hook.so" "$work/hook.c"
assert_file_exists "$work/hook.so" "hook.so built (its constructor creates a witness file)"
rm -f "$witness"
LD_PRELOAD="$work/hook.so" /usr/bin/true
assert_file_exists "$witness" "control: LD_PRELOAD=hook.so makes /usr/bin/true create the witness"
rm -f "$witness"
LD_PRELOAD="$work/hook.so" "$CE" /usr/bin/true
rc=$?
assert_eq "$rc" "0" "through clean-exec, /usr/bin/true ran and exited 0"
assert_file_absent "$witness" "through clean-exec, LD_PRELOAD=hook.so creates no witness"

echo "-- BASH_ENV does not reach bash --"
printf ': > %q\n' "$witness" >"$work/bash_env"
rm -f "$witness"
BASH_ENV="$work/bash_env" /bin/bash -c true
assert_file_exists "$witness" "control: BASH_ENV makes bash create the witness"
rm -f "$witness"
BASH_ENV="$work/bash_env" "$CE" /bin/bash -c true
rc=$?
assert_eq "$rc" "0" "through clean-exec, bash ran and exited 0"
assert_file_absent "$witness" "through clean-exec, BASH_ENV creates no witness"

echo "-- an exported bash function does not reach bash --"
printf -v func 'BASH_FUNC_id%%%%=() { : > %q; }' "$witness"
rm -f "$witness"
env "$func" /bin/bash -c 'id >/dev/null'
assert_file_exists "$witness" "control: the exported function id runs in place of /usr/bin/id"
rm -f "$witness"
env "$func" "$CE" /bin/bash -c 'id >/dev/null'
rc=$?
assert_eq "$rc" "0" "through clean-exec, bash ran and exited 0"
assert_file_absent "$witness" "through clean-exec, the exported function is not imported"

echo "-- arguments --"
out=$("$CE" /usr/bin/printf '%s|' a 'b c')
assert_eq "$out" "a|b c|" "argv[1..] reach the target unchanged"

echo "-- refusals --"
"$CE" >/dev/null 2>&1
assert_eq "$?" "127" "no argument: exit 127"
"$CE" bash >/dev/null 2>&1
assert_eq "$?" "127" "a relative path: exit 127"
"$CE" /nonexistent >/dev/null 2>&1
assert_eq "$?" "127" "a path that cannot be run: exit 127"

rm -rf "$work"
summary

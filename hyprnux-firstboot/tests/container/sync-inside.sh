#!/bin/bash
# What tests/container/sync.sh runs inside its container, as root: the initramfs
# update of hyprnux-firstboot against the real pacman, the real dracut and the
# real binary. One `ok` line per check, one `FAIL` line per problem, a `measure`
# line for what a test only reads off (nothing is assumed of it), and a non-zero
# exit when anything failed. It refuses to run anywhere but in that container.
set -uo pipefail

TOKEN_FILE=/run/hyprnux-firstboot-sync-test.token
if [[ ! -f $TOKEN_FILE || $(cat "$TOKEN_FILE") != "${HYPRNUX_FIRSTBOOT_SYNC_TEST_TOKEN:-}" \
    || ! -e /.dockerenv || $(id -u) != 0 ]]; then
    echo "refusing to run: this is not the container of tests/container/sync.sh" >&2
    exit 2
fi

REAL=/opt/hyprnux-firstboot.real
ENGINE=/usr/lib/hyprnux-firstboot/hyprnux-firstboot
HOOK=/usr/share/libalpm/hooks/91-hyprnux-initramfs.hook
ARCH_HOOK=/usr/share/libalpm/hooks/90-dracut-install.hook
ARCH_SCRIPT=/usr/share/libalpm/scripts/dracut-install
DONE=/etc/hyprnux/.first-boot-done
STATE=/var/lib/hyprnux-firstboot
RUN_FLAG=/run/hyprnux-firstboot/armed
LOCK_DIR=/run/hyprnux-initramfs
LOG=/var/log/hx-programs.log
WORK=/home/builder/work
PKGS=/home/builder/pkgs
EXPECTED_ENGINE_LINE="Exec = /usr/lib/hyprnux-firstboot/hyprnux-firstboot sync-initramfs"

fails=0
ok() { echo "ok   - $1"; }
bad() { echo "FAIL - $1"; fails=$((fails + 1)); }
measure() { echo "measure - $1"; }
# expect <what> <command...>: ok when the command succeeds.
expect() {
    local what=$1
    shift
    if "$@"; then ok "$what"; else bad "$what"; fi
}
# stop <what>: a step the rest depends on failed.
stop() {
    bad "$1"
    echo "== stopping: nothing after this can mean anything =="
    exit 1
}

# a probe package: it installs one file under usr/lib/dracut, which is a trigger
# of Arch's hook and of ours, and needs no kernel. `probe <release>`.
probe() {
    local rel=$1 dir=$WORK/probe$1
    rm -rf "$dir"
    mkdir -p "$dir"
    cat >"$dir/PKGBUILD" <<PKG
pkgname=hyprnux-probe
pkgver=1
pkgrel=$rel
arch=(any)
options=(!debug !strip)
package() { install -Dm644 /dev/null "\$pkgdir/usr/lib/dracut/hyprnux-probe"; }
PKG
    chown -R builder: "$dir"
    su builder -c "cd $dir && PKGDEST=$PKGS makepkg -d -f --noconfirm >$dir.log 2>&1" \
        || { tail -20 "$dir.log" >&2; stop "makepkg could not build the probe package $rel"; }
    echo "$PKGS/hyprnux-probe-1-$rel-any.pkg.tar.zst"
}
# a hook line of pacman's output: its position, for the order of the hooks.
line_of() { grep -n -F -- "$1" "$2" | head -n 1 | cut -d: -f1; }

echo "== the machine: Arch's dracut, one kernel, images built by Arch's own hook =="
mkdir -p /etc/dracut.conf.d "$PKGS" "$WORK" /etc/hyprnux
chown builder: "$PKGS" "$WORK"
# A hostonly image built in a container does not list the crypt module unless
# dracut is told to add it: the engine refuses an image without it.
printf '%s\n' 'add_dracutmodules+=" crypt "' >/etc/dracut.conf.d/10-hyprnux-test.conf
printf 'KEYMAP=us\n' >/etc/vconsole.conf
echo "dracut: $(pacman -Q dracut)"
pacman -S --noconfirm --needed linux >/dev/null 2>&1 || stop "the kernel could not be installed"
expect "Arch's hook built the image of the kernel on the console keyboard" \
    bash -c "lsinitrd -f etc/vconsole.conf /boot/initramfs-linux.img | grep -qx 'KEYMAP=us'"
[[ ! -S /run/systemd/journal/socket ]] && ok "this container has no journal socket" \
    || bad "this container has a journal socket: the cases below would prove nothing"

echo "== the package, built by the PKGBUILD's own package() =="
cp -r /build /home/builder/build
chown -R builder: /home/builder/build
cat >>/home/builder/build/packages/hyprnux-firstboot/PKGBUILD <<'PKG'

# The test hands package() the binary the host built: nothing is fetched or compiled here.
options=(!debug !strip)
prepare() { :; }
build() {
    mkdir -p "$srcdir/target/release"
    cp /opt/hyprnux-firstboot.real "$srcdir/target/release/hyprnux-firstboot"
}
PKG
su builder -c "cd /home/builder/build/packages/hyprnux-firstboot && BUILDDIR=$WORK PKGDEST=$PKGS makepkg -d -f --noconfirm --nocheck >/home/builder/makepkg.log 2>&1" \
    || { tail -20 /home/builder/makepkg.log; stop "makepkg could not build the package"; }
PKG_FILE=$(ls "$PKGS"/hyprnux-firstboot-*.pkg.tar.zst | head -n 1)
files=$(pacman -Qlp "$PKG_FILE" | cut -d' ' -f2)
expect "T7a the package has no file under /etc/pacman.d/hooks" \
    bash -c '! grep -q "^etc/pacman.d/hooks" <<<"$1"' _ "$(sed 's|^/||' <<<"$files")"
expect "T7a the package has no file named 90-*" \
    bash -c '! grep -qE "(^|/)90-[^/]*$" <<<"$1"' _ "$files"
shared=$(comm -12 <(grep -v '/$' <<<"$files" | sort) <(pacman -Ql dracut | cut -d' ' -f2 | grep -v '/$' | sort))
expect "T7a the package has no file of the dracut package" test -z "$shared"
for f in /usr/share/libalpm/hooks/91-hyprnux-initramfs.hook \
    /usr/lib/systemd/system/hyprnux-initramfs.path \
    /usr/lib/systemd/system/hyprnux-initramfs.service \
    /usr/lib/systemd/system/hyprnux-initramfs-resume.service; do
    expect "T9 $f is in the package" grep -qxF "$f" <<<"$files"
done
for f in usr/share/libalpm/hooks/91-hyprnux-initramfs.hook usr/lib/systemd/system/hyprnux-initramfs.path \
    usr/lib/systemd/system/hyprnux-initramfs.service usr/lib/systemd/system/hyprnux-initramfs-resume.service; do
    mode=$(bsdtar -tvf "$PKG_FILE" "$f" | cut -c1-10)
    [[ $mode == "-rw-r--r--" ]] && ok "T9 $f is 0644" || bad "T9 $f is $mode, not 0644"
done
expect "T9 nothing in the package makes /run/hyprnux-initramfs (no tmpfiles.d)" \
    bash -c '! grep -q "tmpfiles.d" <<<"$1"' _ "$files"

echo "== T7b the package installed next to Arch's hook, which stays as it was =="
orig_hook=$(bsdtar -xOf /var/cache/pacman/pkg/dracut-*.pkg.tar.zst usr/share/libalpm/hooks/90-dracut-install.hook | sha256sum)
orig_script=$(bsdtar -xOf /var/cache/pacman/pkg/dracut-*.pkg.tar.zst usr/share/libalpm/scripts/dracut-install | sha256sum)
baseline=$(pacman -Qkk dracut 2>&1 | tail -n 1)
pacman -U --noconfirm --assume-installed hyprnux-login=1 "$PKG_FILE" >/home/builder/install.log 2>&1 \
    || { tail -20 /home/builder/install.log; stop "pacman could not install the package"; }
[[ $(sha256sum <"$ARCH_HOOK") == "$orig_hook" ]] && ok "T7b Arch's 90-dracut-install.hook has the sha256 of the dracut package" \
    || bad "T7b Arch's 90-dracut-install.hook was changed"
[[ $(sha256sum <"$ARCH_SCRIPT") == "$orig_script" ]] && ok "T7b Arch's dracut-install script has the sha256 of the dracut package" \
    || bad "T7b Arch's dracut-install script was changed"
[[ $(pacman -Qkk dracut 2>&1 | tail -n 1) == "$baseline" ]] && ok "T7b pacman -Qkk dracut says what it said before: $baseline" \
    || bad "T7b pacman -Qkk dracut changed: $(pacman -Qkk dracut 2>&1 | tail -n 1)"

triggers() { sed -e 's/[[:space:]]*#.*$//' -e '/^[[:space:]]*$/d' "$1" | sed '/^\[Action\]/,$d'; }
[[ -n $(triggers "$ARCH_HOOK") && $(triggers "$HOOK") == "$(triggers "$ARCH_HOOK")" ]] \
    && ok "T7c the [Trigger] blocks of our hook are those of Arch's hook" \
    || { bad "T7c the [Trigger] blocks differ from Arch's"; diff <(triggers "$ARCH_HOOK") <(triggers "$HOOK"); }
action=$(sed -n '/^\[Action\]/,$p' "$HOOK" | sed -e 's/[[:space:]]*#.*$//' -e '/^[[:space:]]*$/d')
grep -qxF "$EXPECTED_ENGINE_LINE" <<<"$action" && ok "T7c the hook runs $ENGINE sync-initramfs" \
    || bad "T7c the hook's Exec line is not $EXPECTED_ENGINE_LINE"
grep -qxF "When = PostTransaction" <<<"$action" && ok "T7c the hook runs after the transaction" || bad "T7c the hook is not a PostTransaction one"
[[ -x $ENGINE ]] && ok "T7c the binary the hook runs is there and executable" || bad "T7c $ENGINE is not executable"
! grep -vE '^[[:space:]]*#' "$HOOK" | grep -qE 'AbortOnFail|NeedsTargets|flock' && ok "T7c the hook aborts nothing, needs no targets, takes no flock" \
    || bad "T7c the hook has AbortOnFail, NeedsTargets or flock"
# alpm-hooks(5): the hooks of every directory are run in the order of their names; the
# directories are those of HookDir, whose default is /etc/pacman.d/hooks/, and
# /usr/share/libalpm/hooks/.
mapfile -t hookdirs < <(pacman-conf HookDir; echo /etc/pacman.d/hooks; echo /usr/share/libalpm/hooks)
names=$(for d in "${hookdirs[@]}"; do ls "$d" 2>/dev/null; done | LC_ALL=C sort -u)
n90=$(grep -n -x '90-dracut-install.hook' <<<"$names" | cut -d: -f1)
n91=$(grep -n -x '91-hyprnux-initramfs.hook' <<<"$names" | cut -d: -f1)
[[ -n $n90 && -n $n91 && $n90 -lt $n91 ]] && ok "T7d across ${hookdirs[*]} our hook sorts after Arch's" \
    || bad "T7d the order of the hooks is not 90 then 91 (positions: ${n90:-none}, ${n91:-none})"
[[ $(stat -c '%a %U' "$HOOK") == "644 root" ]] && ok "T7e the hook is 0644, root's" || bad "T7e the hook is $(stat -c '%a %U' "$HOOK")"

echo "== T5 systemd reads the three units =="
verify=$(systemd-analyze verify /usr/lib/systemd/system/hyprnux-initramfs.path \
    /usr/lib/systemd/system/hyprnux-initramfs.service /usr/lib/systemd/system/hyprnux-initramfs-resume.service 2>&1)
status=$?
if [[ $status == 0 && -z $verify ]]; then ok "T5 systemd-analyze verify has nothing to say about the three units"
else bad "T5 systemd-analyze verify exited $status: $verify"; fi

echo "== T10 a real pacman transaction, our binary replaced by a witness =="
mv "$ENGINE" "$ENGINE.real"
cat >"$ENGINE" <<'WITNESS'
#!/bin/sh
{
    echo "args=$*"
    ls -l /var/lib/pacman/db.lck 2>&1
    echo "euid=$(id -u) lockdir=$([ -e /run/hyprnux-initramfs ] && echo there || echo absent)"
} >>/var/log/hx-witness.log
exit "$(cat /etc/hx-witness-exit 2>/dev/null || echo 0)"
WITNESS
chmod 755 "$ENGINE"
rm -rf "$LOCK_DIR"
echo 0 >/etc/hx-witness-exit
rm -f /var/log/hx-witness.log
P1=$(probe 1)
pacman -U --noconfirm "$P1" >/home/builder/t10a.out 2>&1
code=$?
[[ $code == 0 ]] && ok "T10 a transaction with the witness ending 0: pacman exits 0" || bad "T10 pacman exited $code with the witness ending 0"
a=$(line_of "Updating initramfs with dracut" /home/builder/t10a.out)
b=$(line_of "Bringing the initramfs images in step" /home/builder/t10a.out)
[[ -n $a && -n $b && $a -lt $b ]] && ok "T10 pacman ran Arch's hook (line $a of its output) and then ours (line $b)" \
    || { bad "T10 the hooks did not run in the order 90 then 91 (lines: ${a:-none}, ${b:-none})"; cat /home/builder/t10a.out; }
grep -q '^args=sync-initramfs$' /var/log/hx-witness.log && ok "T10 the witness was started with sync-initramfs and nothing else" \
    || bad "T10 the witness saw: $(cat /var/log/hx-witness.log 2>&1)"
grep -q 'db.lck' /var/log/hx-witness.log && ! grep -q 'No such file' /var/log/hx-witness.log \
    && ok "T10 the hook ran inside the transaction: /var/lib/pacman/db.lck was there" \
    || bad "T10 db.lck was not there when the hook ran: $(cat /var/log/hx-witness.log)"
grep -q 'euid=0 lockdir=absent' /var/log/hx-witness.log && ok "T10 the hook ran as root with a fresh /run: it needs nothing there" \
    || bad "T10 the witness saw: $(grep euid /var/log/hx-witness.log)"
echo 1 >/etc/hx-witness-exit
P2=$(probe 2)
pacman -U --noconfirm "$P2" >/home/builder/t10b.out 2>&1
code=$?
measure "T10 the witness ends 1: pacman exits $code; the package is $(pacman -Q hyprnux-probe 2>&1)"
measure "T10 what pacman says of it: $(grep -iE 'error|warning|fail|hook' /home/builder/t10b.out | grep -v 'Updating initramfs' | tr '\n' '|')"
[[ $(pacman -Q hyprnux-probe 2>&1) == "hyprnux-probe 1-2" ]] && ok "T10 a hook that ends 1 does not roll the transaction back" \
    || bad "T10 the package is $(pacman -Q hyprnux-probe 2>&1) after the hook ended 1"
mv "$ENGINE.real" "$ENGINE"

echo "== T10b the real binary, no journal, a fresh /run =="
# dracut and lsinitrd are replaced by wrappers that write a line and run the
# real ones: the engine starts them by absolute path, so no PATH can trap them.
for p in dracut lsinitrd; do
    mv /usr/bin/$p /usr/bin/$p.real
    printf '#!/bin/bash\necho "%s $*" >>%s\nexec /usr/bin/%s.real "$@"\n' "$p" "$LOG" "$p" >/usr/bin/$p
    chmod 755 /usr/bin/$p
done
fresh() { rm -rf "$LOCK_DIR" /run/hyprnux-firstboot "$STATE/initramfs-stale" "$LOG"; }
run_engine() { "$ENGINE" sync-initramfs >/home/builder/e.out 2>/home/builder/e.err; engine_code=$?; }
inert_after() {
    local what=$1
    run_engine
    [[ $engine_code == 0 ]] && ok "T10b $what: exit 0" || bad "T10b $what: exit $engine_code"
    [[ ! -s /home/builder/e.out && ! -s /home/builder/e.err ]] && ok "T10b $what: no line on either output" \
        || bad "T10b $what: it said: $(cat /home/builder/e.out /home/builder/e.err)"
    [[ ! -e $LOCK_DIR ]] && ok "T10b $what: no $LOCK_DIR" || bad "T10b $what: $LOCK_DIR was made"
    [[ ! -e $STATE/initramfs-stale ]] && ok "T10b $what: no marker" || bad "T10b $what: a marker was written"
    [[ ! -e $LOG ]] && ok "T10b $what: neither dracut nor lsinitrd was started" || bad "T10b $what: started: $(cat $LOG)"
}
# (b1) the pacstrap case: a fresh /run and no done marker.
fresh
rm -f "$DONE"
inert_after "b1 fresh /run, no done marker"
# the wizard is armed on a machine that has the marker
fresh
: >"$DONE"
mkdir -p /run/hyprnux-firstboot
: >"$RUN_FLAG"
inert_after "b1 done marker and the arming flag"
rm -rf /run/hyprnux-firstboot
# the same, with the real hook in a real transaction: pacman is not held up
fresh
rm -f "$DONE"
P3=$(probe 3)
pacman -U --noconfirm "$P3" >/home/builder/t10c.out 2>&1
code=$?
[[ $code == 0 ]] && ok "T10b b1 a real transaction on a machine that never finished: pacman exits 0" || bad "T10b b1 pacman exited $code"
[[ ! -e $LOCK_DIR && ! -e $LOG ]] && ok "T10b b1 the hook made no folder and started no program" || bad "T10b b1 the hook left $(ls -d $LOCK_DIR 2>&1) $(cat $LOG 2>&1)"
grep -q 'failed' /home/builder/t10c.out && bad "T10b b1 pacman's output has a failure: $(grep failed /home/builder/t10c.out)" \
    || ok "T10b b1 pacman's output has no failure"

# (b2) arch-chroot of an installed system: the done marker is there, /run is new
# and has no journal socket. Arch's hook wrote the images on the console file.
fresh
: >"$DONE"
[[ ! -S /run/systemd/journal/socket ]] || bad "T10b b2 a journal socket is there"
run_engine
measure "T10b b2 the sub-command exits $engine_code"
[[ $engine_code == 0 ]] && ok "T10b b2 it works and exits 0 without a journal" || bad "T10b b2 it exited $engine_code: $(cat /home/builder/e.err)"
[[ ! -s /home/builder/e.out && ! -s /home/builder/e.err ]] && ok "T10b b2 images that are current: no line" || bad "T10b b2 it said: $(cat /home/builder/e.out /home/builder/e.err)"
[[ $(stat -c '%a %U' "$LOCK_DIR" 2>&1) == "700 root" ]] && ok "T10b b2 it made $LOCK_DIR, 0700, root's" || bad "T10b b2 $LOCK_DIR: $(stat -c '%a %U' "$LOCK_DIR" 2>&1)"
grep -q '^lsinitrd ' "$LOG" 2>/dev/null && ok "T10b b2 it compared the images (lsinitrd)" || bad "T10b b2 it did not look at the images"
! grep -q '^dracut ' "$LOG" 2>/dev/null && ok "T10b b2 it rebuilt nothing" || bad "T10b b2 dracut was started: $(grep '^dracut ' "$LOG")"
[[ ! -e $STATE/initramfs-stale ]] && ok "T10b b2 no marker is left" || bad "T10b b2 the marker is left"
# the real hook in a real transaction on that machine, in a fresh /run again
rm -rf "$LOCK_DIR" "$LOG"
P4=$(probe 4)
pacman -U --noconfirm "$P4" >/home/builder/t10d.out 2>&1
code=$?
measure "T10b b2 a real transaction with the real binary: pacman exits $code"
[[ $code == 0 ]] && ok "T10b b2 pacman is not held up: exit 0" || bad "T10b b2 pacman exited $code: $(tail -5 /home/builder/t10d.out)"
a=$(line_of "Updating initramfs with dracut" /home/builder/t10d.out)
b=$(line_of "Bringing the initramfs images in step" /home/builder/t10d.out)
[[ -n $a && -n $b && $a -lt $b ]] && ok "T10b b2 Arch's hook, then ours" || bad "T10b b2 hook order: ${a:-none}, ${b:-none}"

echo "== T8 the console keyboard changes: the real binary rebuilds the image =="
printf 'KEYMAP=fr\n' >/etc/vconsole.conf
# The console file is the run's input and never its output: the path unit starts a run when it changes, so a run that
# wrote it would start itself again. /etc is watched across both runs below (a replacement by rename shows as well as
# a write); the lines come through a pipe that is read with blocking reads, never polled.
exec {events}< <(inotifywait -m -e close_write,moved_to,moved_from,create,delete,modify,attrib --format '%e %f' /etc 2>&1)
watcher=$!
watching=0
while read -r -t 20 -u "$events" line; do [[ $line == "Watches established." ]] && { watching=1; break; }; done
((watching)) || stop "the watcher of /etc did not start"
rm -rf "$LOCK_DIR" "$LOG"
run_engine
measure "T8 the sub-command exits $engine_code and says: $(cat /home/builder/e.err)"
[[ $engine_code == 0 ]] && ok "T8 exit 0" || bad "T8 exit $engine_code"
grep -qx 'rebuilt: the initramfs images carry the console keyboard' /home/builder/e.err && ok "T8 the one line says the images were rebuilt" \
    || bad "T8 the line is: $(cat /home/builder/e.err)"
[[ $(wc -l </home/builder/e.err) == 1 ]] && ok "T8 nothing else is said" || bad "T8 more than one line: $(cat /home/builder/e.err)"
expect "T8 the image carries KEYMAP=fr" bash -c "lsinitrd -f etc/vconsole.conf /boot/initramfs-linux.img | grep -qx 'KEYMAP=fr'"
[[ ! -e $STATE/initramfs-stale ]] && ok "T8 the marker is gone" || bad "T8 the marker is left"
[[ -z $(ls /boot | grep hyprnux-new) ]] && ok "T8 no half-built image is left in /boot" || bad "T8 left in /boot: $(ls /boot | grep hyprnux-new)"
rm -rf "$LOCK_DIR" "$LOG"
run_engine
[[ $engine_code == 0 && ! -s /home/builder/e.err ]] && ok "T8 run again: exit 0, no line" || bad "T8 run again: exit $engine_code, $(cat /home/builder/e.err)"
! grep -q '^dracut ' "$LOG" && ok "T8 run again: nothing rebuilt" || bad "T8 run again rebuilt an image"
# What the watcher saw of the console file: nothing during the two runs; then, as a control, a write it must see. Two
# other files bracket the control, so that the order of the lines tells the runs' events from the control's.
: >/etc/hx-watch-1
printf 'KEYMAP=fr\n' >/etc/vconsole.conf
: >/etc/hx-watch-2
during_runs=()
control=()
phase=0
while read -r -t 20 -u "$events" line; do
    case $line in
        *hx-watch-1) phase=1 ;;
        "CLOSE_WRITE,CLOSE hx-watch-2") break ;;
        *vconsole.conf*) if ((phase == 0)); then during_runs+=("$line"); else control+=("$line"); fi ;;
    esac
done
kill "$watcher" 2>/dev/null
exec {events}<&-
rm -f /etc/hx-watch-1 /etc/hx-watch-2
((${#during_runs[@]} == 0)) && ok "T8 the two runs wrote nothing to /etc/vconsole.conf (no write, rename, new mode or link)" \
    || bad "T8 the runs touched /etc/vconsole.conf: ${during_runs[*]}"
((${#control[@]} > 0)) && ok "T8 the watcher sees a write to /etc/vconsole.conf (control)" \
    || bad "T8 the watcher did not see the control write: it proves nothing"

for p in dracut lsinitrd; do mv -f /usr/bin/$p.real /usr/bin/$p; done
echo
if ((fails)); then
    echo "== $fails check(s) FAILED"
    exit 1
fi
echo "== all checks passed"

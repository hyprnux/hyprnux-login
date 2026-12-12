#!/bin/bash
# hyprnux-login tests: the auto-login gate refuses a disk that opens with a key
# outside crypttab: <volume>.key in a folder systemd-cryptsetup loads
# it from, or a key in an initramfs image. render-config runs its gate on the
# real disk, so the two functions are taken out of the real render-config by
# name and run on throwaway folders, with a stand-in lsinitrd that prints what
# the real one prints (its list of files, then "dracut cmdline:" and the
# image's command line; a file's content with a file name). The gate's calls
# are read from its source. No root, no disk.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

RENDER="$DIR/../bin/render-config"
fn() { sed -n "/^$1() {\$/,/^}\$/p" "$RENDER"; }
for f in volume_key_file_present initramfs_may_hold_key; do
    body=$(fn "$f")
    assert_true "[[ -n \"\$body\" ]]" "render-config defines $f"
    eval "$body"
done
export -f initramfs_may_hold_key
INITRAMFS_BUDGET=30

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
REAL_PATH=$PATH

echo "-- <volume>.key in a folder systemd-cryptsetup loads it from --"
etc="$WORK/etc-keys" run="$WORK/run-keys"
mkdir -p "$etc" "$run"
assert_false "volume_key_file_present cryptroot '$etc' '$run'" "no key file: nothing found"
touch "$etc/data.key"
assert_false "volume_key_file_present cryptroot '$etc' '$run'" "another volume's key file: nothing found for this one"
touch "$etc/cryptroot.key"
assert_true "volume_key_file_present cryptroot '$etc' '$run'" "cryptroot.key in the /etc folder: found"
rm "$etc/cryptroot.key"
ln -s "$WORK/nowhere" "$run/cryptroot.key"
assert_true "volume_key_file_present cryptroot '$etc' '$run'" "a link named cryptroot.key in the /run folder, pointing nowhere: found"
rm "$run/cryptroot.key"
assert_false "volume_key_file_present cryptroot '$WORK/missing' '$run'" "a folder that does not exist: nothing found"

# The stand-in lsinitrd: `lsinitrd IMAGE` prints IMAGE.list and exits with
# IMAGE.rc (0 when absent); `lsinitrd IMAGE etc/crypttab` prints IMAGE.crypttab.
# IMAGE.slow holds seconds it takes first; IMAGE.hang (the listing) and
# IMAGE.crypttab-hang (the crypttab) make it never end, deaf to SIGTERM.
bin="$WORK/bin"
mkdir -p "$bin"
cat > "$bin/lsinitrd" <<'STUB'
#!/bin/bash
img=$1
hang() { trap '' TERM; exec sleep 1000; }
[[ -f $img.slow ]] && sleep "$(cat -- "$img.slow")"
if (( $# > 1 )); then
    [[ -f $img.crypttab-hang ]] && hang
    [[ $2 == etc/crypttab && -f $img.crypttab ]] || exit 1
    cat -- "$img.crypttab"; exit 0
fi
[[ -f $img.hang ]] && hang
cat -- "$img.list" 2>/dev/null
exit "$(cat -- "$img.rc" 2>/dev/null || echo 0)"
STUB
chmod +x "$bin/lsinitrd"
PATH="$bin:$REAL_PATH"

# listing [FILE...] [--cmdline LINE] [--cut]: what lsinitrd lists for an image
# holding FILE..., in its order: the header, the modules, the files between two
# rules, then "dracut cmdline:" and the image's command line.
listing() {
    local cmdline="" cut=0 f
    printf 'Image: x\n\nVersion: 107\n\nArguments: --hostonly\n\ndracut modules:\nsystemd\ncrypt\n'
    printf '========================================================================\n'
    printf 'drwxr-xr-x  12 root     root            0 Nov 13 22:32 .\n'
    printf 'drwxr-xr-x   2 root     root            0 Nov 13 22:32 etc\n'
    printf 'drwx------   2 root     root            0 Nov 13 22:32 etc/cryptsetup-keys.d\n'
    printf -- '-rw-r--r--   1 root     root           39 Nov 13 22:32 etc/vconsole.conf\n'
    while (( $# )); do
        case $1 in
            --cmdline) cmdline=$2; shift ;;
            --cut) cut=1 ;;
            *) printf -- '-rw-------   1 root     root           64 Nov 13 22:32 %s\n' "$1" ;;
        esac
        shift
    done
    (( cut )) && return
    printf '========================================================================\n\ndracut cmdline:\n'
    [[ -n $cmdline ]] && printf '%s\n' "$cmdline"
}

boot="$WORK/boot"
fresh() { rm -rf "$boot"; mkdir -p "$boot"; }
image() { local name=$1; shift; : > "$boot/$name"; listing "$@" > "$boot/$name.list"; }
may_hold() { initramfs_may_hold_key "$boot" cryptroot && echo key || echo none; }

echo "-- a key in an initramfs image --"
fresh
assert_eq "$(may_hold)" "key" "no image at all: counted as a key"
image initramfs-linux.img
image initramfs-linux-lts.img
assert_eq "$(may_hold)" "none" "two images listed in full, no key: no key (the no-key case is unchanged)"
image initramfs-linux-lts.img etc/cryptsetup-keys.d/cryptroot.key
assert_eq "$(may_hold)" "key" "the second image lists etc/cryptsetup-keys.d/cryptroot.key: a key"
image initramfs-linux-lts.img ./etc/cryptsetup-keys.d/home.key
assert_eq "$(may_hold)" "key" "a key file of another volume, under ./: a key"
image initramfs-linux-lts.img "etc/cryptsetup-keys.d/my disk.key"
assert_eq "$(may_hold)" "key" "a key file whose name holds a space: a key"
image initramfs-linux-lts.img
image initramfs-linux.img --cut
assert_eq "$(may_hold)" "key" "a listing cut before \"dracut cmdline:\": counted as a key"
image initramfs-linux.img
echo 1 > "$boot/initramfs-linux.img.rc"
assert_eq "$(may_hold)" "key" "lsinitrd fails (exit 1) on a whole listing: counted as a key"
rm "$boot/initramfs-linux.img.rc"
image initramfs-linux.img --cmdline 'rd.luks.key=/etc/k.key:/dev/vda6'
assert_eq "$(may_hold)" "key" "rd.luks.key= in the image's command line: a key"
image initramfs-linux.img --cmdline 'rd.luks.name=3e8e=cryptroot root=/dev/mapper/cryptroot'
assert_eq "$(may_hold)" "none" "the image's command line names the volume, no key: no key"
image initramfs-linux.img etc/crypttab
printf 'cryptroot UUID=3e8e /root/disk.bin luks\n' > "$boot/initramfs-linux.img.crypttab"
assert_eq "$(may_hold)" "key" "the image's crypttab names a keyfile for cryptroot: a key"
printf 'cryptroot UUID=3e8e none luks\n' > "$boot/initramfs-linux.img.crypttab"
assert_eq "$(may_hold)" "none" "the image's crypttab names no keyfile: no key"
rm "$boot/initramfs-linux.img.crypttab"
assert_eq "$(may_hold)" "key" "the image lists a crypttab lsinitrd cannot print: counted as a key"
image initramfs-linux.img
image initramfs-linux.img.hyprnux-new etc/cryptsetup-keys.d/cryptroot.key
assert_eq "$(may_hold)" "none" "an unfinished rebuild (.img.hyprnux-new) is not an image the boot loader starts"
PATH="$WORK/empty"  # the gate asks for lsinitrd before anything else
assert_eq "$(may_hold)" "key" "no lsinitrd: counted as a key"
PATH="$bin:$REAL_PATH"

echo "-- every lsinitrd run shares one budget (greetd's 90 s start timeout) --"
# bounded BUDGET: the answer under INITRAMFS_BUDGET=BUDGET, run under a hard
# 20 s limit (an unbounded gate answers "stuck"), then the seconds it took. The
# answer goes to a file, never a pipe: a stand-in left behind cannot hold it.
bounded() {
    local t0=${EPOCHREALTIME/[.,]/} t1 answer
    INITRAMFS_BUDGET=$1 timeout -k 1 20 bash -c \
        'initramfs_may_hold_key "$1" cryptroot && echo key || echo none' _ "$boot" \
        >"$WORK/bounded.out" 2>/dev/null
    t1=${EPOCHREALTIME/[.,]/}
    answer=$(cat -- "$WORK/bounded.out")
    echo "${answer:-stuck} $(( (t1 - t0) / 1000000 ))"
}
within() { local got=$1 limit=$2; [[ ${got#* } -le $limit ]]; }
fresh
image initramfs-linux.img
assert_eq "$(bounded 3 | cut -d' ' -f1)" "none" "a quick clean image within the budget: no key"
touch "$boot/initramfs-linux.img.hang"
got=$(bounded 3)
assert_eq "${got% *}" "key" "lsinitrd never ends, deaf to SIGTERM: counted as a key"
assert_true "within '$got' 7" "... once the budget (3 s) and the 2 s before its kill are spent (took ${got#* } s)"
fresh
image initramfs-linux.img etc/crypttab
printf 'cryptroot UUID=3e8e none luks\n' > "$boot/initramfs-linux.img.crypttab"
touch "$boot/initramfs-linux.img.crypttab-hang"
got=$(bounded 3)
assert_eq "${got% *}" "key" "printing the crypttab never ends: counted as a key"
assert_true "within '$got' 7" "... within the budget and the kill (took ${got#* } s)"
fresh
image initramfs-linux.img
image initramfs-linux-lts.img
echo 2 > "$boot/initramfs-linux.img.slow"
echo 2 > "$boot/initramfs-linux-lts.img.slow"
got=$(bounded 3)
assert_eq "${got% *}" "key" "two clean images of 2 s each, a budget of 3 s for both: counted as a key (the budget is shared)"
assert_true "within '$got' 7" "... within the budget and the kill (took ${got#* } s)"
assert_eq "$(bounded 6 | cut -d' ' -f1)" "none" "the same two images, a budget of 6 s: no key"

echo "-- the gate calls both, with the real places --"
gate=$(fn disk_requires_typed_secret)
assert_true "grep -qF 'volume_key_file_present \"\$mapper_name\" \"\${CRYPTSETUP_KEY_DIRS[@]}\" && return 1' <<<\"\$gate\"" \
    "the gate refuses a volume whose key file is present"
assert_true "grep -qF 'initramfs_may_hold_key \"\$BOOT_DIR\" \"\${mapper_names[@]}\" && return 1' <<<\"\$gate\"" \
    "the gate refuses when an initramfs image may hold a key"
assert_true "grep -qx 'CRYPTSETUP_KEY_DIRS=(/etc/cryptsetup-keys.d /run/cryptsetup-keys.d)' '$RENDER'" \
    "the key folders are /etc/cryptsetup-keys.d and /run/cryptsetup-keys.d"
assert_true "grep -qx 'BOOT_DIR=/boot' '$RENDER'" "the images are read from /boot"
assert_true "grep -qx 'INITRAMFS_BUDGET=30' '$RENDER'" "the lsinitrd runs share 30 s, far below greetd's 90 s"
body=$(fn initramfs_may_hold_key)
assert_eq "$(grep -c 'lsinitrd \"\$img\"' <<<"$body")" "2" "the gate runs lsinitrd twice: the listing and the crypttab"
assert_eq "$(grep -c 'timeout -k 2 \"\$left\" lsinitrd \"\$img\"' <<<"$body")" "2" "... each under what is left of the budget, killed 2 s after"

summary

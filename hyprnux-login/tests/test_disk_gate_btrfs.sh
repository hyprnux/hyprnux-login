#!/bin/bash
# hyprnux-login tests: the findmnt(1) --nofsroot fix inside render-config's
# disk_requires_typed_secret. A btrfs subvolume's plain
# `findmnt -no SOURCE` carries a trailing "[/@subvol]" that lsblk can't
# resolve into a block device, so on the installer's own recommended layout
# (LUKS2 + btrfs, subvolume @) the auto-login gate always refused with
# "disk-not-passphrase-gated" even though the disk really is passphrase-only.
#
# render-config always checks the real "/" and "/home", which this
# throwaway container can't replace, so this test copies the exact findmnt
# + lsblk chain disk_requires_typed_secret runs (same pattern
# test_autologin_gate.sh uses for the LUKS2 token-classification rule) and
# runs it against a real loopback LUKS2 + btrfs device, one subvolume
# mounted.
#
# Needs /dev/loop*, dm-crypt and btrfs (docker run --privileged); skips
# itself cleanly when any of that isn't available.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

IMG=/tmp/findmnt-btrfs-test.img
LOOPDEV=""
MAPPER=hyprnux-login-test-findmnt
MNT=/mnt/hyprnux-login-test-findmnt

cleanup() {
    umount "$MNT" 2>/dev/null || true
    rmdir "$MNT" 2>/dev/null || true
    cryptsetup close "$MAPPER" 2>/dev/null || true
    [[ -n "$LOOPDEV" ]] && losetup -d "$LOOPDEV" 2>/dev/null
    rm -f "$IMG"
}
trap cleanup EXIT

if ! command -v mkfs.btrfs >/dev/null 2>&1 || ! command -v cryptsetup >/dev/null 2>&1 \
    || ! command -v losetup >/dev/null 2>&1; then
    echo "SKIP: mkfs.btrfs/cryptsetup/losetup not available"
    exit 0
fi

dd if=/dev/zero of="$IMG" bs=1M count=256 status=none
LOOPDEV=$(losetup -f --show "$IMG" 2>/dev/null) || { echo "SKIP: no loop device support in this container"; exit 0; }
echo -n "test-passphrase" | cryptsetup luksFormat --type luks2 --batch-mode "$LOOPDEV" - \
    || { echo "SKIP: cryptsetup luksFormat not permitted in this container"; exit 0; }
echo -n "test-passphrase" | cryptsetup open "$LOOPDEV" "$MAPPER" - \
    || { echo "SKIP: cryptsetup open not permitted in this container"; exit 0; }
mkfs.btrfs -q "/dev/mapper/$MAPPER" >/dev/null 2>&1 \
    || { echo "SKIP: mkfs.btrfs failed in this container"; exit 0; }

mkdir -p "$MNT"
mount "/dev/mapper/$MAPPER" "$MNT" || { echo "SKIP: mount not permitted in this container"; exit 0; }
btrfs subvolume create "$MNT/@" >/dev/null
umount "$MNT"
mount -o subvol=@ "/dev/mapper/$MAPPER" "$MNT" || { echo "SKIP: subvol mount not permitted in this container"; exit 0; }

echo "-- a btrfs subvolume's plain findmnt SOURCE carries the bug's [/@subvol] suffix --"
raw=$(findmnt -no SOURCE --target "$MNT")
assert_true '[[ "$raw" == *"[/@]"* ]]' "plain findmnt SOURCE has the [/@] suffix (got: $raw)"
assert_false "lsblk -pnso NAME,TYPE --list -s \"\$raw\" >/dev/null 2>&1" \
    "lsblk cannot resolve the bracketed source (pre-fix: disk_requires_typed_secret aborted here, reason=disk-not-passphrase-gated)"

echo "-- findmnt -nv (--nofsroot), what disk_requires_typed_secret now runs: clean device, lsblk resolves it --"
clean=$(findmnt -nvo SOURCE --target "$MNT")
assert_eq "$clean" "/dev/mapper/$MAPPER" "findmnt -nv gives the plain mapper device, no [/@] suffix"
assert_true "lsblk -pnso NAME,TYPE --list -s \"$clean\" >/dev/null 2>&1" \
    "lsblk resolves the clean device"
assert_true "lsblk -pnso NAME,TYPE --list -s \"$clean\" | awk '{print \$2}' | grep -qx crypt" \
    "the resolved chain includes a crypt-typed device, same as disk_requires_typed_secret's own walk"

summary

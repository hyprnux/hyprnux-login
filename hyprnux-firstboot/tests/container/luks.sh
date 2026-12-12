#!/bin/bash
# The real-cryptsetup tests of hyprnux-firstboot: one throwaway archlinux
# container (unique --name, removed on exit). The test binary is built on the
# host, under the build lock, and copied in. The container gets the real
# cryptsetup, and also the real dracut, lsinitrd and two kernels (the packages
# `linux` and `linux-lts`), because changing the passphrase also makes the
# initramfs images carry the console keymap and list no temporary key. The tests
# format LUKS images that are plain files, with random temporary key files in the
# container's own /etc/cryptsetup-keys.d (the volumes' first key, as the
# installer leaves them), write the installer's dracut configuration in
# /etc/dracut.conf.d, build initramfs images in plain directories and list them
# with lsinitrd. They never open a mapping: it still needs no privilege, no
# device and no extra capability. The tests refuse to run anywhere else
# (tests/luks_container.rs checks a token that only this script writes), because
# they write those two real directories. Never touches the host. Arguments are
# given to the test binary (a name filter: `luks.sh a_console_file`).
#
# HYPRNUX_META_DIR names the checkout of the Hyprnux repository. When it
# is set, the build runs under its build lock (scripts/build-lock.sh); when it
# is not, cargo runs directly.
set -uo pipefail

PKG_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CONTAINER="hyprnux-firstboot-luks-test-$$-$(date +%s)"
IMAGE="archlinux:latest"

# The build lock, taken only when the Hyprnux repository is named.
LOCK=()
if [[ -n ${HYPRNUX_META_DIR:-} ]]; then
    if [[ ! -x $HYPRNUX_META_DIR/scripts/build-lock.sh ]]; then
        echo "error: HYPRNUX_META_DIR=$HYPRNUX_META_DIR has no scripts/build-lock.sh: it must name a checkout of the Hyprnux repository" >&2
        exit 2
    fi
    LOCK=("$HYPRNUX_META_DIR/scripts/build-lock.sh")
fi

cleanup() { docker rm -f "$CONTAINER" >/dev/null 2>&1 || true; }
trap cleanup EXIT

echo "== build the test binary (build lock) =="
BIN="$(${LOCK[@]+"${LOCK[@]}"} cargo test --manifest-path "$PKG_DIR/Cargo.toml" \
    --test luks_container --no-run --message-format=json \
    | grep -o '"executable":"[^"]*luks_container[^"]*"' | head -n 1 | cut -d'"' -f4)"
if [ -z "$BIN" ] || [ ! -x "$BIN" ]; then
    echo "== build FAILED: no test binary =="
    exit 1
fi

echo "== container: $CONTAINER (image $IMAGE) =="
docker run -d --name "$CONTAINER" "$IMAGE" sleep infinity >/dev/null || exit 1
docker cp "$BIN" "$CONTAINER:/usr/local/bin/luks_container" || exit 1

echo "== prepare: updated system (the binary is linked against the host's glibc), cryptsetup, dracut, two kernels =="
docker exec "$CONTAINER" bash -c '
    set -euo pipefail
    pacman -Syu --noconfirm --needed cryptsetup dracut kbd linux linux-lts >/dev/null
    mkdir -p -m 0700 /run/cryptsetup
    mkdir -p /etc/dracut.conf.d
' || { echo "== prepare FAILED =="; exit 1; }
# A hostonly image built in a container does not list the crypt module unless
# dracut is told to add it: the engine refuses an image without it, and the
# tests check that the images they build list it. The installer's own
# configuration (90-hyprnux-firstboot-key.conf, which puts the temporary key
# files in the images) is not written here: the tests that need it write it and
# remove it themselves, so that no image of any other test carries a key.
docker exec "$CONTAINER" sh -c 'printf "%s\n" "$1" > /etc/dracut.conf.d/10-hyprnux-test.conf' \
    _ 'add_dracutmodules+=" crypt "' || { echo "== prepare FAILED =="; exit 1; }
# The tests refuse to run without this token: it only ever exists inside
# this container.
docker exec "$CONTAINER" sh -c 'printf "%s" "$1" > /run/hyprnux-firstboot-luks-test.token' _ "$CONTAINER"

echo "== tests =="
docker exec -e "HYPRNUX_FIRSTBOOT_LUKS_TEST_TOKEN=$CONTAINER" "$CONTAINER" \
    /usr/local/bin/luks_container --ignored --test-threads=1 --nocapture "$@"
status=$?
if [ "$status" -eq 0 ]; then
    echo "== PASS =="
else
    echo "== FAIL (exit $status) =="
fi
exit "$status"

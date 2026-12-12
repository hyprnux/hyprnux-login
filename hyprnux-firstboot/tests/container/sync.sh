#!/bin/bash
# The real-pacman tests of the initramfs update of hyprnux-firstboot: one
# throwaway archlinux container (unique --name, removed on exit). The engine's
# binary is built on the host, under the build lock, and copied in; the package
# is built in the container by the PKGBUILD's own package() (only prepare() and
# build() are replaced, to hand it that binary), installed with pacman next to
# the real `dracut` and the real `linux`, and the tests of
# tests/container/sync-inside.sh run there: Arch's dracut hook left intact, our
# hook after it in a real transaction, the real binary with no journal in a
# fresh /run (the pacstrap and arch-chroot cases), and one real rebuild. They
# refuse to run anywhere else (sync-inside.sh checks a token that only this
# script writes), because they replace /usr/bin/dracut for a while and write
# /etc and /boot. Never touches the host.
#
# HYPRNUX_META_DIR names the checkout of the Hyprnux repository. When it
# is set, the build runs under its build lock (scripts/build-lock.sh); when it
# is not, cargo runs directly.
set -uo pipefail

PKG_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CONTAINER="hyprnux-firstboot-sync-test-$$-$(date +%s)"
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

echo "== build the engine binary (build lock) =="
BIN="$(${LOCK[@]+"${LOCK[@]}"} cargo build --manifest-path "$PKG_DIR/Cargo.toml" \
    --bin hyprnux-firstboot --message-format=json \
    | grep -o '"executable":"[^"]*/hyprnux-firstboot"' | head -n 1 | cut -d'"' -f4)"
if [ -z "$BIN" ] || [ ! -x "$BIN" ]; then
    echo "== build FAILED: no binary =="
    exit 1
fi

echo "== container: $CONTAINER (image $IMAGE) =="
docker run -d --name "$CONTAINER" "$IMAGE" sleep infinity >/dev/null || exit 1
docker cp "$BIN" "$CONTAINER:/opt/hyprnux-firstboot.real" || exit 1
# The package's own folders and its license file, where makepkg's package() reads
# them, and its recipe (not in this folder when it is the hyprnux-login component's).
# shellcheck source=../lib/recipe.sh
. "$PKG_DIR/tests/lib/recipe.sh"
RECIPE="$(firstboot_recipe "$PKG_DIR")" || exit 2
tar -C "$PKG_DIR" -cf - LICENSE-GPL-3.0 systemd libalpm pam.d sysusers.d preset data \
    | docker exec -i "$CONTAINER" sh -c 'mkdir -p /build/packages/hyprnux-firstboot && tar -C /build/packages/hyprnux-firstboot -xf -' || exit 1
docker cp "$RECIPE" "$CONTAINER:/build/packages/hyprnux-firstboot/PKGBUILD" || exit 1
docker cp "$PKG_DIR/tests/container/sync-inside.sh" "$CONTAINER:/opt/sync-inside.sh" || exit 1

echo "== prepare: updated system (the binary is linked against the host's glibc), dracut, the tools makepkg needs =="
docker exec "$CONTAINER" bash -c '
    set -euo pipefail
    pacman -Syu --noconfirm --needed dracut kbd cryptsetup libpwquality xkeyboard-config fakeroot binutils inotify-tools >/dev/null
    useradd -m builder
' || { echo "== prepare FAILED =="; exit 1; }
# The tests refuse to run without this token: it only ever exists inside
# this container.
docker exec "$CONTAINER" sh -c 'printf "%s" "$1" > /run/hyprnux-firstboot-sync-test.token' _ "$CONTAINER"

echo "== tests =="
docker exec -e "HYPRNUX_FIRSTBOOT_SYNC_TEST_TOKEN=$CONTAINER" "$CONTAINER" bash /opt/sync-inside.sh
status=$?
if [ "$status" -eq 0 ]; then
    echo "== PASS =="
else
    echo "== FAIL (exit $status) =="
fi
exit "$status"

#!/bin/bash
# The real-PAM tests of hyprnux-firstboot: one throwaway archlinux container
# (unique --name, removed on exit). The test binary is built on the host, under
# the build lock, and copied in. The container gets the engine's PAM service,
# the login service and the Hyprnux password rule as the packages install them,
# then runs the tests, which refuse to run anywhere else (tests/pam_container.rs
# checks a token that only this script writes). Never touches the host.
#
# HYPRNUX_META_DIR names the checkout of the Hyprnux repository, which
# holds the password rule of another package (packages/hyprnux-pambase) and
# the build lock (scripts/build-lock.sh) the build runs under. It is required.
set -uo pipefail

PKG_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CONTAINER="hyprnux-firstboot-pam-test-$$-$(date +%s)"
IMAGE="archlinux:latest"

if [[ -z ${HYPRNUX_META_DIR:-} ]]; then
    echo "error: HYPRNUX_META_DIR is not set: it must name a checkout of the Hyprnux repository (the password rule of hyprnux-pambase is read from it)" >&2
    exit 2
fi
PWQUALITY_RULE="$HYPRNUX_META_DIR/packages/hyprnux-pambase/50-hyprnux.conf"
if [[ ! -f $PWQUALITY_RULE ]]; then
    echo "error: HYPRNUX_META_DIR=$HYPRNUX_META_DIR has no packages/hyprnux-pambase/50-hyprnux.conf: it must name a checkout of the Hyprnux repository" >&2
    exit 2
fi
if [[ ! -x $HYPRNUX_META_DIR/scripts/build-lock.sh ]]; then
    echo "error: HYPRNUX_META_DIR=$HYPRNUX_META_DIR has no scripts/build-lock.sh: it must name a checkout of the Hyprnux repository" >&2
    exit 2
fi
# The build lock, taken because the Hyprnux repository is named.
LOCK=("$HYPRNUX_META_DIR/scripts/build-lock.sh")

cleanup() { docker rm -f "$CONTAINER" >/dev/null 2>&1 || true; }
trap cleanup EXIT

echo "== build the test binary (build lock) =="
BIN="$("${LOCK[@]}" cargo test --manifest-path "$PKG_DIR/Cargo.toml" \
    --test pam_container --no-run --message-format=json \
    | grep -o '"executable":"[^"]*pam_container[^"]*"' | head -n 1 | cut -d'"' -f4)"
if [ -z "$BIN" ] || [ ! -x "$BIN" ]; then
    echo "== build FAILED: no test binary =="
    exit 1
fi

echo "== container: $CONTAINER (image $IMAGE) =="
docker run -d --name "$CONTAINER" "$IMAGE" sleep infinity >/dev/null || exit 1
docker cp "$BIN" "$CONTAINER:/usr/local/bin/pam_container" || exit 1
docker cp "$PKG_DIR/pam.d/hyprnux-firstboot-passwd" "$CONTAINER:/usr/lib/pam.d/hyprnux-firstboot-passwd" || exit 1
docker cp "$PKG_DIR/../hyprnux-login/pam.d/hyprnux-login" "$CONTAINER:/usr/lib/pam.d/hyprnux-login" || exit 1

echo "== prepare: updated system (the binary is linked against the host's glibc), libpwquality, the rule =="
docker exec "$CONTAINER" bash -c '
    set -euo pipefail
    pacman -Syu --noconfirm --needed libpwquality >/dev/null
    mkdir -p /etc/security/pwquality.conf.d /run/faillock
' || { echo "== prepare FAILED =="; exit 1; }
docker cp "$PWQUALITY_RULE" "$CONTAINER:/etc/security/pwquality.conf.d/50-hyprnux.conf" || exit 1
# The tests refuse to run without this token: it only ever exists inside
# this container.
docker exec "$CONTAINER" sh -c 'printf "%s" "$1" > /run/hyprnux-firstboot-pam-test.token' _ "$CONTAINER"

echo "== tests =="
docker exec -e "HYPRNUX_FIRSTBOOT_PAM_TEST_TOKEN=$CONTAINER" "$CONTAINER" \
    /usr/local/bin/pam_container --ignored --test-threads=1 --nocapture
status=$?
if [ "$status" -eq 0 ]; then
    echo "== PASS =="
else
    echo "== FAIL (exit $status) =="
fi
exit "$status"

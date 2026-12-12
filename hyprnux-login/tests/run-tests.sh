#!/bin/bash
# hyprnux-login tests: orchestrates one throwaway archlinux container
# (unique --name, removed on exit whatever happens), builds and installs
# the package inside it, then runs every test_*.sh there. Never touches
# the host, and never reuses a shared container name.
set -uo pipefail

PKG_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CONTAINER="hyprnux-login-test-$$-$(date +%s)"
IMAGE="archlinux:base-devel"
# --privileged (loop + dm-crypt) reaches the host kernel: opt-in only, and
# only in a VM. systemd-detect-virt --vm answers 0 under KVM/QEMU and 1 on
# the host, from inside a container there too. Checked before any docker run.
PRIVILEGED="${HYPRNUX_LOGIN_TEST_PRIVILEGED:-0}"
if [[ "$PRIVILEGED" == "1" ]] && ! systemd-detect-virt -q --vm; then
    echo "HYPRNUX_LOGIN_TEST_PRIVILEGED=1 runs only in a VM (it reaches the host kernel: loop, dm-crypt)" >&2
    exit 2
fi
# --update-fixtures: copies the rendered contract fixture(s) back into
# tests/fixtures/ instead of checking them (after a deliberate change).
UPDATE_FIXTURES=0
[[ "${1:-}" == "--update-fixtures" ]] && UPDATE_FIXTURES=1

echo "== container: $CONTAINER (image $IMAGE) =="

cleanup() { docker rm -f "$CONTAINER" >/dev/null 2>&1 || true; }
trap cleanup EXIT

run_args=(-d --name "$CONTAINER")
[[ "$PRIVILEGED" == "1" ]] && run_args+=(--privileged)
docker run "${run_args[@]}" "$IMAGE" sleep infinity >/dev/null

docker cp "$PKG_DIR/." "$CONTAINER:/opt/hyprnux-login"
# The recipe is not in this folder when it is the hyprnux-login component's: it is found by
# tests/lib/recipe.sh and laid where makepkg runs. The licence text it installs is this
# folder's own LICENSE-GPL-3.0, copied above with the rest.
# shellcheck source=lib/recipe.sh
. "$PKG_DIR/tests/lib/recipe.sh"
RECIPE="$(login_recipe "$PKG_DIR")" || exit 2
docker cp "$RECIPE" "$CONTAINER:/opt/hyprnux-login/PKGBUILD"
# test_firstboot_paths.sh reads the first-boot engine's own names.
docker exec "$CONTAINER" mkdir -p /opt/hyprnux-firstboot-src
for f in collect.rs arm.rs server.rs; do
    docker cp "$PKG_DIR/../hyprnux-firstboot/src/$f" "$CONTAINER:/opt/hyprnux-firstboot-src/$f"
done
# The package takes the shell files of the login screen from the installed hyprnux-shell
# (its makedepends, which makepkg --nodeps leaves out): a stand-in for it, the list it
# guarantees (greeter-export.files) and the files that list names, goes where the package
# looks, /usr/share/hyprnux/shell. The shell's folder is found by tests/lib/shell-dir.sh
# (HYPRNUX_SHELL_DIR, else a packages/hyprnux-shell or components/hyprnux-shell/hyprnux-shell folder in the
# checkout of the Hyprnux repository this package is in).
# shellcheck source=lib/shell-dir.sh
. "$PKG_DIR/tests/lib/shell-dir.sh"
SHELL_DIR="$(greeter_shell_dir "$PKG_DIR")" || exit 2
mapfile -t exported <"$SHELL_DIR/greeter-export.files"
docker exec "$CONTAINER" mkdir -p /usr/share/hyprnux/shell
tar -C "$SHELL_DIR" -cf - greeter-export.files "${exported[@]}" | docker exec -i "$CONTAINER" tar -x --no-same-owner -C /usr/share/hyprnux/shell
# The tests refuse to run without this token (tests/lib/common.sh): it only
# ever exists inside this container.
docker exec "$CONTAINER" sh -c 'printf "%s" "$1" > /run/hyprnux-login-test.token' _ "$CONTAINER"

echo "== installing test-time dependencies =="
docker exec "$CONTAINER" bash -c '
    set -euo pipefail
    pacman -Syu --noconfirm --needed \
        jq util-linux cryptsetup procps-ng xkeyboard-config inotify-tools \
        shadow polkit systemd greetd e2fsprogs btrfs-progs lua strace \
        fprintd dbus pam-u2f
    useradd -m builder
    chown -R builder:builder /opt/hyprnux-login
'

# pamtester is not in the Arch repositories: built here from its release, the
# sha256 the AUR package checks. The factor stand-ins and the PAM_AUTHTOK
# probe of tests/pam are built here too, into /usr/lib/hyprnux-pam-test.
PAMTESTER_URL=https://downloads.sourceforge.net/project/pamtester/pamtester/0.1.2/pamtester-0.1.2.tar.gz
PAMTESTER_SHA256=83633d0e8a4f35810456d9d52261c8ae0beb9148276847cae8963505240fb2d5
echo "== building pamtester and the PAM test modules =="
docker exec "$CONTAINER" bash -c '
    set -euo pipefail
    cd /tmp
    curl -fsSL --retry 3 -o pamtester.tar.gz "$1"
    echo "$2  pamtester.tar.gz" | sha256sum -c --quiet
    tar xzf pamtester.tar.gz
    cd pamtester-0.1.2
    ./configure --prefix=/usr >/dev/null
    # Written for 2005 compilers: the headers it forgot, and no -Werror on them.
    make CFLAGS="-O2 -include stdlib.h -include stdio.h -include string.h -Wno-error=implicit-function-declaration" >/dev/null
    make install >/dev/null
    command -v pamtester >/dev/null
    install -d -m 0755 /usr/lib/hyprnux-pam-test
    for m in fake_factor probe_authtok; do
        gcc -O2 -Wall -Werror -shared -fPIC -o "/usr/lib/hyprnux-pam-test/$m.so" "/opt/hyprnux-login/tests/pam/$m.c" -lpam
    done
    gcc -O2 -Wall -Werror -o /usr/lib/hyprnux-pam-test/confdir_start /opt/hyprnux-login/tests/pam/confdir_start.c -lpam
' _ "$PAMTESTER_URL" "$PAMTESTER_SHA256" || { echo "pamtester or the PAM test modules failed to build" >&2; exit 1; }

echo "== building (makepkg --nodeps: runtime-only depends aren't needed to check file layout) =="
docker exec -u builder -w /opt/hyprnux-login "$CONTAINER" bash -c '
    set -euo pipefail
    mkdir -p /tmp/build /tmp/pkgdest
    BUILDDIR=/tmp/build PKGDEST=/tmp/pkgdest makepkg --nodeps --skipinteg -f
'

echo "== installing the built package (pacman -U -dd: runtime depends aren't needed to check file layout) =="
docker exec "$CONTAINER" bash -c '
    set -euo pipefail
    pacman -U --noconfirm -dd /tmp/pkgdest/hyprnux-login-*.pkg.tar.zst
'

echo "== file ownership/permissions of what was just installed =="
docker exec "$CONTAINER" bash -c '
    set -euo pipefail
    for f in /usr/lib/hyprnux-login/render-config /usr/lib/hyprnux-login/greeter-session \
             /usr/lib/hyprnux-login/greeter-ui /usr/lib/hyprnux-login/reap-greeter \
             /usr/lib/hyprnux-login/render-hook; do
        stat -c "%A %U:%G %n" "$f"
        [[ -x "$f" ]] || { echo "NOT EXECUTABLE: $f"; exit 1; }
    done
    for f in /usr/lib/pam.d/hyprnux-login \
             /usr/lib/pam.d/hyprnux-login-greeter /usr/lib/pam.d/other \
             /usr/lib/sysusers.d/hyprnux-login.conf \
             /usr/lib/tmpfiles.d/hyprnux-login.conf \
             /usr/lib/systemd/system/greetd.service.d/hyprnux-login.conf \
             /usr/lib/systemd/system/plymouth-quit.service.d/hyprnux-login.conf \
             /usr/share/libalpm/hooks/hyprnux-login-render.hook \
             /usr/lib/systemd/system-preset/80-hyprnux-login.preset \
             /usr/share/polkit-1/rules.d/10-hyprnux-login.rules; do
        stat -c "%A %U:%G %n" "$f"
    done
'

echo "== systemd-analyze verify on the shipped unit files =="
docker exec "$CONTAINER" bash -c '
    set -euo pipefail
    systemd-analyze verify \
        /usr/lib/systemd/system/hyprnux-login-render.path \
        /usr/lib/systemd/system/hyprnux-login-render.service \
        /usr/lib/systemd/system/greetd.service \
        2>&1
    echo "systemd-analyze verify: no errors"
'

# The tests run with no network: everything they need is installed above.
docker network disconnect bridge "$CONTAINER"
docker exec "$CONTAINER" bash -c '! curl -fsS -m 5 -o /dev/null https://archlinux.org 2>/dev/null' \
    || { echo "the network is still up in $CONTAINER" >&2; exit 1; }

FAIL=0
# HYPRNUX_LOGIN_TESTS: a pattern to run fewer tests, e.g. "test_pam*".
for t in "$PKG_DIR"/tests/${HYPRNUX_LOGIN_TESTS:-test_*}.sh; do
    name="$(basename "$t")"
    echo
    echo "== $name =="
    if ! docker exec -e HYPRNUX_LOGIN_TEST_TOKEN="$CONTAINER" -e HYPRNUX_LOGIN_UPDATE_FIXTURES="$UPDATE_FIXTURES" \
            "$CONTAINER" bash "/opt/hyprnux-login/tests/$name"; then
        FAIL=1
    fi
done

if (( UPDATE_FIXTURES == 1 )); then
    mkdir -p "$PKG_DIR/tests/fixtures"
    docker cp "$CONTAINER:/tmp/greeter-all-fields.json" "$PKG_DIR/tests/fixtures/greeter-all-fields.json"
    echo "== fixture written: tests/fixtures/greeter-all-fields.json =="
fi

echo
if (( FAIL == 0 )); then
    echo "== all tests passed =="
else
    echo "== some tests FAILED =="
fi
exit $FAIL

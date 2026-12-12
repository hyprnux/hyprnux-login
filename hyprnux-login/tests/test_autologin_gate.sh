#!/bin/bash
# hyprnux-login tests: the LUKS2 token-classification rule inside
# render-config's auto-login gate (disk_requires_typed_secret), against a
# real loopback LUKS2 device. The "is / actually LUKS-encrypted" half of
# the gate is covered by test_render_config.sh's "no disk encryption
# tooling present" case, using the container's own (non-LUKS) root.
#
# Needs /dev/loop* and dm-crypt (docker run --privileged); skips itself
# cleanly when that isn't available rather than failing the whole suite
# over a sandboxing limit.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

IMG=/tmp/luks-test.img
LOOPDEV=""

cleanup() {
    [[ -n "$LOOPDEV" ]] && losetup -d "$LOOPDEV" 2>/dev/null
    rm -f "$IMG"
}
trap cleanup EXIT

if ! command -v cryptsetup >/dev/null 2>&1 || ! command -v losetup >/dev/null 2>&1; then
    echo "SKIP: cryptsetup/losetup not available"
    exit 0
fi

dd if=/dev/zero of="$IMG" bs=1M count=32 status=none
LOOPDEV=$(losetup -f --show "$IMG" 2>/dev/null) || { echo "SKIP: no loop device support in this container"; exit 0; }

echo -n "test-passphrase" | cryptsetup luksFormat --type luks2 --batch-mode "$LOOPDEV" - \
    || { echo "SKIP: cryptsetup luksFormat not permitted in this container"; exit 0; }

# The same jq filter render-config runs once it has found the backing
# device, copied verbatim so a change to one is caught by keeping the
# other in sync (docs/hyprnux-login.md, "Auto-login gate" rule 5). The
# tokens below are hand-written: they do not prove the field names
# systemd-cryptenroll really writes.
probe() {
    local dump token_count
    dump=$(cryptsetup luksDump --dump-json-metadata "$LOOPDEV") || return 1
    token_count=$(jq -r '.tokens // {} | length' <<<"$dump")
    if (( token_count > 0 )); then
        jq -r '
            [.tokens[]
             | ((.type == "systemd-tpm2" and .["tpm2-pin"] == true)
                or (.type == "systemd-fido2" and .["fido2-clientPin-required"] == true))
            ] | all' <<<"$dump"
    else
        echo true
    fi
}

echo "-- plain LUKS2, no tokens: passphrase-only, gate says true --"
assert_eq "$(probe)" "true" "no tokens on the LUKS2 device: typed secret required"

if cryptsetup token import "$LOOPDEV" <<<'{"type":"systemd-tpm2","keyslots":["0"],"tpm2-pin":false}' 2>/dev/null; then
    echo "-- systemd-tpm2 token WITHOUT a PIN: gate must refuse --"
    assert_eq "$(probe)" "false" "systemd-tpm2 without a PIN refuses"
    cryptsetup token remove --token-id 0 "$LOOPDEV" 2>/dev/null

    echo "-- systemd-tpm2 token WITH a PIN: gate accepts --"
    cryptsetup token import "$LOOPDEV" <<<'{"type":"systemd-tpm2","keyslots":["0"],"tpm2-pin":true}'
    assert_eq "$(probe)" "true" "systemd-tpm2 with a PIN is accepted"
    cryptsetup token remove --token-id 0 "$LOOPDEV" 2>/dev/null

    echo "-- an unrecognised token type: gate must refuse --"
    cryptsetup token import "$LOOPDEV" <<<'{"type":"systemd-recoverykey","keyslots":["0"]}'
    assert_eq "$(probe)" "false" "an unrecognised token type refuses"
    cryptsetup token remove --token-id 0 "$LOOPDEV" 2>/dev/null
else
    echo "SKIP: this cryptsetup can't import a raw token (older version)"
fi

summary

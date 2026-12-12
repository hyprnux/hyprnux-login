#!/bin/bash
# hyprnux-login tests: run-tests.sh starts its --privileged container
# (HYPRNUX_LOGIN_TEST_PRIVILEGED=1, the two disk tests) only in a VM: on the
# host, or in a container there, it exits 2 before any docker run. The runner
# copied into this container runs against a fake docker, which only writes
# down its arguments, and a fake systemd-detect-virt, which answers as a VM or
# as the host; then a copy of the runner without its guard must start the
# privileged container on the host.
set -uo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$DIR/lib/common.sh"

RUNNER="$PKG_ROOT/tests/run-tests.sh"
FAKES=$(mktemp -d)
MUTANT_DIR=$(mktemp -d)
DOCKER_ARGS=/tmp/fake-docker-args
VIRT_ARGS=/tmp/fake-detect-virt-args
VIRT_ANSWER=/tmp/fake-detect-virt-answer
REFUSAL="HYPRNUX_LOGIN_TEST_PRIVILEGED=1 runs only in a VM (it reaches the host kernel: loop, dm-crypt)"

cat > "$FAKES/docker" <<'FAKE'
#!/bin/bash
echo "$*" >> /tmp/fake-docker-args
FAKE
cat > "$FAKES/systemd-detect-virt" <<'FAKE'
#!/bin/bash
echo "$*" > /tmp/fake-detect-virt-args
exit "$(cat /tmp/fake-detect-virt-answer)"
FAKE
chmod 755 "$FAKES/docker" "$FAKES/systemd-detect-virt"

# run_runner RUNNER PRIVILEGED VIRT: RUNNER with HYPRNUX_LOGIN_TEST_PRIVILEGED=PRIVILEGED and the
# fake systemd-detect-virt answering VIRT (0: a VM, 1: the host). Sets rc, err (its stderr) and
# first (its first docker command, "" for none).
run_runner() {
    rm -f "$DOCKER_ARGS" "$VIRT_ARGS"
    echo "$3" > "$VIRT_ANSWER"
    err=$(HYPRNUX_LOGIN_TEST_PRIVILEGED="$2" PATH="$FAKES:$PATH" bash "$1" 2>&1 >/dev/null)
    rc=$?
    first=$(head -n1 "$DOCKER_ARGS" 2>/dev/null)
}

echo "-- HYPRNUX_LOGIN_TEST_PRIVILEGED=1 on the host: refused before any docker run --"
run_runner "$RUNNER" 1 1
assert_eq "$rc" "2" "the runner exits 2"
assert_file_absent "$DOCKER_ARGS" "docker never runs"
assert_eq "$err" "$REFUSAL" "it says why, on stderr"
assert_eq "$(cat "$VIRT_ARGS" 2>/dev/null)" "-q --vm" "it asks systemd-detect-virt about a VM only (a container is not one)"

echo "-- HYPRNUX_LOGIN_TEST_PRIVILEGED=1 in a VM: the privileged container starts --"
run_runner "$RUNNER" 1 0
msg="docker run starts the container with --privileged"
if [[ $first == "run -d --name hyprnux-login-test-"*" --privileged archlinux:base-devel sleep infinity" ]]; then pass "$msg"; else fail "$msg (got [$first])"; fi

echo "-- without the opt-in: the plain container starts, on the host too --"
run_runner "$RUNNER" 0 1
msg="docker run starts the container without --privileged"
if [[ $first == "run -d --name hyprnux-login-test-"*" archlinux:base-devel sleep infinity" && $first != *--privileged* ]]; then pass "$msg"; else fail "$msg (got [$first])"; fi

echo "-- the guard is what refuses: without it the runner starts the privileged container on the host --"
mkdir -p "$MUTANT_DIR/tests"
sed '/ systemd-detect-virt -q --vm; then$/,/^fi$/d' "$RUNNER" > "$MUTANT_DIR/tests/run-tests.sh"
assert_false "grep -q 'systemd-detect-virt -q' '$MUTANT_DIR/tests/run-tests.sh'" "the copy has no guard left"
run_runner "$MUTANT_DIR/tests/run-tests.sh" 1 1
msg="the copy without its guard starts the privileged container"
if [[ $first == *" --privileged "* ]]; then pass "$msg"; else fail "$msg (got [$first])"; fi

rm -rf "$FAKES" "$MUTANT_DIR"
rm -f "$DOCKER_ARGS" "$VIRT_ARGS" "$VIRT_ANSWER"
summary

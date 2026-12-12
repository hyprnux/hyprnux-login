#!/bin/bash
# RETIRED under Docker. The real-systemd tests of the initramfs units need a systemd that is PID 1
# of a throwaway machine, and no container form of that is safe on a developer's machine: a
# --privileged container reached the host's console and killed its graphical session, and an
# unprivileged one needs a writable cgroup tree, which a bind of the host's /sys/fs/cgroup gives the
# HOST's tree (not the container's) even with a private cgroup namespace. They run in a VM of the
# bench instead: case 09-initramfs-units of the VM bench. Nothing here starts a container; the
# static test (l9) keeps it so.
echo "path.sh: retired: the real-systemd test of the initramfs units runs in a VM of the bench, never in a container" >&2
exit 2

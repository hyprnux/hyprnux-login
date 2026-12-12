---
title: First-boot engine
audience: contributor
description: "The root engine behind the first-boot assistant: it decides at boot whether the assistant may appear, answers the greeter over a local socket, creates the first account and runs the text assistant on tty1 when the greeter cannot start."
---

# hyprnux-firstboot

The root engine behind the first-boot setup wizard: on a machine with no account
it decides at boot whether a wizard may exist, answers the greeter over a local
socket and creates the first account. Design: [`docs/first-boot-wizard.md`](../docs/first-boot-wizard.md);
wire protocol: [`docs/wire-protocol.md`](docs/wire-protocol.md).

## Commands

`/usr/lib/hyprnux-firstboot/hyprnux-firstboot` (not on `PATH`; the units run it):
`arm` (boot-time gate, writes or removes `/run/hyprnux-firstboot/armed`),
`serve` (the greeter's server, the socket is its standard input), `console`
(the text assistant on tty1, the fallback), `sync-initramfs` (the boot images
follow the console keyboard) and `sync-resume-offset` (the boot entries follow the
hibernation file, once at each boot).

## Installs

The binary; its units (`systemd/`) and the `greetd.service` drop-in that starts
the console; the PAM service the password is set through (`pam.d/`); the greeter
group (`sysusers.d/`); the preset (`preset/`, applied only by the installer).
What each unit does is in the design note, "Units"; `hyprnux-resume-offset.service`
is in [`docs/4-behaviour.md`](docs/4-behaviour.md), "The resume offset", and
`hyprnux-initramfs.path`, `hyprnux-initramfs.service` and
`hyprnux-initramfs-resume.service` in its "The initramfs after the first boot".

## Tests

`cargo test` (the package alone); `tests/units/test-units.sh` (reads the units
and the PKGBUILD, only needs bash); `tests/container/run.sh`, `luks.sh` and
`sync.sh` (real PAM, cryptsetup and pacman, each in a throwaway docker
container: their scripts change accounts and system state, never run them
outside docker). `run.sh` needs `HYPRNUX_META_DIR`, the checkout of the Hyprnux
repository, for the password rule of another package; `luks.sh` and `sync.sh`
build under that checkout's build lock when it is set, and call cargo directly
when it is not.

The tests that hold the engine and the ISO installer to the same text
(`installer_parity.rs`) and the check that both ISO package lists name this
package are not here: they read the installer, so they live in the Hyprnux
repository, in `tests/firstboot-iso-parity/`: `cargo test` there runs the
first, `test-package-lists.sh` the second.

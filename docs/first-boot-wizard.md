---
title: First-boot security model
audience: contributor
description: "The security model of the first-boot assistant: when it may exist, how the greeter reaches the root engine, and what happens on a cut or a failure."
---

# First-boot security model

On a machine with no account yet, the login greeter shows a short wizard. It asks the few things that are hard to change after the install, creates the first account and signs you in to it (the console fallback ends on the login screen instead). A small root service does the work; the greeter only asks it.

This page is the security model for contributors. For what the user sees and what each screen asks, read [First start](../hyprnux-firstboot/docs/README.md): [Overview](../hyprnux-firstboot/docs/1-overview.md), [Steps](../hyprnux-firstboot/docs/2-steps.md), [Security](../hyprnux-firstboot/docs/3-security.md) and [Behaviour](../hyprnux-firstboot/docs/4-behaviour.md). The request format is in [the wire protocol](../hyprnux-firstboot/docs/wire-protocol.md).

Terms: the **engine** is the root service (`hyprnux-firstboot`, package `hyprnux-firstboot/`). The **wizard** is the greeter in wizard mode. The **gate** is the root-side test "is this machine unconfigured?".

## Trust

- Whoever sits at the screen of a machine with no account owns it. This is documented, not mitigated.
- The greeter is unprivileged and may be compromised through what it renders. The engine never trusts it: every field is validated again, in the engine.
- Nothing is reachable from the network. The engine has no network, and the wizard shows no string that came from the network.

## Arming: when a wizard can exist

A wizard is armed only if all of these hold. Root decides; the greeter never does.

1. The system is not the live ISO (no `/run/archiso` path of any kind, and no `archisobasedir=` or `archisodevice=` on the kernel command line).
2. The done marker `/etc/hyprnux/.first-boot-done` is absent.
3. There is no human account (a uid in the `login.defs` range, or in 60001-60513, which systemd keeps for the accounts whose home it manages), or exactly one that the engine's own state names and that has no usable password (locked, or cut part way through `useradd`, which the first `set_password` removes). The state may name an account that does not exist yet (see resume); that counts as no account.
4. The engine's state (`/var/lib/hyprnux-firstboot/state.json`, root, mode 0600) is absent (a first boot starts at `fresh`), or readable and coherent. Present but unreadable or incoherent is not armed.

Accounts are read through `getent` (the password database, the `wheel` group and the shadow entry of the account) and `userdbctl`, which also lists the accounts of a user-database service; the engine holds an exclusive lock on the password database so a concurrent `useradd` cannot be half seen. Any error, timeout or doubt means not armed: the check fails closed, and an unresponsive accounts daemon is never read as "no users". Installing the package on a machine that already has an account never arms it.

The gate runs twice:

- At boot, in `hyprnux-firstboot-arm.service`, before the display manager. It writes `/run/hyprnux-firstboot/armed` in a root-owned directory, or removes it. The login screen's render step reads that file and adds `firstBoot` to `greeter.json`.
- Inside the engine, before every request, `status` and `catalog` included: the flag must be a regular file and the state not `done`. Each operation that writes then takes the lock and checks the phase again. A request that arrives while the gate is closed gets `already-configured` and changes nothing.

## Channel: greeter to engine

- One unix stream socket, `/run/hyprnux-firstboot/wizard.sock`, from a systemd socket unit: owner root, group `hyprnux-greeter`, mode 0660, in a root-owned 0755 directory. The greeter can neither replace nor chmod it. The unit has `ConditionPathExists=/run/hyprnux-firstboot/armed`.
- The engine checks the peer's uid at every accept: it must be the greeter's. The greeter account is dedicated to the login screen (no shell, no supplementary group). The engine serves one connection at a time (a second gets `busy`) and drops one idle for 60 seconds.
- Protocol: one JSON object per line, UTF-8, requests of at most 4 KiB, a closed set of operations, unknown fields and duplicate keys refused. Replies carry a closed set of error codes and never echo input.
- Why not D-Bus: the greeter has no user bus. Why not a file: the password would touch the disk. Why not `pkexec`: it needs an administrator who authenticates, and there is none yet.

## One time, one account, one machine

- States: `fresh`, `pending-password(<user>)`, `account-ready`, `done`. Only the engine writes them (temporary file, fsync, rename), under an exclusive non-blocking `flock` (a request that finds it held gets `busy`).
- `status` and `catalog` only read, in any state while armed, with one exception: `status` may test the disk with `cryptsetup` and keep the answer in the engine's own state (see [The disk passphrase](#the-disk-passphrase)). `apply`, `change_passphrase` and `create_account` are accepted only in `fresh`. `set_password` only in `pending-password`, for the recorded user, while that user's hash is still locked. `finish` only in `account-ready`: it writes the done marker, removes `armed` and stops the socket.
- Every front end goes through the same state machine, lock and gate: a second wizard, a restarted greeter, the console assistant, a replayed request and a late client all fail at the gate. Re-arming is root-only and manual (remove the marker and the state, and the account if there is one): a recovery step, not a feature.
- The engine creates one account. A machine that already has one never gets a second from the wizard. The engine never reuses a home directory or a mailbox: a name that has one is refused, so removing a half-made account can only delete what the engine made.

## The password

- It is typed in the greeter on the account screen, carried to the computer name's screen when that one follows, and held in memory until the hand-off, a few seconds, as at any login. The greeter's QML strings cannot be wiped, so swap should be encrypted or zram. It is sent once, in one request.
- In the engine it lives in a zeroizing buffer. It never reaches argv, the environment, a file, the journal or a core dump (`LimitCORE=0` in the units). Requests are never logged; the journal gets operation names, result codes, file paths and the system's own error messages, never a value from a request.
- Every system setting is applied before the account exists; creating the account is the last of them, and only the password and `finish` follow, so a cut never leaves a half-configured machine with an account.
- The account is created with `useradd` (no secret in its arguments). The password is set through libpam in its own service, `hyprnux-firstboot-passwd`, whose password phase is `pam_pwquality` (enforced for root) then `pam_unix`: what `passwd` does. A missing quality module fails the stack, so a password is never set unchecked. The engine also enforces its own minimum (8 characters, at most 511 bytes).
- It is then verified: `pam_authenticate` and `pam_acct_mgmt` against the real login service, never `pam_open_session` or `pam_setcred`. A failed attempt counts in the failed-login tally, so the verification is a single call, never in a loop or behind a retry. A failure is fatal: the engine resets the tally of that user alone (`faillock --user <user> --reset`, never a global reset), removes the account it created (only that one) and returns to `fresh`; if the removal itself fails, the account stays, in `wheel`, with that password, and the state stays `pending-password`; nothing completes or removes it afterwards: a later password request is refused and touches nothing, and the next start closes the gate (password already set) and shows the normal login screen. Each PAM call runs on a thread of its own, and the wait for both calls together is bounded to 45 seconds; if PAM does not answer, the engine answers `internal` and ends, and the disk records decide what the next request finds.
- The setting stack (`hyprnux-firstboot-passwd`) has no keyring module. The engine never starts a user manager, linger or session for the new account, so it opens no keyring and sets no keyring password. The login stack (`hyprnux-login`) has one, which the first login with the password just set uses to create the keyring, unless the account turned that off in Settings › Security › Passwords › Keyring (an Advanced section). The new account has no setting of its own yet, so only an administrator's default (`keyring.openAtLogin` set to `false` in `/etc/hyprnux-shell/config.json`) can stop that first login from creating it. The verification above also runs the check that reads this setting (`keyring-at-login`, one `pam_exec` line of the login stack): its answer cannot refuse or accept the password.
- The greeter hands the same bytes to the engine and, afterwards, to the login: no trimming or normalisation on one side only.
- No password, hash or disk passphrase is ever read from the install config, the ISO or the record the installer leaves: the engine has no code path that does.

## What the UI can ask for

Seven operations, nothing else: `status`, `catalog` (languages, layouts, the variants of one layout, zones), `apply` (one of language, keyboard, time zone, computer name), `change_passphrase`, `create_account`, `set_password`, `finish`.

- Language, layout, variant and zone are checked against the system's own lists; the computer name is an RFC 1123 label. Each is written to its fixed place by a closed set of programs (`getent`, `userdbctl`, `localectl`, `timedatectl`, `hostnamectl`, `locale-gen`, `dracut`, `lsinitrd`, `cryptsetup`, `useradd`, `userdel`, `faillock`, and `systemctl`, to start the login render unit and to stop the engine's socket at `finish`), by absolute path, with argument lists only, a cleared environment and `LC_ALL=C`; never a shell.
- The zones catalogue carries each zone's offset from UTC in force when the list is built, summer time included, read from the transitions and footer of the zone's own file under `/usr/share/zoneinfo` (named by a zone that passed its rule, a regular file of at most 64 KiB, read only); a file that is not one, or that does not follow the TZif format, gives no offset, never an error. Each zone that `/usr/share/zoneinfo/zone.tab` lists also carries its `country` (ISO 3166, two capital letters); the wizard preselects the zone of the language's country (`WizardLists.preselectZone`, `COUNTRY_ZONES` for a country of several zones), never by network location.
- The user name matches `^[a-z_][a-z0-9_-]{0,31}$` and is not an existing, system or reserved name. The full name has no `:`, `,` or `=`, no control or bidi-control character, and at most 64 characters. The group (`wheel`; root stays locked), the shell and the uid are the engine's. No operation takes a path, a command, a group list or a shell.
- `apply` and `change_passphrase` are refused once the account exists: the account screen is the point of no return.

## The disk passphrase

Terms: **T** is the temporary disk key. A **managed volume** is a kept `/etc/crypttab` entry that `cryptsetup isLuks` says is LUKS (at most three). **T's file** for a volume is `/etc/cryptsetup-keys.d/<mapping name>.key`, the mapping name being the first `/etc/crypttab` field.

- What the installer leaves. It never asks for a disk passphrase, and no config, record or ISO carries one. It formats the root volume with T, 64 random bytes, and gives it one root-only (0400) file with the same bytes, `/etc/cryptsetup-keys.d/cryptroot.key`. The swap is a file inside that encrypted volume, so there is no second volume and no second key. The key field of those `/etc/crypttab` entries is `none`: systemd-cryptsetup finds the file by itself, and the kernel command line does not change. `/etc/dracut.conf.d/90-hyprnux-firstboot-key.conf` (an `install_items` line) puts that file in the boot images `/boot/initramfs-linux.img` and `/boot/initramfs-linux-lts.img`, so the first start opens the disk with no prompt. Nothing under `/boot/recovery` is read or written.
- When the screen is asked. On a new install it is always asked, and skipped only when `/etc/crypttab` keeps no entry or no volume opens with T (T was replaced, or T's file is gone). The engine asks the disk and believes no flag, marker or `first-boot.json` key.
- The test of a volume. T's file absent: the volume does not open, and no program runs for it. Present but not a regular file, or its metadata unreadable: the engine cannot tell. Present: `cryptsetup open --test-passphrase --type luks --key-file=<T's file> <device>`; exit 0 is "opens", exit 2 "does not open", any other exit code, a timeout or a process error "cannot tell". Only the path is in argv, and the engine never reads T's bytes. A volume whose `/etc/crypttab` entry names T's own file as its key keeps it as its only key: it is left alone.
- The test of the disk. It stops at the first volume that opens (the answer is "opens") and at the first process error ("cannot tell", nothing more is run, since a program that timed out may still hold its device). Otherwise it is "cannot tell" if any volume could not be told, else "does not open". No managed volume at all is "does not open". A missing `/etc/crypttab` needs no screen; one the engine cannot read or parse shows the screen, with no test. On the wire, `status` still says `disk` is `needed` or `not-needed`.
- What is kept. The engine keeps the first answer, "opens" or "does not open", in its own root-only state (`disk_probe`), never "cannot tell", which is tested again. It writes it under the state lock, only while the phase is `fresh` and nothing is kept yet; a failure to write is a journal note, never a `status` error. Two reasons: unlocking a LUKS2 volume takes seconds and `status` is asked often; and once the passphrase is set T's slot is gone, while a keyboard change removes the passphrase step from the recorded steps, so a test run again would say "does not open" and the second question would be lost. It is the engine's own measurement, not a marker that comes from outside. The state also keeps `disk_progress`, the last group of steps below that succeeded (passphrase proved, boot images clean, key removed); it is cleared when the step is recorded as applied.
- The step cannot be skipped. While the passphrase is pending (phase `fresh`, step not applied, a kept entry in `/etc/crypttab`, and the kept answer is not "does not open"; a disk never tested, or an unreadable `/etc/crypttab`, counts as pending), `create_account` is refused with `wrong-state`, after the phase check. That check reads the state and `/etc/crypttab` only and runs no program. The greeter has no way to keep T.
- Who the old key is. `change_passphrase` without `old` means the old key is T. With `old` it is the disk's current passphrase, the old key of every volume: the greeter sends it only after `wrong-passphrase` in a greeter that has not changed the disk yet (a failed first attempt, or a start after a power cut). After a change that ran, or may have, in the same session, a `wrong-passphrase` makes it ask for the passphrase chosen earlier again, with no `old`. Equal old and new is `invalid-value`, before any program runs.
- Checks before anything changes. A volume that opens by passphrase that neither the old key nor the new passphrase opens refuses the call (`wrong-passphrase`); a volume with no free keyslot for the new passphrase refuses it (`no-keyslot`); a volume that opens by a key file needs that file to open it. A volume that cannot be examined (not LUKS2, an unknown `/etc/crypttab` form) refuses the whole call. With no managed volume, the step is recorded as applied.
- The steps. Under the state lock, in this order. Each checks its own effect first, so any power cut is finished by the next call, and no step removes a key that is the last one opening a volume.
  1. Add the new passphrase as a keyslot on every volume that opens by passphrase and lacks it. A failure removes the slots this call added.
  2. Check that the new passphrase opens every such volume, and that a key file opens its volume. Record "passphrase proved".
  3. Delete `/etc/dracut.conf.d/90-hyprnux-firstboot-key.conf` (absent is fine; a directory in its place, or the directory that holds it, when the engine cannot trust it, is an error).
  4. Rebuild every managed boot image whose keyboard settings differ from `/etc/vconsole.conf`, or that lists a T file, the main image first. The settings are five lines of that file, `KEYMAP`, `XKBLAYOUT`, `XKBVARIANT`, `XKBMODEL` and `XKBOPTIONS`, a line absent from one being absent from the other. The passphrase is typed at boot on the keyboard the file inside the image describes. Each image is built beside the live one, checked and renamed over it, and the engine compares what an image contains with the file and does not trust what it did before. Nothing under `/boot/recovery` is read or written.
  5. Check with `lsinitrd` that no boot image lists a T file: the managed ones and every other `initramfs*.img` regular file at the top of `/boot` (never under `recovery/`). One that holds a T file cannot be rebuilt, since its kernel is unknown, and is an error. Record "images clean".
  6. Remove the old key's slot on every volume it still opens (a passphrase through standard input; T with `cryptsetup luksRemoveKey` and its file), proving the surviving key after each removal. Never before steps 2 and 5 succeeded. A volume with its own key file keeps it and only loses the old key.
  7. Check that the old key opens none of them (for T: its file exists and the test says "does not open"). Record "key removed".
  8. Delete the T files of the volumes this call handled (regular files only); `finish` deletes any other. Then record the step as applied.
- A failure at any step is an error and the step is not recorded: the screen stays, `create_account` stays refused, and a retry resumes. A cut after step 7 and before step 8 leaves T files whose slot is gone: the answer kept in `disk_probe` is still "opens", so the passphrase screen shows again, the next `change_passphrase` deletes the files, and `finish` deletes any file left (best effort, a failure is a journal note). When `old` is a passphrase, steps 3 and 8 do nothing if no T file or configuration exists, but steps 4 and 5 still run: a keyboard change after the passphrase asks for it again, and the same passphrase typed again finishes the new keymap.
- The keys reach `cryptsetup` through pipes (standard input and a `/proc/self/fd` path), never argv, the environment or a file; T alone goes by the path of its file, which `cryptsetup` reads itself. The journal gets program names and exit codes only, never a path's content, a device or a passphrase.
- The new passphrase has at least 8 characters, is typed twice and differs from the old one. The change can take several minutes, because every boot image is rebuilt.

## Interruption and resume

- Every step is recorded. After a power cut or a relaunch, the greeter asks `status`, skips the recorded steps and shows the first one not recorded.
- Order, so that no cut deadlocks the gate: the engine first records the intent (`pending-password(<user>)`, durably), then runs `useradd`. At the start of `set_password` it reconciles the account the state names. Absent, or only partly there (a cut inside `useradd`: no shadow entry, or locked and without the `wheel` group), it removes the part it named (only that name) and returns to `fresh`, so the wizard asks the account screen again. Whole (the only human account, named by the state, in `wheel`, locked hash), it carries on. Any other shape changes nothing and the boot-time check closes the gate. A half-made account is never completed, unlocked or reused. After a restart in `pending-password`, the wizard asks only for the password (the name is shown, read-only).
- Cut after the password is set and before `done`: the account has its password, so the gate is closed and the user simply signs in. The boot-time check records `done` itself (the only change it ever makes), and only when the state names the single account and that account is in `wheel` with its password set; it never opens the gate.
- A cut in the middle of the disk passphrase step is finished by the next `change_passphrase`, which replays the steps in order (see [The disk passphrase](#the-disk-passphrase)); every volume stays openable at every point.
- `finish` writes the state and the marker; either one alone already closes the gate.
- At no point can a wizard create a second account.

## Fallback

- The console assistant is the fallback, as root on tty1. It is a subcommand of the same binary (`hyprnux-firstboot console`) and runs the same state machine in-process, under the same lock, gate and marker; it does not use the socket.
- It asks the same questions in plain English, one line each, reads secrets with the echo off and ends with `finish`. It has no list of languages of its own: the engine's catalogue is the list, searched with `?`.
- When the greeter cannot start or the engine does not answer, the greeter exits 69 (two failed starts count the same). While armed, the launcher (`greeter-session` of `hyprnux-login`) exits 1 instead of starting a text login, and when greetd's start limit is reached its failure path starts the console assistant. The greeter account gets no way to start a root service. The console unit carries `ConditionPathExists=/run/hyprnux-firstboot/armed`, so after `finish` no failure path starts a root console on a configured machine. While armed, a drop-in makes the getty on tty1 skip itself, so the console has the screen to itself whatever order the failure path queues its jobs in. When the console ends well, the handover unit starts the login screen again.

## Residual risks

- A compromised greeter during the window can create the first account with a password of its choice. That is the power physical presence already gives, and only on an unconfigured machine; on a configured one the gate is closed.
- The password sits in greeter memory for the seconds between the account screen and the sign-in.
- A machine imaged for a fleet is claimed by the first person who sets its password.
- Until the assistant has finished the disk step, T sits in the boot images on the unencrypted boot partition, so anyone who holds the disk can read it. This is accepted. Removing T's slot is what ends it: a copy of an old boot image is then harmless. Adding then removing keys does not change the volume key, so someone who copied the disk header and T during that window could still open the disk; only a full re-encryption of the volumes cures that, and the assistant does not do one.

## Units

| Unit | When it runs |
|------|--------------|
| `hyprnux-firstboot-arm.service` | Every boot until the done marker exists: decides, then writes or removes `armed`. |
| `hyprnux-firstboot.socket` | At boot, when `armed` is there: listens for the greeter. |
| `hyprnux-firstboot.service` | On the first connection: serves the greeter until `finish`, then ends. |
| `hyprnux-firstboot-console.service` | When greetd fails while armed: the text assistant on tty1. |
| `hyprnux-firstboot-handover.service` | When the console ends well: starts the login screen again. |

The greeter exits 69 when it gives up. The launcher also accepts exit 75 as a relaunch request, at most five per boot. After the keyboard step the greeter hands the keyboard the engine took to the login's compositor with one `hyprctl eval` (`docs/hyprnux-login.md`, « Allowed commands ») and goes on to the next step, with no restart; it sends 75 only as the fallback, when the compositor does not run that keyboard after the eval (an answer other than `ok`, a read-back that differs, no answer within 4 s).

## Where the answers come from

The edition is chosen at install and never asked here. A question the install config already answered is skipped; one listed under `firstBoot.confirm` is shown filled in. The guided installer answers one: the language picked on its first screen, written as the config's `locale` with `firstBoot.confirm: [language]`, so the Language step shows it chosen. Both entries (a preinstalled image with no account, and an unattended install, see `docs/autoinstall.md` of the Hyprnux repository) end on the same machine: no human account, root locked, and an optional root-only record of what the install config answered, `/etc/hyprnux/first-boot.json`, with no secret. The record only fills in answers: it never opens the gate, and the engine reads it only if it is a regular file owned by root that the group and others cannot write.

The ISO-patch tool refuses a password, a hash or a disk passphrase in the config, so a password never travels in the ISO. The installer creates no account, and the engine has no path that honours one the installer left: the only account the gate tolerates is the one its own state names. Auto-login is never enabled by the wizard.

## Contracts to keep in step

- `greeter.json`: an optional `firstBoot` object holding the one key `socket`, present only when armed. The config parser and its tests change together (`hyprnux-login/tests/test_render_config.sh` and `hyprnux-login/tests/tst_greeter_config.qml`); the contract fixture is that of a machine that is not armed.
- Greeter allowed actions: a local socket to the engine and no process spawned; the strace guard checks `connect`.
- The done marker keeps its name, `/etc/hyprnux/.first-boot-done`.
- The rule for the account's full name exists in four places that change together: `hyprnux-firstboot/src/validate.rs`, `iso/archiso/full/airootfs/usr/local/lib/hyprnux-install/lib/record.sh`, `scripts/hyprnux-iso-patch` and the greeter's `hyprnux-login/modules/greeter/wizard/WizardProtocol.mjs`.

## VM bench

The VM cases never run on a developer's machine without the usual guards. They drive a headless guest and live in `tests/vm/firstboot/` (see `tests/vm/firstboot/README.md` of the Hyprnux repository): an armed boot, the console dialogue, a done boot, the console when the greeter gives up, socket peers, the full flow, a power-cut sweep and an altered state file. The container tests of the package run the engine against real PAM and real LUKS devices; the protocol, state and resume cases are unit tests in the package.

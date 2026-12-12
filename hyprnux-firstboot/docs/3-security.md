---
title: First start security
audience: contributor
---

# First start security

The assistant runs before any account exists, so it is built to trust nothing it is told.

## Two parts

- The **engine** is a root service. It validates every value, writes the system settings and creates the account.
- The **greeter** is the login screen in wizard mode. It is unprivileged and only asks the engine. The engine re-validates every field the greeter sends.

## When a wizard can exist

Root decides, at boot, whether the machine is armed. All of these must hold:

1. The system is not the live ISO.
2. The done marker `/etc/hyprnux/.first-boot-done` is absent.
3. There is no human account, or exactly one that is waiting for its password: the one the engine's own state names, when that state says the password is still to come, and whose password is locked (it starts with `!` or `*`) or has no entry in `/etc/shadow` yet. An empty password field closes the gate.
4. The engine's state file `/var/lib/hyprnux-firstboot/state.json` is absent or readable and coherent.

Any error or doubt means not armed. Root checks all four conditions once, at boot, before it creates the flag file `/run/hyprnux-firstboot/armed`; before every request, `status` included, the engine checks only that the flag is a regular file, not a link, and that the stored state is not `done` (in between, only root can change conditions 1 and 3); a request that arrives with the flag missing or the state `done` gets `already-configured` and changes nothing.

## The channel

One unix socket, `/run/hyprnux-firstboot/wizard.sock`, owned by root, group `hyprnux-greeter`, mode 0660, in a root-owned directory. The engine checks the peer's user id at every connection, serves one client at a time and drops one idle for 60 seconds. The protocol is one JSON object per line from a closed set of operations; the format is in `wire-protocol.md` beside this page.

## What it may write

Only these, each through a fixed system program, by absolute path, with an argument list, a cleared environment and no shell:

| Setting | Program |
|---------|---------|
| Language | `localectl`, `locale-gen` |
| Keyboard | `localectl` (the layout, then its console keymap); `systemctl start` of `hyprnux-login-render.service`, which renders the login screen again |
| Time zone | `timedatectl` |
| Computer name | `hostnamectl` |
| First account | `useradd`, `userdel` (only for the account it made), `faillock` (that user only) |
| Disk passphrase | `cryptsetup`, `dracut` |
| Finish | `systemctl stop` of the engine's own socket, `hyprnux-firstboot.socket` |

Besides the programs, the engine itself publishes `/etc/locale.gen`, read bounded and written whole in its root-owned directory, only when the locale must be enabled, and renames a new initramfs image, built by `dracut` beside the live one in `/boot` and checked with `lsinitrd`, over the live one. It also deletes the temporary disk key's files and the boot-image configuration that lists them (listed below). Its own state file, flag and done marker are listed below.

Three more programs only read and write nothing: `getent` and `userdbctl` list the accounts, and `lsinitrd` reads the boot images to check that none still holds the temporary disk key.

`dracut` and `lsinitrd` come from an optional dependency of the package, which every system the ISO installs has. When either is missing, the disk passphrase step and `sync-initramfs` refuse with the fault `no-dracut` before they change anything: no key is added, no file is read or removed and no program runs.

No operation takes a path, a command, a group list or a shell. The account is a member of `wheel`; root stays locked.

## The initramfs after the first boot

`hyprnux-firstboot sync-initramfs` is run as root by `hyprnux-initramfs.service` (started by a path unit on `/etc/vconsole.conf`, or at boot when an update was left unfinished) and by a pacman hook of this package (`91-hyprnux-initramfs.hook`, after Arch's own). It takes no argument and no input. Before it looks at anything else it checks that the done marker is a regular file owned by root and that the arming flag is absent in any form; otherwise it makes no file, writes no line and runs no program, which is what makes the hook safe in `pacstrap`, `arch-chroot`, on the live ISO and on a machine whose wizard has not finished.

Then it takes an exclusive lock on the file `lock` of `/run/hyprnux-initramfs` (the directory is root's, mode 0700, made by the command; one that has another owner, a group or other permission bit or is a link is refused, not repaired and not followed; the file is made with mode 0600), writes `/var/lib/hyprnux-firstboot/initramfs-stale`, makes every image carry the console file (the same code and programs as the disk step: `dracut`, `lsinitrd`), compares them again, redoes the work once if the file moved meanwhile, and removes the marker. The marker stays when a run fails or is cut. Its lines hold a fixed text and never a keymap, a path, a key name or the output of a program.

Three other root steps write the same marker, with the same checks on `/var/lib/hyprnux-firstboot` (root's, mode 0700, made when missing; one with another owner, a group or other permission bit or a link is refused, not repaired and not followed) and the same write (a temporary file renamed over it): the end of the setup (`finish`), the arming step when it records a finished account, and the arming step when it writes a missing done marker again. Each does it only when it is about to write the done marker, under the lock of the state rather than the lock above, and before the done marker, so a cut can leave the mark without the done marker, which keeps this command inert, but never the done marker without the mark. A mark that cannot be written is reported without a path and stops nothing.

Arch's own hook is left as it is and runs first, so a rebuild by Arch is brought back to the console file by this one. The lock keeps this command's runs apart from one another; it does not stop Arch's `dracut`.

## The resume offset

`hyprnux-firstboot sync-resume-offset` is run as root by `hyprnux-resume-offset.service` at every boot, on a machine that was started to resume from its swap file on btrfs and that has rEFInd's configuration where the installer writes it; on any other it does nothing. It is not part of the wizard and takes no request, no path and no value from anyone. The one program it runs is `btrfs inspect-internal map-swapfile -r /swap/swapfile`, by absolute path, with an argument list, a cleared environment, a time limit and no shell, and its answer is used only if it is one to sixteen digits, the first not `0`: a leading `0` would be read by the kernel as octal or hexadecimal, so it is refused with everything else. Neither a line of a configuration file nor the output of a program is ever put in an error or in the journal.

It writes only these: rEFInd's `refind.conf` in `EFI/refind/` of `/boot` (a whole disk) or of `/efi` (the machine's own ESP), on a whole disk the copy `EFI/BOOT/refind.conf` too, and the files beside each named `refind.conf.hyprnux-prev` and `refind.conf.hyprnux-new`. Nothing else is written, and nothing is ever written to the kernel. Only these files are read: a file that an `include` line of rEFInd names is never followed, opened or written. A file is refused unless it is a regular file, never a link. Only the digits of the `resume_offset=` word in the options of the two entries titled exactly `Hyprnux` and `Hyprnux (fallback kernel)` can change, and only when the entry asks to resume; every other byte, entry and file is left as it is, and a word is never added. A configuration with a line that opens an entry without a `{`, or a line that starts with `}` and holds more, is refused whole: rEFInd may read it otherwise than the engine does.

Each file is left whole, old or new. Every file is read and checked before anything is written; every file that changes is then staged, its old content as `refind.conf.hyprnux-prev` and its new content as `refind.conf.hyprnux-new`, both flushed; only then is one renamed over its file, and the file and its folder flushed. A failure while staging removes the new files and changes nothing; a failure or a cut between the renames leaves each file as the old one or the new one. A cut in the middle of a rename on FAT is not covered by "old or new": the directory entry may be torn, and `refind.conf.hyprnux-prev` then holds the old content.

The unit's sandbox leaves the system read-only except `/boot/EFI/refind`, `/boot/EFI/BOOT` and `/efi/EFI/refind`, and `/sys` and `/proc/sys` are read-only too (`ProtectKernelTunables=yes`). Its capability set is `CAP_SYS_ADMIN` alone, which the tree search of `btrfs inspect-internal map-swapfile` needs, and it may not make a namespace, set a real-time policy or make a file set-user-id.

The one hazard is an image written at an offset that the entry which will resume it does not carry. So the engine never tells the kernel the new offset. A kernel started through an entry of the user's own, a copy of an entry of the installer, a leftover folder of rEFInd or a copy of the fallback path keeps the offset it started with, which may no longer be the file's: hibernation is then refused (systemd reports it as not available, and the kernel finds no swap area at that offset and writes nothing), and it comes back after the next boot through one of the two entries that were rewritten. No entry of the user's is ever edited.

## Why it is safe before an account exists

- The gate: a second wizard, a restarted greeter, a replayed request and a late client all fail at the gate once the machine is configured.
- One account only: a machine that already has one never gets a second from the assistant.
- Every system setting is applied before the account exists; creating the account is the last of them, and only setting the password and `finish` follow.
- The password is sent once, held in a zeroizing buffer, and never reaches a command line, the environment, a file, the journal or a core dump. Requests are not logged; the journal gets operation names, result codes, file paths and the system's own error messages, never a value from a request.
- The password is set through PAM by the `hyprnux-firstboot-passwd` service (`pam_pwquality` then `pam_unix`) and then verified against the real login service. A failed verification removes the account it made.

## The temporary disk key

The installer never asks for a disk passphrase and the install config never holds one. It formats the root volume with a random key, kept in a root-only file, and a boot-image configuration puts that file inside every boot image, so the first start opens the disk with no prompt. The swap is a file inside that encrypted volume, so there is no second volume and no second key. The assistant replaces that key by the passphrase the user chooses.

- The passphrase screen is always shown on a new install, and `create_account` is refused with `wrong-state` until it is done. The engine skips it only when the machine has no encrypted disk, or no volume opens with the installer's temporary key (the key was already replaced, or its file is gone). It decides this itself on the disk, with the real `cryptsetup open --test-passphrase` on the key's file, which it does not run when that file is absent; no flag and no marker decides, and the key's bytes never reach a command line.
- The steps, in this order. Each one checks its own effect first, so a power cut is finished by the next call: add the passphrase on the root volume; check that it opens it; remove the temporary key from the boot-image configuration; rebuild the boot images that lack the chosen keyboard layout or still hold the key; check that no image still holds the key; remove the key's slot; check that the key no longer opens the volume; delete the key's file.
- The key's slot is never removed before the new passphrase opens every volume and no boot image holds the key, so a failure at any point leaves the disk openable.
- Any failed step is an error: the assistant does not finish, and a retry resumes.
- The machine is not kept awake during these steps, and need not be. Each boot image is replaced in one move, so a sleep or a power cut leaves a whole old image or a whole new one, never half of one. The chosen passphrase is proven on the disk before the temporary key's slot is removed. A step cut short is replayed by the next call, each step checking its own effect first on the disk, the key files and the boot images. A machine that hibernates is also kept from losing the way back: a new boot image without the `resume` module is refused and the old one stays.

## State left behind

| Item | Meaning |
|------|---------|
| `/etc/hyprnux/.first-boot-done` | The done marker. It closes the gate for good. |
| `/var/lib/hyprnux-firstboot/state.json` | The engine's state: `fresh`, `pending-password`, `account-ready` or `done`. Root only. |
| `disk_probe` in the state | The result of the engine's first test of the temporary key: it opened the disk, or it did not. A test that could not tell is not kept; it is run again. It keeps the passphrase asked again after a keyboard change, when the key is already gone and a new test would say it does not open. |
| `disk_progress` in the state | The last group of disk steps that succeeded: the passphrase proved, the boot images clean, the temporary key removed. Cleared when the passphrase step is recorded as done. |
| `/etc/cryptsetup-keys.d/<volume>.key` | The temporary disk key, one root-only file per encrypted volume (the installer leaves one, for the root), left by the installer. The assistant deletes the ones of the volumes it handled as its last disk step. A cut after the key's slot is removed and before the deletion leaves files that open nothing; `finish` deletes any that remain. |
| `/etc/dracut.conf.d/90-hyprnux-firstboot-key.conf` | Puts the key file in every boot image. Left by the installer; the assistant deletes it before it rebuilds the images. |
| `/run/hyprnux-firstboot/armed` | Present only while armed; removed at the end. |
| `refind.conf.hyprnux-prev` | The content of rEFInd's configuration before the latest change of the resume offset, beside the file (and beside the copy under `EFI/BOOT` of a whole disk). It stays. |
| `refind.conf.hyprnux-new` | The next content of the file, staged. It may stay after a cut between the staging and the rename; the next run writes over it. |

Either the marker or a `done` state closes the gate. Re-arming is a manual root recovery step: removing the marker and the state is not enough on a machine that has its account, which has to go too.

## Known limits

Whoever sits at the screen of a machine with no account can create the first one. The password stays in the greeter's memory for the few seconds between the last screen and the login. A machine imaged for several computers is claimed by the first person who sets its password.

Until the assistant has finished the disk step, the temporary key sits in the boot images on the unencrypted boot partition, so anyone who holds the disk can read it. This is accepted. Removing the key's slot ends it: a copy of an old boot image is then harmless. Adding then removing keys does not change the volume key. Someone who copied the disk header and the temporary key during that window could still open the disk; only a full re-encryption of the volumes cures that, and the assistant does not do one.

A power cut in the middle of the passphrase step, followed by a different passphrase typed on the next try, leaves the first passphrase valid in a keyslot of its own next to the new one. Both are the same person's, typed at this screen, so nothing is gained by anyone else, and the volume is no less safe than with one slot. The temporary key is removed all the same.

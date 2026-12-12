---
title: First start behaviour
audience: user
---

# First start behaviour

## The flow

1. At boot, the system decides whether the assistant may appear. If not, you get the normal login screen.
2. The login screen shows the steps in order. Each is applied when you press **Next**, except the account, which is made at **Finish**, so a restart in the middle resumes at the first step not yet done.
3. On the last screen (the computer name's, or the account's when the computer name needs no screen), **Finish** sets the computer name, creates the account, sets its password and checks it.
4. When that works, the setup closes and you are signed in to the new account with the user name and password you typed. No login screen is shown, except at the end of the console assistant (see below).

## When something fails

| Situation | What happens |
|-----------|--------------|
| A value is refused | The step stays and shows the message for the rule. |
| The user name is taken | "This name is already used." Choose another. |
| The password is refused | "This password was refused." Choose a stronger one. |
| The new account cannot be checked | "The account could not be checked and was removed. Please start again." The account is removed and the account screen asks again. If the removal itself fails, the account stays with that password and the next start shows the normal login screen. |
| The power is cut while the account is made | On restart nothing is removed yet: the password screen alone is shown, as in the next line. The first password you send removes the half-made account, and the account screen asks again. It is never completed or reused. |
| The power is cut after the account exists, before the password | On restart only the password is asked; the user name is shown and cannot be changed ("Only the password is left to set."). If the account was made only in part, it is removed when the password is sent and the account screen asks again. |
| The power is cut after the password is set | The machine is configured: sign in as usual. |
| The disk passphrase change is interrupted | "The setup was interrupted. Retry sends the same passphrase again." Your passphrase opens the disk as soon as it is added, and the temporary key opens it until that key is removed; press **Try again**. |
| The power is cut during the disk passphrase change | On restart the assistant resumes at the passphrase step. Type the passphrase again: each step checks what is already done and finishes the rest. If it does not open the disk, a **Current passphrase** field asks for the one the disk has now. |
| A step of the disk passphrase change fails (for instance a boot image still holds the temporary key) | An error is shown and the assistant does not finish: the account cannot be created before the change ends well. **Try again** resumes. |
| The setup service does not answer | "The setup assistant is not answering. Switching to the console…" A text assistant on the first console (tty1) asks the same questions, one line each. |

## The console assistant

It runs as root on tty1 and uses the same rules. Type `?` to list the choices and `?text` to search them. Passwords are typed with the echo off. A current disk passphrase that the disk refuses is asked again, with the same limit as any other refused answer: five refusals in a row end the console. At the end it says "Setup complete. Press Enter to continue to the login screen." and the login screen starts again.

## The initramfs after the first boot

The disk passphrase is typed at boot on the keyboard the boot image describes. When the console keyboard changes later (the keyboard page of Settings, or `localectl`), the images follow: `hyprnux-initramfs.path` starts `hyprnux-initramfs.service` when `/etc/vconsole.conf` changes, and a pacman hook runs the same command after every update that rebuilds an image, so a kernel update does not bring the old keyboard back. Both do nothing while the first boot is not over, that is while the file `/etc/hyprnux/.first-boot-done` is missing; if it could not be written when the setup ended, the next boot writes it and says so in the journal of `hyprnux-firstboot-arm.service` (`marker-restored`, or `marker-not-restored` with the reason), and marks the images for an update that `hyprnux-initramfs-resume.service` starts later in that boot (`initramfs-marked`, or `initramfs-not-marked` with the reason), so a keyboard changed while the file was missing reaches the disk passphrase prompt from the following start. The end of the setup marks the images the same way just before it writes the file (`initramfs-marked` in the same journal when the arming step records a finished account), because a keyboard chosen in the assistant after a skipped disk step is in no image yet. The update runs only at the next start, after the passphrase prompt: in that case the first restart after the setup still asks for the disk passphrase on the keyboard of the installation, and the following starts on the chosen one. The installer turns the path unit and the boot unit on (`hyprnux-initramfs.path`, `hyprnux-initramfs-resume.service`), as it does for the other units of the first-boot assistant; a machine installed before these units existed has them off, and only the pacman hook keeps its images in step.

The service waits for `/boot` when it is a mount of its own and fails, rather than writing the images under a mount that did not come up (`RequiresMountsFor=/boot`). The start limit of the service is explicit, 30 starts in 60 s (`StartLimitIntervalSec=60`, `StartLimitBurst=30`), and never off: systemd's default, 5 starts in 10 s, fails the path unit as well as the service, and the path unit then stops watching the console file. A change that lands while a run is on starts nothing and the run's last look at the file sees it; one that lands between that last look and the end of the process (a few milliseconds) is not seen. Only a loop that starts the service more than 30 times in a minute reaches the limit: the service and the path unit are then `failed` (`unit-start-limit-hit`), a save of the keyboard starts nothing, and the images, so the disk passphrase prompt, can keep the old keyboard until the next save after the path unit watches again, or until the next pacman transaction that rebuilds an image. The path unit watches again after `systemctl reset-failed hyprnux-initramfs.path hyprnux-initramfs.service && systemctl start hyprnux-initramfs.path`, or after a restart (the `failed` state does not survive it; a restart alone does not rebuild the images after such a burst, because no run began).

An update writes the file `/var/lib/hyprnux-firstboot/initramfs-stale` before it builds anything and removes it only once the images are checked. A run that fails or is cut (power, shutdown, a timeout) leaves the file, and the update is taken up again:

- at the next start, by `hyprnux-initramfs-resume.service`. It runs only when that file is there, starts `hyprnux-initramfs.service` and returns at once, without waiting for it. A normal start has no such file, and the unit is skipped;
- before that, by the next change of the console file or the next pacman transaction that rebuilds an image. Any run that ends well after the first boot removes the file.

To see how the last update went:

- `systemctl show hyprnux-initramfs.service -p ActiveState,Result` reads it without root. A run that failed leaves the service `failed`.
- `journalctl -t hyprnux-initramfs` has one line per run that did something: `rebuilt: the initramfs images carry the console keyboard`, or `failed:` and the reason. A run that found the images current, or that ran before the first boot was over, writes no line.
- The success of `hyprnux-initramfs-resume.service` only says that it started the update. The outcome is in `hyprnux-initramfs.service`. `systemctl show hyprnux-initramfs-resume.service -p ConditionResult` says `yes` when it ran at this start.
- While `/var/lib/hyprnux-firstboot/initramfs-stale` is there, an update has not ended. The folder is root's (mode 0700).

## The resume offset

A machine that hibernates writes its memory to a swap file on btrfs, `/swap/swapfile`, and finds it again at the next start through two words of the kernel command line that the boot menu carries: `resume=` (the device) and `resume_offset=` (where the file starts on it). The installer writes the offset once. It stops being true the day the file is made again or moved while it is not in use: the menu entries then lead nowhere, hibernation is reported as not available, and an image that was saved would not be found at the next start.

`hyprnux-resume-offset.service` brings the entries back in step at every boot. It starts after `swap.target` and `local-fs.target`, and it is skipped when the kernel command line has no `resume_offset` word, the file is absent, or rEFInd's configuration is in neither of the two places below (a machine started by another boot loader). Only `multi-user.target` waits for it, for at most `TimeoutStartSec` (60 seconds); a run that fails does not stop the boot, and says one line in the journal. The command it runs does nothing more unless the kernel was started to resume (a `resume=` word with a value), `/swap/swapfile` is listed in `/proc/swaps`, and the kernel's resume device (`/sys/power/resume`) is the block device that holds the file, which is the device of the mount that holds `/swap` in `/proc/self/mountinfo`. A machine without hibernation, whose file is not in use, that resumes from another device or from none (`0:0`), or whose devices cannot be read is left alone, with one line in the journal unless it was not started to resume, and the unit succeeds.

The command asks btrfs where the file starts (`btrfs inspect-internal map-swapfile -r /swap/swapfile`) and accepts an answer of one to sixteen digits, the first not `0`, with at most one final newline, and nothing else. It then gives that number to the one `resume_offset=` word in the options of the menu entries titled exactly `Hyprnux` and `Hyprnux (fallback kernel)` in rEFInd's `refind.conf`, which it finds where the installer writes it: `/boot/EFI/refind/refind.conf` on a whole disk, `/efi/EFI/refind/refind.conf` on the machine's own ESP. Exactly one of the two must exist. On a whole disk the copy of rEFInd's folder under the firmware's fallback path (`/boot/EFI/BOOT/refind.conf`) is brought to the same number when it holds a `Hyprnux` entry. Only these files are read: a file that an `include` line names is not followed. Every other byte stays as it is, and an entry of the user's own is never touched, whatever its title looks like. An entry of the two that does not ask to resume (`noresume`, or no `resume=`) is left as it is, and so is one that asks to resume and has no `resume_offset=` word: the word is never added, and the journal says which entry was left.

A file that already carries the number is not written. Every file that does not is staged first: its old content is written beside it as `refind.conf.hyprnux-prev` and its new content as `refind.conf.hyprnux-new`, both flushed. Only then is the first renamed over its file, and the file and then the folder flushed again (the boot partition is FAT), then the next. The journal says `writing <path>[, <path>]` just before the first rename and `written <path>[, <path>]` just after the last. A failure while staging removes the new files and leaves every file as it was. A cut or a failure between the renames leaves each file whole, the old one or the new one; the mode of the file is kept. A cut in the middle of a rename on FAT is not covered by that: the directory entry may be torn, and `refind.conf.hyprnux-prev` then holds the old content.

The command never writes to the kernel (`/sys/power/resume_offset`). The kernel that is running keeps the offset of the entry it started through, and that entry may be a copy of an installer entry that a user kept, a leftover folder of rEFInd or the firmware's fallback copy under another title, carrying the old number: an offset told to it would let it write an image that such an entry could not find. So in the session where the entries were rewritten hibernation is refused: systemd reports it as not available (`CanHibernate` answers `na`, and `systemctl hibernate` fails with "Specified resume device is missing or is not an active swap device"), and a hibernation forced past that is refused by the kernel, which finds no swap area at the offset it holds (`Cannot find swap device, try swapon -a`) and writes nothing. After the next boot through an entry titled `Hyprnux` or `Hyprnux (fallback kernel)` it works again; the journal says so in its last line, `rewritten: ... hibernation comes back after the next boot through a Hyprnux entry`.

The run is refused and no file is changed when btrfs fails or answers anything but a plain number, when there is no `Hyprnux` entry, when an entry that asks to resume has two `resume_offset=` words or a value that is not a plain number, when a block is not the one the installer writes, when a line opens an entry without a `{` or starts with `}` and holds more, or when rEFInd's configuration is found in both places, or in neither (the unit is skipped then: only a run by hand gets that far). The unit is then `failed` with one line in the journal (`journalctl -t hyprnux-resume-offset`), and the next boot tries again; there is no restart and no timer. The installer turns the unit on with the others of the first-boot assistant; a machine installed before the unit existed has it off and keeps the offset it was installed with.

Going back to a state older than the package removes the unit, and the machine is as it was before it: a file that was moved is then reported as not available for hibernation, which is a clean refusal and no danger. That the offset was found wrong only at this point, after the initramfs had already tried to resume, is the normal case and harmless: the offset changes only while the file is not in use as swap, so no image can be waiting for it. A rollback to a state from before the file was moved, with an image waiting, and `fstab` turning the file back on, is a risk that exists without this unit; the unit neither adds to it nor removes it.

## Where to look

The services log to the system journal. The arming step, the engine and the console are the units `hyprnux-firstboot-arm.service`, `hyprnux-firstboot.service` and `hyprnux-firstboot-console.service`; read them with `journalctl -u <unit>`. The update of the boot images is `hyprnux-initramfs.service`, read with `journalctl -t hyprnux-initramfs` (see [The initramfs after the first boot](#the-initramfs-after-the-first-boot)). The journal holds operation names, result codes, file paths and the system's own error messages, never what you typed.

The disk passphrase says each of its eight steps when the step begins, before it acts, so a power cut can be placed in the middle of any of them. The lines are fixed, and a test looks for them to the letter:

```
disk step 1/8 add-passphrase started
disk step 2/8 prove-passphrase started
disk step 3/8 remove-boot-key-config started
disk step 4/8 rebuild-images started
disk step 5/8 check-images started
disk step 6/8 remove-old-keys started
disk step 7/8 check-removal started
disk step 8/8 delete-key-files started
```

A machine with the one encrypted volume the installer leaves gets exactly these eight lines, in this order. Steps 6 and 7 come again for each key removed (a second volume, or an old passphrase given beside the temporary key). A step the call never reaches says nothing, and neither does a call that finds no encrypted volume. A line holds no passphrase, key, path, volume name or user input.

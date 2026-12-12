---
title: Login behaviour
audience: user
---

# Login behaviour

## Signing in

1. The login screen shows the accounts. The last account that signed in is preselected, unless **Preselect the last account** is off. Choose another, or choose **Other…** and type a name.
2. Type the password. The field takes it as soon as you type, even while the system is still answering. Press Enter or choose **Log in**.
3. The screen shows **Signing in…** while the password is checked, then **Opening session…**.
4. The session opens and the login screen closes.

A password is asked. For an account the administrator chose (`auth.faceUsers`, `auth.fingerUsers`, `auth.keyUsers` in [Configuration](3-configuration.md#keys)), the screen first looks for the face, then waits for a finger (see [Signing in with a finger](#signing-in-with-a-finger)), then asks for the security key's PIN and a touch. When none matches, the password is asked; it always works. After five faces not recognised within 15 minutes, the face rests until you sign in another way (password, finger or key), even across a restart: the screen says **Too many face tries. Use your password.** and goes on to the next way in; signing in clears the count, and the finger keeps its own. After a face, a finger or a key, the login keyring stays locked until a password is typed. An account with no password cannot sign in with a password.

If the login service does not answer within ten seconds, the screen shows **The login service is not answering. Switching to text login…** and a text login replaces it.

### Signing in with a finger

This is an option of each account, off by default. The administrator turns it on in `login.json`, key `auth.fingerUsers` (see [Configuration](3-configuration.md)). The **Login** page of Settings does not show it yet.

- Choose the account in the row. The card says **Place your finger**, with a **Password** button in place of the field.
- Touch the reader. A recognised finger signs you in.
- Choose **Password**, or start typing, to use the password instead.
- A finger that is not recognised shows **Fingerprint not recognised** and the password field.
- An account typed with **Other…** is always asked for its password.
- After five fingers not recognised (within 15 minutes, with no sign-in between), the finger rests until you sign in another way (password, face or key), even across a restart: the screen says **Too many fingerprint tries. Use your password.** and shows the password field, which still works. Signing in clears the count.
- A finger that is not recognised never counts toward locking the account, nor does a password question left unanswered (the screen listening for the finger again, **Escape**, another account). Only wrong passwords lock the account, and a locked account cannot use its finger either.
- A finger types no password, so the keyring stays closed: the first app that needs it asks for its password (see [The keyring](#the-keyring)).

Fingers are enrolled in Settings › Security › Fingerprints. Without a reader, or without an enrolled finger, the password is asked at once.

### Legal notice

When the administrator turned on **Show a legal notice**, it shows first. Nothing can be typed until you choose **I agree**. The notice comes back at every start of the login screen.

### Several desktops

With **Choose the session at login** on and another desktop installed, a **Session: …** button lists the desktops. The screen offers Hyprnux when nothing else is chosen. The choice made for an account is remembered for it.

## Failed attempts

A wrong password shows **Wrong password**, shakes the field and lets you try again. When the account list is hidden (always on Enterprise), the message reads **Wrong name or password**, so a mistyped name is not told apart from a mistyped password.

Other refusals:

| Message | Meaning |
|---------|---------|
| Your password has expired. An administrator can set a new one in Settings › Users. If you are the only administrator, start from the installation image. | The password must be changed. The login screen cannot change it: another administrator sets a new one in Settings › Users, or the only administrator follows [Forgotten password](../../../../docs/recovery.md) from the installation image. |
| This account has expired. | The account's end date has passed. |
| This account can't log in here. | The system refuses this account on the login screen, for example `root`. |
| Login failed | Any other failure. |
| Could not open this session. | The chosen desktop did not start. |

After too many wrong passwords the account is locked for a while. The login screen then says so in its own words, with the time left: "Too many tries: this account is locked. Try again in 10 minutes." When the lock has no end, it says "Too many tries: this account is locked. An administrator can unlock it." The count and the delay come from the system's `faillock` settings: Hyprnux sets none. Failed attempts are kept in `/run`, so a restart clears them.

## After a successful login

The session starts as the account that signed in. With **Preselect the last account** on, the login screen remembers the account, and the desktop for it when several are offered, for the next time. No part of the login screen stays running in your session.

If the session ends within about ten seconds of starting, the next login screen says so: **{name}'s session ended right after it started.**

### Automatic login

With **Automatic login** on, one account is signed in at boot without a password. It is only possible when the disk asks for a password at startup. The login screen is skipped once per start. It never applies on Enterprise. Each of these stops it: no account chosen, a locked or expired account, an account with no password, a password that must be changed, or a disk that does not ask for a typed secret.

The page shows the reason under **Right now**. Signing in by typing your password unlocks the keyring, which opens with that same password: no window appears, unless the account turned that off (see [The keyring](#the-keyring)). Automatic login types no password, so it does not unlock the keyring: an app that needs it opens a window, the first time to choose its password, then after each startup to enter it, unless it is empty.

### The keyring

The keyring keeps the passwords your apps save. By default, signing in by typing your password opens it with that same password, so no app asks for it. Signing in with a finger types no password, so it does not open the keyring.

To keep it closed, turn off **Open the keyring when I sign in** in Settings › Security › Passwords › Keyring. The Passwords page is in the sidebar only while **Advanced settings** is on; with it off, searching for "keyring" finds the switch. The choice applies at your next sign-in, and it is yours alone: each account has its own. With it off, the keyring stays closed and the first app that needs it opens a window, the first time to choose a password, then after each startup to enter it. Changing your password while you have no keyring yet creates one, protected by the new password, even with the switch off: the window then asks for that password instead of a new one (see [User accounts](../../../../docs/user-accounts.md)).

Turning it back on opens the keyring at the next sign-in only if the keyring's password is the same as your account password.

Where the choice is kept, and what is ignored:

- The choice is the key `keyring.openAtLogin` of `~/.config/hyprnux-shell/config.json`. Only `false` keeps the keyring closed. When that file says nothing, the computer's `/etc/hyprnux-shell/config.json` is read the same way. That file is the administrator's default for accounts that have not chosen, not a rule: your own choice wins.
- The sign-in reads `~/.config`. If your session moves the configuration folder (`XDG_CONFIG_HOME`), Settings writes the choice there and the sign-in does not find it: the keyring stays open even though Settings shows the switch off.
- A file that is not a single JSON object, is larger than 1 MiB, belongs to someone else, is not a regular file or is a link that leaves your home folder is ignored, as if the choice was not made: the keyring stays open.
- Only an account whose login name has the shape Settings gives new accounts (lowercase letters, digits, `_` and `-`, starting with a letter or `_`, at most 32 characters) and whose user ID is from 1000 to 61183 can keep the keyring closed. For any other account the keyring stays open, even though Settings may show the switch off.
- A home folder that is not available yet when you sign in (an encrypted home, for example) cannot be read: the keyring stays open, unless the administrator's default says closed.
- A sign-in that kept the keyring closed writes one line in the system journal, `journalctl -o cat -t keyring-at-login`. It never changes whether the password is accepted.

## When the session locks

Locking the screen shows the lock screen of the desktop, not the login screen. It looks like the login screen's **Big clock** style, with the same account picture and name, field and Caps Lock line, but without the sleep, restart and shut down buttons. It asks for the account password. A fingerprint works there only when the system's login rules are set up for it. The login screen is shown again only after you sign out, or after a restart.

## Passwords and editions

The sign-in rule is the same on every edition: a correct, non-empty password (or a recognised face, finger or security key, for an account that has that option), and an account that is not expired and not held after too many wrong passwords. Locking an account's password (`passwd -l`, `usermod -L`) stops the password only: a face, a finger or a key still signs it in. To keep the account out, lock its password and take it out of the `auth.*Users` lists, or expire it (`usermod -e 1`); a session already open keeps running and its lock screen still opens (end it with `loginctl terminate-user`).

The rule for setting a password differs:

| Edition | When a password is set |
|---------|-----------------------|
| Community | Settings asks for at least 8 characters. The system keeps Arch's own rules elsewhere. |
| Pro | The same in Settings. The optional `hyprnux-pambase` package adds no empty passwords and 8 characters minimum for every password set on the system. |
| Enterprise | As Pro. With `hyprnux-pambase`, the rule also applies to `root`. |

See [Editions](../../../../docs/editions.md).

## If you forgot the password

The login screen cannot reset it. See [Recovering a forgotten password](../../../../docs/recovery.md).

## What it does not do yet

The login screen has no second factor (a key asked on top of the password) and no directory sign-in. A face, a fingerprint or a key takes the place of the password; none is ever asked in addition to it.

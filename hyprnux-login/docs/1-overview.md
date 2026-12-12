---
title: Login overview
audience: user
---

# Login overview

The login screen is the first thing Hyprnux shows after the computer starts, and again after you sign out. Before it appears, nobody is signed in: it shows a picture or a color, a clock and a place to type your password.

The boot splash stays on screen until the login screen starts. The login screen then fades in (at once with reduced motion), and after a successful login it fades to the boot logo's dark blue in 200 ms (at once with reduced motion) before the session starts.

## What you see

- A clock and, by default, the date.
- A row of round pictures, one for each person with an account, and **Other…** to type a name that is not in the row. Without a picture, an account shows its initials.
- A password field.
- A keyboard layout button, when more than one layout is set up. It reads **Keyboard layout:** followed by the current layout.
- Three buttons: **Sleep**, **Restart** and **Shut down**.
- A **Caps Lock is on** warning while Caps Lock is on.
- A message of the administrator and the computer name, only when the administrator turned them on.

## What you can do

- Choose an account, type its password and press Enter, or choose **Log in**.
- Sign in with a fingerprint, for an account the administrator turned this on for. It is off by default. The password stays one tap away.
- Pick another keyboard layout before you type.
- Put the computer to sleep, restart it or shut it down, without signing in. These three actions are the only ones the login screen can do on the system.
- Choose a different desktop when the administrator turned on **Choose the session at login** and another desktop is installed.
- Use the on-screen keyboard. It shows by default on touch screens.

With several screens, the login card shows on every screen unless the setting **Show the login card on** says otherwise. Everything on the screen can be reached from the keyboard.

## What it does not do

- It never reads anything from a user's home folder. The look is the same for every account.
- It cannot change a password, create an account or reset a forgotten password. Another administrator sets a new password in Settings, or the only administrator starts from the installation image.
- A face, a fingerprint or a security key sign in only the accounts the administrator chose, and the password always works too.
- It does not open a text console unless the administrator turned on **Allow text consoles**.

## If the screen does not start

When the graphical login fails to start twice in a row, or asks for it, a text login takes its place on the same screen. If the login service itself keeps stopping, a text login opens on the first console (`tty1`).

On a computer that has no account yet, the first-start assistant shows in place of the login screen and the login screen follows it.

The settings are on the **Login** page of Settings, in the **System** category. See [Appearance](2-appearance.md) and [Configuration](3-configuration.md).

---
title: Login configuration
audience: author
---

# Login configuration

The login screen reads one settings file. The **Login** page of Settings writes it; an administrator can write it by hand.

## Files

| Path | Role |
|------|------|
| `/etc/hyprnux-login/login.json` | The settings file. Optional: when it is missing, every default applies. |
| `/usr/share/backgrounds/` | Where a background picture must be. The page copies imported pictures to `/usr/share/backgrounds/hyprnux-login`. The Hyprnux picture is `/usr/share/backgrounds/hyprnux/default.jpg`. |
| `/usr/share/hyprnux/logos/` | Where a logo picture must be. |
| `/usr/share/wayland-sessions/` and `/usr/local/share/wayland-sessions/` | The desktops offered by **Choose the session at login**. |
| `/run/hyprnux-login/` | What the login screen is built from, rewritten from `login.json`. Do not edit it. |

A change applies the next time the login screen starts (after a sign-out or a restart). Auto-login applies at the next boot; `security.textConsoles`, `auth.faceUsers` and `auth.keyUsers` apply at once. An account taken out of `auth.fingerUsers` is asked for its password from the next sign-in; an account added to it is offered the finger the next time the login screen starts. Do not restart `greetd.service` to apply a setting: it would end the running session.

## Rules for the whole file

The file is ignored, and every default applies, when it:

- cannot be read as a JSON object;
- is larger than 64 KiB;
- is not owned by root;
- is writable by its group or by everyone;
- has a `version` other than `1`. `version` may be left out.

Unknown keys are ignored. A key with a bad value falls back to its own default and the others still apply. The **Diagnostic** section of the Login page (advanced) tells whether the file was read.

The edition (`VARIANT_ID` in `/etc/os-release`: `pro`, `enterprise`, or anything else for Community) changes two things: on Enterprise, `users.showList` and `users.rememberLast` are forced to `false` and auto-login is off. Pro has no change.

## Keys

| Key | Default | Effect |
|-----|---------|--------|
| `users.showList` | `true` | Shows the row of accounts. `false` shows a name field instead. |
| `users.rememberLast` | `true` | Preselects the last account that signed in. Off whenever `users.showList` is `false`. |
| `users.hidden` | `[]` | Account names left out of the row. Names must match `^[a-z_][a-z0-9_-]*\$?$`, at most 32 characters, at most 1000 kept. |
| `auth.faceUsers` | `[]` | Accounts that may sign in with their face before typing a password. Same names as `users.hidden`; root and system accounts are dropped. |
| `auth.fingerUsers` | `[]` | Accounts that may sign in with a fingerprint before typing a password. Same rules as `auth.faceUsers`. Not on the Login page yet: write it by hand. |
| `auth.keyUsers` | `[]` | Accounts that may sign in with their security key and its PIN before typing a password. Same rules as `auth.faceUsers`. |
| `sessions.allowChoice` | `false` | Offers the other installed Wayland desktops next to Hyprnux. |
| `autoLogin.enabled` | `false` | Signs `autoLogin.user` in at boot. See [Behaviour](4-behaviour.md#automatic-login). |
| `autoLogin.user` | `""` | The account to sign in. |
| `keyboard.layout` | `""` | XKB layout, or a comma list. Empty: the computer's layout. Every layout must exist in `/usr/share/X11/xkb/rules/evdev.lst`, else the computer's layout is used. |
| `keyboard.variant` | `""` | XKB variant. |
| `keyboard.model` | `""` | XKB model. |
| `keyboard.options` | `""` | XKB options, comma separated. |
| `keyboard.numlock` | `false` | Turns Num Lock on. |
| `look.theme` | `"dark"` | `"dark"` or `"light"`. |
| `look.style` | `"sonoma"` | `"sonoma"` (Big clock), `"lock"` or `"card"`. |
| `look.accentColor` | `""` | `#rrggbb`. Empty: the computer's accent. |
| `look.background.mode` | The Hyprnux picture, else `"color"` | `"color"` or `"image"`. When `look.background` gives no `mode`, `image` or `color`, the background is the Hyprnux picture when the backgrounds package installs it, else the plain color. When it gives one of them, a missing `mode` is `"image"` if `image` is set, else `"color"`. |
| `look.background.color` | `"#080A1E"` | `#rrggbb`. |
| `look.background.image` | `""` | Absolute path under `/usr/share/backgrounds/`: a regular file anyone can read, `.jpg`, `.jpeg`, `.png` or `.webp`, at most 32 MiB. Otherwise the color is used. The Hyprnux picture must pass the same checks. |
| `look.background.overshoot` | The desktop's | How much wider than the screen the picture is drawn, in percent of its width, its left edge on the screen's. A number, clamped to 0 to 100. Absent or not a number: the desktop's panorama on its first workspace, from the shell's system settings. |
| `look.message` | `""` | Text shown on the screen, at most 200 characters, one line. |
| `look.showHostname` | `false` | Shows the computer's name. |
| `look.clock.format` | `"24h"` | `"auto"`, `"24h"` or `"12h"`. |
| `look.clock.showDate` | `true` | Shows the date. |
| `look.logo.mode` | `"none"` | `"none"`, `"hyprnux"` or `"image"`. |
| `look.logo.image` | `""` | Absolute path under `/usr/share/hyprnux/logos/`, same rules as the background, at most 4 MiB. Otherwise no logo. |
| `look.glass` | `true` | Blurs the background behind the card when the glass plugin (`/usr/lib/hyprglass/hyprglass.so`) is installed and was built for the installed Hyprland's release line. |
| `legal.enabled` | `false` | Shows a notice to accept first. Off when the title or the text is empty. |
| `legal.title` | `""` | At most 80 characters. |
| `legal.text` | `""` | At most 4000 characters; line breaks are kept. |
| `security.textConsoles` | `false` | Lets Ctrl+Alt+F2 and the following keys open a text console from the login screen. |
| `a11y.onScreenKeyboard` | `"touch"` | `"never"`, `"touch"` or `"always"`. |
| `a11y.reduceMotion` | `false` | Reduces motion. |
| `a11y.highContrast` | `false` | Increases contrast. |
| `screen.card` | `"all"` | `"all"`, `"primary"` or `"pointer"`. |
| `screen.ambientAfter` | `30` | Seconds before the card hides. `0` is never; otherwise 10 to 3600, and never more than `screen.offAfter`. |
| `screen.offAfter` | `120` | Seconds before the screens turn off. `0` is never; otherwise 30 to 3600. |
| `power.showButtons` | `true` | Shows the sleep, restart and shut down buttons. |
| `language` | `""` | A language tag such as `fr`, `pt_BR` or `zh-Hant`. Empty: the computer's language. |

Text keys (`look.message`, `legal.title`, `legal.text`) are shown as plain text. Control characters and invisible direction marks are removed.

## Example

This file turns on the light theme, a 12-hour clock and a message:

```json
{
  "look": {
    "theme": "light",
    "clock": { "format": "12h" },
    "message": "If found, please call the office."
  }
}
```

The keys and values are those the reader of the file accepts; the file has not been tried on a running system for this page, so check the login screen after the first save.

Save it as root, readable by everyone and writable only by root:

```bash
sudo install -d /etc/hyprnux-login
sudo install -m 644 -o root -g root login.json /etc/hyprnux-login/login.json
```

A change to the file is rewritten into `/run/hyprnux-login/` as soon as it is saved. The login screen shows it the next time it starts.

---
title: Login screen architecture
audience: contributor
description: How the login screen boots into a session, who owns which file, and the contract between the operating system and a greeter.
---

# Login screen architecture

The login screen is a Quickshell window (`greeter.qml`, this package's own) shown by a small dedicated Hyprland and driven by greetd. The `hyprnux-login` package is the operating-system side: it renders the configuration as root, starts the greeter as an unprivileged account and hands over to the user's session.

This page is for people who change the package or write a greeter. What the screen looks like and how an administrator configures it is in [the login screen guide](../hyprnux-login/docs/README.md); the keys of `login.json` are in [Login configuration](../hyprnux-login/docs/3-configuration.md) and are not repeated here.

## Boot to session

1. `greetd.service` runs `render-config` as root (`ExecStartPre`). It reads `/etc/hyprnux-login/login.json` and writes `greetd.toml`, `hyprland.lua`, `greeter.json`, `status.json`, `face-users`, `finger-users`, `key-users` and the avatars under `/run/hyprnux-login/`. It never fails: on any doubt it writes the safe configuration (defaults, no auto-login).
2. greetd starts `greeter-session` (the launcher) as `hyprnux-greeter` through PAM service `hyprnux-login-greeter`, on tty1.
3. The launcher waits up to 10 s for a DRM card, then starts `Hyprland --config /run/hyprnux-login/hyprland.lua` as its child, with a clean environment, and relays SIGTERM to it.
4. At Hyprland's `hyprland.start` event, `greeter-ui` runs `qs -p /usr/share/hyprnux-login/shell/greeter.qml`, writes qs's exit code to `qs-status`, then exits Hyprland. The launcher can therefore tell a success from a crash.
5. `greeter.qml` writes the readiness file once the card can take input, then talks to greetd through `$GREETD_SOCK`. greetd runs the PAM service `hyprnux-login` as root.
6. When the password is accepted, the greeter fades every screen to the boot logo's dark blue (`#080A1E`), then calls `Greetd.launch` (at once, with the screen already that blue, under reduce motion). Quickshell exits 0, Hyprland exits and the launcher exits 0. greetd closes the greeter's session. If greetd refuses the launch, the blue fades out again and the screen shows the error.
7. Opening the user's session runs `reap-greeter` as root (`pam_exec`, before the user's command starts), which kills every `hyprnux-greeter` process. greetd then runs `/usr/lib/hyprnux-login/start-hyprland-session` for the user: it starts `start-hyprland` with its output in the journal (`journalctl --user -t hyprland`), so Hyprland's banner never shows on tty1 before the desktop, and falls back to a plain `start-hyprland` when the journal's socket is missing. What Hyprland and the apps it starts write on their output is kept in the user's journal (`journalctl --user -t hyprland`), as with GDM; before, it showed on tty1 and was not kept.
8. On logout greetd starts the launcher again.

## Who owns what

| Part | Owner | Content |
|------|-------|---------|
| `hyprnux-login/` | the package | Launcher, render-config, PAM stacks, polkit rule, systemd drop-ins, account, folders, Login page manifest, tests |
| `greeter.qml`, `modules/greeter/`, `greeter.files`, their tests and stubs (`tests/greeter/`) | `hyprnux-login` | The login screen's own QML, the list of what it installs and its tests |
| `components/auth/`, `services/`, `locales/`, `greeter-export.files` | `hyprnux-shell` | The shell files the login screen borrows (the pieces in `components/auth/` are shared with the lock screen) and the list of those it may install |
| Login page UI | `hyprnux-settings` | Renders the package's `settings.d/page.json` |
| First-boot wizard | `hyprnux-firstboot` | The engine and its socket ([wizard design](first-boot-wizard.md)) |
| hyprglass | hyprglass | `/usr/lib/hyprglass/hyprglass.so`, loaded only when that file exists and its stack file (`/usr/lib/hyprglass/stack`) does not say it was built for another Hyprland line ([The glass plugin](#the-glass-plugin)) |
| The login card's glass rules | hyprnux-glass | `/usr/share/hyprnux-glass/greeter-glass.lua`, written by `hyprnux-glass print greeter` when the package is built, loaded only when that file exists |

`hyprnux-login` depends on `greetd`, `greetd-agreety`, `hyprland>=0.56`, `quickshell>=0.3`, the Qt 6 modules the QML imports, `inotify-tools`, `jq`, `cryptsetup`, `util-linux`, `procps-ng`, `xkeyboard-config` and `polkit`. It provides `greetd-greeter`. It is one brick of `hyprnux-desktop`; `hyprnux-desktop-no-login` stands in for it.

The package ships the login screen from its own `greeter.files`: `greeter.qml` and `modules/greeter/` come from this package, every other line from the installed `hyprnux-shell` (`/usr/share/hyprnux/shell`, a build dependency: `makedepends` and `# hyprnux-rebuild-with:`), so `hyprnux-shell` does not need to be installed on the computer. The PKGBUILD refuses a line that `hyprnux-shell` does not guarantee in its `greeter-export.files`, and any link or path outside the two folders. When `greeter.qml` starts to reach another file, regenerate the list with `python3 tests/greeter/greeter_files.py --write` (it fails on a shell file `greeter-export.files` does not hold: add it there, in `hyprnux-shell`); `hyprnux-login/tests/run.sh` fails while the list is stale. In development the tests and benches use a view, a copy of `packages/hyprnux-shell` with this package's greeter files laid over it (`tests/greeter-view.sh`).

## Turning it on

greetd starts the login screen only once `greetd.service` is enabled, and installing the package enables nothing.

- **A new installation:** the installer enables `greetd.service` itself on the installed system and checks it.
- **An existing Arch system** (`pacman -S hyprnux-login`): Settings › Login offers **Turn it on** while `greetd.service` is not enabled and `display-manager.service` names no other login screen.
  - Settings' root helper first checks that greetd will really start this login screen: `greetd.service` must have exactly one `ExecStart`, `/usr/bin/greetd --config /run/hyprnux-login/greetd.toml`, the one from the package's drop-in, whatever other drop-ins add. `/etc/greetd/config.toml` is Arch's and is not used.
  - Then it runs `systemctl enable greetd.service`, never with `--now` and never with `--force`. The screen appears at the next start. Starting greetd during a session would stop the console on tty1 (`Conflicts=getty@tty1.service`) and open a second screen beside the session.
- **Another login screen is enabled:** greetd's `Alias=display-manager.service` is already taken, so `systemctl enable greetd.service` alone fails. The page names that login screen.
  - It offers **Replace it with the Hyprnux login screen** only for sddm, gdm, lightdm, lxdm, plasmalogin and cosmic-greeter, installed, and only when `display-manager.service` is a link to one of them. The helper holds that list and never takes a name from the page. For any other login screen, the page only names it: disable it yourself (`systemctl disable xdm.service`, for example), then turn the Hyprnux one on from the page.
  - The helper makes the same `ExecStart` check, writes the name it replaces to `/var/lib/hyprnux/login-screen/replaced`, disables that login screen, then enables greetd, never with `--now` or `--force`. If greetd cannot be enabled, it enables the other one again and forgets its name. The change takes effect at the next start.
- **Putting it back:** while that name is kept, its login screen still installed and `display-manager.service` still names greetd, the page's advanced section offers **Put it back**. The helper disables greetd, enables the kept login screen and forgets its name; if that fails, greetd is enabled again and the name kept. If the record no longer holds (that login screen was removed, or `display-manager.service` was changed by hand), the page offers nothing to put back and the helper refuses, changing nothing.
- **On for this start only** (`systemctl enable --runtime greetd.service`): the page offers nothing. `systemctl disable` would not undo it, and it ends at the next start.
- **Turning it off:** otherwise, while it is on, the page's advanced section offers **Turn off**, after a confirmation: `systemctl disable greetd.service`. The helper refuses it while a replaced login screen can be put back, so that one is put back instead. With no other login screen, the next start ends in text mode, where you sign in by typing your account name and password.

Settings' side of these buttons (its live state, the helper, its polkit action): `components/hyprnux-settings/hyprnux-settings/docs/login-screen-settings.md`.

## Files

| Path | Written by | Content |
|------|------------|---------|
| `/etc/hyprnux-login/login.json` | Settings (elevated save) | The administrator's choices. Ignored unless root owns it and nobody else can write it |
| `/run/hyprnux-login/` | tmpfiles, render-config | Root-owned, mode 0755. The greeter cannot write here |
| `/run/hyprnux-login/{greetd.toml, hyprland.lua, greeter.json, status.json}` | render-config | Written to a temporary file, then renamed |
| `/run/hyprnux-login/finger-users` | render-config | Root, 0644: the accounts of `login.json` `auth.fingerUsers`, one per line. Written on every render, empty for nobody, to a temporary file, then renamed. Read by the `hyprnux-login` PAM stack at each sign-in and by the greeter at start |
| `/var/lib/hyprnux-login/finger-faillock/` | tmpfiles; `pam_faillock` | Root 0755: the finger's own failure count (`pam_faillock dir=`), one file per account (the account's own, 0660), made as root by the login at the account's first sign-in (by any factor or the password) or its first refused finger there; then written at a refused finger at the login and the lock. Under `/var/lib`, not `/run`: a reboot keeps the count (`tmpfiles` `d`, no age) |
| `/var/lib/hyprnux-login/face-faillock/` | tmpfiles; `pam_faillock` | Root 0755: the face's own failure count, the same way: made by the login at the first sign-in or the first face not recognised there, kept across reboots, then written at a face not recognised at the login and the lock |
| `/run/hyprnux-login/avatars/<user>` | render-config | Rebuilt on every render: copies of AccountsService icons that passed the checks below |
| `/run/hyprnux-login/autologin-attempt`, `text-consoles` | render-config | Markers for the auto-login gate and for the polkit rule |
| `/run/hyprnux-login/greeter/` | tmpfiles; the launcher and greeter | `hyprnux-greeter` 0700: `failures`, `qs-status`, `launched-at`, `relaunches`, `armed-fallback`, `no-glass`, `ready`, `finger-skip` |
| `/var/lib/hyprnux-login/` | tmpfiles | The greeter's `$HOME`, root-owned, holding only `state/` |
| `/var/lib/hyprnux-login/state/` | the greeter | `hyprnux-greeter` 0700: `last-user`, `last-session` |
| `/usr/lib/hyprnux-login/{render-config, render-hook, greeter-session, greeter-ui, reap-greeter, keyring-at-login, u2f-keys}` | package | The bash scripts (`keyring-at-login` is read by `pam_exec`, `u2f-keys` run by `pkexec`, `render-hook` by pacman's hook; root 755) |
| `/usr/share/polkit-1/actions/org.hyprnux.login.u2f-keys.policy` | package | `u2f-keys`' action: `auth_self`, never kept |
| `/usr/lib/hyprnux-login/clean-exec` | package | Static program without libc: runs the script it is given with only `PATH=/usr/bin` and `LC_ALL=C` (`pam_exec` starts `reap-greeter` through it) |
| `/usr/share/hyprnux-login/{hyprland.lua, session-env.conf}` | package | Base login compositor config, `pam_env` defaults |
| `/usr/share/hyprnux-login/shell/` | package | The login screen (`greeter.files`) |
| `/usr/lib/pam.d/hyprnux-login`, `hyprnux-login-greeter` | package | The two PAM stacks; Arch's `/etc/pam.d/greetd` is untouched |
| `/usr/lib/pam.d/hyprnux-lock`, `hyprnux-lock-fingerprint`, `hyprnux-lock-face`, `hyprnux-lock-key` | package | The lock screen's password, finger, face and security key stacks |
| `/usr/lib/pam.d/other` | package | Refuse and log, as Arch's `/etc/pam.d/other`, which still comes first; the lock screen, whose only PAM directory is `/usr/lib/pam.d`, reads this one (without it libpam writes « no default config other » to syslog at every start) |
| `/usr/share/hyprnux-login/pam_u2f.conf` | package | Empty `pam_u2f` config named by our stacks (`conf=`), so `/etc/security/pam_u2f.conf` is never read |
| `/etc/hyprnux/u2f/` | package | One file per account with its security keys (`pam_u2f` authfile); root 0755, written by root only |
| `/run/hyprnux-login/{face-users, key-users}` | `render-config` | The accounts that may sign in with their face or a security key (`auth.faceUsers`, `auth.keyUsers` of `login.json`); root 0644 |
| `/usr/lib/systemd/system/greetd.service.d/hyprnux-login.conf` | package | `Wants=`, `OnFailure=`, `RestartMode=`, `ExecStartPre=`, `ExecStart=` |
| `/usr/lib/systemd/system/hyprnux-login-render.{path,service}` | package | Re-render with `render-config --runtime` when `login.json`, the AccountsService icons, `/etc/passwd`, a `wayland-sessions` folder, the glass plugin's stack file or the Hyprland header changes (and for the other sources the file lists) |
| `/usr/share/libalpm/hooks/hyprnux-login-render.hook` | package | pacman's PostTransaction hook: `render-hook` runs once a transaction that installs, upgrades or removes the glass plugin's stack file or the Hyprland header is complete (see below); root 644 |
| `/usr/lib/systemd/user/dbus.socket.d/10-hyprnux-login.conf`, `/usr/share/polkit-1/rules.d/10-hyprnux-login.rules` | package | `ConditionUser=!hyprnux-greeter`; the greeter account's polkit rule |
| `/usr/lib/{sysusers.d,tmpfiles.d}/hyprnux-login.conf` | package | The `hyprnux-greeter` account (`nologin` shell, no supplementary group) and the six folders above |
| `/usr/lib/systemd/system-preset/80-hyprnux-login.preset` | package | `enable greetd.service`; nothing applies it on an installed machine: the installer enables the unit itself, and pacman never applies presets |
| `/usr/share/hyprnux/settings.d/hyprnux-login/` | package | The Login page (`page.json` and `locales/`) and `keyring.json`, an extension that adds the keyring switch to the shell's Passwords page (Security section) |

`render-config --runtime` rewrites `greeter.json`, `hyprland.lua`, `text-consoles`, `face-users`, `finger-users`, `key-users`, `status.json` and the avatars, and leaves `greetd.toml` alone. greetd reads its configuration once, at start: never restart `greetd.service` to apply a setting, because it is the parent of the running session.

`hyprnux-login-render.hook` (pacman, `PostTransaction`, `Type = Path`, install, upgrade and remove) renders the login screen again once a transaction that touches the glass plugin's stack file or the Hyprland header has put all its files in place. The path unit stays: it covers changes pacman does not make, but it can fire while only some of a transaction's files are written. The hook's command, `render-hook`, does not run `render-config` itself: it starts `hyprnux-login-render.service` and waits for it, so systemd alone launches renders, one at a time. When a render was already running (the oneshot is `activating`: the path unit started it during the transaction, and it may have read half of it), `render-hook` starts the service a second time, which runs after that render ends. Each start is bounded to 30 s. It never restarts, stops or kills a unit, greetd included, does nothing when systemd is not running (pacstrap, `arch-chroot`) and never fails the transaction: after a failure or a timeout it exits 0, prints nothing and writes one line to the journal (`journalctl -t hyprnux-login`). It relies on the service staying `Type=oneshot` with no `RemainAfterExit`: a unit that stayed `active` would make `start` do nothing. The service also allows 30 starts in 10 s (`StartLimitBurst=30`, `StartLimitIntervalSec=10`, in `[Unit]`): the path unit has twelve sources and the hook starts it too, and at systemd's default of five a burst of changes would fail the path unit, which then stops watching until it is restarted. A run writes only under `/run/hyprnux-login`, so it never retriggers itself.

## The greeter contract

A greeter is any program the launcher can run that keeps the rules below. `greeter.qml` is the one that ships. Changing a rule means changing both sides together.

### How it starts

- `greeter-ui` runs `qs -p /usr/share/hyprnux-login/shell/greeter.qml` from Hyprland's `hyprland.start` event. Output goes to the journal (tag `hyprnux-login`).
- `greeter.qml` sets `settings.watchFiles: false`, and the launcher sets `QS_DISABLE_FILE_WATCHER=1`, so a package upgrade never reloads the screen while someone types.
- It imports `services/`, `components/` and `modules/greeter/` only: no session module and no `IpcHandler`. The shared services switch their side effects off when `HYPRNUX_GREETER=1`.

### The environment it receives

The launcher starts Hyprland with `env -i` and only these variables; Hyprland adds its own and qs inherits all of them.

| Variable | Value |
|----------|-------|
| `HYPRNUX_GREETER` | `1` |
| `HYPRNUX_GREETER_CONFIG` | `/run/hyprnux-login/greeter.json` |
| `HYPRNUX_GREETER_READY` | `/run/hyprnux-login/greeter/ready` |
| `HYPRNUX_GREETER_STATE` | `/var/lib/hyprnux-login/state` |
| `HYPRNUX_GREETER_NOTICE` | Set to `session-ended` only when the previous session closed less than 10 s after the launch |
| `HYPRNUX_GREETER_NO_GLASS` | Set to `1` only while the launcher's `no-glass` marker exists (see [The launcher](#the-launcher)); `hyprland.lua` then skips the glass plugin. Whatever the launcher itself inherits under this name is dropped by `env -i` |
| `GREETD_SOCK`, `XDG_RUNTIME_DIR`, `XDG_SESSION_ID`, `XDG_SEAT`, `XDG_VTNR` | From greetd and pam_systemd (`seat0` and `1` when unset) |
| `HOME`, `USER`, `LOGNAME`, `SHELL` | `/var/lib/hyprnux-login`, `hyprnux-greeter`, `hyprnux-greeter`, `/usr/bin/nologin` |
| `PATH` | `/usr/bin` |
| `LANG`, `LANGUAGE`, `LC_ALL`, `LC_MESSAGES` | From the system locale; a valid `greeter.json` `language` replaces `LANGUAGE` |
| `XDG_CONFIG_HOME`, `XDG_CACHE_HOME`, `XDG_STATE_HOME`, `XDG_DATA_HOME` | `$XDG_RUNTIME_DIR/hyprnux-login/{config,cache,state,data}`, emptied at each launcher start |
| `XDG_CONFIG_DIRS`, `XDG_DATA_DIRS` | `/etc/xdg`, `/usr/local/share:/usr/share` |
| `QS_DISABLE_CRASH_HANDLER`, `QS_DISABLE_FILE_WATCHER`, `QT_QPA_PLATFORM` | `1`, `1`, `wayland` |

Never set: `DBUS_SESSION_BUS_ADDRESS` (the account has no user bus) and `DISPLAY` (no XWayland). Read the paths from the `HYPRNUX_GREETER_*` variables and fall back to the values above when one is unset.

### What it may read

| Path | For |
|------|-----|
| `$HYPRNUX_GREETER_CONFIG` | Everything the screen shows; read once, at start |
| `/usr/share/**` | Its own QML, locales, design tokens, fonts, icons and the wallpaper named in `greeter.json` |
| `/usr/share/hyprnux/appearance.json` | Distro look defaults, under `greeter.json` `look` in precedence. `/etc/hyprnux/appearance.json` and the shell's `/etc` tiers are not read |
| `/etc/passwd`, `/etc/shells` | The user list |
| `/etc/hostname` | Optional display, only with `look.showHostname` |
| `/run/hyprnux-login/avatars/<user>` | Avatars, already capped and checked by render-config |
| `$HYPRNUX_GREETER_STATE/last-user`, `last-session` | The previous choices |
| `/run/hyprnux-login/finger-users` | The accounts that may sign in with a finger; read once, at start, only with the user list (« Signing in with a finger ») |

It never reads a home folder, `/var/lib/AccountsService/` or `/run/hyprnux-login/greeter/` (other than its own readiness file and the skip flag it writes, read back). render-config, as root and before the greeter starts, is the only reader of the AccountsService icons, because a Qt `Image` reads a whole file with no size cap and that folder can hold symlinks.

### What it may write

| File | Format | When |
|------|--------|------|
| `$HYPRNUX_GREETER_READY` | The text `ready` and a newline | Once, when the card has drawn its first frame and can take input |
| `$HYPRNUX_GREETER_STATE/last-user` | One line, the user name | After PAM accepts, before `launch`; only with `users.rememberLast` |
| `$HYPRNUX_GREETER_STATE/last-session` | One line per account, `user<TAB>id`; at most 64 lines and 8 KiB | Same step; only with `users.rememberLast` and a `sessions` list |
| `finger-skip`, beside `$HYPRNUX_GREETER_READY` | Empty, or one account name and a newline | Before every `createSession`, then read back (« Signing in with a finger ») |

- Write with a temporary file in the same folder, then a rename.
- On read, ignore `last-user` unless it matches `^[a-z_][a-z0-9_-]*\$?$`, is at most 32 characters and names a listed user.
- Files under `$XDG_RUNTIME_DIR` belong to Quickshell, Qt, Mesa and Hyprland. Greeter code writes nothing there or anywhere else.

### `greeter.json`

render-config writes it; the greeter never does. Unknown fields are ignored and a field with the wrong type takes the default shown.

```json
{
  "version": 1,
  "edition": "community",
  "users":    { "showList": true, "rememberLast": true, "uidMin": 1000, "uidMax": 60000,
                "avatars": { "alex": "/run/hyprnux-login/avatars/alex" }, "hidden": [] },
  "keyboard": { "layouts": [ { "layout": "us", "variant": "mac" } ], "model": "", "options": "", "numlock": false },
  "look": {
    "theme": "dark", "style": "sonoma", "accentColor": null,
    "background": { "mode": "color", "image": null, "color": "#080A1E", "overshoot": 20, "fill": "fill" },
    "message": "", "showHostname": false,
    "clock": { "format": "24h", "showDate": true },
    "logo": { "mode": "none", "image": null },
    "glass": true
  },
  "legal":    { "enabled": false, "title": "", "text": "" },
  "a11y":     { "onScreenKeyboard": "touch", "reduceMotion": false, "highContrast": false },
  "screen":   { "offAfter": 120, "ambientAfter": 30, "card": "all" },
  "power":    { "showButtons": true },
  "language": ""
}
```

| Key | Meaning |
|-----|---------|
| `version` | `1`. A greeter that finds another value, no file or invalid JSON exits 69 |
| `edition` | `community`, `pro` or `enterprise`, from `VARIANT_ID`; anything else is `community` |
| `users.showList` | Avatar row plus "Other…"; `false` shows a name field and a password field; `render-config` forces `false` on Enterprise |
| `users.rememberLast` | Preselect and write `last-user`; always `false` when `showList` is `false` |
| `users.uidMin`, `uidMax` | `UID_MIN` and `UID_MAX` from `/etc/login.defs` (1000 and 60000 by default) |
| `users.avatars` | Account name to path. A shown account without a valid avatar is absent, never `null`. Each path is exactly `/run/hyprnux-login/avatars/<name>`, and the greeter accepts no other |
| `users.hidden` | Accounts left out of the list; they can still sign in through "Other…" and are never preselected |
| `keyboard.layouts` | `{layout, variant}` in Hyprland's `kb_layout` order, for the indicator; the switcher shows with two or more |
| `keyboard.model`, `options`, `numlock` | For display; Hyprland already uses them |
| `look.theme`, `look.style` | `dark` or `light`; `sonoma`, `lock` or `card` (anything else reads as `sonoma`) |
| `look.accentColor` | `#rrggbb` or `null` |
| `look.background` | `mode` `image` or `color`; `image` is a checked file under `/usr/share/backgrounds/`; `color` is also the fallback when the image fails to load. When `login.json` gives `look.background` no `mode`, `image` or `color`, render-config writes the Hyprnux picture, the fixed path `/usr/share/backgrounds/hyprnux/default.jpg`, when the backgrounds package installs it and it passes the same checks; else the plain color `#080A1E`. The text the greeter draws straight on the backdrop takes the ink the backdrop needs: over `color`, light on a dark color and dark on a light one whatever `look.theme` says; over an image, the theme's, with nothing laid over the picture |
| `look.background.overshoot` | How much wider than the screen the picture is drawn, in percent of the screen's width, its left edge on the screen's: the desktop's panorama on its first workspace, so signing in moves nothing. render-config takes it from `login.json`, else from the shell (« render-config »). A number, clamped to 0 to 100; `0` draws the picture at the screen's width; anything else, or no key (a `greeter.json` from before it), is `20` |
| `look.background.fill` | How the picture fits that frame, as the desktop's `wallpaper.fillMode`: `fill` crops it, `stretch` stretches it (« render-config »). Anything else, or no key (a `greeter.json` from before it), is `fill` |
| `look.message` | One plain-text line, at most 200 characters, already stripped of control, bidi and zero-width characters |
| `look.showHostname`, `look.clock` | Show `/etc/hostname`; `format` `auto`, `24h` or `12h`, and `showDate` |
| `look.logo` | `mode` `none`, `hyprnux` or `image`; the image is a checked file under `/usr/share/hyprnux/logos/` |
| `look.glass` | Real glass on the card. render-config loads the plugin only when this is `true`, the plugin exists and fits the installed Hyprland ([The glass plugin](#the-glass-plugin)) |
| `legal` | When `enabled`, a notice with an "I agree" button shows before the card at every start. `enabled` is never `true` without a title (80 characters at most) and a text (4000 at most) |
| `a11y` | `onScreenKeyboard` `never`, `touch` or `always`; `reduceMotion`; `highContrast` |
| `screen.offAfter`, `ambientAfter` | Seconds of idle time before the screens turn off, and before the card folds away; `0` for `offAfter` is never, the card folds at the latest when the screens turn off, and values are clamped (off 30 to 3600, fold 10 to 3600) |
| `screen.card` | `all` screens, the `primary` monitor or the monitor under the `pointer` |
| `power.showButtons` | Suspend, Restart and Power off |
| `language` | Set as `LANGUAGE` by the launcher; `""` keeps the system's language |
| `sessions` | Present only with `sessions.allowChoice` and at least one valid desktop: at most 16 entries `{id, name, argv, env, sha256}`, sorted by name then id |
| `firstBoot` | `{socket}`, an absolute path, present only while `/run/hyprnux-firstboot/armed` is a regular file |

Admin-provided text (`look.message`, the legal title and text, the host name) is drawn as plain text and never inside the card or anything that looks like an input, so that nobody can draw a fake password field.

User list: every `/etc/passwd` entry with `uidMin <= uid <= uidMax`, a shell listed in `/etc/shells` whose name is not `nologin`, `false` or `git-shell`, and a name not in `users.hidden`. The display name is the first field of GECOS, else the user name. Accounts that exist only through NSS are reached through "Other…".

**Contract fixture.** `hyprnux-login/tests/fixtures/greeter-all-fields.json` is a render-config output where every field holds a valid, non-default value. `test_render_config.sh` fails when it drifts from render-config, and `hyprnux-shell`'s `tst_greeter_contract.qml` parses it and checks every leaf. After a deliberate change, regenerate it with `hyprnux-login/tests/run-tests.sh --update-fixtures`.

### Talking to greetd

- Calls: `Greetd.createSession(user)`, `respond(text)`, `cancelSession()`, `launch(cmd, env, quit)`. States: `Inactive`, `Authenticating`, `ReadyToLaunch`, `Launching`, `Launched`.
- Quickshell acknowledges info and error messages itself: do not `respond` to them. After `authFailure` it has already cancelled the session; call `createSession` again for a new attempt.
- To switch user or go back during a prompt, call `cancelSession()` and then `createSession(newUser)`, which does nothing unless the state is `Inactive`.
- `launch` works only in `ReadyToLaunch`. On `readyToLaunch` the greeter writes `last-user`, fades every screen to the boot logo's dark blue (the shell's `durationNormal` motion token with its `easingType`, 200 ms by default) and calls `launch` once, when that fade's animation has ended: no timer waits for it. With `a11y.reduceMotion`, or a zero duration, the screen is already that blue and `launch` is called in the same step. greetd does not time the wait between `readyToLaunch` and `launch`.
- When greetd answers the launch with an error, the greeter fades back in, shows its own failure text and leaves the field usable for another try. An error that arrives during the fade does the same, and the launch it was about to make never runs.
- A dead socket is never reported by Quickshell. Every `createSession` must get an `authMessage`, `authFailure` or `error` within 10 s (15 s around a finger, « Signing in with a finger »); otherwise show one line and `Qt.exit(69)`.
- There is one PAM conversation at a time. The login asks for the password, and for a finger first for an account that has that option. This departs from OS-D7 (the password alone at the login): since 2026-11-15 a finger at the login is a per-account option, off by default.
- Never log a response or the password field, and clear the field right after `respond`.

**The launch call.** `cmd` and `env` are one of two things, and nothing a user typed, no PAM text and no file a user can write may reach them:

```js
Greetd.launch(["/usr/lib/hyprnux-login/start-hyprland-session"],
              ["XDG_SESSION_TYPE=wayland", "XDG_CURRENT_DESKTOP=Hyprland", "XDG_SESSION_DESKTOP=Hyprland"],
              true)
```

or exactly the `argv` and `env` of one `greeter.json` `sessions` entry, found by exact `id` and checked again by the greeter. greetd applies no allowlist: it joins `cmd` with spaces and runs it with `/bin/sh -c`, and the `env` entries go into the PAM environment.

**Failure messages.** greetd's description has the form `<pam call>: <code>`. Map it and never show it raw:

| `authFailure` message | Shown |
|-----------------------|-------|
| `pam_authenticate: …` | One fixed text ("Wrong password", or "Wrong name or password" without the list) |
| `pam_acct_mgmt: NEW_AUTHTOK_REQD` | The password has expired; an administrator sets a new one in Settings › Users, or the only administrator starts from the installation image |
| `pam_acct_mgmt: ACCT_EXPIRED` | The account has expired |
| any other `pam_acct_mgmt: …` | The account cannot sign in here |
| anything else, or `error(…)` | "Login failed" |

**A locked account.** After too many wrong passwords `pam_faillock` refuses the account before the password is asked, and says so in two information lines just before the `pam_authenticate` failure: "The account is locked due to N failed logins." and "(M minutes left to unlock)" (rounded up; absent when the lock has no end). Linux-PAM's English and French wordings are recognised; they are never shown raw. The card then says, in its own words, that the account is locked and how many minutes are left, counted down on the clock; the text stays while something is typed, and no attempt is sent for that account until the count ends (the submit arrow is off). Without the minutes line the text says an administrator can unlock it, and attempts stay allowed. Other information lines that come before a failure without the password question (another language, another module) are shown raw, as plain text, under "Login failed".

`HYPRNUX_GREETER_NOTICE=session-ended` means the last session closed right after it opened: say so once, naming the user from `last-user`.

### Allowed commands

The list keeps the greeter's own code honest; it is not a security boundary (the account, polkit and file permissions are).

| Kind | Exact form | For |
|------|------------|-----|
| Process | `systemctl suspend`, `reboot`, `poweroff` | Power buttons |
| Process | `/usr/bin/hyprctl devices -j` | Keyboards and Caps Lock, re-run on events, never on a timer |
| Process | `/usr/bin/hyprctl switchxkblayout all next`, `prev` or an index | Layout switcher |
| Process | `/usr/bin/hyprctl plugin list -j` | Whether hyprglass is loaded |
| Process | `/usr/bin/hyprctl eval 'hl.config({ input = { kb_layout = "L", kb_variant = "V" } })'`: three argv elements, `L` of `[a-z0-9_]{1,32}` and `V` of `[A-Za-z0-9_-]{0,32}`, the keyboard the first-boot engine took, sent only after its `ok` | Hands that keyboard to this compositor, then `hyprctl devices -j` reads it back |
| Hyprland dispatch | `hl.dsp.dpms({ action = "off" })` | Screens off after `screen.offAfter`; input turns them back on. The key that turns them on goes nowhere (`GreeterSleepCatcher`): not into a field, not on a button, not to Escape; the next key is typed. A click, a touch or a pointer that moved turns them on too. A screen turned on without any input (the lid) keeps the catch up, and the first key is then lost |
| Local socket | The path in `firstBoot.socket`, one connection, one JSON line each way | The first-boot wizard |

Never: Log out, Lock, `hyprctl reload` or `keyword`, `eval` in any other form (no other option than `kb_layout` and `kb_variant`, no model, no `kb_options`, no other step than the keyboard's), any `exec`, `mkdir` or `rm`, `xdg-open`, a D-Bus client. Besides the list the greeter opens only greetd's socket, the Wayland display and Hyprland's two instance sockets; no network socket.

### Exit codes of `qs`

| Exit | Meaning | Launcher |
|------|---------|----------|
| `0` | Quickshell's own quit after greetd accepted `launch` | Resets `failures`, writes `launched-at`, exits 0 |
| `69` | Fallback request: no `GREETD_SOCK`, bad `greeter.json`, greetd silent, or the first-boot engine misbehaving | Text login with `agreety` at once; on a machine armed for first boot it exits 1 instead, so greetd's failure path starts the console assistant |
| `75` | Restart request, the fallback of the first-boot wizard's keyboard step: sent when the compositor could not be handed the keyboard the engine took (the `eval` above refused, no `ok`, a keyboard that does not run it on read-back, or no answer within 4 s), so the greeter starts again on the keyboard the engine rendered | Starts it again without counting a failure, at most 5 times per boot; past that it is a failure |
| other | Failure (`255` QML failed to load, `128+N` killed by signal N) | Counts it, retries, then `agreety` |

The greeter never calls `Qt.quit()` and never exits 0 any other way: greetd would log "greeter exited without creating a session" and be restarted.

### Signing in with a finger

An account listed in `/run/hyprnux-login/finger-users` (one name per line, written by render-config from `login.json`; missing or unreadable: nobody) may sign in with a finger. It is a per-account option, off by default. Only an account chosen in the list uses it: a typed name gets the password alone. The factors are rows of a table (`modules/greeter/LoginFactors.js`: users file, skip flag, words, the module's delay), so another one, such as the face, is another row.

Measured with greetd 0.10.3 and pam_fprintd 1.94.5 (`max-tries=1`, at `timeout=30`; the stack uses `timeout=10`): a `cancel_session` or a `create_session` sent while the module waits for a finger gets no answer until the module's delay, and at the delay pam_unix's "Password:" arrives in the same conversation. A refused finger is an error line, then that same "Password:"; without a reader, fprintd or an enrolled finger the module ends at once and the password is asked straight away.

- **The skip flag.** Before every `createSession` the greeter writes `finger-skip` beside its readiness file (`/run/hyprnux-login/greeter/finger-skip`) and reads it back: empty for a conversation opened for the finger, the account's name and a newline for one opened by a typed password. The PAM stack skips the finger for the account it lists, so the flag can only take the finger away, never the password; a missing flag counts as an empty one. `createSession` goes once the write is confirmed, and anyway when it fails: the flag then holds what it held, so the finger may be asked first or skipped, and the password always follows.
- **Opening.** When such an account is chosen in the list (at start, by a click or the arrows), its conversation opens at once: the card says "Place your finger" with a Password button in the field's place. Nothing opens while the legal notice or the first-boot wizard is up, while `pam_faillock` holds the account, during the launch, or once greetd has gone silent.
- **The password instead.** The button, or any key, shows the field at once; the conversation goes on. The typed password is held, the submit arrow turning, and answers PAM's "Password:" when it comes, at the latest at the module's delay. A password sent is the password chosen: after a refusal the next conversation writes the name to the flag. The same account clicked again, or Escape, goes back to the finger.
- **The module's words** are never shown. A refused finger says "Fingerprint not recognised" and shows the field, in the same conversation.
- **Too many tries.** The stack counts refused fingers on its own (« Security », PAM). At the fifth in 15 minutes with no sign-in between, and from then on until a success by the password, the face or the key (at the login or the lock), even after a reboot, it says "Too many fingerprint tries. Use your password." (`pam_echo`; the row's `tooManyText`) before "Password:", and does not ask the finger meanwhile. The greeter shows that line in its own words (fr « Trop d’essais au doigt. Utilisez votre mot de passe. ») with the field, in the same conversation, and never listens again by itself. The password works as usual, and any sign-in clears the count: only that ends the rest.
- **Listening again.** A wait that ended at the module's delay (the module said it waits, and the wait lasted at least 5 s) while the password was not chosen is cancelled at the question and opened again. One that ended at once shows the field and never opens again by itself.
- **Another account during a wait.** greetd would not hear a cancel, so nothing is sent: the wait is abandoned, nothing it says is shown or answered (a password typed for the other account never reaches it), and it is cancelled at its next question, or at a match, which is never a login. The other account's conversation opens then. Coming back to the first account before that resumes the same wait.
- **The watchdog** stays bounded and is never turned off while greetd owes an answer: 15 s (the module's 10 s and a 5 s margin) for a `createSession` when that conversation or the one before it is a finger's, and, while the module holds greetd (the account's own wait or an abandoned one), 15 s from the module's last word. A question stops it, as for the password: the user's turn has no deadline.

### Timing

| Deadline | Who | Then |
|----------|-----|------|
| 10 s for a DRM card | launcher | Starts Hyprland anyway |
| 30 s from the start of Hyprland to `ready` | launcher enforces, greeter meets | The launcher stops Hyprland (SIGKILL after 5 s) and counts a failure |
| 10 s for greetd to answer `createSession` (15 s around a finger) | greeter | `Qt.exit(69)` |

greetd stops the greeter session shortly after `start_session`, so the greeter exits at once after `launch`. The screen stays the boot logo's dark blue until the user's Hyprland draws its first frame; that session starts dark and fades its wallpaper in. On the installed system the kernel console's background is the same blue, so a console that shows in between is not black: `vt.default_red`, `vt.default_grn` and `vt.default_blu` on the «Hyprnux» boot entry only.

### What the greeter must guarantee

- Only the writes and commands above.
- Every user-controlled string (user names, GECOS, PAM messages, engine strings) is drawn as `Text.PlainText`: QML's default `AutoText` would render HTML.
- Avatars come only from `users.avatars`; the greeter sets `sourceSize` and falls back to initials.
- While the legal notice is up, or the first-boot wizard has not said the machine is configured, no greetd session is created.
- While a finger's module holds greetd nothing is sent to it, and nothing typed for another account reaches that conversation.
- `launch` is called once per accepted login, after the screens have faded to the boot logo's dark blue on every screen (or at once under reduce motion), and a refused launch brings the screens back.
- With `screen.card: all` one card per screen, otherwise one card on the chosen screen (never zero cards), always one shared greetd state and one shared input.

`hyprnux-login/tests/greeter/guard.sh` runs the real `greeter.qml` against fake greetd and Hyprland sockets and fails on any write, process, dispatch or socket outside this contract; its expectations are in `hyprnux-login/tests/greeter/EXPECTATIONS.md`.

## Session choice

With `sessions.allowChoice` on (off by default, the same on every edition), render-config lists the other Wayland desktops installed system-wide. Off, there is no `sessions` key, no picker and the launch is the built-in session. The listing runs as root, on every render, and only trusts root-owned files nobody else can write:

- Folders: `/usr/local/share/wayland-sessions`, then `/usr/share/wayland-sessions`; never `XDG_DATA_DIRS` or a home. A folder (and every component of its path) must be a real directory owned by root with no group or other write bit. The first folder that has a file for an id wins, even when that file is then refused.
- At most 32 files are read and the first 16 entries (sorted by name, then id) are kept. Each file is a regular file owned by root, not a symlink, with no group or other write bit, at most 64 KiB, valid UTF-8, copied once and then parsed and hashed.
- Only the `[Desktop Entry]` keys `Type`, `Name`, `Name[…]`, `Exec`, `TryExec`, `DesktopNames`, `Hidden` and `NoDisplay` are read. A repeated group or key refuses the file; `Hidden` or `NoDisplay` leaves it out.
- The id is the file name without `.desktop`, matching `^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$`; `hyprnux` and `default` are reserved.
- `Exec` is split on spaces into at most 32 words and 4 KiB. Any shell metacharacter, a `%` field code, a tab, a control or a non-ASCII character refuses the entry, because greetd runs the joined words with `/bin/sh -c`. `argv[0]` is an absolute path or a name found in `/usr/local/bin` then `/usr/bin`; its real path must be a root-owned executable nobody else can write. An entry equal to `start-hyprland` is left out, since the built-in session stands for it.
- `env` is `XDG_SESSION_TYPE=wayland`, then `XDG_CURRENT_DESKTOP=<DesktopNames joined by :>` when valid, then `XDG_SESSION_DESKTOP=<id>`.

```json
"sessions": [
  { "id": "plasma",
    "name": "Plasma (Wayland)",
    "argv": ["/usr/lib/plasma-dbus-run-session-if-needed", "/usr/bin/startplasma-wayland"],
    "env": ["XDG_SESSION_TYPE=wayland", "XDG_CURRENT_DESKTOP=KDE", "XDG_SESSION_DESKTOP=plasma"],
    "sha256": "<64 hex characters>" }
]
```

The greeter checks every entry again and drops any that fails, shows a picker only when one is left, and launches exactly the chosen entry's `argv` and `env`. An unknown id launches nothing.

## First-boot wizard

With `firstBoot.socket` in `greeter.json`, the greeter shows the first-boot wizard instead of the login. The wizard's design is in [the wizard page](first-boot-wizard.md) and the socket grammar in [the wire protocol](../hyprnux-firstboot/docs/wire-protocol.md). On the greeter's side:

- It asks the engine for `status` first. Until the machine is configured no greetd session is created, and `already-configured` hands over to the normal login with no message.
- Its texts follow the wizard's language instead of the environment's once one is known: on the language step, the row last clicked or moved to with the arrows, as soon as it is (typing a search does not change it); on the other steps, the language chosen there, else the one the install recorded while it is not applied. Nothing is written or applied for it before **Next**.
- When `finish` is answered `ok`, the login opens its one greetd session for the account just made and answers PAM's first question with the password just typed.
- If the engine does not answer, stays busy twice in a row, sends an error the step cannot take, or breaks the protocol, the greeter shows one line for 1.5 s and exits 69. It never starts a login conversation as a fallback: on a machine with no account there would be nobody to answer.

## render-config

- Runs as root, never reads anything the greeter account can write, and exits 0 whenever a safe configuration is on disk. It logs each decision to the journal and to `status.json`: `version`, `edition`, `loginJson` (`ok`, `missing` or `ignored`), `keyboardSource`, `autoLogin` (`requested`, `active`, `reason`) and `glass` (`requested`, `active`, `reason`, `detail`: see [The glass plugin](#the-glass-plugin)).
- Every value that goes into the Lua file has passed a charset check and is written as a quoted Lua string literal.
- `login.json` is ignored whole when it is unreadable, not a JSON object, over 64 KiB, not owned by root, or group- or world-writable.
- `auth.faceUsers`, `auth.fingerUsers` and `auth.keyUsers` become `face-users`, `finger-users` and `key-users`, one name per line, sorted: each name passes the account-name check (`^[a-z_][a-z0-9_-]*\$?$`, at most 32 characters), duplicates are dropped, at most 1000 names, and only an existing account with a uid between `UID_MIN` and `UID_MAX` is kept (never root or a system account). A name in `users.hidden` stays allowed: the option belongs to the account. A name that does not pass is left out; a value that is not a list gives an empty file (nobody), never the safe configuration. No key, `null`, an ignored `login.json` or the safe configuration: an empty file.
- `look.background.overshoot` is `login.json`'s own `look.background.overshoot` when it is a number, clamped to 0 to 100 and rounded to two decimals: the admin's word, whatever the desktop does. Otherwise it follows the desktop's panorama: the shell's `wallpaper.panoramic.overshoot`, from its defaults (`/usr/share/hyprnux/shell/config/default.json`) under its system tier (`/etc/hyprnux-shell/config.json`), merged and looked up as the shell does, clamped the same way; `0` when `wallpaper.panoramic.enabled` is off or `wallpaper.fillMode` is neither `fill` nor `stretch` (the desktop draws no panorama then); `20` when neither file gives it. `look.background.fill` is `stretch` when the shell's `wallpaper.fillMode` is `stretch`, else `fill`: the login screen crops or stretches its picture as the desktop does. A shell file is skipped when it is not a regular file, over 1 MiB, not owned by root, group- or world-writable, or not a JSON object. A home folder is never read (render-config runs as root, and the login screen is everyone's), nor a screen's or a workspace's own fill: a user who sets their overshoot or fill in `~/.config/hyprnux-shell/config.json`, or per screen, keeps a gap between the login screen and the desktop, unless the admin writes the overshoot in `login.json`. Every screen is framed as the desktop's first workspace: a screen whose desktop opens on another workspace shows its panorama further along there. `hyprnux-login-render.path` watches both shell files and `login.json`.

`greetd.toml` is:

```toml
[terminal]
vt = 1

[general]
service = "hyprnux-login"

[default_session]
command = "/usr/lib/hyprnux-login/greeter-session"
user = "hyprnux-greeter"
service = "hyprnux-login-greeter"

[initial_session]   # only when the auto-login gate passes
command = "/usr/lib/hyprnux-login/start-hyprland-session"
user = "alice"
```

greetd applies `general.service` to the auto-login session, skips authentication for it and sends it no environment. That is why the account checks live in render-config and why `session-env.conf` exists.

### Auto-login gate

`[initial_session]` is written only when all of these hold:

1. `autoLogin.enabled` is set and the edition is not Enterprise.
2. `/run/greetd.run` is absent (greetd's first start since boot) and so is `/run/hyprnux-login/autologin-attempt`. The marker is written when auto-login is rendered, so a start that made greetd exit is not repeated.
3. The account exists (`getent passwd`) with a UID in range and a shell that is listed in `/etc/shells` and is not `nologin` or `false`.
4. `/etc/shadow` shows a usable account: a non-empty password that is not locked (`!` or `*`), `lastchg` is not `0`, the password has not passed its maximum age plus the inactive period, and the account has not expired.
5. `/`, and `/home` when it is a separate mount, sit on LUKS2 devices that need a typed secret at boot: no keyfile in `/etc/crypttab` or `/etc/crypttab.initramfs`, no `<volume>.key` in `/etc/cryptsetup-keys.d/` or `/run/cryptsetup-keys.d/` (systemd-cryptsetup loads it by itself), no key in an initramfs image at the top of `/boot` (a file under `etc/cryptsetup-keys.d/`, a keyfile for that volume in its `etc/crypttab`, `rd.luks.key=` or `cryptkey=` in its command line, read from `lsinitrd`'s list of files; no image, no `lsinitrd`, an `lsinitrd` that fails, a list that is cut, a listed `etc/crypttab` it cannot print, or `lsinitrd` running past 30 s in all, refuses: `render-config` must end well before greetd's 90 s start timeout), no `rd.luks.key=` or `cryptkey=` on the kernel command line, and every LUKS2 token is `systemd-tpm2` with a PIN or `systemd-fido2` with a PIN. Anything it cannot classify refuses. It follows `findmnt --nofsroot` and `lsblk` through LVM to the `crypt` device.

Auto-login runs once per boot; the lock screen still asks for the password.

### Keyboard chain

1. `login.json` `keyboard`, when every layout is listed in `/usr/share/X11/xkb/rules/evdev.lst`.
2. The X11 keymap that `localectl set-x11-keymap` writes (`/etc/X11/xorg.conf.d/00-keyboard.conf`).
3. `KEYMAP` from `/etc/vconsole.conf`, mapped through `/usr/share/systemd/kbd-model-map`.
4. `us`.

## The launcher

`greeter-session` keeps its counters in `/run/hyprnux-login/greeter/`, so they survive greetd restarts until the next reboot. Per start it reads `failures` and `launched-at`. With `failures >= 2` it prints one line on tty1 and runs `agreety --cmd /usr/lib/hyprnux-login/start-hyprland-session` with its own stdin, resetting `failures` when that ends; on a machine armed for first boot (`/run/hyprnux-firstboot/armed`, a regular file) it writes `armed-fallback` and exits 1 instead, because there is no account and greetd's failure path starts the console assistant. Otherwise it starts Hyprland, waits up to 30 s for `ready` or for Hyprland to exit, reads `qs-status` and acts on the exit code as in the table above: 0 resets `failures`, 69 sets it to 2, 75 relaunches (up to 5 times), anything else adds one when the run was fast (within 60 s of Hyprland's start) and sets it to 1 otherwise, so two failures in a row, each under 60 s, start `agreety`. SIGTERM, SIGINT and SIGHUP are relayed to the child and nothing is counted.

**No glass after a failure.** A glass plugin that takes Hyprland down later than 60 s after its start counts as failure 1 each time and would be started again for ever. So every run that ends in the last case above (a crash, a readiness timeout, a 75 past the ceiling) also creates `no-glass` in `/run/hyprnux-login/greeter/` and logs it once (`journalctl -t greeter-session`). While that file exists, the launcher adds `HYPRNUX_GREETER_NO_GLASS=1` to Hyprland's environment, and the `hyprland.lua` that render-config wrote skips the plugin, its theme and its glass rules (render-config does not run again between two launches, so the choice is made when Hyprland reads the file). The login screen then draws its own frosted card. Only the launcher writes the marker, in the greeter's own 0700 folder, and render-config never reads it. It stays until the next reboot, since `/run` is emptied then: a clean exit, a logout or a restart of greetd keep it, and the plugin is tried again at the next boot. It changes nothing else: the counters, `agreety` and the armed fallback work as above.

`ulimit -c 0` comes first: core dumps are off in the launcher, not in the unit, which would also reach user sessions.

The launcher writes why a graphical login screen failed or started again to the journal: read it with `journalctl -t greeter-session` (the launcher) and `journalctl -t hyprnux-login` (Hyprland and the login screen's own output).

greetd exiting 5 times in 30 s (the Arch unit's start limit) triggers `OnFailure=getty@tty1.service`; `RestartMode=direct` makes it run once, when the restarts stop, so tty1 gets a text login. tty2 to tty6 stay available; never set `NAutoVTs=0`. An invalid or distrusted `login.json` gives the safe configuration. An auto-login start that made greetd exit is not repeated.

## The login compositor

`/run/hyprnux-login/hyprland.lua` is rendered in this order:

1. The sentinel bind `hl.bind("SUPER + CTRL + ALT + SHIFT + F24", hl.dsp.no_op())`. It is always written, so the config never has zero binds and Hyprland's own fallback binds are not wanted on the login screen.
2. `hl.config` for `input` (`kb_layout`, `kb_variant`, `kb_model`, `kb_options`, `numlock_by_default`). Then, only with `look.glass` on, `/usr/lib/hyprglass/hyprglass.so` present and the check of [The glass plugin](#the-glass-plugin) passed: `hl.plugin.load`, and, when hyprnux-glass ships `/usr/share/hyprnux-glass/greeter-glass.lua`, the plugin's `default_theme` from `look.theme` and that file. All of it sits in `if not os.getenv('HYPRNUX_GREETER_NO_GLASS') then ... end`, which the launcher's marker turns off ([The launcher](#the-launcher)).
3. `dofile("/usr/share/hyprnux-login/hyprland.lua")`, the base config: automatic monitor, scale and mode, except scale 1 for an output with no physical size (virtual, headless, some projectors), as on the desktop; no logo, splash, watchdog or scale notice; no autoreload (a re-render never reloads a running login); key press and mouse move wake the screens; no update news or donation nag; XWayland off; errors suppressed on screen; logs to stdout (the launcher sends them to the journal); and the `hyprland.start` handler that runs `greeter-ui`.

The login Hyprland is started directly with `--config`, not through `start-hyprland`, and the Quickshell crash handler is off.

### The glass plugin

A Hyprland plugin loads only into the Hyprland, and with the libraries, it was built with, and a copy that does not fit can take the login screen down. The hyprglass package installs a witness next to the plugin, `/usr/lib/hyprglass/stack`: `key=value` lines, `format=1`, `hyprland=<version>`, `hyprland-commit=<40 hex digits>`, `hyprland-tag=<tag>`, and one `soname=<library>` per Hyprland library the plugin links. render-config checks it before it writes `hl.plugin.load`, with the rule of the desktop's `lib/plugins.lua` (hyprnux-configs). It runs at each start of greetd, and again, as `render-config --runtime`, when `hyprnux-login-render.path` sees the witness or the Hyprland header change (`PathChanged=` on both), so a `pacman -Syu` of either package re-renders without a restart of greetd (greetd restarts at the next boot only; pacman's hook runs the same render once the whole transaction is in place, see "Files"); the login screen that starts next uses the new verdict:

- The commit and the release tag of the Hyprland that `greeter-session` starts (`/usr/bin/Hyprland`) are `GIT_COMMIT_HASH` and `GIT_TAG` in `/usr/include/hyprland/src/version.h`, the header the same package installs. Both are read as a file, never by running the binary (render-config is root), through the same bounded, anchored reader; nothing read goes into `hyprland.lua`, and what `status.json` and the journal show is cut to 300 characters. The same commit as the witness's fits. Another commit fits only when the plugin's own guard would accept it, which render-config leaves to that guard instead of being stricter than it: the witness's tag and the header's are exact releases (`v<major>.<minor>.<patch>`) of the same `<major>.<minor>` line (`reason` is `ok`, `detail` says "delegated"), or the witness has no tag (no line, an empty or blank one: `ok`, `detail` says "unchecked tag"), or the header has no readable `GIT_TAG` (no line, an empty or odd one: `ok`, `detail` says "unchecked line"). Another line keeps the plugin out (`hyprland-changed`), and so does a tag that was read and is not an exact release, the witness's or the header's (a git describe such as `v0.57.2-12-gabc1234`, a release candidate): the plugin's guard (`compare`) has only the pause left to give there, since it compares the two commits, finds them different and pauses the plugin, so render-config leaves the plugin out as well.
- Each `soname=` must be a file of `/usr/lib`, `/usr/lib64`, `/lib` or `/lib64`; one that is missing keeps the plugin out (`library-missing`), in every case, the two that load included. The commit comes first when both differ.
- Anything that cannot be read keeps nothing out, and the line is written as it was before the check: no witness, one that is not a regular file (a link, a folder, a pipe), over 16 KiB, with another `format` or no 40-digit commit, no header, a header that is not a regular file, over 64 KiB or with no 40-digit `GIT_COMMIT_HASH` (the libraries are still checked), and a `GIT_TAG` that is missing, empty or not of the form `"<1 to 64 of [A-Za-z0-9._+-]>"` (with another commit, the plugin loads and `detail` says "unchecked line"; a witness with no tag does the same with "unchecked tag"). A `soname=` that is not a bare file name (`[A-Za-z0-9._+-]+`, not `.` or `..`) is left out and never looked up. An error in the check writes the line too.

`status.json` says what was decided in `glass`: `requested` (`look.glass`), `active` (the load line is written), `reason` and, when the plugin is left out for what it was built with, `detail`, a sentence with the version it was built for and the commits or the libraries (also when the plugin loads on its own guard's word). `reason` is `ok` (it fits, or its own guard decides: `detail` then says "delegated", "unchecked tag" or "unchecked line"), `unchecked` (it loads, nothing could be compared), `disabled` (`look.glass` is off), `plugin-missing`, `hyprland-changed` or `library-missing`. A plugin that is left out is also a warning in the journal (`journalctl -u greetd -t render-config`) and leaves the login screen with its own frosted card, as when the plugin is not installed.

## Security

- **Account.** `hyprnux-greeter` has a `nologin` shell, a root-owned read-only home, and no `video` or `input` group: screen and input access come through logind for a `greeter`-class session. greetd starts the launcher with `/bin/sh -c`, so the shell does not matter.
- **Split folders.** Root writes `/run/hyprnux-login/`, which greetd reads as root; the greeter writes only `/run/hyprnux-login/greeter/` and `/var/lib/hyprnux-login/state/`, and root reads nothing there but `greeter/finger-skip`, through the PAM stack's `pam_listfile` (a name there can only take the finger away, never the password). If the greeter could write the first, it could set `user = root` or inject an `initial_session`.
- **No process survives the hand-off.** A leftover greeter process could reconnect to greetd, sign in a user whose password it saw and make greetd stop the running session. `reap-greeter` runs as root through `pam_exec` at `open_session` of `hyprnux-login` (before the user's command) and at `close_session` of `hyprnux-login-greeter`. `pam_exec` gives its child the whole PAM environment, which at `open_session` holds what the greeter sent with `start_session`; both lines therefore start the reaper through `clean-exec`, a static program without libc that replaces that environment with `PATH=/usr/bin` and `LC_ALL=C` before the script runs. The reaper stops `user@<uid>.service` for the account, then sends SIGKILL to every process of the account until none is left (at most 20 sweeps), and always exits 0. No logind drop-in ships: `KillOnlyUsers=` would miss the user manager and would turn off an administrator's `KillUserProcesses=yes` for everyone else.
- **PAM.** `hyprnux-login` writes `auth` out in full: `pam_shells`, `pam_faillock` (preauth as `requisite`, so a locked account ends the stack before the password is asked; then authfail, which counts nothing while the account is locked, and authsucc), then the face, the finger and the security key, `pam_systemd_home`, `pam_unix` without `try_first_pass`, no `nullok` (`[success=1 conv_err=die authtok_err=die default=bad]`: a "Password:" the greeter cancels, or leaves without an answer, ends the stack before authfail, so only a wrong password is counted, an empty one included), then the keyring check, then `pam_gnome_keyring` (optional, with a leading dash). The check is `auth [success=1 default=ignore] pam_exec.so quiet quiet_log type=auth /usr/lib/hyprnux-login/keyring-at-login`, the next-to-last line of `auth`: only exit 0 makes its jump skip the last line, so the typed password never reaches the keyring module; any other result (exit 1, an error, a signal, a missing script) is ignored and the keyring line runs. Nothing follows the jump (no final `pam_permit`), no earlier jump crosses it, and the line has no `required`, `requisite`, `die` or `bad`, so it cannot refuse or accept a login. It has no `expose_authtok` (the script never sees the password) and no `seteuid` (it runs as root and lowers itself). `account` requires `uid >= 1000` and includes `system-local-login`; `session` runs `reap-greeter` through `clean-exec`, `pam_env` with `session-env.conf` and `system-local-login`, then `pam_gnome_keyring` with `auto_start` (optional, with a leading dash): the password just typed opens the login keyring. The auto-login session has no authentication and no password, so it does not open it. `session-env.conf` sets `XDG_SESSION_TYPE`, `XDG_CURRENT_DESKTOP` and `XDG_SESSION_DESKTOP` by default, because auto-login and agreety send no environment and pam_systemd would otherwise register the session as `tty`. `hyprnux-login-greeter` accepts only `hyprnux-greeter`, denies `password`, and runs `pam_loginuid`, `pam_limits`, `pam_env`, `pam_systemd` and `reap-greeter`.
- **Face, finger and security key at login.** Each factor runs only for an account named in its list: `auth [success=ok default=6] pam_listfile.so item=user sense=allow onerr=fail file=/run/hyprnux-login/face-users` (then `finger-users`, then `key-users`) skips that factor's lines otherwise, and `onerr=fail` also skips them when the list is missing, not a regular file or writable by others. The face line is `-auth [success=17 auth_err=1 default=ignore] pam_gaze.so local` (`local`: greetd runs it as root, for a service Gaze does not know; without it, as root, pam_gaze ignores every face), the finger line `-auth [success=9 maxtries=1 default=ignore] pam_fprintd.so max-tries=1 timeout=10`, after one more list, the greeter's skip flag: `auth [success=7 default=ignore] pam_listfile.so item=user sense=allow onerr=fail file=/run/hyprnux-login/greeter/finger-skip quiet` jumps over all the finger's lines when it names the account (the person chose the password), the key line `-auth [success=3 default=ignore] pam_u2f.so conf=/usr/share/hyprnux-login/pam_u2f.conf authfile=/etc/hyprnux/u2f/%u expand origin=pam://hyprnux appid=pam://hyprnux userpresence=1 pinverification=1 cue` (PIN and touch). A success jumps by hand to the `pam_permit` line, never with `sufficient`, so `pam_env`, authsucc and the keyring lines still run; the jumps stay right when a dashed module is missing (a missing module still counts as a line). A failure, a missing module or daemon, no reader, no finger within 10 s, or no key plugged in is ignored and the password decides; a factor never writes the password's failure count. No `nouserok`: an account in `key-users` without a key file, with an empty one or a malformed one fails the key line, so the list never proves a key exists. No factor sets `PAM_AUTHTOK`, so after a face, a finger or a key the keyring gets no password and stays locked, and `pam_unix` has no `try_first_pass`, so nothing a factor left behind is tried as a password (a `systemd-homed` account whose `pam_systemd_home` fails is asked its password a second time). `conf=` names an empty file of ours: `/etc/security/pam_u2f.conf` would apply to every `pam_u2f` of the machine, and an `alwaysok` there cannot be undone on the line. `/etc/hyprnux/u2f/<account>` is written by root only: `pam_u2f` 1.4.0 accepts a key file the account owns and only warns about one others can write, so the root 0755 folder is what keeps the keys safe. With a key file and no key plugged in, `pam_u2f` fails at once (it lists the devices once, no wait). Measured with greetd 0.10.3 and pam_fprintd 1.94.5 in a throwaway container: `pam_listfile` accepts the greeter's own 0644 flag, and a refused finger or the delay brings the next line in the same conversation; `tests/test_pam_login_finger.sh` runs the shipped lines with `pam_fprintd` replaced by `pam_permit`, `pam_deny` or a missing module.
- **The face's and the finger's own counts.** One more `pam_faillock` per factor, each with its own folder, its settings on its lines and `silent`, bounds it. For the finger: `auth [success=ok auth_err=4 default=5] pam_faillock.so preauth silent conf=/dev/null dir=/var/lib/hyprnux-login/finger-faillock deny=5 unlock_time=0` before the finger line, then `auth [default=3] pam_permit.so` (every result but a refused finger jumps past the count), that `pam_faillock`'s `authfail`, its `preauth` again (held now: the next line runs) and `auth [default=ignore] pam_echo.so Too many fingerprint tries. Use your password.`. The face has the same lines with `dir=/var/lib/hyprnux-login/face-faillock`, its own jump to its `authfail` (`auth_err=1`) and `Too many face tries. Use your password.`. After the password's authsucc, `auth [default=ignore] pam_faillock.so authsucc silent conf=/dev/null dir=… deny=0`, once per factor, clears them (with `deny=5`, authsucc keeps a held count); run as root, it also makes each factor's file for the account (empty, 0660, the account's) when there is none, so the first sign-in makes both; they live under `/var/lib` and survive a reboot. Measured with pam_fprintd 1.94.5 and libfprint's `virtual_device` reader (`max-tries=1`): a refused finger is `PAM_MAXTRIES`; no finger before the delay, no fprintd, no reader, nothing enrolled or a reader error is `PAM_AUTHINFO_UNAVAIL`. Measured with the installed pam_gaze (hyprnux-gaze bb56b3c, `local`, as root) against a stand-in gazed: a face not recognised is `PAM_AUTH_ERR`; no face, too dark, the camera unused, pam_gaze's own timeout, no gazed or a gazed error is `PAM_AUTHINFO_UNAVAIL`; no face enrolled is `PAM_IGNORE`. Only the refusal is counted: a timeout, a missing reader, camera or module, a cancel or the skip flag never is, so the greeter's new try after a finger's delay never holds its owner. While a factor's count holds (5 refusals within 15 minutes; `unlock_time=0`: no end of its own, until a success by the password, the other factor or the key clears it, as Face ID and Touch ID do; a reboot does not), that factor is not asked and the stack goes on to the next factor and the password with no failure and nothing in the password's count; an account the password's count holds is still refused first. One count per factor: a held face never takes the finger away, nor the other way round, and the line names the factor that rests (the greeter shows the finger's in its own words; the face, which has no row there yet, shows the stack's line as it shows pam_gaze's). `conf=/dev/null` keeps `/etc/security/faillock.conf` out (its `deny`, `unlock_time`, `fail_interval`, `admin_group`); `silent` keeps pam_faillock's own words from the greeter, which would take them for a locked account. No jump on `pam_fprintd`'s failure codes: `pam_setcred` replays the jumps, and with the module missing its `PAM_MODULE_UNKNOWN` would become `pam_setcred`'s result. Accepted (security review, 2026-11-18): the account can truncate its own count files (0660, its own) or set them to mode 000, but not delete them (the folders are root's, 0755); that already takes running code as the account. `tests/test_pam_face_tries.sh` and `tests/test_pam_finger_tries.sh` run them for real, six cycles « refused, then "Password:" cancelled », a hold an hour later and a simulated reboot included.
- **Adding a security key.** Settings' Security key page creates the credential on the key with libfido2 (relying party `pam://hyprnux`, ES256, not resident, made with the PIN), then runs `pkexec /usr/lib/hyprnux-login/u2f-keys u2f-v1 add <account> <key handle> <public key> es256 +presence+pin`, or `u2f-v1 remove <account> <key handle>`. The polkit action `org.hyprnux.login.u2f-keys` asks the person's own password every time (`auth_self`, never kept, no inactive or remote caller), and under `pkexec` the helper refuses any account but the caller's (`PKEXEC_UID`); only people's accounts (`UID_MIN`..`UID_MAX`) are accepted. It checks the new key (a key handle of 16 to 1023 bytes and a public key of exactly 64 bytes, x then y, both canonical standard base64 with padding; type `es256`; options exactly `+presence+pin`, never `+verification`), refuses a key handle already there and a 25th key (`pam_u2f`'s limit), and keeps every key already in the file byte for byte, whatever its options. The file stays one line, `<account>:<kh>,<pk>,<cose>,<options>` then `:` and the next key, the new key last; removing the last key deletes it. Before any change it checks `/etc/hyprnux` and `/etc/hyprnux/u2f` (real folders, root's, writable by root only) and the account's file (a regular file, root's, writable by root only, at most 64 KiB, one line of keys in that form); anything else is refused and left as it is. The write is atomic: a temporary file in the same folder, root:root 0644, synced, renamed over the old one, then the folder synced; a write that fails leaves the old file and no temporary one. One change runs at a time (a lock on the folder, 10 seconds). Exit codes: 0 done, 2 arguments, 3 not root, 4 account refused, 5 key handle, 6 public key, 7 not ES256, 8 options, 9 key already there, 10 already 24 keys, 11 no such key, 12 unsafe folder, 13 unsafe or malformed file, 14 write failed, 15 another change running. The key's name stays in Settings; adding the account to `auth.keyUsers` is a separate change of `login.json`.
- **Lock screen PAM.** Quickshell's lock calls `pam_authenticate` only, through a config directory of its own, so both stacks write `auth` out in full (no `include`, no `substack`); `account` is `pam_unix` alone (the account has not expired, so a lock that also calls `pam_acct_mgmt` still unlocks), `password` and `session` are `pam_deny` (a lock opens no session and changes no password). `hyprnux-lock` has `hyprnux-login`'s `auth` lines up to the factors' authsucc without the face, finger and key lines (the password, `pam_faillock` with a `requisite` preauth; its `pam_unix` keeps `try_first_pass`; the last two lines clear the finger's and the face's counts), no `nullok`, no `pam_nologin` (it would keep a user out of their own session in the five minutes before a planned shutdown), no keyring and no `pam_exec`. `hyprnux-lock-fingerprint` is `auth requisite pam_faillock.so preauth`, then the finger's own `preauth` (`requisite`, the login's settings), then `auth [success=2 maxtries=bad default=die] pam_fprintd.so max-tries=1 timeout=30`, the finger's `authfail` (`[default=die]`), `auth requisite pam_deny.so`, then the same last two lines as `hyprnux-lock` (the finger's and the face's `authsucc` with `deny=0`): a locked account is refused at once, a finger never writes the password's failure count, a refused finger (`PAM_MAXTRIES`) counts in the finger's own, a match clears it and the face's, the hold has no end of its own (only a success, by the password, the face or the key, ends it), and without the module, fprintd, a reader or an enrolled finger the stack fails with the module's code. While the finger's count holds, the stack ends at once with `PAM_AUTH_ERR` and no word, the reader not asked. The lock runs as the account: in the root 0755 folder it can write only a file that exists, so the finger's count works at the lock once the login has made the account's file, as root, at the first sign-in or the first finger it refused; before that, refusals at the lock are not counted there, and the lock's own cap applies. `hyprnux-lock-face` has the same shape with the face's own count and `auth [success=2 auth_err=bad default=die] pam_gaze.so` (no `local`: the lock is not root): a face not recognised (`PAM_AUTH_ERR`) counts in the face's own count, a match clears it and the finger's, the same limits apply. `hyprnux-lock-key` is `auth requisite pam_faillock.so preauth`, the login's `pam_u2f` line with `[success=1 default=die]`, `pam_deny`, then the same last two lines as `hyprnux-lock`: a key that unlocks jumps past `pam_deny` and clears the finger's and the face's counts, a refused key ends the stack with its code and never reaches them. Without the module, the daemon, an enrolled face, a key file or a plugged key, they fail. Quickshell's config directory defaults to `/etc/pam.d` only, so a lock that uses these stacks picks the file that exists, first in `/etc/pam.d` (an administrator's copy), then in `/usr/lib/pam.d`, and keeps the `login` service when neither does: on Arch a missing service falls back to `other`, which is `pam_deny`. The shell's lock does exactly that at every lock, runs the two stacks side by side and stops listening for a finger after five refused ones (`packages/hyprnux-shell/docs/CONFIGURATION.md`, « Unlocking with a finger »).
- **Keyring switch.** `keyring-at-login` (root; first line `#!/bin/bash -p`; always started by its path, as `pam_exec` does) answers one question for the account named by `PAM_USER`: did it ask to keep its login keyring closed? The setting is `keyring.openAtLogin`, a boolean of the `shell` store. Settings writes it to `~/.config/hyprnux-shell/config.json` from the Passwords page (Security section), where the package adds the "Keyring" section as an extension (`settings.d/keyring.json`; it needs no admin rights). The section is marked `"advanced": true`, so the page shows in the sidebar only with Advanced settings on; search finds it either way. The default is open. The script exits 0 only when the value is the boolean `false`; every other case exits 1 and the keyring line runs: no file, `true`, a key of another type (`"false"`, `0`, `null`), a file that is not exactly one JSON object, a file over 1 MiB, empty, not a regular file, not owned by the account, a link ending outside its home, an unreadable or missing home, an unknown or system account, a read that takes over 2 seconds, a missing tool.
  - *Tiers.* The account's own file is read first; when it holds no true or false, `/etc/hyprnux-shell/config.json` (owned by root) is read. That `/etc` file is an administrator's default for accounts that have not chosen, not a policy: the account's own `true` or `false` wins, and nothing here stops an account from turning the keyring back on. An account whose own file cannot be read (a home not mounted yet at the sign-in, as with systemd-homed) gets the `/etc` default, and open when there is none.
  - *Who does what.* Root only validates `PAM_USER` (the shape of an account Hyprnux creates, known to `getent`, uid 1000 up to 61183, same name) and compares one word. Everything that touches the account's files (`realpath`, `stat`, `jq`) runs in a short child lowered to the account with `setpriv --reuid --regid --clear-groups --inh-caps=-all --no-new-privs`, an empty environment and a 1 GiB memory cap, so the account's JSON is parsed by a process that is not root and that reads nothing the account could not. `getent` and `logger` run under `timeout -k 1 2`; each read waits 2 seconds at most (a dead network disk cannot hold a login for more than 4). The script writes no file. When it answers 0 it sends one journal line, `journalctl -o cat -t keyring-at-login`.
  - *Known limit: `XDG_CONFIG_HOME`.* Settings and the shell write under `Xdg.configHome` (`services/Config.qml` of hyprnux-shell). The script reads `<home>/.config`. An account that moved `XDG_CONFIG_HOME` writes its setting elsewhere: the script does not see it, the keyring stays open, and Settings shows the switch off.
  - *What the stack does when the answer is 0.* The jump also holds in `pam_setcred` (Linux-PAM replays the path `pam_authenticate` took), so `pam_gnome_keyring` is called in neither phase. What the module does at `session` without a typed password is not established here: the expected result is a keyring left closed, and a window asking for a password at the first app that needs a secret; the VM bench checks it.
- **polkit.** For `hyprnux-greeter` on a local session: `YES` for `org.freedesktop.login1.{power-off, reboot, suspend}` and their `-multiple-sessions` variants; `YES` for `org.freedesktop.login1.chvt` only while `/run/hyprnux-login/text-consoles` exists (read at each request, written from `security.textConsoles`); `NO` for everything else.
- **No user bus.** `ConditionUser=!hyprnux-greeter` on `dbus.socket` keeps the account's session bus from starting, so no D-Bus-activated service can appear on the login screen.

## Testing

Package tests run in one throwaway `archlinux:base-devel` container: the package is built with `makepkg` and installed with `pacman -U --nodeps`, then each `tests/test_*.sh` runs against it as shipped.

```bash
hyprnux-login/tests/run-tests.sh                              # render-config, launcher, PAM, polkit, sysusers, tmpfiles, greetd.toml
HYPRNUX_LOGIN_TEST_PRIVILEGED=1 hyprnux-login/tests/run-tests.sh   # also the two LUKS disk-gate tests (in a VM only)
hyprnux-login/tests/run-tests.sh --update-fixtures            # rewrite tests/fixtures/ after a deliberate change
```

The disk tests need a `--privileged` container (loop and dm-crypt): they are opt-in and run only in a VM, and anywhere else the runner refuses with exit 2 before it starts a container. What each test covers is in `hyprnux-login/tests/README.md`.

The greeter side:

```bash
hyprnux-login/tests/run.sh      # QML unit tests of the login screen (including tst_greeter_contract.qml) and the greeter.files check
tests/greeter-bench/run.sh               # the guard test in a headless compositor in a container
tests/greeter-bench/run.sh --only S5,S7  # some scenarios
```

Neither starts a real GPU, a logind seat or a full PAM conversation. Whatever needs Hyprland on a real GPU (focus, the glass on the card, the look, handoff flicker) is checked by hand in a virtual machine, with the VM bench (`tests/vm/README.md` of the Hyprnux repository).

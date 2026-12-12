---
title: Login screen package
audience: contributor
description: "The Hyprnux login screen: greetd, a dedicated Hyprland session and the greeter, with a text fallback."
---

# hyprnux-login

The Hyprnux login screen: greetd, a dedicated Hyprland, and Quickshell's own
`greeter.qml` (this package's own), which borrows hyprnux-shell's services and
components, copied at build time: it doesn't need hyprnux-shell installed. agreety is the permanent text fallback.

Full contract: [`docs/hyprnux-login.md`](../docs/hyprnux-login.md).
This README is the package's own map; the contract is authoritative for
behavior.

## Boot to session

```
greetd.service (+ drop-in) → render-config (root) → greetd -c /run/hyprnux-login/greetd.toml
  → greeter-session (hyprnux-greeter) → Hyprland --config /run/hyprnux-login/hyprland.lua
    → greeter-ui → qs -p .../greeter.qml ⇄ greetd ⇄ PAM (root)
```

## Components

| File | Installed to | Purpose |
|------|---------------|---------|
| `bin/render-config` | `/usr/lib/hyprnux-login/render-config` | Root. Validates `login.json`, writes the rendered configs. Never fails. |
| `bin/greeter-session` | `/usr/lib/hyprnux-login/greeter-session` | The launcher: `default_session.command` in `greetd.toml`. |
| `bin/greeter-ui` | `/usr/lib/hyprnux-login/greeter-ui` | Runs `qs`, records its exit code, exits the login Hyprland. |
| `bin/reap-greeter` | `/usr/lib/hyprnux-login/reap-greeter` | Root, via `pam_exec`. Kills every leftover `hyprnux-greeter` process. |
| `bin/keyring-at-login` | `/usr/lib/hyprnux-login/keyring-at-login` | Root, via `pam_exec` in the `auth` stack, run as `#!/bin/bash -p` by its path. Exit 0 only when the account's own setting (`keyring.openAtLogin`, else the computer's default in `/etc/hyprnux-shell/config.json`) is the boolean `false`: the PAM jump then skips the keyring line. Anything else exits 1 and the keyring opens. Reads files as the account, never writes. |
| `bin/render-hook` | `/usr/lib/hyprnux-login/render-hook` | The command of pacman's hook: starts `hyprnux-login-render.service` once a transaction is complete, a second time when a render was already running. Never restarts anything, never fails the transaction (one journal line on a failure). |
| `bin/u2f-keys` | `/usr/lib/hyprnux-login/u2f-keys` | Root, via `pkexec` (`org.hyprnux.login.u2f-keys`, the caller's own password every time). Adds or removes one security key of the caller's own account in `/etc/hyprnux/u2f/<account>`, atomically, root:root 0644; refuses any file or folder it can't trust. Contract and exit codes: `docs/hyprnux-login.md`, "Adding a security key". |
| `clean-exec.c` | `/usr/lib/hyprnux-login/clean-exec` | Static, no libc (built by the PKGBUILD). `pam_exec` starts `reap-greeter` through it: the script runs with only `PATH=/usr/bin` and `LC_ALL=C`. |
| `greeter.files`, `greeter.qml`, `modules/greeter/` | `/usr/share/hyprnux-login/shell/` | The login screen: `greeter.qml` and `modules/greeter/` from this folder, every other listed file from the installed hyprnux-shell (`/usr/share/hyprnux/shell`, which guarantees it in `greeter-export.files`), copied at build time. |
| `hyprland/hyprland.lua` | `/usr/share/hyprnux-login/hyprland.lua` | Base login compositor config: no binds beyond the sentinel, no XWayland. |
| `session-env.conf` | `/usr/share/hyprnux-login/session-env.conf` | `pam_env` defaults so auto-login/agreety sessions register as Wayland/Hyprland. |
| `pam.d/hyprnux-login` | `/usr/lib/pam.d/` | The real-login PAM stack: the face, then a finger (unless the greeter's `finger-skip` names the account), then a security key, each only for the accounts in its `/run/hyprnux-login` list, then the password (faillock, pam_unix, no `nullok`), then the keyring check `pam_exec ... keyring-at-login` with `[success=1 default=ignore]`, then the login keyring. A face, a finger or a key opens no keyring. |
| `pam.d/hyprnux-lock{,-fingerprint,-face,-key}` | `/usr/lib/pam.d/` | The lock screen's password, finger, face and security key stacks. |
| `pam.d/other` | `/usr/lib/pam.d/` | The vendor `other`: refuse and log, Arch's lines. Read by the lock screen, whose only PAM directory is `/usr/lib/pam.d`; elsewhere `/etc/pam.d/other` comes first. |
| `pam_u2f.conf` | `/usr/share/hyprnux-login/pam_u2f.conf` | Empty on purpose: our stacks name it (`conf=`), so `/etc/security/pam_u2f.conf` is never read. |
| `pam.d/hyprnux-login-greeter` | `/usr/lib/pam.d/` | The greeter's own session (restricted to `hyprnux-greeter`, `pam_systemd`). |
| `systemd/greetd.conf` | `.../greetd.service.d/hyprnux-login.conf` | `ExecStartPre=render-config`, `OnFailure=getty@tty1.service` once greetd stops restarting (`RestartMode=direct`). |
| `systemd/plymouth-quit.conf` | `.../plymouth-quit.service.d/hyprnux-login.conf` | `plymouth quit --retain-splash` while greetd is the display manager (`display-manager.service` links to it): the boot splash stays on screen until the login compositor takes over (its background is the splash's deep blue, `#080A1E`). Any other display manager: a plain `plymouth quit`. |
| `systemd/hyprnux-login-render.{path,service}` | `/usr/lib/systemd/system/` | Re-renders `greeter.json`/`hyprland.lua` when `login.json` changes. |
| `pacman/hyprnux-login-render.hook` | `/usr/share/libalpm/hooks/` | PostTransaction hook (`Type = Path`: the glass plugin's stack file and the Hyprland header; install, upgrade, remove) that runs `render-hook`. The path unit above stays, for changes pacman does not make. |
| `systemd/dbus-user.conf` | `.../user/dbus.socket.d/10-hyprnux-login.conf` | No user session bus for `hyprnux-greeter`. |
| `polkit/10-hyprnux-login.rules` | `/usr/share/polkit-1/rules.d/` | `hyprnux-greeter` may only suspend/reboot/power off, on the local session. |
| `polkit/org.hyprnux.login.u2f-keys.policy` | `/usr/share/polkit-1/actions/` | `u2f-keys`' action: `auth_self`, never kept, active local sessions only. |
| `sysusers.d/hyprnux-login.conf` | `/usr/lib/sysusers.d/` | The `hyprnux-greeter` account (`nologin`, no supplementary groups). |
| `tmpfiles.d/hyprnux-login.conf` | `/usr/lib/tmpfiles.d/` | The split `/run` and `/var/lib` folders (the contract's "Files"). |
| `preset/80-hyprnux-login.preset` | `.../system-preset/` | `enable greetd.service` — pacman never applies it, and the installer runs no `preset-all` (see `docs/hyprnux-login.md`, "Turning it on"). |
| `settings.d/` | `/usr/share/hyprnux/settings.d/hyprnux-login/` | The "Login" Settings page (`page.json`, `elevated`, writes `/etc/hyprnux-login/login.json`) and `keyring.json`, an Advanced section added to the shell's Passwords page (not elevated, store `shell`, writes `~/.config/hyprnux-shell/config.json`). |

## Files at runtime

| Path | Owner | Written by |
|------|-------|------------|
| `/etc/hyprnux-login/login.json` | root | Settings, elevated save |
| `~/.config/hyprnux-shell/config.json` (key `keyring.openAtLogin`) | the account | Settings (Passwords page); read, never written, by `keyring-at-login` as that account. Under `<home>/.config` only: an account that moves `XDG_CONFIG_HOME` is not read. |
| `/etc/hyprnux-shell/config.json` (same key) | root | An administrator; read by `keyring-at-login` when the account's file says nothing: a default for accounts that have not chosen, not a policy. |
| `/run/hyprnux-login/{greetd.toml,hyprland.lua,greeter.json,status.json}` | root | `render-config` |
| `/run/hyprnux-login/finger-users` | root, 0644 | `render-config`, from `login.json` `auth.fingerUsers`: one account per line, always written, empty for nobody; read by the PAM stack and the greeter |
| `/run/hyprnux-login/greeter/finger-skip` | `hyprnux-greeter` | `greeter.qml`, before each `create_session`: the account when the password was chosen, else empty |
| `/run/hyprnux-login/greeter/` | `hyprnux-greeter` | `greeter-session` (failure count, readiness file, qs exit code, the `no-glass` marker) |
| `/var/lib/hyprnux-login/state/last-user` | `hyprnux-greeter` | `greeter.qml`, through the `HYPRNUX_GREETER_STATE` path |

## The glass plugin

The login screen's Hyprland loads hyprglass only when it fits: `render-config` compares the plugin's
stack file (`/usr/lib/hyprglass/stack`) with the installed Hyprland (its commit and release tag in
`/usr/include/hyprland/src/version.h`, read as a file: the same commit fits, another commit of the
same release line is left to the plugin's own guard, another line keeps it out) and checks that each
library it names is installed. When it does not fit, nothing is loaded, `status.json` says why (`glass`), and the login
screen draws its own frosted card. Whatever cannot be read loads the plugin as before. After a failed
launch, `greeter-session` keeps the plugin out of every launch until the next boot (a `no-glass` marker
in its own state folder, passed on as `HYPRNUX_GREETER_NO_GLASS`), so it cannot loop. The rule is
the desktop's (`hyprnux-configs`, `lib/plugins.lua`); the contract is in
[`docs/hyprnux-login.md`](../docs/hyprnux-login.md#the-glass-plugin).

## Signing in with a finger

An option per account, off by default (`login.json` `auth.fingerUsers`). The
greeter picks the factor before `create_session`, because greetd cannot cancel
a conversation while `pam_fprintd` waits. Measured in a throwaway container
(greetd 0.10.3, pam_fprintd 1.94.5, `max-tries=1`, measured at
`timeout=30`; the stack uses `timeout=10`): a refused finger,
or the delay, brings pam_unix's "Password:" in the same conversation, and a
`cancel_session` sent during the wait gets no answer until the delay. Contract:
`docs/hyprnux-login.md`, « Signing in with a finger ».

## Known gaps in this v1

- The Settings page uses plain `text`/`color` controls for the account,
  keyboard and background (no `users`/`keyboard-layouts`/`wallpapers` live
  sources yet, and no "use my current layout" button — those are
  hyprnux-settings' own tickets).
- The auto-login LUKS2 gate (`render-config`'s `disk_requires_typed_secret`)
  is exercised in `tests/test_autologin_gate.sh` against loopback devices;
  it has not been exercised against a real TPM2/FIDO2 enrollment.
- No VM bench yet (`docs/hyprnux-login.md`, "Testing", says what still needs
  a real GPU/logind/PAM stack to check).

## Tests

```
hyprnux-login/tests/run-tests.sh
```

Runs each `test_*.sh` in a throwaway `archlinux:base-devel` container
(`--name` unique per run, removed after). See `tests/README.md`.

# hyprnux-login

The Hyprnux login screen and the first-start assistant. The login screen is a Quickshell greeter on greetd, with its launcher, its PAM stacks, its polkit rule and its Settings page. The first-start assistant is a root engine and the greeter's wizard mode, which together create the first account of a new computer. This repository holds code and documentation only. The recipes that build its packages live in https://github.com/hyprnux/hyprnux-packages.

## What it holds

| Folder | What is in it |
|---|---|
| `hyprnux-login/` | The `hyprnux-login` package folder: the greeter (`greeter.qml`, `modules/greeter/`), the launcher and render-config script (`bin/`), the PAM stacks, the polkit rule, the systemd drop-ins, the account and folders, the Login Settings page (`settings.d/`), the author and administrator documentation (`docs/`) and the tests (`tests/`). |
| `hyprnux-firstboot/` | The `hyprnux-firstboot` package folder: the first-boot engine (a Rust crate: `src/`, `Cargo.toml`), its units and PAM service, the wire protocol and its documentation (`docs/`) and the tests (`tests/`). |
| `docs/` | The design notes for contributors: `hyprnux-login.md` (the login screen) and `first-boot-wizard.md` (the first-start assistant and its security model). |

The packages built from the two folders are `hyprnux-login` and `hyprnux-firstboot`. Their recipes sit in the recipes repository under the same names; they have no folder of their own here, because they are built from this code. The login screen borrows files of the shell package at build time (`makedepends`), and the shell is not part of this repository.

## Licenses

| What | License | License text |
|---|---|---|
| All the code, the scripts and the Settings page | GPL-3.0-or-later | `LICENSE-GPL-3.0` |

The recipes declare no other license. Each package folder keeps its own copy of the text, which its recipe installs.

## Build and test

The packages install with pacman from the Hyprnux repository, once it is added (next section). They are built from the recipes of [hyprnux/hyprnux-packages](https://github.com/hyprnux/hyprnux-packages), which expect the code of each folder beside the recipe. To work on the code alone:

```bash
# The login screen: the QML tests (they borrow the shell's folder: pass --shell DIR or set HYPRNUX_SHELL_DIR)
hyprnux-login/tests/run.sh

# The login screen: the package tests, in a throwaway container
hyprnux-login/tests/run-tests.sh

# The first-start engine
cd hyprnux-firstboot
cargo build --release
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --all
```

## Add the Hyprnux repository

Hyprnux has its own pacman repository, named `hyprnux-testing`. It is signed, so pacman can check every package. You add it once per machine, in three steps:

1. **Show the key and check the fingerprint.** Get the repository key and look at it:

   ```bash
   curl -fsSLO https://www.hyprnux.org/hyprnux.gpg
   gpg --show-keys hyprnux.gpg
   ```

   `pub` is the first line of the key's description; the line under it must read:

   ```text
   BF3FA18AE63F226028A83A2E3DA59F85B9821E2C
   ```

   That line is the key's fingerprint, its identifier. If yours is different, stop.

2. **Trust the key.** Tell pacman to trust it:

   ```bash wrap
   sudo pacman-key --add hyprnux.gpg
   sudo pacman-key --lsign-key BF3FA18AE63F226028A83A2E3DA59F85B9821E2C
   ```

3. **Add the repository to `pacman.conf`.** Add this to `/etc/pacman.conf`, above the line `[core]`. Hyprnux's own packages are found first, because pacman takes a package from the first repository that has it.

   ```ini
   [hyprnux-testing]
   SigLevel = Required DatabaseRequired
   Server = https://repo.hyprnux.org/$repo/os/$arch
   ```

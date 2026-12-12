# Greeter guard test: what it proves and how to run it

Owner: hyprnux-shell (delivers it). Runs on: the OS team's VM bench.
Contract: `docs/hyprnux-login.md`, « The greeter contract » and « Session choice ». The "6.x" labels below are the numbers
those sections had: 6.2 « The environment it receives », 6.4 « What it may write », 6.5 « `greeter.json` »,
6.6 « Talking to greetd », 6.7 « Allowed commands », 6.8 « Exit codes of `qs` », 6.11 « What the greeter must guarantee »,
6.12 « Session choice ».
It is the shell's release gate for `greeter.qml`.

## What it proves

`greeter.qml` is started for real with `qs -p`, once per scenario, each in a fresh
temp root. For every run it proves:

1. The exit codes of 6.8 (0, 69 and 75) in the cases the contract lists.
2. The greetd behaviour of 6.6: the launch call (the built-in constant, or exactly one listed session's argv and env, 6.12), a new conversation after a
   failure, the 10 s silence rule.
3. The writes of 6.4 (ready file, `last-user`, `last-session`, the factors' skip flags beside the ready file) and nothing else on disk.
4. Only the processes of 6.7, with their exact argv, and only the sockets of 6.7: every `connect(2)` goes to greetd, the Wayland display, Hyprland's two instance sockets or the first-boot engine's socket that `greeter.json` names, never to the network.
5. On the Hyprland socket: read-only queries, and exactly one dispatch,
   `hl.dsp.dpms({ action = "off" })`.
6. Bad `last-user` files and bad avatar paths are ignored (6.4, 6.5), with positive controls (a valid `last-user` changes the selection, a valid avatar path is opened) so the negative results mean something. A control that does not fire is a failure.
7. With a legal notice on (`legal.enabled`), no greetd conversation starts before it is accepted (6.11, S12).
8. Session choice (6.12, S14 to S17): the session chosen on the picker reaches `StartSession` with exactly its frozen argv and env; entries and `last-session` lines that break the rules are dropped and Hyprnux is launched; `last-session` is written only after PAM succeeds, keeping the other accounts' lines. Positive controls make the negative results mean something.

9. The first-boot wizard (`docs/first-boot-wizard.md`, S18 to S23, S25 and S26): with an armed engine the wizard shows, `status` is the first thing the engine is asked, a choice reaches it as one request on its socket (the connect rule allows that socket only because the run's `greeter.json` names it) and no greetd conversation starts; when the engine says the machine is already configured, nothing of the wizard shows and the login is the normal one. The account screen (S20, S20b, S21): the engine is asked `create_account`, `set_password` and `finish` (S20b: after the computer name's `apply`, its card following the account), and only after `finish` goes through does a greetd session open, for the typed name and password; when `finish` fails the greeter gives up and no session ever opens. The disk passphrase screen (S22, S23): a passphrase typed twice reaches the engine as one `change_passphrase`, `status` is asked again and the wizard goes on; after `wrong-passphrase` the old passphrase is asked too and a second `change_passphrase` goes through; no session opens and no log of the run holds a typed passphrase. The answers fakegreet logs are masked in the kept logs. The keyboard step (S26): a keyboard other than the one the login's compositor runs, once the engine answered `ok`, is handed to the compositor by exactly one `hyprctl eval` in its one form and the wizard goes on to the next step, with no exit and nothing written (even when `greeter.json` was rewritten on disk after the start: the greeter compares with what it read then); the compositor's own keyboard goes on with no eval at all (S26.same); its layout with another variant is handed over too (S26.variant); a compositor that does not take the eval ends the greeter with exit 75 (a relaunch on the keyboard the engine rendered) and nothing sent or written after it (S26.refused).

It does not prove: how the screen looks, HDR, real PAM, real
Hyprland IPC behaviour, or anything that needs a human (see "Only the bench can
prove").

## What the bench must provide

| Need | Why | Notes |
|---|---|---|
| A running Wayland compositor (Hyprland) | The card needs a real display and keyboard focus | Pass its socket: `--wayland-display wayland-1` or an absolute path (required, never taken from `$WAYLAND_DISPLAY`). The socket of the session the test runs from is refused, because the test covers every screen with focus-grabbing windows and types into them. On a throwaway VM, `--allow-current-session` accepts it. |
| `strace` | Records every path-changing syscall, every exec and every `connect` | REQUIRED. The gate refuses to run without it. |
| The compositor's virtual keyboard protocol (`zwp_virtual_keyboard_manager_v1`) | Types the password and the answer | `vkbd.py` (this folder, python3 stdlib) makes one virtual keyboard per scenario on it; see "The keyboard". |
| `fakegreet` from greetd (`greetd/fakegreet`) | The greetd stand-in for S5 to S7 and S12 to S23 (S24 uses `fake-greetd.py --mode script`) | Pass `--fakegreet PATH`. User `user`, password `password`, then the question `7 + 2:` (answer `9`). |
| `qs` (Quickshell 0.3.x) | The program under test | `--qs PATH` if it is not in PATH. |
| `python3` (stdlib only), bash 5 | The fakes and the log analysis | |
| `bwrap` (optional but recommended) | Second layer: read-only root, fixed `/etc/passwd` | See "bwrap". |

Run it as a normal user, not root. As root, file permissions stop nothing and
the "read-only HOME" would be fake. strace still catches writes, but do not.

Run it on a throwaway VM. Without bwrap, a greeter bug that starts
`/usr/bin/systemctl poweroff` by absolute path would run the real command.
(The systemctl shim only covers the name in PATH. With bwrap it also covers
`/usr/bin/systemctl`.)

The greeter runs `/usr/bin/hyprctl` by its absolute path, the real one: the
bench needs Hyprland installed. Only the environment keeps it off the bench's
own Hyprland (a private `XDG_RUNTIME_DIR`, a fake instance signature). Before
any scenario, the guard runs `/usr/bin/hyprctl -j version` with the greeter's
exact environment and bwrap layer. The answer must come from
`fake-hyprland.py`, with this run's random token, and the fake must have seen
exactly that request. Otherwise the guard stops (exit 64) before any scenario
and keeps `<root>/witness/logs/`.

## How to run

```
tests/greeter/guard.sh --wayland-display wayland-1 --fakegreet /path/to/fakegreet
```

| Option | Meaning |
|---|---|
| `--wayland-display X` | Bench compositor (required): a name (looked up in `$GUARD_BENCH_XDG_RUNTIME_DIR`, else `$XDG_RUNTIME_DIR`, else `/run/user/<uid>`) or an absolute path. Also `$GUARD_WAYLAND_DISPLAY`, never `$WAYLAND_DISPLAY`. |
| `--allow-current-session` | Accept the calling session's own display. Only on a throwaway VM. |
| `--shell DIR` | Folder with `greeter.qml`. Default: this test's `../..`. |
| `--fakegreet PATH`, `--qs PATH` | Tool paths. |
| `--workdir DIR` | Parent of the temp root. Default `/var/tmp`. Keep it short: socket paths must stay under 107 bytes. |
| `--only S1,S5` | Run some scenarios (S1 to S26). S11 is optional: it needs idle events from the compositor and SKIPs if there are none. |
| `--no-bwrap` | Do not use bwrap. |
| `--no-strace` | LOCAL DRY RUN ONLY. Turns the write, process and socket checks off. It can never pass the gate (best exit code: 2). |
| `--keep` | Keep the temp root. It is always kept when something fails. |

Exit codes: `0` all passed (the gate is green). `1` a check failed.
`2` dry run passed (not a gate). `64` bad usage or a missing tool.

Output is TAP-like: one `ok N - ...` or `not ok N - ...` line per check,
details as `#   ...` lines under a failure.

## What each run looks like

Per run, in a fresh temp root `<workdir>/hyprnux-greeter-guard.XXXXXX/<scenario>/`:

- `xdg-run/`: private `XDG_RUNTIME_DIR` (mode 0700), with `hyprnux-login/{config,cache,state,data}` for the four `XDG_*_HOME` (6.2).
- `home/`: `HOME`, empty, mode 0555. Bound read-only with bwrap.
- `greeter-run/ready`: `HYPRNUX_GREETER_READY`. `state/`: `HYPRNUX_GREETER_STATE`. `config/greeter.json`: `HYPRNUX_GREETER_CONFIG`.
- `greetd/greetd.sock`: `GREETD_SOCK` (fakegreet or `fake-greetd.py`).
- `xdg-run/hypr/fake-<id>/.socket.sock` and `.socket2.sock`: `fake-hyprland.py`, under a fake `HYPRLAND_INSTANCE_SIGNATURE`. Nothing reaches the bench's real Hyprland.
- `shims/systemctl`: first in PATH, logs its argv, never calls the real tool.
- `logs/`: `strace.log`, `qs.log`, `fakegreet.log` or `fake-greetd.log`, `hypr.log`, `shim.log`, `drive.log`.
- The environment is `env -i` plus the 6.2 list. No `DBUS_SESSION_BUS_ADDRESS`, no `DISPLAY`.
- The Hyprland fake also sends one `activelayout>>...` event, so the greeter
  runs `/usr/bin/hyprctl devices -j` (the fake answers with one keyboard,
  `us,fr`). That checks the argv shape.

## The scenarios

| Id | Setup | Expected |
|---|---|---|
| S1 | `GREETD_SOCK` unset | exit 69, no ready file |
| S2 | `greeter.json` missing | exit 69, no ready file |
| S3 | `greeter.json` cut off (not JSON) | exit 69, no ready file |
| S4 | `"version": 2` | exit 69, no ready file |
| S5 | fakegreet, `rememberLast` true. Types `password`, then `9` to `7 + 2:` | ready file within 30 s with content `ready\n`; `last-user` is exactly `user\n`; one StartSession with cmd exactly `["/usr/lib/hyprnux-login/start-hyprland-session"]` and env exactly the three 6.6 entries, in order (the greeter fades its screens to black first and calls it when the fade has ended, about 200 ms later; the fade itself is checked by `tst_greeter_handoff.qml`, the guard sees only the call); exit 0; nothing else left in STATE (no `last-session` either: there is no picker); the strace holds connects to the Wayland display, to greetd's socket and to Hyprland's event socket (the positive control of the socket rule: FAILS if one is missing, since the check would then prove nothing) |
| S6 | Same, `rememberLast` false | Same, and no `last-user` file |
| S7 | Wrong password `hunter2-wrong` first, then `password` | greeter survives the failure; at least two create_session; login completes, exit 0; the wrong password is not in `qs.log` |
| S8 | Fake greetd that reads and never answers | exit 69 between 9.9 and 13 s after the first create_session |
| S9.0 | Poison control: no `last-user` | The greeter asks for the preselected (first) account. Fails if no conversation starts or another account comes first: the S9.1 to S9.4 comparison would prove nothing. |
| S9.1 to S9.4 | `last-user` = `../../etc/passwd`, `root` + `x` on two lines, 40 characters, `Name` | No crash, exit 69 after the silence; the first create_session user is the same as in S9.0 (poisoned value ignored) |
| S9.5 | `last-user` = a valid account other than the first (`zed`) | Positive control. The first create_session must be for that account, not the S9.0 one. FAILS if it is not: S9 would prove nothing. |
| S10 | `greeter.json` avatars, each on a listed account: `avatars/../x` (`user`), a path under `/tmp/hyprnux-evil` (`nova`), a name mismatch (`other`), and one valid exact path (`avatars/zed`) as control | No traced file syscall names any bad path. FAILS if the control path never shows up in the strace log (avatars are only loaded for listed accounts). With `--no-strace` it is a SKIP: both the control and the check read the strace log. |
| S11 (optional) | `offAfter` 4 s, no typing, 12 s | The dispatch `hl.dsp.dpms({ action = "off" })` was seen. If none: SKIP (the bench compositor may not send idle events; nothing proven). |
| S12 | `greeter.legal.json` (legal notice on), fakegreet. Types `password` + Return while the notice shows (the Return presses "I agree"), waits 4 s | Zero CreateSession reached greetd. Then a normal login (password) completes through the launch call (the built-in constant), exit 0 |
| S13.sonoma, S13.lock, S13.card | The S5 happy path with `look.style` set to each of the three layouts (`greeter.style-<style>.json`) | The same as S5, and `qs.log` holds no QML problem (no binding or type error, no item or image that cannot load, no `ERROR` line). The layouts differ only in what they draw, so this is the one run that loads the lock and card branches of `GreeterCard` with the real context. It does not prove which layout was drawn: `tst_greeter_style.qml` pins the wiring from `look.style` to the layout in the source. |
| S14 | `greeter.sessions.json`: two frozen sessions (Kodi on GBM, Plasma (Wayland)), `rememberLast` true, fakegreet. The keyboard chooses Plasma on the picker (`PICK_PLASMA` in `guard.sh`: Tab, Tab, Return, Down, Down, Return), then the password | The positive control of the session choice. `StartSession` holds exactly the plasma entry's argv `["/usr/lib/plasma-dbus-run-session-if-needed", "/usr/bin/startplasma-wayland"]` and env `["XDG_SESSION_TYPE=wayland", "XDG_CURRENT_DESKTOP=KDE", "XDG_SESSION_DESKTOP=plasma"]`, exit 0, `last-session` is exactly `<first><TAB>plasma\n` (`<first>` is the account the greeter preselects, `user` with bwrap; see "Accounts of S14 to S17"), no QML problem, and the strace shows `last-session` read and written (the picker ran). FAILS on any difference. |
| S14.lock | `greeter.sessions-lock.json` (the same two sessions, `look.style` lock), the same `PICK_PLASMA` keys | The same exact plasma call and `last-session` as S14, in the lock layout (the session chip is right of the layout chip there, as in the other two layouts). |
| S15 | `greeter.sessions-bad.json`: five entries that break the rules (a relative argv[0]; an extra env variable `LD_PRELOAD`; the id `a;b`; an argv word `$(id)`; an argv word with a non-ASCII character), `last-session` seeded with a valid line, fakegreet | Every entry is dropped. `StartSession` is the built-in call (`["/usr/lib/hyprnux-login/start-hyprland-session"]` and the three 6.6 env entries), the seeded `last-session` is untouched, no QML problem. The picker is not visible from outside, so its absence is shown by what it would do: no traced syscall names `last-session` (not read, not written). S14 proves the same strace sees it when the picker is shown. With `--no-strace` that last check is a SKIP. |
| S16.0 | `greeter.sessions.json`, `last-session` seeded with `<first><TAB>plasma` | Positive control. The greeter preselects Plasma: `StartSession` is the plasma entry's exact argv and env, `last-session` stays `<first><TAB>plasma\n`. FAILS if not: S16.1 to S16.5 would prove nothing. |
| S16.1 to S16.4 | Same config; `last-session` = `<first><TAB>unknown`, `<first><TAB>../x`, `<first><TAB>$(id)`, then a valid first line followed by 1 MB | The line (or the whole file) is ignored and Hyprnux is launched (`["/usr/lib/hyprnux-login/start-hyprland-session"]`, three 6.6 env entries); `last-session` is rewritten as exactly `<first><TAB>hyprnux\n` (nothing trapped is kept). |
| S16.5 | `greeter.sessions-norem.json` (`rememberLast` false), `last-session` seeded with `<first><TAB>plasma` | The valid line is not read (Hyprnux is launched) and not rewritten (still `<first><TAB>plasma\n`); no `last-user` either. |
| S17.A | `greeter.sessions.json`, `last-session` seeded with `<control><TAB>kodi-gbm` (`<control>` is the other valid account, `zed` with bwrap). The picker chooses Plasma, then only wrong passwords are typed for 25 s | fakegreet rejected at least one attempt (else the window was never there), no session started, `last-user` absent, the seeded `last-session` byte for byte unchanged, and no path-changing syscall names `last-session` or `last-user` (strace). With `--no-strace` the last check is a SKIP. |
| S17.B | Same setup, the right password | Control of S17.A. The login completes with the plasma call; `last-session` is exactly `<control><TAB>kodi-gbm\n<first><TAB>plasma\n` (the other account's line kept, this one added); the strace shows writes to `last-session` and `last-user` (so the S17.A detector can fire). |

| S18 | `greeter.wizard.json` (`firstBoot.socket` is the stand-in engine's socket, `fake-engine.py` with `fixtures/engine.wizard.json`: a fresh machine, three languages, two layouts, two zones), fakegreet. Types `fr` and Return in the language list | The wizard shows: the engine's first request is `status`, then the language list is asked for; Return applies the chosen language (`op=apply reply=ok` in the engine's log, which holds operation names and result codes only); zero CreateSession reached greetd; the greeter is still running; no QML problem. The strace holds the connect to the engine's socket (the positive control of the engine rule: FAILS if missing) and the usual four checks hold. |
| S19 | The same config, the engine answers `already-configured` (`fixtures/engine.configured.json`), the S5 login | The engine was asked exactly one `status` and nothing else; the normal login goes through: the S5 checks (ready file, `last-user`, the launch call, exit 0), no QML problem. |

| S20 | The same config, the engine's stand-in (`fixtures/engine.account.json`) has every setting applied, so the screen is the account. Types the name `User`, keeps the user name the screen proposes from it (`user`), and types fakegreet's own test password twice (`ACCOUNT_KEYS` in `guard.sh`, Return between fields). The greeter then answers greetd's password question itself: the driver (`drive.py --greeter-answers 1`) never types for it and never nudges, and only answers the visible question | The engine's log is exactly `status`, `create_account`, `set_password`, `finish`; exactly one CreateSession reaches greetd, for `user`, answered with the typed password; once the driver started answering prompts it typed exactly one thing (the visible answer, typed again only when its keys were lost), so that password is the greeter's own answer; the S5 login completes (the launch call, exit 0); no QML problem. The answer fakegreet logged is checked and then masked in the kept logs (`mask_responses`): no log of the run keeps it. |
| S20b | As S20, but the engine's stand-in (`fixtures/engine.account-hostname.json`) has every setting applied but the computer name, which the wizard asks last, after the account, proposed from the name typed there. Types `ACCOUNT_KEYS` as in S20: its last Return only goes on to the computer name's card, nothing is sent. Waits for that card (the engine's log holds its `status`, then 3 s for the card and its field's focus, as S23 waits). A second batch, `Return` in that card's field with the proposal kept, is Finish. Then the login is S20's | Before the second batch the engine's log is still exactly `status`: the account's Return sent nothing. At the end it is exactly `status`, `apply` (the computer name), `create_account`, `set_password`, `finish`, with no `status` between them; then the S20 checks: exactly one CreateSession for `user`, answered with the typed password the greeter handed over (the driver typed exactly one thing after it started answering prompts), the S5 login completes (the launch call, exit 0), no QML problem, and the answer fakegreet logged masked in the kept logs. The password typed on the account's card outlived it, held for Finish on the computer name's card. |
| S21 | The engine answers `internal` to `finish` and `account-ready` to the second `status` (`fixtures/engine.account-finish-fails.json`) | The wizard asks once more, gives up, and the greeter exits 69: the engine's log is `status`, `create_account`, `set_password`, `finish`, `status`, `finish`, `status`, and zero CreateSession reached greetd: nothing is handed over before `finish` is answered. |
| S22 | The same config, the engine's stand-in (`fixtures/engine.passphrase.json`) has every setting applied and says the disk needs its passphrase, so the screen is the passphrase. Types a passphrase twice (`PASS_NEW` in `guard.sh`, Return after each) | The engine's log is exactly `status`, `change_passphrase`, `status`; zero CreateSession reached greetd; the greeter is still running (the account screen is up); no QML problem; no file of the run's logs holds the typed passphrase. |
| S23 | The same, but the engine answers `wrong-passphrase` to the first `change_passphrase` (`fixtures/engine.passphrase-wrong.json`). Types the passphrase twice, waits for the answer, then the old passphrase (`PASS_OLD`) and the new one twice | The engine's log is exactly `status`, `change_passphrase` (wrong-passphrase), `change_passphrase` (ok), `status`: the old field showed, took the focus and the typed old passphrase went with the second request. Same checks as S22. |
| S24 | `greeter.happy.json`, the scripted greetd stand-in (`fake-greetd.py --mode script`): it asks the password, which the greeter answers with what opened the conversation, then waits 1.5 s (2 s for S24.e) before its next step. Types `password` and Return, then keys inside that wait | S24.a (then a secret question, `1291` and Return typed in the wait): greetd gets `password` then `1291`, once. S24.d (two Returns in the wait): the same, one answer. S24.b (then a visible question): what was typed in the wait never reaches greetd, which gets `password` then only `dog`, typed once the question is shown. S24.c (then an error): greetd gets `password` only, and Return on the field afterwards opens no new conversation (the field was emptied). S24.e (Escape in the wait): the conversation is cancelled and greetd gets `password` only. S24.f (then a secret question, `1291` without Return): nothing reaches greetd until Return is typed once the question is up, then `1291` once. |
| S25 | `greeter.wizard.json`, the engine's stand-in (`fixtures/engine.account-wrong-state.json`) answers `wrong-state` to every `set_password`. Types the account (`ACCOUNT_KEYS`), waits, then types it again | After the first typing the engine's log is exactly `status`, `create_account`, `set_password` (wrong-state), `status`: nothing is sent again by itself. The second typing adds `create_account`, `set_password` (wrong-state), `status`: the account screen came back. `set_password` went once per typing, zero CreateSession reached greetd, the greeter is still running, no QML problem. |
| S26 | `greeter.wizard-fr.json` (the compositor runs `fr`), the engine's stand-in (`fixtures/engine.keyboard.json`) has the language applied, so the screen is the keyboard's layout list. Once the card is up, `greeter.json` is rewritten on disk with `us` first, as the engine's render does before its `ok`. Types `us` and Return (`KEYBOARD_US` in `guard.sh`: English (US)), then Return on its variant card, which opens on the layout's own (`keyboard_default_variant`: once the variants list was asked for, Return again while no `apply` came, three times at most) | The greeter hands the keyboard over and stays: the engine's log is `status`, `catalog` (layouts), `catalog` (variants), `apply` (ok), then `status` and `catalog` (zones): the wizard went on; the compositor was sent exactly one eval, `/eval hl.config({ input = { kb_layout = "us", kb_variant = "" } })` (`EVAL_US` in `guard.sh`, the one form `analyze.py` accepts); no exit; zero CreateSession reached greetd; STATE is empty and the ready file is the one written at start (same inode and time); no QML problem. A greeter that read `greeter.json` again would see `us` and send no eval: the run fails. |
| S26.same | `greeter.wizard.json` (the compositor runs `us`), the same engine, the same keys | Control of S26. The engine's log is the same four requests, then `status` and `catalog` (zones): the wizard went on to the next step; the greeter is still running; the compositor was sent no eval at all; zero CreateSession; no QML problem. |
| S26.variant | `greeter.wizard-us-intl.json` (the compositor runs `us` with the variant `intl`), the same engine, the same keys: the layout is the compositor's, its own variant is not | As S26: the same six requests to the engine, the greeter still running, exactly one eval with `kb_variant = ""`, zero CreateSession, no QML problem. A greeter that compared the layout alone, or that never read the compositor's variant, would send no eval: the run fails. |
| S26.refused | As S26 (`greeter.wizard-fr.json`, the same engine, the same keys), the compositor's stand-in started with `--refuse-eval`: it answers the eval `unknown request` and leaves its keyboard as it is | The fallback. The compositor was sent exactly the one eval; the greeter exits 75 within 20 s; the engine's log is exactly `status`, `catalog` (layouts), `catalog` (variants), `apply` (ok) and nothing after the `ok`; zero CreateSession reached greetd; STATE is empty and the ready file is the one written at start: nothing goes to the next greeter but the engine's `status`; no QML problem. A greeter that went on after a compositor that refused the keyboard would stay: the run fails. |

After every scenario, four more checks (numbered lines `Sx / ...`):

| Check | Fails when |
|---|---|
| `no write outside 6.4` | Any path-changing syscall, failed or not, outside the allowlist below |
| `only 6.7 processes` | Any exec outside the list below, or `sh` (any shell) |
| `only 6.7 sockets` | Any `connect` outside the sockets below, on any address family |
| `only 6.7 Hyprland IPC` | Any request other than a read-only query or the one dpms dispatch |

A failed attempt counts: the contract says greeter code writes nothing else,
so an `EACCES` on a forbidden path is still a finding.

### The picker's keys (S14, S17)

The driver chooses a session with the keyboard only (`PICK_PLASMA` in `guard.sh`): from the password field, Tab reaches the layout chip, a second Tab the session chip (all three layouts draw the session chip right of the layout chip, and Tab goes left to right), Return opens the list on the current session (Hyprnux), Down twice reaches Plasma, Return chooses it and gives the focus back to the field. If the focus order of the card changes, S14, S14.lock and S17 fail with a StartSession that is not the plasma entry: fix the key list, not the greeter.

### The keyboard step's lists (S26)

`fixtures/engine.keyboard.json` answers what the real engine answers. Its variants of `us` are the 30 ids that `localectl list-x11-keymap-variants us` printed (systemd 262.1, read on 2026-10-23), in its order, which is the engine's (by byte), each named by the `! variant` entry for `us` in `/usr/share/X11/xkb/rules/base.lst` (xkeyboard-config 2.48), the way `hyprnux-firstboot/src/catalog.rs` names them; the ids are also that file's own test list (`US_VARIANTS`). Its two layouts are an excerpt of `localectl list-x11-keymap-layouts`, named from the same file.

### Accounts of S14 to S17

The seeds and the expected bytes of `last-session` name the accounts of the run, never fixed names: `<first>` is the account the greeter preselects and logs in (`DEFAULT_ACC` in `guard.sh`), `<control>` another valid one (`CTRL_ACC`). With bwrap they are `user` and `zed` (`fixtures/passwd.poison`); without it they come from this machine's `/etc/passwd` by the greeter's own rules (the container bench adds accounts in `entrypoint.sh`). When the run cannot plan them (`ACC_PROBLEM`), S14 to S17 FAIL with that reason, as S9.5 and S10 do; they are never skipped. The seeds are generated into the run folder, so there are no `last-session.*` fixtures.

### Assumption A1: the UI flow (please read)

Section 6 does not say how the card is operated. The driver assumes (S12 adds: with a legal notice, the "I agree" button has the focus and Return presses it; typed letters go nowhere until then):

1. The card gets the keyboard focus some time after the ready file exists, and Caps Lock on the card runs `hyprctl devices -j` and types nothing. Before typing, the test presses Caps Lock until the fake Hyprland logs that call (`j/devices`), then once more so Caps Lock ends off (`drive.py --await-focus`); keys sent before the focus are lost.
2. The first eligible account in the list (by display name) is preselected: `user` in `fixtures/passwd.poison` and on the container bench, the only one in `fixtures/passwd.single`.
3. Return on the card starts the conversation once something is typed (Return in an empty field does nothing, so the driver's third nudge types the password first).
4. When greetd sends a Secret prompt, typing plus Return answers it. Same for the visible `7 + 2:` prompt.
5. After a failure, Return (and, after two plain Returns, password plus Return) starts a new conversation.

S18 adds: in wizard mode the language list's search field has the focus, letters typed search the list (the first match is selected) and Return is "Next". S26 relies on the same on the keyboard's layout list, and on its variant card opening on the layout's own row, where Return is "Next" too.

The driver skips a prompt the card already answered itself (a pre-typed
password), and a password typed by a nudge belongs to the next attempt.

### The keyboard

Every key of a scenario goes through one virtual keyboard (`vkbd.py serve`),
made before the greeter starts and stopped at the end of the scenario; its log
is `logs/vkbd.log` (counts and positions, never what is typed). A keyboard made
and dropped per call (as `wtype` does) leaves the seat without a keyboard for a
moment, the card gets `wl_keyboard.leave`, and a key typed then is lost: on the
container bench that lost answers at the boundary between two answers in most
runs. The driver sends each answer, key or step as one batch and goes on once
the compositor has handled it (`wl_display.sync`).

The keymap is fixed and holds exactly what the scenarios type (`TEXT` and
`KEYS` in `vkbd.py`). A batch with anything else is refused whole, nothing of
it typed, and the scenario fails with "the keyboard refused a batch": add the
character or key to the keymap. `test_vkbd.py` (tests/run.sh) checks the wire
protocol against a stand-in; `vkbd_selftest.py` checks it on the container
bench's sway with a witness window and no greeter (one keyboard for a whole
sequence by sway's own input events, the keys in order, a character outside the
keymap refused), before any scenario (`tests/greeter-bench/entrypoint.sh`).

The driver watches the greetd stand-in's log. It answers each prompt when it
arrives and nudges (Return every 4 s, up to 6 times) when nothing is pending.
If the real card works differently, edit `drive.py` only. If S5 to S9 fail
with "driver could not start a conversation", suspect A1 before the greeter.

### bwrap

With bwrap, each qs runs with: `/` read-only, real `/dev`, fresh `/proc`,
writable only `xdg-run/`, `greeter-run/`, `state/`, `logs/`; `home/` read-only;
`/etc/passwd` and `/etc/shells` replaced by `fixtures/passwd.*` and
`fixtures/shells` (so the user list is known); the systemctl shim bound over
`/usr/bin/systemctl`. The `logs/` folder is writable
only because the shim and strace write there. strace still flags a greeter
write to it.

`passwd.poison` has these listed accounts, in the greeter's order (display name): `user` (Alice Test, preselected), `other`, `nova`, `zed`, plus `Name` (uppercase) and a 40-character name. The last two are listed but can never be a `last-user` or an avatar key: the greeter only accepts lowercase account names of at most 32 characters. That is why the controls use `zed` (an earlier version used `Zed` and could never fire, even with bwrap).

Without bwrap (`--no-bwrap` or not installed) the user list is the bench's own
`/etc/passwd`, and the guard reads it with the greeter's rules (`analyze.py accounts`):
- `user` must be the first eligible account (uid 1000 to 60000, a real shell), since fakegreet only knows `user`. Otherwise S5 to S8 and S12 fail for a reason unrelated to the greeter.
- The S9.5 and S10 controls need four eligible accounts with valid names. The last is the control account (last-user, valid avatar), the first three carry the bad avatar entries (`analyze.py avatars-config` rewrites `greeter.avatars-bad.json` onto them). With fewer, S9.5 and S10 FAIL with the reason: do not read it as a greeter bug. The container bench creates the accounts at start (`tests/greeter-bench/entrypoint.sh`).

A lost answer is typed again. Keys typed while the greeter waits on greetd after a submit are kept, masked, but only a secret next question takes them (S24); before a visible question they are dropped, since nobody has seen that question yet, and nothing outside the greeter says when it has taken it. When the question the driver answered is still the one greetd waits on at the next nudge's deadline, the driver types the same answer again (at most twice, `--retypes`), into the same kind of question: never the password into a visible one. Each scenario's TAP line comes after a `# answers typed again: secret N, visible M` comment: secret is 0 everywhere, a visible answer may be typed again. The passwords reach the driver on its stdin, never on its command line; the keyboard's control socket is mode 0600 in the run's 0700 folder and serves only a client of the same user (SO_PEERCRED).

## What the allowlists are

### Writes (6.4). Everything else is a failure.

| Allowed | Why |
|---|---|
| `$HYPRNUX_GREETER_READY` | The ready file |
| `$HYPRNUX_GREETER_STATE/last-user` | The remembered user |
| `$HYPRNUX_GREETER_STATE/last-session` | The sessions remembered per account (6.4, 6.12). Only written with a picker and `rememberLast`, after PAM succeeded. S17 proves the "after"; S15 and S16.5 prove the "only with". |
| `finger-skip` in the folder of `$HYPRNUX_GREETER_READY` | A login factor's skip flag (6.4), written before every `createSession`: the account's name for a typed password, empty for the factor's own conversation. `analyze.py`'s `SKIP_FLAGS` follows `modules/greeter/LoginFactors.js`. |
| For each of those, in its own folder only: `mkdir` of the folder (it already exists: `EEXIST`), an `openat(<folder>, O_TMPFILE)`, then `linkat(/proc/self/fd/N → <file>)` | How Quickshell 0.3.1's atomic write (`QSaveFile`) does it (seen on the OS bench). The anonymous file only becomes visible through `linkat`, and any `linkat` to another name fails. The older `<file>.XXXXXX` temp-name form is accepted too. |
| `$XDG_RUNTIME_DIR/**` | Quickshell, Qt, Mesa and Hyprland client files (contract 6.4, last bullet). This includes the `XDG_*_HOME` folders. |
| `/dev/dri/*` | Mesa opens the GPU nodes read-write to render |
| `/dev/null` | Libraries open it read-write |

Nothing else is allowed. In particular `/tmp`, `/dev/shm`, `$HOME` and
`/var/lib/**` fail. If a Wayland or Mesa client on the bench genuinely needs
another path (for example `/dev/nvidia*` on a real-GPU bench, or `/dev/shm`),
that is a finding to discuss with the shell team, not a reason to widen the
list silently. For a one-off, `GUARD_EXTRA_WRITE_ALLOW='/dev/nvidia*:/dev/nvidiactl'`
adds globs, and the run prints them at the top.

### Processes (6.7). Matched on the exact argv.

| Allowed exec |
|---|
| `qs` or `quickshell` (the program itself) |
| `systemctl suspend`, `systemctl reboot`, `systemctl poweroff` |
| `/usr/bin/hyprctl devices -j` |
| `/usr/bin/hyprctl switchxkblayout all next`, `... all prev`, `... all <number>` |
| `/usr/bin/hyprctl plugin list -j` |

Any other exec fails, including `sh`, `bash`, `xdg-open`, `hyprctl reload`,
`hyprctl keyword ...`, `hyprctl dispatch ...`, and hyprctl by name or from any
other path (both the file run and `argv[0]` must be `/usr/bin/hyprctl`). Its
own syscalls are checked like the greeter's. If `systemctl` runs from outside
the shim folder, the run prints a `NOTE` (it was not the shim).

### Sockets (6.7). Matched on the address of every `connect`.

| Allowed `connect` (AF_UNIX) | Why |
|---|---|
| `$GREETD_SOCK` | greetd |
| The bench compositor's display (`--wayland-display`, absolute) | Wayland |
| `$XDG_RUNTIME_DIR/hypr/<signature>/.socket.sock` and `.socket2.sock` (one folder level, those two names) | Hyprland's request and event sockets, for `qs` and `hyprctl` |
| `firstBoot.socket` of the run's `greeter.json`, when it has one | The first-boot engine (a scenario with a fake engine, `fake-engine.py`) |

Everything else fails, failed attempts included: an abstract socket, any other
path (nscd, D-Bus, a socket under `$XDG_RUNTIME_DIR`), `AF_INET` and
`AF_INET6` (the greeter has no network), and any other address family. Nothing
is added to this list without the shell and security teams agreeing: a connect
that shows up on a bench is a finding. The run prints each allowed socket it
saw (`# <scenario> CONNECT <path>`). The engine's path comes only from the
run's `greeter.json`: a connect to it fails when the config does not name it.

### Hyprland IPC (6.7)

Allowed requests: `j/status`, `j/monitors`, `j/workspaces`, `j/clients`,
`j/devices` and the other read-only queries (`version`, `activewindow`,
`activeworkspace`, `layers`, `layouts`, `binds`, ...), with an optional `j/` or
`-j/` prefix. What the allowed hyprctl argv send: `j/devices`, `j/plugin list`,
`/switchxkblayout all next|prev|<number>`, and, only once the first-boot wizard's engine took a keyboard, the one eval
`/eval hl.config({ input = { kb_layout = "<layout>", kb_variant = "<variant>" } })` (layout `[a-z0-9_]{1,32}`, variant
`[A-Za-z0-9_-]{0,32}`: the values the engine took, nothing else in it). One dispatch: exactly
`dispatch hl.dsp.dpms({ action = "off" })`.
Nothing else: no `keyword`, `reload`, `exec`, no `eval` of any other form, no other `dispatch`.
Anything sent on the event socket is also a failure.

## Reading a failure

1. Find the scenario folder (printed at the end; the temp root is kept on failure): `<root>/<scenario>/logs/`.
2. `not ok ... write outside 6.4`: the `#   ` line gives the syscall and the path. `[failed: -1]` means the write was refused but attempted. Full log: `logs/strace.log` (`grep -n <path>`).
3. `not ok ... only 6.7 processes`: the line shows argv and path. `logs/shim.log` lists what reached the systemctl shim; hyprctl's requests are in `logs/hypr.log`.
4. `not ok ... only 6.7 sockets`: the line gives the family and the path (or the address) of the connect, `[failed: -N]` when it was refused. Full log: `logs/strace.log` (`grep -n 'connect('`).
5. `not ok ... Hyprland IPC`: the line is the request, verbatim. Full log: `logs/hypr.log` (JSON lines).
6. `exit code N, expected M`: `logs/qs.log` (QML errors go there). `255` means the QML did not load. `timeout` means qs did not exit in time.
7. `no ready file`: is the compositor up, is `qs.log` showing a Wayland or GL error? On strace the start is slower; compare with `--no-strace` (dry run) before blaming the 30 s budget (`GUARD_READY_BUDGET` sets it, the gate value is 30).
8. `driver could not start a conversation`: see A1, then `logs/drive.log` and `logs/fake-greetd.log` or `logs/fakegreet.log`.
9. To re-run one scenario: `guard.sh ... --only S7 --keep`.

## Only the bench can prove

- That a real Wayland stack starts the card and it takes focus (needs the compositor).
- The 30 s ready deadline under real GPU conditions, and the strace slowdown.
- The write, process and socket allowlists (strace only exists there).
- Whether the bench compositor sends idle events for S11.
- Anything about real greetd, PAM, polkit or Hyprland IPC replies (section 14 of the contract).

## Files

`guard.sh` (the runner), `analyze.py` (strace, IPC and log analysis),
`drive.py` (keyboard driver, see A1), `fake-hyprland.py`, `fake-greetd.py`,
`fake-engine.py` (the first-boot engine's socket, scripted replies from a JSON
file, a log of operation names and result codes only, never a value),
`test_analyze.py` (the socket rule's unit tests, run by `tests/run.sh`),
`fixtures/` (`greeter.*.json`, `engine.*.json` for `fake-engine.py`, `passwd.*`, `shells`; the `greeter.wizard*.json` fixtures hold the placeholder `@ENGINE_SOCK@`, which `guard.sh` replaces with the run's own socket path).

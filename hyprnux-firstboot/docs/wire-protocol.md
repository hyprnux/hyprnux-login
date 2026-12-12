---
title: Wire protocol
audience: internal
---

# Wire protocol: greeter to engine

The reference for the greeter's socket client and for the engine's request
parser (`src/wire.rs`). The design and the security model are in
`docs/first-boot-wizard.md`; this file is only the format.

## Transport and framing

- One unix stream socket, `/run/hyprnux-firstboot/wizard.sock`. The engine
  accepts one connection at a time. Another client that connects meanwhile
  waits up to half a second for the one being served to end (a client that
  closes a connection and opens the next at once is served), then gets one
  `busy` error line and is closed. The engine asks the kernel for the
  uid of the peer; a peer whose uid is not the greeter's is closed with no
  reply.
- One JSON object per line, UTF-8, `\n` at the end. A request is at most 4096
  bytes without its newline. A reply is at most 256 KiB without its newline; a
  reply that would be longer is `internal` instead.
- A request line over 4096 bytes, or a key or a value over its limit, gets
  `invalid-request` and the connection is closed: the engine cannot tell where
  the next request starts. Any other refused request gets its error, and the
  connection stays open for the next request.
- Requests and replies alternate: one reply per request, in order. A
  connection may carry several requests; the engine drops one that sends
  nothing for 60 s, without a reply. A last line cut short by the end of the
  connection gets no reply. The simplest client connects, sends one request,
  reads one line and closes.

## Requests

A request is ONE flat JSON object whose values are ALL strings (a number, a
boolean, `null`, an array or an object anywhere is `invalid-request`). The key
`op` selects the operation; the other keys are exactly the ones listed here,
no more (an unknown key is refused), no fewer, no key twice. Keys are at most
32 bytes and values at most 1024 bytes once unescaped. Escapes `\" \\ \/ \b \f
\n \r \t \uXXXX` (surrogate pairs for characters outside the basic plane) are
accepted.

| `op` | Other keys | Meaning |
|------|-----------|---------|
| `status` | none | Phase, applied steps, account waiting, prefills. |
| `catalog` | `kind` = `languages`, `layouts` or `zones`; or `kind` = `variants` with `layout` | One list at a time. |
| `apply` | see below | Apply one setting. |
| `change_passphrase` | `new`; optional `old` | Replace the disk passphrase on every LUKS device of `/etc/crypttab`. |
| `create_account` | `name`, `full_name` (may be `""`) | Create the first account, locked. |
| `set_password` | `password` | Set and verify the new account's password. |
| `finish` | none | Close the first boot. |

`apply` takes `step` and then, by step:

| `step` | Other keys |
|--------|-----------|
| `language` | `value` (a locale name) |
| `keyboard` | `layout`; optional `variant` |
| `timezone` | `value` (a zone name) |
| `hostname` | `value` |

(`step` = `passphrase` is not an `apply`: it has its own operation.)

A successful `apply` is `{"ok":true}`. A `language` or `keyboard` apply can
take many seconds (the locale is generated; the login screen is rendered
again), so a client waits for the reply without a short time limit. A value the
system does not list is `invalid-value`; a program that fails is `internal`.
While the phase is `fresh`, `apply` may be sent again, with the same value or
another, any number of times.

A `keyboard` apply sets the layout (`localectl set-x11-keymap`, which also
derives a console keymap from systemd's table: the legacy 7-bit `de` and `fr`),
then the console keymap the engine's own table (`data/console-keymaps`) gives
for the layout and the variant (`localectl --no-convert set-keymap`), then
renders the login screen. A layout the table has no row for keeps the keymap
`localectl` derived. A keymap `localectl` refuses (kbd does not ship it) is one
line in the journal and no error: the layout is set.

A successful `create_account` is `{"ok":true}`: the account exists, locked,
and the phase is `pending-password`. The shell, the groups and the uid are the
engine's choice. `already-configured` means an account exists on the machine
already; `name-taken` means an account, a group, a home directory or a mailbox
of that name exists (a home directory is never reused, so that removing a
half-made account can only delete what the engine made).

A successful `set_password` is `{"ok":true}` and the phase is `account-ready`:
the password is set, checked once through the login, and flushed to the disk
before the phase changes. `wrong-state` is
also the answer when the account the state names is gone, or was only half made
by a cut inside `useradd` (it is then removed, and the password is not used):
the phase is then `fresh` again, so the client sends `status` and asks the
account screen again.
`internal` after a login that refused the new password means the account was
removed and the phase is `fresh` again, unless the removal failed too: the
account then stays and the phase stays `pending-password`. Either way the client
sends `status` and goes by its answer. `internal`
followed by the end of the connection means the engine has ended: the client
reconnects (the engine starts again on connect) and sends `status`.

Examples, one per line:

```
{"op":"status"}
{"op":"catalog","kind":"zones"}
{"op":"catalog","kind":"variants","layout":"fr"}
{"op":"apply","step":"language","value":"fr_FR.UTF-8"}
{"op":"apply","step":"keyboard","layout":"fr","variant":"oss"}
{"op":"apply","step":"timezone","value":"Europe/Paris"}
{"op":"apply","step":"hostname","value":"ws001"}
{"op":"change_passphrase","new":"correct horse battery"}
{"op":"change_passphrase","old":"the old one","new":"correct horse battery"}
{"op":"create_account","name":"ada","full_name":"Ada Admin"}
{"op":"set_password","password":"correct horse battery"}
{"op":"finish"}
```

### Value rules

The engine checks every value again, whatever the client checked. A value that
breaks its rule is `invalid-value`.

| Field | Rule |
|-------|------|
| `name` | `^[a-z_][a-z0-9_-]{0,31}$`, not a reserved name (`root`, `wheel`, `dbus`, ...) and not starting with `systemd-` or `hyprnux` |
| `full_name` | empty, or at most 64 characters, none of `:` `,` `=`, no control or bidirectional-control character, no leading or trailing space |
| `hostname` value | one lowercase RFC 1123 label, at most 63 bytes |
| `language` value | `^[a-z]{2,3}(_[A-Z]{2})?(@[a-z]+)?\.UTF-8$`, at most 32 bytes, not `C.UTF-8`; also one of the system's locales |
| `timezone` value | one to three `/`-joined components of `[A-Za-z0-9_+-]+`, none empty, none `.` or `..`, none starting with `-`, at most 64 bytes; also one of the system's zones |
| `layout` | `^[a-z0-9_]{1,32}$`; also one of the system's layouts |
| `variant` | `^[A-Za-z0-9_-]{1,32}$`; also a variant of that layout |
| `password`, `new` | valid UTF-8, no NUL, at least 8 characters, at most 511 bytes |
| `old` | valid UTF-8, no NUL, 1 to 511 bytes |

Bytes that are not valid UTF-8 in a field are `invalid-request`, not
`invalid-value`. The password and the passphrases are sent as typed: no trimming, no
normalisation, and the same bytes later go to the login.

### Which phase allows what

`fresh` -> `pending-password` (user named) -> `account-ready` -> `done`.

| Operation | `fresh` | `pending-password` | `account-ready` |
|-----------|---------|--------------------|-----------------|
| `status`, `catalog` | yes | yes | yes |
| `apply`, `change_passphrase`, `create_account` | yes | no | no |
| `set_password` | no | yes | no |
| `finish` | no | no | yes |

An operation the phase does not allow is `wrong-state`. When the gate is closed
(already configured, or no wizard may run) EVERY operation, `status`
included, is `already-configured`: the greeter then shows a normal login.

### Time limits

The engine always answers within these times, whatever the system does: every
program it starts has a time limit and is killed at it, and the limits of one
operation add up to at most the figure below. A client waits at least this long for the
reply and shows that the system is working while it does. The slow ones are the
`apply` of a language (a locale is generated) and of a keyboard layout (the
login screen is rendered again). This table is the one source of the figures:
the tests of the engine and of the greeter read it. `change_passphrase` is the
sum of the limits of its programs in the worst case, plus ten seconds: three
devices, each examined, added to, proven and stripped of the old passphrase
(held in four keyslots) and of its temporary key, and the initramfs images at
their worst (both rebuilt, every image listed, eight unmanaged images).
`status` is the same for the disk probe: three devices, an `isLuks` and a test
of the temporary key each, plus ten seconds.

| Operation | Seconds |
|-----------|---------|
| `status` | 100 |
| `catalog` | 30 |
| `apply` of a `language` | 340 |
| `apply` of a `keyboard` | 130 |
| `apply` of a `timezone` | 50 |
| `apply` of a `hostname` | 40 |
| `change_passphrase` | 1925 |
| `create_account` | 150 |
| `set_password` | 180 |
| `finish` | 40 |

## Replies

One JSON object per line, always with `ok`. A reply never carries a secret nor
any text of the request. A client ignores reply keys it does not know (replies
only ever gain keys) and treats an error code it does not know as `internal`.

Success with nothing to report:

```
{"ok":true}
```

Error:

```
{"ok":false,"error":"wrong-state"}
```

### Error codes

| Code | When |
|------|------|
| `already-configured` | the gate is closed |
| `busy` | another client was still being served after half a second (the connection is then closed), or another process holds the lock of the state file during `apply`, `create_account`, `set_password`, `change_passphrase` or `finish` (the connection stays open; `status` and `catalog` never answer `busy` for it) |
| `wrong-state` | the phase does not allow the operation; `create_account` while the passphrase screen applies (`status` says `disk` is `needed`), or, while the phase is `fresh` and the passphrase is not applied, while no answer about the disk is kept, when `/etc/crypttab` keeps an entry or cannot be read: a disk nobody asked about yet counts as needing the passphrase (with no entry in the table, the operation goes on) |
| `invalid-request` | not the grammar above: malformed (a field that is not valid UTF-8 too), too large, wrong type, duplicate or unknown key, missing key, unknown `op` |
| `invalid-value` | a value breaks its rule (an unknown `kind` for `catalog` or `step` for `apply` too, and `apply` of `passphrase`, which has its own operation); `change_passphrase` with the old and the new passphrase equal |
| `name-taken` | `create_account`: an account, a group, a home directory or a mailbox of that name exists |
| `password-rejected` | `set_password`: the password quality check refused it; the phase stays `pending-password` and the client may send another |
| `wrong-passphrase` | `change_passphrase`: no old key opens an encrypted device that opens by passphrase (the passphrase the client sent, or the temporary key when it sent none); nothing was changed |
| `no-keyslot` | `change_passphrase`: an encrypted device has no free keyslot for the new passphrase; nothing was changed |
| `internal` | the engine failed; the journal has the detail |

### `status`

```
{"ok":true,"phase":"fresh","user":null,"applied":["language","keyboard"],"prefill":{},"confirm":[],"disk":"not-needed"}
```

`phase` is `fresh`, `pending-password` or `account-ready`. `user` is `null`
exactly in `fresh`; in the other two phases it is the account the state names,
always a name that obeys the `name` rule. In `pending-password` the wizard asks
for the password only and shows the name read-only. `applied` lists the steps
already applied, among `language`, `keyboard`, `timezone`, `hostname`,
`passphrase`. An `apply` of a `keyboard` removes `passphrase` from `applied`:
the passphrase was typed on the previous keyboard, so it is asked again.

The status also carries what the install left, so the wizard can skip or fill
in questions:

```
{"ok":true,"phase":"fresh","user":null,"applied":[],"prefill":{"language":"fr_FR.UTF-8","keyboard":"fr","timezone":"Europe/Paris","hostname":"ws001","name":"ada","full_name":"Ada Admin"},"confirm":["timezone"],"disk":"needed"}
```

The keys come in the order shown. `prefill` and `confirm` are always present.

- `prefill`: an object with only the keys the install gave, in the order
  `language`, `keyboard` (a layout), `timezone`, `hostname`, `name`,
  `full_name`; it is `{}` when the install gave none. Each value obeys the rule
  of its field. The object may gain keys; a client ignores a key it does not
  know.
- `confirm`: an array of names among `language`, `keyboard`, `timezone`,
  `hostname`, in that order, each at most once and each present in `prefill`;
  it is `[]` when there is none. A question whose key is in `prefill` and not
  in `confirm` is skipped (the install already applied it); one in `confirm` is
  shown filled in and applied when the user moves on; one not in `prefill` is
  asked. `name` and `full_name` only fill the account screen in, which is
  always shown.
- `disk`: `needed` when the phase is `fresh`, the passphrase step is not
  applied and the disk still opens with the installer's temporary key (the
  passphrase screen applies); else `not-needed`. The engine asks the disk
  itself: for each encrypted device of `/etc/crypttab` it tests whether the
  temporary key file the install left for it still opens it, and it asks no
  program for a device whose key file is gone. It is also `needed` when the
  test could not tell (a program failed or timed out) and when
  `/etc/crypttab` cannot be read. An answer that is clear, the key opens or it
  does not, is kept: later `status` replies repeat it without asking the disk
  again, and after an `apply` of a `keyboard` the screen is asked again though
  the key is gone. An answer that could not be told is not kept. It is the
  last key of the reply. A client that finds no `disk` key reads `not-needed`.

### `catalog`

```
{"ok":true,"kind":"zones","items":[{"id":"Africa/Abidjan","utc_offset":0,"country":"CI"},{"id":"Europe/Paris","utc_offset":3600,"country":"FR"}]}
{"ok":true,"kind":"layouts","items":[{"id":"fr","name":"French"}]}
{"ok":true,"kind":"variants","layout":"fr","items":[{"id":"oss","name":"French (alt.)"}]}
```

`items` is sorted by `id` and holds at most 2048 entries (a client refuses a
longer list). `name` is the system's own English description, or the `id` when the system has none, and is present for
layouts and variants only; the greeter translates what it can. `utc_offset`
is present for zones only, and only for a zone whose file in the time zone
database (`/usr/share/zoneinfo/<id>`, TZif version 2 or later) the engine can
read: the offset from UTC in force when the engine built the list, daylight
saving time included, in whole seconds east of it, an integer from -89999 to
89999. It comes from the file's last transition at or before that time (its
first local time type before the first transition), or, at or after the last
transition, from the rule of the footer's POSIX TZ string (dates `Jn`, `n`
or `Mm.w.d`, times of day from -167 to 167 hours); so Europe/Paris gives 3600
in winter and 7200 in summer, Europe/Dublin (`IST-1GMT0,...`) 0 in winter and
3600 in summer, and Africa/Casablanca, whose rule is written as transitions,
the offset in use that day. A footer with daylight saving time but no rule
gives none. It is for display, and a zone without it is listed all the same.
`country` is present for zones only, and only for a zone the database's
`zone.tab` lists: the ISO 3166 code of its country, two capital letters
(`FR`); a name `zone.tab` does not list (`UTC`, `Etc/...`, most old names) has none. It lets the greeter
offer a zone of the chosen language's territory. A client refuses the whole
catalogue if an item carries an offset that is not such an integer. The reply to
`variants` repeats the `layout` that was asked for. A `variants` request for a
layout the system does not list is `invalid-value`.

Every `id` obeys the value rule of the field it feeds (`language`, `timezone`,
`layout`, `variant`): the engine never emits an item that breaks it, and a
client refuses the whole catalogue if one does. `languages` lists the UTF-8
locales the system can generate (glibc's list of supported locales, not only
the ones already generated) by `id` (`fr_FR.UTF-8`), without `C`, `POSIX` and
`C.UTF-8`, which are not languages; the greeter keeps the ones it has a
catalogue for. `layouts` lists the system's layouts without `custom`, which
`localectl` lists and refuses to set; `custom` is as `invalid-value` as a
layout the system does not list.

### `change_passphrase`

It replaces the temporary key the installer left with the passphrase the user
chose, on every device `/etc/crypttab` names that opens by passphrase. `old` is
the passphrase that opens the devices now: the client sends it only when the
temporary key does not (after a keyboard change, or after an attempt that
failed halfway). Without `old`, the old key of each device is its temporary key
file, `<mapping>.key` in `/etc/cryptsetup-keys.d/`. A file that an entry of
`/etc/crypttab` names as its key is never a temporary key, and neither is
anything that is not a regular file. A device that opens by a key file keeps
that key file and loses only its temporary key.

Nothing changes unless every device passes the checks first: it is LUKS2, it
has a free keyslot for the new passphrase and an old key opens it. Then the
engine runs eight steps, in this order:

1. It adds the new passphrase to every device that opens by passphrase, the old
   key opening the device.
2. It proves the new passphrase on every such device, and the key file on every
   device that opens by one. The state file notes it.
3. It removes the `dracut` configuration that puts the temporary keys in the
   initramfs images.
4. When a device opens by a passphrase or a temporary key file is left, it
   rebuilds every initramfs image that does not carry the keyboard settings
   of the console file (`KEYMAP`, `XKBLAYOUT`, `XKBVARIANT`, `XKBMODEL`,
   `XKBOPTIONS`; a setting that is absent must be absent in the image too) or
   lists a temporary key: the image of `linux` and, when it is installed, the
   image of `linux-lts`, both built for this machine only, each beside the live
   one (a rebuild takes a minute or two). The passphrase is typed at boot on
   the keyboard of the initramfs. With neither, no program of the initramfs
   tools runs and the step only writes its line to the journal. When the kernel command line asks to resume
   from hibernation (a `resume=` word with a value), a new image that does not
   list the `resume` module is refused with `internal` and the live image stays.
5. When a temporary key file is left, it lists every image again, the ones it does not manage too (nothing under
   `/boot/recovery` is read or written), and none may list a temporary key. If
   one does, the call fails with `internal` and no old key was removed. The
   state file notes it. With no such file, no image is read.
6. It removes the old keys from every device, the passphrase first when the
   client sent it, then the temporary key.
7. After each removal it tests that the removed key opens nothing and proves
   the key that stays. When every old key is gone, the state file notes it.
8. It deletes the temporary key files and records the step `passphrase`.

Each step writes a line to the journal when it begins and before it acts
(`disk step N/8 <name> started`, listed in `4-behaviour.md`); the lines carry
no value.

Nothing is removed before the new passphrase is proven on every device and the
images list no temporary key, a device is never left that cannot be opened, and
a call that was cut or failed can be sent again: each step looks at its own
effect first, so it finishes the job. `finish` deletes the temporary key files
a cut call left. The phase stays `fresh`. A later `apply` of a keyboard
removes `passphrase` from `applied`: the passphrase is asked again, and `old`
is then the passphrase typed before.

The errors are `wrong-passphrase`, `no-keyslot`, `invalid-value` (the old and
the new passphrase are equal), `wrong-state`, `busy` and `internal` (a program
failed, an image still lists a temporary key, a device still opens with an
old key after it was removed as many times as the engine allows, or the disk is one the
engine does not support: an `/etc/crypttab` it cannot read or does not
understand, more than three devices, a volume it cannot examine or whose LUKS2 metadata it cannot read, a key file
that does not open its device).

### `finish`

A successful `finish` is `{"ok":true}`, after which the engine ends and its
socket is stopped. When the reply is `internal`, the client sends `status`:
`already-configured` means the first boot is over.

## Examples as data

`tests/vectors/wire.json` holds an accepted example of every operation and
apply step, a refused example of every rule above (with the error code it
gets), and the reply lines with what each decodes to. The engine's tests and
the greeter's client tests read the same file; a request over 4096 bytes is not
in it, the engine's tests build that one.

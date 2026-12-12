---
title: First start steps
audience: user
---

# First start steps

Each answer is applied when you press **Next**, except the account: when the computer name's screen follows it, the account is made at **Finish**, on that screen. **Back** returns to the previous step. While the assistant works, the buttons wait and the screen says what is happening (for example "Setting the time zone…").

## Language

Title **Language**: "The language of this computer." Pick one from the list. The search field is labelled **Search**. The list holds the languages the system can generate (its UTF-8 locales). The graphical assistant keeps only those it has a translation for; the console assistant lists them all.

In the graphical assistant, its texts switch to a language as soon as you click it or move to it with the arrows, before **Next** (typing in the search does not switch them); nothing is applied until **Next**. When the install configuration recorded a language, the assistant starts in that language, and it is selected.

## Keyboard

Title **Keyboard**: "The layout of your keyboard." Pick a layout. If it has variants, a second list follows, **Keyboard variant**: "A variant of this layout, if yours differs." The first row, **Default**, is the layout's own. A field, "Type here to try your keyboard", is shown below the lists; it types with the keyboard in use until you press **Next**. The new keyboard then applies at once, with no restart: the assistant hands it to the login screen's own compositor and reads it back. If the compositor refuses it, shows a different keyboard on the read-back, or does not answer within 4 seconds, the login screen starts again on the new keyboard and resumes at the next step. This planned restart is not counted as a failure (up to 5 per boot). The text console, and the screen where the disk passphrase is typed, follow the keyboard you picked.

## Time zone

Title **Time zone**: "Where this computer is." Pick a zone from the list. Only the time zone is set; the assistant does not touch time synchronization.

In the graphical assistant, each zone shows beside it the offset from UTC in force when the list is built, summer time included, such as "UTC+01:00" for Europe/Paris in winter and "UTC+02:00" in summer ("UTC" for none). A zone whose offset cannot be read shows none. The search matches zone names only, not offsets.

## Disk passphrase

The installer never asks for a disk passphrase, and no install configuration holds one. It leaves the disk open at this first start with a temporary key, so no prompt shows before the assistant; this screen is where you choose your own passphrase. It is always shown on a new install and cannot be skipped, and the account cannot be created before it is done. The assistant skips it only when the machine has no encrypted disk, or when no volume opens with the temporary key (it was already replaced, or its file is gone). It tests this on the disk with the key's file; no flag or marker decides it. There is no way to keep the temporary key.

Title **Disk passphrase**: "Protects your files if this computer is lost or stolen." The screen does not mention the temporary key.

- Fields: **New passphrase** and **Confirm the passphrase** (**Show the passphrase** reveals them). At least 8 characters; the two must match.
- Under the fields: "It is asked at every start, on the keyboard you chose." Below it, set apart in the warning color: "Keep it somewhere safe: without it, nobody can recover your files, not even with this computer." Both show in every state of the screen.
- Changing it can take several minutes ("This can take several minutes. Keep the computer on."). The assistant adds your passphrase to the disk and checks that it opens it, rebuilds the boot images so the disk asks for it on the keyboard you chose, then removes the temporary key and checks that it opens nothing.
- If a step fails, the screen shows an error, the assistant does not finish, and **Try again** resumes. When the change may be only partly done, the error says "It may be only partly changed. Retry." After a power cut it resumes too.
- A **Current passphrase** field is shown only after the disk refuses what you typed, with "The disk already has a passphrase: type it first." above it. It asks for the passphrase the disk has now, and the new one must then differ from it.

The keyboard step comes before this one on purpose: the passphrase is typed at every start on the keyboard you chose. A keyboard change after the passphrase asks for the passphrase again; type it again.

Until the assistant has finished this step, the temporary key is stored on the unencrypted boot partition, so anyone who holds the disk can read it; once the step is done, that key opens nothing.

## Your account

Title **Your account**: "Who will use this computer."

| Field | Rule |
|-------|------|
| **Name (optional)** | May be empty. At most 64 characters. No colon, comma, equals sign, control character or character that changes the text direction. No space at the start or the end. |
| **User name** | Lowercase letters, digits, `-` and `_`; starts with a lowercase letter or `_`; 1 to 32 characters. Not a reserved name (such as `root`, `wheel`, `dbus`, or any name starting with `systemd-` or `hyprnux`), not an existing name. |
| **Password** | At least 8 characters. The system's password quality check may refuse a weak one: "This password was refused." |
| **Confirm the password** | Must match: "The two passwords differ." **Show the password** reveals both. |

The password is not trimmed or changed: what you type is what the login receives.

## Computer name

Title **Computer name**: "How this computer is called on a network." It comes after the account and opens on a name made from it: `hyprnux-` and the first word of your name (`hyprnux-de-` in French), which you can change. The rules, shown under the field when broken:

| Rule | Message |
|------|---------|
| Not empty | **Next** is not available until a name is typed; no message is shown. |
| At most 63 characters | At most 63 characters. |
| Lowercase letters, digits and hyphens | Lowercase letters, digits and hyphens only. |
| No hyphen first or last | No hyphen at the start or the end. |

## Finish

The computer name's screen is the last one, and its button reads **Finish**: it sets the computer name, creates the account and sets its password. When the computer name needs no screen (already set, or answered by the install configuration), the account screen is the last one and carries **Finish**. **Finish** closes the setup and signs you in to the new account with the user name and password you typed. No login screen is shown.

## Defaults

Apart from what the install configuration filled in, the steps start empty, except that the language list starts on the language of the screen and the keyboard list on the keyboard in use, and the time zone list on the zone of the language's country (Europe/Paris for French (France); for a country with several zones, its capital or its most populous zone, such as America/New_York for the United States). A language with no country, such as plain "fr", preselects no zone, and the location is never looked up on the network. Filled-in answers show as "Set by the installer. Check it and go on." and are applied when you press **Next**. The installer's user name and full name are suggested on the account screen. The user name follows the name as you type it (its first word) until you type one yourself, and the computer name is proposed from your name. The disk passphrase is never preset: no install configuration holds one.

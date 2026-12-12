---
title: First start overview
audience: user
---

# First start overview

The first-start assistant is a short series of screens shown on the login screen the first time a freshly installed Hyprnux starts. It asks the few things that are hard to change later, creates the first account and then signs you in to it (the text console fallback ends on the login screen instead).

## When it appears

Once. It appears only on a machine that has no user account yet, which is what the installer leaves. After the last step it never appears again. On a machine that already has an account it does not appear, even if the package is installed, unless the first setup was cut between creating the account and setting its password: it then resumes at the password screen. An account made only in part is removed when the password is sent, and the account is asked again.

## The steps

1. **Language**: the language of the computer.
2. **Keyboard**: the layout of your keyboard, then a variant if the layout has any.
3. **Time zone**: where the computer is.
4. **Disk passphrase**: the passphrase that unlocks the encrypted disk at every start. It is always asked on a new install and cannot be skipped.
5. **Your account**: name, user name and password.
6. **Computer name**: how the computer is called on a network, proposed from your name.

The console assistant asks the computer name fourth, before the passphrase and the account.

A question the install configuration already answered is skipped, or shown filled in for you to check. The disk passphrase is the exception: the installer never asks for it and no install configuration holds it, so it is always asked here. The installer leaves the disk open at this first start with a temporary key, so no passphrase prompt shows before the assistant. The assistant skips the step only when the machine has no encrypted disk, or when no volume opens with that key any more (it was already replaced, or its file is gone).

## What you cannot do in it

- Create more than one account. More accounts are made later.
- Enable automatic login. The assistant never turns it on.
- Pick the edition; it is chosen at install and never asked here.
- Set up Wi-Fi, the look of the desktop or any other setting. These stay in Settings.

See [Steps](2-steps.md) for what each screen asks.

## Limits

Wi-Fi setup is not part of the assistant; the design leaves it to Settings after the first login.

---
title: Login appearance
audience: user
---

# Login appearance

The login screen has one look for the whole computer: it is not per account. Change it on the **Login** page of Settings, in the **System** category. The page asks for an administrator password when you save, because it writes a system file. A change shows the next time the login screen starts, for example after you sign out.

The look is set in the **Look** section, except the language and the screen options, which have their own sections.

## Theme and accent

- **Theme**: **Dark** or **Light**. The default is Dark.
- **Accent color**: six preset colors or your own. Left empty, it follows the computer's accent color.

## Style

**Screen style** picks the layout:

| Option | Looks like |
|--------|------------|
| **Big clock** | The time, large. This is the default. |
| **Lock** | A smaller clock, the account in the middle of the screen, the buttons in the corners. |
| **Card** | A card in the middle of the screen. |

**Glass effect** blurs the background behind the card, like frosted glass. It shows only when the glass plugin of the compositor is installed and was built for the Hyprland release line that is installed. After an update of Hyprland to another line, until the plugin is rebuilt, the card is frosted by the login screen itself instead. It is on by default.

## Background

**Background** is **Color** or **Picture**. The default is the Hyprnux picture when the backgrounds package installs it, else the plain color `#080A1E`. When the desktop's wallpaper fills the screen (the default), a picture is framed as the desktop frames it on the first workspace, so signing in moves nothing, unless a person changed **Panoramic scrolling**, **Scrolling distance** or **Picture fit** for their own account: the login screen reads the computer's settings, never one person's own.

- With **Color**, **Background color** sets it.
- With **Picture**, **Background picture** opens the pictures installed for the whole computer, by collection, with the copies made by the buttons below under **Added pictures**. Only still pictures the login screen can show are offered: before anyone signs in, it can read nothing else.
  - **Use my wallpaper** copies the picture shown now on the screen the desktop treats as main. For a dynamic wallpaper, that is the picture of the moment, which then stays fixed on the login screen. When that screen's picture is not known, the button says so instead of taking another screen's.
  - **Choose a picture…** copies a file you pick.
  - Either copy is made when you click **Save…**, which asks for the administrator password.

A picture must be a JPEG, PNG or WebP of at most 32 MiB. When it cannot be used, the screen shows the background color instead.

The clock, the date and the account's name sit straight on the background, so they take the colors it needs:

- On a **Color**, the text is light on a dark color and dark on a light one, in the light and the dark theme alike. A dark color with the light theme still shows light text. The buttons and the password field are their own surfaces and follow the theme, and they stay readable on the color.
- On a **Picture**, the text follows the theme, and nothing is laid over the picture: a dark picture with the light theme shows dark text.

## Logo

**Logo**: **None** (the default), **Hyprnux**, or **Picture**. With **Picture**, **Logo picture** lists the logos installed for the whole computer, and **Choose a logo…** adds a copy of a file. A logo picture must be a JPEG, PNG or WebP of at most 4 MiB.

## Clock and date

Open **Clock**, in the **Look** section:

- **Time format**: **Automatic**, **24-hour** (the default) or **12-hour**. Automatic follows the usual format of the login screen's language.
- **Show the date**: on by default.

## Language

The **Language** section sets the language of the login screen. The first choice, **Same as the computer**, is the default.

## Messages and accessibility

- **Message on the screen**: a short text, up to 200 characters, shown on the screen as plain text.
- **Show the computer's name**: off by default.
- **Legal notice**: a title and a text that must be accepted before signing in. See [Behaviour](4-behaviour.md#legal-notice).
- **On-screen keyboard**: **Never**, **Touch screens** (the default) or **Always**.
- **Reduce motion** and **Increase contrast**: both off by default.

## Screens and power

- **Show the login card on**: **Every screen** (the default), **Main screen** or **Active screen**. The active screen is the one with the mouse pointer.
- **Hide the card after**: 15 seconds, 30 seconds (the default), 1 minute, 2 minutes or **Never**. After that, only the clock stays until a key is pressed.
- **Turn off the screen after**: 1 minute, 2 minutes (the default), 5 minutes, 10 minutes or **Never**. A key press wakes it.
- **Show the sleep and power buttons**: on by default.

The card never hides later than the screen turns off.

## Accounts shown

In **Accounts**: **Show the list of accounts** and **Preselect the last account**, both on by default. **Hidden accounts** (an advanced option) keeps named accounts out of the row; they can still sign in by typing their name.

//! The initramfs images carry the keyboard settings of the machine.
//!
//! The disk passphrase is typed at boot, in the initramfs, on the keyboard the
//! console file inside the image describes. That file has five lines that
//! decide what a key types: the console keymap, `KEYMAP`, and the X keyboard,
//! `XKBLAYOUT`, `XKBVARIANT`, `XKBMODEL` and `XKBOPTIONS`. The splash of the
//! default boot entry types on the X keyboard as soon as the file names a
//! layout, variant included, and on the console keymap otherwise; the text
//! splash (an entry without `splash`) types on the console keymap whatever the
//! file says. The user types the new passphrase on the keyboard they chose, so
//! before the passphrase changes the images must carry the five lines of
//! `/etc/vconsole.conf`, or the same keys could give other characters at boot
//! and the disk could not be opened.
//!
//! The check reads the images and does not trust what was done before: the
//! five lines of the console file are compared with the five lines of the
//! console file inside each managed image (`lsinitrd`), a line that is absent
//! on one side being absent on the other. An image that differs, or that cannot
//! be read, is rebuilt; so is one whose only difference is a variant, a model
//! or the options. A rebuild never writes the live image: `dracut`
//! builds the new image beside it, the engine checks the new file, flushes it
//! and renames it over the live one, one image at a time, so a cut leaves every
//! live image whole and the boot partition needs room for one image more.
//!
//! Each image is built for the kernel of its own package: `linux` for the main
//! image, `linux-lts` for the lts image. That kernel is found from the `pkgbase`
//! file of each installed kernel; never the running kernel and never the first
//! directory, because a second kernel may be installed beside it. The recovery
//! image of the boot partition is the live medium's, it cannot open the disk,
//! and nothing under `/boot/recovery` is read or written.
//!
//! The installer leaves one temporary key file per volume in the key directory
//! and a `dracut` configuration that puts them in the images, so that the first
//! boot opens the disk by itself. `ensure_images` also takes those key file
//! names: an image that lists any of them is stale as well, whatever its keymap,
//! and once the rebuilds are done every image is checked again and so is every
//! other initramfs image at the top of the boot partition, which the engine
//! cannot rebuild (it does not know its kernel). One that still lists a key
//! file is an error, and so is one whose list cannot be read in full. Whether an
//! image holds a key is decided from the list of its files, `lsinitrd <image>`,
//! which names the files and prints no content; the content of a key file is
//! never asked for. A list that is cut (a failed exit code, no closing line, too
//! much output) never counts as an image without the key.
//!
//! A machine that hibernates (its kernel command line carries `resume=`) reads
//! the hibernation image back in the initramfs, by the `resume` module. A new
//! image that lacks the module is refused like one that lacks `crypt`, and the
//! live image stays: an image without it would turn every later hibernation into
//! a cold boot that loses the session, and nothing would show it. The command
//! line is read (bounded) before the first rebuild and never when every image is
//! current; one that cannot be read is an error, not a machine that does not
//! hibernate.
//!
//! No error carries a keymap, a path, a key file name, a line of a file or the
//! output of a program: a failure names a program and its exit code, or a fixed
//! reason.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::collect::{Env, CMDLINE_MAX_BYTES};
use crate::error::{Fault, FileError, InitramfsError, ProcessError};
use crate::process::{Call, Output, Program};
use crate::rootfs;

/// How long `dracut` may run to build one image, in seconds.
const DRACUT_TIMEOUT: Duration = Duration::from_secs(180);
/// How long one `lsinitrd` call may run, in seconds.
const LSINITRD_TIMEOUT: Duration = Duration::from_secs(20);
/// How long the `lsinitrd` call that lists every file of an image may run, in
/// seconds. It unpacks the image several times: a real image of 217 MB with the
/// firmware of ten drivers took 2 seconds, one of 17 MB half a second.
const LSINITRD_LIST_TIMEOUT: Duration = Duration::from_secs(20);
/// The most images at the top of the boot directory, besides the managed ones,
/// that are listed: more are too many to check within the time limits.
pub const MAX_UNMANAGED_IMAGES: usize = 8;
/// The most bytes read from the console configuration file.
const VCONSOLE_MAX_BYTES: u64 = 4096;
/// The most bytes read from the `pkgbase` file of a kernel.
const PKGBASE_MAX_BYTES: u64 = 64;
/// The most entries of the directory of the installed kernels that are looked
/// at: more are too many to tell which kernel the images are built for.
const MAX_KERNELS: usize = 16;
/// The file name of the main image, built for the `linux` kernel and for this
/// machine only.
pub const MAIN_IMAGE: &str = "initramfs-linux.img";
/// The file name of the lts image, built for the `linux-lts` kernel and for this
/// machine only.
pub const LTS_IMAGE: &str = "initramfs-linux-lts.img";
/// What is appended to the file name of an image to name the file the new image
/// is built in.
const NEW_SUFFIX: &str = ".hyprnux-new";

/// The longest keymap name, in bytes.
pub const KEYMAP_MAX: usize = 64;
/// The characters, besides letters and digits, of a keymap name.
pub const KEYMAP_EXTRA: &[u8] = b"._,+-";
/// The start of the line that sets the console keymap.
pub const KEYMAP_KEY: &str = "KEYMAP=";
/// The start of the line that sets the X keyboard layout, which may name
/// several layouts separated by commas.
const XKB_LAYOUT_KEY: &str = "XKBLAYOUT=";
/// The start of the line that sets the X keyboard variant.
const XKB_VARIANT_KEY: &str = "XKBVARIANT=";
/// The start of the line that sets the X keyboard model.
const XKB_MODEL_KEY: &str = "XKBMODEL=";
/// The start of the line that sets the X keyboard options, which are separated
/// by commas and written `group:option`.
const XKB_OPTIONS_KEY: &str = "XKBOPTIONS=";
/// The longest value of an X keyboard line, in bytes.
const XKB_MAX: usize = 256;
/// The characters, besides letters and digits, of an X keyboard value: the
/// comma that separates layouts, variants and options, and the colon of an
/// option.
const XKB_EXTRA: &[u8] = b"._,+-:";
/// The quotes a value may be wrapped in.
const QUOTES: [char; 2] = ['"', '\''];
/// The longest name of a kernel directory, in bytes.
const KERNEL_NAME_MAX: usize = 64;
/// The characters, besides letters and digits, of the name of a kernel
/// directory.
const KERNEL_NAME_EXTRA: &[u8] = b"._+-";
/// The package of the kernel the main image is built for.
pub const MAIN_PACKAGE: &str = "linux";
/// The package of the kernel the lts image is built for.
pub const LTS_PACKAGE: &str = "linux-lts";
/// The `dracut` option that builds an image for this machine only.
const DRACUT_HOSTONLY: &str = "--hostonly";
/// The file of a kernel directory that names its package.
const PKGBASE_FILE: &str = "pkgbase";
/// The console configuration file as `lsinitrd` names it inside an image.
const VCONSOLE_IN_IMAGE: &str = "etc/vconsole.conf";
/// The `dracut` module that opens an encrypted disk.
const CRYPT_MODULE: &str = "crypt";
/// The `dracut` module that reads a hibernation image back.
const RESUME_MODULE: &str = "resume";
/// The beginning of the word of the kernel command line that names the device
/// the hibernation image is read from.
const RESUME_ARGUMENT: &str = "resume=";
/// The exit code of a program that did what it was asked.
const EXIT_OK: i32 = 0;
/// The longest key file name, in bytes.
const KEY_NAME_MAX: usize = 64;
/// The characters, besides letters and digits, of a key file name.
const KEY_NAME_EXTRA: &[u8] = b"._-";
/// How a key file name ends.
const KEY_SUFFIX: &str = ".key";
/// The directory of the key files as `lsinitrd` names it inside an image.
const KEY_DIR_IN_IMAGE: &str = "etc/cryptsetup-keys.d";
/// What a path of a listing may start with before the path inside the image:
/// nothing, a current or root directory, and the directory `lsinitrd` unpacks a
/// squashed image under.
const LISTING_ROOTS: [&str; 5] = ["", "./", "/", "squashfs-root/", "erofs-root/"];
/// What separates a link from its target in a listing.
const LINK_ARROW: &str = " -> ";
/// The line `lsinitrd` prints after the list of the files: an output that does
/// not have it was cut.
const LISTING_END: &str = "dracut cmdline:";
/// How the file name of an initramfs image starts.
const IMAGE_PREFIX: &str = "initramfs";
/// How the file name of an initramfs image ends.
const IMAGE_SUFFIX: &str = ".img";

/// What `ensure_images` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ensured {
    /// Every managed image already carried the keyboard settings of the machine
    /// and listed no key file; nothing was built.
    Current,
    /// At least one image did not and was rebuilt, checked and put in place.
    Rebuilt,
}

/// A kernel package the engine keeps an image for.
struct KernelPackage {
    /// The name of the package, as the `pkgbase` file of its kernel reads.
    name: &'static str,
    /// The file name of the image built for the kernel of the package.
    image: &'static str,
    /// Whether the machine must have the image and the kernel. An image that is
    /// not required is managed only when its kernel is installed and the image
    /// is a regular file.
    required: bool,
}

/// The kernel packages the engine keeps an image for, the main one first.
const KERNELS: [KernelPackage; 2] = [
    KernelPackage {
        name: MAIN_PACKAGE,
        image: MAIN_IMAGE,
        required: true,
    },
    KernelPackage {
        name: LTS_PACKAGE,
        image: LTS_IMAGE,
        required: false,
    },
];

/// The installed kernels of the packages in `KERNELS`: the name of each
/// package and the name of the directory of its kernel, which is the kernel
/// version.
type Versions = BTreeMap<&'static str, String>;

/// An image the engine manages.
#[derive(Debug)]
struct Image {
    /// The live image.
    path: PathBuf,
    /// The file the new image is built in, beside the live one.
    pending: PathBuf,
    /// The version of the kernel of the package the image is built for.
    kver: String,
}

/// The five lines of a console file that decide what a key types, each one
/// the value of its last assignment, or `None` when the file has none or sets it
/// empty. A file and an image carry the same keyboard when these are equal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Console {
    /// `KEYMAP`, the console keymap.
    keymap: Option<String>,
    /// `XKBLAYOUT`, the X keyboard layout.
    layout: Option<String>,
    /// `XKBVARIANT`, the X keyboard variant.
    variant: Option<String>,
    /// `XKBMODEL`, the X keyboard model.
    model: Option<String>,
    /// `XKBOPTIONS`, the X keyboard options.
    options: Option<String>,
}

/// What reading the console file of an image gave.
#[derive(Debug, PartialEq, Eq)]
enum Reading {
    /// The image has a console file; its five lines.
    Console(Console),
    /// `lsinitrd` could not read the file, or a value it holds is malformed.
    Unreadable,
}

/// What the list of the files of an image showed about the key files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Listing {
    /// The list was read in full and names none of the key files.
    Clean,
    /// The list names at least one of the key files.
    Holds,
    /// `lsinitrd` could not list the image in full: nothing shows that it holds
    /// no key file.
    Unreadable,
}

/// What a path is, without following a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Presence {
    /// A regular file.
    Regular,
    /// Nothing.
    Absent,
    /// A link, a directory or another special file.
    Other,
}

/// Makes every managed image carry the keyboard settings of the machine.
///
/// A thin form of [`ensure_images`] for a machine that has no key file to take
/// out of its images: no image is listed and no other image is looked at.
pub fn ensure_keymap(env: &Env<'_>, owner: u32) -> Result<Ensured, InitramfsError> {
    ensure_images(env, owner, &[])
}

/// Makes every managed image carry the keyboard settings of the machine and
/// list none of the key files `key_names`.
///
/// The settings are the five lines of the console file ([`Console`]), which
/// must be owned by `owner` (an absent file or an absent line is the setting
/// "none", which only an image without it carries; two files that differ in any
/// of the five are two keyboards). A value of the file that is not plain is an
/// error before anything is built, never a machine that is current.
/// Without `dracut` or `lsinitrd` ([`require_tools`]) nothing is read and no
/// program runs.
/// `key_names` are file names of the key directory such as `cryptroot.key`: 1
/// to 64 letters, digits or `.`, `_`, `-`, not starting with a dot and ending
/// with `.key`; any other is refused before anything is read. The installed
/// kernels are read first: the main image, of the `linux` kernel, must exist,
/// and so must that kernel; the lts image is managed only when a `linux-lts`
/// kernel is installed and the image exists. A machine whose `linux` kernel
/// cannot be found, or is found twice, is refused before any program runs, even
/// when its images are current. With key names, the regular files at the top of
/// the boot directory that are named like an image (`initramfs*.img`) and are
/// not managed are found at the same time: more than [`MAX_UNMANAGED_IMAGES`]
/// of them are refused too. Nothing under a directory of the boot partition is
/// looked at and no link is followed.
///
/// An image that does not carry the settings, that `lsinitrd` cannot read, or
/// that lists a key file, is rebuilt for the kernel of its own package, the
/// main image first, and a new image that lists a key file never replaces the
/// live one; neither does a new image without the `resume` module when the
/// kernel command line asks to resume (the command line is read before the
/// first rebuild, and an unreadable one is an error). When the rebuilds are done
/// every managed image is listed again,
/// then every other image: one that lists a key file is the error
/// [`InitramfsError::KeyStillInImage`], one whose list cannot be read in full
/// is an error too. On an error every live image is as it was, and the next
/// call finishes the work.
pub fn ensure_images(
    env: &Env<'_>,
    owner: u32,
    key_names: &[String],
) -> Result<Ensured, InitramfsError> {
    ensure_images_noting(env, owner, key_names, &|| {})
}

/// Refuses with [`Fault::NoDracut`] when `dracut` or `lsinitrd` is not a file
/// that someone may execute: they come from an optional dependency of the
/// package. A link is followed, as running the program would. Any other
/// failure to look is an error.
pub fn require_tools(env: &Env<'_>) -> Result<(), InitramfsError> {
    for program in [&env.paths.dracut, &env.paths.lsinitrd] {
        match fs::metadata(program) {
            Ok(meta) if meta.is_file() && meta.permissions().mode() & 0o111 != 0 => {}
            Ok(_) => return Err(InitramfsError::Unsupported(Fault::NoDracut)),
            Err(source) if source.kind() == io::ErrorKind::NotFound => {
                return Err(InitramfsError::Unsupported(Fault::NoDracut));
            }
            Err(source) => return Err(file_error(program, source)),
        }
    }
    Ok(())
}

/// [`ensure_images`] that calls `checking` once the rebuilds are done, before
/// the first image is listed again: the caller says there that the check
/// begins. Nothing is called when an earlier part fails.
pub(crate) fn ensure_images_noting(
    env: &Env<'_>,
    owner: u32,
    key_names: &[String],
    checking: &dyn Fn(),
) -> Result<Ensured, InitramfsError> {
    require_tools(env)?;
    if !key_names.iter().all(|name| key_name_ok(name)) {
        return Err(InitramfsError::Unsupported(Fault::KeyName));
    }
    let target = console_settings(env, owner)?;
    let target = &target;
    let versions = installed_kernels(env, owner)?;
    let images = managed_images(env, &versions)?;
    let others = unmanaged_images(env, &images, key_names)?;
    let mut stale = Vec::new();
    for image in &images {
        if is_stale(env, image, target, key_names)? {
            stale.push(image);
        }
    }
    let rebuilt = !stale.is_empty();
    for image in stale {
        rebuild(env, image, target, key_names)?;
    }
    checking();
    for image in &images {
        require_clean(env, &image.path, key_names)?;
    }
    for path in &others {
        require_clean(env, path, key_names)?;
    }
    Ok(if rebuilt {
        Ensured::Rebuilt
    } else {
        Ensured::Current
    })
}

/// Whether `image` must be rebuilt: it does not carry `target`, `lsinitrd`
/// cannot read it, or (when there are key names) its list of files is not
/// clean. The list is only read for an image whose settings are current.
fn is_stale(
    env: &Env<'_>,
    image: &Image,
    target: &Console,
    key_names: &[String],
) -> Result<bool, InitramfsError> {
    match read_console(env, &image.path)? {
        Reading::Console(found) if found == *target => {}
        Reading::Console(_) | Reading::Unreadable => return Ok(true),
    }
    if key_names.is_empty() {
        return Ok(false);
    }
    Ok(read_listing(env, &image.path, key_names)? != Listing::Clean)
}

/// Checks that the list of the files of the image at `path` is clean: nothing
/// is checked when there are no key names.
fn require_clean(env: &Env<'_>, path: &Path, key_names: &[String]) -> Result<(), InitramfsError> {
    if key_names.is_empty() {
        return Ok(());
    }
    match read_listing(env, path, key_names)? {
        Listing::Clean => Ok(()),
        Listing::Holds => Err(InitramfsError::KeyStillInImage),
        Listing::Unreadable => Err(InitramfsError::Unsupported(Fault::ListingUnreadable)),
    }
}

/// The five lines of the console file of the machine.
fn console_settings(env: &Env<'_>, owner: u32) -> Result<Console, InitramfsError> {
    match rootfs::read_root_text(&env.paths.vconsole, owner, VCONSOLE_MAX_BYTES)? {
        Some(text) => console_of(&text).map_err(InitramfsError::Unsupported),
        None => Ok(Console::default()),
    }
}

/// The five lines of the console file `text`, each as [`assignment`] reads it.
/// Any of them that is not plain is refused, whichever it is.
fn console_of(text: &str) -> Result<Console, Fault> {
    Ok(Console {
        keymap: assignment(text, KEYMAP_KEY, KEYMAP_MAX, KEYMAP_EXTRA)?,
        layout: assignment(text, XKB_LAYOUT_KEY, XKB_MAX, XKB_EXTRA)?,
        variant: assignment(text, XKB_VARIANT_KEY, XKB_MAX, XKB_EXTRA)?,
        model: assignment(text, XKB_MODEL_KEY, XKB_MAX, XKB_EXTRA)?,
        options: assignment(text, XKB_OPTIONS_KEY, XKB_MAX, XKB_EXTRA)?,
    })
}

/// The value of the last `key` assignment of `text`, read as a shell reads it:
/// the later assignment wins, one pair of matching quotes is removed and the
/// blanks around the value are dropped. No assignment, or an empty value, is
/// `None`. A value that is not 1 to `max` letters, digits or bytes of `extra`
/// is refused. Only lines that start with `key` count, so a program may print a
/// header before the content, and `KEYMAP_TOGGLE=`, other keys and comments are
/// ignored.
fn assignment(text: &str, key: &str, max: usize, extra: &[u8]) -> Result<Option<String>, Fault> {
    // Only the assignment that wins is checked: an earlier one is overridden.
    let Some(raw) = text.lines().rev().find_map(|line| line.strip_prefix(key)) else {
        return Ok(None);
    };
    let value = unquote(raw.trim()).trim();
    if value.is_empty() {
        return Ok(None);
    }
    let plain = value
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || extra.contains(&byte));
    if value.len() > max || !plain {
        return Err(Fault::Keymap);
    }
    Ok(Some(value.to_owned()))
}

/// `value` without one pair of matching quotes around it.
fn unquote(value: &str) -> &str {
    for quote in QUOTES {
        if let Some(inner) = value
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            return inner;
        }
    }
    value
}

/// Whether a line of the `lsinitrd -m` output is the name of `module`.
fn has_module(text: &str, module: &str) -> bool {
    text.lines().any(|line| line.trim() == module)
}

/// Whether `name` can be the name of a kernel directory: 1 to 64 letters,
/// digits or `.`, `_`, `+`, `-`, and not starting with a dot.
fn kernel_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= KERNEL_NAME_MAX
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || KERNEL_NAME_EXTRA.contains(&byte))
}

/// The images the engine manages, the main image first, each with the kernel
/// of its own package from `versions`. An image that is required must be a
/// regular file and its kernel must be installed. An image that is not required
/// is managed when its kernel is installed and it is a regular file; without
/// the kernel it is not looked at, whatever it is, and without the image there
/// is nothing to keep in step. An image that is a link, a directory or any
/// other file that is not a regular one is refused.
fn managed_images(env: &Env<'_>, versions: &Versions) -> Result<Vec<Image>, InitramfsError> {
    let boot = &env.paths.boot;
    let mut images = Vec::new();
    for kernel in &KERNELS {
        let kver = versions.get(kernel.name);
        let live = boot.join(kernel.image);
        if kernel.required {
            match presence(&live)? {
                Presence::Regular => {}
                Presence::Absent => return Err(InitramfsError::Unsupported(Fault::MissingImage)),
                Presence::Other => return Err(InitramfsError::Unsupported(Fault::NotRegular)),
            }
            let Some(kver) = kver else {
                return Err(InitramfsError::Unsupported(Fault::NoKernel));
            };
            images.push(image_at(boot, kernel.image, kver));
        } else {
            // A machine without the kernel has no use of the image.
            let Some(kver) = kver else {
                continue;
            };
            match presence(&live)? {
                Presence::Regular => images.push(image_at(boot, kernel.image, kver)),
                // A machine without the image has nothing to keep in step.
                Presence::Absent => {}
                Presence::Other => return Err(InitramfsError::Unsupported(Fault::NotRegular)),
            }
        }
    }
    Ok(images)
}

/// The image `name` of the directory `boot`, built for the kernel `kver`.
fn image_at(boot: &Path, name: &str, kver: &str) -> Image {
    let mut pending = OsString::from(name);
    pending.push(NEW_SUFFIX);
    Image {
        path: boot.join(name),
        pending: boot.join(pending),
        kver: kver.to_owned(),
    }
}

/// What `path` is, without following a link.
fn presence(path: &Path) -> Result<Presence, InitramfsError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() => Ok(Presence::Regular),
        Ok(_) => Ok(Presence::Other),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(Presence::Absent),
        Err(source) => Err(file_error(path, source)),
    }
}

/// The five lines of the console file `image` carries, by `lsinitrd -f
/// etc/vconsole.conf`. An exit code that is not 0, output that is not text and
/// a value that is malformed all mean the image cannot be trusted to carry the
/// settings; a program that cannot run at all is an error, not a stale image.
fn read_console(env: &Env<'_>, image: &Path) -> Result<Reading, InitramfsError> {
    let call = Call::new(Program::Lsinitrd)
        .arg("-f")
        .arg(VCONSOLE_IN_IMAGE)
        .arg(utf8(image)?)
        .timeout(LSINITRD_TIMEOUT);
    let output = env.runner.run(&call)?;
    if output.code != EXIT_OK {
        return Ok(Reading::Unreadable);
    }
    let Ok(text) = std::str::from_utf8(&output.stdout) else {
        return Ok(Reading::Unreadable);
    };
    Ok(console_of(text).map_or(Reading::Unreadable, Reading::Console))
}

/// The installed kernels of the packages in `KERNELS`: for each package, the
/// name of the one directory of the installed kernels whose `pkgbase` file
/// reads that package. Entries that cannot be one are skipped: a name that is
/// not a plain name, an entry that is not a directory (a link too), a `pkgbase`
/// that is absent, too large or not text, or that names a package that is in no
/// entry of `KERNELS`. A package found in two directories, or more than 16
/// entries, is ambiguous. No directory of the installed kernels is no kernel at
/// all, not an error: whether a package must have its kernel is for the caller.
fn installed_kernels(env: &Env<'_>, owner: u32) -> Result<Versions, InitramfsError> {
    let modules = &env.paths.modules;
    // `rootfs` has no helper that lists a directory. The listing only gives
    // names; the one file read from each entry goes through `rootfs`.
    let entries = match fs::read_dir(modules) {
        Ok(entries) => entries,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(Versions::new()),
        Err(source) => return Err(file_error(modules, source)),
    };
    let mut found = Versions::new();
    for (seen, entry) in entries.enumerate() {
        if seen >= MAX_KERNELS {
            return Err(InitramfsError::Unsupported(Fault::AmbiguousKernel));
        }
        let entry = entry.map_err(|source| file_error(modules, source))?;
        // A name that is not text cannot be a kernel version.
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !kernel_name_ok(&name) {
            continue;
        }
        let kind = entry
            .file_type()
            .map_err(|source| file_error(&modules.join(&name), source))?;
        if !kind.is_dir() {
            continue;
        }
        let pkgbase = modules.join(&name).join(PKGBASE_FILE);
        let text = match rootfs::read_root_text(&pkgbase, owner, PKGBASE_MAX_BYTES) {
            Ok(Some(text)) => text,
            // A kernel directory the package manager did not fill.
            Ok(None) => continue,
            // Content that cannot be the name of a package.
            Err(FileError::TooLarge { .. } | FileError::NotUtf8 { .. }) => continue,
            Err(error) => return Err(error.into()),
        };
        let first = text.lines().next().map(str::trim);
        let Some(package) = KERNELS
            .iter()
            .map(|kernel| kernel.name)
            .find(|package| Some(*package) == first)
        else {
            continue;
        };
        if found.insert(package, name).is_some() {
            return Err(InitramfsError::Unsupported(Fault::AmbiguousKernel));
        }
    }
    Ok(found)
}

/// Rebuilds `image` for its own kernel so that it carries `target` and lists no
/// key file of `key_names`: the new image is built beside the live one,
/// checked, flushed and renamed over it. On any failure the file it was built
/// in is removed and the live image is untouched.
fn rebuild(
    env: &Env<'_>,
    image: &Image,
    target: &Console,
    key_names: &[String],
) -> Result<(), InitramfsError> {
    let hibernates = hibernation_requested(env)?;
    remove_leftover(&image.pending)?;
    let outcome = build(env, image)
        .and_then(|()| verify(env, &image.pending, target, key_names, hibernates))
        .and_then(|()| replace(env, image));
    if outcome.is_err() {
        // The failure above is the error to report; a file left behind by a
        // failed removal is removed by the next rebuild before it builds.
        let _ = fs::remove_file(&image.pending);
    }
    outcome
}

/// Removes the file an earlier cut run left where the new image is built.
fn remove_leftover(pending: &Path) -> Result<(), InitramfsError> {
    match fs::remove_file(pending) {
        Ok(()) => Ok(()),
        // Nothing was left: the usual case.
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(file_error(pending, source)),
    }
}

/// Runs `dracut` to build the new image of `image` for its own kernel.
fn build(env: &Env<'_>, image: &Image) -> Result<(), InitramfsError> {
    let call = Call::new(Program::Dracut)
        .arg("--force")
        .arg(DRACUT_HOSTONLY)
        .arg("--kver")
        .arg(image.kver.as_str())
        .arg(utf8(&image.pending)?)
        .timeout(DRACUT_TIMEOUT);
    let output = env.runner.run(&call)?;
    if output.code != EXIT_OK {
        return Err(InitramfsError::ProgramFailed {
            program: Program::Dracut,
            code: output.code,
        });
    }
    Ok(())
}

/// Whether a kernel command line asks to resume from a hibernation image: a
/// word `resume=` with a value. A word that only ends or begins like it
/// (`noresume`, `resume_offset=`) is not one. The installer's boot entries are
/// held to this reading (`installer_parity.rs`, the agreement tests with the
/// ISO installer).
pub fn asks_to_resume(cmdline: &str) -> bool {
    cmdline
        .split_whitespace()
        .any(|word| word.len() > RESUME_ARGUMENT.len() && word.starts_with(RESUME_ARGUMENT))
}

/// Whether the kernel the machine runs was started to resume from a
/// hibernation image (`asks_to_resume`, on the kernel's own command line). The
/// file is read within a bound; one that cannot be read is an error and never a
/// machine that does not hibernate.
fn hibernation_requested(env: &Env<'_>) -> Result<bool, InitramfsError> {
    let cmdline = rootfs::read_text(&env.paths.cmdline, CMDLINE_MAX_BYTES)?;
    Ok(asks_to_resume(&cmdline))
}

/// Checks the new image at `path`: a regular file whose five console lines are
/// those of `target` (an image that has the keymap and lacks the X keyboard is
/// not accepted: the splash would type on the console keymap again), that lists
/// the module that opens an encrypted disk, lists the module that reads a
/// hibernation image back when the machine `hibernates`, and lists no key file
/// of `key_names`.
fn verify(
    env: &Env<'_>,
    path: &Path,
    target: &Console,
    key_names: &[String],
    hibernates: bool,
) -> Result<(), InitramfsError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| file_error(path, source))?;
    if !metadata.file_type().is_file() {
        return Err(InitramfsError::Unsupported(Fault::NotRegular));
    }
    match read_console(env, path)? {
        Reading::Console(found) if found == *target => {}
        Reading::Console(_) | Reading::Unreadable => {
            return Err(InitramfsError::Unsupported(Fault::KeymapMismatch));
        }
    }
    let call = Call::new(Program::Lsinitrd)
        .arg("-m")
        .arg(utf8(path)?)
        .timeout(LSINITRD_TIMEOUT);
    let output = env.runner.run(&call)?;
    let listed = output.code == EXIT_OK
        && std::str::from_utf8(&output.stdout).is_ok_and(|text| {
            has_module(text, CRYPT_MODULE) && (!hibernates || has_module(text, RESUME_MODULE))
        });
    if !listed {
        return Err(InitramfsError::Unsupported(Fault::ModuleMissing));
    }
    require_clean(env, path, key_names)
}

/// What `replace` does to the disk, one call for each step, so that a test sees
/// the order of the steps.
trait BootDisk {
    /// Flushes the file at `path` to the disk.
    fn flush_file(&mut self, path: &Path) -> Result<(), InitramfsError>;
    /// Renames `from` over `to`.
    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), InitramfsError>;
    /// Flushes the directory at `path` to the disk.
    fn flush_dir(&mut self, path: &Path) -> Result<(), InitramfsError>;
}

/// The boot partition as the kernel has it.
struct Mounted;

impl BootDisk for Mounted {
    fn flush_file(&mut self, path: &Path) -> Result<(), InitramfsError> {
        // A directory opened read-only can be flushed too.
        File::open(path)
            .and_then(|file| file.sync_all())
            .map_err(|source| file_error(path, source))
    }

    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), InitramfsError> {
        fs::rename(from, to).map_err(|source| file_error(to, source))
    }

    fn flush_dir(&mut self, path: &Path) -> Result<(), InitramfsError> {
        self.flush_file(path)
    }
}

/// Flushes the new image to the disk, renames it over the live one and flushes
/// the renamed file and the directory, so a power cut leaves the old image or
/// the new one.
fn replace(env: &Env<'_>, image: &Image) -> Result<(), InitramfsError> {
    replace_on(&mut Mounted, &env.paths.boot, image)
}

/// The steps of [`replace`], on `disk`; `boot` is the directory of both images.
///
/// The renamed file is flushed again after the rename, before the directory. The
/// boot partition is FAT: after a rename over a live file, the entry on the disk
/// is the old one until the renamed file's own metadata is flushed. Flushing the
/// directory alone writes the table that frees the old image's clusters and
/// leaves that old entry on the disk, so a cut right after it leaves an entry
/// that points at free clusters: the machine does not start (rEFInd: "Volume
/// Corrupt returned from vmlinuz-linux").
fn replace_on(disk: &mut dyn BootDisk, boot: &Path, image: &Image) -> Result<(), InitramfsError> {
    disk.flush_file(&image.pending)?;
    disk.rename(&image.pending, &image.path)?;
    disk.flush_file(&image.path)?;
    disk.flush_dir(boot)
}

/// Whether `name` can be the name of a key file of the key directory: 1 to 64
/// letters, digits or `.`, `_`, `-`, not starting with a dot and ending with
/// `.key`.
fn key_name_ok(name: &str) -> bool {
    name.len() <= KEY_NAME_MAX
        && name.ends_with(KEY_SUFFIX)
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || KEY_NAME_EXTRA.contains(&byte))
}

/// The name of the file of the key directory that `path`, a path of a listing,
/// is the path of: the path inside the image, with or without a directory the
/// listing puts before it.
fn key_file_of(path: &str) -> Option<&str> {
    LISTING_ROOTS.iter().find_map(|root| {
        path.strip_prefix(root)?
            .strip_prefix(KEY_DIR_IN_IMAGE)?
            .strip_prefix('/')
    })
}

/// Whether a line of `text`, a listing of the files of an image, lists a key
/// file of `key_names`. A line lists a file when the last word of the line,
/// before the target of a link, is its path: the list names the files and no
/// word of a line that is not a file can be the path of a key.
fn lists_key(text: &str, key_names: &[String]) -> bool {
    text.lines().any(|line| {
        let entry = line.split(LINK_ARROW).next().unwrap_or(line);
        let Some(path) = entry.split_whitespace().next_back() else {
            return false;
        };
        key_file_of(path).is_some_and(|name| key_names.iter().any(|key| key == name))
    })
}

/// What the answer of a listing call shows about the key files `key_names`. A
/// key file in the list is `Holds` whatever the exit code: a list that was cut
/// still shows what it listed. A list is `Clean` only when `lsinitrd` ended
/// with 0 and printed its closing line (it stops after the early part of an
/// image, with 0, when `skipcpio` is missing). The output is read as text with
/// the bytes that are not text replaced: a file name that is not text must not
/// hide a key file.
fn classify_listing(output: &Output, key_names: &[String]) -> Listing {
    let text = String::from_utf8_lossy(&output.stdout);
    if lists_key(&text, key_names) {
        return Listing::Holds;
    }
    let whole = text.lines().any(|line| line == LISTING_END);
    if output.code == EXIT_OK && whole {
        Listing::Clean
    } else {
        Listing::Unreadable
    }
}

/// The list of the files of the image at `image`, by `lsinitrd <image>`: it
/// names the files with their mode and size and never prints their content.
/// An output past the limit of the runner cannot show that the image holds no
/// key file, so it is `Unreadable`; a program that cannot run at all, or runs
/// out of time, is an error, not a verdict on the image.
fn read_listing(
    env: &Env<'_>,
    image: &Path,
    key_names: &[String],
) -> Result<Listing, InitramfsError> {
    let call = Call::new(Program::Lsinitrd)
        .arg(utf8(image)?)
        .timeout(LSINITRD_LIST_TIMEOUT);
    match env.runner.run(&call) {
        Ok(output) => Ok(classify_listing(&output, key_names)),
        Err(ProcessError::OutputTooLarge { .. }) => Ok(Listing::Unreadable),
        Err(error) => Err(error.into()),
    }
}

/// The images at the top of the boot directory the engine does not manage, by
/// the order of their names, when there are key names to look for (none
/// otherwise): the regular files whose names start with `initramfs` and end
/// with `.img`. A link is not followed and is not an image, a directory is not
/// entered (the recovery image of the live medium is in one), and a name that
/// is not text is not the name of an image a boot entry can name. More than
/// [`MAX_UNMANAGED_IMAGES`] are too many to check within the time limits.
fn unmanaged_images(
    env: &Env<'_>,
    managed: &[Image],
    key_names: &[String],
) -> Result<Vec<PathBuf>, InitramfsError> {
    if key_names.is_empty() {
        return Ok(Vec::new());
    }
    let boot = &env.paths.boot;
    let entries = fs::read_dir(boot).map_err(|source| file_error(boot, source))?;
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| file_error(boot, source))?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !name.starts_with(IMAGE_PREFIX) || !name.ends_with(IMAGE_SUFFIX) {
            continue;
        }
        let path = boot.join(&name);
        if managed.iter().any(|image| image.path == path) {
            continue;
        }
        // The type of the entry itself: a link is not followed.
        let kind = entry
            .file_type()
            .map_err(|source| file_error(&path, source))?;
        if !kind.is_file() {
            continue;
        }
        if found.len() >= MAX_UNMANAGED_IMAGES {
            return Err(InitramfsError::Unsupported(Fault::TooManyImages));
        }
        found.push(path);
    }
    found.sort();
    Ok(found)
}

/// `path` as text, for an argument. The paths of the images are built from
/// fixed names, so one that is not text is not what the engine made.
fn utf8(path: &Path) -> Result<&str, InitramfsError> {
    let Some(text) = path.to_str() else {
        return Err(InitramfsError::Unsupported(Fault::NotRegular));
    };
    Ok(text)
}

/// A failed system call on `path`.
fn file_error(path: &Path, source: io::Error) -> InitramfsError {
    InitramfsError::File(FileError::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// What the tests of this crate share about a machine with initramfs images: the
/// image files, the installed kernels and the answer of a healthy `lsinitrd`.
#[cfg(test)]
pub(crate) mod fixtures {
    use std::fs;
    use std::time::Duration;

    use super::{
        Call, Program, DRACUT_TIMEOUT, EXIT_OK, KEY_DIR_IN_IMAGE, LISTING_END,
        LSINITRD_LIST_TIMEOUT, LSINITRD_TIMEOUT, LTS_IMAGE, LTS_PACKAGE, MAIN_IMAGE, MAIN_PACKAGE,
        MAX_UNMANAGED_IMAGES, PKGBASE_FILE,
    };
    use crate::collect::fixtures::Tree;
    use crate::error::ProcessError;
    use crate::process::fake::exit;
    use crate::process::Output;

    /// The time the calls of the worst run take together, in seconds: both
    /// images are read, then each is built, read again and listed.
    pub(crate) const WORST_CASE: Duration = Duration::from_secs(
        2 * LSINITRD_TIMEOUT.as_secs()
            + 2 * (DRACUT_TIMEOUT.as_secs() + 2 * LSINITRD_TIMEOUT.as_secs()),
    );

    /// The time the calls of the worst run of `ensure_images` take together, in
    /// seconds, with key names, two managed images and the most unmanaged ones:
    /// both images are read and listed, then each is built, read, listed for the
    /// modules and listed for its files, then both are listed again, then every
    /// unmanaged image is listed.
    pub(crate) const WORST_CASE_KEYED: Duration = Duration::from_secs(
        2 * (LSINITRD_TIMEOUT.as_secs() + LSINITRD_LIST_TIMEOUT.as_secs())
            + 2 * (DRACUT_TIMEOUT.as_secs()
                + 2 * LSINITRD_TIMEOUT.as_secs()
                + LSINITRD_LIST_TIMEOUT.as_secs())
            + 2 * LSINITRD_LIST_TIMEOUT.as_secs()
            + MAX_UNMANAGED_IMAGES as u64 * LSINITRD_LIST_TIMEOUT.as_secs(),
    );

    /// The version of the `linux` kernel `write_kernel` installs.
    pub(crate) const FIXTURE_KVER: &str = "7.0.1-arch1-1";

    /// The version of the `linux-lts` kernel `write_kernel` installs.
    pub(crate) const FIXTURE_LTS_KVER: &str = "6.6.30-1-lts";

    /// What the images `write_images` writes hold.
    const FIXTURE_IMAGE_BYTES: &[u8] = b"an image";

    /// What `lsinitrd -m` lists for an image that opens an encrypted disk and
    /// resumes from a hibernation image.
    pub(crate) const HEALTHY_MODULES: &str = "dracut modules:\nbash\ncrypt\nresume\nsystemd\n";

    /// The kernel command line of a machine that does not hibernate.
    pub(crate) const FIXTURE_CMDLINE: &str =
        "BOOT_IMAGE=/vmlinuz-linux root=/dev/mapper/cryptroot rw quiet\n";

    /// Writes the two image files, the main one and the lts one, into the boot
    /// directory of `tree`, and the kernel command line [`FIXTURE_CMDLINE`].
    pub(crate) fn write_images(tree: &Tree) {
        fs::create_dir_all(&tree.paths.boot).unwrap();
        tree.write_file(&tree.paths.cmdline, FIXTURE_CMDLINE, 0o644);
        for name in [MAIN_IMAGE, LTS_IMAGE] {
            fs::write(tree.paths.boot.join(name), FIXTURE_IMAGE_BYTES).unwrap();
        }
    }

    /// Installs the kernel directory `version` in `tree`, whose `pkgbase` file
    /// names `package`.
    fn install_kernel(tree: &Tree, version: &str, package: &str) {
        let dir = tree.paths.modules.join(version);
        fs::create_dir_all(&dir).unwrap();
        tree.write_file(&dir.join(PKGBASE_FILE), &format!("{package}\n"), 0o644);
    }

    /// Installs the two kernels of the machine in `tree`: [`FIXTURE_KVER`] of
    /// the `linux` package and [`FIXTURE_LTS_KVER`] of the `linux-lts` package.
    pub(crate) fn write_kernel(tree: &Tree) {
        install_kernel(tree, FIXTURE_KVER, MAIN_PACKAGE);
        install_kernel(tree, FIXTURE_LTS_KVER, LTS_PACKAGE);
    }

    /// What `lsinitrd <image>` prints for an image whose files include the key
    /// files `keys` (file names of the key directory, each with the mode the
    /// installer gives it): a header, the list of the files and the line that
    /// ends the list. Without keys it is the list of an image that holds none.
    pub(crate) fn image_listing(keys: &[&str]) -> String {
        let rule = "=".repeat(72);
        let mut text =
            format!("Image: /boot/initramfs-linux.img: 17M\n{rule}\nVersion: dracut-111\n\n");
        text.push_str(&format!("{rule}\n"));
        text.push_str("drwxr-xr-x   1 root     root            0 Oct 20 10:01 etc\n");
        if !keys.is_empty() {
            text.push_str(&format!(
                "drwxr-xr-x   1 root     root            0 Oct 20 10:01 {KEY_DIR_IN_IMAGE}\n"
            ));
        }
        for key in keys {
            text.push_str(&format!(
                "-r--------   1 root     root           64 Oct 20 10:01 {KEY_DIR_IN_IMAGE}/{key}\n"
            ));
        }
        text.push_str("lrwxrwxrwx   1 root     root            7 Oct 20 10:01 bin -> usr/bin\n");
        text.push_str(&format!("{rule}\n\n{LISTING_END}\n"));
        text
    }

    /// Answers a call of `lsinitrd` as an image that carries no console file,
    /// holds no key file and opens an encrypted disk would: exit code 0 and
    /// nothing printed for the console file (what dracut 111 does for a file the
    /// image lacks), a module list with `crypt` and a complete list of files
    /// without a key file. `None` for any other program. A tree without a
    /// console file and with plain files for its images is current for it.
    pub(crate) fn healthy_lsinitrd(call: &Call) -> Option<Result<Output, ProcessError>> {
        if call.program() != Program::Lsinitrd {
            return None;
        }
        let listing = match call.args().first().map(String::as_str) {
            Some("-m") => HEALTHY_MODULES.to_owned(),
            Some("-f") => String::new(),
            _ => image_listing(&[]),
        };
        Some(exit(EXIT_OK, &listing))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeSet;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;
    use std::rc::Rc;

    use zeroize::Zeroizing;

    use super::fixtures::{
        healthy_lsinitrd, image_listing, write_images, write_kernel, FIXTURE_CMDLINE, FIXTURE_KVER,
        FIXTURE_LTS_KVER, HEALTHY_MODULES, WORST_CASE, WORST_CASE_KEYED,
    };
    use super::*;
    use crate::collect::fixtures::{euid, set_mode, Tree};
    use crate::error::ProcessError;
    use crate::process::fake::{exit, FakeRunner};

    /// The version of the `linux` kernel of the test machines.
    const KVER: &str = FIXTURE_KVER;
    /// The version of the `linux-lts` kernel of the test machines.
    const LTS_KVER: &str = FIXTURE_LTS_KVER;
    /// The console keymap of the test machines.
    const TARGET: &str = "fr-latin9";
    /// The keymap a stale image carries.
    const STALE: &str = "us-acentos";
    // The console files of the keyboard tests. The first five were read back
    // by `lsinitrd -f etc/vconsole.conf` (dracut 111) from an image `dracut`
    // built; `lsinitrd` prints the file byte for byte, no header before it.
    /// The console file `localed` wrote for the layout `de` and the variant
    /// `nodeadkeys` in a test machine: its two comment lines, then `KEYMAP`,
    /// `XKBLAYOUT` and `XKBVARIANT`, in its order. Written into a file by hand.
    const LOCALED_DE_NODEADKEYS: &str = "\
# Written by systemd-localed(8) or systemd-firstboot(1), read by systemd-localed
# and systemd-vconsole-setup(8). Use localectl(1) to update this file.
KEYMAP=de-latin1-nodeadkeys
XKBLAYOUT=de
XKBVARIANT=nodeadkeys
";
    /// The same for the layout `fr` and the variant `bepo`.
    const LOCALED_FR_BEPO: &str = "\
# Written by systemd-localed(8) or systemd-firstboot(1), read by systemd-localed
# and systemd-vconsole-setup(8). Use localectl(1) to update this file.
KEYMAP=fr
XKBLAYOUT=fr
XKBVARIANT=bepo
";
    /// What the installer writes (`KEYMAP=` and nothing else), for `fr`.
    const INSTALLER_FR: &str = "KEYMAP=fr\n";
    /// What the installer writes for `de`: a layout and no variant (`record_shape_keyboard`).
    const INSTALLER_DE: &str = "KEYMAP=de-latin1-nodeadkeys\n";
    /// A file that sets the five lines, written by hand.
    const FIVE_LINES: &str =
        "FONT=ter-v16n\nKEYMAP=us\nXKBLAYOUT=us\nXKBVARIANT=colemak\nXKBMODEL=pc105\nXKBOPTIONS=caps:escape\n";
    /// A file for a machine with two layouts, a variant for the second one and
    /// options that hold colons and commas.
    const TWO_LAYOUTS: &str = "KEYMAP=us\nXKBLAYOUT=us,fr\nXKBVARIANT=,bepo\nXKBMODEL=pc105\nXKBOPTIONS=grp:alt_shift_toggle,compose:ralt\n";
    /// What the live main image holds before a rebuild.
    const MAIN_BYTES: &[u8] = b"the main image, built before the keyboard changed";
    /// What the live lts image holds before a rebuild.
    const LTS_BYTES: &[u8] = b"the lts image, built before the keyboard changed";
    /// The directory of the boot partition that holds the live medium's image.
    const RECOVERY_DIR: &str = "recovery";
    /// What the image of the recovery directory holds.
    const RECOVERY_BYTES: &[u8] = b"the recovery image, the live medium's";
    /// The temporary key file of the root volume.
    const KEY_ROOT: &str = "cryptroot.key";
    /// The temporary key file of a second volume.
    const KEY_DATA: &str = "cryptdata.key";
    /// The kernel command line of a machine that hibernates into the swap file
    /// of its encrypted root.
    const HIBERNATING: &str = "BOOT_IMAGE=/vmlinuz-linux root=/dev/mapper/cryptroot rw resume=/dev/mapper/cryptroot resume_offset=533760 quiet\n";
    /// What `lsinitrd -m` lists for an image that opens an encrypted disk and
    /// cannot read a hibernation image back.
    const MODULES_WITHOUT_RESUME: &str = "dracut modules:\nbash\ncrypt\nsystemd\n";
    /// What an image of the top of the boot directory that the engine does not
    /// manage holds, by default.
    const OTHER_BYTES: &[u8] = b"an image of another kernel, never rebuilt here";

    // The model of the machine: what `lsinitrd` and `dracut` answer and do.

    /// What an image holds, as the programs show it.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Model {
        /// The text of the console file inside the image.
        vconsole: String,
        /// What `lsinitrd -m` prints.
        modules: String,
        /// The key files, by file name, the list of files shows in the key
        /// directory.
        keys: Vec<String>,
    }

    impl Model {
        /// An image whose console file is exactly `text`, that opens an
        /// encrypted disk.
        fn with_file(text: &str) -> Model {
            Model {
                vconsole: text.to_owned(),
                modules: HEALTHY_MODULES.to_owned(),
                keys: Vec::new(),
            }
        }

        /// An image that carries `keymap` and opens an encrypted disk.
        fn carrying(keymap: Option<&str>) -> Model {
            Model::holding(keymap, &[])
        }

        /// An image that carries `keymap`, opens an encrypted disk and holds
        /// the key files `keys`.
        fn holding(keymap: Option<&str>, keys: &[&str]) -> Model {
            let vconsole = match keymap {
                Some(keymap) => format!("KEYMAP={keymap}\nFONT=ter-v16n\n"),
                None => "FONT=ter-v16n\n".to_owned(),
            };
            Model {
                vconsole,
                modules: HEALTHY_MODULES.to_owned(),
                keys: keys.iter().map(|key| (*key).to_owned()).collect(),
            }
        }
    }

    /// What `dracut` does.
    #[derive(Debug, Clone, Copy)]
    enum Dracut {
        /// Builds the image the machine's `built` model describes.
        Succeeds,
        /// Writes a partial file and ends with this exit code.
        ExitsWith(i32),
        /// Writes a partial file and runs out of time.
        TimesOut,
        /// Builds every image but the `number`th one of the call, which ends
        /// with `code` after writing a partial file.
        ExitsOnBuild { number: usize, code: i32 },
    }

    /// What goes wrong between the build and the replacement of an image.
    #[derive(Debug, Clone, Copy)]
    enum Sabotage {
        /// Nothing.
        Nothing,
        /// The boot directory is moved away.
        BootDisappears,
        /// The live main image becomes a directory with something in it.
        ImageBecomesADirectory,
    }

    /// The machine: the images by content, and how the programs behave.
    struct Machine {
        /// The console file of the machine, when it has one.
        file: Option<String>,
        /// The boot directory.
        boot: PathBuf,
        /// The model of each image, by the bytes of its file: a rename moves
        /// the file and its model with it.
        models: BTreeMap<Vec<u8>, Model>,
        /// The model of the image `dracut` builds.
        built: Model,
        dracut: Dracut,
        /// The images `lsinitrd` cannot read, by their bytes.
        unreadable: BTreeSet<Vec<u8>>,
        /// Whether `lsinitrd` cannot be started.
        cannot_start: bool,
        /// Whether `lsinitrd -f` fails on a new image.
        new_keymap_unreadable: bool,
        /// Whether `lsinitrd -m` fails on a new image.
        new_modules_unreadable: bool,
        /// Whether the list of files of a new image cannot be read.
        new_listing_unreadable: bool,
        /// The images whose list of files runs past the output limit, by their
        /// bytes.
        too_large: BTreeSet<Vec<u8>>,
        /// The images whose list of files is cut before its closing line, with
        /// an exit code of 0, by their bytes.
        cut: BTreeSet<Vec<u8>>,
        /// The images that show a key file in their list from the `n`th time it
        /// is listed on, by their bytes: a package hook that wrote the image
        /// while the engine worked.
        key_appears: BTreeMap<Vec<u8>, (usize, String)>,
        /// How many times each image was listed, by its bytes.
        listings: BTreeMap<Vec<u8>, usize>,
        /// Whether a listing runs out of time.
        listing_times_out: bool,
        sabotage: Sabotage,
        /// How many images `dracut` built.
        builds: usize,
    }

    /// The bytes of the image the `number`th run of `dracut` builds.
    fn built_content(number: usize) -> Vec<u8> {
        format!("an image built by dracut, number {number}").into_bytes()
    }

    /// The bytes of the image file at `path`, if it can be read.
    fn read_image(path: &str) -> Option<Vec<u8>> {
        // A file that cannot be read is what `lsinitrd` reports as a failure.
        fs::read(path).ok()
    }

    impl Machine {
        /// The behaviour of a healthy machine.
        fn heal(&mut self) {
            self.built = match &self.file {
                Some(text) => Model::with_file(text),
                None => Model::carrying(None),
            };
            self.dracut = Dracut::Succeeds;
            self.cannot_start = false;
            self.new_keymap_unreadable = false;
            self.new_modules_unreadable = false;
            self.new_listing_unreadable = false;
            self.too_large.clear();
            self.cut.clear();
            self.key_appears.clear();
            self.listing_times_out = false;
            self.sabotage = Sabotage::Nothing;
        }

        fn answer(&mut self, call: &Call) -> Result<Output, ProcessError> {
            let args: Vec<&str> = call.args().iter().map(String::as_str).collect();
            match (call.program(), args.as_slice()) {
                (Program::Lsinitrd, ["-f", "etc/vconsole.conf", image]) => {
                    assert_eq!(call.time_limit(), LSINITRD_TIMEOUT);
                    self.lsinitrd_keymap(image)
                }
                (Program::Lsinitrd, ["-m", image]) => {
                    assert_eq!(call.time_limit(), LSINITRD_TIMEOUT);
                    self.lsinitrd_modules(image)
                }
                (Program::Lsinitrd, [image]) if image.starts_with('/') => {
                    assert_eq!(call.time_limit(), LSINITRD_LIST_TIMEOUT);
                    self.lsinitrd_listing(image)
                }
                (Program::Dracut, ["--force", mode, "--kver", kver, temp]) => {
                    assert_eq!(call.time_limit(), DRACUT_TIMEOUT);
                    self.run_dracut(mode, kver, temp)
                }
                other => panic!("an unexpected call: {other:?}"),
            }
        }

        fn not_started() -> ProcessError {
            ProcessError::Spawn {
                program: Program::Lsinitrd,
                source: io::Error::from(io::ErrorKind::NotFound),
            }
        }

        fn lsinitrd_keymap(&self, image: &str) -> Result<Output, ProcessError> {
            if self.cannot_start {
                return Err(Machine::not_started());
            }
            if self.new_keymap_unreadable && image.ends_with(NEW_SUFFIX) {
                return exit(1, "");
            }
            let Some(bytes) = read_image(image) else {
                return exit(1, "");
            };
            if self.unreadable.contains(&bytes) {
                return exit(1, "");
            }
            let model = self
                .models
                .get(&bytes)
                .expect("the test registers every image it reads");
            // `lsinitrd -f` prints the file as the image holds it, byte for byte
            // and nothing else (dracut 111).
            exit(0, &model.vconsole)
        }

        fn lsinitrd_modules(&mut self, image: &str) -> Result<Output, ProcessError> {
            if self.cannot_start {
                return Err(Machine::not_started());
            }
            let is_new = image.ends_with(NEW_SUFFIX);
            if is_new && self.new_modules_unreadable {
                return exit(1, "");
            }
            let Some(bytes) = read_image(image) else {
                return exit(1, "");
            };
            let modules = self
                .models
                .get(&bytes)
                .expect("the test registers every image it reads")
                .modules
                .clone();
            if is_new {
                self.sabotage_now();
            }
            exit(0, &modules)
        }

        /// What `lsinitrd <image>` does: it prints the list of the files, the
        /// key files of the model among them.
        fn lsinitrd_listing(&mut self, image: &str) -> Result<Output, ProcessError> {
            if self.cannot_start {
                return Err(Machine::not_started());
            }
            if self.listing_times_out {
                return Err(ProcessError::TimedOut {
                    program: Program::Lsinitrd,
                });
            }
            if self.new_listing_unreadable && image.ends_with(NEW_SUFFIX) {
                return exit(6, "");
            }
            let Some(bytes) = read_image(image) else {
                return exit(1, "");
            };
            if self.unreadable.contains(&bytes) {
                return exit(6, "");
            }
            if self.too_large.contains(&bytes) {
                return Err(ProcessError::OutputTooLarge {
                    program: Program::Lsinitrd,
                });
            }
            let count = self.listings.entry(bytes.clone()).or_insert(0);
            *count += 1;
            let count = *count;
            let model = self
                .models
                .get(&bytes)
                .expect("the test registers every image it reads");
            let mut keys: Vec<&str> = model.keys.iter().map(String::as_str).collect();
            if let Some((from, key)) = self.key_appears.get(&bytes) {
                if count >= *from {
                    keys.push(key);
                }
            }
            let text = image_listing(&keys);
            if self.cut.contains(&bytes) {
                let whole = text.split(LISTING_END).next().unwrap_or_default();
                return exit(0, whole);
            }
            exit(0, &text)
        }

        fn sabotage_now(&self) {
            match self.sabotage {
                Sabotage::Nothing => {}
                Sabotage::BootDisappears => {
                    fs::rename(&self.boot, self.boot.with_file_name("boot-away")).unwrap();
                }
                Sabotage::ImageBecomesADirectory => {
                    let live = self.boot.join(MAIN_IMAGE);
                    fs::remove_file(&live).unwrap();
                    fs::create_dir_all(live.join("inside")).unwrap();
                }
            }
        }

        fn run_dracut(
            &mut self,
            mode: &str,
            kver: &str,
            temp: &str,
        ) -> Result<Output, ProcessError> {
            assert_eq!(mode, DRACUT_HOSTONLY);
            // Each image is built for the kernel of its own package.
            let temp_path = Path::new(temp);
            assert_eq!(temp_path.parent(), Some(self.boot.as_path()));
            let name = temp_path.file_name().and_then(OsStr::to_str);
            let main = format!("{MAIN_IMAGE}{NEW_SUFFIX}");
            let lts = format!("{LTS_IMAGE}{NEW_SUFFIX}");
            if name == Some(main.as_str()) {
                assert_eq!(kver, KVER);
            } else if name == Some(lts.as_str()) {
                assert_eq!(kver, LTS_KVER);
            } else {
                panic!("dracut builds a file that is the new file of no managed image");
            }
            self.builds += 1;
            let content = built_content(self.builds);
            fs::write(temp, &content).unwrap();
            match self.dracut {
                Dracut::Succeeds => self.finish_build(content),
                Dracut::ExitsWith(code) => exit(code, ""),
                Dracut::TimesOut => Err(ProcessError::TimedOut {
                    program: Program::Dracut,
                }),
                Dracut::ExitsOnBuild { number, code } if number == self.builds => exit(code, ""),
                Dracut::ExitsOnBuild { .. } => self.finish_build(content),
            }
        }

        /// A build that worked: the image is the one `built` describes.
        fn finish_build(&mut self, content: Vec<u8>) -> Result<Output, ProcessError> {
            self.models.insert(content, self.built.clone());
            exit(0, "")
        }
    }

    // The bench: a tree, the machine and the runner that answers from it.

    struct Bench {
        tree: Tree,
        machine: Rc<RefCell<Machine>>,
        runner: FakeRunner,
    }

    impl Bench {
        /// A machine whose console keymap is `vconsole` (no console file when
        /// `None`), whose main image is `main` and whose lts image is `lts`
        /// (when `None`, a machine without the `linux-lts` kernel: neither its
        /// image file nor its kernel directory).
        fn new(vconsole: Option<&str>, main: Model, lts: Option<Model>) -> Bench {
            let file = vconsole.map(|keymap| format!("KEYMAP={keymap}\nFONT=ter-v16n\n"));
            Bench::with_file(file.as_deref(), main, lts)
        }

        /// [`Bench::new`] for a machine whose console file is exactly `file`
        /// (none when `None`).
        fn with_file(file: Option<&str>, main: Model, lts: Option<Model>) -> Bench {
            let tree = Tree::new();
            write_images(&tree);
            write_kernel(&tree);
            if let Some(text) = file {
                tree.write_file(&tree.paths.vconsole, text, 0o644);
            }
            let boot = tree.paths.boot.clone();
            let mut models = BTreeMap::new();
            fs::write(boot.join(MAIN_IMAGE), MAIN_BYTES).unwrap();
            models.insert(MAIN_BYTES.to_vec(), main);
            match lts {
                Some(model) => {
                    fs::write(boot.join(LTS_IMAGE), LTS_BYTES).unwrap();
                    models.insert(LTS_BYTES.to_vec(), model);
                }
                None => {
                    fs::remove_file(boot.join(LTS_IMAGE)).unwrap();
                    fs::remove_dir_all(tree.paths.modules.join(LTS_KVER)).unwrap();
                }
            }
            let machine = Rc::new(RefCell::new(Machine {
                file: file.map(str::to_owned),
                boot,
                models,
                built: file.map_or_else(|| Model::carrying(None), Model::with_file),
                dracut: Dracut::Succeeds,
                unreadable: BTreeSet::new(),
                cannot_start: false,
                new_keymap_unreadable: false,
                new_modules_unreadable: false,
                new_listing_unreadable: false,
                too_large: BTreeSet::new(),
                cut: BTreeSet::new(),
                key_appears: BTreeMap::new(),
                listings: BTreeMap::new(),
                listing_times_out: false,
                sabotage: Sabotage::Nothing,
                builds: 0,
            }));
            let shared = Rc::clone(&machine);
            let runner = FakeRunner::new(move |call| shared.borrow_mut().answer(call));
            Bench {
                tree,
                machine,
                runner,
            }
        }

        /// The keyboard is `TARGET`; only the main image is stale.
        fn stale_main() -> Bench {
            Bench::new(
                Some(TARGET),
                Model::carrying(Some(STALE)),
                Some(Model::carrying(Some(TARGET))),
            )
        }

        /// The keyboard is `TARGET`; only the lts image is stale.
        fn stale_lts() -> Bench {
            Bench::new(
                Some(TARGET),
                Model::carrying(Some(TARGET)),
                Some(Model::carrying(Some(STALE))),
            )
        }

        /// The keyboard is `TARGET`; both images are stale.
        fn stale_both() -> Bench {
            Bench::new(
                Some(TARGET),
                Model::carrying(Some(STALE)),
                Some(Model::carrying(None)),
            )
        }

        /// The keyboard is `TARGET`; both images carry it.
        fn current() -> Bench {
            Bench::new(
                Some(TARGET),
                Model::carrying(Some(TARGET)),
                Some(Model::carrying(Some(TARGET))),
            )
        }

        /// The keyboard is `TARGET`; both images carry it and hold the key
        /// files `main` and `lts`.
        fn keyed(main: &[&str], lts: &[&str]) -> Bench {
            Bench::new(
                Some(TARGET),
                Model::holding(Some(TARGET), main),
                Some(Model::holding(Some(TARGET), lts)),
            )
        }

        fn run(&self) -> Result<Ensured, InitramfsError> {
            let env = self.tree.env(&self.runner);
            ensure_keymap(&env, euid())
        }

        /// Runs `ensure_images` with the key file names `names`.
        fn run_keys(&self, names: &[&str]) -> Result<Ensured, InitramfsError> {
            let env = self.tree.env(&self.runner);
            let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
            ensure_images(&env, euid(), &names)
        }

        /// Writes the file `name` at the top of the boot directory with `bytes`
        /// and registers what `lsinitrd` shows of it.
        fn add_image(&self, name: &str, bytes: &[u8], model: Model) {
            fs::write(self.tree.paths.boot.join(name), bytes).unwrap();
            self.machine
                .borrow_mut()
                .models
                .insert(bytes.to_vec(), model);
        }

        fn read(&self, name: &str) -> Vec<u8> {
            fs::read(self.tree.paths.boot.join(name)).unwrap()
        }

        /// Gives the machine the kernel command line `text`.
        fn set_cmdline(&self, text: &str) {
            self.tree.write_file(&self.tree.paths.cmdline, text, 0o644);
        }

        /// The files of the boot directory that are new images.
        fn leftovers(&self) -> Vec<String> {
            fs::read_dir(&self.tree.paths.boot)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .filter(|name| name.ends_with(NEW_SUFFIX))
                .collect()
        }

        /// The program and the first argument of every call, in order; the
        /// call that lists the files of an image has the path as its only
        /// argument and shows as `list`.
        fn labels(&self) -> Vec<String> {
            self.runner
                .calls()
                .iter()
                .map(|call| {
                    let first = if call.args().len() == 1 {
                        "list"
                    } else {
                        call.args()[0].as_str()
                    };
                    format!("{} {first}", call.program().name())
                })
                .collect()
        }

        /// The path argument of every call that lists the files of an image.
        fn listed(&self) -> Vec<String> {
            self.runner
                .calls()
                .iter()
                .filter(|call| call.program() == Program::Lsinitrd && call.args().len() == 1)
                .map(|call| call.args()[0].clone())
                .collect()
        }

        /// The arguments of every `dracut` call, in order.
        fn dracut_calls(&self) -> Vec<Vec<String>> {
            self.runner
                .calls()
                .iter()
                .filter(|call| call.program() == Program::Dracut)
                .map(|call| call.args().to_vec())
                .collect()
        }

        /// The path a new image of `name` is built at.
        fn pending(&self, name: &str) -> String {
            let mut file = OsString::from(name);
            file.push(NEW_SUFFIX);
            self.tree.paths.boot.join(file).to_str().unwrap().to_owned()
        }
    }

    /// No part of an error's text is a keymap, a path or the name of the file
    /// a new image is built in. The error of a file names its path in its
    /// cause, which is the error's source and not its text.
    fn assert_holds_no_value(error: &InitramfsError, tree: &Tree) {
        let shown = error.to_string();
        let debug = format!("{error:?}");
        let texts = if matches!(error, InitramfsError::File(_)) {
            vec![shown]
        } else {
            vec![shown, debug]
        };
        let root = tree.root().to_str().unwrap();
        for text in &texts {
            for value in [
                TARGET,
                STALE,
                root,
                "hyprnux-new",
                "bepo",
                "colemak",
                "pc105",
                "caps:escape",
                "alt_shift_toggle",
                "reboot",
                KEY_ROOT,
                KEY_DATA,
                "cryptsetup",
                "resume=",
                "/dev/mapper",
                "533760",
            ] {
                assert!(!text.contains(value), "{text}");
            }
        }
    }

    /// Breaks the machine with `break_it`, runs and returns the error after it
    /// checked that the live images are as they were, that no new file is
    /// left and that a healthy second call finishes the work.
    fn failed_rebuild(break_it: impl FnOnce(&mut Machine)) -> InitramfsError {
        failed_rebuild_on(FIXTURE_CMDLINE, break_it)
    }

    /// [`failed_rebuild`] on a machine started with the kernel command line
    /// `cmdline`.
    fn failed_rebuild_on(cmdline: &str, break_it: impl FnOnce(&mut Machine)) -> InitramfsError {
        failed_rebuild_of(Bench::stale_main(), cmdline, break_it)
    }

    /// [`failed_rebuild_on`] on the machine `bench`, whose main image is the one
    /// that is stale.
    fn failed_rebuild_of(
        bench: Bench,
        cmdline: &str,
        break_it: impl FnOnce(&mut Machine),
    ) -> InitramfsError {
        bench.set_cmdline(cmdline);
        break_it(&mut bench.machine.borrow_mut());
        let error = bench.run().unwrap_err();
        assert_holds_no_value(&error, &bench.tree);
        assert_eq!(bench.read(MAIN_IMAGE), MAIN_BYTES);
        assert_eq!(bench.read(LTS_IMAGE), LTS_BYTES);
        assert!(bench.leftovers().is_empty());
        bench.machine.borrow_mut().heal();
        assert_eq!(bench.run().unwrap(), Ensured::Rebuilt);
        assert_ne!(bench.read(MAIN_IMAGE), MAIN_BYTES);
        assert!(bench.leftovers().is_empty());
        error
    }

    // The pure functions.

    #[test]
    fn a_kernel_command_line_asks_to_resume_by_a_resume_word_that_has_a_value() {
        let cases: [(&str, bool); 14] = [
            ("quiet\n", false),
            ("", false),
            ("resume=/dev/mapper/cryptroot\n", true),
            (
                "resume=UUID=0f0e0d0c-0b0a-4908-8706-050403020100 quiet\n",
                true,
            ),
            (HIBERNATING, true),
            ("quiet\tresume=/dev/sda3\n", true),
            ("quiet\nresume=/dev/sda3\n", true),
            ("resume_offset=533760\n", false),
            ("noresume\n", false),
            ("resume=\n", false),
            ("xresume=/dev/sda3\n", false),
            ("rd.resume=/dev/sda3\n", false),
            ("RESUME=/dev/sda3\n", false),
            ("quiet resume\n", false),
        ];
        for (cmdline, hibernates) in cases {
            let tree = Tree::new();
            tree.write_file(&tree.paths.cmdline, cmdline, 0o644);
            let runner = FakeRunner::new(|_| exit(EXIT_OK, ""));
            let env = tree.env(&runner);
            assert_eq!(
                hibernation_requested(&env).unwrap(),
                hibernates,
                "{cmdline:?}"
            );
            assert!(runner.calls().is_empty(), "{cmdline:?}");
        }
    }

    #[test]
    fn a_kernel_command_line_is_read_within_its_bound_and_must_be_text() {
        let limit = usize::try_from(CMDLINE_MAX_BYTES).unwrap();
        let tree = Tree::new();
        let runner = FakeRunner::new(|_| exit(EXIT_OK, ""));
        let env = tree.env(&runner);
        assert!(matches!(
            hibernation_requested(&env),
            Err(InitramfsError::File(_))
        ));
        fs::write(&tree.paths.cmdline, b"\xff\xfe").unwrap();
        assert!(matches!(
            hibernation_requested(&env),
            Err(InitramfsError::File(_))
        ));
        fs::write(&tree.paths.cmdline, vec![b'a'; limit]).unwrap();
        assert!(!hibernation_requested(&env).unwrap());
        fs::write(&tree.paths.cmdline, vec![b'a'; limit + 1]).unwrap();
        assert!(matches!(
            hibernation_requested(&env),
            Err(InitramfsError::File(_))
        ));
    }

    /// The `KEYMAP` of the console file `text`.
    fn keymap_of(text: &str) -> Result<Option<String>, Fault> {
        console_of(text).map(|console| console.keymap)
    }

    /// The five lines of the console file `text`, `None` for a line it does not
    /// set.
    fn five(
        keymap: Option<&str>,
        layout: Option<&str>,
        variant: Option<&str>,
        model: Option<&str>,
        options: Option<&str>,
    ) -> Console {
        let own = |value: Option<&str>| value.map(str::to_owned);
        Console {
            keymap: own(keymap),
            layout: own(layout),
            variant: own(variant),
            model: own(model),
            options: own(options),
        }
    }

    #[test]
    fn the_keymap_of_a_text_is_its_last_assignment_read_as_a_shell_reads_it() {
        let cases: [(&str, Option<&str>); 20] = [
            ("KEYMAP=us\n", Some("us")),
            ("KEYMAP=us", Some("us")),
            ("KEYMAP=\"fr-latin9\"\n", Some("fr-latin9")),
            ("KEYMAP='de'\n", Some("de")),
            ("KEYMAP=us\nKEYMAP=fr\n", Some("fr")),
            ("KEYMAP=us\nKEYMAP=\n", None),
            ("KEYMAP=bad value\nKEYMAP=us\n", Some("us")),
            ("KEYMAP_TOGGLE=us\n", None),
            (
                "KEYMAP_TOGGLE=us\nKEYMAP=fr\nKEYMAP_TOGGLE=de\n",
                Some("fr"),
            ),
            ("# KEYMAP=us\n", None),
            ("FONT=ter-v16n\n\n", None),
            (
                "Image: /boot/initramfs-linux.img: 12M\n=====\nKEYMAP=fr\n",
                Some("fr"),
            ),
            ("KEYMAP=\n", None),
            ("KEYMAP=\"\"\n", None),
            ("KEYMAP= us \n", Some("us")),
            ("KEYMAP=\" us \"\n", Some("us")),
            ("KEYMAP=US\n", Some("US")),
            ("KEYMAP=a.b_c,d+e-f\n", Some("a.b_c,d+e-f")),
            ("KEYMAP=us\r\n", Some("us")),
            ("", None),
        ];
        for (text, expected) in cases {
            assert_eq!(keymap_of(text), Ok(expected.map(str::to_owned)), "{text:?}");
        }
    }

    #[test]
    fn a_keymap_of_sixty_four_characters_is_accepted_and_one_more_is_refused() {
        let longest = "a".repeat(KEYMAP_MAX);
        assert_eq!(
            keymap_of(&format!("KEYMAP={longest}\n")),
            Ok(Some(longest.clone()))
        );
        assert_eq!(
            keymap_of(&format!("KEYMAP={longest}a\n")),
            Err(Fault::Keymap)
        );
    }

    #[test]
    fn a_keymap_that_is_not_a_plain_name_is_refused() {
        let refused = [
            "KEYMAP=us fr\n",
            "KEYMAP=\"us\n",
            "KEYMAP=\"'us'\"\n",
            "KEYMAP=\"us'\n",
            "KEYMAP=$(reboot)\n",
            "KEYMAP=us;\n",
            "KEYMAP=../etc\n",
            "KEYMAP=\u{e9}\n",
            "KEYMAP=us\nKEYMAP=a b\n",
            "KEYMAP=\"\n",
        ];
        for text in refused {
            assert_eq!(keymap_of(text), Err(Fault::Keymap), "{text:?}");
        }
    }

    #[test]
    fn the_five_lines_of_a_console_file_are_each_its_last_assignment() {
        let cases = [
            ("", five(None, None, None, None, None)),
            ("FONT=ter-v16n\n", Console::default()),
            (INSTALLER_FR, five(Some("fr"), None, None, None, None)),
            (
                LOCALED_DE_NODEADKEYS,
                five(
                    Some("de-latin1-nodeadkeys"),
                    Some("de"),
                    Some("nodeadkeys"),
                    None,
                    None,
                ),
            ),
            (
                LOCALED_FR_BEPO,
                five(Some("fr"), Some("fr"), Some("bepo"), None, None),
            ),
            (
                FIVE_LINES,
                five(
                    Some("us"),
                    Some("us"),
                    Some("colemak"),
                    Some("pc105"),
                    Some("caps:escape"),
                ),
            ),
            // Several layouts, a variant for the second one, options with
            // colons: all accepted as they are.
            (
                TWO_LAYOUTS,
                five(
                    Some("us"),
                    Some("us,fr"),
                    Some(",bepo"),
                    Some("pc105"),
                    Some("grp:alt_shift_toggle,compose:ralt"),
                ),
            ),
            // A layout alone, as `localectl` writes it for a pair with no
            // console keymap.
            ("XKBLAYOUT=za\n", five(None, Some("za"), None, None, None)),
            // The later assignment wins, on each line.
            (
                "XKBLAYOUT=de\nXKBLAYOUT=fr\nXKBVARIANT=x\nXKBVARIANT=\n",
                five(None, Some("fr"), None, None, None),
            ),
            // An earlier assignment that is not plain is overridden.
            (
                "XKBMODEL=a b\nXKBMODEL=pc105\n",
                five(None, None, None, Some("pc105"), None),
            ),
            // Quotes and blanks go, as for the keymap.
            (
                "XKBLAYOUT=\"fr\"\nXKBVARIANT='bepo'\nXKBOPTIONS= compose:ralt \n",
                five(None, Some("fr"), Some("bepo"), None, Some("compose:ralt")),
            ),
            // Only a line that starts with the key counts.
            (
                "# XKBLAYOUT=fr\nXKBLAYOUTS=fr\nXKBVARIANT_TOGGLE=bepo\n XKBMODEL=pc105\n",
                Console::default(),
            ),
            // A file as `lsinitrd` prints it, with a CRLF line end.
            (
                "KEYMAP=fr\r\nXKBLAYOUT=fr\r\n",
                five(Some("fr"), Some("fr"), None, None, None),
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(console_of(text), Ok(expected), "{text:?}");
        }
    }

    #[test]
    fn an_x_keyboard_line_of_two_hundred_fifty_six_bytes_is_accepted_and_one_more_is_refused() {
        let longest = "a".repeat(XKB_MAX);
        for key in [
            XKB_LAYOUT_KEY,
            XKB_VARIANT_KEY,
            XKB_MODEL_KEY,
            XKB_OPTIONS_KEY,
        ] {
            let console = console_of(&format!("{key}{longest}\n")).unwrap();
            let held = [
                console.layout,
                console.variant,
                console.model,
                console.options,
            ];
            assert_eq!(
                held.iter().flatten().collect::<Vec<_>>(),
                [&longest],
                "{key}"
            );
            assert_eq!(
                console_of(&format!("{key}{longest}a\n")),
                Err(Fault::Keymap),
                "{key}"
            );
        }
    }

    #[test]
    fn an_x_keyboard_value_that_is_not_plain_is_refused_whichever_line_holds_it() {
        let refused = [
            "us fr",
            "\"us",
            "\"'us'\"",
            "us'",
            "$(reboot)",
            "us;reboot",
            "../etc",
            "\u{e9}",
            "caps:escape\tctrl:nocaps",
            "us|fr",
            "us=fr",
            "us\\",
        ];
        for key in [
            XKB_LAYOUT_KEY,
            XKB_VARIANT_KEY,
            XKB_MODEL_KEY,
            XKB_OPTIONS_KEY,
        ] {
            for value in refused {
                for text in [
                    format!("{key}{value}\n"),
                    format!("KEYMAP=us\n{key}{value}\nFONT=ter-v16n\n"),
                ] {
                    assert_eq!(console_of(&text), Err(Fault::Keymap), "{text:?}");
                }
            }
        }
        // The keymap keeps its own, narrower set: no colon.
        assert_eq!(keymap_of("KEYMAP=a:b\n"), Err(Fault::Keymap));
        assert!(console_of("XKBOPTIONS=a:b\n").is_ok());
        // The line that wins is the one that is read.
        assert_eq!(
            console_of("XKBLAYOUT=fr\nXKBLAYOUT=a b\n"),
            Err(Fault::Keymap)
        );
    }

    #[test]
    fn a_module_is_listed_when_a_line_of_the_listing_is_its_name() {
        let cases = [
            ("dracut modules:\nbash\ncrypt\nsystemd\n", true),
            ("   crypt  \n", true),
            ("crypt", true),
            ("crypt-gpg\n", false),
            ("cryptsetup crypt\n", false),
            ("dracut modules:\n", false),
            ("", false),
        ];
        for (text, listed) in cases {
            assert_eq!(has_module(text, CRYPT_MODULE), listed, "{text:?}");
        }
    }

    #[test]
    fn a_kernel_name_is_a_plain_name_that_does_not_start_with_a_dot() {
        for name in ["7.0.1-arch1-1", "6.6.30-1-lts", "6.1.0+", "a", "6.1_rc2"] {
            assert!(kernel_name_ok(name), "{name}");
        }
        let longest = "k".repeat(KERNEL_NAME_MAX);
        assert!(kernel_name_ok(&longest));
        let too_long = format!("{longest}k");
        let refused = [
            "",
            ".hidden",
            "..",
            "a/b",
            "a b",
            "\u{e9}",
            "a\nb",
            too_long.as_str(),
        ];
        for name in refused {
            assert!(!kernel_name_ok(name), "{name:?}");
        }
    }

    #[test]
    fn every_fault_has_a_distinct_kebab_case_name_that_is_its_text() {
        let mut names: Vec<&str> = Fault::ALL.iter().map(|fault| fault.name()).collect();
        for fault in Fault::ALL {
            assert_eq!(fault.to_string(), fault.name());
        }
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), Fault::ALL.len());
        for name in names {
            assert!(
                name.bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'-'),
                "{name}"
            );
        }
    }

    #[test]
    fn a_path_that_is_not_text_cannot_be_an_argument() {
        let path = Path::new(OsStr::from_bytes(b"/boot/\xff"));
        assert!(matches!(
            utf8(path),
            Err(InitramfsError::Unsupported(Fault::NotRegular))
        ));
        assert_eq!(utf8(Path::new("/boot/a")).unwrap(), "/boot/a");
    }

    // The key files.

    /// A names list from the file names `names`.
    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    /// What a finished `lsinitrd` call shows: the exit code and the output.
    fn finished(code: i32, stdout: &[u8]) -> Output {
        Output {
            code,
            stdout: Zeroizing::new(stdout.to_vec()),
            stderr: Vec::new(),
        }
    }

    #[test]
    fn a_key_file_name_is_a_plain_name_that_ends_with_dot_key() {
        let longest = format!(
            "{}{KEY_SUFFIX}",
            "a".repeat(KEY_NAME_MAX - KEY_SUFFIX.len())
        );
        let accepted = [
            "cryptroot.key",
            "cryptdata.key",
            "hyprnux-data.key",
            "a.key",
            "a_b.c-d.key",
            "9.key",
            "a.key.key",
            longest.as_str(),
        ];
        for name in accepted {
            assert!(key_name_ok(name), "{name}");
        }
        let too_long = format!("a{longest}");
        let refused = [
            "",
            ".key",
            ".hidden.key",
            "..key",
            "cryptroot",
            "cryptroot.ke",
            "cryptroot.key ",
            "cryptroot.key.bak",
            "crypt root.key",
            "dir/cryptroot.key",
            "/cryptroot.key",
            "../cryptroot.key",
            "cryptroot.key/",
            "cryptroot\n.key",
            "cryptroot.key\0",
            "\u{e9}.key",
            "cryptroot.KEY",
            too_long.as_str(),
        ];
        for name in refused {
            assert!(!key_name_ok(name), "{name:?}");
        }
        assert_eq!(longest.len(), KEY_NAME_MAX);
    }

    #[test]
    fn a_line_of_a_listing_lists_a_key_file_when_its_path_is_the_path_of_the_key() {
        let keys = names(&[KEY_ROOT, KEY_DATA]);
        let listed = [
            "-r--------   1 root     root           64 Oct 20 10:01 etc/cryptsetup-keys.d/cryptroot.key",
            "-r--------   1 root     root           64 Oct 20 10:01 etc/cryptsetup-keys.d/cryptdata.key\n",
            "-r--------   1 root     root           64 Oct 20 10:01 etc/cryptsetup-keys.d/cryptroot.key   ",
            "-r--------   1 root     root           64 Oct 20 10:01 ./etc/cryptsetup-keys.d/cryptroot.key",
            "-r--------   1 root     root           64 Oct 20 10:01 /etc/cryptsetup-keys.d/cryptroot.key",
            "-r-------- root/root                64 2026-10-20 10:01 squashfs-root/etc/cryptsetup-keys.d/cryptroot.key",
            "  131093      4 -r--------   1 root     root           64 Oct 20 10:01 erofs-root/etc/cryptsetup-keys.d/cryptdata.key",
            "lrwxrwxrwx   1 root     root           11 Oct 20 10:01 etc/cryptsetup-keys.d/cryptroot.key -> /run/other",
            "a line\n-r--------   1 root     root           64 Oct 20 10:01 etc/cryptsetup-keys.d/cryptdata.key\nanother",
        ];
        for text in listed {
            assert!(lists_key(text, &keys), "{text:?}");
        }
        let not_listed = [
            "",
            "drwxr-xr-x   1 root     root            0 Oct 20 10:01 etc/cryptsetup-keys.d",
            "drwxr-xr-x   1 root     root            0 Oct 20 10:01 etc/cryptsetup-keys.d/",
            "-r--------   1 root     root           64 Oct 20 10:01 etc/cryptsetup-keys.d/other.key",
            "-r--------   1 root     root           64 Oct 20 10:01 etc/cryptsetup-keys.d/cryptroot.key.bak",
            "-r--------   1 root     root           64 Oct 20 10:01 etc/cryptsetup-keys.d/xcryptroot.key",
            "-r--------   1 root     root           64 Oct 20 10:01 etc/cryptsetup-keys.d/sub/cryptroot.key",
            "-r--------   1 root     root           64 Oct 20 10:01 usr/etc/cryptsetup-keys.d/cryptroot.key",
            "-r--------   1 root     root           64 Oct 20 10:01 etc/cryptsetup-keys.dx/cryptroot.key",
            "-r--------   1 root     root           64 Oct 20 10:01 etc/cryptroot.key",
            "-r--------   1 root     root           64 Oct 20 10:01 cryptroot.key",
            // A link that points at a key file is not a key file.
            "lrwxrwxrwx   1 root     root           29 Oct 20 10:01 etc/pointer -> /etc/cryptsetup-keys.d/cryptroot.key",
            "Arguments: --hostonly --kver '7.0.1-arch1-1'",
        ];
        for text in not_listed {
            assert!(!lists_key(text, &keys), "{text:?}");
        }
        // Without key names nothing is listed.
        assert!(!lists_key(&image_listing(&[KEY_ROOT]), &[]));
    }

    #[test]
    fn the_listing_the_fixture_prints_names_exactly_the_key_files_it_is_given() {
        let keys = names(&[KEY_ROOT]);
        assert!(lists_key(&image_listing(&[KEY_ROOT]), &keys));
        assert!(!lists_key(&image_listing(&[KEY_DATA]), &keys));
        assert!(!lists_key(&image_listing(&[]), &keys));
        let healthy = Call::new(Program::Lsinitrd).arg("/boot/x");
        let output = healthy_lsinitrd(&healthy).unwrap().unwrap();
        assert_eq!(classify_listing(&output, &keys), Listing::Clean);
    }

    #[test]
    fn a_listing_is_clean_only_when_it_is_whole_and_names_no_key_file() {
        let keys = names(&[KEY_ROOT]);
        let clean = image_listing(&[]);
        let holds = image_listing(&[KEY_ROOT]);
        let cases: [(i32, &[u8], Listing); 11] = [
            (0, clean.as_bytes(), Listing::Clean),
            (0, holds.as_bytes(), Listing::Holds),
            // A cpio that cut its list still has the key files it did list.
            (6, holds.as_bytes(), Listing::Holds),
            (6, clean.as_bytes(), Listing::Unreadable),
            (1, clean.as_bytes(), Listing::Unreadable),
            (1, b"", Listing::Unreadable),
            // `lsinitrd` exits with 0 and stops after the early part of an image
            // when `skipcpio` is missing: no closing line.
            (
                0,
                b"Image: x: 17M\n=====\nEarly CPIO image\n=====\n=====\n",
                Listing::Unreadable,
            ),
            (0, b"", Listing::Unreadable),
            // The closing line is a whole line.
            (0, b"a\nxdracut cmdline:\n", Listing::Unreadable),
            // A name that is not text does not hide the list.
            (
                0,
                b"-rw-r--r-- 1 root root 0 Oct 20 10:01 usr/share/\xff\n=====\n\ndracut cmdline:\n",
                Listing::Clean,
            ),
            (
                0,
                b"-rw-r--r-- 1 root root 0 Oct 20 10:01 usr/share/\xff\n-r-------- 1 root root 64 Oct 20 10:01 etc/cryptsetup-keys.d/cryptroot.key\n=====\n\ndracut cmdline:\n",
                Listing::Holds,
            ),
        ];
        for (code, stdout, expected) in cases {
            let output = finished(code, stdout);
            assert_eq!(
                classify_listing(&output, &keys),
                expected,
                "{code} {:?}",
                String::from_utf8_lossy(stdout)
            );
        }
    }

    // Images that are current.

    #[test]
    fn images_that_carry_the_console_keymap_are_current_and_nothing_is_built() {
        let bench = Bench::current();
        assert_eq!(bench.run().unwrap(), Ensured::Current);
        assert_eq!(bench.labels(), ["lsinitrd -f", "lsinitrd -f"]);
        assert_eq!(bench.read(MAIN_IMAGE), MAIN_BYTES);
        assert_eq!(bench.read(LTS_IMAGE), LTS_BYTES);
    }

    #[test]
    fn a_machine_without_a_keymap_and_images_without_one_is_current() {
        let tree = Tree::new();
        write_images(&tree);
        write_kernel(&tree);
        let runner = FakeRunner::new(|call| healthy_lsinitrd(call).expect("only lsinitrd runs"));
        let env = tree.env(&runner);
        assert_eq!(ensure_keymap(&env, euid()).unwrap(), Ensured::Current);
        assert_eq!(runner.calls().len(), 2);
        // A console file that sets no keymap is the same as no console file.
        tree.write_file(&tree.paths.vconsole, "FONT=ter-v16n\n", 0o644);
        assert_eq!(ensure_keymap(&env, euid()).unwrap(), Ensured::Current);
    }

    #[test]
    fn the_healthy_answer_is_given_to_lsinitrd_only() {
        let listing = Call::new(Program::Lsinitrd).arg("-m").arg("/boot/x");
        let output = healthy_lsinitrd(&listing).unwrap().unwrap();
        assert_eq!(output.code, 0);
        assert!(has_module(
            std::str::from_utf8(&output.stdout).unwrap(),
            CRYPT_MODULE
        ));
        let file = Call::new(Program::Lsinitrd)
            .arg("-f")
            .arg("etc/vconsole.conf");
        assert!(healthy_lsinitrd(&file).unwrap().unwrap().stdout.is_empty());
        assert!(healthy_lsinitrd(&Call::new(Program::Dracut)).is_none());
    }

    // Images that are rebuilt.

    #[test]
    fn a_stale_main_image_is_rebuilt_beside_the_live_one_and_replaces_it() {
        let bench = Bench::stale_main();
        assert_eq!(bench.run().unwrap(), Ensured::Rebuilt);
        let temp = bench.pending(MAIN_IMAGE);
        assert_eq!(
            bench.dracut_calls(),
            [vec!["--force", "--hostonly", "--kver", KVER, temp.as_str()]]
        );
        assert_eq!(bench.read(MAIN_IMAGE), built_content(1));
        assert_eq!(bench.read(LTS_IMAGE), LTS_BYTES);
        assert!(bench.leftovers().is_empty());
        assert_eq!(
            bench.labels(),
            [
                "lsinitrd -f",
                "lsinitrd -f",
                "dracut --force",
                "lsinitrd -f",
                "lsinitrd -m"
            ]
        );
        // The work is done: the next call builds nothing.
        assert_eq!(bench.run().unwrap(), Ensured::Current);
        assert_eq!(bench.dracut_calls().len(), 1);
    }

    #[test]
    fn a_stale_lts_image_is_rebuilt_alone_for_the_lts_kernel() {
        let bench = Bench::stale_lts();
        assert_eq!(bench.run().unwrap(), Ensured::Rebuilt);
        let temp = bench.pending(LTS_IMAGE);
        assert_eq!(
            bench.dracut_calls(),
            [vec![
                "--force",
                "--hostonly",
                "--kver",
                LTS_KVER,
                temp.as_str()
            ]]
        );
        assert_eq!(bench.read(MAIN_IMAGE), MAIN_BYTES);
        assert_eq!(bench.read(LTS_IMAGE), built_content(1));
        assert!(bench.leftovers().is_empty());
    }

    #[test]
    fn two_stale_images_are_rebuilt_one_at_a_time_the_main_one_first() {
        let bench = Bench::stale_both();
        assert_eq!(bench.run().unwrap(), Ensured::Rebuilt);
        let main = bench.pending(MAIN_IMAGE);
        let lts = bench.pending(LTS_IMAGE);
        assert_eq!(
            bench.dracut_calls(),
            [
                vec!["--force", "--hostonly", "--kver", KVER, main.as_str()],
                vec!["--force", "--hostonly", "--kver", LTS_KVER, lts.as_str()],
            ]
        );
        assert_eq!(
            bench.labels(),
            [
                "lsinitrd -f",
                "lsinitrd -f",
                "dracut --force",
                "lsinitrd -f",
                "lsinitrd -m",
                "dracut --force",
                "lsinitrd -f",
                "lsinitrd -m"
            ]
        );
        assert_eq!(bench.read(MAIN_IMAGE), built_content(1));
        assert_eq!(bench.read(LTS_IMAGE), built_content(2));
        assert!(bench.leftovers().is_empty());
    }

    #[test]
    fn a_machine_without_a_console_file_rebuilds_an_image_that_carries_a_keymap() {
        let bench = Bench::new(None, Model::carrying(Some(STALE)), None);
        assert_eq!(bench.run().unwrap(), Ensured::Rebuilt);
        assert_eq!(bench.read(MAIN_IMAGE), built_content(1));
        assert_eq!(bench.run().unwrap(), Ensured::Current);
    }

    #[test]
    fn an_image_that_lsinitrd_cannot_read_is_stale_and_rebuilt() {
        let bench = Bench::current();
        bench
            .machine
            .borrow_mut()
            .unreadable
            .insert(MAIN_BYTES.to_vec());
        assert_eq!(bench.run().unwrap(), Ensured::Rebuilt);
        assert_eq!(bench.dracut_calls().len(), 1);
        assert_eq!(bench.dracut_calls()[0][1], "--hostonly");
        assert_eq!(bench.read(MAIN_IMAGE), built_content(1));
        assert_eq!(bench.read(LTS_IMAGE), LTS_BYTES);
    }

    #[test]
    fn an_image_whose_keymap_is_malformed_is_stale_and_rebuilt() {
        let malformed = Model {
            vconsole: "KEYMAP=us fr\n".to_owned(),
            ..Model::carrying(None)
        };
        let bench = Bench::new(Some(TARGET), malformed, None);
        assert_eq!(bench.run().unwrap(), Ensured::Rebuilt);
        assert_eq!(bench.read(MAIN_IMAGE), built_content(1));
    }

    #[test]
    fn an_lsinitrd_that_cannot_start_is_an_error_and_not_a_stale_image() {
        let bench = Bench::current();
        bench.machine.borrow_mut().cannot_start = true;
        let error = bench.run().unwrap_err();
        assert!(
            matches!(
                error,
                InitramfsError::Process(ProcessError::Spawn {
                    program: Program::Lsinitrd,
                    ..
                })
            ),
            "{error}"
        );
        assert_holds_no_value(&error, &bench.tree);
        assert!(bench.dracut_calls().is_empty());
        assert_eq!(bench.read(MAIN_IMAGE), MAIN_BYTES);
    }

    #[test]
    fn a_new_image_file_left_by_a_cut_run_is_removed_without_being_followed() {
        let bench = Bench::stale_main();
        let boot = bench.tree.paths.boot.clone();
        fs::write(boot.join("elsewhere"), "keep").unwrap();
        symlink(
            boot.join("elsewhere"),
            boot.join(format!("{MAIN_IMAGE}{NEW_SUFFIX}")),
        )
        .unwrap();
        assert_eq!(bench.run().unwrap(), Ensured::Rebuilt);
        assert_eq!(fs::read(boot.join("elsewhere")).unwrap(), b"keep");
        assert_eq!(bench.read(MAIN_IMAGE), built_content(1));
        assert!(bench.leftovers().is_empty());
    }

    // Failures of a rebuild.

    #[test]
    fn a_dracut_that_exits_with_a_code_leaves_the_live_images_whole() {
        let error = failed_rebuild(|machine| machine.dracut = Dracut::ExitsWith(1));
        assert!(
            matches!(
                error,
                InitramfsError::ProgramFailed {
                    program: Program::Dracut,
                    code: 1
                }
            ),
            "{error}"
        );
    }

    #[test]
    fn a_dracut_that_runs_out_of_time_leaves_the_live_images_whole() {
        let error = failed_rebuild(|machine| machine.dracut = Dracut::TimesOut);
        assert!(
            matches!(
                error,
                InitramfsError::Process(ProcessError::TimedOut {
                    program: Program::Dracut
                })
            ),
            "{error}"
        );
    }

    #[test]
    fn a_new_image_with_another_keymap_never_replaces_the_live_one() {
        let error = failed_rebuild(|machine| machine.built = Model::carrying(Some("us-intl")));
        assert!(
            matches!(error, InitramfsError::Unsupported(Fault::KeymapMismatch)),
            "{error}"
        );
    }

    #[test]
    fn a_new_image_whose_five_lines_are_not_the_machines_never_replaces_the_live_one() {
        // `dracut` built an image, but its console file is not the machine's:
        // it has the keymap and no X keyboard (the splash would type on the
        // console keymap again), another variant, another model, other options,
        // or nothing.
        for built in [
            INSTALLER_FR,
            "KEYMAP=fr\nXKBLAYOUT=fr\nXKBVARIANT=oss\n",
            "KEYMAP=fr\nXKBLAYOUT=fr\nXKBVARIANT=bepo\nXKBMODEL=pc105\n",
            "KEYMAP=fr\nXKBLAYOUT=fr\nXKBVARIANT=bepo\nXKBOPTIONS=caps:escape\n",
            "KEYMAP=fr\nXKBLAYOUT=be\nXKBVARIANT=bepo\n",
            "XKBLAYOUT=fr\nXKBVARIANT=bepo\n",
            "",
        ] {
            let bench = keyboard_bench(LOCALED_FR_BEPO, INSTALLER_FR);
            let error = failed_rebuild_of(bench, FIXTURE_CMDLINE, |machine| {
                machine.built = Model::with_file(built);
            });
            assert!(
                matches!(error, InitramfsError::Unsupported(Fault::KeymapMismatch)),
                "{built:?}: {error}"
            );
        }
    }

    #[test]
    fn a_new_image_with_a_value_that_is_not_plain_never_replaces_the_live_one() {
        let bench = keyboard_bench(LOCALED_FR_BEPO, INSTALLER_FR);
        let error = failed_rebuild_of(bench, FIXTURE_CMDLINE, |machine| {
            machine.built = Model::with_file("KEYMAP=fr\nXKBLAYOUT=fr\nXKBVARIANT=be po\n");
        });
        assert!(
            matches!(error, InitramfsError::Unsupported(Fault::KeymapMismatch)),
            "{error}"
        );
    }

    #[test]
    fn a_new_image_without_the_crypt_module_never_replaces_the_live_one() {
        let error = failed_rebuild(|machine| {
            machine.built.modules = "dracut modules:\nbash\nsystemd\n".to_owned();
        });
        assert!(
            matches!(error, InitramfsError::Unsupported(Fault::ModuleMissing)),
            "{error}"
        );
    }

    #[test]
    fn a_new_image_whose_keymap_cannot_be_read_never_replaces_the_live_one() {
        let error = failed_rebuild(|machine| machine.new_keymap_unreadable = true);
        assert!(
            matches!(error, InitramfsError::Unsupported(Fault::KeymapMismatch)),
            "{error}"
        );
    }

    #[test]
    fn a_new_image_whose_modules_cannot_be_listed_never_replaces_the_live_one() {
        let error = failed_rebuild(|machine| machine.new_modules_unreadable = true);
        assert!(
            matches!(error, InitramfsError::Unsupported(Fault::ModuleMissing)),
            "{error}"
        );
    }

    #[test]
    fn a_new_image_without_the_resume_module_never_replaces_the_live_one_of_a_machine_that_hibernates(
    ) {
        let error = failed_rebuild_on(HIBERNATING, |machine| {
            machine.built.modules = MODULES_WITHOUT_RESUME.to_owned();
        });
        assert!(
            matches!(error, InitramfsError::Unsupported(Fault::ModuleMissing)),
            "{error}"
        );
    }

    #[test]
    fn a_new_image_that_lists_the_resume_module_replaces_the_live_one_of_a_machine_that_hibernates()
    {
        let bench = Bench::stale_main();
        bench.set_cmdline(HIBERNATING);
        assert_eq!(bench.run().unwrap(), Ensured::Rebuilt);
        assert_ne!(bench.read(MAIN_IMAGE), MAIN_BYTES);
        assert!(bench.leftovers().is_empty());
        let asked = bench
            .runner
            .calls()
            .iter()
            .filter(|call| call.program() == Program::Lsinitrd && call.args()[0] == "-m")
            .count();
        assert_eq!(asked, 1);
    }

    #[test]
    fn a_machine_that_does_not_hibernate_takes_a_new_image_without_the_resume_module() {
        let bench = Bench::stale_main();
        bench.machine.borrow_mut().built.modules = MODULES_WITHOUT_RESUME.to_owned();
        assert_eq!(bench.run().unwrap(), Ensured::Rebuilt);
        assert_ne!(bench.read(MAIN_IMAGE), MAIN_BYTES);
    }

    #[test]
    fn a_word_that_only_looks_like_resume_does_not_make_the_machine_hibernate() {
        let bench = Bench::stale_main();
        bench.set_cmdline("noresume resume_offset=533760 resume= quiet\n");
        bench.machine.borrow_mut().built.modules = MODULES_WITHOUT_RESUME.to_owned();
        assert_eq!(bench.run().unwrap(), Ensured::Rebuilt);
    }

    #[test]
    fn a_refused_main_image_stops_the_call_before_the_lts_image_is_built() {
        let bench = Bench::stale_both();
        bench.set_cmdline(HIBERNATING);
        bench.machine.borrow_mut().built.modules = MODULES_WITHOUT_RESUME.to_owned();
        let error = bench.run().unwrap_err();
        assert!(
            matches!(error, InitramfsError::Unsupported(Fault::ModuleMissing)),
            "{error}"
        );
        assert_holds_no_value(&error, &bench.tree);
        assert_eq!(bench.dracut_calls().len(), 1);
        assert_eq!(bench.read(MAIN_IMAGE), MAIN_BYTES);
        assert_eq!(bench.read(LTS_IMAGE), LTS_BYTES);
        assert!(bench.leftovers().is_empty());
    }

    #[test]
    fn a_command_line_that_cannot_be_read_refuses_the_rebuild_before_dracut_runs() {
        let limit = usize::try_from(CMDLINE_MAX_BYTES).unwrap();
        let breaks: [(&str, Option<Vec<u8>>); 3] = [
            ("missing", None),
            ("not text", Some(b"\xff\xfe".to_vec())),
            ("too large", Some(vec![b'a'; limit + 1])),
        ];
        for (name, content) in breaks {
            let bench = Bench::stale_main();
            match content {
                Some(bytes) => fs::write(&bench.tree.paths.cmdline, bytes).unwrap(),
                None => fs::remove_file(&bench.tree.paths.cmdline).unwrap(),
            }
            let error = bench.run().unwrap_err();
            assert!(matches!(error, InitramfsError::File(_)), "{name}: {error}");
            assert_holds_no_value(&error, &bench.tree);
            assert!(bench.dracut_calls().is_empty(), "{name}");
            assert_eq!(bench.read(MAIN_IMAGE), MAIN_BYTES, "{name}");
            assert_eq!(bench.read(LTS_IMAGE), LTS_BYTES, "{name}");
            assert!(bench.leftovers().is_empty(), "{name}");
            bench.set_cmdline(FIXTURE_CMDLINE);
            assert_eq!(bench.run().unwrap(), Ensured::Rebuilt, "{name}");
        }
    }

    #[test]
    fn the_command_line_is_not_read_when_every_image_is_current() {
        let bench = Bench::current();
        fs::remove_file(&bench.tree.paths.cmdline).unwrap();
        assert_eq!(bench.run().unwrap(), Ensured::Current);
        assert!(bench.dracut_calls().is_empty());
    }

    #[test]
    fn a_boot_directory_that_vanishes_before_the_replacement_leaves_the_live_image_whole() {
        let bench = Bench::stale_main();
        bench.machine.borrow_mut().sabotage = Sabotage::BootDisappears;
        let error = bench.run().unwrap_err();
        assert!(matches!(error, InitramfsError::File(_)), "{error}");
        assert_holds_no_value(&error, &bench.tree);
        let boot = bench.tree.paths.boot.clone();
        fs::rename(boot.with_file_name("boot-away"), &boot).unwrap();
        assert_eq!(bench.read(MAIN_IMAGE), MAIN_BYTES);
        // The new file could not be removed with its directory gone; the next
        // call removes it before it builds.
        assert_eq!(bench.leftovers().len(), 1);
        bench.machine.borrow_mut().heal();
        assert_eq!(bench.run().unwrap(), Ensured::Rebuilt);
        assert_eq!(bench.read(MAIN_IMAGE), built_content(2));
        assert!(bench.leftovers().is_empty());
    }

    #[test]
    fn a_live_image_that_cannot_be_replaced_is_an_error_and_the_new_file_is_removed() {
        let bench = Bench::stale_main();
        bench.machine.borrow_mut().sabotage = Sabotage::ImageBecomesADirectory;
        let error = bench.run().unwrap_err();
        assert!(matches!(error, InitramfsError::File(_)), "{error}");
        assert_holds_no_value(&error, &bench.tree);
        assert!(bench
            .tree
            .paths
            .boot
            .join(MAIN_IMAGE)
            .join("inside")
            .exists());
        assert!(bench.leftovers().is_empty());
    }

    // The five lines of the console file.

    /// A machine whose console file is `system`, whose main image carries the
    /// console file `image` and whose lts image carries `system`.
    fn keyboard_bench(system: &str, image: &str) -> Bench {
        Bench::with_file(
            Some(system),
            Model::with_file(image),
            Some(Model::with_file(system)),
        )
    }

    #[test]
    fn an_image_made_from_the_installers_file_is_stale_for_a_machine_whose_file_names_a_layout() {
        // The image of a machine the installer set up carries `KEYMAP=` only
        // (`lsinitrd` read it back from a real image); the assistant then wrote
        // the layout and the variant. The same keymap is not the same keyboard:
        // the splash types on the layout of the file of the image.
        for (system, image) in [
            (LOCALED_FR_BEPO, INSTALLER_FR),
            (LOCALED_DE_NODEADKEYS, INSTALLER_DE),
        ] {
            let bench = keyboard_bench(system, image);
            assert_eq!(bench.run().unwrap(), Ensured::Rebuilt, "{system:?}");
            assert_eq!(bench.dracut_calls().len(), 1);
            assert_eq!(bench.read(MAIN_IMAGE), built_content(1));
            assert_eq!(bench.read(LTS_IMAGE), LTS_BYTES);
            assert!(bench.leftovers().is_empty());
            // The new image carries the whole file: the next call builds nothing.
            assert_eq!(bench.run().unwrap(), Ensured::Current);
            assert_eq!(bench.dracut_calls().len(), 1);
        }
    }

    #[test]
    fn an_image_is_current_only_when_its_five_lines_are_the_machines() {
        let without_model = FIVE_LINES.replace("XKBMODEL=pc105\n", "");
        let without_options = FIVE_LINES.replace("XKBOPTIONS=caps:escape\n", "");
        let reordered =
            "XKBVARIANT=nodeadkeys\nFONT=ter-v16n\nKEYMAP=de-latin1-nodeadkeys\n\nXKBLAYOUT=de\n";
        let current: [(&str, &str); 12] = [
            // The very same file.
            (LOCALED_DE_NODEADKEYS, LOCALED_DE_NODEADKEYS),
            (LOCALED_FR_BEPO, LOCALED_FR_BEPO),
            (FIVE_LINES, FIVE_LINES),
            (TWO_LAYOUTS, TWO_LAYOUTS),
            // The comments, the order and the other lines do not count.
            (LOCALED_DE_NODEADKEYS, reordered),
            (reordered, LOCALED_DE_NODEADKEYS),
            // No X keyboard line on either side.
            (INSTALLER_FR, "FONT=ter-v16n\nKEYMAP=fr\n"),
            // A layout alone on both sides, no keymap on either.
            ("XKBLAYOUT=za\n", "XKBLAYOUT=za\n"),
            // Nothing on one side, and an empty or absent line on the other.
            ("FONT=ter-v16n\n", ""),
            ("KEYMAP=fr\nXKBVARIANT=\n", INSTALLER_FR),
            // The last assignment, quotes and blanks read as a shell reads them.
            ("KEYMAP=us\nKEYMAP=fr\n", INSTALLER_FR),
            (
                "KEYMAP=\"fr\"\nXKBLAYOUT='us'\n",
                "KEYMAP=fr\nXKBLAYOUT= us\n",
            ),
        ];
        for (system, image) in current {
            let bench = keyboard_bench(system, image);
            assert_eq!(
                bench.run().unwrap(),
                Ensured::Current,
                "{system:?} / {image:?}"
            );
            assert!(bench.dracut_calls().is_empty(), "{system:?} / {image:?}");
            assert_eq!(bench.labels(), ["lsinitrd -f", "lsinitrd -f"]);
            assert_eq!(bench.read(MAIN_IMAGE), MAIN_BYTES);
        }
        let stale: [(&str, &str); 17] = [
            // The variant only.
            (LOCALED_FR_BEPO, "KEYMAP=fr\nXKBLAYOUT=fr\nXKBVARIANT=oss\n"),
            (LOCALED_FR_BEPO, "KEYMAP=fr\nXKBLAYOUT=fr\n"),
            ("KEYMAP=fr\nXKBLAYOUT=fr\n", LOCALED_FR_BEPO),
            // The layout only, and the order of several layouts.
            ("KEYMAP=fr\nXKBLAYOUT=fr\n", "KEYMAP=fr\nXKBLAYOUT=be\n"),
            (TWO_LAYOUTS, "KEYMAP=us\nXKBLAYOUT=fr,us\nXKBVARIANT=bepo,\nXKBMODEL=pc105\nXKBOPTIONS=grp:alt_shift_toggle,compose:ralt\n"),
            // The model only: another, none on the image, none on the machine.
            (FIVE_LINES, &FIVE_LINES.replace("pc105", "pc104")),
            (FIVE_LINES, &without_model),
            (&without_model, FIVE_LINES),
            // The options only.
            (FIVE_LINES, &FIVE_LINES.replace("caps:escape", "caps:ctrl_modifier")),
            (FIVE_LINES, &without_options),
            (&without_options, FIVE_LINES),
            // The keymap present on one side only.
            ("XKBLAYOUT=za\n", "KEYMAP=us\nXKBLAYOUT=za\n"),
            ("KEYMAP=us\nXKBLAYOUT=za\n", "XKBLAYOUT=za\n"),
            // An image that holds an X keyboard the machine does not name.
            (INSTALLER_FR, LOCALED_FR_BEPO),
            // An image whose console file is absent (`lsinitrd` prints nothing
            // and exits with 0), or holds a value that is not plain.
            (LOCALED_FR_BEPO, ""),
            (INSTALLER_FR, "KEYMAP=fr\nXKBLAYOUT=fr bepo\n"),
            (INSTALLER_FR, "KEYMAP=fr\nXKBOPTIONS=caps:escape;reboot\n"),
        ];
        for (system, image) in stale {
            let bench = keyboard_bench(system, image);
            assert_eq!(
                bench.run().unwrap(),
                Ensured::Rebuilt,
                "{system:?} / {image:?}"
            );
            assert_eq!(bench.dracut_calls().len(), 1, "{system:?} / {image:?}");
            assert_eq!(bench.read(MAIN_IMAGE), built_content(1));
            assert_eq!(bench.read(LTS_IMAGE), LTS_BYTES);
            assert_eq!(
                bench.run().unwrap(),
                Ensured::Current,
                "{system:?} / {image:?}"
            );
            assert_eq!(bench.dracut_calls().len(), 1);
        }
    }

    #[test]
    fn a_machine_with_two_layouts_and_options_with_colons_is_current_for_its_image() {
        // Commas and colons are values, not refusals.
        let bench = keyboard_bench(TWO_LAYOUTS, TWO_LAYOUTS);
        assert_eq!(bench.run().unwrap(), Ensured::Current);
        assert!(bench.dracut_calls().is_empty());
        let bench = keyboard_bench(TWO_LAYOUTS, INSTALLER_FR);
        assert_eq!(bench.run().unwrap(), Ensured::Rebuilt);
        assert_eq!(bench.run().unwrap(), Ensured::Current);
    }

    #[test]
    fn a_stale_image_is_not_listed_for_its_files_before_it_is_rebuilt_whatever_the_line_that_differs(
    ) {
        // The five lines are read before the list of files, as the keymap was.
        let bench = keyboard_bench(LOCALED_FR_BEPO, INSTALLER_FR);
        assert_eq!(bench.run_keys(&[KEY_ROOT]).unwrap(), Ensured::Rebuilt);
        let labels = bench.labels();
        assert_eq!(labels[0], "lsinitrd -f");
        assert_eq!(labels[1], "lsinitrd -f");
        assert_eq!(labels[2], "lsinitrd list", "{labels:?}");
        assert_eq!(labels[3], "dracut --force", "{labels:?}");
    }

    // Refusals before anything is built.

    #[test]
    fn a_console_file_with_a_keymap_that_is_not_a_plain_name_is_refused_before_any_program() {
        let bench = Bench::current();
        bench
            .tree
            .write_file(&bench.tree.paths.vconsole, "KEYMAP=us fr\n", 0o644);
        let error = bench.run().unwrap_err();
        assert!(
            matches!(error, InitramfsError::Unsupported(Fault::Keymap)),
            "{error}"
        );
        assert_holds_no_value(&error, &bench.tree);
        assert!(bench.runner.calls().is_empty());
    }

    #[test]
    fn a_console_file_with_a_value_that_is_not_plain_on_any_of_its_five_lines_is_refused_before_any_program(
    ) {
        for line in [
            "KEYMAP=us fr\n",
            "XKBLAYOUT=us fr\n",
            "XKBVARIANT=\"bepo\n",
            "XKBMODEL=pc105;reboot\n",
            "XKBOPTIONS=caps:escape $(reboot)\n",
            "XKBOPTIONS=caps:escape,\u{e9}\n",
        ] {
            let bench = Bench::current();
            let text = format!("KEYMAP={TARGET}\n{line}");
            bench
                .tree
                .write_file(&bench.tree.paths.vconsole, &text, 0o644);
            let error = bench.run().unwrap_err();
            assert!(
                matches!(error, InitramfsError::Unsupported(Fault::Keymap)),
                "{line:?}: {error}"
            );
            assert_holds_no_value(&error, &bench.tree);
            assert!(bench.runner.calls().is_empty(), "{line:?}");
        }
        // One that is longer than the bound is refused the same way.
        let bench = Bench::current();
        let text = format!("XKBOPTIONS={}\n", "a".repeat(XKB_MAX + 1));
        bench
            .tree
            .write_file(&bench.tree.paths.vconsole, &text, 0o644);
        let error = bench.run().unwrap_err();
        assert!(matches!(error, InitramfsError::Unsupported(Fault::Keymap)));
        assert!(bench.runner.calls().is_empty());
    }

    #[test]
    fn a_missing_main_image_is_refused_before_any_program() {
        let bench = Bench::stale_both();
        fs::remove_file(bench.tree.paths.boot.join(MAIN_IMAGE)).unwrap();
        let error = bench.run().unwrap_err();
        assert!(
            matches!(error, InitramfsError::Unsupported(Fault::MissingImage)),
            "{error}"
        );
        assert_holds_no_value(&error, &bench.tree);
        assert!(bench.runner.calls().is_empty());
    }

    #[test]
    fn a_link_or_a_directory_in_place_of_an_image_is_refused_before_any_program() {
        let bench = Bench::stale_both();
        let boot = bench.tree.paths.boot.clone();
        let main = boot.join(MAIN_IMAGE);
        let lts = boot.join(LTS_IMAGE);
        fs::remove_file(&main).unwrap();
        symlink(&lts, &main).unwrap();
        for attempt in 0..2 {
            let error = bench.run().unwrap_err();
            assert!(
                matches!(error, InitramfsError::Unsupported(Fault::NotRegular)),
                "{error}"
            );
            assert_holds_no_value(&error, &bench.tree);
            if attempt == 0 {
                fs::remove_file(&main).unwrap();
                fs::create_dir(&main).unwrap();
            }
        }
        // A link in place of the lts image is refused as well: its kernel is
        // installed.
        fs::remove_dir(&main).unwrap();
        fs::write(&main, MAIN_BYTES).unwrap();
        fs::remove_file(&lts).unwrap();
        symlink(&main, &lts).unwrap();
        let error = bench.run().unwrap_err();
        assert!(
            matches!(error, InitramfsError::Unsupported(Fault::NotRegular)),
            "{error}"
        );
        assert!(bench.runner.calls().is_empty());
    }

    #[test]
    fn a_machine_without_the_lts_kernel_manages_only_the_main_image() {
        let bench = Bench::new(Some(TARGET), Model::carrying(Some(TARGET)), None);
        assert_eq!(bench.run().unwrap(), Ensured::Current);
        assert_eq!(bench.labels(), ["lsinitrd -f"]);
    }

    #[test]
    fn an_lts_kernel_without_its_image_is_not_managed() {
        let bench = Bench::current();
        fs::remove_file(bench.tree.paths.boot.join(LTS_IMAGE)).unwrap();
        assert_eq!(bench.run().unwrap(), Ensured::Current);
        assert_eq!(bench.labels(), ["lsinitrd -f"]);
    }

    #[test]
    fn an_lts_image_without_its_kernel_is_ignored() {
        let bench = Bench::stale_lts();
        fs::remove_dir_all(bench.tree.paths.modules.join(LTS_KVER)).unwrap();
        assert_eq!(bench.run().unwrap(), Ensured::Current);
        assert_eq!(bench.labels(), ["lsinitrd -f"]);
        // Without its kernel the lts image is not looked at, whatever it is.
        let lts = bench.tree.paths.boot.join(LTS_IMAGE);
        fs::remove_file(&lts).unwrap();
        fs::create_dir(&lts).unwrap();
        assert_eq!(bench.run().unwrap(), Ensured::Current);
        assert_eq!(bench.labels(), ["lsinitrd -f", "lsinitrd -f"]);
        assert!(bench.dracut_calls().is_empty());
    }

    #[test]
    fn two_lts_kernels_are_ambiguous_even_with_current_images() {
        let bench = Bench::current();
        add_kernel(&bench.tree, "6.6.31-1-lts", b"linux-lts\n");
        let error = bench.run().unwrap_err();
        assert!(
            matches!(error, InitramfsError::Unsupported(Fault::AmbiguousKernel)),
            "{error}"
        );
        assert_holds_no_value(&error, &bench.tree);
        assert!(bench.runner.calls().is_empty());
    }

    #[test]
    fn a_stale_image_with_no_kernel_to_build_for_is_refused_before_it_is_built() {
        let bench = Bench::stale_main();
        fs::remove_dir_all(&bench.tree.paths.modules).unwrap();
        let error = bench.run().unwrap_err();
        assert!(
            matches!(error, InitramfsError::Unsupported(Fault::NoKernel)),
            "{error}"
        );
        assert_holds_no_value(&error, &bench.tree);
        // No program ran at all: the kernels are read before any image.
        assert!(bench.runner.calls().is_empty());
    }

    #[test]
    fn a_machine_whose_linux_kernel_cannot_be_found_is_refused_even_with_current_images() {
        let bench = Bench::current();
        fs::remove_dir_all(&bench.tree.paths.modules).unwrap();
        let error = bench.run().unwrap_err();
        assert!(
            matches!(error, InitramfsError::Unsupported(Fault::NoKernel)),
            "{error}"
        );
        assert_holds_no_value(&error, &bench.tree);
        assert!(bench.runner.calls().is_empty());
    }

    #[test]
    fn a_machine_without_dracut_or_lsinitrd_is_refused_before_anything_is_read() {
        for gone in [
            "dracut",
            "lsinitrd",
            "dracut as a directory",
            "dracut not executable",
            "lsinitrd not executable",
        ] {
            let bench = Bench::stale_both();
            let paths = &bench.tree.paths;
            let program = if gone.starts_with("lsinitrd") {
                &paths.lsinitrd
            } else {
                &paths.dracut
            };
            if gone.ends_with("not executable") {
                fs::set_permissions(program, fs::Permissions::from_mode(0o644)).unwrap();
            } else {
                fs::remove_file(program).unwrap();
            }
            if gone == "dracut as a directory" {
                fs::create_dir(program).unwrap();
            }
            let error = bench.run().unwrap_err();
            assert!(
                matches!(error, InitramfsError::Unsupported(Fault::NoDracut)),
                "{gone}: {error}"
            );
            assert_holds_no_value(&error, &bench.tree);
            assert!(bench.runner.calls().is_empty(), "{gone}");
        }
    }

    #[test]
    fn dracut_reached_through_a_link_is_there() {
        let bench = Bench::current();
        let real = bench.tree.root().join("usr/lib/dracut-real");
        fs::rename(&bench.tree.paths.dracut, &real).unwrap();
        std::os::unix::fs::symlink(&real, &bench.tree.paths.dracut).unwrap();
        assert_eq!(bench.run().unwrap(), Ensured::Current);
    }

    #[test]
    fn the_recovery_image_is_never_read_or_rebuilt() {
        let bench = Bench::stale_both();
        let recovery = bench.tree.paths.boot.join(RECOVERY_DIR);
        fs::create_dir(&recovery).unwrap();
        let image = recovery.join(MAIN_IMAGE);
        fs::write(&image, RECOVERY_BYTES).unwrap();
        // The model knows the image as stale: any read or rebuild would show.
        bench
            .machine
            .borrow_mut()
            .models
            .insert(RECOVERY_BYTES.to_vec(), Model::carrying(Some(STALE)));
        assert_eq!(bench.run().unwrap(), Ensured::Rebuilt);
        assert_eq!(bench.dracut_calls().len(), 2);
        let marker = format!("/{RECOVERY_DIR}/");
        for call in bench.runner.calls() {
            assert!(
                call.args().iter().all(|arg| !arg.contains(&marker)),
                "{:?}",
                call.args()
            );
        }
        assert_eq!(fs::read(&image).unwrap(), RECOVERY_BYTES);
        assert!(bench.leftovers().is_empty());
    }

    // Images that hold a temporary key.

    /// The labels of the calls of a run over two managed images, each listed
    /// once before the rebuilds and once after.
    const CURRENT_KEYED: [&str; 6] = [
        "lsinitrd -f",
        "lsinitrd list",
        "lsinitrd -f",
        "lsinitrd list",
        "lsinitrd list",
        "lsinitrd list",
    ];

    #[test]
    fn key_names_that_are_not_plain_names_are_refused_before_anything_is_read() {
        let bench = Bench::keyed(&[KEY_ROOT], &[]);
        // A console file that would be refused first, if it was read first.
        bench
            .tree
            .write_file(&bench.tree.paths.vconsole, "KEYMAP=us fr\n", 0o644);
        for bad in ["../cryptroot.key", "cryptroot", ".key", ""] {
            let error = bench.run_keys(&[KEY_ROOT, bad]).unwrap_err();
            assert!(
                matches!(error, InitramfsError::Unsupported(Fault::KeyName)),
                "{error}"
            );
            assert_holds_no_value(&error, &bench.tree);
            assert!(bench.runner.calls().is_empty());
        }
    }

    #[test]
    fn an_image_that_lists_a_key_file_is_rebuilt_although_its_keymap_is_current() {
        let bench = Bench::keyed(&[KEY_ROOT], &[]);
        assert_eq!(
            bench.run_keys(&[KEY_ROOT, KEY_DATA]).unwrap(),
            Ensured::Rebuilt
        );
        let temp = bench.pending(MAIN_IMAGE);
        assert_eq!(
            bench.dracut_calls(),
            [vec!["--force", "--hostonly", "--kver", KVER, temp.as_str()]]
        );
        assert_eq!(bench.read(MAIN_IMAGE), built_content(1));
        assert_eq!(bench.read(LTS_IMAGE), LTS_BYTES);
        assert!(bench.leftovers().is_empty());
        assert_eq!(
            bench.labels(),
            [
                // Both images are read and listed, the main one first.
                "lsinitrd -f",
                "lsinitrd list",
                "lsinitrd -f",
                "lsinitrd list",
                // The main image is built and checked: keymap, modules, files.
                "dracut --force",
                "lsinitrd -f",
                "lsinitrd -m",
                "lsinitrd list",
                // Then every managed image is listed again.
                "lsinitrd list",
                "lsinitrd list",
            ]
        );
        // The work is done: the next call builds nothing.
        assert_eq!(
            bench.run_keys(&[KEY_ROOT, KEY_DATA]).unwrap(),
            Ensured::Current
        );
        assert_eq!(bench.dracut_calls().len(), 1);
    }

    #[test]
    fn two_images_that_list_a_key_file_are_rebuilt_one_at_a_time_the_main_one_first() {
        let bench = Bench::keyed(&[KEY_ROOT], &[KEY_DATA]);
        assert_eq!(
            bench.run_keys(&[KEY_ROOT, KEY_DATA]).unwrap(),
            Ensured::Rebuilt
        );
        let main = bench.pending(MAIN_IMAGE);
        let lts = bench.pending(LTS_IMAGE);
        assert_eq!(
            bench.dracut_calls(),
            [
                vec!["--force", "--hostonly", "--kver", KVER, main.as_str()],
                vec!["--force", "--hostonly", "--kver", LTS_KVER, lts.as_str()],
            ]
        );
        assert_eq!(bench.read(MAIN_IMAGE), built_content(1));
        assert_eq!(bench.read(LTS_IMAGE), built_content(2));
        assert!(bench.leftovers().is_empty());
    }

    #[test]
    fn images_that_carry_the_keymap_and_list_no_key_file_are_current() {
        let bench = Bench::keyed(&[], &[]);
        assert_eq!(
            bench.run_keys(&[KEY_ROOT, KEY_DATA]).unwrap(),
            Ensured::Current
        );
        assert_eq!(bench.labels(), CURRENT_KEYED);
        assert_eq!(bench.read(MAIN_IMAGE), MAIN_BYTES);
        assert_eq!(bench.read(LTS_IMAGE), LTS_BYTES);
        let main = bench.tree.paths.boot.join(MAIN_IMAGE);
        let lts = bench.tree.paths.boot.join(LTS_IMAGE);
        // The call lists the files of the image: the path is its only argument.
        assert_eq!(
            bench.listed(),
            [
                main.to_str().unwrap(),
                lts.to_str().unwrap(),
                main.to_str().unwrap(),
                lts.to_str().unwrap()
            ]
        );
    }

    #[test]
    fn a_key_file_that_is_not_named_is_not_a_reason_to_rebuild() {
        let bench = Bench::keyed(&[KEY_DATA], &[KEY_DATA]);
        assert_eq!(bench.run_keys(&[KEY_ROOT]).unwrap(), Ensured::Current);
        assert_eq!(bench.labels(), CURRENT_KEYED);
    }

    #[test]
    fn without_key_names_no_file_is_listed_and_no_other_image_is_looked_at() {
        let bench = Bench::keyed(&[KEY_ROOT], &[KEY_ROOT]);
        // An image of the boot directory whose list would show the key: it is
        // not registered, so a call that reads it stops the test.
        fs::write(
            bench.tree.paths.boot.join("initramfs-linux-zen.img"),
            OTHER_BYTES,
        )
        .unwrap();
        assert_eq!(bench.run().unwrap(), Ensured::Current);
        assert_eq!(bench.labels(), ["lsinitrd -f", "lsinitrd -f"]);
        assert_eq!(bench.run_keys(&[]).unwrap(), Ensured::Current);
        assert_eq!(bench.labels().len(), 4);
        assert!(bench.listed().is_empty());
    }

    #[test]
    fn an_image_with_a_stale_keymap_is_not_listed_before_its_rebuild() {
        let bench = Bench::new(
            Some(TARGET),
            Model::holding(Some(STALE), &[KEY_ROOT]),
            Some(Model::carrying(Some(TARGET))),
        );
        assert_eq!(bench.run_keys(&[KEY_ROOT]).unwrap(), Ensured::Rebuilt);
        assert_eq!(
            bench.labels(),
            [
                "lsinitrd -f",
                "lsinitrd -f",
                "lsinitrd list",
                "dracut --force",
                "lsinitrd -f",
                "lsinitrd -m",
                "lsinitrd list",
                "lsinitrd list",
                "lsinitrd list",
            ]
        );
    }

    #[test]
    fn an_image_that_still_holds_the_key_after_the_rebuild_fails_and_the_live_image_is_untouched() {
        let bench = Bench::keyed(&[KEY_ROOT], &[]);
        bench.machine.borrow_mut().built = Model::holding(Some(TARGET), &[KEY_ROOT]);
        let error = bench.run_keys(&[KEY_ROOT]).unwrap_err();
        assert!(matches!(error, InitramfsError::KeyStillInImage), "{error}");
        assert_holds_no_value(&error, &bench.tree);
        assert_eq!(bench.read(MAIN_IMAGE), MAIN_BYTES);
        assert_eq!(bench.read(LTS_IMAGE), LTS_BYTES);
        assert!(bench.leftovers().is_empty());
        assert_eq!(bench.dracut_calls().len(), 1);
        // The new image was refused: the live images are not listed again.
        assert_eq!(bench.listed().len(), 3);
        // A healthy second call finishes the work.
        bench.machine.borrow_mut().heal();
        assert_eq!(bench.run_keys(&[KEY_ROOT]).unwrap(), Ensured::Rebuilt);
        assert_ne!(bench.read(MAIN_IMAGE), MAIN_BYTES);
        assert!(bench.leftovers().is_empty());
    }

    #[test]
    fn a_new_image_whose_files_cannot_be_listed_never_replaces_the_live_one() {
        let bench = Bench::keyed(&[KEY_ROOT], &[]);
        bench.machine.borrow_mut().new_listing_unreadable = true;
        let error = bench.run_keys(&[KEY_ROOT]).unwrap_err();
        assert!(
            matches!(error, InitramfsError::Unsupported(Fault::ListingUnreadable)),
            "{error}"
        );
        assert_holds_no_value(&error, &bench.tree);
        assert_eq!(bench.read(MAIN_IMAGE), MAIN_BYTES);
        assert_eq!(bench.read(LTS_IMAGE), LTS_BYTES);
        assert!(bench.leftovers().is_empty());
        bench.machine.borrow_mut().heal();
        assert_eq!(bench.run_keys(&[KEY_ROOT]).unwrap(), Ensured::Rebuilt);
        assert_ne!(bench.read(MAIN_IMAGE), MAIN_BYTES);
    }

    #[test]
    fn a_new_image_whose_list_is_too_large_or_cut_never_replaces_the_live_one() {
        for cut in [false, true] {
            let bench = Bench::keyed(&[KEY_ROOT], &[]);
            {
                let mut machine = bench.machine.borrow_mut();
                let set = if cut {
                    &mut machine.cut
                } else {
                    &mut machine.too_large
                };
                set.insert(built_content(1));
            }
            let error = bench.run_keys(&[KEY_ROOT]).unwrap_err();
            assert!(
                matches!(error, InitramfsError::Unsupported(Fault::ListingUnreadable)),
                "{cut}: {error}"
            );
            assert_eq!(bench.read(MAIN_IMAGE), MAIN_BYTES);
            assert!(bench.leftovers().is_empty());
        }
    }

    #[test]
    fn every_managed_image_is_listed_again_after_the_rebuilds() {
        // The lts image is clean when it is read first; a package hook writes a
        // key into it while the main image is rebuilt.
        let bench = Bench::keyed(&[KEY_ROOT], &[]);
        bench
            .machine
            .borrow_mut()
            .key_appears
            .insert(LTS_BYTES.to_vec(), (2, KEY_ROOT.to_owned()));
        let error = bench.run_keys(&[KEY_ROOT]).unwrap_err();
        assert!(matches!(error, InitramfsError::KeyStillInImage), "{error}");
        assert_holds_no_value(&error, &bench.tree);
        // The main image was rebuilt whole, the lts image is as it was.
        assert_eq!(bench.read(MAIN_IMAGE), built_content(1));
        assert_eq!(bench.read(LTS_IMAGE), LTS_BYTES);
        assert!(bench.leftovers().is_empty());
        // The next call finds the lts image stale and rebuilds it.
        assert_eq!(bench.run_keys(&[KEY_ROOT]).unwrap(), Ensured::Rebuilt);
        assert_eq!(bench.read(MAIN_IMAGE), built_content(1));
        assert_eq!(bench.read(LTS_IMAGE), built_content(2));
    }

    #[test]
    fn the_image_that_was_just_rebuilt_is_listed_again_in_its_place() {
        let bench = Bench::keyed(&[KEY_ROOT], &[]);
        // The new image is clean when it is checked beside the live one, and
        // lists a key in its place.
        bench
            .machine
            .borrow_mut()
            .key_appears
            .insert(built_content(1), (2, KEY_ROOT.to_owned()));
        let error = bench.run_keys(&[KEY_ROOT]).unwrap_err();
        assert!(matches!(error, InitramfsError::KeyStillInImage), "{error}");
        assert_eq!(bench.read(MAIN_IMAGE), built_content(1));
        assert_eq!(bench.read(LTS_IMAGE), LTS_BYTES);
        assert!(bench.leftovers().is_empty());
    }

    #[test]
    fn a_list_that_runs_out_of_time_is_an_error_and_not_a_stale_image() {
        let bench = Bench::keyed(&[], &[]);
        bench.machine.borrow_mut().listing_times_out = true;
        let error = bench.run_keys(&[KEY_ROOT]).unwrap_err();
        assert!(
            matches!(
                error,
                InitramfsError::Process(ProcessError::TimedOut {
                    program: Program::Lsinitrd
                })
            ),
            "{error}"
        );
        assert!(bench.dracut_calls().is_empty());
        assert_eq!(bench.read(MAIN_IMAGE), MAIN_BYTES);
    }

    #[test]
    fn a_managed_image_that_cannot_be_listed_in_full_is_stale_and_rebuilt() {
        for case in ["unreadable", "too large", "cut"] {
            let bench = Bench::keyed(&[], &[]);
            {
                let mut machine = bench.machine.borrow_mut();
                let set = match case {
                    "unreadable" => &mut machine.unreadable,
                    "too large" => &mut machine.too_large,
                    _ => &mut machine.cut,
                };
                set.insert(MAIN_BYTES.to_vec());
            }
            // The keymap of an unreadable image cannot be read either; the other
            // two are current for it.
            assert_eq!(
                bench.run_keys(&[KEY_ROOT]).unwrap(),
                Ensured::Rebuilt,
                "{case}"
            );
            assert_eq!(bench.read(MAIN_IMAGE), built_content(1), "{case}");
            assert_eq!(bench.read(LTS_IMAGE), LTS_BYTES, "{case}");
            assert_eq!(bench.dracut_calls().len(), 1, "{case}");
        }
    }

    // The images the engine does not keep.

    #[test]
    fn an_unmanaged_image_that_lists_a_key_file_fails_the_call() {
        let bench = Bench::keyed(&[], &[]);
        let zen = "initramfs-linux-zen.img";
        bench.add_image(zen, OTHER_BYTES, Model::holding(Some(TARGET), &[KEY_DATA]));
        let error = bench.run_keys(&[KEY_ROOT, KEY_DATA]).unwrap_err();
        assert!(matches!(error, InitramfsError::KeyStillInImage), "{error}");
        assert_holds_no_value(&error, &bench.tree);
        // The engine does not know its kernel: it is not built and not changed.
        assert!(bench.dracut_calls().is_empty());
        assert_eq!(
            fs::read(bench.tree.paths.boot.join(zen)).unwrap(),
            OTHER_BYTES
        );
        assert_eq!(bench.read(MAIN_IMAGE), MAIN_BYTES);
        assert_eq!(bench.read(LTS_IMAGE), LTS_BYTES);
    }

    #[test]
    fn an_unmanaged_image_without_a_key_file_is_listed_and_passes() {
        let bench = Bench::keyed(&[], &[]);
        bench.add_image(
            "initramfs-linux-zen.img",
            OTHER_BYTES,
            Model::carrying(Some(STALE)),
        );
        // Its keymap is nobody's business: only its files are listed.
        assert_eq!(bench.run_keys(&[KEY_ROOT]).unwrap(), Ensured::Current);
        let zen = bench.tree.paths.boot.join("initramfs-linux-zen.img");
        assert_eq!(bench.listed().last().map(String::as_str), zen.to_str());
        assert_eq!(bench.labels().len(), CURRENT_KEYED.len() + 1);
        assert!(bench
            .runner
            .calls()
            .iter()
            .filter(|call| call.args().iter().any(|arg| arg.ends_with("zen.img")))
            .all(|call| call.args().len() == 1));
    }

    #[test]
    fn the_unmanaged_images_are_listed_in_the_order_of_their_names_after_the_managed_ones() {
        let bench = Bench::keyed(&[], &[]);
        for (name, bytes) in [
            ("initramfs-c.img", &b"c"[..]),
            ("initramfs-a.img", &b"a"[..]),
            ("initramfs-b.img", &b"b"[..]),
        ] {
            bench.add_image(name, bytes, Model::carrying(None));
        }
        assert_eq!(bench.run_keys(&[KEY_ROOT]).unwrap(), Ensured::Current);
        let boot = &bench.tree.paths.boot;
        let tail: Vec<String> = bench.listed().into_iter().skip(4).collect();
        let expected: Vec<String> = ["initramfs-a.img", "initramfs-b.img", "initramfs-c.img"]
            .iter()
            .map(|name| boot.join(name).to_str().unwrap().to_owned())
            .collect();
        assert_eq!(tail, expected);
    }

    #[test]
    fn an_unmanaged_image_that_lsinitrd_cannot_list_in_full_fails_the_call() {
        for case in ["unreadable", "too large", "cut"] {
            let bench = Bench::keyed(&[], &[]);
            bench.add_image(
                "initramfs-linux-zen.img",
                OTHER_BYTES,
                Model::carrying(Some(TARGET)),
            );
            {
                let mut machine = bench.machine.borrow_mut();
                let set = match case {
                    "unreadable" => &mut machine.unreadable,
                    "too large" => &mut machine.too_large,
                    _ => &mut machine.cut,
                };
                set.insert(OTHER_BYTES.to_vec());
            }
            let error = bench.run_keys(&[KEY_ROOT]).unwrap_err();
            assert!(
                matches!(error, InitramfsError::Unsupported(Fault::ListingUnreadable)),
                "{case}: {error}"
            );
            assert_holds_no_value(&error, &bench.tree);
            assert!(bench.dracut_calls().is_empty());
        }
    }

    #[test]
    fn an_lts_image_without_its_kernel_is_not_kept_and_is_checked_for_keys() {
        let bench = Bench::keyed(&[], &[KEY_ROOT]);
        fs::remove_dir_all(bench.tree.paths.modules.join(LTS_KVER)).unwrap();
        let error = bench.run_keys(&[KEY_ROOT]).unwrap_err();
        assert!(matches!(error, InitramfsError::KeyStillInImage), "{error}");
        assert!(bench.dracut_calls().is_empty());
        assert_eq!(bench.read(LTS_IMAGE), LTS_BYTES);
        // Without a key it passes, and is listed once, after the main image.
        let clean = Bench::keyed(&[], &[]);
        fs::remove_dir_all(clean.tree.paths.modules.join(LTS_KVER)).unwrap();
        assert_eq!(clean.run_keys(&[KEY_ROOT]).unwrap(), Ensured::Current);
        let lts = clean.tree.paths.boot.join(LTS_IMAGE);
        assert_eq!(clean.listed().last().map(String::as_str), lts.to_str());
        assert_eq!(clean.listed().len(), 3);
    }

    #[test]
    fn only_regular_files_named_like_an_image_are_listed() {
        let bench = Bench::keyed(&[], &[]);
        let boot = bench.tree.paths.boot.clone();
        // Files that are not images by name: any read stops the test, as they
        // are not registered.
        for name in [
            "initramfs-linux.img.bak",
            "initramfs-linux.img.hyprnux-new",
            "Initramfs-x.img",
            "initramfs",
            "initramfs-x.imgx",
            "intel-ucode.img",
            "amd-ucode.img",
            "vmlinuz-linux",
            "xinitramfs-x.img",
        ] {
            fs::write(boot.join(name), name).unwrap();
        }
        // A name that is not text cannot be an image of a boot entry.
        fs::write(boot.join(OsStr::from_bytes(b"initramfs-\xff.img")), "x").unwrap();
        // The shortest name that is one.
        bench.add_image("initramfs.img", OTHER_BYTES, Model::carrying(None));
        assert_eq!(bench.run_keys(&[KEY_ROOT]).unwrap(), Ensured::Current);
        let plain = boot.join("initramfs.img");
        assert_eq!(bench.listed().len(), 5);
        assert_eq!(bench.listed().last().map(String::as_str), plain.to_str());
        assert_eq!(bench.labels().len(), CURRENT_KEYED.len() + 1);
    }

    #[test]
    fn links_and_directories_at_the_top_of_the_boot_directory_are_not_followed() {
        let bench = Bench::keyed(&[], &[]);
        let boot = bench.tree.paths.boot.clone();
        // A file that holds the key, reached only through a link, and one
        // inside a directory named like an image.
        bench.add_image("elsewhere", OTHER_BYTES, Model::holding(None, &[KEY_ROOT]));
        symlink(boot.join("elsewhere"), boot.join("initramfs-link.img")).unwrap();
        symlink(boot.join(MAIN_IMAGE), boot.join("initramfs-main-link.img")).unwrap();
        symlink(boot.join("absent"), boot.join("initramfs-dangling.img")).unwrap();
        let dir = boot.join("initramfs-dir.img");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("initramfs-inner.img"), b"inner").unwrap();
        bench
            .machine
            .borrow_mut()
            .models
            .insert(b"inner".to_vec(), Model::holding(None, &[KEY_ROOT]));
        assert_eq!(bench.run_keys(&[KEY_ROOT]).unwrap(), Ensured::Current);
        assert_eq!(bench.labels(), CURRENT_KEYED);
        let root = bench.tree.root().to_str().unwrap().to_owned();
        for call in bench.runner.calls() {
            for arg in call.args() {
                let inside = arg.strip_prefix(&root).unwrap_or(arg);
                for name in ["link", "dangling", "dir", "inner", "elsewhere"] {
                    assert!(!inside.contains(name), "{arg}");
                }
            }
        }
        assert_eq!(fs::read(dir.join("initramfs-inner.img")).unwrap(), b"inner");
        assert_eq!(fs::read(boot.join("elsewhere")).unwrap(), OTHER_BYTES);
    }

    #[test]
    fn the_recovery_directory_is_never_listed_read_or_written_when_keys_are_looked_for() {
        let bench = Bench::keyed(&[KEY_ROOT], &[]);
        let recovery = bench.tree.paths.boot.join(RECOVERY_DIR);
        fs::create_dir(&recovery).unwrap();
        let mut images = Vec::new();
        for name in [MAIN_IMAGE, "initramfs-other.img"] {
            let image = recovery.join(name);
            fs::write(&image, RECOVERY_BYTES).unwrap();
            images.push(image);
        }
        // The model knows the images as holding the key: any listing would show.
        bench.machine.borrow_mut().models.insert(
            RECOVERY_BYTES.to_vec(),
            Model::holding(Some(STALE), &[KEY_ROOT]),
        );
        assert_eq!(bench.run_keys(&[KEY_ROOT]).unwrap(), Ensured::Rebuilt);
        let marker = format!("/{RECOVERY_DIR}/");
        for call in bench.runner.calls() {
            assert!(
                call.args().iter().all(|arg| !arg.contains(&marker)),
                "{:?}",
                call.args()
            );
        }
        for image in &images {
            assert_eq!(fs::read(image).unwrap(), RECOVERY_BYTES);
        }
        let mut inside: Vec<String> = fs::read_dir(&recovery)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        inside.sort();
        assert_eq!(inside, ["initramfs-linux.img", "initramfs-other.img"]);
        assert!(bench.leftovers().is_empty());
    }

    #[test]
    fn more_unmanaged_images_than_the_limit_are_refused_before_any_program() {
        let bench = Bench::keyed(&[], &[]);
        let boot = bench.tree.paths.boot.clone();
        for number in 0..MAX_UNMANAGED_IMAGES {
            let bytes = format!("another image {number}").into_bytes();
            bench.add_image(
                &format!("initramfs-{number}.img"),
                &bytes,
                Model::carrying(None),
            );
        }
        // Directories and links named like images do not count.
        for number in 0..4 {
            fs::create_dir(boot.join(format!("initramfs-dir-{number}.img"))).unwrap();
            symlink(
                boot.join(MAIN_IMAGE),
                boot.join(format!("initramfs-link-{number}.img")),
            )
            .unwrap();
        }
        assert_eq!(bench.run_keys(&[KEY_ROOT]).unwrap(), Ensured::Current);
        assert_eq!(bench.listed().len(), 4 + MAX_UNMANAGED_IMAGES);
        let before = bench.runner.calls().len();
        bench.add_image(
            "initramfs-one-too-many.img",
            b"one too many",
            Model::carrying(None),
        );
        let error = bench.run_keys(&[KEY_ROOT]).unwrap_err();
        assert!(
            matches!(error, InitramfsError::Unsupported(Fault::TooManyImages)),
            "{error}"
        );
        assert_holds_no_value(&error, &bench.tree);
        assert_eq!(bench.runner.calls().len(), before);
        // Without key names the images are not looked at, whatever their number.
        assert_eq!(bench.run().unwrap(), Ensured::Current);
    }

    // Programs and errors of a run that looks for keys.

    #[test]
    fn the_content_of_a_key_file_is_never_asked_for() {
        let bench = Bench::keyed(&[KEY_ROOT], &[KEY_DATA]);
        bench.add_image(
            "initramfs-linux-zen.img",
            OTHER_BYTES,
            Model::carrying(None),
        );
        assert_eq!(
            bench.run_keys(&[KEY_ROOT, KEY_DATA]).unwrap(),
            Ensured::Rebuilt
        );
        for call in bench.runner.calls() {
            assert!(matches!(
                call.program(),
                Program::Lsinitrd | Program::Dracut
            ));
            assert!(call.stdin_secret().is_none() && call.secret_files().is_empty());
            for arg in call.args() {
                for value in [KEY_ROOT, KEY_DATA, "cryptsetup-keys"] {
                    assert!(!arg.contains(value), "{arg}");
                }
            }
            // `-f` prints a file: it is only asked for the console file.
            if let Some(position) = call.args().iter().position(|arg| arg == "-f") {
                assert_eq!(call.args()[position + 1], VCONSOLE_IN_IMAGE);
            }
            assert!(!call
                .args()
                .iter()
                .any(|arg| arg == "--unpack" || arg == "--file"));
        }
    }

    #[test]
    fn a_cut_in_the_middle_leaves_every_live_image_whole_and_the_next_call_finishes() {
        let bench = Bench::keyed(&[KEY_ROOT], &[KEY_DATA]);
        bench.machine.borrow_mut().dracut = Dracut::ExitsOnBuild { number: 2, code: 1 };
        let error = bench.run_keys(&[KEY_ROOT, KEY_DATA]).unwrap_err();
        assert!(
            matches!(
                error,
                InitramfsError::ProgramFailed {
                    program: Program::Dracut,
                    code: 1
                }
            ),
            "{error}"
        );
        assert_holds_no_value(&error, &bench.tree);
        // The main image is the new one, whole; the lts image is the old one.
        assert_eq!(bench.read(MAIN_IMAGE), built_content(1));
        assert_eq!(bench.read(LTS_IMAGE), LTS_BYTES);
        assert!(bench.leftovers().is_empty());
        bench.machine.borrow_mut().heal();
        assert_eq!(
            bench.run_keys(&[KEY_ROOT, KEY_DATA]).unwrap(),
            Ensured::Rebuilt
        );
        assert_eq!(bench.read(MAIN_IMAGE), built_content(1));
        assert_eq!(bench.read(LTS_IMAGE), built_content(3));
        assert!(bench.leftovers().is_empty());
        assert_eq!(
            bench.run_keys(&[KEY_ROOT, KEY_DATA]).unwrap(),
            Ensured::Current
        );
    }

    #[test]
    fn an_lsinitrd_that_cannot_start_is_an_error_when_keys_are_looked_for() {
        let bench = Bench::keyed(&[KEY_ROOT], &[]);
        bench.machine.borrow_mut().cannot_start = true;
        let error = bench.run_keys(&[KEY_ROOT]).unwrap_err();
        assert!(
            matches!(
                error,
                InitramfsError::Process(ProcessError::Spawn {
                    program: Program::Lsinitrd,
                    ..
                })
            ),
            "{error}"
        );
        assert_holds_no_value(&error, &bench.tree);
        assert_eq!(bench.read(MAIN_IMAGE), MAIN_BYTES);
    }

    // The kernels.

    /// What `installed_kernels` finds in `tree`.
    fn kernels_in(tree: &Tree) -> Result<Versions, InitramfsError> {
        let runner = FakeRunner::new(|call| -> Result<Output, ProcessError> {
            panic!("no program runs: {:?}", call.program())
        });
        let env = tree.env(&runner);
        installed_kernels(&env, euid())
    }

    /// The version `found` holds for `package`, if any.
    fn version_of<'a>(found: &'a Versions, package: &str) -> Option<&'a str> {
        found.get(package).map(String::as_str)
    }

    /// Installs the kernel directory `name` whose `pkgbase` holds `pkgbase`.
    fn add_kernel(tree: &Tree, name: &str, pkgbase: &[u8]) {
        let dir = tree.paths.modules.join(name);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join(PKGBASE_FILE);
        fs::write(&file, pkgbase).unwrap();
        set_mode(&file, 0o644);
    }

    #[test]
    fn each_package_has_its_own_kernel() {
        let tree = Tree::new();
        add_kernel(&tree, "6.6.30-1-lts", b"linux-lts\n");
        add_kernel(&tree, "7.0.1-arch1-1", b"linux\n");
        let found = kernels_in(&tree).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(version_of(&found, MAIN_PACKAGE), Some("7.0.1-arch1-1"));
        assert_eq!(version_of(&found, LTS_PACKAGE), Some("6.6.30-1-lts"));
    }

    #[test]
    fn only_the_first_line_of_the_pkgbase_counts_and_it_is_trimmed() {
        let tree = Tree::new();
        add_kernel(&tree, "7.0.1-arch1-1", b"  linux \r\nlinux-lts\n");
        let found = kernels_in(&tree).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(version_of(&found, MAIN_PACKAGE), Some("7.0.1-arch1-1"));
    }

    #[test]
    fn no_kernel_directory_or_no_linux_package_gives_no_version() {
        let tree = Tree::new();
        // There is no directory of the installed kernels at all.
        assert!(kernels_in(&tree).unwrap().is_empty());
        fs::create_dir_all(&tree.paths.modules).unwrap();
        assert!(kernels_in(&tree).unwrap().is_empty());
        add_kernel(&tree, "6.6.30-1-lts", b"linux-lts\n");
        let found = kernels_in(&tree).unwrap();
        assert_eq!(version_of(&found, MAIN_PACKAGE), None);
        assert_eq!(version_of(&found, LTS_PACKAGE), Some("6.6.30-1-lts"));
    }

    #[test]
    fn two_kernels_of_the_linux_package_are_ambiguous() {
        let tree = Tree::new();
        add_kernel(&tree, "7.0.1-arch1-1", b"linux\n");
        add_kernel(&tree, "7.0.2-arch1-1", b"linux\n");
        let error = kernels_in(&tree).unwrap_err();
        assert!(
            matches!(error, InitramfsError::Unsupported(Fault::AmbiguousKernel)),
            "{error}"
        );
        assert_holds_no_value(&error, &tree);
    }

    #[test]
    fn entries_that_cannot_be_a_kernel_are_skipped() {
        let tree = Tree::new();
        add_kernel(&tree, "7.0.1-arch1-1", b"linux\n");
        // A `pkgbase` one byte over its bound, and one that is not text.
        let mut too_large = b"linux".to_vec();
        too_large.resize(usize::try_from(PKGBASE_MAX_BYTES).unwrap() + 1, b' ');
        add_kernel(&tree, "7.0.2-arch1-1", &too_large);
        add_kernel(&tree, "7.0.3-arch1-1", b"\xff\xfe\n");
        // Names that are not plain names.
        add_kernel(&tree, ".hidden", b"linux\n");
        add_kernel(&tree, "bad name", b"linux\n");
        // A plain file, a link to a kernel directory and a directory with no
        // `pkgbase`.
        fs::write(tree.paths.modules.join("7.0.4-arch1-1"), "linux\n").unwrap();
        symlink(
            tree.paths.modules.join("7.0.1-arch1-1"),
            tree.paths.modules.join("7.0.5-arch1-1"),
        )
        .unwrap();
        fs::create_dir(tree.paths.modules.join("7.0.6-arch1-1")).unwrap();
        let found = kernels_in(&tree).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(version_of(&found, MAIN_PACKAGE), Some("7.0.1-arch1-1"));
    }

    #[test]
    fn a_pkgbase_of_exactly_sixty_four_bytes_is_read() {
        let tree = Tree::new();
        let mut longest = b"linux".to_vec();
        longest.resize(usize::try_from(PKGBASE_MAX_BYTES).unwrap() - 1, b' ');
        longest.push(b'\n');
        add_kernel(&tree, "7.0.1-arch1-1", &longest);
        let found = kernels_in(&tree).unwrap();
        assert_eq!(version_of(&found, MAIN_PACKAGE), Some("7.0.1-arch1-1"));
    }

    #[test]
    fn a_pkgbase_that_is_a_link_is_refused() {
        let tree = Tree::new();
        add_kernel(&tree, "7.0.1-arch1-1", b"linux\n");
        let other = tree.paths.modules.join("7.0.2-arch1-1");
        fs::create_dir(&other).unwrap();
        symlink(
            tree.paths.modules.join("7.0.1-arch1-1").join(PKGBASE_FILE),
            other.join(PKGBASE_FILE),
        )
        .unwrap();
        let error = kernels_in(&tree).unwrap_err();
        assert!(matches!(error, InitramfsError::File(_)), "{error}");
        assert_holds_no_value(&error, &tree);
    }

    #[test]
    fn sixteen_entries_are_looked_at_and_a_seventeenth_makes_the_choice_ambiguous() {
        let tree = Tree::new();
        // The fillers are of a package that is in no entry of `KERNELS`, so
        // only their number counts.
        for number in 0..MAX_KERNELS {
            let pkgbase: &[u8] = if number == 0 {
                b"linux\n"
            } else {
                b"linux-zen\n"
            };
            add_kernel(&tree, &format!("7.0.{number}-arch1-1"), pkgbase);
        }
        let found = kernels_in(&tree).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(version_of(&found, MAIN_PACKAGE), Some("7.0.0-arch1-1"));
        add_kernel(&tree, "7.1.0-arch1-1", b"linux-zen\n");
        assert!(matches!(
            kernels_in(&tree),
            Err(InitramfsError::Unsupported(Fault::AmbiguousKernel))
        ));
    }

    // The time.

    #[test]
    fn the_worst_run_takes_the_time_of_its_limits_and_the_constant_says_so() {
        let bench = Bench::stale_both();
        assert_eq!(bench.run().unwrap(), Ensured::Rebuilt);
        let spent: Duration = bench.runner.calls().iter().map(Call::time_limit).sum();
        assert_eq!(spent, WORST_CASE);
        let expected = Duration::from_secs(
            2 * LSINITRD_TIMEOUT.as_secs()
                + 2 * (DRACUT_TIMEOUT.as_secs() + 2 * LSINITRD_TIMEOUT.as_secs()),
        );
        assert_eq!(WORST_CASE, expected);
        assert_eq!(WORST_CASE, Duration::from_secs(480));
    }

    #[test]
    fn the_worst_keyed_run_takes_the_time_of_its_limits_and_the_constant_says_so() {
        // Both images carry the keymap and hold a key: each is read and listed,
        // built, read, checked for its modules and listed; then both are listed
        // again and so is every unmanaged image the engine accepts.
        let bench = Bench::keyed(&[KEY_ROOT], &[KEY_ROOT]);
        for number in 0..MAX_UNMANAGED_IMAGES {
            let bytes = format!("another image {number}").into_bytes();
            bench.add_image(
                &format!("initramfs-{number}.img"),
                &bytes,
                Model::carrying(None),
            );
        }
        assert_eq!(
            bench.run_keys(&[KEY_ROOT, KEY_DATA]).unwrap(),
            Ensured::Rebuilt
        );
        let spent: Duration = bench.runner.calls().iter().map(Call::time_limit).sum();
        assert_eq!(spent, WORST_CASE_KEYED);
        let expected = Duration::from_secs(
            2 * (LSINITRD_TIMEOUT.as_secs() + LSINITRD_LIST_TIMEOUT.as_secs())
                + 2 * (DRACUT_TIMEOUT.as_secs()
                    + 2 * LSINITRD_TIMEOUT.as_secs()
                    + LSINITRD_LIST_TIMEOUT.as_secs())
                + 2 * LSINITRD_LIST_TIMEOUT.as_secs()
                + 8 * LSINITRD_LIST_TIMEOUT.as_secs(),
        );
        assert_eq!(WORST_CASE_KEYED, expected);
        assert_eq!(WORST_CASE_KEYED, Duration::from_secs(760));
        assert_eq!(MAX_UNMANAGED_IMAGES, 8);
    }

    /// The generation of the image a boot partition held before the replacement.
    const OLD: u8 = 1;
    /// The generation of the image that replaces it.
    const NEW: u8 = 2;

    /// A boot partition as a FAT volume keeps it, one cut after each step: what
    /// the disk holds is not what the kernel holds until the step that writes it.
    ///
    /// Modelled on what a FAT volume of the 7.2 kernel does (measured with a hard
    /// cut after each order of the steps): flushing a file writes its data, its
    /// directory entry, then the whole table, with the clusters of the replaced
    /// file freed, whichever file it is; a rename changes the kernel's directory
    /// only; flushing the directory writes the table the same way and no entry of
    /// a file.
    struct FatDisk {
        /// The steps taken so far, one line each.
        steps: Vec<String>,
        /// The generation the kernel finds under the live name.
        live: u8,
        /// The generation the directory entry of the live name has on the disk.
        entry_on_disk: u8,
        /// The generations whose clusters the table on the disk marks as used.
        used_on_disk: BTreeSet<u8>,
        /// The generation the replacement frees from the table the next time the
        /// table is written, which a flush of any file or of the directory does.
        replaced: Option<u8>,
        /// The steps after which the disk held an entry that points at free
        /// clusters.
        corrupt_after: Vec<String>,
    }

    impl FatDisk {
        /// A partition that holds the old image only.
        fn holding_old() -> FatDisk {
            FatDisk {
                steps: Vec::new(),
                live: OLD,
                entry_on_disk: OLD,
                used_on_disk: BTreeSet::from([OLD]),
                replaced: None,
                corrupt_after: Vec::new(),
            }
        }

        /// Notes the step, then whether a cut right after it would leave the live
        /// name pointing at clusters the table has freed.
        fn after(&mut self, step: String) {
            if !self.used_on_disk.contains(&self.entry_on_disk) {
                self.corrupt_after.push(step.clone());
            }
            self.steps.push(step);
        }

        /// Writes the whole table, which frees the clusters of the replaced file.
        fn write_table(&mut self) {
            if let Some(replaced) = self.replaced.take() {
                self.used_on_disk.remove(&replaced);
            }
        }
    }

    impl BootDisk for FatDisk {
        fn flush_file(&mut self, path: &Path) -> Result<(), InitramfsError> {
            if path.extension() == Some(OsStr::new("new")) {
                self.used_on_disk.insert(NEW);
            } else {
                self.entry_on_disk = self.live;
            }
            self.write_table();
            self.after(format!("flush file {}", path.display()));
            Ok(())
        }

        fn rename(&mut self, from: &Path, to: &Path) -> Result<(), InitramfsError> {
            self.replaced = Some(self.live);
            self.live = NEW;
            self.after(format!("rename {} to {}", from.display(), to.display()));
            Ok(())
        }

        fn flush_dir(&mut self, path: &Path) -> Result<(), InitramfsError> {
            self.write_table();
            self.after(format!("flush directory {}", path.display()));
            Ok(())
        }
    }

    /// The live image and the file its replacement is built in.
    fn image_in_boot() -> Image {
        Image {
            path: PathBuf::from("/boot/initramfs-linux.img"),
            pending: PathBuf::from("/boot/initramfs-linux.img.new"),
            kver: KVER.to_owned(),
        }
    }

    #[test]
    fn the_new_image_is_flushed_renamed_and_flushed_again_before_the_directory() {
        // The renamed file is flushed after the rename, then the directory: on a
        // FAT partition the directory flush alone leaves the old entry on disk.
        let mut disk = FatDisk::holding_old();
        replace_on(&mut disk, Path::new("/boot"), &image_in_boot()).unwrap();
        assert_eq!(
            disk.steps,
            [
                "flush file /boot/initramfs-linux.img.new",
                "rename /boot/initramfs-linux.img.new to /boot/initramfs-linux.img",
                "flush file /boot/initramfs-linux.img",
                "flush directory /boot",
            ]
        );
    }

    #[test]
    fn a_cut_after_any_step_of_the_replacement_leaves_a_whole_image_on_a_fat_partition() {
        let mut disk = FatDisk::holding_old();
        replace_on(&mut disk, Path::new("/boot"), &image_in_boot()).unwrap();
        assert_eq!(
            disk.corrupt_after,
            Vec::<String>::new(),
            "a cut after these steps leaves the live name pointing at freed clusters"
        );
        assert_eq!(disk.entry_on_disk, NEW);
        assert_eq!(disk.used_on_disk, BTreeSet::from([NEW]));
    }

    #[test]
    fn the_fat_model_catches_the_old_order_that_lost_the_image() {
        // The order before the fix: flush, rename, flush the directory. The model
        // must see the cut after the last step: the table frees the old
        // clusters, the entry on disk still names them.
        let mut disk = FatDisk::holding_old();
        let image = image_in_boot();
        disk.flush_file(&image.pending).unwrap();
        disk.rename(&image.pending, &image.path).unwrap();
        disk.flush_dir(Path::new("/boot")).unwrap();
        assert_eq!(disk.corrupt_after, ["flush directory /boot"]);
    }

    #[test]
    fn the_fat_model_catches_the_measure_with_no_flush_of_the_renamed_file() {
        // The control measure: flush, rename, and no flush of the directory or of
        // the renamed file. The flush of the other image's new file, which comes
        // next, writes the whole table: the old clusters are free and the entry
        // on the disk is still the old one.
        let mut disk = FatDisk::holding_old();
        let image = image_in_boot();
        disk.flush_file(&image.pending).unwrap();
        disk.rename(&image.pending, &image.path).unwrap();
        assert_eq!(disk.corrupt_after, Vec::<String>::new());
        disk.flush_file(Path::new("/boot/initramfs-linux-lts.img.new"))
            .unwrap();
        assert_eq!(
            disk.corrupt_after,
            ["flush file /boot/initramfs-linux-lts.img.new"]
        );
    }
}

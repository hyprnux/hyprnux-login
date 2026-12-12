//! Keeping the resume offset of the hibernation file in step with the boot
//! entries.
//!
//! The machine hibernates into a swap file on btrfs (`/swap/swapfile`). To
//! resume, the kernel command line of an entry carries `resume=` (the device)
//! and `resume_offset=` (where the file starts on it, in pages). The installer
//! writes that number once, from `btrfs inspect-internal map-swapfile -r`. The
//! number is the physical place of the file's first extent, and it stops being
//! true the day the file is made again or moved while it is not in use as swap
//! (the kernel pins the file's blocks only while `swapon` is active, and only in
//! memory: `fs/btrfs/inode.c`, `btrfs_add_swapfile_pin`). Left as it is, the
//! entries then carry an offset that does not lead to the file: systemd finds
//! no swap that matches `/sys/power/resume` and `/sys/power/resume_offset` and
//! reports hibernation as not available (`src/shared/hibernate-util.c:405` and
//! `:430`, `ESTALE`), and an image written for the right place is not found on
//! the next boot.
//!
//! [`sync_resume_offset`] is the one run that fixes that, once at each boot
//! (`hyprnux-resume-offset.service`). It does nothing unless the kernel was
//! started to resume (`asks_to_resume`), the hibernation file is an active swap
//! area (`/proc/swaps`) and the kernel's resume device is the block device that
//! holds that file: a machine that hibernates elsewhere is left alone, with one
//! line when the file is not an active swap area, or when the devices differ or
//! cannot be read. Otherwise:
//!
//! 1. `btrfs inspect-internal map-swapfile -r <file>` gives the offset N. The
//!    command prints `"%llu\n"` (btrfs-progs v7.1 `cmds/inspect.c:1597`), so the
//!    answer must be one to sixteen digits, the first not `0`, and at most one
//!    final newline: the grammar of the installer (`^[1-9][0-9]{0,15}$`,
//!    `bootloader.sh`, `disk.sh`). Anything else writes nothing. A leading `0`
//!    is also what the kernel would read as octal or hexadecimal: its store
//!    handler parses with base 0 (`kernel/power/hibernate.c:1328`, Linux
//!    7.2.11).
//! 2. The rEFInd configuration is found where the installer writes it: the boot
//!    partition of a whole disk (`/boot/EFI/refind/refind.conf`) or the machine's
//!    own ESP (`/efi/EFI/refind/refind.conf`). Exactly one must exist. On a whole
//!    disk the installer also copies rEFInd's folder to the firmware's fallback
//!    path (`EFI/BOOT`), which starts when the firmware has no entry for rEFInd
//!    and reads the copy of the configuration beside it: that copy is brought
//!    along when it holds the `Hyprnux` entry, so that every start of the machine
//!    through an entry of the engine carries the same offset. Only these files
//!    are read and written. A file an `include` line names is never followed,
//!    opened or written, and the line stays as it is.
//! 3. In the entries titled exactly `Hyprnux` and `Hyprnux (fallback kernel)`,
//!    and in nothing else, the one word `resume_offset=<digits>` of the options
//!    is given the value N, when the entry asks to resume (`asks_to_resume`,
//!    read on its options). Every other byte of the file stays as it was: other
//!    entries, with their own words, are not touched, whatever their title looks
//!    like. An entry that does not ask to resume, or asks to resume and has no
//!    such word, is left as it is and never given one, with one line. Two words
//!    in an entry that asks to resume, a missing `Hyprnux` entry, a block that is
//!    not the one the installer writes, a line that opens an entry without a `{`
//!    or a line that starts with `}` and holds more (rEFInd may then draw the
//!    entries differently), or a value that is not a plain number refuse the
//!    whole file: no file is changed.
//! 4. A file that is already right is not written at all. Every file that is
//!    not is first staged: the old content is kept as `<name>.hyprnux-prev`, the
//!    new content goes to `<name>.hyprnux-new` in the same directory, and both
//!    are flushed. Only when every file is staged is any of them renamed over its
//!    file, each followed by a flush of the file and then of its directory (the
//!    ESP is FAT: see `initramfs::replace_on`). A line is said just before the
//!    first rename and one just after the last. A failure while staging removes
//!    the `<name>.hyprnux-new` files of the run and leaves every file as it was;
//!    a failure of a step while renaming leaves each file whole, the old one or
//!    the new one. A cut in the middle of a rename is not covered on FAT: the
//!    directory entry may be torn, and `<name>.hyprnux-prev` then holds the old
//!    content. The mode is kept.
//! 5. The engine never writes to the kernel (`/sys/power/resume_offset`). The
//!    offset the running kernel holds came with the entry that started it, which
//!    may be an entry of the user's own, and the image of a hibernation is found
//!    at the next start through the entry that boots then. Told the new number,
//!    the kernel would accept a hibernation whose image that entry cannot find.
//!    Left as it is, it refuses: `swsusp_write` finds no swap area that starts at
//!    the block the kernel holds (`kernel/power/swap.c:394-402`,
//!    `mm/swapfile.c:2213-2236`, `-ENODEV`, Linux 7.2.11); systemd answers `na` to
//!    `CanHibernate` (`src/shared/hibernate-util.c:403-413` and `:430`, `ESTALE`;
//!    `src/shared/sleep-config.c:383-386`; `src/login/logind-dbus.c:2808-2812`,
//!    systemd 262.1) and `systemd-sleep` fails before it writes anything
//!    (`src/sleep/sleep.c:286-288`). Hibernation therefore stays refused in the
//!    session that rewrote the entries, and comes back after the next boot
//!    through a `Hyprnux` entry, which carries the new number.
//!
//! No error or line carries a line of a configuration file or the output of a
//! program.

use std::ffi::OsString;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::ops::Range;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rustix::fs::{fchmod, openat, Mode, OFlags, CWD};

use crate::collect::{path_exists, Env, CMDLINE_MAX_BYTES};
use crate::error::{EntryError, FileError, ResumeOffsetError, UnsafeReason};
use crate::initramfs::asks_to_resume;
use crate::process::{Call, Program};
use crate::rootfs;

/// The grammar of an offset, as the installer states it. The parity test
/// (`installer_parity.rs`, the agreement tests with the ISO installer) holds
/// the installer's two checks to this text.
pub const OFFSET_GRAMMAR: &str = "^[1-9][0-9]{0,15}$";
/// The most digits of an offset.
const OFFSET_MAX_DIGITS: usize = 16;
/// The arguments, after the program, of the call that says where a file lies:
/// the installer asks the same question the same way (`disk.sh`).
pub const MAP_SWAPFILE_ARGS: [&str; 3] = ["inspect-internal", "map-swapfile", "-r"];
/// The word of a kernel command line whose value is the offset, up to the
/// digits.
pub const OFFSET_WORD: &str = "resume_offset=";
/// The title of the entry that boots the main kernel.
pub const MAIN_TITLE: &str = "Hyprnux";
/// The title of the entry that boots the fallback kernel.
pub const FALLBACK_TITLE: &str = "Hyprnux (fallback kernel)";
/// What `<name>` becomes to keep the content a rewrite replaces.
const PREVIOUS_SUFFIX: &str = ".hyprnux-prev";
/// What `<name>` becomes for the new content before it replaces the file.
const NEW_SUFFIX: &str = ".hyprnux-new";
/// The most bytes read from a rEFInd configuration.
const CONF_MAX_BYTES: u64 = 1024 * 1024;
/// The most bytes read from `/proc/swaps`.
const SWAPS_MAX_BYTES: u64 = 64 * 1024;
/// The most bytes read from `/proc/self/mountinfo`.
const MOUNTINFO_MAX_BYTES: u64 = 1024 * 1024;
/// The most bytes read from a file of `/sys/power`.
const SYSFS_MAX_BYTES: u64 = 256;
/// How long `btrfs` may take to say where a file lies.
const BTRFS_TIMEOUT: Duration = Duration::from_secs(20);
/// The exit code of a program that did its work.
const EXIT_OK: i32 = 0;
/// The exit code of the command when it did its work or had none to do.
pub const COMMAND_OK: u8 = 0;
/// The exit code of the command when it failed.
pub const COMMAND_FAILED: u8 = 1;
/// The permission bits of a mode, without the file type.
const PERMISSION_BITS: u32 = 0o7777;
/// The mode a file is made with before it is given the one of the file it
/// replaces.
const CREATE_MODE: u32 = 0o600;
/// The first word of the lines that carry the options of an entry.
const OPTIONS_KEYWORDS: [&str; 2] = ["options", "add_options"];

/// Where the hibernation file starts on its device, in pages: what
/// `btrfs inspect-internal map-swapfile -r` prints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResumeOffset(u64);

impl ResumeOffset {
    /// The offset `output`, the whole standard output of `btrfs`, says: one to
    /// sixteen digits, the first not `0`, and one final newline or none.
    pub fn parse(output: &[u8]) -> Result<ResumeOffset, ResumeOffsetError> {
        let text = std::str::from_utf8(output).map_err(|_| ResumeOffsetError::BadOffset)?;
        let digits = text.strip_suffix('\n').unwrap_or(text);
        if !is_offset(digits) {
            return Err(ResumeOffsetError::BadOffset);
        }
        digits
            .parse()
            .map(ResumeOffset)
            .map_err(|_| ResumeOffsetError::BadOffset)
    }

    /// The offset as a number.
    pub fn value(self) -> u64 {
        self.0
    }
}

impl fmt::Display for ResumeOffset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Whether `digits` is an offset: [`OFFSET_GRAMMAR`].
fn is_offset(digits: &str) -> bool {
    let bytes = digits.as_bytes();
    (1..=OFFSET_MAX_DIGITS).contains(&bytes.len())
        && matches!(bytes[0], b'1'..=b'9')
        && bytes.iter().all(u8::is_ascii_digit)
}

/// An entry of the boot menu that the engine keeps the offset of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// The entry that boots the main kernel.
    Main,
    /// The entry that boots the fallback kernel.
    Fallback,
}

impl Entry {
    /// The title of the entry, as the installer writes it.
    pub const fn title(self) -> &'static str {
        match self {
            Entry::Main => MAIN_TITLE,
            Entry::Fallback => FALLBACK_TITLE,
        }
    }

    /// The entry whose title is exactly `title`.
    fn of(title: &str) -> Option<Entry> {
        [Entry::Main, Entry::Fallback]
            .into_iter()
            .find(|entry| entry.title() == title)
    }

    /// The place of the entry in a table with one slot per entry.
    const fn slot(self) -> usize {
        match self {
            Entry::Main => 0,
            Entry::Fallback => 1,
        }
    }
}

/// Why a run did nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The kernel was not started to resume: not a machine this is about.
    NotResuming,
    /// The hibernation file is not an active swap area.
    FileNotInUse,
    /// The kernel has no resume device.
    NoResumeDevice,
    /// The resume device of the kernel is not the device that holds the
    /// hibernation file: the machine hibernates somewhere else.
    OtherDevice,
    /// The device that holds the file, or the kernel's resume device, could
    /// not be read.
    Unknown,
}

impl Reason {
    /// The line for the journal, or `None` for the one machine that is not
    /// worth one: one that was not started to resume at all.
    fn line(self) -> Option<&'static str> {
        match self {
            Reason::NotResuming => None,
            Reason::FileNotInUse => {
                Some("nothing done: the hibernation file is not an active swap area")
            }
            Reason::NoResumeDevice => Some("nothing done: the kernel has no resume device"),
            Reason::OtherDevice => Some(
                "nothing done: the resume device of the kernel is not the device that holds the hibernation file",
            ),
            Reason::Unknown => Some(
                "nothing done: the device that holds the hibernation file, or the resume device of the kernel, could not be read",
            ),
        }
    }
}

/// What a run did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The run did nothing: nothing was written and no program was run.
    Inert(Reason),
    /// Every file already carried the offset: nothing was written.
    Current,
    /// At least one configuration file was rewritten to carry the offset. The
    /// kernel is never told: it holds the number of the entry that started it.
    Rewritten {
        /// The offset the files carry now.
        offset: ResumeOffset,
    },
}

impl Outcome {
    /// The line for the journal, or `None` when the run has nothing to say: a
    /// machine that is current is not worth a line at every boot. The line
    /// names the offset, a number that is no secret.
    pub fn journal_line(self) -> Option<String> {
        match self {
            Outcome::Inert(reason) => reason.line().map(str::to_owned),
            Outcome::Current => None,
            Outcome::Rewritten { offset } => Some(format!(
                "rewritten: the boot entries carry the resume offset {offset} of the hibernation file; hibernation comes back after the next boot through a Hyprnux entry"
            )),
        }
    }
}

/// What the replacement of a configuration file does to the disk, one call for
/// each step, so that a test sees the order of the steps and can make any of
/// them fail.
trait ConfDisk {
    /// Writes `bytes` to the file at `path`, made with `mode` when it is not
    /// there and emptied when it is, never through a symbolic link.
    fn write_file(&mut self, path: &Path, bytes: &[u8], mode: u32) -> Result<(), FileError>;
    /// Flushes the file at `path` to the disk.
    fn flush_file(&mut self, path: &Path) -> Result<(), FileError>;
    /// Renames `from` over `to`.
    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), FileError>;
    /// Flushes the directory at `path` to the disk.
    fn flush_dir(&mut self, path: &Path) -> Result<(), FileError>;
    /// Removes the file at `path`.
    fn remove(&mut self, path: &Path) -> Result<(), FileError>;
}

/// The disk as the kernel has it.
struct Mounted;

impl ConfDisk for Mounted {
    fn write_file(&mut self, path: &Path, bytes: &[u8], mode: u32) -> Result<(), FileError> {
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::TRUNC | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let fd = openat(CWD, path, flags, Mode::from_raw_mode(CREATE_MODE))
            .map_err(|errno| io_error(path, errno.into()))?;
        // The mode is set before the content goes in, and whatever the umask
        // of the service took from it.
        fchmod(&fd, Mode::from_raw_mode(mode)).map_err(|errno| io_error(path, errno.into()))?;
        File::from(fd)
            .write_all(bytes)
            .map_err(|source| io_error(path, source))
    }

    fn flush_file(&mut self, path: &Path) -> Result<(), FileError> {
        // A directory opened read-only can be flushed too.
        File::open(path)
            .and_then(|file| file.sync_all())
            .map_err(|source| io_error(path, source))
    }

    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), FileError> {
        fs::rename(from, to).map_err(|source| io_error(to, source))
    }

    fn flush_dir(&mut self, path: &Path) -> Result<(), FileError> {
        self.flush_file(path)
    }

    fn remove(&mut self, path: &Path) -> Result<(), FileError> {
        fs::remove_file(path).map_err(|source| io_error(path, source))
    }
}

/// A failed system call on `path`.
fn io_error(path: &Path, source: io::Error) -> FileError {
    FileError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// The command `sync-resume-offset`: [`sync_resume_offset`], and what it says
/// and returns as an exit code. `is_root` is whether the process runs as root:
/// only root may write the boot entries, and the line that says so comes
/// before any file is looked at. A run that did nothing, or
/// had nothing to do, is not a failure. The lines say the offset, paths of the
/// engine's own and fixed reasons, never a line of a file or the output of a
/// program.
pub fn run_command(env: &Env<'_>, is_root: bool, say: &dyn Fn(&str)) -> u8 {
    if !is_root {
        say("failed: the resume offset update must run as root");
        return COMMAND_FAILED;
    }
    match sync_resume_offset(env, say) {
        Ok(outcome) => {
            if let Some(line) = outcome.journal_line() {
                say(&line);
            }
            COMMAND_OK
        }
        Err(error) => {
            say(&format!("failed: {error}"));
            COMMAND_FAILED
        }
    }
}

/// Brings the boot entries in step with the resume offset of the hibernation
/// file, and writes nothing else: see the module's description. `say` takes the lines the
/// run says while it works: those about an entry left as it is, and the two
/// that surround the renames.
pub fn sync_resume_offset(env: &Env<'_>, say: &dyn Fn(&str)) -> Result<Outcome, ResumeOffsetError> {
    sync_on(&mut Mounted, env, say)
}

/// The steps of [`sync_resume_offset`] on `disk`.
fn sync_on(
    disk: &mut dyn ConfDisk,
    env: &Env<'_>,
    say: &dyn Fn(&str),
) -> Result<Outcome, ResumeOffsetError> {
    if let Some(reason) = gate(env)? {
        return Ok(Outcome::Inert(reason));
    }
    let offset = read_offset(env)?;
    // Every file is read and checked before any is written: one that is
    // refused leaves all of them as they are.
    let confs = read_confs(env, offset)?;
    for conf in &confs {
        for (entry, skip) in &conf.scanned.skipped {
            say(&skip.line(*entry, &conf.path));
        }
    }
    let changed: Vec<&Conf> = confs
        .iter()
        .filter(|conf| conf.scanned.text.is_some())
        .collect();
    if changed.is_empty() {
        return Ok(Outcome::Current);
    }
    stage(disk, &changed)?;
    let names = path_list(&changed);
    say(&format!("writing {names}"));
    commit(disk, &changed)?;
    say(&format!("written {names}"));
    Ok(Outcome::Rewritten { offset })
}

/// Whether the run has nothing to do, and why: the kernel command line asks to
/// resume, `/proc/swaps` lists the file, and the kernel's resume device is the
/// block device that holds it. A command line or a swap list that cannot be
/// read is an error; the devices that cannot be read are a machine this is not
/// about.
fn gate(env: &Env<'_>) -> Result<Option<Reason>, ResumeOffsetError> {
    let cmdline = rootfs::read_text(&env.paths.cmdline, CMDLINE_MAX_BYTES)?;
    if !asks_to_resume(&cmdline) {
        return Ok(Some(Reason::NotResuming));
    }
    let swaps = rootfs::read_text(&env.paths.swaps, SWAPS_MAX_BYTES)?;
    if !is_swapped_on(&swaps, &env.paths.swap_file) {
        return Ok(Some(Reason::FileNotInUse));
    }
    Ok(match (kernel_resume_device(env), swap_file_device(env)) {
        (Some(Device { major: 0, minor: 0 }), _) => Some(Reason::NoResumeDevice),
        (Some(resume), Some(holder)) if resume == holder => None,
        (Some(_), Some(_)) => Some(Reason::OtherDevice),
        _ => Some(Reason::Unknown),
    })
}

/// Whether `swaps`, the kernel's list of the active swap areas, lists `file`:
/// the first word of a line is the name of the area. The header line starts
/// with a word that is no path of ours.
fn is_swapped_on(swaps: &str, file: &Path) -> bool {
    swaps
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .any(|name| Path::new(name) == file)
}

/// A block device, by its numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Device {
    /// The major number.
    major: u32,
    /// The minor number.
    minor: u32,
}

impl Device {
    /// The device `/sys/power/resume` shows: `<major>:<minor>`, and a newline.
    fn parse(text: &str) -> Option<Device> {
        let (major, minor) = text.trim().split_once(':')?;
        Some(Device {
            major: major.parse().ok()?,
            minor: minor.parse().ok()?,
        })
    }

    /// The device a device node stands for, from its `st_rdev`: the numbers as
    /// Linux and the C library pack them (`major()` and `minor()`).
    fn from_rdev(rdev: u64) -> Device {
        let major = ((rdev >> 32) & 0xffff_f000) | ((rdev >> 8) & 0x0fff);
        let minor = ((rdev >> 12) & 0xffff_ff00) | (rdev & 0x00ff);
        Device {
            major: major as u32,
            minor: minor as u32,
        }
    }
}

/// The device the kernel resumes from, or `None` when `/sys/power/resume` is
/// missing or shows something else than `<major>:<minor>`.
fn kernel_resume_device(env: &Env<'_>) -> Option<Device> {
    rootfs::read_text(&env.paths.resume_device, SYSFS_MAX_BYTES)
        .ok()
        .and_then(|text| Device::parse(&text))
}

/// The block device that holds the hibernation file: the source of the mount
/// the file is under, as `/proc/self/mountinfo` says, and the device node it
/// names. The file's own `st_dev` is no use: btrfs gives each subvolume an
/// anonymous one. `None` when any of it cannot be read or is no device.
fn swap_file_device(env: &Env<'_>) -> Option<Device> {
    let mountinfo = rootfs::read_text(&env.paths.mountinfo, MOUNTINFO_MAX_BYTES).ok()?;
    let source = mount_source(&mountinfo, &env.paths.swap_file)?;
    if !source.is_absolute() {
        return None;
    }
    let rdev = fs::metadata(source).ok()?.rdev();
    (rdev != 0).then(|| Device::from_rdev(rdev))
}

/// The source of the mount that holds `file`, in `mountinfo`: the mount whose
/// mount point is the longest path that leads to the file, the last one of the
/// list when several have it.
fn mount_source(mountinfo: &str, file: &Path) -> Option<PathBuf> {
    // The fields are: id, parent, device, root, mount point, options, any
    // number of optional fields, a lone `-`, the type, the source, more options.
    const POINT: usize = 4;
    const FIXED: usize = 6;
    let mut best: Option<(usize, PathBuf)> = None;
    for line in mountinfo.lines() {
        let words: Vec<&str> = line.split(' ').collect();
        let Some(dash) = words.iter().skip(FIXED).position(|word| *word == "-") else {
            continue;
        };
        let dash = dash + FIXED;
        let (Some(point), Some(source)) = (words.get(POINT), words.get(dash + 2)) else {
            continue;
        };
        let point = unescape(point);
        if !file.starts_with(&point) {
            continue;
        }
        let depth = point.components().count();
        if best.as_ref().is_none_or(|(deepest, _)| depth >= *deepest) {
            best = Some((depth, unescape(source)));
        }
    }
    best.map(|(_, source)| source)
}

/// A field of `/proc/self/mountinfo` with its octal escapes (`\040` for a
/// blank) undone.
fn unescape(field: &str) -> PathBuf {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\' {
            if let Some(code) = bytes.get(index + 1..index + 4).and_then(octal) {
                out.push(code);
                index += 4;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    PathBuf::from(OsString::from_vec(out))
}

/// The byte three octal digits stand for.
fn octal(digits: &[u8]) -> Option<u8> {
    let mut value: u32 = 0;
    for digit in digits {
        if !(b'0'..=b'7').contains(digit) {
            return None;
        }
        value = value * 8 + u32::from(digit - b'0');
    }
    u8::try_from(value).ok()
}

/// The offset of the hibernation file, as `btrfs` says it.
fn read_offset(env: &Env<'_>) -> Result<ResumeOffset, ResumeOffsetError> {
    let Some(file) = env.paths.swap_file.to_str() else {
        return Err(ResumeOffsetError::BadOffset);
    };
    let call = MAP_SWAPFILE_ARGS
        .iter()
        .fold(Call::new(Program::Btrfs), |call, arg| call.arg(*arg))
        .arg(file)
        .timeout(BTRFS_TIMEOUT);
    let output = env.runner.run(&call)?;
    if output.code != EXIT_OK {
        return Err(ResumeOffsetError::ProgramFailed {
            program: Program::Btrfs,
            code: output.code,
        });
    }
    ResumeOffset::parse(&output.stdout)
}

/// A configuration file as it is and as it must become.
struct Conf {
    /// Where the file is.
    path: PathBuf,
    /// What it holds.
    old: String,
    /// Its permission bits.
    mode: u32,
    /// What the engine found in it.
    scanned: Scanned,
}

/// The configuration files that start the machine, read and checked: the one
/// the installer made, and on a whole disk the copy at the fallback path when
/// it holds the entry of the engine.
fn read_confs(env: &Env<'_>, offset: ResumeOffset) -> Result<Vec<Conf>, ResumeOffsetError> {
    let paths = &env.paths;
    let whole_disk = path_exists(&paths.refind_conf_whole_disk)?;
    let shared_esp = path_exists(&paths.refind_conf_shared_esp)?;
    let first = match (whole_disk, shared_esp) {
        (true, false) => &paths.refind_conf_whole_disk,
        (false, true) => &paths.refind_conf_shared_esp,
        (false, false) => return Err(ResumeOffsetError::NoConfig),
        (true, true) => return Err(ResumeOffsetError::AmbiguousConfig),
    };
    let mut confs = vec![read_conf(first, offset)?];
    if whole_disk && path_exists(&paths.refind_conf_fallback)? {
        match read_conf(&paths.refind_conf_fallback, offset) {
            Ok(conf) => confs.push(conf),
            // A copy that has no entry of ours is somebody else's.
            Err(ResumeOffsetError::Entries {
                source: EntryError::MissingMain,
                ..
            }) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(confs)
}

/// The file at `path`, which must be a regular file, read within a bound and
/// checked against `offset`.
fn read_conf(path: &Path, offset: ResumeOffset) -> Result<Conf, ResumeOffsetError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| io_error(path, source))?;
    if !metadata.file_type().is_file() {
        return Err(FileError::Unsafe {
            path: path.to_path_buf(),
            reason: UnsafeReason::NotRegularFile,
        }
        .into());
    }
    let old = rootfs::read_text(path, CONF_MAX_BYTES)?;
    let scanned = scan_entries(&old, offset).map_err(|source| ResumeOffsetError::Entries {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(Conf {
        path: path.to_path_buf(),
        old,
        mode: metadata.permissions().mode() & PERMISSION_BITS,
        scanned,
    })
}

/// `path` with `suffix` added to its file name.
fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

/// The paths of `confs`, for a line of the journal.
fn path_list(confs: &[&Conf]) -> String {
    confs
        .iter()
        .map(|conf| conf.path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Stages every file of `confs`, which all have new content: the old content
/// as `<name>.hyprnux-prev` and the new as `<name>.hyprnux-new`, each flushed.
/// None is renamed here. A failure removes the `<name>.hyprnux-new` files this
/// run began, so that no half of a file is left next to the real one; the
/// removals are made as well as they can be, the failure that is returned is
/// the first.
fn stage(disk: &mut dyn ConfDisk, confs: &[&Conf]) -> Result<(), FileError> {
    let mut begun: Vec<PathBuf> = Vec::new();
    let staged = stage_each(disk, confs, &mut begun);
    if staged.is_err() {
        for pending in &begun {
            let _ = disk.remove(pending);
        }
    }
    staged
}

/// The steps of [`stage`], which tells `begun` the new files it starts.
fn stage_each(
    disk: &mut dyn ConfDisk,
    confs: &[&Conf],
    begun: &mut Vec<PathBuf>,
) -> Result<(), FileError> {
    for conf in confs {
        let Some(new) = &conf.scanned.text else {
            continue;
        };
        let previous = sibling(&conf.path, PREVIOUS_SUFFIX);
        let pending = sibling(&conf.path, NEW_SUFFIX);
        disk.write_file(&previous, conf.old.as_bytes(), conf.mode)?;
        disk.flush_file(&previous)?;
        begun.push(pending.clone());
        disk.write_file(&pending, new.as_bytes(), conf.mode)?;
        disk.flush_file(&pending)?;
    }
    Ok(())
}

/// Renames the staged new file of each of `confs` over its file, flushing the
/// renamed file and then its directory before the next: the boot partition is
/// FAT, where a rename over a live file leaves the old entry on the disk until
/// the renamed file's own metadata is flushed.
fn commit(disk: &mut dyn ConfDisk, confs: &[&Conf]) -> Result<(), FileError> {
    for conf in confs {
        disk.rename(&sibling(&conf.path, NEW_SUFFIX), &conf.path)?;
        disk.flush_file(&conf.path)?;
        disk.flush_dir(conf.path.parent().unwrap_or(Path::new("/")))?;
    }
    Ok(())
}

/// Why an entry of the engine was left as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// Its options do not ask to resume.
    NoResume,
    /// Its options ask to resume and have no `resume_offset=` word: none is
    /// added.
    NoToken,
}

impl Skip {
    /// The line for the journal about the entry `entry` of the file `path`.
    fn line(self, entry: Entry, path: &Path) -> String {
        let title = entry.title();
        let path = path.display();
        match self {
            Skip::NoResume => {
                format!("left as it is: the entry \"{title}\" of {path} does not ask to resume")
            }
            Skip::NoToken => format!(
                "left as it is: the entry \"{title}\" of {path} has no resume_offset= word, and none is added"
            ),
        }
    }
}

/// What the engine found in a rEFInd configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scanned {
    /// The new text, or `None` when every word the engine keeps already
    /// carries the offset.
    pub text: Option<String>,
    /// The offsets the words that changed held.
    pub old_offsets: Vec<u64>,
    /// The entries of the engine that were left as they are, and why.
    pub skipped: Vec<(Entry, Skip)>,
}

/// One line of an entry of the engine, held until the entry is closed.
#[derive(Debug)]
struct Held<'a> {
    /// The line, with its line ending.
    line: &'a str,
    /// The places, in the line, of the values of its `resume_offset=` words.
    values: Vec<Range<usize>>,
}

/// Where a scan of a configuration file is: the entries it has met and the one
/// it is in.
#[derive(Debug, Default)]
struct Scan<'a> {
    /// How many blocks are open.
    depth: usize,
    /// The entry of the engine that is open, if one is.
    current: Option<Entry>,
    /// The lines of the open entry of the engine: whether its words are changed
    /// depends on the whole entry, which is read to its end first.
    held: Vec<Held<'a>>,
    /// The words of the options of the open entry, for the reading of whether
    /// it asks to resume.
    options: String,
    /// The entries of the engine that were opened, by slot.
    seen: [bool; 2],
    /// Whether any word had to change.
    changed: bool,
    /// The offsets the words that changed held.
    old_offsets: Vec<u64>,
    /// The entries of the engine that were left as they are.
    skipped: Vec<(Entry, Skip)>,
}

/// `text`, a rEFInd configuration, with the value of the offset word of the
/// entries titled `Hyprnux` and `Hyprnux (fallback kernel)` set to `offset`:
/// `None` when every one already carries it, and the new text when not. A
/// refusal is an [`EntryError`]. See [`scan_entries`] for the rest of what the
/// engine finds.
pub fn rewrite_entries(text: &str, offset: ResumeOffset) -> Result<Option<String>, EntryError> {
    scan_entries(text, offset).map(|scanned| scanned.text)
}

/// What the engine finds in `text`, a rEFInd configuration, and the text it
/// makes of it with the value of the offset word of its two entries set to
/// `offset`.
///
/// The text is read as rEFInd reads it: by lines, `#` starting a comment
/// outside quotes, a block opened by a line that ends with `{` and closed by a
/// line that is `}`. A `menuentry` or `submenuentry` line without a `{`, and a
/// line that starts with the word `}` and holds more, are refused, since rEFInd
/// does not need them to open or close what the engine takes for a line of
/// something else. Only the options lines (`options`, `add_options`) of the two
/// entries are searched, and only for the word `resume_offset=` itself: a word
/// that merely ends with it (`noresume_offset=`) is not it. An entry whose
/// options do not ask to resume (`asks_to_resume`), or ask and have no such
/// word, is left as it is. The bytes around the digits are copied as they are.
pub fn scan_entries(text: &str, offset: ResumeOffset) -> Result<Scanned, EntryError> {
    let digits = offset.to_string();
    let mut out = String::with_capacity(text.len() + OFFSET_MAX_DIGITS);
    let mut scan = Scan::default();
    for line in text.split_inclusive('\n') {
        scan.line(line, &digits, &mut out)?;
    }
    if let Some(entry) = scan.current {
        return Err(EntryError::Unterminated(entry));
    }
    if !scan.seen[Entry::Main.slot()] {
        return Err(EntryError::MissingMain);
    }
    Ok(Scanned {
        text: scan.changed.then_some(out),
        old_offsets: scan.old_offsets,
        skipped: scan.skipped,
    })
}

impl<'a> Scan<'a> {
    /// Reads one line of the file, copying it, with the digits changed, to `out`.
    fn line(&mut self, line: &'a str, digits: &str, out: &mut String) -> Result<(), EntryError> {
        let code = strip_comment(line);
        let trimmed = code.trim();
        let words = split_words(trimmed);
        let keyword = words.first().copied().unwrap_or("");
        let opens_entry = keyword.eq_ignore_ascii_case("menuentry");
        let opens_sub = keyword.eq_ignore_ascii_case("submenuentry");
        // A line that opens an entry without its `{`, or one that starts with
        // `}` and holds more: rEFInd may read them otherwise than the engine.
        let unbraced = (opens_entry || opens_sub) && !trimmed.ends_with('{');
        let closes_with_more = trimmed.starts_with('}') && trimmed != "}";
        let mut values = Vec::new();
        if self.depth == 0 && opens_entry {
            self.open_entry(trimmed, &words)?;
        } else if unbraced || closes_with_more {
            return Err(EntryError::Ambiguous);
        } else if trimmed == "}" {
            return self.close(line, digits, out);
        } else if trimmed.ends_with('{') {
            self.open_block()?;
        } else if self.current.is_some()
            && OPTIONS_KEYWORDS
                .iter()
                .any(|options| keyword.eq_ignore_ascii_case(options))
        {
            values = offset_values(code);
            for word in words.iter().skip(1) {
                self.options.push(' ');
                self.options.push_str(word);
            }
        }
        self.emit(line, values, out);
        Ok(())
    }

    /// Copies `line` to `out`, or holds it when an entry of the engine is open.
    fn emit(&mut self, line: &'a str, values: Vec<Range<usize>>, out: &mut String) {
        if self.current.is_some() {
            self.held.push(Held { line, values });
        } else {
            out.push_str(line);
        }
    }

    /// A `menuentry` line outside every block.
    fn open_entry(&mut self, trimmed: &str, words: &[&str]) -> Result<(), EntryError> {
        let title = words.get(1).copied().unwrap_or("");
        match Entry::of(title) {
            Some(entry) => {
                if words.len() != 3 || words[2] != "{" {
                    return Err(EntryError::Malformed(entry));
                }
                if self.seen[entry.slot()] {
                    return Err(EntryError::Duplicate(entry));
                }
                self.seen[entry.slot()] = true;
                self.current = Some(entry);
                self.held.clear();
                self.options.clear();
                self.depth = 1;
            }
            None if trimmed.ends_with('{') => self.depth = 1,
            None => return Err(EntryError::Ambiguous),
        }
        Ok(())
    }

    /// A line that opens a block that is not an entry's header.
    fn open_block(&mut self) -> Result<(), EntryError> {
        if self.depth > 0 {
            if let Some(entry) = self.current {
                return Err(EntryError::Nested(entry));
            }
        }
        self.depth += 1;
        Ok(())
    }

    /// A line `}`: it closes a block, and when it closes the entry of the
    /// engine that is open, the entry is decided.
    fn close(&mut self, line: &'a str, digits: &str, out: &mut String) -> Result<(), EntryError> {
        self.depth = self.depth.saturating_sub(1);
        if self.depth == 0 {
            if let Some(entry) = self.current.take() {
                self.held.push(Held {
                    line,
                    values: Vec::new(),
                });
                return self.finish(entry, digits, out);
            }
        }
        self.emit(line, Vec::new(), out);
        Ok(())
    }

    /// The entry `entry` of the engine, closed: left as it is when it does not
    /// ask to resume or has no word to change, refused when it has two or a
    /// word that is not a plain number, and otherwise given `digits`.
    fn finish(&mut self, entry: Entry, digits: &str, out: &mut String) -> Result<(), EntryError> {
        let held = std::mem::take(&mut self.held);
        let options = std::mem::take(&mut self.options);
        let words: usize = held.iter().map(|held| held.values.len()).sum();
        let left = if !asks_to_resume(&options) {
            Some(Skip::NoResume)
        } else if words == 0 {
            Some(Skip::NoToken)
        } else {
            None
        };
        if let Some(skip) = left {
            self.skipped.push((entry, skip));
            for held in &held {
                out.push_str(held.line);
            }
            return Ok(());
        }
        for held in &held {
            if held
                .values
                .iter()
                .any(|value| !is_offset(&held.line[value.clone()]))
            {
                return Err(EntryError::BadToken(entry));
            }
        }
        if words > 1 {
            return Err(EntryError::ManyTokens(entry));
        }
        for held in &held {
            let mut copied = 0;
            for value in &held.values {
                let old = &held.line[value.clone()];
                if old != digits {
                    out.push_str(&held.line[copied..value.start]);
                    out.push_str(digits);
                    copied = value.end;
                    self.changed = true;
                    if let Ok(number) = old.parse() {
                        self.old_offsets.push(number);
                    }
                }
            }
            out.push_str(&held.line[copied..]);
        }
        Ok(())
    }
}

/// `line` up to a comment: a `#` outside quotes that starts a word.
fn strip_comment(line: &str) -> &str {
    let mut quoted = false;
    let mut previous = b' ';
    for (index, byte) in line.bytes().enumerate() {
        match byte {
            b'"' => quoted = !quoted,
            b'#' if !quoted && previous.is_ascii_whitespace() => return &line[..index],
            _ => {}
        }
        previous = byte;
    }
    line
}

/// The words of `code`, a line without its comment: a run of characters that
/// are not blanks, or what is between a pair of quotes, quotes left out.
fn split_words(code: &str) -> Vec<&str> {
    let bytes = code.as_bytes();
    let mut words = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index].is_ascii_whitespace() {
            index += 1;
        } else if bytes[index] == b'"' {
            let start = index + 1;
            let end = code[start..].find('"').map_or(bytes.len(), |at| start + at);
            words.push(&code[start..end]);
            index = end + 1;
        } else {
            let start = index;
            while index < bytes.len() && !bytes[index].is_ascii_whitespace() {
                index += 1;
            }
            words.push(&code[start..index]);
        }
    }
    words
}

/// The places of the values of the `resume_offset=` words in `code`, an
/// options line without its comment. The line is read word by word, a word
/// ending at a blank or a quote, and its first word, the keyword, is skipped.
fn offset_values(code: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut start = None;
    let mut keyword_passed = false;
    // A blank at the end closes the last word.
    for (index, byte) in code.bytes().chain(std::iter::once(b' ')).enumerate() {
        let delimiter = byte.is_ascii_whitespace() || byte == b'"';
        match (start, delimiter) {
            (None, false) => start = Some(index),
            (Some(from), true) => {
                if keyword_passed && code[from..index].starts_with(OFFSET_WORD) {
                    found.push(from + OFFSET_WORD.len()..index);
                }
                keyword_passed = true;
                start = None;
            }
            _ => {}
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::os::unix::fs::symlink;
    use std::rc::Rc;

    use super::*;
    use crate::collect::fixtures::{set_mode, Tree};
    use crate::error::ProcessError;
    use crate::process::fake::{exit, FakeRunner};

    /// The arguments of an entry of the installed machine, but for the offset.
    const ROOT_ARGS: &str = "rd.luks.name=1f0c-77aa=cryptroot root=/dev/mapper/cryptroot rootflags=subvol=@ resume=/dev/mapper/cryptroot";
    /// A device node that exists on every machine the tests run on, and its
    /// numbers: the device that holds the hibernation file in the benches.
    const SWAP_DEVICE: (&str, &str) = ("/dev/null", "1:3");
    /// Another one: the device of the root of the benches.
    const ROOT_DEVICE: (&str, &str) = ("/dev/zero", "1:5");
    /// Where, under the root of a bench, the stand-in for `/sys/power/resume_offset`
    /// is: the engine has no path to it and must never write it, make it or
    /// read it. The benches put the offset 100 there.
    const KERNEL_FILE: &str = "sys/power/resume_offset";
    /// What the journal says when the kernel resumes from elsewhere.
    const OTHER_DEVICE_LINE: &str = "nothing done: the resume device of the kernel is not the device that holds the hibernation file";
    /// What the journal says when the kernel has no resume device.
    const NO_DEVICE_LINE: &str = "nothing done: the kernel has no resume device";
    /// What the journal says when the hibernation file is not swapped on.
    const NOT_IN_USE_LINE: &str = "nothing done: the hibernation file is not an active swap area";
    /// What the journal says when the entries were rewritten with the offset 5.
    const REWRITTEN_5_LINE: &str = "rewritten: the boot entries carry the resume offset 5 of the hibernation file; hibernation comes back after the next boot through a Hyprnux entry";
    /// What the journal says when a device cannot be read.
    const UNKNOWN_LINE: &str = "nothing done: the device that holds the hibernation file, or the resume device of the kernel, could not be read";

    /// A rEFInd configuration as the installer writes it, with `main` and
    /// `fallback` as the offsets of its two entries.
    fn installer_conf(main: &str, fallback: &str) -> String {
        format!(
            "# rEFInd configuration for Hyprnux\n\
             \n\
             use_nvram false\n\
             scanfor manual,internal,external\n\
             timeout 5\n\
             \n\
             menuentry \"Hyprnux\" {{\n\
             \x20   volume   \"EFI\"\n\
             \x20   loader   /vmlinuz-linux\n\
             \x20   initrd   /initramfs-linux.img\n\
             \x20   options  \"quiet splash rw {ROOT_ARGS} resume_offset={main} rd.udev.log_priority=3 loglevel=3\"\n\
             }}\n\
             \n\
             menuentry \"Hyprnux (fallback kernel)\" {{\n\
             \x20   volume   \"EFI\"\n\
             \x20   loader   /vmlinuz-linux-lts\n\
             \x20   initrd   /initramfs-linux-lts.img\n\
             \x20   options  \"rw {ROOT_ARGS} resume_offset={fallback}\"\n\
             }}\n"
        )
    }

    /// A configuration with only the entry of the main kernel.
    fn main_only_conf(main: &str) -> String {
        let full = installer_conf(main, "1");
        let end = full.find("\nmenuentry \"Hyprnux (fallback").unwrap();
        full[..end].to_owned()
    }

    /// `conf` with the `resume=` word of the first entry (the main one) turned
    /// into `noresume`.
    fn without_resume(conf: &str) -> String {
        conf.replacen(" resume=/dev/mapper/cryptroot", " noresume", 1)
    }

    /// Entries a user has: they carry offsets of their own, which are not the
    /// engine's to change.
    fn users_entries() -> String {
        format!(
            "\n# options \"resume_offset=11\"\n\
             menuentry \"Hyprnux custom\" {{\n\
             \x20   loader   /vmlinuz-custom\n\
             \x20   options  \"rw {ROOT_ARGS} resume_offset=222\"\n\
             }}\n\
             \n\
             menuentry \"Hyprnux (fallback kernel) two\" {{\n\
             \x20   options  \"resume_offset=333\"\n\
             }}\n\
             \n\
             menuentry \"Windows\" {{\n\
             \x20   loader   /EFI/Microsoft/Boot/bootmgfw.efi\n\
             \x20   options  \"resume_offset=444\"\n\
             }}\n\
             \n\
             menuentry \"Hyprnux with a submenu\" {{\n\
             \x20   loader   /vmlinuz-linux\n\
             \x20   submenuentry \"Single\" {{\n\
             \x20       add_options \"single resume_offset=666\"\n\
             \x20   }}\n\
             \x20   options  \"rw {ROOT_ARGS} resume_offset=555\"\n\
             }}\n"
        )
    }

    fn offset(number: u64) -> ResumeOffset {
        ResumeOffset(number)
    }

    #[test]
    fn an_offset_is_one_to_sixteen_digits_that_do_not_start_with_zero() {
        let accepted: [(&[u8], u64); 5] = [
            (b"1", 1),
            (b"1\n", 1),
            (b"4194560\n", 4_194_560),
            (b"1000000000000000", 1_000_000_000_000_000),
            (b"9999999999999999\n", 9_999_999_999_999_999),
        ];
        for (output, number) in accepted {
            let parsed = ResumeOffset::parse(output).unwrap();
            assert_eq!(parsed.value(), number, "{output:?}");
            assert_eq!(parsed, offset(number));
        }
        let refused: [&[u8]; 20] = [
            b"",
            b"\n",
            b"0",
            b"0\n",
            b"01",
            b"00",
            b"10000000000000000",
            b"10000000000000000\n",
            b"1\n\n",
            b"1\r\n",
            b" 1",
            b"1 ",
            b"+1",
            b"-1",
            b"1e3",
            b"0x10",
            b"12 34",
            "\u{661}\u{662}".as_bytes(),
            b"1\0",
            &[0xff, b'1'],
        ];
        for output in refused {
            assert!(
                matches!(
                    ResumeOffset::parse(output),
                    Err(ResumeOffsetError::BadOffset)
                ),
                "{output:?}"
            );
        }
    }

    #[test]
    fn the_offset_grammar_is_the_installers() {
        assert_eq!(OFFSET_GRAMMAR, "^[1-9][0-9]{0,15}$");
        assert_eq!(OFFSET_GRAMMAR.matches("[0-9]").count(), 1);
        assert_eq!(OFFSET_MAX_DIGITS, 16);
    }

    #[test]
    fn a_file_that_already_carries_the_offset_is_not_rewritten() {
        let text = installer_conf("123", "123");
        assert_eq!(rewrite_entries(&text, offset(123)), Ok(None));
        let with_users = format!("{text}{}", users_entries());
        assert_eq!(rewrite_entries(&with_users, offset(123)), Ok(None));
    }

    #[test]
    fn a_new_offset_changes_the_two_words_and_not_one_other_byte() {
        let old = installer_conf("123", "98765");
        let new = rewrite_entries(&old, offset(4_194_560)).unwrap();
        assert_eq!(new, Some(installer_conf("4194560", "4194560")));
        // One word changes in the main entry only.
        let only_main = rewrite_entries(&installer_conf("123", "777"), offset(777)).unwrap();
        assert_eq!(only_main, Some(installer_conf("777", "777")));
    }

    #[test]
    fn the_scan_names_the_offsets_it_replaced() {
        let scanned = scan_entries(&installer_conf("123", "98765"), offset(5)).unwrap();
        assert_eq!(scanned.text, Some(installer_conf("5", "5")));
        assert_eq!(scanned.old_offsets, [123, 98_765]);
        assert!(scanned.skipped.is_empty());
        let one = scan_entries(&installer_conf("5", "98765"), offset(5)).unwrap();
        assert_eq!(one.text, Some(installer_conf("5", "5")));
        assert_eq!(one.old_offsets, [98_765]);
        let current = scan_entries(&installer_conf("5", "5"), offset(5)).unwrap();
        assert_eq!(
            current,
            Scanned {
                text: None,
                old_offsets: Vec::new(),
                skipped: Vec::new()
            }
        );
    }

    #[test]
    fn entries_of_the_user_are_left_alone_whatever_their_title_looks_like() {
        let before = format!("{}{}", installer_conf("5", "5"), users_entries());
        let after = rewrite_entries(&before, offset(66)).unwrap();
        assert_eq!(
            after,
            Some(format!("{}{}", installer_conf("66", "66"), users_entries()))
        );
        // Their order does not matter: the user's entries first.
        let before = format!("{}{}", users_entries(), installer_conf("5", "5"));
        let after = rewrite_entries(&before, offset(66)).unwrap();
        assert_eq!(
            after,
            Some(format!("{}{}", users_entries(), installer_conf("66", "66")))
        );
    }

    #[test]
    fn the_title_must_be_the_whole_title() {
        let lookalikes = [
            "Hyprnux custom",
            "Hyprnux ",
            "hyprnux",
            "Hyprnux (fallback)",
            "Hyprnux (fallback kernel) 2",
            "XHyprnux",
        ];
        for title in lookalikes {
            let text = format!("menuentry \"{title}\" {{\n    options \"resume_offset=1\"\n}}\n");
            // Alone, it is not the entry of the engine: there is no entry.
            assert_eq!(
                rewrite_entries(&text, offset(9)),
                Err(EntryError::MissingMain),
                "{title}"
            );
            // Beside the real ones, it keeps its word.
            let both = format!("{}{text}", installer_conf("1", "1"));
            assert_eq!(
                rewrite_entries(&both, offset(9)).unwrap(),
                Some(format!("{}{text}", installer_conf("9", "9"))),
                "{title}"
            );
        }
    }

    #[test]
    fn a_configuration_with_the_main_entry_only_is_rewritten() {
        let old = main_only_conf("5");
        assert_eq!(
            rewrite_entries(&old, offset(8)).unwrap(),
            Some(main_only_conf("8"))
        );
        assert_eq!(rewrite_entries(&old, offset(5)), Ok(None));
    }

    #[test]
    fn a_configuration_without_the_main_entry_is_refused() {
        let text = installer_conf("5", "5");
        let start = text.find("menuentry \"Hyprnux\"").unwrap();
        let end = text.find("menuentry \"Hyprnux (fallback").unwrap();
        let without_main = format!("{}{}", &text[..start], &text[end..]);
        assert_eq!(
            rewrite_entries(&without_main, offset(6)),
            Err(EntryError::MissingMain)
        );
        assert_eq!(rewrite_entries("", offset(6)), Err(EntryError::MissingMain));
        assert_eq!(
            rewrite_entries(&users_entries(), offset(6)),
            Err(EntryError::MissingMain)
        );
    }

    #[test]
    fn an_entry_with_two_offset_words_is_refused() {
        let main = installer_conf("5", "5");
        let two_on_a_line = main.replacen("resume_offset=5", "resume_offset=5 resume_offset=5", 1);
        assert_eq!(
            rewrite_entries(&two_on_a_line, offset(6)),
            Err(EntryError::ManyTokens(Entry::Main))
        );
        let two_lines = main.replacen(
            "    loader   /vmlinuz-linux\n",
            "    options  \"resume_offset=5\"\n    loader   /vmlinuz-linux\n",
            1,
        );
        assert_eq!(
            rewrite_entries(&two_lines, offset(6)),
            Err(EntryError::ManyTokens(Entry::Main))
        );
        let across_keywords = main.replacen(
            "    loader   /vmlinuz-linux\n",
            "    add_options \"resume_offset=5\"\n    loader   /vmlinuz-linux\n",
            1,
        );
        assert_eq!(
            rewrite_entries(&across_keywords, offset(6)),
            Err(EntryError::ManyTokens(Entry::Main))
        );
        let fallback_two = main.replacen(
            "resume_offset=5\"\n}",
            "resume_offset=5 resume_offset=5\"\n}",
            1,
        );
        assert_eq!(
            rewrite_entries(&fallback_two, offset(6)),
            Err(EntryError::ManyTokens(Entry::Fallback))
        );
        // The same offset twice is still two words: nothing is guessed.
        assert_eq!(
            rewrite_entries(&two_on_a_line, offset(5)),
            Err(EntryError::ManyTokens(Entry::Main))
        );
    }

    #[test]
    fn an_entry_that_asks_to_resume_and_has_no_offset_word_is_left_as_it_is_and_never_given_one() {
        let base = installer_conf("5", "5");
        let no_main = base.replacen(" resume_offset=5", "", 1);
        let scanned = scan_entries(&no_main, offset(6)).unwrap();
        assert_eq!(scanned.skipped, [(Entry::Main, Skip::NoToken)]);
        assert_eq!(scanned.old_offsets, [5]);
        assert_eq!(
            scanned.text,
            Some(no_main.replacen("resume_offset=5", "resume_offset=6", 1))
        );
        let no_fallback = base.replacen("resume_offset=5\"\n}", "\"\n}", 1);
        let scanned = scan_entries(&no_fallback, offset(6)).unwrap();
        assert_eq!(scanned.skipped, [(Entry::Fallback, Skip::NoToken)]);
        assert_eq!(scanned.old_offsets, [5]);
        assert_eq!(
            scanned.text,
            Some(no_fallback.replacen("resume_offset=5", "resume_offset=6", 1))
        );
        // Neither has one: nothing to write, and no word appears.
        let neither = no_main.replacen("resume_offset=5\"\n}", "\"\n}", 1);
        let scanned = scan_entries(&neither, offset(6)).unwrap();
        assert_eq!(
            scanned.skipped,
            [
                (Entry::Main, Skip::NoToken),
                (Entry::Fallback, Skip::NoToken)
            ]
        );
        assert_eq!(scanned.text, None);
        assert!(scanned.old_offsets.is_empty());
        // The only word is in a comment after the options: no word either.
        let only_comment = base.replacen(
            " resume_offset=5 rd.udev.log_priority=3 loglevel=3\"",
            " rd.udev.log_priority=3 loglevel=3\" # resume_offset=5",
            1,
        );
        let scanned = scan_entries(&only_comment, offset(6)).unwrap();
        assert_eq!(scanned.skipped, [(Entry::Main, Skip::NoToken)]);
        assert_eq!(
            scanned.text,
            Some(only_comment.replacen("resume_offset=5\"\n}", "resume_offset=6\"\n}", 1))
        );
    }

    #[test]
    fn an_entry_that_does_not_ask_to_resume_is_left_as_it_is_whatever_words_it_has() {
        let base = installer_conf("5", "5");
        let fallback_6 =
            |conf: &str| conf.replacen("resume_offset=5\"\n}", "resume_offset=6\"\n}", 1);
        let variants = [
            // `noresume`, and a number.
            without_resume(&base),
            // No `resume=` at all.
            base.replacen(" resume=/dev/mapper/cryptroot", "", 1),
            // A word that is not a number: it is not looked at.
            without_resume(&base).replacen("resume_offset=5", "resume_offset=abc", 1),
            // Two words: not looked at either.
            without_resume(&base).replacen("resume_offset=5", "resume_offset=5 resume_offset=5", 1),
            // A `resume=` with no value is no request.
            base.replacen(" resume=/dev/mapper/cryptroot", " resume=", 1),
        ];
        for variant in variants {
            let scanned = scan_entries(&variant, offset(6)).unwrap();
            assert_eq!(
                scanned.skipped,
                [(Entry::Main, Skip::NoResume)],
                "{variant}"
            );
            assert_eq!(scanned.old_offsets, [5], "{variant}");
            assert_eq!(scanned.text, Some(fallback_6(&variant)), "{variant}");
        }
        // Both: nothing is written at all.
        let both = base.replace(" resume=/dev/mapper/cryptroot", " noresume");
        let scanned = scan_entries(&both, offset(6)).unwrap();
        assert_eq!(
            scanned.skipped,
            [
                (Entry::Main, Skip::NoResume),
                (Entry::Fallback, Skip::NoResume)
            ]
        );
        assert_eq!(scanned.text, None);
        // An entry that is left is still the entry: the file has its main one.
        let only_main = without_resume(&main_only_conf("5"));
        assert_eq!(
            scan_entries(&only_main, offset(6)).unwrap().skipped,
            [(Entry::Main, Skip::NoResume)]
        );
    }

    #[test]
    fn the_options_of_an_entry_may_be_on_options_and_add_options_lines() {
        let base = installer_conf("5", "5");
        // The word is on an `add_options` line.
        let moved = base.replacen(" resume_offset=5", "", 1).replacen(
            "    loader   /vmlinuz-linux\n",
            "    loader   /vmlinuz-linux\n    add_options \"resume_offset=5\"\n",
            1,
        );
        let scanned = scan_entries(&moved, offset(6)).unwrap();
        assert!(scanned.skipped.is_empty());
        assert_eq!(scanned.old_offsets, [5, 5]);
        assert_eq!(
            scanned.text,
            Some(moved.replace("resume_offset=5", "resume_offset=6"))
        );
        // `resume=` is on an `add_options` line only.
        let split = base
            .replacen(" resume=/dev/mapper/cryptroot", "", 1)
            .replacen(
                "    loader   /vmlinuz-linux\n",
                "    loader   /vmlinuz-linux\n    add_options \"resume=/dev/mapper/cryptroot\"\n",
                1,
            );
        let scanned = scan_entries(&split, offset(6)).unwrap();
        assert!(scanned.skipped.is_empty());
        assert_eq!(
            scanned.text,
            Some(split.replace("resume_offset=5", "resume_offset=6"))
        );
    }

    #[test]
    fn a_word_that_is_not_a_plain_number_is_refused() {
        let main = installer_conf("5", "5");
        let bad = [
            "",
            "abc",
            "0",
            "05",
            "-5",
            "0x10",
            "10000000000000000",
            "5.5",
            "5;",
        ];
        for value in bad {
            let text = main.replacen("resume_offset=5", &format!("resume_offset={value}"), 1);
            assert_eq!(
                rewrite_entries(&text, offset(6)),
                Err(EntryError::BadToken(Entry::Main)),
                "{value:?}"
            );
        }
        // A value in quotes of its own is not a number either.
        let quoted = main.replacen("resume_offset=5", "resume_offset=\"5\"", 1);
        assert_eq!(
            rewrite_entries(&quoted, offset(6)),
            Err(EntryError::BadToken(Entry::Main))
        );
    }

    #[test]
    fn only_the_word_itself_counts_and_not_a_comment() {
        let main = installer_conf("5", "5");
        // Words that end or begin like it are other words.
        let decoys = main.replacen(
            " resume_offset=5 ",
            " noresume_offset=1 xresume_offset=2 resume_offset_x=3 resume_offset=5 ",
            1,
        );
        let rewritten = rewrite_entries(&decoys, offset(6)).unwrap().unwrap();
        assert!(rewritten
            .contains(" noresume_offset=1 xresume_offset=2 resume_offset_x=3 resume_offset=6 "));
        // A word in a comment is not one.
        let commented = main.replacen(
            "    loader   /vmlinuz-linux\n",
            "    loader   /vmlinuz-linux # options \"resume_offset=5\"\n# options \"resume_offset=5\"\n",
            1,
        );
        assert_eq!(
            rewrite_entries(&commented, offset(6)).unwrap(),
            Some(installer_conf("6", "6").replacen(
                "    loader   /vmlinuz-linux\n",
                "    loader   /vmlinuz-linux # options \"resume_offset=5\"\n# options \"resume_offset=5\"\n",
                1
            ))
        );
        // A comment after the options is not read, and is kept.
        let trailing = main.replacen("loglevel=3\"", "loglevel=3\" # resume_offset=5", 1);
        assert_eq!(
            rewrite_entries(&trailing, offset(6)).unwrap(),
            Some(installer_conf("6", "6").replacen(
                "loglevel=3\"",
                "loglevel=3\" # resume_offset=5",
                1
            ))
        );
    }

    #[test]
    fn a_block_that_is_not_the_one_the_installer_writes_is_refused() {
        let main = installer_conf("5", "5");
        let twice = format!("{main}{}", main.replace("(fallback kernel)", "(x)"));
        assert_eq!(
            rewrite_entries(&twice, offset(6)),
            Err(EntryError::Duplicate(Entry::Main))
        );
        let nested = main.replacen(
            "    loader   /vmlinuz-linux\n",
            "    submenuentry \"Single\" {\n        options \"single\"\n    }\n    loader   /vmlinuz-linux\n",
            1,
        );
        assert_eq!(
            rewrite_entries(&nested, offset(6)),
            Err(EntryError::Nested(Entry::Main))
        );
        let open = main.replacen("menuentry \"Hyprnux\" {", "menuentry \"Hyprnux\"", 1);
        assert_eq!(
            rewrite_entries(&open, offset(6)),
            Err(EntryError::Malformed(Entry::Main))
        );
        let stuck = main.replacen(
            "menuentry \"Hyprnux\" {",
            "menuentry \"Hyprnux\" { options \"x\"",
            1,
        );
        assert_eq!(
            rewrite_entries(&stuck, offset(6)),
            Err(EntryError::Malformed(Entry::Main))
        );
        let unclosed = main[..main.rfind("}\n").unwrap()].to_owned();
        assert_eq!(
            rewrite_entries(&unclosed, offset(6)),
            Err(EntryError::Unterminated(Entry::Fallback))
        );
    }

    #[test]
    fn a_line_that_opens_an_entry_without_a_brace_or_closes_it_with_more_makes_the_file_ambiguous()
    {
        let main = installer_conf("5", "5");
        let brace_less_user =
            "menuentry \"Windows\"\n{\n    loader /EFI/Microsoft/bootmgfw.efi\n}\n";
        // Before the entries, after them, and between them.
        let first = format!("{brace_less_user}{main}");
        let last = format!("{main}{brace_less_user}");
        let end_of_main = main.find("\nmenuentry \"Hyprnux (fallback").unwrap() + 1;
        let between = format!(
            "{}{brace_less_user}{}",
            &main[..end_of_main],
            &main[end_of_main..]
        );
        for text in [first, last, between] {
            assert_eq!(
                rewrite_entries(&text, offset(6)),
                Err(EntryError::Ambiguous),
                "{text}"
            );
        }
        // A `submenuentry` without a brace, in an entry of the user or of ours.
        let user_sub =
            "menuentry \"Linux\" {\n    submenuentry \"Single\"\n    options \"single\"\n}\n";
        assert_eq!(
            rewrite_entries(&format!("{user_sub}{main}"), offset(6)),
            Err(EntryError::Ambiguous)
        );
        let sub_in_main = main.replacen(
            "    loader   /vmlinuz-linux\n",
            "    submenuentry \"Single\"\n    loader   /vmlinuz-linux\n",
            1,
        );
        assert_eq!(
            rewrite_entries(&sub_in_main, offset(6)),
            Err(EntryError::Ambiguous)
        );
        // A line that starts with `}` and holds more.
        for closing in ["} menuentry \"Hyprnux2\" {", "}}", "}x", "} }"] {
            let text = format!("menuentry \"Linux\" {{\n    loader /x\n{closing}\n{main}");
            assert_eq!(
                rewrite_entries(&text, offset(6)),
                Err(EntryError::Ambiguous),
                "{closing}"
            );
            let in_main = main.replacen("}\n", &format!("{closing}\n"), 1);
            assert_eq!(
                rewrite_entries(&in_main, offset(6)),
                Err(EntryError::Ambiguous),
                "{closing}"
            );
        }
        // A comment after the brace is no more than a comment.
        let commented = main.replacen("}\n", "} # end of the entry\n", 1);
        assert_eq!(
            rewrite_entries(&commented, offset(6)).unwrap(),
            Some(installer_conf("6", "6").replacen("}\n", "} # end of the entry\n", 1))
        );
        // The refusal says nothing of the file.
        let text = EntryError::Ambiguous.to_string();
        assert!(!text.contains("Windows"), "{text}");
    }

    #[test]
    fn an_include_line_is_copied_as_it_is() {
        let main = installer_conf("5", "5");
        let with_includes = format!("include hyprnux-states.conf\ninclude conf.d/\n{main}");
        assert_eq!(
            rewrite_entries(&with_includes, offset(6)).unwrap(),
            Some(format!(
                "include hyprnux-states.conf\ninclude conf.d/\n{}",
                installer_conf("6", "6")
            ))
        );
        assert_eq!(rewrite_entries(&with_includes, offset(5)), Ok(None));
        // After the entries too, and with a comment.
        let after = format!("{main}\ninclude themes/dark.conf # the theme\n");
        assert_eq!(
            rewrite_entries(&after, offset(6)).unwrap(),
            Some(format!(
                "{}\ninclude themes/dark.conf # the theme\n",
                installer_conf("6", "6")
            ))
        );
    }

    #[test]
    fn the_file_keeps_its_line_endings_and_its_last_line() {
        let dos = installer_conf("5", "5").replace('\n', "\r\n");
        let rewritten = rewrite_entries(&dos, offset(6)).unwrap();
        assert_eq!(
            rewritten,
            Some(installer_conf("6", "6").replace('\n', "\r\n"))
        );
        let cut = installer_conf("5", "5");
        let cut = cut.trim_end_matches('\n');
        assert_eq!(
            rewrite_entries(cut, offset(6)).unwrap(),
            Some(installer_conf("6", "6").trim_end_matches('\n').to_owned())
        );
    }

    #[test]
    fn titles_and_keywords_are_read_the_way_refind_reads_them() {
        let unquoted =
            "MenuEntry Hyprnux {\n    OPTIONS \"resume=/dev/x quiet resume_offset=5\"\n}\n";
        assert_eq!(
            rewrite_entries(unquoted, offset(6)).unwrap(),
            Some(
                "MenuEntry Hyprnux {\n    OPTIONS \"resume=/dev/x quiet resume_offset=6\"\n}\n"
                    .to_owned()
            )
        );
        let tabs = "menuentry\t\"Hyprnux\"\t{\n\toptions\t\"resume=/dev/x resume_offset=5\"\n}\t\n";
        assert_eq!(
            rewrite_entries(tabs, offset(6)).unwrap(),
            Some(
                "menuentry\t\"Hyprnux\"\t{\n\toptions\t\"resume=/dev/x resume_offset=6\"\n}\t\n"
                    .to_owned()
            )
        );
    }

    #[test]
    fn the_swap_list_is_read_by_the_name_of_the_area() {
        let file = Path::new("/swap/swapfile");
        let header = "Filename\t\t\t\tType\t\tSize\t\tUsed\t\tPriority\n";
        let listed = format!("{header}/swap/swapfile\t\t\tfile\t\t4194300\t\t0\t\t-2\n");
        assert!(is_swapped_on(&listed, file));
        let zram = format!("{header}/dev/zram0 partition 8388604 0 100\n");
        assert!(!is_swapped_on(&zram, file));
        assert!(!is_swapped_on(header, file));
        assert!(!is_swapped_on("", file));
        let lookalike = format!(
            "{header}/swap/swapfile2 file 1 0 -2\n/swap file 1 0 -2\n/swap/swapfile/inner file 1 0 -2\n"
        );
        assert!(!is_swapped_on(&lookalike, file));
        let second = format!("{header}/dev/zram0 partition 1 0 100\n/swap/swapfile file 1 0 -2\n");
        assert!(is_swapped_on(&second, file));
    }

    #[test]
    fn a_device_is_read_from_its_numbers() {
        let accepted = [
            ("259:0\n", 259, 0),
            ("254:1", 254, 1),
            (" 1:3 \n", 1, 3),
            ("0:0\n", 0, 0),
            ("4095:1048575", 4095, 1_048_575),
        ];
        for (text, major, minor) in accepted {
            assert_eq!(
                Device::parse(text),
                Some(Device { major, minor }),
                "{text:?}"
            );
        }
        for text in [
            "", "\n", "259", "259:", ":0", "a:b", "1:2:3", "-1:0", "1:-1", "1 :3",
        ] {
            assert_eq!(Device::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn the_numbers_of_a_device_node_are_unpacked_as_linux_packs_them() {
        // Major 259 and minor 0x1234: the packing of `makedev`.
        assert_eq!(
            Device::from_rdev(0x0121_0334),
            Device {
                major: 259,
                minor: 0x1234
            }
        );
        // A major beyond twelve bits.
        assert_eq!(
            Device::from_rdev((0x12000 << 32) | (0x345 << 8) | 0x07),
            Device {
                major: 0x12345,
                minor: 7
            }
        );
        assert_eq!(Device::from_rdev(0x0103), Device { major: 1, minor: 3 });
        // The real ones.
        for (node, numbers) in [SWAP_DEVICE, ROOT_DEVICE] {
            let rdev = fs::metadata(node).unwrap().rdev();
            assert_eq!(Device::from_rdev(rdev), Device::parse(numbers).unwrap());
        }
    }

    #[test]
    fn the_mount_that_holds_a_file_is_the_longest_mount_point_that_leads_to_it() {
        let file = Path::new("/swap/swapfile");
        let info = "20 1 0:25 / / rw,relatime shared:1 - btrfs /dev/a rw,ssd\n\
                    21 20 0:25 /@swap /swap rw,relatime shared:2 master:3 - btrfs /dev/b rw\n\
                    22 21 0:26 / /swap/sub rw - tmpfs tmpfs rw\n\
                    23 20 0:27 / /swa rw - ext4 /dev/c rw\n";
        assert_eq!(mount_source(info, file), Some(PathBuf::from("/dev/b")));
        assert_eq!(
            mount_source(info, Path::new("/swap/sub/x")),
            Some(PathBuf::from("tmpfs"))
        );
        // `/swap` does not lead to `/swapfile`: only the root does.
        assert_eq!(
            mount_source(info, Path::new("/swapfile")),
            Some(PathBuf::from("/dev/a"))
        );
        // The order of the lines does not matter, but for a tie.
        let reversed: Vec<&str> = info.lines().rev().collect();
        let reversed = reversed.join("\n");
        assert_eq!(mount_source(&reversed, file), Some(PathBuf::from("/dev/b")));
        let tie = "1 0 0:1 / /swap rw - btrfs /dev/a rw\n2 1 0:1 / /swap rw - btrfs /dev/b rw\n";
        assert_eq!(mount_source(tie, file), Some(PathBuf::from("/dev/b")));
        // No mount leads to the file.
        let other = "1 0 0:1 / /boot rw - vfat /dev/a rw\n";
        assert_eq!(mount_source(other, file), None);
        assert_eq!(mount_source("", file), None);
        // Lines that are not mounts are no mounts.
        let broken = "garbage\n1 0 0:1 / / rw\n1 0 0:1 / / rw - btrfs\n";
        assert_eq!(mount_source(broken, file), None);
    }

    #[test]
    fn the_escapes_of_a_mount_line_are_undone() {
        let info = "1 0 0:1 / /my\\040swap rw - btrfs /dev/my\\040disk rw\n";
        assert_eq!(
            mount_source(info, Path::new("/my swap/file")),
            Some(PathBuf::from("/dev/my disk"))
        );
        assert_eq!(unescape("a\\134b"), PathBuf::from("a\\b"));
        assert_eq!(unescape("a\\011b"), PathBuf::from("a\tb"));
        // What is not three octal digits, or does not fit a byte, stays.
        for field in ["a\\04", "a\\9999", "a\\777b", "a\\", "\\0x1"] {
            assert_eq!(unescape(field), PathBuf::from(field), "{field}");
        }
    }

    /// What a file was: its bytes, its inode and its modification time. A
    /// replaced file has another inode; a rewritten one another time.
    #[derive(Debug, PartialEq, Eq)]
    struct Fingerprint {
        bytes: Vec<u8>,
        inode: u64,
        modified: (i64, i64),
        mode: u32,
    }

    fn fingerprint(path: &Path) -> Fingerprint {
        let metadata = fs::metadata(path).unwrap();
        Fingerprint {
            bytes: fs::read(path).unwrap(),
            inode: metadata.ino(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            mode: metadata.mode() & PERMISSION_BITS,
        }
    }

    /// The names in a directory, sorted.
    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// What the steps of a disk and the lines of a run say, in the order they
    /// happen: the lines the run says begin with `say `.
    type Log = Rc<RefCell<Vec<String>>>;

    fn new_log() -> Log {
        Rc::new(RefCell::new(Vec::new()))
    }

    /// The lines a run said, from its log.
    fn said(log: &Log) -> Vec<String> {
        log.borrow()
            .iter()
            .filter_map(|line| line.strip_prefix("say ").map(str::to_owned))
            .collect()
    }

    /// The mounts of a machine whose root is on the device `root` and whose
    /// `/swap` is on the device `swap`, as `/proc/self/mountinfo` lists them,
    /// the tree's own root standing for `/`.
    fn mounts(tree_root: &Path, root: &str, swap: &str) -> String {
        let at = tree_root.display();
        format!(
            "21 1 0:25 / {at} rw,relatime shared:1 - btrfs {root} rw,ssd,subvolid=256\n\
             22 21 0:25 /@swap {at}/swap rw,relatime shared:2 - btrfs {swap} rw,ssd,subvolid=257\n"
        )
    }

    /// A machine that hibernates into its swap file, started to resume, whose
    /// kernel holds the offset 100 and resumes from the device that holds the
    /// file, and whose boot entries hold `conf`.
    struct Bench {
        tree: Tree,
    }

    impl Bench {
        fn new(conf: &str) -> Bench {
            let tree = Tree::new();
            for dir in [
                "boot/EFI/refind",
                "boot/EFI/BOOT",
                "efi/EFI/refind",
                "sys/power",
                "swap",
                "proc/self",
            ] {
                fs::create_dir_all(tree.root().join(dir)).unwrap();
            }
            let paths = &tree.paths;
            tree.write_file(
                &paths.cmdline,
                &format!("BOOT_IMAGE=/vmlinuz-linux rw {ROOT_ARGS} resume_offset=100\n"),
                0o644,
            );
            let swaps = format!(
                "Filename\t\t\t\tType\t\tSize\t\tUsed\t\tPriority\n{}\t\t\tfile\t\t4194300\t\t0\t\t-2\n",
                paths.swap_file.display()
            );
            tree.write_file(&paths.swaps, &swaps, 0o644);
            tree.write_file(
                &paths.mountinfo,
                &mounts(tree.root(), ROOT_DEVICE.0, SWAP_DEVICE.0),
                0o644,
            );
            tree.write_file(&paths.resume_device, &format!("{}\n", SWAP_DEVICE.1), 0o644);
            tree.write_file(&tree.root().join(KERNEL_FILE), "100\n", 0o644);
            tree.write_file(&paths.refind_conf_whole_disk, conf, 0o644);
            Bench { tree }
        }

        /// A bench whose copy of the configuration at the fallback path is
        /// `copy`.
        fn with_copy(conf: &str, copy: &str) -> Bench {
            let bench = Bench::new(conf);
            bench
                .tree
                .write_file(&bench.tree.paths.refind_conf_fallback, copy, 0o644);
            bench
        }

        fn conf(&self) -> PathBuf {
            self.tree.paths.refind_conf_whole_disk.clone()
        }

        fn copy(&self) -> PathBuf {
            self.tree.paths.refind_conf_fallback.clone()
        }

        fn boot_dir(&self) -> PathBuf {
            self.tree.root().join("boot/EFI/refind")
        }

        fn copy_dir(&self) -> PathBuf {
            self.tree.root().join("boot/EFI/BOOT")
        }

        /// The stand-in for the file of the kernel that holds its offset.
        fn kernel_file(&self) -> PathBuf {
            self.tree.root().join(KERNEL_FILE)
        }

        fn kernel_offset(&self) -> String {
            fs::read_to_string(self.kernel_file()).unwrap()
        }

        fn set_kernel(&self, text: &str) {
            self.tree.write_file(&self.kernel_file(), text, 0o644);
        }

        /// Everything on the bench's disk but the boot configurations and
        /// their siblings: each file with its mode and bytes (a link with its
        /// target), each folder with its mode. A run that writes, makes or
        /// removes anything else, the file of the kernel included, changes it.
        fn others(&self) -> BTreeMap<PathBuf, (u32, Vec<u8>)> {
            fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, (u32, Vec<u8>)>) {
                for entry in fs::read_dir(dir).unwrap() {
                    let path = entry.unwrap().path();
                    let metadata = fs::symlink_metadata(&path).unwrap();
                    let mode = metadata.mode() & PERMISSION_BITS;
                    if metadata.is_dir() {
                        out.insert(path.clone(), (mode, Vec::new()));
                        walk(&path, out);
                    } else if metadata.is_symlink() {
                        let target = fs::read_link(&path).unwrap();
                        out.insert(path, (mode, target.into_os_string().into_vec()));
                    } else {
                        out.insert(path.clone(), (mode, fs::read(&path).unwrap()));
                    }
                }
            }
            let mut all = BTreeMap::new();
            walk(self.tree.root(), &mut all);
            // The files the engine is meant to write.
            let confs = [
                self.boot_dir(),
                self.copy_dir(),
                self.tree.root().join("efi/EFI/refind"),
            ];
            all.retain(|path, _| {
                let is_conf_file = path
                    .parent()
                    .is_some_and(|parent| confs.iter().any(|conf| conf == parent))
                    && path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| {
                            [
                                "refind.conf",
                                "refind.conf.hyprnux-prev",
                                "refind.conf.hyprnux-new",
                            ]
                            .contains(&name)
                        });
                !is_conf_file
            });
            all
        }

        /// Runs the engine on `disk` with `runner`; what the run says goes to
        /// `log`.
        fn run(
            &self,
            disk: &mut dyn ConfDisk,
            runner: &FakeRunner,
            log: &Log,
        ) -> (Result<Outcome, ResumeOffsetError>, Vec<Call>) {
            let env = self.tree.env(runner);
            let say = |line: &str| log.borrow_mut().push(format!("say {line}"));
            let result = sync_on(disk, &env, &say);
            (result, runner.calls())
        }

        /// Runs the engine on `disk` with a `btrfs` that prints `stdout` and
        /// exits with 0, and returns what it answered and the calls it made.
        fn sync_logged(
            &self,
            disk: &mut dyn ConfDisk,
            stdout: &str,
            log: &Log,
        ) -> (Result<Outcome, ResumeOffsetError>, Vec<Call>) {
            let stdout = stdout.to_owned();
            let runner = FakeRunner::new(move |_| exit(0, &stdout));
            self.run(disk, &runner, log)
        }

        fn sync_on(
            &self,
            disk: &mut dyn ConfDisk,
            stdout: &str,
        ) -> (Result<Outcome, ResumeOffsetError>, Vec<Call>) {
            self.sync_logged(disk, stdout, &new_log())
        }

        fn sync_with(
            &self,
            disk: &mut dyn ConfDisk,
            runner: &FakeRunner,
        ) -> (Result<Outcome, ResumeOffsetError>, Vec<Call>) {
            self.run(disk, runner, &new_log())
        }

        fn sync(&self, stdout: &str) -> Result<Outcome, ResumeOffsetError> {
            self.sync_on(&mut Mounted, stdout).0
        }

        /// The answer of a run on the real disk, and the lines it said.
        fn sync_said(&self, stdout: &str) -> (Result<Outcome, ResumeOffsetError>, Vec<String>) {
            let log = new_log();
            let (result, _) = self.sync_logged(&mut Mounted, stdout, &log);
            (result, said(&log))
        }
    }

    #[test]
    fn a_machine_that_is_current_is_not_written_to_at_all() {
        let bench = Bench::new(&installer_conf("100", "100"));
        let others = bench.others();
        let before = fingerprint(&bench.conf());
        let kernel = fingerprint(&bench.kernel_file());
        let names = names_in(&bench.boot_dir());
        let (result, said) = bench.sync_said("100\n");
        assert_eq!(result.unwrap(), Outcome::Current);
        assert!(said.is_empty());
        assert_eq!(fingerprint(&bench.conf()), before);
        assert_eq!(fingerprint(&bench.kernel_file()), kernel);
        assert_eq!(names_in(&bench.boot_dir()), names);
        assert_eq!(bench.others(), others);
        assert_eq!(Outcome::Current.journal_line(), None);
    }

    #[test]
    fn a_new_offset_is_written_to_the_entries_and_never_to_the_kernel() {
        let bench = Bench::new(&installer_conf("100", "100"));
        let old = fs::read(bench.conf()).unwrap();
        let before = fingerprint(&bench.conf());
        let kernel = fingerprint(&bench.kernel_file());
        let others = bench.others();
        let log = new_log();
        let (result, calls) = bench.sync_logged(&mut Mounted, "4194560\n", &log);
        assert_eq!(
            result.unwrap(),
            Outcome::Rewritten {
                offset: offset(4_194_560)
            }
        );
        // The file was replaced whole, with the words changed and nothing else.
        let after = fingerprint(&bench.conf());
        assert_eq!(
            after.bytes,
            installer_conf("4194560", "4194560").into_bytes()
        );
        assert_ne!(after.inode, before.inode);
        assert_eq!(after.mode, 0o644);
        // The old content is kept beside it; no temporary file is left.
        let kept = bench.boot_dir().join("refind.conf.hyprnux-prev");
        assert_eq!(fs::read(&kept).unwrap(), old);
        assert_eq!(
            names_in(&bench.boot_dir()),
            ["refind.conf", "refind.conf.hyprnux-prev"]
        );
        // The kernel keeps the offset it started with: nothing was written to
        // it, and nothing else outside the configurations was touched.
        assert_eq!(bench.kernel_offset(), "100\n");
        assert_eq!(fingerprint(&bench.kernel_file()), kernel);
        assert_eq!(bench.others(), others);
        // The two lines that surround the rename name the file.
        let conf = bench.conf().display().to_string();
        assert_eq!(
            said(&log),
            [format!("writing {conf}"), format!("written {conf}")]
        );
        // The question was asked of btrfs, about the swap file, and nothing else.
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].program(), Program::Btrfs);
        let file = bench.tree.paths.swap_file.to_str().unwrap();
        assert_eq!(
            calls[0].args(),
            ["inspect-internal", "map-swapfile", "-r", file]
        );
    }

    #[test]
    fn a_mode_of_the_file_is_kept_and_the_previous_copy_has_it_too() {
        for mode in [0o600, 0o644, 0o755, 0o400] {
            let bench = Bench::new(&installer_conf("100", "100"));
            set_mode(&bench.conf(), mode);
            bench.sync("5\n").unwrap();
            assert_eq!(fingerprint(&bench.conf()).mode, mode, "{mode:o}");
            let kept = bench.boot_dir().join("refind.conf.hyprnux-prev");
            assert_eq!(fingerprint(&kept).mode, mode, "{mode:o}");
        }
    }

    #[test]
    fn the_previous_copy_is_the_content_before_the_latest_change() {
        let bench = Bench::new(&installer_conf("100", "100"));
        bench.sync("5\n").unwrap();
        bench.sync("6\n").unwrap();
        let kept = bench.boot_dir().join("refind.conf.hyprnux-prev");
        assert_eq!(
            fs::read(kept).unwrap(),
            installer_conf("5", "5").into_bytes()
        );
        assert_eq!(
            fs::read(bench.conf()).unwrap(),
            installer_conf("6", "6").into_bytes()
        );
        // The kernel is not told by either run.
        assert_eq!(bench.kernel_offset(), "100\n");
    }

    #[test]
    fn a_stale_new_file_of_a_cut_run_is_written_over() {
        let bench = Bench::new(&installer_conf("100", "100"));
        let stale = bench.boot_dir().join("refind.conf.hyprnux-new");
        fs::write(&stale, "x".repeat(10_000)).unwrap();
        bench.sync("5\n").unwrap();
        assert_eq!(
            fs::read(bench.conf()).unwrap(),
            installer_conf("5", "5").into_bytes()
        );
        assert!(!stale.exists());
    }

    #[test]
    fn a_name_that_is_a_symbolic_link_is_never_written_through() {
        for linked in ["refind.conf.hyprnux-new", "refind.conf.hyprnux-prev"] {
            let bench = Bench::new(&installer_conf("100", "100"));
            let victim = bench.tree.root().join("victim");
            fs::write(&victim, "the victim").unwrap();
            symlink(&victim, bench.boot_dir().join(linked)).unwrap();
            let before = fingerprint(&bench.conf());
            let result = bench.sync("5\n");
            assert!(
                matches!(result, Err(ResumeOffsetError::File(_))),
                "{linked}"
            );
            assert_eq!(fs::read_to_string(&victim).unwrap(), "the victim");
            assert_eq!(fingerprint(&bench.conf()), before, "{linked}");
            assert_eq!(bench.kernel_offset(), "100\n");
        }
    }

    #[test]
    fn entries_that_hold_the_offset_leave_the_files_and_the_file_of_the_kernel_alone() {
        // The kernel holds 100 and the entries 5, which is what btrfs says: the
        // machine started from an entry of the user's own, and keeps its offset.
        let bench = Bench::new(&installer_conf("5", "5"));
        let before = fingerprint(&bench.conf());
        let kernel = fingerprint(&bench.kernel_file());
        let names = names_in(&bench.boot_dir());
        let (result, said) = bench.sync_said("5\n");
        assert_eq!(result.unwrap(), Outcome::Current);
        assert!(said.is_empty());
        assert_eq!(fingerprint(&bench.conf()), before);
        assert_eq!(names_in(&bench.boot_dir()), names);
        assert_eq!(fingerprint(&bench.kernel_file()), kernel);
        assert_eq!(bench.kernel_offset(), "100\n");
        // The engine has no use of the file of the kernel: without it the run
        // ends the same, and the file is not made.
        fs::remove_file(bench.kernel_file()).unwrap();
        assert_eq!(bench.sync("5\n").unwrap(), Outcome::Current);
        assert!(!bench.kernel_file().exists());
    }

    #[test]
    fn the_kernel_is_never_written_whatever_offset_it_holds() {
        // The main entry holds 100, the fallback entry 200; btrfs says 5. What
        // the kernel holds is the number of an entry that is rewritten, one of
        // somebody else's, or nothing sensible: the answer is the same, and the
        // file of the kernel is not touched.
        let held_values = [
            "100\n", "200\n", "200", "100 \n", "777\n", "5\n", "0\n", "\n", "10\n", "1000\n",
            "0100\n",
        ];
        for held in held_values {
            let bench = Bench::new(&installer_conf("100", "200"));
            bench.set_kernel(held);
            let kernel = fingerprint(&bench.kernel_file());
            let others = bench.others();
            let outcome = bench.sync("5\n").unwrap();
            assert_eq!(
                outcome,
                Outcome::Rewritten { offset: offset(5) },
                "{held:?}"
            );
            // The files are rewritten whatever the kernel holds.
            assert_eq!(
                fs::read(bench.conf()).unwrap(),
                installer_conf("5", "5").into_bytes(),
                "{held:?}"
            );
            assert_eq!(bench.kernel_offset(), held, "{held:?}");
            assert_eq!(fingerprint(&bench.kernel_file()), kernel, "{held:?}");
            assert_eq!(bench.others(), others, "{held:?}");
        }
        // No file of the kernel, a folder in its place: the same.
        let bench = Bench::new(&installer_conf("100", "200"));
        fs::remove_file(bench.kernel_file()).unwrap();
        assert_eq!(
            bench.sync("5\n").unwrap(),
            Outcome::Rewritten { offset: offset(5) }
        );
        assert!(!bench.kernel_file().exists());
        fs::create_dir(bench.kernel_file()).unwrap();
        let others = bench.others();
        assert_eq!(
            bench.sync("6\n").unwrap(),
            Outcome::Rewritten { offset: offset(6) }
        );
        assert!(bench.kernel_file().is_dir());
        assert_eq!(bench.others(), others);
    }

    #[test]
    fn the_kernel_is_not_written_when_it_is_the_copy_that_was_rewritten_either() {
        // The main file is current; the copy at the fallback path is not.
        for held in ["5\n", "100\n", "300\n"] {
            let bench = Bench::with_copy(&installer_conf("5", "5"), &installer_conf("100", "100"));
            bench.set_kernel(held);
            let kernel = fingerprint(&bench.kernel_file());
            let outcome = bench.sync("5\n").unwrap();
            assert_eq!(outcome, Outcome::Rewritten { offset: offset(5) });
            assert_eq!(
                fs::read(bench.copy()).unwrap(),
                installer_conf("5", "5").into_bytes(),
                "{held:?}"
            );
            assert_eq!(bench.kernel_offset(), held, "{held:?}");
            assert_eq!(fingerprint(&bench.kernel_file()), kernel, "{held:?}");
        }
    }

    #[test]
    fn what_btrfs_prints_that_is_not_an_offset_writes_nothing() {
        let outputs = [
            "abc\n",
            "0\n",
            "12345678901234567\n",
            "",
            "\n",
            "12 34\n",
            "5\n\n",
            "-5\n",
            "05\n",
        ];
        for output in outputs {
            let bench = Bench::new(&installer_conf("100", "100"));
            let before = fingerprint(&bench.conf());
            let kernel = fingerprint(&bench.kernel_file());
            let names = names_in(&bench.boot_dir());
            let result = bench.sync(output);
            assert!(
                matches!(result, Err(ResumeOffsetError::BadOffset)),
                "{output:?}"
            );
            assert_eq!(fingerprint(&bench.conf()), before, "{output:?}");
            assert_eq!(fingerprint(&bench.kernel_file()), kernel, "{output:?}");
            assert_eq!(names_in(&bench.boot_dir()), names, "{output:?}");
        }
    }

    #[test]
    fn a_btrfs_that_fails_or_cannot_run_writes_nothing() {
        let bench = Bench::new(&installer_conf("100", "100"));
        let before = fingerprint(&bench.conf());
        let kernel = fingerprint(&bench.kernel_file());
        let failing = FakeRunner::new(|_| exit(1, "5\n"));
        let (result, _) = bench.sync_with(&mut Mounted, &failing);
        assert!(matches!(
            result,
            Err(ResumeOffsetError::ProgramFailed {
                program: Program::Btrfs,
                code: 1
            })
        ));
        let missing = FakeRunner::new(|_| {
            Err(ProcessError::Spawn {
                program: Program::Btrfs,
                source: io::Error::from(io::ErrorKind::NotFound),
            })
        });
        let (result, _) = bench.sync_with(&mut Mounted, &missing);
        assert!(matches!(result, Err(ResumeOffsetError::Process(_))));
        assert_eq!(fingerprint(&bench.conf()), before);
        assert_eq!(fingerprint(&bench.kernel_file()), kernel);
    }

    #[test]
    fn the_two_entries_are_rewritten_and_the_ones_of_the_user_are_not() {
        let conf = format!("{}{}", installer_conf("100", "100"), users_entries());
        let bench = Bench::new(&conf);
        bench.sync("77\n").unwrap();
        let expected = format!("{}{}", installer_conf("77", "77"), users_entries());
        assert_eq!(fs::read_to_string(bench.conf()).unwrap(), expected);
        assert_eq!(bench.kernel_offset(), "100\n");
    }

    #[test]
    fn a_configuration_with_the_main_entry_only_is_synchronised() {
        let bench = Bench::new(&main_only_conf("100"));
        bench.sync("77\n").unwrap();
        assert_eq!(
            fs::read_to_string(bench.conf()).unwrap(),
            main_only_conf("77")
        );
        assert_eq!(bench.kernel_offset(), "100\n");
    }

    #[test]
    fn an_entry_without_an_offset_word_is_left_and_the_journal_says_so() {
        let base = installer_conf("100", "100");
        let no_main = base.replacen(" resume_offset=100", "", 1);
        let bench = Bench::new(&no_main);
        let conf = bench.conf().display().to_string();
        let (result, said) = bench.sync_said("5\n");
        assert_eq!(result.unwrap(), Outcome::Rewritten { offset: offset(5) });
        // The main entry has no word and is given none; the other is rewritten.
        assert_eq!(
            fs::read_to_string(bench.conf()).unwrap(),
            no_main.replacen("resume_offset=100", "resume_offset=5", 1)
        );
        assert_eq!(
            said,
            [
                format!(
                    "left as it is: the entry \"Hyprnux\" of {conf} has no resume_offset= word, and none is added"
                ),
                format!("writing {conf}"),
                format!("written {conf}"),
            ]
        );
        // Neither has one: nothing is written.
        let neither = no_main.replacen("resume_offset=100\"\n}", "\"\n}", 1);
        let bench = Bench::new(&neither);
        let before = fingerprint(&bench.conf());
        let (result, said) = bench.sync_said("5\n");
        assert_eq!(result.unwrap(), Outcome::Current);
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(
            said[1].contains("\"Hyprnux (fallback kernel)\""),
            "{said:?}"
        );
        assert_eq!(fingerprint(&bench.conf()), before);
        assert_eq!(bench.kernel_offset(), "100\n");
        assert_eq!(names_in(&bench.boot_dir()), ["refind.conf"]);
    }

    #[test]
    fn an_entry_that_does_not_ask_to_resume_is_left_and_the_journal_says_so() {
        let conf_text = without_resume(&installer_conf("100", "100"));
        let bench = Bench::new(&conf_text);
        let conf = bench.conf().display().to_string();
        let (result, said) = bench.sync_said("5\n");
        assert!(matches!(result, Ok(Outcome::Rewritten { .. })));
        assert_eq!(
            fs::read_to_string(bench.conf()).unwrap(),
            conf_text.replacen("resume_offset=100\"\n}", "resume_offset=5\"\n}", 1)
        );
        assert_eq!(
            said[0],
            format!("left as it is: the entry \"Hyprnux\" of {conf} does not ask to resume")
        );
        // The lines say nothing of what the entries hold.
        for line in &said {
            assert!(!line.contains("quiet splash"), "{line}");
            assert!(!line.contains("cryptroot"), "{line}");
        }
    }

    #[test]
    fn a_configuration_the_installer_did_not_write_is_refused_and_nothing_is_written() {
        let main = installer_conf("100", "100");
        let refused = [
            main.replacen(
                "resume_offset=100",
                "resume_offset=100 resume_offset=100",
                1,
            ),
            main.replace("menuentry \"Hyprnux\" {", "menuentry \"Hyprnux-x\" {"),
            main.replacen("menuentry \"Hyprnux\" {", "menuentry \"Hyprnux\"", 1),
            main.replacen("resume_offset=100", "resume_offset=SECRETVALUE", 1),
            format!("menuentry \"Windows\"\n{{\n    loader /x\n}}\n{main}"),
            format!("{main}menuentry \"Windows\"\n{{\n    loader /x\n}}\n"),
            main.replacen("}\n", "} menuentry \"Hyprnux2\" {\n", 1),
        ];
        for conf in refused {
            let bench = Bench::new(&conf);
            let before = fingerprint(&bench.conf());
            let kernel = fingerprint(&bench.kernel_file());
            let (result, said) = bench.sync_said("5\n");
            assert!(
                matches!(result, Err(ResumeOffsetError::Entries { .. })),
                "{conf}"
            );
            assert!(said.is_empty(), "{conf}");
            assert_eq!(fingerprint(&bench.conf()), before);
            assert_eq!(fingerprint(&bench.kernel_file()), kernel);
            assert_eq!(names_in(&bench.boot_dir()), ["refind.conf"]);
        }
    }

    #[test]
    fn a_brace_less_entry_of_the_user_before_ours_refuses_the_file_and_keeps_it_whole() {
        let conf_text = format!(
            "menuentry \"Windows\"\n{{\n    loader /EFI/Microsoft/Boot/bootmgfw.efi\n    options \"resume_offset=1\"\n}}\n{}",
            installer_conf("100", "100")
        );
        let bench = Bench::with_copy(&conf_text, &installer_conf("100", "100"));
        let before = fingerprint(&bench.conf());
        let copy = fingerprint(&bench.copy());
        let (result, said) = bench.sync_said("5\n");
        let error = result.unwrap_err();
        assert!(
            matches!(
                error,
                ResumeOffsetError::Entries {
                    source: EntryError::Ambiguous,
                    ..
                }
            ),
            "{error}"
        );
        assert!(said.is_empty());
        assert_eq!(fingerprint(&bench.conf()), before);
        assert_eq!(fingerprint(&bench.copy()), copy);
        assert_eq!(bench.kernel_offset(), "100\n");
        assert_eq!(names_in(&bench.boot_dir()), ["refind.conf"]);
        assert_eq!(names_in(&bench.copy_dir()), ["refind.conf"]);
        assert!(error.to_string().contains("refind.conf"), "{error}");
        assert!(!error.to_string().contains("Windows"), "{error}");
    }

    #[test]
    fn an_include_line_is_kept_and_the_file_it_names_is_never_opened_or_written() {
        let conf_text = format!(
            "include hyprnux-states.conf\ninclude conf.d\n{}",
            installer_conf("100", "100")
        );
        let expected = format!(
            "include hyprnux-states.conf\ninclude conf.d\n{}",
            installer_conf("5", "5")
        );
        // The files the lines name are not there: a run that opened one would
        // fail.
        let bench = Bench::new(&conf_text);
        bench.sync("5\n").unwrap();
        assert_eq!(fs::read_to_string(bench.conf()).unwrap(), expected);
        assert_eq!(
            names_in(&bench.boot_dir()),
            ["refind.conf", "refind.conf.hyprnux-prev"]
        );
        // They are there, and hold an entry of ours at the old offset: the file
        // stays as it is, and no copy of it is made.
        let bench = Bench::new(&conf_text);
        let included = bench.boot_dir().join("hyprnux-states.conf");
        fs::write(&included, installer_conf("100", "100")).unwrap();
        let folder = bench.boot_dir().join("conf.d");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("more.conf"), installer_conf("100", "100")).unwrap();
        let before = (
            fingerprint(&included),
            fingerprint(&folder.join("more.conf")),
            names_in(&folder),
        );
        let log = new_log();
        let mut disk = Recorder::new(None, &log);
        let (result, _) = bench.sync_logged(&mut disk, "5\n", &log);
        result.unwrap();
        assert_eq!(fs::read_to_string(bench.conf()).unwrap(), expected);
        let after = (
            fingerprint(&included),
            fingerprint(&folder.join("more.conf")),
            names_in(&folder),
        );
        assert_eq!(before, after);
        assert_eq!(
            names_in(&bench.boot_dir()),
            [
                "conf.d",
                "hyprnux-states.conf",
                "refind.conf",
                "refind.conf.hyprnux-prev"
            ]
        );
        for line in log.borrow().iter() {
            assert!(!line.contains("hyprnux-states"), "{line}");
            assert!(!line.contains("conf.d"), "{line}");
            assert!(!line.contains("more.conf"), "{line}");
        }
    }

    #[test]
    fn no_configuration_or_two_of_them_writes_nothing() {
        let bench = Bench::new(&installer_conf("100", "100"));
        let paths = &bench.tree.paths;
        let kernel = fingerprint(&bench.kernel_file());
        // None: the file is not there.
        fs::remove_file(&paths.refind_conf_whole_disk).unwrap();
        assert!(matches!(
            bench.sync("5\n"),
            Err(ResumeOffsetError::NoConfig)
        ));
        // Two: one on the boot partition, one on the shared ESP.
        let whole = installer_conf("100", "100");
        bench
            .tree
            .write_file(&paths.refind_conf_whole_disk, &whole, 0o644);
        bench
            .tree
            .write_file(&paths.refind_conf_shared_esp, &whole, 0o644);
        let before = (
            fingerprint(&paths.refind_conf_whole_disk),
            fingerprint(&paths.refind_conf_shared_esp),
        );
        assert!(matches!(
            bench.sync("5\n"),
            Err(ResumeOffsetError::AmbiguousConfig)
        ));
        let after = (
            fingerprint(&paths.refind_conf_whole_disk),
            fingerprint(&paths.refind_conf_shared_esp),
        );
        assert_eq!(before, after);
        assert_eq!(fingerprint(&bench.kernel_file()), kernel);
        assert_eq!(names_in(&bench.boot_dir()), ["refind.conf"]);
        assert_eq!(
            names_in(&bench.tree.root().join("efi/EFI/refind")),
            ["refind.conf"]
        );
    }

    #[test]
    fn a_machine_with_a_shared_esp_has_its_one_configuration_rewritten() {
        let bench = Bench::new("");
        let paths = &bench.tree.paths;
        fs::remove_file(&paths.refind_conf_whole_disk).unwrap();
        bench.tree.write_file(
            &paths.refind_conf_shared_esp,
            &installer_conf("100", "100"),
            0o644,
        );
        // The fallback path of a shared ESP is the machine's, never ours.
        let windows = installer_conf("9", "9");
        bench
            .tree
            .write_file(&paths.refind_conf_fallback, &windows, 0o644);
        let (result, said) = bench.sync_said("5\n");
        result.unwrap();
        let conf = paths.refind_conf_shared_esp.display().to_string();
        assert_eq!(said, [format!("writing {conf}"), format!("written {conf}")]);
        assert_eq!(
            fs::read_to_string(&paths.refind_conf_shared_esp).unwrap(),
            installer_conf("5", "5")
        );
        assert_eq!(
            fs::read_to_string(&paths.refind_conf_fallback).unwrap(),
            windows
        );
        assert_eq!(
            names_in(&bench.tree.root().join("efi/EFI/refind")),
            ["refind.conf", "refind.conf.hyprnux-prev"]
        );
        assert_eq!(bench.kernel_offset(), "100\n");
    }

    #[test]
    fn a_configuration_that_is_not_a_regular_file_is_refused() {
        let bench = Bench::new("");
        let paths = &bench.tree.paths;
        fs::remove_file(&paths.refind_conf_whole_disk).unwrap();
        let elsewhere = bench.tree.root().join("elsewhere.conf");
        fs::write(&elsewhere, installer_conf("100", "100")).unwrap();
        symlink(&elsewhere, &paths.refind_conf_whole_disk).unwrap();
        let result = bench.sync("5\n");
        assert!(matches!(
            result,
            Err(ResumeOffsetError::File(FileError::Unsafe {
                reason: UnsafeReason::NotRegularFile,
                ..
            }))
        ));
        assert_eq!(
            fs::read_to_string(&elsewhere).unwrap(),
            installer_conf("100", "100")
        );
        assert_eq!(bench.kernel_offset(), "100\n");
    }

    #[test]
    fn the_copy_at_the_fallback_path_is_brought_along_when_it_is_ours() {
        let bench = Bench::with_copy(&installer_conf("100", "100"), &installer_conf("100", "100"));
        let paths = &bench.tree.paths;
        let (result, said) = bench.sync_said("5\n");
        result.unwrap();
        assert_eq!(
            fs::read_to_string(&paths.refind_conf_whole_disk).unwrap(),
            installer_conf("5", "5")
        );
        assert_eq!(
            fs::read_to_string(&paths.refind_conf_fallback).unwrap(),
            installer_conf("5", "5")
        );
        let kept = bench
            .tree
            .root()
            .join("boot/EFI/BOOT/refind.conf.hyprnux-prev");
        assert_eq!(
            fs::read_to_string(kept).unwrap(),
            installer_conf("100", "100")
        );
        // One line before the first rename and one after the last, with both.
        let both = format!(
            "{}, {}",
            paths.refind_conf_whole_disk.display(),
            paths.refind_conf_fallback.display()
        );
        assert_eq!(said, [format!("writing {both}"), format!("written {both}")]);
        assert_eq!(bench.kernel_offset(), "100\n");
    }

    #[test]
    fn a_copy_that_is_current_is_left_and_a_copy_that_is_not_ours_is_left() {
        let theirs = "menuentry \"Other\" {\n    options \"resume_offset=1\"\n}\n";
        let bench = Bench::with_copy(&installer_conf("100", "100"), theirs);
        let paths = &bench.tree.paths;
        bench.sync("5\n").unwrap();
        assert_eq!(
            fs::read_to_string(&paths.refind_conf_fallback).unwrap(),
            theirs
        );
        assert_eq!(names_in(&bench.copy_dir()), ["refind.conf"]);
        assert_eq!(
            fs::read_to_string(&paths.refind_conf_whole_disk).unwrap(),
            installer_conf("5", "5")
        );
        // A current copy is not rewritten either, and is not named.
        let bench = Bench::with_copy(&installer_conf("100", "100"), &installer_conf("5", "5"));
        let before = fingerprint(&bench.copy());
        let (result, said) = bench.sync_said("5\n");
        result.unwrap();
        assert_eq!(fingerprint(&bench.copy()), before);
        assert_eq!(names_in(&bench.copy_dir()), ["refind.conf"]);
        let conf = bench.conf().display().to_string();
        assert_eq!(said, [format!("writing {conf}"), format!("written {conf}")]);
    }

    #[test]
    fn a_copy_that_is_refused_stops_the_run_before_any_file_is_written() {
        let broken = installer_conf("100", "100").replacen(
            "resume_offset=100",
            "resume_offset=100 resume_offset=100",
            1,
        );
        let bench = Bench::with_copy(&installer_conf("100", "100"), &broken);
        let paths = &bench.tree.paths;
        let before = fingerprint(&paths.refind_conf_whole_disk);
        let result = bench.sync("5\n");
        assert!(matches!(result, Err(ResumeOffsetError::Entries { .. })));
        assert_eq!(fingerprint(&paths.refind_conf_whole_disk), before);
        assert_eq!(
            fs::read_to_string(&paths.refind_conf_fallback).unwrap(),
            broken
        );
        assert_eq!(names_in(&bench.boot_dir()), ["refind.conf"]);
        assert_eq!(bench.kernel_offset(), "100\n");
    }

    #[test]
    fn a_machine_that_was_not_started_to_resume_or_has_no_active_file_does_nothing() {
        let cmdlines = [
            "BOOT_IMAGE=/vmlinuz-linux rw quiet\n",
            "rw noresume resume_offset=100\n",
            "rw resume= resume_offset=100\n",
            "",
        ];
        for cmdline in cmdlines {
            let bench = Bench::new(&installer_conf("100", "100"));
            bench
                .tree
                .write_file(&bench.tree.paths.cmdline, cmdline, 0o644);
            assert_inert(&bench, Reason::NotResuming, None, cmdline);
        }
        let swaps = [
            "Filename Type Size Used Priority\n",
            "Filename Type Size Used Priority\n/dev/zram0 partition 8388604 0 100\n",
            "",
        ];
        for list in swaps {
            let bench = Bench::new(&installer_conf("100", "100"));
            bench.tree.write_file(&bench.tree.paths.swaps, list, 0o644);
            assert_inert(&bench, Reason::FileNotInUse, Some(NOT_IN_USE_LINE), list);
        }
    }

    #[test]
    fn a_file_that_is_not_an_active_swap_area_says_its_one_line_and_is_no_failure() {
        // A name that only starts like the file's is not the file.
        let bench = Bench::new(&installer_conf("100", "100"));
        let near_miss = format!(
            "Filename Type Size Used Priority\n{}.old file 4194300 0 -2\n",
            bench.tree.paths.swap_file.display()
        );
        let swaps = [
            "Filename Type Size Used Priority\n",
            "Filename Type Size Used Priority\n/dev/zram0 partition 8388604 0 100\n",
            "",
            near_miss.as_str(),
        ];
        let before = fingerprint(&bench.conf());
        for list in swaps {
            bench.tree.write_file(&bench.tree.paths.swaps, list, 0o644);
            assert_eq!(
                command_on(&bench, true, "5\n"),
                (0, vec![NOT_IN_USE_LINE.to_owned()], 0),
                "{list:?}"
            );
        }
        assert_eq!(fingerprint(&bench.conf()), before);
        assert_eq!(bench.kernel_offset(), "100\n");
    }

    /// Runs the engine on a bench that must do nothing: no program is run, no
    /// line is said, no file is written, and the answer is `Inert(reason)`,
    /// which has `line` for the journal.
    fn assert_inert(bench: &Bench, reason: Reason, line: Option<&str>, what: &str) {
        let conf = fingerprint(&bench.conf());
        let kernel = fingerprint(&bench.kernel_file());
        let names = names_in(&bench.boot_dir());
        let log = new_log();
        let (result, calls) = bench.sync_logged(&mut Mounted, "5\n", &log);
        let outcome = result.unwrap_or_else(|error| panic!("{what:?}: {error}"));
        assert_eq!(outcome, Outcome::Inert(reason), "{what:?}");
        assert_eq!(outcome.journal_line().as_deref(), line, "{what:?}");
        assert!(calls.is_empty(), "{what:?}");
        assert!(said(&log).is_empty(), "{what:?}");
        assert_eq!(fingerprint(&bench.conf()), conf, "{what:?}");
        assert_eq!(fingerprint(&bench.kernel_file()), kernel, "{what:?}");
        assert_eq!(names_in(&bench.boot_dir()), names, "{what:?}");
    }

    #[test]
    fn a_kernel_command_line_that_cannot_be_read_is_an_error_and_not_a_machine_that_does_not_resume(
    ) {
        let bench = Bench::new(&installer_conf("100", "100"));
        fs::remove_file(&bench.tree.paths.cmdline).unwrap();
        assert!(matches!(bench.sync("5\n"), Err(ResumeOffsetError::File(_))));
    }

    #[test]
    fn a_kernel_that_resumes_from_another_device_than_the_file_leaves_everything_alone() {
        // The kernel resumes from the device of the root; the file is on another.
        let bench = Bench::new(&installer_conf("100", "100"));
        bench.tree.write_file(
            &bench.tree.paths.resume_device,
            &format!("{}\n", ROOT_DEVICE.1),
            0o644,
        );
        assert_inert(
            &bench,
            Reason::OtherDevice,
            Some(OTHER_DEVICE_LINE),
            "other device",
        );
        // The same device by its numbers, in the usual spelling, goes on.
        for held in [
            format!("{}\n", SWAP_DEVICE.1),
            SWAP_DEVICE.1.to_owned(),
            format!(" {} \n", SWAP_DEVICE.1),
        ] {
            let bench = Bench::new(&installer_conf("100", "100"));
            bench
                .tree
                .write_file(&bench.tree.paths.resume_device, &held, 0o644);
            assert!(
                matches!(bench.sync("5\n"), Ok(Outcome::Rewritten { .. })),
                "{held:?}"
            );
        }
        // Every other pair of numbers is another device.
        for held in ["259:0\n", "1:4\n", "2:3\n", "3:1\n", "1:30\n"] {
            let bench = Bench::new(&installer_conf("100", "100"));
            bench
                .tree
                .write_file(&bench.tree.paths.resume_device, held, 0o644);
            assert_inert(&bench, Reason::OtherDevice, Some(OTHER_DEVICE_LINE), held);
        }
    }

    #[test]
    fn a_kernel_with_no_resume_device_does_nothing() {
        for held in ["0:0\n", "0:0", " 0:0 \n"] {
            let bench = Bench::new(&installer_conf("100", "100"));
            bench
                .tree
                .write_file(&bench.tree.paths.resume_device, held, 0o644);
            assert_inert(&bench, Reason::NoResumeDevice, Some(NO_DEVICE_LINE), held);
            // Current entries make no difference.
            let current = Bench::new(&installer_conf("5", "5"));
            current
                .tree
                .write_file(&current.tree.paths.resume_device, held, 0o644);
            assert_inert(&current, Reason::NoResumeDevice, Some(NO_DEVICE_LINE), held);
        }
    }

    #[test]
    fn a_device_that_cannot_be_read_is_a_machine_that_is_left_alone_with_a_line() {
        // The kernel's resume device.
        for held in ["", "abc\n", "1:\n", ":3\n", "1:2:3\n", "-1:3\n"] {
            let bench = Bench::new(&installer_conf("100", "100"));
            bench
                .tree
                .write_file(&bench.tree.paths.resume_device, held, 0o644);
            assert_inert(&bench, Reason::Unknown, Some(UNKNOWN_LINE), held);
        }
        let bench = Bench::new(&installer_conf("100", "100"));
        fs::remove_file(&bench.tree.paths.resume_device).unwrap();
        assert_inert(
            &bench,
            Reason::Unknown,
            Some(UNKNOWN_LINE),
            "no resume file",
        );
        // The device that holds the file.
        let tree_root = |bench: &Bench| bench.tree.root().to_path_buf();
        let bench = Bench::new(&installer_conf("100", "100"));
        fs::remove_file(&bench.tree.paths.mountinfo).unwrap();
        assert_inert(&bench, Reason::Unknown, Some(UNKNOWN_LINE), "no mountinfo");
        let bench = Bench::new(&installer_conf("100", "100"));
        bench
            .tree
            .write_file(&bench.tree.paths.mountinfo, "", 0o644);
        assert_inert(&bench, Reason::Unknown, Some(UNKNOWN_LINE), "no mount");
        // A source that is no path, one that does not exist, one that is a
        // plain file.
        let bench = Bench::new(&installer_conf("100", "100"));
        let plain = bench.tree.paths.login_defs.display().to_string();
        bench
            .tree
            .write_file(&bench.tree.paths.login_defs, "x", 0o644);
        for source in [
            "tmpfs",
            "UUID=1234",
            "/dev/hyprnux-no-such-device",
            "/dev/null/not-a-dir",
            plain.as_str(),
        ] {
            let text = mounts(&tree_root(&bench), ROOT_DEVICE.0, source);
            bench
                .tree
                .write_file(&bench.tree.paths.mountinfo, &text, 0o644);
            assert_inert(&bench, Reason::Unknown, Some(UNKNOWN_LINE), source);
        }
    }

    #[test]
    fn the_device_of_the_file_is_the_one_of_the_longest_mount_that_leads_to_it() {
        let bench = Bench::new(&installer_conf("100", "100"));
        let root = bench.tree.root().to_path_buf();
        let paths = &bench.tree.paths;
        // The lines in the other order.
        let text = mounts(&root, ROOT_DEVICE.0, SWAP_DEVICE.0);
        let reversed: Vec<&str> = text.lines().rev().collect();
        bench.tree.write_file(
            &paths.mountinfo,
            &format!("{}\n", reversed.join("\n")),
            0o644,
        );
        assert!(matches!(bench.sync("5\n"), Ok(Outcome::Rewritten { .. })));
        // Only the root is mounted: the file is on its device.
        let bench = Bench::new(&installer_conf("100", "100"));
        let only_root = format!(
            "21 1 0:25 / {} rw - btrfs {} rw\n",
            bench.tree.root().display(),
            ROOT_DEVICE.0
        );
        bench
            .tree
            .write_file(&bench.tree.paths.mountinfo, &only_root, 0o644);
        assert_inert(
            &bench,
            Reason::OtherDevice,
            Some(OTHER_DEVICE_LINE),
            "swap device",
        );
        bench.tree.write_file(
            &bench.tree.paths.resume_device,
            &format!("{}\n", ROOT_DEVICE.1),
            0o644,
        );
        assert!(matches!(bench.sync("5\n"), Ok(Outcome::Rewritten { .. })));
        // The mount of the file is not the root's when `/swap` is mounted: the
        // kernel resuming from the root is resuming from elsewhere.
        let bench = Bench::new(&installer_conf("100", "100"));
        bench.tree.write_file(
            &bench.tree.paths.resume_device,
            &format!("{}\n", ROOT_DEVICE.1),
            0o644,
        );
        assert_inert(
            &bench,
            Reason::OtherDevice,
            Some(OTHER_DEVICE_LINE),
            "root device",
        );
    }

    #[test]
    fn the_outcomes_have_the_lines_the_journal_is_to_read() {
        // The line says what the machine does next: it never says the kernel
        // was told, and it names no entry and no path.
        for (number, text) in [(4_194_560, "4194560"), (7, "7")] {
            assert_eq!(
                Outcome::Rewritten {
                    offset: offset(number)
                }
                .journal_line()
                .unwrap(),
                format!("rewritten: the boot entries carry the resume offset {text} of the hibernation file; hibernation comes back after the next boot through a Hyprnux entry")
            );
        }
        assert_eq!(Outcome::Current.journal_line(), None);
        assert_eq!(Outcome::Inert(Reason::NotResuming).journal_line(), None);
        assert_eq!(
            Outcome::Inert(Reason::FileNotInUse)
                .journal_line()
                .as_deref(),
            Some(NOT_IN_USE_LINE)
        );
        assert_eq!(
            Outcome::Inert(Reason::OtherDevice)
                .journal_line()
                .as_deref(),
            Some(OTHER_DEVICE_LINE)
        );
        assert_eq!(
            Outcome::Inert(Reason::NoResumeDevice)
                .journal_line()
                .as_deref(),
            Some(NO_DEVICE_LINE)
        );
        assert_eq!(
            Outcome::Inert(Reason::Unknown).journal_line().as_deref(),
            Some(UNKNOWN_LINE)
        );
    }

    /// Runs the real steps and records them in `log`; the step `fail_at`
    /// (counted from zero over the steps of the disk only) does not run and
    /// fails instead. Every path a step that ran opened for writing, renamed
    /// or removed is kept in `touched`, whole, in the order of the steps.
    struct Recorder {
        log: Log,
        done: usize,
        fail_at: Option<usize>,
        touched: Vec<PathBuf>,
    }

    impl Recorder {
        fn new(fail_at: Option<usize>, log: &Log) -> Recorder {
            Recorder {
                log: Rc::clone(log),
                done: 0,
                fail_at,
                touched: Vec::new(),
            }
        }

        /// The paths the run touched, sorted, each once.
        fn touched(&self) -> Vec<PathBuf> {
            let mut paths = self.touched.clone();
            paths.sort();
            paths.dedup();
            paths
        }

        fn step(&mut self, what: &str, path: &Path) -> Result<(), FileError> {
            let index = self.done;
            self.done += 1;
            self.log
                .borrow_mut()
                .push(format!("{what} {}", label(path)));
            if self.fail_at == Some(index) {
                return Err(io_error(path, io::Error::other("injected")));
            }
            Ok(())
        }
    }

    /// The last two parts of `path`.
    fn label(path: &Path) -> String {
        let name = path.file_name().unwrap().to_str().unwrap();
        let parent = path
            .parent()
            .and_then(Path::file_name)
            .and_then(|parent| parent.to_str())
            .unwrap_or("");
        format!("{parent}/{name}")
    }

    impl ConfDisk for Recorder {
        fn write_file(&mut self, path: &Path, bytes: &[u8], mode: u32) -> Result<(), FileError> {
            self.step("write", path)?;
            self.touched.push(path.to_path_buf());
            Mounted.write_file(path, bytes, mode)
        }

        fn flush_file(&mut self, path: &Path) -> Result<(), FileError> {
            self.step("flush", path)?;
            Mounted.flush_file(path)
        }

        fn rename(&mut self, from: &Path, to: &Path) -> Result<(), FileError> {
            self.step(&format!("rename {} over", label(from)), to)?;
            self.touched.push(from.to_path_buf());
            self.touched.push(to.to_path_buf());
            Mounted.rename(from, to)
        }

        fn flush_dir(&mut self, path: &Path) -> Result<(), FileError> {
            self.step("flush dir", path)?;
            Mounted.flush_dir(path)
        }

        fn remove(&mut self, path: &Path) -> Result<(), FileError> {
            self.step("remove", path)?;
            self.touched.push(path.to_path_buf());
            Mounted.remove(path)
        }
    }

    #[test]
    fn the_file_is_replaced_in_the_order_that_a_cut_cannot_break() {
        let bench = Bench::new(&installer_conf("100", "100"));
        let log = new_log();
        let mut disk = Recorder::new(None, &log);
        let (result, _) = bench.sync_logged(&mut disk, "5\n", &log);
        result.unwrap();
        let conf = bench.conf().display().to_string();
        assert_eq!(
            *log.borrow(),
            [
                "write refind/refind.conf.hyprnux-prev".to_owned(),
                "flush refind/refind.conf.hyprnux-prev".to_owned(),
                "write refind/refind.conf.hyprnux-new".to_owned(),
                "flush refind/refind.conf.hyprnux-new".to_owned(),
                format!("say writing {conf}"),
                "rename refind/refind.conf.hyprnux-new over refind/refind.conf".to_owned(),
                "flush refind/refind.conf".to_owned(),
                "flush dir EFI/refind".to_owned(),
                format!("say written {conf}"),
            ]
        );
    }

    #[test]
    fn every_file_is_staged_before_any_is_renamed() {
        let bench = Bench::with_copy(&installer_conf("100", "100"), &installer_conf("100", "100"));
        let log = new_log();
        let mut disk = Recorder::new(None, &log);
        let (result, _) = bench.sync_logged(&mut disk, "5\n", &log);
        result.unwrap();
        let both = format!("{}, {}", bench.conf().display(), bench.copy().display());
        assert_eq!(
            *log.borrow(),
            [
                "write refind/refind.conf.hyprnux-prev".to_owned(),
                "flush refind/refind.conf.hyprnux-prev".to_owned(),
                "write refind/refind.conf.hyprnux-new".to_owned(),
                "flush refind/refind.conf.hyprnux-new".to_owned(),
                "write BOOT/refind.conf.hyprnux-prev".to_owned(),
                "flush BOOT/refind.conf.hyprnux-prev".to_owned(),
                "write BOOT/refind.conf.hyprnux-new".to_owned(),
                "flush BOOT/refind.conf.hyprnux-new".to_owned(),
                format!("say writing {both}"),
                "rename refind/refind.conf.hyprnux-new over refind/refind.conf".to_owned(),
                "flush refind/refind.conf".to_owned(),
                "flush dir EFI/refind".to_owned(),
                "rename BOOT/refind.conf.hyprnux-new over BOOT/refind.conf".to_owned(),
                "flush BOOT/refind.conf".to_owned(),
                "flush dir EFI/BOOT".to_owned(),
                format!("say written {both}"),
            ]
        );
    }

    /// The configuration files `confs` and the two siblings of each, sorted:
    /// the only paths a run may open for writing.
    fn with_siblings(confs: &[PathBuf]) -> Vec<PathBuf> {
        let mut all = Vec::new();
        for conf in confs {
            for suffix in ["", ".hyprnux-prev", ".hyprnux-new"] {
                all.push(PathBuf::from(format!("{}{suffix}", conf.display())));
            }
        }
        all.sort();
        all
    }

    /// Runs the engine on `bench` through a recording disk, with a `btrfs` that
    /// prints `stdout`, and checks what the run did to the disk: it opened for
    /// writing exactly the paths in `expected`, and nothing but the boot
    /// configurations and their siblings differs afterwards, the file of the
    /// kernel included. Returns the answer.
    fn assert_writes_only(
        bench: &Bench,
        stdout: &str,
        expected: &[PathBuf],
        what: &str,
    ) -> Result<Outcome, ResumeOffsetError> {
        let kernel = fingerprint(&bench.kernel_file());
        let others = bench.others();
        let log = new_log();
        let mut disk = Recorder::new(None, &log);
        let (result, _) = bench.sync_logged(&mut disk, stdout, &log);
        assert_eq!(disk.touched(), expected, "{what}");
        for path in disk.touched() {
            assert!(!path.starts_with("/sys"), "{what}: {path:?}");
            assert!(
                !path.starts_with(bench.tree.root().join("sys")),
                "{what}: {path:?}"
            );
        }
        assert_eq!(fingerprint(&bench.kernel_file()), kernel, "{what}");
        assert_eq!(bench.others(), others, "{what}");
        result
    }

    #[test]
    fn every_outcome_opens_for_writing_the_configuration_files_and_their_siblings_only() {
        let conf_text = installer_conf("100", "100");
        // A rewrite of the one file.
        let bench = Bench::new(&conf_text);
        let written = with_siblings(&[bench.conf()]);
        let outcome = assert_writes_only(&bench, "5\n", &written, "one file").unwrap();
        assert_eq!(outcome, Outcome::Rewritten { offset: offset(5) });
        // Of two files, whatever order the paths are in.
        let bench = Bench::with_copy(&conf_text, &conf_text);
        let written = with_siblings(&[bench.conf(), bench.copy()]);
        let outcome = assert_writes_only(&bench, "5\n", &written, "two files").unwrap();
        assert_eq!(outcome, Outcome::Rewritten { offset: offset(5) });
        // Of the copy alone.
        let bench = Bench::with_copy(&installer_conf("5", "5"), &conf_text);
        let written = with_siblings(&[bench.copy()]);
        let outcome = assert_writes_only(&bench, "5\n", &written, "the copy").unwrap();
        assert_eq!(outcome, Outcome::Rewritten { offset: offset(5) });
        // Of the file of a shared ESP.
        let bench = Bench::new("");
        let paths = &bench.tree.paths;
        fs::remove_file(&paths.refind_conf_whole_disk).unwrap();
        bench
            .tree
            .write_file(&paths.refind_conf_shared_esp, &conf_text, 0o644);
        let written = with_siblings(std::slice::from_ref(&paths.refind_conf_shared_esp));
        let outcome = assert_writes_only(&bench, "5\n", &written, "shared ESP").unwrap();
        assert_eq!(outcome, Outcome::Rewritten { offset: offset(5) });
        // Of a file with the entries of a user, an entry that is left, and
        // lines that name other files.
        let text = format!(
            "include hyprnux-states.conf\n{}{}",
            installer_conf("100", "100").replacen(" resume_offset=100", "", 1),
            users_entries()
        );
        let bench = Bench::new(&text);
        fs::write(
            bench.boot_dir().join("hyprnux-states.conf"),
            installer_conf("100", "100"),
        )
        .unwrap();
        let written = with_siblings(&[bench.conf()]);
        let outcome = assert_writes_only(&bench, "5\n", &written, "entries around").unwrap();
        assert_eq!(outcome, Outcome::Rewritten { offset: offset(5) });
        // Whatever the kernel holds, even the number the entries held.
        for held in ["100\n", "5\n", "300\n", ""] {
            let bench = Bench::new(&conf_text);
            bench.set_kernel(held);
            let written = with_siblings(&[bench.conf()]);
            assert_writes_only(&bench, "5\n", &written, held).unwrap();
            assert_eq!(bench.kernel_offset(), held);
        }
        // Nothing to write: nothing is opened, whatever is the answer.
        let bench = Bench::new(&installer_conf("5", "5"));
        let outcome = assert_writes_only(&bench, "5\n", &[], "current").unwrap();
        assert_eq!(outcome, Outcome::Current);
        let bench = Bench::new(&conf_text);
        bench
            .tree
            .write_file(&bench.tree.paths.cmdline, "rw quiet\n", 0o644);
        let outcome = assert_writes_only(&bench, "5\n", &[], "not resuming").unwrap();
        assert_eq!(outcome, Outcome::Inert(Reason::NotResuming));
        let bench = Bench::new(&conf_text);
        bench.tree.write_file(
            &bench.tree.paths.resume_device,
            &format!("{}\n", ROOT_DEVICE.1),
            0o644,
        );
        let outcome = assert_writes_only(&bench, "5\n", &[], "other device").unwrap();
        assert_eq!(outcome, Outcome::Inert(Reason::OtherDevice));
        let bench = Bench::new(&conf_text);
        let result = assert_writes_only(&bench, "abc\n", &[], "bad offset");
        assert!(matches!(result, Err(ResumeOffsetError::BadOffset)));
        let broken = conf_text.replacen(
            "resume_offset=100",
            "resume_offset=100 resume_offset=100",
            1,
        );
        let bench = Bench::new(&broken);
        let result = assert_writes_only(&bench, "5\n", &[], "refused file");
        assert!(matches!(result, Err(ResumeOffsetError::Entries { .. })));
        let bench = Bench::new(&conf_text);
        fs::remove_file(bench.conf()).unwrap();
        let result = assert_writes_only(&bench, "5\n", &[], "no file");
        assert!(matches!(result, Err(ResumeOffsetError::NoConfig)));
        let bench = Bench::new(&conf_text);
        bench
            .tree
            .write_file(&bench.tree.paths.refind_conf_shared_esp, &conf_text, 0o644);
        let result = assert_writes_only(&bench, "5\n", &[], "two files");
        assert!(matches!(result, Err(ResumeOffsetError::AmbiguousConfig)));
    }

    #[test]
    fn a_step_that_fails_has_opened_for_writing_nothing_but_the_configuration_files_and_their_siblings(
    ) {
        for fail_at in 0..14 {
            let bench =
                Bench::with_copy(&installer_conf("100", "100"), &installer_conf("100", "100"));
            let allowed = with_siblings(&[bench.conf(), bench.copy()]);
            let others = bench.others();
            let log = new_log();
            let mut disk = Recorder::new(Some(fail_at), &log);
            let (result, _) = bench.sync_logged(&mut disk, "5\n", &log);
            assert!(result.is_err(), "step {fail_at}");
            let touched = disk.touched();
            assert!(!touched.is_empty() || fail_at == 0, "step {fail_at}");
            for path in &touched {
                assert!(allowed.contains(path), "step {fail_at}: {path:?}");
            }
            assert_eq!(bench.others(), others, "step {fail_at}");
            assert_eq!(bench.kernel_offset(), "100\n", "step {fail_at}");
        }
    }

    /// A user's copy of the main entry of the installer, under another title:
    /// what somebody makes to keep the entry beside a theme, or to boot a
    /// second kernel. Its options carry `offset`.
    fn copy_of_the_installers_entry(title: &str, offset: &str) -> String {
        format!(
            "\nmenuentry \"{title}\" {{\n\
             \x20   volume   \"EFI\"\n\
             \x20   loader   /vmlinuz-linux\n\
             \x20   initrd   /initramfs-linux.img\n\
             \x20   options  \"quiet splash rw {ROOT_ARGS} resume_offset={offset} rd.udev.log_priority=3 loglevel=3\"\n\
             }}\n"
        )
    }

    #[test]
    fn a_copy_of_the_installers_entry_that_holds_the_stale_offset_is_left_alone_and_the_kernel_is_not_told(
    ) {
        // The kernel holds 100, the number of the entries of the installer, the
        // user's copies and the leftovers: a machine that started from any of
        // them is told nothing, and the copies are not rewritten, so that
        // nothing makes a number of the engine's of an entry that is not.
        let main_text = format!(
            "include hyprnux-states.conf\n{}{}{}",
            installer_conf("100", "100"),
            copy_of_the_installers_entry("Hyprnux (my copy)", "100"),
            copy_of_the_installers_entry("Arch copy", "100"),
        );
        // A copy of the file at the fallback path that has no entry of ours.
        let fallback_text = format!(
            "# a copy\n{}",
            copy_of_the_installers_entry("Arch backup", "100")
        );
        let bench = Bench::with_copy(&main_text, &fallback_text);
        let included = bench.boot_dir().join("hyprnux-states.conf");
        fs::write(&included, installer_conf("100", "100")).unwrap();
        // A folder of rEFInd that the engine does not look at.
        let leftover = bench.tree.root().join("boot/EFI/refind-old");
        fs::create_dir(&leftover).unwrap();
        fs::write(leftover.join("refind.conf"), installer_conf("100", "100")).unwrap();
        let copy = fingerprint(&bench.copy());
        let included_before = fingerprint(&included);
        let leftover_before = fingerprint(&leftover.join("refind.conf"));
        let kernel = fingerprint(&bench.kernel_file());
        let others = bench.others();
        let log = new_log();
        let mut disk = Recorder::new(None, &log);
        let (result, _) = bench.sync_logged(&mut disk, "5\n", &log);
        let outcome = result.unwrap();
        assert_eq!(outcome, Outcome::Rewritten { offset: offset(5) });
        assert_eq!(
            outcome.journal_line().unwrap(),
            "rewritten: the boot entries carry the resume offset 5 of the hibernation file; hibernation comes back after the next boot through a Hyprnux entry"
        );
        // The two entries of the installer are rewritten; the copies of the
        // user, in the same file, keep their number to the byte.
        let expected = format!(
            "include hyprnux-states.conf\n{}{}{}",
            installer_conf("5", "5"),
            copy_of_the_installers_entry("Hyprnux (my copy)", "100"),
            copy_of_the_installers_entry("Arch copy", "100"),
        );
        assert_eq!(fs::read_to_string(bench.conf()).unwrap(), expected);
        // The other files are the user's, and as they were.
        assert_eq!(fingerprint(&bench.copy()), copy);
        assert_eq!(fingerprint(&included), included_before);
        assert_eq!(fingerprint(&leftover.join("refind.conf")), leftover_before);
        // The run opened for writing the file and its siblings, nothing else.
        assert_eq!(disk.touched(), with_siblings(&[bench.conf()]));
        // The kernel keeps what it holds: nothing was written to it.
        assert_eq!(bench.kernel_offset(), "100\n");
        assert_eq!(fingerprint(&bench.kernel_file()), kernel);
        assert_eq!(bench.others(), others);
        let conf = bench.conf().display().to_string();
        assert_eq!(
            said(&log),
            [format!("writing {conf}"), format!("written {conf}")]
        );
        assert_eq!(
            names_in(&bench.boot_dir()),
            [
                "hyprnux-states.conf",
                "refind.conf",
                "refind.conf.hyprnux-prev"
            ]
        );
        assert_eq!(names_in(&bench.copy_dir()), ["refind.conf"]);
    }

    #[test]
    fn a_step_that_fails_leaves_the_file_as_it_was_or_whole_and_the_kernel_file_alone() {
        let rename_at = 4;
        for fail_at in 0..7 {
            let bench = Bench::new(&installer_conf("100", "100"));
            let before = fs::read(bench.conf()).unwrap();
            let kernel = fingerprint(&bench.kernel_file());
            let log = new_log();
            let mut disk = Recorder::new(Some(fail_at), &log);
            let (result, _) = bench.sync_logged(&mut disk, "5\n", &log);
            assert!(
                matches!(result, Err(ResumeOffsetError::File(_))),
                "step {fail_at}"
            );
            let now = fs::read(bench.conf()).unwrap();
            if fail_at <= rename_at {
                assert_eq!(now, before, "step {fail_at}");
            } else {
                // Renamed: the new file is whole, and the old one is kept.
                assert_eq!(now, installer_conf("5", "5").into_bytes(), "step {fail_at}");
            }
            // A failure while staging leaves no half of the new file behind.
            if fail_at < rename_at {
                assert!(
                    !names_in(&bench.boot_dir()).contains(&"refind.conf.hyprnux-new".to_owned()),
                    "step {fail_at}"
                );
            }
            assert_eq!(fingerprint(&bench.kernel_file()), kernel, "step {fail_at}");
            let lines = said(&log);
            assert_eq!(lines.len(), usize::from(fail_at >= rename_at), "{lines:?}");
            assert!(
                lines.iter().all(|line| line.starts_with("writing ")),
                "{lines:?}"
            );
        }
    }

    #[test]
    fn a_step_that_fails_among_two_files_leaves_each_whole_and_none_half_staged() {
        // Fourteen steps: the staging of both files (eight), the rename of the
        // first with its two flushes, then the second.
        for fail_at in 0..14 {
            let bench =
                Bench::with_copy(&installer_conf("100", "100"), &installer_conf("100", "100"));
            let old = installer_conf("100", "100").into_bytes();
            let new = installer_conf("5", "5").into_bytes();
            let kernel = fingerprint(&bench.kernel_file());
            let log = new_log();
            let mut disk = Recorder::new(Some(fail_at), &log);
            let (result, _) = bench.sync_logged(&mut disk, "5\n", &log);
            assert!(
                matches!(result, Err(ResumeOffsetError::File(_))),
                "step {fail_at}"
            );
            // The first file is renamed by step 8, the second by step 11.
            let (main_new, copy_new) = match fail_at {
                0..=8 => (false, false),
                9..=11 => (true, false),
                _ => (true, true),
            };
            let expected = |renamed: bool| if renamed { &new } else { &old };
            assert_eq!(
                &fs::read(bench.conf()).unwrap(),
                expected(main_new),
                "step {fail_at}"
            );
            assert_eq!(
                &fs::read(bench.copy()).unwrap(),
                expected(copy_new),
                "step {fail_at}"
            );
            // While staging, nothing of the new files is left.
            if fail_at < 8 {
                for dir in [bench.boot_dir(), bench.copy_dir()] {
                    let names = names_in(&dir);
                    assert!(
                        names.iter().all(|name| !name.ends_with(".hyprnux-new")),
                        "step {fail_at}: {names:?}"
                    );
                }
            }
            assert_eq!(fingerprint(&bench.kernel_file()), kernel, "step {fail_at}");
            // The line before the renames is said when they were reached, and
            // the one after them never.
            let both = format!("{}, {}", bench.conf().display(), bench.copy().display());
            let lines = said(&log);
            if fail_at < 8 {
                assert!(lines.is_empty(), "step {fail_at}: {lines:?}");
            } else {
                assert_eq!(lines, [format!("writing {both}")], "step {fail_at}");
            }
        }
    }

    #[test]
    fn a_failure_of_the_disk_leaves_the_original_and_the_kernel_untouched() {
        // The names the replacement uses are taken by directories.
        for blocked in ["refind.conf.hyprnux-new", "refind.conf.hyprnux-prev"] {
            let bench = Bench::new(&installer_conf("100", "100"));
            fs::create_dir(bench.boot_dir().join(blocked)).unwrap();
            let before = fingerprint(&bench.conf());
            let kernel = fingerprint(&bench.kernel_file());
            let result = bench.sync("5\n");
            assert!(
                matches!(result, Err(ResumeOffsetError::File(_))),
                "{blocked}"
            );
            assert_eq!(fingerprint(&bench.conf()), before, "{blocked}");
            assert_eq!(fingerprint(&bench.kernel_file()), kernel, "{blocked}");
            // What the run made is the previous copy at most, and the blocking
            // directory is still there.
            let expected: &[&str] = if blocked.ends_with("-new") {
                &[
                    "refind.conf",
                    "refind.conf.hyprnux-new",
                    "refind.conf.hyprnux-prev",
                ]
            } else {
                &["refind.conf", "refind.conf.hyprnux-prev"]
            };
            assert_eq!(names_in(&bench.boot_dir()), expected, "{blocked}");
            assert!(
                bench.boot_dir().join(blocked).is_dir(),
                "{blocked} is still a directory"
            );
        }
    }

    #[test]
    fn a_failure_on_the_copy_leaves_both_files_and_the_kernel_as_they_were() {
        let bench = Bench::with_copy(&installer_conf("100", "100"), &installer_conf("100", "100"));
        let blocked = bench.copy_dir().join("refind.conf.hyprnux-new");
        fs::create_dir(&blocked).unwrap();
        let main = fingerprint(&bench.conf());
        let copy = fingerprint(&bench.copy());
        let kernel = fingerprint(&bench.kernel_file());
        let (result, said) = bench.sync_said("5\n");
        let error = result.unwrap_err();
        assert!(
            error.to_string().contains("refind.conf.hyprnux-new"),
            "{error}"
        );
        // The main file was staged, and the failure took its new file away.
        assert_eq!(fingerprint(&bench.conf()), main);
        assert_eq!(fingerprint(&bench.copy()), copy);
        assert_eq!(
            names_in(&bench.boot_dir()),
            ["refind.conf", "refind.conf.hyprnux-prev"]
        );
        assert_eq!(
            fs::read(bench.boot_dir().join("refind.conf.hyprnux-prev")).unwrap(),
            installer_conf("100", "100").into_bytes()
        );
        assert!(blocked.is_dir());
        assert_eq!(fingerprint(&bench.kernel_file()), kernel);
        assert!(said.is_empty(), "{said:?}");
    }

    #[test]
    fn a_machine_without_the_file_of_the_kernel_is_rewritten_all_the_same() {
        // The engine does not look at the file of the kernel and does not make
        // it: a run on a machine that has none ends as it does anywhere else.
        let bench = Bench::new(&installer_conf("100", "100"));
        fs::remove_file(bench.kernel_file()).unwrap();
        let (result, said) = bench.sync_said("5\n");
        assert_eq!(result.unwrap(), Outcome::Rewritten { offset: offset(5) });
        assert_eq!(
            fs::read(bench.conf()).unwrap(),
            installer_conf("5", "5").into_bytes()
        );
        // The renames were done and said.
        let conf = bench.conf().display().to_string();
        assert_eq!(said, [format!("writing {conf}"), format!("written {conf}")]);
        // The file of the kernel is never made.
        assert!(!bench.kernel_file().exists());
    }

    #[test]
    fn the_errors_name_no_line_of_a_file_and_no_output_of_a_program() {
        let bench = Bench::new(&installer_conf("100", "100"));
        let result = bench.sync("not-a-number-at-all\n");
        let text = result.unwrap_err().to_string();
        assert!(!text.contains("not-a-number"), "{text}");
        let broken = installer_conf("100", "100").replacen(
            "resume_offset=100",
            "resume_offset=SECRETVALUE",
            1,
        );
        let bench = Bench::new(&broken);
        let text = bench.sync("5\n").unwrap_err().to_string();
        assert!(!text.contains("SECRETVALUE"), "{text}");
        assert!(text.contains("Hyprnux"), "{text}");
    }

    /// Runs the command on `bench` as root or not, with a `btrfs` that prints
    /// `stdout`, and returns the exit code and the lines said.
    fn command_on(bench: &Bench, is_root: bool, stdout: &str) -> (u8, Vec<String>, usize) {
        let stdout = stdout.to_owned();
        let runner = FakeRunner::new(move |_| exit(0, &stdout));
        let env = bench.tree.env(&runner);
        let said = RefCell::new(Vec::new());
        let code = run_command(&env, is_root, &|line: &str| {
            said.borrow_mut().push(line.to_owned());
        });
        (code, said.into_inner(), runner.calls().len())
    }

    #[test]
    fn the_command_refuses_a_user_that_is_not_root_before_looking_at_anything() {
        // A tree with no file at all: a run that looked at one would say so.
        let tree = Tree::new();
        let runner = FakeRunner::new(|_| exit(0, "5\n"));
        let env = tree.env(&runner);
        let said = RefCell::new(Vec::new());
        let code = run_command(&env, false, &|line: &str| {
            said.borrow_mut().push(line.to_owned())
        });
        assert_eq!(code, COMMAND_FAILED);
        assert_eq!(
            *said.borrow(),
            ["failed: the resume offset update must run as root"]
        );
        assert!(runner.calls().is_empty());
        // On a machine that has something to do, nothing is done either.
        let bench = Bench::new(&installer_conf("100", "100"));
        let before = fingerprint(&bench.conf());
        let (code, said, calls) = command_on(&bench, false, "5\n");
        assert_eq!(code, 1);
        assert_eq!(said, ["failed: the resume offset update must run as root"]);
        assert_eq!(calls, 0);
        assert_eq!(fingerprint(&bench.conf()), before);
        assert_eq!(bench.kernel_offset(), "100\n");
    }

    #[test]
    fn the_command_says_a_line_for_each_outcome_and_fails_only_on_an_error() {
        // Current: nothing to say.
        let bench = Bench::new(&installer_conf("100", "100"));
        assert_eq!(command_on(&bench, true, "100\n"), (0, Vec::new(), 1));
        // A machine that does not resume: nothing to say, nothing run.
        let bench = Bench::new(&installer_conf("100", "100"));
        bench
            .tree
            .write_file(&bench.tree.paths.cmdline, "rw quiet\n", 0o644);
        assert_eq!(command_on(&bench, true, "5\n"), (0, Vec::new(), 0));
        // A file that is not an active swap area: one line, and it is no failure.
        let bench = Bench::new(&installer_conf("100", "100"));
        let list = "Filename Type Size Used Priority\n";
        bench.tree.write_file(&bench.tree.paths.swaps, list, 0o644);
        assert_eq!(
            command_on(&bench, true, "5\n"),
            (0, vec![NOT_IN_USE_LINE.to_owned()], 0)
        );
        // Another device: one line, and it is no failure.
        let bench = Bench::new(&installer_conf("100", "100"));
        bench.tree.write_file(
            &bench.tree.paths.resume_device,
            &format!("{}\n", ROOT_DEVICE.1),
            0o644,
        );
        assert_eq!(
            command_on(&bench, true, "5\n"),
            (0, vec![OTHER_DEVICE_LINE.to_owned()], 0)
        );
        // A rewrite: the two lines of the renames and the outcome.
        let bench = Bench::new(&installer_conf("100", "100"));
        let conf = bench.conf().display().to_string();
        assert_eq!(
            command_on(&bench, true, "5\n"),
            (
                0,
                vec![
                    format!("writing {conf}"),
                    format!("written {conf}"),
                    REWRITTEN_5_LINE.to_owned()
                ],
                1
            )
        );
        // Whatever the kernel holds, the lines are the same.
        for held in ["100\n", "300\n"] {
            let bench = Bench::new(&installer_conf("100", "100"));
            bench.set_kernel(held);
            let (code, said, _) = command_on(&bench, true, "5\n");
            assert_eq!(code, 0);
            assert_eq!(said.len(), 3);
            assert_eq!(said[2], REWRITTEN_5_LINE, "{said:?}");
            assert!(!said[2].contains("told"), "{said:?}");
            assert_eq!(bench.kernel_offset(), held);
        }
        // An entry that is left: its line comes first, and it is no failure.
        let bench = Bench::new(&without_resume(&installer_conf("100", "100")));
        let (code, said, _) = command_on(&bench, true, "5\n");
        assert_eq!(code, 0);
        assert!(said[0].starts_with("left as it is: "), "{said:?}");
        // An error: one line that begins with `failed:`, and the code 1.
        let bench = Bench::new(&installer_conf("100", "100"));
        assert_eq!(
            command_on(&bench, true, "abc\n"),
            (
                1,
                vec![format!("failed: {}", ResumeOffsetError::BadOffset)],
                1
            )
        );
        let broken = installer_conf("100", "100").replacen(
            "resume_offset=100",
            "resume_offset=100 resume_offset=100",
            1,
        );
        let bench = Bench::new(&broken);
        let (code, said, _) = command_on(&bench, true, "5\n");
        assert_eq!(code, 1);
        assert_eq!(said.len(), 1);
        assert!(said[0].starts_with("failed: "), "{said:?}");
        assert!(said[0].contains("Hyprnux"), "{said:?}");
        // No configuration: a failure too.
        let bench = Bench::new(&installer_conf("100", "100"));
        fs::remove_file(&bench.tree.paths.refind_conf_whole_disk).unwrap();
        let (code, said, _) = command_on(&bench, true, "5\n");
        assert_eq!(code, 1);
        assert_eq!(said, [format!("failed: {}", ResumeOffsetError::NoConfig)]);
    }
}

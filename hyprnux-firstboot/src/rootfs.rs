//! Files and directories outside the state store that the engine reads or
//! publishes: the login definitions, the kernel command line, the password
//! database lock, the done marker and the flag that says a wizard is armed.
//!
//! Everything that creates, replaces or removes a file goes through the
//! descriptor of a directory that was opened once, without following a
//! symbolic link, and checked (owned by the expected uid, not writable by the
//! group or by others), so a path swapped under the engine cannot redirect a
//! later call. A published file reaches the disk before it replaces the old
//! one, so a power cut leaves the old file or the new one and never a mix.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use rustix::fs::{
    fchmod, fstat, fsync, mkdirat, openat, renameat, statat, syncfs, unlinkat, AtFlags, FileType,
    Mode, OFlags, Stat, CWD,
};
use rustix::io::Errno;

use crate::error::{FileError, UnsafeReason};

/// The mode of a directory the engine creates.
const DIR_MODE: u32 = 0o755;
/// The mode of a file the engine publishes: other services test for it.
const PUBLISHED_FILE_MODE: u32 = 0o644;
/// The mode of the password database lock file when the engine creates it.
const LOCK_FILE_MODE: u32 = 0o600;
/// The suffix of the file a publication goes through before it replaces the
/// published one.
const TEMP_SUFFIX: &str = ".tmp";
/// The mode of a directory only its owner may use, when the engine creates it.
const PRIVATE_DIR_MODE: u32 = 0o700;
/// The write bits of the group and of others.
const GROUP_AND_OTHER_WRITE_BITS: u32 = 0o022;
/// Every permission bit of the group and of others.
const GROUP_AND_OTHER_BITS: u32 = 0o077;
/// The permission bits of a mode, without the file type.
const PERMISSION_BITS: u32 = 0o7777;

/// What a path must be for the engine to trust it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Directory,
    RegularFile,
}

/// A directory the engine may publish files in: opened without following a
/// symbolic link, owned by the expected uid, and not writable by the group or
/// by others. It is held by its descriptor.
#[derive(Debug)]
pub struct TrustedDir {
    fd: OwnedFd,
    path: PathBuf,
}

impl TrustedDir {
    /// Opens the directory `path` and checks it. `None` means it does not
    /// exist. A symbolic link, a file, a directory owned by someone other
    /// than `owner` or writable by the group or by others is refused.
    pub fn open(path: &Path, owner: u32) -> Result<Option<TrustedDir>, FileError> {
        TrustedDir::open_refusing(path, owner, GROUP_AND_OTHER_WRITE_BITS)
    }

    /// [`TrustedDir::open`] that refuses a directory with any permission bit
    /// of `refused` set.
    fn open_refusing(
        path: &Path,
        owner: u32,
        refused: u32,
    ) -> Result<Option<TrustedDir>, FileError> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let fd = match openat(CWD, path, flags, Mode::empty()) {
            Ok(fd) => fd,
            Err(Errno::NOENT) => return Ok(None),
            Err(errno) => return Err(open_error(path, errno)),
        };
        let stat = fstat(&fd).map_err(|errno| io_error(path, errno))?;
        check_type_and_owner(path, &stat, Kind::Directory, owner)?;
        check_no_bits(path, &stat, refused)?;
        Ok(Some(TrustedDir {
            fd,
            path: path.to_path_buf(),
        }))
    }

    /// Like [`TrustedDir::open`], but a missing directory is created with
    /// mode 0755. Its parent must exist. A directory that already exists is
    /// checked and its mode is left as it is.
    pub fn open_or_create(path: &Path, owner: u32) -> Result<TrustedDir, FileError> {
        TrustedDir::open_or_create_with(path, owner, DIR_MODE, GROUP_AND_OTHER_WRITE_BITS)
    }

    /// [`TrustedDir::open_or_create`] for a directory created with `mode` and
    /// refused when any permission bit of `refused` is set.
    fn open_or_create_with(
        path: &Path,
        owner: u32,
        mode: u32,
        refused: u32,
    ) -> Result<TrustedDir, FileError> {
        if let Some(dir) = TrustedDir::open_refusing(path, owner, refused)? {
            return Ok(dir);
        }
        let created = match mkdirat(CWD, path, Mode::from_raw_mode(mode)) {
            Ok(()) => true,
            // Another process made it between the two calls; it is checked
            // below like any directory that was already there.
            Err(Errno::EXIST) => false,
            Err(errno) => return Err(io_error(path, errno)),
        };
        let Some(dir) = TrustedDir::open_refusing(path, owner, refused)? else {
            return Err(io_error(path, Errno::NOENT));
        };
        if created {
            // The process umask may have cleared bits of the creation mode;
            // the directory is meant to be exactly `mode`.
            fchmod(&dir.fd, Mode::from_raw_mode(mode)).map_err(|errno| io_error(path, errno))?;
        }
        Ok(dir)
    }

    /// Like [`TrustedDir::open`], but for a directory only its owner may use:
    /// any permission bit of the group or of others refuses it, not only a
    /// write bit.
    pub fn open_private(path: &Path, owner: u32) -> Result<Option<TrustedDir>, FileError> {
        TrustedDir::open_refusing(path, owner, GROUP_AND_OTHER_BITS)
    }

    /// Like [`TrustedDir::open_private`], but a missing directory is created
    /// with mode 0700. Its parent must exist. A directory that already exists
    /// is checked and neither repaired nor followed.
    pub fn open_private_or_create(path: &Path, owner: u32) -> Result<TrustedDir, FileError> {
        TrustedDir::open_or_create_with(path, owner, PRIVATE_DIR_MODE, GROUP_AND_OTHER_BITS)
    }

    /// Opens the lock file `name` of this directory for writing, creating it
    /// with mode 0600 when it is absent, never through a symbolic link. It
    /// must be a regular file owned by `owner`. `name` must be a plain file
    /// name (`UnsafeReason::NotPlainName`), checked before any system call.
    pub fn lock_file(&self, name: &OsStr, owner: u32) -> Result<OwnedFd, FileError> {
        self.check_plain_name(name)?;
        let path = self.path.join(name);
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let fd = openat(&self.fd, name, flags, Mode::from_raw_mode(LOCK_FILE_MODE))
            .map_err(|errno| open_error(&path, errno))?;
        let stat = fstat(&fd).map_err(|errno| io_error(&path, errno))?;
        check_type_and_owner(&path, &stat, Kind::RegularFile, owner)?;
        Ok(fd)
    }

    /// Publishes `contents` as the file `name` in this directory: written to
    /// `name` with a `.tmp` suffix, flushed to the disk, renamed over `name`,
    /// then the directory is flushed. The file is owned by the process's user
    /// and has mode 0644. A temporary file left by an earlier cut is
    /// replaced. A failure leaves the previous file untouched. `name` must be
    /// a plain file name (`UnsafeReason::NotPlainName`), checked before any
    /// system call.
    pub fn publish(&self, name: &OsStr, contents: &[u8]) -> Result<(), FileError> {
        self.check_plain_name(name)?;
        let mut temp_name = name.to_os_string();
        temp_name.push(TEMP_SUFFIX);
        let result = self.write_then_rename(name, &temp_name, contents);
        if result.is_err() {
            // The publication already failed and that error is the one to
            // report; a temporary file left behind is replaced by the next
            // publication.
            let _ = unlinkat(&self.fd, &temp_name, AtFlags::empty());
        }
        result
    }

    /// Removes the file `name` from this directory. A file that is not there
    /// is not an error. `name` must be a plain file name
    /// (`UnsafeReason::NotPlainName`), checked before any system call.
    pub fn remove(&self, name: &OsStr) -> Result<(), FileError> {
        self.check_plain_name(name)?;
        match unlinkat(&self.fd, name, AtFlags::empty()) {
            Ok(()) | Err(Errno::NOENT) => Ok(()),
            Err(errno) => Err(io_error(&self.path.join(name), errno)),
        }
    }

    /// Whether `name` in this directory is a regular file. It is asked of the
    /// directory's descriptor and no symbolic link is followed: a link, a
    /// directory or any other kind of file is not one, and neither is a name
    /// that is not there. `name` must be a plain file name: an empty name, `.`,
    /// `..` or a name with a `/` could reach beyond this directory, so it is
    /// refused (`UnsafeReason::NotPlainName`) before any system call.
    pub fn is_regular_file(&self, name: &OsStr) -> Result<bool, FileError> {
        self.check_plain_name(name)?;
        match statat(&self.fd, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => Ok(FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile),
            Err(Errno::NOENT) => Ok(false),
            Err(errno) => Err(io_error(&self.path.join(name), errno)),
        }
    }

    /// Refuses `name` unless it is a plain file name of this directory.
    fn check_plain_name(&self, name: &OsStr) -> Result<(), FileError> {
        if is_plain_name(name) {
            Ok(())
        } else {
            Err(FileError::Unsafe {
                path: self.path.join(name),
                reason: UnsafeReason::NotPlainName,
            })
        }
    }

    /// Flushes this directory to the disk: the files removed from it, or
    /// renamed in it, stay so after a power cut. `remove` does not do it.
    pub fn flush(&self) -> Result<(), FileError> {
        fsync(&self.fd).map_err(|errno| io_error(&self.path, errno))
    }

    /// The write itself, without the cleanup of the temporary file.
    fn write_then_rename(
        &self,
        name: &OsStr,
        temp_name: &OsStr,
        contents: &[u8],
    ) -> Result<(), FileError> {
        let temp_path = self.path.join(temp_name);
        let final_path = self.path.join(name);
        let mut file = File::from(self.create_temp_file(temp_name)?);
        file.write_all(contents)
            .and_then(|()| file.sync_all())
            .map_err(|source| FileError::Io {
                path: temp_path.clone(),
                source,
            })?;
        drop(file);
        renameat(&self.fd, temp_name, &self.fd, name)
            .map_err(|errno| io_error(&final_path, errno))?;
        fsync(&self.fd).map_err(|errno| io_error(&self.path, errno))
    }

    /// Creates the temporary file, exclusively. A file left by an earlier cut
    /// is removed and the creation retried once.
    fn create_temp_file(&self, temp_name: &OsStr) -> Result<OwnedFd, FileError> {
        let path = self.path.join(temp_name);
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let mode = Mode::from_raw_mode(PUBLISHED_FILE_MODE);
        let created = match openat(&self.fd, temp_name, flags, mode) {
            Err(Errno::EXIST) => {
                unlinkat(&self.fd, temp_name, AtFlags::empty())
                    .map_err(|errno| io_error(&path, errno))?;
                openat(&self.fd, temp_name, flags, mode)
            }
            other => other,
        };
        let fd = created.map_err(|errno| io_error(&path, errno))?;
        // The process umask may have cleared bits of the creation mode; the
        // file is meant to be exactly 0644.
        fchmod(&fd, Mode::from_raw_mode(PUBLISHED_FILE_MODE))
            .map_err(|errno| io_error(&path, errno))?;
        Ok(fd)
    }
}

/// Whether `name` is one file name of a directory: not empty, not `.` or `..`,
/// and without a `/` or a NUL byte (the system would refuse the NUL, but as an
/// input/output error rather than as this refusal). Pure.
fn is_plain_name(name: &OsStr) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes != b"."
        && bytes != b".."
        && !bytes.contains(&b'/')
        && !bytes.contains(&0)
}

/// Reads the text file `path`, which must be a regular file owned by `owner`
/// and not writable by the group or by others, never reached through a
/// symbolic link. `None` means the file does not exist. A file larger than
/// `limit` bytes, or that is not valid UTF-8, is refused.
pub fn read_root_text(path: &Path, owner: u32, limit: u64) -> Result<Option<String>, FileError> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let fd = match openat(CWD, path, flags, Mode::empty()) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return Ok(None),
        Err(errno) => return Err(open_error(path, errno)),
    };
    let stat = fstat(&fd).map_err(|errno| io_error(path, errno))?;
    check_type_and_owner(path, &stat, Kind::RegularFile, owner)?;
    check_not_writable_by_others(path, &stat)?;
    let bytes = read_bounded(File::from(fd), path, limit)?;
    into_text(path, bytes).map(Some)
}

/// Reads the text file `path` of the kernel's own (`/proc`), which is not
/// subject to the ownership rules. A file larger than `limit` bytes, or that
/// is not valid UTF-8, is refused.
pub fn read_text(path: &Path, limit: u64) -> Result<String, FileError> {
    let file = File::open(path).map_err(|source| FileError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let bytes = read_bounded(file, path, limit)?;
    into_text(path, bytes)
}

/// Reads the whole file `path` of the system's read-only data (`/usr/share`)
/// as bytes, which is not subject to the ownership rules. A symbolic link is
/// followed, but what the path names must be a regular file: anything else is
/// refused before it is opened, and the file is opened without blocking and
/// checked again once open, so a FIFO or a device there is never read. A file
/// larger than `limit` bytes is refused.
pub fn read_system_bytes(path: &Path, limit: u64) -> Result<Vec<u8>, FileError> {
    let regular = |stat: &Stat| {
        if FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile {
            Ok(())
        } else {
            Err(FileError::Unsafe {
                path: path.to_path_buf(),
                reason: UnsafeReason::NotRegularFile,
            })
        }
    };
    let stat = statat(CWD, path, AtFlags::empty()).map_err(|errno| io_error(path, errno))?;
    regular(&stat)?;
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let fd = openat(CWD, path, flags, Mode::empty()).map_err(|errno| io_error(path, errno))?;
    let stat = fstat(&fd).map_err(|errno| io_error(path, errno))?;
    regular(&stat)?;
    read_bounded(File::from(fd), path, limit)
}

/// Flushes to the disk everything written so far to the filesystem that holds
/// the directory `dir`: the files and the renames of the account databases
/// that `useradd` and PAM made. Nothing is written through the descriptor, so
/// `dir` is not checked and a symbolic link is followed.
pub fn sync_filesystem(dir: &Path) -> Result<(), FileError> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let fd = openat(CWD, dir, flags, Mode::empty()).map_err(|errno| open_error(dir, errno))?;
    syncfs(&fd).map_err(|errno| io_error(dir, errno))
}

/// Opens the lock file `path` for writing, creating it with mode 0600 when it
/// is absent, never through a symbolic link. It must be a regular file owned
/// by `owner`.
pub fn open_lock_file(path: &Path, owner: u32) -> Result<OwnedFd, FileError> {
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let fd = openat(CWD, path, flags, Mode::from_raw_mode(LOCK_FILE_MODE))
        .map_err(|errno| open_error(path, errno))?;
    let stat = fstat(&fd).map_err(|errno| io_error(path, errno))?;
    check_type_and_owner(path, &stat, Kind::RegularFile, owner)?;
    Ok(fd)
}

/// Reads at most `limit` bytes from `reader`; one more byte is an error.
fn read_bounded(reader: impl Read, path: &Path, limit: u64) -> Result<Vec<u8>, FileError> {
    let mut bytes = Vec::new();
    reader
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| FileError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    if bytes.len() as u64 > limit {
        return Err(FileError::TooLarge {
            path: path.to_path_buf(),
            limit,
        });
    }
    Ok(bytes)
}

/// The text of `bytes`, or a refusal when it is not valid UTF-8.
fn into_text(path: &Path, bytes: Vec<u8>) -> Result<String, FileError> {
    String::from_utf8(bytes).map_err(|_| FileError::NotUtf8 {
        path: path.to_path_buf(),
    })
}

/// Checks that `stat` describes what `kind` says, owned by `owner`. Pure.
fn check_type_and_owner(path: &Path, stat: &Stat, kind: Kind, owner: u32) -> Result<(), FileError> {
    let unsafe_because = |reason| FileError::Unsafe {
        path: path.to_path_buf(),
        reason,
    };
    match (kind, FileType::from_raw_mode(stat.st_mode)) {
        (Kind::Directory, FileType::Directory) | (Kind::RegularFile, FileType::RegularFile) => {}
        (Kind::Directory, _) => return Err(unsafe_because(UnsafeReason::NotDirectory)),
        (Kind::RegularFile, _) => return Err(unsafe_because(UnsafeReason::NotRegularFile)),
    }
    if stat.st_uid != owner {
        return Err(unsafe_because(UnsafeReason::WrongOwner {
            found: stat.st_uid,
            expected: owner,
        }));
    }
    Ok(())
}

/// Checks that neither the group nor others may write to what `stat`
/// describes. Pure.
fn check_not_writable_by_others(path: &Path, stat: &Stat) -> Result<(), FileError> {
    check_no_bits(path, stat, GROUP_AND_OTHER_WRITE_BITS)
}

/// Checks that none of the permission bits in `refused` is set on what `stat`
/// describes. Pure.
fn check_no_bits(path: &Path, stat: &Stat, refused: u32) -> Result<(), FileError> {
    if stat.st_mode & refused != 0 {
        return Err(FileError::Unsafe {
            path: path.to_path_buf(),
            reason: UnsafeReason::Permissions {
                mode: stat.st_mode & PERMISSION_BITS,
            },
        });
    }
    Ok(())
}

/// The error for a failed `open`: a symbolic link at the last component is a
/// refusal, and so is a component that is not a directory; anything else is an
/// I/O error.
fn open_error(path: &Path, errno: Errno) -> FileError {
    let reason = match errno {
        Errno::LOOP => Some(UnsafeReason::Symlink),
        Errno::NOTDIR => Some(UnsafeReason::NotDirectory),
        _ => None,
    };
    match reason {
        Some(reason) => FileError::Unsafe {
            path: path.to_path_buf(),
            reason,
        },
        None => io_error(path, errno),
    }
}

/// An I/O error carrying the path the call was made on.
fn io_error(path: &Path, errno: Errno) -> FileError {
    FileError::Io {
        path: path.to_path_buf(),
        source: errno.into(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{symlink, PermissionsExt};

    use tempfile::TempDir;

    use super::*;

    fn euid() -> u32 {
        rustix::process::geteuid().as_raw()
    }

    fn mode_of(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & PERMISSION_BITS
    }

    fn set_mode(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    /// A scratch directory in the shape of a directory the engine trusts.
    fn trusted_scratch() -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        set_mode(dir.path(), 0o755);
        dir
    }

    fn refusal(error: FileError) -> UnsafeReason {
        match error {
            FileError::Unsafe { reason, .. } => reason,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_directory_that_is_there_can_have_its_filesystem_flushed() {
        let scratch = trusted_scratch();
        sync_filesystem(scratch.path()).unwrap();
    }

    #[test]
    fn a_directory_that_is_not_there_or_not_a_directory_cannot_be_flushed() {
        let scratch = trusted_scratch();
        let file = scratch.path().join("file");
        fs::write(&file, "text").unwrap();
        for path in [scratch.path().join("missing"), file] {
            assert!(sync_filesystem(&path).is_err(), "{path:?}");
        }
    }

    #[test]
    fn a_missing_directory_opens_as_none() {
        let scratch = trusted_scratch();
        let missing = scratch.path().join("missing");
        assert!(TrustedDir::open(&missing, euid()).unwrap().is_none());
    }

    #[test]
    fn a_directory_only_the_owner_can_write_to_is_accepted() {
        let scratch = trusted_scratch();
        for mode in [0o700, 0o755, 0o750, 0o555] {
            set_mode(scratch.path(), mode);
            assert!(
                TrustedDir::open(scratch.path(), euid()).unwrap().is_some(),
                "{mode:o}"
            );
        }
    }

    #[test]
    fn a_directory_writable_by_the_group_or_by_others_is_refused() {
        let scratch = trusted_scratch();
        for mode in [0o775, 0o757, 0o777, 0o770, 0o702] {
            set_mode(scratch.path(), mode);
            assert_eq!(
                refusal(TrustedDir::open(scratch.path(), euid()).unwrap_err()),
                UnsafeReason::Permissions { mode },
                "{mode:o}"
            );
        }
    }

    #[test]
    fn a_directory_owned_by_another_user_is_refused() {
        let scratch = trusted_scratch();
        let other = euid() + 1;
        assert_eq!(
            refusal(TrustedDir::open(scratch.path(), other).unwrap_err()),
            UnsafeReason::WrongOwner {
                found: euid(),
                expected: other
            }
        );
    }

    #[test]
    fn a_symlink_or_a_file_in_place_of_the_directory_is_refused() {
        let scratch = trusted_scratch();
        let real = scratch.path().join("real");
        fs::create_dir(&real).unwrap();
        let link = scratch.path().join("link");
        symlink(&real, &link).unwrap();
        assert!(matches!(
            TrustedDir::open(&link, euid()).unwrap_err(),
            FileError::Unsafe { .. }
        ));
        let file = scratch.path().join("file");
        fs::write(&file, b"x").unwrap();
        assert_eq!(
            refusal(TrustedDir::open(&file, euid()).unwrap_err()),
            UnsafeReason::NotDirectory
        );
    }

    #[test]
    fn open_or_create_makes_a_missing_directory_with_mode_0755() {
        let scratch = trusted_scratch();
        let path = scratch.path().join("run-dir");
        TrustedDir::open_or_create(&path, euid()).unwrap();
        assert_eq!(mode_of(&path), 0o755);
    }

    #[test]
    fn open_or_create_leaves_an_existing_directory_as_it_is() {
        let scratch = trusted_scratch();
        let path = scratch.path().join("run-dir");
        fs::create_dir(&path).unwrap();
        set_mode(&path, 0o700);
        TrustedDir::open_or_create(&path, euid()).unwrap();
        assert_eq!(mode_of(&path), 0o700);
    }

    #[test]
    fn open_or_create_does_not_create_the_parent() {
        let scratch = trusted_scratch();
        let path = scratch.path().join("absent").join("run-dir");
        match TrustedDir::open_or_create(&path, euid()).unwrap_err() {
            FileError::Io { source, .. } => {
                assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
            }
            other => panic!("{other:?}"),
        }
        assert!(!scratch.path().join("absent").exists());
    }

    #[test]
    fn open_or_create_refuses_a_symlink_and_writes_nothing_through_it() {
        let scratch = trusted_scratch();
        let real = scratch.path().join("real");
        fs::create_dir(&real).unwrap();
        let link = scratch.path().join("link");
        symlink(&real, &link).unwrap();
        assert!(matches!(
            TrustedDir::open_or_create(&link, euid()).unwrap_err(),
            FileError::Unsafe { .. }
        ));
        assert_eq!(fs::read_dir(&real).unwrap().count(), 0);
    }

    #[test]
    fn publish_writes_the_contents_with_mode_0644_and_leaves_no_temporary_file() {
        let scratch = trusted_scratch();
        let dir = TrustedDir::open(scratch.path(), euid()).unwrap().unwrap();
        dir.publish(OsStr::new("flag"), b"armed\n").unwrap();
        let path = scratch.path().join("flag");
        assert_eq!(fs::read(&path).unwrap(), b"armed\n");
        assert_eq!(mode_of(&path), 0o644);
        assert!(!scratch.path().join("flag.tmp").exists());
    }

    #[test]
    fn publish_replaces_the_earlier_file() {
        let scratch = trusted_scratch();
        let dir = TrustedDir::open(scratch.path(), euid()).unwrap().unwrap();
        dir.publish(OsStr::new("flag"), b"one\n").unwrap();
        dir.publish(OsStr::new("flag"), b"two\n").unwrap();
        assert_eq!(fs::read(scratch.path().join("flag")).unwrap(), b"two\n");
    }

    #[test]
    fn publish_replaces_a_stale_temporary_file() {
        let scratch = trusted_scratch();
        let dir = TrustedDir::open(scratch.path(), euid()).unwrap().unwrap();
        let stale = scratch.path().join("flag.tmp");
        fs::write(&stale, b"left by a cut").unwrap();
        dir.publish(OsStr::new("flag"), b"done\n").unwrap();
        assert_eq!(fs::read(scratch.path().join("flag")).unwrap(), b"done\n");
        assert!(!stale.exists());
    }

    #[test]
    fn publish_removes_a_stale_temporary_symlink_without_following_it() {
        let scratch = trusted_scratch();
        let dir = TrustedDir::open(scratch.path(), euid()).unwrap().unwrap();
        let target = scratch.path().join("target");
        fs::write(&target, b"keep me").unwrap();
        symlink(&target, scratch.path().join("flag.tmp")).unwrap();
        dir.publish(OsStr::new("flag"), b"done\n").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"keep me");
        assert_eq!(fs::read(scratch.path().join("flag")).unwrap(), b"done\n");
    }

    #[test]
    fn a_failed_publication_keeps_the_old_file_and_removes_the_temporary_one() {
        let scratch = trusted_scratch();
        let dir = TrustedDir::open(scratch.path(), euid()).unwrap().unwrap();
        // A directory in the place of the file makes the rename fail after
        // the temporary file was fully written.
        fs::create_dir(scratch.path().join("flag")).unwrap();
        let error = dir.publish(OsStr::new("flag"), b"done\n").unwrap_err();
        assert!(matches!(error, FileError::Io { .. }), "{error:?}");
        assert!(scratch.path().join("flag").is_dir());
        assert!(!scratch.path().join("flag.tmp").exists());
    }

    #[test]
    fn remove_deletes_the_file_and_accepts_a_missing_one() {
        let scratch = trusted_scratch();
        let dir = TrustedDir::open(scratch.path(), euid()).unwrap().unwrap();
        fs::write(scratch.path().join("flag"), b"x").unwrap();
        dir.remove(OsStr::new("flag")).unwrap();
        assert!(!scratch.path().join("flag").exists());
        dir.remove(OsStr::new("flag")).unwrap();
    }

    #[test]
    fn remove_refuses_a_directory_in_the_place_of_the_file() {
        let scratch = trusted_scratch();
        let dir = TrustedDir::open(scratch.path(), euid()).unwrap().unwrap();
        fs::create_dir(scratch.path().join("flag")).unwrap();
        assert!(matches!(
            dir.remove(OsStr::new("flag")).unwrap_err(),
            FileError::Io { .. }
        ));
        assert!(scratch.path().join("flag").is_dir());
    }

    #[test]
    fn a_regular_file_is_one_and_a_link_a_directory_or_a_missing_name_is_not() {
        let scratch = trusted_scratch();
        let dir = TrustedDir::open(scratch.path(), euid()).unwrap().unwrap();
        let file = scratch.path().join("file");
        fs::write(&file, b"x").unwrap();
        symlink(&file, scratch.path().join("link")).unwrap();
        symlink(
            scratch.path().join("missing"),
            scratch.path().join("dangling"),
        )
        .unwrap();
        fs::create_dir(scratch.path().join("folder")).unwrap();
        let is_regular = |name: &str| dir.is_regular_file(OsStr::new(name)).unwrap();
        assert!(is_regular("file"));
        // The link is not followed, even when it points at a regular file.
        assert!(!is_regular("link"));
        assert!(!is_regular("dangling"));
        assert!(!is_regular("folder"));
        assert!(!is_regular("missing"));
    }

    #[test]
    fn a_name_that_is_not_a_plain_file_name_is_refused_for_the_regular_file_check() {
        let scratch = trusted_scratch();
        let kept = scratch.path().join("kept");
        fs::create_dir(&kept).unwrap();
        fs::write(scratch.path().join("outside"), b"x").unwrap();
        fs::create_dir(kept.join("inner")).unwrap();
        fs::write(kept.join("inner").join("file"), b"x").unwrap();
        let dir = TrustedDir::open(&kept, euid()).unwrap().unwrap();
        // The empty name, the directory itself, its parent, a name that goes up
        // to a regular file, one that goes down to one and an absolute path to
        // one: each is refused, none is looked at.
        let outside = scratch.path().join("outside");
        let absolute = outside.to_str().unwrap();
        for name in [
            "",
            ".",
            "..",
            "../outside",
            "inner/file",
            "/",
            absolute,
            "a\0b",
        ] {
            let error = dir.is_regular_file(OsStr::new(name)).unwrap_err();
            assert_eq!(refusal(error), UnsafeReason::NotPlainName, "{name:?}");
        }
    }

    #[test]
    fn a_name_that_is_not_a_plain_file_name_is_refused_to_publish_remove_and_lock() {
        let scratch = trusted_scratch();
        let kept = scratch.path().join("kept");
        fs::create_dir(&kept).unwrap();
        set_mode(&kept, 0o755);
        fs::write(scratch.path().join("outside"), b"x").unwrap();
        let dir = TrustedDir::open(&kept, euid()).unwrap().unwrap();
        // Each is refused before any system call: nothing is written, removed
        // or created, in the directory or beside it.
        for name in ["", ".", "..", "../outside", "inner/file", "/", "a\0b"] {
            let name = OsStr::new(name);
            let error = dir.publish(name, b"y").unwrap_err();
            assert_eq!(refusal(error), UnsafeReason::NotPlainName, "{name:?}");
            let error = dir.remove(name).unwrap_err();
            assert_eq!(refusal(error), UnsafeReason::NotPlainName, "{name:?}");
            let error = dir.lock_file(name, euid()).unwrap_err();
            assert_eq!(refusal(error), UnsafeReason::NotPlainName, "{name:?}");
        }
        assert_eq!(fs::read(scratch.path().join("outside")).unwrap(), b"x");
        assert_eq!(fs::read_dir(&kept).unwrap().count(), 0);
    }

    #[test]
    fn a_regular_file_is_looked_for_in_the_directory_that_was_opened() {
        let scratch = trusted_scratch();
        let kept = scratch.path().join("kept");
        fs::create_dir(&kept).unwrap();
        fs::write(kept.join("file"), b"x").unwrap();
        let dir = TrustedDir::open(&kept, euid()).unwrap().unwrap();
        // A directory put in its place afterwards is not the one asked.
        let moved = scratch.path().join("moved");
        fs::rename(&kept, &moved).unwrap();
        fs::create_dir(&kept).unwrap();
        assert!(dir.is_regular_file(OsStr::new("file")).unwrap());
        assert!(!kept.join("file").exists());
    }

    #[test]
    fn flush_accepts_a_directory_after_a_removal() {
        // That the removal is on the disk after it is the kernel's, which no
        // test sees: this checks that the call is made on the directory.
        let scratch = trusted_scratch();
        let dir = TrustedDir::open(scratch.path(), euid()).unwrap().unwrap();
        fs::write(scratch.path().join("flag"), b"x").unwrap();
        dir.remove(OsStr::new("flag")).unwrap();
        dir.flush().unwrap();
    }

    fn write_file(scratch: &TempDir, name: &str, bytes: &[u8], mode: u32) -> PathBuf {
        let path = scratch.path().join(name);
        fs::write(&path, bytes).unwrap();
        set_mode(&path, mode);
        path
    }

    #[test]
    fn read_root_text_returns_the_text_of_a_trusted_file() {
        let scratch = trusted_scratch();
        let path = write_file(&scratch, "login.defs", b"UID_MIN 1000\n", 0o644);
        assert_eq!(
            read_root_text(&path, euid(), 1024).unwrap().as_deref(),
            Some("UID_MIN 1000\n")
        );
    }

    #[test]
    fn read_root_text_of_a_missing_file_is_none() {
        let scratch = trusted_scratch();
        let path = scratch.path().join("missing");
        assert_eq!(read_root_text(&path, euid(), 1024).unwrap(), None);
    }

    #[test]
    fn read_root_text_refuses_a_file_that_is_not_trusted() {
        let scratch = trusted_scratch();
        let shared = write_file(&scratch, "shared", b"x", 0o664);
        assert_eq!(
            refusal(read_root_text(&shared, euid(), 1024).unwrap_err()),
            UnsafeReason::Permissions { mode: 0o664 }
        );
        let other_writable = write_file(&scratch, "other", b"x", 0o646);
        assert_eq!(
            refusal(read_root_text(&other_writable, euid(), 1024).unwrap_err()),
            UnsafeReason::Permissions { mode: 0o646 }
        );
        let plain = write_file(&scratch, "plain", b"x", 0o644);
        assert_eq!(
            refusal(read_root_text(&plain, euid() + 1, 1024).unwrap_err()),
            UnsafeReason::WrongOwner {
                found: euid(),
                expected: euid() + 1
            }
        );
        let link = scratch.path().join("link");
        symlink(&plain, &link).unwrap();
        assert_eq!(
            refusal(read_root_text(&link, euid(), 1024).unwrap_err()),
            UnsafeReason::Symlink
        );
        let dir = scratch.path().join("dir");
        fs::create_dir(&dir).unwrap();
        assert_eq!(
            refusal(read_root_text(&dir, euid(), 1024).unwrap_err()),
            UnsafeReason::NotRegularFile
        );
    }

    #[test]
    fn the_size_limit_is_exact_for_both_readers() {
        let scratch = trusted_scratch();
        let at_limit = write_file(&scratch, "at-limit", &[b'a'; 16], 0o644);
        let over = write_file(&scratch, "over", &[b'a'; 17], 0o644);
        assert_eq!(
            read_root_text(&at_limit, euid(), 16)
                .unwrap()
                .unwrap()
                .len(),
            16
        );
        assert_eq!(read_text(&at_limit, 16).unwrap().len(), 16);
        for result in [
            read_root_text(&over, euid(), 16).map(|_| ()),
            read_text(&over, 16).map(|_| ()),
        ] {
            match result.unwrap_err() {
                FileError::TooLarge { limit, .. } => assert_eq!(limit, 16),
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn text_that_is_not_utf8_is_refused_by_both_readers() {
        let scratch = trusted_scratch();
        let path = write_file(&scratch, "binary", &[0xff, 0xfe], 0o644);
        assert!(matches!(
            read_root_text(&path, euid(), 16).unwrap_err(),
            FileError::NotUtf8 { .. }
        ));
        assert!(matches!(
            read_text(&path, 16).unwrap_err(),
            FileError::NotUtf8 { .. }
        ));
    }

    #[test]
    fn read_text_of_a_missing_file_is_an_io_error_naming_the_path() {
        let scratch = trusted_scratch();
        let path = scratch.path().join("missing");
        match read_text(&path, 16).unwrap_err() {
            FileError::Io { path: seen, source } => {
                assert_eq!(seen, path);
                assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn system_bytes_are_read_whole_through_a_link_up_to_the_limit() {
        let scratch = trusted_scratch();
        let binary = write_file(&scratch, "binary", &[0xff, 0x00, b'\n', 0xfe], 0o644);
        assert_eq!(
            read_system_bytes(&binary, 4).unwrap(),
            [0xff, 0x00, b'\n', 0xfe]
        );
        let link = scratch.path().join("link");
        symlink(&binary, &link).unwrap();
        assert_eq!(read_system_bytes(&link, 4).unwrap().len(), 4);
        match read_system_bytes(&binary, 3).unwrap_err() {
            FileError::TooLarge { limit, .. } => assert_eq!(limit, 3),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn system_bytes_are_never_read_from_what_is_not_a_regular_file() {
        let scratch = trusted_scratch();
        let dir = scratch.path().join("dir");
        fs::create_dir(&dir).unwrap();
        // A FIFO with no writer would hold an `open` that waits for one.
        let fifo = scratch.path().join("fifo");
        rustix::fs::mknodat(CWD, &fifo, FileType::Fifo, Mode::from_raw_mode(0o644), 0).unwrap();
        let fifo_link = scratch.path().join("fifo-link");
        symlink(&fifo, &fifo_link).unwrap();
        for path in [dir, fifo, fifo_link] {
            assert_eq!(
                refusal(read_system_bytes(&path, 16).unwrap_err()),
                UnsafeReason::NotRegularFile,
                "{path:?}"
            );
        }
        assert!(matches!(
            read_system_bytes(&scratch.path().join("missing"), 16).unwrap_err(),
            FileError::Io { .. }
        ));
    }

    #[test]
    fn the_lock_file_is_created_with_mode_0600() {
        let scratch = trusted_scratch();
        let path = scratch.path().join(".pwd.lock");
        open_lock_file(&path, euid()).unwrap();
        assert_eq!(mode_of(&path), 0o600);
    }

    #[test]
    fn an_existing_lock_file_is_reused_as_it_is() {
        let scratch = trusted_scratch();
        let path = write_file(&scratch, ".pwd.lock", b"", 0o640);
        open_lock_file(&path, euid()).unwrap();
        assert_eq!(mode_of(&path), 0o640);
    }

    #[test]
    fn the_lock_file_is_refused_when_it_is_not_trusted() {
        let scratch = trusted_scratch();
        let path = write_file(&scratch, ".pwd.lock", b"", 0o600);
        assert_eq!(
            refusal(open_lock_file(&path, euid() + 1).unwrap_err()),
            UnsafeReason::WrongOwner {
                found: euid(),
                expected: euid() + 1
            }
        );
        let link = scratch.path().join("link.lock");
        symlink(scratch.path().join("elsewhere"), &link).unwrap();
        assert_eq!(
            refusal(open_lock_file(&link, euid()).unwrap_err()),
            UnsafeReason::Symlink
        );
        assert!(!scratch.path().join("elsewhere").exists());
    }

    #[test]
    fn check_type_and_owner_judges_the_type_before_the_owner() {
        let scratch = trusted_scratch();
        let file = write_file(&scratch, "any", b"x", 0o600);
        let mut stat: Stat = fstat(File::open(&file).unwrap()).unwrap();
        stat.st_mode = 0o100_600;
        stat.st_uid = 5;
        let path = Path::new("/x");
        assert!(check_type_and_owner(path, &stat, Kind::RegularFile, 5).is_ok());
        assert_eq!(
            refusal(check_type_and_owner(path, &stat, Kind::Directory, 6).unwrap_err()),
            UnsafeReason::NotDirectory
        );
        assert_eq!(
            refusal(check_type_and_owner(path, &stat, Kind::RegularFile, 6).unwrap_err()),
            UnsafeReason::WrongOwner {
                found: 5,
                expected: 6
            }
        );
    }

    #[test]
    fn a_private_directory_is_refused_for_any_bit_of_the_group_or_of_others() {
        let scratch = trusted_scratch();
        let path = scratch.path().join("private");
        fs::create_dir(&path).unwrap();
        for mode in [0o750, 0o705, 0o755, 0o701, 0o770, 0o777, 0o710, 0o740] {
            set_mode(&path, mode);
            assert_eq!(
                refusal(TrustedDir::open_private(&path, euid()).unwrap_err()),
                UnsafeReason::Permissions { mode },
                "{mode:o}"
            );
        }
        for mode in [0o700, 0o500, 0o600] {
            set_mode(&path, mode);
            assert!(
                TrustedDir::open_private(&path, euid()).unwrap().is_some(),
                "{mode:o}"
            );
        }
    }

    #[test]
    fn a_private_directory_is_refused_for_another_owner_a_link_or_a_file() {
        let scratch = trusted_scratch();
        let path = scratch.path().join("private");
        fs::create_dir(&path).unwrap();
        set_mode(&path, 0o700);
        assert_eq!(
            refusal(TrustedDir::open_private(&path, euid() + 1).unwrap_err()),
            UnsafeReason::WrongOwner {
                found: euid(),
                expected: euid() + 1
            }
        );
        // A link in place of the directory is refused as "not a directory":
        // opened with O_DIRECTORY|O_NOFOLLOW, the system answers ENOTDIR.
        let link = scratch.path().join("link");
        symlink(&path, &link).unwrap();
        assert_eq!(
            refusal(TrustedDir::open_private(&link, euid()).unwrap_err()),
            UnsafeReason::NotDirectory
        );
        let file = scratch.path().join("file");
        fs::write(&file, b"x").unwrap();
        assert_eq!(
            refusal(TrustedDir::open_private(&file, euid()).unwrap_err()),
            UnsafeReason::NotDirectory
        );
        assert!(
            TrustedDir::open_private(&scratch.path().join("missing"), euid())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn open_private_or_create_makes_a_missing_directory_with_mode_0700() {
        let scratch = trusted_scratch();
        let path = scratch.path().join("private");
        TrustedDir::open_private_or_create(&path, euid()).unwrap();
        assert_eq!(mode_of(&path), 0o700);
    }

    #[test]
    fn open_private_or_create_neither_repairs_nor_follows_what_is_there() {
        let scratch = trusted_scratch();
        let open = scratch.path().join("open");
        fs::create_dir(&open).unwrap();
        set_mode(&open, 0o755);
        assert!(TrustedDir::open_private_or_create(&open, euid()).is_err());
        assert_eq!(mode_of(&open), 0o755);
        let real = scratch.path().join("real");
        fs::create_dir(&real).unwrap();
        set_mode(&real, 0o700);
        let link = scratch.path().join("link");
        symlink(&real, &link).unwrap();
        assert!(TrustedDir::open_private_or_create(&link, euid()).is_err());
        assert_eq!(fs::read_dir(&real).unwrap().count(), 0);
        assert_eq!(mode_of(&real), 0o700);
    }

    #[test]
    fn open_private_or_create_does_not_create_the_parent() {
        let scratch = trusted_scratch();
        let path = scratch.path().join("absent").join("private");
        assert!(TrustedDir::open_private_or_create(&path, euid()).is_err());
        assert!(!scratch.path().join("absent").exists());
    }

    #[test]
    fn a_lock_file_of_a_directory_is_made_with_mode_0600_and_reused() {
        let scratch = trusted_scratch();
        let dir = TrustedDir::open(scratch.path(), euid()).unwrap().unwrap();
        dir.lock_file(OsStr::new("lock"), euid()).unwrap();
        assert_eq!(mode_of(&scratch.path().join("lock")), 0o600);
        dir.lock_file(OsStr::new("lock"), euid()).unwrap();
    }

    #[test]
    fn a_lock_file_of_a_directory_is_refused_when_it_is_not_trusted() {
        let scratch = trusted_scratch();
        let dir = TrustedDir::open(scratch.path(), euid()).unwrap().unwrap();
        fs::write(scratch.path().join("lock"), b"").unwrap();
        assert_eq!(
            refusal(dir.lock_file(OsStr::new("lock"), euid() + 1).unwrap_err()),
            UnsafeReason::WrongOwner {
                found: euid(),
                expected: euid() + 1
            }
        );
        symlink(
            scratch.path().join("elsewhere"),
            scratch.path().join("link"),
        )
        .unwrap();
        assert_eq!(
            refusal(dir.lock_file(OsStr::new("link"), euid()).unwrap_err()),
            UnsafeReason::Symlink
        );
        assert!(!scratch.path().join("elsewhere").exists());
        fs::create_dir(scratch.path().join("sub")).unwrap();
        assert!(dir.lock_file(OsStr::new("sub"), euid()).is_err());
    }
}

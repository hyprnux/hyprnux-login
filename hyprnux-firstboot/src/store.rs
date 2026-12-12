//! The state file and its lock, in a root-owned directory.
//!
//! Every file call is relative to the directory's descriptor, opened once, so
//! a path swapped under the engine cannot redirect a later call. A write is
//! crash-consistent: the new state goes to a temporary file, reaches the disk,
//! and replaces the old one by a rename, so a cut leaves either the old state
//! or the new one and never a mix.

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::atomic::{AtomicBool, Ordering};

use rustix::fs::{
    flock, fstat, fsync, openat, renameat, unlinkat, AtFlags, FileType, FlockOperation, Mode,
    OFlags, CWD,
};
use rustix::io::Errno;

use crate::error::{StoreError, UnsafeReason};
use crate::state::State;

/// The state file's name in the store directory.
const STATE_FILE: &str = "state.json";
/// The temporary file a write goes through before it replaces the state file.
const STATE_TEMP_FILE: &str = "state.json.tmp";
/// The lock file's name in the store directory.
const LOCK_FILE: &str = "lock";
/// The largest state file the engine reads, in bytes.
pub const STATE_MAX_BYTES: u64 = 64 * 1024;
/// The mode of the files the engine creates.
const FILE_MODE: u32 = 0o600;
/// The permission bits of the group and of others.
const GROUP_AND_OTHER_BITS: u32 = 0o077;

/// What a descriptor must be for the engine to trust it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    Directory,
    RegularFile,
}

/// The state store: a directory held open by its descriptor.
#[derive(Debug)]
pub struct Store {
    dir: OwnedFd,
    owner: u32,
    path: PathBuf,
    /// Makes the next flush of the directory fail, for the tests.
    #[cfg(test)]
    fail_next_dir_flush: AtomicBool,
}

/// Proof that the state lock is held. Dropping it releases the lock.
#[derive(Debug)]
pub struct Lock {
    /// Held for its `Drop`: closing the descriptor releases the `flock`.
    _file: OwnedFd,
}

impl Store {
    /// Opens the store directory `dir` and checks it: a directory, not a
    /// symbolic link, owned by `owner`, with no permission for the group or
    /// others. The directory is not created. The engine passes `0` (root) as
    /// `owner`.
    pub fn open(dir: &Path, owner: u32) -> Result<Store, StoreError> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let fd = openat(CWD, dir, flags, Mode::empty())
            .map_err(|errno| open_error(dir, errno, Expected::Directory))?;
        let meta = fstat(&fd).map_err(|errno| io_error(dir, errno))?;
        check_meta(dir, &Meta::from_stat(&meta), owner, Expected::Directory)?;
        Ok(Store {
            dir: fd,
            owner,
            path: dir.to_path_buf(),
            #[cfg(test)]
            fail_next_dir_flush: AtomicBool::new(false),
        })
    }

    /// The uid the store's files must belong to: the one given to
    /// [`Store::open`]. The other files the engine reads and writes in the
    /// same run are held to the same owner.
    pub fn owner(&self) -> u32 {
        self.owner
    }

    /// Reads the state file. `None` means there is no state file. A file that
    /// is not a regular file owned by the store's owner with no group or other
    /// permission, that exceeds [`STATE_MAX_BYTES`], or that does not hold a
    /// coherent state, is refused.
    pub fn read(&self) -> Result<Option<State>, StoreError> {
        let path = self.path.join(STATE_FILE);
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let fd = match openat(&self.dir, STATE_FILE, flags, Mode::empty()) {
            Ok(fd) => fd,
            Err(Errno::NOENT) => return Ok(None),
            Err(errno) => return Err(open_error(&path, errno, Expected::RegularFile)),
        };
        let meta = fstat(&fd).map_err(|errno| io_error(&path, errno))?;
        check_meta(
            &path,
            &Meta::from_stat(&meta),
            self.owner,
            Expected::RegularFile,
        )?;
        let mut bytes = Vec::new();
        File::from(fd)
            .take(STATE_MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|source| StoreError::Io {
                path: path.clone(),
                source,
            })?;
        if bytes.len() as u64 > STATE_MAX_BYTES {
            return Err(StoreError::TooLarge {
                path,
                limit: STATE_MAX_BYTES,
            });
        }
        let state = serde_json::from_slice(&bytes).map_err(|error| StoreError::Malformed {
            path,
            detail: error.to_string(),
        })?;
        Ok(Some(state))
    }

    /// Replaces the state file by `state`: written to a temporary file,
    /// flushed to the disk, renamed over the old file, then the directory is
    /// flushed. The caller shows it holds the store's lock (`_lock`): no write
    /// happens without it. A state that breaks its invariants is refused before
    /// anything is written. A failure leaves the previous state file
    /// untouched, except [`StoreError::FlushAfterRename`]: the new file is then
    /// in place, and only its rename may not survive a power cut.
    pub fn write(&self, _lock: &Lock, state: &State) -> Result<(), StoreError> {
        state.check().map_err(StoreError::Incoherent)?;
        let mut bytes = serde_json::to_vec_pretty(state).map_err(|error| StoreError::Io {
            path: self.path.join(STATE_FILE),
            source: error.into(),
        })?;
        bytes.push(b'\n');
        let result = self.write_through_temp_file(&bytes);
        if matches!(&result, Err(error) if !matches!(error, StoreError::FlushAfterRename { .. })) {
            // The write already failed and that error is the one to report; a
            // temporary file left behind is replaced by the next write. After
            // the rename there is none left.
            let _ = unlinkat(&self.dir, STATE_TEMP_FILE, AtFlags::empty());
        }
        result
    }

    /// Takes the exclusive lock of the store without waiting. [`StoreError::Busy`]
    /// means another holder has it. The lock is released when the returned
    /// value is dropped.
    pub fn lock(&self) -> Result<Lock, StoreError> {
        let path = self.path.join(LOCK_FILE);
        let flags = OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let fd = openat(&self.dir, LOCK_FILE, flags, Mode::from_raw_mode(FILE_MODE))
            .map_err(|errno| open_error(&path, errno, Expected::RegularFile))?;
        let meta = fstat(&fd).map_err(|errno| io_error(&path, errno))?;
        check_meta(
            &path,
            &Meta::from_stat(&meta),
            self.owner,
            Expected::RegularFile,
        )?;
        match flock(&fd, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(Lock { _file: fd }),
            Err(Errno::WOULDBLOCK) => Err(StoreError::Busy),
            Err(errno) => Err(io_error(&path, errno)),
        }
    }

    /// The write itself, without the cleanup of the temporary file.
    fn write_through_temp_file(&self, bytes: &[u8]) -> Result<(), StoreError> {
        let temp_path = self.path.join(STATE_TEMP_FILE);
        let state_path = self.path.join(STATE_FILE);
        let fd = self.create_temp_file()?;
        let mut file = File::from(fd);
        file.write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(|source| StoreError::Io {
                path: temp_path.clone(),
                source,
            })?;
        drop(file);
        renameat(&self.dir, STATE_TEMP_FILE, &self.dir, STATE_FILE)
            .map_err(|errno| io_error(&state_path, errno))?;
        self.flush_dir()
            .map_err(|errno| StoreError::FlushAfterRename {
                path: self.path.clone(),
                source: errno.into(),
            })
    }

    /// Flushes the store directory to the disk.
    fn flush_dir(&self) -> Result<(), Errno> {
        #[cfg(test)]
        if self.fail_next_dir_flush.swap(false, Ordering::SeqCst) {
            return Err(Errno::IO);
        }
        fsync(&self.dir)
    }

    /// Makes the next flush of the store directory fail with `EIO`, after the
    /// rename of a write: what a disk that fails at that moment does.
    #[cfg(test)]
    pub(crate) fn fail_next_dir_flush(&self) {
        self.fail_next_dir_flush.store(true, Ordering::SeqCst);
    }

    /// Creates the temporary file, exclusively. A file left by an earlier cut
    /// is removed and the creation retried once.
    fn create_temp_file(&self) -> Result<OwnedFd, StoreError> {
        let path = self.path.join(STATE_TEMP_FILE);
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let mode = Mode::from_raw_mode(FILE_MODE);
        let created = match openat(&self.dir, STATE_TEMP_FILE, flags, mode) {
            Err(Errno::EXIST) => {
                unlinkat(&self.dir, STATE_TEMP_FILE, AtFlags::empty())
                    .map_err(|errno| io_error(&path, errno))?;
                openat(&self.dir, STATE_TEMP_FILE, flags, mode)
            }
            other => other,
        };
        let fd = created.map_err(|errno| io_error(&path, errno))?;
        // The process umask may have cleared bits of the creation mode; the
        // file is meant to be exactly 0600.
        rustix::fs::fchmod(&fd, Mode::from_raw_mode(FILE_MODE))
            .map_err(|errno| io_error(&path, errno))?;
        Ok(fd)
    }
}

/// The part of a `stat` the trust check looks at.
#[derive(Debug, Clone, Copy)]
struct Meta {
    raw_mode: u32,
    uid: u32,
}

impl Meta {
    fn from_stat(stat: &rustix::fs::Stat) -> Meta {
        Meta {
            raw_mode: stat.st_mode,
            uid: stat.st_uid,
        }
    }
}

/// Checks that `meta` describes what `expected` says, owned by `owner`, with
/// no permission for the group or others. Pure.
fn check_meta(path: &Path, meta: &Meta, owner: u32, expected: Expected) -> Result<(), StoreError> {
    let unsafe_because = |reason| StoreError::Unsafe {
        path: path.to_path_buf(),
        reason,
    };
    let file_type = FileType::from_raw_mode(meta.raw_mode);
    match (expected, file_type) {
        (Expected::Directory, FileType::Directory) => {}
        (Expected::Directory, _) => return Err(unsafe_because(UnsafeReason::NotDirectory)),
        (Expected::RegularFile, FileType::RegularFile) => {}
        (Expected::RegularFile, _) => return Err(unsafe_because(UnsafeReason::NotRegularFile)),
    }
    if meta.uid != owner {
        return Err(unsafe_because(UnsafeReason::WrongOwner {
            found: meta.uid,
            expected: owner,
        }));
    }
    if meta.raw_mode & GROUP_AND_OTHER_BITS != 0 {
        return Err(unsafe_because(UnsafeReason::Permissions {
            mode: meta.raw_mode & 0o7777,
        }));
    }
    Ok(())
}

/// The error for a failed `open` of something that must be `expected`: a
/// symbolic link at the last component is a refusal, and so is a
/// non-directory where a directory was required; anything else is an I/O error.
fn open_error(path: &Path, errno: Errno, expected: Expected) -> StoreError {
    let reason = match (errno, expected) {
        (Errno::LOOP, _) => Some(UnsafeReason::Symlink),
        (Errno::NOTDIR, Expected::Directory) => Some(UnsafeReason::NotDirectory),
        _ => None,
    };
    match reason {
        Some(reason) => StoreError::Unsafe {
            path: path.to_path_buf(),
            reason,
        },
        None => io_error(path, errno),
    }
}

/// An I/O error carrying the path the call was made on.
fn io_error(path: &Path, errno: Errno) -> StoreError {
    StoreError::Io {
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
    use crate::state::{Phase, Step};
    use crate::validate::UserName;

    fn euid() -> u32 {
        rustix::process::geteuid().as_raw()
    }

    /// A scratch directory in the mode a real store directory has (0700);
    /// `tempfile` creates it with the process umask, which can leave it open.
    fn store_dir() -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        dir
    }

    fn open(dir: &TempDir) -> Store {
        Store::open(dir.path(), euid()).unwrap()
    }

    /// Writes `state` under the lock, which is released afterwards.
    fn write_locked(store: &Store, state: &State) -> Result<(), StoreError> {
        let lock = store.lock()?;
        store.write(&lock, state)
    }

    fn sample_state() -> State {
        State::fresh()
            .apply_step(Step::Language)
            .unwrap()
            .apply_step(Step::Keyboard)
            .unwrap()
            .begin_account(UserName::parse("ada").unwrap())
            .unwrap()
    }

    fn mode_of(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    #[test]
    fn the_store_reports_the_owner_it_was_opened_with() {
        let dir = store_dir();
        assert_eq!(open(&dir).owner(), euid());
    }

    #[test]
    fn an_absent_state_file_is_none() {
        let dir = store_dir();
        assert_eq!(open(&dir).read().unwrap(), None);
    }

    #[test]
    fn write_then_read_returns_the_same_state() {
        let dir = store_dir();
        let store = open(&dir);
        let state = sample_state();
        write_locked(&store, &state).unwrap();
        assert_eq!(store.read().unwrap(), Some(state));
    }

    #[test]
    fn a_later_write_replaces_the_earlier_state() {
        let dir = store_dir();
        let store = open(&dir);
        write_locked(&store, &State::fresh()).unwrap();
        let second = sample_state();
        write_locked(&store, &second).unwrap();
        assert_eq!(store.read().unwrap(), Some(second));
    }

    #[test]
    fn the_written_file_is_private_and_no_temporary_file_remains() {
        let dir = store_dir();
        let store = open(&dir);
        write_locked(&store, &sample_state()).unwrap();
        assert_eq!(mode_of(&dir.path().join(STATE_FILE)), 0o600);
        assert!(!dir.path().join(STATE_TEMP_FILE).exists());
    }

    #[test]
    fn the_written_file_has_the_documented_shape() {
        let dir = store_dir();
        let store = open(&dir);
        write_locked(&store, &sample_state()).unwrap();
        let text = fs::read_to_string(dir.path().join(STATE_FILE)).unwrap();
        assert!(text.ends_with('\n'));
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["version"], 1);
        assert_eq!(value["phase"], "pending-password");
        assert_eq!(value["user"], "ada");
    }

    #[test]
    fn a_stale_temporary_file_is_replaced() {
        let dir = store_dir();
        let store = open(&dir);
        let stale = dir.path().join(STATE_TEMP_FILE);
        fs::write(&stale, b"left by a cut").unwrap();
        write_locked(&store, &sample_state()).unwrap();
        assert_eq!(store.read().unwrap(), Some(sample_state()));
        assert!(!stale.exists());
    }

    #[test]
    fn a_stale_temporary_symlink_is_removed_not_followed() {
        let dir = store_dir();
        let store = open(&dir);
        let target = dir.path().join("target");
        fs::write(&target, b"keep me").unwrap();
        symlink(&target, dir.path().join(STATE_TEMP_FILE)).unwrap();
        write_locked(&store, &sample_state()).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"keep me");
        assert_eq!(store.read().unwrap(), Some(sample_state()));
    }

    #[test]
    fn a_cut_before_the_rename_leaves_the_old_state_readable() {
        let dir = store_dir();
        let store = open(&dir);
        let old = sample_state();
        write_locked(&store, &old).unwrap();
        // The cut: the temporary file was written, the rename never ran.
        fs::write(
            dir.path().join(STATE_TEMP_FILE),
            b"{\"version\":1,\"phase\":",
        )
        .unwrap();
        assert_eq!(store.read().unwrap(), Some(old));
    }

    #[test]
    fn a_failed_rename_removes_the_temporary_file() {
        let dir = store_dir();
        let store = open(&dir);
        // A directory in the place of the state file makes the rename fail
        // after the temporary file was fully written.
        fs::create_dir(dir.path().join(STATE_FILE)).unwrap();
        let error = write_locked(&store, &State::fresh()).unwrap_err();
        assert!(matches!(error, StoreError::Io { .. }), "{error:?}");
        assert!(!dir.path().join(STATE_TEMP_FILE).exists());
    }

    #[test]
    fn a_failed_flush_after_the_rename_keeps_the_new_state_and_says_so() {
        let dir = store_dir();
        let store = open(&dir);
        write_locked(&store, &State::fresh()).unwrap();
        store.fail_next_dir_flush();
        let error = write_locked(&store, &sample_state()).unwrap_err();
        assert!(
            matches!(error, StoreError::FlushAfterRename { .. }),
            "{error:?}"
        );
        assert_eq!(store.read().unwrap(), Some(sample_state()));
        assert!(!dir.path().join(STATE_TEMP_FILE).exists());
        // Only the next flush fails: the write after it goes through.
        write_locked(&store, &State::fresh()).unwrap();
        assert_eq!(store.read().unwrap(), Some(State::fresh()));
    }

    #[test]
    fn an_incoherent_state_is_refused_before_anything_is_written() {
        let dir = store_dir();
        let store = open(&dir);
        let bad = State::unchecked_for_tests(1, Phase::PendingPassword, None);
        let error = write_locked(&store, &bad).unwrap_err();
        assert!(matches!(error, StoreError::Incoherent(_)), "{error:?}");
        assert!(!dir.path().join(STATE_FILE).exists());
        assert!(!dir.path().join(STATE_TEMP_FILE).exists());
    }

    #[test]
    fn a_symlinked_state_file_is_refused() {
        let dir = store_dir();
        let store = open(&dir);
        let real = dir.path().join("real.json");
        fs::write(&real, serde_json::to_vec(&State::fresh()).unwrap()).unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
        symlink(&real, dir.path().join(STATE_FILE)).unwrap();
        match store.read().unwrap_err() {
            StoreError::Unsafe { reason, .. } => assert_eq!(reason, UnsafeReason::Symlink),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_dangling_symlinked_state_file_is_refused_not_absent() {
        let dir = store_dir();
        let store = open(&dir);
        symlink(dir.path().join("missing"), dir.path().join(STATE_FILE)).unwrap();
        match store.read().unwrap_err() {
            StoreError::Unsafe { reason, .. } => assert_eq!(reason, UnsafeReason::Symlink),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_state_file_readable_by_others_is_refused() {
        let dir = store_dir();
        let store = open(&dir);
        write_locked(&store, &State::fresh()).unwrap();
        let path = dir.path().join(STATE_FILE);
        for mode in [0o644, 0o640, 0o604, 0o660] {
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            match store.read().unwrap_err() {
                StoreError::Unsafe { reason, .. } => {
                    assert_eq!(reason, UnsafeReason::Permissions { mode }, "{mode:o}");
                }
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn a_store_directory_owned_by_another_user_is_refused() {
        let dir = store_dir();
        let other_owner = euid() + 1;
        match Store::open(dir.path(), other_owner).unwrap_err() {
            StoreError::Unsafe { reason, .. } => assert_eq!(
                reason,
                UnsafeReason::WrongOwner {
                    found: euid(),
                    expected: other_owner
                }
            ),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_state_file_that_is_a_directory_is_refused() {
        let dir = store_dir();
        let store = open(&dir);
        fs::create_dir(dir.path().join(STATE_FILE)).unwrap();
        match store.read().unwrap_err() {
            StoreError::Unsafe { reason, .. } => {
                assert_eq!(reason, UnsafeReason::NotRegularFile)
            }
            other => panic!("{other:?}"),
        }
    }

    fn write_private(dir: &TempDir, bytes: &[u8]) {
        let path = dir.path().join(STATE_FILE);
        fs::write(&path, bytes).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    #[test]
    fn the_size_limit_is_exact() {
        let dir = store_dir();
        let store = open(&dir);
        let limit = usize::try_from(STATE_MAX_BYTES).unwrap();
        // Valid JSON padded with trailing whitespace: exactly at the limit it
        // parses, one byte over it is refused for its size.
        let mut at_limit = serde_json::to_vec(&State::fresh()).unwrap();
        at_limit.resize(limit, b' ');
        write_private(&dir, &at_limit);
        assert_eq!(store.read().unwrap(), Some(State::fresh()));
        at_limit.push(b' ');
        write_private(&dir, &at_limit);
        match store.read().unwrap_err() {
            StoreError::TooLarge { limit: seen, .. } => assert_eq!(seen, STATE_MAX_BYTES),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn malformed_json_is_refused() {
        let dir = store_dir();
        let store = open(&dir);
        for text in [
            "",
            "not json",
            "{",
            "[]",
            "{\"version\":1}",
            "{\"version\":2,\"phase\":\"fresh\",\"user\":null,\"applied\":[]}",
            "{\"version\":1,\"phase\":\"fresh\",\"user\":\"ada\",\"applied\":[]}",
            "{\"version\":1,\"phase\":\"fresh\",\"user\":null,\"applied\":[],\"initramfs_keymap\":null}",
        ] {
            write_private(&dir, text.as_bytes());
            match store.read().unwrap_err() {
                StoreError::Malformed { .. } => {}
                other => panic!("{text}: {other:?}"),
            }
        }
    }

    #[test]
    fn invalid_utf8_is_refused() {
        let dir = store_dir();
        let store = open(&dir);
        write_private(&dir, &[0xff, 0xfe, 0x00]);
        assert!(matches!(
            store.read().unwrap_err(),
            StoreError::Malformed { .. }
        ));
    }

    #[test]
    fn a_store_directory_open_to_others_is_refused() {
        let dir = store_dir();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        match Store::open(dir.path(), euid()).unwrap_err() {
            StoreError::Unsafe { reason, .. } => {
                assert_eq!(reason, UnsafeReason::Permissions { mode: 0o755 })
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_store_directory_that_is_a_symlink_or_a_file_is_refused() {
        let dir = store_dir();
        let real = dir.path().join("real");
        fs::create_dir(&real).unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o700)).unwrap();
        let link = dir.path().join("link");
        symlink(&real, &link).unwrap();
        assert!(matches!(
            Store::open(&link, euid()).unwrap_err(),
            StoreError::Unsafe { .. }
        ));
        let file = dir.path().join("file");
        fs::write(&file, b"x").unwrap();
        match Store::open(&file, euid()).unwrap_err() {
            StoreError::Unsafe { reason, .. } => assert_eq!(reason, UnsafeReason::NotDirectory),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_missing_store_directory_is_an_io_error_naming_the_path() {
        let dir = store_dir();
        let missing = dir.path().join("missing");
        match Store::open(&missing, euid()).unwrap_err() {
            StoreError::Io { path, source } => {
                assert_eq!(path, missing);
                assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_second_lock_is_busy_until_the_first_is_dropped() {
        let dir = store_dir();
        let store = open(&dir);
        let first = store.lock().unwrap();
        assert!(matches!(store.lock().unwrap_err(), StoreError::Busy));
        let other_handle = open(&dir);
        assert!(matches!(other_handle.lock().unwrap_err(), StoreError::Busy));
        drop(first);
        let _second = lock_again(&store);
    }

    /// Takes the lock after its holder dropped it. A program that another test
    /// thread is starting holds a copy of the lock's file between its fork and
    /// its exec, so the lock can stay busy for that long.
    fn lock_again(store: &Store) -> Lock {
        for _ in 0..10_000 {
            match store.lock() {
                Err(StoreError::Busy) => std::thread::yield_now(),
                other => return other.unwrap(),
            }
        }
        panic!("the lock stayed busy after its holder dropped it");
    }

    #[test]
    fn the_lock_file_is_private() {
        let dir = store_dir();
        let store = open(&dir);
        let _lock = store.lock().unwrap();
        assert_eq!(mode_of(&dir.path().join(LOCK_FILE)), 0o600);
    }

    #[test]
    fn a_lock_file_open_to_others_is_refused() {
        let dir = store_dir();
        let store = open(&dir);
        let path = dir.path().join(LOCK_FILE);
        fs::write(&path, b"").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        match store.lock().unwrap_err() {
            StoreError::Unsafe { reason, .. } => {
                assert_eq!(reason, UnsafeReason::Permissions { mode: 0o644 })
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_symlinked_lock_file_is_refused() {
        let dir = store_dir();
        let store = open(&dir);
        symlink(dir.path().join("elsewhere"), dir.path().join(LOCK_FILE)).unwrap();
        match store.lock().unwrap_err() {
            StoreError::Unsafe { reason, .. } => assert_eq!(reason, UnsafeReason::Symlink),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn check_meta_applies_its_rules_in_order() {
        let path = Path::new("/x");
        let regular = 0o100_600;
        let directory = 0o040_700;
        let symlink_mode = 0o120_777;
        let meta = |raw_mode, uid| Meta { raw_mode, uid };
        assert!(check_meta(path, &meta(regular, 5), 5, Expected::RegularFile).is_ok());
        assert!(check_meta(path, &meta(directory, 5), 5, Expected::Directory).is_ok());
        let reason = |result: Result<(), StoreError>| match result.unwrap_err() {
            StoreError::Unsafe { reason, .. } => reason,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            reason(check_meta(
                path,
                &meta(directory, 5),
                5,
                Expected::RegularFile
            )),
            UnsafeReason::NotRegularFile
        );
        assert_eq!(
            reason(check_meta(path, &meta(regular, 5), 5, Expected::Directory)),
            UnsafeReason::NotDirectory
        );
        assert_eq!(
            reason(check_meta(
                path,
                &meta(symlink_mode, 5),
                5,
                Expected::RegularFile
            )),
            UnsafeReason::NotRegularFile
        );
        assert_eq!(
            reason(check_meta(
                path,
                &meta(regular, 6),
                5,
                Expected::RegularFile
            )),
            UnsafeReason::WrongOwner {
                found: 6,
                expected: 5
            }
        );
        assert_eq!(
            reason(check_meta(
                path,
                &meta(0o100_640, 5),
                5,
                Expected::RegularFile
            )),
            UnsafeReason::Permissions { mode: 0o640 }
        );
        assert_eq!(
            reason(check_meta(
                path,
                &meta(0o100_604, 5),
                5,
                Expected::RegularFile
            )),
            UnsafeReason::Permissions { mode: 0o604 }
        );
        // Owner is judged before the permission bits.
        assert_eq!(
            reason(check_meta(
                path,
                &meta(0o100_666, 6),
                5,
                Expected::RegularFile
            )),
            UnsafeReason::WrongOwner {
                found: 6,
                expected: 5
            }
        );
    }
}

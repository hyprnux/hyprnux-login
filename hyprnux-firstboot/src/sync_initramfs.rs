//! Keeping the initramfs images in step with the console file after the first
//! boot.
//!
//! The disk passphrase is typed at boot on the keyboard the console file inside
//! the image describes (`initramfs`). The assistant brings the images in step
//! once, at its disk step. A keyboard changed afterwards (`localectl`, which
//! rewrites `/etc/vconsole.conf`) would leave the images on the old one, so the
//! phrase would be typed on another keyboard than the one the user believes.
//! `sync_initramfs` is the one run that fixes that: a systemd path unit starts
//! it when the console file changes, and a pacman hook starts it after every
//! transaction that rebuilds an image.
//!
//! The run changes nothing until the first boot is over: the done marker must
//! be there and the arming flag must not. That is decided first, before the
//! lock, the marker or any program, so a machine that is being installed
//! (`pacstrap`, `arch-chroot` with a fresh `/run`) or that has not finished its
//! assistant sees no file made, no line written and no program run.
//!
//! Past that, the run is one critical section under an exclusive lock that only
//! this command takes: the marker of an unfinished update is written, the
//! images are made to carry the console file, compared again and, when the file
//! moved meanwhile, redone once, and the marker is removed. The lock makes the
//! second run of the unit and the pacman hook wait for the first (the engine
//! builds each image in a file of its own name, and two builds in it would
//! corrupt each other). It does not stop the `dracut` of the package hook,
//! which has no lock: the hook of this package runs after it in the same
//! transaction and brings the images back to the console file.
//!
//! The marker, `initramfs-stale` in the state directory, is written before
//! anything is built and removed only after the final comparison passed. A run
//! that fails or is cut leaves it, and the next boot starts the update again.
//!
//! No error carries a keymap, a path, a key file name or the output of a
//! program: see [`SyncError`].

use std::ffi::OsStr;
use std::os::fd::OwnedFd;
use std::path::Path;

use rustix::fs::{flock, statat, AtFlags, FileType, FlockOperation, Stat, CWD};
use rustix::io::Errno;

use crate::arm::FLAG_NAME;
use crate::collect::Env;
use crate::error::{FileError, InitramfsError, SyncError};
use crate::initramfs::{ensure_keymap, Ensured};
use crate::rootfs::TrustedDir;

/// The name of the marker of an update that did not end, in the state
/// directory.
pub const STALE_MARKER: &str = "initramfs-stale";
/// The name of the lock file, in the lock directory.
const LOCK_FILE: &str = "lock";
/// What the marker holds.
const MARKER_CONTENT: &[u8] = b"stale\n";

/// What a run did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The first boot is not over, or the wizard is armed: nothing was looked
    /// at, made or run.
    Inert,
    /// Every image already carried the console file.
    Current,
    /// At least one image was rebuilt to carry it.
    Rebuilt,
}

impl Outcome {
    /// The line for the journal, or `None` when the run has nothing to say: a
    /// machine that is current is not worth a line on every transaction of the
    /// package manager.
    pub fn journal_line(self) -> Option<&'static str> {
        match self {
            Outcome::Inert | Outcome::Current => None,
            Outcome::Rebuilt => Some("rebuilt: the initramfs images carry the console keyboard"),
        }
    }
}

/// The lock of the initramfs update, held until the value is dropped.
#[derive(Debug)]
pub struct InitramfsLock {
    _file: OwnedFd,
}

/// Brings the initramfs images in step with the console file, once the first
/// boot is over. `owner` is the uid the lock directory, the state directory and
/// the files the engine trusts must belong to (root, on a real system).
///
/// Nothing at all is done, and [`Outcome::Inert`] is returned, while the done
/// marker is missing or the arming flag is there. Otherwise the run takes the
/// lock (waiting for a holder), writes the marker of an unfinished update,
/// makes the images carry the console file, compares them again, redoes the
/// work once if the file moved during it, and removes the marker. On any
/// failure the marker stays and the lock is given back.
pub fn sync_initramfs(env: &Env<'_>, owner: u32) -> Result<Outcome, SyncError> {
    if !may_run(env, owner)? {
        return Ok(Outcome::Inert);
    }
    let _lock = match take_lock(&env.paths.initramfs_lock_dir, owner) {
        Ok(lock) => lock,
        Err(error) => {
            // Without the lock nothing can be built, so the update waits for
            // the next boot, whose run directory is new. The error to report
            // is the lock's; a marker that cannot be written is not.
            let _ = mark_unfinished(env, owner);
            return Err(error);
        }
    };
    mark_unfinished(env, owner)?;
    let outcome = sequence(&mut || ensure_keymap(env, owner))?;
    clear_marker(env, owner)?;
    Ok(outcome)
}

/// Takes the exclusive lock of the initramfs update, waiting for its holder.
/// The directory of the lock is made, mode 0700, when it is missing; one that
/// is there must be owned by `owner` with no permission bit for the group or
/// for others, and is neither repaired nor followed. A lock file that is a
/// link, or owned by another user, is refused.
pub fn take_lock(dir: &Path, owner: u32) -> Result<InitramfsLock, SyncError> {
    let file = open_lock_file(dir, owner)?;
    loop {
        match flock(&file, FlockOperation::LockExclusive) {
            Ok(()) => return Ok(InitramfsLock { _file: file }),
            Err(Errno::INTR) => {}
            Err(errno) => return Err(SyncError::Lock(errno.into())),
        }
    }
}

/// The lock file of the directory `dir`, which is made and checked first.
fn open_lock_file(dir: &Path, owner: u32) -> Result<OwnedFd, SyncError> {
    let dir = TrustedDir::open_private_or_create(dir, owner).map_err(SyncError::LockDir)?;
    dir.lock_file(OsStr::new(LOCK_FILE), owner)
        .map_err(SyncError::LockDir)
}

/// The lock without waiting: `None` when another holder has it. Only the tests
/// need to ask without blocking.
#[cfg(test)]
fn try_take_lock(dir: &Path, owner: u32) -> Result<Option<InitramfsLock>, SyncError> {
    let file = open_lock_file(dir, owner)?;
    match flock(&file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(InitramfsLock { _file: file })),
        Err(Errno::WOULDBLOCK) => Ok(None),
        Err(errno) => Err(SyncError::Lock(errno.into())),
    }
}

/// Whether the run may do anything: the done marker is a regular file owned by
/// `owner`, and the arming flag is absent in any form.
fn may_run(env: &Env<'_>, owner: u32) -> Result<bool, SyncError> {
    let marker = lstat(&env.paths.marker).map_err(SyncError::Gate)?;
    let done = marker.is_some_and(|stat| {
        FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile && stat.st_uid == owner
    });
    if !done {
        return Ok(false);
    }
    let flag = lstat(&env.paths.run_dir.join(FLAG_NAME)).map_err(SyncError::Gate)?;
    Ok(flag.is_none())
}

/// What `path` is, without following a link: `None` when nothing is there, or
/// when a directory on the way is not a directory, so nothing can be.
fn lstat(path: &Path) -> Result<Option<Stat>, FileError> {
    match statat(CWD, path, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => Ok(Some(stat)),
        Err(Errno::NOENT | Errno::NOTDIR) => Ok(None),
        Err(errno) => Err(FileError::Io {
            path: path.to_path_buf(),
            source: errno.into(),
        }),
    }
}

/// Writes the marker of an update that did not end, in the state directory,
/// which is made (mode 0700) when it is missing. The end of the setup writes it
/// too, before the done marker (`finish`, or the arming step recording a
/// complete account), and so does the arming step when it writes a missing done
/// marker again, so that the next start of the resume unit brings the images in
/// step.
pub(crate) fn mark_unfinished(env: &Env<'_>, owner: u32) -> Result<(), SyncError> {
    let dir = TrustedDir::open_private_or_create(&env.paths.state_dir, owner)
        .map_err(SyncError::Marker)?;
    dir.publish(OsStr::new(STALE_MARKER), MARKER_CONTENT)
        .map_err(SyncError::Marker)
}

/// Removes the marker once the images were compared and found to carry the
/// console file. A state directory that is not there has no marker to remove.
fn clear_marker(env: &Env<'_>, owner: u32) -> Result<(), SyncError> {
    let Some(dir) =
        TrustedDir::open_private(&env.paths.state_dir, owner).map_err(SyncError::Marker)?
    else {
        return Ok(());
    };
    dir.remove(OsStr::new(STALE_MARKER))
        .and_then(|()| dir.flush())
        .map_err(SyncError::Marker)
}

/// The calls of the run, as the rule of three: one call, the comparison, and,
/// when the comparison had to rebuild (the console file moved during the first
/// call), one more that must find nothing to do. There is no fourth call.
fn sequence(
    ensure: &mut dyn FnMut() -> Result<Ensured, InitramfsError>,
) -> Result<Outcome, SyncError> {
    let first = ensure()?;
    let second = ensure()?;
    let mut rebuilt = first == Ensured::Rebuilt;
    if second == Ensured::Rebuilt {
        rebuilt = true;
        if ensure()? != Ensured::Current {
            return Err(SyncError::Changed);
        }
    }
    Ok(if rebuilt {
        Outcome::Rebuilt
    } else {
        Outcome::Current
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::fs;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc};
    use std::thread;
    use std::time::Duration;

    use super::*;
    use crate::collect::fixtures::{euid, set_mode, Tree};
    use crate::error::{Fault, UnsafeReason};
    use crate::initramfs::fixtures::{write_images, write_kernel, HEALTHY_MODULES};
    use crate::initramfs::{LTS_IMAGE, MAIN_IMAGE};
    use crate::process::fake::{exit, FakeRunner};
    use crate::process::{Call, Output, Program};

    /// The keymap the console file has in the tests, and the one a stale image
    /// has; none of the names is a substring of a word of an error text.
    const TARGET: &str = "KEYMAP=fr-latin9\n";
    const STALE: &str = "KEYMAP=us-acentos\n";
    const MOVED: &str = "KEYMAP=de-latin1-nodeadkeys\n";
    const MOVED_AGAIN: &str = "KEYMAP=es-deadtilde\n";
    /// The words that must never appear in the text of an error.
    const NEVER_IN_AN_ERROR: [&str; 10] = [
        "fr-latin9",
        "us-acentos",
        "de-latin1",
        "es-dead",
        "initramfs-linux",
        ".img",
        ".key",
        "vconsole",
        "/etc/",
        "/boot/",
    ];

    // The machine: what the programs answer and do.

    /// What a call found when it was answered, in order.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Seen {
        program: Program,
        marker_there: bool,
    }

    struct Machine {
        vconsole: PathBuf,
        marker: PathBuf,
        /// How many images `dracut` was asked to build.
        builds: usize,
        /// The exit code of `dracut`.
        dracut_exit: i32,
        /// The text the console file gets right after the build with that
        /// number copied it, as a change made while the build ran.
        rewrites: BTreeMap<usize, &'static str>,
        seen: Vec<Seen>,
        /// Set while a holder of the lock must still be holding it: a program
        /// that runs then ran without the lock.
        lock_held: Option<Arc<AtomicBool>>,
    }

    impl Machine {
        fn answer(&mut self, call: &Call) -> Result<Output, crate::error::ProcessError> {
            if let Some(held) = &self.lock_held {
                assert!(
                    !held.load(Ordering::SeqCst),
                    "a program ran while the lock was held by another"
                );
            }
            self.seen.push(Seen {
                program: call.program(),
                marker_there: self.marker.exists(),
            });
            let args: Vec<&str> = call.args().iter().map(String::as_str).collect();
            match (call.program(), args.as_slice()) {
                (Program::Lsinitrd, ["-f", "etc/vconsole.conf", image]) => {
                    exit(0, &fs::read_to_string(image).unwrap())
                }
                (Program::Lsinitrd, ["-m", _image]) => exit(0, HEALTHY_MODULES),
                (Program::Dracut, ["--force", "--hostonly", "--kver", _kver, temp]) => {
                    self.builds += 1;
                    if self.dracut_exit != 0 {
                        fs::write(temp, b"a partial image").unwrap();
                        return exit(self.dracut_exit, "");
                    }
                    fs::write(temp, fs::read_to_string(&self.vconsole).unwrap()).unwrap();
                    if let Some(text) = self.rewrites.get(&self.builds) {
                        fs::write(&self.vconsole, text).unwrap();
                    }
                    exit(0, "")
                }
                other => panic!("an unexpected call: {other:?}"),
            }
        }
    }

    struct Bench {
        tree: Tree,
        machine: Rc<RefCell<Machine>>,
        runner: FakeRunner,
    }

    impl Bench {
        /// A machine whose first boot is over, whose console file is `TARGET`
        /// and whose two images carry `images`.
        fn new(images: &str) -> Bench {
            let tree = Tree::new();
            write_images(&tree);
            write_kernel(&tree);
            tree.write_file(&tree.paths.vconsole, TARGET, 0o644);
            for name in [MAIN_IMAGE, LTS_IMAGE] {
                fs::write(tree.paths.boot.join(name), images).unwrap();
            }
            finish_first_boot(&tree);
            let machine = Rc::new(RefCell::new(Machine {
                vconsole: tree.paths.vconsole.clone(),
                marker: tree.paths.state_dir.join(STALE_MARKER),
                builds: 0,
                dracut_exit: 0,
                rewrites: BTreeMap::new(),
                seen: Vec::new(),
                lock_held: None,
            }));
            let shared = Rc::clone(&machine);
            let runner = FakeRunner::new(move |call| shared.borrow_mut().answer(call));
            Bench {
                tree,
                machine,
                runner,
            }
        }

        fn stale() -> Bench {
            Bench::new(STALE)
        }

        fn current() -> Bench {
            Bench::new(TARGET)
        }

        fn run(&self) -> Result<Outcome, SyncError> {
            sync_initramfs(&self.tree.env(&self.runner), euid())
        }

        fn marker(&self) -> PathBuf {
            self.tree.paths.state_dir.join(STALE_MARKER)
        }

        fn image(&self, name: &str) -> String {
            fs::read_to_string(self.tree.paths.boot.join(name)).unwrap()
        }

        fn builds(&self) -> usize {
            self.machine.borrow().builds
        }

        fn programs(&self) -> Vec<Program> {
            self.machine
                .borrow()
                .seen
                .iter()
                .map(|seen| seen.program)
                .collect()
        }
    }

    /// Writes the done marker as the engine does.
    fn finish_first_boot(tree: &Tree) {
        fs::create_dir_all(tree.paths.marker.parent().unwrap()).unwrap();
        tree.write_file(&tree.paths.marker, "done\n", 0o644);
    }

    fn arm(tree: &Tree) {
        fs::create_dir_all(&tree.paths.run_dir).unwrap();
        tree.write_file(&tree.paths.run_dir.join(FLAG_NAME), "armed\n", 0o644);
    }

    /// A runner that fails the test if any program is run.
    fn no_program() -> FakeRunner {
        FakeRunner::new(|call| panic!("no program may run: {call:?}"))
    }

    fn refusal(error: SyncError) -> UnsafeReason {
        match error {
            SyncError::LockDir(FileError::Unsafe { reason, .. }) => reason,
            other => panic!("{other:?}"),
        }
    }

    fn mode_of(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    // T6, T4: the run is inert until the first boot is over.

    /// Whether `sync_initramfs` over `tree` was inert, and that it then made
    /// nothing: no lock directory, no marker, no program.
    fn assert_inert(tree: &Tree, owner: u32) {
        let runner = no_program();
        let outcome = sync_initramfs(&tree.env(&runner), owner).unwrap();
        assert_eq!(outcome, Outcome::Inert);
        assert!(!tree.paths.initramfs_lock_dir.exists());
        assert!(!tree.paths.state_dir.join(STALE_MARKER).exists());
        assert_eq!(outcome.journal_line(), None);
    }

    #[test]
    fn a_machine_whose_first_boot_is_not_over_is_left_alone() {
        let tree = Tree::new();
        assert_inert(&tree, euid());
    }

    #[test]
    fn a_fresh_run_directory_is_inert_and_makes_nothing() {
        // `pacstrap` and `arch-chroot` of a system under installation: no
        // marker, no `/run` content at all.
        let tree = Tree::new();
        fs::remove_dir_all(tree.root().join("run")).unwrap();
        assert_inert(&tree, euid());
        assert!(!tree.root().join("run").exists());
    }

    #[test]
    fn an_armed_machine_is_left_alone_even_with_the_marker() {
        let tree = Tree::new();
        finish_first_boot(&tree);
        arm(&tree);
        assert_inert(&tree, euid());
    }

    #[test]
    fn the_arming_flag_counts_in_any_form() {
        let tree = Tree::new();
        finish_first_boot(&tree);
        fs::create_dir_all(&tree.paths.run_dir).unwrap();
        let flag = tree.paths.run_dir.join(FLAG_NAME);
        symlink(tree.root().join("nowhere"), &flag).unwrap();
        assert_inert(&tree, euid());
        fs::remove_file(&flag).unwrap();
        fs::create_dir(&flag).unwrap();
        assert_inert(&tree, euid());
    }

    #[test]
    fn only_a_finished_and_unarmed_machine_may_run() {
        for (done, armed, may) in [
            (false, false, false),
            (false, true, false),
            (true, true, false),
            (true, false, true),
        ] {
            let tree = Tree::new();
            if done {
                finish_first_boot(&tree);
            }
            if armed {
                arm(&tree);
            }
            let runner = no_program();
            let verdict = may_run(&tree.env(&runner), euid()).unwrap();
            assert_eq!(verdict, may, "done {done}, armed {armed}");
        }
    }

    #[test]
    fn a_done_marker_that_is_not_a_regular_file_of_the_owner_is_not_done() {
        // The same refusals as the other files the engine trusts: a link, a
        // directory and a file of another owner are not the record the
        // engine wrote.
        let tree = Tree::new();
        let marker = &tree.paths.marker;
        fs::create_dir_all(marker.parent().unwrap()).unwrap();
        let runner = no_program();
        let env = tree.env(&runner);

        fs::create_dir(marker).unwrap();
        assert!(!may_run(&env, euid()).unwrap(), "a directory");
        fs::remove_dir(marker).unwrap();

        let real = tree.root().join("real-marker");
        fs::write(&real, "done\n").unwrap();
        symlink(&real, marker).unwrap();
        assert!(!may_run(&env, euid()).unwrap(), "a link to a file");
        fs::remove_file(marker).unwrap();

        tree.write_file(marker, "done\n", 0o644);
        assert!(may_run(&env, euid()).unwrap(), "the file the engine writes");
        assert!(!may_run(&env, euid() + 1).unwrap(), "another owner");
    }

    #[test]
    fn a_done_marker_whose_directory_is_a_file_is_not_done() {
        let tree = Tree::new();
        let dir = tree.paths.marker.parent().unwrap();
        fs::write(dir, "not a directory").unwrap();
        let runner = no_program();
        assert!(!may_run(&tree.env(&runner), euid()).unwrap());
    }

    // T1: the lock.

    fn lock_dir(tree: &Tree) -> PathBuf {
        tree.paths.initramfs_lock_dir.clone()
    }

    #[test]
    fn the_lock_makes_its_directory_with_mode_0700_and_its_file_with_mode_0600() {
        let tree = Tree::new();
        let dir = lock_dir(&tree);
        let _lock = take_lock(&dir, euid()).unwrap();
        assert_eq!(mode_of(&dir), 0o700);
        assert_eq!(mode_of(&dir.join("lock")), 0o600);
    }

    #[test]
    fn a_second_holder_waits_for_the_first() {
        let tree = Tree::new();
        let dir = lock_dir(&tree);
        let first = take_lock(&dir, euid()).unwrap();
        let (sender, receiver) = mpsc::channel();
        let waiter = {
            let dir = dir.clone();
            thread::spawn(move || {
                let lock = take_lock(&dir, euid()).unwrap();
                sender.send(()).unwrap();
                drop(lock);
            })
        };
        assert_eq!(
            receiver.recv_timeout(Duration::from_millis(300)),
            Err(mpsc::RecvTimeoutError::Timeout),
            "the second holder took the lock while the first held it"
        );
        drop(first);
        receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("the second holder never got the lock");
        waiter.join().unwrap();
    }

    #[test]
    fn the_lock_is_given_back_when_its_holder_is_dropped() {
        let tree = Tree::new();
        let dir = lock_dir(&tree);
        let held = take_lock(&dir, euid()).unwrap();
        assert!(try_take_lock(&dir, euid()).unwrap().is_none());
        drop(held);
        assert!(try_take_lock(&dir, euid()).unwrap().is_some());
    }

    #[test]
    fn a_lock_directory_open_to_the_group_or_to_others_is_refused_and_left_as_it_is() {
        let tree = Tree::new();
        let dir = lock_dir(&tree);
        fs::create_dir(&dir).unwrap();
        for mode in [0o750, 0o705, 0o755, 0o770, 0o777, 0o701] {
            set_mode(&dir, mode);
            assert_eq!(
                refusal(take_lock(&dir, euid()).unwrap_err()),
                UnsafeReason::Permissions { mode },
                "{mode:o}"
            );
            assert_eq!(mode_of(&dir), mode, "repaired");
            assert!(!dir.join("lock").exists(), "{mode:o}");
        }
    }

    #[test]
    fn a_lock_directory_of_another_owner_is_refused() {
        let tree = Tree::new();
        let dir = lock_dir(&tree);
        fs::create_dir(&dir).unwrap();
        set_mode(&dir, 0o700);
        assert_eq!(
            refusal(take_lock(&dir, euid() + 1).unwrap_err()),
            UnsafeReason::WrongOwner {
                found: euid(),
                expected: euid() + 1
            }
        );
        assert!(!dir.join("lock").exists());
    }

    #[test]
    fn a_lock_directory_that_is_a_link_is_refused_and_not_followed() {
        let tree = Tree::new();
        let dir = lock_dir(&tree);
        let target = tree.root().join("elsewhere");
        fs::create_dir(&target).unwrap();
        set_mode(&target, 0o700);
        symlink(&target, &dir).unwrap();
        // Opened with O_DIRECTORY|O_NOFOLLOW, a link answers ENOTDIR.
        assert_eq!(
            refusal(take_lock(&dir, euid()).unwrap_err()),
            UnsafeReason::NotDirectory
        );
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    }

    #[test]
    fn a_lock_file_that_is_a_link_is_refused_and_not_followed() {
        let tree = Tree::new();
        let dir = lock_dir(&tree);
        fs::create_dir(&dir).unwrap();
        set_mode(&dir, 0o700);
        let target = tree.root().join("elsewhere");
        symlink(&target, dir.join("lock")).unwrap();
        assert_eq!(
            refusal(take_lock(&dir, euid()).unwrap_err()),
            UnsafeReason::Symlink
        );
        assert!(!target.exists());
    }

    #[test]
    fn a_missing_run_directory_gives_an_error_and_makes_nothing() {
        let tree = Tree::new();
        fs::remove_dir_all(tree.root().join("run")).unwrap();
        assert!(take_lock(&lock_dir(&tree), euid()).is_err());
        assert!(!tree.root().join("run").exists());
    }

    #[test]
    fn the_run_gives_the_lock_back_on_success_and_on_every_failure() {
        let dir_of = |bench: &Bench| lock_dir(&bench.tree);
        let current = Bench::current();
        current.run().unwrap();
        assert!(try_take_lock(&dir_of(&current), euid()).unwrap().is_some());

        let failing = Bench::stale();
        failing.machine.borrow_mut().dracut_exit = 1;
        failing.run().unwrap_err();
        assert!(try_take_lock(&dir_of(&failing), euid()).unwrap().is_some());
    }

    #[test]
    fn a_run_waits_for_the_holder_and_runs_no_program_before_it_has_the_lock() {
        let bench = Bench::stale();
        let held = Arc::new(AtomicBool::new(true));
        bench.machine.borrow_mut().lock_held = Some(Arc::clone(&held));
        let dir = lock_dir(&bench.tree);
        let (sender, receiver) = mpsc::channel();
        let holder = {
            let held = Arc::clone(&held);
            thread::spawn(move || {
                let lock = take_lock(&dir, euid()).unwrap();
                sender.send(()).unwrap();
                thread::sleep(Duration::from_millis(300));
                held.store(false, Ordering::SeqCst);
                drop(lock);
            })
        };
        receiver.recv().unwrap();
        // Blocks until the holder lets go; the machine panics if a program
        // ran before.
        assert_eq!(bench.run().unwrap(), Outcome::Rebuilt);
        assert!(!held.load(Ordering::SeqCst));
        holder.join().unwrap();
    }

    // T2: the sequence.

    /// Runs `sequence` over the scripted answers and returns its result and
    /// how many calls it made.
    fn scripted(
        answers: Vec<Result<Ensured, InitramfsError>>,
    ) -> (Result<Outcome, SyncError>, usize) {
        let mut answers = answers.into_iter();
        let mut calls = 0;
        let result = sequence(&mut || {
            calls += 1;
            answers.next().expect("more calls than answers")
        });
        (result, calls)
    }

    use Ensured::{Current, Rebuilt};

    #[test]
    fn a_machine_that_is_current_takes_two_calls() {
        let (result, calls) = scripted(vec![Ok(Current), Ok(Current)]);
        assert_eq!(result.unwrap(), Outcome::Current);
        assert_eq!(calls, 2);
    }

    #[test]
    fn a_rebuild_is_compared_once_and_ends_there() {
        let (result, calls) = scripted(vec![Ok(Rebuilt), Ok(Current)]);
        assert_eq!(result.unwrap(), Outcome::Rebuilt);
        assert_eq!(calls, 2);
    }

    #[test]
    fn a_comparison_that_has_to_rebuild_is_followed_by_one_call_that_finds_nothing() {
        for first in [Current, Rebuilt] {
            let (result, calls) = scripted(vec![Ok(first), Ok(Rebuilt), Ok(Current)]);
            assert_eq!(result.unwrap(), Outcome::Rebuilt);
            assert_eq!(calls, 3);
        }
    }

    #[test]
    fn a_third_call_that_rebuilds_again_is_the_failure_and_there_is_no_fourth() {
        for first in [Current, Rebuilt] {
            let (result, calls) = scripted(vec![Ok(first), Ok(Rebuilt), Ok(Rebuilt)]);
            assert!(matches!(result.unwrap_err(), SyncError::Changed));
            assert_eq!(calls, 3);
        }
    }

    #[test]
    fn an_error_of_any_call_ends_the_run_with_that_error_and_no_further_call() {
        let boom = || InitramfsError::KeyStillInImage;
        let cases: [(Vec<Result<Ensured, InitramfsError>>, usize); 3] = [
            (vec![Err(boom())], 1),
            (vec![Ok(Rebuilt), Err(boom())], 2),
            (vec![Ok(Current), Ok(Rebuilt), Err(boom())], 3),
        ];
        for (answers, expected) in cases {
            let (result, calls) = scripted(answers);
            assert!(matches!(
                result.unwrap_err(),
                SyncError::Initramfs(InitramfsError::KeyStillInImage)
            ));
            assert_eq!(calls, expected);
        }
    }

    #[test]
    fn the_images_of_a_current_machine_are_read_twice_and_never_built() {
        let bench = Bench::current();
        assert_eq!(bench.run().unwrap(), Outcome::Current);
        assert_eq!(bench.builds(), 0);
        let reads = bench
            .programs()
            .into_iter()
            .filter(|program| *program == Program::Lsinitrd)
            .count();
        assert_eq!(reads, 4, "two images, two calls");
    }

    #[test]
    fn stale_images_are_rebuilt_once_and_carry_the_console_file() {
        let bench = Bench::stale();
        assert_eq!(bench.run().unwrap(), Outcome::Rebuilt);
        assert_eq!(bench.builds(), 2);
        assert_eq!(bench.image(MAIN_IMAGE), TARGET);
        assert_eq!(bench.image(LTS_IMAGE), TARGET);
        assert!(!bench
            .tree
            .paths
            .boot
            .join(format!("{MAIN_IMAGE}.hyprnux-new"))
            .exists());
    }

    #[test]
    fn a_console_file_that_changes_during_the_build_is_picked_up_by_the_second_call() {
        let bench = Bench::stale();
        // The last image of the first call is built, then the file moves.
        bench.machine.borrow_mut().rewrites.insert(2, MOVED);
        assert_eq!(bench.run().unwrap(), Outcome::Rebuilt);
        assert_eq!(bench.builds(), 4, "two images, built twice");
        assert_eq!(bench.image(MAIN_IMAGE), MOVED);
        assert_eq!(bench.image(LTS_IMAGE), MOVED);
        assert!(!bench.marker().exists());
    }

    #[test]
    fn a_console_file_that_keeps_changing_fails_after_exactly_three_calls() {
        let bench = Bench::stale();
        {
            let mut machine = bench.machine.borrow_mut();
            machine.rewrites.insert(2, MOVED);
            machine.rewrites.insert(4, MOVED_AGAIN);
        }
        let error = bench.run().unwrap_err();
        assert!(matches!(error, SyncError::Changed), "{error:?}");
        assert_eq!(bench.builds(), 6, "two images, three calls, no fourth");
        assert!(bench.marker().exists(), "the update is not over");
    }

    #[test]
    fn a_build_that_fails_leaves_the_live_images_and_no_new_file() {
        let bench = Bench::stale();
        bench.machine.borrow_mut().dracut_exit = 1;
        let error = bench.run().unwrap_err();
        assert!(matches!(
            error,
            SyncError::Initramfs(InitramfsError::ProgramFailed {
                program: Program::Dracut,
                code: 1
            })
        ));
        assert_eq!(bench.image(MAIN_IMAGE), STALE);
        assert_eq!(bench.image(LTS_IMAGE), STALE);
        assert!(!bench
            .tree
            .paths
            .boot
            .join(format!("{MAIN_IMAGE}.hyprnux-new"))
            .exists());
    }

    #[test]
    fn no_error_names_a_keymap_a_path_or_a_key() {
        let root = Bench::stale().tree.root().display().to_string();
        let mut texts = Vec::new();

        let failing = Bench::stale();
        failing.machine.borrow_mut().dracut_exit = 1;
        texts.push(failing.run().unwrap_err().to_string());

        let moving = Bench::stale();
        {
            let mut machine = moving.machine.borrow_mut();
            machine.rewrites.insert(2, MOVED);
            machine.rewrites.insert(4, MOVED_AGAIN);
        }
        texts.push(moving.run().unwrap_err().to_string());

        let no_kernel = Bench::stale();
        fs::remove_dir_all(&no_kernel.tree.paths.modules).unwrap();
        texts.push(no_kernel.run().unwrap_err().to_string());

        let locked = Bench::stale();
        let dir = lock_dir(&locked.tree);
        fs::create_dir(&dir).unwrap();
        set_mode(&dir, 0o755);
        texts.push(locked.run().unwrap_err().to_string());

        let open_state = Bench::stale();
        set_mode(&open_state.tree.paths.state_dir, 0o755);
        texts.push(open_state.run().unwrap_err().to_string());

        for text in &texts {
            assert!(!text.contains(&root), "{text}");
            for word in NEVER_IN_AN_ERROR {
                assert!(!text.contains(word), "{word} in {text}");
            }
        }
        // The fixed reason is kept: the text is not empty of information.
        assert!(texts[2].contains(Fault::NoKernel.name()), "{}", texts[2]);
    }

    // T3: the marker of an unfinished update.

    #[test]
    fn the_marker_is_written_before_anything_is_built_and_removed_after_a_good_run() {
        let bench = Bench::stale();
        assert_eq!(bench.run().unwrap(), Outcome::Rebuilt);
        let machine = bench.machine.borrow();
        assert!(!machine.seen.is_empty());
        assert!(
            machine.seen.iter().all(|seen| seen.marker_there),
            "a program ran while the marker was not there: {:?}",
            machine.seen
        );
        drop(machine);
        assert!(!bench.marker().exists());
    }

    #[test]
    fn a_current_machine_leaves_no_marker_either() {
        let bench = Bench::current();
        assert_eq!(bench.run().unwrap(), Outcome::Current);
        assert!(bench
            .machine
            .borrow()
            .seen
            .iter()
            .all(|seen| seen.marker_there));
        assert!(!bench.marker().exists());
    }

    #[test]
    fn the_marker_stays_when_the_run_fails() {
        let bench = Bench::stale();
        bench.machine.borrow_mut().dracut_exit = 1;
        bench.run().unwrap_err();
        assert!(bench.marker().exists());

        let bench = Bench::stale();
        fs::remove_file(bench.tree.paths.boot.join(MAIN_IMAGE)).unwrap();
        bench.run().unwrap_err();
        assert!(bench.marker().exists(), "an image that is missing");
    }

    #[test]
    fn the_marker_stays_when_the_lock_cannot_be_taken() {
        let bench = Bench::stale();
        let dir = lock_dir(&bench.tree);
        fs::create_dir(&dir).unwrap();
        set_mode(&dir, 0o755);
        bench.run().unwrap_err();
        assert!(bench.marker().exists());
        assert!(bench.programs().is_empty(), "nothing ran without the lock");
    }

    #[test]
    fn a_marker_from_an_earlier_run_does_not_stop_the_run_and_is_removed_by_a_good_one() {
        let bench = Bench::stale();
        bench.tree.write_file(&bench.marker(), "stale\n", 0o644);
        assert_eq!(bench.run().unwrap(), Outcome::Rebuilt);
        assert!(!bench.marker().exists());
    }

    #[test]
    fn a_state_directory_open_to_others_is_refused_before_anything_runs() {
        let bench = Bench::stale();
        set_mode(&bench.tree.paths.state_dir, 0o755);
        let error = bench.run().unwrap_err();
        assert!(matches!(error, SyncError::Marker(_)), "{error:?}");
        assert!(bench.programs().is_empty());
    }

    #[test]
    fn a_missing_state_directory_is_made_private_for_the_marker() {
        let bench = Bench::stale();
        fs::remove_dir(&bench.tree.paths.state_dir).unwrap();
        assert_eq!(bench.run().unwrap(), Outcome::Rebuilt);
        assert_eq!(mode_of(&bench.tree.paths.state_dir), 0o700);
        assert!(!bench.marker().exists());
    }

    #[test]
    fn rebuilt_is_the_one_outcome_with_a_line() {
        assert_eq!(Outcome::Inert.journal_line(), None);
        assert_eq!(Outcome::Current.journal_line(), None);
        let line = Outcome::Rebuilt.journal_line().unwrap();
        assert!(!line.contains('\n'));
        for word in NEVER_IN_AN_ERROR {
            assert!(!line.contains(word));
        }
    }

    // The console file is the run's input and never its output: the path unit
    // starts the next run when the file changes, so a run that wrote it would
    // start itself again for ever. The one place the engine's run reads it is
    // `console_settings` (initramfs.rs), through `rootfs::read_root_text`.

    /// What the system can tell of `path`: inode, size, mode, modification
    /// time and text. A write, a replacement or a new mode shows in one of them.
    fn fingerprint(path: &Path) -> (u64, u64, u32, i64, i64, String) {
        use std::os::unix::fs::MetadataExt;
        let meta = fs::metadata(path).unwrap();
        (
            meta.ino(),
            meta.size(),
            meta.mode(),
            meta.mtime(),
            meta.mtime_nsec(),
            fs::read_to_string(path).unwrap(),
        )
    }

    /// Puts the modification time of `path` long ago, so that a later write
    /// cannot leave it as it was.
    fn long_ago(path: &Path) {
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_000_000))
            .unwrap();
    }

    fn bench_for(case: &str) -> Bench {
        let bench = Bench::stale();
        match case {
            "images current" => return Bench::current(),
            "images rebuilt" => {}
            "build fails" => bench.machine.borrow_mut().dracut_exit = 1,
            "first boot not over" => fs::remove_file(&bench.tree.paths.marker).unwrap(),
            "armed" => arm(&bench.tree),
            "lock directory refused" => {
                fs::create_dir(lock_dir(&bench.tree)).unwrap();
                set_mode(&lock_dir(&bench.tree), 0o777);
            }
            other => panic!("no such case: {other}"),
        }
        bench
    }

    #[test]
    fn a_run_never_writes_the_console_file_whatever_its_outcome() {
        for case in [
            "images current",
            "images rebuilt",
            "build fails",
            "first boot not over",
            "armed",
            "lock directory refused",
        ] {
            let bench = bench_for(case);
            let console = bench.tree.paths.vconsole.clone();
            long_ago(&console);
            let before = fingerprint(&console);
            let _ = bench.run();
            assert_eq!(fingerprint(&console), before, "{case}");
        }
    }

    // Several saves of the console file in a row: the path unit starts one run
    // at a time, and a run builds an image only when it does not carry the file.

    #[test]
    fn several_saves_before_a_run_cost_one_build_per_image_and_end_in_the_last_one() {
        let saves = [
            STALE,
            MOVED,
            MOVED_AGAIN,
            "KEYMAP=cz-qwertz\n",
            "KEYMAP=pl2\n",
        ];
        let bench = Bench::current();
        for text in saves {
            bench
                .tree
                .write_file(&bench.tree.paths.vconsole, text, 0o644);
        }
        assert_eq!(bench.run().unwrap(), Outcome::Rebuilt);
        assert_eq!(bench.builds(), 2, "one per image, not one per save");
        assert_eq!(bench.image(MAIN_IMAGE), "KEYMAP=pl2\n");
        assert_eq!(bench.image(LTS_IMAGE), "KEYMAP=pl2\n");
        assert!(!bench.marker().exists());
    }

    #[test]
    fn a_run_after_each_of_several_saves_builds_the_images_again_only_for_a_new_text() {
        let saves = [
            STALE,
            MOVED,
            MOVED_AGAIN,
            "KEYMAP=cz-qwertz\n",
            "KEYMAP=pl2\n",
        ];
        let bench = Bench::current();
        for (index, text) in saves.into_iter().enumerate() {
            bench
                .tree
                .write_file(&bench.tree.paths.vconsole, text, 0o644);
            assert_eq!(bench.run().unwrap(), Outcome::Rebuilt, "{text}");
            assert_eq!(bench.builds(), 2 * (index + 1), "{text}");
            // The same text saved again is a run with nothing to do.
            bench
                .tree
                .write_file(&bench.tree.paths.vconsole, text, 0o644);
            assert_eq!(bench.run().unwrap(), Outcome::Current, "{text} again");
            assert_eq!(bench.builds(), 2 * (index + 1), "{text} again");
        }
        assert_eq!(bench.image(MAIN_IMAGE), "KEYMAP=pl2\n");
        assert_eq!(bench.image(LTS_IMAGE), "KEYMAP=pl2\n");
        assert!(!bench.marker().exists());
    }

    #[test]
    fn a_run_that_gives_up_on_a_file_that_keeps_moving_is_finished_by_the_next_one() {
        let bench = Bench::stale();
        {
            let mut machine = bench.machine.borrow_mut();
            machine.rewrites.insert(2, MOVED);
            machine.rewrites.insert(4, MOVED_AGAIN);
        }
        assert!(matches!(bench.run().unwrap_err(), SyncError::Changed));
        assert_eq!(bench.builds(), 6, "the bound: three calls over two images");
        assert!(bench.marker().exists(), "left for the next boot or save");
        // The file has stopped moving: the next run finds the images on it.
        assert_eq!(bench.run().unwrap(), Outcome::Current);
        assert_eq!(bench.builds(), 6, "nothing more to build");
        assert_eq!(bench.image(MAIN_IMAGE), MOVED_AGAIN);
        assert_eq!(bench.image(LTS_IMAGE), MOVED_AGAIN);
        assert!(!bench.marker().exists());
    }
}

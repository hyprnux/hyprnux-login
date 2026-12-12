//! The facts the arming gate looks at, established from the machine: whether
//! it is the live ISO, whether the done marker exists, which human accounts
//! it has and what the engine's state file says.
//!
//! A fact that cannot be established is reported as such, with the reason in
//! a diagnostic, and never guessed: the gate closes on it.

use std::fmt::Display;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::accounts::collect_accounts;
use crate::error::FileError;
use crate::gate::{Facts, Unknown};
use crate::pam::Pam;
use crate::process::Runner;
use crate::rootfs;
use crate::store::{Lock, Store};

/// The directory of the state store.
const STATE_DIR: &str = "/var/lib/hyprnux-firstboot";
/// The directory of the flag and the socket, which only root can write.
const RUN_DIR: &str = "/run/hyprnux-firstboot";
/// The directory of the lock that keeps two runs of the initramfs update from
/// building the same image, which only root can write.
const INITRAMFS_LOCK_DIR: &str = "/run/hyprnux-initramfs";
/// The marker the first boot leaves when it is over.
const DONE_MARKER: &str = "/etc/hyprnux/.first-boot-done";
/// The login definitions, which give the range of the human accounts.
const LOGIN_DEFS: &str = "/etc/login.defs";
/// The lock file that `useradd` and `passwd` take before they change the
/// password database.
const PWD_LOCK: &str = "/etc/.pwd.lock";
/// The record the installer leaves for the wizard to fill its questions in.
const INSTALL_RECORD: &str = "/etc/hyprnux/first-boot.json";
/// The list of the locales the C library can generate.
const SUPPORTED_LOCALES: &str = "/usr/share/i18n/SUPPORTED";
/// The list of the locales `locale-gen` generates.
const LOCALE_GEN: &str = "/etc/locale.gen";
/// The keyboard rules' list of layouts and variants with their descriptions.
const XKB_RULES: &str = "/usr/share/X11/xkb/rules/base.lst";
/// The time zone database: one file per zone, named after it.
const ZONEINFO_DIR: &str = "/usr/share/zoneinfo";
/// The list of the login shells, which `pam_shells` checks a login against.
const SHELLS: &str = "/etc/shells";
/// The table of the encrypted devices.
const CRYPTTAB: &str = "/etc/crypttab";
/// The fish shell.
const FISH: &str = "/usr/bin/fish";
/// The directory of the system's configuration, which holds the account
/// databases (`passwd`, `shadow`, `group`, `gshadow`).
const ETC_DIR: &str = "/etc";
/// The directory the home directories are made in: the base directory `useradd`
/// uses when it is not given another.
const HOMES_DIR: &str = "/home";
/// The directory of the mailboxes when `login.defs` names none (`MAIL_DIR`):
/// where `useradd` makes the mailbox of an account and `userdel --remove`
/// deletes it.
const MAIL_SPOOL_DIR: &str = "/var/spool/mail";
/// The directory of the installed kernels.
const MODULES_DIR: &str = "/usr/lib/modules";
/// The boot partition, where the initramfs images are.
const BOOT_DIR: &str = "/boot";
/// The console configuration, which holds the console keymap.
const VCONSOLE: &str = "/etc/vconsole.conf";
/// The directory of the key files that open an encrypted device by its name,
/// where the installer leaves the temporary key of each volume.
const KEY_DIR: &str = "/etc/cryptsetup-keys.d";
/// The `dracut` configuration the installer writes so that the initramfs
/// images carry the temporary keys.
const DRACUT_KEY_CONF: &str = "/etc/dracut.conf.d/90-hyprnux-firstboot-key.conf";
/// The program that builds the initramfs images. The package lists dracut as
/// an optional dependency: the engine refuses the steps that need it when it
/// is not installed.
const DRACUT: &str = "/usr/bin/dracut";
/// The program that lists the files of an initramfs image, from the same
/// package as `dracut`.
const LSINITRD: &str = "/usr/bin/lsinitrd";
/// The command line the kernel was started with.
const CMDLINE: &str = "/proc/cmdline";
/// The kernel's list of the active swap areas.
const SWAPS: &str = "/proc/swaps";
/// The kernel's list of the mounts of the process: the block device that holds
/// a mount comes from its last field.
const MOUNTINFO: &str = "/proc/self/mountinfo";
/// The hibernation file the installer makes.
const SWAP_FILE: &str = "/swap/swapfile";
/// rEFInd's configuration when it has the whole disk: its folder is on the
/// boot partition, which the installed system mounts at `/boot`.
const REFIND_CONF_WHOLE_DISK: &str = "/boot/EFI/refind/refind.conf";
/// rEFInd's configuration when it shares the machine's ESP, which the
/// installed system mounts at `/efi`.
const REFIND_CONF_SHARED_ESP: &str = "/efi/EFI/refind/refind.conf";
/// The copy of rEFInd the installer leaves at the firmware's fallback path on
/// a whole disk, which starts when the firmware has no entry for rEFInd. It
/// reads the copy of the configuration beside it.
const REFIND_CONF_FALLBACK: &str = "/boot/EFI/BOOT/refind.conf";
/// The hibernation device the kernel resumes from, as `major:minor`.
const RESUME_DEVICE: &str = "/sys/power/resume";
/// The directory the live ISO's initramfs leaves.
const ARCHISO_DIR: &str = "/run/archiso";
/// The most bytes read from the kernel command line.
pub(crate) const CMDLINE_MAX_BYTES: u64 = 64 * 1024;
/// The words of the kernel command line that only a live ISO has, by prefix.
const ARCHISO_CMDLINE_PREFIXES: [&str; 2] = ["archisobasedir=", "archisodevice="];

/// Where the engine finds what it looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// The directory of the state store.
    pub state_dir: PathBuf,
    /// The directory of the flag that says a wizard is armed.
    pub run_dir: PathBuf,
    /// The directory of the lock the initramfs update takes.
    pub initramfs_lock_dir: PathBuf,
    /// The marker the first boot leaves when it is over.
    pub marker: PathBuf,
    /// The login definitions.
    pub login_defs: PathBuf,
    /// The password database lock file.
    pub pwd_lock: PathBuf,
    /// The kernel command line.
    pub cmdline: PathBuf,
    /// The kernel's list of the active swap areas.
    pub swaps: PathBuf,
    /// The kernel's list of the mounts, which names the block device that holds
    /// the hibernation file.
    pub mountinfo: PathBuf,
    /// The hibernation file.
    pub swap_file: PathBuf,
    /// rEFInd's configuration on a whole disk.
    pub refind_conf_whole_disk: PathBuf,
    /// rEFInd's configuration on a shared ESP.
    pub refind_conf_shared_esp: PathBuf,
    /// The copy of rEFInd's configuration at the firmware's fallback path of a
    /// whole disk.
    pub refind_conf_fallback: PathBuf,
    /// The kernel's hibernation device, as `major:minor`.
    pub resume_device: PathBuf,
    /// The directory only a live ISO has.
    pub archiso_dir: PathBuf,
    /// The record the installer leaves for the wizard.
    pub record: PathBuf,
    /// The list of the locales that can be generated.
    pub supported_locales: PathBuf,
    /// The list of the locales that are generated.
    pub locale_gen: PathBuf,
    /// The keyboard rules that describe layouts and variants.
    pub xkb_rules: PathBuf,
    /// The time zone database, which gives each zone's offset from UTC.
    pub zoneinfo: PathBuf,
    /// The list of the login shells.
    pub shells: PathBuf,
    /// The fish shell.
    pub fish: PathBuf,
    /// The table of the encrypted devices.
    pub crypttab: PathBuf,
    /// The installed kernels: one directory per kernel version.
    pub modules: PathBuf,
    /// The boot partition, where the initramfs images are.
    pub boot: PathBuf,
    /// The console configuration, which holds the console keymap.
    pub vconsole: PathBuf,
    /// The directory that holds the account databases.
    pub etc: PathBuf,
    /// The directory the home directories are made in.
    pub homes: PathBuf,
    /// The directory of the mailboxes when `login.defs` names none
    /// (`MAIL_DIR`).
    pub mail_spool: PathBuf,
    /// The root of the machine, which a path named in one of its files is
    /// under.
    pub root: PathBuf,
    /// The directory of the key files named after the encrypted devices, which
    /// holds the temporary key of each volume.
    pub key_dir: PathBuf,
    /// The `dracut` configuration that puts the temporary keys in the
    /// initramfs images.
    pub dracut_key_conf: PathBuf,
    /// The program that builds the initramfs images, looked at before it is
    /// needed: it is an optional dependency.
    pub dracut: PathBuf,
    /// The program that lists the files of an initramfs image.
    pub lsinitrd: PathBuf,
}

impl Paths {
    /// The places of the running system. There is no way to redirect them in
    /// a build that ships.
    pub fn system() -> Paths {
        Paths {
            state_dir: PathBuf::from(STATE_DIR),
            run_dir: PathBuf::from(RUN_DIR),
            initramfs_lock_dir: PathBuf::from(INITRAMFS_LOCK_DIR),
            marker: PathBuf::from(DONE_MARKER),
            login_defs: PathBuf::from(LOGIN_DEFS),
            pwd_lock: PathBuf::from(PWD_LOCK),
            cmdline: PathBuf::from(CMDLINE),
            swaps: PathBuf::from(SWAPS),
            mountinfo: PathBuf::from(MOUNTINFO),
            swap_file: PathBuf::from(SWAP_FILE),
            refind_conf_whole_disk: PathBuf::from(REFIND_CONF_WHOLE_DISK),
            refind_conf_shared_esp: PathBuf::from(REFIND_CONF_SHARED_ESP),
            refind_conf_fallback: PathBuf::from(REFIND_CONF_FALLBACK),
            resume_device: PathBuf::from(RESUME_DEVICE),
            archiso_dir: PathBuf::from(ARCHISO_DIR),
            record: PathBuf::from(INSTALL_RECORD),
            supported_locales: PathBuf::from(SUPPORTED_LOCALES),
            locale_gen: PathBuf::from(LOCALE_GEN),
            xkb_rules: PathBuf::from(XKB_RULES),
            zoneinfo: PathBuf::from(ZONEINFO_DIR),
            shells: PathBuf::from(SHELLS),
            fish: PathBuf::from(FISH),
            crypttab: PathBuf::from(CRYPTTAB),
            modules: PathBuf::from(MODULES_DIR),
            boot: PathBuf::from(BOOT_DIR),
            vconsole: PathBuf::from(VCONSOLE),
            etc: PathBuf::from(ETC_DIR),
            homes: PathBuf::from(HOMES_DIR),
            mail_spool: PathBuf::from(MAIL_SPOOL_DIR),
            root: PathBuf::from("/"),
            key_dir: PathBuf::from(KEY_DIR),
            dracut_key_conf: PathBuf::from(DRACUT_KEY_CONF),
            dracut: PathBuf::from(DRACUT),
            lsinitrd: PathBuf::from(LSINITRD),
        }
    }

    /// The same places under `root`, for the tests.
    #[cfg(test)]
    pub(crate) fn under(root: &Path) -> Paths {
        Paths {
            state_dir: root.join("var/lib/hyprnux-firstboot"),
            run_dir: root.join("run/hyprnux-firstboot"),
            initramfs_lock_dir: root.join("run/hyprnux-initramfs"),
            marker: root.join("etc/hyprnux/.first-boot-done"),
            login_defs: root.join("etc/login.defs"),
            pwd_lock: root.join("etc/.pwd.lock"),
            cmdline: root.join("proc/cmdline"),
            swaps: root.join("proc/swaps"),
            mountinfo: root.join("proc/self/mountinfo"),
            swap_file: root.join("swap/swapfile"),
            refind_conf_whole_disk: root.join("boot/EFI/refind/refind.conf"),
            refind_conf_shared_esp: root.join("efi/EFI/refind/refind.conf"),
            refind_conf_fallback: root.join("boot/EFI/BOOT/refind.conf"),
            resume_device: root.join("sys/power/resume"),
            archiso_dir: root.join("run/archiso"),
            record: root.join("etc/hyprnux/first-boot.json"),
            supported_locales: root.join("usr/share/i18n/SUPPORTED"),
            locale_gen: root.join("etc/locale.gen"),
            xkb_rules: root.join("usr/share/X11/xkb/rules/base.lst"),
            zoneinfo: root.join("usr/share/zoneinfo"),
            shells: root.join("etc/shells"),
            fish: root.join("usr/bin/fish"),
            crypttab: root.join("etc/crypttab"),
            modules: root.join("usr/lib/modules"),
            boot: root.join("boot"),
            vconsole: root.join("etc/vconsole.conf"),
            etc: root.join("etc"),
            homes: root.join("home"),
            mail_spool: root.join("var/spool/mail"),
            root: root.to_path_buf(),
            key_dir: root.join("etc/cryptsetup-keys.d"),
            dracut_key_conf: root.join("etc/dracut.conf.d/90-hyprnux-firstboot-key.conf"),
            dracut: root.join("usr/bin/dracut"),
            lsinitrd: root.join("usr/bin/lsinitrd"),
        }
    }
}

/// What the engine works against: where things are, what runs programs, what
/// checks and sets passwords and where it says, while it works, that a step
/// begins.
pub struct Env<'a> {
    /// Where the engine finds what it looks at.
    pub paths: Paths,
    /// Runs the programs of the closed set.
    pub runner: &'a dyn Runner,
    /// What checks and sets passwords.
    pub pam: &'a dyn Pam,
    /// Writes one line to the journal at once, while an operation runs: the
    /// disk steps use it to say that each begins, before its effect. A line is
    /// a fixed text, which the type makes the compiler's guarantee: a value of
    /// a request or of the machine cannot be given to it.
    pub note: &'a dyn Fn(&'static str),
}

/// The note of an environment that says nothing: the tests, and the commands
/// that run no step worth a line.
pub fn ignore_note(_line: &str) {}

/// A fact that could not be established, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The fact that is unknown.
    pub fact: Unknown,
    /// The error's own text: it names paths and programs, and never the
    /// output of a program, a password hash or a name from a listing.
    pub detail: String,
}

/// The facts and, for each one that is unknown, the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collected {
    /// What the gate decides from.
    pub facts: Facts,
    /// One entry per unknown fact, in the order the facts are established.
    pub problems: Vec<Problem>,
}

/// Establishes the four facts. `lock` shows that the caller holds the state
/// lock, which `collect_accounts` also needs; the owner the files must have is
/// the store's.
pub fn collect(env: &Env<'_>, store: &Store, lock: &Lock) -> Collected {
    let mut problems = Vec::new();
    let live_iso = establish(Unknown::LiveIso, probe_live_iso(&env.paths), &mut problems);
    let done_marker = establish(
        Unknown::DoneMarker,
        path_exists(&env.paths.marker),
        &mut problems,
    );
    let accounts = establish(
        Unknown::Accounts,
        collect_accounts(env, store.owner(), lock),
        &mut problems,
    );
    let state = establish(Unknown::State, store.read(), &mut problems);
    Collected {
        facts: Facts {
            live_iso,
            done_marker,
            accounts,
            state,
        },
        problems,
    }
}

/// Turns the result of looking for `fact` into the gate's form, noting the
/// reason when it failed.
fn establish<T, E: Display>(
    fact: Unknown,
    result: Result<T, E>,
    problems: &mut Vec<Problem>,
) -> Result<T, Unknown> {
    result.map_err(|error| {
        problems.push(Problem {
            fact,
            detail: error.to_string(),
        });
        fact
    })
}

/// Whether the system is the live ISO: its kernel command line has an archiso
/// word, or the directory its initramfs leaves exists (in any form: the gate
/// closes when in doubt). Either one is enough; the answer is "no" only when
/// both were looked at and neither shows it.
fn probe_live_iso(paths: &Paths) -> Result<bool, FileError> {
    let archiso_dir = path_exists(&paths.archiso_dir);
    if matches!(archiso_dir, Ok(true)) {
        return Ok(true);
    }
    let cmdline = rootfs::read_text(&paths.cmdline, CMDLINE_MAX_BYTES)?;
    if names_archiso(&cmdline) {
        return Ok(true);
    }
    archiso_dir
}

/// Whether a word of the kernel command line starts like an archiso one.
fn names_archiso(cmdline: &str) -> bool {
    cmdline.split_whitespace().any(|word| {
        ARCHISO_CMDLINE_PREFIXES
            .iter()
            .any(|prefix| word.starts_with(*prefix))
    })
}

/// Whether anything exists at `path`, a symbolic link, a directory or a file
/// alike and a dangling link too. Only a missing path is "no": any other
/// error leaves the question open.
pub(crate) fn path_exists(path: &Path) -> Result<bool, FileError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(FileError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// What the tests of this module and of the ones that use it share.
#[cfg(test)]
pub(crate) mod fixtures {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use tempfile::TempDir;

    use super::{ignore_note, Env, Paths};
    use crate::pam::{Pam, NO_PAM};
    use crate::process::Runner;
    use crate::store::Store;

    /// The uid of the test process: the owner the files in the scratch tree
    /// have, which stands for root.
    pub(crate) fn euid() -> u32 {
        rustix::process::geteuid().as_raw()
    }

    /// Keeps the tests that start a real program apart from the tests that
    /// have a scratch tree. A program that one test thread starts holds, between
    /// its fork and its exec, a copy of every file the process has open at that
    /// moment, among them the state lock of another test's tree: the lock then
    /// stays busy after its holder dropped it, and the next operation of that
    /// test finds the store busy. A tree holds the gate shared for as long as it
    /// lives; the tests that start a program hold it exclusively.
    pub(crate) mod spawn_gate {
        use std::cell::{Cell, RefCell};
        use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

        static GATE: RwLock<()> = RwLock::new(());

        thread_local! {
            /// How many trees of this thread hold the gate.
            static SHARED: Cell<usize> = const { Cell::new(0) };
            /// The shared hold itself: the first tree of the thread takes it
            /// and the last gives it back, whatever order they are dropped in.
            static HOLD: RefCell<Option<RwLockReadGuard<'static, ()>>> =
                const { RefCell::new(None) };
        }

        /// One tree's share of the gate. A thread that already holds the gate
        /// does not take it again: with a writer waiting, a second shared hold
        /// would wait for the writer, which waits for the first.
        pub(crate) struct Shared(());

        /// Holds the gate shared until the returned value is dropped.
        pub(crate) fn shared() -> Shared {
            let first = SHARED.with(|held| {
                held.set(held.get() + 1);
                held.get() == 1
            });
            if first {
                let guard = GATE.read().unwrap_or_else(PoisonError::into_inner);
                HOLD.with(|hold| *hold.borrow_mut() = Some(guard));
            }
            Shared(())
        }

        impl Drop for Shared {
            fn drop(&mut self) {
                let last = SHARED.with(|held| {
                    held.set(held.get() - 1);
                    held.get() == 0
                });
                if last {
                    drop(HOLD.with(|hold| hold.borrow_mut().take()));
                }
            }
        }

        /// Holds the gate exclusively until the returned guard is dropped. No
        /// tree exists while it is held.
        pub(crate) fn exclusive() -> RwLockWriteGuard<'static, ()> {
            GATE.write().unwrap_or_else(PoisonError::into_inner)
        }
    }

    /// A scratch tree with the layout of the machine's root: the parents the
    /// engine does not create, and the state directory in the mode it has.
    pub(crate) struct Tree {
        dir: TempDir,
        pub(crate) paths: Paths,
        _gate: spawn_gate::Shared,
    }

    impl Tree {
        /// A tree with its state directory and the two programs of dracut
        /// (empty files, never run: the tests run programs through a fake
        /// runner), and without any other file.
        pub(crate) fn new() -> Tree {
            let gate = spawn_gate::shared();
            let dir = tempfile::tempdir().unwrap();
            let paths = Paths::under(dir.path());
            for parent in ["etc", "run", "var/lib", "proc"] {
                fs::create_dir_all(dir.path().join(parent)).unwrap();
            }
            fs::create_dir(&paths.state_dir).unwrap();
            set_mode(&paths.state_dir, 0o700);
            // dracut is installed, as on every machine the ISO installs; the
            // tests of a machine without it remove these two.
            fs::create_dir_all(paths.dracut.parent().unwrap()).unwrap();
            for program in [&paths.dracut, &paths.lsinitrd] {
                fs::write(program, "").unwrap();
                set_mode(program, 0o755);
            }
            Tree {
                dir,
                paths,
                _gate: gate,
            }
        }

        /// The tree's root.
        pub(crate) fn root(&self) -> &Path {
            self.dir.path()
        }

        /// An environment over the tree that runs programs through `runner`
        /// and has no PAM.
        pub(crate) fn env<'a>(&self, runner: &'a dyn Runner) -> Env<'a> {
            Env {
                paths: self.paths.clone(),
                runner,
                pam: &NO_PAM,
                note: &ignore_note,
            }
        }

        /// An environment over the tree that runs programs through `runner`
        /// and checks and sets passwords through `pam`.
        pub(crate) fn env_with<'a>(&self, runner: &'a dyn Runner, pam: &'a dyn Pam) -> Env<'a> {
            Env {
                paths: self.paths.clone(),
                runner,
                pam,
                note: &ignore_note,
            }
        }

        /// Opens the state store as its owner, which is the test process.
        pub(crate) fn open_store(&self) -> Store {
            Store::open(&self.paths.state_dir, euid()).unwrap()
        }

        /// Writes `text` to `path` with `mode`.
        pub(crate) fn write_file(&self, path: &Path, text: &str, mode: u32) {
            fs::write(path, text).unwrap();
            set_mode(path, mode);
        }
    }

    /// Sets the permission bits of `path`.
    pub(crate) fn set_mode(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::fixtures::{euid, set_mode, Tree};
    use super::*;
    use crate::accounts::fixtures::Machine;
    use crate::gate::{evaluate, Reason, Verdict};
    use crate::process::Program;
    use crate::state::State;
    use crate::validate::UserName;

    fn collect_in(tree: &Tree, machine: &Machine) -> Collected {
        let runner = machine.runner();
        let env = tree.env(&runner);
        let store = tree.open_store();
        let lock = store.lock().unwrap();
        collect(&env, &store, &lock)
    }

    /// A tree whose kernel command line says `cmdline`.
    fn tree_with_cmdline(cmdline: &str) -> Tree {
        let tree = Tree::new();
        tree.write_file(&tree.paths.cmdline, cmdline, 0o444);
        tree
    }

    fn live_iso_of(tree: &Tree) -> Result<bool, Unknown> {
        collect_in(tree, &Machine::empty()).facts.live_iso
    }

    #[test]
    fn the_system_paths_are_the_documented_ones() {
        let paths = Paths::system();
        assert_eq!(paths.state_dir, Path::new("/var/lib/hyprnux-firstboot"));
        assert_eq!(paths.run_dir, Path::new("/run/hyprnux-firstboot"));
        assert_eq!(
            paths.initramfs_lock_dir,
            Path::new("/run/hyprnux-initramfs")
        );
        assert_eq!(paths.marker, Path::new("/etc/hyprnux/.first-boot-done"));
        assert_eq!(paths.login_defs, Path::new("/etc/login.defs"));
        assert_eq!(paths.pwd_lock, Path::new("/etc/.pwd.lock"));
        assert_eq!(paths.cmdline, Path::new("/proc/cmdline"));
        assert_eq!(paths.swaps, Path::new("/proc/swaps"));
        assert_eq!(paths.mountinfo, Path::new("/proc/self/mountinfo"));
        assert_eq!(paths.swap_file, Path::new("/swap/swapfile"));
        assert_eq!(
            paths.refind_conf_whole_disk,
            Path::new("/boot/EFI/refind/refind.conf")
        );
        assert_eq!(
            paths.refind_conf_shared_esp,
            Path::new("/efi/EFI/refind/refind.conf")
        );
        assert_eq!(
            paths.refind_conf_fallback,
            Path::new("/boot/EFI/BOOT/refind.conf")
        );
        assert_eq!(paths.resume_device, Path::new("/sys/power/resume"));
        assert_eq!(paths.archiso_dir, Path::new("/run/archiso"));
        assert_eq!(paths.record, Path::new("/etc/hyprnux/first-boot.json"));
        assert_eq!(
            paths.supported_locales,
            Path::new("/usr/share/i18n/SUPPORTED")
        );
        assert_eq!(paths.locale_gen, Path::new("/etc/locale.gen"));
        assert_eq!(
            paths.xkb_rules,
            Path::new("/usr/share/X11/xkb/rules/base.lst")
        );
        assert_eq!(paths.shells, Path::new("/etc/shells"));
        assert_eq!(paths.fish, Path::new("/usr/bin/fish"));
        assert_eq!(paths.crypttab, Path::new("/etc/crypttab"));
        assert_eq!(paths.modules, Path::new("/usr/lib/modules"));
        assert_eq!(paths.boot, Path::new("/boot"));
        assert_eq!(paths.vconsole, Path::new("/etc/vconsole.conf"));
        assert_eq!(paths.etc, Path::new("/etc"));
        assert_eq!(paths.homes, Path::new("/home"));
        assert_eq!(paths.mail_spool, Path::new("/var/spool/mail"));
        assert_eq!(paths.root, Path::new("/"));
        assert_eq!(paths.key_dir, Path::new("/etc/cryptsetup-keys.d"));
        assert_eq!(
            paths.dracut_key_conf,
            Path::new("/etc/dracut.conf.d/90-hyprnux-firstboot-key.conf")
        );
        assert_eq!(paths.dracut, Path::new(Program::Dracut.path()));
        assert_eq!(paths.lsinitrd, Path::new(Program::Lsinitrd.path()));
    }

    #[test]
    fn the_test_paths_are_the_system_paths_under_the_root() {
        let root = Path::new("/scratch");
        let system = Paths::system();
        let under = Paths::under(root);
        assert_eq!(
            under.record,
            root.join(system.record.strip_prefix("/").unwrap())
        );
        let hibernation = [
            (&under.swaps, &system.swaps),
            (&under.mountinfo, &system.mountinfo),
            (&under.swap_file, &system.swap_file),
            (
                &under.refind_conf_whole_disk,
                &system.refind_conf_whole_disk,
            ),
            (
                &under.refind_conf_shared_esp,
                &system.refind_conf_shared_esp,
            ),
            (&under.refind_conf_fallback, &system.refind_conf_fallback),
            (&under.resume_device, &system.resume_device),
        ];
        for (moved, real) in hibernation {
            assert_eq!(*moved, root.join(real.strip_prefix("/").unwrap()));
        }
        assert_eq!(
            under.initramfs_lock_dir,
            root.join(system.initramfs_lock_dir.strip_prefix("/").unwrap())
        );
        assert_eq!(
            under.supported_locales,
            root.join(system.supported_locales.strip_prefix("/").unwrap())
        );
        assert_eq!(
            under.locale_gen,
            root.join(system.locale_gen.strip_prefix("/").unwrap())
        );
        assert_eq!(
            under.xkb_rules,
            root.join(system.xkb_rules.strip_prefix("/").unwrap())
        );
        assert_eq!(
            under.shells,
            root.join(system.shells.strip_prefix("/").unwrap())
        );
        assert_eq!(
            under.fish,
            root.join(system.fish.strip_prefix("/").unwrap())
        );
        assert_eq!(
            under.crypttab,
            root.join(system.crypttab.strip_prefix("/").unwrap())
        );
        assert_eq!(
            under.modules,
            root.join(system.modules.strip_prefix("/").unwrap())
        );
        assert_eq!(
            under.boot,
            root.join(system.boot.strip_prefix("/").unwrap())
        );
        assert_eq!(
            under.vconsole,
            root.join(system.vconsole.strip_prefix("/").unwrap())
        );
        assert_eq!(under.etc, root.join(system.etc.strip_prefix("/").unwrap()));
        assert_eq!(
            under.homes,
            root.join(system.homes.strip_prefix("/").unwrap())
        );
        assert_eq!(
            under.mail_spool,
            root.join(system.mail_spool.strip_prefix("/").unwrap())
        );
        assert_eq!(under.root, root);
        assert_eq!(
            under.key_dir,
            root.join(system.key_dir.strip_prefix("/").unwrap())
        );
        assert_eq!(
            under.dracut_key_conf,
            root.join(system.dracut_key_conf.strip_prefix("/").unwrap())
        );
        for (moved, real) in [
            (&under.dracut, &system.dracut),
            (&under.lsinitrd, &system.lsinitrd),
        ] {
            assert_eq!(*moved, root.join(real.strip_prefix("/").unwrap()));
        }
    }

    #[test]
    fn a_kernel_command_line_with_an_archiso_word_is_the_live_iso() {
        let cases = [
            ("BOOT_IMAGE=/vmlinuz root=/dev/sda1 quiet\n", false),
            ("archisobasedir=arch archisolabel=HYPRNUX\n", true),
            ("quiet archisodevice=/dev/loop0\n", true),
            ("quiet\tarchisobasedir=arch\n", true),
            ("archisobasedir= quiet", true),
            ("xarchisobasedir=arch notarchisodevice=/dev/sr0\n", false),
            ("archiso=1 archisolabel=X archisobasedir\n", false),
            ("", false),
        ];
        for (cmdline, live) in cases {
            let tree = tree_with_cmdline(cmdline);
            assert_eq!(live_iso_of(&tree), Ok(live), "{cmdline:?}");
        }
    }

    #[test]
    fn the_archiso_directory_in_any_form_is_the_live_iso() {
        let tree = tree_with_cmdline("quiet\n");
        fs::create_dir(&tree.paths.archiso_dir).unwrap();
        assert_eq!(live_iso_of(&tree), Ok(true));
        fs::remove_dir(&tree.paths.archiso_dir).unwrap();
        fs::write(&tree.paths.archiso_dir, b"").unwrap();
        assert_eq!(live_iso_of(&tree), Ok(true));
        fs::remove_file(&tree.paths.archiso_dir).unwrap();
        symlink("/nowhere", &tree.paths.archiso_dir).unwrap();
        assert_eq!(live_iso_of(&tree), Ok(true));
        fs::remove_file(&tree.paths.archiso_dir).unwrap();
        assert_eq!(live_iso_of(&tree), Ok(false));
    }

    #[test]
    fn an_unreadable_kernel_command_line_leaves_the_live_iso_unknown() {
        // There is no command line file in the tree.
        let tree = Tree::new();
        let collected = collect_in(&tree, &Machine::empty());
        assert_eq!(collected.facts.live_iso, Err(Unknown::LiveIso));
        assert_eq!(collected.problems[0].fact, Unknown::LiveIso);
        assert!(collected.problems[0].detail.contains("cmdline"));
    }

    #[test]
    fn a_kernel_command_line_that_is_not_text_or_too_large_leaves_it_unknown() {
        let tree = Tree::new();
        fs::write(&tree.paths.cmdline, b"\xff\xfe").unwrap();
        assert_eq!(live_iso_of(&tree), Err(Unknown::LiveIso));
        let limit = usize::try_from(CMDLINE_MAX_BYTES).unwrap();
        fs::write(&tree.paths.cmdline, vec![b'a'; limit]).unwrap();
        assert_eq!(live_iso_of(&tree), Ok(false));
        fs::write(&tree.paths.cmdline, vec![b'a'; limit + 1]).unwrap();
        assert_eq!(live_iso_of(&tree), Err(Unknown::LiveIso));
    }

    #[test]
    fn the_archiso_directory_decides_even_when_the_command_line_cannot_be_read() {
        let tree = Tree::new();
        fs::create_dir(&tree.paths.archiso_dir).unwrap();
        assert_eq!(live_iso_of(&tree), Ok(true));
    }

    #[test]
    fn a_missing_marker_is_no_marker() {
        let tree = tree_with_cmdline("quiet\n");
        let collected = collect_in(&tree, &Machine::empty());
        assert_eq!(collected.facts.done_marker, Ok(false));
    }

    #[test]
    fn a_marker_in_any_form_counts_as_present() {
        let tree = tree_with_cmdline("quiet\n");
        let marker = tree.paths.marker.clone();
        fs::create_dir(marker.parent().unwrap()).unwrap();
        let done_marker = |tree: &Tree| collect_in(tree, &Machine::empty()).facts.done_marker;
        fs::write(&marker, b"done\n").unwrap();
        assert_eq!(done_marker(&tree), Ok(true));
        fs::remove_file(&marker).unwrap();
        fs::create_dir(&marker).unwrap();
        assert_eq!(done_marker(&tree), Ok(true));
        fs::remove_dir(&marker).unwrap();
        symlink("/nowhere", &marker).unwrap();
        assert_eq!(done_marker(&tree), Ok(true));
    }

    #[test]
    fn a_marker_that_cannot_be_looked_at_leaves_the_fact_unknown() {
        let tree = tree_with_cmdline("quiet\n");
        // The marker's directory is a file: the lookup fails with something
        // other than "not found".
        fs::write(tree.paths.marker.parent().unwrap(), b"").unwrap();
        let collected = collect_in(&tree, &Machine::empty());
        assert_eq!(collected.facts.done_marker, Err(Unknown::DoneMarker));
    }

    #[test]
    fn the_state_is_none_when_absent_and_read_when_valid() {
        let tree = tree_with_cmdline("quiet\n");
        assert_eq!(collect_in(&tree, &Machine::empty()).facts.state, Ok(None));
        let state = State::fresh()
            .begin_account(UserName::parse("ada").unwrap())
            .unwrap();
        {
            let store = tree.open_store();
            let lock = store.lock().unwrap();
            store.write(&lock, &state).unwrap();
        }
        assert_eq!(
            collect_in(&tree, &Machine::empty()).facts.state,
            Ok(Some(state))
        );
    }

    #[test]
    fn a_state_file_that_is_garbage_or_open_to_others_leaves_the_state_unknown() {
        let tree = tree_with_cmdline("quiet\n");
        let state_file = tree.paths.state_dir.join("state.json");
        tree.write_file(&state_file, "not json", 0o600);
        let collected = collect_in(&tree, &Machine::empty());
        assert_eq!(collected.facts.state, Err(Unknown::State));
        assert_eq!(collected.problems.len(), 1);
        set_mode(&state_file, 0o644);
        assert_eq!(
            collect_in(&tree, &Machine::empty()).facts.state,
            Err(Unknown::State)
        );
    }

    #[test]
    fn the_accounts_are_collected_through_the_runner() {
        let tree = tree_with_cmdline("quiet\n");
        let machine = Machine::empty()
            .with_user("ada", 1000, 1000)
            .with_wheel(998, &["ada"])
            .with_hash("ada", "!");
        let collected = collect_in(&tree, &machine);
        let accounts = collected.facts.accounts.unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].name, Some(UserName::parse("ada").unwrap()));
        assert!(accounts[0].in_wheel);
        assert_eq!(accounts[0].credential, crate::gate::Credential::Locked);
        assert!(collected.problems.is_empty());
    }

    #[test]
    fn a_machine_with_nothing_on_it_gives_four_facts_and_the_gate_arms() {
        let tree = tree_with_cmdline("quiet\n");
        let collected = collect_in(&tree, &Machine::empty());
        assert_eq!(collected.facts.live_iso, Ok(false));
        assert_eq!(collected.facts.done_marker, Ok(false));
        assert_eq!(collected.facts.accounts, Ok(vec![]));
        assert_eq!(collected.facts.state, Ok(None));
        assert!(collected.problems.is_empty());
        assert_eq!(evaluate(&collected.facts), Verdict::Armed(State::fresh()));
    }

    #[test]
    fn when_everything_is_broken_every_fact_is_unknown_and_the_gate_closes() {
        let tree = Tree::new();
        // No command line file; the marker's directory is a file; the lock
        // file is a symbolic link; the state file is open to others.
        fs::write(tree.paths.marker.parent().unwrap(), b"").unwrap();
        symlink("/nowhere", &tree.paths.pwd_lock).unwrap();
        tree.write_file(&tree.paths.state_dir.join("state.json"), "{}", 0o644);
        let collected = collect_in(&tree, &Machine::empty());
        assert_eq!(collected.facts.live_iso, Err(Unknown::LiveIso));
        assert_eq!(collected.facts.done_marker, Err(Unknown::DoneMarker));
        assert_eq!(collected.facts.accounts, Err(Unknown::Accounts));
        assert_eq!(collected.facts.state, Err(Unknown::State));
        let reported: Vec<Unknown> = collected.problems.iter().map(|p| p.fact).collect();
        assert_eq!(
            reported,
            [
                Unknown::LiveIso,
                Unknown::DoneMarker,
                Unknown::Accounts,
                Unknown::State
            ]
        );
        assert_eq!(
            evaluate(&collected.facts),
            Verdict::Closed(Reason::UnknownFact(Unknown::LiveIso))
        );
    }

    #[test]
    fn a_problem_never_carries_the_text_of_a_listing() {
        let tree = tree_with_cmdline("quiet\n");
        let mut machine = Machine::empty();
        machine
            .passwd
            .push("leaky-name:x:not-a-uid:1000:::".to_owned());
        let collected = collect_in(&tree, &machine);
        assert_eq!(collected.facts.accounts, Err(Unknown::Accounts));
        let detail = &collected.problems[0].detail;
        assert!(detail.contains("getent passwd"), "{detail}");
        assert!(!detail.contains("leaky-name"), "{detail}");
        assert!(!detail.contains("not-a-uid"), "{detail}");
    }

    #[test]
    fn the_tree_fixture_uses_the_test_process_as_owner() {
        let tree = Tree::new();
        assert_eq!(tree.open_store().owner(), euid());
        assert!(tree.root().join("etc").is_dir());
    }
}

//! The real `cryptsetup` against the model the engine assumes of it.
//!
//! These tests format LUKS images that are plain files, add and remove keys on
//! them, and make one symbolic link per image under `/dev`, so they never run on
//! a developer's machine. They are ignored by default and refuse to run
//! anywhere but in the throwaway container that `tests/container/luks.sh`
//! starts: they need the token file only that script writes, the same token in
//! the environment, a container marker and root. Run through the script, with
//! one thread.
//!
//! The first group runs the calls `src/disk.rs` makes and checks the exit codes
//! and the metadata the engine relies on. The second runs the whole
//! `change_passphrase` against images that the installer's temporary key file
//! opens, as the installer leaves them. The third runs it against initramfs
//! images too: `change_passphrase` makes the images in `/boot` carry the console
//! keymap and list no temporary key, so every end-to-end test has two real
//! images (one for the kernel of the package `linux`, one for that of
//! `linux-lts`), built once by the container's `dracut` and copied for each
//! test, and the third group checks the real `dracut` and `lsinitrd` against
//! what `src/initramfs.rs` assumes of them. The fourth group is the temporary
//! key files themselves: a random key file opens each volume, the probe finds
//! it, the configuration that puts it in the images is the real one, and after
//! the change neither the files nor the images hold it. The unit tests of the
//! engine only ever see canned answers; this is the one place where the real
//! programs answer. The last group runs `sync_initramfs`, the command the path
//! unit and the pacman hook start after the first boot, against the same two
//! images and the real lock. Nothing here opens a mapping: the container needs no
//! privilege and no device.

use std::cell::RefCell;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{symlink, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use hyprnux_firstboot::collect::{ignore_note, Env, Paths};
use hyprnux_firstboot::disk::{change_passphrase, probe_temporary_key, Probe};
use hyprnux_firstboot::error::{DiskError, Fault, InitramfsError, ProcessError, SyncError};
use hyprnux_firstboot::initramfs::{ensure_images, Ensured};
use hyprnux_firstboot::pam::{Pam, PamError};
use hyprnux_firstboot::process::{Call, Output, Program, Runner, SecretBytes, SystemRunner};
use hyprnux_firstboot::state::Step;
use hyprnux_firstboot::store::Store;
use hyprnux_firstboot::sync_initramfs::{sync_initramfs, take_lock, Outcome, STALE_MARKER};
use hyprnux_firstboot::validate::{Secret, UserName};
use zeroize::Zeroizing;

/// The file only the container script writes, with the token in it.
const TOKEN_FILE: &str = "/run/hyprnux-firstboot-luks-test.token";
/// The environment variable the script gives the same token in.
const TOKEN_ENV: &str = "HYPRNUX_FIRSTBOOT_LUKS_TEST_TOKEN";

/// The directory of the images and of every scratch file of the tests.
const WORK_ROOT: &str = "/var/lib/hxluks";
/// The directory the key files of the engine's table are in.
const KEY_DIR: &str = "/etc/cryptsetup-keys.d";
/// The key file of the device that opens by one, as the table names it.
const KEY_FILE: &str = "/etc/cryptsetup-keys.d/hxluks1.key";
/// The content of that key file.
const KEY_FILE_BYTES: &[u8] = b"0123456789abcdef0123456789abcdef";
/// The size of an image: room for the 16 MiB header and a small data area.
const IMAGE_BYTES: u64 = 32 * 1024 * 1024;
/// The size of the plain file that is not a LUKS device.
const PLAIN_BYTES: usize = 1024 * 1024;
/// The directory of the two initramfs images the container's `dracut` builds
/// once per run and that every test copies into its own boot directory.
const BOOT_TEMPLATE: &str = "/var/lib/hxluks/boot-template";
/// The directory of the installed kernels, as the engine's `Paths::system` has
/// it.
const MODULES_DIR: &str = "/usr/lib/modules";
/// The file of a kernel directory that names its package.
const PKGBASE_FILE: &str = "pkgbase";
/// The package whose kernel the main image is built for.
const MAIN_PACKAGE: &str = "linux";
/// The package whose kernel the lts image is built for.
const LTS_PACKAGE: &str = "linux-lts";
/// The console configuration file `dracut` reads. It is the machine's file and
/// not the one the engine is given in `Paths`: the engine builds with the
/// `dracut` of the machine, so this file must say the keymap the test expects
/// before the engine rebuilds an image.
const SYSTEM_VCONSOLE: &str = "/etc/vconsole.conf";
/// The console keymap of the template images and of every test that does not
/// ask for another.
const DEFAULT_KEYMAP: &str = "us";
/// How long a fixture call may take. The engine's own limits are shorter; a
/// fixture is never what a test measures.
const FIXTURE_TIMEOUT: Duration = Duration::from_secs(120);

// The engine's own constants, which are private to `src/disk.rs`: copied here
// so that the tests that run its calls use the same limits, and so that the
// tests of the exit codes name what they pin.

/// How long adding a key may run, as `src/disk.rs` sets it.
const ADD_TIMEOUT: Duration = Duration::from_secs(45);
/// How long removing a key may run, as `src/disk.rs` sets it.
const REMOVE_TIMEOUT: Duration = Duration::from_secs(20);
/// The exit code of a program that did what it was asked.
const EXIT_OK: i32 = 0;
/// The exit code of `cryptsetup isLuks` for a device that is not a LUKS one.
const ISLUKS_NOT_LUKS: i32 = 1;
/// The exit code of `cryptsetup open --test-passphrase` for a key that does
/// not open the device.
const TEST_DOES_NOT_OPEN: i32 = 2;
/// The number of keyslots of a LUKS2 device.
const KEYSLOTS_MAX: usize = 32;

// The engine's own constants of `src/initramfs.rs`, private to it: copied here
// for the same reason.

/// How long `dracut` may run to build one image, as `src/initramfs.rs` sets it.
const DRACUT_TIMEOUT: Duration = Duration::from_secs(180);
/// The file name of the main image, built for the kernel of the package `linux`
/// and for this machine only.
const MAIN_IMAGE: &str = "initramfs-linux.img";
/// The file name of the lts image, built for the kernel of the package
/// `linux-lts` and for this machine only.
const LTS_IMAGE: &str = "initramfs-linux-lts.img";
/// What is appended to the file name of an image to name the file the new image
/// is built in, as `src/initramfs.rs` has it.
const NEW_SUFFIX: &str = ".hyprnux-new";
/// The start of the line that sets the console keymap.
const KEYMAP_KEY: &str = "KEYMAP=";
/// The console configuration file as `lsinitrd` names it inside an image.
const VCONSOLE_IN_IMAGE: &str = "etc/vconsole.conf";
/// The `dracut` module that opens an encrypted disk.
const CRYPT_MODULE: &str = "crypt";
/// The line `lsinitrd` prints after the list of the files of an image, as
/// `src/initramfs.rs` requires it: a listing without it was cut.
const LISTING_END: &str = "dracut cmdline:";

/// The key derivation of the images the fixtures make: the cheapest one
/// `cryptsetup` accepts, so that a fixture takes milliseconds.
const FAST_KDF: [&str; 4] = ["--pbkdf", "pbkdf2", "--pbkdf-force-iterations", "1000"];
/// The passphrase an image of the direct `cryptsetup` tests is formatted with.
const FIRST: &str = "first words of the fixtures";
/// The passphrase an earlier owner of the disk chose, which a client gives as
/// the old one.
const PREVIOUS: &str = "my old words";
/// The passphrase the user chooses.
const CHOSEN: &str = "correct horse battery";
/// The size of a temporary key file, as the installer makes it: random bytes.
const TEMPORARY_KEY_BYTES: usize = 64;
/// The source of the random bytes of a temporary key.
const RANDOM_SOURCE: &str = "/dev/urandom";
/// The `dracut` configuration the installer writes so that the initramfs images
/// carry the temporary keys, at the place the engine removes it from.
const DRACUT_KEY_CONF: &str = "/etc/dracut.conf.d/90-hyprnux-firstboot-key.conf";
/// The directory of the key files as `lsinitrd` names it inside an image.
const KEY_DIR_IN_IMAGE: &str = "etc/cryptsetup-keys.d";
/// The mapping name of the root volume of the installer, which names its
/// temporary key file `cryptroot.key`.
const ROOT_MAPPING: &str = "cryptroot";
/// The mapping name of a second volume, which names its
/// temporary key file `cryptdata.key`.
const DATA_MAPPING: &str = "cryptdata";
/// The key file a data volume may carry for good, named by its table line.
const DATA_KEY_FILE: &str = "/etc/cryptsetup-keys.d/hyprnux-data.key";
/// The most `lsinitrd` may print for the engine's runner to read it all, as
/// `src/process.rs` sets it: 1 MiB.
const RUNNER_OUTPUT_LIMIT: usize = 1024 * 1024;

/// Stops a test that is not in the container, before it touches anything.
fn inside_the_container() {
    let token = fs::read_to_string(TOKEN_FILE).unwrap_or_else(|_| {
        panic!("refusing to run: {TOKEN_FILE} is missing; run tests/container/luks.sh")
    });
    assert_eq!(
        std::env::var(TOKEN_ENV).ok().as_deref(),
        Some(token.trim()),
        "refusing to run: the token in the environment is not the container's"
    );
    assert!(
        Path::new("/.dockerenv").exists() || Path::new("/run/.containerenv").exists(),
        "refusing to run: this is not a container"
    );
    assert!(
        rustix::process::geteuid().is_root(),
        "refusing to run: not root"
    );
}

// Files and directories.

/// Creates `path` and its parents as directories only their owner can use.
fn private_dir(path: &Path) {
    fs::create_dir_all(path)
        .unwrap_or_else(|error| panic!("cannot create {}: {error}", path.display()));
    fs::set_permissions(path, Permissions::from_mode(0o700))
        .unwrap_or_else(|error| panic!("cannot protect {}: {error}", path.display()));
}

/// Writes `bytes` to the file `path`, which only its owner can use.
fn write_private(path: &Path, bytes: &[u8]) {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .unwrap_or_else(|error| panic!("cannot create {}: {error}", path.display()));
    file.write_all(bytes)
        .unwrap_or_else(|error| panic!("cannot write {}: {error}", path.display()));
    fs::set_permissions(path, Permissions::from_mode(0o600))
        .unwrap_or_else(|error| panic!("cannot protect {}: {error}", path.display()));
}

/// Removes the file `path` when it exists.
fn remove_file_if_present(path: &str) {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => panic!("cannot remove {path}: {error}"),
    }
}

/// A file the fixtures create and the guard removes, whatever the test does.
struct PrivateFile {
    path: PathBuf,
}

impl PrivateFile {
    /// Creates the file `path` with `bytes` in it.
    fn create(path: &str, bytes: &[u8]) -> PrivateFile {
        let path = PathBuf::from(path);
        write_private(&path, bytes);
        PrivateFile { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for PrivateFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// The scratch directory of one test, `/var/lib/hxluks/t<number>`, removed at
/// the end.
struct Work {
    dir: PathBuf,
}

impl Work {
    /// A new, empty directory for the test `number`.
    fn new(number: u32) -> Work {
        private_dir(Path::new(WORK_ROOT));
        let dir = PathBuf::from(format!("{WORK_ROOT}/t{number}"));
        match fs::remove_dir_all(&dir) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => panic!("cannot clear {}: {error}", dir.display()),
        }
        private_dir(&dir);
        Work { dir }
    }

    fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

// Running `cryptsetup` through the engine's own runner.

/// Runs `call` with the engine's runner and returns what the program said.
fn run(call: &Call) -> Output {
    SystemRunner
        .run(call)
        .unwrap_or_else(|error| panic!("cryptsetup did not run to its end: {error:?}"))
}

/// Runs `call` with the engine's runner, for a program other than `cryptsetup`,
/// and returns what the program said. A failure to run names the program and
/// never what it printed.
fn run_program(call: &Call) -> Output {
    SystemRunner.run(call).unwrap_or_else(|error| {
        panic!(
            "{} did not run to its end: {error:?}",
            call.program().name()
        )
    })
}

/// Runs `cryptsetup` with `args`, and `stdin` as its standard input when given.
fn cryptsetup(args: &[&str], stdin: Option<&str>) -> Output {
    let mut call = Call::new(Program::Cryptsetup).timeout(FIXTURE_TIMEOUT);
    for arg in args {
        call = call.arg(*arg);
    }
    if let Some(text) = stdin {
        call = call.stdin(SecretBytes::new(text.as_bytes()));
    }
    run(&call)
}

/// What a program answered, for a failure message: the exit code and its
/// standard error, which never holds a passphrase.
fn said(output: &Output) -> String {
    format!(
        "exit code {}, stderr: {}",
        output.code,
        String::from_utf8_lossy(&output.stderr).trim()
    )
}

/// The engine's call that adds `new` to `node`: `old` on standard input, `new`
/// on a descriptor. Copied from `add_new` in `src/disk.rs`: the same
/// arguments in the same order, with the same time limit.
fn engine_add_call(node: &str, old: &str, new: &str) -> Call {
    Call::new(Program::Cryptsetup)
        .arg("luksAddKey")
        .arg("--batch-mode")
        .arg("--key-file=-")
        .arg_secret_file("--new-keyfile=", SecretBytes::new(new.as_bytes()))
        .arg(node)
        .stdin(SecretBytes::new(old.as_bytes()))
        .timeout(ADD_TIMEOUT)
}

/// The engine's call that removes the keyslot of `passphrase` from `node`.
/// Copied from `remove_call` in `src/disk.rs`.
fn engine_remove_call(node: &str, passphrase: &str) -> Call {
    Call::new(Program::Cryptsetup)
        .arg("luksRemoveKey")
        .arg("--batch-mode")
        .arg("--key-file=-")
        .arg(node)
        .stdin(SecretBytes::new(passphrase.as_bytes()))
        .timeout(REMOVE_TIMEOUT)
}

/// The engine's call that adds `new` to `node`, the temporary key file `key_file`
/// opening the device. Copied from `add_new` in `src/disk.rs`: the same
/// arguments in the same order, with the same time limit.
fn engine_add_call_by_file(node: &str, key_file: &Path, new: &str) -> Call {
    Call::new(Program::Cryptsetup)
        .arg("luksAddKey")
        .arg("--batch-mode")
        .arg(format!("--key-file={}", key_file.display()))
        .arg_secret_file("--new-keyfile=", SecretBytes::new(new.as_bytes()))
        .arg(node)
        .timeout(ADD_TIMEOUT)
}

/// The engine's call that removes the keyslot the key file `key_file` opens from
/// `node`. Copied from `remove_call` in `src/disk.rs`.
fn engine_remove_call_by_file(node: &str, key_file: &Path) -> Call {
    Call::new(Program::Cryptsetup)
        .arg("luksRemoveKey")
        .arg("--batch-mode")
        .arg(format!("--key-file={}", key_file.display()))
        .arg(node)
        .timeout(REMOVE_TIMEOUT)
}

// The temporary keys.

/// Random bytes, as many as a temporary key has.
fn random_key() -> Vec<u8> {
    let mut bytes = vec![0u8; TEMPORARY_KEY_BYTES];
    File::open(RANDOM_SOURCE)
        .and_then(|mut source| source.read_exact(&mut bytes))
        .unwrap_or_else(|error| panic!("cannot read {RANDOM_SOURCE}: {error}"));
    bytes
}

/// A temporary key file of the key directory, as the installer leaves one:
/// random bytes, readable by its owner only, named after the mapping of the
/// volume it opens. The file is removed when the value is dropped, whatever the
/// test did. The bytes are kept, so that a test can still try the key after the
/// engine deleted its file.
struct TemporaryKey {
    /// The name of the mapping the file is named after.
    mapping: String,
    /// What the file holds.
    bytes: Vec<u8>,
}

impl TemporaryKey {
    /// A key of random bytes for the volume mapped as `mapping`.
    fn create(mapping: &str) -> TemporaryKey {
        TemporaryKey::with_bytes(mapping, &random_key())
    }

    /// A key file for the volume mapped as `mapping` that holds `bytes`: the
    /// installer writes the same bytes for every volume.
    fn with_bytes(mapping: &str, bytes: &[u8]) -> TemporaryKey {
        private_dir(Path::new(KEY_DIR));
        let key = TemporaryKey {
            mapping: mapping.to_owned(),
            bytes: bytes.to_vec(),
        };
        let path = key.path();
        write_private(&path, bytes);
        fs::set_permissions(&path, Permissions::from_mode(0o400))
            .unwrap_or_else(|error| panic!("cannot protect {}: {error}", path.display()));
        key
    }

    /// The path of the file.
    fn path(&self) -> PathBuf {
        Path::new(KEY_DIR).join(self.file_name())
    }

    /// The name of the file: the mapping name and the suffix of a key file.
    fn file_name(&self) -> String {
        format!("{}.key", self.mapping)
    }

    /// Whether the file is still there.
    fn is_left(&self) -> bool {
        fs::symlink_metadata(self.path()).is_ok()
    }
}

impl Drop for TemporaryKey {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.path());
    }
}

// The images.

/// A key that opens an image, as a fixture names it.
#[derive(Clone, Copy)]
enum Key<'a> {
    /// A passphrase, on the standard input.
    Phrase(&'a str),
    /// The key file at this path.
    File(&'a Path),
}

/// The LUKS version of an image.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Luks {
    One,
    Two,
}

/// A LUKS image: a file of 32 MiB under `/var/lib/hxluks`, named to the engine
/// by a symbolic link `/dev/hxluks<number>`. Removed, with its link, on drop.
struct Image {
    number: u32,
}

impl Image {
    /// A LUKS2 image whose one key is `passphrase`.
    fn new(number: u32, passphrase: &str) -> Image {
        Image::format(number, Key::Phrase(passphrase), Luks::Two)
    }

    /// A LUKS1 image whose one key is `passphrase`.
    fn new_luks1(number: u32, passphrase: &str) -> Image {
        Image::format(number, Key::Phrase(passphrase), Luks::One)
    }

    /// A LUKS2 image whose one key is the temporary key `key`, as the installer
    /// formats a volume.
    fn with_temporary_key(number: u32, key: &TemporaryKey) -> Image {
        Image::format(number, Key::File(&key.path()), Luks::Two)
    }

    /// A LUKS1 image whose one key is the temporary key `key`.
    fn with_temporary_key_luks1(number: u32, key: &TemporaryKey) -> Image {
        Image::format(number, Key::File(&key.path()), Luks::One)
    }

    fn format(number: u32, key: Key<'_>, version: Luks) -> Image {
        private_dir(Path::new(WORK_ROOT));
        // Built first, so that a failure below still removes what was made.
        let image = Image { number };
        let file = image.file();
        let node = image.node();
        let handle = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&file)
            .unwrap_or_else(|error| panic!("cannot create image {number}: {error}"));
        handle
            .set_len(IMAGE_BYTES)
            .unwrap_or_else(|error| panic!("cannot size image {number}: {error}"));
        drop(handle);
        // A link left by an earlier image of the same number goes first.
        remove_file_if_present(&node);
        symlink(&file, &node)
            .unwrap_or_else(|error| panic!("cannot link image {number} as {node}: {error}"));
        let mut args = vec!["luksFormat", "--batch-mode", "--type"];
        match version {
            Luks::One => args.push("luks1"),
            Luks::Two => {
                args.push("luks2");
                args.extend(FAST_KDF);
            }
        }
        let key_arg = match key {
            Key::Phrase(_) => "--key-file=-".to_owned(),
            Key::File(path) => format!("--key-file={}", path.display()),
        };
        args.push(key_arg.as_str());
        args.push(file.as_str());
        let stdin = match key {
            Key::Phrase(passphrase) => Some(passphrase),
            Key::File(_) => None,
        };
        let output = cryptsetup(&args, stdin);
        assert_eq!(
            output.code,
            EXIT_OK,
            "fixture: luksFormat of image {number}: {}",
            said(&output)
        );
        image
    }

    /// The path the engine is given for the device.
    fn node(&self) -> String {
        format!("/dev/hxluks{}", self.number)
    }

    /// The file that holds the image.
    fn file(&self) -> String {
        format!("{WORK_ROOT}/img{}", self.number)
    }

    /// What `cryptsetup open --test-passphrase --type luks --key-file=- <node>`
    /// says for `passphrase` on standard input: the engine's own test of a
    /// passphrase. The raw exit code.
    fn test_code(&self, passphrase: &str) -> i32 {
        let node = self.node();
        let args = [
            "open",
            "--test-passphrase",
            "--type",
            "luks",
            "--key-file=-",
            node.as_str(),
        ];
        cryptsetup(&args, Some(passphrase)).code
    }

    /// Whether `passphrase` opens the device: exit 0 is yes, exit 2 is no,
    /// anything else is a failure of the call.
    fn opens(&self, passphrase: &str) -> bool {
        match self.test_code(passphrase) {
            EXIT_OK => true,
            TEST_DOES_NOT_OPEN => false,
            code => panic!(
                "testing a passphrase on image {} said {code}, which is neither 0 nor 2",
                self.number
            ),
        }
    }

    /// Whether the key file `key_file` opens the device: the engine's own test
    /// of a key file.
    fn opens_by_file(&self, key_file: &Path) -> bool {
        let node = self.node();
        let key_arg = format!("--key-file={}", key_file.display());
        let args = [
            "open",
            "--test-passphrase",
            "--type",
            "luks",
            key_arg.as_str(),
            node.as_str(),
        ];
        match cryptsetup(&args, None).code {
            EXIT_OK => true,
            TEST_DOES_NOT_OPEN => false,
            code => panic!(
                "testing a key file on image {} said {code}, which is neither 0 nor 2",
                self.number
            ),
        }
    }

    /// How many keyslots the device uses: the keys of the `keyslots` object of
    /// `cryptsetup luksDump --dump-json-metadata`, parsed with `serde_json`.
    fn slots(&self) -> usize {
        let node = self.node();
        let output = cryptsetup(&["luksDump", "--dump-json-metadata", node.as_str()], None);
        assert_eq!(
            output.code,
            EXIT_OK,
            "fixture: dumping the metadata of image {}: {}",
            self.number,
            said(&output)
        );
        let metadata: serde_json::Value =
            serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
                panic!("the metadata of image {} is not JSON: {error}", self.number)
            });
        metadata["keyslots"]
            .as_object()
            .unwrap_or_else(|| {
                panic!(
                    "the metadata of image {} has no keyslots object",
                    self.number
                )
            })
            .len()
    }

    /// Whether the temporary key `key` opens the device, tried from a copy of its
    /// bytes: the engine deletes the key's own file when it is done.
    fn opens_by_temporary(&self, key: &TemporaryKey) -> bool {
        let copy = PrivateFile::create(&format!("{WORK_ROOT}/copy.key"), &key.bytes);
        self.opens_by_file(copy.path())
    }

    /// Adds `new` as a key, `existing` opening the device. For the fixtures
    /// only. A new passphrase goes through a file that is removed at once.
    fn add_key(&self, existing: Key<'_>, new: Key<'_>) {
        let scratch;
        let new_path = match new {
            Key::Phrase(passphrase) => {
                scratch =
                    PrivateFile::create(&format!("{WORK_ROOT}/newkey"), passphrase.as_bytes());
                scratch.path().to_owned()
            }
            Key::File(path) => path.to_owned(),
        };
        let node = self.node();
        let existing_arg = match existing {
            Key::Phrase(_) => "--key-file=-".to_owned(),
            Key::File(path) => format!("--key-file={}", path.display()),
        };
        let new_key = format!("--new-keyfile={}", new_path.display());
        let mut args = vec!["luksAddKey", "--batch-mode"];
        args.extend(FAST_KDF);
        args.push(existing_arg.as_str());
        args.push(new_key.as_str());
        args.push(node.as_str());
        let stdin = match existing {
            Key::Phrase(passphrase) => Some(passphrase),
            Key::File(_) => None,
        };
        let output = cryptsetup(&args, stdin);
        assert_eq!(
            output.code,
            EXIT_OK,
            "fixture: adding a key to image {}: {}",
            self.number,
            said(&output)
        );
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.node());
        let _ = fs::remove_file(self.file());
    }
}

// The initramfs images.

/// `path` as text, for an argument of a call.
fn path_text(path: &Path) -> &str {
    path.to_str()
        .unwrap_or_else(|| panic!("the path {} is not text", path.display()))
}

/// The version of the kernel of the package `package` installed in the
/// container: the one directory of `/usr/lib/modules` whose `pkgbase` file names
/// `package` on its first line.
fn installed_kernel(package: &str) -> String {
    let entries = fs::read_dir(MODULES_DIR)
        .unwrap_or_else(|error| panic!("cannot list {MODULES_DIR}: {error}"));
    let mut found = Vec::new();
    for entry in entries {
        let entry =
            entry.unwrap_or_else(|error| panic!("cannot read an entry of {MODULES_DIR}: {error}"));
        // A directory with no `pkgbase` is not an installed kernel.
        let Ok(pkgbase) = fs::read_to_string(entry.path().join(PKGBASE_FILE)) else {
            continue;
        };
        if pkgbase.lines().next().map(str::trim) == Some(package) {
            found.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    match found.as_slice() {
        [version] => version.clone(),
        [] => panic!(
            "no kernel of the package {package} is installed in {MODULES_DIR}: \
             tests/container/luks.sh installs it"
        ),
        _ => panic!(
            "{} kernels of the package {package} are installed in {MODULES_DIR}: \
             one is expected",
            found.len()
        ),
    }
}

/// Makes the machine's console file say `keymap`. It is the file `dracut` reads,
/// so an image built afterwards carries `keymap`.
fn set_machine_keymap(keymap: &str) {
    let console = format!("{KEYMAP_KEY}{keymap}\n");
    write_private(Path::new(SYSTEM_VCONSOLE), console.as_bytes());
}

/// Builds the image `image` for the kernel version `kver` with the call the
/// engine makes (`build` in `src/initramfs.rs`: `dracut --force --hostonly
/// --kver <kver> <image>`, with the same time limit, the image written where it
/// stays), from a machine whose console file says `keymap`: the file is set
/// first and left as it is.
fn build_image(image: &Path, kver: &str, keymap: &str) {
    set_machine_keymap(keymap);
    let call = Call::new(Program::Dracut)
        .arg("--force")
        .arg("--hostonly")
        .arg("--kver")
        .arg(kver)
        .arg(path_text(image))
        .timeout(DRACUT_TIMEOUT);
    let output = run_program(&call);
    assert_eq!(
        output.code, EXIT_OK,
        "fixture: dracut --hostonly for the kernel {kver} exited with code {}",
        output.code
    );
}

/// The directory of the two template images: the one for the kernel of the
/// package `linux` and the one for the kernel of the package `linux-lts`, both
/// `--hostonly`, built by the container's `dracut` with the console keymap `us`.
/// Built on the first call and reused by every later one.
fn boot_template() -> &'static Path {
    static TEMPLATE: OnceLock<PathBuf> = OnceLock::new();
    TEMPLATE.get_or_init(build_boot_template).as_path()
}

/// Builds the template images with the call the engine makes for each (see
/// `build_image`), each for the kernel of its own package, from the machine's
/// console file, which it sets to `us`.
fn build_boot_template() -> PathBuf {
    let images = [
        (MAIN_IMAGE, installed_kernel(MAIN_PACKAGE)),
        (LTS_IMAGE, installed_kernel(LTS_PACKAGE)),
    ];
    private_dir(Path::new(WORK_ROOT));
    let template = PathBuf::from(BOOT_TEMPLATE);
    private_dir(&template);
    for (name, kver) in images {
        build_image(&template.join(name), &kver, DEFAULT_KEYMAP);
    }
    template
}

/// Installs the kernel directory `version` of the package `package` in the
/// directory of installed kernels `modules`, which it creates when it is
/// absent: the directory holds the `pkgbase` file the engine reads, readable by
/// all and owned by the user the tests run as, root.
fn install_kernel_dir(modules: &Path, version: &str, package: &str) {
    let dir = modules.join(version);
    private_dir(&dir);
    let file = dir.join(PKGBASE_FILE);
    fs::write(&file, format!("{package}\n"))
        .unwrap_or_else(|error| panic!("cannot write {}: {error}", file.display()));
    fs::set_permissions(&file, Permissions::from_mode(0o644))
        .unwrap_or_else(|error| panic!("cannot protect {}: {error}", file.display()));
}

/// The console keymap `image` carries, read as the engine reads it:
/// `lsinitrd -f etc/vconsole.conf <image>`, the value of the last line that
/// starts with `KEYMAP=`, or `None` when no line does. A call that fails stops
/// the test. A fixture call is never what a test measures, so it has the
/// fixture time limit and not the engine's.
fn image_keymap(image: &Path) -> Option<String> {
    let call = Call::new(Program::Lsinitrd)
        .arg("-f")
        .arg(VCONSOLE_IN_IMAGE)
        .arg(path_text(image))
        .timeout(FIXTURE_TIMEOUT);
    let output = run_program(&call);
    assert_eq!(
        output.code, EXIT_OK,
        "lsinitrd -f {VCONSOLE_IN_IMAGE} exited with code {}",
        output.code
    );
    let shown = String::from_utf8_lossy(&output.stdout);
    shown
        .trim()
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix(KEYMAP_KEY))
        .map(|value| value.trim().to_owned())
}

/// Whether `lsinitrd -m <image>` lists the module that opens an encrypted disk
/// as a line of its own.
fn image_lists_crypt(image: &Path) -> bool {
    let call = Call::new(Program::Lsinitrd)
        .arg("-m")
        .arg(path_text(image))
        .timeout(FIXTURE_TIMEOUT);
    let output = run_program(&call);
    assert_eq!(
        output.code, EXIT_OK,
        "lsinitrd -m exited with code {}",
        output.code
    );
    let listing = String::from_utf8_lossy(&output.stdout);
    listing.lines().any(|line| line.trim() == CRYPT_MODULE)
}

/// What tells that the file `path` was not rebuilt: its size, its modification
/// time and its inode (a rename of a new image over it changes the inode).
fn fingerprint(path: &Path) -> (u64, SystemTime, u64) {
    let metadata = fs::metadata(path)
        .unwrap_or_else(|error| panic!("cannot stat {}: {error}", path.display()));
    let modified = metadata.modified().unwrap_or_else(|error| {
        panic!(
            "cannot read the modification time of {}: {error}",
            path.display()
        )
    });
    (metadata.len(), modified, metadata.ino())
}

/// The boot directory of the environment `env_for` builds under `dir`.
fn boot_dir(dir: &Path) -> PathBuf {
    dir.join("boot")
}

/// The main image of the environment built under `dir`.
fn main_image(dir: &Path) -> PathBuf {
    boot_dir(dir).join(MAIN_IMAGE)
}

/// The lts image of the environment built under `dir`.
fn lts_image(dir: &Path) -> PathBuf {
    boot_dir(dir).join(LTS_IMAGE)
}

/// The names of the files of the directory `boot` that are the file a new image
/// is built in.
fn new_files_in(boot: &Path) -> Vec<String> {
    fs::read_dir(boot)
        .unwrap_or_else(|error| panic!("cannot list {}: {error}", boot.display()))
        .map(|entry| {
            let entry = entry.unwrap_or_else(|error| {
                panic!("cannot read an entry of {}: {error}", boot.display())
            });
            entry.file_name().to_string_lossy().into_owned()
        })
        .filter(|name| name.ends_with(NEW_SUFFIX))
        .collect()
}

/// Whether `path` is a regular file, not followed through a link.
fn is_regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_file())
}

/// Fails the test unless `image` carries `keymap` and lists the module that
/// opens an encrypted disk; `name` says which image it is.
fn assert_rebuilt_for(image: &Path, name: &str, keymap: &str) {
    assert_eq!(
        image_keymap(image).as_deref(),
        Some(keymap),
        "the {name} image must carry the keymap {keymap}"
    );
    assert!(
        image_lists_crypt(image),
        "the {name} image must list the {CRYPT_MODULE} module"
    );
}

// The engine's environment.

/// The PAM of a test that has none: the engine's own `NoPam` exists for its
/// unit tests only. The passphrase operation never calls it.
struct NoPam;

impl Pam for NoPam {
    fn change_password(&self, _user: &UserName, _password: &Secret) -> Result<(), PamError> {
        Err(PamError::Unavailable)
    }

    fn verify_login(&self, _user: &UserName, _password: &Secret) -> Result<(), PamError> {
        Err(PamError::Unavailable)
    }
}

/// A runner that runs nothing: the test that uses it says no program starts.
struct NoRun;

impl Runner for NoRun {
    fn run(&self, call: &Call) -> Result<Output, ProcessError> {
        panic!(
            "the engine ran {} where no program was expected",
            call.program().name()
        )
    }
}

/// The real runner, for the environments that run real programs.
static SYSTEM_RUNNER: SystemRunner = SystemRunner;
/// The runner of the test that runs nothing.
static NO_RUN: NoRun = NoRun;
/// The one PAM of the tests.
static NO_PAM: NoPam = NoPam;

/// The places of the machine, with the state directory, the table of the
/// encrypted devices, the boot directory and the console file under `dir`, and
/// the store opened on that directory. The table holds `crypttab`. The boot
/// directory holds copies of the two template images (the `linux` one and the
/// `linux-lts` one), which carry the console keymap `us`, and the console file
/// says `us`: the images are current. The installed kernels are the container's
/// own, both of them. Everything is root-owned, as the engine requires.
fn env_for(dir: &Path, crypttab: &str) -> (Paths, Store) {
    env_with_keymap(dir, crypttab, DEFAULT_KEYMAP)
}

/// `env_for` for a machine whose console keymap is `keymap`. The console file
/// the engine is given says it, and so does the machine's own file, which is the
/// one `dracut` reads, so an image the engine rebuilds carries it. The images
/// (the `linux` one and the `linux-lts` one) are still the template's, which
/// carry `us`: for another keymap they are both stale.
fn env_with_keymap(dir: &Path, crypttab: &str, keymap: &str) -> (Paths, Store) {
    let state_dir = dir.join("state");
    private_dir(&state_dir);
    let crypttab_path = dir.join("crypttab");
    write_private(&crypttab_path, crypttab.as_bytes());
    let boot = boot_dir(dir);
    private_dir(&boot);
    // The template is built first: building it sets the machine's console file.
    let template = boot_template();
    for name in [MAIN_IMAGE, LTS_IMAGE] {
        let image = boot.join(name);
        fs::copy(template.join(name), &image)
            .unwrap_or_else(|error| panic!("cannot copy a template image: {error}"));
        fs::set_permissions(&image, Permissions::from_mode(0o600))
            .unwrap_or_else(|error| panic!("cannot protect {}: {error}", image.display()));
    }
    let console = format!("{KEYMAP_KEY}{keymap}\n");
    let vconsole = dir.join("vconsole.conf");
    write_private(&vconsole, console.as_bytes());
    set_machine_keymap(keymap);
    let store = Store::open(&state_dir, 0)
        .unwrap_or_else(|error| panic!("cannot open the state store: {error:?}"));
    let paths = Paths {
        state_dir,
        crypttab: crypttab_path,
        boot,
        vconsole,
        ..Paths::system()
    };
    (paths, store)
}

/// The environment of the real runner over `paths`.
fn engine_env(paths: Paths) -> Env<'static> {
    Env {
        paths,
        runner: &SYSTEM_RUNNER,
        pam: &NO_PAM,
        note: &ignore_note,
    }
}

/// The real runner, which remembers the calls it ran: for the tests that check
/// which image the engine builds for which kernel.
struct RecordingRunner {
    calls: RefCell<Vec<Call>>,
}

impl RecordingRunner {
    /// A runner that has run nothing.
    fn new() -> RecordingRunner {
        RecordingRunner {
            calls: RefCell::new(Vec::new()),
        }
    }

    /// The `dracut` calls it ran, in order, each as the file name of the image it
    /// builds (the file a new image is built in) and the kernel version it was
    /// given. A call that is not `dracut --force --hostonly --kver <version>
    /// <image>` stops the test; no argument of `dracut` is a secret.
    fn dracut_builds(&self) -> Vec<(String, String)> {
        self.calls
            .borrow()
            .iter()
            .filter(|call| call.program() == Program::Dracut)
            .map(|call| {
                let args = call.args();
                let [force, hostonly, kver_flag, kver, target] = args else {
                    panic!("a dracut call has {} arguments, not 5", args.len())
                };
                assert_eq!(
                    [force.as_str(), hostonly.as_str(), kver_flag.as_str()],
                    ["--force", "--hostonly", "--kver"],
                    "the engine must call dracut as `dracut --force --hostonly --kver <version> <image>`"
                );
                let name = Path::new(target)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                (name, kver.clone())
            })
            .collect()
    }
}

impl Runner for RecordingRunner {
    fn run(&self, call: &Call) -> Result<Output, ProcessError> {
        self.calls.borrow_mut().push(call.clone());
        SYSTEM_RUNNER.run(call)
    }
}

/// The environment of `runner`, which runs the real programs, over `paths`.
fn recording_env(paths: Paths, runner: &RecordingRunner) -> Env<'_> {
    Env {
        paths,
        runner,
        pam: &NO_PAM,
        note: &ignore_note,
    }
}

/// Fails the test unless `runner` ran `dracut` once for each of `expected` and
/// for nothing else: `expected` lists, for each image, its file name and the
/// package whose kernel it is built for, and the call must give `--kver` the
/// version of that package's kernel. The order of the calls does not matter.
fn assert_built_for(runner: &RecordingRunner, expected: &[(&str, &str)], what: &str) {
    let mut built = runner.dracut_builds();
    let mut wanted: Vec<(String, String)> = expected
        .iter()
        .map(|(image, package)| (format!("{image}{NEW_SUFFIX}"), installed_kernel(package)))
        .collect();
    built.sort();
    wanted.sort();
    assert_eq!(
        built, wanted,
        "{what}: dracut must build exactly these new images, each with the version of the \
         kernel of its package"
    );
}

/// The passphrase the user chose.
fn new() -> Secret {
    secret(CHOSEN)
}

/// `text` as an engine secret.
fn secret(text: &str) -> Secret {
    Secret::new_old_key(Zeroizing::new(text.as_bytes().to_vec()))
        .unwrap_or_else(|error| panic!("a fixture passphrase was refused: {error:?}"))
}

/// The line of the table for the image `number`: opened by a typed passphrase.
fn crypttab_line(number: u32) -> String {
    format!("hxcrypt{number} /dev/hxluks{number} none luks\n")
}

/// An image of the volume of `crypttab_line(number)` as the installer leaves it:
/// formatted with a temporary key, whose file is in the key directory, named
/// after the mapping. The image and its key.
fn temporary_image(number: u32) -> (Image, TemporaryKey) {
    let key = TemporaryKey::create(&format!("hxcrypt{number}"));
    let image = Image::with_temporary_key(number, &key);
    (image, key)
}

/// Whether the state records the passphrase step.
fn recorded(store: &Store) -> bool {
    store
        .read()
        .unwrap_or_else(|error| panic!("cannot read the state: {error:?}"))
        .is_some_and(|state| state.applied().contains(&Step::Passphrase))
}

/// Fails the test when `result` is an error, saying which test and what the
/// engine answered.
fn succeeded(result: &Result<(), DiskError>, what: &str) {
    assert!(
        result.is_ok(),
        "{what}: change_passphrase answered {result:?}"
    );
}

// Group 1: what the engine assumes of `cryptsetup`, by direct calls.

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn isluks_says_zero_for_a_luks_device_and_one_for_a_plain_file() {
    inside_the_container();
    let image = Image::new(1, FIRST);
    let node = image.node();
    let luks = cryptsetup(&["isLuks", node.as_str()], None);
    assert_eq!(
        luks.code,
        EXIT_OK,
        "isLuks on a LUKS2 image: {}",
        said(&luks)
    );
    let zeros = vec![0u8; PLAIN_BYTES];
    let plain = PrivateFile::create(&format!("{WORK_ROOT}/plain"), &zeros);
    let plain_path = plain.path().display().to_string();
    let not_luks = cryptsetup(&["isLuks", plain_path.as_str()], None);
    assert_eq!(
        not_luks.code, ISLUKS_NOT_LUKS,
        "isLuks said {}: the engine's ISLUKS_NOT_LUKS must change",
        not_luks.code
    );
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_test_passphrase_says_zero_when_it_opens_and_two_when_it_does_not() {
    inside_the_container();
    let image = Image::new(1, FIRST);
    assert_eq!(
        image.test_code(FIRST),
        EXIT_OK,
        "the right passphrase must open the device"
    );
    let wrong = image.test_code(CHOSEN);
    assert_eq!(
        wrong, TEST_DOES_NOT_OPEN,
        "a wrong passphrase said {wrong}: the engine's TEST_DOES_NOT_OPEN must change"
    );
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_key_file_opens_the_device_it_formatted_and_a_wrong_one_says_exit_code_two() {
    inside_the_container();
    let key = TemporaryKey::create("hxcrypt1");
    let image = Image::with_temporary_key(1, &key);
    assert!(
        image.opens_by_file(&key.path()),
        "the key file the image was formatted with must open it (exit code 0)"
    );
    // The key file the engine tests is a file of random bytes, as the installer
    // leaves it: another file of random bytes is a key that opens nothing, and
    // the real exit code for it is the engine's TEST_DOES_NOT_OPEN.
    let wrong = PrivateFile::create(&format!("{WORK_ROOT}/wrong.key"), &random_key());
    let node = image.node();
    let key_arg = format!("--key-file={}", wrong.path().display());
    let args = [
        "open",
        "--test-passphrase",
        "--type",
        "luks",
        key_arg.as_str(),
        node.as_str(),
    ];
    let output = cryptsetup(&args, None);
    assert_eq!(
        output.code,
        TEST_DOES_NOT_OPEN,
        "a key file that does not open the device said {}: the engine's TEST_DOES_NOT_OPEN \
         must change",
        said(&output)
    );
    assert!(
        !image.opens_by_file(wrong.path()),
        "a key file of other bytes must not open the device"
    );
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_key_file_that_is_not_there_is_neither_an_opening_nor_a_wrong_key() {
    inside_the_container();
    let key = TemporaryKey::create("hxcrypt1");
    let image = Image::with_temporary_key(1, &key);
    let missing = format!("{WORK_ROOT}/missing.key");
    remove_file_if_present(&missing);
    let node = image.node();
    let key_arg = format!("--key-file={missing}");
    let args = [
        "open",
        "--test-passphrase",
        "--type",
        "luks",
        key_arg.as_str(),
        node.as_str(),
    ];
    let output = cryptsetup(&args, None);
    // The engine reads exit code 0 as "opens", 2 as "does not open" and anything
    // else as a failure of the call: a key file that cannot be read must be the
    // last, or a missing file would look like a key that was removed.
    assert!(
        output.code != EXIT_OK && output.code != TEST_DOES_NOT_OPEN,
        "a key file that is not there said {}",
        said(&output)
    );
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_key_file_adds_a_passphrase_and_is_removed_by_its_own_file() {
    inside_the_container();
    let key = TemporaryKey::create("hxcrypt1");
    let image = Image::with_temporary_key(1, &key);
    let added = run(&engine_add_call_by_file(&image.node(), &key.path(), CHOSEN));
    assert_eq!(
        added.code,
        EXIT_OK,
        "luksAddKey with the temporary key file as the old key: {}",
        said(&added)
    );
    assert!(
        image.opens_by_temporary(&key),
        "the key file must still open"
    );
    assert!(image.opens(CHOSEN), "the added passphrase must open");
    assert_eq!(image.slots(), 2, "one keyslot more");
    let removed = run(&engine_remove_call_by_file(&image.node(), &key.path()));
    assert_eq!(
        removed.code,
        EXIT_OK,
        "luksRemoveKey of the temporary key by its file: {}",
        said(&removed)
    );
    assert!(
        !image.opens_by_temporary(&key),
        "the removed key file must not open"
    );
    assert!(image.opens(CHOSEN), "the passphrase must still open");
    assert_eq!(image.slots(), 1, "one keyslot left");
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_new_key_comes_through_a_pipe_path_and_opens_the_device() {
    inside_the_container();
    let image = Image::new(1, FIRST);
    // The engine's own call, as it is, so it keeps cryptsetup's default key
    // derivation for the new keyslot: this call takes about two seconds (the
    // benchmark of an argon2 keyslot), and so does every test of that keyslot
    // afterwards.
    let added = run(&engine_add_call(&image.node(), FIRST, CHOSEN));
    assert_eq!(
        added.code,
        EXIT_OK,
        "luksAddKey with the new key on a descriptor: {}",
        said(&added)
    );
    assert!(image.opens(FIRST), "the old passphrase must still open");
    assert!(image.opens(CHOSEN), "the added passphrase must open");
    assert_eq!(image.slots(), 2, "one keyslot more");
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn removing_a_key_by_its_passphrase_closes_that_slot_only() {
    inside_the_container();
    let image = Image::new(1, FIRST);
    let added = run(&engine_add_call(&image.node(), FIRST, CHOSEN));
    assert_eq!(
        added.code,
        EXIT_OK,
        "luksAddKey with the new key on a descriptor: {}",
        said(&added)
    );
    let removed = run(&engine_remove_call(&image.node(), FIRST));
    assert_eq!(
        removed.code,
        EXIT_OK,
        "luksRemoveKey of the old passphrase: {}",
        said(&removed)
    );
    assert!(!image.opens(FIRST), "the removed passphrase must not open");
    assert!(image.opens(CHOSEN), "the other passphrase must still open");
    assert_eq!(image.slots(), 1, "one keyslot left");
}

// probe
#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn removing_the_last_key_is_refused_by_cryptsetup_batch_mode_or_not() {
    inside_the_container();
    let image = Image::new(1, FIRST);
    // This records what cryptsetup does; the engine never removes a key before
    // the new one is proven, so the answer is documentation. It is printed, and
    // the assertion only checks that the exit code and the device agree.
    let removed = run(&engine_remove_call(&image.node(), FIRST));
    let code = removed.code;
    let key_tests = image.test_code(FIRST);
    let slots = image.slots();
    eprintln!(
        "probe: luksRemoveKey --batch-mode of the only key said {code}; \
         the key then tests {key_tests}; {slots} keyslot(s) are left"
    );
    let consistent = if code == EXIT_OK {
        slots == 0 && key_tests != EXIT_OK
    } else {
        slots == 1 && key_tests == EXIT_OK
    };
    assert!(
        consistent,
        "luksRemoveKey --batch-mode of the only key said {code}, the key then tests {key_tests} \
         and {slots} keyslot(s) are left: {}",
        said(&removed)
    );
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_luks1_image_has_no_json_metadata() {
    inside_the_container();
    let image = Image::new_luks1(1, FIRST);
    let node = image.node();
    // It is a LUKS device and its passphrase opens it: only the metadata makes
    // the engine refuse it.
    let luks = cryptsetup(&["isLuks", node.as_str()], None);
    assert_eq!(
        luks.code,
        EXIT_OK,
        "isLuks on a LUKS1 image: {}",
        said(&luks)
    );
    assert!(image.opens(FIRST), "the LUKS1 passphrase must open");
    let dump = cryptsetup(&["luksDump", "--dump-json-metadata", node.as_str()], None);
    assert_ne!(
        dump.code, EXIT_OK,
        "luksDump --dump-json-metadata said {} on a LUKS1 image: the engine refuses a LUKS1 \
         device by this exit code or by an output that is not the metadata",
        dump.code
    );
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn the_json_metadata_of_a_luks2_image_names_its_keyslots_and_tokens() {
    inside_the_container();
    let image = Image::new(1, FIRST);
    let node = image.node();
    let dump = cryptsetup(&["luksDump", "--dump-json-metadata", node.as_str()], None);
    assert_eq!(
        dump.code,
        EXIT_OK,
        "luksDump --dump-json-metadata on a LUKS2 image: {}",
        said(&dump)
    );
    let metadata: serde_json::Value = serde_json::from_slice(&dump.stdout)
        .unwrap_or_else(|error| panic!("the metadata is not JSON: {error}"));
    let object = metadata
        .as_object()
        .expect("the metadata is one JSON object");
    // The engine's parser (`Metadata` in `src/disk.rs`) reads one key, `keyslots`,
    // as an object from names to anything, and counts its entries. The other
    // sections are the shape of the dump, kept here so that a change of it is seen.
    for section in ["keyslots", "tokens", "segments", "digests", "config"] {
        let value = object
            .get(section)
            .unwrap_or_else(|| panic!("the LUKS2 metadata has no `{section}` section"));
        assert!(value.is_object(), "`{section}` is not a JSON object");
    }
    let keyslots = object["keyslots"].as_object().expect("checked above");
    assert_eq!(keyslots.len(), 1, "a new image has one keyslot");
    let entry = keyslots.values().next().expect("one keyslot");
    assert_eq!(
        entry["type"].as_str(),
        Some("luks2"),
        "a keyslot entry has the type luks2"
    );
}

// Group 2: the whole operation against real images.

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn one_device_gets_the_new_passphrase_and_loses_the_temporary_key() {
    inside_the_container();
    let work = Work::new(8);
    let (image, key) = temporary_image(1);
    let (paths, store) = env_for(work.dir(), &crypttab_line(1));
    let env = engine_env(paths);
    let result = change_passphrase(&env, &store, None, &new());
    succeeded(&result, "one device");
    assert_passphrase_changed(&image, &key, &store, "one device");
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn the_real_steps_say_each_of_the_eight_on_the_journal_in_order() {
    inside_the_container();
    let work = Work::new(41);
    let (image, key) = temporary_image(1);
    let (paths, store) = env_for(work.dir(), &crypttab_line(1));
    let said = RefCell::new(Vec::new());
    let note = |line: &str| said.borrow_mut().push(line.to_owned());
    let env = Env {
        note: &note,
        ..engine_env(paths)
    };
    let result = change_passphrase(&env, &store, None, &new());
    succeeded(&result, "one device, with a journal");
    assert_passphrase_changed(&image, &key, &store, "one device, with a journal");
    // The lines a harness looks for to the letter, one for each step, in order.
    assert_eq!(
        said.into_inner(),
        [
            "disk step 1/8 add-passphrase started",
            "disk step 2/8 prove-passphrase started",
            "disk step 3/8 remove-boot-key-config started",
            "disk step 4/8 rebuild-images started",
            "disk step 5/8 check-images started",
            "disk step 6/8 remove-old-keys started",
            "disk step 7/8 check-removal started",
            "disk step 8/8 delete-key-files started",
        ]
    );
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn an_old_passphrase_given_by_the_client_replaces_the_current_one() {
    inside_the_container();
    let work = Work::new(9);
    let image = Image::new(1, PREVIOUS);
    let (paths, store) = env_for(work.dir(), &crypttab_line(1));
    let env = engine_env(paths);
    let given = secret(PREVIOUS);
    let result = change_passphrase(&env, &store, Some(&given), &new());
    succeeded(&result, "an old passphrase given by the client");
    assert!(
        image.opens(CHOSEN),
        "the new passphrase must open the device"
    );
    assert!(!image.opens(PREVIOUS), "the given passphrase must be gone");
    assert_eq!(image.slots(), 1, "one keyslot left");
    assert!(recorded(&store), "the passphrase step must be recorded");
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn the_temporary_key_goes_too_where_an_old_passphrase_given_by_the_client_is_used() {
    inside_the_container();
    let work = Work::new(29);
    // The first device opens by its temporary key as well as by the old
    // passphrase (a keyboard change after the first attempt that came to this
    // state); the second never had a temporary key.
    let (left, key) = temporary_image(1);
    left.add_key(Key::File(&key.path()), Key::Phrase(PREVIOUS));
    let clean = Image::new(2, PREVIOUS);
    assert_eq!(
        left.slots(),
        2,
        "fixture: the temporary key and the old one"
    );
    assert!(
        left.opens_by_temporary(&key),
        "fixture: the temporary key must open the device"
    );
    let crypttab = format!("{}{}", crypttab_line(1), crypttab_line(2));
    let (paths, store) = env_for(work.dir(), &crypttab);
    let env = engine_env(paths);
    let given = secret(PREVIOUS);
    let result = change_passphrase(&env, &store, Some(&given), &new());
    succeeded(&result, "the temporary key left beside an old passphrase");
    for (name, image) in [("first", &left), ("second", &clean)] {
        assert!(
            image.opens(CHOSEN),
            "the {name} device: the new passphrase must open it"
        );
        assert!(
            !image.opens(PREVIOUS),
            "the {name} device: the given passphrase must be gone"
        );
        assert_eq!(image.slots(), 1, "the {name} device: one keyslot left");
    }
    assert!(
        !left.opens_by_temporary(&key),
        "the first device: the temporary key must be gone"
    );
    assert!(!key.is_left(), "the temporary key file must be deleted");
    assert!(recorded(&store), "the passphrase step must be recorded");
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_key_file_device_loses_its_temporary_key_and_keeps_its_key_file() {
    inside_the_container();
    let work = Work::new(30);
    private_dir(Path::new(KEY_DIR));
    let key_file = PrivateFile::create(KEY_FILE, KEY_FILE_BYTES);
    let temporary = TemporaryKey::create("hxcrypt1");
    let keyed = Image::with_temporary_key(1, &temporary);
    keyed.add_key(Key::File(&temporary.path()), Key::File(key_file.path()));
    assert_eq!(
        keyed.slots(),
        2,
        "fixture: the temporary key and the key file"
    );
    let crypttab = format!("hxcrypt1 /dev/hxluks1 {KEY_FILE} luks\n");
    let (paths, store) = env_for(work.dir(), &crypttab);
    let env = engine_env(paths);
    let result = change_passphrase(&env, &store, None, &new());
    succeeded(&result, "a key file device that holds a temporary key");
    assert!(
        keyed.opens_by_file(key_file.path()),
        "the key file must still open the device"
    );
    assert!(
        !keyed.opens_by_temporary(&temporary),
        "the temporary key must be gone"
    );
    assert!(
        !keyed.opens(CHOSEN),
        "the new passphrase must not have been added"
    );
    assert_eq!(keyed.slots(), 1, "only the key file is left");
    assert!(
        !temporary.is_left(),
        "the temporary key file must be deleted"
    );
    assert!(recorded(&store), "the passphrase step must be recorded");
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn two_devices_change_together() {
    inside_the_container();
    let work = Work::new(10);
    let (first, first_key) = temporary_image(1);
    let (second, second_key) = temporary_image(2);
    let crypttab = format!("{}{}", crypttab_line(1), crypttab_line(2));
    let (paths, store) = env_for(work.dir(), &crypttab);
    let env = engine_env(paths);
    let result = change_passphrase(&env, &store, None, &new());
    succeeded(&result, "two devices");
    assert_volume_changed(&first, &first_key, "the first device");
    assert_volume_changed(&second, &second_key, "the second device");
    assert!(recorded(&store), "the passphrase step must be recorded");
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_device_that_nothing_old_opens_stops_everything_before_any_change() {
    inside_the_container();
    let work = Work::new(11);
    let (first, first_key) = temporary_image(1);
    // The second device has no temporary key file and no passphrase is given:
    // nothing opens it.
    let second = Image::new(2, "another passphrase");
    let crypttab = format!("{}{}", crypttab_line(1), crypttab_line(2));
    let (paths, store) = env_for(work.dir(), &crypttab);
    let env = engine_env(paths);
    let result = change_passphrase(&env, &store, None, &new());
    assert!(
        matches!(result, Err(DiskError::WrongPassphrase)),
        "a device nothing old opens: change_passphrase answered {result:?}"
    );
    assert!(
        first.opens_by_temporary(&first_key),
        "the first device must still open with its temporary key"
    );
    assert!(
        first_key.is_left(),
        "the temporary key file must be left alone"
    );
    assert!(
        !first.opens(CHOSEN),
        "the first device must not have the new passphrase"
    );
    assert_eq!(first.slots(), 1, "the first device must be unchanged");
    assert!(
        !second.opens(CHOSEN),
        "the second device must not have the new passphrase"
    );
    assert_eq!(second.slots(), 1, "the second device must be unchanged");
    assert!(
        !recorded(&store),
        "the passphrase step must not be recorded"
    );
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_device_with_no_free_keyslot_stops_everything_before_any_change() {
    inside_the_container();
    let work = Work::new(12);
    let (full, full_key) = temporary_image(1);
    for index in 0..KEYSLOTS_MAX - 1 {
        full.add_key(
            Key::File(&full_key.path()),
            Key::Phrase(&format!("fill-{index}")),
        );
    }
    assert_eq!(
        full.slots(),
        KEYSLOTS_MAX,
        "fixture: the first image must have every keyslot taken"
    );
    let (other, other_key) = temporary_image(2);
    let crypttab = format!("{}{}", crypttab_line(1), crypttab_line(2));
    let (paths, store) = env_for(work.dir(), &crypttab);
    let env = engine_env(paths);
    let result = change_passphrase(&env, &store, None, &new());
    assert!(
        matches!(result, Err(DiskError::NoKeyslot)),
        "a device with 32 keyslots: change_passphrase answered {result:?}"
    );
    assert_eq!(
        full.slots(),
        KEYSLOTS_MAX,
        "the full device must be unchanged"
    );
    assert!(
        !full.opens(CHOSEN),
        "the full device must not have the new passphrase"
    );
    assert_eq!(other.slots(), 1, "the other device must be unchanged");
    assert!(
        !other.opens(CHOSEN),
        "the other device must not have the new passphrase"
    );
    assert!(
        full_key.is_left() && other_key.is_left(),
        "no temporary key file may be deleted"
    );
    assert!(
        !recorded(&store),
        "the passphrase step must not be recorded"
    );
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn the_call_can_be_repeated_after_a_cut_and_finishes_the_job() {
    inside_the_container();
    let work = Work::new(13);
    let (image, key) = temporary_image(1);
    // A call that was cut after the addition: the temporary key and the new
    // passphrase both open the device.
    image.add_key(Key::File(&key.path()), Key::Phrase(CHOSEN));
    assert!(
        image.opens_by_temporary(&key),
        "fixture: the temporary key must open"
    );
    assert!(image.opens(CHOSEN), "fixture: the new passphrase must open");
    assert_eq!(image.slots(), 2, "fixture: two keyslots");
    let (paths, store) = env_for(work.dir(), &crypttab_line(1));
    let env = engine_env(paths);
    let result = change_passphrase(&env, &store, None, &new());
    succeeded(&result, "a repeated call");
    assert_passphrase_changed(&image, &key, &store, "a repeated call");
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_device_that_opens_by_a_key_file_keeps_it_and_loses_only_the_temporary_key() {
    inside_the_container();
    let work = Work::new(14);
    private_dir(Path::new(KEY_DIR));
    let key_file = PrivateFile::create(KEY_FILE, KEY_FILE_BYTES);
    let keyed_key = TemporaryKey::create("hxcrypt1");
    let keyed = Image::with_temporary_key(1, &keyed_key);
    keyed.add_key(Key::File(&keyed_key.path()), Key::File(key_file.path()));
    let (typed, typed_key) = temporary_image(2);
    assert_eq!(
        keyed.slots(),
        2,
        "fixture: the temporary key and the key file"
    );
    assert!(
        keyed.opens_by_file(key_file.path()),
        "fixture: the key file must open the device"
    );
    let crypttab = format!(
        "hxcrypt1 /dev/hxluks1 {KEY_FILE} luks\n{}",
        crypttab_line(2)
    );
    let (paths, store) = env_for(work.dir(), &crypttab);
    let env = engine_env(paths);
    let result = change_passphrase(&env, &store, None, &new());
    succeeded(&result, "a device that opens by a key file");
    // The contract of `src/disk.rs` (`needs_add`): "A device that opens by a key
    // file keeps its key file and never gets the passphrase." Its temporary key
    // goes after the key that remains (here the key file, `prove`) is proven.
    assert!(
        keyed.opens_by_file(key_file.path()),
        "the key file must still open the device"
    );
    assert!(
        !keyed.opens_by_temporary(&keyed_key),
        "the temporary key must be gone"
    );
    assert!(
        !keyed.opens(CHOSEN),
        "the new passphrase must not have been added"
    );
    assert_eq!(keyed.slots(), 1, "only the key file is left");
    assert!(
        !keyed_key.is_left(),
        "the temporary key file must be deleted"
    );
    assert_volume_changed(&typed, &typed_key, "the other device");
    assert!(recorded(&store), "the passphrase step must be recorded");
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_luks1_device_is_refused_before_anything_is_touched() {
    inside_the_container();
    let work = Work::new(15);
    let key = TemporaryKey::create("hxcrypt1");
    let image = Image::with_temporary_key_luks1(1, &key);
    let (paths, store) = env_for(work.dir(), &crypttab_line(1));
    let env = engine_env(paths);
    let result = change_passphrase(&env, &store, None, &new());
    assert!(
        matches!(result, Err(DiskError::Unsupported(_))),
        "a LUKS1 device: change_passphrase answered {result:?}"
    );
    assert!(
        image.opens_by_temporary(&key),
        "the LUKS1 device must still open with its temporary key"
    );
    assert!(key.is_left(), "the temporary key file must be left alone");
    assert!(
        !image.opens(CHOSEN),
        "the LUKS1 device must not have the new passphrase"
    );
    assert!(
        !recorded(&store),
        "the passphrase step must not be recorded"
    );
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_crypttab_without_devices_applies_the_step_and_runs_nothing() {
    inside_the_container();
    let work = Work::new(16);
    let crypttab = "# the encrypted devices of this machine\n\
                    scratchswap /dev/zram0 /dev/urandom swap\n";
    let (paths, store) = env_for(work.dir(), crypttab);
    let env = Env {
        paths,
        runner: &NO_RUN,
        pam: &NO_PAM,
        note: &ignore_note,
    };
    let result = change_passphrase(&env, &store, None, &new());
    succeeded(&result, "a table without devices");
    assert!(recorded(&store), "the passphrase step must be recorded");
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn the_new_passphrase_equal_to_the_old_one_is_refused() {
    inside_the_container();
    let work = Work::new(17);
    let image = Image::new(1, FIRST);
    let (paths, store) = env_for(work.dir(), &crypttab_line(1));
    let env = engine_env(paths);
    let given = secret(FIRST);
    let result = change_passphrase(&env, &store, Some(&given), &secret(FIRST));
    assert!(
        matches!(result, Err(DiskError::Unchanged)),
        "a new passphrase equal to the old one: change_passphrase answered {result:?}"
    );
    assert!(
        image.opens(FIRST),
        "the device must still open with the old passphrase"
    );
    assert_eq!(image.slots(), 1, "the device must be unchanged");
    assert!(
        !recorded(&store),
        "the passphrase step must not be recorded"
    );
}

// Group 3: the images. `change_passphrase` makes the initramfs images in the
// boot directory carry the console keymap and list no temporary key, with the
// container's real `dracut` and `lsinitrd`. Every test has the template images
// (keymap `us`, no key) in its boot directory, one device that opens by its
// temporary key file, and no old passphrase.

/// Fails the test unless the device of `image` has the new passphrase and only
/// that one, the temporary key `key` no longer opens it, and its file is gone.
fn assert_volume_changed(image: &Image, key: &TemporaryKey, what: &str) {
    assert!(
        image.opens(CHOSEN),
        "{what}: the new passphrase must open the device"
    );
    assert!(
        !image.opens_by_temporary(key),
        "{what}: the temporary key must be gone"
    );
    assert_eq!(image.slots(), 1, "{what}: one keyslot left");
    assert!(
        !key.is_left(),
        "{what}: the temporary key file must be deleted"
    );
}

/// Fails the test unless the device of `image` has the new passphrase and only
/// that one, the temporary key is gone with its file, and the passphrase step is
/// recorded.
fn assert_passphrase_changed(image: &Image, key: &TemporaryKey, store: &Store, what: &str) {
    assert_volume_changed(image, key, what);
    assert!(
        recorded(store),
        "{what}: the passphrase step must be recorded"
    );
}

/// Fails the test unless the temporary key still opens the device of `image`,
/// its file is still there, and the passphrase step is not recorded. The new
/// passphrase may have been added already: it is, once an image fails after the
/// proof, and the next call finishes the work.
fn assert_temporary_key_kept(image: &Image, key: &TemporaryKey, store: &Store, what: &str) {
    assert!(
        image.opens_by_temporary(key),
        "{what}: the device must still open with the temporary key"
    );
    assert!(
        key.is_left(),
        "{what}: the temporary key file must be left alone"
    );
    assert!(
        !recorded(store),
        "{what}: the passphrase step must not be recorded"
    );
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn the_template_images_carry_us_and_both_list_crypt() {
    inside_the_container();
    // A check of the fixture, which every end-to-end test depends on: both
    // images are `--hostonly`, so both list the module only because the
    // container's `dracut.conf.d` adds it.
    let template = boot_template();
    for (name, file) in [("main", MAIN_IMAGE), ("lts", LTS_IMAGE)] {
        assert_eq!(
            image_keymap(&template.join(file)).as_deref(),
            Some(DEFAULT_KEYMAP),
            "the {name} template image must carry the keymap {DEFAULT_KEYMAP}"
        );
        assert!(
            image_lists_crypt(&template.join(file)),
            "the {name} template image does not list the {CRYPT_MODULE} module: \
             tests/container/luks.sh must write /etc/dracut.conf.d/10-hyprnux-test.conf \
             with add_dracutmodules+=\" crypt \" before the images are built"
        );
    }
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn images_that_carry_the_keymap_are_not_rebuilt() {
    inside_the_container();
    let work = Work::new(18);
    let (image, key) = temporary_image(1);
    let (paths, store) = env_for(work.dir(), &crypttab_line(1));
    let main = main_image(work.dir());
    let lts = lts_image(work.dir());
    let before = [fingerprint(&main), fingerprint(&lts)];
    let env = engine_env(paths);
    let result = change_passphrase(&env, &store, None, &new());
    succeeded(&result, "images that carry the keymap");
    assert_eq!(
        [fingerprint(&main), fingerprint(&lts)],
        before,
        "an image that carried the keymap was rebuilt"
    );
    assert_passphrase_changed(&image, &key, &store, "images that carry the keymap");
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_new_console_keymap_reaches_both_images_before_the_passphrase_changes() {
    inside_the_container();
    let work = Work::new(19);
    let (image, key) = temporary_image(1);
    let (paths, store) = env_with_keymap(work.dir(), &crypttab_line(1), "fr");
    let main = main_image(work.dir());
    let lts = lts_image(work.dir());
    let runner = RecordingRunner::new();
    let env = recording_env(paths, &runner);
    let result = change_passphrase(&env, &store, None, &new());
    succeeded(&result, "a new console keymap");
    // The real `dracut` built each image for the kernel of its own package,
    // and the lts image lists the module like the main one.
    assert_built_for(
        &runner,
        &[(MAIN_IMAGE, MAIN_PACKAGE), (LTS_IMAGE, LTS_PACKAGE)],
        "a new console keymap",
    );
    assert_rebuilt_for(&main, "main", "fr");
    assert_rebuilt_for(&lts, "lts", "fr");
    assert!(
        is_regular_file(&main),
        "the main image must be a regular file"
    );
    assert!(
        is_regular_file(&lts),
        "the lts image must be a regular file"
    );
    assert!(
        new_files_in(&boot_dir(work.dir())).is_empty(),
        "a file a new image is built in must not be left in the boot directory"
    );
    assert_passphrase_changed(&image, &key, &store, "a new console keymap");
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn an_image_that_cannot_be_read_is_rebuilt() {
    inside_the_container();
    let work = Work::new(20);
    let (_image, _key) = temporary_image(1);
    let (paths, store) = env_for(work.dir(), &crypttab_line(1));
    let main = main_image(work.dir());
    let lts = lts_image(work.dir());
    fs::write(&main, b"garbage")
        .unwrap_or_else(|error| panic!("cannot overwrite the main image: {error}"));
    let lts_before = fingerprint(&lts);
    let env = engine_env(paths);
    let result = change_passphrase(&env, &store, None, &new());
    succeeded(&result, "an image that cannot be read");
    assert_eq!(
        image_keymap(&main).as_deref(),
        Some(DEFAULT_KEYMAP),
        "the main image must carry the keymap {DEFAULT_KEYMAP} again"
    );
    assert_eq!(
        fingerprint(&lts),
        lts_before,
        "the image that was readable and current was rebuilt"
    );
    assert!(recorded(&store), "the passphrase step must be recorded");
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_leftover_new_file_of_a_cut_run_is_removed_and_the_rebuild_goes_on() {
    inside_the_container();
    let work = Work::new(21);
    let (_image, _key) = temporary_image(1);
    let (paths, store) = env_with_keymap(work.dir(), &crypttab_line(1), "fr");
    let main = main_image(work.dir());
    let lts = lts_image(work.dir());
    let leftover = boot_dir(work.dir()).join(format!("{MAIN_IMAGE}{NEW_SUFFIX}"));
    write_private(&leftover, b"garbage");
    let env = engine_env(paths);
    let result = change_passphrase(&env, &store, None, &new());
    succeeded(&result, "a leftover new file of a cut run");
    assert!(
        new_files_in(&boot_dir(work.dir())).is_empty(),
        "the leftover file of the cut run must be gone"
    );
    assert_rebuilt_for(&main, "main", "fr");
    assert_rebuilt_for(&lts, "lts", "fr");
    assert!(recorded(&store), "the passphrase step must be recorded");
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_missing_main_image_stops_the_call_before_the_temporary_key_goes() {
    inside_the_container();
    let work = Work::new(22);
    let (image, key) = temporary_image(1);
    let (paths, store) = env_for(work.dir(), &crypttab_line(1));
    let main = main_image(work.dir());
    fs::remove_file(&main).unwrap_or_else(|error| panic!("cannot remove the main image: {error}"));
    let env = engine_env(paths);
    let result = change_passphrase(&env, &store, None, &new());
    assert!(
        matches!(
            result,
            Err(DiskError::Initramfs(InitramfsError::Unsupported(
                Fault::MissingImage
            )))
        ),
        "a missing main image: change_passphrase answered {result:?}"
    );
    assert_temporary_key_kept(&image, &key, &store, "a missing main image");
    // The new passphrase was added and proven before the images were looked at;
    // nothing was removed, so the device opens both ways.
    assert!(
        image.opens(CHOSEN),
        "the new passphrase must open the device"
    );
    // The image is back: the next call finishes the job.
    fs::copy(boot_template().join(MAIN_IMAGE), &main)
        .unwrap_or_else(|error| panic!("cannot restore the main image: {error}"));
    fs::set_permissions(&main, Permissions::from_mode(0o600))
        .unwrap_or_else(|error| panic!("cannot protect {}: {error}", main.display()));
    let again = change_passphrase(&env, &store, None, &new());
    succeeded(&again, "the call after the main image came back");
    assert_passphrase_changed(
        &image,
        &key,
        &store,
        "the call after the main image came back",
    );
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_machine_without_an_lts_image_manages_only_the_main_one() {
    inside_the_container();
    let work = Work::new(23);
    let (_image, _key) = temporary_image(1);
    let (paths, store) = env_with_keymap(work.dir(), &crypttab_line(1), "fr");
    let main = main_image(work.dir());
    let lts = lts_image(work.dir());
    // The `linux-lts` kernel is installed (the machine's own modules directory
    // holds it) but its image is not there: there is nothing to keep in step.
    fs::remove_file(&lts).unwrap_or_else(|error| panic!("cannot remove the lts image: {error}"));
    let runner = RecordingRunner::new();
    let env = recording_env(paths, &runner);
    let result = change_passphrase(&env, &store, None, &new());
    succeeded(&result, "a machine without an lts image");
    assert_built_for(
        &runner,
        &[(MAIN_IMAGE, MAIN_PACKAGE)],
        "a machine without an lts image",
    );
    assert_rebuilt_for(&main, "main", "fr");
    assert!(
        !lts.exists(),
        "no lts image may appear on a machine that has none"
    );
    assert!(
        new_files_in(&boot_dir(work.dir())).is_empty(),
        "a file a new image is built in must not be left in the boot directory"
    );
    assert!(recorded(&store), "the passphrase step must be recorded");
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_kernel_that_cannot_be_found_stops_the_call_before_the_temporary_key_goes() {
    inside_the_container();
    let work = Work::new(24);
    let (image, key) = temporary_image(1);
    let (mut paths, store) = env_with_keymap(work.dir(), &crypttab_line(1), "fr");
    // A directory of the installed kernels with no kernel in it, so the kernel
    // of the package `linux` cannot be found: the system's own directory is
    // left alone.
    let empty = work.dir().join("modules");
    private_dir(&empty);
    paths.modules = empty;
    let main = main_image(work.dir());
    let lts = lts_image(work.dir());
    let before = [fingerprint(&main), fingerprint(&lts)];
    let env = engine_env(paths);
    let result = change_passphrase(&env, &store, None, &new());
    assert!(
        matches!(
            result,
            Err(DiskError::Initramfs(InitramfsError::Unsupported(
                Fault::NoKernel
            )))
        ),
        "a directory of kernels with no kernel: change_passphrase answered {result:?}"
    );
    assert_eq!(
        [fingerprint(&main), fingerprint(&lts)],
        before,
        "an image was changed although no kernel was found"
    );
    assert_temporary_key_kept(&image, &key, &store, "a kernel that cannot be found");
    assert!(
        image.opens(CHOSEN),
        "the new passphrase was added before the images were looked at"
    );
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_crypttab_without_passphrase_devices_never_touches_the_images() {
    inside_the_container();
    let work = Work::new(25);
    let crypttab = "# the encrypted devices of this machine\n\
                    scratchswap /dev/zram0 /dev/urandom swap\n";
    let (paths, store) = env_with_keymap(work.dir(), crypttab, "fr");
    let main = main_image(work.dir());
    let lts = lts_image(work.dir());
    let before = [fingerprint(&main), fingerprint(&lts)];
    let env = engine_env(paths);
    let result = change_passphrase(&env, &store, None, &new());
    succeeded(&result, "a table without passphrase devices");
    assert_eq!(
        [fingerprint(&main), fingerprint(&lts)],
        before,
        "an image was rebuilt although no device opens by a passphrase"
    );
    assert!(recorded(&store), "the passphrase step must be recorded");
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_machine_without_linux_lts_manages_only_the_main_image() {
    inside_the_container();
    let work = Work::new(26);
    let (image, key) = temporary_image(1);
    let (mut paths, store) = env_with_keymap(work.dir(), &crypttab_line(1), "fr");
    // The machine's directory of installed kernels holds the `linux` kernel
    // only: the same version as the real one, with a `pkgbase` that names its
    // package. `dracut` still finds the real kernel under `/usr/lib/modules` by
    // its version. The lts image is in the boot directory, but its kernel is
    // not installed, so the engine has nothing to keep in step there.
    let modules = work.dir().join("modules");
    install_kernel_dir(&modules, &installed_kernel(MAIN_PACKAGE), MAIN_PACKAGE);
    paths.modules = modules;
    let main = main_image(work.dir());
    let lts = lts_image(work.dir());
    let lts_before = fingerprint(&lts);
    let runner = RecordingRunner::new();
    let env = recording_env(paths, &runner);
    let result = change_passphrase(&env, &store, None, &new());
    succeeded(&result, "a machine without linux-lts");
    assert_built_for(
        &runner,
        &[(MAIN_IMAGE, MAIN_PACKAGE)],
        "a machine without linux-lts",
    );
    assert_rebuilt_for(&main, "main", "fr");
    assert_eq!(
        fingerprint(&lts),
        lts_before,
        "the lts image was rebuilt although its kernel is not installed"
    );
    assert_eq!(
        image_keymap(&lts).as_deref(),
        Some(DEFAULT_KEYMAP),
        "the lts image must still carry the keymap {DEFAULT_KEYMAP}"
    );
    assert!(
        new_files_in(&boot_dir(work.dir())).is_empty(),
        "a file a new image is built in must not be left in the boot directory"
    );
    assert_passphrase_changed(&image, &key, &store, "a machine without linux-lts");
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_stale_lts_image_alone_is_rebuilt_for_the_lts_kernel() {
    inside_the_container();
    let work = Work::new(27);
    let (image, key) = temporary_image(1);
    // The machine's keymap is `us`, and the main image, the template's, carries
    // it.
    let (paths, store) = env_for(work.dir(), &crypttab_line(1));
    let main = main_image(work.dir());
    let lts = lts_image(work.dir());
    // The lts image is one built when the keyboard was another one: the real
    // `dracut` builds it from a console file that says `fr`, then the machine's
    // console file says `us` again, as the one the engine is given does.
    build_image(&lts, &installed_kernel(LTS_PACKAGE), "fr");
    set_machine_keymap(DEFAULT_KEYMAP);
    assert_eq!(
        image_keymap(&lts).as_deref(),
        Some("fr"),
        "fixture: the lts image must carry the keymap fr"
    );
    assert_eq!(
        image_keymap(&main).as_deref(),
        Some(DEFAULT_KEYMAP),
        "fixture: the main image must carry the keymap {DEFAULT_KEYMAP}"
    );
    let main_before = fingerprint(&main);
    let runner = RecordingRunner::new();
    let env = recording_env(paths, &runner);
    let result = change_passphrase(&env, &store, None, &new());
    succeeded(&result, "a stale lts image");
    assert_built_for(&runner, &[(LTS_IMAGE, LTS_PACKAGE)], "a stale lts image");
    assert_rebuilt_for(&lts, "lts", DEFAULT_KEYMAP);
    assert_eq!(
        fingerprint(&main),
        main_before,
        "the main image carried the keymap and was rebuilt"
    );
    assert!(
        new_files_in(&boot_dir(work.dir())).is_empty(),
        "a file a new image is built in must not be left in the boot directory"
    );
    assert_passphrase_changed(&image, &key, &store, "a stale lts image");
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn the_recovery_image_is_left_alone() {
    inside_the_container();
    /// What the recovery image holds: nothing the engine could take for an
    /// image it manages.
    const RECOVERY_BYTES: &[u8] = b"the recovery image, which the engine never touches";
    let work = Work::new(28);
    let (image, key) = temporary_image(1);
    let (paths, store) = env_with_keymap(work.dir(), &crypttab_line(1), "fr");
    let main = main_image(work.dir());
    let lts = lts_image(work.dir());
    // The recovery image has the name of the main one, in `<boot>/recovery`.
    let recovery_dir = boot_dir(work.dir()).join("recovery");
    private_dir(&recovery_dir);
    let recovery = recovery_dir.join(MAIN_IMAGE);
    write_private(&recovery, RECOVERY_BYTES);
    let before = fingerprint(&recovery);
    let runner = RecordingRunner::new();
    let env = recording_env(paths, &runner);
    let result = change_passphrase(&env, &store, None, &new());
    succeeded(&result, "a recovery image");
    assert_built_for(
        &runner,
        &[(MAIN_IMAGE, MAIN_PACKAGE), (LTS_IMAGE, LTS_PACKAGE)],
        "a recovery image",
    );
    assert_rebuilt_for(&main, "main", "fr");
    assert_rebuilt_for(&lts, "lts", "fr");
    let after = fs::read(&recovery)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", recovery.display()));
    assert_eq!(
        after.as_slice(),
        RECOVERY_BYTES,
        "the recovery image was changed"
    );
    assert_eq!(
        fingerprint(&recovery),
        before,
        "the recovery image was replaced"
    );
    let names: Vec<String> = fs::read_dir(&recovery_dir)
        .unwrap_or_else(|error| panic!("cannot list {}: {error}", recovery_dir.display()))
        .map(|entry| {
            entry
                .unwrap_or_else(|error| panic!("cannot read an entry of the recovery: {error}"))
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(
        names,
        [MAIN_IMAGE],
        "the recovery directory must hold the one file it held"
    );
    assert_passphrase_changed(&image, &key, &store, "a recovery image");
}
// Group 4: the temporary key files themselves. The installer leaves one random
// key file, that of the root volume, in `/etc/cryptsetup-keys.d`, named after
// the mapping (the engine handles up to three volumes alike, and these tests
// build a second one too), and a `dracut` configuration that puts it in the
// initramfs images. The tests use
// the real directory and the real configuration place of the container, and the
// real `cryptsetup`, `dracut` and `lsinitrd`: the probe that finds the keys, the
// configuration that carries them into an image, the listing that shows them
// there, and the end of all of it, which leaves no key anywhere.
//
// Every test builds the key-free template images (by `env_for`) before it writes
// the configuration, so that no template ever carries a key, and holds the
// configuration in a guard that removes it whatever the test did.

/// The line of the table for the volume `mapping`, on the device
/// `/dev/hxluks<number>`: opened by a typed passphrase, as the installer writes
/// it, so its temporary key is the file named after the mapping.
fn volume_line(mapping: &str, number: u32) -> String {
    format!("{mapping} /dev/hxluks{number} none luks\n")
}

/// Makes the key file at `path` hold `bytes`, as the installer leaves one:
/// readable by its owner only.
fn put_key_file(path: &Path, bytes: &[u8]) {
    let _ = fs::remove_file(path);
    write_private(path, bytes);
    fs::set_permissions(path, Permissions::from_mode(0o400))
        .unwrap_or_else(|error| panic!("cannot protect {}: {error}", path.display()));
}

/// The `dracut` configuration of the installer, at the place the engine removes
/// it from. While it is there, every image `dracut` builds lists the key files it
/// names. The file is removed when the value is dropped, whatever the test did.
struct KeyConf;

impl KeyConf {
    /// Writes the configuration that puts the key files `names` (file names of
    /// the key directory) in the images.
    fn write(names: &[&str]) -> KeyConf {
        let items: String = names
            .iter()
            .map(|name| format!(" {KEY_DIR}/{name}"))
            .collect();
        let text = format!("install_items+=\"{items} \"\n");
        let path = Path::new(DRACUT_KEY_CONF);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)
                .unwrap_or_else(|error| panic!("cannot create {}: {error}", dir.display()));
        }
        fs::write(path, text)
            .unwrap_or_else(|error| panic!("cannot write {}: {error}", path.display()));
        fs::set_permissions(path, Permissions::from_mode(0o644))
            .unwrap_or_else(|error| panic!("cannot protect {}: {error}", path.display()));
        KeyConf
    }

    /// Whether the configuration is still there.
    fn is_left(&self) -> bool {
        fs::symlink_metadata(DRACUT_KEY_CONF).is_ok()
    }
}

impl Drop for KeyConf {
    fn drop(&mut self) {
        let _ = fs::remove_file(DRACUT_KEY_CONF);
    }
}

/// What `lsinitrd <image>` lists: the files of the image with their mode and
/// size, never their content. The call must end well.
fn image_listing(image: &Path) -> String {
    let call = Call::new(Program::Lsinitrd)
        .arg(path_text(image))
        .timeout(FIXTURE_TIMEOUT);
    let output = run_program(&call);
    assert_eq!(
        output.code, EXIT_OK,
        "lsinitrd of an image exited with code {}",
        output.code
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Whether the listing of `image` names the key file `name` of the key
/// directory: a line whose last word is the path of the file inside the image.
fn image_lists_key(image: &Path, name: &str) -> bool {
    let wanted = format!("{KEY_DIR_IN_IMAGE}/{name}");
    image_listing(image)
        .lines()
        .any(|line| line.split_whitespace().next_back() == Some(wanted.as_str()))
}

/// Builds the main and the lts image of the boot directory under `dir` with
/// `dracut`, over the images that are there: the configuration of the installer
/// must be in place, so each lists the keys it names. They are the images the
/// first boot starts from.
fn build_keyed_images(dir: &Path) {
    for (path, package) in [
        (main_image(dir), MAIN_PACKAGE),
        (lts_image(dir), LTS_PACKAGE),
    ] {
        build_image(&path, &installed_kernel(package), DEFAULT_KEYMAP);
    }
}

/// Fails the test unless both images of the boot directory under `dir` list the
/// key file `name`; `what` says which key it is.
fn assert_images_list_key(dir: &Path, name: &str, what: &str) {
    for (image, path) in [("main", main_image(dir)), ("lts", lts_image(dir))] {
        assert!(
            image_lists_key(&path, name),
            "fixture: the {image} image must list the {what} key: the configuration that \
             puts it there is the installer's, and lsinitrd must show it"
        );
    }
}

/// Fails the test when one of the images of the boot directory under `dir` lists
/// the key file `name`.
fn assert_images_hold_no_key(dir: &Path, name: &str, what: &str) {
    for (image, path) in [("main", main_image(dir)), ("lts", lts_image(dir))] {
        assert!(
            !image_lists_key(&path, name),
            "the {image} image must not list the {what} key"
        );
    }
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn the_probe_says_opens_for_a_volume_formatted_with_its_temporary_key_file() {
    inside_the_container();
    let work = Work::new(31);
    let key = TemporaryKey::create(ROOT_MAPPING);
    let _image = Image::with_temporary_key(1, &key);
    let (paths, _store) = env_for(work.dir(), &volume_line(ROOT_MAPPING, 1));
    let env = engine_env(paths);
    // The key file is where the installer puts it: the key directory of the
    // machine, named after the mapping, 64 random bytes, readable by root only.
    assert_eq!(
        key.path(),
        Path::new("/etc/cryptsetup-keys.d/cryptroot.key"),
        "fixture: the key file of the root volume"
    );
    assert_eq!(
        env.paths.key_dir,
        Path::new(KEY_DIR),
        "the engine's key directory must be the one the installer writes to"
    );
    let metadata = fs::symlink_metadata(key.path())
        .unwrap_or_else(|error| panic!("cannot examine the key file: {error}"));
    assert!(metadata.is_file(), "the key file must be a regular file");
    assert_eq!(
        metadata.len() as usize,
        TEMPORARY_KEY_BYTES,
        "the key file must be {TEMPORARY_KEY_BYTES} bytes"
    );
    assert_eq!(
        metadata.permissions().mode() & 0o777,
        0o400,
        "the key file must be readable by its owner only"
    );
    let probed = probe_temporary_key(&env, 0);
    assert_eq!(
        probed.probe,
        Probe::Opens,
        "the temporary key opens the volume it formatted: the probe answered {:?}, notes {:?}",
        probed.probe,
        probed.notes
    );
    assert!(
        probed.notes.is_empty(),
        "the probe left notes: {:?}",
        probed.notes
    );
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_key_file_of_other_bytes_is_the_real_wrong_key_and_the_probe_says_closed() {
    inside_the_container();
    let work = Work::new(34);
    let key = TemporaryKey::create(ROOT_MAPPING);
    let image = Image::with_temporary_key(1, &key);
    let (paths, _store) = env_for(work.dir(), &volume_line(ROOT_MAPPING, 1));
    let env = engine_env(paths);
    // Other bytes in the file, as a key that was removed from the disk leaves
    // the file: `opens_by_file` panics unless the real exit code is 0 or 2, so
    // this pins the code the engine reads as "does not open".
    put_key_file(&key.path(), &random_key());
    assert!(
        !image.opens_by_file(&key.path()),
        "a key file of other bytes must not open the volume"
    );
    let probed = probe_temporary_key(&env, 0);
    assert_eq!(
        probed.probe,
        Probe::Closed,
        "a key that does not open the volume: the probe answered {:?}, notes {:?}",
        probed.probe,
        probed.notes
    );
    assert!(
        probed.notes.is_empty(),
        "exit code 2 is an answer, not a failure: the probe noted {:?}",
        probed.notes
    );
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn the_probe_tries_the_root_and_the_data_volume_by_their_own_key_files() {
    inside_the_container();
    let work = Work::new(33);
    let root_key = TemporaryKey::create(ROOT_MAPPING);
    let _root = Image::with_temporary_key(1, &root_key);
    let data_key = TemporaryKey::create(DATA_MAPPING);
    let _data = Image::with_temporary_key(2, &data_key);
    let crypttab = format!(
        "{}{}",
        volume_line(ROOT_MAPPING, 1),
        volume_line(DATA_MAPPING, 2)
    );
    let (paths, _store) = env_for(work.dir(), &crypttab);
    let env = engine_env(paths);
    let says = |what: &str, expected: Probe| {
        let probed = probe_temporary_key(&env, 0);
        assert_eq!(
            probed.probe, expected,
            "{what}: the probe answered {:?}, notes {:?}",
            probed.probe, probed.notes
        );
        assert!(
            probed.notes.is_empty(),
            "{what}: the probe left notes: {:?}",
            probed.notes
        );
    };
    says("both keys open", Probe::Opens);
    // The root volume's key goes wrong: the data volume's own key still opens.
    put_key_file(&root_key.path(), &random_key());
    says("only the data key opens", Probe::Opens);
    // Both keys are wrong: exit code 2 for each, nothing opens.
    put_key_file(&data_key.path(), &random_key());
    says("no key opens", Probe::Closed);
    // The root key is right again, the data one still wrong.
    put_key_file(&root_key.path(), &root_key.bytes);
    says("only the root key opens", Probe::Opens);
    // The root file is gone and the data one wrong: nothing to try, nothing opens.
    fs::remove_file(root_key.path())
        .unwrap_or_else(|error| panic!("cannot remove the root key file: {error}"));
    says("no root file and a wrong data key", Probe::Closed);
    // The data key is right again and the root file still gone.
    put_key_file(&data_key.path(), &data_key.bytes);
    says("only the data file is there and opens", Probe::Opens);
    fs::remove_file(data_key.path())
        .unwrap_or_else(|error| panic!("cannot remove the data key file: {error}"));
    says("no key file at all", Probe::Closed);
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn lsinitrd_lists_a_key_given_by_install_items_and_only_that_one() {
    inside_the_container();
    let work = Work::new(35);
    // The key-free template is built first, so that it never carries the key.
    let _template = boot_template();
    let key = TemporaryKey::create(ROOT_MAPPING);
    let _conf = KeyConf::write(&[key.file_name().as_str()]);
    let image = work.dir().join("initramfs-keyed.img");
    build_image(&image, &installed_kernel(MAIN_PACKAGE), DEFAULT_KEYMAP);
    // The check the engine relies on can fail: a real image built with the
    // installer's configuration shows its key in the listing, and a key the
    // configuration does not name is not shown.
    assert!(
        image_lists_key(&image, "cryptroot.key"),
        "lsinitrd must list a key given by install_items as {KEY_DIR_IN_IMAGE}/cryptroot.key"
    );
    assert!(
        !image_lists_key(&image, "cryptdata.key"),
        "lsinitrd must not list a key the configuration does not name"
    );
    let listing = image_listing(&image);
    assert!(
        listing.lines().any(|line| line == LISTING_END),
        "the listing must end with the closing line {LISTING_END:?}, which the engine needs to \
         tell a whole listing from a cut one"
    );
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn an_image_rebuilt_while_the_configuration_is_there_is_refused_and_the_live_image_stays() {
    inside_the_container();
    let work = Work::new(36);
    let key = TemporaryKey::create(ROOT_MAPPING);
    let (paths, _store) = env_for(work.dir(), &volume_line(ROOT_MAPPING, 1));
    let conf = KeyConf::write(&[key.file_name().as_str()]);
    build_keyed_images(work.dir());
    assert_images_list_key(work.dir(), "cryptroot.key", "root");
    let main = main_image(work.dir());
    let lts = lts_image(work.dir());
    let before = [fingerprint(&main), fingerprint(&lts)];
    let env = engine_env(paths);
    let names = vec![key.file_name()];
    // The configuration is still there: the new image `dracut` builds lists the
    // key too, so the engine must refuse it, and the live image stays as it was.
    let refused = ensure_images(&env, 0, &names);
    assert!(
        matches!(refused, Err(InitramfsError::KeyStillInImage)),
        "a new image that lists the key: ensure_images answered {refused:?}"
    );
    assert_eq!(
        [fingerprint(&main), fingerprint(&lts)],
        before,
        "a live image was replaced by an image that lists the key"
    );
    assert!(
        new_files_in(&boot_dir(work.dir())).is_empty(),
        "the file a refused image was built in must not be left"
    );
    // Without the configuration the same call rebuilds both images clean.
    drop(conf);
    let done = ensure_images(&env, 0, &names);
    assert!(
        matches!(done, Ok(Ensured::Rebuilt)),
        "the configuration is gone: ensure_images answered {done:?}"
    );
    assert_images_hold_no_key(work.dir(), "cryptroot.key", "root");
    assert_rebuilt_for(&main, "main", DEFAULT_KEYMAP);
    assert_rebuilt_for(&lts, "lts", DEFAULT_KEYMAP);
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn after_the_change_the_probe_says_closed_and_no_file_configuration_or_image_holds_the_key() {
    inside_the_container();
    let work = Work::new(37);
    let key = TemporaryKey::create(ROOT_MAPPING);
    let image = Image::with_temporary_key(1, &key);
    let (paths, store) = env_for(work.dir(), &volume_line(ROOT_MAPPING, 1));
    // Written after `env_for`, which builds the key-free template on its first
    // call: both images of the boot directory are then built to list the key,
    // as the installer leaves them.
    let conf = KeyConf::write(&[key.file_name().as_str()]);
    build_keyed_images(work.dir());
    assert_images_list_key(work.dir(), "cryptroot.key", "root");
    let runner = RecordingRunner::new();
    let env = recording_env(paths, &runner);
    let before = probe_temporary_key(&env, 0);
    assert_eq!(
        before.probe,
        Probe::Opens,
        "before the change the temporary key opens the volume: the probe answered {:?}, notes {:?}",
        before.probe,
        before.notes
    );
    let result = change_passphrase(&env, &store, None, &new());
    succeeded(&result, "a volume whose images list its key");
    // Both images listed the key, so both were rebuilt (the configuration went
    // first), for the kernel of their own package.
    assert_built_for(
        &runner,
        &[(MAIN_IMAGE, MAIN_PACKAGE), (LTS_IMAGE, LTS_PACKAGE)],
        "images that listed the key",
    );
    assert_passphrase_changed(&image, &key, &store, "a volume whose images list its key");
    let after = probe_temporary_key(&env, 0);
    assert_eq!(
        after.probe,
        Probe::Closed,
        "after the change the probe answered {:?}, notes {:?}",
        after.probe,
        after.notes
    );
    assert!(!conf.is_left(), "the dracut configuration must be removed");
    assert_images_hold_no_key(work.dir(), "cryptroot.key", "root");
    assert_rebuilt_for(&main_image(work.dir()), "main", DEFAULT_KEYMAP);
    assert_rebuilt_for(&lts_image(work.dir()), "lts", DEFAULT_KEYMAP);
    assert!(
        new_files_in(&boot_dir(work.dir())).is_empty(),
        "a file a new image is built in must not be left in the boot directory"
    );
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn the_root_and_the_data_volume_each_lose_their_key_file_and_their_place_in_the_images() {
    inside_the_container();
    let work = Work::new(38);
    let root_key = TemporaryKey::create(ROOT_MAPPING);
    let root = Image::with_temporary_key(1, &root_key);
    let data_key = TemporaryKey::create(DATA_MAPPING);
    let data = Image::with_temporary_key(2, &data_key);
    let crypttab = format!(
        "{}{}",
        volume_line(ROOT_MAPPING, 1),
        volume_line(DATA_MAPPING, 2)
    );
    let (paths, store) = env_for(work.dir(), &crypttab);
    let conf = KeyConf::write(&[root_key.file_name().as_str(), data_key.file_name().as_str()]);
    build_keyed_images(work.dir());
    assert_images_list_key(work.dir(), "cryptroot.key", "root");
    assert_images_list_key(work.dir(), "cryptdata.key", "data");
    let env = engine_env(paths);
    let before = probe_temporary_key(&env, 0);
    assert_eq!(
        before.probe,
        Probe::Opens,
        "before the change the probe answered {:?}, notes {:?}",
        before.probe,
        before.notes
    );
    let result = change_passphrase(&env, &store, None, &new());
    succeeded(&result, "a root and a data volume");
    assert_volume_changed(&root, &root_key, "the root volume");
    assert_volume_changed(&data, &data_key, "the data volume");
    assert!(recorded(&store), "the passphrase step must be recorded");
    let after = probe_temporary_key(&env, 0);
    assert_eq!(
        after.probe,
        Probe::Closed,
        "after the change the probe answered {:?}, notes {:?}",
        after.probe,
        after.notes
    );
    assert!(!conf.is_left(), "the dracut configuration must be removed");
    assert_images_hold_no_key(work.dir(), "cryptroot.key", "root");
    assert_images_hold_no_key(work.dir(), "cryptdata.key", "data");
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_data_volume_that_opens_by_a_key_file_keeps_it_while_the_root_volume_changes() {
    inside_the_container();
    let work = Work::new(39);
    let root_key = TemporaryKey::create(ROOT_MAPPING);
    let root = Image::with_temporary_key(1, &root_key);
    // The data volume opens by a key file that stays; a temporary key opens it
    // too, so that the engine has one to take out and one to keep.
    let data_key = TemporaryKey::create(DATA_MAPPING);
    let data = Image::with_temporary_key(2, &data_key);
    let kept = PrivateFile::create(DATA_KEY_FILE, &random_key());
    data.add_key(Key::File(&data_key.path()), Key::File(kept.path()));
    assert_eq!(
        data.slots(),
        2,
        "fixture: the temporary key and the key file"
    );
    let crypttab = format!(
        "{}{DATA_MAPPING} /dev/hxluks2 {DATA_KEY_FILE} luks\n",
        volume_line(ROOT_MAPPING, 1)
    );
    let (paths, store) = env_for(work.dir(), &crypttab);
    let conf = KeyConf::write(&[root_key.file_name().as_str(), data_key.file_name().as_str()]);
    build_keyed_images(work.dir());
    assert_images_list_key(work.dir(), "cryptroot.key", "root");
    assert_images_list_key(work.dir(), "cryptdata.key", "data");
    let env = engine_env(paths);
    let result = change_passphrase(&env, &store, None, &new());
    succeeded(&result, "a data volume that opens by a key file");
    assert_volume_changed(&root, &root_key, "the root volume");
    assert!(
        data.opens_by_file(kept.path()),
        "the key file of the data volume must still open it"
    );
    assert!(
        !data.opens_by_temporary(&data_key),
        "the temporary key of the data volume must be gone"
    );
    assert!(
        !data.opens(CHOSEN),
        "the new passphrase must not have been added to a volume that opens by a key file"
    );
    assert_eq!(
        data.slots(),
        1,
        "only the key file is left on the data volume"
    );
    assert!(
        !data_key.is_left(),
        "the temporary key file of the data volume must be deleted"
    );
    assert!(!conf.is_left(), "the dracut configuration must be removed");
    assert_images_hold_no_key(work.dir(), "cryptroot.key", "root");
    assert_images_hold_no_key(work.dir(), "cryptdata.key", "data");
    assert!(recorded(&store), "the passphrase step must be recorded");
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn an_unmanaged_image_that_lists_the_key_stops_the_call_before_the_key_goes() {
    inside_the_container();
    let work = Work::new(40);
    let key = TemporaryKey::create(ROOT_MAPPING);
    let image = Image::with_temporary_key(1, &key);
    let (paths, store) = env_for(work.dir(), &volume_line(ROOT_MAPPING, 1));
    // An image the engine does not manage and cannot rebuild (it does not know
    // its kernel), built while the installer's configuration is there: it lists
    // the key. The managed images are the template's and list none.
    let conf = KeyConf::write(&[key.file_name().as_str()]);
    let fallback = boot_dir(work.dir()).join("initramfs-linux-fallback.img");
    build_image(&fallback, &installed_kernel(MAIN_PACKAGE), DEFAULT_KEYMAP);
    assert!(
        image_lists_key(&fallback, "cryptroot.key"),
        "fixture: the image the engine does not manage must list the key"
    );
    let env = engine_env(paths);
    let result = change_passphrase(&env, &store, None, &new());
    assert!(
        matches!(
            result,
            Err(DiskError::Initramfs(InitramfsError::KeyStillInImage))
        ),
        "an image the engine cannot rebuild lists the key: change_passphrase answered {result:?}"
    );
    assert_temporary_key_kept(
        &image,
        &key,
        &store,
        "an unmanaged image that lists the key",
    );
    assert!(
        image.opens(CHOSEN),
        "the new passphrase was added and proven before the images were looked at"
    );
    assert!(
        !conf.is_left(),
        "the configuration goes before the images are looked at"
    );
    assert!(
        image_lists_key(&fallback, "cryptroot.key"),
        "the engine must leave the image it does not manage as it was"
    );
    // The image is rebuilt without the key by whoever owns it: the next call
    // finishes the job.
    build_image(&fallback, &installed_kernel(MAIN_PACKAGE), DEFAULT_KEYMAP);
    assert!(
        !image_lists_key(&fallback, "cryptroot.key"),
        "fixture: the rebuilt image must list no key now that the configuration is gone"
    );
    let again = change_passphrase(&env, &store, None, &new());
    succeeded(&again, "the call after the image was rebuilt");
    assert_passphrase_changed(&image, &key, &store, "the call after the image was rebuilt");
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_real_listing_is_read_in_full_by_the_engines_runner() {
    inside_the_container();
    let template = boot_template();
    for (name, file) in [("main", MAIN_IMAGE), ("lts", LTS_IMAGE)] {
        // The engine's own call (`read_listing` in `src/initramfs.rs`), through
        // the engine's own runner, whose output limit is 1 MiB: a listing past it
        // is "unreadable", and the step would stop on a real machine.
        let call = Call::new(Program::Lsinitrd)
            .arg(path_text(&template.join(file)))
            .timeout(Duration::from_secs(20));
        let output = match SystemRunner.run(&call) {
            Ok(output) => output,
            Err(error) => {
                panic!("the listing of the {name} template image was not read: {error:?}")
            }
        };
        assert_eq!(
            output.code, EXIT_OK,
            "lsinitrd of the {name} template image exited with code {}",
            output.code
        );
        let size = output.stdout.len();
        eprintln!(
            "probe: the lsinitrd listing of the {name} template image is {size} bytes; \
             the runner reads {RUNNER_OUTPUT_LIMIT} at most"
        );
        assert!(
            size < RUNNER_OUTPUT_LIMIT,
            "the listing of the {name} template image is {size} bytes, past the runner's limit"
        );
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            text.lines().any(|line| line == LISTING_END),
            "the listing of the {name} template image has no closing line {LISTING_END:?}"
        );
    }
}

// The initramfs after the first boot: `sync_initramfs` against the real programs.

/// The done marker, as the machine of the test leaves it: a regular file owned
/// by root. `paths` is changed to name it, a lock directory under `dir` and a
/// flag directory under `dir` that does not exist, so the machine is neither
/// armed nor unfinished.
fn finished_machine(dir: &Path, mut paths: Paths) -> Paths {
    let marker = dir.join("first-boot-done");
    write_private(&marker, b"");
    paths.marker = marker;
    paths.initramfs_lock_dir = dir.join("lock");
    paths.run_dir = dir.join("run");
    paths
}

/// The marker of an update that did not end, in the state directory of `paths`.
fn stale_marker(paths: &Paths) -> PathBuf {
    paths.state_dir.join(STALE_MARKER)
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_console_file_that_changed_reaches_both_images_through_the_command() {
    inside_the_container();
    let work = Work::new(60);
    let (paths, _store) = env_with_keymap(work.dir(), "", "fr");
    let paths = finished_machine(work.dir(), paths);
    let main = main_image(work.dir());
    let lts = lts_image(work.dir());
    let runner = RecordingRunner::new();
    let env = recording_env(paths.clone(), &runner);
    let outcome = sync_initramfs(&env, 0);
    assert!(
        matches!(outcome, Ok(Outcome::Rebuilt)),
        "images on `us`, console file on `fr`: the run answered {outcome:?}"
    );
    // One build for each image, and the comparison that followed built nothing.
    assert_built_for(
        &runner,
        &[(MAIN_IMAGE, MAIN_PACKAGE), (LTS_IMAGE, LTS_PACKAGE)],
        "a changed console file",
    );
    assert_rebuilt_for(&main, "main", "fr");
    assert_rebuilt_for(&lts, "lts", "fr");
    assert!(
        new_files_in(&boot_dir(work.dir())).is_empty(),
        "a file a new image is built in must not be left in the boot directory"
    );
    assert!(
        !stale_marker(&paths).exists(),
        "the marker of an unfinished update must be gone after a run that ended well"
    );
    let lock = fs::symlink_metadata(&paths.initramfs_lock_dir)
        .unwrap_or_else(|error| panic!("the lock directory was not made: {error}"));
    assert!(lock.is_dir(), "the lock directory is not a directory");
    assert_eq!(
        (lock.mode() & 0o7777, lock.uid()),
        (0o700, 0),
        "the lock directory must be root's, mode 0700"
    );
    // Run again: nothing is left to do, and no image is touched.
    let before = [fingerprint(&main), fingerprint(&lts)];
    let again = sync_initramfs(&engine_env(paths), 0);
    assert!(
        matches!(again, Ok(Outcome::Current)),
        "a second run answered {again:?}"
    );
    assert_eq!(
        [fingerprint(&main), fingerprint(&lts)],
        before,
        "a run that found the images current rebuilt one"
    );
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_holder_of_the_real_lock_keeps_the_run_waiting_until_it_lets_go() {
    inside_the_container();
    let work = Work::new(61);
    let (paths, _store) = env_with_keymap(work.dir(), "", "fr");
    let paths = finished_machine(work.dir(), paths);
    let main = main_image(work.dir());
    let lts = lts_image(work.dir());
    let held = take_lock(&paths.initramfs_lock_dir, 0)
        .unwrap_or_else(|error| panic!("the first holder cannot take the lock: {error}"));
    let before = [fingerprint(&main), fingerprint(&lts)];
    let run_paths = paths.clone();
    let run = std::thread::spawn(move || sync_initramfs(&engine_env(run_paths), 0));
    // The run is blocked on the lock: as long as it is held, no image changes,
    // no marker is written and the run has not ended.
    std::thread::sleep(Duration::from_secs(3));
    assert!(!run.is_finished(), "the run did not wait for the lock");
    assert_eq!(
        [fingerprint(&main), fingerprint(&lts)],
        before,
        "an image was rebuilt while another run held the lock"
    );
    assert!(
        !stale_marker(&paths).exists(),
        "the marker was written before the run had the lock"
    );
    drop(held);
    let outcome = run.join().expect("the run panicked");
    assert!(
        matches!(outcome, Ok(Outcome::Rebuilt)),
        "the lock was given back: the run answered {outcome:?}"
    );
    assert_rebuilt_for(&main, "main", "fr");
    assert_rebuilt_for(&lts, "lts", "fr");
    assert!(!stale_marker(&paths).exists());
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_lock_directory_that_is_not_roots_private_one_is_refused_and_no_program_runs() {
    inside_the_container();
    let work = Work::new(62);
    let (paths, _store) = env_with_keymap(work.dir(), "", "fr");
    let mut paths = finished_machine(work.dir(), paths);
    let main = main_image(work.dir());
    let lts = lts_image(work.dir());
    let before = [fingerprint(&main), fingerprint(&lts)];
    let lock_dir = paths.initramfs_lock_dir.clone();
    let elsewhere = work.dir().join("elsewhere");
    for case in ["another owner", "open mode", "a link"] {
        let _ = fs::remove_file(&lock_dir);
        let _ = fs::remove_dir_all(&lock_dir);
        let _ = fs::remove_file(stale_marker(&paths));
        private_dir(&elsewhere);
        match case {
            "another owner" => {
                private_dir(&lock_dir);
                std::os::unix::fs::chown(&lock_dir, Some(1), Some(1)).expect("chown");
            }
            "open mode" => {
                private_dir(&lock_dir);
                fs::set_permissions(&lock_dir, Permissions::from_mode(0o750)).expect("chmod");
            }
            _ => symlink(&elsewhere, &lock_dir).expect("symlink"),
        }
        let snapshot = fs::symlink_metadata(&lock_dir).expect("the lock directory is there");
        paths.initramfs_lock_dir = lock_dir.clone();
        let env = Env {
            paths: paths.clone(),
            runner: &NO_RUN,
            pam: &NO_PAM,
            note: &ignore_note,
        };
        let result = sync_initramfs(&env, 0);
        assert!(
            matches!(result, Err(SyncError::LockDir(_))),
            "{case}: the run answered {result:?}"
        );
        let after = fs::symlink_metadata(&lock_dir).expect("the lock directory is still there");
        assert_eq!(
            (
                after.mode(),
                after.uid(),
                after.gid(),
                after.file_type().is_symlink()
            ),
            (
                snapshot.mode(),
                snapshot.uid(),
                snapshot.gid(),
                snapshot.file_type().is_symlink()
            ),
            "{case}: the lock directory was repaired or replaced"
        );
        assert!(
            fs::read_dir(&elsewhere).expect("read").next().is_none(),
            "{case}: a file was made inside the directory the link points to"
        );
        assert!(
            stale_marker(&paths).exists(),
            "{case}: the marker of the update that could not run must stay, so the next boot takes it up"
        );
        assert_eq!(
            [fingerprint(&main), fingerprint(&lts)],
            before,
            "{case}: an image was touched"
        );
    }
}

#[test]
#[ignore = "formats images and edits /dev: runs only through tests/container/luks.sh"]
fn a_machine_that_is_not_finished_or_is_armed_is_left_alone_by_the_command() {
    inside_the_container();
    let work = Work::new(63);
    let (paths, _store) = env_with_keymap(work.dir(), "", "fr");
    let finished = finished_machine(work.dir(), paths);
    let main = main_image(work.dir());
    let lts = lts_image(work.dir());
    let before = [fingerprint(&main), fingerprint(&lts)];
    // No done marker.
    let mut unfinished = finished.clone();
    unfinished.marker = work.dir().join("no-such-marker");
    // The done marker, and the arming flag next to it.
    let armed = finished.clone();
    private_dir(&armed.run_dir);
    write_private(&armed.run_dir.join("armed"), b"");
    for (what, paths) in [("unfinished", unfinished), ("armed", armed)] {
        let env = Env {
            paths: paths.clone(),
            runner: &NO_RUN,
            pam: &NO_PAM,
            note: &ignore_note,
        };
        let result = sync_initramfs(&env, 0);
        assert!(
            matches!(result, Ok(Outcome::Inert)),
            "{what}: the run answered {result:?}"
        );
        assert!(
            !paths.initramfs_lock_dir.exists() && !stale_marker(&paths).exists(),
            "{what}: a folder or a marker was made"
        );
        assert_eq!(
            [fingerprint(&main), fingerprint(&lts)],
            before,
            "{what}: an image was touched"
        );
    }
}

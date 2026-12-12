//! The disk passphrase: replacing the temporary key the installer left on the
//! encrypted volumes of the machine by the passphrase the user chose.
//!
//! The volumes come only from the table of the encrypted devices
//! (`/etc/crypttab`), parsed strictly, and are named to `cryptsetup` only by a
//! path the engine builds from a validated device name. Nothing a client sends
//! names a device or a path.
//!
//! The installer opens each volume with a temporary key, random bytes in the
//! file named after its mapping in the key directory, which the initramfs
//! images carry so that the first boot asks for nothing. The change runs in a
//! firm order (see [`change_passphrase`]): the new passphrase is added and
//! proven everywhere, the images are made to hold no temporary key, and only
//! then are the old keys removed, volume by volume, the surviving key being
//! proven again after each removal. The old keys include the passphrase an
//! earlier call added and was cut before removing the temporary key, when the
//! user then typed another one: a keyslot that neither the temporary key nor
//! the new passphrase opens is wiped by its number. Every step looks at its own
//! effect first and the state file notes how far the change got, so a call that
//! was cut or failed is finished by the next one.
//!
//! A passphrase reaches `cryptsetup` only through pipes and a temporary key only
//! as the path of its file: the engine never reads its bytes. No error carries a
//! passphrase, a device, a path, a line of the table or the output of a
//! program: a failure names the program and its exit code, or a fixed reason.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fmt::Display;
use std::fs;
use std::io;
use std::time::Duration;

use serde::de::IgnoredAny;
use serde::Deserialize;

use crate::collect::Env;
use crate::error::{DiskError, FileError, Unsupported};
use crate::initramfs;
use crate::process::{Call, Program, SecretBytes};
use crate::rootfs::{self, TrustedDir};
use crate::state::{DiskProbe, DiskProgress, Phase, State, Step};
use crate::store::{Lock, Store};
use crate::validate::Secret;

/// The exit code of a program that did what it was asked.
const EXIT_OK: i32 = 0;
/// The exit code of `cryptsetup isLuks` for a device that is not a LUKS one.
const ISLUKS_NOT_LUKS: i32 = 1;
/// The exit code of `cryptsetup open --test-passphrase` for a key that does
/// not open the device.
const TEST_DOES_NOT_OPEN: i32 = 2;

/// The most bytes read from the table of the encrypted devices, 64 KiB.
const CRYPTTAB_MAX_BYTES: u64 = 64 * 1024;
/// The most encrypted devices the engine manages, as entries of the table.
const MAX_DEVICES: usize = 3;
/// The most times the removal of the old passphrase is run on one device,
/// because the passphrase may hold several keyslots.
const MAX_REMOVALS: usize = 4;
/// The most times the removal of the temporary key is run on one device: the
/// installer sets it in one keyslot, and a device that still opens with it after
/// one removal fails the call, which the next call goes on from.
const MAX_TEMPORARY_REMOVALS: usize = 1;
/// The number of keyslots of a LUKS2 device.
const LUKS2_MAX_KEYSLOTS: usize = 32;
/// The most leftover keyslots removed from one device in one call: keyslots
/// that an earlier call, cut before its removals, filled with a passphrase the
/// user typed then (see [`remove_leftovers`]). A device that may still hold one
/// after them fails the call, which the next call goes on from.
const MAX_LEFTOVERS: usize = 2;

/// How long `cryptsetup isLuks` may run, in seconds.
const ISLUKS_TIMEOUT: Duration = Duration::from_secs(10);
/// How long `cryptsetup luksDump` may run, in seconds.
const DUMP_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a test of a key may run, in seconds: opening a device derives the
/// key, which takes time by design.
const TEST_TIMEOUT: Duration = Duration::from_secs(20);
/// How long adding a key may run, in seconds: it derives two keys.
const ADD_TIMEOUT: Duration = Duration::from_secs(45);
/// How long removing a key may run, in seconds.
const REMOVE_TIMEOUT: Duration = Duration::from_secs(20);

/// The characters that separate the fields of a line of the table.
const BLANKS: [char; 2] = [' ', '\t'];
/// The fewest fields of a line of the table: the name and the device.
const MIN_FIELDS: usize = 2;
/// The most fields of a line of the table: the name, the device, the key and
/// the options.
const MAX_FIELDS: usize = 4;
/// The longest name of a mapping, in bytes.
const NAME_MAX: usize = 64;
/// The characters, besides letters and digits, of the name of a mapping.
const NAME_EXTRA: &[u8] = b"_.-";
/// The longest `/dev/disk/by-id/` component, in bytes.
const ID_MAX: usize = 128;
/// The characters, besides letters and digits, of a `/dev/disk/by-id/`
/// component.
const ID_EXTRA: &[u8] = b"._:+-";
/// The longest node name under `/dev/`, in bytes.
const NODE_MAX: usize = 32;
/// The characters, besides letters and digits, of a node name under `/dev/`.
const NODE_EXTRA: &[u8] = b"_-";
/// The longest file name in the directory of the key files, in bytes.
const KEY_FILE_MAX: usize = 64;
/// The characters, besides letters and digits, of a key file name.
const KEY_FILE_EXTRA: &[u8] = b"._-";
/// The length of a canonical UUID, in bytes.
const UUID_LEN: usize = 36;
/// The positions of the dashes of a canonical UUID.
const UUID_DASHES: [usize; 4] = [8, 13, 18, 23];
/// The directory the key files are in.
const KEY_FILE_DIR: &str = "/etc/cryptsetup-keys.d/";
/// The end of the name of a key file: the temporary key of a volume is the
/// file named after its mapping.
const KEY_SUFFIX: &str = ".key";
/// The words of the key field that mean "a typed passphrase".
const TYPED_KEY_WORDS: [&str; 2] = ["-", "none"];
/// The key field of a line that has none.
const NO_KEY_WORD: &str = "none";
/// The key sources that are random bytes: the mapping is a random swap, not a
/// LUKS device.
const RANDOM_KEY_SOURCES: [&str; 3] = ["/dev/urandom", "/dev/random", "/dev/hw_random"];
/// The option words of the mappings that are not LUKS ones.
const NOT_LUKS_OPTIONS: [&str; 5] = ["plain", "tcrypt", "bitlk", "veracrypt", "loopaes"];
/// The beginnings of the option words only plain mappings use.
const NOT_LUKS_OPTION_PREFIXES: [&str; 3] = ["cipher=", "size=", "hash="];
/// The beginning of the option word that names a detached LUKS header: the
/// device itself holds no header, so `isLuks` would call it not LUKS and its
/// passphrase would be left unchanged.
const DETACHED_HEADER_OPTION_PREFIX: &str = "header=";
/// The beginnings of a device named by a UUID.
const UUID_PREFIXES: [&str; 2] = ["UUID=", "/dev/disk/by-uuid/"];
/// The beginnings of a device named by a partition UUID.
const PARTUUID_PREFIXES: [&str; 2] = ["PARTUUID=", "/dev/disk/by-partuuid/"];
/// The directory the engine names a device by UUID in.
const BY_UUID_DIR: &str = "/dev/disk/by-uuid/";
/// The directory the engine names a device by partition UUID in.
const BY_PARTUUID_DIR: &str = "/dev/disk/by-partuuid/";
/// The directory of the devices named by a hardware identifier.
const BY_ID_DIR: &str = "/dev/disk/by-id/";
/// The directory of the device nodes.
const DEV_DIR: &str = "/dev/";

/// Whether the passphrase screen applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskNeed {
    /// An encrypted device opens by a passphrase and the passphrase was not
    /// replaced yet.
    Needed,
    /// There is nothing to replace.
    NotNeeded,
}

impl DiskNeed {
    /// Every answer, in declaration order.
    pub const ALL: [DiskNeed; 2] = [DiskNeed::Needed, DiskNeed::NotNeeded];

    /// The name of the answer in a reply.
    pub const fn name(self) -> &'static str {
        match self {
            DiskNeed::Needed => "needed",
            DiskNeed::NotNeeded => "not-needed",
        }
    }
}

/// The answer to the status key `disk`, with the lines it leaves for the
/// journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskCheck {
    /// Whether the passphrase screen applies.
    pub need: DiskNeed,
    /// Lines for the journal: a program's name and exit code, or a fixed
    /// reason, never a path, a device, a key or a passphrase.
    pub notes: Vec<String>,
}

/// The status key `disk`: whether the passphrase screen applies. The engine
/// asks the disk itself: the screen applies while the temporary key of the
/// installer still opens an encrypted device (see [`probe_temporary_key`]).
///
/// It is `NotNeeded` past the phase `fresh` and once the step `passphrase` is
/// applied, with no table of the encrypted devices, and when the table keeps no
/// entry. A table that exists and cannot be read or parsed is `Needed`: the
/// screen is shown and the operation then fails with its reason. Otherwise the
/// answer kept in the state decides (`Closed` is `NotNeeded`, `Opens` is
/// `Needed`), and when none was kept the probe runs.
///
/// The probe's `Opens` and `Closed` are kept in the state, under its lock, so
/// that `status` does not ask the disk again and so that the screen outlives
/// the key: a keyboard change asks the passphrase again after the key is gone.
/// The state is read again under the lock and written only if it is still
/// `fresh` and unprobed. A store that cannot keep the answer is a note, not a
/// failure of `status`, and nothing is cached. An answer that could not be told
/// is `Needed`, with a note, and never kept. The owner of the table is the
/// store's.
pub fn disk_need(env: &Env<'_>, store: &Store, state: &State) -> DiskCheck {
    let answer = |need| DiskCheck {
        need,
        notes: Vec::new(),
    };
    if !passphrase_possible(state) {
        return answer(DiskNeed::NotNeeded);
    }
    let entries = match read_table(env, store.owner()) {
        Table::Empty => return answer(DiskNeed::NotNeeded),
        Table::Unreadable => return answer(DiskNeed::Needed),
        Table::Kept(entries) => entries,
    };
    match state.disk_probe() {
        Some(DiskProbe::Closed) => answer(DiskNeed::NotNeeded),
        Some(DiskProbe::Opens) => answer(DiskNeed::Needed),
        None => probe_and_keep(env, store, &entries),
    }
}

/// Whether the passphrase of the disk can still be asked of this state: it is
/// `fresh` and the step `passphrase` is not applied.
fn passphrase_possible(state: &State) -> bool {
    state.phase() == Phase::Fresh && !state.applied().contains(&Step::Passphrase)
}

/// Whether the passphrase is still mandatory, from the table and the kept
/// answer alone: no program runs. It is the decision of [`disk_need`] without
/// the probe: the state is `fresh`, the step is not applied, the table cannot be
/// read or keeps an entry, and the kept answer is not `Closed`. A disk nobody
/// asked yet counts as mandatory: the client sends `status`, which asks. `owner`
/// is the uid the table must belong to.
pub fn passphrase_pending(env: &Env<'_>, owner: u32, state: &State) -> bool {
    if !passphrase_possible(state) {
        return false;
    }
    match read_table(env, owner) {
        Table::Empty => false,
        Table::Unreadable => true,
        Table::Kept(_) => state.disk_probe() != Some(DiskProbe::Closed),
    }
}

/// What the table of the encrypted devices says to the passphrase screen.
enum Table {
    /// There is no table or it keeps no entry: there is nothing to ask.
    Empty,
    /// The table cannot be read, trusted or parsed.
    Unreadable,
    /// The entries the engine keeps.
    Kept(Vec<Entry>),
}

/// The table of the encrypted devices, which `owner` must own, as the
/// passphrase screen needs it.
fn read_table(env: &Env<'_>, owner: u32) -> Table {
    match rootfs::read_root_text(&env.paths.crypttab, owner, CRYPTTAB_MAX_BYTES) {
        Ok(None) => Table::Empty,
        Ok(Some(text)) => match parse_crypttab(&text) {
            Ok(entries) if entries.is_empty() => Table::Empty,
            Ok(entries) => Table::Kept(entries),
            Err(_) => Table::Unreadable,
        },
        Err(_) => Table::Unreadable,
    }
}

/// Runs the probe over `entries` and keeps an answer that opens or does not.
fn probe_and_keep(env: &Env<'_>, store: &Store, entries: &[Entry]) -> DiskCheck {
    let Probed { probe, mut notes } = probe_entries(env, entries);
    let (need, kept) = match probe {
        Probe::Opens => (DiskNeed::Needed, Some(DiskProbe::Opens)),
        Probe::Closed => (DiskNeed::NotNeeded, Some(DiskProbe::Closed)),
        Probe::Unknown => (DiskNeed::Needed, None),
    };
    if let Some(kept) = kept {
        if let Err(error) = keep_probe(store, kept) {
            notes.push(format!("the disk probe could not be kept: {error}"));
        }
    }
    DiskCheck { need, notes }
}

/// Keeps `probe` in the stored state. The state is read under the lock and
/// written only if it is still `fresh` and unprobed: an answer kept meanwhile,
/// or an account begun, stays as it is.
fn keep_probe(store: &Store, probe: DiskProbe) -> Result<(), DiskError> {
    let lock = store.lock()?;
    let state = store.read()?.unwrap_or_else(State::fresh);
    if state.phase() != Phase::Fresh || state.disk_probe().is_some() {
        return Ok(());
    }
    store.write(&lock, &state.with_disk_probe(probe)?)?;
    Ok(())
}

/// What the probe of the temporary key says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    /// The temporary key opens a volume.
    Opens,
    /// The temporary key opens none: every volume lost it or never had it.
    Closed,
    /// The probe could not tell.
    Unknown,
}

/// The answer of the probe and the lines it leaves for the journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probed {
    /// What the probe says.
    pub probe: Probe,
    /// Lines for the journal: a program's name and exit code, or a fixed
    /// reason, never a path, a device or a key.
    pub notes: Vec<String>,
}

/// Asks the disk whether the temporary key of the installer still opens a
/// volume, over the table of the encrypted devices that `owner` must own. Nothing
/// is kept and nothing is changed. A table that cannot be read is `Unknown`; a
/// missing table or one that keeps no entry is `Closed`.
///
/// A volume's temporary key is the file named after its mapping in the key
/// directory. The volume is probed only while that file exists. The key is never
/// read: `cryptsetup open --test-passphrase` gets the file's path and nothing
/// else. See [`Probe`] for the answers; the probe stops at the first volume the
/// key opens, and at the first failure of a program that may still hold its
/// device.
pub fn probe_temporary_key(env: &Env<'_>, owner: u32) -> Probed {
    match read_table(env, owner) {
        Table::Empty => Probed {
            probe: Probe::Closed,
            notes: Vec::new(),
        },
        Table::Unreadable => Probed {
            probe: Probe::Unknown,
            notes: vec![
                "the disk probe: the table of the encrypted devices cannot be used".to_owned(),
            ],
        },
        Table::Kept(entries) => probe_entries(env, &entries),
    }
}

/// Probes the volumes of `entries` in the order of the table. `Opens` as soon as
/// one volume opens; `Unknown` when a volume could not be told and none opens,
/// or at once when a program failed in a way that may leave its device held;
/// otherwise `Closed`.
fn probe_entries(env: &Env<'_>, entries: &[Entry]) -> Probed {
    let mut notes = Vec::new();
    let mut unknown = false;
    for entry in entries {
        match probe_volume(env, entries, entry) {
            Volume::Opens => {
                return Probed {
                    probe: Probe::Opens,
                    notes,
                };
            }
            Volume::Closed => {}
            Volume::Unknown(note) => {
                unknown = true;
                notes.push(note);
            }
            Volume::Stopped(note) => {
                notes.push(note);
                return Probed {
                    probe: Probe::Unknown,
                    notes,
                };
            }
        }
    }
    let probe = if unknown {
        Probe::Unknown
    } else {
        Probe::Closed
    };
    Probed { probe, notes }
}

/// How the probe of one volume ended.
enum Volume {
    /// The temporary key opens the volume.
    Opens,
    /// The volume has no temporary key, is not LUKS or is not opened by it.
    Closed,
    /// The probe could not tell for this volume; the note says why.
    Unknown(String),
    /// A program failed in a way that may leave its device held, or the
    /// volume could not be examined: nothing more is run; the note says why.
    Stopped(String),
}

/// Probes the volume of `entry`, among the kept `entries` of the table. The
/// volume is left alone when it has no temporary key: its file name is not a key
/// file name, or the table names that file as the key of an entry (it is then the
/// key that stays). Without the temporary key file no program runs. The file
/// must be a regular file; it is not followed when it is a link, and not read.
fn probe_volume(env: &Env<'_>, entries: &[Entry], entry: &Entry) -> Volume {
    let file = temporary_key_file(entry);
    if !is_key_file_name(&file) || names_a_key_file(entries, &file) {
        return Volume::Closed;
    }
    let key_file = env.paths.key_dir.join(&file);
    match fs::symlink_metadata(&key_file) {
        Ok(metadata) if metadata.file_type().is_file() => {}
        Ok(_) => return Volume::Unknown(probe_note("a temporary key is not a regular file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Volume::Closed,
        Err(_) => return Volume::Unknown(probe_note("a temporary key could not be examined")),
    }
    let Some(path) = key_file.to_str() else {
        return Volume::Unknown(probe_note("a temporary key has no path the engine can use"));
    };
    match is_luks(env, entry) {
        Ok(true) => {}
        Ok(false) => return Volume::Closed,
        Err(error) => return Volume::Stopped(probe_note(error)),
    }
    match test_key(env, &entry.device, Key::File(path)) {
        Ok(true) => Volume::Opens,
        Ok(false) => Volume::Closed,
        // The program ended with a code: nothing holds the device.
        Err(error @ DiskError::ProgramFailed { .. }) => Volume::Unknown(probe_note(error)),
        Err(error) => Volume::Stopped(probe_note(error)),
    }
}

/// The file name of the temporary key of the volume of `entry`: its mapping
/// name and the suffix of a key file.
fn temporary_key_file(entry: &Entry) -> String {
    format!("{}{KEY_SUFFIX}", entry.name)
}

/// The line for the journal that says `reason` about the probe.
fn probe_note(reason: impl Display) -> String {
    format!("the disk probe: {reason}")
}

/// Replaces the temporary key of the installer by `new` on every LUKS volume of
/// the table of the encrypted devices. `old` is the passphrase that opens the
/// volumes now; the client gives it only when the temporary key does not open
/// them, as after a keyboard change or a first attempt that failed halfway.
///
/// The state lock is held for the whole call and the state is read under it.
/// The phase must allow `apply`; that is checked before any program runs. The
/// step `passphrase` is recorded once, at the end, when every old key is gone
/// from every volume (or at once when there is no volume to manage).
///
/// The key directory is checked first: once the volumes are known, it is opened
/// and trusted before any key is tested, added or removed. A directory the
/// engine refuses (a link, one owned by another user, one the group or others
/// may write to) fails the call before step 1 touches anything, with every old
/// key still in place. It is not checked again: the temporary key files are
/// listed and deleted through the descriptor it was opened as. A directory that
/// is not there holds no temporary key.
///
/// Every volume is examined before anything changes: a volume that is not
/// LUKS2, that has no free keyslot for `new`, or whose key file does not open it
/// refuses the whole call, and so does a volume opened by a passphrase that no
/// old key opens. The old key of a volume is `old` when the client gave it, and
/// otherwise its temporary key: the file `<mapping>.key` of the key directory,
/// when it is a regular file and opens the volume. A key file that an entry of
/// the table names as its key is never a temporary key.
///
/// Then, in this order, each step skipped when its effect is already there:
///
/// 1. `new` is added to every volume that opens by a passphrase and does not
///    open with it yet, the old key opening the volume. A failure removes what
///    this call added.
/// 2. `new` is proven on every such volume, and the key file on every volume
///    that opens by one. The state records `PhraseProved`.
/// 3. The `dracut` configuration that puts the temporary keys in the images is
///    removed.
/// 4. Every initramfs image is rebuilt when it does not carry the keyboard
///    settings of the console file or lists a temporary key.
/// 5. Every image is listed again, the ones the engine does not manage too, and
///    none may list a temporary key. The state records `ImagesClean`.
/// 6. The old keys are removed from every volume, the passphrase first and the
///    temporary key after it. With no old passphrase given, a volume that opens
///    by a passphrase and whose temporary key opens it first loses, before its
///    temporary key, every keyslot that neither the temporary key nor `new`
///    opens: the installer leaves the temporary key alone on each volume, so
///    such a keyslot holds a passphrase of an earlier call that was cut before
///    its removals (see [`remove_leftovers`]). It never happens before steps 2
///    and 5 passed.
/// 7. Each removal is followed by a test of the removed key, which must open
///    nothing, and by a proof of the key that stays; each wiped keyslot by a
///    dump that must no longer list it, and the wipes of a volume by one proof
///    of `new`. The state records `KeyRemoved`.
/// 8. The temporary key files are deleted and the step is recorded.
///
/// Each step says that it begins, on the journal, before it acts (see
/// [`Stage`]): steps 6 and 7 once for each key removed.
///
/// A program that ran out of time may still hold its device: nothing more is run
/// after it, and the next call finishes the job from what it finds.
pub fn change_passphrase(
    env: &Env<'_>,
    store: &Store,
    old: Option<&Secret>,
    new: &Secret,
) -> Result<(), DiskError> {
    let lock = store.lock()?;
    let state = store.read()?.unwrap_or_else(State::fresh);
    let next = state.apply_step(Step::Passphrase)?;
    let new = SecretBytes::from(new);
    let old = old.map(SecretBytes::from);
    if old.as_ref().is_some_and(|old| old.expose() == new.expose()) {
        return Err(DiskError::Unchanged);
    }
    let owner = store.owner();
    let table = managed_devices(env, owner)?;
    if table.volumes.is_empty() {
        store.write(&lock, &next)?;
        return Ok(());
    }
    // The key directory is opened and checked once, here, before any program
    // changes anything: a directory the engine refuses must fail the call while
    // every old key is still on the volumes, not after they are gone. The key
    // files are listed and deleted through this one descriptor.
    let key_dir = TrustedDir::open(&env.paths.key_dir, owner)?;
    let temporary = temporary_key_files(env, key_dir.as_ref(), &table.kept)?;
    let mut targets = Vec::with_capacity(table.volumes.len());
    for entry in &table.volumes {
        let file = temporary.iter().find(|file| file.mapping == entry.name);
        targets.push(examine(env, entry, file, old.as_ref(), &new)?);
    }
    check(&targets, old.as_ref())?;
    // The images are rebuilt after the new passphrase is added: the programs
    // that do it are looked for now, while nothing has changed.
    if images_needed(&targets, &temporary) {
        initramfs::require_tools(env)?;
    }
    announce(env, Stage::AddPassphrase);
    let added = add_new(env, &targets, old.as_ref(), &new)?;
    announce(env, Stage::ProvePassphrase);
    prove_all(env, &targets, &added, &new)?;
    keep_progress(store, &lock, &state, DiskProgress::PhraseProved)?;
    announce(env, Stage::RemoveBootKeyConfig);
    remove_key_conf(env, owner)?;
    clean_images(env, owner, &targets, &temporary)?;
    keep_progress(store, &lock, &state, DiskProgress::ImagesClean)?;
    remove_old_keys(env, &targets, old.as_ref(), &new)?;
    keep_progress(store, &lock, &state, DiskProgress::KeyRemoved)?;
    announce(env, Stage::DeleteKeyFiles);
    // The files of the volumes this call handled. A volume that `isLuks` did
    // not call LUKS has no keyslot to take a key out of and nothing to prove:
    // its file is not deleted here. The images were rebuilt without every
    // temporary key all the same, so the file serves nothing, and the sweep that
    // closes the first boot deletes it with the rest.
    let (handled, _left): (Vec<TemporaryFile>, Vec<TemporaryFile>) =
        temporary.into_iter().partition(|file| {
            table
                .volumes
                .iter()
                .any(|volume| volume.name == file.mapping)
        });
    delete_temporary_keys(key_dir.as_ref(), &handled)?;
    store.write(&lock, &next)?;
    Ok(())
}

/// Deletes the temporary key files that a call which was cut, or a volume that
/// the call did not manage, left behind: the closing of the first boot runs it
/// as its last cleanup. It is best effort, and never an error: every
/// failure is a line for the journal, a fixed reason that names no path, no
/// mapping and no device. Only regular files named after a mapping of the table
/// are deleted, and never a key file that an entry of the table names as its
/// key. A missing table, or one that keeps no entry, leaves nothing to delete.
/// A key directory the engine cannot trust is one note, and nothing is deleted.
/// `owner` is the uid the table and the key directory must belong to.
pub fn remove_temporary_keys(env: &Env<'_>, owner: u32) -> Vec<String> {
    let entries = match read_table(env, owner) {
        Table::Empty => return Vec::new(),
        Table::Unreadable => {
            return vec![sweep_note(
                "the table of the encrypted devices cannot be used",
            )]
        }
        Table::Kept(entries) => entries,
    };
    let swept = TrustedDir::open(&env.paths.key_dir, owner).and_then(|key_dir| {
        let files = temporary_key_files(env, key_dir.as_ref(), &entries)?;
        delete_temporary_keys(key_dir.as_ref(), &files)
    });
    match swept {
        Ok(()) => Vec::new(),
        Err(_) => vec![sweep_note("a file could not be removed")],
    }
}

/// The line for the journal that says `reason` about the sweep.
fn sweep_note(reason: &str) -> String {
    format!("the temporary keys could not be removed: {reason}")
}

/// The steps of `change_passphrase`, as the journal says them. Each line is
/// written when its step begins and before its effect, so that whoever watches
/// the journal (the VM tests that cut the power) can cut with step N under way.
/// The texts are fixed and a harness looks for them to the letter: they carry no
/// value of the request or of the machine, no path, no name, no key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Step 1: the new passphrase is added.
    AddPassphrase,
    /// Step 2: the new passphrase is proven.
    ProvePassphrase,
    /// Step 3: the `dracut` configuration that holds the keys is removed.
    RemoveBootKeyConfig,
    /// Step 4: the images are rebuilt when they need it.
    RebuildImages,
    /// Step 5: every image is listed again.
    CheckImages,
    /// Step 6: a key is removed from a volume.
    RemoveOldKeys,
    /// Step 7: the removed key is tested and the key that stays is proven.
    CheckRemoval,
    /// Step 8: the temporary key files are deleted.
    DeleteKeyFiles,
}

impl Stage {
    /// The line of the journal that says the step begins.
    const fn line(self) -> &'static str {
        match self {
            Stage::AddPassphrase => "disk step 1/8 add-passphrase started",
            Stage::ProvePassphrase => "disk step 2/8 prove-passphrase started",
            Stage::RemoveBootKeyConfig => "disk step 3/8 remove-boot-key-config started",
            Stage::RebuildImages => "disk step 4/8 rebuild-images started",
            Stage::CheckImages => "disk step 5/8 check-images started",
            Stage::RemoveOldKeys => "disk step 6/8 remove-old-keys started",
            Stage::CheckRemoval => "disk step 7/8 check-removal started",
            Stage::DeleteKeyFiles => "disk step 8/8 delete-key-files started",
        }
    }
}

/// Says on the journal that `stage` begins.
fn announce(env: &Env<'_>, stage: Stage) {
    (env.note)(stage.line());
}

/// Records `progress` in the stored state, under the lock of the call. `state`
/// is the state the call read, so only the progress differs from it.
fn keep_progress(
    store: &Store,
    lock: &Lock,
    state: &State,
    progress: DiskProgress,
) -> Result<(), DiskError> {
    store.write(lock, &state.with_disk_progress(progress)?)?;
    Ok(())
}

/// Removes the `dracut` configuration that puts the temporary keys in the
/// images. A configuration or a directory that is not there is nothing to
/// remove. A directory the engine cannot trust, or anything in the
/// configuration's place that cannot be unlinked, is an error.
fn remove_key_conf(env: &Env<'_>, owner: u32) -> Result<(), FileError> {
    let conf = &env.paths.dracut_key_conf;
    let (Some(dir), Some(name)) = (conf.parent(), conf.file_name()) else {
        return Ok(());
    };
    match TrustedDir::open(dir, owner)? {
        Some(dir) => dir.remove(name),
        None => Ok(()),
    }
}

/// Makes every image carry the keyboard settings of the console file and list
/// no temporary key file. The images are looked at only when a volume opens by
/// a passphrase, which is typed at boot on the keyboard of the image, or when a
/// temporary key file is left: with neither, no program of the initramfs tools
/// runs.
fn clean_images(
    env: &Env<'_>,
    owner: u32,
    targets: &[Target],
    temporary: &[TemporaryFile],
) -> Result<(), DiskError> {
    announce(env, Stage::RebuildImages);
    if !images_needed(targets, temporary) {
        announce(env, Stage::CheckImages);
        return Ok(());
    }
    let names: Vec<String> = temporary.iter().map(|file| file.name.clone()).collect();
    initramfs::ensure_images_noting(env, owner, &names, &|| announce(env, Stage::CheckImages))?;
    Ok(())
}

/// Whether the images must be looked at: a volume opens by a passphrase, which
/// is typed at boot on the keyboard of the image, or a temporary key file is
/// left.
fn images_needed(targets: &[Target], temporary: &[TemporaryFile]) -> bool {
    !temporary.is_empty()
        || targets
            .iter()
            .any(|target| matches!(target.opens, Opens::Passphrase))
}

/// How a managed device is opened.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Opens {
    /// By a typed passphrase.
    Passphrase,
    /// By the key file at this validated absolute path.
    KeyFile(String),
}

/// One entry of the table that the engine keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    /// The name of the mapping, the first field of the line: it names the
    /// temporary key file of the volume.
    name: String,
    /// The path the engine passes to `cryptsetup`, built from the validated
    /// device name of the entry.
    device: String,
    /// How the device is opened.
    opens: Opens,
}

/// What the key field of an entry says.
#[derive(Debug, Clone, PartialEq, Eq)]
enum KeyKind {
    /// A typed passphrase.
    Passphrase,
    /// Random bytes: the entry is a random swap and not a LUKS device.
    Random,
    /// A key file, by its validated absolute path.
    File(String),
}

/// The entries of the table that the engine keeps, in the order of the file:
/// the ones that are not skipped (a random swap, a mapping that is not LUKS by
/// its options). Comments and blank lines are ignored. A `#` starts a comment
/// only at the start of a line.
///
/// A line with fewer than two or more than four fields, a name that breaks its
/// rule, a device or a key outside the grammar of the engine, two entries that
/// name the same device, or more than [`MAX_DEVICES`] kept entries make the
/// whole table unsupported: the engine never guesses. A skipped entry's device
/// is not looked at: the engine never touches it.
fn parse_crypttab(text: &str) -> Result<Vec<Entry>, Unsupported> {
    let mut kept: Vec<Entry> = Vec::new();
    for line in text.split('\n') {
        let fields: Vec<&str> = line
            .split(BLANKS)
            .filter(|field| !field.is_empty())
            .take(MAX_FIELDS + 1)
            .collect();
        let Some(first) = fields.first() else {
            continue;
        };
        if first.starts_with('#') {
            continue;
        }
        if let Some(entry) = parse_entry(&fields)? {
            if kept.iter().any(|other| other.device == entry.device) {
                return Err(Unsupported::Duplicate);
            }
            kept.push(entry);
            if kept.len() > MAX_DEVICES {
                return Err(Unsupported::TooManyDevices);
            }
        }
    }
    Ok(kept)
}

/// The entry of one line's `fields`, or `None` when the entry is skipped.
fn parse_entry(fields: &[&str]) -> Result<Option<Entry>, Unsupported> {
    let [name, device, rest @ ..] = fields else {
        return Err(Unsupported::Crypttab);
    };
    if rest.len() > MAX_FIELDS - MIN_FIELDS || !is_name(name) {
        return Err(Unsupported::Crypttab);
    }
    let key = rest.first().copied().unwrap_or(NO_KEY_WORD);
    let options = rest.get(1).copied().unwrap_or("");
    if is_not_luks_by_options(options) {
        return Ok(None);
    }
    if has_detached_header(options) {
        return Err(Unsupported::Device);
    }
    let opens = match classify_key(key)? {
        KeyKind::Random => return Ok(None),
        KeyKind::Passphrase => Opens::Passphrase,
        KeyKind::File(path) => Opens::KeyFile(path),
    };
    Ok(Some(Entry {
        name: (*name).to_owned(),
        device: resolve_device(device)?,
        opens,
    }))
}

/// Whether the option words say the mapping is not a LUKS one.
fn is_not_luks_by_options(options: &str) -> bool {
    options.split(',').any(|word| {
        NOT_LUKS_OPTIONS.contains(&word)
            || NOT_LUKS_OPTION_PREFIXES
                .iter()
                .any(|prefix| word.starts_with(*prefix))
    })
}

/// Whether the option words name a detached LUKS header.
fn has_detached_header(options: &str) -> bool {
    options
        .split(',')
        .any(|word| word.starts_with(DETACHED_HEADER_OPTION_PREFIX))
}

/// What the key field `key` says: a typed passphrase (`-`, `none`), random
/// bytes, or a file in the directory of the key files.
fn classify_key(key: &str) -> Result<KeyKind, Unsupported> {
    if TYPED_KEY_WORDS.contains(&key) {
        return Ok(KeyKind::Passphrase);
    }
    if RANDOM_KEY_SOURCES.contains(&key) {
        return Ok(KeyKind::Random);
    }
    match key.strip_prefix(KEY_FILE_DIR) {
        Some(file) if is_key_file_name(file) => Ok(KeyKind::File(key.to_owned())),
        _ => Err(Unsupported::KeyFile),
    }
}

/// The path the engine passes to `cryptsetup` for the device `spec` of the
/// table: a device named by UUID or partition UUID is named by the canonical
/// path under `/dev/disk/`, with the UUID in lower case; the other accepted
/// forms are their own path.
fn resolve_device(spec: &str) -> Result<String, Unsupported> {
    if let Some(uuid) = strip_any_prefix(spec, &UUID_PREFIXES) {
        return named_by(BY_UUID_DIR, uuid);
    }
    if let Some(uuid) = strip_any_prefix(spec, &PARTUUID_PREFIXES) {
        return named_by(BY_PARTUUID_DIR, uuid);
    }
    if let Some(id) = spec.strip_prefix(BY_ID_DIR) {
        return if is_word(id, ID_MAX, ID_EXTRA) && !id.starts_with('.') {
            Ok(spec.to_owned())
        } else {
            Err(Unsupported::Device)
        };
    }
    match spec.strip_prefix(DEV_DIR) {
        Some(node) if is_word(node, NODE_MAX, NODE_EXTRA) => Ok(spec.to_owned()),
        _ => Err(Unsupported::Device),
    }
}

/// The rest of `text` after the first of `prefixes` it starts with.
fn strip_any_prefix<'a>(text: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    prefixes
        .iter()
        .find_map(|prefix| text.strip_prefix(*prefix))
}

/// The path of the UUID `uuid` in `directory`, when it is a canonical UUID.
fn named_by(directory: &str, uuid: &str) -> Result<String, Unsupported> {
    if uuid.len() != UUID_LEN {
        return Err(Unsupported::Device);
    }
    let well_formed = uuid.bytes().enumerate().all(|(at, byte)| {
        if UUID_DASHES.contains(&at) {
            byte == b'-'
        } else {
            byte.is_ascii_hexdigit()
        }
    });
    if well_formed {
        Ok(format!("{directory}{}", uuid.to_ascii_lowercase()))
    } else {
        Err(Unsupported::Device)
    }
}

/// Whether `name` is a valid file name in the directory of the key files.
fn is_key_file_name(name: &str) -> bool {
    is_word(name, KEY_FILE_MAX, KEY_FILE_EXTRA) && !name.starts_with('.')
}

/// Whether an entry of `entries` names `file`, a file of the directory of the
/// key files, as its key: such a file is a key that stays, never a temporary
/// one.
fn names_a_key_file(entries: &[Entry], file: &str) -> bool {
    entries.iter().any(|entry| {
        matches!(&entry.opens, Opens::KeyFile(path) if path.strip_prefix(KEY_FILE_DIR) == Some(file))
    })
}

/// Whether `name` is a valid name of a mapping.
fn is_name(name: &str) -> bool {
    is_word(name, NAME_MAX, NAME_EXTRA)
}

/// Whether `text` is one to `max` bytes of letters, digits and the bytes of
/// `extra`.
fn is_word(text: &str, max: usize, extra: &[u8]) -> bool {
    (1..=max).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || extra.contains(&byte))
}

/// A key that opens a device, as it is named to `cryptsetup`: the engine never
/// reads the bytes of a key file, only passes its path.
#[derive(Clone, Copy)]
enum Key<'a> {
    /// A passphrase, which goes on the standard input.
    Phrase(&'a SecretBytes),
    /// The key file at this path.
    File(&'a str),
}

impl Key<'_> {
    /// `call` with the argument that names this key, and the passphrase on its
    /// standard input when the key is one.
    fn apply(self, call: Call) -> Call {
        match self {
            Key::Phrase(passphrase) => call.arg("--key-file=-").stdin(passphrase.clone()),
            Key::File(path) => call.arg(format!("--key-file={path}")),
        }
    }
}

/// The temporary key of one device: its file and whether it opens the device.
struct Temporary {
    /// The path of the key file.
    path: String,
    /// Whether the key opens the device.
    opens: bool,
}

/// What the engine learned about one managed device.
struct Target {
    /// The path passed to `cryptsetup`.
    device: String,
    /// How the device is opened.
    opens: Opens,
    /// The numbers of the keyslots the device uses, in increasing order, as
    /// the device was examined.
    slots: Vec<usize>,
    /// Whether the passphrase the client gave opens the device. It is asked of
    /// a device that opens by a passphrase, and only when the client gave one.
    opens_old: bool,
    /// Whether the new passphrase opens the device. It is asked of a device
    /// that opens by a passphrase.
    opens_new: bool,
    /// The temporary key file of the device, when it has one.
    temporary: Option<Temporary>,
}

impl Target {
    /// The temporary key, when the device has one and it opens the device.
    fn temporary_key(&self) -> Option<Key<'_>> {
        self.temporary
            .as_ref()
            .filter(|temporary| temporary.opens)
            .map(|temporary| Key::File(&temporary.path))
    }

    /// The key that opens the device and adds the new passphrase to it, when
    /// there is one: the passphrase the client gave when it opens the device,
    /// and with none given the temporary key when it does.
    fn authority<'a>(&'a self, old: Option<&'a SecretBytes>) -> Option<Key<'a>> {
        match old {
            Some(passphrase) => self.opens_old.then_some(Key::Phrase(passphrase)),
            None => self.temporary_key(),
        }
    }
}

/// Whether the new passphrase has to be added to `target`: it opens by a
/// passphrase and the new one does not open it yet. A device that opens by a
/// key file keeps its key file and never gets the passphrase.
fn needs_add(target: &Target) -> bool {
    matches!(target.opens, Opens::Passphrase) && !target.opens_new
}

/// The entries of the table that the engine keeps and, among them, the volumes
/// it manages.
struct Managed {
    /// Every kept entry, in the order of the file.
    kept: Vec<Entry>,
    /// The kept entries that `cryptsetup isLuks` says are LUKS devices.
    volumes: Vec<Entry>,
}

/// The volumes to manage: the kept entries of the table that `cryptsetup
/// isLuks` says are LUKS devices, in the order of the file. A missing table
/// means none. `owner` is the uid the table must belong to.
fn managed_devices(env: &Env<'_>, owner: u32) -> Result<Managed, DiskError> {
    let Some(text) = rootfs::read_root_text(&env.paths.crypttab, owner, CRYPTTAB_MAX_BYTES)? else {
        return Ok(Managed {
            kept: Vec::new(),
            volumes: Vec::new(),
        });
    };
    let kept = parse_crypttab(&text).map_err(DiskError::Unsupported)?;
    let mut volumes = Vec::with_capacity(kept.len());
    for entry in &kept {
        match is_luks(env, entry) {
            Ok(true) => volumes.push(entry.clone()),
            Ok(false) => {}
            // A device that cannot be examined cannot be proven.
            Err(DiskError::ProgramFailed { .. }) => {
                return Err(DiskError::Unsupported(Unsupported::Examination));
            }
            Err(other) => return Err(other),
        }
    }
    Ok(Managed { kept, volumes })
}

/// A temporary key file of the key directory.
struct TemporaryFile {
    /// The name of the mapping the file is named after.
    mapping: String,
    /// The name of the file in the key directory.
    name: String,
    /// The path the engine passes to `cryptsetup`.
    path: String,
}

/// The temporary key files that exist: for each entry of `kept`, the file named
/// after its mapping in `key_dir`, the key directory as it was opened, when its
/// name is a key file name, no entry of the table names it as its key and it is
/// a regular file. The directory's descriptor says what the file is, and no
/// link is followed. A link, a directory or any other file is not a key: it is
/// left alone, and so is its volume. A directory that is not there (`None`)
/// holds no key. A file that cannot be examined is an error.
fn temporary_key_files(
    env: &Env<'_>,
    key_dir: Option<&TrustedDir>,
    kept: &[Entry],
) -> Result<Vec<TemporaryFile>, FileError> {
    let Some(key_dir) = key_dir else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    for entry in kept {
        let name = temporary_key_file(entry);
        if !is_key_file_name(&name) || names_a_key_file(kept, &name) {
            continue;
        }
        if !key_dir.is_regular_file(OsStr::new(&name))? {
            continue;
        }
        let path = env.paths.key_dir.join(&name);
        let Some(path) = path.to_str() else {
            continue;
        };
        found.push(TemporaryFile {
            mapping: entry.name.clone(),
            name,
            path: path.to_owned(),
        });
    }
    Ok(found)
}

/// Deletes the temporary key files `files` from `key_dir`, the key directory as
/// the caller opened and checked it: this judges nothing about the directory.
/// They are regular files, found by [`temporary_key_files`]; one that is gone is
/// not an error. A directory that is not there (`None`) has nothing to remove.
/// The files are gone from the disk, and not only from the kernel's view, when
/// this returns. The directory is flushed when `files` is empty too: an earlier
/// call that was cut may have removed them without the removal reaching the
/// disk.
fn delete_temporary_keys(
    key_dir: Option<&TrustedDir>,
    files: &[TemporaryFile],
) -> Result<(), FileError> {
    match key_dir {
        Some(key_dir) => delete_from(key_dir, files),
        None => Ok(()),
    }
}

/// What [`delete_from`] does to the key directory, one call for each move, so
/// that a test sees the order of the moves (the same seam as `BootDisk` in
/// `initramfs`).
trait KeyFolder {
    /// Removes the file `name`; a file that is not there is not an error.
    fn remove(&self, name: &OsStr) -> Result<(), FileError>;
    /// Flushes the directory to the disk.
    fn flush(&self) -> Result<(), FileError>;
}

impl KeyFolder for TrustedDir {
    fn remove(&self, name: &OsStr) -> Result<(), FileError> {
        TrustedDir::remove(self, name)
    }

    fn flush(&self) -> Result<(), FileError> {
        TrustedDir::flush(self)
    }
}

/// Removes `files` from `folder`, then flushes it once, whatever the number of
/// files. The flush comes last and is not optional: the state that records the
/// passphrase as applied is written right after, and flushing that file does
/// not flush the removal of another directory's file. Without it a power cut
/// can leave the state saying the keys are gone and a key file on the disk.
/// A removal that fails does not stop the others, and the flush still runs, so
/// that the files that could go are gone from the disk; the error is then the
/// first failed removal.
fn delete_from(folder: &dyn KeyFolder, files: &[TemporaryFile]) -> Result<(), FileError> {
    let mut first_failure = None;
    for file in files {
        if let Err(error) = folder.remove(OsStr::new(&file.name)) {
            first_failure.get_or_insert(error);
        }
    }
    let flushed = folder.flush();
    match first_failure {
        Some(error) => Err(error),
        None => flushed,
    }
}

/// Whether `cryptsetup isLuks` says the device of `entry` is a LUKS one. Any exit code
/// other than 0 and 1 is a failure of the call.
fn is_luks(env: &Env<'_>, entry: &Entry) -> Result<bool, DiskError> {
    let call = Call::new(Program::Cryptsetup)
        .arg("isLuks")
        .arg(entry.device.as_str())
        .timeout(ISLUKS_TIMEOUT);
    match env.runner.run(&call)?.code {
        EXIT_OK => Ok(true),
        ISLUKS_NOT_LUKS => Ok(false),
        code => Err(DiskError::ProgramFailed {
            program: call.program(),
            code,
        }),
    }
}

/// What the volume of `entry` is: its keyslots, whether each passphrase opens
/// it, whether its temporary key `file` does and, for a volume that opens by a
/// key file, whether that key file does. Nothing is changed.
fn examine(
    env: &Env<'_>,
    entry: &Entry,
    file: Option<&TemporaryFile>,
    old: Option<&SecretBytes>,
    new: &SecretBytes,
) -> Result<Target, DiskError> {
    let slots = keyslots(env, &entry.device)?;
    let mut opens_new = false;
    let mut opens_old = false;
    if matches!(entry.opens, Opens::Passphrase) {
        opens_new = test_key(env, &entry.device, Key::Phrase(new))?;
        if let Some(old) = old {
            opens_old = test_key(env, &entry.device, Key::Phrase(old))?;
        }
    }
    let temporary = match file {
        Some(file) => Some(Temporary {
            opens: test_key(env, &entry.device, Key::File(&file.path))?,
            path: file.path.clone(),
        }),
        None => None,
    };
    if let Opens::KeyFile(path) = &entry.opens {
        if !test_key(env, &entry.device, Key::File(path))? {
            return Err(DiskError::Unsupported(Unsupported::KeyFileDoesNotOpen));
        }
    }
    Ok(Target {
        device: entry.device.clone(),
        opens: entry.opens.clone(),
        slots,
        opens_old,
        opens_new,
        temporary,
    })
}

/// The part of the LUKS2 metadata the engine reads.
#[derive(Deserialize)]
struct Metadata {
    /// The keyslots by number; only their numbers matter.
    keyslots: BTreeMap<String, IgnoredAny>,
}

/// The numbers of the keyslots the LUKS2 device `device` uses, in increasing
/// order. A device whose metadata cannot be dumped as JSON (a LUKS1 device) or
/// is not the expected shape is unsupported, and so is a keyslot whose name is
/// not a plain decimal number below [`LUKS2_MAX_KEYSLOTS`] or names a number
/// another one names too. The output is bounded by the runner's own limit.
fn keyslots(env: &Env<'_>, device: &str) -> Result<Vec<usize>, DiskError> {
    let call = Call::new(Program::Cryptsetup)
        .arg("luksDump")
        .arg("--dump-json-metadata")
        .arg(device)
        .timeout(DUMP_TIMEOUT);
    let output = env.runner.run(&call)?;
    if output.code != EXIT_OK {
        return Err(DiskError::Unsupported(Unsupported::Metadata));
    }
    let metadata: Metadata = serde_json::from_slice(&output.stdout)
        .map_err(|_| DiskError::Unsupported(Unsupported::Metadata))?;
    let mut numbers = BTreeSet::new();
    for name in metadata.keyslots.keys() {
        let number = slot_number(name).ok_or(DiskError::Unsupported(Unsupported::Metadata))?;
        if !numbers.insert(number) {
            return Err(DiskError::Unsupported(Unsupported::Metadata));
        }
    }
    Ok(numbers.into_iter().collect())
}

/// The keyslot number `name` says: plain decimal digits, no sign, and a number
/// below [`LUKS2_MAX_KEYSLOTS`].
fn slot_number(name: &str) -> Option<usize> {
    if name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    name.parse()
        .ok()
        .filter(|number| *number < LUKS2_MAX_KEYSLOTS)
}

/// The checks that must pass on every device before anything changes. A device
/// that opens by a passphrase must be opened by the new one or by an old key
/// (see [`Target::authority`]); a device that needs the new passphrase must have
/// a free keyslot. (A device that opens by a key file has its key in hand: the
/// key file, checked when it was examined.)
fn check(targets: &[Target], old: Option<&SecretBytes>) -> Result<(), DiskError> {
    let by_passphrase = |target: &&Target| matches!(target.opens, Opens::Passphrase);
    if targets
        .iter()
        .filter(by_passphrase)
        .any(|target| !target.opens_new && target.authority(old).is_none())
    {
        return Err(DiskError::WrongPassphrase);
    }
    if targets
        .iter()
        .any(|target| needs_add(target) && target.slots.len() >= LUKS2_MAX_KEYSLOTS)
    {
        return Err(DiskError::NoKeyslot);
    }
    Ok(())
}

/// Adds the new passphrase to every device that needs it, the old key opening
/// the device. The devices it was added to are returned. A failure removes what
/// was added.
fn add_new<'t>(
    env: &Env<'_>,
    targets: &'t [Target],
    old: Option<&SecretBytes>,
    new: &SecretBytes,
) -> Result<Vec<&'t Target>, DiskError> {
    let mut added: Vec<&Target> = Vec::new();
    for target in targets.iter().filter(|target| needs_add(target)) {
        // `check` found an old key for every device that needs the passphrase.
        let Some(authority) = target.authority(old) else {
            return Err(abandon(env, &added, new, DiskError::WrongPassphrase));
        };
        let call = authority
            .apply(
                Call::new(Program::Cryptsetup)
                    .arg("luksAddKey")
                    .arg("--batch-mode"),
            )
            .arg_secret_file("--new-keyfile=", new.clone())
            .arg(target.device.as_str())
            .timeout(ADD_TIMEOUT);
        match run_checked(env, &call) {
            Ok(()) => added.push(target),
            Err(failure) => return Err(abandon(env, &added, new, failure)),
        }
    }
    Ok(added)
}

/// Proves the surviving key on every device. A failure removes what this call
/// added.
fn prove_all(
    env: &Env<'_>,
    targets: &[Target],
    added: &[&Target],
    new: &SecretBytes,
) -> Result<(), DiskError> {
    for target in targets {
        if let Err(failure) = prove(env, target, new) {
            return Err(abandon(env, added, new, failure));
        }
    }
    Ok(())
}

/// Removes the old keys from every device, one device after the other: the
/// passphrase the client gave first; with none given, the leftover keyslots
/// of a device whose temporary key is the authority (see
/// [`remove_leftovers`]); then the temporary key. The caller proved the key
/// that stays on every device, and that the images list no temporary key,
/// before the first removal.
fn remove_old_keys(
    env: &Env<'_>,
    targets: &[Target],
    old: Option<&SecretBytes>,
    new: &SecretBytes,
) -> Result<(), DiskError> {
    for target in targets {
        if let Some(old) = old.filter(|_| target.opens_old) {
            remove_key(env, target, Key::Phrase(old), new, MAX_REMOVALS)?;
        }
        if let Some(key) = target.temporary_key() {
            if old.is_none() && matches!(target.opens, Opens::Passphrase) {
                remove_leftovers(env, target, key, new)?;
            }
            remove_key(env, target, key, new, MAX_TEMPORARY_REMOVALS)?;
        }
    }
    Ok(())
}

/// Removes from `target` the keyslots that an earlier call left: the device
/// opens by a passphrase, the client gave no old one and `temporary`, the
/// temporary key, opens it. The installer formats every volume with the
/// temporary key alone, and it is still there, so a keyslot that neither it
/// nor `new` opens can only hold a passphrase an earlier call added and was
/// cut before it removed the temporary key: a passphrase the user typed then
/// and may not even remember. Such a keyslot is never looked for when the
/// client gives the old passphrase: there, a keyslot the old passphrase does
/// not open may be one the user added on purpose.
///
/// The keyslots are the ones `target` was examined with, which this call has
/// not removed: the new passphrase this call added is not among them. Nothing
/// is tested when there are no more of them than the temporary key and, when
/// it opened the device then, the new passphrase. Otherwise each keyslot, in
/// increasing order, is tested with the temporary key and, when `new` opened
/// the device at the examination, with `new`: one that neither opens is a
/// leftover. At most [`MAX_LEFTOVERS`] leftovers are found and at most that
/// many keyslots more than the ones expected are tested. Each leftover is
/// wiped by its number, `new` (proven before the first removal, and given on
/// a pipe) unlocking the device: `cryptsetup` refuses to wipe a keyslot when
/// that key does not open another one. Each wipe is followed by a dump of the
/// metadata, which must no longer list it, and the wipes by a proof of `new`.
/// A device that may still hold a leftover after them fails the call with the
/// temporary key in place, so that the next call goes on from it.
fn remove_leftovers(
    env: &Env<'_>,
    target: &Target,
    temporary: Key<'_>,
    new: &SecretBytes,
) -> Result<(), DiskError> {
    let expected = 1 + usize::from(target.opens_new);
    if target.slots.len() <= expected {
        return Ok(());
    }
    let mut leftovers = Vec::new();
    let mut tested = 0;
    for &slot in &target.slots {
        if leftovers.len() == MAX_LEFTOVERS || tested == expected + MAX_LEFTOVERS {
            break;
        }
        tested += 1;
        if test_slot(env, &target.device, slot, temporary)? {
            continue;
        }
        if target.opens_new && test_slot(env, &target.device, slot, Key::Phrase(new))? {
            continue;
        }
        leftovers.push(slot);
    }
    for &slot in &leftovers {
        kill_slot(env, target, slot, new)?;
    }
    if !leftovers.is_empty() {
        prove(env, target, new)?;
    }
    // The temporary key holds a keyslot, and so does `new` when it opened the
    // device at the examination. The keyslots not tested are all theirs when
    // there are no more of them than the ones of these keys not found yet.
    let kept = tested - leftovers.len();
    if target.slots.len() - tested > expected.saturating_sub(kept) {
        return Err(DiskError::StillOpens);
    }
    Ok(())
}

/// Wipes the keyslot `slot` of `target`, `new` unlocking the device, and checks
/// in the metadata that the keyslot is gone.
fn kill_slot(
    env: &Env<'_>,
    target: &Target,
    slot: usize,
    new: &SecretBytes,
) -> Result<(), DiskError> {
    announce(env, Stage::RemoveOldKeys);
    let call = Key::Phrase(new)
        .apply(
            Call::new(Program::Cryptsetup)
                .arg("luksKillSlot")
                .arg("--batch-mode"),
        )
        .arg(target.device.as_str())
        .arg(slot.to_string())
        .timeout(REMOVE_TIMEOUT);
    run_checked(env, &call)?;
    announce(env, Stage::CheckRemoval);
    if keyslots(env, &target.device)?.contains(&slot) {
        return Err(DiskError::StillOpens);
    }
    Ok(())
}

/// Removes `key` from `target` until it no longer opens the device, at most
/// `bound` times (a key may hold several keyslots), then proves the key that
/// remains (`new`, or the key file). The caller proved that key on the device
/// before the first removal and made sure it is not `key`.
fn remove_key(
    env: &Env<'_>,
    target: &Target,
    key: Key<'_>,
    new: &SecretBytes,
    bound: usize,
) -> Result<(), DiskError> {
    announce(env, Stage::RemoveOldKeys);
    for _ in 0..bound {
        run_checked(env, &remove_call(&target.device, key))?;
        announce(env, Stage::CheckRemoval);
        if !test_key(env, &target.device, key)? {
            return prove(env, target, new);
        }
    }
    // Every removal ended well and the key still opens the device: it holds more
    // keyslots than the engine removes in one call.
    Err(DiskError::StillOpens)
}

/// Proves that the key that remains on `target` opens it: the new passphrase,
/// or the key file of a device that opens by one.
fn prove(env: &Env<'_>, target: &Target, new: &SecretBytes) -> Result<(), DiskError> {
    let key = match &target.opens {
        Opens::Passphrase => Key::Phrase(new),
        Opens::KeyFile(path) => Key::File(path),
    };
    if test_key(env, &target.device, key)? {
        Ok(())
    } else {
        Err(DiskError::ProgramFailed {
            program: Program::Cryptsetup,
            code: TEST_DOES_NOT_OPEN,
        })
    }
}

/// What to do after `failure` once some keyslots were added: remove them, and
/// give back `failure`. A program that ran out of time may still hold its
/// device, so after any process error nothing more is run: the next call
/// finishes the job.
fn abandon(env: &Env<'_>, added: &[&Target], new: &SecretBytes, failure: DiskError) -> DiskError {
    if matches!(failure, DiskError::Process(_)) {
        return failure;
    }
    // The failure that started the undo is the error the caller needs; an
    // undo that fails leaves the new passphrase on a device, which the next
    // call finds and goes on from.
    let _undo_failures = remove_added(env, added, new);
    failure
}

/// Removes the new passphrase from the devices it was added to. Every device
/// is tried; the errors are collected.
fn remove_added(env: &Env<'_>, added: &[&Target], new: &SecretBytes) -> Vec<DiskError> {
    added
        .iter()
        .filter_map(|target| run_checked(env, &remove_call(&target.device, Key::Phrase(new))).err())
        .collect()
}

/// The call that removes the keyslot `key` opens from `device`.
fn remove_call(device: &str, key: Key<'_>) -> Call {
    key.apply(
        Call::new(Program::Cryptsetup)
            .arg("luksRemoveKey")
            .arg("--batch-mode"),
    )
    .arg(device)
    .timeout(REMOVE_TIMEOUT)
}

/// Whether `key` opens the keyslot `slot` of `device`, tested without opening
/// it.
fn test_slot(env: &Env<'_>, device: &str, slot: usize, key: Key<'_>) -> Result<bool, DiskError> {
    let call = key
        .apply(
            Call::new(Program::Cryptsetup)
                .arg("open")
                .arg("--test-passphrase")
                .arg("--type")
                .arg("luks")
                .arg(format!("--key-slot={slot}")),
        )
        .arg(device)
        .timeout(TEST_TIMEOUT);
    opens(env, &call)
}

/// Whether `key` opens `device`, tested without opening it.
fn test_key(env: &Env<'_>, device: &str, key: Key<'_>) -> Result<bool, DiskError> {
    let call = key
        .apply(
            Call::new(Program::Cryptsetup)
                .arg("open")
                .arg("--test-passphrase")
                .arg("--type")
                .arg("luks"),
        )
        .arg(device)
        .timeout(TEST_TIMEOUT);
    opens(env, &call)
}

/// Runs a test of a key: exit 0 means it opens the device, exit 2 that it
/// does not, any other code is a failure of the call.
fn opens(env: &Env<'_>, call: &Call) -> Result<bool, DiskError> {
    match env.runner.run(call)?.code {
        EXIT_OK => Ok(true),
        TEST_DOES_NOT_OPEN => Ok(false),
        code => Err(DiskError::ProgramFailed {
            program: call.program(),
            code,
        }),
    }
}

/// Runs `call`, which must end with exit code 0. What the program printed is
/// dropped, and wiped, without being read.
fn run_checked(env: &Env<'_>, call: &Call) -> Result<(), DiskError> {
    let code = env.runner.run(call)?.code;
    if code != EXIT_OK {
        return Err(DiskError::ProgramFailed {
            program: call.program(),
            code,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeSet;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

    use super::*;
    use crate::collect::fixtures::{euid, set_mode, Tree};
    use crate::error::{Fault, InitramfsError, ProcessError, StoreError, TransitionError};
    use crate::initramfs::fixtures::{
        healthy_lsinitrd, image_listing, write_images, write_kernel, FIXTURE_KVER, WORST_CASE_KEYED,
    };
    use crate::process::fake::{exit, FakeRunner};
    use crate::process::{Output, SECRET_FILE_PLACEHOLDER};
    use crate::state::{DiskProgress, Op};
    use crate::validate::UserName;
    use zeroize::Zeroizing;

    // The model of the devices: what `cryptsetup` answers and changes.

    /// The content of the key file of a second volume.
    const KEY_FILE_CONTENT: &[u8] = b"the bytes of a key file";
    /// The path of the key file in the table.
    const KEY_FILE_PATH: &str = "/etc/cryptsetup-keys.d/cryptdata.key";
    /// The path of the permanent key file of the second volume in the table, the
    /// one that stays when the temporary keys go.
    const PERMANENT_KEY_PATH: &str = "/etc/cryptsetup-keys.d/hyprnux-data.key";
    /// The name of that file in the key directory.
    const PERMANENT_KEY_NAME: &str = "hyprnux-data.key";
    /// The passphrase the user chose.
    const NEW: &str = "correct horse battery";
    /// A passphrase an earlier owner of the machine chose.
    const PREVIOUS: &str = "an earlier passphrase";
    /// A passphrase of someone else, that the call must leave alone.
    const BYSTANDER: &str = "the passphrase of someone else";
    /// A passphrase the user typed in a call that was cut before its
    /// removals, before typing [`NEW`] in the next one.
    const FIRST: &str = "a phrase typed before the cut";
    /// Another passphrase typed in a call that was cut before its removals.
    const SECOND: &str = "another phrase typed before a cut";
    /// The number of the root device in the tests.
    const ROOT: u32 = 1;
    /// The number of the second volume in the tests.
    const DATA: u32 = 2;
    /// The suffix of the file `dracut` is asked to write beside an image.
    const NEW_IMAGE_SUFFIX: &str = ".hyprnux-new";
    /// What a rebuilt image holds in the tests when no temporary key was put
    /// in it.
    const REBUILT_IMAGE: &[u8] = b"a rebuilt image";
    /// What an image that lists no key file holds before it is rebuilt.
    const PLAIN_IMAGE: &[u8] = b"an image";
    /// How the content of an image that lists key files starts, followed by
    /// the names of the files separated by commas.
    const KEYED_IMAGE: &str = "an image with the keys:";
    /// The names of the two volumes the tests that need two give their temporary
    /// keys to.
    const TWO_VOLUMES: [&str; 2] = ["cryptroot", "cryptdata"];

    /// One LUKS device of the model.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Device {
        /// The keys that hold a keyslot: passphrases and temporary keys.
        keys: Vec<Vec<u8>>,
        /// The number of the keyslot of each key of `keys`, in the same order.
        numbers: Vec<usize>,
        /// The content of the key file that holds a keyslot, if any.
        keyfile: Option<Vec<u8>>,
        /// The number of the keyslot of the key file, when there is one.
        keyfile_slot: usize,
        /// Whether the device is LUKS2.
        luks2: bool,
        /// How many keyslots the device has.
        slots_max: usize,
        /// How many removals have no effect, so that the removed key still
        /// opens the device.
        stale_removals: usize,
        /// The keys that hold a keyslot and that the device answers "does not
        /// open" to.
        deaf: Vec<Vec<u8>>,
    }

    impl Device {
        fn new(keys: Vec<Vec<u8>>) -> Device {
            Device {
                numbers: (0..keys.len()).collect(),
                keyfile_slot: keys.len(),
                keys,
                keyfile: None,
                luks2: true,
                slots_max: LUKS2_MAX_KEYSLOTS,
                stale_removals: 0,
                deaf: Vec::new(),
            }
        }

        fn with_keys(keys: &[&[u8]]) -> Device {
            Device::new(keys.iter().map(|key| key.to_vec()).collect())
        }

        fn with_key_file(mut self) -> Device {
            self.keyfile = Some(KEY_FILE_CONTENT.to_vec());
            self
        }

        fn luks1(mut self) -> Device {
            self.luks2 = false;
            self
        }

        /// A device whose keyslots are all taken: `keys` first, then other
        /// passphrases up to `slots`.
        fn full_with(keys: &[&[u8]], slots: usize) -> Device {
            let mut all: Vec<Vec<u8>> = keys.iter().map(|key| key.to_vec()).collect();
            let mut other = 0;
            while all.len() < slots {
                all.push(format!("other passphrase {other}").into_bytes());
                other += 1;
            }
            Device::new(all)
        }

        fn slots_used(&self) -> usize {
            self.keys.len() + usize::from(self.keyfile.is_some())
        }

        /// The numbers of the keyslots in use, in increasing order.
        fn active(&self) -> Vec<usize> {
            let mut numbers = self.numbers.clone();
            if self.keyfile.is_some() {
                numbers.push(self.keyfile_slot);
            }
            numbers.sort_unstable();
            numbers
        }

        /// The lowest keyslot number not in use, as `cryptsetup` takes it.
        fn free_number(&self) -> usize {
            (0..)
                .find(|number| !self.active().contains(number))
                .unwrap()
        }

        /// Whether `key` opens the keyslot `number`; `None` when the keyslot
        /// is not in use. A key file opens the keyslot of the key file of the
        /// device too.
        fn slot_opens(&self, number: usize, key: &[u8], as_file: bool) -> Option<bool> {
            if self.keyfile.is_some() && number == self.keyfile_slot {
                return Some(as_file && self.keyfile.as_deref() == Some(key));
            }
            let at = self.numbers.iter().position(|held| *held == number)?;
            Some(
                self.keys[at].as_slice() == key
                    && !self.deaf.iter().any(|held| held.as_slice() == key),
            )
        }

        fn opens_with(&self, key: &[u8]) -> bool {
            self.keys.iter().any(|held| held.as_slice() == key)
                && !self.deaf.iter().any(|held| held.as_slice() == key)
        }

        /// Whether a key file with this content opens the device: one that
        /// holds a keyslot, or the key file of the device.
        fn opens_with_file(&self, content: &[u8]) -> bool {
            self.opens_with(content) || self.keyfile.as_deref() == Some(content)
        }

        /// Whether some key, or the key file, still opens the device.
        fn can_be_opened(&self) -> bool {
            !self.keys.is_empty() || self.keyfile.is_some()
        }
    }

    /// How the injected failure goes.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Breakdown {
        /// The program exits with code 1 and changed nothing.
        ExitOne,
        /// The program runs out of time and changed nothing.
        TimedOut,
        /// The program changed what it was asked to and then ran out of time.
        TimedOutAfterEffect,
    }

    impl Breakdown {
        const ALL: [Breakdown; 3] = [
            Breakdown::ExitOne,
            Breakdown::TimedOut,
            Breakdown::TimedOutAfterEffect,
        ];
    }

    /// A failure injected at the call `at` (counted from 1, every program).
    #[derive(Debug, Clone, Copy)]
    struct Injected {
        at: usize,
        how: Breakdown,
    }

    /// The machine: its devices, and what the tests watch.
    struct Machine {
        devices: BTreeMap<String, Device>,
        not_luks: BTreeSet<String>,
        /// The key files the table names, which are not in the scratch tree:
        /// their path and their content. Any other key file is read from the
        /// tree.
        files: BTreeMap<String, Vec<u8>>,
        /// The key the call leaves on every device: a removal of another key
        /// from a device it does not open (and no key file does) is unsafe.
        survivor: Vec<u8>,
        /// Whether a removal that would leave a device without any key was
        /// asked.
        refused_last_key: bool,
        /// Whether a key was removed from a device that the survivor did not
        /// open.
        unsafe_removal: bool,
        /// Whether a key just added is not opened by its device.
        deaf_after_add: bool,
        /// Every removal that took effect: the device and the key.
        removed: Vec<(String, Vec<u8>)>,
    }

    impl Machine {
        fn new(devices: Vec<(String, Device)>) -> Machine {
            let files = [KEY_FILE_PATH, PERMANENT_KEY_PATH]
                .map(|path| (path.to_owned(), KEY_FILE_CONTENT.to_vec()));
            Machine {
                devices: devices.into_iter().collect(),
                not_luks: BTreeSet::new(),
                files: files.into_iter().collect(),
                survivor: NEW.as_bytes().to_vec(),
                refused_last_key: false,
                unsafe_removal: false,
                deaf_after_add: false,
                removed: Vec::new(),
            }
        }

        /// What `cryptsetup` does for `call`. A call the engine is not meant
        /// to make fails the test.
        fn answer(&mut self, call: &Call) -> Result<Output, ProcessError> {
            assert_eq!(call.program(), Program::Cryptsetup);
            let args: Vec<&str> = call.args().iter().map(String::as_str).collect();
            let code = match args.as_slice() {
                ["isLuks", path] => {
                    assert!(call.stdin_secret().is_none());
                    self.is_luks(path)
                }
                ["luksDump", "--dump-json-metadata", path] => {
                    assert!(call.stdin_secret().is_none());
                    return self.dump(path);
                }
                ["open", "--test-passphrase", "--type", "luks", "--key-file=-", path] => {
                    let passphrase = call
                        .stdin_secret()
                        .expect("a test of a passphrase has it on standard input");
                    self.test_passphrase(path, passphrase.expose())
                }
                ["open", "--test-passphrase", "--type", "luks", key_file, path] => {
                    assert!(key_file.starts_with("--key-file=/"), "{key_file}");
                    assert!(call.stdin_secret().is_none());
                    self.test_key_file(key_file, path)
                }
                ["open", "--test-passphrase", "--type", "luks", slot, key, path] => {
                    let number = slot_argument(slot);
                    let as_file = *key != "--key-file=-";
                    let key = self.authority(call, key);
                    self.test_slot(path, number, &key, as_file)
                }
                ["luksAddKey", "--batch-mode", authority, new_key_file, path] => {
                    assert_eq!(
                        *new_key_file,
                        format!("--new-keyfile={SECRET_FILE_PLACEHOLDER}")
                    );
                    let old = self.authority(call, authority);
                    let files = call.secret_files();
                    assert_eq!(files.len(), 1);
                    let new = files
                        .first()
                        .expect("adding a key has the new passphrase in a descriptor")
                        .expose()
                        .to_vec();
                    self.add_key(path, &old, new)
                }
                ["luksRemoveKey", "--batch-mode", authority, path] => {
                    assert!(call.secret_files().is_empty());
                    let key = self.authority(call, authority);
                    self.remove_key(path, &key)
                }
                ["luksKillSlot", "--batch-mode", "--key-file=-", path, slot] => {
                    assert!(call.secret_files().is_empty());
                    let key = self.authority(call, "--key-file=-");
                    self.kill_slot(path, &key, slot.parse().unwrap())
                }
                other => panic!("an unexpected cryptsetup call: {other:?}"),
            };
            exit(code, "")
        }

        /// The key a call names as the one that opens the device: the
        /// passphrase on its standard input, or the content of the key file
        /// its argument names. A key file that is not there is no key.
        fn authority(&self, call: &Call, argument: &str) -> Vec<u8> {
            if argument == "--key-file=-" {
                return call
                    .stdin_secret()
                    .expect("a key given as `-` is on standard input")
                    .expose()
                    .to_vec();
            }
            assert!(call.stdin_secret().is_none());
            let path = argument
                .strip_prefix("--key-file=")
                .expect("a key is given as a key file");
            self.key_file_content(path).unwrap_or_default()
        }

        fn key_file_content(&self, path: &str) -> Option<Vec<u8>> {
            self.files
                .get(path)
                .cloned()
                .or_else(|| fs::read(path).ok())
        }

        fn is_luks(&self, path: &str) -> i32 {
            if self.devices.contains_key(path) {
                0
            } else if self.not_luks.contains(path) {
                1
            } else {
                4
            }
        }

        fn dump(&self, path: &str) -> Result<Output, ProcessError> {
            match self.devices.get(path) {
                Some(device) if device.luks2 => {
                    let slots: Vec<String> = device
                        .active()
                        .iter()
                        .map(|number| format!("\"{number}\":{{}}"))
                        .collect();
                    exit(
                        0,
                        &format!(
                            "{{\"keyslots\":{{{}}},\"tokens\":{{}},\"digests\":{{}}}}",
                            slots.join(",")
                        ),
                    )
                }
                Some(_) => exit(1, ""),
                None => exit(4, ""),
            }
        }

        fn test_passphrase(&self, path: &str, passphrase: &[u8]) -> i32 {
            match self.devices.get(path) {
                Some(device) if device.opens_with(passphrase) => 0,
                Some(_) => 2,
                None => 4,
            }
        }

        fn test_key_file(&self, argument: &str, path: &str) -> i32 {
            let file = argument.strip_prefix("--key-file=").unwrap();
            let content = self.key_file_content(file);
            match (self.devices.get(path), content) {
                (Some(device), Some(content)) if device.opens_with_file(&content) => 0,
                (Some(_), _) => 2,
                (None, _) => 4,
            }
        }

        /// `cryptsetup open --test-passphrase --key-slot`: 0 when `key` opens
        /// the keyslot `number`, 2 when it does not, and 4 for a keyslot not in
        /// use or a device that is not there.
        fn test_slot(&self, path: &str, number: usize, key: &[u8], as_file: bool) -> i32 {
            match self
                .devices
                .get(path)
                .and_then(|device| device.slot_opens(number, key, as_file))
            {
                Some(true) => 0,
                Some(false) => 2,
                None => 4,
            }
        }

        /// `cryptsetup luksKillSlot`: the key given must open a keyslot other
        /// than `number`, as `cryptsetup` checks when it is given one.
        fn kill_slot(&mut self, path: &str, key: &[u8], number: usize) -> i32 {
            let survivor = self.survivor.clone();
            let Some(device) = self.devices.get_mut(path) else {
                return 4;
            };
            let Some(at) = device.numbers.iter().position(|held| *held == number) else {
                return 1;
            };
            let unlocks_another = device
                .active()
                .into_iter()
                .filter(|other| *other != number)
                .any(|other| device.slot_opens(other, key, false) == Some(true));
            if !unlocks_another {
                if device.slots_used() == 1 {
                    self.refused_last_key = true;
                }
                return 2;
            }
            if device.stale_removals > 0 {
                device.stale_removals -= 1;
                return 0;
            }
            device.numbers.remove(at);
            let removed = device.keys.remove(at);
            let kept = device.opens_with(&survivor) || device.keyfile.is_some();
            if removed == survivor || !kept {
                self.unsafe_removal = true;
            }
            self.removed.push((path.to_owned(), removed));
            0
        }

        fn add_key(&mut self, path: &str, old: &[u8], new: Vec<u8>) -> i32 {
            let deaf_after_add = self.deaf_after_add;
            let Some(device) = self.devices.get_mut(path) else {
                return 4;
            };
            if device.slots_used() >= device.slots_max {
                return 1;
            }
            if !device.opens_with_file(old) {
                return 2;
            }
            if deaf_after_add {
                device.deaf.push(new.clone());
            }
            let number = device.free_number();
            device.numbers.push(number);
            device.keys.push(new);
            0
        }

        fn remove_key(&mut self, path: &str, key: &[u8]) -> i32 {
            let survivor = self.survivor.clone();
            let Some(device) = self.devices.get_mut(path) else {
                return 4;
            };
            let Some(at) = device.keys.iter().position(|held| held.as_slice() == key) else {
                return 2;
            };
            // Real cryptsetup asks for a confirmation that batch mode skips;
            // the model refuses, so that a bug that removes the last key shows
            // as a failed test and never silently.
            if device.keys.len() - 1 + usize::from(device.keyfile.is_some()) == 0 {
                self.refused_last_key = true;
                return 1;
            }
            if device.stale_removals > 0 {
                device.stale_removals -= 1;
                return 0;
            }
            device.numbers.remove(at);
            let removed = device.keys.remove(at);
            let kept = device.opens_with(&survivor) || device.keyfile.is_some();
            if removed != survivor && !kept {
                self.unsafe_removal = true;
            }
            self.removed.push((path.to_owned(), removed));
            0
        }
    }

    /// The keyslot number of the argument `--key-slot=N`.
    fn slot_argument(argument: &str) -> usize {
        argument
            .strip_prefix("--key-slot=")
            .expect("a keyslot is named as `--key-slot=N`")
            .parse()
            .unwrap()
    }

    // The boot partition: what `lsinitrd` and `dracut` answer. The images are
    // small files the tests write. An image whose content starts with
    // `KEYED_IMAGE` lists the key files named after it; `dracut` builds an
    // image that lists the key files of the key directory while its
    // configuration for them is there, and one that lists none otherwise. The
    // model knows which images carry another keymap than the console's, and
    // `dracut` replaces that by the console's.

    /// The content of an image that lists the key files `names`.
    fn keyed_image(names: &[String]) -> Vec<u8> {
        format!("{KEYED_IMAGE}{}", names.join(",")).into_bytes()
    }

    /// The names of the key files the image whose content is `content` lists.
    fn listed_keys(content: &[u8]) -> Vec<String> {
        let Some(names) = std::str::from_utf8(content)
            .ok()
            .and_then(|text| text.strip_prefix(KEYED_IMAGE))
        else {
            return Vec::new();
        };
        names.split(',').map(str::to_owned).collect()
    }

    /// The names of the files of the key directory `dir` that end with `.key`,
    /// besides the permanent key file, in order.
    fn key_files(dir: &Path) -> Vec<String> {
        let Ok(entries) = fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|name| name.ends_with(KEY_SUFFIX) && name != PERMANENT_KEY_NAME)
            .collect();
        names.sort();
        names
    }

    /// The images of the machine, as the programs see them.
    struct Boot {
        /// The images that carry another keymap than the console's.
        stale: RefCell<BTreeSet<PathBuf>>,
        /// The exit code `dracut` ends with; when it is not 0 it writes nothing.
        dracut_code: Cell<i32>,
        /// Whether `dracut` puts the key files in the images even without the
        /// configuration of the installer: another configuration lists them.
        keyed_always: Cell<bool>,
        /// Whether `lsinitrd -m` lists no `resume` module for any image: a
        /// `dracut` that left the module out.
        without_resume: Cell<bool>,
        /// The configuration that puts the key files in the images.
        conf: PathBuf,
        /// The directory of the key files.
        key_dir: PathBuf,
    }

    impl Boot {
        /// The answer to a call of `lsinitrd` or `dracut`, `None` for any
        /// other program.
        fn answer(&self, call: &Call) -> Option<Result<Output, ProcessError>> {
            let last = call.args().last().map_or("", String::as_str);
            match call.program() {
                Program::Dracut => {
                    if self.dracut_code.get() != EXIT_OK {
                        return Some(exit(self.dracut_code.get(), ""));
                    }
                    let content = if self.conf.exists() || self.keyed_always.get() {
                        keyed_image(&key_files(&self.key_dir))
                    } else {
                        REBUILT_IMAGE.to_vec()
                    };
                    fs::write(last, content).unwrap();
                    let live = last.strip_suffix(NEW_IMAGE_SUFFIX).unwrap_or(last);
                    self.stale.borrow_mut().remove(Path::new(live));
                    Some(exit(EXIT_OK, ""))
                }
                Program::Lsinitrd => {
                    let first = call.args().first().map(String::as_str);
                    if first == Some("-f") && self.stale.borrow().contains(Path::new(last)) {
                        return Some(exit(EXIT_OK, "KEYMAP=fr\n"));
                    }
                    if first == Some("-m") && self.without_resume.get() {
                        return Some(exit(EXIT_OK, "dracut modules:\nbash\ncrypt\nsystemd\n"));
                    }
                    if first == Some("-f") || first == Some("-m") {
                        return healthy_lsinitrd(call);
                    }
                    let listed = listed_keys(&fs::read(last).unwrap_or_default());
                    let listed: Vec<&str> = listed.iter().map(String::as_str).collect();
                    Some(exit(EXIT_OK, &image_listing(&listed)))
                }
                _ => None,
            }
        }
    }

    // The rig: a tree, the machine and the runner that answers from it.

    /// One call as it reached the programs, with what the machine looked like
    /// when it did.
    struct Seen {
        call: Call,
        /// Whether the configuration that puts the keys in the images existed.
        conf: bool,
        /// The key files of the key directory that existed.
        key_files: Vec<String>,
        /// What the state file said about the change under way.
        progress: Option<DiskProgress>,
    }

    /// Something that happens to the machine in the middle of a call.
    struct Hook {
        at: usize,
        run: Box<dyn Fn()>,
    }

    struct Rig {
        tree: Tree,
        machine: Rc<RefCell<Machine>>,
        boot: Rc<Boot>,
        runner: FakeRunner,
        failure: Rc<Cell<Option<Injected>>>,
        /// What happens to the machine just before the call `at` (counted from
        /// 1, every program) is answered.
        hook: Rc<RefCell<Option<Hook>>>,
        seen: Rc<RefCell<Vec<Seen>>>,
        /// The devices as they were before any call.
        initial: BTreeMap<String, Device>,
        /// The mapping name of each device of the table.
        names: BTreeMap<String, String>,
        /// The mappings whose temporary key file the rig put in the tree.
        installed: RefCell<Vec<String>>,
    }

    impl Rig {
        fn with(crypttab: Option<&str>, devices: Vec<(String, Device)>) -> Rig {
            let tree = Tree::new();
            write_images(&tree);
            write_kernel(&tree);
            let mut names = BTreeMap::new();
            if let Some(text) = crypttab {
                tree.write_file(&tree.paths.crypttab, text, 0o644);
                for entry in parse_crypttab(text).unwrap_or_default() {
                    names.insert(entry.device, entry.name);
                }
            }
            let initial: BTreeMap<String, Device> = devices.iter().cloned().collect();
            let machine = Rc::new(RefCell::new(Machine::new(devices)));
            let boot = Rc::new(Boot {
                stale: RefCell::default(),
                dracut_code: Cell::new(EXIT_OK),
                keyed_always: Cell::new(false),
                without_resume: Cell::new(false),
                conf: tree.paths.dracut_key_conf.clone(),
                key_dir: tree.paths.key_dir.clone(),
            });
            let failure: Rc<Cell<Option<Injected>>> = Rc::default();
            let hook: Rc<RefCell<Option<Hook>>> = Rc::default();
            let seen: Rc<RefCell<Vec<Seen>>> = Rc::default();
            let runner = {
                let machine = Rc::clone(&machine);
                let boot = Rc::clone(&boot);
                let failure = Rc::clone(&failure);
                let hook = Rc::clone(&hook);
                let seen = Rc::clone(&seen);
                let state_dir = tree.paths.state_dir.clone();
                let counter = Cell::new(0);
                FakeRunner::new(move |call| {
                    counter.set(counter.get() + 1);
                    if let Some(hook) = hook.borrow().as_ref() {
                        if hook.at == counter.get() {
                            (hook.run)();
                        }
                    }
                    let progress = Store::open(&state_dir, euid())
                        .ok()
                        .and_then(|store| store.read().ok().flatten())
                        .and_then(|state| state.disk_progress());
                    seen.borrow_mut().push(Seen {
                        call: call.clone(),
                        conf: boot.conf.exists(),
                        key_files: key_files(&boot.key_dir),
                        progress,
                    });
                    let run = |call: &Call| match boot.answer(call) {
                        Some(answer) => answer,
                        None => machine.borrow_mut().answer(call),
                    };
                    let timed_out = || ProcessError::TimedOut {
                        program: call.program(),
                    };
                    match failure
                        .get()
                        .filter(|injected| injected.at == counter.get())
                        .map(|injected| injected.how)
                    {
                        Some(Breakdown::ExitOne) => exit(1, ""),
                        Some(Breakdown::TimedOut) => Err(timed_out()),
                        Some(Breakdown::TimedOutAfterEffect) => {
                            // The effect is the point; the answer is dropped.
                            drop(run(call));
                            Err(timed_out())
                        }
                        None => run(call),
                    }
                })
            };
            Rig {
                tree,
                machine,
                boot,
                runner,
                failure,
                hook,
                seen,
                initial,
                names,
                installed: RefCell::default(),
            }
        }

        /// The main initramfs image.
        fn main_image(&self) -> PathBuf {
            self.tree.paths.boot.join("initramfs-linux.img")
        }

        /// The lts initramfs image.
        fn lts_image(&self) -> PathBuf {
            self.tree.paths.boot.join("initramfs-linux-lts.img")
        }

        /// Makes `image` carry another keymap than the console's.
        fn make_stale(&self, image: PathBuf) {
            self.boot.stale.borrow_mut().insert(image);
        }

        /// Removes every installed kernel: `dracut` has none to build for.
        fn remove_kernels(&self) {
            fs::remove_dir_all(&self.tree.paths.modules).unwrap();
        }

        /// Leaves what a first boot starts with for the mappings `names`: the
        /// temporary key file of each in the key directory, the configuration
        /// that puts them in the images, and the two images that list them.
        fn install_temporary_keys(&self, names: &[String]) {
            let key_dir = &self.tree.paths.key_dir;
            fs::create_dir_all(key_dir).unwrap();
            set_mode(key_dir, 0o755);
            let files: Vec<String> = names
                .iter()
                .map(|name| format!("{name}{KEY_SUFFIX}"))
                .collect();
            for file in &files {
                self.tree
                    .write_file(&key_dir.join(file), TEMPORARY_KEY, 0o400);
            }
            let conf_dir = self.tree.paths.dracut_key_conf.parent().unwrap();
            fs::create_dir_all(conf_dir).unwrap();
            set_mode(conf_dir, 0o755);
            let items: Vec<String> = files
                .iter()
                .map(|file| format!("{KEY_FILE_DIR}{file}"))
                .collect();
            self.tree.write_file(
                &self.tree.paths.dracut_key_conf,
                &format!("install_items+=\" {} \"\n", items.join(" ")),
                0o644,
            );
            for image in [self.main_image(), self.lts_image()] {
                fs::write(image, keyed_image(&files)).unwrap();
            }
            self.installed.borrow_mut().extend(names.iter().cloned());
        }

        /// Puts the permanent key file of the second volume in the key
        /// directory.
        fn install_permanent_key(&self) {
            fs::create_dir_all(&self.tree.paths.key_dir).unwrap();
            set_mode(&self.tree.paths.key_dir, 0o755);
            self.tree.write_file(
                &self.tree.paths.key_dir.join(PERMANENT_KEY_NAME),
                "invented bytes of a permanent key",
                0o400,
            );
        }

        /// Writes an image at the top of the boot directory that the engine
        /// does not manage, one that lists the key files `keys`.
        fn write_unmanaged_image(&self, name: &str, keys: &[&str]) -> PathBuf {
            let path = self.tree.paths.boot.join(name);
            let content = if keys.is_empty() {
                PLAIN_IMAGE.to_vec()
            } else {
                keyed_image(&keys.iter().map(|key| (*key).to_owned()).collect::<Vec<_>>())
            };
            fs::write(&path, content).unwrap();
            path
        }

        /// The key files of the key directory, the permanent one apart.
        fn key_files(&self) -> Vec<String> {
            key_files(&self.tree.paths.key_dir)
        }

        fn conf_present(&self) -> bool {
            self.tree.paths.dracut_key_conf.exists()
        }

        /// The names of the key files every image of the boot directory lists.
        fn listed_in_images(&self) -> Vec<String> {
            let mut listed = Vec::new();
            for entry in fs::read_dir(&self.tree.paths.boot).unwrap() {
                let path = entry.unwrap().path();
                if path.is_file() {
                    listed.extend(listed_keys(&fs::read(path).unwrap()));
                }
            }
            listed
        }

        fn change(&self, old: Option<&Secret>, new: &Secret) -> Result<(), DiskError> {
            let env = self.tree.env(&self.runner);
            let store = self.tree.open_store();
            change_passphrase(&env, &store, old, new)
        }

        fn device(&self, path: &str) -> Device {
            self.machine.borrow().devices.get(path).cloned().unwrap()
        }

        fn devices(&self) -> BTreeMap<String, Device> {
            self.machine.borrow().devices.clone()
        }

        /// The calls of `cryptsetup`, in order: the plan of the devices.
        fn calls(&self) -> Vec<Call> {
            self.all_calls()
                .into_iter()
                .filter(|call| call.program() == Program::Cryptsetup)
                .collect()
        }

        /// Every call of every program, in order.
        fn all_calls(&self) -> Vec<Call> {
            self.runner.calls()
        }

        fn stored(&self) -> Option<State> {
            self.tree.open_store().read().unwrap()
        }

        /// The last group of steps the state file says succeeded.
        fn progress(&self) -> Option<DiskProgress> {
            self.stored().and_then(|state| state.disk_progress())
        }

        fn put_state(&self, state: &State) {
            let store = self.tree.open_store();
            let lock = store.lock().unwrap();
            store.write(&lock, state).unwrap();
        }

        fn inject(&self, at: usize, how: Breakdown) {
            self.failure.set(Some(Injected { at, how }));
        }

        fn heal(&self) {
            self.failure.set(None);
        }

        /// The temporary key file of the device `path`, when the rig put one
        /// in the tree.
        fn temporary_key_file(&self, path: &str) -> Option<PathBuf> {
            let name = self.names.get(path)?;
            self.installed
                .borrow()
                .contains(name)
                .then(|| self.tree.paths.key_dir.join(format!("{name}{KEY_SUFFIX}")))
        }

        fn assert_never_refused(&self) {
            let machine = self.machine.borrow();
            assert!(
                !machine.refused_last_key,
                "a removal that would leave a device without a key was asked"
            );
            assert!(
                !machine.unsafe_removal,
                "a key was removed from a device the new passphrase does not open"
            );
        }

        fn assert_every_device_opens(&self) {
            for (path, device) in &self.machine.borrow().devices {
                assert!(device.can_be_opened(), "{path} cannot be opened");
            }
        }

        /// What must hold after any call, finished or not, and whatever
        /// stopped it: nobody is locked out, no key was removed that the new
        /// passphrase did not replace, a temporary key is never left in a
        /// device without its file, and never taken out of a device while an
        /// image still lists it.
        fn assert_safe(&self, label: &str) {
            self.assert_never_refused();
            let images_list_keys = !self.listed_in_images().is_empty();
            let known: [&[u8]; 5] = [
                NEW.as_bytes(),
                PREVIOUS.as_bytes(),
                FIRST.as_bytes(),
                SECOND.as_bytes(),
                TEMPORARY_KEY.as_bytes(),
            ];
            for (path, device) in &self.machine.borrow().devices {
                assert!(
                    device.keyfile.is_some() || known.iter().any(|key| device.opens_with(key)),
                    "{label}: {path} cannot be opened by a key the user or the installer holds"
                );
                let held = device.opens_with(TEMPORARY_KEY.as_bytes());
                if let Some(file) = self.temporary_key_file(path) {
                    assert!(
                        !held || file.exists(),
                        "{label}: the temporary key file is gone but its keyslot is not"
                    );
                    let had = self.initial[path].opens_with(TEMPORARY_KEY.as_bytes());
                    assert!(
                        held || !had || !images_list_keys,
                        "{label}: the temporary key was taken out while an image lists it"
                    );
                }
            }
        }
    }

    fn uuid(number: u32) -> String {
        format!("{number:08x}-0000-4000-8000-000000000000")
    }

    fn by_uuid(number: u32) -> String {
        format!("/dev/disk/by-uuid/{}", uuid(number))
    }

    /// The table of a machine whose second volume has a key file of its own,
    /// named like its temporary key, so that the key stays with the device.
    fn named_key_crypttab() -> String {
        format!(
            "# /etc/crypttab\n\
             cryptroot UUID={} none luks,discard\n\
             cryptdata UUID={} {KEY_FILE_PATH} luks\n",
            uuid(ROOT),
            uuid(DATA)
        )
    }

    /// The table of a machine whose second volume has a permanent key
    /// file of its own.
    fn permanent_crypttab() -> String {
        format!(
            "# /etc/crypttab\n\
             cryptroot UUID={} none luks,discard\n\
             cryptdata UUID={} {PERMANENT_KEY_PATH} luks\n",
            uuid(ROOT),
            uuid(DATA)
        )
    }

    /// A table of `count` devices that open by a passphrase.
    fn passphrase_crypttab(count: u32) -> String {
        (1..=count)
            .map(|number| format!("disk{number} UUID={} none luks\n", uuid(number)))
            .collect()
    }

    /// The temporary key as the model's devices hold it.
    fn tk() -> &'static [u8] {
        TEMPORARY_KEY.as_bytes()
    }

    /// A machine with two volumes: the root device opens by a passphrase, the
    /// second volume by a permanent key file, and both hold the temporary key,
    /// which is in a file for each, in the images and in the configuration that
    /// puts it there.
    fn keyfile_rig() -> Rig {
        let rig = Rig::with(
            Some(&permanent_crypttab()),
            vec![
                (by_uuid(ROOT), Device::with_keys(&[tk()])),
                (by_uuid(DATA), Device::with_keys(&[tk()]).with_key_file()),
            ],
        );
        rig.install_temporary_keys(&TWO_VOLUMES.map(str::to_owned));
        rig.install_permanent_key();
        rig
    }

    /// A machine with two volumes that both open by a passphrase and hold the
    /// temporary key, in the same places as [`keyfile_rig`].
    fn typed_rig() -> Rig {
        let rig = Rig::with(
            Some(&temporary_key_crypttab()),
            vec![
                (by_uuid(ROOT), Device::with_keys(&[tk()])),
                (by_uuid(DATA), Device::with_keys(&[tk()])),
            ],
        );
        rig.install_temporary_keys(&TWO_VOLUMES.map(str::to_owned));
        rig
    }

    /// A machine whose devices all open by a passphrase, numbered from 1, and
    /// that has no temporary key file.
    fn passphrase_rig(devices: Vec<Device>) -> Rig {
        let count = u32::try_from(devices.len()).unwrap();
        Rig::with(
            Some(&passphrase_crypttab(count)),
            devices
                .into_iter()
                .zip(1..)
                .map(|(device, number)| (by_uuid(number), device))
                .collect(),
        )
    }

    /// The kernel command line of a machine that hibernates into the swap file
    /// of its encrypted root.
    const HIBERNATING_CMDLINE: &str = "BOOT_IMAGE=/vmlinuz-linux root=/dev/mapper/cryptroot rw resume=/dev/mapper/cryptroot resume_offset=533760 quiet\n";

    /// The machine the installer leaves: one encrypted volume, the root, that
    /// opens by a typed passphrase and holds the temporary key, in a file, in
    /// the images and in the configuration that puts it there; and a kernel that
    /// resumes from a hibernation image.
    fn installed_rig() -> Rig {
        let table = format!(
            "# /etc/crypttab - Hyprnux\ncryptroot UUID={} none luks\n",
            uuid(ROOT)
        );
        let rig = Rig::with(
            Some(&table),
            vec![(by_uuid(ROOT), Device::with_keys(&[tk()]))],
        );
        rig.install_temporary_keys(&["cryptroot".to_owned()]);
        rig.tree
            .write_file(&rig.tree.paths.cmdline, HIBERNATING_CMDLINE, 0o644);
        rig
    }

    /// A machine like [`passphrase_rig`] with a temporary key file for each
    /// device.
    fn temporary_rig(devices: Vec<Device>) -> Rig {
        let names: Vec<String> = (1..=devices.len())
            .map(|number| format!("disk{number}"))
            .collect();
        let rig = passphrase_rig(devices);
        rig.install_temporary_keys(&names);
        rig
    }

    fn new_secret() -> Secret {
        Secret::new_password(Zeroizing::new(NEW.as_bytes().to_vec())).unwrap()
    }

    fn old_secret(text: &str) -> Secret {
        Secret::new_old_key(Zeroizing::new(text.as_bytes().to_vec())).unwrap()
    }

    fn recorded() -> State {
        State::fresh().apply_step(Step::Passphrase).unwrap()
    }

    fn state_in(phase: Phase) -> State {
        let fresh = State::fresh();
        match phase {
            Phase::Fresh => fresh,
            Phase::PendingPassword => fresh
                .begin_account(UserName::parse("ada").unwrap())
                .unwrap(),
            Phase::AccountReady => state_in(Phase::PendingPassword).password_set().unwrap(),
            Phase::Done => state_in(Phase::AccountReady).finish().unwrap(),
        }
    }

    fn verb(call: &Call) -> &str {
        call.args().first().map_or("", String::as_str)
    }

    fn device_of(call: &Call) -> &str {
        call.args().last().map_or("", String::as_str)
    }

    fn count_of(calls: &[Call], wanted: &str) -> usize {
        calls.iter().filter(|call| verb(call) == wanted).count()
    }

    fn changing_calls(calls: &[Call]) -> usize {
        count_of(calls, "luksAddKey") + count_of(calls, "luksRemoveKey")
    }

    fn only_new(device: &Device) {
        assert_eq!(device.keys, [NEW.as_bytes().to_vec()]);
    }

    /// Asserts that the call changed no device, no file and no state: the
    /// devices are `before`, the temporary keys, their configuration and the
    /// images are as they were, and no state was written.
    fn assert_untouched(rig: &Rig, before: &BTreeMap<String, Device>) {
        assert_eq!(&rig.devices(), before);
        assert_eq!(rig.stored(), None);
    }

    // Names for the calls, so that the order of the steps reads as a list.

    /// A short name for the device `path`.
    fn volume(path: &str) -> String {
        if path == by_uuid(ROOT) {
            "root".to_owned()
        } else if path == by_uuid(DATA) {
            "data".to_owned()
        } else {
            path.to_owned()
        }
    }

    /// A short name for the key a call names in its argument `argument`: the
    /// passphrase on the standard input, or a key file.
    fn holder(call: &Call, argument: &str) -> &'static str {
        if argument == "--key-file=-" {
            return match call.stdin_secret().map(SecretBytes::expose) {
                Some(key) if key == NEW.as_bytes() => "new",
                Some(key) if key == PREVIOUS.as_bytes() => "old",
                Some(key) if key == BYSTANDER.as_bytes() => "bystander",
                Some(key) if key == FIRST.as_bytes() => "first",
                Some(key) if key == SECOND.as_bytes() => "second",
                other => panic!("an unexpected passphrase on standard input: {other:?}"),
            };
        }
        let file = argument.strip_prefix("--key-file=").unwrap();
        if file == PERMANENT_KEY_PATH || file == KEY_FILE_PATH {
            "key file"
        } else {
            "tk"
        }
    }

    /// A short name for the image at `path`.
    fn image(path: &str) -> String {
        let name = Path::new(path).file_name().unwrap().to_str().unwrap();
        let (name, pending) = match name.strip_suffix(NEW_IMAGE_SUFFIX) {
            Some(live) => (live, " (new)"),
            None => (name, ""),
        };
        let short = match name {
            "initramfs-linux.img" => "main",
            "initramfs-linux-lts.img" => "lts",
            other => other,
        };
        format!("{short}{pending}")
    }

    /// A short name for `call`: what it does, to which volume, with which key.
    fn label(call: &Call) -> String {
        let args: Vec<&str> = call.args().iter().map(String::as_str).collect();
        match (call.program(), args.as_slice()) {
            (Program::Cryptsetup, ["isLuks", device]) => format!("isLuks {}", volume(device)),
            (Program::Cryptsetup, ["luksDump", _, device]) => format!("dump {}", volume(device)),
            (Program::Cryptsetup, ["open", "--test-passphrase", "--type", "luks", key, device]) => {
                format!("test {} with {}", volume(device), holder(call, key))
            }
            (
                Program::Cryptsetup,
                ["open", "--test-passphrase", "--type", "luks", slot, key, device],
            ) => format!(
                "test {} slot {} with {}",
                volume(device),
                slot_argument(slot),
                holder(call, key)
            ),
            (Program::Cryptsetup, ["luksKillSlot", "--batch-mode", key, device, slot]) => {
                format!(
                    "kill {} slot {slot} by {}",
                    volume(device),
                    holder(call, key)
                )
            }
            (Program::Cryptsetup, ["luksAddKey", "--batch-mode", key, _, device]) => {
                format!("add {} by {}", volume(device), holder(call, key))
            }
            (Program::Cryptsetup, ["luksRemoveKey", "--batch-mode", key, device]) => {
                format!("remove {} {}", volume(device), holder(call, key))
            }
            (Program::Dracut, [.., path]) => format!("dracut {}", image(path)),
            (Program::Lsinitrd, ["-f", _, path]) => format!("keymap {}", image(path)),
            (Program::Lsinitrd, ["-m", path]) => format!("modules {}", image(path)),
            (Program::Lsinitrd, [path]) => format!("list {}", image(path)),
            other => panic!("an unexpected call: {other:?}"),
        }
    }

    fn labels(rig: &Rig) -> Vec<String> {
        rig.all_calls().iter().map(label).collect()
    }

    /// The calls of the images of a machine whose images list the temporary
    /// keys, from the first read to the last list: both images list the keys, so both are
    /// rebuilt, and every image is listed again.
    fn images_steps() -> Vec<&'static str> {
        vec![
            "keymap main",
            "list main",
            "keymap lts",
            "list lts",
            "dracut main (new)",
            "keymap main (new)",
            "modules main (new)",
            "list main (new)",
            "dracut lts (new)",
            "keymap lts (new)",
            "modules lts (new)",
            "list lts (new)",
            "list main",
            "list lts",
        ]
    }

    /// The names of the key files `names` of the key directory.
    fn files(names: &[&str]) -> Vec<String> {
        names
            .iter()
            .map(|name| format!("{name}{KEY_SUFFIX}"))
            .collect()
    }

    impl Rig {
        /// Runs `run` just before the call `at` is answered.
        fn on_call(&self, at: usize, run: impl Fn() + 'static) {
            *self.hook.borrow_mut() = Some(Hook {
                at,
                run: Box::new(run),
            });
        }

        /// Whether the state says the step `passphrase` is applied.
        fn applied(&self) -> bool {
            self.stored()
                .is_some_and(|state| state.applied().contains(&Step::Passphrase))
        }

        /// The number of the first call (counted from 1) in a run of `labels`
        /// that starts with `wanted`.
        fn position_of(learned: &[String], wanted: &str) -> usize {
            learned
                .iter()
                .position(|label| label.starts_with(wanted))
                .unwrap()
                + 1
        }
    }

    /// What must hold when a change is finished, whatever happened before: the
    /// temporary key is on no device, the new passphrase is on every device
    /// that opens by one, the key files and the configuration are gone, no
    /// image lists a key, the step is recorded and its progress is cleared.
    fn assert_finished(rig: &Rig, label: &str) {
        for (path, device) in rig.devices() {
            let initial = &rig.initial[&path];
            assert!(
                !device.opens_with(tk()),
                "{label}: {path} keeps the temporary key"
            );
            assert!(
                !device.opens_with(PREVIOUS.as_bytes()),
                "{label}: {path} keeps the old passphrase"
            );
            if initial.keyfile.is_some() {
                assert_eq!(device.keyfile, initial.keyfile, "{label}: {path}");
                assert!(!device.opens_with(NEW.as_bytes()), "{label}: {path}");
            } else {
                assert!(device.opens_with(NEW.as_bytes()), "{label}: {path}");
            }
        }
        assert_eq!(rig.key_files(), Vec::<String>::new(), "{label}");
        assert!(!rig.conf_present(), "{label}");
        assert_eq!(rig.listed_in_images(), Vec::<String>::new(), "{label}");
        assert_eq!(rig.stored(), Some(recorded()), "{label}");
        rig.assert_safe(label);
    }

    // The plan, case by case.

    #[test]
    fn no_table_means_no_encrypted_device_and_the_step_is_recorded() {
        let rig = Rig::with(None, Vec::new());
        rig.change(None, &new_secret()).unwrap();
        assert!(rig.calls().is_empty());
        assert_eq!(rig.stored(), Some(recorded()));
    }

    #[test]
    fn a_table_with_nothing_to_manage_runs_no_program_but_the_examination() {
        let nothing = [
            "",
            "# only a comment\n\n   \n\t# another\n",
            "cryptplain UUID=0 /dev/urandom plain\n",
            "swap /dev/sda3 /dev/urandom swap,cipher=aes-xts-plain64,size=256\n",
            "swap LABEL=swap /dev/urandom swap\n",
            "tc /dev/sda4 none tcrypt\n",
        ];
        for text in nothing {
            let rig = Rig::with(Some(text), Vec::new());
            rig.change(None, &new_secret()).unwrap();
            assert!(rig.calls().is_empty(), "{text:?}");
            assert_eq!(rig.stored(), Some(recorded()), "{text:?}");
        }
        let text = format!("data UUID={} none luks\n", uuid(7));
        let rig = Rig::with(Some(&text), Vec::new());
        rig.machine.borrow_mut().not_luks.insert(by_uuid(7));
        rig.change(None, &new_secret()).unwrap();
        let calls = rig.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].args(), ["isLuks", by_uuid(7).as_str()]);
        assert_eq!(rig.stored(), Some(recorded()));
    }

    #[test]
    fn a_volume_that_is_not_luks_is_left_alone_and_its_key_file_goes_with_the_closing_sweep() {
        let rig = Rig::with(
            Some(&temporary_key_crypttab()),
            vec![(by_uuid(ROOT), Device::with_keys(&[tk()]))],
        );
        rig.machine.borrow_mut().not_luks.insert(by_uuid(DATA));
        rig.install_temporary_keys(&TWO_VOLUMES.map(str::to_owned));
        rig.change(None, &new_secret()).unwrap();
        only_new(&rig.device(&by_uuid(ROOT)));
        // The volume `isLuks` refused was asked that and nothing else.
        assert!(rig
            .all_calls()
            .iter()
            .filter(|call| device_of(call) == by_uuid(DATA))
            .all(|call| verb(call) == "isLuks"));
        // Its key file is not deleted by the call, but no image lists it and
        // the configuration that put it there is gone: the file serves nothing.
        assert_eq!(rig.key_files(), ["cryptdata.key"]);
        assert!(!rig.conf_present());
        assert_eq!(rig.listed_in_images(), Vec::<String>::new());
        assert_eq!(rig.stored(), Some(recorded()));
        // The sweep that closes the first boot deletes it.
        let calls = rig.all_calls().len();
        let notes = remove_temporary_keys(&rig.tree.env(&rig.runner), euid());
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(rig.all_calls().len(), calls);
        assert_eq!(rig.key_files(), Vec::<String>::new());
    }

    #[test]
    fn the_temporary_key_is_replaced_by_the_new_passphrase_on_a_single_device() {
        // The installer formats the volume with the temporary key alone. A
        // keyslot beside it can only be a phrase of a call cut before its
        // removals, and goes too (see the tests of the leftover keyslots).
        let rig = temporary_rig(vec![Device::with_keys(&[tk()])]);
        rig.change(None, &new_secret()).unwrap();
        let device = rig.device(&by_uuid(1));
        assert_eq!(device.keys, [NEW.as_bytes().to_vec()]);
        assert_eq!(device.slots_used(), 1);
        assert_finished(&rig, "a single device");
    }

    /// What one call of the plan must look like.
    struct Expected<'a> {
        args: &'a [&'a str],
        seconds: u64,
        stdin: Option<&'a [u8]>,
        files: Vec<&'a [u8]>,
    }

    fn expect<'a>(
        args: &'a [&'a str],
        seconds: u64,
        stdin: Option<&'a [u8]>,
        files: Vec<&'a [u8]>,
    ) -> Expected<'a> {
        Expected {
            args,
            seconds,
            stdin,
            files,
        }
    }

    fn assert_plan(calls: &[Call], expected: Vec<Expected<'_>>) {
        assert_eq!(calls.len(), expected.len());
        for (call, wanted) in calls.iter().zip(expected) {
            assert_eq!(call.program(), Program::Cryptsetup);
            assert_eq!(call.args(), wanted.args);
            assert_eq!(call.time_limit(), Duration::from_secs(wanted.seconds));
            assert_eq!(call.stdin_secret().map(SecretBytes::expose), wanted.stdin);
            let found: Vec<&[u8]> = call
                .secret_files()
                .into_iter()
                .map(SecretBytes::expose)
                .collect();
            assert_eq!(found, wanted.files);
        }
    }

    #[test]
    fn the_calls_have_the_documented_arguments_limits_and_secrets() {
        let rig = temporary_rig(vec![Device::with_keys(&[tk()])]);
        rig.change(None, &new_secret()).unwrap();
        let device = by_uuid(1);
        let device = device.as_str();
        let key_file = format!(
            "--key-file={}",
            rig.tree.paths.key_dir.join("disk1.key").display()
        );
        let new_key_file = format!("--new-keyfile={SECRET_FILE_PLACEHOLDER}");
        let test_new = [
            "open",
            "--test-passphrase",
            "--type",
            "luks",
            "--key-file=-",
            device,
        ];
        let test_key = [
            "open",
            "--test-passphrase",
            "--type",
            "luks",
            key_file.as_str(),
            device,
        ];
        let add = [
            "luksAddKey",
            "--batch-mode",
            key_file.as_str(),
            new_key_file.as_str(),
            device,
        ];
        let remove = ["luksRemoveKey", "--batch-mode", key_file.as_str(), device];
        let is_luks = ["isLuks", device];
        let dump = ["luksDump", "--dump-json-metadata", device];
        let new = NEW.as_bytes();
        // The temporary key is in a file: it is never on a pipe, and the file
        // is the one key the calls name.
        assert_plan(
            &rig.calls(),
            vec![
                expect(&is_luks, 10, None, vec![]),
                expect(&dump, 10, None, vec![]),
                expect(&test_new, 20, Some(new), vec![]),
                expect(&test_key, 20, None, vec![]),
                expect(&add, 45, None, vec![new]),
                expect(&test_new, 20, Some(new), vec![]),
                expect(&remove, 20, None, vec![]),
                expect(&test_key, 20, None, vec![]),
                expect(&test_new, 20, Some(new), vec![]),
            ],
        );
    }

    #[test]
    fn the_calls_of_a_given_old_passphrase_have_it_on_standard_input_and_the_file_for_the_temporary_key(
    ) {
        let rig = temporary_rig(vec![Device::with_keys(&[PREVIOUS.as_bytes(), tk()])]);
        rig.change(Some(&old_secret(PREVIOUS)), &new_secret())
            .unwrap();
        let device = by_uuid(1);
        let device = device.as_str();
        let key_file = format!(
            "--key-file={}",
            rig.tree.paths.key_dir.join("disk1.key").display()
        );
        let new_key_file = format!("--new-keyfile={SECRET_FILE_PLACEHOLDER}");
        let test_phrase = [
            "open",
            "--test-passphrase",
            "--type",
            "luks",
            "--key-file=-",
            device,
        ];
        let test_key = [
            "open",
            "--test-passphrase",
            "--type",
            "luks",
            key_file.as_str(),
            device,
        ];
        let add = [
            "luksAddKey",
            "--batch-mode",
            "--key-file=-",
            new_key_file.as_str(),
            device,
        ];
        let remove_phrase = ["luksRemoveKey", "--batch-mode", "--key-file=-", device];
        let remove_key = ["luksRemoveKey", "--batch-mode", key_file.as_str(), device];
        let is_luks = ["isLuks", device];
        let dump = ["luksDump", "--dump-json-metadata", device];
        let new = NEW.as_bytes();
        let old = PREVIOUS.as_bytes();
        assert_plan(
            &rig.calls(),
            vec![
                expect(&is_luks, 10, None, vec![]),
                expect(&dump, 10, None, vec![]),
                expect(&test_phrase, 20, Some(new), vec![]),
                expect(&test_phrase, 20, Some(old), vec![]),
                expect(&test_key, 20, None, vec![]),
                expect(&add, 45, Some(old), vec![new]),
                expect(&test_phrase, 20, Some(new), vec![]),
                expect(&remove_phrase, 20, Some(old), vec![]),
                expect(&test_phrase, 20, Some(old), vec![]),
                expect(&test_phrase, 20, Some(new), vec![]),
                expect(&remove_key, 20, None, vec![]),
                expect(&test_key, 20, None, vec![]),
                expect(&test_phrase, 20, Some(new), vec![]),
            ],
        );
    }

    #[test]
    fn a_volume_that_opens_by_a_key_file_keeps_it_and_loses_only_the_temporary_key() {
        let rig = keyfile_rig();
        rig.change(None, &new_secret()).unwrap();
        let root = rig.device(&by_uuid(ROOT));
        let data = rig.device(&by_uuid(DATA));
        only_new(&root);
        assert!(data.keys.is_empty());
        assert_eq!(data.keyfile.as_deref(), Some(KEY_FILE_CONTENT));
        assert!(data.can_be_opened());
        let calls = rig.calls();
        assert_eq!(calls.len(), 17);
        assert!(!calls
            .iter()
            .any(|call| verb(call) == "luksAddKey" && device_of(call) == by_uuid(DATA)));
        assert!(calls.iter().any(|call| call
            .args()
            .contains(&format!("--key-file={PERMANENT_KEY_PATH}"))));
        assert_finished(&rig, "key file volume");
        // The permanent key file is not a temporary key: it stays.
        assert!(rig.tree.paths.key_dir.join(PERMANENT_KEY_NAME).is_file());
    }

    /// The machine whose second volume has its own key file, named like its
    /// mapping: that file is the key that stays, and not a temporary one.
    fn own_key_rig() -> Rig {
        let rig = Rig::with(
            Some(&named_key_crypttab()),
            vec![
                (by_uuid(ROOT), Device::with_keys(&[tk()])),
                (by_uuid(DATA), Device::with_keys(&[]).with_key_file()),
            ],
        );
        rig.install_temporary_keys(&["cryptroot".to_owned()]);
        rig.tree.write_file(
            &rig.tree.paths.key_dir.join("cryptdata.key"),
            "invented bytes of the second volume's key file",
            0o400,
        );
        rig
    }

    #[test]
    fn a_volume_whose_own_key_file_is_named_like_its_mapping_is_never_touched() {
        let rig = own_key_rig();
        let data = rig.device(&by_uuid(DATA));
        rig.change(None, &new_secret()).unwrap();
        only_new(&rig.device(&by_uuid(ROOT)));
        assert_eq!(rig.device(&by_uuid(DATA)), data);
        let own = rig.tree.paths.key_dir.join("cryptdata.key");
        assert!(own.is_file(), "the key that stays was deleted");
        assert_eq!(rig.key_files(), ["cryptdata.key"]);
        // Nothing of it is tested, added or removed as a temporary key, and
        // no image is looked at for it.
        let root = rig.tree.root().to_str().unwrap().to_owned();
        for call in rig.all_calls() {
            assert!(
                call.args()
                    .iter()
                    .all(|arg| !(arg.contains(&root) && arg.contains("cryptdata.key"))),
                "{call:?}"
            );
            assert!(
                verb(&call) != "luksRemoveKey" || device_of(&call) != by_uuid(DATA),
                "{call:?}"
            );
        }
        assert_eq!(rig.stored(), Some(recorded()));
        rig.assert_safe("own key");
    }

    #[test]
    fn a_key_file_the_table_names_for_another_volume_is_not_a_temporary_key() {
        // `shared` has no key file of its own, but the file named after it is
        // the key of `data`.
        let table = format!(
            "# /etc/crypttab\n\
             data UUID={} /etc/cryptsetup-keys.d/shared.key luks\n\
             shared UUID={} none luks\n",
            uuid(ROOT),
            uuid(DATA)
        );
        let rig = Rig::with(
            Some(&table),
            vec![
                (by_uuid(ROOT), Device::with_keys(&[]).with_key_file()),
                (by_uuid(DATA), Device::with_keys(&[PREVIOUS.as_bytes()])),
            ],
        );
        rig.machine.borrow_mut().files.insert(
            "/etc/cryptsetup-keys.d/shared.key".to_owned(),
            KEY_FILE_CONTENT.to_vec(),
        );
        rig.install_permanent_key();
        let shared = rig.tree.paths.key_dir.join("shared.key");
        rig.tree
            .write_file(&shared, "invented bytes of a shared key", 0o400);
        // Without a passphrase `shared` has nothing that opens it.
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert!(matches!(error, DiskError::WrongPassphrase), "{error:?}");
        rig.change(Some(&old_secret(PREVIOUS)), &new_secret())
            .unwrap();
        only_new(&rig.device(&by_uuid(DATA)));
        assert!(shared.is_file(), "the key of another volume was deleted");
        let root = rig.tree.root().to_str().unwrap().to_owned();
        assert!(rig.all_calls().iter().all(|call| call
            .args()
            .iter()
            .all(|arg| !(arg.contains(&root) && arg.contains("shared.key")))));
    }

    #[test]
    fn the_old_passphrase_the_client_gives_is_used_and_removed_with_the_temporary_key() {
        let rig = temporary_rig(vec![
            Device::with_keys(&[PREVIOUS.as_bytes(), tk()]),
            Device::with_keys(&[PREVIOUS.as_bytes()]),
        ]);
        rig.change(Some(&old_secret(PREVIOUS)), &new_secret())
            .unwrap();
        // The old passphrase goes first from a volume, its temporary key after.
        assert_eq!(
            rig.machine.borrow().removed,
            [
                (by_uuid(1), PREVIOUS.as_bytes().to_vec()),
                (by_uuid(1), tk().to_vec()),
                (by_uuid(2), PREVIOUS.as_bytes().to_vec()),
            ]
        );
        assert_finished(&rig, "old passphrase with a temporary key");
    }

    #[test]
    fn a_new_passphrase_over_the_current_one_touches_no_key_file_and_no_configuration() {
        let rig = passphrase_rig(vec![Device::with_keys(&[PREVIOUS.as_bytes()])]);
        rig.change(Some(&old_secret(PREVIOUS)), &new_secret())
            .unwrap();
        only_new(&rig.device(&by_uuid(1)));
        assert_eq!(rig.stored(), Some(recorded()));
        // The images carry the keymap, and no key is looked for in them.
        let others: Vec<Call> = rig
            .all_calls()
            .into_iter()
            .filter(|call| call.program() != Program::Cryptsetup)
            .collect();
        assert_eq!(others.len(), 2);
        assert!(others
            .iter()
            .all(|call| call.program() == Program::Lsinitrd && verb(call) == "-f"));
    }

    #[test]
    fn a_machine_without_dracut_or_lsinitrd_is_refused_before_any_key_is_added() {
        for gone in ["dracut", "lsinitrd"] {
            let rig = typed_rig();
            let program = match gone {
                "dracut" => rig.tree.paths.dracut.clone(),
                _ => rig.tree.paths.lsinitrd.clone(),
            };
            fs::remove_file(&program).unwrap();
            let before = rig.devices();
            let keys = rig.key_files();
            let error = rig.change(None, &new_secret()).unwrap_err();
            assert!(
                matches!(
                    error,
                    DiskError::Initramfs(InitramfsError::Unsupported(Fault::NoDracut))
                ),
                "{gone}: {error:?}"
            );
            assert_eq!(changing_calls(&rig.calls()), 0, "{gone}");
            assert!(
                rig.calls()
                    .iter()
                    .all(|call| call.program() != Program::Dracut
                        && call.program() != Program::Lsinitrd),
                "{gone}"
            );
            assert_untouched(&rig, &before);
            assert!(rig.conf_present(), "{gone}");
            assert_eq!(rig.key_files(), keys, "{gone}");
        }
    }

    #[test]
    fn a_wrong_old_passphrase_is_refused_even_while_the_temporary_key_still_opens() {
        let rig = temporary_rig(vec![Device::with_keys(&[tk()])]);
        let before = rig.devices();
        let error = rig
            .change(Some(&old_secret(PREVIOUS)), &new_secret())
            .unwrap_err();
        assert!(matches!(error, DiskError::WrongPassphrase), "{error:?}");
        assert_eq!(changing_calls(&rig.calls()), 0);
        assert_untouched(&rig, &before);
        assert!(rig.conf_present());
        assert_eq!(rig.key_files(), ["disk1.key"]);
    }

    #[test]
    fn without_a_temporary_key_and_without_an_old_passphrase_nothing_opens_the_devices() {
        // The machine after the passphrase was set and the keyboard changed:
        // the key files are gone, and the first attempt has no old key.
        let rig = passphrase_rig(vec![Device::with_keys(&[PREVIOUS.as_bytes()])]);
        let before = rig.devices();
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert!(matches!(error, DiskError::WrongPassphrase), "{error:?}");
        assert_eq!(changing_calls(&rig.calls()), 0);
        assert_untouched(&rig, &before);
        // The current passphrase is then given.
        rig.change(Some(&old_secret(PREVIOUS)), &new_secret())
            .unwrap();
        only_new(&rig.device(&by_uuid(1)));
    }

    #[test]
    fn a_temporary_key_that_is_not_a_regular_file_is_no_key_and_is_left_alone() {
        let rig = passphrase_rig(vec![Device::with_keys(&[PREVIOUS.as_bytes(), tk()])]);
        fs::create_dir_all(&rig.tree.paths.key_dir).unwrap();
        set_mode(&rig.tree.paths.key_dir, 0o755);
        let elsewhere = rig.tree.root().join("elsewhere.key");
        rig.tree.write_file(&elsewhere, TEMPORARY_KEY, 0o400);
        symlink(&elsewhere, rig.tree.paths.key_dir.join("disk1.key")).unwrap();
        let before = rig.devices();
        // The link is not followed: no key opens the device.
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert!(matches!(error, DiskError::WrongPassphrase), "{error:?}");
        assert_untouched(&rig, &before);
        // With the old passphrase the link is not the temporary key either: it
        // stays, and so does the slot nobody can name.
        rig.change(Some(&old_secret(PREVIOUS)), &new_secret())
            .unwrap();
        assert!(rig.tree.paths.key_dir.join("disk1.key").is_symlink());
        assert!(elsewhere.is_file());
        let calls = rig.calls();
        assert!(calls
            .iter()
            .all(|call| !call.args().iter().any(|arg| arg.contains("disk1.key"))));
        assert!(rig.device(&by_uuid(1)).opens_with(tk()));
    }

    #[test]
    fn a_mapping_whose_key_file_name_is_not_a_valid_one_has_no_temporary_key() {
        // 61 characters and `.key` make 65: longer than a key file name may be.
        let name = "m".repeat(61);
        let table = format!("{name} UUID={} none luks\n", uuid(ROOT));
        let rig = Rig::with(
            Some(&table),
            vec![(by_uuid(ROOT), Device::with_keys(&[PREVIOUS.as_bytes()]))],
        );
        rig.install_temporary_keys(std::slice::from_ref(&name));
        // The images are never asked about a name they refuse: the call goes
        // through with the old passphrase and fails nothing.
        rig.change(Some(&old_secret(PREVIOUS)), &new_secret())
            .unwrap();
        only_new(&rig.device(&by_uuid(ROOT)));
    }

    #[test]
    fn an_old_passphrase_that_opens_nothing_changes_nothing() {
        let rig = passphrase_rig(vec![Device::with_keys(&[BYSTANDER.as_bytes()])]);
        let before = rig.devices();
        let error = rig
            .change(Some(&old_secret(PREVIOUS)), &new_secret())
            .unwrap_err();
        assert!(matches!(error, DiskError::WrongPassphrase), "{error:?}");
        assert_eq!(changing_calls(&rig.calls()), 0);
        assert_untouched(&rig, &before);
    }

    #[test]
    fn an_old_passphrase_that_opens_one_device_but_not_the_other_changes_nothing() {
        let rig = passphrase_rig(vec![
            Device::with_keys(&[PREVIOUS.as_bytes()]),
            Device::with_keys(&[BYSTANDER.as_bytes()]),
        ]);
        let before = rig.devices();
        let error = rig
            .change(Some(&old_secret(PREVIOUS)), &new_secret())
            .unwrap_err();
        assert!(matches!(error, DiskError::WrongPassphrase), "{error:?}");
        assert_eq!(changing_calls(&rig.calls()), 0);
        assert_untouched(&rig, &before);
    }

    #[test]
    fn a_volume_that_only_the_temporary_key_opens_is_refused_when_another_needs_the_phrase() {
        // Root has its temporary key; the second typed volume has none and the
        // phrase the client gives opens neither of them.
        let rig = Rig::with(
            Some(&passphrase_crypttab(2)),
            vec![
                (by_uuid(1), Device::with_keys(&[tk()])),
                (by_uuid(2), Device::with_keys(&[BYSTANDER.as_bytes()])),
            ],
        );
        rig.install_temporary_keys(&["disk1".to_owned()]);
        let before = rig.devices();
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert!(matches!(error, DiskError::WrongPassphrase), "{error:?}");
        assert_eq!(changing_calls(&rig.calls()), 0);
        assert_untouched(&rig, &before);
        assert!(rig.conf_present());
    }

    #[test]
    fn a_key_file_volume_that_nothing_old_opens_is_left_alone() {
        let rig = Rig::with(
            Some(&permanent_crypttab()),
            vec![
                (by_uuid(ROOT), Device::with_keys(&[tk()])),
                (
                    by_uuid(DATA),
                    Device::with_keys(&[BYSTANDER.as_bytes()]).with_key_file(),
                ),
            ],
        );
        rig.install_temporary_keys(&TWO_VOLUMES.map(str::to_owned));
        rig.install_permanent_key();
        let data = rig.device(&by_uuid(DATA));
        rig.change(None, &new_secret()).unwrap();
        only_new(&rig.device(&by_uuid(ROOT)));
        assert_eq!(rig.device(&by_uuid(DATA)), data);
        assert!(rig
            .calls()
            .iter()
            .all(|call| verb(call) != "luksRemoveKey" || device_of(call) != by_uuid(DATA)));
        assert_eq!(rig.stored(), Some(recorded()));
    }

    #[test]
    fn the_same_old_and_new_passphrase_is_unchanged_and_no_program_runs() {
        let rig = keyfile_rig();
        let error = rig
            .change(Some(&old_secret(NEW)), &new_secret())
            .unwrap_err();
        assert!(matches!(error, DiskError::Unchanged), "{error:?}");
        assert!(rig.all_calls().is_empty());
        assert_eq!(rig.stored(), None);
        assert!(rig.conf_present());
        assert_eq!(rig.key_files().len(), 2);
    }

    #[test]
    fn a_device_with_every_keyslot_taken_refuses_and_nothing_changes_on_any_device() {
        let rig = temporary_rig(vec![
            Device::with_keys(&[tk()]),
            Device::full_with(&[tk()], LUKS2_MAX_KEYSLOTS),
        ]);
        let before = rig.devices();
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert!(matches!(error, DiskError::NoKeyslot), "{error:?}");
        assert_eq!(changing_calls(&rig.calls()), 0);
        assert_untouched(&rig, &before);
        assert!(rig.conf_present());
    }

    #[test]
    fn a_full_device_that_already_opens_with_the_new_passphrase_needs_no_keyslot() {
        let rig = passphrase_rig(vec![Device::full_with(
            &[NEW.as_bytes()],
            LUKS2_MAX_KEYSLOTS,
        )]);
        rig.change(None, &new_secret()).unwrap();
        assert_eq!(changing_calls(&rig.calls()), 0);
        assert_eq!(rig.stored(), Some(recorded()));
    }

    #[test]
    fn a_luks1_device_is_unsupported_and_nothing_changes() {
        let rig = temporary_rig(vec![
            Device::with_keys(&[tk()]),
            Device::with_keys(&[tk()]).luks1(),
        ]);
        let before = rig.devices();
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert!(
            matches!(error, DiskError::Unsupported(Unsupported::Metadata)),
            "{error:?}"
        );
        assert_eq!(changing_calls(&rig.calls()), 0);
        assert_untouched(&rig, &before);
        assert!(rig.conf_present());
    }

    #[test]
    fn a_key_file_that_does_not_open_its_device_is_unsupported() {
        let rig = keyfile_rig();
        rig.machine
            .borrow_mut()
            .devices
            .get_mut(&by_uuid(DATA))
            .unwrap()
            .keyfile = None;
        let before = rig.devices();
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert!(
            matches!(
                error,
                DiskError::Unsupported(Unsupported::KeyFileDoesNotOpen)
            ),
            "{error:?}"
        );
        assert_eq!(changing_calls(&rig.calls()), 0);
        assert_untouched(&rig, &before);
        assert!(rig.conf_present());
    }

    #[test]
    fn a_device_that_cannot_be_examined_is_unsupported_and_nothing_else_runs() {
        // The table names a device the machine does not have.
        let rig = Rig::with(Some(&passphrase_crypttab(1)), Vec::new());
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert!(
            matches!(error, DiskError::Unsupported(Unsupported::Examination)),
            "{error:?}"
        );
        let calls = rig.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(verb(&calls[0]), "isLuks");
        assert_eq!(rig.stored(), None);
    }

    #[test]
    fn a_table_the_engine_cannot_trust_or_read_stops_before_any_program() {
        let rig = Rig::with(Some("garbage\n"), Vec::new());
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert!(
            matches!(error, DiskError::Unsupported(Unsupported::Crypttab)),
            "{error:?}"
        );
        assert!(rig.calls().is_empty());
        set_mode(&rig.tree.paths.crypttab, 0o666);
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert!(matches!(error, DiskError::File(_)), "{error:?}");
        assert!(rig.calls().is_empty());
        assert_eq!(rig.stored(), None);
    }

    #[test]
    fn a_state_lock_held_by_another_stops_the_call_before_any_program() {
        let rig = keyfile_rig();
        let store = rig.tree.open_store();
        let _held = store.lock().unwrap();
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert!(
            matches!(error, DiskError::Store(StoreError::Busy)),
            "{error:?}"
        );
        assert!(rig.all_calls().is_empty());
        assert!(rig.conf_present());
    }

    #[test]
    fn every_phase_but_fresh_is_refused_before_any_program_runs() {
        for phase in [Phase::PendingPassword, Phase::AccountReady, Phase::Done] {
            let rig = keyfile_rig();
            rig.put_state(&state_in(phase));
            let before = rig.devices();
            let error = rig.change(None, &new_secret()).unwrap_err();
            assert!(
                matches!(
                    error,
                    DiskError::Transition(TransitionError::WrongPhase { phase: found, .. })
                        if found == phase
                ),
                "{phase:?}: {error:?}"
            );
            assert!(rig.all_calls().is_empty(), "{phase:?}");
            assert_eq!(rig.devices(), before);
            assert_eq!(rig.stored(), Some(state_in(phase)));
            assert!(rig.conf_present(), "{phase:?}");
            assert_eq!(rig.key_files().len(), 2, "{phase:?}");
        }
    }

    // A call that was cut finishes from what it finds.

    #[test]
    fn a_resumed_call_finishes_devices_that_have_the_new_passphrase_without_adding_it() {
        let rig = temporary_rig(vec![
            Device::with_keys(&[NEW.as_bytes()]),
            Device::with_keys(&[tk(), NEW.as_bytes()]),
        ]);
        rig.change(None, &new_secret()).unwrap();
        only_new(&rig.device(&by_uuid(1)));
        only_new(&rig.device(&by_uuid(2)));
        let calls = rig.calls();
        assert_eq!(count_of(&calls, "luksAddKey"), 0);
        let removals: Vec<&str> = calls
            .iter()
            .filter(|call| verb(call) == "luksRemoveKey")
            .map(device_of)
            .collect();
        assert_eq!(removals, [by_uuid(2).as_str()]);
        assert_finished(&rig, "resumed");
    }

    #[test]
    fn a_resumed_call_adds_the_new_passphrase_only_where_it_is_missing() {
        let rig = temporary_rig(vec![
            Device::with_keys(&[NEW.as_bytes()]),
            Device::with_keys(&[tk()]),
        ]);
        rig.change(None, &new_secret()).unwrap();
        only_new(&rig.device(&by_uuid(1)));
        only_new(&rig.device(&by_uuid(2)));
        let calls = rig.calls();
        let additions: Vec<&str> = calls
            .iter()
            .filter(|call| verb(call) == "luksAddKey")
            .map(device_of)
            .collect();
        assert_eq!(additions, [by_uuid(2).as_str()]);
    }

    #[test]
    fn an_old_passphrase_held_in_two_keyslots_is_removed_from_both() {
        let rig = passphrase_rig(vec![Device::with_keys(&[
            PREVIOUS.as_bytes(),
            PREVIOUS.as_bytes(),
        ])]);
        rig.change(Some(&old_secret(PREVIOUS)), &new_secret())
            .unwrap();
        only_new(&rig.device(&by_uuid(1)));
        assert_eq!(count_of(&rig.calls(), "luksRemoveKey"), 2);
        assert_eq!(rig.machine.borrow().removed.len(), 2);
        rig.assert_never_refused();
    }

    #[test]
    fn an_old_passphrase_held_in_more_keyslots_than_the_bound_fails_and_keeps_the_device() {
        let rig = passphrase_rig(vec![Device::with_keys(&[PREVIOUS.as_bytes(); 5])]);
        let error = rig
            .change(Some(&old_secret(PREVIOUS)), &new_secret())
            .unwrap_err();
        assert!(matches!(error, DiskError::StillOpens), "{error:?}");
        assert_eq!(count_of(&rig.calls(), "luksRemoveKey"), MAX_REMOVALS);
        let device = rig.device(&by_uuid(1));
        assert!(device.opens_with(NEW.as_bytes()));
        assert!(device.can_be_opened());
        assert!(!rig.applied());
        rig.assert_never_refused();
    }

    #[test]
    fn a_temporary_key_held_in_two_keyslots_fails_once_and_the_next_call_finishes() {
        let rig = temporary_rig(vec![Device::with_keys(&[tk(), tk()])]);
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert!(matches!(error, DiskError::StillOpens), "{error:?}");
        assert_eq!(
            count_of(&rig.calls(), "luksRemoveKey"),
            MAX_TEMPORARY_REMOVALS
        );
        assert!(!rig.applied());
        // The new passphrase is proven, the temporary key still opens and its
        // file is still there for the next call to use.
        let device = rig.device(&by_uuid(1));
        assert!(device.opens_with(NEW.as_bytes()));
        assert!(device.opens_with(tk()));
        assert_eq!(rig.key_files(), ["disk1.key"]);
        rig.assert_safe("two keyslots");
        rig.change(None, &new_secret()).unwrap();
        assert_finished(&rig, "two keyslots, next call");
    }

    #[test]
    fn a_failed_proof_removes_only_the_keyslots_this_call_added() {
        let rig = temporary_rig(vec![
            Device::with_keys(&[tk(), NEW.as_bytes()]),
            Device::with_keys(&[tk()]),
        ]);
        rig.machine.borrow_mut().deaf_after_add = true;
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert!(
            matches!(
                error,
                DiskError::ProgramFailed {
                    program: Program::Cryptsetup,
                    code: TEST_DOES_NOT_OPEN
                }
            ),
            "{error:?}"
        );
        let first = rig.device(&by_uuid(1));
        let second = rig.device(&by_uuid(2));
        assert_eq!(first.keys, [tk().to_vec(), NEW.as_bytes().to_vec()]);
        assert_eq!(second.keys, [tk().to_vec()]);
        assert_eq!(
            rig.machine.borrow().removed,
            [(by_uuid(2), NEW.as_bytes().to_vec())]
        );
        assert_eq!(rig.stored(), None);
        // Nothing past the proof ran: the configuration and the files stay.
        assert!(rig.conf_present());
        assert_eq!(rig.key_files().len(), 2);
        rig.assert_safe("failed proof");
    }

    #[test]
    fn an_undo_that_fails_does_not_hide_the_error_that_started_it() {
        let learn = typed_rig();
        learn.machine.borrow_mut().deaf_after_add = true;
        learn.change(None, &new_secret()).unwrap_err();
        let undo = Rig::position_of(&labels(&learn), "remove");
        let rig = typed_rig();
        rig.machine.borrow_mut().deaf_after_add = true;
        rig.inject(undo, Breakdown::ExitOne);
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert!(
            matches!(
                error,
                DiskError::ProgramFailed {
                    program: Program::Cryptsetup,
                    code: TEST_DOES_NOT_OPEN
                }
            ),
            "{error:?}"
        );
        rig.assert_every_device_opens();
        assert_eq!(rig.stored(), None);
    }

    #[test]
    fn a_process_error_stops_the_call_at_once_with_no_undo() {
        let learn = temporary_rig(vec![Device::with_keys(&[tk()])]);
        learn.change(None, &new_secret()).unwrap();
        let prove = Rig::position_of(&labels(&learn), "add") + 1;
        let rig = temporary_rig(vec![Device::with_keys(&[tk()])]);
        rig.inject(prove, Breakdown::TimedOut);
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert!(
            matches!(
                error,
                DiskError::Process(ProcessError::TimedOut {
                    program: Program::Cryptsetup
                })
            ),
            "{error:?}"
        );
        assert_eq!(count_of(&rig.calls(), "luksRemoveKey"), 0);
        assert_eq!(rig.all_calls().len(), prove);
    }

    // P5: the order of the steps.

    #[test]
    fn the_steps_run_in_the_firm_order_for_a_typed_volume_and_a_key_file_volume() {
        let rig = keyfile_rig();
        rig.change(None, &new_secret()).unwrap();
        let mut expected = vec![
            "isLuks root",
            "isLuks data",
            "dump root",
            "test root with new",
            "test root with tk",
            "dump data",
            "test data with tk",
            "test data with key file",
            "add root by tk",
            "test root with new",
            "test data with key file",
        ];
        expected.extend(images_steps());
        expected.extend([
            "remove root tk",
            "test root with tk",
            "test root with new",
            "remove data tk",
            "test data with tk",
            "test data with key file",
        ]);
        assert_eq!(labels(&rig), expected);
        assert_finished(&rig, "typed root and key file data");
    }

    #[test]
    fn the_steps_run_in_the_firm_order_for_the_one_volume_the_installer_leaves() {
        let rig = installed_rig();
        rig.change(None, &new_secret()).unwrap();
        let mut expected = vec![
            "isLuks root",
            "dump root",
            "test root with new",
            "test root with tk",
            "add root by tk",
            "test root with new",
        ];
        expected.extend([
            "keymap main",
            "list main",
            "keymap lts",
            "list lts",
            "dracut main (new)",
            "keymap main (new)",
            "modules main (new)",
            "list main (new)",
            "dracut lts (new)",
            "keymap lts (new)",
            "modules lts (new)",
            "list lts (new)",
            "list main",
            "list lts",
        ]);
        expected.extend(["remove root tk", "test root with tk", "test root with new"]);
        assert_eq!(labels(&rig), expected);
        only_new(&rig.device(&by_uuid(ROOT)));
        assert_finished(&rig, "the one volume the installer leaves");
    }

    /// What the machine looked like when a line of the journal was written.
    #[derive(Debug)]
    struct Noted {
        line: String,
        /// How many programs had run.
        calls: usize,
        /// Whether the configuration that puts the keys in the images was there.
        conf: bool,
        /// The temporary key files that were there.
        key_files: Vec<String>,
        /// The last group of steps the state file said succeeded.
        progress: Option<DiskProgress>,
        /// How many keyslots each device held, in the order of its path.
        slots: Vec<usize>,
    }

    /// The call of `change_passphrase` with a journal that sees the machine as
    /// each line is written.
    fn change_noting(
        rig: &Rig,
        old: Option<&Secret>,
        new: &Secret,
    ) -> (Result<(), DiskError>, Vec<Noted>) {
        let noted = RefCell::new(Vec::new());
        let result = {
            let note = |line: &str| {
                noted.borrow_mut().push(Noted {
                    line: line.to_owned(),
                    calls: rig.runner.calls().len(),
                    conf: rig.conf_present(),
                    key_files: rig.key_files(),
                    progress: rig.progress(),
                    slots: rig.devices().values().map(Device::slots_used).collect(),
                });
            };
            let env = Env {
                note: &note,
                ..rig.tree.env(&rig.runner)
            };
            change_passphrase(&env, &rig.tree.open_store(), old, new)
        };
        (result, noted.into_inner())
    }

    fn lines_of(noted: &[Noted]) -> Vec<&str> {
        noted.iter().map(|noted| noted.line.as_str()).collect()
    }

    /// The eight lines of the journal, in the order of the steps. A harness looks
    /// for them to the letter.
    const STEP_LINES: [&str; 8] = [
        "disk step 1/8 add-passphrase started",
        "disk step 2/8 prove-passphrase started",
        "disk step 3/8 remove-boot-key-config started",
        "disk step 4/8 rebuild-images started",
        "disk step 5/8 check-images started",
        "disk step 6/8 remove-old-keys started",
        "disk step 7/8 check-removal started",
        "disk step 8/8 delete-key-files started",
    ];

    #[test]
    fn the_journal_says_each_step_once_for_the_one_volume_the_installer_leaves_and_before_its_effect(
    ) {
        let rig = installed_rig();
        let (result, noted) = change_noting(&rig, None, &new_secret());
        result.unwrap();
        assert_eq!(lines_of(&noted), STEP_LINES);
        // Calls: examine (0-3), add (4), prove (5), the images (6-19, the
        // listing again from 18), remove (20), its test (21), the proof (22).
        let calls: Vec<usize> = noted.iter().map(|noted| noted.calls).collect();
        assert_eq!(calls, [4, 5, 6, 6, 18, 20, 21, 23]);
        // The configuration goes in step 3: it is there when step 3 says it
        // begins, gone for step 4.
        let conf: Vec<bool> = noted.iter().map(|noted| noted.conf).collect();
        assert_eq!(conf, [true, true, true, false, false, false, false, false]);
        let progress: Vec<Option<DiskProgress>> =
            noted.iter().map(|noted| noted.progress).collect();
        let proved = Some(DiskProgress::PhraseProved);
        let clean = Some(DiskProgress::ImagesClean);
        assert_eq!(
            progress,
            [
                None,
                None,
                proved,
                proved,
                proved,
                clean,
                clean,
                Some(DiskProgress::KeyRemoved)
            ]
        );
        // The temporary key keeps its slot until step 6 acts, beside the new
        // passphrase from step 2 on; its file stays until step 8 acts.
        let slots: Vec<Vec<usize>> = noted.iter().map(|noted| noted.slots.clone()).collect();
        assert_eq!(slots, [[1], [2], [2], [2], [2], [2], [1], [1]]);
        assert!(noted
            .iter()
            .all(|noted| noted.key_files == ["cryptroot.key"]));
        assert!(rig.key_files().is_empty());
    }

    #[test]
    fn a_line_of_the_journal_names_no_value_no_path_and_no_name() {
        let rig = temporary_rig(vec![
            Device::with_keys(&[PREVIOUS.as_bytes(), tk()]),
            Device::with_keys(&[PREVIOUS.as_bytes()]),
        ]);
        let (result, noted) = change_noting(&rig, Some(&old_secret(PREVIOUS)), &new_secret());
        result.unwrap();
        assert!(!noted.is_empty());
        for noted in &noted {
            let line = &noted.line;
            assert!(STEP_LINES.contains(&line.as_str()), "{line}");
            assert!(line.len() <= 48, "{line}");
            assert!(
                line.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || " -/".contains(c)),
                "{line}"
            );
            for held in [
                NEW,
                PREVIOUS,
                TEMPORARY_KEY,
                "disk1",
                "disk2",
                "/dev",
                "/etc",
                ".key",
                "uuid",
            ] {
                assert!(!line.contains(held), "{line} holds {held}");
            }
        }
    }

    #[test]
    fn steps_6_and_7_repeat_for_each_key_removed_and_the_others_once() {
        // Two volumes that hold only the temporary key: one removal each.
        let rig = temporary_rig(vec![Device::with_keys(&[tk()]), Device::with_keys(&[tk()])]);
        let (result, noted) = change_noting(&rig, None, &new_secret());
        result.unwrap();
        let [one, two, three, four, five, six, seven, eight] = STEP_LINES;
        assert_eq!(
            lines_of(&noted),
            [one, two, three, four, five, six, seven, six, seven, eight]
        );
        // The old passphrase of a volume goes first, its temporary key after.
        let rig = temporary_rig(vec![
            Device::with_keys(&[PREVIOUS.as_bytes(), tk()]),
            Device::with_keys(&[PREVIOUS.as_bytes()]),
        ]);
        let (result, noted) = change_noting(&rig, Some(&old_secret(PREVIOUS)), &new_secret());
        result.unwrap();
        assert_eq!(
            lines_of(&noted),
            [one, two, three, four, five, six, seven, six, seven, six, seven, eight]
        );
    }

    #[test]
    fn a_step_that_is_not_reached_says_nothing() {
        // A rebuild refused: the call stops in step 4, the check never began.
        let rig = installed_rig();
        rig.boot.without_resume.set(true);
        let (result, noted) = change_noting(&rig, None, &new_secret());
        assert!(result.is_err());
        assert_eq!(lines_of(&noted), STEP_LINES[..4]);
        // The same new passphrase as the old one: refused before any step.
        let rig = installed_rig();
        let same = new_secret();
        let (result, noted) = change_noting(&rig, Some(&old_secret(NEW)), &same);
        assert!(matches!(result, Err(DiskError::Unchanged)));
        assert!(noted.is_empty(), "{noted:?}");
        // No encrypted volume to change: nothing to say either.
        let rig = Rig::with(Some("scratch /dev/zram0 /dev/urandom swap\n"), Vec::new());
        let (result, noted) = change_noting(&rig, None, &new_secret());
        result.unwrap();
        assert!(noted.is_empty(), "{noted:?}");
    }

    #[test]
    fn a_rebuild_that_would_lose_the_resume_module_stops_the_call_before_the_key_goes() {
        let rig = installed_rig();
        rig.boot.without_resume.set(true);
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert!(
            matches!(
                error,
                DiskError::Initramfs(InitramfsError::Unsupported(Fault::ModuleMissing))
            ),
            "{error:?}"
        );
        // The new passphrase was added and proved, and nothing was taken out:
        // the temporary key still opens the volume, its file is there, and the
        // images the machine boots from are the ones it had.
        assert_eq!(rig.progress(), Some(DiskProgress::PhraseProved));
        let root = rig.device(&by_uuid(ROOT));
        assert!(root.opens_with(tk()));
        assert!(root.opens_with(NEW.as_bytes()));
        assert_eq!(rig.key_files(), ["cryptroot.key"]);
        assert_eq!(
            fs::read(rig.main_image()).unwrap(),
            keyed_image(&files(&["cryptroot"]))
        );
        assert!(!rig.applied());
        rig.assert_safe("a rebuild without the resume module");
        // With the module back, the next call finishes the work.
        rig.boot.without_resume.set(false);
        rig.change(None, &new_secret()).unwrap();
        assert_finished(&rig, "the next call");
    }

    #[test]
    fn a_console_file_with_a_value_that_is_not_plain_stops_the_call_before_the_key_goes() {
        let rig = installed_rig();
        let console = rig.tree.paths.vconsole.clone();
        rig.tree.write_file(
            &console,
            "KEYMAP=fr\nXKBLAYOUT=fr\nXKBVARIANT=be po\n",
            0o644,
        );
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert!(
            matches!(
                error,
                DiskError::Initramfs(InitramfsError::Unsupported(Fault::Keymap))
            ),
            "{error:?}"
        );
        assert!(!format!("{error:?}{error}").contains("be po"));
        // The new passphrase was added and proved, and nothing was taken out:
        // the temporary key still opens the volume, its file is there, and the
        // images are the ones the machine had.
        assert_eq!(rig.progress(), Some(DiskProgress::PhraseProved));
        let root = rig.device(&by_uuid(ROOT));
        assert!(root.opens_with(tk()));
        assert!(root.opens_with(NEW.as_bytes()));
        assert_eq!(rig.key_files(), ["cryptroot.key"]);
        assert_eq!(
            fs::read(rig.main_image()).unwrap(),
            keyed_image(&files(&["cryptroot"]))
        );
        assert!(!rig.applied());
        rig.assert_safe("a console file that is not plain");
        // With no console file the next call finishes the work.
        fs::remove_file(&console).unwrap();
        rig.change(None, &new_secret()).unwrap();
        assert_finished(&rig, "the next call");
    }

    #[test]
    fn the_steps_run_in_the_firm_order_for_two_typed_volumes() {
        let rig = typed_rig();
        rig.change(None, &new_secret()).unwrap();
        let mut expected = vec![
            "isLuks root",
            "isLuks data",
            "dump root",
            "test root with new",
            "test root with tk",
            "dump data",
            "test data with new",
            "test data with tk",
            "add root by tk",
            "add data by tk",
            "test root with new",
            "test data with new",
        ];
        expected.extend(images_steps());
        expected.extend([
            "remove root tk",
            "test root with tk",
            "test root with new",
            "remove data tk",
            "test data with tk",
            "test data with new",
        ]);
        assert_eq!(labels(&rig), expected);
        assert_finished(&rig, "two typed volumes");
    }

    #[test]
    fn the_steps_run_in_the_firm_order_when_the_client_gives_the_old_passphrase() {
        let rig = temporary_rig(vec![
            Device::with_keys(&[PREVIOUS.as_bytes(), tk()]),
            Device::with_keys(&[PREVIOUS.as_bytes(), tk()]),
        ]);
        rig.change(Some(&old_secret(PREVIOUS)), &new_secret())
            .unwrap();
        let mut expected = vec![
            "isLuks root",
            "isLuks data",
            "dump root",
            "test root with new",
            "test root with old",
            "test root with tk",
            "dump data",
            "test data with new",
            "test data with old",
            "test data with tk",
            "add root by old",
            "add data by old",
            "test root with new",
            "test data with new",
        ];
        expected.extend(images_steps());
        expected.extend([
            "remove root old",
            "test root with old",
            "test root with new",
            "remove root tk",
            "test root with tk",
            "test root with new",
            "remove data old",
            "test data with old",
            "test data with new",
            "remove data tk",
            "test data with tk",
            "test data with new",
        ]);
        assert_eq!(labels(&rig), expected);
        assert_finished(&rig, "old passphrase and temporary keys");
    }

    #[test]
    fn the_configuration_goes_after_the_proof_and_before_the_images_and_the_files_go_last() {
        for rig in [keyfile_rig(), typed_rig()] {
            rig.change(None, &new_secret()).unwrap();
            let seen = rig.seen.borrow();
            let first_image = seen
                .iter()
                .position(|seen| seen.call.program() != Program::Cryptsetup)
                .unwrap();
            let first_removal = seen
                .iter()
                .position(|seen| verb(&seen.call) == "luksRemoveKey")
                .unwrap();
            let last_proof_before_images = seen[..first_image].last().unwrap();
            assert!(first_image < first_removal);
            for (at, call) in seen.iter().enumerate() {
                // The key files are there for every call, the last one included.
                assert_eq!(call.key_files.len(), 2, "call {at}");
                // The configuration is there until the new passphrase is proven
                // and gone for every call of the images and after them.
                assert_eq!(call.conf, at < first_image, "call {at}");
                let progress = if at < first_image {
                    None
                } else if at < first_removal {
                    Some(DiskProgress::PhraseProved)
                } else {
                    Some(DiskProgress::ImagesClean)
                };
                assert_eq!(call.progress, progress, "call {at}");
            }
            // The call that ends the proof is a test of the new passphrase or of
            // the key file; no key is removed before the images were checked.
            assert_eq!(verb(&last_proof_before_images.call), "open");
            drop(seen);
            assert!(!rig.conf_present());
            assert_eq!(rig.key_files(), Vec::<String>::new());
        }
    }

    #[test]
    fn the_progress_is_written_after_the_proof_the_images_and_the_removals() {
        let new = new_secret();
        let learn = typed_rig();
        learn.change(None, &new).unwrap();
        let learned = labels(&learn);
        // The proof is written once the images are about to be built.
        let rig = typed_rig();
        rig.boot.dracut_code.set(1);
        rig.change(None, &new).unwrap_err();
        assert_eq!(rig.progress(), Some(DiskProgress::PhraseProved));
        assert_eq!(rig.stored().map(|state| state.phase()), Some(Phase::Fresh));
        // The images are written as clean once no image lists a key.
        let rig = typed_rig();
        rig.inject(Rig::position_of(&learned, "remove"), Breakdown::ExitOne);
        rig.change(None, &new).unwrap_err();
        assert_eq!(rig.progress(), Some(DiskProgress::ImagesClean));
        // The removal is written once every old key is gone. The call is made
        // to fail at step 8, after that record is kept and with the store still
        // writable: a directory sits where a key file was, so deleting it fails.
        let rig = typed_rig();
        let victim = rig.tree.paths.key_dir.join("cryptroot.key");
        let note = {
            let victim = victim.clone();
            move |line: &'static str| {
                if line == Stage::DeleteKeyFiles.line() {
                    swap_for_a_directory(&victim);
                }
            }
        };
        let mut env = rig.tree.env(&rig.runner);
        env.note = &note;
        let result = change_passphrase(&env, &rig.tree.open_store(), None, &new);
        assert_eq!(rig.progress(), Some(DiskProgress::KeyRemoved));
        assert_cut_by_the_key_file_directory(result.unwrap_err());
        assert!(!rig.applied());
        // The failed removal does not stop the other one.
        assert!(!rig.tree.paths.key_dir.join("cryptdata.key").exists());
        // The step clears it.
        restore_the_key_file(&rig, &victim);
        rig.change(None, &new).unwrap();
        assert_eq!(rig.progress(), None);
        assert_finished(&rig, "progress");
    }

    /// Puts a non-empty directory where the key file `path` was: removing it as
    /// a file then fails with "is a directory", whoever runs the test, and the
    /// name stays in what was listed before.
    fn swap_for_a_directory(path: &Path) {
        fs::remove_file(path).unwrap();
        fs::create_dir(path).unwrap();
        fs::write(path.join("inside"), b"x").unwrap();
    }

    /// Puts the temporary key file back where [`swap_for_a_directory`] took it.
    fn restore_the_key_file(rig: &Rig, path: &Path) {
        fs::remove_file(path.join("inside")).unwrap();
        fs::remove_dir(path).unwrap();
        rig.tree.write_file(path, TEMPORARY_KEY, 0o400);
    }

    /// Asserts that `error` is the removal of a key file that failed because a
    /// directory has its name, and not a failure of the store.
    fn assert_cut_by_the_key_file_directory(error: DiskError) {
        match error {
            DiskError::File(FileError::Io { source, .. }) => {
                assert_eq!(
                    source.raw_os_error(),
                    Some(rustix::io::Errno::ISDIR.raw_os_error())
                );
            }
            other => panic!("{other:?}"),
        }
    }

    // P6: a call cut anywhere is finished by the next one.

    /// Cuts the call of `make`'s machine at every call, in every way, and
    /// checks that every volume stays open, that nothing is lost, and that the
    /// next call finishes with the end state of an uncut one.
    fn replays_after_any_cut(make: fn() -> Rig, old: Option<Secret>) {
        let new = new_secret();
        let healthy = make();
        healthy.change(old.as_ref(), &new).unwrap();
        assert_finished(&healthy, "uncut");
        let plan = labels(&healthy);
        let end = healthy.devices();
        for at in 1..=plan.len() {
            let called = &plan[at - 1];
            for how in Breakdown::ALL {
                let label = format!("call {at} ({called}), {how:?}");
                let rig = make();
                rig.inject(at, how);
                let result = rig.change(old.as_ref(), &new);
                // `isLuks` says "not LUKS" with exit code 1: the volume is
                // skipped, which is not a failure; the next call finishes it.
                let skipped = called.starts_with("isLuks") && how == Breakdown::ExitOne;
                match &result {
                    Err(_) => assert!(!rig.applied(), "{label}"),
                    Ok(()) if !skipped => assert_finished(&rig, &label),
                    Ok(()) => {}
                }
                rig.assert_safe(&label);
                rig.assert_every_device_opens();
                rig.heal();
                rig.change(old.as_ref(), &new).unwrap();
                assert_finished(&rig, &label);
                assert_eq!(rig.devices(), end, "{label}");
            }
        }
    }

    #[test]
    fn a_call_cut_at_any_call_is_finished_by_the_next_one_with_a_typed_and_a_key_file_volume() {
        replays_after_any_cut(keyfile_rig, None);
    }

    #[test]
    fn a_call_cut_at_any_call_is_finished_by_the_next_one_with_two_typed_volumes() {
        replays_after_any_cut(typed_rig, None);
    }

    #[test]
    fn a_call_cut_at_any_call_is_finished_by_the_next_one_with_the_old_passphrase_given() {
        fn two_volumes() -> Rig {
            temporary_rig(vec![
                Device::with_keys(&[PREVIOUS.as_bytes(), tk()]),
                Device::with_keys(&[PREVIOUS.as_bytes(), tk()]),
            ])
        }
        replays_after_any_cut(two_volumes, Some(old_secret(PREVIOUS)));
    }

    #[test]
    fn a_call_cut_at_any_call_is_finished_by_the_next_one_when_only_the_passphrase_is_replaced() {
        fn two_volumes() -> Rig {
            passphrase_rig(vec![
                Device::with_keys(&[PREVIOUS.as_bytes()]),
                Device::with_keys(&[PREVIOUS.as_bytes()]),
            ])
        }
        replays_after_any_cut(two_volumes, Some(old_secret(PREVIOUS)));
    }

    // A phrase typed in a call that was cut before its removals.

    /// The passphrase `text`, as the client sends a new one.
    fn secret(text: &str) -> Secret {
        Secret::new_password(Zeroizing::new(text.as_bytes().to_vec())).unwrap()
    }

    impl Rig {
        /// Makes `phrase` the key the call leaves on every device.
        fn survives(&self, phrase: &str) {
            self.machine.borrow_mut().survivor = phrase.as_bytes().to_vec();
        }
    }

    /// A machine whose two typed volumes hold the temporary key and the
    /// phrases of calls cut after their additions: [`FIRST`] on both, and
    /// [`SECOND`] too on the second.
    fn leftover_rig() -> Rig {
        temporary_rig(vec![
            Device::with_keys(&[tk(), FIRST.as_bytes()]),
            Device::with_keys(&[tk(), FIRST.as_bytes(), SECOND.as_bytes()]),
        ])
    }

    /// What must hold when a change to [`NEW`] is finished after calls that
    /// typed other phrases: [`assert_finished`], and no phrase typed before
    /// opens a device; a typed volume keeps one keyslot, [`NEW`]'s, and a
    /// volume that opens by a key file keeps its key file alone.
    fn assert_only_new_left(rig: &Rig, label: &str) {
        assert_finished(rig, label);
        for (path, device) in rig.devices() {
            for phrase in [FIRST, SECOND, BYSTANDER] {
                assert!(
                    !device.opens_with(phrase.as_bytes()),
                    "{label}: {path} keeps a phrase typed before a cut"
                );
            }
            if rig.initial[&path].keyfile.is_some() {
                assert!(device.keys.is_empty(), "{label}: {path}");
            } else {
                assert_eq!(device.keys, [NEW.as_bytes().to_vec()], "{label}: {path}");
            }
            assert_eq!(device.slots_used(), 1, "{label}: {path}");
        }
    }

    #[test]
    fn a_phrase_added_by_a_call_cut_before_its_removals_goes_when_the_next_call_types_another() {
        let first = secret(FIRST);
        let learn = typed_rig();
        learn.survives(FIRST);
        learn.change(None, &first).unwrap();
        let learned = labels(&learn);
        // The call is cut right after its last addition: the power goes while
        // the first phrase is proven.
        let after_add = learned
            .iter()
            .rposition(|label| label.starts_with("add "))
            .unwrap()
            + 2;
        let rig = typed_rig();
        rig.survives(FIRST);
        rig.inject(after_add, Breakdown::TimedOut);
        let error = rig.change(None, &first).unwrap_err();
        assert!(matches!(error, DiskError::Process(_)), "{error:?}");
        for device in rig.devices().values() {
            assert_eq!(device.keys, [tk().to_vec(), FIRST.as_bytes().to_vec()]);
        }
        // The user types another phrase on the next boot.
        rig.heal();
        rig.survives(NEW);
        let before = rig.calls().len();
        rig.change(None, &new_secret()).unwrap();
        assert_only_new_left(&rig, "another phrase after the cut");
        let second: Vec<String> = rig.calls()[before..].iter().map(label).collect();
        let kills: Vec<&String> = second
            .iter()
            .filter(|label| label.starts_with("kill"))
            .collect();
        assert_eq!(
            kills,
            ["kill root slot 1 by new", "kill data slot 1 by new"]
        );
        // The phrase typed before the cut went by its keyslot, and the
        // temporary key after it.
        let removed: Vec<(String, Vec<u8>)> = rig.machine.borrow().removed.clone();
        let root = by_uuid(ROOT);
        let data = by_uuid(DATA);
        assert_eq!(
            removed,
            [
                (root.clone(), FIRST.as_bytes().to_vec()),
                (root, tk().to_vec()),
                (data.clone(), FIRST.as_bytes().to_vec()),
                (data, tk().to_vec()),
            ]
        );
    }

    #[test]
    fn the_leftover_keyslot_calls_have_the_documented_arguments_limits_and_secrets() {
        let rig = temporary_rig(vec![Device::with_keys(&[tk(), FIRST.as_bytes()])]);
        let (result, noted) = change_noting(&rig, None, &new_secret());
        result.unwrap();
        let device = by_uuid(1);
        let device = device.as_str();
        let key_file = format!(
            "--key-file={}",
            rig.tree.paths.key_dir.join("disk1.key").display()
        );
        let new_key_file = format!("--new-keyfile={SECRET_FILE_PLACEHOLDER}");
        let test_new = [
            "open",
            "--test-passphrase",
            "--type",
            "luks",
            "--key-file=-",
            device,
        ];
        let test_key = [
            "open",
            "--test-passphrase",
            "--type",
            "luks",
            key_file.as_str(),
            device,
        ];
        let slot_key = |slot: &'static str| {
            [
                "open",
                "--test-passphrase",
                "--type",
                "luks",
                slot,
                key_file.as_str(),
                device,
            ]
        };
        let (slot_0, slot_1) = (slot_key("--key-slot=0"), slot_key("--key-slot=1"));
        let add = [
            "luksAddKey",
            "--batch-mode",
            key_file.as_str(),
            new_key_file.as_str(),
            device,
        ];
        let kill = ["luksKillSlot", "--batch-mode", "--key-file=-", device, "1"];
        let remove = ["luksRemoveKey", "--batch-mode", key_file.as_str(), device];
        let is_luks = ["isLuks", device];
        let dump = ["luksDump", "--dump-json-metadata", device];
        let new = NEW.as_bytes();
        // The leftover is found by the temporary key, which goes by its file,
        // and wiped by its number with the new phrase on a pipe; the dump says
        // it is gone and the new phrase is proven before the temporary key
        // goes.
        assert_plan(
            &rig.calls(),
            vec![
                expect(&is_luks, 10, None, vec![]),
                expect(&dump, 10, None, vec![]),
                expect(&test_new, 20, Some(new), vec![]),
                expect(&test_key, 20, None, vec![]),
                expect(&add, 45, None, vec![new]),
                expect(&test_new, 20, Some(new), vec![]),
                expect(&slot_0, 20, None, vec![]),
                expect(&slot_1, 20, None, vec![]),
                expect(&kill, 20, Some(new), vec![]),
                expect(&dump, 10, None, vec![]),
                expect(&test_new, 20, Some(new), vec![]),
                expect(&remove, 20, None, vec![]),
                expect(&test_key, 20, None, vec![]),
                expect(&test_new, 20, Some(new), vec![]),
            ],
        );
        // Steps 6 and 7 are said for the wiped keyslot and for the temporary
        // key.
        let [one, two, three, four, five, six, seven, eight] = STEP_LINES;
        assert_eq!(
            lines_of(&noted),
            [one, two, three, four, five, six, seven, six, seven, eight]
        );
        assert_only_new_left(&rig, "one leftover");
    }

    #[test]
    fn a_call_cut_at_any_call_with_another_phrase_typed_on_the_next_boot_leaves_only_that_one() {
        fn replays_with_another_phrase(make: fn() -> Rig) {
            let first = secret(FIRST);
            let healthy = make();
            healthy.survives(FIRST);
            healthy.change(None, &first).unwrap();
            let plan = labels(&healthy);
            for at in 1..=plan.len() {
                let called = &plan[at - 1];
                for how in Breakdown::ALL {
                    let label = format!("call {at} ({called}), {how:?}");
                    let rig = make();
                    rig.survives(FIRST);
                    rig.inject(at, how);
                    let result = rig.change(None, &first);
                    rig.assert_safe(&label);
                    rig.assert_every_device_opens();
                    if result.is_ok() {
                        // The step is recorded: the screen does not ask again.
                        continue;
                    }
                    rig.heal();
                    rig.survives(NEW);
                    match rig.change(None, &new_secret()) {
                        Ok(()) => {}
                        // The cut call took the temporary key out of a volume:
                        // only the first phrase opens it, and the client gives
                        // it as the old one.
                        Err(DiskError::WrongPassphrase) => {
                            rig.change(Some(&old_secret(FIRST)), &new_secret()).unwrap()
                        }
                        Err(other) => panic!("{label}: {other:?}"),
                    }
                    assert_only_new_left(&rig, &label);
                }
            }
        }
        replays_with_another_phrase(typed_rig);
        replays_with_another_phrase(keyfile_rig);
        replays_with_another_phrase(installed_rig);
    }

    #[test]
    fn a_call_cut_at_any_call_while_it_wipes_leftover_keyslots_is_finished_by_the_next_one() {
        fn with_new_already_added() -> Rig {
            temporary_rig(vec![
                Device::with_keys(&[tk(), FIRST.as_bytes(), NEW.as_bytes()]),
                Device::with_keys(&[tk(), FIRST.as_bytes(), SECOND.as_bytes()]),
            ])
        }
        for make in [leftover_rig as fn() -> Rig, with_new_already_added] {
            let healthy = make();
            healthy.change(None, &new_secret()).unwrap();
            assert_only_new_left(&healthy, "uncut");
            replays_after_any_cut(make, None);
        }
    }

    #[test]
    fn a_slot_neither_the_old_nor_the_new_passphrase_opens_stays_when_the_client_gives_the_old_one()
    {
        let with_temporary_key = temporary_rig(vec![Device::with_keys(&[
            PREVIOUS.as_bytes(),
            tk(),
            BYSTANDER.as_bytes(),
        ])]);
        let without = passphrase_rig(vec![Device::with_keys(&[
            PREVIOUS.as_bytes(),
            BYSTANDER.as_bytes(),
        ])]);
        for rig in [&with_temporary_key, &without] {
            rig.change(Some(&old_secret(PREVIOUS)), &new_secret())
                .unwrap();
            let device = rig.device(&by_uuid(1));
            assert_eq!(
                device.keys,
                [BYSTANDER.as_bytes().to_vec(), NEW.as_bytes().to_vec()]
            );
            let calls = rig.calls();
            assert_eq!(count_of(&calls, "luksKillSlot"), 0);
            assert!(calls
                .iter()
                .all(|call| call.args().iter().all(|arg| !arg.starts_with("--key-slot"))));
            assert_finished(rig, "old passphrase given");
        }
    }

    #[test]
    fn more_leftover_keyslots_than_the_bound_fail_once_with_the_temporary_key_and_the_next_call_finishes(
    ) {
        let rig = temporary_rig(vec![Device::with_keys(&[
            tk(),
            FIRST.as_bytes(),
            SECOND.as_bytes(),
            BYSTANDER.as_bytes(),
        ])]);
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert!(matches!(error, DiskError::StillOpens), "{error:?}");
        assert_eq!(count_of(&rig.calls(), "luksKillSlot"), MAX_LEFTOVERS);
        assert_eq!(count_of(&rig.calls(), "luksRemoveKey"), 0);
        // The temporary key and its file are still there for the next call,
        // and the new phrase is proven.
        let device = rig.device(&by_uuid(1));
        assert!(device.opens_with(tk()));
        assert!(device.opens_with(NEW.as_bytes()));
        assert!(device.opens_with(BYSTANDER.as_bytes()));
        assert_eq!(rig.key_files(), ["disk1.key"]);
        assert!(!rig.applied());
        rig.assert_safe("too many leftovers");
        rig.change(None, &new_secret()).unwrap();
        assert_only_new_left(&rig, "too many leftovers, next call");
    }

    #[test]
    fn a_wiped_keyslot_the_metadata_still_lists_fails_before_the_temporary_key_goes() {
        let rig = temporary_rig(vec![Device::with_keys(&[tk(), FIRST.as_bytes()])]);
        rig.machine
            .borrow_mut()
            .devices
            .get_mut(&by_uuid(1))
            .unwrap()
            .stale_removals = 1;
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert!(matches!(error, DiskError::StillOpens), "{error:?}");
        assert_eq!(count_of(&rig.calls(), "luksRemoveKey"), 0);
        assert!(rig.device(&by_uuid(1)).opens_with(tk()));
        rig.assert_safe("stale wipe");
        rig.change(None, &new_secret()).unwrap();
        assert_only_new_left(&rig, "stale wipe, next call");
    }

    #[test]
    fn the_worst_call_with_leftover_keyslots_stays_within_the_documented_time_limit() {
        let cryptsetup_limit = worst_change_seconds() - WORST_CASE_KEYED.as_secs();
        let phrases: [&[u8]; 3] = [FIRST.as_bytes(), SECOND.as_bytes(), BYSTANDER.as_bytes()];
        let shapes: Vec<Vec<&[u8]>> = vec![
            // The new phrase to add, the temporary key tested on every keyslot.
            vec![tk(), phrases[0], phrases[1]],
            vec![phrases[0], phrases[1], tk()],
            // The new phrase already there: it is tested too.
            vec![tk(), NEW.as_bytes(), phrases[0], phrases[1]],
            vec![NEW.as_bytes(), phrases[0], phrases[1], tk()],
            // More than the bound: the call fails before the temporary key.
            vec![tk(), phrases[0], phrases[1], phrases[2]],
            vec![NEW.as_bytes(), NEW.as_bytes(), phrases[0], phrases[1], tk()],
        ];
        for shape in shapes {
            let devices = (0..MAX_DEVICES)
                .map(|_| Device::with_keys(&shape))
                .collect();
            let rig = temporary_rig(devices);
            drop(rig.change(None, &new_secret()));
            let total: Duration = rig.calls().iter().map(Call::time_limit).sum();
            assert!(
                total.as_secs() <= cryptsetup_limit,
                "{} > {cryptsetup_limit}",
                total.as_secs()
            );
        }
    }

    #[test]
    fn a_keyslot_name_is_a_plain_number_below_the_bound() {
        assert_eq!(slot_number("0"), Some(0));
        assert_eq!(slot_number("31"), Some(31));
        for name in [
            "",
            "32",
            "+1",
            "-1",
            " 1",
            "1 ",
            "x",
            "1e1",
            "99999999999999999999999",
        ] {
            assert_eq!(slot_number(name), None, "{name:?}");
        }
    }

    #[test]
    fn a_cut_after_the_removals_and_before_the_files_go_leaves_files_for_the_next_call() {
        let new = new_secret();
        let rig = typed_rig();
        let learn = typed_rig();
        learn.change(None, &new).unwrap();
        let last = learn.all_calls().len();
        // The call stops after its last program, once the removals are
        // recorded and before the files go: a directory sits where the first
        // key file was, so deleting it fails; the second file goes all the
        // same.
        let victim = rig.tree.paths.key_dir.join("cryptroot.key");
        {
            let victim = victim.clone();
            rig.on_call(last, move || swap_for_a_directory(&victim));
        }
        let result = rig.change(None, &new);
        assert_eq!(rig.progress(), Some(DiskProgress::KeyRemoved));
        assert_cut_by_the_key_file_directory(result.unwrap_err());
        assert!(!rig.applied());
        // Every temporary key is gone from the devices, and the file that
        // could not go is still there, so that the probe says "closed" and
        // nothing asks the screen.
        for device in rig.devices().values() {
            assert!(!device.opens_with(tk()));
            assert!(device.opens_with(NEW.as_bytes()));
        }
        assert_eq!(rig.key_files(), ["cryptroot.key"]);
        assert!(!rig.tree.paths.key_dir.join("cryptdata.key").exists());
        // With the directory taken away, the machine is as the cut leaves it.
        restore_the_key_file(&rig, &victim);
        assert_eq!(
            probe_temporary_key(&rig.tree.env(&rig.runner), euid()).probe,
            Probe::Closed
        );
        rig.change(None, &new).unwrap();
        assert_finished(&rig, "files left");
    }

    #[test]
    fn a_cut_after_the_files_go_and_before_the_state_is_kept_replays_to_the_end() {
        let new = new_secret();
        let rig = typed_rig();
        // The state file cannot be written once step 8 begins: a directory
        // sits where its temporary file goes. The files are gone by then.
        let temp = rig.tree.paths.state_dir.join("state.json.tmp");
        let note = {
            let temp = temp.clone();
            move |line: &'static str| {
                if line == Stage::DeleteKeyFiles.line() {
                    fs::create_dir(&temp).unwrap();
                }
            }
        };
        let mut env = rig.tree.env(&rig.runner);
        env.note = &note;
        change_passphrase(&env, &rig.tree.open_store(), None, &new).unwrap_err();
        assert_eq!(rig.key_files(), Vec::<String>::new());
        assert_eq!(rig.progress(), Some(DiskProgress::KeyRemoved));
        assert!(!rig.applied());
        fs::remove_dir(&temp).unwrap();
        rig.change(None, &new).unwrap();
        assert_finished(&rig, "files gone, state not kept");
    }

    /// A key directory as a journalling file system keeps it, one cut after
    /// each move: a removal is the kernel's until the directory is flushed,
    /// and a cut leaves what the disk holds.
    struct JournalledFolder {
        /// The moves so far, one line each.
        moves: RefCell<Vec<String>>,
        /// The files the kernel finds in the directory.
        listed: RefCell<BTreeSet<String>>,
        /// The files the disk holds.
        on_disk: RefCell<BTreeSet<String>>,
        /// Whether the flush fails.
        flush_fails: bool,
        /// The file whose removal fails, if any.
        remove_fails: Option<String>,
    }

    impl JournalledFolder {
        /// A directory that holds `names`, all of them on the disk.
        fn holding(names: &[&str], flush_fails: bool) -> JournalledFolder {
            let names: BTreeSet<String> = names.iter().map(|name| (*name).to_owned()).collect();
            JournalledFolder {
                moves: RefCell::new(Vec::new()),
                listed: RefCell::new(names.clone()),
                on_disk: RefCell::new(names),
                flush_fails,
                remove_fails: None,
            }
        }
    }

    impl KeyFolder for JournalledFolder {
        fn remove(&self, name: &OsStr) -> Result<(), FileError> {
            let name = name.to_string_lossy().into_owned();
            if self.remove_fails.as_ref() == Some(&name) {
                self.moves
                    .borrow_mut()
                    .push(format!("remove {name} failed"));
                return Err(FileError::Io {
                    path: PathBuf::from("/etc/cryptsetup-keys.d").join(&name),
                    source: io::Error::from_raw_os_error(13),
                });
            }
            self.listed.borrow_mut().remove(&name);
            self.moves.borrow_mut().push(format!("remove {name}"));
            Ok(())
        }

        fn flush(&self) -> Result<(), FileError> {
            self.moves.borrow_mut().push("flush".to_owned());
            if self.flush_fails {
                return Err(FileError::Io {
                    path: PathBuf::from("/etc/cryptsetup-keys.d"),
                    source: io::Error::from_raw_os_error(5),
                });
            }
            *self.on_disk.borrow_mut() = self.listed.borrow().clone();
            Ok(())
        }
    }

    /// The temporary key files of the two volumes of the typed rig.
    fn two_key_files() -> Vec<TemporaryFile> {
        ["cryptdata", "cryptroot"]
            .map(|mapping| TemporaryFile {
                mapping: mapping.to_owned(),
                name: format!("{mapping}.key"),
                path: format!("/etc/cryptsetup-keys.d/{mapping}.key"),
            })
            .into()
    }

    #[test]
    fn the_key_directory_is_flushed_once_after_the_last_file_is_removed() {
        let folder = JournalledFolder::holding(&["cryptdata.key", "cryptroot.key"], false);
        delete_from(&folder, &two_key_files()).unwrap();
        assert_eq!(
            *folder.moves.borrow(),
            ["remove cryptdata.key", "remove cryptroot.key", "flush"]
        );
    }

    #[test]
    fn a_directory_with_no_file_to_remove_is_flushed_all_the_same() {
        // A call that was cut after its removals, which the kernel had and the
        // disk did not, finds no file to remove: the state it keeps next must
        // not run ahead of those removals.
        let folder = JournalledFolder::holding(&[], false);
        *folder.on_disk.borrow_mut() = BTreeSet::from(["cryptroot.key".to_owned()]);
        delete_from(&folder, &[]).unwrap();
        assert_eq!(*folder.moves.borrow(), ["flush"]);
        assert_eq!(*folder.on_disk.borrow(), BTreeSet::new());
    }

    #[test]
    fn a_key_directory_that_is_not_there_is_no_error_and_one_that_is_not_trusted_is_one() {
        let rig = typed_rig();
        let key_dir = rig.tree.paths.key_dir.clone();
        // Nothing to remove, as in a call that follows a cut after the removals.
        let folder = TrustedDir::open(&key_dir, euid()).unwrap();
        assert!(folder.is_some());
        delete_temporary_keys(folder.as_ref(), &[]).unwrap();
        // The directory is judged when it is opened, not when it is emptied.
        set_mode(&key_dir, 0o777);
        let error = TrustedDir::open(&key_dir, euid()).unwrap_err();
        assert!(matches!(error, FileError::Unsafe { .. }), "{error:?}");
        set_mode(&key_dir, 0o755);
        fs::remove_dir_all(&key_dir).unwrap();
        // No directory, so no volume has a key file: nothing to flush.
        let folder = TrustedDir::open(&key_dir, euid()).unwrap();
        assert!(folder.is_none());
        delete_temporary_keys(folder.as_ref(), &[]).unwrap();
        delete_temporary_keys(folder.as_ref(), &two_key_files()).unwrap();
    }

    #[test]
    fn the_key_files_are_listed_and_deleted_through_the_folder_as_it_was_opened() {
        let rig = typed_rig();
        let env = rig.tree.env(&rig.runner);
        let key_dir = rig.tree.paths.key_dir.clone();
        let kept = parse_crypttab(&temporary_key_crypttab()).unwrap();
        let folder = TrustedDir::open(&key_dir, euid()).unwrap();
        // No directory, no temporary key.
        assert!(temporary_key_files(&env, None, &kept).unwrap().is_empty());
        // The path given to the program is the one of the key directory.
        let listed = temporary_key_files(&env, folder.as_ref(), &kept).unwrap();
        let mut paths: Vec<String> = listed.iter().map(|file| file.path.clone()).collect();
        paths.sort();
        assert_eq!(
            paths,
            ["cryptdata.key", "cryptroot.key"].map(|name| key_dir.join(name).display().to_string())
        );
        // A link, and a directory, is not a key.
        let elsewhere = rig.tree.root().join("elsewhere.key");
        rig.tree
            .write_file(&elsewhere, "invented bytes of a key", 0o400);
        fs::remove_file(key_dir.join("cryptroot.key")).unwrap();
        symlink(&elsewhere, key_dir.join("cryptroot.key")).unwrap();
        fs::remove_file(key_dir.join("cryptdata.key")).unwrap();
        fs::create_dir(key_dir.join("cryptdata.key")).unwrap();
        assert!(temporary_key_files(&env, folder.as_ref(), &kept)
            .unwrap()
            .is_empty());
        // The directory is the one that was opened, whatever the path says now.
        fs::remove_file(key_dir.join("cryptroot.key")).unwrap();
        fs::remove_dir(key_dir.join("cryptdata.key")).unwrap();
        for name in ["cryptdata.key", "cryptroot.key"] {
            rig.tree
                .write_file(&key_dir.join(name), TEMPORARY_KEY, 0o400);
        }
        let moved = rig.tree.root().join("moved-keys");
        fs::rename(&key_dir, &moved).unwrap();
        fs::create_dir(&key_dir).unwrap();
        set_mode(&key_dir, 0o755);
        let listed = temporary_key_files(&env, folder.as_ref(), &kept).unwrap();
        assert_eq!(listed.len(), 2);
        delete_temporary_keys(folder.as_ref(), &listed).unwrap();
        assert_eq!(key_files(&moved), Vec::<String>::new());
        assert!(elsewhere.is_file());
    }

    #[test]
    fn a_cut_right_after_the_state_is_kept_finds_no_key_file_on_the_disk() {
        // The state that says the passphrase is applied is written as soon as
        // `delete_from` returns: what the disk holds at that moment is what a
        // cut leaves.
        let folder = JournalledFolder::holding(&["cryptdata.key", "cryptroot.key"], false);
        delete_from(&folder, &two_key_files()).unwrap();
        assert_eq!(*folder.on_disk.borrow(), BTreeSet::new());
    }

    #[test]
    fn the_key_directory_model_catches_the_removals_with_no_flush() {
        // The order before the fix: only the removals. The state is kept next,
        // and the disk still holds both files.
        let folder = JournalledFolder::holding(&["cryptdata.key", "cryptroot.key"], false);
        for file in two_key_files() {
            folder.remove(OsStr::new(&file.name)).unwrap();
        }
        assert_eq!(*folder.listed.borrow(), BTreeSet::new());
        assert_eq!(
            *folder.on_disk.borrow(),
            BTreeSet::from(["cryptdata.key".to_owned(), "cryptroot.key".to_owned()])
        );
    }

    #[test]
    fn a_removal_that_fails_does_not_stop_the_others_and_the_flush_still_runs() {
        let mut folder = JournalledFolder::holding(&["cryptdata.key", "cryptroot.key"], false);
        folder.remove_fails = Some("cryptdata.key".to_owned());
        let error = delete_from(&folder, &two_key_files()).unwrap_err();
        assert!(matches!(error, FileError::Io { .. }), "{error:?}");
        assert_eq!(
            *folder.moves.borrow(),
            [
                "remove cryptdata.key failed",
                "remove cryptroot.key",
                "flush"
            ]
        );
        // The file that could go is gone from the disk too.
        assert_eq!(
            *folder.on_disk.borrow(),
            BTreeSet::from(["cryptdata.key".to_owned()])
        );
    }

    #[test]
    fn the_first_failed_removal_is_the_error_even_when_the_flush_fails_too() {
        let mut folder = JournalledFolder::holding(&["cryptdata.key", "cryptroot.key"], true);
        folder.remove_fails = Some("cryptdata.key".to_owned());
        let error = delete_from(&folder, &two_key_files()).unwrap_err();
        match error {
            FileError::Io { path, .. } => {
                assert_eq!(path, PathBuf::from("/etc/cryptsetup-keys.d/cryptdata.key"));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            folder.moves.borrow().last().map(String::as_str),
            Some("flush")
        );
    }

    #[test]
    fn a_flush_that_fails_is_an_error_of_the_deletion() {
        let folder = JournalledFolder::holding(&["cryptdata.key", "cryptroot.key"], true);
        let error = delete_from(&folder, &two_key_files()).unwrap_err();
        assert!(matches!(error, FileError::Io { .. }), "{error:?}");
    }

    #[test]
    fn a_configuration_that_cannot_be_removed_stops_the_call_before_the_images_and_the_removals() {
        let new = new_secret();
        // A directory in place of the configuration.
        let rig = typed_rig();
        fs::remove_file(&rig.tree.paths.dracut_key_conf).unwrap();
        fs::create_dir(&rig.tree.paths.dracut_key_conf).unwrap();
        let error = rig.change(None, &new).unwrap_err();
        assert!(matches!(error, DiskError::File(_)), "{error:?}");
        assert_eq!(rig.progress(), Some(DiskProgress::PhraseProved));
        assert!(rig
            .all_calls()
            .iter()
            .all(|call| call.program() == Program::Cryptsetup));
        assert_eq!(count_of(&rig.calls(), "luksRemoveKey"), 0);
        rig.assert_safe("configuration is a directory");
        // A directory that the engine does not trust.
        let rig = typed_rig();
        let conf_dir = rig.tree.paths.dracut_key_conf.parent().unwrap().to_owned();
        set_mode(&conf_dir, 0o777);
        let error = rig.change(None, &new).unwrap_err();
        assert!(matches!(error, DiskError::File(_)), "{error:?}");
        assert!(rig.conf_present());
        assert_eq!(count_of(&rig.calls(), "luksRemoveKey"), 0);
        // Once it is trusted again the next call finishes.
        set_mode(&conf_dir, 0o755);
        rig.change(None, &new).unwrap();
        assert_finished(&rig, "configuration directory");
    }

    #[test]
    fn a_key_directory_the_engine_refuses_stops_the_call_before_any_key_changes() {
        let new = new_secret();
        for how in ["open to others", "a link"] {
            let rig = typed_rig();
            let key_dir = rig.tree.paths.key_dir.clone();
            if how == "a link" {
                let real = rig.tree.root().join("real-keys");
                fs::rename(&key_dir, &real).unwrap();
                symlink(&real, &key_dir).unwrap();
            } else {
                set_mode(&key_dir, 0o777);
            }
            let before = rig.devices();
            let error = rig.change(None, &new).unwrap_err();
            assert!(
                matches!(error, DiskError::File(FileError::Unsafe { .. })),
                "{how}: {error:?}"
            );
            // Only the examination of the table ran: no key was tested, added
            // or removed, and no image was read or built.
            assert!(
                rig.all_calls()
                    .iter()
                    .all(|call| call.program() == Program::Cryptsetup && verb(call) == "isLuks"),
                "{how}: {:?}",
                labels(&rig)
            );
            assert_untouched(&rig, &before);
            assert_eq!(rig.progress(), None, "{how}");
            assert_eq!(rig.key_files(), ["cryptdata.key", "cryptroot.key"], "{how}");
            assert!(rig.conf_present(), "{how}");
            assert!(!rig.listed_in_images().is_empty(), "{how}");
        }
    }

    #[test]
    fn a_refused_key_directory_leaves_the_disk_exactly_as_it_was() {
        let rig = typed_rig();
        set_mode(&rig.tree.paths.key_dir, 0o777);
        let before = rig.devices();
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert!(
            matches!(error, DiskError::File(FileError::Unsafe { .. })),
            "{error:?}"
        );
        // Every old keyslot is still there: no call touched one, and each
        // device still opens with the temporary key and not with the new
        // passphrase.
        assert_eq!(changing_calls(&rig.calls()), 0);
        assert_eq!(rig.devices(), before);
        for device in rig.devices().values() {
            assert!(device.opens_with(tk()));
            assert!(!device.opens_with(NEW.as_bytes()));
        }
        // The state says nothing was done.
        assert_eq!(rig.progress(), None);
        assert!(!rig.applied());
        // The passphrase screen is still asked for, and still mandatory.
        let state = rig.stored().unwrap_or_else(State::fresh);
        let env = rig.tree.env(&rig.runner);
        let store = rig.tree.open_store();
        assert!(passphrase_pending(&env, store.owner(), &state));
        assert_eq!(disk_need(&env, &store, &state).need, DiskNeed::Needed);
    }

    #[test]
    fn a_key_directory_that_turns_untrusted_after_the_call_opened_it_does_not_stop_the_call() {
        let new = new_secret();
        let learn = typed_rig();
        learn.change(None, &new).unwrap();
        // The directory is checked once, at the start, and held by its
        // descriptor from then on: a change of its mode in the middle of the
        // call is not looked at again.
        let rig = typed_rig();
        let key_dir = rig.tree.paths.key_dir.clone();
        rig.on_call(learn.all_calls().len(), move || set_mode(&key_dir, 0o777));
        rig.change(None, &new).unwrap();
        assert_finished(&rig, "directory turned after it was opened");
    }

    #[test]
    fn a_configuration_that_is_not_there_is_nothing_to_remove() {
        let rig = typed_rig();
        fs::remove_file(&rig.tree.paths.dracut_key_conf).unwrap();
        rig.change(None, &new_secret()).unwrap();
        assert_finished(&rig, "no configuration");
        // A missing directory of configurations is nothing either.
        let rig = typed_rig();
        fs::remove_dir_all(rig.tree.paths.dracut_key_conf.parent().unwrap()).unwrap();
        rig.change(None, &new_secret()).unwrap();
        assert_finished(&rig, "no configuration directory");
    }
    // P7: the initramfs images carry the console keymap and list no
    // temporary key before any old key goes.

    #[test]
    fn a_stale_main_image_is_rebuilt_after_the_proof_and_before_the_first_old_key_goes() {
        let rig = passphrase_rig(vec![Device::with_keys(&[PREVIOUS.as_bytes()])]);
        rig.make_stale(rig.main_image());
        rig.change(Some(&old_secret(PREVIOUS)), &new_secret())
            .unwrap();
        let calls = rig.all_calls();
        let rebuilds: Vec<usize> = (0..calls.len())
            .filter(|at| calls[*at].program() == Program::Dracut)
            .collect();
        assert_eq!(rebuilds.len(), 1);
        let rebuild = rebuilds[0];
        let first_add = calls
            .iter()
            .position(|call| verb(call) == "luksAddKey")
            .unwrap();
        let first_removal = calls
            .iter()
            .position(|call| verb(call) == "luksRemoveKey")
            .unwrap();
        assert!(
            first_add < rebuild,
            "the images were built before the proof"
        );
        assert!(rebuild < first_removal, "an old key went before the images");
        let proof = calls[..rebuild]
            .iter()
            .rposition(|call| call.program() == Program::Cryptsetup)
            .unwrap();
        assert!(proof > first_add);
        let expected = [
            "--force".to_owned(),
            "--hostonly".to_owned(),
            "--kver".to_owned(),
            FIXTURE_KVER.to_owned(),
            format!("{}{NEW_IMAGE_SUFFIX}", rig.main_image().display()),
        ];
        assert_eq!(calls[rebuild].args(), expected);
        assert_eq!(fs::read(rig.main_image()).unwrap(), REBUILT_IMAGE);
        assert_ne!(fs::read(rig.lts_image()).unwrap(), REBUILT_IMAGE);
        only_new(&rig.device(&by_uuid(1)));
        assert_eq!(rig.stored(), Some(recorded()));
    }

    #[test]
    fn current_images_that_list_no_key_are_not_rebuilt() {
        let rig = passphrase_rig(vec![Device::with_keys(&[PREVIOUS.as_bytes()])]);
        rig.change(Some(&old_secret(PREVIOUS)), &new_secret())
            .unwrap();
        let calls = rig.all_calls();
        assert!(calls.iter().any(|call| call.program() == Program::Lsinitrd));
        assert!(calls.iter().all(|call| call.program() != Program::Dracut));
    }

    #[test]
    fn an_image_that_lists_a_temporary_key_is_rebuilt_even_when_its_keymap_is_current() {
        let rig = keyfile_rig();
        rig.change(None, &new_secret()).unwrap();
        let dracuts = |rig: &Rig| {
            rig.all_calls()
                .iter()
                .filter(|call| call.program() == Program::Dracut)
                .count()
        };
        assert_eq!(dracuts(&rig), 2);
        assert_eq!(fs::read(rig.main_image()).unwrap(), REBUILT_IMAGE);
        assert_eq!(fs::read(rig.lts_image()).unwrap(), REBUILT_IMAGE);
        // Only the image that lists a key is rebuilt.
        let rig = keyfile_rig();
        rig.write_unmanaged_image("initramfs-linux-lts.img", &[]);
        rig.change(None, &new_secret()).unwrap();
        assert_eq!(dracuts(&rig), 1);
        assert_eq!(fs::read(rig.main_image()).unwrap(), REBUILT_IMAGE);
        assert_eq!(fs::read(rig.lts_image()).unwrap(), PLAIN_IMAGE);
    }

    /// The error a call must end with when an image still lists a key.
    fn assert_key_still_in_image(rig: &Rig, error: &DiskError) {
        assert!(
            matches!(error, DiskError::Initramfs(InitramfsError::KeyStillInImage)),
            "{error:?}"
        );
        // The new passphrase is proven and nothing old went: both keys open.
        assert_eq!(count_of(&rig.calls(), "luksRemoveKey"), 0);
        for device in rig.devices().values() {
            assert!(device.opens_with(NEW.as_bytes()));
            assert!(device.opens_with(tk()));
        }
        assert_eq!(rig.progress(), Some(DiskProgress::PhraseProved));
        assert!(!rig.applied());
        assert_eq!(rig.key_files(), ["cryptdata.key", "cryptroot.key"]);
        rig.assert_safe("a key still in an image");
    }

    #[test]
    fn an_image_that_still_lists_a_key_after_its_rebuild_stops_the_call_before_any_key_goes() {
        let rig = typed_rig();
        // Another configuration puts the keys in the images: the configuration
        // of the installer is gone and the new image still lists them.
        rig.boot.keyed_always.set(true);
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert_key_still_in_image(&rig, &error);
        assert!(!rig.conf_present());
        // The live images were not replaced by an image that holds a key.
        assert!(!rig.listed_in_images().is_empty());
        assert_eq!(
            fs::read(rig.main_image()).unwrap(),
            keyed_image(&files(&["cryptroot", "cryptdata"]))
        );
        rig.boot.keyed_always.set(false);
        rig.change(None, &new_secret()).unwrap();
        assert_finished(&rig, "the next call");
    }

    #[test]
    fn an_unmanaged_image_that_lists_a_temporary_key_fails_the_call_before_any_key_goes() {
        let rig = typed_rig();
        let other = rig.write_unmanaged_image("initramfs-custom.img", &["cryptdata.key"]);
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert_key_still_in_image(&rig, &error);
        // The engine does not know its kernel: it is left as it was.
        assert_eq!(
            fs::read(&other).unwrap(),
            keyed_image(&files(&["cryptdata"]))
        );
        assert!(rig
            .all_calls()
            .iter()
            .all(|call| call.program() != Program::Dracut
                || !call.args().iter().any(|arg| arg.contains("custom"))));
        // Once the image is gone the next call finishes.
        fs::remove_file(&other).unwrap();
        rig.change(None, &new_secret()).unwrap();
        assert_finished(&rig, "the next call");
    }

    #[test]
    fn an_unmanaged_image_that_lists_no_key_is_listed_and_left_alone() {
        let rig = typed_rig();
        let other = rig.write_unmanaged_image("initramfs-fallback.img", &[]);
        rig.change(None, &new_secret()).unwrap();
        assert_eq!(fs::read(&other).unwrap(), PLAIN_IMAGE);
        assert!(labels(&rig).contains(&"list initramfs-fallback.img".to_owned()));
        assert_finished(&rig, "an unmanaged image");
    }

    #[test]
    fn the_recovery_directory_is_never_read_or_written() {
        let rig = typed_rig();
        let recovery = rig.tree.paths.boot.join("recovery");
        fs::create_dir_all(&recovery).unwrap();
        let image = recovery.join("initramfs-linux.img");
        let content = keyed_image(&files(&["cryptroot", "cryptdata"]));
        fs::write(&image, &content).unwrap();
        rig.change(None, &new_secret()).unwrap();
        assert_eq!(fs::read(&image).unwrap(), content);
        assert!(rig
            .all_calls()
            .iter()
            .all(|call| call.args().iter().all(|arg| !arg.contains("recovery"))));
        assert_eq!(rig.key_files(), Vec::<String>::new());
    }

    #[test]
    fn an_image_that_lists_the_key_file_a_volume_keeps_is_not_a_failure() {
        let rig = own_key_rig();
        rig.write_unmanaged_image("initramfs-own.img", &["cryptdata.key"]);
        rig.change(None, &new_secret()).unwrap();
        assert!(rig.tree.paths.key_dir.join("cryptdata.key").is_file());
        assert_eq!(rig.stored(), Some(recorded()));
    }

    #[test]
    fn a_call_a_check_refuses_makes_no_call_to_the_initramfs_tools_and_removes_no_file() {
        let wrong = passphrase_rig(vec![Device::with_keys(&[BYSTANDER.as_bytes()])]);
        let full = passphrase_rig(vec![Device::full_with(&[PREVIOUS.as_bytes()], 32)]);
        let luks1 = passphrase_rig(vec![Device::with_keys(&[PREVIOUS.as_bytes()]).luks1()]);
        let same = passphrase_rig(vec![Device::with_keys(&[PREVIOUS.as_bytes()])]);
        let temporary = temporary_rig(vec![Device::with_keys(&[BYSTANDER.as_bytes()])]);
        let refused = [
            (wrong, Some(old_secret(PREVIOUS))),
            (full, Some(old_secret(PREVIOUS))),
            (luks1, Some(old_secret(PREVIOUS))),
            (same, Some(old_secret(NEW))),
            (temporary, None),
        ];
        for (rig, old) in &refused {
            rig.make_stale(rig.main_image());
            let before = fs::read(rig.main_image()).unwrap();
            let error = rig.change(old.as_ref(), &new_secret()).unwrap_err();
            assert!(
                matches!(
                    error,
                    DiskError::WrongPassphrase
                        | DiskError::NoKeyslot
                        | DiskError::Unsupported(_)
                        | DiskError::Unchanged
                ),
                "{error:?}"
            );
            assert!(
                rig.all_calls()
                    .iter()
                    .all(|call| call.program() == Program::Cryptsetup),
                "{error:?}"
            );
            assert_eq!(fs::read(rig.main_image()).unwrap(), before);
            assert_eq!(rig.stored(), None);
            assert_eq!(!rig.installed.borrow().is_empty(), rig.conf_present());
            assert_eq!(rig.key_files().len(), rig.installed.borrow().len());
        }
    }

    #[test]
    fn an_image_that_cannot_be_made_right_removes_no_old_key_and_the_next_call_finishes() {
        let rig = typed_rig();
        rig.make_stale(rig.main_image());
        let image = fs::read(rig.main_image()).unwrap();
        // No kernel is installed: the images cannot be built.
        rig.remove_kernels();
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert!(matches!(error, DiskError::Initramfs(_)), "{error:?}");
        assert_eq!(count_of(&rig.calls(), "luksRemoveKey"), 0);
        assert_eq!(fs::read(rig.main_image()).unwrap(), image);
        assert_eq!(rig.progress(), Some(DiskProgress::PhraseProved));
        assert!(!rig.applied());
        for device in rig.devices().values() {
            assert!(device.opens_with(NEW.as_bytes()));
            assert!(device.opens_with(tk()));
        }
        // The kernels are there but `dracut` fails.
        write_kernel(&rig.tree);
        rig.boot.dracut_code.set(1);
        let error = rig.change(None, &new_secret()).unwrap_err();
        assert!(
            matches!(
                error,
                DiskError::Initramfs(InitramfsError::ProgramFailed {
                    program: Program::Dracut,
                    code: 1
                })
            ),
            "{error:?}"
        );
        assert_eq!(count_of(&rig.calls(), "luksRemoveKey"), 0);
        assert_eq!(fs::read(rig.main_image()).unwrap(), image);
        rig.assert_safe("dracut fails");
        // The next call, with a working `dracut`, finishes the job.
        rig.boot.dracut_code.set(EXIT_OK);
        rig.change(None, &new_secret()).unwrap();
        assert_eq!(fs::read(rig.main_image()).unwrap(), REBUILT_IMAGE);
        assert_finished(&rig, "dracut works");
    }

    #[test]
    fn a_failure_after_the_images_were_rebuilt_keeps_them() {
        let learn = typed_rig();
        learn.change(None, &new_secret()).unwrap();
        let first_removal = Rig::position_of(&labels(&learn), "remove");
        let rig = typed_rig();
        rig.inject(first_removal, Breakdown::ExitOne);
        rig.change(None, &new_secret()).unwrap_err();
        assert_eq!(fs::read(rig.main_image()).unwrap(), REBUILT_IMAGE);
        assert_eq!(rig.listed_in_images(), Vec::<String>::new());
        rig.assert_every_device_opens();
        // The images are current now: the next call rebuilds nothing.
        rig.heal();
        rig.change(None, &new_secret()).unwrap();
        let rebuilds = rig
            .all_calls()
            .iter()
            .filter(|call| call.program() == Program::Dracut)
            .count();
        assert_eq!(rebuilds, 2);
    }

    #[test]
    fn a_table_with_no_passphrase_volume_and_no_temporary_key_makes_no_call_to_the_initramfs_tools()
    {
        let key_file_only = format!("cryptdata UUID={} {KEY_FILE_PATH} luks\n", uuid(DATA));
        let keyed = Rig::with(
            Some(&key_file_only),
            vec![(
                by_uuid(DATA),
                Device::with_keys(&[BYSTANDER.as_bytes()]).with_key_file(),
            )],
        );
        let none = Rig::with(None, Vec::new());
        for rig in [&keyed, &none] {
            rig.make_stale(rig.main_image());
            rig.change(None, &new_secret()).unwrap();
            assert!(rig
                .all_calls()
                .iter()
                .all(|call| call.program() == Program::Cryptsetup));
            assert_eq!(rig.stored(), Some(recorded()));
        }
    }

    // P8: no secret outside the pipes that must carry one.

    /// The secrets of the tests: no call, no error and no note may show one.
    const SECRETS: [&str; 6] = [NEW, PREVIOUS, BYSTANDER, FIRST, SECOND, TEMPORARY_KEY];

    #[test]
    fn no_call_shows_a_passphrase_and_every_secret_is_where_it_belongs() {
        let keyfile = keyfile_rig();
        keyfile.change(None, &new_secret()).unwrap();
        let given = temporary_rig(vec![
            Device::with_keys(&[PREVIOUS.as_bytes(), tk()]),
            Device::with_keys(&[PREVIOUS.as_bytes(), tk()]),
        ]);
        given
            .change(Some(&old_secret(PREVIOUS)), &new_secret())
            .unwrap();
        let undone = typed_rig();
        undone.machine.borrow_mut().deaf_after_add = true;
        undone.change(None, &new_secret()).unwrap_err();
        let leftover = leftover_rig();
        leftover.change(None, &new_secret()).unwrap();
        assert_eq!(count_of(&leftover.calls(), "luksKillSlot"), 3);
        for rig in [&keyfile, &given, &undone, &leftover] {
            for call in rig.all_calls() {
                let text = format!("{call:?}");
                for secret in SECRETS {
                    assert!(!text.contains(secret), "{text}");
                    assert!(call.args().iter().all(|arg| !arg.contains(secret)));
                }
                let on_stdin = call.stdin_secret().map(SecretBytes::expose);
                let reads_stdin = call.args().iter().any(|arg| arg == "--key-file=-");
                // A secret is on standard input exactly when an argument says
                // the key is there, and nothing else has one.
                assert_eq!(on_stdin.is_some(), reads_stdin, "{text}");
                match (call.program(), verb(&call)) {
                    (Program::Cryptsetup, "luksAddKey") => {
                        let files = call.secret_files();
                        assert_eq!(files.len(), 1);
                        assert_eq!(files[0].expose(), NEW.as_bytes());
                        assert!(on_stdin.is_none_or(|key| key == PREVIOUS.as_bytes()));
                    }
                    (Program::Cryptsetup, "luksRemoveKey") => {
                        assert!(call.secret_files().is_empty());
                        // A removal has the key it removes on standard input:
                        // the old passphrase, or the new one to undo an add.
                        assert!(on_stdin.is_none_or(|key| {
                            key == PREVIOUS.as_bytes() || key == NEW.as_bytes()
                        }));
                    }
                    (Program::Cryptsetup, "luksKillSlot") => {
                        assert!(call.secret_files().is_empty());
                        // A keyslot is wiped with the new passphrase, which
                        // stays, on standard input.
                        assert_eq!(on_stdin, Some(NEW.as_bytes()), "{text}");
                    }
                    (Program::Cryptsetup, "open") => {
                        assert!(call.secret_files().is_empty());
                        assert!(on_stdin.is_none_or(|key| {
                            key == PREVIOUS.as_bytes() || key == NEW.as_bytes()
                        }));
                    }
                    _ => assert!(call.secret_files().is_empty(), "{text}"),
                }
            }
        }
        // The temporary key goes by the path of its file, and never by a pipe.
        let key_dir = keyfile.tree.paths.key_dir.display().to_string();
        assert!(keyfile.calls().iter().any(|call| call
            .args()
            .iter()
            .any(|arg| arg.starts_with(&format!("--key-file={key_dir}/")))));
        for call in keyfile.all_calls() {
            assert_ne!(call.stdin_secret().map(SecretBytes::expose), Some(tk()));
        }
    }

    #[test]
    fn an_error_never_holds_a_passphrase_a_device_or_a_line_of_the_table() {
        let mut forbidden: Vec<&str> = SECRETS.to_vec();
        forbidden.extend([
            "/dev/",
            "by-uuid",
            "cryptroot",
            "cryptdata",
            "cryptsetup-keys",
            "0000-4000",
            ".key",
            "dracut",
        ]);
        let luks1 = passphrase_rig(vec![Device::with_keys(&[PREVIOUS.as_bytes()]).luks1()]);
        let unknown = Rig::with(Some(&passphrase_crypttab(1)), Vec::new());
        let wrong = passphrase_rig(vec![Device::with_keys(&[BYSTANDER.as_bytes()])]);
        let full = passphrase_rig(vec![Device::full_with(&[PREVIOUS.as_bytes()], 32)]);
        let broken = Rig::with(Some("cryptroot UUID=x /secret/keyfile\n"), Vec::new());
        let failing = passphrase_rig(vec![Device::with_keys(&[PREVIOUS.as_bytes()])]);
        failing.inject(5, Breakdown::ExitOne);
        let timing = passphrase_rig(vec![Device::with_keys(&[PREVIOUS.as_bytes()])]);
        timing.inject(3, Breakdown::TimedOut);
        let previous = old_secret(PREVIOUS);
        let holding = typed_rig();
        let held = holding.write_unmanaged_image("initramfs-custom.img", &["cryptroot.key"]);
        let slow = temporary_rig(vec![Device::with_keys(&[tk(), tk()])]);
        let mut errors = vec![
            luks1.change(Some(&previous), &new_secret()).unwrap_err(),
            unknown.change(Some(&previous), &new_secret()).unwrap_err(),
            wrong.change(Some(&previous), &new_secret()).unwrap_err(),
            full.change(Some(&previous), &new_secret()).unwrap_err(),
            broken.change(Some(&previous), &new_secret()).unwrap_err(),
            failing.change(Some(&previous), &new_secret()).unwrap_err(),
            timing.change(Some(&previous), &new_secret()).unwrap_err(),
            luks1
                .change(Some(&old_secret(NEW)), &new_secret())
                .unwrap_err(),
            holding.change(None, &new_secret()).unwrap_err(),
            slow.change(None, &new_secret()).unwrap_err(),
            DiskError::Transition(TransitionError::WrongPhase {
                op: Op::ChangePassphrase,
                phase: Phase::Done,
            }),
            DiskError::Store(StoreError::Busy),
        ];
        assert!(held.is_file());
        errors.extend(Unsupported::ALL.map(DiskError::Unsupported));
        for error in &errors {
            for text in [error.to_string(), format!("{error:?}")] {
                for value in forbidden.iter() {
                    assert!(!text.contains(value), "{value}: {text}");
                }
            }
        }
        // An error that wraps a failure of a file names the path in its debug
        // form only: the message does not.
        let unreadable = Rig::with(Some("x\n"), Vec::new());
        set_mode(&unreadable.tree.paths.crypttab, 0o666);
        let untrusted_conf = typed_rig();
        set_mode(
            untrusted_conf.tree.paths.dracut_key_conf.parent().unwrap(),
            0o777,
        );
        let untrusted_keys = typed_rig();
        set_mode(&untrusted_keys.tree.paths.key_dir, 0o777);
        let root = unreadable.tree.root().to_str().unwrap().to_owned();
        for rig in [&unreadable, &untrusted_conf, &untrusted_keys] {
            let error = rig.change(None, &new_secret()).unwrap_err();
            assert!(matches!(error, DiskError::File(_)), "{error:?}");
            let text = error.to_string();
            assert!(!text.contains(&root), "{text}");
            assert!(!text.contains(rig.tree.root().to_str().unwrap()), "{text}");
            for value in forbidden.iter() {
                assert!(!text.contains(value), "{value}: {text}");
            }
        }
        // The messages of the two errors that name a program or a reason.
        let key_in_image = DiskError::Initramfs(InitramfsError::KeyStillInImage);
        assert!(!key_in_image.to_string().contains("key file"));
    }

    // P9: the time limit of the call.

    /// The time the programs of the worst call take together, in seconds, as
    /// the document derives it: three volumes, each examined, added to and
    /// proven, and each losing a phrase held in the most keyslots the engine
    /// removes and a temporary key; and the images at their worst.
    fn worst_change_seconds() -> u64 {
        let seconds = |time: Duration| time.as_secs();
        let test = seconds(TEST_TIMEOUT);
        let examination = seconds(ISLUKS_TIMEOUT) + seconds(DUMP_TIMEOUT) + 3 * test;
        let removal = seconds(REMOVE_TIMEOUT) + test;
        let removals =
            MAX_REMOVALS as u64 * removal + test + MAX_TEMPORARY_REMOVALS as u64 * removal + test;
        let per_volume = examination + seconds(ADD_TIMEOUT) + test + removals;
        MAX_DEVICES as u64 * per_volume + seconds(WORST_CASE_KEYED)
    }

    #[test]
    fn the_worst_change_adds_up_to_the_documented_time_limit() {
        let devices: Vec<Device> = (0..MAX_DEVICES)
            .map(|_| {
                let mut device =
                    Device::full_with(&[PREVIOUS.as_bytes(), tk()], LUKS2_MAX_KEYSLOTS - 1);
                device.stale_removals = MAX_REMOVALS - 1;
                device
            })
            .collect();
        let rig = temporary_rig(devices);
        // Every unmanaged image the engine lists.
        for number in 0..crate::initramfs::MAX_UNMANAGED_IMAGES {
            rig.write_unmanaged_image(&format!("initramfs-extra-{number}.img"), &[]);
        }
        // The worst path is a given old passphrase, with the temporary key
        // still in every volume and in both images: both are read, listed,
        // built, read again and listed again.
        rig.change(Some(&old_secret(PREVIOUS)), &new_secret())
            .unwrap();
        let calls = rig.all_calls();
        assert_eq!(
            count_of(&rig.calls(), "luksRemoveKey"),
            MAX_DEVICES * (MAX_REMOVALS + MAX_TEMPORARY_REMOVALS)
        );
        assert_eq!(
            calls
                .iter()
                .filter(|call| call.program() == Program::Dracut)
                .count(),
            2
        );
        let total: Duration = calls.iter().map(Call::time_limit).sum();
        assert_eq!(total.as_secs(), worst_change_seconds());
        let documented = crate::protocol_doc::seconds("`change_passphrase`");
        assert_eq!(
            documented,
            worst_change_seconds() + crate::protocol_doc::MARGIN.as_secs()
        );
        assert_finished(&rig, "the worst call");
    }
    // The sweep of the temporary keys a cut call left behind.

    /// Sweeps the machine of `rig`: no program is meant to run for it.
    fn sweep(rig: &Rig) -> Vec<String> {
        let notes = remove_temporary_keys(&rig.tree.env(&rig.runner), euid());
        assert!(rig.all_calls().is_empty());
        notes
    }

    #[test]
    fn the_sweep_removes_the_temporary_key_file_of_every_volume_and_nothing_else() {
        let rig = keyfile_rig();
        let other = rig.tree.paths.key_dir.join("backup.key");
        rig.tree
            .write_file(&other, "invented bytes of another key", 0o400);
        let notes = sweep(&rig);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(rig.key_files(), ["backup.key"]);
        assert!(rig.tree.paths.key_dir.join(PERMANENT_KEY_NAME).is_file());
        // The configuration and the images are not the sweep's business.
        assert!(rig.conf_present());
        assert!(!rig.listed_in_images().is_empty());
    }

    #[test]
    fn the_sweep_keeps_a_key_file_the_table_names_as_a_key() {
        let rig = own_key_rig();
        assert!(sweep(&rig).is_empty());
        assert_eq!(rig.key_files(), ["cryptdata.key"]);
        // Nor does it matter which entry names it.
        let table = format!(
            "# /etc/crypttab\n\
             data UUID={} /etc/cryptsetup-keys.d/shared.key luks\n\
             shared UUID={} none luks\n",
            uuid(ROOT),
            uuid(DATA)
        );
        let rig = Rig::with(Some(&table), Vec::new());
        rig.install_temporary_keys(&["data".to_owned()]);
        rig.tree.write_file(
            &rig.tree.paths.key_dir.join("shared.key"),
            "invented bytes of a shared key",
            0o400,
        );
        assert!(sweep(&rig).is_empty());
        assert_eq!(rig.key_files(), ["shared.key"]);
    }

    #[test]
    fn the_sweep_leaves_what_is_not_a_regular_file() {
        let rig = typed_rig();
        let key_dir = rig.tree.paths.key_dir.clone();
        let elsewhere = rig.tree.root().join("elsewhere.key");
        rig.tree
            .write_file(&elsewhere, "invented bytes of a key", 0o400);
        fs::remove_file(key_dir.join("cryptroot.key")).unwrap();
        symlink(&elsewhere, key_dir.join("cryptroot.key")).unwrap();
        fs::remove_file(key_dir.join("cryptdata.key")).unwrap();
        fs::create_dir(key_dir.join("cryptdata.key")).unwrap();
        let notes = sweep(&rig);
        assert!(notes.is_empty(), "{notes:?}");
        assert!(key_dir.join("cryptroot.key").is_symlink());
        assert!(elsewhere.is_file());
        assert!(key_dir.join("cryptdata.key").is_dir());
    }

    #[test]
    fn the_sweep_has_nothing_to_do_without_a_table_a_directory_or_a_valid_name() {
        let rig = Rig::with(None, Vec::new());
        assert!(sweep(&rig).is_empty());
        // A table whose key directory is not there.
        let rig = Rig::with(Some(&passphrase_crypttab(1)), Vec::new());
        assert!(sweep(&rig).is_empty());
        // A table that keeps no entry.
        let rig = Rig::with(Some("# nothing\n"), Vec::new());
        rig.install_temporary_keys(&["disk1".to_owned()]);
        assert!(sweep(&rig).is_empty());
        assert_eq!(rig.key_files(), ["disk1.key"]);
        // A mapping whose key file name is longer than a key file name may be.
        let name = "m".repeat(61);
        let table = format!("{name} UUID={} none luks\n", uuid(ROOT));
        let rig = Rig::with(Some(&table), Vec::new());
        rig.install_temporary_keys(std::slice::from_ref(&name));
        assert!(sweep(&rig).is_empty());
        assert!(rig
            .tree
            .paths
            .key_dir
            .join(format!("{name}{KEY_SUFFIX}"))
            .is_file());
    }

    #[test]
    fn a_sweep_that_cannot_remove_is_one_note_that_names_nothing_of_the_machine() {
        let untrusted_keys = typed_rig();
        set_mode(&untrusted_keys.tree.paths.key_dir, 0o777);
        let unreadable = typed_rig();
        set_mode(&unreadable.tree.paths.crypttab, 0o666);
        let garbled = typed_rig();
        garbled
            .tree
            .write_file(&garbled.tree.paths.crypttab, "garbage\n", 0o644);
        for rig in [&untrusted_keys, &unreadable, &garbled] {
            let notes = sweep(rig);
            assert_eq!(notes.len(), 1, "{notes:?}");
            let root = rig.tree.root().to_str().unwrap();
            for value in [
                root,
                "/",
                "cryptroot",
                "cryptdata",
                ".key",
                "by-uuid",
                TEMPORARY_KEY,
            ] {
                assert!(!notes[0].contains(value), "{value}: {notes:?}");
            }
            // Nothing was removed.
            assert_eq!(rig.key_files(), ["cryptdata.key", "cryptroot.key"]);
        }
    }

    // The parser.

    /// The entry of the line `x <device>`: the name the lines of the tests
    /// give a mapping when they do not care about it.
    fn passphrase_entry(device: &str) -> Entry {
        named_entry("x", device, Opens::Passphrase)
    }

    fn key_file_entry(name: &str, device: &str, path: &str) -> Entry {
        named_entry(name, device, Opens::KeyFile(path.to_owned()))
    }

    fn named_entry(name: &str, device: &str, opens: Opens) -> Entry {
        Entry {
            name: name.to_owned(),
            device: device.to_owned(),
            opens,
        }
    }

    #[test]
    fn the_tables_the_engine_accepts_give_their_kept_entries() {
        let id = "nvme-Samsung_SSD_970_EVO-part2";
        let upper = uuid(0xabcdef).to_ascii_uppercase();
        let cases: Vec<(String, Vec<Entry>)> = vec![
            (
                named_key_crypttab(),
                vec![
                    named_entry("cryptroot", &by_uuid(ROOT), Opens::Passphrase),
                    key_file_entry("cryptdata", &by_uuid(DATA), KEY_FILE_PATH),
                ],
            ),
            (String::new(), vec![]),
            (
                format!("x UUID={}", uuid(1)),
                vec![passphrase_entry(&by_uuid(1))],
            ),
            (
                format!("x UUID={} -\n", uuid(1)),
                vec![passphrase_entry(&by_uuid(1))],
            ),
            (
                format!("x\tUUID={}\tnone\tluks", uuid(1)),
                vec![passphrase_entry(&by_uuid(1))],
            ),
            (
                format!("  \t x   UUID={}  none  luks  \n", uuid(1)),
                vec![passphrase_entry(&by_uuid(1))],
            ),
            (
                format!("x UUID={upper} none luks"),
                vec![passphrase_entry(&by_uuid(0xabcdef))],
            ),
            (
                format!("x /dev/disk/by-uuid/{upper}"),
                vec![passphrase_entry(&by_uuid(0xabcdef))],
            ),
            (
                format!("x PARTUUID={upper}"),
                vec![passphrase_entry(&format!(
                    "/dev/disk/by-partuuid/{}",
                    uuid(0xabcdef)
                ))],
            ),
            (
                format!("x /dev/disk/by-partuuid/{}", uuid(3)),
                vec![passphrase_entry(&format!(
                    "/dev/disk/by-partuuid/{}",
                    uuid(3)
                ))],
            ),
            (
                format!("x /dev/disk/by-id/{id}"),
                vec![passphrase_entry(&format!("/dev/disk/by-id/{id}"))],
            ),
            (
                "x /dev/sda2".to_owned(),
                vec![passphrase_entry("/dev/sda2")],
            ),
            (
                "x /dev/nvme0n1p2".to_owned(),
                vec![passphrase_entry("/dev/nvme0n1p2")],
            ),
            (
                "x /dev/vda2 none luks".to_owned(),
                vec![passphrase_entry("/dev/vda2")],
            ),
            // A `#` starts a comment only at the start of a line.
            (
                "x /dev/sda2 none #luks".to_owned(),
                vec![passphrase_entry("/dev/sda2")],
            ),
            ("#x /dev/sda2\n  # y /dev/sdb1\n".to_owned(), vec![]),
            // Options other than the skipping ones are ignored.
            (
                "x /dev/sda2 none PLAIN,discard,tries=3".to_owned(),
                vec![passphrase_entry("/dev/sda2")],
            ),
            (
                "x /dev/sda2 none plainx".to_owned(),
                vec![passphrase_entry("/dev/sda2")],
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(parse_crypttab(&text), Ok(expected), "{text:?}");
        }
    }

    #[test]
    fn the_entries_that_are_not_luks_devices_are_skipped() {
        let skipped = [
            "x /dev/sda3 /dev/urandom swap",
            "x /dev/sda3 /dev/random swap",
            "x /dev/sda3 /dev/hw_random swap",
            "x LABEL=swap /dev/urandom swap,cipher=aes-xts-plain64",
            "x /dev/sda3 none plain",
            "x /dev/sda3 none luks,plain",
            "x /dev/sda3 none tcrypt",
            "x /dev/sda3 none bitlk",
            "x /dev/sda3 none veracrypt",
            "x /dev/sda3 none loopaes",
            "x /dev/sda3 none luks,cipher=aes-xts-plain64",
            "x /dev/sda3 none size=256",
            "x /dev/sda3 none hash=sha256",
            "x /dev/sda3 /not/in/the/grammar plain",
            "x PARTLABEL=data /dev/urandom swap",
        ];
        for text in skipped {
            assert_eq!(parse_crypttab(text), Ok(vec![]), "{text}");
        }
        let text = format!(
            "{}\nswap /dev/sda9 /dev/urandom swap\n",
            passphrase_crypttab(3)
        );
        assert_eq!(parse_crypttab(&text).unwrap().len(), 3);
    }

    #[test]
    fn the_tables_the_engine_refuses_say_why() {
        let long_name = "n".repeat(NAME_MAX + 1);
        let long_file = "f".repeat(KEY_FILE_MAX + 1);
        let long_node = "n".repeat(NODE_MAX + 1);
        let long_id = "i".repeat(ID_MAX + 1);
        let good = uuid(1);
        let cases: Vec<(String, Unsupported)> = vec![
            ("onlyname".to_owned(), Unsupported::Crypttab),
            ("a b c d e".to_owned(), Unsupported::Crypttab),
            (format!("{long_name} /dev/sda2"), Unsupported::Crypttab),
            ("bad/name /dev/sda2".to_owned(), Unsupported::Crypttab),
            ("bad!name /dev/sda2".to_owned(), Unsupported::Crypttab),
            (
                "x /dev/sda2 none luks # comment".to_owned(),
                Unsupported::Crypttab,
            ),
            ("x LABEL=root".to_owned(), Unsupported::Device),
            ("x PARTLABEL=root".to_owned(), Unsupported::Device),
            ("x /dev/../x".to_owned(), Unsupported::Device),
            ("x /dev/".to_owned(), Unsupported::Device),
            ("x /dev/a/b".to_owned(), Unsupported::Device),
            ("x /dev/sda2/".to_owned(), Unsupported::Device),
            (format!("x /dev/{long_node}"), Unsupported::Device),
            ("x /tmp/disk".to_owned(), Unsupported::Device),
            ("x sda2".to_owned(), Unsupported::Device),
            ("x /dev/disk/by-label/root".to_owned(), Unsupported::Device),
            ("x /dev/disk/by-id/".to_owned(), Unsupported::Device),
            ("x /dev/disk/by-id/.hidden".to_owned(), Unsupported::Device),
            ("x /dev/disk/by-id/a/b".to_owned(), Unsupported::Device),
            (format!("x /dev/disk/by-id/{long_id}"), Unsupported::Device),
            ("x UUID=".to_owned(), Unsupported::Device),
            (
                format!("x UUID={good} none luks,header=/boot/x.img"),
                Unsupported::Device,
            ),
            (format!("x UUID={}", &good[1..]), Unsupported::Device),
            (format!("x UUID={good}0"), Unsupported::Device),
            (
                format!("x UUID={}", good.replace('-', "_")),
                Unsupported::Device,
            ),
            (
                format!("x UUID={}", good.replace('0', "g")),
                Unsupported::Device,
            ),
            (format!("x PARTUUID={}", &good[2..]), Unsupported::Device),
            (
                format!("x /dev/disk/by-uuid/{}", &good[1..]),
                Unsupported::Device,
            ),
            (format!("x UUID={good} /etc/passwd"), Unsupported::KeyFile),
            (
                format!("x UUID={good} /etc/cryptsetup-keys.d/"),
                Unsupported::KeyFile,
            ),
            (
                format!("x UUID={good} /etc/cryptsetup-keys.d/.hidden"),
                Unsupported::KeyFile,
            ),
            (
                format!("x UUID={good} /etc/cryptsetup-keys.d/../shadow"),
                Unsupported::KeyFile,
            ),
            (
                format!("x UUID={good} /etc/cryptsetup-keys.d/a/b"),
                Unsupported::KeyFile,
            ),
            (
                format!("x UUID={good} /etc/cryptsetup-keys.d/{long_file}"),
                Unsupported::KeyFile,
            ),
            (format!("x UUID={good} /home/ada/key"), Unsupported::KeyFile),
            (format!("x UUID={good} keyfile"), Unsupported::KeyFile),
            (format!("x UUID={good} /dev/zero"), Unsupported::KeyFile),
            (format!("x UUID={good} /dev/urandom2"), Unsupported::KeyFile),
            (
                format!("x UUID={good}\ny UUID={}\n", good.to_ascii_uppercase()),
                Unsupported::Duplicate,
            ),
            (
                "x /dev/sda2\ny /dev/sda2".to_owned(),
                Unsupported::Duplicate,
            ),
            (
                format!("x UUID={good}\ny /dev/disk/by-uuid/{good}"),
                Unsupported::Duplicate,
            ),
            (passphrase_crypttab(4), Unsupported::TooManyDevices),
        ];
        for (text, reason) in cases {
            assert_eq!(parse_crypttab(&text), Err(reason), "{text:?}");
        }
        // A malformed line anywhere refuses the whole table.
        let text = format!("{}onlyname\n", passphrase_crypttab(1));
        assert_eq!(parse_crypttab(&text), Err(Unsupported::Crypttab));
    }

    #[test]
    fn a_device_is_resolved_to_the_one_path_the_engine_uses() {
        let good = uuid(5);
        let upper = good.to_ascii_uppercase();
        let by_uuid_path = format!("/dev/disk/by-uuid/{good}");
        let by_partuuid_path = format!("/dev/disk/by-partuuid/{good}");
        let accepted = [
            (format!("UUID={good}"), by_uuid_path.clone()),
            (format!("UUID={upper}"), by_uuid_path.clone()),
            (format!("/dev/disk/by-uuid/{good}"), by_uuid_path.clone()),
            (format!("/dev/disk/by-uuid/{upper}"), by_uuid_path),
            (format!("PARTUUID={upper}"), by_partuuid_path.clone()),
            (format!("/dev/disk/by-partuuid/{good}"), by_partuuid_path),
            (
                "/dev/disk/by-id/ata-X_1:2+3.4-part1".to_owned(),
                "/dev/disk/by-id/ata-X_1:2+3.4-part1".to_owned(),
            ),
            ("/dev/sda".to_owned(), "/dev/sda".to_owned()),
            ("/dev/mapper_x".to_owned(), "/dev/mapper_x".to_owned()),
        ];
        for (spec, path) in accepted {
            assert_eq!(resolve_device(&spec), Ok(path), "{spec}");
        }
        for spec in ["", "UUID", "/dev", "/dev/disk/by-id", "uuid=x"] {
            assert_eq!(resolve_device(spec), Err(Unsupported::Device), "{spec}");
        }
    }

    #[test]
    fn a_key_field_is_a_passphrase_random_bytes_or_a_file_of_the_key_directory() {
        for word in ["-", "none"] {
            assert_eq!(classify_key(word), Ok(KeyKind::Passphrase));
        }
        for source in RANDOM_KEY_SOURCES {
            assert_eq!(classify_key(source), Ok(KeyKind::Random));
        }
        for file in ["a", "a.key", "cryptdata.key", "A_b-c.1"] {
            let path = format!("{KEY_FILE_DIR}{file}");
            assert_eq!(classify_key(&path), Ok(KeyKind::File(path.clone())));
        }
        for key in [
            "",
            "None",
            "/etc/cryptsetup-keys.d",
            "/etc/cryptsetup-keys.d/.k",
            "/etc/cryptsetup-keys.d/k k",
            "/etc/cryptsetup-keys.d/k:/dev/sda1",
            "/etc/crypttab",
            "key",
        ] {
            assert_eq!(classify_key(key), Err(Unsupported::KeyFile), "{key}");
        }
    }

    #[test]
    fn a_name_is_one_to_sixty_four_letters_digits_and_the_three_marks() {
        let longest = "n".repeat(NAME_MAX);
        let too_long = "n".repeat(NAME_MAX + 1);
        for name in ["a", "cryptroot", "a_b.c-d", longest.as_str()] {
            assert!(is_name(name), "{name}");
        }
        for name in ["", "a b", "a/b", "é", "a:b", too_long.as_str()] {
            assert!(!is_name(name), "{name}");
        }
    }

    // The need for the screen: the engine asks the disk whether the temporary
    // key of the installer still opens it.

    /// The content of a temporary key file in the tests. The engine reads none
    /// of it: it only hands the path of the file to `cryptsetup`.
    const TEMPORARY_KEY: &str = "invented bytes of a temporary key";

    /// What a program of the probe model answers.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Answer {
        /// It ends with this exit code.
        Exit(i32),
        /// It runs out of time and is killed.
        TimedOut,
    }

    /// The machine the probe talks to: a table, a key directory and
    /// `cryptsetup`, whose answers to `isLuks` and to the test of a key file
    /// are set per device. By default every device is LUKS and the key file
    /// opens none.
    struct ProbeRig {
        tree: Tree,
        answers: Rc<RefCell<BTreeMap<(&'static str, String), Answer>>>,
        runner: FakeRunner,
    }

    impl ProbeRig {
        /// A machine whose table is `crypttab` and whose key directory holds a
        /// temporary key file for each mapping of `keys`.
        fn new(crypttab: Option<&str>, keys: &[&str]) -> ProbeRig {
            let tree = Tree::new();
            if let Some(text) = crypttab {
                tree.write_file(&tree.paths.crypttab, text, 0o644);
            }
            fs::create_dir_all(&tree.paths.key_dir).unwrap();
            for name in keys {
                let path = tree.paths.key_dir.join(format!("{name}.key"));
                tree.write_file(&path, TEMPORARY_KEY, 0o400);
            }
            let answers: Rc<RefCell<BTreeMap<(&'static str, String), Answer>>> = Rc::default();
            let shared = Rc::clone(&answers);
            let runner = FakeRunner::new(move |call| {
                assert_eq!(call.program(), Program::Cryptsetup);
                assert!(call.stdin_secret().is_none(), "a key reaches no pipe");
                assert!(call.secret_files().is_empty(), "a key reaches no pipe");
                let args: Vec<&str> = call.args().iter().map(String::as_str).collect();
                let (verb, device, default) = match args.as_slice() {
                    ["isLuks", device] => ("isLuks", *device, Answer::Exit(0)),
                    ["open", "--test-passphrase", "--type", "luks", key_file, device] => {
                        assert!(key_file.starts_with("--key-file=/"), "{key_file}");
                        ("open", *device, Answer::Exit(2))
                    }
                    other => panic!("an unexpected cryptsetup call: {other:?}"),
                };
                let answer = shared
                    .borrow()
                    .get(&(verb, device.to_owned()))
                    .copied()
                    .unwrap_or(default);
                match answer {
                    Answer::Exit(code) => exit(code, ""),
                    Answer::TimedOut => Err(ProcessError::TimedOut {
                        program: Program::Cryptsetup,
                    }),
                }
            });
            ProbeRig {
                tree,
                answers,
                runner,
            }
        }

        /// A machine with two volumes: both open by a typed phrase and both hold
        /// a temporary key file.
        fn installed() -> ProbeRig {
            ProbeRig::new(Some(&temporary_key_crypttab()), &["cryptroot", "cryptdata"])
        }

        /// Sets what `device` answers to `verb`, `isLuks` or `open` (the test
        /// of a key file).
        fn answer(&self, verb: &'static str, device: &str, answer: Answer) {
            self.answers
                .borrow_mut()
                .insert((verb, device.to_owned()), answer);
        }

        /// The temporary key file of the mapping `name`.
        fn key_file(&self, name: &str) -> PathBuf {
            self.tree.paths.key_dir.join(format!("{name}.key"))
        }

        /// The answer of `disk_need` over the state the store holds.
        fn need(&self) -> DiskCheck {
            self.need_for(&self.state())
        }

        /// The answer of `disk_need` over `state`, whatever the store holds.
        fn need_for(&self, state: &State) -> DiskCheck {
            let env = self.tree.env(&self.runner);
            disk_need(&env, &self.tree.open_store(), state)
        }

        /// The state a `status` would read: the stored one, or the fresh one.
        fn state(&self) -> State {
            self.stored().unwrap_or_else(State::fresh)
        }

        fn stored(&self) -> Option<State> {
            self.tree.open_store().read().unwrap()
        }

        fn put_state(&self, state: &State) {
            let store = self.tree.open_store();
            let lock = store.lock().unwrap();
            store.write(&lock, state).unwrap();
        }

        fn calls(&self) -> Vec<Call> {
            self.runner.calls()
        }

        /// The arguments of every call, in order.
        fn sequence(&self) -> Vec<Vec<String>> {
            self.calls()
                .iter()
                .map(|call| call.args().to_vec())
                .collect()
        }
    }

    /// A table whose two volumes both open by a typed phrase: the temporary key
    /// of each is the file named after it.
    fn temporary_key_crypttab() -> String {
        format!(
            "# /etc/crypttab\n\
             cryptroot UUID={} none luks,discard\n\
             cryptdata UUID={} none luks\n",
            uuid(ROOT),
            uuid(DATA)
        )
    }

    /// The arguments of the `isLuks` call for `device`.
    fn is_luks_call(device: &str) -> Vec<String> {
        vec!["isLuks".to_owned(), device.to_owned()]
    }

    /// The arguments of the test of the key file `key_file` on `device`.
    fn key_test_call(key_file: &Path, device: &str) -> Vec<String> {
        [
            "open".to_owned(),
            "--test-passphrase".to_owned(),
            "--type".to_owned(),
            "luks".to_owned(),
            format!("--key-file={}", key_file.display()),
            device.to_owned(),
        ]
        .to_vec()
    }

    fn need_with(crypttab: Option<&[u8]>, state: &State) -> DiskNeed {
        let tree = Tree::new();
        if let Some(bytes) = crypttab {
            fs::write(&tree.paths.crypttab, bytes).unwrap();
            set_mode(&tree.paths.crypttab, 0o644);
        }
        need_in(&tree, state)
    }

    fn need_in(tree: &Tree, state: &State) -> DiskNeed {
        let runner = FakeRunner::new(|call| panic!("no program may run: {:?}", call.program()));
        let env = tree.env(&runner);
        let check = disk_need(&env, &tree.open_store(), state);
        assert!(runner.calls().is_empty());
        assert!(check.notes.is_empty(), "{:?}", check.notes);
        check.need
    }

    // The probe, volume by volume.

    #[test]
    fn a_temporary_key_that_opens_makes_the_screen_needed_and_the_probe_stops_there() {
        for state in [
            State::fresh(),
            State::fresh().apply_step(Step::Language).unwrap(),
        ] {
            let rig = ProbeRig::installed();
            rig.answer("open", &by_uuid(ROOT), Answer::Exit(0));
            let check = rig.need_for(&state);
            assert_eq!(check.need, DiskNeed::Needed);
            assert!(check.notes.is_empty(), "{:?}", check.notes);
            // The first volume that opens ends the probe: the second volume is not asked.
            assert_eq!(
                rig.sequence(),
                [
                    is_luks_call(&by_uuid(ROOT)),
                    key_test_call(&rig.key_file("cryptroot"), &by_uuid(ROOT)),
                ]
            );
            let calls = rig.calls();
            assert_eq!(calls[0].time_limit(), ISLUKS_TIMEOUT);
            assert_eq!(calls[1].time_limit(), TEST_TIMEOUT);
        }
    }

    #[test]
    fn a_temporary_key_that_opens_the_second_volume_only_makes_the_screen_needed() {
        let rig = ProbeRig::installed();
        rig.answer("open", &by_uuid(DATA), Answer::Exit(0));
        assert_eq!(rig.need().need, DiskNeed::Needed);
        assert_eq!(rig.calls().len(), 4);
    }

    #[test]
    fn a_temporary_key_that_opens_nothing_makes_the_screen_not_needed() {
        let rig = ProbeRig::installed();
        let check = rig.need();
        assert_eq!(check.need, DiskNeed::NotNeeded);
        assert!(check.notes.is_empty(), "{:?}", check.notes);
        assert_eq!(
            rig.sequence(),
            [
                is_luks_call(&by_uuid(ROOT)),
                key_test_call(&rig.key_file("cryptroot"), &by_uuid(ROOT)),
                is_luks_call(&by_uuid(DATA)),
                key_test_call(&rig.key_file("cryptdata"), &by_uuid(DATA)),
            ]
        );
    }

    #[test]
    fn a_volume_whose_temporary_key_file_is_gone_runs_no_program() {
        let rig = ProbeRig::new(Some(&temporary_key_crypttab()), &[]);
        assert_eq!(rig.need().need, DiskNeed::NotNeeded);
        assert!(rig.calls().is_empty(), "{:?}", rig.sequence());
        // Only the volume that still has its file is asked.
        let rig = ProbeRig::new(Some(&temporary_key_crypttab()), &["cryptdata"]);
        rig.answer("open", &by_uuid(DATA), Answer::Exit(0));
        assert_eq!(rig.need().need, DiskNeed::Needed);
        assert_eq!(
            rig.sequence(),
            [
                is_luks_call(&by_uuid(DATA)),
                key_test_call(&rig.key_file("cryptdata"), &by_uuid(DATA)),
            ]
        );
    }

    #[test]
    fn a_temporary_key_that_is_not_a_regular_file_is_unknown_and_needs_the_screen() {
        let linked = ProbeRig::new(Some(&temporary_key_crypttab()), &["cryptdata"]);
        let target = linked.key_file("cryptdata");
        fs::remove_file(linked.key_file("cryptdata")).unwrap();
        let elsewhere = linked.tree.root().join("elsewhere");
        fs::write(&elsewhere, TEMPORARY_KEY).unwrap();
        symlink(&elsewhere, &target).unwrap();
        let directory = ProbeRig::new(Some(&temporary_key_crypttab()), &[]);
        fs::create_dir(directory.key_file("cryptroot")).unwrap();
        let blocked = ProbeRig::new(Some(&temporary_key_crypttab()), &[]);
        fs::remove_dir(&blocked.tree.paths.key_dir).unwrap();
        fs::write(&blocked.tree.paths.key_dir, "a file, not a directory").unwrap();
        // The volumes of `blocked` both have no readable place for a key file.
        for (rig, notes) in [(&linked, 1), (&directory, 1), (&blocked, 2)] {
            let check = rig.need();
            assert_eq!(check.need, DiskNeed::Needed);
            assert_eq!(check.notes.len(), notes, "{:?}", check.notes);
            assert!(rig.calls().iter().all(|call| verb(call) != "open"));
            assert_eq!(rig.stored(), None, "an unknown answer is never kept");
        }
    }

    /// Asserts that the probe could not tell on `rig`: the screen is needed,
    /// one note says which program failed and nothing is kept.
    fn assert_unknown(rig: &ProbeRig, note: &str) {
        let check = rig.need();
        assert_eq!(check.need, DiskNeed::Needed);
        assert_eq!(check.notes, [note.to_owned()]);
        assert_eq!(rig.stored(), None, "an unknown answer is never kept");
    }

    #[test]
    fn a_test_that_exits_with_a_code_that_is_not_0_or_2_leaves_the_probe_unknown() {
        for code in [1, 3, 4, 127] {
            let rig = ProbeRig::installed();
            rig.answer("open", &by_uuid(ROOT), Answer::Exit(code));
            assert_unknown(
                &rig,
                &format!("the disk probe: cryptsetup exited with code {code}"),
            );
        }
    }

    #[test]
    fn a_test_that_times_out_leaves_the_probe_unknown() {
        let rig = ProbeRig::installed();
        rig.answer("open", &by_uuid(ROOT), Answer::TimedOut);
        assert_unknown(&rig, "the disk probe: cryptsetup: did not finish in time");
    }

    #[test]
    fn an_islucks_that_exits_with_4_leaves_the_probe_unknown() {
        let rig = ProbeRig::installed();
        rig.answer("isLuks", &by_uuid(ROOT), Answer::Exit(4));
        assert_unknown(&rig, "the disk probe: cryptsetup exited with code 4");
        assert_eq!(rig.sequence(), [is_luks_call(&by_uuid(ROOT))]);
    }

    #[test]
    fn an_islucks_that_times_out_leaves_the_probe_unknown() {
        let rig = ProbeRig::installed();
        rig.answer("isLuks", &by_uuid(ROOT), Answer::TimedOut);
        assert_unknown(&rig, "the disk probe: cryptsetup: did not finish in time");
    }

    #[test]
    fn the_probe_stops_at_the_first_process_error() {
        // The second volume would open, but the program that timed out may still hold
        // the root device: nothing more runs after it.
        let rig = ProbeRig::installed();
        rig.answer("open", &by_uuid(ROOT), Answer::TimedOut);
        rig.answer("open", &by_uuid(DATA), Answer::Exit(0));
        assert_eq!(rig.need().need, DiskNeed::Needed);
        assert_eq!(
            rig.sequence(),
            [
                is_luks_call(&by_uuid(ROOT)),
                key_test_call(&rig.key_file("cryptroot"), &by_uuid(ROOT)),
            ]
        );
        let rig = ProbeRig::installed();
        rig.answer("isLuks", &by_uuid(ROOT), Answer::TimedOut);
        rig.answer("open", &by_uuid(DATA), Answer::Exit(0));
        assert_eq!(rig.need().need, DiskNeed::Needed);
        assert_eq!(rig.sequence(), [is_luks_call(&by_uuid(ROOT))]);
    }

    #[test]
    fn a_test_that_failed_with_a_code_does_not_hide_a_key_that_opens_another_volume() {
        let rig = ProbeRig::installed();
        rig.answer("open", &by_uuid(ROOT), Answer::Exit(1));
        rig.answer("open", &by_uuid(DATA), Answer::Exit(0));
        let check = rig.need();
        assert_eq!(check.need, DiskNeed::Needed);
        assert_eq!(rig.calls().len(), 4);
        assert_eq!(rig.stored().unwrap().disk_probe(), Some(DiskProbe::Opens));
        // An unknown volume next to one that opens nothing is not "closed".
        let rig = ProbeRig::installed();
        rig.answer("open", &by_uuid(ROOT), Answer::Exit(1));
        let check = rig.need();
        assert_eq!(check.need, DiskNeed::Needed);
        assert_eq!(check.notes.len(), 1, "{:?}", check.notes);
        assert_eq!(rig.calls().len(), 4);
        assert_eq!(rig.stored(), None);
    }

    #[test]
    fn a_device_that_is_not_luks_is_closed_and_asked_nothing_more() {
        let rig = ProbeRig::new(Some(&temporary_key_crypttab()), &["cryptroot"]);
        rig.answer("isLuks", &by_uuid(ROOT), Answer::Exit(1));
        let check = rig.need();
        assert_eq!(check.need, DiskNeed::NotNeeded);
        assert!(check.notes.is_empty());
        assert_eq!(rig.sequence(), [is_luks_call(&by_uuid(ROOT))]);
    }

    #[test]
    fn a_volume_whose_own_key_file_is_its_temporary_key_is_left_alone() {
        // The key file of the table is the file named after the mapping: it is
        // the key that stays, never the one to remove.
        let rig = ProbeRig::new(Some(&named_key_crypttab()), &["cryptdata"]);
        rig.answer("open", &by_uuid(DATA), Answer::Exit(0));
        let check = rig.need();
        assert_eq!(check.need, DiskNeed::NotNeeded);
        assert!(rig.calls().is_empty(), "{:?}", rig.sequence());
        // With the typed root next to it, only the root is asked.
        let rig = ProbeRig::new(Some(&named_key_crypttab()), &["cryptroot", "cryptdata"]);
        rig.answer("open", &by_uuid(ROOT), Answer::Exit(0));
        assert_eq!(rig.need().need, DiskNeed::Needed);
        assert_eq!(
            rig.sequence(),
            [
                is_luks_call(&by_uuid(ROOT)),
                key_test_call(&rig.key_file("cryptroot"), &by_uuid(ROOT)),
            ]
        );
    }

    #[test]
    fn a_mapping_whose_key_file_name_is_not_a_valid_one_is_not_probed() {
        // 61 characters and `.key` make 65: longer than a key file name may be,
        // so the file is no temporary key even when it is there and would open
        // the volume.
        let name = "m".repeat(61);
        let table = format!("{name} UUID={} none luks\n", uuid(ROOT));
        let rig = ProbeRig::new(Some(&table), &[name.as_str()]);
        rig.answer("open", &by_uuid(ROOT), Answer::Exit(0));
        let check = rig.need();
        assert_eq!(check.need, DiskNeed::NotNeeded, "{:?}", check.notes);
        assert!(check.notes.is_empty(), "{:?}", check.notes);
        assert!(rig.calls().is_empty(), "{:?}", rig.sequence());
    }

    #[test]
    fn a_volume_with_another_key_file_is_probed_for_its_temporary_key_too() {
        let table = format!(
            "cryptdata UUID={} /etc/cryptsetup-keys.d/hyprnux-data.key luks\n",
            uuid(DATA)
        );
        let rig = ProbeRig::new(Some(&table), &["cryptdata"]);
        rig.answer("open", &by_uuid(DATA), Answer::Exit(0));
        assert_eq!(rig.need().need, DiskNeed::Needed);
        assert_eq!(
            rig.sequence(),
            [
                is_luks_call(&by_uuid(DATA)),
                key_test_call(&rig.key_file("cryptdata"), &by_uuid(DATA)),
            ]
        );
    }

    #[test]
    fn no_kept_entry_runs_no_program_and_keeps_nothing() {
        let tables = [
            None,
            Some(""),
            Some("# only a comment\n\n   \n"),
            Some("cryptplain UUID=0 /dev/urandom plain\n"),
            Some("swap /dev/sda3 /dev/urandom swap,cipher=aes-xts-plain64,size=256\n"),
            Some("tc /dev/sda4 none tcrypt\n"),
        ];
        for table in tables {
            let rig = ProbeRig::new(table, &["cryptroot", "cryptdata"]);
            let check = rig.need();
            assert_eq!(check.need, DiskNeed::NotNeeded, "{table:?}");
            assert!(check.notes.is_empty(), "{table:?}");
            assert!(rig.calls().is_empty(), "{table:?}");
            assert_eq!(rig.stored(), None, "{table:?}");
        }
    }

    #[test]
    fn the_probe_never_reads_the_key_and_never_puts_it_in_a_call() {
        let rig = ProbeRig::installed();
        rig.answer("open", &by_uuid(ROOT), Answer::Exit(0));
        rig.need();
        // The model checks that no call has a pipe; the key's bytes are in no
        // argument either.
        for call in rig.calls() {
            assert!(!format!("{call:?}").contains(TEMPORARY_KEY));
        }
        // A key file nobody can read is probed all the same: its bytes are not
        // read, only its path is handed over.
        let rig = ProbeRig::installed();
        set_mode(&rig.key_file("cryptroot"), 0o000);
        rig.answer("open", &by_uuid(ROOT), Answer::Exit(0));
        assert_eq!(rig.need().need, DiskNeed::Needed);
    }

    // The probe's answer is kept.

    #[test]
    fn an_answer_that_opens_or_does_not_is_kept_and_asked_no_more() {
        for (code, probe, need) in [
            (0, DiskProbe::Opens, DiskNeed::Needed),
            (2, DiskProbe::Closed, DiskNeed::NotNeeded),
        ] {
            let rig = ProbeRig::installed();
            rig.answer("open", &by_uuid(ROOT), Answer::Exit(code));
            rig.answer("open", &by_uuid(DATA), Answer::Exit(code));
            assert_eq!(rig.need().need, need);
            assert_eq!(rig.stored().unwrap().disk_probe(), Some(probe));
            let asked = rig.calls().len();
            assert!(asked > 0);
            for _ in 0..2 {
                let check = rig.need();
                assert_eq!(check.need, need);
                assert!(check.notes.is_empty());
            }
            assert_eq!(rig.calls().len(), asked, "a kept answer runs no program");
        }
    }

    #[test]
    fn a_kept_answer_is_kept_in_a_state_that_is_otherwise_unchanged() {
        let rig = ProbeRig::installed();
        let before = State::fresh().apply_step(Step::Hostname).unwrap();
        rig.put_state(&before);
        rig.answer("open", &by_uuid(ROOT), Answer::Exit(0));
        rig.need();
        let after = rig.stored().unwrap();
        assert_eq!(after.disk_probe(), Some(DiskProbe::Opens));
        assert_eq!(after.applied(), before.applied());
        assert_eq!(after.phase(), Phase::Fresh);
        assert_eq!(after.disk_progress(), None);
    }

    #[test]
    fn an_unknown_answer_is_not_kept_and_is_asked_again() {
        let rig = ProbeRig::installed();
        rig.answer("open", &by_uuid(ROOT), Answer::Exit(1));
        rig.answer("open", &by_uuid(DATA), Answer::Exit(1));
        assert_eq!(rig.need().need, DiskNeed::Needed);
        assert_eq!(rig.calls().len(), 4);
        assert_eq!(rig.need().need, DiskNeed::Needed);
        assert_eq!(rig.calls().len(), 8, "an unknown answer is asked again");
        rig.answer("open", &by_uuid(ROOT), Answer::Exit(0));
        assert_eq!(rig.need().need, DiskNeed::Needed);
        assert_eq!(rig.stored().unwrap().disk_probe(), Some(DiskProbe::Opens));
    }

    #[test]
    fn a_store_that_cannot_keep_the_answer_is_a_note_and_the_answer_stands() {
        let rig = ProbeRig::installed();
        rig.answer("open", &by_uuid(ROOT), Answer::Exit(0));
        let held = rig.tree.open_store();
        let lock = held.lock().unwrap();
        let check = rig.need();
        assert_eq!(check.need, DiskNeed::Needed);
        assert_eq!(
            check.notes,
            ["the disk probe could not be kept: the state store could not be used"]
        );
        drop(lock);
        assert_eq!(rig.stored(), None, "nothing was cached");
        // The next call, with the store free, keeps it.
        assert_eq!(rig.need().need, DiskNeed::Needed);
        assert_eq!(rig.stored().unwrap().disk_probe(), Some(DiskProbe::Opens));
    }

    #[test]
    fn the_answer_is_written_only_while_the_state_is_still_fresh_and_unprobed() {
        // Another answer was kept while the probe ran: it stays.
        let rig = ProbeRig::installed();
        rig.put_state(&State::fresh().with_disk_probe(DiskProbe::Closed).unwrap());
        rig.answer("open", &by_uuid(ROOT), Answer::Exit(0));
        assert_eq!(rig.need_for(&State::fresh()).need, DiskNeed::Needed);
        assert_eq!(rig.stored().unwrap().disk_probe(), Some(DiskProbe::Closed));
        // The account was begun while the probe ran: the state is not touched.
        let rig = ProbeRig::installed();
        let begun = State::fresh()
            .begin_account(UserName::parse("ada").unwrap())
            .unwrap();
        rig.put_state(&begun);
        rig.answer("open", &by_uuid(ROOT), Answer::Exit(0));
        let check = rig.need_for(&State::fresh());
        assert_eq!(check.need, DiskNeed::Needed);
        assert!(check.notes.is_empty(), "{:?}", check.notes);
        assert_eq!(rig.stored(), Some(begun));
    }

    #[test]
    fn the_screen_comes_back_after_a_keyboard_change_though_the_key_is_gone() {
        let rig = ProbeRig::installed();
        rig.answer("open", &by_uuid(ROOT), Answer::Exit(0));
        assert_eq!(rig.need().need, DiskNeed::Needed);
        // The passphrase is changed: the temporary key is removed from the disk
        // and its file is deleted.
        rig.put_state(&rig.state().apply_step(Step::Passphrase).unwrap());
        fs::remove_file(rig.key_file("cryptroot")).unwrap();
        fs::remove_file(rig.key_file("cryptdata")).unwrap();
        rig.answer("open", &by_uuid(ROOT), Answer::Exit(2));
        assert_eq!(rig.need().need, DiskNeed::NotNeeded);
        // The keyboard changes: the passphrase was typed on another keyboard.
        rig.put_state(&rig.state().apply_step(Step::Keyboard).unwrap());
        let before = rig.calls().len();
        let check = rig.need();
        assert_eq!(check.need, DiskNeed::Needed);
        assert!(check.notes.is_empty());
        assert_eq!(
            rig.calls().len(),
            before,
            "the kept answer needs no program"
        );
        assert!(!rig.state().applied().contains(&Step::Passphrase));
    }

    #[test]
    fn the_screen_is_not_needed_once_the_step_is_applied_or_past_the_phase_fresh() {
        let rig = ProbeRig::installed();
        rig.answer("open", &by_uuid(ROOT), Answer::Exit(0));
        let kept = State::fresh().with_disk_probe(DiskProbe::Opens).unwrap();
        let mut states = vec![kept.apply_step(Step::Passphrase).unwrap(), recorded()];
        for phase in [Phase::PendingPassword, Phase::AccountReady, Phase::Done] {
            states.push(state_in(phase));
        }
        for state in &states {
            let check = rig.need_for(state);
            assert_eq!(check.need, DiskNeed::NotNeeded, "{:?}", state.phase());
            assert!(check.notes.is_empty());
        }
        assert!(rig.calls().is_empty(), "{:?}", rig.sequence());
        assert_eq!(rig.stored(), None);
        // Even a table that cannot be read is not needed past the phase.
        assert_eq!(
            need_with(Some(b"garbage"), &state_in(Phase::Done)),
            DiskNeed::NotNeeded
        );
    }

    #[test]
    fn the_screen_is_not_needed_without_a_table_or_a_kept_entry() {
        let state = State::fresh();
        for table in [
            None,
            Some(""),
            Some("# nothing\n\n"),
            Some("swap /dev/sda3 /dev/urandom swap\n"),
            Some("tc /dev/sda3 none tcrypt\n"),
        ] {
            assert_eq!(
                need_with(table.map(str::as_bytes), &state),
                DiskNeed::NotNeeded,
                "{table:?}"
            );
        }
    }

    #[test]
    fn a_table_that_cannot_be_read_or_parsed_needs_the_screen_with_no_probe() {
        let state = State::fresh();
        let oversized = vec![b'#'; usize::try_from(CRYPTTAB_MAX_BYTES).unwrap() + 1];
        let at_limit = vec![b'#'; usize::try_from(CRYPTTAB_MAX_BYTES).unwrap()];
        assert_eq!(need_with(Some(&oversized), &state), DiskNeed::Needed);
        assert_eq!(need_with(Some(&at_limit), &state), DiskNeed::NotNeeded);
        assert_eq!(need_with(Some(b"onlyname\n"), &state), DiskNeed::Needed);
        assert_eq!(need_with(Some(b"x \xff\xfe"), &state), DiskNeed::Needed);
        assert_eq!(
            need_with(Some(passphrase_crypttab(4).as_bytes()), &state),
            DiskNeed::Needed
        );
        let tree = Tree::new();
        fs::write(&tree.paths.crypttab, b"x /dev/sda2\n").unwrap();
        set_mode(&tree.paths.crypttab, 0o666);
        assert_eq!(need_in(&tree, &state), DiskNeed::Needed);
        let linked = Tree::new();
        symlink("/nowhere", &linked.paths.crypttab).unwrap();
        assert_eq!(need_in(&linked, &state), DiskNeed::Needed);
        // A kept answer does not turn a table nobody can trust into a clean one.
        let closed = State::fresh().with_disk_probe(DiskProbe::Closed).unwrap();
        assert_eq!(need_with(Some(b"onlyname\n"), &closed), DiskNeed::Needed);
    }

    // The probe notes: the journal learns which program failed and nothing of
    // the machine.

    #[test]
    fn the_notes_of_the_probe_hold_no_path_device_or_key() {
        let forbidden = [
            "/dev/",
            "by-uuid",
            "0000-4000",
            "cryptroot",
            "cryptdata",
            "cryptsetup-keys",
            ".key",
            "crypttab",
            TEMPORARY_KEY,
            "hyprnux",
        ];
        let mut notes = Vec::new();
        for setup in 0..6 {
            let rig = ProbeRig::installed();
            match setup {
                0 => rig.answer("open", &by_uuid(ROOT), Answer::Exit(1)),
                1 => rig.answer("open", &by_uuid(ROOT), Answer::TimedOut),
                2 => rig.answer("isLuks", &by_uuid(ROOT), Answer::Exit(4)),
                3 => rig.answer("isLuks", &by_uuid(ROOT), Answer::TimedOut),
                4 => {
                    fs::remove_file(rig.key_file("cryptroot")).unwrap();
                    fs::create_dir(rig.key_file("cryptroot")).unwrap();
                }
                _ => {
                    let held = rig.tree.open_store();
                    let _lock = held.lock().unwrap();
                    rig.answer("open", &by_uuid(ROOT), Answer::Exit(0));
                    notes.extend(rig.need().notes);
                    continue;
                }
            }
            notes.extend(rig.need().notes);
        }
        assert!(notes.len() >= 6, "{notes:?}");
        for note in &notes {
            assert!(!note.contains('\n'), "{note}");
            for word in forbidden {
                assert!(!note.contains(word), "{word}: {note}");
            }
        }
    }

    // The probe with no store: the public entry for the container tests.

    #[test]
    fn the_public_probe_gives_the_answer_without_touching_the_state() {
        let rig = ProbeRig::installed();
        let env = rig.tree.env(&rig.runner);
        let closed = probe_temporary_key(&env, euid());
        assert_eq!(closed.probe, Probe::Closed);
        assert!(closed.notes.is_empty());
        rig.answer("open", &by_uuid(DATA), Answer::Exit(0));
        assert_eq!(probe_temporary_key(&env, euid()).probe, Probe::Opens);
        rig.answer("open", &by_uuid(DATA), Answer::Exit(1));
        let unknown = probe_temporary_key(&env, euid());
        assert_eq!(unknown.probe, Probe::Unknown);
        assert_eq!(unknown.notes.len(), 1);
        assert_eq!(rig.stored(), None);
        // No table at all, and a table that cannot be read.
        let none = ProbeRig::new(None, &[]);
        let env = none.tree.env(&none.runner);
        assert_eq!(probe_temporary_key(&env, euid()).probe, Probe::Closed);
        let garbled = ProbeRig::new(Some("onlyname\n"), &[]);
        let env = garbled.tree.env(&garbled.runner);
        let probed = probe_temporary_key(&env, euid());
        assert_eq!(probed.probe, Probe::Unknown);
        assert_eq!(probed.notes.len(), 1);
        assert!(garbled.calls().is_empty());
    }

    // The time limit of `status`.

    #[test]
    fn the_worst_status_adds_up_to_the_documented_time_limit() {
        // Three volumes that are LUKS, hold their temporary key file and do not
        // open with it: every program of the probe runs.
        let names = ["disk1", "disk2", "disk3"];
        let rig = ProbeRig::new(Some(&passphrase_crypttab(3)), &names);
        assert_eq!(rig.need().need, DiskNeed::NotNeeded);
        let calls = rig.calls();
        assert_eq!(calls.len(), 2 * MAX_DEVICES);
        let sum: Duration = calls.iter().map(Call::time_limit).sum();
        assert_eq!(sum, Duration::from_secs(90));
        let documented = crate::protocol_doc::seconds("`status`");
        assert_eq!(documented, 100);
        assert_eq!(
            sum + crate::protocol_doc::MARGIN,
            Duration::from_secs(documented),
            "the Time limits row of `status` is the probe's worst case plus the margin"
        );
    }

    // The create_account guard's question: is the passphrase still mandatory?

    #[test]
    fn the_passphrase_is_pending_until_the_probe_says_the_key_is_closed() {
        let rig = ProbeRig::installed();
        let env = rig.tree.env(&rig.runner);
        let owner = euid();
        let unprobed = State::fresh();
        let opens = unprobed.with_disk_probe(DiskProbe::Opens).unwrap();
        let closed = unprobed.with_disk_probe(DiskProbe::Closed).unwrap();
        assert!(passphrase_pending(&env, owner, &unprobed));
        assert!(passphrase_pending(&env, owner, &opens));
        assert!(!passphrase_pending(&env, owner, &closed));
        assert!(!passphrase_pending(
            &env,
            owner,
            &opens.apply_step(Step::Passphrase).unwrap()
        ));
        // The passphrase asked again after a keyboard change is pending.
        let again = opens
            .apply_step(Step::Passphrase)
            .unwrap()
            .apply_step(Step::Keyboard)
            .unwrap();
        assert!(passphrase_pending(&env, owner, &again));
        for phase in [Phase::PendingPassword, Phase::AccountReady, Phase::Done] {
            assert!(
                !passphrase_pending(&env, owner, &state_in(phase)),
                "{phase:?}"
            );
        }
        assert!(
            rig.calls().is_empty(),
            "no program runs to tell: {:?}",
            rig.sequence()
        );
    }

    #[test]
    fn the_passphrase_is_pending_for_a_table_that_cannot_be_trusted_and_not_without_a_kept_entry() {
        let four = passphrase_crypttab(4);
        let installed = temporary_key_crypttab();
        // The table, whether the passphrase is pending for an unprobed state,
        // and for a state whose probe was kept as closed.
        let cases: [(Option<&[u8]>, bool, bool); 7] = [
            (None, false, false),
            (Some(b""), false, false),
            (Some(b"swap /dev/sda3 /dev/urandom swap\n"), false, false),
            (Some(b"onlyname\n"), true, true),
            (Some(b"x \xff\xfe"), true, true),
            (Some(four.as_bytes()), true, true),
            (Some(installed.as_bytes()), true, false),
        ];
        let closed = State::fresh().with_disk_probe(DiskProbe::Closed).unwrap();
        for (table, unprobed, kept_closed) in cases {
            let tree = Tree::new();
            if let Some(bytes) = table {
                fs::write(&tree.paths.crypttab, bytes).unwrap();
                set_mode(&tree.paths.crypttab, 0o644);
            }
            let runner = FakeRunner::new(|call| panic!("no program may run: {:?}", call.program()));
            let env = tree.env(&runner);
            assert_eq!(
                passphrase_pending(&env, euid(), &State::fresh()),
                unprobed,
                "{table:?}"
            );
            assert_eq!(
                passphrase_pending(&env, euid(), &closed),
                kept_closed,
                "{table:?}"
            );
        }
        let unreadable = Tree::new();
        fs::write(&unreadable.paths.crypttab, b"x /dev/sda2\n").unwrap();
        set_mode(&unreadable.paths.crypttab, 0o666);
        let runner = FakeRunner::new(|call| panic!("no program may run: {:?}", call.program()));
        assert!(passphrase_pending(
            &unreadable.env(&runner),
            euid(),
            &State::fresh()
        ));
    }

    // The closed sets.

    #[test]
    fn the_answers_and_the_reasons_have_stable_names() {
        let names: Vec<&str> = DiskNeed::ALL.iter().map(|need| need.name()).collect();
        assert_eq!(names, ["needed", "not-needed"]);
        let reasons: Vec<&str> = Unsupported::ALL
            .iter()
            .map(|reason| reason.name())
            .collect();
        assert_eq!(
            reasons,
            [
                "crypttab",
                "device",
                "key-file",
                "metadata",
                "examination",
                "duplicate",
                "too-many-devices",
                "key-file-does-not-open"
            ]
        );
        for reason in Unsupported::ALL {
            assert_eq!(reason.to_string(), reason.name());
            assert_eq!(
                DiskError::Unsupported(reason).to_string(),
                format!("the disk set-up is not supported: {}", reason.name())
            );
        }
    }
}

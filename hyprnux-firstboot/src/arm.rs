//! The arming step of the boot: decides from the machine whether a first-boot
//! wizard may exist, and says so with a flag file only root can write.
//!
//! The wizard's units start only when the flag is there, so every way out of
//! this step other than "armed" takes the flag away, including the ways that
//! fail: a flag left over from an earlier boot must never outlive a decision
//! to keep the gate closed.

use std::ffi::OsStr;

use crate::collect::{collect, Env, Problem};
use crate::done::{record_done, restore_marker};
use crate::error::{ArmError, DoneError, FileError, SyncError};
use crate::gate::{evaluate, Reason, Verdict};
use crate::rootfs::TrustedDir;
use crate::state::{Phase, State};
use crate::store::{Lock, Store};
use crate::sync_initramfs::mark_unfinished;

/// The flag file's name, in the directory of the engine's run files.
pub(crate) const FLAG_NAME: &str = "armed";
/// The flag file's content.
const FLAG_CONTENT: &[u8] = b"armed\n";

/// What the arming step decided and did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// A wizard may run: the flag file is in place.
    Armed,
    /// No wizard may run, for this reason; the flag file is gone.
    Closed(Reason),
    /// The machine was found complete: the first boot was recorded as done
    /// and the flag file is gone.
    RecordedDone,
}

/// What the arming step did about a done marker found missing while the state
/// records the first boot as `done`.
#[derive(Debug)]
pub enum MarkerRepair {
    /// The marker was written again.
    Restored,
    /// The marker could not be written. The gate stays closed by the state.
    Failed(DoneError),
}

/// The result of an arming run, with everything the journal needs.
#[derive(Debug)]
pub struct ArmReport {
    /// What was decided and done, or why the step could not finish. An error
    /// means the gate is closed.
    pub outcome: Result<Outcome, ArmError>,
    /// The facts that could not be established, and why.
    pub problems: Vec<Problem>,
    /// Set when the step failed and the flag file could not be removed
    /// either: a flag from an earlier boot may still be there.
    pub flag_left: Option<FileError>,
    /// Set when the state was `done` and the done marker was missing: whether
    /// it was written again. A failure here never changes the outcome.
    pub marker: Option<MarkerRepair>,
    /// Set in the same case, and when a complete account is recorded as done:
    /// whether the initramfs images were marked for an update, which
    /// `hyprnux-initramfs-resume.service` starts later in the boot. A failure
    /// here never changes the outcome either.
    pub initramfs: Option<Result<(), SyncError>>,
}

impl ArmReport {
    /// The lines for the journal: first what was decided, or the failure;
    /// then the flag that could not be removed, if any; then the mark of the
    /// initramfs update, if one was made; then what was done about a missing
    /// done marker, if anything; then one line per fact that could not
    /// be established. A line holds codes, paths and system
    /// error messages, and never the output of a program, a password hash or a
    /// name from an account listing.
    pub fn journal_lines(&self) -> Vec<String> {
        let first = match &self.outcome {
            Ok(Outcome::Armed) => "armed".to_owned(),
            Ok(Outcome::Closed(reason)) => format!("closed: {}", reason.code()),
            Ok(Outcome::RecordedDone) => "recorded-done".to_owned(),
            Err(error) => format!("failed: {error}"),
        };
        let mut lines = vec![first];
        if let Some(error) = &self.flag_left {
            lines.push(format!("flag-left: {error}"));
        }
        match &self.initramfs {
            None => {}
            Some(Ok(())) => lines.push("initramfs-marked".to_owned()),
            // The error's text names no path (see `SyncError`).
            Some(Err(error)) => lines.push(format!("initramfs-not-marked: {error}")),
        }
        match &self.marker {
            None => {}
            Some(MarkerRepair::Restored) => lines.push("marker-restored".to_owned()),
            Some(MarkerRepair::Failed(error)) => {
                lines.push(format!("marker-not-restored: {}", repair_cause(error)));
            }
        }
        for problem in &self.problems {
            lines.push(format!(
                "problem: {} {}",
                problem.fact.code(),
                problem.detail
            ));
        }
        lines
    }
}

/// Why the done marker could not be written again, without a path: the
/// system's own reason or the rule the directory broke.
fn repair_cause(error: &DoneError) -> String {
    match error {
        DoneError::MarkerAfterState(error) => error.cause(),
        DoneError::Transition(error) => error.to_string(),
        _ => "the marker path cannot be written".to_owned(),
    }
}

/// Decides whether a wizard may exist and carries the decision out: the flag
/// file is written when the gate is armed and removed in every other case.
/// A machine whose account is complete has the initramfs images marked for an
/// update, then the first boot recorded as done.
/// A machine whose state is `done` but whose done marker is missing has the
/// initramfs images marked for an update, then the marker written again,
/// under the state lock; a failure of either write is reported and the gate
/// stays closed.
/// `owner` is the uid the engine's directories and files must belong to (root,
/// on a real system). The step never waits: a state lock held by another
/// process is an error.
pub fn arm(env: &Env<'_>, owner: u32) -> ArmReport {
    let mut problems = Vec::new();
    let mut marker = None;
    let mut initramfs = None;
    let outcome = decide(env, owner, &mut problems, &mut marker, &mut initramfs);
    let flag_left = match &outcome {
        Ok(_) => None,
        // Whatever failed, the gate is closed, so a flag from an earlier boot
        // must go. The failure that is reported is the first one; if the flag
        // cannot be removed either, that is reported next to it.
        Err(_) => clear_flag(env, owner).err(),
    };
    ArmReport {
        outcome,
        problems,
        flag_left,
        marker,
        initramfs,
    }
}

/// Opens and locks the store, collects the facts, evaluates the gate and
/// carries out its verdict. What was done about a missing done marker goes to
/// `marker`, and the mark of the initramfs update made with it, or with the
/// record of a complete account, to `initramfs`.
fn decide(
    env: &Env<'_>,
    owner: u32,
    problems: &mut Vec<Problem>,
    marker: &mut Option<MarkerRepair>,
    initramfs: &mut Option<Result<(), SyncError>>,
) -> Result<Outcome, ArmError> {
    let store = Store::open(&env.paths.state_dir, owner)?;
    let lock = store.lock()?;
    let collected = collect(env, &store, &lock);
    problems.extend(collected.problems);
    match evaluate(&collected.facts) {
        Verdict::Armed(_) => {
            raise_flag(env, owner)?;
            Ok(Outcome::Armed)
        }
        Verdict::Closed(Reason::AccountComplete) => {
            let state = match &collected.facts.state {
                Ok(Some(state)) => Some(state),
                _ => None,
            };
            close_account(env, owner, &store, &lock, state, initramfs)?;
            Ok(Outcome::RecordedDone)
        }
        Verdict::Closed(Reason::PhaseDone) => {
            // The gate only says `PhaseDone` when the marker was found missing
            // and the state read is `done`: the marker is written again while
            // the lock is still held, and its failure is only reported.
            if let Ok(Some(state)) = &collected.facts.state {
                // While the marker was missing the initramfs update did
                // nothing, so the images may have missed a keyboard change.
                // They are marked for an update first: this step never runs
                // again once the marker is there, so a cut between the two
                // writes must leave the mark, not the marker alone.
                *initramfs = Some(mark_unfinished(env, owner));
                let restored = restore_marker(&lock, state, &env.paths.marker, owner);
                *marker = Some(match restored {
                    Ok(()) => MarkerRepair::Restored,
                    Err(error) => MarkerRepair::Failed(error),
                });
            }
            clear_flag(env, owner)?;
            Ok(Outcome::Closed(Reason::PhaseDone))
        }
        Verdict::Closed(reason) => {
            clear_flag(env, owner)?;
            Ok(Outcome::Closed(reason))
        }
    }
}

/// Records the first boot as done for a machine whose account is complete,
/// then takes the flag away. `state` is the state the gate decided from; the
/// gate only calls an account complete when a state names it, so none left is
/// a refusal. The initramfs images are marked for an update first, and that
/// mark goes to `initramfs`.
fn close_account(
    env: &Env<'_>,
    owner: u32,
    store: &Store,
    lock: &Lock,
    state: Option<&State>,
    initramfs: &mut Option<Result<(), SyncError>>,
) -> Result<(), ArmError> {
    let state = state.ok_or(ArmError::NoStateToClose)?;
    // The setup never touched the images after the disk step, and a skipped
    // disk step leaves a chosen keyboard out of them: they are marked first,
    // because this step never runs again once the marker is there. Only in
    // the `account-ready` phase, the one `record_done` accepts, as `finish`
    // does: a state it refuses gets no mark.
    if state.phase() == Phase::AccountReady {
        *initramfs = Some(mark_unfinished(env, owner));
    }
    record_done(store, lock, state, &env.paths.marker, owner)?;
    clear_flag(env, owner)?;
    Ok(())
}

/// Writes the flag file, creating its directory when it is missing.
fn raise_flag(env: &Env<'_>, owner: u32) -> Result<(), FileError> {
    let dir = TrustedDir::open_or_create(&env.paths.run_dir, owner)?;
    dir.publish(OsStr::new(FLAG_NAME), FLAG_CONTENT)
}

/// Removes the flag file. A missing file or directory is not an error; a
/// directory that is not trusted is, because nothing can be removed from it
/// safely.
pub(crate) fn clear_flag(env: &Env<'_>, owner: u32) -> Result<(), FileError> {
    match TrustedDir::open(&env.paths.run_dir, owner)? {
        Some(dir) => dir.remove(OsStr::new(FLAG_NAME)),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::accounts::fixtures::Machine;
    use crate::collect::fixtures::{euid, set_mode, Tree};
    use crate::error::{StoreError, UnsafeReason};
    use crate::gate::Unknown;
    use crate::state::Phase;
    use crate::sync_initramfs::STALE_MARKER;
    use crate::validate::UserName;

    /// A tree whose kernel command line says the machine is not a live ISO.
    fn tree() -> Tree {
        let tree = Tree::new();
        tree.write_file(&tree.paths.cmdline, "BOOT_IMAGE=/vmlinuz quiet\n", 0o644);
        tree
    }

    fn run(tree: &Tree, machine: &Machine) -> ArmReport {
        let runner = machine.runner();
        let env = tree.env(&runner);
        arm(&env, euid())
    }

    fn outcome_of(report: ArmReport) -> Outcome {
        report.outcome.unwrap()
    }

    fn flag(tree: &Tree) -> PathBuf {
        tree.paths.run_dir.join("armed")
    }

    fn marker_dir(tree: &Tree) -> PathBuf {
        tree.paths.marker.parent().unwrap().to_path_buf()
    }

    fn state_file(tree: &Tree) -> PathBuf {
        tree.paths.state_dir.join("state.json")
    }

    fn mode_of(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    /// Leaves a flag file as an earlier boot would have.
    fn plant_flag(tree: &Tree) {
        fs::create_dir_all(&tree.paths.run_dir).unwrap();
        set_mode(&tree.paths.run_dir, 0o755);
        fs::write(flag(tree), b"armed\n").unwrap();
    }

    fn store_state(tree: &Tree, state: &State) {
        let store = tree.open_store();
        let lock = store.lock().unwrap();
        store.write(&lock, state).unwrap();
    }

    fn stored_state(tree: &Tree) -> Option<State> {
        tree.open_store().read().unwrap()
    }

    fn pending() -> State {
        State::fresh()
            .begin_account(UserName::parse("ada").unwrap())
            .unwrap()
    }

    fn ready() -> State {
        pending().password_set().unwrap()
    }

    /// The machine of a finished first boot: one account in `wheel` with a
    /// password.
    fn finished_machine() -> Machine {
        Machine::empty()
            .with_user("ada", 1000, 1000)
            .with_wheel(998, &["ada"])
            .with_hash("ada", "$6$salt$digest")
    }

    #[test]
    fn an_empty_machine_arms_with_a_flag_of_the_right_content_and_mode() {
        let tree = tree();
        let report = run(&tree, &Machine::empty());
        assert!(report.problems.is_empty());
        assert_eq!(outcome_of(report), Outcome::Armed);
        assert_eq!(fs::read(flag(&tree)).unwrap(), b"armed\n");
        assert_eq!(mode_of(&flag(&tree)), 0o644);
        assert_eq!(mode_of(&tree.paths.run_dir), 0o755);
    }

    #[test]
    fn arming_does_not_create_the_state_file() {
        let tree = tree();
        assert_eq!(outcome_of(run(&tree, &Machine::empty())), Outcome::Armed);
        assert!(!state_file(&tree).exists());
    }

    #[test]
    fn a_fresh_state_file_arms_and_is_left_as_it_was() {
        let tree = tree();
        store_state(&tree, &State::fresh());
        let before = fs::read(state_file(&tree)).unwrap();
        assert_eq!(outcome_of(run(&tree, &Machine::empty())), Outcome::Armed);
        assert_eq!(fs::read(state_file(&tree)).unwrap(), before);
        assert!(flag(&tree).is_file());
    }

    #[test]
    fn a_pending_account_that_is_locked_and_in_wheel_arms_again() {
        let tree = tree();
        store_state(&tree, &pending());
        let machine = Machine::empty()
            .with_user("ada", 1000, 1000)
            .with_wheel(998, &["ada"])
            .with_hash("ada", "!");
        assert_eq!(outcome_of(run(&tree, &machine)), Outcome::Armed);
        assert_eq!(stored_state(&tree), Some(pending()));
    }

    #[test]
    fn an_existing_flag_directory_keeps_its_mode_and_the_flag_is_replaced() {
        let tree = tree();
        fs::create_dir(&tree.paths.run_dir).unwrap();
        set_mode(&tree.paths.run_dir, 0o750);
        fs::write(flag(&tree), b"stale and longer than the content").unwrap();
        assert_eq!(outcome_of(run(&tree, &Machine::empty())), Outcome::Armed);
        assert_eq!(mode_of(&tree.paths.run_dir), 0o750);
        assert_eq!(fs::read(flag(&tree)).unwrap(), b"armed\n");
    }

    #[test]
    fn the_live_iso_closes_the_gate_and_removes_a_stale_flag() {
        let tree = tree();
        fs::create_dir(&tree.paths.archiso_dir).unwrap();
        plant_flag(&tree);
        let report = run(&tree, &Machine::empty());
        assert_eq!(outcome_of(report), Outcome::Closed(Reason::LiveIso));
        assert!(!flag(&tree).exists());
    }

    #[test]
    fn a_closed_gate_with_no_flag_directory_creates_nothing() {
        let tree = tree();
        fs::create_dir(&tree.paths.archiso_dir).unwrap();
        let report = run(&tree, &Machine::empty());
        assert_eq!(outcome_of(report), Outcome::Closed(Reason::LiveIso));
        assert!(!tree.paths.run_dir.exists());
    }

    #[test]
    fn the_done_marker_closes_the_gate() {
        let tree = tree();
        fs::create_dir(marker_dir(&tree)).unwrap();
        fs::write(&tree.paths.marker, b"done\n").unwrap();
        plant_flag(&tree);
        let report = run(&tree, &Machine::empty());
        assert_eq!(outcome_of(report), Outcome::Closed(Reason::DoneMarker));
        assert!(!flag(&tree).exists());
    }

    #[test]
    fn two_accounts_close_the_gate() {
        let tree = tree();
        let machine = Machine::empty()
            .with_user("anna", 1000, 1000)
            .with_user("ada", 1001, 1001);
        plant_flag(&tree);
        let report = run(&tree, &machine);
        assert_eq!(outcome_of(report), Outcome::Closed(Reason::TooManyAccounts));
        assert!(!flag(&tree).exists());
    }

    #[test]
    fn a_complete_account_records_the_first_boot_as_done_and_removes_the_flag() {
        let tree = tree();
        store_state(&tree, &ready());
        plant_flag(&tree);
        let report = run(&tree, &finished_machine());
        assert_eq!(outcome_of(report), Outcome::RecordedDone);
        let state = stored_state(&tree).unwrap();
        assert_eq!(state.phase(), Phase::Done);
        assert_eq!(fs::read(&tree.paths.marker).unwrap(), b"done\n");
        assert_eq!(fs::read(stale(&tree)).unwrap(), b"stale\n");
        assert!(!flag(&tree).exists());
    }

    #[test]
    fn after_the_first_boot_is_recorded_the_next_run_finds_the_marker() {
        let tree = tree();
        store_state(&tree, &ready());
        assert_eq!(
            outcome_of(run(&tree, &finished_machine())),
            Outcome::RecordedDone
        );
        let again = run(&tree, &finished_machine());
        assert_eq!(outcome_of(again), Outcome::Closed(Reason::DoneMarker));
        assert!(!flag(&tree).exists());
    }

    #[test]
    fn a_complete_account_whose_marker_cannot_be_written_fails_with_the_state_done() {
        let tree = tree();
        store_state(&tree, &ready());
        plant_flag(&tree);
        fs::create_dir(marker_dir(&tree)).unwrap();
        set_mode(&marker_dir(&tree), 0o777);
        let report = run(&tree, &finished_machine());
        assert!(matches!(
            report.outcome,
            Err(ArmError::Done(DoneError::MarkerAfterState(
                FileError::Unsafe {
                    reason: UnsafeReason::Permissions { .. },
                    ..
                }
            )))
        ));
        assert!(report.flag_left.is_none());
        // The mark was written before the marker failed.
        assert!(matches!(report.initramfs, Some(Ok(()))));
        assert_eq!(fs::read(stale(&tree)).unwrap(), b"stale\n");
        assert_eq!(stored_state(&tree).unwrap().phase(), Phase::Done);
        assert!(!flag(&tree).exists());
    }

    #[test]
    fn a_corrupt_state_file_closes_the_gate_and_removes_the_flag() {
        let tree = tree();
        tree.write_file(&state_file(&tree), "not json", 0o600);
        plant_flag(&tree);
        let report = run(&tree, &Machine::empty());
        assert_eq!(report.problems.len(), 1);
        assert_eq!(report.problems[0].fact, Unknown::State);
        assert_eq!(
            outcome_of(report),
            Outcome::Closed(Reason::UnknownFact(Unknown::State))
        );
        assert!(!flag(&tree).exists());
    }

    #[test]
    fn an_account_list_that_cannot_be_established_closes_the_gate() {
        let tree = tree();
        symlink("/nowhere", &tree.paths.pwd_lock).unwrap();
        plant_flag(&tree);
        let report = run(&tree, &Machine::empty());
        assert_eq!(report.problems[0].fact, Unknown::Accounts);
        assert_eq!(
            outcome_of(report),
            Outcome::Closed(Reason::UnknownFact(Unknown::Accounts))
        );
        assert!(!flag(&tree).exists());
    }

    #[test]
    fn a_missing_store_directory_fails_and_removes_the_flag() {
        let tree = tree();
        fs::remove_dir_all(&tree.paths.state_dir).unwrap();
        plant_flag(&tree);
        let report = run(&tree, &Machine::empty());
        assert!(matches!(
            report.outcome,
            Err(ArmError::Store(StoreError::Io { .. }))
        ));
        assert!(report.flag_left.is_none());
        assert!(!flag(&tree).exists());
    }

    #[test]
    fn a_store_directory_open_to_others_fails_and_removes_the_flag() {
        let tree = tree();
        set_mode(&tree.paths.state_dir, 0o755);
        plant_flag(&tree);
        let report = run(&tree, &Machine::empty());
        assert!(matches!(
            report.outcome,
            Err(ArmError::Store(StoreError::Unsafe { .. }))
        ));
        assert!(!flag(&tree).exists());
    }

    #[test]
    fn a_state_lock_held_by_another_handle_fails_with_busy_and_removes_the_flag() {
        let tree = tree();
        plant_flag(&tree);
        let other = tree.open_store();
        let _held = other.lock().unwrap();
        let report = run(&tree, &Machine::empty());
        assert!(matches!(
            report.outcome,
            Err(ArmError::Store(StoreError::Busy))
        ));
        assert!(!flag(&tree).exists());
    }

    #[test]
    fn a_flag_directory_that_is_a_symbolic_link_is_refused_and_nothing_goes_through_it() {
        let tree = tree();
        let elsewhere = tree.root().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        set_mode(&elsewhere, 0o755);
        symlink(&elsewhere, &tree.paths.run_dir).unwrap();
        let report = run(&tree, &Machine::empty());
        assert!(matches!(
            report.outcome,
            Err(ArmError::Flag(FileError::Unsafe { .. }))
        ));
        assert!(report.flag_left.is_some());
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
    }

    #[test]
    fn nothing_is_removed_through_a_symbolic_link_when_the_gate_is_closed() {
        let tree = tree();
        fs::create_dir(&tree.paths.archiso_dir).unwrap();
        let elsewhere = tree.root().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        set_mode(&elsewhere, 0o755);
        fs::write(elsewhere.join("armed"), b"armed\n").unwrap();
        symlink(&elsewhere, &tree.paths.run_dir).unwrap();
        let report = run(&tree, &Machine::empty());
        assert!(matches!(
            report.outcome,
            Err(ArmError::Flag(FileError::Unsafe { .. }))
        ));
        assert!(elsewhere.join("armed").is_file());
    }

    #[test]
    fn a_flag_directory_that_others_can_write_to_is_refused() {
        let tree = tree();
        fs::create_dir(&tree.paths.run_dir).unwrap();
        set_mode(&tree.paths.run_dir, 0o777);
        let report = run(&tree, &Machine::empty());
        assert!(matches!(
            report.outcome,
            Err(ArmError::Flag(FileError::Unsafe {
                reason: UnsafeReason::Permissions { .. },
                ..
            }))
        ));
        assert!(!flag(&tree).exists());
    }

    #[test]
    fn a_flag_directory_of_another_owner_is_refused() {
        let tree = tree();
        let runner = Machine::empty().runner();
        let env = tree.env(&runner);
        fs::create_dir(&tree.paths.run_dir).unwrap();
        set_mode(&tree.paths.run_dir, 0o755);
        assert!(matches!(
            raise_flag(&env, euid() + 1),
            Err(FileError::Unsafe {
                reason: UnsafeReason::WrongOwner { .. },
                ..
            })
        ));
        assert!(matches!(
            clear_flag(&env, euid() + 1),
            Err(FileError::Unsafe {
                reason: UnsafeReason::WrongOwner { .. },
                ..
            })
        ));
    }

    #[test]
    fn running_twice_gives_the_same_answer() {
        let tree = tree();
        for _ in 0..2 {
            assert_eq!(outcome_of(run(&tree, &Machine::empty())), Outcome::Armed);
            assert_eq!(fs::read(flag(&tree)).unwrap(), b"armed\n");
        }
        fs::create_dir(&tree.paths.archiso_dir).unwrap();
        for _ in 0..2 {
            let report = run(&tree, &Machine::empty());
            assert_eq!(outcome_of(report), Outcome::Closed(Reason::LiveIso));
            assert!(!flag(&tree).exists());
        }
    }

    #[test]
    fn a_complete_account_with_no_state_to_close_is_refused() {
        let tree = tree();
        let runner = Machine::empty().runner();
        let env = tree.env(&runner);
        let store = tree.open_store();
        let lock = store.lock().unwrap();
        let mut initramfs = None;
        let result = close_account(&env, euid(), &store, &lock, None, &mut initramfs);
        assert!(matches!(result, Err(ArmError::NoStateToClose)));
        assert!(initramfs.is_none());
        assert!(!stale(&tree).exists());
        assert!(!tree.paths.marker.exists());
        assert_eq!(store.read().unwrap(), None);
    }

    #[test]
    fn a_state_that_record_done_refuses_gets_no_mark_of_the_initramfs() {
        let tree = tree();
        store_state(&tree, &pending());
        let runner = Machine::empty().runner();
        let env = tree.env(&runner);
        let store = tree.open_store();
        let lock = store.lock().unwrap();
        let mut initramfs = None;
        let result = close_account(
            &env,
            euid(),
            &store,
            &lock,
            Some(&pending()),
            &mut initramfs,
        );
        assert!(
            matches!(result, Err(ArmError::Done(DoneError::Transition(_)))),
            "{result:?}"
        );
        assert!(initramfs.is_none());
        assert!(!stale(&tree).exists());
        assert!(!tree.paths.marker.exists());
        assert_eq!(store.read().unwrap(), Some(pending()));
    }

    fn done() -> State {
        ready().finish().unwrap()
    }

    /// The mark of an initramfs update that the resume unit looks for.
    fn stale(tree: &Tree) -> PathBuf {
        tree.paths.state_dir.join(STALE_MARKER)
    }

    /// Asserts that the arming run wrote neither the done marker's repair nor
    /// the mark of the initramfs update.
    fn assert_no_repair(tree: &Tree, report: &ArmReport, case: &str) {
        assert!(report.marker.is_none(), "{case}");
        assert!(report.initramfs.is_none(), "{case}");
        assert!(!stale(tree).exists(), "{case}");
    }

    /// Whether the initramfs update would do anything: the conditions of its
    /// own gate, a done marker that is a regular file of the owner and no flag.
    fn initramfs_may_run(tree: &Tree) -> bool {
        let marker = fs::symlink_metadata(&tree.paths.marker);
        let done = marker.is_ok_and(|meta| meta.file_type().is_file() && meta.uid() == euid());
        done && fs::symlink_metadata(flag(tree)).is_err()
    }

    #[test]
    fn a_done_state_without_its_marker_has_the_marker_written_again_and_the_flag_removed() {
        let tree = tree();
        store_state(&tree, &done());
        plant_flag(&tree);
        assert!(!initramfs_may_run(&tree));
        let report = run(&tree, &finished_machine());
        assert!(matches!(report.marker, Some(MarkerRepair::Restored)));
        assert!(matches!(report.initramfs, Some(Ok(()))));
        assert_eq!(
            report.journal_lines(),
            ["closed: phase-done", "initramfs-marked", "marker-restored"]
        );
        assert_eq!(fs::read(stale(&tree)).unwrap(), b"stale\n");
        assert_eq!(outcome_of(report), Outcome::Closed(Reason::PhaseDone));
        assert_eq!(fs::read(&tree.paths.marker).unwrap(), b"done\n");
        assert_eq!(mode_of(&tree.paths.marker), 0o644);
        assert!(!flag(&tree).exists());
        assert_eq!(stored_state(&tree), Some(done()));
        assert!(initramfs_may_run(&tree));
    }

    #[test]
    fn once_the_marker_is_written_again_the_next_run_finds_it_and_writes_nothing() {
        let tree = tree();
        store_state(&tree, &done());
        run(&tree, &finished_machine());
        let again = run(&tree, &finished_machine());
        assert!(again.marker.is_none());
        assert!(again.initramfs.is_none());
        assert_eq!(outcome_of(again), Outcome::Closed(Reason::DoneMarker));
    }

    #[test]
    fn a_marker_that_is_there_is_never_written_again_whatever_its_form() {
        for form in ["file", "directory", "link"] {
            let tree = tree();
            store_state(&tree, &done());
            fs::create_dir(marker_dir(&tree)).unwrap();
            set_mode(&marker_dir(&tree), 0o755);
            match form {
                "file" => fs::write(&tree.paths.marker, b"kept\n").unwrap(),
                "directory" => fs::create_dir(&tree.paths.marker).unwrap(),
                _ => symlink("/nowhere", &tree.paths.marker).unwrap(),
            }
            let report = run(&tree, &finished_machine());
            assert_no_repair(&tree, &report, form);
            assert_eq!(
                outcome_of(report),
                Outcome::Closed(Reason::DoneMarker),
                "{form}"
            );
            let meta = fs::symlink_metadata(&tree.paths.marker).unwrap();
            match form {
                "file" => assert_eq!(fs::read(&tree.paths.marker).unwrap(), b"kept\n"),
                "directory" => assert!(meta.is_dir()),
                _ => assert!(meta.file_type().is_symlink()),
            }
        }
    }

    #[test]
    fn a_marker_that_cannot_be_written_again_is_reported_and_the_gate_stays_closed() {
        for mode in [0o775, 0o777] {
            let tree = tree();
            store_state(&tree, &done());
            plant_flag(&tree);
            fs::create_dir(marker_dir(&tree)).unwrap();
            set_mode(&marker_dir(&tree), mode);
            let report = run(&tree, &finished_machine());
            assert!(
                matches!(
                    report.marker,
                    Some(MarkerRepair::Failed(DoneError::MarkerAfterState(
                        FileError::Unsafe {
                            reason: UnsafeReason::Permissions { .. },
                            ..
                        }
                    )))
                ),
                "{mode:o}"
            );
            assert!(report.flag_left.is_none());
            assert!(matches!(report.initramfs, Some(Ok(()))));
            let lines = report.journal_lines();
            assert_eq!(lines.len(), 3, "{lines:?}");
            assert_eq!(lines[0], "closed: phase-done");
            assert_eq!(lines[1], "initramfs-marked");
            assert!(
                lines[2].starts_with("marker-not-restored: refused: "),
                "{}",
                lines[2]
            );
            let root = tree.root().to_string_lossy().into_owned();
            assert!(!lines[2].contains(&root), "{}", lines[2]);
            // The next boot runs this step again and the resume unit finds
            // the mark: nothing is lost while the marker cannot be written.
            assert!(stale(&tree).is_file());
            assert_eq!(outcome_of(report), Outcome::Closed(Reason::PhaseDone));
            assert!(!tree.paths.marker.exists());
            assert!(!flag(&tree).exists());
            assert_eq!(stored_state(&tree), Some(done()));
        }
    }

    #[test]
    fn a_marker_directory_that_is_a_symbolic_link_is_not_written_through() {
        let tree = tree();
        store_state(&tree, &done());
        let elsewhere = tree.root().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        set_mode(&elsewhere, 0o755);
        symlink(&elsewhere, marker_dir(&tree)).unwrap();
        let report = run(&tree, &finished_machine());
        assert!(matches!(
            report.marker,
            Some(MarkerRepair::Failed(DoneError::MarkerAfterState(
                FileError::Unsafe { .. }
            )))
        ));
        assert!(matches!(report.initramfs, Some(Ok(()))));
        assert_eq!(outcome_of(report), Outcome::Closed(Reason::PhaseDone));
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
        assert!(stale(&tree).is_file());
    }

    #[test]
    fn a_marker_that_cannot_be_looked_at_is_not_written() {
        let tree = tree();
        store_state(&tree, &done());
        // The marker's directory is a file: the marker is an unknown fact.
        fs::write(marker_dir(&tree), b"").unwrap();
        let report = run(&tree, &finished_machine());
        assert_no_repair(&tree, &report, "unknown marker");
        assert_eq!(
            outcome_of(report),
            Outcome::Closed(Reason::UnknownFact(Unknown::DoneMarker))
        );
        assert_eq!(fs::read(marker_dir(&tree)).unwrap(), b"");
    }

    #[test]
    fn the_live_iso_with_a_done_state_writes_no_marker() {
        let tree = tree();
        store_state(&tree, &done());
        fs::create_dir(&tree.paths.archiso_dir).unwrap();
        let report = run(&tree, &finished_machine());
        assert_no_repair(&tree, &report, "live iso");
        assert_eq!(outcome_of(report), Outcome::Closed(Reason::LiveIso));
        assert!(!marker_dir(&tree).exists());
    }

    #[test]
    fn an_unknown_state_or_account_list_writes_no_marker() {
        let corrupt = tree();
        corrupt.write_file(&state_file(&corrupt), "not json", 0o600);
        let report = run(&corrupt, &finished_machine());
        assert_no_repair(&corrupt, &report, "unknown state");
        assert!(!marker_dir(&corrupt).exists());

        let unlisted = tree();
        store_state(&unlisted, &done());
        symlink("/nowhere", &unlisted.paths.pwd_lock).unwrap();
        let report = run(&unlisted, &finished_machine());
        assert_no_repair(&unlisted, &report, "unknown accounts");
        assert_eq!(
            outcome_of(report),
            Outcome::Closed(Reason::UnknownFact(Unknown::Accounts))
        );
        assert!(!marker_dir(&unlisted).exists());
    }

    #[test]
    fn states_that_are_not_done_never_get_a_marker_from_the_arming_step() {
        for (state, machine) in [
            (State::fresh(), Machine::empty()),
            (pending(), Machine::empty()),
            (ready(), Machine::empty()),
        ] {
            let tree = tree();
            store_state(&tree, &state);
            let report = run(&tree, &machine);
            assert_no_repair(&tree, &report, state.phase().name());
            assert!(!marker_dir(&tree).exists(), "{:?}", state.phase());
        }
    }

    #[test]
    fn closing_a_complete_account_marks_the_initramfs_for_an_update() {
        let tree = tree();
        store_state(&tree, &ready());
        plant_flag(&tree);
        let report = run(&tree, &finished_machine());
        assert!(report.marker.is_none());
        assert!(matches!(report.initramfs, Some(Ok(()))));
        assert_eq!(
            report.journal_lines(),
            ["recorded-done", "initramfs-marked"]
        );
        assert_eq!(outcome_of(report), Outcome::RecordedDone);
        assert_eq!(fs::read(stale(&tree)).unwrap(), b"stale\n");
        assert!(initramfs_may_run(&tree));
    }

    #[test]
    fn a_complete_account_whose_mark_cannot_be_written_is_recorded_done_all_the_same() {
        let tree = tree();
        store_state(&tree, &ready());
        // A directory in the mark's place makes its final rename fail.
        fs::create_dir(stale(&tree)).unwrap();
        let report = run(&tree, &finished_machine());
        assert!(
            matches!(report.initramfs, Some(Err(SyncError::Marker(_)))),
            "{:?}",
            report.initramfs
        );
        let lines = report.journal_lines();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(lines[0], "recorded-done");
        assert!(
            lines[1].starts_with("initramfs-not-marked: "),
            "{}",
            lines[1]
        );
        let root = tree.root().to_string_lossy().into_owned();
        assert!(!lines[1].contains(&root), "{}", lines[1]);
        assert_eq!(outcome_of(report), Outcome::RecordedDone);
        assert_eq!(fs::read(&tree.paths.marker).unwrap(), b"done\n");
        assert!(stale(&tree).is_dir());
    }

    #[test]
    fn a_mark_that_cannot_be_written_is_reported_and_the_marker_is_written_all_the_same() {
        let tree = tree();
        store_state(&tree, &done());
        plant_flag(&tree);
        // A directory in the mark's place makes its final rename fail.
        fs::create_dir(stale(&tree)).unwrap();
        let report = run(&tree, &finished_machine());
        assert!(
            matches!(report.initramfs, Some(Err(SyncError::Marker(_)))),
            "{:?}",
            report.initramfs
        );
        assert!(matches!(report.marker, Some(MarkerRepair::Restored)));
        let lines = report.journal_lines();
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(
            lines[1].starts_with("initramfs-not-marked: "),
            "{}",
            lines[1]
        );
        let root = tree.root().to_string_lossy().into_owned();
        assert!(!lines[1].contains(&root), "{}", lines[1]);
        assert_eq!(lines[2], "marker-restored");
        assert_eq!(outcome_of(report), Outcome::Closed(Reason::PhaseDone));
        assert_eq!(fs::read(&tree.paths.marker).unwrap(), b"done\n");
        assert!(!flag(&tree).exists());
        assert!(stale(&tree).is_dir());
    }

    #[test]
    fn a_mark_left_by_a_cut_run_is_written_again_without_an_error() {
        let tree = tree();
        store_state(&tree, &done());
        fs::write(stale(&tree), b"stale\n").unwrap();
        let report = run(&tree, &finished_machine());
        assert!(matches!(report.initramfs, Some(Ok(()))));
        assert!(matches!(report.marker, Some(MarkerRepair::Restored)));
        assert_eq!(fs::read(stale(&tree)).unwrap(), b"stale\n");
    }

    #[test]
    fn a_state_lock_held_by_another_handle_writes_no_marker() {
        let tree = tree();
        store_state(&tree, &done());
        let other = tree.open_store();
        let _held = other.lock().unwrap();
        let report = run(&tree, &finished_machine());
        assert!(matches!(
            report.outcome,
            Err(ArmError::Store(StoreError::Busy))
        ));
        assert_no_repair(&tree, &report, "lock held");
        assert!(!marker_dir(&tree).exists());
    }

    #[test]
    fn the_journal_says_what_was_decided_in_one_line() {
        let tree = tree();
        assert_eq!(run(&tree, &Machine::empty()).journal_lines(), ["armed"]);
        fs::create_dir(&tree.paths.archiso_dir).unwrap();
        assert_eq!(
            run(&tree, &Machine::empty()).journal_lines(),
            ["closed: live-iso"]
        );
        fs::remove_dir(&tree.paths.archiso_dir).unwrap();
        store_state(&tree, &ready());
        // Recording a complete account also marks the images: a second line.
        assert_eq!(
            run(&tree, &finished_machine()).journal_lines(),
            ["recorded-done", "initramfs-marked"]
        );
    }

    #[test]
    fn the_journal_says_why_the_step_failed_and_which_facts_are_unknown() {
        let tree = tree();
        tree.write_file(&state_file(&tree), "not json", 0o600);
        let lines = run(&tree, &Machine::empty()).journal_lines();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], "closed: unknown-state");
        assert!(lines[1].starts_with("problem: state "), "{}", lines[1]);
        assert!(lines[1].contains("state.json"), "{}", lines[1]);

        fs::remove_dir_all(&tree.paths.state_dir).unwrap();
        let lines = run(&tree, &Machine::empty()).journal_lines();
        assert_eq!(lines.len(), 1);
        assert!(
            lines[0].starts_with("failed: state store: "),
            "{}",
            lines[0]
        );
    }

    #[test]
    fn the_journal_says_when_the_flag_could_not_be_removed() {
        let tree = tree();
        let elsewhere = tree.root().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        set_mode(&elsewhere, 0o755);
        symlink(&elsewhere, &tree.paths.run_dir).unwrap();
        let lines = run(&tree, &Machine::empty()).journal_lines();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("failed: flag file: "), "{}", lines[0]);
        assert!(lines[1].starts_with("flag-left: "), "{}", lines[1]);
    }

    #[test]
    fn the_journal_never_carries_the_text_of_a_listing() {
        let tree = tree();
        let mut machine = Machine::empty();
        machine
            .passwd
            .push("leaky-name:x:not-a-uid:1000:::".to_owned());
        let lines = run(&tree, &machine).journal_lines();
        let text = lines.join("\n");
        assert!(text.contains("problem: accounts "), "{text}");
        assert!(
            !text.contains("leaky-name") && !text.contains("not-a-uid"),
            "{text}"
        );
    }
}

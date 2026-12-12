//! Closing the first boot on the greeter's request.
//!
//! The records come first, and only a failure up to and including the write of
//! the state can fail the operation: the `done` phase in the state file and the
//! marker file each close the gate alone. The state is written first, so a
//! marker that cannot be written leaves the gate closed all the same; that
//! failure is then a note like the cleanup ones, never an error, because an
//! error would end the call before the cleanups and a retry is refused once the
//! phase is `done`. What follows the records is cleanup, and a cleanup that
//! fails is reported and never turned into an error. The flag only keeps the
//! console unit from starting, and the socket would only answer
//! `already-configured`, so a failure of either one leaves nothing open. The
//! temporary key files the change of the disk passphrase deletes itself are
//! swept last: one left by a change that was cut no longer opens its volume,
//! and the note of a sweep that failed names no file.
//!
//! Before the records, a ready account has the initramfs images marked for an
//! update, which `hyprnux-initramfs-resume.service` starts at the next boot:
//! the images follow the console file only once the done marker is there, so a
//! keyboard chosen while the disk step was skipped would otherwise stay out of
//! them. The mark comes first because nothing runs this again once the marker
//! is there; a mark left without a marker does nothing. A mark that cannot be
//! written is a note, never an error.

use crate::arm::clear_flag;
use crate::collect::Env;
use crate::disk;
use crate::done::record_done;
use crate::error::{DoneError, FinishError};
use crate::process::{Call, Program};
use crate::state::{Phase, State};
use crate::store::Store;
use crate::sync_initramfs::mark_unfinished;

/// The unit of the engine's socket.
const SOCKET_UNIT: &str = "hyprnux-firstboot.socket";
/// The exit code of `systemctl` when it did what it was asked.
const EXIT_OK: i32 = 0;

/// Closes the first boot: records it as done, then removes the armed flag, stops
/// the engine's socket and sweeps the temporary key files a change of the disk
/// passphrase that was cut left behind.
///
/// The state lock is taken first and held until the function returns, so
/// nothing else changes the state while the records are written and the
/// cleanups run. The records are written by [`record_done`], which refuses every
/// phase but `account-ready` before it writes anything; its error is this
/// function's error, and no cleanup runs, except for two cases where the state
/// was written as `done`: when only the marker failed
/// ([`DoneError::MarkerAfterState`]), or when the flush of the state directory
/// failed after the rename ([`DoneError::StateUnflushed`], the marker's own
/// failure as a second note if it had one). The gate is then closed, so the
/// three cleanups run as usual and the function succeeds, with that failure as
/// the first note. Once the gate is closed, a cleanup that fails becomes a note
/// in the result and the function succeeds all the same. A note names a file or
/// a program and the reason, and never a request value or the output of a
/// program.
///
/// A state in the `account-ready` phase, the one [`record_done`] accepts, has
/// the initramfs images marked for an update before the records are written;
/// a mark that cannot be written is a note after the records' own, and names
/// no path.
pub fn finish(env: &Env<'_>, store: &Store) -> Result<Vec<String>, FinishError> {
    let lock = store.lock()?;
    let state = store.read()?.unwrap_or_else(State::fresh);
    // Marked before the records: once the marker is there nothing runs this
    // again, so a cut between the two writes must leave the mark.
    let marked =
        (state.phase() == Phase::AccountReady).then(|| mark_unfinished(env, store.owner()));
    let mut notes = Vec::new();
    match record_done(store, &lock, &state, &env.paths.marker, store.owner()) {
        Ok(()) => {}
        Err(DoneError::MarkerAfterState(error)) => {
            notes.push(format!("the done marker could not be written: {error}"));
        }
        Err(DoneError::StateUnflushed { flush, marker }) => {
            notes.push(format!(
                "the state is done but its directory could not be flushed: {flush}"
            ));
            if let Some(error) = marker {
                notes.push(format!("the done marker could not be written: {error}"));
            }
        }
        Err(error) => return Err(error.into()),
    }
    if let Some(Err(error)) = marked {
        // The error's text names no path (see `SyncError`).
        notes.push(error.to_string());
    }
    notes.extend(remove_flag(env, store.owner()));
    notes.extend(stop_socket(env));
    notes.extend(disk::remove_temporary_keys(env, store.owner()));
    Ok(notes)
}

/// Removes the armed flag. The result is the note for the journal when it
/// could not be removed; a flag or a directory that is not there is nothing to
/// note.
fn remove_flag(env: &Env<'_>, owner: u32) -> Option<String> {
    clear_flag(env, owner)
        .err()
        .map(|error| format!("the armed flag could not be removed: {error}"))
}

/// Stops the engine's socket, so that no later client reaches the engine. The
/// result is the note for the journal when it could not be stopped.
fn stop_socket(env: &Env<'_>) -> Option<String> {
    let call = Call::new(Program::Systemctl).arg("stop").arg(SOCKET_UNIT);
    match env.runner.run(&call) {
        Ok(output) if output.code == EXIT_OK => None,
        Ok(output) => Some(format!(
            "{} exited with code {} stopping the socket",
            call.program().name(),
            output.code
        )),
        Err(error) => Some(format!("the socket could not be stopped: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;
    use std::time::Duration;

    use super::*;
    use crate::arm::FLAG_NAME;
    use crate::collect::fixtures::{set_mode, Tree};
    use crate::error::{DoneError, ProcessError, StoreError, TransitionError};
    use crate::process::fake::{exit, FakeRunner};
    use crate::state::{Op, Phase};
    use crate::sync_initramfs::STALE_MARKER;
    use crate::validate::UserName;

    /// The flag file of `tree`.
    fn flag(tree: &Tree) -> PathBuf {
        tree.paths.run_dir.join(FLAG_NAME)
    }

    /// A tree whose flag file is in place, as the arming step leaves it.
    fn armed_tree() -> Tree {
        let tree = Tree::new();
        fs::create_dir_all(&tree.paths.run_dir).unwrap();
        // The directory must be one the engine trusts whatever the umask is.
        set_mode(&tree.paths.run_dir, 0o755);
        tree.write_file(&flag(&tree), "armed\n", 0o644);
        tree
    }

    /// The state of a machine in `phase`, built only by its transitions.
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

    fn store_state(tree: &Tree, state: &State) {
        let store = tree.open_store();
        let lock = store.lock().unwrap();
        store.write(&lock, state).unwrap();
    }

    fn stored_state(tree: &Tree) -> Option<State> {
        tree.open_store().read().unwrap()
    }

    fn finish_in(tree: &Tree, runner: &FakeRunner) -> Result<Vec<String>, FinishError> {
        let env = tree.env(runner);
        let store = tree.open_store();
        finish(&env, &store)
    }

    /// A runner whose every program succeeds.
    fn succeeding() -> FakeRunner {
        FakeRunner::new(|_| exit(0, ""))
    }

    /// The one call that stops the engine's socket.
    fn stop_call() -> Call {
        Call::new(Program::Systemctl)
            .arg("stop")
            .arg("hyprnux-firstboot.socket")
    }

    /// The mark of an initramfs update that the resume unit looks for.
    fn stale(tree: &Tree) -> PathBuf {
        tree.paths.state_dir.join(STALE_MARKER)
    }

    /// Asserts the closed first boot: the state is `done`, the marker says so
    /// and the flag is gone.
    fn assert_closed(tree: &Tree) {
        assert_eq!(stored_state(tree).unwrap().phase(), Phase::Done);
        assert_eq!(fs::read(&tree.paths.marker).unwrap(), b"done\n");
        assert!(!flag(tree).exists());
    }

    #[test]
    fn a_ready_account_closes_the_first_boot_and_every_record_is_in_place() {
        let tree = armed_tree();
        store_state(&tree, &state_in(Phase::AccountReady));
        let runner = succeeding();
        let notes = finish_in(&tree, &runner).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_closed(&tree);
        assert_eq!(fs::read(stale(&tree)).unwrap(), b"stale\n");
        assert_eq!(runner.calls(), [stop_call()]);
    }

    #[test]
    fn a_mark_that_cannot_be_written_is_a_note_and_the_first_boot_closes_all_the_same() {
        let tree = armed_tree();
        store_state(&tree, &state_in(Phase::AccountReady));
        // A directory in the mark's place makes its final rename fail.
        fs::create_dir(stale(&tree)).unwrap();
        let runner = succeeding();
        let notes = finish_in(&tree, &runner).unwrap();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].starts_with("the marker of an unfinished initramfs update cannot be kept: "),
            "{notes:?}"
        );
        let root = tree.root().to_string_lossy().into_owned();
        assert!(!notes[0].contains(&root), "{}", notes[0]);
        assert_closed(&tree);
        assert!(stale(&tree).is_dir());
        assert_eq!(runner.calls(), [stop_call()]);
    }

    #[test]
    fn a_mark_left_by_a_cut_finish_is_written_again_without_a_note() {
        let tree = armed_tree();
        store_state(&tree, &state_in(Phase::AccountReady));
        fs::write(stale(&tree), b"stale\n").unwrap();
        let notes = finish_in(&tree, &succeeding()).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_closed(&tree);
        assert_eq!(fs::read(stale(&tree)).unwrap(), b"stale\n");
    }

    #[test]
    fn finishing_never_takes_longer_than_the_time_limit_the_protocol_documents() {
        // The programs' limits and ten seconds for the files fit the row of
        // the "Time limits" table of `docs/wire-protocol.md`.
        let tree = armed_tree();
        store_state(&tree, &state_in(Phase::AccountReady));
        let runner = succeeding();
        finish_in(&tree, &runner).unwrap();
        let limits: Duration = runner.calls().iter().map(Call::time_limit).sum();
        let seconds = crate::protocol_doc::seconds("`finish`");
        assert!(limits + crate::protocol_doc::MARGIN <= Duration::from_secs(seconds));
    }

    #[test]
    fn every_phase_but_a_ready_account_is_refused_and_nothing_is_touched() {
        for phase in [Phase::Fresh, Phase::PendingPassword, Phase::Done] {
            let tree = armed_tree();
            let before = state_in(phase);
            store_state(&tree, &before);
            let runner = succeeding();
            let error = finish_in(&tree, &runner).unwrap_err();
            assert!(
                matches!(
                    error,
                    FinishError::Done(DoneError::Transition(TransitionError::WrongPhase {
                        op: Op::Finish,
                        ..
                    }))
                ),
                "{}",
                phase.name()
            );
            assert_eq!(stored_state(&tree), Some(before), "{}", phase.name());
            assert!(!tree.paths.marker.exists(), "{}", phase.name());
            assert!(!stale(&tree).exists(), "{}", phase.name());
            assert!(flag(&tree).exists(), "{}", phase.name());
            assert!(runner.calls().is_empty(), "{}", phase.name());
        }
    }

    #[test]
    fn a_machine_with_no_state_file_is_a_fresh_one_and_is_refused() {
        let tree = armed_tree();
        let runner = succeeding();
        let error = finish_in(&tree, &runner).unwrap_err();
        assert!(matches!(error, FinishError::Done(DoneError::Transition(_))));
        assert_eq!(stored_state(&tree), None);
        assert!(!tree.paths.marker.exists());
        assert!(!stale(&tree).exists());
        assert!(flag(&tree).exists());
        assert!(runner.calls().is_empty());
    }

    #[test]
    fn a_socket_that_will_not_stop_is_a_note_and_the_records_stay() {
        let tree = armed_tree();
        store_state(&tree, &state_in(Phase::AccountReady));
        let runner = FakeRunner::new(|_| exit(5, ""));
        let notes = finish_in(&tree, &runner).unwrap();
        assert_eq!(notes, ["systemctl exited with code 5 stopping the socket"]);
        assert_closed(&tree);
    }

    #[test]
    fn a_program_that_cannot_be_started_is_a_note_and_the_records_stay() {
        let tree = armed_tree();
        store_state(&tree, &state_in(Phase::AccountReady));
        let runner = FakeRunner::new(|call| {
            Err(ProcessError::Spawn {
                program: call.program(),
                source: io::ErrorKind::NotFound.into(),
            })
        });
        let notes = finish_in(&tree, &runner).unwrap();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].starts_with("the socket could not be stopped: systemctl"),
            "{notes:?}"
        );
        assert_closed(&tree);
    }

    #[test]
    fn a_missing_run_directory_leaves_nothing_to_remove_and_no_note() {
        let tree = Tree::new();
        store_state(&tree, &state_in(Phase::AccountReady));
        let runner = succeeding();
        let notes = finish_in(&tree, &runner).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(stored_state(&tree).unwrap().phase(), Phase::Done);
        assert_eq!(fs::read(&tree.paths.marker).unwrap(), b"done\n");
        assert_eq!(runner.calls(), [stop_call()]);
    }

    #[test]
    fn a_flag_that_cannot_be_removed_is_a_note_and_the_socket_is_still_stopped() {
        let tree = armed_tree();
        store_state(&tree, &state_in(Phase::AccountReady));
        // A directory in the flag's place cannot be unlinked.
        fs::remove_file(flag(&tree)).unwrap();
        fs::create_dir(flag(&tree)).unwrap();
        let runner = succeeding();
        let notes = finish_in(&tree, &runner).unwrap();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].starts_with("the armed flag could not be removed: "),
            "{notes:?}"
        );
        assert_eq!(stored_state(&tree).unwrap().phase(), Phase::Done);
        assert_eq!(fs::read(&tree.paths.marker).unwrap(), b"done\n");
        assert_eq!(runner.calls(), [stop_call()]);
    }

    #[test]
    fn a_run_directory_that_is_not_trusted_is_a_note() {
        let tree = armed_tree();
        store_state(&tree, &state_in(Phase::AccountReady));
        set_mode(&tree.paths.run_dir, 0o777);
        let notes = finish_in(&tree, &succeeding()).unwrap();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].starts_with("the armed flag could not be removed: "),
            "{notes:?}"
        );
        assert!(flag(&tree).exists());
        assert_eq!(stored_state(&tree).unwrap().phase(), Phase::Done);
    }

    /// A directory in the marker's place, in a marker directory that is
    /// trusted: the final rename of the marker fails after the state is
    /// written.
    fn block_marker_with_a_directory(tree: &Tree) {
        let marker_dir = tree.paths.marker.parent().unwrap();
        fs::create_dir(marker_dir).unwrap();
        set_mode(marker_dir, 0o755);
        fs::create_dir(&tree.paths.marker).unwrap();
    }

    #[test]
    fn a_marker_that_cannot_be_written_is_a_note_and_every_cleanup_still_runs() {
        let tree = tree_with_keys();
        store_state(&tree, &state_in(Phase::AccountReady));
        block_marker_with_a_directory(&tree);
        let runner = succeeding();
        let notes = finish_in(&tree, &runner).unwrap();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].starts_with("the done marker could not be written: "),
            "{notes:?}"
        );
        // The state alone closes the gate, and the mark came before both.
        assert_eq!(stored_state(&tree).unwrap().phase(), Phase::Done);
        assert!(tree.paths.marker.is_dir());
        assert_eq!(fs::read(stale(&tree)).unwrap(), b"stale\n");
        // The three cleanups ran.
        assert!(!flag(&tree).exists());
        assert_eq!(runner.calls(), [stop_call()]);
        assert_eq!(key_names(&tree), ["hyprnux-data.key", "notes.txt"]);
    }

    /// Finishes in `tree` with the flush of the state directory failing right
    /// after the rename of the `done` state.
    fn finish_with_an_unflushed_state(
        tree: &Tree,
        runner: &FakeRunner,
    ) -> Result<Vec<String>, FinishError> {
        let env = tree.env(runner);
        let store = tree.open_store();
        store.fail_next_dir_flush();
        finish(&env, &store)
    }

    #[test]
    fn a_state_directory_that_cannot_be_flushed_is_a_note_and_every_cleanup_still_runs() {
        let tree = tree_with_keys();
        store_state(&tree, &state_in(Phase::AccountReady));
        let runner = succeeding();
        let notes = finish_with_an_unflushed_state(&tree, &runner).unwrap();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].starts_with("the state is done but its directory could not be flushed: "),
            "{notes:?}"
        );
        assert_eq!(stored_state(&tree).unwrap().phase(), Phase::Done);
        // The marker is written all the same, and flushed.
        assert_eq!(fs::read(&tree.paths.marker).unwrap(), b"done\n");
        // The three cleanups ran.
        assert!(!flag(&tree).exists());
        assert_eq!(runner.calls(), [stop_call()]);
        assert_eq!(key_names(&tree), ["hyprnux-data.key", "notes.txt"]);
    }

    #[test]
    fn an_unflushed_state_and_a_marker_that_cannot_be_written_are_two_notes() {
        let tree = tree_with_keys();
        store_state(&tree, &state_in(Phase::AccountReady));
        block_marker_with_a_directory(&tree);
        let runner = succeeding();
        let notes = finish_with_an_unflushed_state(&tree, &runner).unwrap();
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(
            notes[0].starts_with("the state is done but its directory could not be flushed: "),
            "{notes:?}"
        );
        assert!(
            notes[1].starts_with("the done marker could not be written: "),
            "{notes:?}"
        );
        assert_eq!(stored_state(&tree).unwrap().phase(), Phase::Done);
        assert!(!flag(&tree).exists());
        assert_eq!(runner.calls(), [stop_call()]);
    }

    #[test]
    fn a_marker_directory_that_is_not_trusted_is_a_note_first_and_the_other_notes_follow() {
        let tree = tree_with_keys();
        store_state(&tree, &state_in(Phase::AccountReady));
        let marker_dir = tree.paths.marker.parent().unwrap();
        fs::create_dir(marker_dir).unwrap();
        set_mode(marker_dir, 0o777);
        // The run directory is untrusted too: its note comes after the
        // marker's, and the socket and the keys are still handled.
        set_mode(&tree.paths.run_dir, 0o777);
        let runner = FakeRunner::new(|_| exit(5, ""));
        let notes = finish_in(&tree, &runner).unwrap();
        assert_eq!(notes.len(), 3, "{notes:?}");
        assert!(
            notes[0].starts_with("the done marker could not be written: "),
            "{notes:?}"
        );
        assert!(
            notes[1].starts_with("the armed flag could not be removed: "),
            "{notes:?}"
        );
        assert_eq!(notes[2], "systemctl exited with code 5 stopping the socket");
        assert_eq!(stored_state(&tree).unwrap().phase(), Phase::Done);
        assert!(!tree.paths.marker.exists());
        assert_eq!(runner.calls(), [stop_call()]);
        assert_eq!(key_names(&tree), ["hyprnux-data.key", "notes.txt"]);
    }

    #[test]
    fn the_note_of_a_marker_that_cannot_be_written_names_no_value_of_the_request() {
        // A user name no path of the test tree holds: found in a note, it can
        // only have come from the request.
        const USER: &str = "zq9-request-value-zq9";
        let tree = tree_with_keys();
        let ready = State::fresh()
            .begin_account(UserName::parse(USER).unwrap())
            .and_then(|state| state.password_set())
            .unwrap();
        store_state(&tree, &ready);
        block_marker_with_a_directory(&tree);
        let notes = finish_in(&tree, &succeeding()).unwrap();
        assert!(
            notes[0].starts_with("the done marker could not be written: "),
            "{notes:?}"
        );
        // The user name is the one value of the account request the state
        // holds.
        assert!(notes.iter().all(|note| !note.contains(USER)), "{notes:?}");
    }

    #[test]
    fn a_second_finish_after_a_marker_failure_is_refused_and_the_gate_stays_closed() {
        let tree = tree_with_keys();
        store_state(&tree, &state_in(Phase::AccountReady));
        block_marker_with_a_directory(&tree);
        finish_in(&tree, &succeeding()).unwrap();
        // A second call is refused: the phase is no longer account-ready.
        let runner = succeeding();
        let error = finish_in(&tree, &runner).unwrap_err();
        assert!(
            matches!(error, FinishError::Done(DoneError::Transition(_))),
            "{error:?}"
        );
        assert!(runner.calls().is_empty());
    }

    #[test]
    fn a_state_lock_held_elsewhere_is_busy_and_nothing_runs() {
        let tree = armed_tree();
        let ready = state_in(Phase::AccountReady);
        store_state(&tree, &ready);
        let holder = tree.open_store();
        let _held = holder.lock().unwrap();
        let runner = succeeding();
        let error = finish_in(&tree, &runner).unwrap_err();
        assert!(
            matches!(error, FinishError::Store(StoreError::Busy)),
            "{error:?}"
        );
        assert_eq!(stored_state(&tree), Some(ready));
        assert!(!tree.paths.marker.exists());
        assert!(!stale(&tree).exists());
        assert!(flag(&tree).exists());
        assert!(runner.calls().is_empty());
    }

    /// The table of a machine with two volumes that open by a passphrase.
    const TABLE: &str = "cryptroot UUID=00000001-0000-4000-8000-000000000000 none luks\n\
                         cryptdata UUID=00000002-0000-4000-8000-000000000000 none luks\n";

    /// A tree with the table, and a key directory that holds what a first boot
    /// that was cut leaves: the temporary key file of each volume, the
    /// permanent key file that no mapping is named after and a file of someone
    /// else.
    fn tree_with_keys() -> Tree {
        let tree = armed_tree();
        tree.write_file(&tree.paths.crypttab, TABLE, 0o644);
        fs::create_dir_all(&tree.paths.key_dir).unwrap();
        set_mode(&tree.paths.key_dir, 0o755);
        for name in [
            "cryptroot.key",
            "cryptdata.key",
            "hyprnux-data.key",
            "notes.txt",
        ] {
            tree.write_file(
                &tree.paths.key_dir.join(name),
                "invented bytes of a key",
                0o400,
            );
        }
        tree
    }

    /// The names of the files of the key directory of `tree`, in order.
    fn key_names(tree: &Tree) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&tree.paths.key_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// What `tree_with_keys` leaves in the key directory, in order.
    const ALL_KEYS: [&str; 4] = [
        "cryptdata.key",
        "cryptroot.key",
        "hyprnux-data.key",
        "notes.txt",
    ];

    #[test]
    fn the_temporary_keys_a_cut_change_left_are_removed_when_the_first_boot_closes() {
        let tree = tree_with_keys();
        store_state(&tree, &state_in(Phase::AccountReady));
        let runner = succeeding();
        let notes = finish_in(&tree, &runner).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        // The permanent key and the file of someone else stay.
        assert_eq!(key_names(&tree), ["hyprnux-data.key", "notes.txt"]);
        assert_closed(&tree);
        assert_eq!(runner.calls(), [stop_call()]);
    }

    #[test]
    fn a_key_directory_the_engine_cannot_trust_is_a_note_and_never_an_error() {
        let tree = tree_with_keys();
        store_state(&tree, &state_in(Phase::AccountReady));
        set_mode(&tree.paths.key_dir, 0o777);
        let runner = succeeding();
        let notes = finish_in(&tree, &runner).unwrap();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].starts_with("the temporary keys could not be removed"),
            "{notes:?}"
        );
        // The note names no file, no mapping and no path.
        let root = tree.root().to_str().unwrap();
        for value in [root, "/", "cryptroot", "cryptdata", ".key"] {
            assert!(!notes[0].contains(value), "{value}: {notes:?}");
        }
        assert_eq!(key_names(&tree), ALL_KEYS);
        // The closing and the cleanup after the sweep went on.
        assert_closed(&tree);
        assert_eq!(runner.calls(), [stop_call()]);
    }

    #[test]
    fn a_table_that_cannot_be_read_is_a_note_and_the_keys_stay() {
        let tree = tree_with_keys();
        store_state(&tree, &state_in(Phase::AccountReady));
        set_mode(&tree.paths.crypttab, 0o666);
        let notes = finish_in(&tree, &succeeding()).unwrap();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].starts_with("the temporary keys could not be removed"),
            "{notes:?}"
        );
        assert_eq!(key_names(&tree), ALL_KEYS);
        assert_closed(&tree);
    }

    #[test]
    fn a_machine_with_no_table_or_no_key_directory_has_nothing_to_sweep_and_no_note() {
        let tree = armed_tree();
        store_state(&tree, &state_in(Phase::AccountReady));
        let notes = finish_in(&tree, &succeeding()).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        let tree = armed_tree();
        tree.write_file(&tree.paths.crypttab, TABLE, 0o644);
        store_state(&tree, &state_in(Phase::AccountReady));
        let notes = finish_in(&tree, &succeeding()).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_closed(&tree);
    }

    #[test]
    fn only_regular_files_are_swept() {
        let tree = tree_with_keys();
        store_state(&tree, &state_in(Phase::AccountReady));
        let elsewhere = tree.root().join("elsewhere.key");
        tree.write_file(&elsewhere, "invented bytes of a key", 0o400);
        let linked = tree.paths.key_dir.join("cryptroot.key");
        fs::remove_file(&linked).unwrap();
        symlink(&elsewhere, &linked).unwrap();
        let data = tree.paths.key_dir.join("cryptdata.key");
        fs::remove_file(&data).unwrap();
        fs::create_dir(&data).unwrap();
        let notes = finish_in(&tree, &succeeding()).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert!(linked.is_symlink());
        assert!(elsewhere.is_file());
        assert!(data.is_dir());
        assert_eq!(key_names(&tree), ALL_KEYS);
    }

    #[test]
    fn a_finish_that_is_refused_before_anything_is_written_leaves_the_temporary_keys() {
        for phase in [Phase::Fresh, Phase::PendingPassword, Phase::Done] {
            let tree = tree_with_keys();
            store_state(&tree, &state_in(phase));
            let runner = succeeding();
            finish_in(&tree, &runner).unwrap_err();
            assert_eq!(key_names(&tree), ALL_KEYS, "{}", phase.name());
            assert!(flag(&tree).exists(), "{}", phase.name());
            assert!(runner.calls().is_empty(), "{}", phase.name());
        }
    }
}

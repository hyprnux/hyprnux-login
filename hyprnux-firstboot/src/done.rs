//! Closing the first boot: the one function that records it as over.
//!
//! Two records close the gate, the `done` phase in the state file and the
//! marker file in `/etc/hyprnux`, and either one alone is enough. They are
//! written in that order, the state first, so a cut or a failure between the
//! two leaves the gate closed by the state; the marker is the record that
//! survives the state directory being wiped. A marker that is missing while
//! the state is `done` is written again by [`restore_marker`].

use std::ffi::OsStr;
use std::path::Path;

use crate::error::{DoneError, FileError, StoreError, TransitionError};
use crate::rootfs::TrustedDir;
use crate::state::{Op, Phase, State};
use crate::store::{Lock, Store};

/// The content of the done marker.
const MARKER_CONTENT: &[u8] = b"done\n";

/// Records the first boot as over: moves `state` to `done`, writes it
/// to the store, then writes the marker file `marker`. `lock` shows that the
/// caller holds the state lock. The marker's directory is created with mode
/// 0755 when it is missing; if it exists it must be a directory owned by
/// `owner` (root, on a real system) that the group and others cannot write to,
/// not reached through a symbolic link.
///
/// The state moves only from `AccountReady`; any other phase is refused and
/// nothing is written. A failure of the marker comes after the state was
/// written: the state stays `done`, which keeps the gate closed, and the error
/// is [`DoneError::MarkerAfterState`]. A failed flush of the state directory
/// also comes after the state is in place: the marker is still written, and
/// the error is [`DoneError::StateUnflushed`], which carries the marker's own
/// failure if it had one. These two are the errors of this function that say
/// a record was kept; every other error comes before the state is in place.
pub fn record_done(
    store: &Store,
    lock: &Lock,
    state: &State,
    marker: &Path,
    owner: u32,
) -> Result<(), DoneError> {
    // Checked before anything is written: a marker path that cannot work
    // must not leave the state half recorded.
    let (marker_dir, marker_name) = split_marker_path(marker)?;
    let done = state.finish()?;
    // A failed flush of the store directory comes after the rename: the state
    // read back is `done` all the same, so the marker is still written, the one
    // record that is then flushed.
    let unflushed = match store.write(lock, &done) {
        Ok(()) => None,
        Err(error @ StoreError::FlushAfterRename { .. }) => Some(error),
        Err(error) => return Err(error.into()),
    };
    // From here on the state is `done`: a failure is reported as one that came
    // after it, so that the caller knows the gate is closed.
    let marker = write_marker(marker_dir, marker_name, owner);
    match (unflushed, marker) {
        (None, Ok(())) => Ok(()),
        (None, Err(error)) => Err(DoneError::MarkerAfterState(error)),
        (Some(flush), marker) => Err(DoneError::StateUnflushed {
            flush,
            marker: marker.err(),
        }),
    }
}

/// Writes the done marker `marker` again for a first boot that `state`, read
/// from the store, already records as `done`: the marker went missing, because
/// its write in [`record_done`] failed or because it was removed. `lock` shows
/// that the caller holds the state lock, and keeps holding it until this
/// returns. The marker's directory is checked, or created, as in
/// [`record_done`].
///
/// A state in any other phase is refused and nothing is written. A failure of
/// the marker is [`DoneError::MarkerAfterState`]: the gate stays closed by the
/// state.
pub fn restore_marker(
    _lock: &Lock,
    state: &State,
    marker: &Path,
    owner: u32,
) -> Result<(), DoneError> {
    let (marker_dir, marker_name) = split_marker_path(marker)?;
    if state.phase() != Phase::Done {
        return Err(TransitionError::WrongPhase {
            op: Op::Finish,
            phase: state.phase(),
        }
        .into());
    }
    write_marker(marker_dir, marker_name, owner).map_err(DoneError::MarkerAfterState)
}

/// Writes the marker file `name` in `dir`, creating the directory with mode
/// 0755 when it is missing and checking it when it exists.
fn write_marker(dir: &Path, name: &OsStr, owner: u32) -> Result<(), FileError> {
    TrustedDir::open_or_create(dir, owner)?.publish(name, MARKER_CONTENT)
}

/// The directory and the file name of the marker's path.
fn split_marker_path(marker: &Path) -> Result<(&Path, &OsStr), DoneError> {
    let dir = marker.parent().filter(|dir| !dir.as_os_str().is_empty());
    match (dir, marker.file_name()) {
        (Some(dir), Some(name)) => Ok((dir, name)),
        _ => Err(DoneError::MarkerPath {
            path: marker.to_path_buf(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{symlink, PermissionsExt};

    use super::*;
    use crate::collect::fixtures::{euid, set_mode, Tree};
    use crate::error::{FileError, TransitionError, UnsafeReason};
    use crate::state::{Op, Phase};
    use crate::validate::UserName;

    fn ready() -> State {
        State::fresh()
            .begin_account(UserName::parse("ada").unwrap())
            .unwrap()
            .password_set()
            .unwrap()
    }

    /// Records `state` as done in `tree` as the test process, which stands
    /// for root.
    fn record(tree: &Tree, state: &State) -> Result<(), DoneError> {
        record_as(tree, state, euid())
    }

    fn record_as(tree: &Tree, state: &State, owner: u32) -> Result<(), DoneError> {
        let store = tree.open_store();
        let lock = store.lock().unwrap();
        record_done(&store, &lock, state, &tree.paths.marker, owner)
    }

    fn stored_state(tree: &Tree) -> Option<State> {
        tree.open_store().read().unwrap()
    }

    fn mode_of(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    fn marker_dir(tree: &Tree) -> &Path {
        tree.paths.marker.parent().unwrap()
    }

    #[test]
    fn the_state_and_the_marker_are_both_written() {
        let tree = Tree::new();
        record(&tree, &ready()).unwrap();
        let state = stored_state(&tree).unwrap();
        assert_eq!(state.phase(), Phase::Done);
        assert_eq!(state.user(), None);
        assert_eq!(fs::read(&tree.paths.marker).unwrap(), b"done\n");
    }

    #[test]
    fn the_marker_is_a_file_of_mode_0644() {
        let tree = Tree::new();
        record(&tree, &ready()).unwrap();
        assert_eq!(mode_of(&tree.paths.marker), 0o644);
    }

    #[test]
    fn a_missing_marker_directory_is_created_with_mode_0755() {
        let tree = Tree::new();
        assert!(!marker_dir(&tree).exists());
        record(&tree, &ready()).unwrap();
        assert_eq!(mode_of(marker_dir(&tree)), 0o755);
    }

    #[test]
    fn an_existing_marker_directory_keeps_its_mode() {
        let tree = Tree::new();
        fs::create_dir(marker_dir(&tree)).unwrap();
        set_mode(marker_dir(&tree), 0o750);
        record(&tree, &ready()).unwrap();
        assert_eq!(mode_of(marker_dir(&tree)), 0o750);
        assert!(tree.paths.marker.is_file());
    }

    #[test]
    fn a_temporary_file_left_by_a_cut_is_replaced() {
        let tree = Tree::new();
        fs::create_dir(marker_dir(&tree)).unwrap();
        set_mode(marker_dir(&tree), 0o755);
        let stale = marker_dir(&tree).join(".first-boot-done.tmp");
        fs::write(&stale, b"junk that is not the marker").unwrap();
        record(&tree, &ready()).unwrap();
        assert_eq!(fs::read(&tree.paths.marker).unwrap(), b"done\n");
        assert!(!stale.exists());
    }

    #[test]
    fn nothing_but_the_marker_is_left_in_the_directory() {
        let tree = Tree::new();
        record(&tree, &ready()).unwrap();
        let names: Vec<_> = fs::read_dir(marker_dir(&tree))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, [".first-boot-done"]);
    }

    #[test]
    fn a_marker_directory_of_another_owner_is_refused_after_the_state_is_written() {
        let tree = Tree::new();
        fs::create_dir(marker_dir(&tree)).unwrap();
        set_mode(marker_dir(&tree), 0o755);
        let error = record_as(&tree, &ready(), euid() + 1).unwrap_err();
        assert!(matches!(
            error,
            DoneError::MarkerAfterState(FileError::Unsafe {
                reason: UnsafeReason::WrongOwner { .. },
                ..
            })
        ));
        assert!(!tree.paths.marker.exists());
        assert_eq!(stored_state(&tree).unwrap().phase(), Phase::Done);
    }

    #[test]
    fn a_marker_directory_that_others_can_write_to_is_refused() {
        for mode in [0o775, 0o757, 0o777] {
            let tree = Tree::new();
            fs::create_dir(marker_dir(&tree)).unwrap();
            set_mode(marker_dir(&tree), mode);
            let error = record(&tree, &ready()).unwrap_err();
            assert!(
                matches!(
                    error,
                    DoneError::MarkerAfterState(FileError::Unsafe {
                        reason: UnsafeReason::Permissions { .. },
                        ..
                    })
                ),
                "{mode:o}"
            );
            assert!(!tree.paths.marker.exists());
        }
    }

    #[test]
    fn a_marker_directory_that_is_a_symbolic_link_is_refused_and_nothing_goes_through_it() {
        let tree = Tree::new();
        let elsewhere = tree.root().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        set_mode(&elsewhere, 0o755);
        symlink(&elsewhere, marker_dir(&tree)).unwrap();
        let error = record(&tree, &ready()).unwrap_err();
        assert!(matches!(
            error,
            DoneError::MarkerAfterState(FileError::Unsafe { .. })
        ));
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
    }

    #[test]
    fn a_marker_directory_that_is_a_file_is_refused() {
        let tree = Tree::new();
        fs::write(marker_dir(&tree), b"").unwrap();
        let error = record(&tree, &ready()).unwrap_err();
        assert!(matches!(error, DoneError::MarkerAfterState(_)), "{error:?}");
    }

    #[test]
    fn a_failure_of_the_marker_write_leaves_the_state_done() {
        let tree = Tree::new();
        fs::create_dir(marker_dir(&tree)).unwrap();
        set_mode(marker_dir(&tree), 0o755);
        // A directory in the marker's place makes the final rename fail.
        fs::create_dir(&tree.paths.marker).unwrap();
        let error = record(&tree, &ready()).unwrap_err();
        assert!(
            matches!(error, DoneError::MarkerAfterState(FileError::Io { .. })),
            "{error:?}"
        );
        assert_eq!(stored_state(&tree).unwrap().phase(), Phase::Done);
        assert!(!marker_dir(&tree).join(".first-boot-done.tmp").exists());
    }

    /// Records `state` as done in `tree`, the flush of the state directory
    /// failing right after the rename.
    fn record_with_an_unflushed_state(tree: &Tree, state: &State) -> Result<(), DoneError> {
        let store = tree.open_store();
        store.fail_next_dir_flush();
        let lock = store.lock().unwrap();
        record_done(&store, &lock, state, &tree.paths.marker, euid())
    }

    #[test]
    fn a_failed_flush_of_the_state_directory_still_writes_the_marker() {
        let tree = Tree::new();
        let error = record_with_an_unflushed_state(&tree, &ready()).unwrap_err();
        assert!(
            matches!(
                error,
                DoneError::StateUnflushed {
                    flush: StoreError::FlushAfterRename { .. },
                    marker: None,
                }
            ),
            "{error:?}"
        );
        assert_eq!(stored_state(&tree).unwrap().phase(), Phase::Done);
        assert_eq!(fs::read(&tree.paths.marker).unwrap(), b"done\n");
    }

    #[test]
    fn a_failed_flush_and_a_failed_marker_are_both_reported() {
        let tree = Tree::new();
        fs::create_dir(marker_dir(&tree)).unwrap();
        set_mode(marker_dir(&tree), 0o755);
        // A directory in the marker's place makes the final rename fail.
        fs::create_dir(&tree.paths.marker).unwrap();
        let error = record_with_an_unflushed_state(&tree, &ready()).unwrap_err();
        assert!(
            matches!(
                error,
                DoneError::StateUnflushed {
                    marker: Some(FileError::Io { .. }),
                    ..
                }
            ),
            "{error:?}"
        );
        assert_eq!(stored_state(&tree).unwrap().phase(), Phase::Done);
    }

    #[test]
    fn only_a_state_with_a_ready_account_can_be_closed_and_nothing_is_written_otherwise() {
        let ada = UserName::parse("ada").unwrap();
        let pending = State::fresh().begin_account(ada).unwrap();
        let mut states = vec![State::fresh(), pending];
        states.push(ready().finish().unwrap());
        for state in states {
            let tree = Tree::new();
            let error = record(&tree, &state).unwrap_err();
            assert!(
                matches!(
                    error,
                    DoneError::Transition(TransitionError::WrongPhase { op: Op::Finish, .. })
                ),
                "{:?}",
                state.phase()
            );
            assert_eq!(stored_state(&tree), None);
            assert!(!marker_dir(&tree).exists());
        }
    }

    #[test]
    fn closing_twice_is_refused_the_second_time() {
        let tree = Tree::new();
        let store = tree.open_store();
        let lock = store.lock().unwrap();
        let marker = &tree.paths.marker;
        record_done(&store, &lock, &ready(), marker, euid()).unwrap();
        let before = fs::read(marker).unwrap();
        let done = store.read().unwrap().unwrap();
        let error = record_done(&store, &lock, &done, marker, euid()).unwrap_err();
        assert!(matches!(error, DoneError::Transition(_)));
        assert_eq!(fs::read(&tree.paths.marker).unwrap(), before);
    }

    fn done() -> State {
        ready().finish().unwrap()
    }

    /// Writes the marker of `state` again in `tree` as the test process, the
    /// state lock held for the whole call.
    fn restore_as(tree: &Tree, state: &State, owner: u32) -> Result<(), DoneError> {
        let store = tree.open_store();
        let lock = store.lock().unwrap();
        restore_marker(&lock, state, &tree.paths.marker, owner)
    }

    fn restore(tree: &Tree, state: &State) -> Result<(), DoneError> {
        restore_as(tree, state, euid())
    }

    #[test]
    fn the_missing_marker_of_a_done_state_is_written_again() {
        let tree = Tree::new();
        restore(&tree, &done()).unwrap();
        assert_eq!(fs::read(&tree.paths.marker).unwrap(), b"done\n");
        assert_eq!(mode_of(&tree.paths.marker), 0o644);
        assert_eq!(mode_of(marker_dir(&tree)), 0o755);
    }

    #[test]
    fn writing_the_marker_again_leaves_the_state_file_as_it_was() {
        let tree = Tree::new();
        let store = tree.open_store();
        let lock = store.lock().unwrap();
        store.write(&lock, &done()).unwrap();
        let state_file = tree.paths.state_dir.join("state.json");
        let before = fs::read(&state_file).unwrap();
        restore_marker(&lock, &done(), &tree.paths.marker, euid()).unwrap();
        assert_eq!(fs::read(&state_file).unwrap(), before);
        assert!(tree.paths.marker.is_file());
    }

    #[test]
    fn only_a_done_state_has_its_marker_written_again() {
        let ada = UserName::parse("ada").unwrap();
        let pending = State::fresh().begin_account(ada).unwrap();
        for state in [State::fresh(), pending, ready()] {
            let tree = Tree::new();
            let error = restore(&tree, &state).unwrap_err();
            assert!(
                matches!(
                    error,
                    DoneError::Transition(TransitionError::WrongPhase { op: Op::Finish, .. })
                ),
                "{:?}",
                state.phase()
            );
            assert!(!marker_dir(&tree).exists());
        }
    }

    #[test]
    fn the_marker_is_not_written_again_in_a_directory_others_can_write_to() {
        for mode in [0o775, 0o757, 0o777] {
            let tree = Tree::new();
            fs::create_dir(marker_dir(&tree)).unwrap();
            set_mode(marker_dir(&tree), mode);
            let error = restore(&tree, &done()).unwrap_err();
            assert!(
                matches!(
                    error,
                    DoneError::MarkerAfterState(FileError::Unsafe {
                        reason: UnsafeReason::Permissions { .. },
                        ..
                    })
                ),
                "{mode:o}"
            );
            assert!(!tree.paths.marker.exists());
        }
    }

    #[test]
    fn the_marker_is_not_written_again_in_a_directory_of_another_owner() {
        let tree = Tree::new();
        fs::create_dir(marker_dir(&tree)).unwrap();
        set_mode(marker_dir(&tree), 0o755);
        let error = restore_as(&tree, &done(), euid() + 1).unwrap_err();
        assert!(matches!(
            error,
            DoneError::MarkerAfterState(FileError::Unsafe {
                reason: UnsafeReason::WrongOwner { .. },
                ..
            })
        ));
        assert!(!tree.paths.marker.exists());
    }

    #[test]
    fn the_marker_is_not_written_again_through_a_symbolic_link() {
        let tree = Tree::new();
        let elsewhere = tree.root().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        set_mode(&elsewhere, 0o755);
        symlink(&elsewhere, marker_dir(&tree)).unwrap();
        let error = restore(&tree, &done()).unwrap_err();
        assert!(matches!(
            error,
            DoneError::MarkerAfterState(FileError::Unsafe { .. })
        ));
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
    }

    #[test]
    fn the_marker_is_not_written_again_when_its_directory_is_a_file() {
        let tree = Tree::new();
        fs::write(marker_dir(&tree), b"").unwrap();
        let error = restore(&tree, &done()).unwrap_err();
        assert!(matches!(error, DoneError::MarkerAfterState(_)), "{error:?}");
        assert_eq!(fs::read(marker_dir(&tree)).unwrap(), b"");
    }

    #[test]
    fn a_marker_path_that_cannot_work_is_refused_before_the_phase_is_looked_at() {
        let tree = Tree::new();
        let store = tree.open_store();
        let lock = store.lock().unwrap();
        let error = restore_marker(&lock, &done(), Path::new("/"), euid()).unwrap_err();
        assert!(matches!(error, DoneError::MarkerPath { .. }));
    }

    #[test]
    fn a_marker_path_without_a_directory_or_a_file_name_is_refused_before_anything_is_written() {
        for path in ["/", "marker", "", "/etc/.."] {
            let tree = Tree::new();
            let store = tree.open_store();
            let lock = store.lock().unwrap();
            let error = record_done(&store, &lock, &ready(), Path::new(path), euid()).unwrap_err();
            assert!(matches!(error, DoneError::MarkerPath { .. }), "{path:?}");
            assert_eq!(store.read().unwrap(), None);
        }
    }
}

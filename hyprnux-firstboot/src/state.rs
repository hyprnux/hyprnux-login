//! The one-way state machine of the first boot: which phase the machine is
//! in, which settings were applied, and which operations the phase allows.
//!
//! A [`State`] that exists is coherent: it is built only by [`State::fresh`],
//! by a transition from a coherent state, or by deserializing a document that
//! passed [`State::check`].

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::error::{StateDecodeError, StateIncoherent, TransitionError};
use crate::validate::UserName;

/// The only state file version this engine reads and writes.
pub const STATE_VERSION: u32 = 1;

/// Where the machine is in its first boot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    /// Nothing is committed yet: settings may still be applied.
    Fresh,
    /// The intent to create an account is recorded; its password is not set.
    PendingPassword,
    /// The account exists with its password set; only finishing remains.
    AccountReady,
    /// The first boot is over; the engine answers nothing.
    Done,
}

impl Phase {
    /// Every phase, in the order of the first boot.
    pub const ALL: [Phase; 4] = [
        Phase::Fresh,
        Phase::PendingPassword,
        Phase::AccountReady,
        Phase::Done,
    ];

    /// The kebab-case name used in the state file and in replies.
    pub const fn name(self) -> &'static str {
        match self {
            Phase::Fresh => "fresh",
            Phase::PendingPassword => "pending-password",
            Phase::AccountReady => "account-ready",
            Phase::Done => "done",
        }
    }
}

/// One setting the wizard applies before the account exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Step {
    /// The system language.
    Language,
    /// The keyboard layout and variant.
    Keyboard,
    /// The time zone.
    Timezone,
    /// The computer name.
    Hostname,
    /// The disk passphrase.
    Passphrase,
}

impl Step {
    /// Every step, in the order the wizard asks them.
    pub const ALL: [Step; 5] = [
        Step::Language,
        Step::Keyboard,
        Step::Timezone,
        Step::Hostname,
        Step::Passphrase,
    ];

    /// The kebab-case name used in the state file, in requests and in replies.
    pub const fn name(self) -> &'static str {
        match self {
            Step::Language => "language",
            Step::Keyboard => "keyboard",
            Step::Timezone => "timezone",
            Step::Hostname => "hostname",
            Step::Passphrase => "passphrase",
        }
    }

    /// The step called `name`, if there is one.
    pub fn from_name(name: &str) -> Option<Step> {
        Step::ALL.into_iter().find(|step| step.name() == name)
    }
}

/// What the engine measured about the temporary key of the disk, kept so that
/// `status` does not ask the disk again and so that the passphrase screen
/// outlives the key. There is no "unknown" here: an answer that could not be
/// told is never kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DiskProbe {
    /// The temporary key opened a volume of the disk.
    Opens,
    /// The temporary key opened none: it is absent or no longer a key.
    Closed,
}

/// The last group of steps of the disk passphrase change that succeeded. A
/// change that was cut starts again from here and each step checks its own
/// effect first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DiskProgress {
    /// The new passphrase was added to every volume and opens it.
    PhraseProved,
    /// No initramfs image holds a temporary key any more.
    ImagesClean,
    /// The temporary key's keyslot is removed from every volume and the key no
    /// longer opens any.
    KeyRemoved,
}

/// An operation a client can ask of the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Op {
    /// Report the phase and the applied steps.
    Status,
    /// List the choices of one kind (languages, layouts, variants, zones).
    Catalog,
    /// Apply one setting.
    Apply,
    /// Replace the disk passphrase.
    ChangePassphrase,
    /// Record the intent to create the account and create it.
    CreateAccount,
    /// Set the new account's password.
    SetPassword,
    /// Close the first boot.
    Finish,
}

impl Op {
    /// Every operation.
    pub const ALL: [Op; 7] = [
        Op::Status,
        Op::Catalog,
        Op::Apply,
        Op::ChangePassphrase,
        Op::CreateAccount,
        Op::SetPassword,
        Op::Finish,
    ];

    /// The name of the operation on the wire.
    pub const fn name(self) -> &'static str {
        match self {
            Op::Status => "status",
            Op::Catalog => "catalog",
            Op::Apply => "apply",
            Op::ChangePassphrase => "change_passphrase",
            Op::CreateAccount => "create_account",
            Op::SetPassword => "set_password",
            Op::Finish => "finish",
        }
    }

    /// The operation called `name` on the wire, if there is one.
    pub fn from_name(name: &str) -> Option<Op> {
        Op::ALL.into_iter().find(|op| op.name() == name)
    }

    /// The phases in which the engine accepts this operation. This is the
    /// only table of what a phase allows.
    const fn allowed_phases(self) -> &'static [Phase] {
        match self {
            Op::Status | Op::Catalog => {
                &[Phase::Fresh, Phase::PendingPassword, Phase::AccountReady]
            }
            Op::Apply | Op::ChangePassphrase | Op::CreateAccount => &[Phase::Fresh],
            Op::SetPassword => &[Phase::PendingPassword],
            Op::Finish => &[Phase::AccountReady],
        }
    }
}

/// What the engine has committed so far. Fields are read through getters; a
/// new value is made only by a transition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawState")]
pub struct State {
    version: u32,
    phase: Phase,
    user: Option<UserName>,
    applied: BTreeSet<Step>,
    /// What the engine measured about the temporary key of the disk. It
    /// belongs to the engine alone and is read in any phase.
    #[serde(skip_serializing_if = "Option::is_none")]
    disk_probe: Option<DiskProbe>,
    /// How far the change of the disk passphrase got, if one is under way.
    #[serde(skip_serializing_if = "Option::is_none")]
    disk_progress: Option<DiskProgress>,
}

/// The serialized form of a [`State`], before its coherence is checked. Steps
/// are a list here so that a duplicate is seen and refused.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawState {
    version: u32,
    phase: Phase,
    user: Option<UserName>,
    applied: Vec<Step>,
    /// Absent from a document an older engine wrote.
    #[serde(default)]
    disk_probe: Option<DiskProbe>,
    /// Absent from a document an older engine wrote.
    #[serde(default)]
    disk_progress: Option<DiskProgress>,
}

impl TryFrom<RawState> for State {
    type Error = StateDecodeError;

    fn try_from(raw: RawState) -> Result<State, StateDecodeError> {
        let mut applied = BTreeSet::new();
        for step in raw.applied {
            if !applied.insert(step) {
                return Err(StateDecodeError::DuplicateStep(step));
            }
        }
        let state = State {
            version: raw.version,
            phase: raw.phase,
            user: raw.user,
            applied,
            disk_probe: raw.disk_probe,
            disk_progress: raw.disk_progress,
        };
        state.check()?;
        Ok(state)
    }
}

impl State {
    /// The state of a machine nothing was done to.
    pub fn fresh() -> State {
        State {
            version: STATE_VERSION,
            phase: Phase::Fresh,
            user: None,
            applied: BTreeSet::new(),
            disk_probe: None,
            disk_progress: None,
        }
    }

    /// The state file version.
    pub fn version(&self) -> u32 {
        self.version
    }

    /// The phase the machine is in.
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// The account named by the state: present exactly in the phases
    /// `PendingPassword` and `AccountReady`.
    pub fn user(&self) -> Option<&UserName> {
        self.user.as_ref()
    }

    /// The steps already applied.
    pub fn applied(&self) -> &BTreeSet<Step> {
        &self.applied
    }

    /// What the engine measured about the temporary key of the disk, if it
    /// did.
    pub fn disk_probe(&self) -> Option<DiskProbe> {
        self.disk_probe
    }

    /// The last group of steps of the disk passphrase change that succeeded,
    /// if a change is under way.
    pub fn disk_progress(&self) -> Option<DiskProgress> {
        self.disk_progress
    }

    /// Checks the invariants: a known version, and a user recorded exactly
    /// when the phase is `PendingPassword` or `AccountReady`.
    pub fn check(&self) -> Result<(), StateIncoherent> {
        if self.version != STATE_VERSION {
            return Err(StateIncoherent::UnknownVersion(self.version));
        }
        let phase_has_user = matches!(self.phase, Phase::PendingPassword | Phase::AccountReady);
        match (phase_has_user, self.user.is_some()) {
            (true, false) => Err(StateIncoherent::UserMissing),
            (false, true) => Err(StateIncoherent::UserUnexpected),
            _ => Ok(()),
        }
    }

    /// Whether the engine accepts `op` in this state's phase. A `Done` state
    /// accepts nothing.
    pub fn allows(&self, op: Op) -> bool {
        op.allowed_phases().contains(&self.phase)
    }

    /// Records that `step` was applied.
    ///
    /// Applying the keyboard also removes the step `passphrase` from the
    /// applied steps: the disk passphrase is typed at boot on the keyboard
    /// the user chose, so a passphrase set before the keyboard changed was
    /// typed on another keyboard and has to be asked again. Every other step
    /// leaves the set as it is.
    ///
    /// Applying the passphrase also ends the change of the disk passphrase:
    /// its progress is cleared. What the engine measured about the temporary
    /// key stays, so that the passphrase asked again after a keyboard change
    /// is still seen as needed once the key is gone.
    pub fn apply_step(&self, step: Step) -> Result<State, TransitionError> {
        self.require_allowed(Op::Apply)?;
        let mut next = self.clone();
        next.applied.insert(step);
        if step == Step::Keyboard {
            next.applied.remove(&Step::Passphrase);
        }
        if step == Step::Passphrase {
            next.disk_progress = None;
        }
        Ok(next)
    }

    /// Records what the engine measured about the temporary key of the disk.
    pub fn with_disk_probe(&self, probe: DiskProbe) -> Result<State, TransitionError> {
        self.require_allowed(Op::Apply)?;
        let mut next = self.clone();
        next.disk_probe = Some(probe);
        Ok(next)
    }

    /// Records the last group of steps of the disk passphrase change that
    /// succeeded.
    pub fn with_disk_progress(&self, progress: DiskProgress) -> Result<State, TransitionError> {
        self.require_allowed(Op::Apply)?;
        let mut next = self.clone();
        next.disk_progress = Some(progress);
        Ok(next)
    }

    /// Records the intent to create the account `user`.
    pub fn begin_account(&self, user: UserName) -> Result<State, TransitionError> {
        self.require_allowed(Op::CreateAccount)?;
        let mut next = self.clone();
        next.phase = Phase::PendingPassword;
        next.user = Some(user);
        Ok(next)
    }

    /// Records that the account's password is set.
    pub fn password_set(&self) -> Result<State, TransitionError> {
        self.require_allowed(Op::SetPassword)?;
        let mut next = self.clone();
        next.phase = Phase::AccountReady;
        Ok(next)
    }

    /// Goes back to `Fresh` after the account could not be completed. The
    /// applied steps and the disk records are kept.
    pub fn rollback_account(&self) -> Result<State, TransitionError> {
        if self.phase != Phase::PendingPassword {
            return Err(TransitionError::WrongPhase {
                op: Op::CreateAccount,
                phase: self.phase,
            });
        }
        let mut next = self.clone();
        next.phase = Phase::Fresh;
        next.user = None;
        Ok(next)
    }

    /// Closes the first boot.
    pub fn finish(&self) -> Result<State, TransitionError> {
        self.require_allowed(Op::Finish)?;
        let mut next = self.clone();
        next.phase = Phase::Done;
        next.user = None;
        Ok(next)
    }

    /// Closes the first boot when the machine is found complete at boot time.
    /// It is `finish` under the name of its caller.
    pub fn mark_done(&self) -> Result<State, TransitionError> {
        self.finish()
    }

    /// Fails with the operation and the phase unless the table allows `op`.
    fn require_allowed(&self, op: Op) -> Result<(), TransitionError> {
        if self.allows(op) {
            Ok(())
        } else {
            Err(TransitionError::WrongPhase {
                op,
                phase: self.phase,
            })
        }
    }

    /// A state built from raw parts, without the coherence check, so a test
    /// can hand an incoherent value to code that must refuse it.
    #[cfg(test)]
    pub(crate) fn unchecked_for_tests(version: u32, phase: Phase, user: Option<UserName>) -> State {
        State {
            version,
            phase,
            user,
            applied: BTreeSet::new(),
            disk_probe: None,
            disk_progress: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user() -> UserName {
        UserName::parse("ada").unwrap()
    }

    /// A coherent state in `phase`, reached through the transitions.
    fn in_phase(phase: Phase) -> State {
        let fresh = State::fresh();
        match phase {
            Phase::Fresh => fresh,
            Phase::PendingPassword => fresh.begin_account(user()).unwrap(),
            Phase::AccountReady => fresh.begin_account(user()).unwrap().password_set().unwrap(),
            Phase::Done => in_phase(Phase::AccountReady).finish().unwrap(),
        }
    }

    #[test]
    fn allows_table() {
        // Rows: Status, Catalog, Apply, ChangePassphrase, CreateAccount,
        // SetPassword, Finish. Columns: Fresh, PendingPassword, AccountReady,
        // Done.
        let expected: [(Op, [bool; 4]); 7] = [
            (Op::Status, [true, true, true, false]),
            (Op::Catalog, [true, true, true, false]),
            (Op::Apply, [true, false, false, false]),
            (Op::ChangePassphrase, [true, false, false, false]),
            (Op::CreateAccount, [true, false, false, false]),
            (Op::SetPassword, [false, true, false, false]),
            (Op::Finish, [false, false, true, false]),
        ];
        assert_eq!(expected.map(|(op, _)| op), Op::ALL);
        for (op, row) in expected {
            for (phase, want) in Phase::ALL.into_iter().zip(row) {
                assert_eq!(
                    in_phase(phase).allows(op),
                    want,
                    "{} in {}",
                    op.name(),
                    phase.name()
                );
            }
        }
    }

    #[test]
    fn done_allows_nothing() {
        let done = in_phase(Phase::Done);
        for op in Op::ALL {
            assert!(!done.allows(op), "{}", op.name());
        }
    }

    #[test]
    fn in_phase_helper_builds_coherent_states() {
        for phase in Phase::ALL {
            let state = in_phase(phase);
            assert_eq!(state.phase(), phase);
            assert_eq!(state.check(), Ok(()));
        }
    }

    #[test]
    fn op_names_are_the_wire_names() {
        let names = Op::ALL.map(Op::name);
        assert_eq!(
            names,
            [
                "status",
                "catalog",
                "apply",
                "change_passphrase",
                "create_account",
                "set_password",
                "finish"
            ]
        );
        for op in Op::ALL {
            assert_eq!(Op::from_name(op.name()), Some(op));
        }
        assert_eq!(Op::from_name("Status"), None);
        assert_eq!(Op::from_name(""), None);
        assert_eq!(Op::from_name("changepassphrase"), None);
    }

    #[test]
    fn step_names_match_serde_and_round_trip() {
        for step in Step::ALL {
            assert_eq!(
                serde_json::to_string(&step).unwrap(),
                format!("\"{}\"", step.name())
            );
            assert_eq!(Step::from_name(step.name()), Some(step));
        }
        assert_eq!(Step::from_name("Language"), None);
    }

    #[test]
    fn phase_names_match_serde() {
        for phase in Phase::ALL {
            assert_eq!(
                serde_json::to_string(&phase).unwrap(),
                format!("\"{}\"", phase.name())
            );
        }
        assert_eq!(Phase::PendingPassword.name(), "pending-password");
        assert_eq!(Phase::AccountReady.name(), "account-ready");
    }

    #[test]
    fn fresh_state_is_coherent_and_empty() {
        let state = State::fresh();
        assert_eq!(state.version(), 1);
        assert_eq!(state.phase(), Phase::Fresh);
        assert_eq!(state.user(), None);
        assert!(state.applied().is_empty());
        assert_eq!(state.check(), Ok(()));
    }

    #[test]
    fn apply_step_only_in_fresh() {
        for phase in Phase::ALL {
            let result = in_phase(phase).apply_step(Step::Language);
            if phase == Phase::Fresh {
                let next = result.unwrap();
                assert!(next.applied().contains(&Step::Language));
                assert_eq!(next.phase(), Phase::Fresh);
            } else {
                assert_eq!(
                    result,
                    Err(TransitionError::WrongPhase {
                        op: Op::Apply,
                        phase
                    })
                );
            }
        }
    }

    #[test]
    fn apply_step_is_idempotent_and_takes_every_step() {
        let mut state = State::fresh();
        for step in Step::ALL {
            state = state.apply_step(step).unwrap();
            state = state.apply_step(step).unwrap();
        }
        assert_eq!(state.applied().len(), Step::ALL.len());
        assert!(state.applied().contains(&Step::Passphrase));
    }

    #[test]
    fn a_keyboard_step_removes_the_passphrase_step() {
        let typed = State::fresh()
            .apply_step(Step::Language)
            .unwrap()
            .apply_step(Step::Passphrase)
            .unwrap();
        let next = typed.apply_step(Step::Keyboard).unwrap();
        assert_eq!(
            next.applied().iter().copied().collect::<Vec<_>>(),
            [Step::Language, Step::Keyboard]
        );
        assert!(!next.applied().contains(&Step::Passphrase));
        assert!(typed.applied().contains(&Step::Passphrase));
    }

    #[test]
    fn a_passphrase_step_after_the_keyboard_step_stays() {
        let state = State::fresh()
            .apply_step(Step::Keyboard)
            .unwrap()
            .apply_step(Step::Passphrase)
            .unwrap();
        assert!(state.applied().contains(&Step::Keyboard));
        assert!(state.applied().contains(&Step::Passphrase));
    }

    #[test]
    fn no_other_step_removes_a_step() {
        for step in Step::ALL {
            if step == Step::Keyboard {
                continue;
            }
            let before = State::fresh().apply_step(Step::Passphrase).unwrap();
            let after = before.apply_step(step).unwrap();
            assert!(
                after.applied().contains(&Step::Passphrase),
                "{}",
                step.name()
            );
            assert!(after.applied().contains(&step), "{}", step.name());
        }
    }

    #[test]
    fn the_same_keyboard_step_twice_gives_the_same_state() {
        let once = State::fresh()
            .apply_step(Step::Passphrase)
            .unwrap()
            .apply_step(Step::Keyboard)
            .unwrap();
        let twice = once.apply_step(Step::Keyboard).unwrap();
        assert_eq!(once, twice);
    }

    #[test]
    fn the_applied_steps_stay_in_the_order_of_the_steps() {
        let mut state = State::fresh();
        for step in [
            Step::Hostname,
            Step::Passphrase,
            Step::Language,
            Step::Keyboard,
        ] {
            state = state.apply_step(step).unwrap();
        }
        state = state.apply_step(Step::Passphrase).unwrap();
        state = state.apply_step(Step::Keyboard).unwrap();
        let steps: Vec<Step> = state.applied().iter().copied().collect();
        assert_eq!(steps, [Step::Language, Step::Keyboard, Step::Hostname]);
    }

    #[test]
    fn begin_account_only_in_fresh() {
        for phase in Phase::ALL {
            let result = in_phase(phase).begin_account(user());
            if phase == Phase::Fresh {
                let next = result.unwrap();
                assert_eq!(next.phase(), Phase::PendingPassword);
                assert_eq!(next.user(), Some(&user()));
                assert_eq!(next.check(), Ok(()));
            } else {
                assert_eq!(
                    result,
                    Err(TransitionError::WrongPhase {
                        op: Op::CreateAccount,
                        phase
                    })
                );
            }
        }
    }

    #[test]
    fn password_set_only_in_pending_password() {
        for phase in Phase::ALL {
            let result = in_phase(phase).password_set();
            if phase == Phase::PendingPassword {
                let next = result.unwrap();
                assert_eq!(next.phase(), Phase::AccountReady);
                assert_eq!(next.user(), Some(&user()));
                assert_eq!(next.check(), Ok(()));
            } else {
                assert_eq!(
                    result,
                    Err(TransitionError::WrongPhase {
                        op: Op::SetPassword,
                        phase
                    })
                );
            }
        }
    }

    #[test]
    fn rollback_account_only_in_pending_password_and_keeps_the_rest() {
        for phase in Phase::ALL {
            let base = in_phase(phase);
            let result = base.rollback_account();
            if phase == Phase::PendingPassword {
                let next = result.unwrap();
                assert_eq!(next.phase(), Phase::Fresh);
                assert_eq!(next.user(), None);
                assert_eq!(next.check(), Ok(()));
            } else {
                assert_eq!(
                    result,
                    Err(TransitionError::WrongPhase {
                        op: Op::CreateAccount,
                        phase
                    })
                );
            }
        }
        let configured = State::fresh()
            .apply_step(Step::Keyboard)
            .unwrap()
            .begin_account(user())
            .unwrap();
        let back = configured.rollback_account().unwrap();
        assert!(back.applied().contains(&Step::Keyboard));
        assert_eq!(back.phase(), Phase::Fresh);
    }

    #[test]
    fn finish_and_mark_done_only_in_account_ready() {
        for phase in Phase::ALL {
            let base = in_phase(phase);
            for result in [base.finish(), base.mark_done()] {
                if phase == Phase::AccountReady {
                    let next = result.unwrap();
                    assert_eq!(next.phase(), Phase::Done);
                    assert_eq!(next.user(), None);
                    assert_eq!(next.check(), Ok(()));
                } else {
                    assert_eq!(
                        result,
                        Err(TransitionError::WrongPhase {
                            op: Op::Finish,
                            phase
                        })
                    );
                }
            }
        }
    }

    #[test]
    fn transitions_do_not_change_the_state_they_start_from() {
        let before = State::fresh();
        let copy = before.clone();
        let _next = before.apply_step(Step::Hostname).unwrap();
        let _next = before.begin_account(user()).unwrap();
        assert_eq!(before, copy);
    }

    #[test]
    fn wrong_phase_error_names_the_operation_and_the_phase() {
        let error = in_phase(Phase::Done).finish().unwrap_err();
        assert_eq!(error.to_string(), "finish is not allowed in phase done");
    }

    #[test]
    fn check_refuses_incoherent_states() {
        let wrong_version = State::unchecked_for_tests(2, Phase::Fresh, None);
        assert_eq!(
            wrong_version.check(),
            Err(StateIncoherent::UnknownVersion(2))
        );
        for phase in [Phase::PendingPassword, Phase::AccountReady] {
            let missing = State::unchecked_for_tests(1, phase, None);
            assert_eq!(missing.check(), Err(StateIncoherent::UserMissing));
        }
        for phase in [Phase::Fresh, Phase::Done] {
            let unexpected = State::unchecked_for_tests(1, phase, Some(user()));
            assert_eq!(unexpected.check(), Err(StateIncoherent::UserUnexpected));
        }
    }

    #[test]
    fn serde_round_trip_for_every_phase() {
        for phase in Phase::ALL {
            let state = in_phase(phase);
            let json = serde_json::to_string(&state).unwrap();
            let back: State = serde_json::from_str(&json).unwrap();
            assert_eq!(back, state);
        }
    }

    #[test]
    fn serde_shape_is_stable() {
        let state = State::fresh()
            .apply_step(Step::Keyboard)
            .unwrap()
            .apply_step(Step::Language)
            .unwrap()
            .begin_account(user())
            .unwrap();
        let value = serde_json::to_value(&state).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "version": 1,
                "phase": "pending-password",
                "user": "ada",
                "applied": ["language", "keyboard"],
            })
        );
    }

    fn parse(json: &str) -> Result<State, serde_json::Error> {
        serde_json::from_str(json)
    }

    #[test]
    fn deserialize_accepts_a_coherent_document() {
        let state = parse(
            r#"{"version":1,"phase":"account-ready","user":"ada",
                "applied":["hostname"]}"#,
        )
        .unwrap();
        assert_eq!(state.phase(), Phase::AccountReady);
        assert!(state.applied().contains(&Step::Hostname));
    }

    #[test]
    fn deserialize_refuses_an_unknown_field() {
        let result = parse(r#"{"version":1,"phase":"fresh","user":null,"applied":[],"extra":1}"#);
        assert!(result.is_err());
    }

    #[test]
    fn deserialize_refuses_a_file_that_still_has_the_removed_key() {
        for value in ["null", r#""fr""#] {
            let json = format!(
                r#"{{"version":1,"phase":"fresh","user":null,"applied":[],"initramfs_keymap":{value}}}"#
            );
            assert!(parse(&json).is_err(), "{json}");
        }
    }

    #[test]
    fn deserialize_refuses_a_wrong_version() {
        for version in [0, 2, 4_294_967_295_u64] {
            let json =
                format!(r#"{{"version":{version},"phase":"fresh","user":null,"applied":[]}}"#);
            assert!(parse(&json).is_err(), "{version}");
        }
    }

    #[test]
    fn deserialize_refuses_a_user_in_the_wrong_phase() {
        for phase in ["fresh", "done"] {
            let json = format!(r#"{{"version":1,"phase":"{phase}","user":"ada","applied":[]}}"#);
            let message = parse(&json).unwrap_err().to_string();
            assert!(message.contains("no account"), "{phase}: {message}");
        }
        for phase in ["pending-password", "account-ready"] {
            let json = format!(r#"{{"version":1,"phase":"{phase}","user":null,"applied":[]}}"#);
            let message = parse(&json).unwrap_err().to_string();
            assert!(message.contains("needs a user"), "{phase}: {message}");
        }
    }

    #[test]
    fn deserialize_refuses_duplicate_steps() {
        let message = parse(
            r#"{"version":1,"phase":"fresh","user":null,
                "applied":["language","hostname","language"]}"#,
        )
        .unwrap_err()
        .to_string();
        assert!(message.contains("language is listed twice"), "{message}");
    }

    #[test]
    fn deserialize_refuses_invalid_values_and_shapes() {
        let bad = [
            r#"{"version":1,"phase":"bogus","user":null,"applied":[]}"#,
            r#"{"version":1,"phase":"fresh","user":null,"applied":["bogus"]}"#,
            r#"{"version":1,"phase":"pending-password","user":"root","applied":[]}"#,
            r#"{"version":"1","phase":"fresh","user":null,"applied":[]}"#,
            r#"{"phase":"fresh","user":null,"applied":[]}"#,
            r#"[]"#,
            r#"null"#,
        ];
        for json in bad {
            assert!(parse(json).is_err(), "{json}");
        }
    }

    // The disk records: what the engine measured about the temporary key and
    // how far the passphrase change got.

    /// A fresh state that carries both disk records.
    fn measured() -> State {
        State::fresh()
            .with_disk_probe(DiskProbe::Opens)
            .unwrap()
            .with_disk_progress(DiskProgress::PhraseProved)
            .unwrap()
    }

    /// The state of `phase`, reached through the transitions from `measured`.
    fn measured_in(phase: Phase) -> State {
        let fresh = measured();
        match phase {
            Phase::Fresh => fresh,
            Phase::PendingPassword => fresh.begin_account(user()).unwrap(),
            Phase::AccountReady => fresh.begin_account(user()).unwrap().password_set().unwrap(),
            Phase::Done => measured_in(Phase::AccountReady).finish().unwrap(),
        }
    }

    #[test]
    fn a_fresh_state_has_no_disk_records() {
        let state = State::fresh();
        assert_eq!(state.disk_probe(), None);
        assert_eq!(state.disk_progress(), None);
    }

    #[test]
    fn the_disk_transitions_record_their_value_and_nothing_else() {
        let base = State::fresh().apply_step(Step::Hostname).unwrap();
        for probe in [DiskProbe::Opens, DiskProbe::Closed] {
            let next = base.with_disk_probe(probe).unwrap();
            assert_eq!(next.disk_probe(), Some(probe));
            assert_eq!(next.disk_progress(), None);
            assert_eq!(next.applied(), base.applied());
            assert_eq!(next.phase(), Phase::Fresh);
            assert_eq!(next.check(), Ok(()));
        }
        for progress in [
            DiskProgress::PhraseProved,
            DiskProgress::ImagesClean,
            DiskProgress::KeyRemoved,
        ] {
            let next = base.with_disk_progress(progress).unwrap();
            assert_eq!(next.disk_progress(), Some(progress));
            assert_eq!(next.disk_probe(), None);
            assert_eq!(next.applied(), base.applied());
            assert_eq!(next.phase(), Phase::Fresh);
            assert_eq!(next.check(), Ok(()));
        }
        assert_eq!(base.disk_probe(), None);
        assert_eq!(base.disk_progress(), None);
    }

    #[test]
    fn a_later_record_replaces_an_earlier_one() {
        let probed = State::fresh().with_disk_probe(DiskProbe::Opens).unwrap();
        let again = probed.with_disk_probe(DiskProbe::Closed).unwrap();
        assert_eq!(again.disk_probe(), Some(DiskProbe::Closed));
        let moved = measured()
            .with_disk_progress(DiskProgress::KeyRemoved)
            .unwrap();
        assert_eq!(moved.disk_progress(), Some(DiskProgress::KeyRemoved));
        assert_eq!(moved.disk_probe(), Some(DiskProbe::Opens));
    }

    #[test]
    fn a_new_probe_keeps_the_progress_and_a_new_progress_keeps_the_probe() {
        let probed = measured().with_disk_probe(DiskProbe::Closed).unwrap();
        assert_eq!(probed.disk_probe(), Some(DiskProbe::Closed));
        assert_eq!(probed.disk_progress(), Some(DiskProgress::PhraseProved));
        let moved = measured()
            .with_disk_progress(DiskProgress::ImagesClean)
            .unwrap();
        assert_eq!(moved.disk_progress(), Some(DiskProgress::ImagesClean));
        assert_eq!(moved.disk_probe(), Some(DiskProbe::Opens));
    }

    #[test]
    fn the_disk_records_are_written_only_in_fresh() {
        for phase in Phase::ALL {
            let base = in_phase(phase);
            let probe = base.with_disk_probe(DiskProbe::Closed);
            let progress = base.with_disk_progress(DiskProgress::ImagesClean);
            if phase == Phase::Fresh {
                assert!(probe.is_ok());
                assert!(progress.is_ok());
            } else {
                let refused = Err(TransitionError::WrongPhase {
                    op: Op::Apply,
                    phase,
                });
                assert_eq!(probe, refused, "{}", phase.name());
                assert_eq!(progress, refused, "{}", phase.name());
            }
        }
    }

    #[test]
    fn every_other_transition_carries_the_disk_records() {
        for step in Step::ALL {
            if step == Step::Passphrase {
                continue;
            }
            let next = measured().apply_step(step).unwrap();
            assert_eq!(next.disk_probe(), Some(DiskProbe::Opens), "{}", step.name());
            assert_eq!(
                next.disk_progress(),
                Some(DiskProgress::PhraseProved),
                "{}",
                step.name()
            );
        }
        for phase in Phase::ALL {
            let state = measured_in(phase);
            assert_eq!(state.disk_probe(), Some(DiskProbe::Opens), "{phase:?}");
            assert_eq!(
                state.disk_progress(),
                Some(DiskProgress::PhraseProved),
                "{phase:?}"
            );
        }
        let back = measured_in(Phase::PendingPassword)
            .rollback_account()
            .unwrap();
        assert_eq!(back.phase(), Phase::Fresh);
        assert_eq!(back.disk_probe(), Some(DiskProbe::Opens));
        assert_eq!(back.disk_progress(), Some(DiskProgress::PhraseProved));
        let done = measured_in(Phase::AccountReady).mark_done().unwrap();
        assert_eq!(done.disk_probe(), Some(DiskProbe::Opens));
        assert_eq!(done.disk_progress(), Some(DiskProgress::PhraseProved));
    }

    #[test]
    fn the_passphrase_step_ends_the_progress_and_keeps_the_probe() {
        let next = measured().apply_step(Step::Passphrase).unwrap();
        assert_eq!(next.disk_progress(), None);
        assert_eq!(next.disk_probe(), Some(DiskProbe::Opens));
        assert!(next.applied().contains(&Step::Passphrase));
        // The same step again changes nothing more.
        assert_eq!(next.apply_step(Step::Passphrase).unwrap(), next);
        assert_eq!(measured().disk_progress(), Some(DiskProgress::PhraseProved));
    }

    #[test]
    fn a_keyboard_after_the_passphrase_keeps_the_probe_so_the_passphrase_is_asked_again() {
        let next = measured()
            .apply_step(Step::Passphrase)
            .unwrap()
            .apply_step(Step::Keyboard)
            .unwrap();
        assert!(!next.applied().contains(&Step::Passphrase));
        assert_eq!(next.disk_probe(), Some(DiskProbe::Opens));
        assert_eq!(next.disk_progress(), None);
    }

    #[test]
    fn the_disk_records_round_trip_in_every_phase() {
        for phase in Phase::ALL {
            let state = measured_in(phase);
            let json = serde_json::to_string(&state).unwrap();
            let back: State = serde_json::from_str(&json).unwrap();
            assert_eq!(back, state, "{phase:?}");
            assert_eq!(back.disk_probe(), Some(DiskProbe::Opens), "{phase:?}");
            assert_eq!(
                back.disk_progress(),
                Some(DiskProgress::PhraseProved),
                "{phase:?}"
            );
        }
        for probe in [DiskProbe::Opens, DiskProbe::Closed] {
            let state = State::fresh().with_disk_probe(probe).unwrap();
            let json = serde_json::to_string(&state).unwrap();
            assert_eq!(parse(&json).unwrap().disk_probe(), Some(probe));
        }
    }

    #[test]
    fn the_disk_records_have_their_own_keys_after_the_applied_steps() {
        let value = serde_json::to_value(measured().apply_step(Step::Language).unwrap()).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "version": 1,
                "phase": "fresh",
                "user": null,
                "applied": ["language"],
                "disk_probe": "opens",
                "disk_progress": "phrase-proved",
            })
        );
        let text = serde_json::to_string(&measured()).unwrap();
        assert!(
            text.ends_with(r#""disk_probe":"opens","disk_progress":"phrase-proved"}"#),
            "{text}"
        );
    }

    #[test]
    fn a_state_without_the_records_writes_no_key_for_them() {
        let value = serde_json::to_value(State::fresh()).unwrap();
        let object = value.as_object().unwrap();
        assert!(!object.contains_key("disk_probe"));
        assert!(!object.contains_key("disk_progress"));
        // Only the record that is set is written.
        let probed = State::fresh().with_disk_probe(DiskProbe::Closed).unwrap();
        let object = serde_json::to_value(probed).unwrap();
        assert_eq!(object["disk_probe"], "closed");
        assert!(object.get("disk_progress").is_none());
    }

    #[test]
    fn the_record_values_have_their_kebab_case_names() {
        let probes = [(DiskProbe::Opens, "opens"), (DiskProbe::Closed, "closed")];
        for (probe, name) in probes {
            assert_eq!(
                serde_json::to_string(&probe).unwrap(),
                format!("\"{name}\"")
            );
        }
        let progress = [
            (DiskProgress::PhraseProved, "phrase-proved"),
            (DiskProgress::ImagesClean, "images-clean"),
            (DiskProgress::KeyRemoved, "key-removed"),
        ];
        for (progress, name) in progress {
            assert_eq!(
                serde_json::to_string(&progress).unwrap(),
                format!("\"{name}\"")
            );
        }
    }

    #[test]
    fn an_old_document_without_the_records_still_reads() {
        for json in [
            r#"{"version":1,"phase":"fresh","user":null,"applied":["language"]}"#,
            r#"{"version":1,"phase":"fresh","user":null,"applied":[],"disk_probe":null,"disk_progress":null}"#,
        ] {
            let state = parse(json).unwrap();
            assert_eq!(state.disk_probe(), None, "{json}");
            assert_eq!(state.disk_progress(), None, "{json}");
        }
    }

    #[test]
    fn a_document_may_carry_the_records_in_any_phase() {
        for (phase, user) in [
            ("fresh", "null"),
            ("pending-password", r#""ada""#),
            ("account-ready", r#""ada""#),
            ("done", "null"),
        ] {
            let json = format!(
                r#"{{"version":1,"phase":"{phase}","user":{user},"applied":[],
                    "disk_probe":"closed","disk_progress":"key-removed"}}"#
            );
            let state = parse(&json).unwrap();
            assert_eq!(state.disk_probe(), Some(DiskProbe::Closed), "{phase}");
            assert_eq!(
                state.disk_progress(),
                Some(DiskProgress::KeyRemoved),
                "{phase}"
            );
        }
    }

    #[test]
    fn deserialize_refuses_a_record_that_is_not_one() {
        let bad = [
            r#""disk_probe":"unknown""#,
            r#""disk_probe":"Opens""#,
            r#""disk_probe":"""#,
            r#""disk_probe":true"#,
            r#""disk_probe":1"#,
            r#""disk_progress":"done""#,
            r#""disk_progress":"images_clean""#,
            r#""disk_progress":0"#,
        ];
        for field in bad {
            let json =
                format!(r#"{{"version":1,"phase":"fresh","user":null,"applied":[],{field}}}"#);
            assert!(parse(&json).is_err(), "{json}");
        }
    }
}

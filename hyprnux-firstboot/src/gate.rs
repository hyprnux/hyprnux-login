//! The arming gate: given the facts the collector established about the
//! machine, decide whether a wizard may exist. The decision is pure and fails
//! closed: a fact that could not be established closes the gate.

use crate::state::{Phase, State};
use crate::validate::UserName;

/// A fact the collector could not establish.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unknown {
    /// Whether the system is the live ISO.
    LiveIso,
    /// Whether the done marker exists.
    DoneMarker,
    /// The list of human accounts.
    Accounts,
    /// The engine's state file.
    State,
}

impl Unknown {
    /// The name of the fact in kebab case, for logs.
    pub fn code(self) -> &'static str {
        match self {
            Unknown::LiveIso => "live-iso",
            Unknown::DoneMarker => "done-marker",
            Unknown::Accounts => "accounts",
            Unknown::State => "state",
        }
    }
}

/// A human account found on the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// The login name, when it is one the engine could have created. An
    /// account whose name is not (`None`) still counts as an account but is
    /// never the one the state waits for.
    pub name: Option<UserName>,
    /// Whether the account is a member of the `wheel` group.
    pub in_wheel: bool,
    /// What the account's shadow entry says about logging in with a password.
    pub credential: Credential,
}

/// What the shadow entry of an account says about logging in with a password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Credential {
    /// There is no shadow entry: the password database cannot authenticate the
    /// account, so nobody logs in to it with a password. It is what a cut
    /// inside `useradd` leaves, after `passwd` and before `shadow`.
    Missing,
    /// The hash is locked (see [`hash_is_locked`]).
    Locked,
    /// Anything else, an empty field included: the account may log in.
    Open,
}

/// Everything the gate looks at. Each fact is either established or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// Whether the system is the live ISO.
    pub live_iso: Result<bool, Unknown>,
    /// Whether the done marker exists.
    pub done_marker: Result<bool, Unknown>,
    /// Every human account: a uid in the `login.defs` range, from any source.
    pub accounts: Result<Vec<Account>, Unknown>,
    /// The engine's state; `Ok(None)` means there is no state file.
    pub state: Result<Option<State>, Unknown>,
}

/// Why the gate is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// A fact could not be established.
    UnknownFact(Unknown),
    /// The system is the live ISO.
    LiveIso,
    /// The done marker exists.
    DoneMarker,
    /// The state says the first boot is over.
    PhaseDone,
    /// Two or more human accounts exist.
    TooManyAccounts,
    /// The single account is not the one the state is waiting for.
    AccountNotPending,
    /// The state says the account is ready but no account exists.
    AccountReadyWithoutAccount,
    /// The account is complete; only the marker and the state remain to be
    /// written, which the arming step does.
    AccountComplete,
    /// The account named by the state already has a real password.
    PasswordAlreadySet,
}

impl Reason {
    /// The reason in kebab case, for logs and the arming step's journal line.
    pub fn code(self) -> &'static str {
        match self {
            Reason::UnknownFact(Unknown::LiveIso) => "unknown-live-iso",
            Reason::UnknownFact(Unknown::DoneMarker) => "unknown-done-marker",
            Reason::UnknownFact(Unknown::Accounts) => "unknown-accounts",
            Reason::UnknownFact(Unknown::State) => "unknown-state",
            Reason::LiveIso => "live-iso",
            Reason::DoneMarker => "done-marker",
            Reason::PhaseDone => "phase-done",
            Reason::TooManyAccounts => "too-many-accounts",
            Reason::AccountNotPending => "account-not-pending",
            Reason::AccountReadyWithoutAccount => "account-ready-without-account",
            Reason::AccountComplete => "account-complete",
            Reason::PasswordAlreadySet => "password-already-set",
        }
    }
}

/// The gate's decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// A wizard may run, starting from this state.
    Armed(State),
    /// No wizard may run.
    Closed(Reason),
}

/// Decides from `facts`. The rules apply in this order and the first match
/// wins:
///
/// 1. A fact that is unknown closes the gate (live ISO, done marker,
///    accounts, state, checked in that order, before anything else).
/// 2. The live ISO, 3. the done marker and 4. a `Done` state close it.
/// 5. By the number of human accounts: two or more close it; none arms it
///    unless the state says the account is ready; one arms it only if the
///    state is `PendingPassword` for that very account and the account has no
///    password a person could log in with: its hash is locked, or it has no
///    shadow entry at all. Whole or cut half way through `useradd`, the first
///    `set_password` tells the two apart and removes the half-made one.
pub fn evaluate(facts: &Facts) -> Verdict {
    let live_iso = match &facts.live_iso {
        Ok(value) => *value,
        Err(unknown) => return closed_unknown(*unknown),
    };
    let done_marker = match &facts.done_marker {
        Ok(value) => *value,
        Err(unknown) => return closed_unknown(*unknown),
    };
    let accounts = match &facts.accounts {
        Ok(list) => list.as_slice(),
        Err(unknown) => return closed_unknown(*unknown),
    };
    let state = match &facts.state {
        Ok(state) => state.as_ref(),
        Err(unknown) => return closed_unknown(*unknown),
    };
    if live_iso {
        return Verdict::Closed(Reason::LiveIso);
    }
    if done_marker {
        return Verdict::Closed(Reason::DoneMarker);
    }
    if state.is_some_and(|s| s.phase() == Phase::Done) {
        return Verdict::Closed(Reason::PhaseDone);
    }
    match accounts {
        [] => evaluate_without_account(state),
        [account] => evaluate_single_account(account, state),
        _ => Verdict::Closed(Reason::TooManyAccounts),
    }
}

/// The verdict for a fact that could not be established.
fn closed_unknown(unknown: Unknown) -> Verdict {
    Verdict::Closed(Reason::UnknownFact(unknown))
}

/// The verdict on a machine with no human account. A pending account that
/// does not exist yet is the recorded intent and is armed.
fn evaluate_without_account(state: Option<&State>) -> Verdict {
    match state {
        None => Verdict::Armed(State::fresh()),
        Some(state) => match state.phase() {
            Phase::Fresh | Phase::PendingPassword => Verdict::Armed(state.clone()),
            Phase::AccountReady => Verdict::Closed(Reason::AccountReadyWithoutAccount),
            Phase::Done => Verdict::Closed(Reason::PhaseDone),
        },
    }
}

/// The verdict on a machine with exactly one human account.
///
/// The machine is armed again only for the account the engine itself meant to
/// make: the state, which only the engine writes and which it writes before
/// `useradd` runs, is `PendingPassword` and names it. Such an account is armed
/// whenever it has no password a person could log in with, whole or cut half
/// way through `useradd`; the first `set_password` removes a half-made one and
/// the wizard asks for the account again, so no half-made account is ever
/// completed or reused. An account with a password, or one the state does not
/// name, closes the gate.
fn evaluate_single_account(account: &Account, state: Option<&State>) -> Verdict {
    let Some(state) = state else {
        return Verdict::Closed(Reason::AccountNotPending);
    };
    let names_account = account
        .name
        .as_ref()
        .is_some_and(|name| state.user() == Some(name));
    if state.phase() == Phase::AccountReady
        && names_account
        && account.in_wheel
        && account.credential == Credential::Open
    {
        return Verdict::Closed(Reason::AccountComplete);
    }
    if state.phase() != Phase::PendingPassword || !names_account {
        return Verdict::Closed(Reason::AccountNotPending);
    }
    match account.credential {
        Credential::Missing | Credential::Locked => Verdict::Armed(state.clone()),
        Credential::Open => Verdict::Closed(Reason::PasswordAlreadySet),
    }
}

/// Whether a password hash field of `/etc/shadow` cannot log anyone in: it
/// starts with `!` or `*`. An empty field is not locked, because it needs no
/// password to log in.
pub fn hash_is_locked(field: &str) -> bool {
    field.starts_with(['!', '*'])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(text: &str) -> UserName {
        UserName::parse(text).unwrap()
    }

    fn credential(locked: bool) -> Credential {
        if locked {
            Credential::Locked
        } else {
            Credential::Open
        }
    }

    fn account(text: &str, in_wheel: bool, locked: bool) -> Account {
        Account {
            name: Some(name(text)),
            in_wheel,
            credential: credential(locked),
        }
    }

    fn account_without_shadow(text: &str, in_wheel: bool) -> Account {
        Account {
            name: Some(name(text)),
            in_wheel,
            credential: Credential::Missing,
        }
    }

    fn nameless_account(in_wheel: bool, locked: bool) -> Account {
        Account {
            name: None,
            in_wheel,
            credential: credential(locked),
        }
    }

    fn pending(text: &str) -> State {
        State::fresh().begin_account(name(text)).unwrap()
    }

    fn ready(text: &str) -> State {
        pending(text).password_set().unwrap()
    }

    fn done() -> State {
        ready("ada").finish().unwrap()
    }

    fn facts(accounts: Vec<Account>, state: Option<State>) -> Facts {
        Facts {
            live_iso: Ok(false),
            done_marker: Ok(false),
            accounts: Ok(accounts),
            state: Ok(state),
        }
    }

    fn armed(state: State) -> Verdict {
        Verdict::Armed(state)
    }

    fn closed(reason: Reason) -> Verdict {
        Verdict::Closed(reason)
    }

    #[test]
    fn every_reason_and_fact_has_a_distinct_kebab_case_code() {
        let facts = [
            Unknown::LiveIso,
            Unknown::DoneMarker,
            Unknown::Accounts,
            Unknown::State,
        ];
        let mut codes: Vec<&str> = facts.iter().map(|fact| fact.code()).collect();
        let mut reasons: Vec<Reason> = facts.iter().map(|f| Reason::UnknownFact(*f)).collect();
        reasons.extend([
            Reason::LiveIso,
            Reason::DoneMarker,
            Reason::PhaseDone,
            Reason::TooManyAccounts,
            Reason::AccountNotPending,
            Reason::AccountReadyWithoutAccount,
            Reason::AccountComplete,
            Reason::PasswordAlreadySet,
        ]);
        let reason_codes: Vec<&str> = reasons.iter().map(|reason| reason.code()).collect();
        let mut unique = reason_codes.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), reasons.len(), "{reason_codes:?}");
        codes.extend(reason_codes);
        for code in codes {
            assert!(!code.is_empty(), "empty code");
            assert!(
                code.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'),
                "{code:?}"
            );
            assert!(!code.starts_with('-') && !code.ends_with('-'), "{code:?}");
        }
        assert_eq!(Reason::UnknownFact(Unknown::State).code(), "unknown-state");
        assert_eq!(Reason::PasswordAlreadySet.code(), "password-already-set");
    }

    #[test]
    fn hash_is_locked_table() {
        let cases = [
            ("", false),
            ("!", true),
            ("*", true),
            ("!*", true),
            ("!!", true),
            ("$y$j9T$abc$def", false),
            ("!$y$j9T$abc$def", true),
            ("*$y$j9T$abc$def", true),
            (" !", false),
            ("x!", false),
        ];
        for (field, locked) in cases {
            assert_eq!(hash_is_locked(field), locked, "{field:?}");
        }
    }

    #[test]
    fn a_machine_with_nothing_is_armed_fresh() {
        assert_eq!(evaluate(&facts(vec![], None)), armed(State::fresh()));
        assert_eq!(
            evaluate(&facts(vec![], Some(State::fresh()))),
            armed(State::fresh())
        );
    }

    #[test]
    fn a_fresh_state_keeps_its_applied_steps_when_armed() {
        let state = State::fresh()
            .apply_step(crate::state::Step::Language)
            .unwrap();
        assert_eq!(evaluate(&facts(vec![], Some(state.clone()))), armed(state));
    }

    #[test]
    fn a_pending_intent_whose_user_does_not_exist_yet_is_armed() {
        let state = pending("ada");
        assert_eq!(evaluate(&facts(vec![], Some(state.clone()))), armed(state));
    }

    #[test]
    fn account_ready_with_no_account_is_closed() {
        assert_eq!(
            evaluate(&facts(vec![], Some(ready("ada")))),
            closed(Reason::AccountReadyWithoutAccount)
        );
    }

    #[test]
    fn a_pending_account_that_is_whole_locked_and_in_wheel_is_armed() {
        let state = pending("ada");
        assert_eq!(
            evaluate(&facts(
                vec![account("ada", true, true)],
                Some(state.clone())
            )),
            armed(state)
        );
    }

    #[test]
    fn a_pending_account_with_a_real_password_closes_the_gate() {
        for in_wheel in [true, false] {
            assert_eq!(
                evaluate(&facts(
                    vec![account("ada", in_wheel, false)],
                    Some(pending("ada"))
                )),
                closed(Reason::PasswordAlreadySet),
                "in_wheel {in_wheel}"
            );
        }
    }

    #[test]
    fn a_pending_account_cut_before_wheel_is_armed() {
        // `useradd` was cut between its steps: the account is locked and the
        // group file has not got it yet. The first `set_password` removes it.
        let state = pending("ada");
        assert_eq!(
            evaluate(&facts(
                vec![account("ada", false, true)],
                Some(state.clone())
            )),
            armed(state)
        );
    }

    #[test]
    fn a_pending_account_with_no_shadow_entry_is_armed_in_wheel_or_not() {
        // `useradd` was cut after `passwd` and before `shadow`: nobody can log
        // in to that account, so it is no reason to keep the wizard away.
        let state = pending("ada");
        for in_wheel in [true, false] {
            assert_eq!(
                evaluate(&facts(
                    vec![account_without_shadow("ada", in_wheel)],
                    Some(state.clone())
                )),
                armed(state.clone()),
                "in_wheel {in_wheel}"
            );
        }
    }

    #[test]
    fn an_account_with_no_shadow_entry_is_armed_only_for_the_name_the_state_gives() {
        for in_wheel in [true, false] {
            for state in [
                None,
                Some(State::fresh()),
                Some(pending("other")),
                Some(ready("ada")),
                Some(ready("other")),
            ] {
                assert_eq!(
                    evaluate(&facts(
                        vec![account_without_shadow("ada", in_wheel)],
                        state.clone()
                    )),
                    closed(Reason::AccountNotPending),
                    "state {state:?} wheel {in_wheel}"
                );
            }
        }
    }

    #[test]
    fn an_account_with_no_shadow_entry_is_never_the_password_that_was_set() {
        // The state says the password is set, but there is no entry to hold it.
        assert_eq!(
            evaluate(&facts(
                vec![account_without_shadow("ada", true)],
                Some(ready("ada"))
            )),
            closed(Reason::AccountNotPending)
        );
    }

    #[test]
    fn a_nameless_account_with_no_shadow_entry_is_never_the_pending_account() {
        let nameless = Account {
            name: None,
            in_wheel: true,
            credential: Credential::Missing,
        };
        for state in [pending("ada"), ready("ada")] {
            assert_eq!(
                evaluate(&facts(vec![nameless.clone()], Some(state.clone()))),
                closed(Reason::AccountNotPending),
                "{state:?}"
            );
        }
    }

    #[test]
    fn a_state_naming_another_user_than_the_single_account_is_not_pending() {
        assert_eq!(
            evaluate(&facts(
                vec![account("other", true, true)],
                Some(pending("ada"))
            )),
            closed(Reason::AccountNotPending)
        );
        assert_eq!(
            evaluate(&facts(
                vec![account("other", true, true)],
                Some(ready("ada"))
            )),
            closed(Reason::AccountNotPending)
        );
    }

    #[test]
    fn an_account_whose_name_is_not_a_valid_one_is_never_the_pending_account() {
        for state in [pending("ada"), ready("ada")] {
            for (in_wheel, locked) in [(true, true), (true, false), (false, true), (false, false)] {
                let verdict = evaluate(&facts(
                    vec![nameless_account(in_wheel, locked)],
                    Some(state.clone()),
                ));
                assert_eq!(
                    verdict,
                    closed(Reason::AccountNotPending),
                    "state {state:?} wheel {in_wheel} locked {locked}"
                );
            }
        }
    }

    #[test]
    fn an_account_whose_name_is_not_a_valid_one_still_counts_as_an_account() {
        assert_eq!(
            evaluate(&facts(
                vec![account("ada", true, true), nameless_account(false, false)],
                Some(pending("ada"))
            )),
            closed(Reason::TooManyAccounts)
        );
    }

    #[test]
    fn a_single_account_with_no_state_or_a_fresh_state_is_not_pending() {
        for state in [None, Some(State::fresh())] {
            for (in_wheel, locked) in [(true, true), (true, false), (false, true), (false, false)] {
                assert_eq!(
                    evaluate(&facts(
                        vec![account("ada", in_wheel, locked)],
                        state.clone()
                    )),
                    closed(Reason::AccountNotPending),
                    "state {state:?} wheel {in_wheel} locked {locked}"
                );
            }
        }
    }

    #[test]
    fn a_complete_account_leaves_the_gate_closed() {
        assert_eq!(
            evaluate(&facts(
                vec![account("ada", true, false)],
                Some(ready("ada"))
            )),
            closed(Reason::AccountComplete)
        );
    }

    #[test]
    fn an_account_ready_state_that_does_not_match_its_account_is_not_pending() {
        // Still locked: the password is not set yet, the state is ahead.
        assert_eq!(
            evaluate(&facts(vec![account("ada", true, true)], Some(ready("ada")))),
            closed(Reason::AccountNotPending)
        );
        // Not in wheel.
        assert_eq!(
            evaluate(&facts(
                vec![account("ada", false, false)],
                Some(ready("ada"))
            )),
            closed(Reason::AccountNotPending)
        );
    }

    #[test]
    fn two_accounts_close_the_gate_whatever_the_state() {
        let two = vec![account("ada", true, true), account("other", false, false)];
        for state in [
            None,
            Some(State::fresh()),
            Some(pending("ada")),
            Some(ready("ada")),
        ] {
            assert_eq!(
                evaluate(&facts(two.clone(), state.clone())),
                closed(Reason::TooManyAccounts),
                "{state:?}"
            );
        }
    }

    #[test]
    fn the_live_iso_and_the_marker_close_the_gate() {
        let mut live = facts(vec![], None);
        live.live_iso = Ok(true);
        assert_eq!(evaluate(&live), closed(Reason::LiveIso));
        let mut marked = facts(vec![], None);
        marked.done_marker = Ok(true);
        assert_eq!(evaluate(&marked), closed(Reason::DoneMarker));
    }

    #[test]
    fn the_live_iso_comes_before_the_marker() {
        let mut both = facts(vec![], None);
        both.live_iso = Ok(true);
        both.done_marker = Ok(true);
        assert_eq!(evaluate(&both), closed(Reason::LiveIso));
    }

    #[test]
    fn a_done_state_closes_the_gate_with_or_without_accounts() {
        assert_eq!(
            evaluate(&facts(vec![], Some(done()))),
            closed(Reason::PhaseDone)
        );
        assert_eq!(
            evaluate(&facts(vec![account("ada", true, false)], Some(done()))),
            closed(Reason::PhaseDone)
        );
    }

    #[test]
    fn the_marker_comes_before_the_accounts_count() {
        let mut marked = facts(
            vec![account("a", true, true), account("b", true, true)],
            None,
        );
        marked.done_marker = Ok(true);
        assert_eq!(evaluate(&marked), closed(Reason::DoneMarker));
    }

    #[test]
    fn an_unknown_fact_beats_everything() {
        let unknowns = [
            Unknown::LiveIso,
            Unknown::DoneMarker,
            Unknown::Accounts,
            Unknown::State,
        ];
        for unknown in unknowns {
            let mut all_clear = facts(vec![], None);
            let mut live = facts(vec![], None);
            live.live_iso = Ok(true);
            let mut marked = facts(vec![], Some(done()));
            marked.done_marker = Ok(true);
            for base in [&mut all_clear, &mut live, &mut marked] {
                match unknown {
                    Unknown::LiveIso => base.live_iso = Err(unknown),
                    Unknown::DoneMarker => base.done_marker = Err(unknown),
                    Unknown::Accounts => base.accounts = Err(unknown),
                    Unknown::State => base.state = Err(unknown),
                }
                assert_eq!(evaluate(base), closed(Reason::UnknownFact(unknown)));
            }
        }
    }

    #[test]
    fn unknown_facts_are_reported_in_the_order_live_marker_accounts_state() {
        let all_unknown = Facts {
            live_iso: Err(Unknown::LiveIso),
            done_marker: Err(Unknown::DoneMarker),
            accounts: Err(Unknown::Accounts),
            state: Err(Unknown::State),
        };
        assert_eq!(
            evaluate(&all_unknown),
            closed(Reason::UnknownFact(Unknown::LiveIso))
        );
        let without_live = Facts {
            live_iso: Ok(false),
            ..all_unknown.clone()
        };
        assert_eq!(
            evaluate(&without_live),
            closed(Reason::UnknownFact(Unknown::DoneMarker))
        );
        let without_marker = Facts {
            done_marker: Ok(false),
            ..without_live
        };
        assert_eq!(
            evaluate(&without_marker),
            closed(Reason::UnknownFact(Unknown::Accounts))
        );
        let without_accounts = Facts {
            accounts: Ok(vec![]),
            ..without_marker
        };
        assert_eq!(
            evaluate(&without_accounts),
            closed(Reason::UnknownFact(Unknown::State))
        );
    }

    #[test]
    fn the_reported_fact_is_the_one_carried_by_the_error() {
        let mut odd = facts(vec![], None);
        odd.live_iso = Err(Unknown::State);
        assert_eq!(evaluate(&odd), closed(Reason::UnknownFact(Unknown::State)));
    }
}

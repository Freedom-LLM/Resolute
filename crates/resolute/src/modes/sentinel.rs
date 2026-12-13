pub const WAITING_PLAN_APPROVAL: &str = "waiting_plan_approval";

pub const REVIEW_REQUESTED_EVENT: &str = "plan_review_requested";
pub const APPROVED_EVENT: &str = "plan_approved";
pub const REJECTED_EVENT: &str = "plan_rejected";

pub const NO_PLAN_PENDING: &str = "No plan pending review.";

pub static COMMANDS: &[&str] = &["/plan on", "/plan off", "/plan approve", "/plan reject"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    SessionToggle,
    Config,
    ModeManifest,
    #[default]
    Default,
}

pub const TOGGLE_EVENT: &str = "plan_toggle";

pub fn resolve(
    session_toggle: Option<bool>,
    config: Option<bool>,
    mode_manifest: Option<bool>,
) -> (bool, Source) {
    if let Some(on) = session_toggle {
        return (on, Source::SessionToggle);
    }
    if let Some(on) = config {
        return (on, Source::Config);
    }
    if let Some(on) = mode_manifest {
        return (on, Source::ModeManifest);
    }
    (false, Source::Default)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PlanState {
    #[default]
    None,
    AwaitingApproval {
        plan_done_seq: u64,
        plan_hash: String,
    },
    Approved {
        reviewed_seq: u64,
        approver: String,
        plan_hash: String,
    },
    Rejected {
        reviewed_seq: u64,
        approver: String,
        reason: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Accepted(PlanState),
    Refused(&'static str),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sentinel {
    state: PlanState,
    approver: String,
}

impl Sentinel {
    pub fn new(approver: &str) -> Sentinel {
        Sentinel {
            state: PlanState::None,
            approver: approver.to_string(),
        }
    }

    pub fn state(&self) -> &PlanState {
        &self.state
    }

    pub fn plan_hash(done_content: &str) -> String {
        crate::events::log::sha256_hex(done_content.trim().as_bytes())
    }

    pub fn saw_done(&mut self, seq: u64, done_content: &str) -> Option<u64> {
        let hash = Sentinel::plan_hash(done_content);
        if let PlanState::Approved { plan_hash, .. } = &self.state
            && *plan_hash == hash
        {
            return None;
        }
        self.state = PlanState::AwaitingApproval {
            plan_done_seq: seq,
            plan_hash: hash,
        };
        Some(seq)
    }

    pub fn approve(&mut self, reviewed_seq: u64) -> Command {
        let PlanState::AwaitingApproval { plan_hash, .. } = &self.state else {
            return Command::Refused(NO_PLAN_PENDING);
        };
        self.state = PlanState::Approved {
            reviewed_seq,
            approver: self.approver.clone(),
            plan_hash: plan_hash.clone(),
        };
        Command::Accepted(self.state.clone())
    }

    pub fn reject(&mut self, reviewed_seq: u64, reason: Option<&str>) -> Command {
        if !matches!(self.state, PlanState::AwaitingApproval { .. }) {
            return Command::Refused(NO_PLAN_PENDING);
        }
        self.state = PlanState::Rejected {
            reviewed_seq,
            approver: self.approver.clone(),
            reason: reason.map(str::to_string),
        };
        Command::Accepted(self.state.clone())
    }

    pub fn attack_unlocked(&self) -> bool {
        matches!(self.state, PlanState::Approved { .. })
    }

    pub fn rollback_gate(&self) -> Option<&'static str> {
        matches!(self.state, PlanState::Rejected { .. }).then_some(super::gates::SCOPE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_plan_toggle_carries_the_only_field_its_event_requires() {
        let schema = crate::events::lookup(super::TOGGLE_EVENT).expect("plan_toggle is declared");
        let required: Vec<&str> = schema.fields.iter().filter(|f| f.required).map(|f| f.name).collect();
        assert_eq!(
            required,
            vec!["enabled"],
            "plan_toggle requires a field the toggle site does not write, so the record is refused in silence"
        );
    }


    fn sentinel() -> Sentinel {
        Sentinel::new("owner")
    }

    #[test]
    fn the_session_toggle_beats_config_and_the_mode() {
        assert_eq!(
            resolve(Some(false), Some(true), Some(true)),
            (false, Source::SessionToggle)
        );
        assert_eq!(
            resolve(Some(true), Some(false), Some(false)),
            (true, Source::SessionToggle)
        );
    }

    #[test]
    fn config_beats_the_mode_manifest() {
        assert_eq!(
            resolve(None, Some(false), Some(true)),
            (false, Source::Config)
        );
    }

    #[test]
    fn the_mode_manifest_is_the_last_word_before_the_default() {
        assert_eq!(
            resolve(None, None, Some(true)),
            (true, Source::ModeManifest)
        );
        assert_eq!(resolve(None, None, None), (false, Source::Default));
    }

    #[test]
    fn attack_stays_locked_until_the_plan_is_approved() {
        let mut s = sentinel();
        assert!(!s.attack_unlocked(), "nothing declared yet");
        s.saw_done(10, "DONE = ship the parser");
        assert!(!s.attack_unlocked(), "declared but not approved");
        assert!(matches!(s.state(), PlanState::AwaitingApproval { .. }));
        s.approve(11);
        assert!(s.attack_unlocked());
        assert!(matches!(s.state(), PlanState::Approved { .. }));
    }

    #[test]
    fn a_done_declaration_requests_review() {
        let mut s = sentinel();
        assert_eq!(s.saw_done(10, "DONE = x"), Some(10));
        let PlanState::AwaitingApproval { plan_done_seq, .. } = s.state() else {
            panic!("awaiting");
        };
        assert_eq!(*plan_done_seq, 10);
        assert_eq!(REVIEW_REQUESTED_EVENT, "plan_review_requested");
    }

    #[test]
    fn a_rejection_rolls_back_to_scope() {
        let mut s = sentinel();
        s.saw_done(10, "DONE = x");
        s.reject(11, Some("too broad"));
        assert!(!s.attack_unlocked());
        assert_eq!(s.rollback_gate(), Some("SCOPE"));
        let PlanState::Rejected {
            reason, approver, ..
        } = s.state()
        else {
            panic!("rejected");
        };
        assert_eq!(reason.as_deref(), Some("too broad"));
        assert_eq!(approver, "owner");
    }

    #[test]
    fn a_rejection_reason_is_optional() {
        let mut s = sentinel();
        s.saw_done(10, "DONE = x");
        s.reject(11, None);
        assert!(matches!(
            s.state(),
            PlanState::Rejected { reason: None, .. }
        ));
    }

    #[test]
    fn approving_with_nothing_pending_is_refused() {
        let mut s = sentinel();
        assert_eq!(s.approve(1), Command::Refused("No plan pending review."));
        assert_eq!(s.reject(1, None), Command::Refused(NO_PLAN_PENDING));
    }

    #[test]
    fn approving_twice_is_refused_the_second_time() {
        let mut s = sentinel();
        s.saw_done(10, "DONE = x");
        assert!(matches!(s.approve(11), Command::Accepted(_)));
        assert_eq!(s.approve(12), Command::Refused(NO_PLAN_PENDING));
    }

    #[test]
    fn re_scoping_to_the_same_plan_keeps_the_approval() {
        let mut s = sentinel();
        s.saw_done(10, "DONE = ship the parser");
        s.approve(11);
        assert_eq!(
            s.saw_done(20, "DONE = ship the parser"),
            None,
            "no new request"
        );
        assert!(s.attack_unlocked(), "still approved");
    }

    #[test]
    fn re_scoping_to_a_different_plan_invalidates_the_approval() {
        let mut s = sentinel();
        s.saw_done(10, "DONE = fix the typo");
        s.approve(11);
        assert_eq!(s.saw_done(20, "DONE = rewrite the storage layer"), Some(20));
        assert!(!s.attack_unlocked(), "the new plan is unapproved");
        assert!(matches!(s.state(), PlanState::AwaitingApproval { .. }));
    }

    #[test]
    fn whitespace_around_the_plan_does_not_count_as_a_different_plan() {
        let mut s = sentinel();
        s.saw_done(10, "DONE = ship it");
        s.approve(11);
        assert_eq!(s.saw_done(20, "  DONE = ship it\n"), None);
    }

    #[test]
    fn the_hash_distinguishes_plans() {
        assert_ne!(
            Sentinel::plan_hash("DONE = a"),
            Sentinel::plan_hash("DONE = b")
        );
        assert_eq!(
            Sentinel::plan_hash("DONE = a"),
            Sentinel::plan_hash("DONE = a")
        );
    }

    #[test]
    fn the_four_commands_and_three_events_are_the_declared_strings() {
        assert_eq!(
            COMMANDS,
            &["/plan on", "/plan off", "/plan approve", "/plan reject"]
        );
        assert_eq!(REVIEW_REQUESTED_EVENT, "plan_review_requested");
        assert_eq!(APPROVED_EVENT, "plan_approved");
        assert!(
            crate::events::lookup(REJECTED_EVENT).is_some(),
            "`{REJECTED_EVENT}` is not a declared event type"
        );
        assert_eq!(WAITING_PLAN_APPROVAL, "waiting_plan_approval");
    }

    #[test]
    fn the_approver_is_the_os_user_and_is_only_logged() {
        let mut s = sentinel();
        s.saw_done(10, "DONE = x");
        let Command::Accepted(PlanState::Approved { approver, .. }) = s.approve(11) else {
            panic!("approved");
        };
        assert_eq!(approver, "owner");
    }
}

#[cfg(test)]
mod wiring_tests {
    use super::*;

    #[test]
    fn the_session_state_exists_and_is_a_waiting_state() {
        let state = crate::session::state::State::parse(WAITING_PLAN_APPROVAL)
            .expect("the plan-review state is missing from the state machine");
        assert!(state.is_waiting(), "a plan under review is not running");
        assert!(
            crate::session::state::is_permitted(crate::session::state::State::Running, state,),
            "a running session cannot enter plan review"
        );
        assert!(
            crate::session::state::is_permitted(state, crate::session::state::State::Running,),
            "a reviewed plan cannot resume"
        );
    }

    #[test]
    fn the_constants_match_the_literals_the_writers_pass() {
        assert_eq!(REVIEW_REQUESTED_EVENT, "plan_review_requested");
        assert_eq!(APPROVED_EVENT, "plan_approved");
        assert!(
            crate::events::lookup(REJECTED_EVENT).is_some(),
            "`{REJECTED_EVENT}` is not a declared event type"
        );
    }

    #[test]
    fn the_three_event_types_are_in_the_schema() {
        for name in [REVIEW_REQUESTED_EVENT, APPROVED_EVENT, REJECTED_EVENT] {
            assert!(
                crate::events::lookup(name).is_some(),
                "the event catalog does not declare `{name}`"
            );
        }
    }

    #[test]
    fn an_unapproved_plan_holds_the_attack_gate_and_approval_releases_it() {
        use crate::modes::gates::{ANCHORS, GateState, Policy};
        let policy = Policy {
            gates: vec!["SCOPE".into(), "INTEL".into(), "ATTACK".into()],
            enforce_gates: vec!["SCOPE".into()],
            nudge_gates: Vec::new(),
        };
        let walk_to_intel = |gates: &mut GateState| {
            gates.saw_model_turn(&format!("{} = the plan", ANCHORS[0]));
            assert_eq!(gates.gate(), "INTEL", "the walk to Gate 2 failed");
        };
        let close_intel = format!("{}: the codebase is understood", ANCHORS[1]);

        let mut open = GateState::new(policy.clone(), "Test");
        open.set_plan_hold(false);
        walk_to_intel(&mut open);
        open.saw_model_turn(&close_intel);
        assert_eq!(
            open.gate(),
            "ATTACK",
            "the control never reached ATTACK, so the hold below proves nothing"
        );

        let mut held = GateState::new(policy, "Test");
        held.set_plan_hold(true);
        walk_to_intel(&mut held);
        held.saw_model_turn(&close_intel);
        assert_eq!(
            held.gate(),
            "INTEL",
            "an unapproved plan unlocked the ATTACK gate"
        );

        held.set_plan_hold(false);
        held.saw_model_turn(&close_intel);
        assert_eq!(held.gate(), "ATTACK", "approval did not unlock ATTACK");
    }
}

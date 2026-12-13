use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum State {
    Created,
    Queued,
    Running,
    WaitingPermission,
    WaitingUserInput,
    WaitingPlanApproval,
    WaitingModeResolution,
    Detached,
    Completed,
    Killed,
    Failed,
}

pub const ALL_STATES: [State; 11] = [
    State::Created,
    State::Queued,
    State::Running,
    State::WaitingPermission,
    State::WaitingUserInput,
    State::WaitingPlanApproval,
    State::WaitingModeResolution,
    State::Detached,
    State::Completed,
    State::Killed,
    State::Failed,
];

impl State {
    pub const fn as_str(self) -> &'static str {
        match self {
            State::Created => "created",
            State::Queued => "queued",
            State::Running => "running",
            State::WaitingPermission => "waiting_permission",
            State::WaitingUserInput => "waiting_user_input",
            State::WaitingPlanApproval => "waiting_plan_approval",
            State::WaitingModeResolution => "waiting_mode_resolution",
            State::Detached => "detached",
            State::Completed => "completed",
            State::Killed => "killed",
            State::Failed => "failed",
        }
    }

    pub fn parse(raw: &str) -> Option<State> {
        ALL_STATES.into_iter().find(|s| s.as_str() == raw)
    }

    pub fn in_words(self) -> &'static str {
        match self {
            State::Created => "before it began",
            State::Queued => "waiting for a free session slot",
            State::Running => "while it was working",
            State::WaitingPermission => "waiting for your answer to a permission prompt",
            State::WaitingUserInput => "waiting for your next message",
            State::WaitingPlanApproval => "waiting for you to review its plan",
            State::WaitingModeResolution => "waiting for you to choose between two modes",
            State::Detached => "detached, with no terminal attached",
            State::Completed => "completed",
            State::Killed => "stopped",
            State::Failed => "failed",
        }
    }

    pub fn as_it_stands(self) -> &'static str {
        match self {
            State::Created => "starting",
            State::Running => "working",
            State::Killed => "stopped",
            other => other.in_words(),
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, State::Completed | State::Killed | State::Failed)
    }

    pub fn final_state(self) -> Option<&'static str> {
        self.is_terminal().then_some(self.as_str())
    }

    pub fn is_waiting(self) -> bool {
        matches!(
            self,
            State::WaitingPermission
                | State::WaitingUserInput
                | State::WaitingPlanApproval
                | State::WaitingModeResolution
        )
    }

    pub fn is_mid_turn(self) -> bool {
        matches!(
            self,
            State::Running | State::WaitingPermission | State::WaitingPlanApproval | State::WaitingModeResolution
        )
    }

    pub fn is_detachable(self) -> bool {
        matches!(
            self,
            State::Running
                | State::WaitingPermission
                | State::WaitingUserInput
                | State::WaitingPlanApproval
                | State::WaitingModeResolution
        )
    }
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    OperatorInitiated,
    CrashRecovery,
    GracePeriodExpired,
    TaskComplete,
    OperatorEnd,
    OperatorKill,
    Error,
    ResourceLimit,
    SlotAvailable,
    WaitingForPermission,
    WaitingForUser,
    PermissionGranted,
    UserResponded,
    PlanReviewRequested,
    PlanApproved,
    PlanRejected,
    ModeConflict,
    ModeResolved,
    McpClientCall,
    PermissionWithdrawn,
    CanaryReported,
}

impl Reason {
    pub fn ending(state: State) -> Reason {
        match state {
            State::Completed => Reason::TaskComplete,
            State::Killed => Reason::OperatorKill,
            _ => Reason::Error,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Reason::OperatorInitiated => "operator_initiated",
            Reason::CrashRecovery => "crash_recovery",
            Reason::GracePeriodExpired => "grace_period_expired",
            Reason::TaskComplete => "task_complete",
            Reason::OperatorEnd => "operator_end",
            Reason::OperatorKill => "operator_kill",
            Reason::Error => "error",
            Reason::ResourceLimit => "resource_limit",
            Reason::SlotAvailable => "slot_available",
            Reason::WaitingForPermission => "waiting_for_permission",
            Reason::WaitingForUser => "waiting_for_user",
            Reason::PermissionGranted => "permission_granted",
            Reason::UserResponded => "user_responded",
            Reason::PlanReviewRequested => "plan_review_requested",
            Reason::PlanApproved => "plan_approved",
            Reason::PlanRejected => "plan_rejected",
            Reason::ModeConflict => "mode_conflict",
            Reason::ModeResolved => "mode_resolved",
            Reason::McpClientCall => "mcp_client_call",
            Reason::PermissionWithdrawn => "permission_withdrawn",
            Reason::CanaryReported => "canary_reported",
        }
    }

    pub fn as_a_cause(self) -> Option<&'static str> {
        match self {
            Reason::Error => Some("after an error"),
            Reason::ResourceLimit => Some("at one of its limits"),
            Reason::OperatorKill => Some("because it was stopped"),
            Reason::GracePeriodExpired => Some("when its grace period ran out"),
            Reason::CrashRecovery => Some("when the daemon recovered from a crash"),
            Reason::PermissionWithdrawn => Some("when a permission it needed was withdrawn"),
            _ => None,
        }
    }

    pub fn parse(raw: &str) -> Option<Reason> {
        const ALL: [Reason; 21] = [
            Reason::OperatorInitiated,
            Reason::CrashRecovery,
            Reason::GracePeriodExpired,
            Reason::TaskComplete,
            Reason::OperatorEnd,
            Reason::OperatorKill,
            Reason::Error,
            Reason::ResourceLimit,
            Reason::SlotAvailable,
            Reason::WaitingForPermission,
            Reason::WaitingForUser,
            Reason::PermissionGranted,
            Reason::UserResponded,
            Reason::PlanReviewRequested,
            Reason::PlanApproved,
            Reason::PlanRejected,
            Reason::ModeConflict,
            Reason::ModeResolved,
            Reason::McpClientCall,
            Reason::PermissionWithdrawn,
            Reason::CanaryReported,
        ];
        ALL.into_iter().find(|r| r.as_str() == raw)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transition {
    pub from: State,
    pub to: State,
    pub trigger: &'static str,
}

pub static TRANSITIONS: &[Transition] = &[
    Transition {
        from: State::Created,
        to: State::Queued,
        trigger: "Session submitted to daemon, daemon at max concurrent sessions",
    },
    Transition {
        from: State::Created,
        to: State::Running,
        trigger: "Session submitted to daemon, slot available",
    },
    Transition {
        from: State::Queued,
        to: State::Running,
        trigger: "Slot opens",
    },
    Transition {
        from: State::Queued,
        to: State::Detached,
        trigger: "The daemon stopped or crashed before a slot opened, settled when it next starts",
    },
    Transition {
        from: State::Created,
        to: State::Detached,
        trigger: "The daemon stopped or crashed before the session began, settled when it next starts",
    },
    Transition {
        from: State::Running,
        to: State::WaitingPermission,
        trigger: "Tool classified write-class or neutral-prompt, permission not pre-granted",
    },
    Transition {
        from: State::Running,
        to: State::WaitingUserInput,
        trigger: "AskUser called, or model returns text-only with finish_reason=stop",
    },
    Transition {
        from: State::WaitingPermission,
        to: State::Running,
        trigger: "Operator grants permission",
    },
    Transition {
        from: State::WaitingPermission,
        to: State::Failed,
        trigger: "Operator denies permission and the agent cannot proceed",
    },
    Transition {
        from: State::WaitingUserInput,
        to: State::Running,
        trigger: "Operator sends user_msg",
    },
    Transition {
        from: State::Running,
        to: State::WaitingPlanApproval,
        trigger: "Agent declared DONE and plan approval is on",
    },
    Transition {
        from: State::WaitingPlanApproval,
        to: State::Running,
        trigger: "Operator ran /plan approve, or /plan reject and the gate rolled back to SCOPE",
    },
    Transition {
        from: State::WaitingPlanApproval,
        to: State::Detached,
        trigger: "Daemon shutdown, daemon crash, or operator command (the detach rule)",
    },
    Transition {
        from: State::WaitingPlanApproval,
        to: State::Killed,
        trigger: "Operator killed the session rather than ruling on the plan",
    },
    Transition {
        from: State::Running,
        to: State::WaitingModeResolution,
        trigger: "A mode was activated whose touched_fields overlap an active mode's",
    },
    Transition {
        from: State::WaitingModeResolution,
        to: State::Running,
        trigger: "Every overlapping field was ruled on, or the operator abandoned the activation",
    },
    Transition {
        from: State::WaitingModeResolution,
        to: State::Detached,
        trigger: "Daemon shutdown, daemon crash, or operator command (the detach rule)",
    },
    Transition {
        from: State::WaitingModeResolution,
        to: State::Killed,
        trigger: "Operator killed the session rather than resolving the conflict",
    },
    Transition {
        from: State::Running,
        to: State::Detached,
        trigger: "Daemon shutdown (grace period expired) or crash",
    },
    Transition {
        from: State::WaitingPermission,
        to: State::Detached,
        trigger: "Daemon shutdown or crash",
    },
    Transition {
        from: State::WaitingUserInput,
        to: State::Detached,
        trigger: "Daemon shutdown or crash",
    },
    Transition {
        from: State::Detached,
        to: State::Running,
        trigger: "resolute resume <id>",
    },
    Transition {
        from: State::Detached,
        to: State::Killed,
        trigger: "resolute kill <id>, abandoning a detached session without resuming it",
    },
    Transition {
        from: State::Running,
        to: State::Completed,
        trigger: "Operator closes the session",
    },
    Transition {
        from: State::Running,
        to: State::Killed,
        trigger: "resolute kill <id> or kill switch",
    },
    Transition {
        from: State::Running,
        to: State::Failed,
        trigger: "Unrecoverable error or model chain exhausted",
    },
    Transition {
        from: State::WaitingUserInput,
        to: State::Failed,
        trigger: "An unattended wake ended while waiting for an answer that did not come",
    },
    Transition {
        from: State::WaitingPlanApproval,
        to: State::Failed,
        trigger: "An unattended wake ended with a plan left unapproved",
    },
    Transition {
        from: State::WaitingModeResolution,
        to: State::Failed,
        trigger: "An unattended wake ended with a mode conflict unresolved",
    },
    Transition {
        from: State::WaitingPermission,
        to: State::Killed,
        trigger: "Kill switch while waiting",
    },
    Transition {
        from: State::WaitingUserInput,
        to: State::Killed,
        trigger: "Kill switch while waiting",
    },
    Transition {
        from: State::Queued,
        to: State::Killed,
        trigger: "Operator kills a queued session",
    },
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransitionError {
    FromTerminal { from: State, to: State },
    NotPermitted { from: State, to: State },
}

impl fmt::Display for TransitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TransitionError::FromTerminal { from, to } => write!(
                f,
                "{from} is a terminal state and has no outbound transitions, so it \
                 cannot move to {to}. A session in a terminal state cannot be resumed."
            ),
            TransitionError::NotPermitted { from, to } => {
                let onward = successors(*from);
                let names: Vec<String> = onward.iter().map(State::to_string).collect();
                write!(
                    f,
                    "{from} -> {to} is not a transition. From {from} a session can move \
                     to: {}.",
                    if names.is_empty() {
                        "nothing".to_string()
                    } else {
                        names.join(", ")
                    }
                )
            }
        }
    }
}

impl std::error::Error for TransitionError {}

pub fn transition(from: State, to: State) -> Result<&'static Transition, TransitionError> {
    if from.is_terminal() {
        return Err(TransitionError::FromTerminal { from, to });
    }
    TRANSITIONS
        .iter()
        .find(|t| t.from == from && t.to == to)
        .ok_or(TransitionError::NotPermitted { from, to })
}

pub fn is_permitted(from: State, to: State) -> bool {
    transition(from, to).is_ok()
}

pub fn successors(from: State) -> Vec<State> {
    if from.is_terminal() {
        return Vec::new();
    }
    TRANSITIONS
        .iter()
        .filter(|t| t.from == from)
        .map(|t| t.to)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn every_state_is_listed_and_the_waiting_names_agree_with_their_modules() {
        assert_eq!(ALL_STATES.len(), 11);
        assert!(ALL_STATES.contains(&State::Queued));
        assert!(ALL_STATES.contains(&State::WaitingPlanApproval));
        assert!(ALL_STATES.contains(&State::WaitingModeResolution));
        assert_eq!(
            State::parse(crate::modes::sentinel::WAITING_PLAN_APPROVAL),
            Some(State::WaitingPlanApproval),
            "plan mode and the state machine must agree on the state's name"
        );
        assert_eq!(
            State::parse(crate::modes::composition::WAITING_MODE_RESOLUTION),
            Some(State::WaitingModeResolution),
            "conflict resolution and the state machine must agree on the name"
        );
    }

    #[test]
    fn state_names_round_trip_and_are_unique() {
        let names: BTreeSet<&str> = ALL_STATES.iter().map(|s| s.as_str()).collect();
        assert_eq!(names.len(), 11);
        for state in ALL_STATES {
            assert_eq!(State::parse(state.as_str()), Some(state));
        }
        assert_eq!(State::parse("invented"), None);
    }

    #[test]
    fn the_three_terminal_states_are_the_declared_three() {
        let terminal: Vec<State> = ALL_STATES.into_iter().filter(|s| s.is_terminal()).collect();
        assert_eq!(
            terminal,
            vec![State::Completed, State::Killed, State::Failed]
        );
    }

    #[test]
    fn terminal_states_have_no_outbound_transitions() {
        for state in [State::Completed, State::Killed, State::Failed] {
            assert!(successors(state).is_empty(), "{state} should be terminal");
            for target in ALL_STATES {
                assert!(matches!(
                    transition(state, target),
                    Err(TransitionError::FromTerminal { .. })
                ));
            }
        }
    }

    #[test]
    fn the_table_carries_a_row_for_every_move_the_waiting_states_need() {
        assert_eq!(TRANSITIONS.len(), 32);
        for (from, to) in [
            (State::Running, State::WaitingPlanApproval),
            (State::WaitingPlanApproval, State::Running),
            (State::WaitingPlanApproval, State::Detached),
            (State::WaitingPlanApproval, State::Killed),
            (State::WaitingPlanApproval, State::Failed),
            (State::Running, State::WaitingModeResolution),
            (State::WaitingModeResolution, State::Running),
            (State::WaitingModeResolution, State::Detached),
            (State::WaitingModeResolution, State::Killed),
            (State::WaitingModeResolution, State::Failed),
            (State::WaitingUserInput, State::Failed),
        ] {
            assert!(is_permitted(from, to), "{from} -> {to} is missing");
        }
    }

    #[test]
    fn no_transition_is_listed_twice() {
        let pairs: BTreeSet<(&str, &str)> = TRANSITIONS
            .iter()
            .map(|t| (t.from.as_str(), t.to.as_str()))
            .collect();
        assert_eq!(pairs.len(), TRANSITIONS.len());
    }

    #[test]
    fn no_transition_starts_from_a_terminal_state() {
        for t in TRANSITIONS {
            assert!(!t.from.is_terminal(), "{} -> {}", t.from, t.to);
        }
    }

    #[test]
    fn every_state_except_created_is_reachable() {
        let mut reachable: BTreeSet<State> = TRANSITIONS.iter().map(|t| t.to).collect();
        reachable.insert(State::Created);
        assert_eq!(reachable.len(), 11, "unreachable: {reachable:?}");
    }

    #[test]
    fn a_new_session_can_run_or_queue() {
        let mut from_created = successors(State::Created);
        from_created.sort_by_key(|s| s.as_str());
        assert_eq!(from_created, vec![State::Detached, State::Queued, State::Running]);
    }

    #[test]
    fn a_queued_session_can_start_be_killed_or_be_settled_after_a_stop_and_nothing_else() {
        let mut from_queued = successors(State::Queued);
        from_queued.sort_by_key(|s| s.as_str());
        assert_eq!(from_queued, vec![State::Detached, State::Killed, State::Running]);
    }

    #[test]
    fn a_queued_session_is_not_one_the_operator_detaches() {
        assert!(!State::Queued.is_detachable());
    }

    #[test]
    fn every_detachable_state_actually_has_a_detach_transition() {
        for state in ALL_STATES {
            let settled_after_a_stop = matches!(state, State::Queued | State::Created);
            assert_eq!(
                state.is_detachable() || settled_after_a_stop,
                is_permitted(state, State::Detached),
                "{state} disagrees with its own detach transition"
            );
        }
    }

    #[test]
    fn a_detached_session_is_resumed_or_abandoned() {
        assert_eq!(
            successors(State::Detached),
            vec![State::Running, State::Killed]
        );
    }

    #[test]
    fn waiting_permission_can_grant_deny_detach_or_be_killed() {
        let mut from = successors(State::WaitingPermission);
        from.sort_by_key(|s| s.as_str());
        assert_eq!(
            from,
            vec![
                State::Detached,
                State::Failed,
                State::Killed,
                State::Running
            ]
        );
    }

    #[test]
    fn a_denied_permission_fails_rather_than_completing() {
        assert!(is_permitted(State::WaitingPermission, State::Failed));
        assert!(!is_permitted(State::WaitingPermission, State::Completed));
    }

    #[test]
    fn only_a_running_session_can_complete() {
        for state in ALL_STATES {
            assert_eq!(
                is_permitted(state, State::Completed),
                state == State::Running,
                "{state} -> completed"
            );
        }
    }

    #[test]
    fn a_session_cannot_skip_straight_from_created_to_a_terminal_state() {
        for terminal in [State::Completed, State::Killed, State::Failed] {
            assert!(!is_permitted(State::Created, terminal));
        }
    }

    #[test]
    fn a_state_never_transitions_to_itself() {
        for state in ALL_STATES {
            assert!(!is_permitted(state, state), "{state} -> {state}");
        }
    }

    #[test]
    fn a_refused_transition_says_why() {
        let err = transition(State::Completed, State::Running).unwrap_err();
        assert!(err.to_string().contains("terminal"));
        assert!(err.to_string().contains("cannot be resumed"));

        let err = transition(State::Created, State::Completed).unwrap_err();
        let text = err.to_string();
        assert!(text.contains("not a transition"), "{text}");
        for onward in successors(State::Created) {
            assert!(
                text.contains(&onward.to_string()),
                "the message must name {onward}, which is where a created session CAN go: {text}"
            );
        }
        assert!(
            !successors(State::Created).contains(&State::Completed),
            "the fixture must use a move that really is refused"
        );
        assert!(
            !text.contains("completed,") && !text.contains(", completed"),
            "the refused destination must not appear in the list of where to go: {text}"
        );
    }

    #[test]
    fn every_permitted_transition_carries_its_trigger() {
        for t in TRANSITIONS {
            assert!(!t.trigger.is_empty(), "{} -> {}", t.from, t.to);
            assert_eq!(transition(t.from, t.to).unwrap().trigger, t.trigger);
        }
    }

    #[test]
    fn final_state_is_set_only_on_terminal_states() {
        assert_eq!(State::Completed.final_state(), Some("completed"));
        assert_eq!(State::Killed.final_state(), Some("killed"));
        assert_eq!(State::Failed.final_state(), Some("failed"));
        assert_eq!(State::Running.final_state(), None);
        assert_eq!(State::Detached.final_state(), None);
    }

    #[test]
    fn every_reason_the_event_schema_names_round_trips() {
        for raw in [
            "operator_initiated",
            "crash_recovery",
            "grace_period_expired",
            "task_complete",
            "operator_kill",
            "error",
            "resource_limit",
            "waiting_for_permission",
            "waiting_for_user",
            "permission_granted",
            "user_responded",
        ] {
            assert_eq!(Reason::parse(raw).map(Reason::as_str), Some(raw));
        }
        assert_eq!(Reason::parse("invented"), None);
    }

    #[test]
    fn waiting_states_are_exactly_the_two_that_park_on_the_operator() {
        let waiting: Vec<State> = ALL_STATES.into_iter().filter(|s| s.is_waiting()).collect();
        assert_eq!(
            waiting,
            vec![
                State::WaitingPermission,
                State::WaitingUserInput,
                State::WaitingPlanApproval,
                State::WaitingModeResolution
            ]
        );
    }
}

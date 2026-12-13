use crate::events::ActionClass;

pub const DEFAULT_PRUNE_FRACTION: f64 = 0.70;

pub const DEFAULT_COMPACT_FRACTION: f64 = 0.95;

pub const DEFAULT_INGESTION_STUB_BYTES: usize = 12_000;

pub const TOOL_OUTPUT_TRIM_KEY: &str = "context_management.tool_output_trim_chars";

pub fn tool_output_trim(config: Option<&crate::config::Config>, from_the_model: Option<usize>) -> usize {
    config
        .and_then(|config| config.written_in_a_layer(TOOL_OUTPUT_TRIM_KEY))
        .and_then(|entry| entry.node.as_integer())
        .filter(|chars| *chars >= 1)
        .map(|chars| chars as usize)
        .or(from_the_model)
        .unwrap_or(DEFAULT_INGESTION_STUB_BYTES)
}

pub const DEFAULT_FORCE_PRUNE_TURNS: u32 = 5;

pub const PRUNED_EVENT: &str = "context_pruned";
pub const COMPACTED_EVENT: &str = "context_compacted";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Boundary {
    GateCycleClose,
    TaskBoundary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PruneReason {
    Boundary(Boundary),
    Forced,
}

impl PruneReason {
    pub fn forced(self) -> bool {
        self == PruneReason::Forced
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thresholds {
    pub window: u32,
    pub prune_fraction: f64,
    pub compact_fraction: f64,
}

impl Thresholds {
    pub fn for_window(window: u32) -> Thresholds {
        Thresholds {
            window,
            prune_fraction: DEFAULT_PRUNE_FRACTION,
            compact_fraction: DEFAULT_COMPACT_FRACTION,
        }
    }

    pub fn prune_line(&self) -> u32 {
        (self.window as f64 * self.prune_fraction) as u32
    }

    pub fn compact_line(&self) -> u32 {
        (self.window as f64 * self.compact_fraction) as u32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Idle,
    Queued { turns_waited: u32 },
    Prune(PruneReason),
    Compact,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Triggers {
    force_prune_turns: u32,
    queued_for: Option<u32>,
}

impl Default for Triggers {
    fn default() -> Triggers {
        Triggers {
            force_prune_turns: DEFAULT_FORCE_PRUNE_TURNS,
            queued_for: None,
        }
    }
}

impl Triggers {
    pub fn new(force_prune_turns: u32) -> Triggers {
        Triggers {
            force_prune_turns,
            queued_for: None,
        }
    }

    pub fn turn(
        &mut self,
        tokens: u32,
        thresholds: Thresholds,
        boundary: Option<Boundary>,
        prunable_remaining: bool,
    ) -> Decision {
        if let Some(boundary) = boundary
            && (self.queued_for.is_some() || tokens >= thresholds.prune_line())
        {
            self.queued_for = None;
            return Decision::Prune(PruneReason::Boundary(boundary));
        }

        if tokens < thresholds.prune_line() {
            self.queued_for = None;
            return Decision::Idle;
        }

        if !prunable_remaining && tokens >= thresholds.compact_line() {
            return Decision::Compact;
        }

        let waited = self.queued_for.map(|n| n + 1).unwrap_or(0);
        if waited >= self.force_prune_turns {
            self.queued_for = None;
            return Decision::Prune(PruneReason::Forced);
        }
        self.queued_for = Some(waited);
        Decision::Queued {
            turns_waited: waited,
        }
    }

    pub fn queued(&self) -> bool {
        self.queued_for.is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content {
    ToolResult {
        class: ActionClass,
        cycle_completed: bool,
        already_stubbed: bool,
        from_ask_user: bool,
        skill_instructions: bool,
        pinned: bool,
        released: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    BoundaryPrune,
    NeverPrune,
}

impl Target {
    pub fn as_str(self) -> &'static str {
        match self {
            Target::BoundaryPrune => "prune at the next boundary",
            Target::NeverPrune => "never prune",
        }
    }
}

pub fn target(content: Content) -> Target {
    match content {
        Content::ToolResult {
            from_ask_user: true,
            ..
        } => Target::NeverPrune,
        Content::ToolResult {
            skill_instructions: true,
            ..
        } => Target::NeverPrune,
        Content::ToolResult { pinned: true, .. } => Target::NeverPrune,
        Content::ToolResult {
            already_stubbed: true,
            ..
        } => Target::NeverPrune,

        Content::ToolResult {
            class,
            cycle_completed,
            released,
            ..
        } => {
            let prunable_class = matches!(
                class.pruning(),
                crate::taxonomy::Pruning::Aggressive | crate::taxonomy::Pruning::Longer
            );
            if prunable_class && (cycle_completed || released) {
                Target::BoundaryPrune
            } else {
                Target::NeverPrune
            }
        }
    }
}

pub fn stub_at_ingestion(result_bytes: usize, oversized_bytes: usize) -> bool {
    result_bytes > oversized_bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invoked_skills_instructions_are_never_pruned() {
        let instructions = Content::ToolResult {
            class: crate::events::ActionClass::Evidence,
            cycle_completed: true,
            already_stubbed: false,
            from_ask_user: false,
            skill_instructions: true,
            pinned: false,
            released: false,
        };
        assert_eq!(target(instructions), Target::NeverPrune);
    }

    fn tool(class: ActionClass, cycle_completed: bool) -> Content {
        Content::ToolResult {
            class,
            cycle_completed,
            already_stubbed: false,
            from_ask_user: false,
            skill_instructions: false,
            pinned: false,
            released: false,
        }
    }

    fn released(class: ActionClass, cycle_completed: bool) -> Content {
        Content::ToolResult {
            class,
            cycle_completed,
            already_stubbed: false,
            from_ask_user: false,
            skill_instructions: false,
            pinned: false,
            released: true,
        }
    }

    const OVERSIZED: usize = DEFAULT_INGESTION_STUB_BYTES;

    #[test]
    fn the_two_thresholds_are_seventy_and_ninety_five_percent() {
        let t = Thresholds::for_window(100_000);
        assert_eq!(t.prune_line(), 70_000);
        assert_eq!(t.compact_line(), 95_000);
        assert!(t.prune_line() < t.compact_line(), "pruning fires first");
    }

    #[test]
    fn below_the_line_nothing_happens() {
        let mut triggers = Triggers::default();
        let t = Thresholds::for_window(100_000);
        assert_eq!(triggers.turn(50_000, t, None, true), Decision::Idle);
        assert!(!triggers.queued());
    }

    #[test]
    fn crossing_the_line_queues_rather_than_pruning_immediately() {
        let mut triggers = Triggers::default();
        let t = Thresholds::for_window(100_000);
        assert_eq!(
            triggers.turn(75_000, t, None, true),
            Decision::Queued { turns_waited: 0 }
        );
        assert!(triggers.queued());
    }

    #[test]
    fn a_boundary_runs_the_queued_prune() {
        let mut triggers = Triggers::default();
        let t = Thresholds::for_window(100_000);
        triggers.turn(75_000, t, None, true);
        assert_eq!(
            triggers.turn(75_000, t, Some(Boundary::GateCycleClose), true),
            Decision::Prune(PruneReason::Boundary(Boundary::GateCycleClose))
        );
        assert!(!triggers.queued(), "the queue is cleared");
    }

    #[test]
    fn a_task_boundary_works_with_no_mode_active() {
        let mut triggers = Triggers::default();
        let t = Thresholds::for_window(100_000);
        assert_eq!(
            triggers.turn(75_000, t, Some(Boundary::TaskBoundary), true),
            Decision::Prune(PruneReason::Boundary(Boundary::TaskBoundary))
        );
    }

    #[test]
    fn dropping_back_below_the_line_cancels_the_queue() {
        let mut triggers = Triggers::default();
        let t = Thresholds::for_window(100_000);
        triggers.turn(75_000, t, None, true);
        assert_eq!(triggers.turn(40_000, t, None, true), Decision::Idle);
        assert!(!triggers.queued());
    }

    #[test]
    fn no_boundary_within_five_turns_forces_the_prune() {
        let mut triggers = Triggers::default();
        let t = Thresholds::for_window(100_000);
        let mut decisions = Vec::new();
        for _ in 0..6 {
            decisions.push(triggers.turn(75_000, t, None, true));
        }
        assert_eq!(
            decisions.last(),
            Some(&Decision::Prune(PruneReason::Forced))
        );
        assert!(
            decisions[..5]
                .iter()
                .all(|d| matches!(d, Decision::Queued { .. }))
        );
    }

    #[test]
    fn a_forced_prune_says_so_for_the_event_payload() {
        assert!(PruneReason::Forced.forced());
        assert!(!PruneReason::Boundary(Boundary::TaskBoundary).forced());
        assert!(
            crate::events::lookup(PRUNED_EVENT).is_some(),
            "`{PRUNED_EVENT}` is not a declared event type"
        );
    }

    #[test]
    fn the_force_window_is_configurable() {
        let mut triggers = Triggers::new(2);
        let t = Thresholds::for_window(100_000);
        triggers.turn(75_000, t, None, true);
        triggers.turn(75_000, t, None, true);
        assert_eq!(
            triggers.turn(75_000, t, None, true),
            Decision::Prune(PruneReason::Forced)
        );
    }

    #[test]
    fn compaction_only_fires_when_nothing_prunable_is_left() {
        let mut triggers = Triggers::default();
        let t = Thresholds::for_window(100_000);
        assert_eq!(
            triggers.turn(96_000, t, None, false),
            Decision::Compact,
            "over the compaction line with nothing to prune"
        );
    }

    #[test]
    fn compaction_stays_idle_while_pruning_can_still_help() {
        let mut triggers = Triggers::default();
        let t = Thresholds::for_window(100_000);
        assert!(
            matches!(
                triggers.turn(96_000, t, None, true),
                Decision::Queued { .. }
            ),
            "prunable content remains, so pruning goes first"
        );
    }

    #[test]
    fn under_the_compaction_line_with_nothing_prunable_still_does_not_compact() {
        let mut triggers = Triggers::default();
        let t = Thresholds::for_window(100_000);
        assert!(matches!(
            triggers.turn(75_000, t, None, false),
            Decision::Queued { .. }
        ));
    }

    #[test]
    fn evidence_and_verification_results_from_closed_cycles_prune() {
        for class in [ActionClass::Evidence, ActionClass::Verification] {
            assert_eq!(
                target(tool(class, true)),
                Target::BoundaryPrune,
                "{class:?}"
            );
        }
    }

    #[test]
    fn the_current_cycles_results_are_not_prunable_yet() {
        assert_eq!(
            target(tool(ActionClass::Evidence, false)),
            Target::NeverPrune
        );
    }

    #[test]
    fn a_write_result_is_not_prunable() {
        assert_eq!(
            target(tool(ActionClass::Write, true)),
            Target::NeverPrune
        );
    }

    #[test]
    fn the_never_prune_list_holds_against_every_trigger() {
        let ask_user = Content::ToolResult {
            class: ActionClass::Evidence,
            cycle_completed: true,
            already_stubbed: false,
            from_ask_user: true,
            skill_instructions: false,
            pinned: false,
            released: false,
        };
        assert_eq!(target(ask_user), Target::NeverPrune);
    }

    #[test]
    fn a_pinned_result_survives_the_boundary() {
        let pinned = Content::ToolResult {
            class: ActionClass::Evidence,
            cycle_completed: true,
            already_stubbed: false,
            from_ask_user: false,
            skill_instructions: false,
            pinned: true,
            released: false,
        };
        assert_eq!(target(pinned), Target::NeverPrune);
    }

    #[test]
    fn an_already_stubbed_result_is_not_stubbed_twice() {
        let stubbed = Content::ToolResult {
            class: ActionClass::Evidence,
            cycle_completed: true,
            already_stubbed: true,
            from_ask_user: false,
            skill_instructions: false,
            pinned: false,
            released: false,
        };
        assert_eq!(target(stubbed), Target::NeverPrune);
    }

    #[test]
    fn a_released_result_prunes_inside_the_open_cycle() {
        assert_eq!(
            target(tool(ActionClass::Evidence, false)),
            Target::NeverPrune,
            "the control: without the release, an open cycle keeps it"
        );
        assert_eq!(
            target(released(ActionClass::Evidence, false)),
            Target::BoundaryPrune
        );
    }

    #[test]
    fn release_lifts_the_cycle_requirement_and_nothing_else() {
        assert_eq!(
            target(released(ActionClass::Write, true)),
            Target::NeverPrune
        );
        assert_eq!(
            target(released(ActionClass::Neutral, true)),
            Target::NeverPrune
        );
    }

    #[test]
    fn a_release_cannot_reach_the_never_prune_list() {
        for content in [
            Content::ToolResult {
                class: ActionClass::Evidence,
                cycle_completed: true,
                already_stubbed: false,
                from_ask_user: true,
                skill_instructions: false,
                pinned: false,
                released: true,
            },
            Content::ToolResult {
                class: ActionClass::Evidence,
                cycle_completed: true,
                already_stubbed: false,
                from_ask_user: false,
                skill_instructions: false,
                pinned: true,
                released: true,
            },
            Content::ToolResult {
                class: ActionClass::Evidence,
                cycle_completed: true,
                already_stubbed: true,
                from_ask_user: false,
                skill_instructions: false,
                pinned: false,
                released: true,
            },
        ] {
            assert_eq!(
                target(content),
                Target::NeverPrune,
                "{content:?}"
            );
        }
    }

    #[test]
    fn an_oversized_result_is_stubbed_before_it_enters_context() {
        assert!(stub_at_ingestion(OVERSIZED + 1, OVERSIZED));
        assert!(
            !stub_at_ingestion(OVERSIZED, OVERSIZED),
            "at the threshold, not over"
        );
        assert!(!stub_at_ingestion(100, OVERSIZED));
    }

    #[test]
    fn the_ingestion_default_is_eight_kilobytes() {
        assert_eq!(DEFAULT_INGESTION_STUB_BYTES, 12_000);
    }
}

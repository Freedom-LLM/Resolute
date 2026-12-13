use super::lifecycle::{Admission, WakeSource, admit};
use super::scheduler::WakePriority;

pub const DEFAULT_WAKE_RATE: u32 = 30;

pub const RATE_WINDOW_MS: u64 = 60_000;

pub fn pace_interval_ms(rate: u32) -> u64 {
    if rate == 0 {
        return RATE_WINDOW_MS;
    }
    RATE_WINDOW_MS / u64::from(rate)
}

pub const MAX_WAKE_DEPTH: u32 = 4;

pub const MAX_COALESCED: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Load {
    pub active_sessions: u32,
    pub max_concurrent: u32,
    pub recent_wakes: u32,
    pub rate: u32,
    pub over_budget: bool,
    pub depth: u32,
}

impl Default for Load {
    fn default() -> Load {
        Load {
            active_sessions: 0,
            max_concurrent: super::lifecycle::DEFAULT_MAX_CONCURRENT_SESSIONS,
            recent_wakes: 0,
            rate: DEFAULT_WAKE_RATE,
            over_budget: false,
            depth: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Admit,
    Pace { wait_ms: u64, flag: String },
    Queue { why: String },
    Refuse { why: String },
}

impl Decision {
    pub fn line(&self, agent: &str, cause: &str) -> String {
        match self {
            Decision::Admit => format!("admission: `{agent}` {cause} admitted"),
            Decision::Pace { wait_ms, flag } => {
                format!("admission: `{agent}` {cause} paced by {wait_ms}ms - {flag}")
            }
            Decision::Queue { why } => format!("admission: `{agent}` {cause} queued - {why}"),
            Decision::Refuse { why } => format!("admission: `{agent}` {cause} refused - {why}"),
        }
    }

    pub fn operator_flag(&self) -> Option<&str> {
        match self {
            Decision::Pace { flag, .. } => Some(flag.as_str()),
            _ => None,
        }
    }
}

pub fn outranks_throttling(priority: WakePriority) -> bool {
    matches!(priority, WakePriority::UrgentAgentMessage)
}

pub fn depth_refusal(depth: u32) -> Option<String> {
    (depth >= MAX_WAKE_DEPTH).then(|| format!(
        "this wake is {depth} deep and the limit is {MAX_WAKE_DEPTH}. A chain of wakes past \
         that depth is a runaway rather than work, and the limit is a blast-radius bound \
         with no override"
    ))
}

pub fn decide(source: WakeSource, priority: WakePriority, load: Load) -> Decision {
    if let Some(why) = depth_refusal(load.depth) {
        return Decision::Refuse { why };
    }
    match admit(source, load.active_sessions, load.max_concurrent) {
        Admission::CreateSession => {}
        Admission::Queue => {
            return Decision::Queue {
                why: format!(
                    "at its concurrent session limit ({} of {})",
                    load.active_sessions, load.max_concurrent
                ),
            };
        }
        Admission::SkipWithWarning => {
            return Decision::Refuse {
                why: format!(
                    "a cron fire arrived while the agent was at capacity ({} of {}); a scheduled \
                     task that fires late is a different task",
                    load.active_sessions, load.max_concurrent
                ),
            };
        }
    }

    if load.over_budget {
        return Decision::Refuse {
            why: "the agent is over the cost limit its manifest declares. The operator may raise the limit or \
                  override it for this period; a wake cannot spend past what the operator capped. The manual explains a held worker under \"When a session or worker cannot start\"."
                .to_string(),
        };
    }

    if outranks_throttling(priority) {
        return Decision::Admit;
    }
    if load.recent_wakes >= load.rate {
        return Decision::Pace {
            wait_ms: pace_interval_ms(load.rate),
            flag: format!(
                "{} wakes in the last minute, at the threshold of {}. The work continues at that \
                 rate and nothing is lost; raise `[governance] wake_rate` if this agent is \
                 supposed to be this busy",
                load.recent_wakes, load.rate
            ),
        };
    }
    Decision::Admit
}

#[cfg(test)]
mod tests {
    use super::*;

    fn busy(recent: u32) -> Load {
        Load {
            recent_wakes: recent,
            ..Load::default()
        }
    }

    #[test]
    fn an_ordinary_wake_under_every_threshold_is_admitted() {
        assert_eq!(
            decide(
                WakeSource::EventDriven,
                WakePriority::HookOrTrigger,
                busy(0)
            ),
            Decision::Admit
        );
    }

    #[test]
    fn a_wake_over_the_rate_is_paced_and_never_dropped() {
        let decision = decide(
            WakeSource::EventDriven,
            WakePriority::HookOrTrigger,
            busy(DEFAULT_WAKE_RATE),
        );
        let Decision::Pace { wait_ms, flag } = decision else {
            panic!("a wake over the threshold was not paced: {decision:?}");
        };
        assert_eq!(wait_ms, pace_interval_ms(DEFAULT_WAKE_RATE));
        assert!(flag.contains("threshold"), "{flag}");
        assert!(flag.contains("wake_rate"), "{flag}");
    }

    #[test]
    fn pacing_runs_at_the_threshold_rather_than_at_some_slower_rate() {
        assert_eq!(pace_interval_ms(60), 1_000);
        assert_eq!(pace_interval_ms(30), 2_000);
        assert_eq!(pace_interval_ms(0), RATE_WINDOW_MS);
    }

    #[test]
    fn a_platform_message_over_the_wake_rate_is_paced_like_everything_else() {
        assert!(matches!(
            decide(
                WakeSource::PlatformConversation,
                WakePriority::PlatformMessage,
                busy(DEFAULT_WAKE_RATE * 10),
            ),
            Decision::Pace { .. }
        ));
    }

    #[test]
    fn an_urgent_message_is_never_paced() {
        assert_eq!(
            decide(
                WakeSource::EventDriven,
                WakePriority::UrgentAgentMessage,
                busy(DEFAULT_WAKE_RATE * 10),
            ),
            Decision::Admit
        );
    }

    #[test]
    fn a_cron_fire_over_the_rate_is_paced_like_everything_else() {
        assert!(matches!(
            decide(
                WakeSource::EventDriven,
                WakePriority::Cron,
                busy(DEFAULT_WAKE_RATE)
            ),
            Decision::Pace { .. }
        ));
    }

    #[test]
    fn a_wake_too_deep_to_run_is_refused_even_when_the_agent_is_full() {
        let full_and_deep = Load {
            depth: MAX_WAKE_DEPTH,
            active_sessions: 2,
            max_concurrent: 2,
            ..Load::default()
        };
        let decision = decide(WakeSource::EventDriven, WakePriority::UrgentAgentMessage, full_and_deep);
        assert!(
            matches!(decision, Decision::Refuse { ref why } if why.contains("runaway")),
            "a wake too deep ever to run was queued because the agent was full, to be refused every time it is taken back out: {decision:?}"
        );
    }

    #[test]
    fn depth_is_refused_and_not_paced_even_for_a_class_that_outranks_throttling() {
        let load = Load {
            depth: MAX_WAKE_DEPTH,
            ..Load::default()
        };
        let decision = decide(
            WakeSource::EventDriven,
            WakePriority::UrgentAgentMessage,
            load,
        );
        let Decision::Refuse { why } = decision else {
            panic!("a wake past the depth cap was not refused: {decision:?}");
        };
        assert!(why.contains("runaway"), "{why}");
        assert!(why.contains("no override"), "{why}");
        assert_eq!(
            decide(
                WakeSource::EventDriven,
                WakePriority::UrgentAgentMessage,
                Load {
                    depth: MAX_WAKE_DEPTH - 1,
                    ..Load::default()
                },
            ),
            Decision::Admit
        );
    }

    #[test]
    fn the_budget_stops_even_a_class_that_outranks_throttling() {
        let load = Load {
            over_budget: true,
            ..Load::default()
        };
        let decision = decide(
            WakeSource::PlatformConversation,
            WakePriority::PlatformMessage,
            load,
        );
        let Decision::Refuse { why } = decision else {
            panic!("an over-budget wake was admitted: {decision:?}");
        };
        assert!(why.contains("cost limit"), "{why}");
    }

    #[test]
    fn concurrency_is_decided_first_and_by_the_concurrency_rule() {
        let at_capacity = Load {
            active_sessions: 3,
            max_concurrent: 3,
            ..Load::default()
        };
        assert!(matches!(
            decide(
                WakeSource::EventDriven,
                WakePriority::NormalAgentMessage,
                at_capacity
            ),
            Decision::Queue { .. }
        ));
        assert_eq!(
            decide(
                WakeSource::PlatformConversation,
                WakePriority::PlatformMessage,
                at_capacity
            ),
            Decision::Admit
        );
        let decision = decide(WakeSource::Cron, WakePriority::Cron, at_capacity);
        let Decision::Refuse { why } = decision else {
            panic!("{decision:?}")
        };
        assert!(why.contains("different task"), "{why}");
    }

    #[test]
    fn every_decision_writes_a_line_that_names_the_agent_and_the_cause() {
        for decision in [
            Decision::Admit,
            Decision::Pace {
                wait_ms: 2000,
                flag: "at the threshold".into(),
            },
            Decision::Queue {
                why: "at capacity".into(),
            },
            Decision::Refuse {
                why: "too deep".into(),
            },
        ] {
            let line = decision.line("scout", "agent_message");
            assert!(line.contains("scout"), "{line}");
            assert!(line.contains("agent_message"), "{line}");
            assert!(line.starts_with("admission:"), "{line}");
        }
    }

    #[test]
    fn only_a_pace_carries_a_flag_for_the_operator() {
        assert!(Decision::Admit.operator_flag().is_none());
        assert!(
            Decision::Pace {
                wait_ms: 1,
                flag: "f".into()
            }
            .operator_flag()
            .is_some()
        );
        assert!(
            Decision::Refuse { why: "w".into() }
                .operator_flag()
                .is_none()
        );
    }
}

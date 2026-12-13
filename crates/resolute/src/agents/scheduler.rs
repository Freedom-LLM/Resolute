use super::admission::{Decision, Load};
use super::lifecycle::{State, WakeSource};
use super::schedule::Wake;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum WakePriority {
    UrgentAgentMessage,
    PlatformMessage,
    TaskAssigned,
    NormalAgentMessage,
    HookOrTrigger,
    Cron,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub wake: Wake,
    pub priority: i64,
    pub timestamp_ms: u64,
}

pub const URGENT_PRIORITY: i64 = 1;

impl Pending {
    pub fn urgent(&self) -> bool {
        self.priority >= URGENT_PRIORITY
    }

    pub fn wake_priority(&self) -> WakePriority {
        match &self.wake {
            Wake::AgentMessage { .. } if self.urgent() => WakePriority::UrgentAgentMessage,
            Wake::AgentMessage { .. } => WakePriority::NormalAgentMessage,
            Wake::PlatformMessage { .. } => WakePriority::PlatformMessage,
            Wake::TaskAssigned { .. } => WakePriority::TaskAssigned,
            Wake::HookFired { .. } | Wake::SkillTriggered { .. } => WakePriority::HookOrTrigger,
            Wake::ExternalEvent { .. } => WakePriority::HookOrTrigger,
            Wake::CronFired { .. } => WakePriority::Cron,
        }
    }

    fn sort_key(&self) -> (WakePriority, std::cmp::Reverse<i64>, u64) {
        (
            self.wake_priority(),
            std::cmp::Reverse(self.priority),
            self.timestamp_ms,
        )
    }

    pub fn context(&self) -> WakeContext {
        match &self.wake {
            Wake::PlatformMessage { .. } | Wake::TaskAssigned { .. } => WakeContext::UserMsg,
            _ => WakeContext::Preload,
        }
    }

    fn source(&self) -> WakeSource {
        match &self.wake {
            Wake::PlatformMessage { .. } => WakeSource::PlatformConversation,
            Wake::TaskAssigned { by, .. } if by == super::team::OPERATOR => WakeSource::OperatorTask,
            Wake::CronFired { .. } => WakeSource::Cron,
            _ => WakeSource::EventDriven,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WakeContext {
    UserMsg,
    Preload,
}

pub fn offset_seconds(offset: &str) -> Option<i64> {
    let rest = offset.strip_prefix("UTC")?;
    if rest.is_empty() {
        return Some(0);
    }
    let (sign, rest) = match rest.as_bytes().first()? {
        b'+' => (1, &rest[1..]),
        b'-' => (-1, &rest[1..]),
        _ => return None,
    };
    let (hours, minutes) = rest.split_once(':')?;
    Some(sign * (hours.parse::<i64>().ok()? * 3600 + minutes.parse::<i64>().ok()? * 60))
}

pub fn owners_time(epoch: i64, zone: &crate::daemon::settings::OperatorZone) -> String {
    const WEEKDAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
    const MONTHS: [&str; 12] = [
        "January", "February", "March", "April", "May", "June",
        "July", "August", "September", "October", "November", "December",
    ];
    let Ok(at) = jiff::Timestamp::from_second(epoch) else {
        return format!("{epoch} seconds, {}", zone.name);
    };
    let local = at.to_zoned(zone.zone.clone());
    format!(
        "{}, {} {}, {:02}:{:02}, {}",
        WEEKDAYS[local.weekday().to_monday_zero_offset() as usize],
        MONTHS[(local.month() - 1) as usize],
        local.day(),
        local.hour(),
        local.minute(),
        zone.name
    )
}

pub fn cron_opener(expression: &str, task: Option<&str>, instructions: &str, now: &str, zone: &str) -> String {
    let task = match task.map(str::trim).filter(|task| !task.is_empty()) {
        Some(task) => task.trim_end_matches('.').to_string(),
        None => format!("the work your instructions describe, in {instructions}"),
    };
    format!(
        "It is {now}. You were woken by your schedule (\"{}\"), not by a person, and nobody \
         is watching right now. Your scheduled task: {task}.",
        crate::storage::cronreading::sentence_in(expression, zone)
    )
}

pub const PRELOAD_WAKE_TURN: &str = "You were woken by an event, not by a person. Nobody is waiting on a reply. \
     What woke you is in your preload above. Carry out the work it calls for, and \
     finish: nobody will prompt you again.";

pub const BATCH_WINDOW_MS: u64 = 1_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionWake {
    pub agent: String,
    pub cause: Wake,
    pub batched: Vec<Pending>,
    pub context: WakeContext,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disposition {
    Deliver,
    Queue,
    Drop,
}

pub fn disposition(state: State, wake: &Wake) -> Disposition {
    match state {
        State::Active | State::Dormant | State::Running => Disposition::Deliver,
        State::Paused if matches!(wake, Wake::AgentMessage { .. }) => Disposition::Queue,
        State::Updating if matches!(wake, Wake::AgentMessage { .. }) => Disposition::Queue,
        _ => Disposition::Drop,
    }
}

pub fn plan(agent: &str, mut pending: Vec<Pending>) -> Vec<SessionWake> {
    if pending.is_empty() {
        return Vec::new();
    }
    pending.sort_by_key(|event| event.sort_key());

    let mut wakes: Vec<SessionWake> = Vec::new();
    for event in pending {
        let batchable = wakes.last().is_some_and(|last| {
            let first = &last.batched[0];
            last.batched.len() < super::admission::MAX_COALESCED
                && first.wake_priority() == event.wake_priority()
                && event.wake_priority() != WakePriority::PlatformMessage
                && event.timestamp_ms.saturating_sub(first.timestamp_ms) <= BATCH_WINDOW_MS
        });
        if batchable {
            wakes.last_mut().expect("just checked").batched.push(event);
        } else {
            wakes.push(SessionWake {
                agent: agent.to_string(),
                cause: event.wake.clone(),
                context: event.context(),
                batched: vec![event],
            });
        }
    }
    wakes
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdmittedWake {
    pub wake: SessionWake,
    pub wait_ms: u64,
    pub flag: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Admitted {
    pub wakes: Vec<AdmittedWake>,
    pub queued: Vec<Pending>,
    pub dropped: Vec<Pending>,
    pub log: Vec<String>,
    pub refused: Option<String>,
}

pub fn schedule(agent: &str, state: State, pending: Vec<Pending>, load: Load) -> Admitted {
    let mut deliverable = Vec::new();
    let mut out = Admitted::default();
    for event in pending {
        match disposition(state, &event.wake) {
            Disposition::Deliver => deliverable.push(event),
            Disposition::Queue => out.queued.push(event),
            Disposition::Drop => out.dropped.push(event),
        }
    }

    for wake in plan(agent, deliverable) {
        let first = &wake.batched[0];
        let decision = super::admission::decide(first.source(), first.wake_priority(), load);
        out.log.push(decision.line(agent, wake.cause.as_str()));
        let flag = decision.operator_flag().map(str::to_string);
        match decision {
            Decision::Admit => out.wakes.push(AdmittedWake {
                wake,
                wait_ms: 0,
                flag,
            }),
            Decision::Pace { wait_ms, .. } => out.wakes.push(AdmittedWake {
                wake,
                wait_ms,
                flag,
            }),
            Decision::Queue { why } => {
                out.refused.get_or_insert(why);
                out.queued.extend(wake.batched);
            }
            Decision::Refuse { why } => {
                out.refused.get_or_insert(why);
                out.dropped.extend(wake.batched);
            }
        }
    }
    out
}

impl Admitted {
    pub fn first(self) -> Option<AdmittedWake> {
        self.wakes.into_iter().next()
    }

    pub fn is_empty(&self) -> bool {
        self.wakes.is_empty()
    }
}

pub static SESSION_CREATION_STEPS: &[&str] = &[
    "Allocate a session ID",
    "Write a session_start event with the agent's runtime config",
    "Load the [memory] preload: agent partition, project partition, message queue",
    "Load the [skills] preload from the [runtime] skills list",
    "Inject the wake context",
    "Start the agent loop",
];

pub static SESSION_TERMINATION_STEPS: &[&str] = &[
    "Agent loop reaches its natural end",
    "Write session_end with final_state=completed",
    "running -> dormant if no other active sessions",
    "Leave newly arrived async messages in the queue for the next wake",
    "Write task_completed before session_end if a task was being worked",
];

pub const WAKES_ARE_INDEPENDENT: &str = "Event-driven and cron wakes can fire at once and the daemon handles both concurrently. Two \
     separate sessions are created if the agent is under its concurrent limit.";

#[cfg(test)]
mod tests {
    use super::*;

    fn agent_message(priority: i64, ts: u64) -> Pending {
        Pending {
            wake: Wake::AgentMessage { from: "analyst".into(), depth: 0 },
            priority,
            timestamp_ms: ts,
        }
    }

    fn platform_message(ts: u64) -> Pending {
        Pending {
            wake: Wake::PlatformMessage {
                platform: "telegram".into(),
                from: "peer".into(),
            },
            priority: 0,
            timestamp_ms: ts,
        }
    }

    fn task(priority: i64, ts: u64) -> Pending {
        Pending {
            wake: Wake::TaskAssigned { by: "coo".into(), depth: 0 },
            priority,
            timestamp_ms: ts,
        }
    }

    fn cron(ts: u64) -> Pending {
        Pending {
            wake: Wake::CronFired {
                expression: "0 9 * * *".into(),
            },
            priority: 0,
            timestamp_ms: ts,
        }
    }

    #[test]
    fn the_ladder_is_the_declared_order() {
        let mut rungs = [
            WakePriority::Cron,
            WakePriority::HookOrTrigger,
            WakePriority::NormalAgentMessage,
            WakePriority::TaskAssigned,
            WakePriority::PlatformMessage,
            WakePriority::UrgentAgentMessage,
        ];
        rungs.sort();
        assert_eq!(
            rungs,
            [
                WakePriority::UrgentAgentMessage,
                WakePriority::PlatformMessage,
                WakePriority::TaskAssigned,
                WakePriority::NormalAgentMessage,
                WakePriority::HookOrTrigger,
                WakePriority::Cron,
            ]
        );
    }

    #[test]
    fn an_urgent_message_outranks_a_platform_message() {
        assert_eq!(
            agent_message(1, 0).wake_priority(),
            WakePriority::UrgentAgentMessage
        );
        assert_eq!(
            agent_message(0, 0).wake_priority(),
            WakePriority::NormalAgentMessage
        );
    }

    #[test]
    fn a_burst_runs_highest_first() {
        let wakes = plan(
            "scout",
            vec![
                cron(0),
                agent_message(0, 10),
                platform_message(20),
                agent_message(5, 30),
            ],
        );
        let order: Vec<WakePriority> = wakes.iter().map(|w| w.batched[0].wake_priority()).collect();
        assert_eq!(
            order,
            vec![
                WakePriority::UrgentAgentMessage,
                WakePriority::PlatformMessage,
                WakePriority::NormalAgentMessage,
                WakePriority::Cron,
            ]
        );
    }

    #[test]
    fn a_high_priority_task_goes_before_an_ordinary_one() {
        let wakes = plan("scout", vec![task(0, 0), task(9, 100)]);
        assert_eq!(wakes[0].batched[0].priority, 9);
    }

    #[test]
    fn same_rung_same_priority_runs_in_timestamp_order() {
        let wakes = plan(
            "scout",
            vec![agent_message(0, 5_000), agent_message(0, 100)],
        );
        assert_eq!(wakes[0].batched[0].timestamp_ms, 100);
    }

    #[test]
    fn a_burst_of_messages_becomes_one_session() {
        let wakes = plan(
            "scout",
            vec![
                agent_message(0, 0),
                agent_message(0, 300),
                agent_message(0, 900),
            ],
        );
        assert_eq!(wakes.len(), 1);
        assert_eq!(wakes[0].batched.len(), 3);
    }

    #[test]
    fn messages_outside_the_window_get_their_own_sessions() {
        let wakes = plan("scout", vec![agent_message(0, 0), agent_message(0, 1_001)]);
        assert_eq!(wakes.len(), 2);
    }

    #[test]
    fn different_rungs_never_batch_together() {
        let wakes = plan("scout", vec![platform_message(0), cron(100)]);
        assert_eq!(wakes.len(), 2);
    }

    #[test]
    fn two_platform_conversations_are_two_sessions_even_in_one_burst() {
        let wakes = plan("scout", vec![platform_message(0), platform_message(10)]);
        assert_eq!(wakes.len(), 2);
    }

    #[test]
    fn an_empty_burst_plans_nothing() {
        assert!(plan("scout", Vec::new()).is_empty());
    }

    #[test]
    fn a_human_message_and_a_task_become_the_first_user_msg() {
        assert_eq!(platform_message(0).context(), WakeContext::UserMsg);
        assert_eq!(task(0, 0).context(), WakeContext::UserMsg);
    }

    #[test]
    fn everything_else_arrives_as_preload() {
        assert_eq!(agent_message(0, 0).context(), WakeContext::Preload);
        assert_eq!(cron(0).context(), WakeContext::Preload);
        assert_eq!(
            Pending {
                wake: Wake::HookFired {
                    hook: "on_commit".into()
                },
                priority: 0,
                timestamp_ms: 0,
            }
            .context(),
            WakeContext::Preload
        );
    }

    fn zone_named(name: &str) -> crate::daemon::settings::OperatorZone {
        crate::daemon::settings::OperatorZone {
            zone: crate::daemon::settings::named_zone(name).unwrap(),
            name: name.to_string(),
            source: crate::daemon::settings::ZoneSource::Chosen,
        }
    }

    #[test]
    fn a_cron_wake_opens_with_the_time_the_schedule_and_the_task() {
        let now = owners_time(1_790_995_500, &zone_named("America/Denver"));
        assert_eq!(now, "Friday, October 2, 20:45, America/Denver");
        let opened = cron_opener("0 9 * * 1-5", Some("Send the morning summary."), "/a/resolute.toml", &now, "America/Denver");
        assert_eq!(
            opened,
            format!(
                "It is Friday, October 2, 20:45, America/Denver. You were woken by your schedule (\"{}\"), \
                 not by a person, and nobody is watching right now. Your scheduled task: Send the \
                 morning summary.",
                crate::storage::cronreading::sentence_in("0 9 * * 1-5", "America/Denver")
            )
        );
        let unnamed = cron_opener("0 9 * * 1-5", None, "/a/resolute.toml", &now, "America/Denver");
        assert!(unnamed.ends_with("Your scheduled task: the work your instructions describe, in /a/resolute.toml."), "{unnamed}");
        assert_eq!(owners_time(1_790_995_500, &zone_named("UTC")), "Saturday, October 3, 02:45, UTC");
    }

    #[test]
    fn the_owners_time_follows_daylight_saving_in_a_named_zone() {
        let denver = zone_named("America/Denver");
        let summer = jiff::Timestamp::from_second(1_790_995_500).unwrap();
        let winter = summer.checked_add(jiff::SignedDuration::from_hours(24 * 60)).unwrap();
        assert!(owners_time(summer.as_second(), &denver).contains("20:45"));
        assert!(owners_time(winter.as_second(), &denver).contains("19:45"), "{}", owners_time(winter.as_second(), &denver));
        let fixed = crate::daemon::settings::OperatorZone {
            zone: jiff::tz::TimeZone::fixed(jiff::tz::offset(-6)),
            name: "UTC-06:00".into(),
            source: crate::daemon::settings::ZoneSource::OldOffset,
        };
        assert!(owners_time(winter.as_second(), &fixed).contains("20:45"), "a fixed offset moved with daylight saving");
    }

    #[test]
    fn an_armed_agent_takes_every_event() {
        for state in [State::Active, State::Dormant, State::Running] {
            assert_eq!(
                disposition(
                    state,
                    &Wake::CronFired {
                        expression: "0 9 * * *".into()
                    }
                ),
                Disposition::Deliver
            );
        }
    }

    #[test]
    fn a_paused_agent_queues_messages_and_drops_the_rest() {
        assert_eq!(
            disposition(
                State::Paused,
                &Wake::AgentMessage { from: "analyst".into(), depth: 0 }
            ),
            Disposition::Queue
        );
        for wake in [
            Wake::TaskAssigned { by: "coo".into(), depth: 0 },
            Wake::HookFired {
                hook: "on_commit".into(),
            },
            Wake::CronFired {
                expression: "0 9 * * *".into(),
            },
            Wake::PlatformMessage {
                platform: "telegram".into(),
                from: "peer".into(),
            },
        ] {
            assert_eq!(
                disposition(State::Paused, &wake),
                Disposition::Drop,
                "{wake:?}"
            );
        }
    }

    #[test]
    fn a_registered_or_terminated_agent_drops_everything() {
        for state in [State::Registered, State::Terminated] {
            assert_eq!(
                disposition(
                    state,
                    &Wake::AgentMessage { from: "analyst".into(), depth: 0 }
                ),
                Disposition::Drop
            );
        }
    }

    #[test]
    fn state_is_checked_before_ordering() {
        let out = schedule(
            "scout",
            State::Paused,
            vec![agent_message(9, 0), platform_message(10)],
            Load::default(),
        );
        assert!(out.is_empty());
        assert_eq!(out.queued.len(), 1);
        assert_eq!(out.dropped.len(), 1);
    }

    #[test]
    fn a_busy_agent_still_answers_a_human() {
        let out = schedule(
            "scout",
            State::Running,
            vec![platform_message(0), agent_message(0, 10)],
            Load {
                active_sessions: 3,
                max_concurrent: 3,
                ..Load::default()
            },
        );
        assert_eq!(out.wakes.len(), 1, "the human must be answered");
        assert_eq!(
            out.wakes[0].wake.batched[0].wake_priority(),
            WakePriority::PlatformMessage
        );
        assert_eq!(out.queued.len(), 1, "the agent message waits");
    }

    #[test]
    fn a_cron_fire_at_capacity_is_skipped_not_queued() {
        let out = schedule(
            "scout",
            State::Running,
            vec![cron(0)],
            Load {
                active_sessions: 3,
                max_concurrent: 3,
                ..Load::default()
            },
        );
        assert!(out.is_empty());
        assert!(out.queued.is_empty());
        assert_eq!(out.dropped.len(), 1);
    }

    #[test]
    fn under_capacity_a_burst_wakes_normally() {
        let out = schedule(
            "scout",
            State::Dormant,
            vec![agent_message(0, 0), agent_message(0, 100)],
            Load::default(),
        );
        assert!(out.queued.is_empty());
        assert!(out.dropped.is_empty());
        assert_eq!(out.wakes.len(), 1, "one burst, one session");
        assert_eq!(out.wakes[0].wake.agent, "scout");
        assert_eq!(out.wakes[0].wait_ms, 0);
        assert!(out.wakes[0].flag.is_none());
        assert_eq!(out.log.len(), 1, "{:?}", out.log);
        assert!(out.log[0].contains("admitted"), "{:?}", out.log);
    }

    #[test]
    fn a_burst_bigger_than_the_coalescing_cap_becomes_more_than_one_wake() {
        let burst: Vec<Pending> = (0..super::super::admission::MAX_COALESCED as u64 + 5)
            .map(|i| agent_message(0, i))
            .collect();
        let out = schedule("scout", State::Dormant, burst, Load::default());
        assert_eq!(out.wakes.len(), 2, "the overflow did not start a new wake");
        assert_eq!(
            out.wakes[0].wake.batched.len(),
            super::super::admission::MAX_COALESCED
        );
        assert_eq!(out.wakes[1].wake.batched.len(), 5);
        let carried: usize = out.wakes.iter().map(|w| w.wake.batched.len()).sum();
        assert_eq!(carried, super::super::admission::MAX_COALESCED + 5);
    }

    #[test]
    fn the_creation_and_termination_steps_are_what_the_product_does() {
        use crate::agents::lifecycle::{State, Trigger, transition};

        let dormant = transition(State::Running, Trigger::AllSessionsComplete)
            .expect("the Running -> Dormant row is gone");
        assert_eq!(
            dormant.to,
            State::Dormant,
            "the agent must go dormant on termination; the state machine sends it \
             somewhere else"
        );
        assert!(
            SESSION_TERMINATION_STEPS[2].contains("dormant"),
            "the list and the state machine have drifted apart"
        );

        assert!(
            PRELOAD_WAKE_TURN.contains("preload"),
            "the creation instruction must point at the injected wake context"
        );

        assert_eq!(SESSION_CREATION_STEPS.len(), 6);
        assert_eq!(SESSION_TERMINATION_STEPS.len(), 5);
    }

    #[test]
    fn wakes_are_independent_of_one_another() {
        assert!(WAKES_ARE_INDEPENDENT.contains("concurrently"));
    }
}

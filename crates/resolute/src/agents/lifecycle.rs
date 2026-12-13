#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Registered,
    Active,
    Dormant,
    Running,
    Paused,
    Terminated,
    Updating,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Registered => "registered",
            State::Active => "active",
            State::Dormant => "dormant",
            State::Running => "running",
            State::Paused => "paused",
            State::Terminated => "terminated",
            State::Updating => "updating",
        }
    }

    pub fn parse(raw: &str) -> Option<State> {
        Some(match raw {
            "registered" => State::Registered,
            "active" => State::Active,
            "dormant" => State::Dormant,
            "running" => State::Running,
            "paused" => State::Paused,
            "terminated" => State::Terminated,
            "updating" => State::Updating,
            _ => return None,
        })
    }

    pub fn armed(self) -> bool {
        matches!(self, State::Active | State::Dormant | State::Running)
    }

    pub fn platforms_connected(self) -> bool {
        self.armed()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Activate,
    Pause,
    Resume,
    Terminate,
    Update,
    ActivationComplete,
    ScheduleFires,
    AllSessionsComplete,
    UpdateSucceeded(State),
    UpdateFailed(State),
}

impl Trigger {
    pub fn as_str(self) -> &'static str {
        match self {
            Trigger::Activate => "activate",
            Trigger::Pause => "pause",
            Trigger::Resume => "resume",
            Trigger::Terminate => "terminate",
            Trigger::Update => "update",
            Trigger::ActivationComplete => "activation complete",
            Trigger::ScheduleFires => "schedule fires",
            Trigger::AllSessionsComplete => "all sessions complete",
            Trigger::UpdateSucceeded(_) => "update succeeded",
            Trigger::UpdateFailed(_) => "update failed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transition {
    pub to: State,
    pub side_effect: &'static str,
}

pub fn transition(from: State, trigger: Trigger) -> Option<Transition> {
    use State::*;
    use Trigger::*;

    let row = |to: State, side_effect: &'static str| Some(Transition { to, side_effect });
    match (from, trigger) {
        (Terminated, Terminate) => None,
        (_, Terminate) => row(
            Terminated,
            "Future wakes disabled; its open sessions are killed. Memory preserved",
        ),
        (Updating, Update) => None,
        (_, Update) => row(Updating, "Working turns drain, memory migration"),

        (Registered, Activate) => row(Active, "Load manifest, connect platforms, arm scheduler"),
        (Terminated, Activate) => row(Registered, "Re-activation from same installed manifest"),
        (Active, ActivationComplete) => row(Dormant, "Scheduler monitoring, no active sessions"),
        (Active | Dormant, ScheduleFires) => row(Running, "Session created, agent loop starts"),
        (Running, AllSessionsComplete) => row(Dormant, "Agent sleeps, memory persists"),
        (Running, Pause) => row(
            Paused,
            "Scheduler disarmed, platforms disconnected; sessions in flight run until they end",
        ),
        (Dormant | Active, Pause) => row(Paused, "Scheduler disarmed, platforms disconnected"),
        (Paused, Resume) => row(Active, "Reload, reconnect platforms, rearm scheduler"),
        (Updating, UpdateSucceeded(Updating)) => None,
        (Updating, UpdateSucceeded(saved)) => row(if saved == Running { Dormant } else { saved }, "New version loaded, saved service state restored"),
        (Updating, UpdateFailed(saved)) => row(match saved { Registered | Terminated => saved, _ => Paused }, "Error logged and memory rolls back; an agent in service is paused, an unarmed agent stays unarmed"),
        _ => None,
    }
}

pub fn activate_command(from: State) -> Option<State> {
    let first = transition(from, Trigger::Activate)?;
    match first.to {
        State::Registered => Some(transition(State::Registered, Trigger::Activate)?.to),
        other => Some(other),
    }
}

pub const DEFAULT_MAX_CONCURRENT_SESSIONS: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WakeSource {
    PlatformConversation,
    EventDriven,
    OperatorTask,
    Cron,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admission {
    CreateSession,
    Queue,
    SkipWithWarning,
}

pub fn admit(source: WakeSource, active_sessions: u32, max_concurrent: u32) -> Admission {
    let from_the_operator = matches!(
        source,
        WakeSource::PlatformConversation | WakeSource::OperatorTask
    );
    if from_the_operator || active_sessions < max_concurrent {
        return Admission::CreateSession;
    }
    match source {
        WakeSource::Cron => Admission::SkipWithWarning,
        WakeSource::EventDriven => Admission::Queue,
        WakeSource::PlatformConversation | WakeSource::OperatorTask => Admission::CreateSession,
    }
}

pub const MEMORY_DELETION_IS_SEPARATE: &str = "Memory deletion is a separate explicit operation: `resolute agent memory clear <name>` with \
     confirmation. No lifecycle transition deletes agent memory.";

pub fn after_session_failure(from: State) -> State {
    match from {
        State::Running => State::Dormant,
        other => other,
    }
}

pub const NO_FAILED_STATE: &str = "The agent identity has no `failed` state. Session failures are tracked in session logs; \
     repeated failures are read by the operator via `resolute agent status <name>`.";

pub static CLI_COMMANDS: &[&str] = &[
    "resolute agent activate <name>",
    "resolute agent pause <name>",
    "resolute agent resume <name>",
    "resolute agent terminate <name>",
    "resolute agent status <name>",
    "resolute agent update <name>",
    "resolute agent list",
    "resolute agent memory clear <name>",
];

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn there_are_seven_states_and_none_of_them_is_failed() {
        let states = [
            State::Registered,
            State::Active,
            State::Dormant,
            State::Running,
            State::Paused,
            State::Terminated,
            State::Updating,
        ];
        assert_eq!(states.len(), 7);
        for state in states {
            assert_eq!(State::parse(state.as_str()), Some(state));
        }
        assert_eq!(State::parse("failed"), None);
        assert!(NO_FAILED_STATE.contains("no `failed` state"));
    }

    #[test]
    fn activation_arms_the_agent() {
        let t = transition(State::Registered, Trigger::Activate).unwrap();
        assert_eq!(t.to, State::Active);
        assert!(t.side_effect.contains("arm scheduler"));
    }

    #[test]
    fn an_activated_agent_settles_into_dormant() {
        assert_eq!(
            transition(State::Active, Trigger::ActivationComplete)
                .unwrap()
                .to,
            State::Dormant
        );
    }

    #[test]
    fn a_schedule_fire_wakes_an_agent_from_either_ready_state() {
        for from in [State::Active, State::Dormant] {
            let t = transition(from, Trigger::ScheduleFires).unwrap();
            assert_eq!(t.to, State::Running);
            assert!(t.side_effect.contains("Session created"));
        }
    }

    #[test]
    fn finishing_the_last_session_puts_the_agent_back_to_sleep() {
        let t = transition(State::Running, Trigger::AllSessionsComplete).unwrap();
        assert_eq!(t.to, State::Dormant);
        assert!(t.side_effect.contains("memory persists"));
    }

    #[test]
    fn pause_says_running_sessions_run_on_and_only_disarms_a_sleeping_agent() {
        let said = transition(State::Running, Trigger::Pause).unwrap().side_effect;
        assert!(
            !said.contains("detach") && said.contains("run until they end"),
            "the pause of a running agent promises something about its sessions other than what happens, which is that they run until they end: {said}"
        );
        assert!(
            !transition(State::Dormant, Trigger::Pause)
                .unwrap()
                .side_effect
                .contains("detach")
        );
    }

    #[test]
    fn resume_reconnects_everything_pause_disconnected() {
        let t = transition(State::Paused, Trigger::Resume).unwrap();
        assert_eq!(t.to, State::Active);
        assert!(t.side_effect.contains("reconnect platforms"));
    }

    #[test]
    fn any_state_can_be_terminated_or_updated() {
        for from in [
            State::Registered,
            State::Active,
            State::Dormant,
            State::Running,
            State::Paused,
        ] {
            assert_eq!(
                transition(from, Trigger::Terminate).unwrap().to,
                State::Terminated
            );
            assert_eq!(
                transition(from, Trigger::Update).unwrap().to,
                State::Updating
            );
        }
    }

    #[test]
    fn an_update_drains_and_does_not_kill() {
        let t = transition(State::Running, Trigger::Update).unwrap();
        assert!(t.side_effect.contains("drain"), "{}", t.side_effect);
        assert!(!t.side_effect.contains("kill"), "{}", t.side_effect);
    }

    #[test]
    fn a_failed_update_pauses_rather_than_leaving_the_agent_half_installed() {
        assert_eq!(
            transition(State::Updating, Trigger::UpdateSucceeded(State::Paused))
                .unwrap()
                .to,
            State::Paused
        );
        let failed = transition(State::Updating, Trigger::UpdateFailed(State::Active)).unwrap();
        assert_eq!(failed.to, State::Paused);
        assert!(failed.side_effect.contains("rolls back"));
    }

    #[test]
    fn a_terminated_agent_reactivates_from_the_installed_manifest() {
        let t = transition(State::Terminated, Trigger::Activate).unwrap();
        assert_eq!(t.to, State::Registered);
        assert!(t.side_effect.contains("no reinstall") || t.side_effect.contains("same installed"));
    }

    #[test]
    fn one_activate_command_ends_with_an_armed_agent() {
        assert_eq!(activate_command(State::Registered), Some(State::Active));
        assert_eq!(activate_command(State::Terminated), Some(State::Active));
        assert_eq!(activate_command(State::Running), None);
    }

    #[test]
    fn a_transition_the_table_does_not_have_does_not_happen() {
        assert_eq!(transition(State::Registered, Trigger::Resume), None);
        assert_eq!(transition(State::Paused, Trigger::ScheduleFires), None);
        assert_eq!(transition(State::Dormant, Trigger::UpdateSucceeded(State::Active)), None);
        assert_eq!(transition(State::Terminated, Trigger::Terminate), None);
    }

    #[test]
    fn a_paused_agent_is_not_woken_and_hears_nothing() {
        assert!(!State::Paused.armed());
        assert!(!State::Paused.platforms_connected());
    }

    #[test]
    fn a_registered_or_terminated_agent_is_not_armed_either() {
        assert!(!State::Registered.armed());
        assert!(!State::Terminated.armed());
        assert!(State::Active.armed());
        assert!(State::Dormant.armed());
        assert!(State::Running.armed());
    }

    #[test]
    fn a_human_never_sees_agent_busy() {
        assert_eq!(
            admit(WakeSource::PlatformConversation, 99, 3),
            Admission::CreateSession
        );
    }

    #[test]
    fn under_the_limit_both_wake_sources_get_their_own_session() {
        for open in 0..3 {
            assert_eq!(
                admit(WakeSource::EventDriven, open, 3),
                Admission::CreateSession,
                "event-driven work was refused a session with {open} of 3 open"
            );
            assert_eq!(
                admit(WakeSource::Cron, open, 3),
                Admission::CreateSession,
                "a cron fire was skipped with {open} of 3 open"
            );
        }
    }

    #[test]
    fn event_work_queues_at_capacity_and_cron_skips() {
        assert_eq!(admit(WakeSource::EventDriven, 3, 3), Admission::Queue);
        assert_eq!(admit(WakeSource::Cron, 3, 3), Admission::SkipWithWarning);
    }

    #[test]
    fn an_operator_task_never_queues_either() {
        assert_eq!(
            admit(WakeSource::OperatorTask, 99, 3),
            Admission::CreateSession
        );
    }

    #[test]
    fn under_capacity_everything_gets_a_session() {
        for source in [
            WakeSource::PlatformConversation,
            WakeSource::OperatorTask,
            WakeSource::EventDriven,
            WakeSource::Cron,
        ] {
            assert_eq!(admit(source, 2, 3), Admission::CreateSession);
        }
        assert_eq!(DEFAULT_MAX_CONCURRENT_SESSIONS, 3);
    }

    #[test]
    fn no_lifecycle_path_can_remove_an_agents_memory_partition() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut deleters: Vec<String> = Vec::new();
        let mut files = 0usize;
        let mut walk = vec![src];
        while let Some(dir) = walk.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                files += 1;
                let Ok(body) = std::fs::read_to_string(&path) else {
                    continue;
                };
                let product = crate::reachability::strip_test_blocks(&body);
                for (number, line) in product.lines().enumerate() {
                    if !(line.contains("Partitions::agent_dir")
                        || line.contains("agent_dir(")
                        || line.contains("partition_of("))
                        || line.trim_start().starts_with("//")
                    {
                        continue;
                    }
                    let after: String = product
                        .lines()
                        .skip(number)
                        .take(40)
                        .collect::<Vec<_>>()
                        .join("\n");
                    if after.contains("remove_dir_all") || after.contains("remove_file") || after.contains("clear_under_index_lock") {
                        let inside = product
                            .lines()
                            .take(number + 1)
                            .collect::<Vec<_>>()
                            .into_iter()
                            .rev()
                            .find_map(|earlier| {
                                let at = earlier.find("fn ")?;
                                let named: String = earlier[at + 3..]
                                    .chars()
                                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                                    .collect();
                                (!named.is_empty()).then_some(named)
                            })
                            .unwrap_or_default();
                        deleters.push(format!("{}:{} in {inside}", path.display(), number + 1));
                    }
                }
            }
        }
        assert!(files > 100, "only {files} files walked");
        let mut named: Vec<&str> = deleters
            .iter()
            .map(|at| at.rsplit(" in ").next().unwrap_or_default())
            .collect();
        named.sort_unstable();
        assert_eq!(
            named,
            vec!["memory_clear_command", "run_migration"],
            "no lifecycle transition may delete agent memory. These resolve an agent's \
             partition and delete inside the same function; only `resolute agent memory \
             clear` may, and an update's migration may replace memory it changed with the \
             copy it set aside before running, and nothing else:\n{}",
            deleters.join("\n")
        );
        assert!(MEMORY_DELETION_IS_SEPARATE.contains("memory clear"));
    }

    #[test]
    fn a_failed_session_returns_the_agent_to_dormant() {
        assert_eq!(after_session_failure(State::Running), State::Dormant);
    }

    #[test]
    fn a_failed_session_does_not_revive_a_paused_agent() {
        for state in [State::Paused, State::Terminated] {
            assert_eq!(after_session_failure(state), state);
        }
    }

    #[test]
    fn the_cli_surface_is_the_eight_declared_commands() {
        assert_eq!(CLI_COMMANDS.len(), 8);
        assert!(CLI_COMMANDS.iter().any(|c| c.contains("memory clear")));
        assert!(CLI_COMMANDS.iter().any(|c| c.contains("agent status")));
    }
}

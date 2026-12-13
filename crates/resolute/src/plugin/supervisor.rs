use crate::config::Config;

pub const DEFAULT_BACKOFF_SECONDS: &[u64] = &[4, 8, 16];

pub const DEFAULT_MAX_RETRIES: u32 = 3;

pub const MAX_BACKOFF_SECONDS: u64 = u32::MAX as u64;

pub const TERMINATE_GRACE_SECS: u64 = 5;

pub const PLUGIN_CRASHED: &str = super::PLUGIN_CRASHED;

pub const PLUGIN_TIMEOUT: &str = "plugin_timeout";

pub const CONFIG_BACKOFF: &str = "plugin_restart.backoff_seconds";
pub const CONFIG_MAX_RETRIES: &str = "plugin_restart.max_retries";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policy {
    backoff_seconds: Vec<u64>,
    max_retries: u32,
}

impl Default for Policy {
    fn default() -> Policy {
        Policy {
            backoff_seconds: DEFAULT_BACKOFF_SECONDS.to_vec(),
            max_retries: DEFAULT_MAX_RETRIES,
        }
    }
}

impl Policy {
    pub fn from_config(config: &Config) -> Policy {
        let mut policy = Policy::default();
        if let Some(items) = config.get(CONFIG_BACKOFF).and_then(|e| e.node.as_array()) {
            let waits: Vec<u64> = items
                .iter()
                .filter_map(|n| n.as_integer())
                .map(|n| n.max(0) as u64)
                .collect();
            if !waits.is_empty() {
                policy.backoff_seconds = waits;
            }
        }
        if let Some(n) = config
            .get(CONFIG_MAX_RETRIES)
            .and_then(|e| e.node.as_integer())
        {
            policy.max_retries = n.max(0) as u32;
        }
        policy
    }

    pub fn max_retries(&self) -> u32 {
        self.max_retries
    }

    pub fn backoff_seconds(&self) -> &[u64] {
        &self.backoff_seconds
    }

    pub fn wait_before(&self, attempt: u32) -> Option<u64> {
        if attempt == 0 || attempt > self.max_retries {
            return None;
        }
        let index = (attempt as usize - 1).min(self.backoff_seconds.len().saturating_sub(1));
        self.backoff_seconds.get(index).copied()
    }
}

pub fn dead_message(plugin: &str, attempts: u32) -> String {
    if attempts == 0 {
        return format!(
            "Plugin `{plugin}` stopped and `{CONFIG_MAX_RETRIES}` is 0, so no restart was \
             attempted. Plugin tools unavailable for this session."
        );
    }
    format!(
        "Plugin `{plugin}` failed to restart after {attempts} attempts. Plugin tools \
         unavailable for this session."
    )
}

pub fn unavailable_message(plugin: &str) -> String {
    format!("Plugin `{plugin}` is unavailable, so its tools cannot be called.")
}

pub fn unavailable_until(plugin: &str, wait_secs: u64) -> String {
    format!("Plugin `{plugin}` stopped and restarts in {wait_secs} s; its tools cannot be called before then. Call it again after that: the call restarts it and says when it is back.")
}

pub fn terminated_message(plugin: &str) -> String {
    format!("Plugin `{plugin}` process terminated on session end.")
}

pub fn restarting_event(
    plugin: &str,
    death: Death,
    attempt: u32,
    max_retries: u32,
    wait_secs: u64,
) -> String {
    let how = match death {
        Death::Exited { code } => format!("crashed (exit code {code})"),
        Death::Signaled => "ended without an exit code".to_string(),
        Death::Timeout => "stopped responding and was killed".to_string(),
    };
    format!(
        "Plugin `{plugin}` {how}. Its tools are unavailable for {wait_secs}s; after that it is restarted by the first health check between turns or the first call to one of its tools, whichever comes first - attempt {attempt} of {max_retries}."
    )
}

pub fn already_dead_event(plugin: &str) -> String {
    format!(
        "Plugin `{plugin}` died again after being marked dead for this session. No further restart is attempted."
    )
}

pub fn daemon_log_line(
    plugin: &str,
    session: &str,
    exit_code: Option<i32>,
    attempt: u32,
) -> String {
    let code = match exit_code {
        Some(code) => code.to_string(),
        None => "none".to_string(),
    };
    format!("plugin={plugin} session={session} exit_code={code} restart_attempt={attempt}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Death {
    Exited { code: i32 },
    Signaled,
    Timeout,
}

impl Death {
    pub fn tool_error(self) -> &'static str {
        match self {
            Death::Exited { .. } | Death::Signaled => PLUGIN_CRASHED,
            Death::Timeout => PLUGIN_TIMEOUT,
        }
    }

    pub fn needs_kill(self) -> bool {
        self == Death::Timeout
    }

    pub fn exit_code(self) -> Option<i32> {
        match self {
            Death::Exited { code } => Some(code),
            Death::Signaled | Death::Timeout => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Running,
    Restarting { attempt: u32, wait_secs: u64 },
    Dead { attempts: u32 },
}

impl State {
    pub fn tools_available(&self) -> bool {
        *self == State::Running
    }

    pub fn is_dead(&self) -> bool {
        matches!(self, State::Dead { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reaction {
    pub tool_error: Option<&'static str>,
    pub kill_process: bool,
    pub error_event: String,
    pub daemon_log: String,
    pub state: State,
    pub agent_message: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Supervisor {
    plugin: String,
    session: String,
    policy: Policy,
    state: State,
    attempts: u32,
}

impl Supervisor {
    pub fn new(plugin: &str, session: &str, policy: Policy) -> Supervisor {
        Supervisor {
            plugin: plugin.to_string(),
            session: session.to_string(),
            policy,
            state: State::Running,
            attempts: 0,
        }
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn attempts(&self) -> u32 {
        self.attempts
    }

    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    pub fn died(&mut self, death: Death, in_flight: bool) -> Reaction {
        if self.state.is_dead() {
            return Reaction {
                tool_error: in_flight.then(|| death.tool_error()),
                kill_process: false,
                error_event: already_dead_event(&self.plugin),
                daemon_log: daemon_log_line(
                    &self.plugin,
                    &self.session,
                    death.exit_code(),
                    self.attempts,
                ),
                state: self.state.clone(),
                agent_message: Some(unavailable_message(&self.plugin)),
            };
        }

        let attempt = self.attempts + 1;
        let log_line = daemon_log_line(&self.plugin, &self.session, death.exit_code(), attempt);

        match self.policy.wait_before(attempt) {
            Some(wait_secs) => {
                self.attempts = attempt;
                self.state = State::Restarting { attempt, wait_secs };
                Reaction {
                    tool_error: in_flight.then(|| death.tool_error()),
                    kill_process: death.needs_kill(),
                    error_event: restarting_event(
                        &self.plugin,
                        death,
                        attempt,
                        self.policy.max_retries,
                        wait_secs,
                    ),
                    daemon_log: log_line,
                    state: self.state.clone(),
                    agent_message: None,
                }
            }
            None => {
                self.attempts = attempt.min(self.policy.max_retries);
                self.state = State::Dead {
                    attempts: self.policy.max_retries,
                };
                Reaction {
                    tool_error: in_flight.then(|| death.tool_error()),
                    kill_process: death.needs_kill(),
                    error_event: dead_message(&self.plugin, self.policy.max_retries),
                    daemon_log: log_line,
                    state: self.state.clone(),
                    agent_message: Some(dead_message(&self.plugin, self.policy.max_retries)),
                }
            }
        }
    }

    pub fn restarted(&mut self) {
        if !self.state.is_dead() {
            self.state = State::Running;
        }
    }

    pub fn answered(&mut self) {
        if self.state == State::Running {
            self.attempts = 0;
        }
    }

    pub fn may_call(&self) -> bool {
        self.state.tools_available()
    }

    pub fn refuse_call(&self) -> Option<String> {
        (!self.may_call()).then(|| unavailable_message(&self.plugin))
    }

    pub fn session_ended(&mut self) -> Termination {
        self.state = State::Dead {
            attempts: self.attempts,
        };
        Termination {
            sigterm_then_sigkill_after_secs: TERMINATE_GRACE_SECS,
            log_line: terminated_message(&self.plugin),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Termination {
    pub sigterm_then_sigkill_after_secs: u64,
    pub log_line: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sup() -> Supervisor {
        Supervisor::new("example", "s-1", Policy::default())
    }

    fn crashed() -> Death {
        Death::Exited { code: 1 }
    }

    #[test]
    fn the_backoff_is_four_eight_sixteen() {
        let policy = Policy::default();
        assert_eq!(policy.wait_before(1), Some(4));
        assert_eq!(policy.wait_before(2), Some(8));
        assert_eq!(policy.wait_before(3), Some(16));
        assert_eq!(policy.max_retries(), 3);
    }

    #[test]
    fn there_is_no_fourth_attempt() {
        assert_eq!(Policy::default().wait_before(4), None);
        assert_eq!(Policy::default().wait_before(0), None);
    }

    #[test]
    fn three_crashes_walk_the_table_and_the_fourth_is_death() {
        let mut s = sup();
        for (attempt, wait) in [(1, 4), (2, 8), (3, 16)] {
            let r = s.died(crashed(), false);
            assert_eq!(
                r.state,
                State::Restarting {
                    attempt,
                    wait_secs: wait
                }
            );
            assert!(r.agent_message.is_none(), "still trying");
            s.restarted();
        }
        let r = s.died(crashed(), false);
        assert_eq!(r.state, State::Dead { attempts: 3 });
        assert_eq!(
            r.agent_message.as_deref(),
            Some(
                "Plugin `example` failed to restart after 3 attempts. Plugin tools \
                 unavailable for this session."
            )
        );
    }

    #[test]
    fn a_successful_restart_does_not_refill_the_retry_budget() {
        let mut s = sup();
        s.died(crashed(), false);
        s.restarted();
        assert_eq!(s.attempts(), 1);
        assert_eq!(*s.state(), State::Running);
        s.died(crashed(), false);
        assert_eq!(s.attempts(), 2);
    }

    #[test]
    fn a_dead_plugin_stays_dead_and_stops_logging_attempts() {
        let mut s = sup();
        for _ in 0..4 {
            s.died(crashed(), false);
            s.restarted();
        }
        assert!(s.state().is_dead());
        let before = s.attempts();
        let r = s.died(crashed(), false);
        assert!(r.state.is_dead());
        assert!(!r.kill_process);
        assert_eq!(
            s.attempts(),
            before,
            "no fourth attempt for the same corpse"
        );
    }

    #[test]
    fn a_restart_cannot_revive_a_dead_plugin() {
        let mut s = sup();
        for _ in 0..4 {
            s.died(crashed(), false);
            s.restarted();
        }
        assert!(s.state().is_dead());
        s.restarted();
        assert!(s.state().is_dead(), "dead is terminal for the session");
    }

    #[test]
    fn an_in_flight_call_gets_a_failed_result_and_a_reason() {
        let mut s = sup();
        let r = s.died(crashed(), true);
        assert_eq!(r.tool_error, Some("plugin_crashed"));
    }

    #[test]
    fn a_hung_plugin_is_killed_and_reported_as_a_timeout() {
        let mut s = sup();
        let r = s.died(Death::Timeout, true);
        assert_eq!(r.tool_error, Some("plugin_timeout"));
        assert!(r.kill_process, "a hang has to be killed");
        assert_eq!(PLUGIN_TIMEOUT, "plugin_timeout");
    }

    #[test]
    fn a_crash_needs_no_killing() {
        let mut s = sup();
        let r = s.died(crashed(), true);
        assert!(!r.kill_process, "it already exited");
    }

    #[test]
    fn a_crash_with_nothing_in_flight_owes_no_tool_result() {
        let mut s = sup();
        assert_eq!(s.died(crashed(), false).tool_error, None);
    }

    #[test]
    fn the_failed_call_is_never_retried_automatically() {
        let mut s = sup();
        let r = s.died(crashed(), true);
        assert_eq!(r.tool_error, Some(PLUGIN_CRASHED));
        s.restarted();
        assert!(s.may_call(), "open for new calls");
    }

    #[test]
    fn tools_are_unavailable_while_restarting_not_just_when_dead() {
        let mut s = sup();
        s.died(crashed(), false);
        assert!(!s.may_call());
        assert_eq!(
            s.refuse_call().as_deref(),
            Some("Plugin `example` is unavailable, so its tools cannot be called.")
        );
        s.restarted();
        assert!(s.may_call());
        assert_eq!(s.refuse_call(), None);
    }

    #[test]
    fn a_dead_plugin_refuses_calls_with_the_declared_sentence() {
        let mut s = sup();
        for _ in 0..4 {
            s.died(crashed(), false);
            s.restarted();
        }
        assert_eq!(
            s.refuse_call().as_deref(),
            Some("Plugin `example` is unavailable, so its tools cannot be called.")
        );
    }

    #[test]
    fn every_death_is_logged_with_what_the_operator_needs() {
        let mut s = sup();
        let r = s.died(Death::Exited { code: 137 }, false);
        for part in [
            "plugin=example",
            "session=s-1",
            "exit_code=137",
            "restart_attempt=1",
        ] {
            assert!(r.daemon_log.contains(part), "{}", r.daemon_log);
        }
    }

    #[test]
    fn a_killed_hang_reports_no_exit_code_rather_than_a_made_up_one() {
        let mut s = sup();
        let r = s.died(Death::Timeout, false);
        assert!(r.daemon_log.contains("exit_code=none"), "{}", r.daemon_log);
        assert_eq!(Death::Timeout.exit_code(), None);
    }

    #[test]
    fn the_operator_can_retune_the_backoff() {
        let config = crate::config::from_str_for_test(
            "[plugin_restart]\nbackoff_seconds = [1, 2]\nmax_retries = 2\n",
        );
        let policy = Policy::from_config(&config);
        assert_eq!(policy.backoff_seconds(), &[1, 2]);
        assert_eq!(policy.max_retries(), 2);
        assert_eq!(policy.wait_before(3), None);
    }

    #[test]
    fn more_retries_than_waits_holds_the_last_wait() {
        let config = crate::config::from_str_for_test(
            "[plugin_restart]\nbackoff_seconds = [4, 8, 16]\nmax_retries = 5\n",
        );
        let policy = Policy::from_config(&config);
        assert_eq!(policy.wait_before(4), Some(16));
        assert_eq!(policy.wait_before(5), Some(16));
        assert_eq!(policy.wait_before(6), None);
    }

    #[test]
    fn zero_retries_kills_the_plugin_on_its_first_crash() {
        let config = crate::config::from_str_for_test("[plugin_restart]\nmax_retries = 0\n");
        let mut s = Supervisor::new("example", "s-1", Policy::from_config(&config));
        let r = s.died(crashed(), false);
        assert!(r.state.is_dead());
        let told = r.agent_message.expect("the agent is told");
        assert!(!told.contains("after 0 attempts"), "{told}");
        assert!(told.contains("no restart was attempted"), "{told}");
    }

    #[test]
    fn a_restart_that_answers_a_call_refills_the_retry_budget() {
        let mut s = sup();
        for _ in 0..5 {
            s.died(crashed(), false);
            s.restarted();
            s.answered();
            assert_eq!(s.attempts(), 0);
            assert_eq!(*s.state(), State::Running);
        }
    }

    #[test]
    fn a_restart_that_crashes_before_answering_still_counts() {
        let mut s = sup();
        for _ in 0..3 {
            s.died(crashed(), false);
            s.restarted();
        }
        assert!(s.died(crashed(), false).state.is_dead());
    }

    #[test]
    fn an_answer_while_restarting_refills_nothing() {
        let mut s = sup();
        s.died(crashed(), false);
        s.answered();
        assert_eq!(s.attempts(), 1);
    }

    #[test]
    fn an_absent_config_is_the_declared_defaults() {
        let config = crate::config::from_str_for_test("");
        assert_eq!(Policy::from_config(&config), Policy::default());
    }

    #[test]
    fn session_end_terminates_the_process_with_a_grace_period() {
        let mut s = sup();
        let t = s.session_ended();
        assert_eq!(t.sigterm_then_sigkill_after_secs, 5);
        assert_eq!(
            t.log_line,
            "Plugin `example` process terminated on session end."
        );
        assert!(s.state().is_dead());
        assert!(!s.may_call());
    }

    #[test]
    fn a_plugin_that_never_crashed_is_still_terminated_at_session_end() {
        let mut s = sup();
        assert!(s.may_call());
        s.session_ended();
        assert!(!s.may_call(), "no process outlives its session");
    }
}

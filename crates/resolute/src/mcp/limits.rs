pub const DEFAULT_SAMPLING_PER_TURN: u32 = 5;
pub const DEFAULT_SAMPLING_PER_SESSION: u32 = 20;

pub const DEFAULT_SUBSCRIPTIONS_PER_SERVER: u32 = 50;
pub const DEFAULT_SUBSCRIPTIONS_GLOBAL: u32 = 200;

pub const DEFAULT_HEALTH_INTERVAL_SECS: u64 = 30;
pub const HEALTH_RESPONSE_TIMEOUT_SECS: u64 = 10;

pub const HEALTH_FAILURES_TO_DEAD: u32 = 3;

pub const RESOURCE_RECURSION_DEPTH: u32 = 3;

pub const TOOL_ADDED_EVENT: &str = "mcp_tool_added";

pub const RETIRED_TOOLS_PER_SERVER_KEY: &str = "mcp.tools_per_server";

pub const TOOL_LIST_PAGES_AT_MOST: usize = 1000;
pub const TOOL_LIST_BYTES_AT_MOST: usize = 64 * 1024 * 1024;
pub const TOOL_LIST_DEADLINE: std::time::Duration = std::time::Duration::from_secs(120);
pub const TOOL_LIST_CURSOR_BYTES_AT_MOST: usize = 64 * 1024;
pub const TOOL_LIST_REFRESH_AT_TURN_START: std::time::Duration = std::time::Duration::from_secs(20);

pub const DIRECT_TOOLS_AT_MOST: usize = 32;
pub const LOADED_TOOLS_AT_MOST: usize = 64;
pub const PROVIDER_TOOLS_AT_MOST: usize = 127;

pub fn retired_tools_per_server_note() -> String {
    "`[mcp] tools_per_server` is no longer read: Resolute no longer limits how many tools an MCP server may offer, and every tool is available to the model, which loads the ones a turn needs. Remove the line with `resolute config unset mcp.tools_per_server`.".to_string()
}

pub fn retired_tools_per_server_refusal() -> String {
    "`mcp.tools_per_server` is no longer a setting: Resolute no longer limits how many tools an MCP server may offer, and every tool is available to the model, which loads the ones a turn needs. Nothing was saved. A configuration that still holds the line loads with a note; remove it with `resolute config unset mcp.tools_per_server`.".to_string()
}

pub fn framing(transport: super::Transport) -> &'static str {
    match transport {
        super::Transport::Stdio | super::Transport::UnixSocket => "newline-delimited",
        super::Transport::SseHttp => "SSE events",
        super::Transport::WebSocket => "WebSocket text frames",
    }
}

pub fn turn_limit_message(used: u32, limit: u32) -> String {
    format!("[sampling limit: {used}/{limit} this turn]")
}

pub fn session_limit_message(used: u32, limit: u32) -> String {
    format!("[sampling limit: {used}/{limit} this session; sampling is closed for the rest of it]")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SamplingBudget {
    per_turn: u32,
    per_session: u32,
    turn_used: u32,
    session_used: u32,
}

impl Default for SamplingBudget {
    fn default() -> SamplingBudget {
        SamplingBudget::new(DEFAULT_SAMPLING_PER_TURN, DEFAULT_SAMPLING_PER_SESSION)
    }
}

impl SamplingBudget {
    pub fn from_config(config: &crate::config::Config) -> SamplingBudget {
        let read = |key: &str, fallback: u32| {
            config
                .get(key)
                .and_then(|e| e.node.as_integer())
                .filter(|n| *n >= 0)
                .map(|n| n as u32)
                .unwrap_or(fallback)
        };
        SamplingBudget::new(
            read("mcp.sampling_per_turn", DEFAULT_SAMPLING_PER_TURN),
            read("mcp.sampling_per_session", DEFAULT_SAMPLING_PER_SESSION),
        )
    }

    pub fn new(per_turn: u32, per_session: u32) -> SamplingBudget {
        SamplingBudget {
            per_turn,
            per_session,
            turn_used: 0,
            session_used: 0,
        }
    }

    pub fn request(&mut self) -> Result<(), String> {
        if self.session_used >= self.per_session {
            return Err(session_limit_message(self.session_used, self.per_session));
        }
        if self.turn_used >= self.per_turn {
            return Err(turn_limit_message(self.turn_used, self.per_turn));
        }
        self.turn_used += 1;
        self.session_used += 1;
        Ok(())
    }

    pub fn restore_sampling_usage(&mut self, events: &[crate::events::Event]) {
        let mut used = 0u32;
        for event in events {
            if let Some(count) = event.payload.get("sampling_session_used").and_then(serde_json::Value::as_u64) {
                if matches!(event.event_type.as_str(), "tool_result" | "mcp_sampling_served" | "mcp_relay_sampling") {
                    used = used.max(u32::try_from(count).unwrap_or(u32::MAX));
                }
            } else if matches!(event.event_type.as_str(), "mcp_sampling_served" | "mcp_relay_sampling") {
                used = used.saturating_add(1);
            }
        }
        self.session_used = self.session_used.max(used);
    }

    pub fn end_turn(&mut self) {
        self.turn_used = 0;
    }

    pub fn session_used(&self) -> u32 {
        self.session_used
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subscriptions {
    per_server: u32,
    global: u32,
    counts: Vec<(String, u32)>,
}

impl Default for Subscriptions {
    fn default() -> Subscriptions {
        Subscriptions::new(
            DEFAULT_SUBSCRIPTIONS_PER_SERVER,
            DEFAULT_SUBSCRIPTIONS_GLOBAL,
        )
    }
}

impl Subscriptions {
    pub fn from_config(config: &crate::config::Config) -> Subscriptions {
        let read = |key: &str, fallback: u32| {
            config
                .get(key)
                .and_then(|e| e.node.as_integer())
                .filter(|n| *n >= 0)
                .map(|n| n as u32)
                .unwrap_or(fallback)
        };
        Subscriptions::new(
            read(
                "mcp.subscriptions_per_server",
                DEFAULT_SUBSCRIPTIONS_PER_SERVER,
            ),
            read("mcp.subscriptions_global", DEFAULT_SUBSCRIPTIONS_GLOBAL),
        )
    }

    pub fn new(per_server: u32, global: u32) -> Subscriptions {
        Subscriptions {
            per_server,
            global,
            counts: Vec::new(),
        }
    }

    pub fn total(&self) -> u32 {
        self.counts.iter().map(|(_, n)| n).sum()
    }

    pub fn for_server(&self, server: &str) -> u32 {
        self.counts
            .iter()
            .find(|(name, _)| name == server)
            .map(|(_, n)| *n)
            .unwrap_or(0)
    }

    pub fn subscribe(&mut self, server: &str) -> Result<(), String> {
        if self.total() >= self.global {
            return Err(format!(
                "MCP server `{server}` could not subscribe to all its resources: \
                 the global subscription cap is full ({}/{}). It will not report \
                 changes to the resources it could not watch. Raise \
                 `[mcp] subscriptions_global` if you want them all.",
                self.total(),
                self.global
            ));
        }
        if self.for_server(server) >= self.per_server {
            return Err(format!(
                "MCP server `{server}` reached its own subscription cap ({}/{}), \
                 so it is watching fewer resources than it declared and will not \
                 report changes to the rest. Raise `[mcp] subscriptions_per_server` \
                 if you want them all.",
                self.for_server(server),
                self.per_server
            ));
        }
        match self.counts.iter_mut().find(|(name, _)| name == server) {
            Some((_, n)) => *n += 1,
            None => self.counts.push((server.to_string(), 1)),
        }
        Ok(())
    }

    pub fn carrying(mut self, held: &Subscriptions) -> Subscriptions {
        self.counts.clone_from(&held.counts);
        self
    }

    pub fn release(&mut self, server: &str) {
        self.counts.retain(|(name, _)| name != server);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    Healthy,
    Unhealthy { consecutive_failures: u32 },
    Dead,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HealthTracker {
    failures: u32,
    dead: bool,
}

impl HealthTracker {
    pub fn checked(&mut self, responded: bool) -> Health {
        if self.dead {
            return Health::Dead;
        }
        if responded {
            self.failures = 0;
            return Health::Healthy;
        }
        self.failures += 1;
        if self.failures >= HEALTH_FAILURES_TO_DEAD {
            self.dead = true;
            return Health::Dead;
        }
        Health::Unhealthy {
            consecutive_failures: self.failures,
        }
    }

    pub fn auto_reconnects(&self) -> bool {
        !self.dead
    }

    pub fn reconnect(&mut self) {
        self.dead = false;
        self.failures = 0;
    }

    pub fn gave_up(&mut self) {
        self.dead = true;
        self.failures = HEALTH_FAILURES_TO_DEAD;
    }
}

pub fn reconnect_command(server: &str) -> String {
    format!("resolute mcp reconnect {server}")
}

pub fn recursion_stub(uri: &str) -> String {
    format!("[resource ref: {uri} - recursion depth exceeded, retrieve manually]")
}

pub fn may_auto_fetch(depth: u32) -> bool {
    depth < RESOURCE_RECURSION_DEPTH
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_allows_five_and_refuses_the_sixth() {
        let mut budget = SamplingBudget::default();
        for _ in 0..5 {
            budget.request().expect("within the turn");
        }
        assert_eq!(
            budget.request().unwrap_err(),
            "[sampling limit: 5/5 this turn]"
        );
    }

    #[test]
    fn a_new_turn_restores_the_turn_budget_but_not_the_session_one() {
        let mut budget = SamplingBudget::default();
        for _ in 0..4 {
            for _ in 0..5 {
                budget.request().expect("within the turn");
            }
            budget.end_turn();
        }
        assert_eq!(budget.session_used(), 20);
        let err = budget.request().unwrap_err();
        assert!(err.contains("this session"), "{err}");
    }

    #[test]
    fn the_session_limit_is_named_rather_than_the_turn_limit_when_both_are_spent() {
        let mut budget = SamplingBudget::new(5, 5);
        for _ in 0..5 {
            budget.request().unwrap();
        }
        assert!(budget.request().unwrap_err().contains("this session"));
    }

    #[test]
    fn a_server_stops_at_its_own_cap() {
        let mut subs = Subscriptions::new(2, 100);
        subs.subscribe("a").unwrap();
        subs.subscribe("a").unwrap();
        let err = subs.subscribe("a").unwrap_err();
        assert!(err.contains("`a`"), "{err}");
        assert!(err.contains("subscription cap"), "{err}");
    }

    #[test]
    fn one_server_at_its_cap_does_not_block_another() {
        let mut subs = Subscriptions::new(1, 100);
        subs.subscribe("a").unwrap();
        assert!(subs.subscribe("a").is_err());
        subs.subscribe("b").expect("b has its own cap");
    }

    #[test]
    fn the_global_cap_stops_everyone() {
        let mut subs = Subscriptions::new(50, 2);
        subs.subscribe("a").unwrap();
        subs.subscribe("b").unwrap();
        let err = subs.subscribe("c").unwrap_err();
        assert!(err.contains("global subscription cap is full"), "{err}");
        assert!(
            err.contains("`c`"),
            "the refusal does not name the server: {err}"
        );
        assert!(
            err.contains("subscriptions_global"),
            "the refusal does not say which key changes it: {err}"
        );
    }

    #[test]
    fn the_defaults_are_the_declared_numbers() {
        assert_eq!(DEFAULT_SAMPLING_PER_TURN, 5);
        assert_eq!(DEFAULT_SAMPLING_PER_SESSION, 20);
        assert_eq!(DEFAULT_SUBSCRIPTIONS_PER_SERVER, 50);
        assert_eq!(DEFAULT_SUBSCRIPTIONS_GLOBAL, 200);
    }

    #[test]
    fn three_consecutive_failures_kill_a_server() {
        let mut health = HealthTracker::default();
        assert_eq!(
            health.checked(false),
            Health::Unhealthy {
                consecutive_failures: 1
            }
        );
        assert_eq!(
            health.checked(false),
            Health::Unhealthy {
                consecutive_failures: 2
            }
        );
        assert_eq!(health.checked(false), Health::Dead);
    }

    #[test]
    fn one_good_check_clears_the_failure_run() {
        let mut health = HealthTracker::default();
        health.checked(false);
        health.checked(false);
        assert_eq!(health.checked(true), Health::Healthy);
        assert_eq!(
            health.checked(false),
            Health::Unhealthy {
                consecutive_failures: 1
            }
        );
    }

    #[test]
    fn a_dead_server_does_not_revive_itself() {
        let mut health = HealthTracker::default();
        for _ in 0..3 {
            health.checked(false);
        }
        assert!(!health.auto_reconnects());
        assert_eq!(health.checked(true), Health::Dead, "still dead");

        health.reconnect();
        assert!(health.auto_reconnects());
        assert_eq!(health.checked(true), Health::Healthy);
    }

    #[test]
    fn the_health_numbers_and_command_are_the_declared_values() {
        assert_eq!(DEFAULT_HEALTH_INTERVAL_SECS, 30);
        assert_eq!(HEALTH_RESPONSE_TIMEOUT_SECS, 10);
        assert_eq!(HEALTH_FAILURES_TO_DEAD, 3);
        assert_eq!(reconnect_command("github"), "resolute mcp reconnect github");
    }

    #[test]
    fn resource_references_stop_recursing_at_three() {
        assert!(may_auto_fetch(0));
        assert!(may_auto_fetch(2));
        assert!(!may_auto_fetch(3));
        assert_eq!(
            recursion_stub("mcp://server/thing"),
            "[resource ref: mcp://server/thing - recursion depth exceeded, retrieve manually]"
        );
    }

    #[test]
    fn each_transport_declares_its_framing() {
        assert_eq!(framing(super::super::Transport::Stdio), "newline-delimited");
        assert_eq!(
            framing(super::super::Transport::UnixSocket),
            "newline-delimited"
        );
        assert_eq!(framing(super::super::Transport::SseHttp), "SSE events");
        assert_eq!(
            framing(super::super::Transport::WebSocket),
            "WebSocket text frames"
        );
    }

    #[test]
    fn every_transport_has_framing_defined() {
        for transport in super::super::TRANSPORTS {
            assert!(!framing(*transport).is_empty(), "{transport:?}");
        }
    }
}

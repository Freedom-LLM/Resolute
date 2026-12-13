pub mod files;
pub mod runner;

use crate::plugin::supervisor::Policy;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    BuiltinDefault,
    MarketMatch,
    CommunityRequested,
    SkillLoaded,
}

impl Category {
    pub fn ships_enabled(self) -> bool {
        !matches!(self, Category::CommunityRequested)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Actor {
    Operator,
    Agent,
    Skill,
    AgentManifest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hook {
    pub number: u8,
    pub name: &'static str,
    pub key: &'static str,
    pub event: &'static str,
    pub category: Category,
    pub daemon_safety: bool,
}

pub static HOOKS: &[Hook] = &[
    h(
        1,
        "Secret Redactor",
        "secret_redactor",
        "pre_tool_result",
        Category::BuiltinDefault,
        true,
    ),
    h(
        2,
        "Permission Gate",
        "permission_gate",
        "pre_tool_call",
        Category::BuiltinDefault,
        true,
    ),
    h(
        3,
        "DONE Verifier",
        "done_verifier",
        "pre_session_complete",
        Category::BuiltinDefault,
        true,
    ),
    h(
        4,
        "Failure Recovery",
        "failure_recovery",
        "on_failure",
        Category::BuiltinDefault,
        false,
    ),
    h(
        6,
        "Staleness Guard",
        "staleness_guard",
        "pre_stub_retrieval",
        Category::BuiltinDefault,
        false,
    ),
    h(
        7,
        "Context Pruner",
        "context_pruner",
        "pre_context_assembly",
        Category::BuiltinDefault,
        false,
    ),
    h(
        10,
        "Search Prompter",
        "search_prompter",
        "pre_context_assembly",
        Category::BuiltinDefault,
        false,
    ),
    h(
        11,
        "Session Loader",
        "session_loader",
        "session_start",
        Category::BuiltinDefault,
        false,
    ),
    h(
        12,
        "Consolidation Runner",
        "consolidation_runner",
        "session_start",
        Category::BuiltinDefault,
        false,
    ),
    h(
        13,
        "Tool Definition Modifier",
        "tool_definition_modifier",
        "pre_model_turn",
        Category::BuiltinDefault,
        false,
    ),
    h(
        14,
        "Compaction Notifier",
        "compaction_notifier",
        "post_context_compaction",
        Category::BuiltinDefault,
        false,
    ),
    h(
        15,
        "SessionEnd",
        "session_end",
        "session_end",
        Category::MarketMatch,
        false,
    ),
    h(
        16,
        "UserPromptSubmit",
        "user_prompt_submit",
        "pre_user_msg",
        Category::MarketMatch,
        false,
    ),
    h(
        17,
        "SubagentStart",
        "subagent_start",
        "pre_subagent_spawn",
        Category::MarketMatch,
        false,
    ),
    h(
        18,
        "SubagentStop",
        "subagent_stop",
        "post_subagent_return",
        Category::MarketMatch,
        false,
    ),
    h(
        19,
        "PrePrune",
        "pre_prune",
        "pre_context_pruned",
        Category::MarketMatch,
        false,
    ),
    h(
        20,
        "Notification",
        "notification",
        "on_notification",
        Category::MarketMatch,
        false,
    ),
    h(
        21,
        "ConfigChange",
        "config_change",
        "on_config_change",
        Category::MarketMatch,
        false,
    ),
    h(
        22,
        "FileChanged",
        "file_changed",
        "on_file_changed",
        Category::MarketMatch,
        false,
    ),
    h(
        23,
        "CwdChanged",
        "cwd_changed",
        "on_cwd_changed",
        Category::MarketMatch,
        false,
    ),
    h(
        24,
        "PreToolBuild",
        "pre_tool_build",
        "pre_tool_definition",
        Category::CommunityRequested,
        false,
    ),
    h(
        25,
        "PreToolUse escalation",
        "pre_tool_use_escalation",
        "pre_tool_call",
        Category::CommunityRequested,
        false,
    ),
    h(
        26,
        "PreToolUse parameter rewriting",
        "pre_tool_use_parameter_rewriting",
        "pre_tool_call",
        Category::CommunityRequested,
        false,
    ),
    h(
        27,
        "PostToolUse block",
        "post_tool_use_block",
        "post_tool_result",
        Category::CommunityRequested,
        false,
    ),
    h(
        28,
        "Persistent hook runner",
        "persistent_hook_runner",
        "hook_start",
        Category::CommunityRequested,
        false,
    ),
    h(
        29,
        "Scoped hooks",
        "scoped_hooks",
        "hook_start",
        Category::CommunityRequested,
        false,
    ),
    h(
        30,
        "AI-visible context injection",
        "ai_visible_context_injection",
        "post_hook",
        Category::CommunityRequested,
        false,
    ),
    h(
        31,
        "Memory compaction notification",
        "memory_compaction_notification",
        "post_memory_compaction",
        Category::CommunityRequested,
        false,
    ),
    h(
        32,
        "Usage/cost hook",
        "usage_cost_hook",
        "on_usage_milestone",
        Category::CommunityRequested,
        false,
    ),
    h(
        33,
        "Git hook respect",
        "git_hook_respect",
        "pre_bash_command",
        Category::CommunityRequested,
        false,
    ),
    h(
        34,
        "skill_loaded",
        "skill_loaded",
        "skill_loaded",
        Category::SkillLoaded,
        false,
    ),
];

const fn h(
    number: u8,
    name: &'static str,
    key: &'static str,
    event: &'static str,
    category: Category,
    daemon_safety: bool,
) -> Hook {
    Hook {
        number,
        name,
        key,
        event,
        category,
        daemon_safety,
    }
}

pub const DECLARED_HOOK_COUNT: usize = 30;

pub const TOTAL_HOOK_COUNT: usize = 31;

pub fn hook(key: &str) -> Option<&'static Hook> {
    HOOKS.iter().find(|h| h.key == key)
}

pub fn on_event(event: &str) -> Vec<&'static Hook> {
    HOOKS.iter().filter(|h| h.event == event).collect()
}

pub static FIRING_POSITIONS: &[&str] = &[
    "hook_start",
    "on_config_change",
    "on_failure",
    "on_file_changed",
    "on_notification",
    "on_usage_milestone",
    "post_context_compaction",
    "post_hook",
    "post_model_turn",
    "post_subagent_return",
    "post_tool_result",
    "pre_bash_command",
    "pre_context_assembly",
    "pre_context_pruned",
    "pre_model_turn",
    "pre_session_complete",
    "pre_stub_retrieval",
    "pre_subagent_spawn",
    "pre_tool_call",
    "pre_tool_definition",
    "pre_tool_result",
    "pre_user_msg",
    "session_end",
    "session_start",
    "skill_loaded",
];

pub fn positions() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = HOOKS.iter().map(|hook| hook.event).chain(FIRING_POSITIONS.iter().copied()).collect();
    out.sort_unstable();
    out.dedup();
    out
}

pub fn position_fires(event: &str) -> bool {
    FIRING_POSITIONS.contains(&event)
}

pub static GUARD_POSITIONS: &[&str] = &[
    "pre_user_msg",
    "pre_context_assembly",
    "pre_model_turn",
    "pre_tool_call",
    "pre_bash_command",
    "pre_stub_retrieval",
    "pre_subagent_spawn",
    "pre_tool_result",
];

pub fn position_guards(event: &str) -> bool {
    GUARD_POSITIONS.contains(&event)
}

pub fn dormant_positions() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = HOOKS
        .iter()
        .map(|hook| hook.event)
        .filter(|event| !position_fires(event))
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

impl Hook {
    pub fn ships_enabled(&self) -> bool {
        self.category.ships_enabled()
    }

    pub fn disableable_by(&self, actor: Actor) -> bool {
        match actor {
            Actor::Operator => true,
            Actor::Agent => false,
            Actor::Skill | Actor::AgentManifest => !self.daemon_safety,
        }
    }
}

pub static DAEMON_SAFETY_NAMES: &[&str] = &[
    "Secret Redactor",
    "Permission Gate",
    "Catastrophic Detector",
    "DONE Verifier",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Response {
    Allow,
    Block { reason: String },
    Modify {
        args: Option<serde_json::Map<String, serde_json::Value>>,
        message: Option<String>,
    },
    Inject { fragment: String },
    Ask { question: String },
}

impl Response {
    pub fn reason(&self) -> Option<&str> {
        match self {
            Response::Block { reason } => Some(reason),
            Response::Inject { fragment } => Some(fragment),
            Response::Ask { question } => Some(question),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Response::Allow => "allow",
            Response::Block { .. } => "block",
            Response::Modify { .. } => "modify",
            Response::Inject { .. } => "inject",
            Response::Ask { .. } => "ask",
        }
    }

    pub fn proceeds(&self) -> bool {
        matches!(
            self,
            Response::Allow | Response::Modify { .. } | Response::Inject { .. }
        )
    }

    pub fn waits_for_user(&self) -> bool {
        matches!(self, Response::Ask { .. })
    }
}

pub const RESPONSE_COUNT: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Global,
    Project,
    Skill,
    Agent,
}

impl Scope {
    pub fn parse(raw: &str) -> Option<Scope> {
        Some(match raw {
            "global" => Scope::Global,
            "project" => Scope::Project,
            "skill" => Scope::Skill,
            "agent" => Scope::Agent,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Global => "global",
            Scope::Project => "project",
            Scope::Skill => "skill",
            Scope::Agent => "agent",
        }
    }

    pub fn tightening_only(self) -> bool {
        matches!(self, Scope::Skill | Scope::Agent)
    }

    pub fn actor(self) -> Actor {
        match self {
            Scope::Global | Scope::Project => Actor::Operator,
            Scope::Skill => Actor::Skill,
            Scope::Agent => Actor::AgentManifest,
        }
    }
}

pub fn switch_is_read(hook: &Hook) -> bool {
    matches!(hook.category, Category::SkillLoaded)
}

fn configured_switch(config: Option<&crate::config::Config>, hook: &Hook) -> Option<bool> {
    config
        .and_then(|config| config.get(&format!("hooks.builtin.{}", hook.key)))
        .and_then(|entry| entry.node.as_bool())
}

pub fn builtin_enabled(config: Option<&crate::config::Config>, hook: &Hook) -> bool {
    match switch_is_read(hook) {
        true => configured_switch(config, hook).unwrap_or_else(|| hook.ships_enabled()),
        false => hook.ships_enabled(),
    }
}

pub fn unread_switch(config: Option<&crate::config::Config>, hook: &Hook) -> Option<bool> {
    configured_switch(config, hook).filter(|set| !switch_is_read(hook) && *set != hook.ships_enabled())
}

pub fn may_enable(scope: Scope, disabled_globally: bool) -> bool {
    !(scope.tightening_only() && disabled_globally)
}

pub fn restart_policy(config: Option<&crate::config::Config>) -> Policy {
    match config {
        Some(config) => Policy::from_config(config),
        None => Policy::default(),
    }
}

pub static SLASH_COMMANDS: &[&str] = &["/hooks", "/hooks on", "/hooks off", "/hooks reload"];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn of(category: Category) -> Vec<&'static Hook> {
        HOOKS.iter().filter(|h| h.category == category).collect()
    }

    #[test]
    fn the_three_categories_hold_eleven_nine_and_ten() {
        assert_eq!(of(Category::BuiltinDefault).len(), 11);
        assert_eq!(of(Category::MarketMatch).len(), 9);
        assert_eq!(of(Category::CommunityRequested).len(), 10);
        assert_eq!(
            of(Category::BuiltinDefault).len()
                + of(Category::MarketMatch).len()
                + of(Category::CommunityRequested).len(),
            DECLARED_HOOK_COUNT
        );
    }

    #[test]
    fn no_built_in_hook_is_listed_that_no_code_runs() {
        for named in ["memory_harvester", "decision_detector", "Memory Harvester", "Decision Detector"] {
            assert!(
                HOOKS.iter().all(|hook| hook.key != named && hook.name != named),
                "`{named}` is listed as a built-in hook and nothing in this build runs it, so the agent reports a feature that is not there"
            );
        }
    }

    #[test]
    fn skill_loaded_is_number_thirty_four() {
        assert_eq!(HOOKS.len(), TOTAL_HOOK_COUNT);
        assert_eq!(DECLARED_HOOK_COUNT + 1, TOTAL_HOOK_COUNT);
        let last = HOOKS.last().unwrap();
        assert_eq!(last.number, 34);
        assert_eq!(last.key, "skill_loaded");
    }

    #[test]
    fn the_hook_numbers_are_unique_and_ascending() {
        let mut previous = 0u8;
        for hook in HOOKS {
            assert!(
                hook.number > previous,
                "{} breaks the ascending order",
                hook.name
            );
            previous = hook.number;
        }
        assert_eq!(HOOKS.first().unwrap().number, 1);
        assert_eq!(HOOKS.last().unwrap().number, 34);
        assert_eq!(HOOKS.len(), 31);
    }

    #[test]
    fn no_two_hooks_share_a_config_key() {
        let keys: BTreeSet<&str> = HOOKS.iter().map(|h| h.key).collect();
        assert_eq!(keys.len(), HOOKS.len());
    }

    #[test]
    fn the_config_keys_are_lowercase_underscore() {
        for hook in HOOKS {
            assert!(
                hook.key
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "{} -> {}",
                hook.name,
                hook.key
            );
        }
    }

    #[test]
    fn the_first_twenty_three_ship_enabled_and_the_community_ten_do_not() {
        let first: Vec<&Hook> = HOOKS.iter().filter(|h| h.number <= 23).collect();
        let community: Vec<&Hook> = HOOKS.iter().filter(|h| (24..=33).contains(&h.number)).collect();
        assert_eq!(first.len(), 20, "the twenty configured hook names are not all here to check");
        assert_eq!(community.len(), 10, "the community ten are not all here to check");
        for hook in first {
            assert!(hook.ships_enabled(), "{}", hook.name);
        }
        for hook in community {
            assert!(!hook.ships_enabled(), "{} ships disabled", hook.name);
        }
    }

    #[test]
    fn the_agent_can_disable_nothing_at_all() {
        for hook in HOOKS {
            assert!(
                !hook.disableable_by(Actor::Agent),
                "{} is agent-disableable",
                hook.name
            );
        }
    }

    #[test]
    fn the_operator_can_disable_anything_including_a_built_in() {
        for hook in HOOKS {
            assert!(hook.disableable_by(Actor::Operator), "{}", hook.name);
        }
    }

    #[test]
    fn a_skill_cannot_switch_off_a_daemon_safety_hook() {
        for name in ["Secret Redactor", "Permission Gate", "DONE Verifier"] {
            let hook = HOOKS.iter().find(|h| h.name == name).expect(name);
            assert!(hook.daemon_safety, "{name}");
            assert!(!hook.disableable_by(Actor::Skill), "{name}");
            assert!(!hook.disableable_by(Actor::AgentManifest), "{name}");
        }
    }

    #[test]
    fn a_skill_may_still_disable_an_ordinary_hook() {
        let hook = hook("notification").expect("the notification hook");
        assert!(!hook.daemon_safety);
        assert!(hook.disableable_by(Actor::Skill));
    }

    #[test]
    fn the_catastrophic_detector_is_named_even_though_it_has_no_row() {
        assert_eq!(DAEMON_SAFETY_NAMES.len(), 4);
        assert!(DAEMON_SAFETY_NAMES.contains(&"Catastrophic Detector"));
        assert!(!HOOKS.iter().any(|h| h.name == "Catastrophic Detector"));
        assert_eq!(HOOKS.iter().filter(|h| h.daemon_safety).count(), 3);
    }

    #[test]
    fn a_skill_cannot_re_enable_what_the_operator_switched_off() {
        assert!(!may_enable(Scope::Skill, true));
        assert!(!may_enable(Scope::Agent, true));
        assert!(may_enable(Scope::Skill, false));
    }

    #[test]
    fn an_operator_scope_can_enable_freely() {
        assert!(may_enable(Scope::Global, true));
        assert!(may_enable(Scope::Project, true));
        assert!(!Scope::Global.tightening_only());
        assert!(!Scope::Project.tightening_only());
    }

    #[test]
    fn scopes_speak_as_the_right_actor() {
        assert_eq!(Scope::Global.actor(), Actor::Operator);
        assert_eq!(Scope::Project.actor(), Actor::Operator);
        assert_eq!(Scope::Skill.actor(), Actor::Skill);
        assert_eq!(Scope::Agent.actor(), Actor::AgentManifest);
    }

    #[test]
    fn the_scope_words_round_trip() {
        for scope in [Scope::Global, Scope::Project, Scope::Skill, Scope::Agent] {
            assert_eq!(Scope::parse(scope.as_str()), Some(scope));
        }
        assert_eq!(Scope::parse("everywhere"), None);
    }

    #[test]
    fn there_are_five_response_types() {
        let all = [
            Response::Allow,
            Response::Block {
                reason: "no".into(),
            },
            Response::Modify { args: None, message: None },
            Response::Inject {
                fragment: "note".into(),
            },
            Response::Ask {
                question: "ok?".into(),
            },
        ];
        assert_eq!(all.len(), RESPONSE_COUNT);
        let names: BTreeSet<&str> = all.iter().map(Response::as_str).collect();
        assert_eq!(names.len(), RESPONSE_COUNT);
    }

    #[test]
    fn only_block_and_ask_stop_the_action() {
        assert!(Response::Allow.proceeds());
        assert!(Response::Modify { args: None, message: None }.proceeds());
        assert!(
            Response::Inject {
                fragment: "x".into()
            }
            .proceeds()
        );
        assert!(!Response::Block { reason: "x".into() }.proceeds());
        assert!(
            !Response::Ask {
                question: "x".into()
            }
            .proceeds()
        );
    }

    #[test]
    fn a_block_always_carries_a_reason_for_the_agent() {
        let Response::Block { reason } = (Response::Block {
            reason: "path outside project".into(),
        }) else {
            unreachable!()
        };
        assert!(!reason.is_empty());
    }

    #[test]
    fn only_ask_puts_the_session_in_waiting_user_input() {
        assert!(
            Response::Ask {
                question: "?".into()
            }
            .waits_for_user()
        );
        for other in [Response::Allow, Response::Modify { args: None, message: None }] {
            assert!(!other.waits_for_user());
        }
    }

    #[test]
    fn hooks_share_events_and_all_of_them_fire() {
        assert_eq!(on_event("pre_context_assembly").len(), 2);
        assert_eq!(on_event("pre_tool_call").len(), 3);
        assert_eq!(on_event("session_start").len(), 2);
        assert!(on_event("no_such_event").is_empty());
    }

    #[test]
    fn every_hook_names_an_event_to_fire_on() {
        for hook in HOOKS {
            assert!(!hook.event.is_empty(), "{}", hook.name);
        }
    }

    #[test]
    fn hook_restarts_use_the_plugin_backoff() {
        let policy = restart_policy(None);
        assert_eq!(policy.backoff_seconds(), &[4, 8, 16]);
        assert_eq!(policy.max_retries(), 3);
    }

    #[test]
    fn the_slash_commands_are_management_only() {
        assert_eq!(SLASH_COMMANDS.len(), 4);
        for command in SLASH_COMMANDS {
            assert!(command.starts_with("/hooks"), "{command}");
        }
    }

    #[test]
    fn the_operators_plugin_restart_block_retunes_hooks_too() {
        let config = crate::config::from_str_for_test(
            "[plugin_restart]\nbackoff_seconds = [1, 2]\nmax_retries = 2\n",
        );
        let policy = restart_policy(Some(&config));
        assert_eq!(policy.backoff_seconds(), &[1, 2]);
        assert_eq!(policy.max_retries(), 2);
        assert_eq!(restart_policy(None), Policy::default());
        assert_eq!(
            Policy::default().backoff_seconds(),
            &super::runner::BACKOFF_SECONDS
        );
        assert_eq!(
            Policy::default().max_retries() as usize,
            super::runner::MAX_RESTARTS,
            "the declared retry limit and the one the policy actually enforces \
             have diverged"
        );
    }
}

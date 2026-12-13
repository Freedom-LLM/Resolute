use std::collections::BTreeMap;

use crate::config::Config;

pub const NO_PER_TURN_LIMIT: u32 = u32::MAX;

pub const PER_TURN_KEY: &str = "max_tool_calls_per_turn";

pub const UNLIMITED_PER_TURN_KEY: &str = "unlimited_per_turn";

pub const TOOL_BUDGETS_KEY: &str = "tool_budgets";

pub const BUDGET_EXCEEDED_RESULT: &str = "budget_exceeded";

pub const BUDGET_EXCEEDED_EVENT: &str = "tool_budget_exceeded";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitType {
    Session,
    Turn,
}

impl LimitType {
    pub fn as_str(self) -> &'static str {
        match self {
            LimitType::Session => "session",
            LimitType::Turn => "turn",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exceeded {
    pub tool: String,
    pub limit_type: LimitType,
    pub limit_value: u32,
    pub current_count: u32,
}

impl Exceeded {
    pub fn message(&self) -> String {
        match self.limit_type {
            LimitType::Session => format!(
                "The {} call budget is spent ({} of {}). Do not move this work to another tool to get around the budget. Finish what does not need {}, or ask the operator to raise it. The manual explains tool limits under \"Tool call budgets\".",
                self.tool, self.current_count, self.limit_value, self.tool
            ),
            LimitType::Turn if self.limit_value == 0 => "This session's effective turn tool allowance is zero. The operator reviews `max_tool_calls_per_turn` and the active mode's tool budget, then starts a session with a positive allowance if tools are intended. The agent must not route around the budget. The manual explains tool limits under \"Tool call budgets\".".to_string(),
            LimitType::Turn => format!(
                "This turn's tool budget is spent ({} of {}). End the turn; the next turn starts a fresh budget. The manual explains tool limits under \"Tool call budgets\".",
                self.current_count, self.limit_value
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Remaining {
    pub session: i64,
    pub turn: i64,
}

pub const UNLIMITED: i64 = -1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Budgets {
    allowed_tools: Option<Vec<String>>,
    disallowed_tools: Vec<String>,
    session_limit: BTreeMap<String, u32>,
    session_used: BTreeMap<String, u32>,
    per_turn_limit: u32,
    per_turn_configured: u32,
    unlimited_per_turn: bool,
    rebel_unlimited: bool,
    turn_used: u32,
    milestones_reported: std::collections::BTreeSet<(String, u8)>,
}

impl Default for Budgets {
    fn default() -> Budgets {
        Budgets::new()
    }
}

impl Budgets {
    pub fn new() -> Budgets {
        Budgets {
            allowed_tools: None,
            disallowed_tools: Vec::new(),
            session_limit: BTreeMap::new(),
            session_used: BTreeMap::new(),
            per_turn_limit: NO_PER_TURN_LIMIT,
            per_turn_configured: NO_PER_TURN_LIMIT,
            unlimited_per_turn: false,
            rebel_unlimited: false,
            turn_used: 0,
            milestones_reported: std::collections::BTreeSet::new(),
        }
    }

    pub fn tighten_per_turn(&mut self, mode_budget: Option<u32>) {
        self.per_turn_limit = match mode_budget {
            Some(budget) => budget.min(self.per_turn_configured),
            None => self.per_turn_configured,
        };
    }

    pub fn from_config(config: &Config) -> Budgets {
        let mut budgets = Budgets::new();
        let names = |key| {
            config.get(key).and_then(|entry| entry.node.as_array()).map(|items| {
                items.iter().filter_map(|item| item.as_str().map(str::to_owned)).collect()
            })
        };
        budgets.allowed_tools = names("allowed_tools");
        budgets.disallowed_tools = names("disallowed_tools").unwrap_or_default();

        if let Some(entry) = config.get(TOOL_BUDGETS_KEY)
            && let Some(table) = entry.node.as_table()
        {
            for (tool, entry) in table {
                if let Some(limit) = entry.node.as_integer() {
                    budgets
                        .session_limit
                        .insert(tool.clone(), limit.max(0) as u32);
                }
            }
        }

        if let Some(limit) = config.get(PER_TURN_KEY).and_then(|e| e.node.as_integer()) {
            budgets.per_turn_limit = limit.max(0) as u32;
            budgets.per_turn_configured = budgets.per_turn_limit;
        }

        if let Some(bypass) = config
            .get(UNLIMITED_PER_TURN_KEY)
            .and_then(|e| e.node.as_bool())
        {
            budgets.unlimited_per_turn = bypass;
        }

        budgets
    }

    pub fn session_limit(&self, tool: &str) -> Option<u32> {
        self.session_limit
            .iter()
            .filter(|(named, _)| named.eq_ignore_ascii_case(tool))
            .map(|(_, limit)| *limit)
            .min()
    }

    pub fn tool_refusal(&self, tool: &str) -> Option<String> {
        if let Some(value) = self.disallowed_tools.iter().find(|value| value.eq_ignore_ascii_case(tool)) {
            return Some(format!(
                "Tool `{tool}` is forbidden by `disallowed_tools` value `{value}`, so this session cannot call it. The operator may deliberately remove that value and start a new session to change the policy. The manual explains tool policy under \"When tool policy refuses a call\"."
            ));
        }
        if let Some(allowed) = &self.allowed_tools
            && !allowed.iter().any(|value| value.eq_ignore_ascii_case(tool))
        {
            return Some(format!(
                "Tool `{tool}` is outside `allowed_tools` = [{}], so this session cannot call it. The operator may deliberately add `{tool}` to that list and start a new session to change the policy. The manual explains tool policy under \"When tool policy refuses a call\".",
                allowed.iter().map(|value| format!("\"{value}\"")).collect::<Vec<_>>().join(", ")
            ));
        }
        None
    }

    pub fn apply_declared(&mut self, declared: impl IntoIterator<Item = (String, u32)>) {
        for (tool, limit) in declared {
            if !self.session_limit.keys().any(|named| named.eq_ignore_ascii_case(&tool)) {
                self.session_limit.insert(tool, limit);
            }
        }
    }

    pub fn per_turn_limit(&self) -> u32 {
        self.per_turn_limit
    }

    pub fn per_turn_enforced(&self) -> bool {
        !self.unlimited_per_turn && !self.rebel_unlimited && self.per_turn_limit != NO_PER_TURN_LIMIT
    }

    pub fn set_rebel_unlimited(&mut self, unlimited: bool) {
        self.rebel_unlimited = unlimited;
    }

    pub fn session_used(&self, tool: &str) -> u32 {
        self.session_used.get(tool).copied().unwrap_or(0)
    }

    pub fn turn_used(&self) -> u32 {
        self.turn_used
    }

    pub fn check(&self, tool: &str) -> Option<Exceeded> {
        if let Some(limit) = self.session_limit(tool)
            && self.session_used(tool) >= limit
        {
            return Some(Exceeded {
                tool: tool.to_string(),
                limit_type: LimitType::Session,
                limit_value: limit,
                current_count: self.session_used(tool),
            });
        }

        if self.per_turn_enforced() && self.turn_used >= self.per_turn_limit {
            return Some(Exceeded {
                tool: tool.to_string(),
                limit_type: LimitType::Turn,
                limit_value: self.per_turn_limit,
                current_count: self.turn_used,
            });
        }

        None
    }

    pub fn record(&mut self, tool: &str) {
        *self.session_used.entry(tool.to_string()).or_insert(0) += 1;
        self.turn_used += 1;
    }

    pub fn take_up_what_the_log_already_used(&mut self, events: &[crate::events::Event]) {
        use std::collections::BTreeMap;
        let mut ran: BTreeMap<String, i64> = BTreeMap::new();
        for event in events {
            let tool = event.payload.get("tool").and_then(|v| v.as_str());
            match event.event_type.as_str() {
                "tool_call" => {
                    if let Some(tool) = tool {
                        *ran.entry(tool.to_string()).or_insert(0) += 1;
                    }
                }
                BUDGET_EXCEEDED_EVENT => {
                    if let Some(tool) = tool {
                        *ran.entry(tool.to_string()).or_insert(0) -= 1;
                    }
                }
                _ => {}
            }
        }
        for (tool, count) in ran {
            if count > 0 {
                self.session_used.insert(tool, count as u32);
            }
        }
    }

    pub fn milestones_crossed(&mut self, tool: &str, thresholds: &[u8]) -> Vec<u8> {
        let Some(limit) = self.session_limit(tool).filter(|limit| *limit > 0) else {
            return Vec::new();
        };
        let used = self.session_used(tool);
        let percent = (u64::from(used) * 100) / u64::from(limit);
        let mut crossed = Vec::new();
        for threshold in thresholds {
            if percent >= u64::from(*threshold)
                && self
                    .milestones_reported
                    .insert((tool.to_string(), *threshold))
            {
                crossed.push(*threshold);
            }
        }
        crossed
    }

    pub fn admit(&mut self, tool: &str) -> Result<Remaining, Exceeded> {
        if let Some(exceeded) = self.check(tool) {
            return Err(exceeded);
        }
        self.record(tool);
        Ok(self.remaining(tool))
    }

    pub fn remaining(&self, tool: &str) -> Remaining {
        let session = match self.session_limit(tool) {
            Some(limit) => (i64::from(limit) - i64::from(self.session_used(tool))).max(0),
            None => UNLIMITED,
        };
        let turn = if self.per_turn_enforced() {
            (i64::from(self.per_turn_limit) - i64::from(self.turn_used)).max(0)
        } else {
            UNLIMITED
        };
        Remaining { session, turn }
    }

    pub fn remaining_once_this_call_is_counted(&self, tool: &str) -> Remaining {
        let less_one = |left: i64| match left {
            UNLIMITED => UNLIMITED,
            left => (left - 1).max(0),
        };
        let before = self.remaining(tool);
        Remaining {
            session: less_one(before.session),
            turn: less_one(before.turn),
        }
    }

    pub fn end_turn(&mut self) {
        self.turn_used = 0;
    }

    pub fn for_a_child(&self) -> Budgets {
        Budgets {
            turn_used: 0,
            per_turn_configured: self.per_turn_limit,
            ..self.clone()
        }
    }

    pub fn spent_since(&self, at_the_start: &Budgets) -> Vec<(String, u32)> {
        self.session_used
            .iter()
            .filter_map(|(tool, used)| {
                let more = used.saturating_sub(at_the_start.session_used(tool));
                (more > 0).then(|| (tool.clone(), more))
            })
            .collect()
    }

    pub fn charge(&mut self, spent: &[(String, u32)]) {
        for (tool, more) in spent {
            *self.session_used.entry(tool.clone()).or_insert(0) += more;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::NATIVE;

    const CONFIGURED: &str = "max_tool_calls_per_turn = 20\n[tool_budgets]\nBash = 500\nRead = 500\n\
        Write = 200\nEdit = 200\nGrep = 500\nGlob = 200\nWebSearch = 200\nWebFetch = 100\n\
        AskUser = 50\nmemory = 100\nSpawn = 20\nSendMessage = 100\nRetrieve = 100\n";

    fn configured() -> Budgets {
        Budgets::from_config(&config_from(CONFIGURED))
    }

    fn config_from(toml: &str) -> Config {
        crate::config::from_str_for_test(toml)
    }

    fn tool_event(seq: u64, kind: &str, tool: &str, extra: &[(&str, serde_json::Value)]) -> crate::events::Event {
        let mut payload = serde_json::Map::new();
        payload.insert("tool".into(), serde_json::Value::from(tool));
        for (k, v) in extra {
            payload.insert((*k).into(), v.clone());
        }
        crate::events::Event::new(seq, crate::events::clock::iso8601(0), "s", kind, payload)
    }

    #[test]
    fn a_resumed_session_takes_up_the_tool_budget_the_log_already_spent() {
        let mut budgets = Budgets::from_config(&config_from("[tool_budgets]\nBash = 2\n"));
        let events = vec![
            tool_event(1, "tool_call", "Bash", &[]),
            tool_event(2, "tool_call", "Bash", &[]),
            tool_event(3, "tool_call", "Bash", &[]),
            tool_event(4, BUDGET_EXCEEDED_EVENT, "Bash", &[("limit_type", serde_json::json!("session"))]),
            tool_event(5, "tool_call", "Read", &[]),
            tool_event(6, "tool_call", "Bash", &[("x", serde_json::json!(1))]),
            tool_event(7, BUDGET_EXCEEDED_EVENT, "Bash", &[("limit_type", serde_json::json!("turn"))]),
        ];
        budgets.take_up_what_the_log_already_used(&events);
        assert_eq!(budgets.session_used("Bash"), 2, "only the two calls the session budget admitted count; a session- or turn-refused call does not");
        assert_eq!(budgets.session_used("Read"), 1);
        assert_eq!(budgets.session_used("Glob"), 0);
    }

    #[test]
    fn what_is_left_once_a_call_is_counted_floors_at_zero_and_leaves_unlimited_alone() {
        let mut budgets = Budgets::from_config(&config_from("max_tool_calls_per_turn = 2\n[tool_budgets]\nRead = 1\n"));
        assert_eq!(budgets.remaining_once_this_call_is_counted("Read"), Remaining { session: 0, turn: 1 });
        budgets.record("Read");
        assert_eq!(budgets.remaining_once_this_call_is_counted("Read"), Remaining { session: 0, turn: 0 });
        assert_eq!(budgets.remaining_once_this_call_is_counted("mcp__notes__burn_notes").session, UNLIMITED);
    }

    #[test]
    fn a_mode_may_narrow_the_per_turn_budget_and_may_not_widen_it() {
        let mut budgets = Budgets::from_config(&config_from("max_tool_calls_per_turn = 20\n"));
        assert_eq!(budgets.per_turn_limit(), 20);

        budgets.tighten_per_turn(Some(5));
        assert_eq!(budgets.per_turn_limit(), 5, "a tighter mode budget applies");

        let mut budgets = Budgets::from_config(&config_from("max_tool_calls_per_turn = 20\n"));
        budgets.tighten_per_turn(Some(40));
        assert_eq!(
            budgets.per_turn_limit(),
            20,
            "a mode must not raise the ceiling the operator set"
        );

        let mut budgets = Budgets::from_config(&config_from("max_tool_calls_per_turn = 20\n"));
        budgets.tighten_per_turn(None);
        assert_eq!(budgets.per_turn_limit(), 20, "no mode, no change");
    }

    #[test]
    fn a_mode_turned_off_takes_its_tighter_budget_with_it() {
        let mut budgets = Budgets::from_config(&config_from("max_tool_calls_per_turn = 20\n"));
        budgets.tighten_per_turn(Some(5));
        assert_eq!(budgets.per_turn_limit(), 5);
        budgets.tighten_per_turn(None);
        assert_eq!(budgets.per_turn_limit(), 20, "the mode is off and its budget still holds the session");
        budgets.tighten_per_turn(Some(8));
        assert_eq!(budgets.per_turn_limit(), 8, "a looser mode budget after a tighter one stayed at the tighter");
    }

    #[test]
    fn tightening_leaves_the_operators_unlimited_bypass_alone() {
        let mut budgets = Budgets::from_config(&config_from(
            "max_tool_calls_per_turn = 20\nunlimited_per_turn = true\n",
        ));
        assert!(!budgets.per_turn_enforced());
        budgets.tighten_per_turn(Some(5));
        assert!(
            !budgets.per_turn_enforced(),
            "a mode re-enabled a bypass the operator turned on"
        );
    }

    #[test]
    fn a_default_session_has_no_tool_budget_and_no_per_turn_cap() {
        let mut budgets = Budgets::new();
        for tool in NATIVE {
            assert_eq!(budgets.session_limit(tool.name), None, "{} has a default budget", tool.name);
        }
        assert!(!budgets.per_turn_enforced(), "a default session caps the calls in a turn");
        for _ in 0..600 {
            budgets.admit("Bash").expect("a default session refused a call");
        }
        assert_eq!(Budgets::from_config(&config_from("")), Budgets::new());
    }

    #[test]
    fn a_tool_stops_at_its_session_limit() {
        let mut budgets = configured();
        for _ in 0..20 {
            budgets.admit("Spawn").expect("within budget");
        }
        let exceeded = budgets.admit("Spawn").expect_err("the 21st is refused");
        assert_eq!(exceeded.limit_type, LimitType::Session);
        assert_eq!(exceeded.limit_value, 20);
        assert_eq!(exceeded.current_count, 20);
        assert_eq!(exceeded.tool, "Spawn");
    }

    #[test]
    fn a_refused_call_does_not_consume_the_budget_it_was_refused_by() {
        let mut budgets = configured();
        for _ in 0..20 {
            budgets.admit("Spawn").unwrap();
        }
        for _ in 0..5 {
            let _ = budgets.admit("Spawn");
        }
        assert_eq!(
            budgets.session_used("Spawn"),
            20,
            "the refusals counted for nothing, as they must"
        );
        assert_eq!(budgets.turn_used(), 20, "and cost the turn nothing either");
    }

    #[test]
    fn the_turn_limit_counts_every_tool_not_each_tool() {
        let mut budgets = configured();
        for _ in 0..10 {
            budgets.admit("Read").unwrap();
            budgets.admit("Grep").unwrap();
        }
        let exceeded = budgets
            .admit("Glob")
            .expect_err("the 21st call in the turn");
        assert_eq!(exceeded.limit_type, LimitType::Turn);
        assert_eq!(exceeded.limit_value, 20);
    }

    #[test]
    fn a_new_turn_restores_the_turn_budget_but_not_the_session_budget() {
        let mut budgets = configured();
        for _ in 0..20 {
            budgets.admit("Read").unwrap();
        }
        assert!(budgets.admit("Read").is_err(), "turn spent");
        budgets.end_turn();
        budgets.admit("Read").expect("a fresh turn");
        assert_eq!(
            budgets.session_used("Read"),
            21,
            "the session counter never resets"
        );
    }

    #[test]
    fn the_session_limit_is_reported_when_both_are_spent() {
        let mut budgets = configured();
        for _ in 0..20 {
            budgets.admit("Spawn").unwrap();
        }
        assert_eq!(budgets.turn_used(), 20, "the turn is spent too");
        let exceeded = budgets.check("Spawn").expect("refused");
        assert_eq!(exceeded.limit_type, LimitType::Session);
    }

    #[test]
    fn an_unbudgeted_tool_is_still_held_to_the_turn_limit() {
        let mut budgets = configured();
        assert_eq!(budgets.session_limit("SomeMcpTool"), None);
        for _ in 0..20 {
            budgets.admit("SomeMcpTool").unwrap();
        }
        let exceeded = budgets.admit("SomeMcpTool").expect_err("turn limit");
        assert_eq!(exceeded.limit_type, LimitType::Turn);
    }

    #[test]
    fn the_bypass_switches_off_the_turn_limit_only() {
        let mut budgets = Budgets::from_config(&config_from(&format!("unlimited_per_turn = true\n{CONFIGURED}")));
        assert!(!budgets.per_turn_enforced());
        for _ in 0..200 {
            budgets.admit("Read").expect("no turn ceiling");
        }
        assert_eq!(budgets.turn_used(), 200);

        for _ in 0..300 {
            budgets
                .admit("Read")
                .expect("within the session budget of 500");
        }
        let exceeded = budgets.admit("Read").expect_err("the session wall stands");
        assert_eq!(exceeded.limit_type, LimitType::Session);
        assert_eq!(exceeded.limit_value, 500);
    }

    #[test]
    fn there_is_no_config_that_makes_a_session_unlimited() {
        let budgets = Budgets::from_config(&config_from(
            "unlimited_per_turn = true\n[tool_budgets]\nSpawn = 0\n",
        ));
        assert_eq!(budgets.session_limit("Spawn"), Some(0));
        assert!(
            budgets.check("Spawn").is_some(),
            "a zero budget refuses the first call"
        );
    }

    #[test]
    fn a_tool_budget_names_its_tool_in_any_case_as_tool_policy_does() {
        let mut budgets = Budgets::from_config(&config_from("disallowed_tools = [\"write\"]\n[tool_budgets]\nbash = 1\n"));
        assert!(budgets.tool_refusal("Write").is_some(), "control: disallowed_tools matches any case");
        budgets.admit("Bash").expect("the first call is within the budget");
        let exceeded = budgets.admit("Bash").expect_err("a budget keyed `bash` does not hold for `Bash`");
        assert_eq!(exceeded.limit_value, 1);
    }

    #[test]
    fn a_declared_default_does_not_replace_a_tool_budget_written_in_another_case() {
        let mut budgets = Budgets::from_config(&config_from("[tool_budgets]\nbash = 1\n"));
        budgets.apply_declared([("Bash".to_string(), 9)]);
        assert_eq!(budgets.session_limit("Bash"), Some(1), "a declared default replaced the operator's budget written in another case");
    }

    #[test]
    fn the_operator_can_tighten_a_tool_budget() {
        let mut budgets =
            Budgets::from_config(&config_from("[tool_budgets]\nBash = 5\nWrite = 1\n"));
        assert_eq!(budgets.session_limit("Bash"), Some(5));
        assert_eq!(budgets.session_limit("Write"), Some(1));
        assert_eq!(
            budgets.session_limit("Read"),
            None,
            "a tool the operator did not budget has no budget"
        );
        for _ in 0..5 {
            budgets.admit("Bash").unwrap();
        }
        assert!(budgets.admit("Bash").is_err());
    }

    #[test]
    fn the_operator_can_budget_a_tool_this_build_does_not_ship() {
        let budgets = Budgets::from_config(&config_from("[tool_budgets]\nSomeMcpTool = 3\n"));
        assert_eq!(budgets.session_limit("SomeMcpTool"), Some(3));
    }

    #[test]
    fn the_per_turn_limit_is_configurable() {
        let mut budgets = Budgets::from_config(&config_from("max_tool_calls_per_turn = 3\n"));
        assert_eq!(budgets.per_turn_limit(), 3);
        for _ in 0..3 {
            budgets.admit("Read").unwrap();
        }
        assert_eq!(
            budgets.admit("Read").unwrap_err().limit_type,
            LimitType::Turn
        );
    }

    #[test]
    fn an_empty_config_gives_the_built_in_defaults() {
        assert_eq!(Budgets::from_config(&config_from("")), Budgets::new());
    }

    #[test]
    fn the_agent_is_told_what_is_left_of_both_budgets() {
        let mut budgets = configured();
        let remaining = budgets.admit("Spawn").unwrap();
        assert_eq!(
            remaining,
            Remaining {
                session: 19,
                turn: 19
            }
        );
    }

    #[test]
    fn an_unenforced_limit_reports_unlimited_rather_than_zero() {
        let mut budgets = Budgets::from_config(&config_from(&format!("unlimited_per_turn = true\n{CONFIGURED}")));
        for _ in 0..50 {
            budgets.admit("Read").unwrap();
        }
        let remaining = budgets.remaining("Read");
        assert_eq!(remaining.turn, UNLIMITED);
        assert_eq!(remaining.session, 450);

        assert_eq!(
            budgets.remaining("SomeMcpTool").session,
            UNLIMITED,
            "and an unbudgeted tool says so"
        );
    }

    #[test]
    fn a_spent_budget_reports_zero_left_not_a_negative() {
        let mut budgets = configured();
        for _ in 0..20 {
            budgets.admit("Spawn").unwrap();
        }
        assert_eq!(budgets.remaining("Spawn").session, 0);
    }

    #[test]
    fn the_refusal_names_the_budget_the_ceiling_and_the_tool() {
        let mut budgets = Budgets::from_config(&config_from("[tool_budgets]\nWrite = 1\n"));
        budgets.admit("Write").unwrap();
        let message = budgets.admit("Write").unwrap_err().message();
        assert!(message.contains("Write"), "{message}");
        assert!(message.contains("Write call budget"), "{message}");
        assert!(message.contains('1'), "{message}");
        assert!(message.contains("Do not move this work to another tool"), "{message}");
    }

    #[test]
    fn the_event_and_result_names_are_the_declared_strings() {
        assert_eq!(BUDGET_EXCEEDED_RESULT, "budget_exceeded");
        assert_eq!(BUDGET_EXCEEDED_EVENT, "tool_budget_exceeded");
        assert_eq!(LimitType::Session.as_str(), "session");
        assert_eq!(LimitType::Turn.as_str(), "turn");
    }
}

#[cfg(test)]
mod refusal_repair_gate {
    use super::*;

    #[test]
    fn does_a_zero_turn_budget_name_the_operator_instead_of_another_turn() {
        let mut zero = Budgets::from_config(&crate::config::from_str_for_test("max_tool_calls_per_turn = 0\n"));
        for _ in 0..2 {
            let said = zero.check("Read").unwrap().message();
            assert!(said.contains("operator") && said.contains("max_tool_calls_per_turn") && said.contains("mode"), "{said}");
            assert!(!said.contains("next turn"), "{said}");
            zero.end_turn();
        }
        let mut positive = Budgets::from_config(&crate::config::from_str_for_test("max_tool_calls_per_turn = 1\n"));
        assert!(positive.check("Read").is_none());
        positive.record("Read");
        assert!(positive.check("Read").unwrap().message().contains("next turn"));
        positive.end_turn();
        assert!(positive.check("Read").is_none());
        positive.tighten_per_turn(Some(0));
        assert!(positive.check("Read").unwrap().message().contains("operator"));
    }

}

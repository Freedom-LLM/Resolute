#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ClientTrust {
    Operator,
    Monitor,
    Limited,
}

impl ClientTrust {
    pub fn as_str(self) -> &'static str {
        match self {
            ClientTrust::Operator => "operator",
            ClientTrust::Monitor => "monitor",
            ClientTrust::Limited => "limited",
        }
    }

    pub fn parse(raw: &str) -> Option<ClientTrust> {
        Some(match raw {
            "operator" => ClientTrust::Operator,
            "monitor" => ClientTrust::Monitor,
            "limited" => ClientTrust::Limited,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Session,
    Tool,
    Memory,
    Mode,
    Events,
    Prompt,
    Scoreboard,
    Chronicle,
}

pub static CATEGORIES: &[Category] = &[
    Category::Session,
    Category::Tool,
    Category::Memory,
    Category::Mode,
    Category::Events,
    Category::Prompt,
    Category::Scoreboard,
    Category::Chronicle,
];

pub fn is_prompt_write(method: &str) -> bool {
    method.starts_with("prompt.") && is_write(method)
}

fn is_write(method: &str) -> bool {
    matches!(
        method,
        "session.start"
            | "session.stop"
            | "session.attach"
            | "tool.call"
            | "mode.activate"
            | "mode.deactivate"
            | "prompt.create"
            | "prompt.update"
            | "prompt.delete"
            | "chronicle.export"
    )
}

pub fn may_call(trust: ClientTrust, method: &str) -> bool {
    if method.starts_with("chronicle.") {
        return trust == ClientTrust::Operator;
    }
    if let Some(rest) = method.strip_prefix("memory.") {
        return matches!(rest, "search" | "summary") && trust != ClientTrust::Monitor;
    }
    if let Some(rest) = method.strip_prefix("scoreboard.") {
        return matches!(rest, "get" | "history");
    }
    if is_prompt_write(method) {
        return trust == ClientTrust::Operator;
    }
    if matches!(method, "prompt.list" | "prompt.get") {
        return trust != ClientTrust::Monitor;
    }
    match trust {
        ClientTrust::Operator => true,
        ClientTrust::Monitor => !is_write(method),
        ClientTrust::Limited => !is_write(method) || method == "tool.call",
    }
}

pub const DEFAULT_RATE_LIMIT_PER_SEC: u32 = 10;

pub const STREAM_GAP_NOTIFICATION: &str = "stream_gap";

pub fn stream_gap(last_delivered_seq: u64) -> String {
    format!(
        "stream_gap: events were dropped to keep the stream live. Last delivered seq \
         {last_delivered_seq}; replay from there with events.replay."
    )
}

pub fn may_receive_elicitation(trust: ClientTrust, configured: &[ClientTrust]) -> bool {
    configured.contains(&trust)
}

pub fn requires_auth(transport: super::Transport) -> bool {
    transport.requires_auth()
}

pub static TOKEN_COMMANDS: &[&str] = &[
    "resolute mcp server token generate",
    "resolute mcp server token rotate",
    "resolute mcp server token revoke",
];

#[cfg(test)]
mod tests {
    #[test]
    fn every_mcp_method_has_a_reviewed_read_or_write_class() {
        let reads = ["chronicle.run", "chronicle.why", "session.list", "session.status", "tool.list", "tool.read_resource", "memory.search", "memory.summary", "mode.list", "mode.status", "events.subscribe", "events.replay", "prompt.list", "prompt.get", "scoreboard.get", "scoreboard.history"];
        for method in crate::mcp::provider::METHODS {
            assert_ne!(super::is_write(method.name), reads.contains(&method.name), "{} has no unique reviewed read/write class", method.name);
        }
        assert!(reads.iter().all(|name| crate::mcp::provider::METHODS.iter().any(|method| method.name == *name)));
    }

    use super::*;

    #[test]
    fn every_category_is_listed_once_and_carries_a_name() {
        assert_eq!(CATEGORIES.len(), 8);
        let named: std::collections::BTreeSet<&str> = CATEGORIES
            .iter()
            .map(|category| crate::mcp::provider::category_name(*category))
            .collect();
        assert_eq!(
            named.len(),
            CATEGORIES.len(),
            "two categories answer to one name"
        );
        for name in named {
            assert!(
                crate::mcp::provider::category_of(&format!("{name}.nothing")).is_none(),
                "`{name}` routes a method the table does not declare"
            );
        }
    }

    #[test]
    fn the_three_client_trust_levels_round_trip() {
        for trust in [
            ClientTrust::Operator,
            ClientTrust::Monitor,
            ClientTrust::Limited,
        ] {
            assert_eq!(ClientTrust::parse(trust.as_str()), Some(trust));
        }
        assert_eq!(ClientTrust::parse("admin"), None);
    }

    #[test]
    fn a_monitor_can_watch_but_not_touch() {
        assert!(may_call(ClientTrust::Monitor, "events.subscribe"));
        assert!(may_call(ClientTrust::Monitor, "session.status"));
        assert!(!may_call(ClientTrust::Monitor, "memory.search"));
        assert!(!may_call(ClientTrust::Monitor, "tool.call"));
        assert!(!may_call(ClientTrust::Monitor, "session.start"));
        assert!(!may_call(ClientTrust::Monitor, "mode.activate"));
    }

    #[test]
    fn no_external_client_can_write_memory() {
        for trust in [
            ClientTrust::Operator,
            ClientTrust::Monitor,
            ClientTrust::Limited,
        ] {
            assert!(!may_call(trust, "memory.write"), "{trust:?}");
            assert!(!may_call(trust, "memory.remove"), "{trust:?}");
            assert_eq!(may_call(trust, "memory.search"), trust != ClientTrust::Monitor, "{trust:?}");
            assert_eq!(may_call(trust, "memory.summary"), trust != ClientTrust::Monitor, "{trust:?}");
        }
    }

    #[test]
    fn the_scoreboard_is_read_only_over_mcp_for_everyone() {
        assert!(may_call(ClientTrust::Operator, "scoreboard.get"));
        assert!(may_call(ClientTrust::Monitor, "scoreboard.history"));
        assert!(!may_call(ClientTrust::Operator, "scoreboard.update"));
    }

    #[test]
    fn a_refused_prompt_write_gets_the_declared_words() {
        for method in ["prompt.create", "prompt.update", "prompt.delete"] {
            assert!(is_prompt_write(method), "{method}");
        }
        for method in ["prompt.list", "prompt.get", "session.start", "tool.call"] {
            assert!(!is_prompt_write(method), "{method}");
        }
        let denial = crate::mcp::streaming::PROMPT_WRITE_DENIED;
        assert!(
            denial.contains("this client has no operator-level authentication"),
            "{denial}"
        );
        assert!(denial.contains("Use the CLI"), "{denial}");
    }

    #[test]
    fn prompt_writes_need_operator_trust() {
        assert!(may_call(ClientTrust::Operator, "prompt.create"));
        assert!(!may_call(ClientTrust::Monitor, "prompt.create"));
        assert!(!may_call(ClientTrust::Limited, "prompt.delete"));
        for trust in [
            ClientTrust::Operator,
            ClientTrust::Monitor,
            ClientTrust::Limited,
        ] {
            assert_eq!(may_call(trust, "prompt.list"), trust != ClientTrust::Monitor, "{trust:?}");
            assert_eq!(may_call(trust, "prompt.get"), trust != ClientTrust::Monitor, "{trust:?}");
        }
    }

    #[test]
    fn an_operator_client_has_the_same_reach_as_the_cli() {
        for method in [
            "session.start",
            "tool.call",
            "mode.activate",
            "prompt.update",
        ] {
            assert!(may_call(ClientTrust::Operator, method), "{method}");
        }
    }

    #[test]
    fn only_an_operator_client_receives_elicitation() {
        let default = super::super::provider::Settings::default().elicitation_trust;
        assert_eq!(default, vec![ClientTrust::Operator]);
        assert!(may_receive_elicitation(ClientTrust::Operator, &default));
        assert!(!may_receive_elicitation(ClientTrust::Monitor, &default));
        assert!(!may_receive_elicitation(ClientTrust::Limited, &default));

        let widened = vec![ClientTrust::Operator, ClientTrust::Monitor];
        assert!(may_receive_elicitation(ClientTrust::Monitor, &widened));
        assert!(!may_receive_elicitation(ClientTrust::Limited, &widened));
        assert!(!may_receive_elicitation(ClientTrust::Operator, &[]));
    }

    #[test]
    fn backpressure_drops_the_oldest_and_says_so() {
        let notice = stream_gap(412);
        assert!(notice.starts_with(STREAM_GAP_NOTIFICATION));
        assert!(notice.contains("412"));
        assert!(notice.contains("events.replay"), "{notice}");
    }

    #[test]
    fn auth_follows_the_transport_rule_rather_than_a_second_one() {
        assert!(!requires_auth(super::super::Transport::Stdio));
        assert!(requires_auth(super::super::Transport::WebSocket));
        assert!(requires_auth(super::super::Transport::UnixSocket));
    }

    #[test]
    fn the_rate_limit_and_token_commands_are_the_declared_values() {
        assert_eq!(DEFAULT_RATE_LIMIT_PER_SEC, 10);
        assert_eq!(TOKEN_COMMANDS.len(), 3);
        for command in TOKEN_COMMANDS {
            assert!(
                command.starts_with("resolute mcp server token"),
                "{command}"
            );
        }
    }

    #[test]
    fn every_token_verb_is_named_in_the_usage_an_operator_sees() {
        let usage = crate::cli::mcp_cmd::USAGE;
        for command in TOKEN_COMMANDS {
            let verb = command
                .rsplit(' ')
                .next()
                .expect("every entry ends in its verb");
            assert!(
                usage.contains(&format!("token {verb}")) || usage.contains(&format!("| {verb} ")),
                "`{command}` is declared and the usage banner never names `{verb}`"
            );
        }
        assert!(!usage.contains("token incinerate"));
    }
}

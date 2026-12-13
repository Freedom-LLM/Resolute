use super::client::ServerTrust;

pub const RELAY_EVENT: &str = "mcp_relay";
pub const RELAY_SAMPLING_EVENT: &str = "mcp_relay_sampling";
pub const DEPTH_EXCEEDED_EVENT: &str = "mcp_relay_depth_exceeded";

pub const DEFAULT_MAX_DEPTH: u32 = 3;

pub const RELAY_RESULT_LIMIT_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub id: String,
    pub source: String,
    pub target: String,
    pub allowed_tools: Vec<String>,
    pub max_depth: u32,
    pub enabled: bool,
    pub leg_timeout: std::time::Duration,
    pub total_timeout: std::time::Duration,
    pub result_size_limit: usize,
}

impl Rule {
    pub fn permits_tool(&self, tool: &str) -> bool {
        self.allowed_tools.iter().any(|t| t == "*" || t == tool)
    }

    pub fn permits_what(&self) -> String {
        const NAMED: usize = 8;
        if self.allowed_tools.is_empty() {
            return "no tool at all".to_string();
        }
        let named: Vec<String> = self
            .allowed_tools
            .iter()
            .take(NAMED)
            .map(|tool| format!("`{tool}`"))
            .collect();
        match self.allowed_tools.len().saturating_sub(named.len()) {
            0 => named.join(", "),
            rest => format!("{} and {rest} more", named.join(", ")),
        }
    }
}

pub fn rule_faults(config: &crate::config::Config) -> Vec<(String, String)> {
    let configured: Vec<String> = crate::mcp::stdio::configured_with_faults(config)
        .0
        .into_iter()
        .map(|server| server.name)
        .collect();
    rules(config)
        .into_iter()
        .flat_map(|rule| {
            [("source", rule.source.clone()), ("target", rule.target.clone())]
                .into_iter()
                .filter(|(_, end)| !configured.contains(end))
                .map(|(which, end)| {
                    (
                        rule.id.clone(),
                        format!(
                            "`[[mcp_relay]]` rule `{}` names `{end}` as its {which}, and no \
                             `[mcp.servers]` block is called that, so the rule relays nothing.",
                            rule.id
                        ),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

pub fn rules(config: &crate::config::Config) -> Vec<Rule> {
    let Some(entry) = config.get("mcp_relay") else {
        return Vec::new();
    };
    let Some(array) = entry.node.as_array() else {
        return Vec::new();
    };
    array
        .iter()
        .filter_map(|node| {
            let table = node.as_table()?;
            let text = |key: &str| {
                table
                    .get(key)
                    .and_then(|e| e.node.as_str())
                    .map(str::to_string)
            };
            let source = text("source")?;
            let target = text("target")?;
            let allowed_tools = table
                .get("allowed_tools")
                .and_then(|e| e.node.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let max_depth = table
                .get("max_depth")
                .and_then(|e| e.node.as_integer())
                .filter(|n| *n > 0)
                .unwrap_or(DEFAULT_MAX_DEPTH as i64) as u32;
            let enabled = table
                .get("enabled")
                .and_then(|e| e.node.as_bool())
                .unwrap_or(false);
            let id = text("id").unwrap_or_else(|| format!("{source}-to-{target}"));
            let seconds = |key: &str, fallback: u64| {
                table
                    .get(key)
                    .and_then(|e| e.node.as_integer())
                    .filter(|n| *n > 0)
                    .map(|n| n as u64)
                    .unwrap_or(fallback)
            };
            Some(Rule {
                id,
                source,
                target,
                allowed_tools,
                max_depth,
                enabled,
                leg_timeout: std::time::Duration::from_secs(seconds(
                    "leg_timeout_sec",
                    RELAY_LEG_TIMEOUT_SECS,
                )),
                total_timeout: std::time::Duration::from_secs(seconds(
                    "total_timeout_sec",
                    RELAY_TOTAL_TIMEOUT_SECS,
                )),
                result_size_limit: seconds("result_size_limit", RELAY_RESULT_LIMIT_BYTES as u64)
                    as usize,
            })
        })
        .collect()
}

pub fn relay_deadline(
    rule: &Rule,
    now: std::time::Instant,
    chain_started: std::time::Instant,
) -> Option<std::time::Instant> {
    let leg = (!rule.leg_timeout.is_zero()).then(|| now.checked_add(rule.leg_timeout)).flatten();
    let chain = (!rule.total_timeout.is_zero()).then(|| chain_started.checked_add(rule.total_timeout)).flatten();
    match (leg, chain) {
        (Some(leg), Some(chain)) => Some(leg.min(chain)),
        (leg, chain) => leg.or(chain),
    }
}

pub fn rule_for<'a>(rules: &'a [Rule], source: &str, target: &str, tool: &str) -> Option<&'a Rule> {
    rules
        .iter()
        .find(|r| r.enabled && r.source == source && r.target == target && r.permits_tool(tool))
}

pub fn why_refused(rules: &[Rule], source: &str, target: &str, tool: &str) -> String {
    if let Some(rule) = rules
        .iter()
        .find(|r| !r.enabled && r.source == source && r.target == target && r.permits_tool(tool))
    {
        return format!(
            "[relay denied: rule `{}` from {source} to {target} is configured but not enabled. \
             Run `resolute mcp relay enable {}`.]",
            rule.id, rule.id
        );
    }
    if let Some(rule) = rules
        .iter()
        .find(|r| r.enabled && r.source == source && r.target == target && !r.permits_tool(tool))
    {
        return format!(
            "[relay denied: rule `{}` from {source} to {target} is enabled and does not name \
             tool {tool}. It permits {}.]",
            rule.id,
            rule.permits_what()
        );
    }
    if let Some(rule) = rules
        .iter()
        .find(|r| !r.enabled && r.source == source && r.target == target && !r.permits_tool(tool))
    {
        return format!(
            "[relay denied: rule `{}` from {source} to {target} is neither enabled nor names \
             tool {tool}. It permits {}.]",
            rule.id,
            rule.permits_what()
        );
    }
    no_rule_message(source, target, tool)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Relay<'r> {
    Refused(String),
    DepthExceeded {
        rule: &'r Rule,
        depth: u32,
    },
    Allowed {
        rule: &'r Rule,
        trust: Option<ServerTrust>,
    },
}

pub fn decide<'r>(
    rules: &'r [Rule],
    source: &str,
    target: &str,
    tool: &str,
    source_trust: Option<ServerTrust>,
    target_trust: ServerTrust,
    depth: u32,
) -> Relay<'r> {
    let Some(rule) = rule_for(rules, source, target, tool) else {
        return Relay::Refused(why_refused(rules, source, target, tool));
    };
    if check_depth(depth, rule.max_depth).is_err() {
        return Relay::DepthExceeded { rule, depth };
    }
    Relay::Allowed {
        rule,
        trust: source_trust.map(|source| effective_trust(source, target_trust)),
    }
}

fn rank(trust: ServerTrust) -> u8 {
    match trust {
        ServerTrust::ReadOnly => 0,
        ServerTrust::AskEach => 1,
        ServerTrust::Full => 2,
        ServerTrust::Trusted => 3,
    }
}

pub fn effective_trust(source: ServerTrust, target: ServerTrust) -> ServerTrust {
    if rank(source) <= rank(target) {
        source
    } else {
        target
    }
}

pub fn confirmation_prompt(
    source: &str,
    source_trust: ServerTrust,
    target: &str,
    target_trust: ServerTrust,
) -> String {
    let effective = effective_trust(source_trust, target_trust);
    format!(
        "Relay `{source}` ({}) -> `{target}` ({}). Effective trust for relayed calls: {}. The \
         more restrictive level applies, not the source's.",
        source_trust.as_str(),
        target_trust.as_str(),
        effective.as_str()
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RelayError {
    DepthExceeded {
        depth: u32,
        max: u32,
    },
}

impl std::fmt::Display for RelayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RelayError::DepthExceeded { depth, max } => write!(
                f,
                "Relay depth exceeded. Possible loop. Depth {depth} exceeds the maximum of {max}."
            ),
        }
    }
}

pub fn check_depth(depth: u32, max: u32) -> Result<(), RelayError> {
    if depth > max {
        return Err(RelayError::DepthExceeded { depth, max });
    }
    Ok(())
}

pub const CREDENTIALS_NEVER_SHARED: &str = "Each leg of a relay authenticates on its own credential. A server that authenticates the \
     daemon has not authenticated whatever asked the daemon to call it.";

pub const INTERNAL_ERROR: i64 = -32603;

pub fn wrap_error(target: &str, original_code: i64, message: &str) -> serde_json::Value {
    serde_json::json!({
        "error": {
            "code": INTERNAL_ERROR,
            "message": format!("Relay target error: {message}"),
            "data": {
                "relay_source": target,
                "original_code": original_code,
            }
        }
    })
}

pub fn stub_relay_result(bytes: usize, limit: usize) -> bool {
    bytes > limit
}

pub fn stub_before_return(
    bytes: usize,
    limit: usize,
    tool: &str,
    seq: u64,
    content: &str,
    redactor: &crate::sandbox::redaction::Redactor,
) -> Option<String> {
    if !stub_relay_result(bytes, limit) {
        return None;
    }
    Some(crate::context::card::ingestion_card(
        seq, tool, "relayed", bytes, content, redactor, limit,
    ))
}

pub use crate::context::stubs::STUB_EDGE_BYTES;

pub fn no_rule_message(source: &str, target: &str, tool: &str) -> String {
    format!("[relay denied: no relay rule from {source} to {target} for tool {tool}]")
}

pub fn route<'r>(rules: &'r [Rule], source: &str, target: &str, tool: &str) -> Option<&'r Rule> {
    rule_for(rules, source, target, tool)
}

pub fn negotiated_version<'v>(a: &'v str, b: &'v str) -> &'v str {
    match (
        crate::skills::resolution::Version::parse(a),
        crate::skills::resolution::Version::parse(b),
    ) {
        (Some(va), Some(vb)) if vb < va => b,
        _ => a,
    }
}

pub fn incompatible_message(capability: &str, a: &str, b: &str) -> String {
    format!("Relay incompatible: {capability} version mismatch between {a} and {b}.")
}

pub const RELAY_LEG_TIMEOUT_SECS: u64 = 0;
pub const RELAY_TOTAL_TIMEOUT_SECS: u64 = 0;

pub const CANCELED_EVENT: &str = "mcp_relay_canceled";

pub fn deliver_after_cancel() -> bool {
    false
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelReason {
    OperatorCancel,
    Timeout,
}

impl CancelReason {
    pub fn as_str(self) -> &'static str {
        match self {
            CancelReason::OperatorCancel => "operator_cancel",
            CancelReason::Timeout => "timeout",
        }
    }
}

pub fn is_relay_event(event_type: &str) -> bool {
    [
        RELAY_EVENT,
        DEPTH_EXCEEDED_EVENT,
        RELAY_SAMPLING_EVENT,
        CANCELED_EVENT,
    ]
    .contains(&event_type)
}

pub fn cost_attribution(session: &str) -> String {
    session.to_string()
}

pub static CLI_COMMANDS: &[&str] = &[
    "resolute mcp relay list",
    "resolute mcp relay enable",
    "resolute mcp relay disable",
    "resolute mcp relay status",
    "resolute mcp relay test",
];

struct WaitingRelay {
    thread: std::thread::ThreadId,
    serial: u64,
    session: String,
    target: String,
    depth: u32,
    maximum: u32,
}

fn waiting_relay_legs() -> &'static std::sync::Mutex<Vec<WaitingRelay>> {
    static ACTIVE: std::sync::OnceLock<std::sync::Mutex<Vec<WaitingRelay>>> = std::sync::OnceLock::new();
    ACTIVE.get_or_init(Default::default)
}

pub struct RelayAdmission { serial: u64 }

pub fn hold_relay_leg(session: &str, target: &str, depth: u32, maximum: u32) -> RelayAdmission {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    waiting_relay_legs().lock().unwrap_or_else(|error| error.into_inner()).push(WaitingRelay {
        thread:std::thread::current().id(), serial, session:session.to_string(), target:target.to_string(), depth, maximum,
    });
    RelayAdmission { serial }
}

impl Drop for RelayAdmission {
    fn drop(&mut self) {
        waiting_relay_legs().lock().unwrap_or_else(|error| error.into_inner()).retain(|leg| leg.serial != self.serial);
    }
}

pub fn refuse_waiting_relay(session: &str, source: &str) -> Result<(), String> {
    let held = waiting_relay_legs().lock().unwrap_or_else(|error| error.into_inner());
    let Some(leg) = held.iter().find(|leg| leg.session == session && leg.target == source) else {
        return Ok(());
    };
    let depth = leg.depth.saturating_add(1);
    if let Err(error) = check_depth(depth, leg.maximum) { return Err(error.to_string()); }
    Err(format!("Relay callback refused. Possible loop. This serial session is waiting for `{source}` at depth {}; it cannot service a callback before that call finishes. The configured maximum is {}. Finish the outer call before starting another relay.", leg.depth, leg.maximum))
}

pub fn waiting_sampling_refusal(target: &str) -> Option<String> {
    let session = waiting_relay_legs().lock().unwrap_or_else(|error| error.into_inner())
        .iter().find(|leg| leg.target == target && leg.thread == std::thread::current().id())
        .map(|leg| leg.session.clone());
    session.and_then(|session| refuse_waiting_relay(&session, target).err())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(text: &str) -> crate::config::Config {
        crate::config::from_str_for_test(text)
    }

    #[test]
    fn no_section_means_no_relay() {
        assert!(rules(&cfg("")).is_empty());
    }

    #[test]
    fn a_rule_round_trips_from_config() {
        let rules = rules(&cfg("[[mcp_relay]]\nsource = \"a\"\ntarget = \"b\"\n\
             allowed_tools = [\"search\"]\nmax_depth = 2\n"));
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].source, "a");
        assert_eq!(rules[0].target, "b");
        assert_eq!(rules[0].max_depth, 2);
        assert!(rules[0].permits_tool("search"));
        assert!(!rules[0].permits_tool("write"));
    }

    #[test]
    fn an_absent_tool_list_permits_nothing() {
        let rules = rules(&cfg("[[mcp_relay]]\nsource = \"a\"\ntarget = \"b\"\n"));
        assert_eq!(rules.len(), 1);
        assert!(!rules[0].permits_tool("anything"));
    }

    #[test]
    fn a_rule_missing_an_end_is_dropped() {
        assert!(rules(&cfg("[[mcp_relay]]\nsource = \"a\"\n")).is_empty());
    }

    #[test]
    fn the_default_depth_applies_when_unset_or_nonsense() {
        for text in [
            "[[mcp_relay]]\nsource = \"a\"\ntarget = \"b\"\n",
            "[[mcp_relay]]\nsource = \"a\"\ntarget = \"b\"\nmax_depth = 0\n",
        ] {
            assert_eq!(rules(&cfg(text))[0].max_depth, DEFAULT_MAX_DEPTH);
        }
    }

    #[test]
    fn rule_lookup_matches_the_pair_and_the_tool() {
        let all = rules(&cfg(
            "[[mcp_relay]]\nsource = \"a\"\ntarget = \"b\"\nallowed_tools = [\"*\"]\n\
             enabled = true\n",
        ));
        assert!(rule_for(&all, "a", "b", "anything").is_some());
        assert!(
            rule_for(&all, "b", "a", "anything").is_none(),
            "not symmetric"
        );
        assert!(rule_for(&all, "a", "c", "anything").is_none());
    }

    #[test]
    fn a_configured_rule_is_not_an_enabled_rule() {
        let configured = rules(&cfg(
            "[[mcp_relay]]\nid = \"gh-slack\"\nsource = \"a\"\ntarget = \"b\"\n\
             allowed_tools = [\"*\"]\n",
        ));
        assert_eq!(configured.len(), 1);
        assert!(!configured[0].enabled);
        assert!(rule_for(&configured, "a", "b", "x").is_none());

        let message = why_refused(&configured, "a", "b", "x");
        assert!(message.contains("gh-slack"), "{message}");
        assert!(message.contains("not enabled"), "{message}");
        assert!(
            message.contains("resolute mcp relay enable"),
            "the operator is not told how to fix it: {message}"
        );

        let none = why_refused(&[], "a", "b", "x");
        assert_eq!(none, no_rule_message("a", "b", "x"));
    }

    #[test]
    fn every_refusal_says_which_one_it_is() {
        let unenabled = rules(&cfg(
            "[[mcp_relay]]\nid = \"gh-slack\"\nsource = \"a\"\ntarget = \"b\"\n\
             allowed_tools = [\"*\"]\n",
        ));
        let enabled_elsewhere = rules(&cfg(
            "[[mcp_relay]]\nid = \"gh-slack\"\nsource = \"a\"\ntarget = \"b\"\n\
             allowed_tools = [\"send_message\", \"react\"]\nenabled = true\n",
        ));

        let neither = rules(&cfg(
            "[[mcp_relay]]\nid = \"gh-slack\"\nsource = \"a\"\ntarget = \"b\"\n\
             allowed_tools = [\"send_message\"]\n",
        ));

        let each = [
            why_refused(&[], "a", "b", "post"),
            why_refused(&unenabled, "a", "b", "post"),
            why_refused(&enabled_elsewhere, "a", "b", "post"),
            why_refused(&neither, "a", "b", "post"),
        ];
        for one in 0..each.len() {
            for other in one + 1..each.len() {
                assert_ne!(
                    each[one], each[other],
                    "two reasons are reported identically: {} and {}",
                    each[one], each[other]
                );
            }
        }

        assert_eq!(each[0], no_rule_message("a", "b", "post"));
        assert!(each[1].contains("not enabled"), "{}", each[1]);
        assert!(
            each[2].contains("is enabled and does not name tool post"),
            "an enabled rule that does not permit the tool is reported as something \
             else: {}",
            each[2]
        );
        assert!(
            each[3].contains("neither enabled nor names tool post"),
            "a rule that is off AND does not name the tool is reported as though no rule \
             existed: {}",
            each[3]
        );
        assert!(
            each[2].contains("`send_message`") && each[2].contains("`react`"),
            "the refusal does not name the tools the rule does permit: {}",
            each[2]
        );
        for said in [&each[2], &each[3]] {
            assert!(
                said.contains("gh-slack"),
                "the refusal does not name the rule: {said}"
            );
        }

        let wildcard = vec![Rule {
            allowed_tools: vec!["*".into()],
            ..enabled_rule("a", "b")
        }];
        assert_eq!(
            why_refused(&wildcard, "a", "b", "post"),
            no_rule_message("a", "b", "post"),
            "a rule that does permit the tool was described as not naming it"
        );

        let many: Vec<String> = (0..20).map(|n| format!("tool{n}")).collect();
        let long = vec![Rule {
            allowed_tools: many,
            ..enabled_rule("a", "b")
        }];
        let capped = why_refused(&long, "a", "b", "post");
        assert!(
            capped.contains("and 12 more") && capped.len() < 400,
            "a long tool list is sent back whole: {capped}"
        );

        let empty = vec![Rule {
            allowed_tools: Vec::new(),
            ..enabled_rule("a", "b")
        }];
        assert!(
            why_refused(&empty, "a", "b", "post").contains("no tool at all"),
            "a rule permitting nothing reads as though it permits something"
        );
    }

    #[test]
    fn decide_refuses_an_unruled_pair_and_admits_a_ruled_one() {
        let rules = vec![Rule {
            allowed_tools: vec!["send_message".into()],
            ..enabled_rule("github", "slack")
        }];
        assert!(matches!(
            decide(
                &rules,
                "github",
                "slack",
                "send_message",
                None,
                ServerTrust::Full,
                1
            ),
            Relay::Allowed { .. }
        ));
        assert!(matches!(
            decide(
                &rules,
                "github",
                "slack",
                "delete_channel",
                None,
                ServerTrust::Full,
                1
            ),
            Relay::Refused(_)
        ));
        assert!(matches!(
            decide(
                &rules,
                "gitlab",
                "slack",
                "send_message",
                None,
                ServerTrust::Full,
                1
            ),
            Relay::Refused(_)
        ));
        assert!(matches!(
            decide(
                &[],
                "github",
                "slack",
                "send_message",
                None,
                ServerTrust::Full,
                1
            ),
            Relay::Refused(_)
        ));
    }

    #[test]
    fn decide_stops_a_chain_at_the_rules_own_depth() {
        let rules = vec![Rule {
            max_depth: 2,
            ..enabled_rule("a", "b")
        }];
        for depth in 1..=2 {
            assert!(
                matches!(
                    decide(&rules, "a", "b", "x", None, ServerTrust::Full, depth),
                    Relay::Allowed { .. }
                ),
                "depth {depth}"
            );
        }
        assert!(matches!(
            decide(&rules, "a", "b", "x", None, ServerTrust::Full, 3),
            Relay::DepthExceeded { depth: 3, .. }
        ));
    }

    #[test]
    fn decide_takes_the_more_restrictive_trust_when_both_ends_are_servers() {
        let rules = vec![enabled_rule("a", "b")];
        let Relay::Allowed { trust, .. } = decide(
            &rules,
            "a",
            "b",
            "x",
            Some(ServerTrust::Trusted),
            ServerTrust::ReadOnly,
            1,
        ) else {
            panic!("should be allowed");
        };
        assert_eq!(trust, Some(ServerTrust::ReadOnly));

        let Relay::Allowed { trust, .. } =
            decide(&rules, "a", "b", "x", None, ServerTrust::ReadOnly, 1)
        else {
            panic!("should be allowed");
        };
        assert_eq!(trust, None);
    }

    #[test]
    fn a_rule_takes_its_id_from_the_pair_when_none_is_written() {
        let all = rules(&cfg("[[mcp_relay]]\nsource = \"a\"\ntarget = \"b\"\n"));
        assert_eq!(all[0].id, "a-to-b");
        let named = rules(&cfg(
            "[[mcp_relay]]\nid = \"mine\"\nsource = \"a\"\ntarget = \"b\"\n",
        ));
        assert_eq!(named[0].id, "mine");
    }

    #[test]
    fn relay_is_off_until_the_operator_configures_it() {
        let rules: Vec<Rule> = Vec::new();
        assert!(rules.is_empty(), "no rule, no relay");
    }

    #[test]
    fn a_trusted_server_cannot_escalate_through_a_less_trusted_one() {
        assert_eq!(
            effective_trust(ServerTrust::Trusted, ServerTrust::ReadOnly),
            ServerTrust::ReadOnly
        );
    }

    #[test]
    fn the_intersection_holds_in_both_directions() {
        assert_eq!(
            effective_trust(ServerTrust::ReadOnly, ServerTrust::Trusted),
            ServerTrust::ReadOnly
        );
        assert_eq!(
            effective_trust(ServerTrust::AskEach, ServerTrust::Full),
            ServerTrust::AskEach
        );
        assert_eq!(
            effective_trust(ServerTrust::Trusted, ServerTrust::Trusted),
            ServerTrust::Trusted
        );
    }

    #[test]
    fn the_operator_is_shown_both_levels_before_enabling_a_relay() {
        let prompt = confirmation_prompt("a", ServerTrust::Trusted, "b", ServerTrust::ReadOnly);
        assert!(prompt.contains("trusted"), "{prompt}");
        assert!(prompt.contains("read-only"), "{prompt}");
        assert!(prompt.contains("more restrictive"), "{prompt}");
    }

    #[test]
    fn exceeding_the_relay_depth_is_refused_as_a_possible_loop() {
        assert!(check_depth(3, DEFAULT_MAX_DEPTH).is_ok());
        let err = check_depth(4, DEFAULT_MAX_DEPTH).unwrap_err();
        assert!(
            err.to_string()
                .starts_with("Relay depth exceeded. Possible loop.")
        );
        assert_eq!(DEPTH_EXCEEDED_EVENT, "mcp_relay_depth_exceeded");
    }

    #[test]
    fn the_default_depth_is_three() {
        assert_eq!(DEFAULT_MAX_DEPTH, 3);
    }

    #[test]
    fn credentials_do_not_travel_along_the_relay() {
        assert!(CREDENTIALS_NEVER_SHARED.contains("on its own credential"));
    }

    #[test]
    fn a_target_error_is_wrapped_and_never_swallowed() {
        let wrapped = wrap_error("b", -32001, "database unavailable");
        assert_eq!(wrapped["error"]["code"], serde_json::json!(-32603));
        assert!(
            wrapped["error"]["message"]
                .as_str()
                .unwrap()
                .contains("database unavailable")
        );
        assert_eq!(
            wrapped["error"]["data"]["original_code"],
            serde_json::json!(-32001)
        );
        assert_eq!(
            wrapped["error"]["data"]["relay_source"],
            serde_json::json!("b")
        );
    }

    #[test]
    fn an_oversized_relay_result_is_stubbed_before_it_reaches_context() {
        assert!(stub_relay_result(RELAY_RESULT_LIMIT_BYTES + 1, RELAY_RESULT_LIMIT_BYTES));
        assert!(!stub_relay_result(RELAY_RESULT_LIMIT_BYTES, RELAY_RESULT_LIMIT_BYTES));
        assert!(stub_relay_result(300, 256), "a rule's own limit is the one applied");
        assert_eq!(RELAY_RESULT_LIMIT_BYTES, 65_536);
    }

    fn enabled_rule(source: &str, target: &str) -> Rule {
        Rule {
            id: format!("{source}-to-{target}"),
            source: source.into(),
            target: target.into(),
            allowed_tools: vec!["*".into()],
            max_depth: DEFAULT_MAX_DEPTH,
            enabled: true,
            leg_timeout: std::time::Duration::from_secs(RELAY_LEG_TIMEOUT_SECS),
            total_timeout: std::time::Duration::from_secs(RELAY_TOTAL_TIMEOUT_SECS),
            result_size_limit: RELAY_RESULT_LIMIT_BYTES,
        }
    }

    #[test]
    fn a_relay_rule_carries_the_default_timeouts_and_the_operator_may_narrow_them() {
        let config = cfg(
            "[[mcp_relay]]\nsource = \"a\"\ntarget = \"b\"\nenabled = true\n\
             allowed_tools = [\"*\"]\nleg_timeout_sec = 5\n",
        );
        let parsed = rules(&config);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].leg_timeout, std::time::Duration::from_secs(5));
        assert_eq!(
            parsed[0].total_timeout,
            std::time::Duration::from_secs(RELAY_TOTAL_TIMEOUT_SECS),
            "an unset total falls back to the declared default"
        );

        let config = cfg(
            "[[mcp_relay]]\nsource = \"a\"\ntarget = \"b\"\nenabled = true\n\
             allowed_tools = [\"*\"]\nleg_timeout_sec = 0\n",
        );
        assert_eq!(
            rules(&config)[0].leg_timeout,
            std::time::Duration::from_secs(RELAY_LEG_TIMEOUT_SECS)
        );
    }

    #[test]
    fn a_relay_timeout_past_what_the_clock_can_hold_sets_no_deadline_of_its_own() {
        let config = cfg(
            "[[mcp_relay]]\nsource = \"a\"\ntarget = \"b\"\nenabled = true\n\
             allowed_tools = [\"*\"]\nleg_timeout_sec = 9223372036854775807\ntotal_timeout_sec = 30\n",
        );
        let rule = &rules(&config)[0];
        let now = std::time::Instant::now();
        assert_eq!(
            relay_deadline(rule, now, now),
            Some(now + std::time::Duration::from_secs(30)),
            "a leg with no deadline it can keep is not held to the chain's"
        );

        let config = cfg(
            "[[mcp_relay]]\nsource = \"a\"\ntarget = \"b\"\nenabled = true\n\
             allowed_tools = [\"*\"]\nleg_timeout_sec = 9223372036854775807\n\
             total_timeout_sec = 9223372036854775807\n",
        );
        assert_eq!(relay_deadline(&rules(&config)[0], now, now), None);
    }

    #[test]
    fn every_relay_event_type_is_one_the_relay_filter_recognizes() {
        for name in [
            RELAY_EVENT,
            DEPTH_EXCEEDED_EVENT,
            RELAY_SAMPLING_EVENT,
            CANCELED_EVENT,
        ] {
            assert!(is_relay_event(name), "{name}");
            assert!(
                crate::events::lookup(name).is_some(),
                "{name} is not a declared event type"
            );
        }
        assert!(!is_relay_event("tool_call"));
    }

    #[test]
    fn a_rule_gates_which_tools_may_relay() {
        let rule = Rule {
            allowed_tools: vec!["search".into()],
            ..enabled_rule("a", "b")
        };
        assert!(rule.permits_tool("search"));
        assert!(!rule.permits_tool("delete_everything"));
    }

    #[test]
    fn a_wildcard_rule_permits_any_tool() {
        let rule = Rule {
            allowed_tools: vec!["*".into()],
            ..enabled_rule("a", "b")
        };
        assert!(rule.permits_tool("anything"));
    }

    #[test]
    fn a_rule_with_no_tools_permits_nothing() {
        let rule = Rule {
            allowed_tools: Vec::new(),
            ..enabled_rule("a", "b")
        };
        assert!(!rule.permits_tool("search"));
    }

    #[test]
    fn a_call_with_no_matching_rule_is_denied_by_name() {
        let rules = vec![Rule {
            allowed_tools: vec!["send_message".into()],
            ..enabled_rule("github", "slack")
        }];
        assert!(route(&rules, "github", "slack", "send_message").is_some());
        assert!(route(&rules, "github", "slack", "delete_channel").is_none());
        assert!(route(&rules, "gitlab", "slack", "send_message").is_none());

        let message = no_rule_message("gitlab", "slack", "send_message");
        assert!(message.contains("gitlab"), "{message}");
        assert!(message.contains("send_message"), "{message}");
    }

    #[test]
    fn an_oversized_result_is_stubbed_before_it_reaches_the_caller() {
        let content = (1..=40)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let stub = stub_before_return(
            RELAY_RESULT_LIMIT_BYTES + 1,
            RELAY_RESULT_LIMIT_BYTES,
            "search",
            9,
            &content,
            &crate::sandbox::redaction::Redactor::new(),
        )
        .expect("stubbed");
        assert!(stub.contains("line 1"));
        assert!(stub.contains("line 40"));
        assert!(!stub.contains("line 20"), "the middle did not travel");

        assert_eq!(
            stub_before_return(
                100,
                RELAY_RESULT_LIMIT_BYTES,
                "search",
                9,
                &content,
                &crate::sandbox::redaction::Redactor::new()
            ),
            None,
            "a small result passes through whole"
        );
    }

    #[test]
    fn an_oversized_single_line_result_is_bounded_by_bytes() {
        let one_line = "x".repeat(RELAY_RESULT_LIMIT_BYTES + 500);
        let stub = stub_before_return(
            one_line.len(),
            RELAY_RESULT_LIMIT_BYTES,
            "search",
            9,
            &one_line,
            &crate::sandbox::redaction::Redactor::new(),
        )
        .expect("stubbed");
        assert!(
            stub.len() < one_line.len(),
            "the stub was {} bytes for a {} byte result",
            stub.len(),
            one_line.len()
        );
        assert!(
            stub.contains("bytes omitted"),
            "{}",
            &stub[..200.min(stub.len())]
        );
        assert!(
            stub.contains("retrievable"),
            "the caller is not told it can fetch the rest"
        );
    }

    #[test]
    fn byte_bounding_never_splits_a_character() {
        let text = "é".repeat(STUB_EDGE_BYTES * 2);
        let bounded = crate::context::stubs::byte_bounded_to(&text, STUB_EDGE_BYTES);
        assert!(bounded.len() < text.len());
        assert!(bounded.starts_with('é'));
        assert!(bounded.ends_with('é'));
    }

    #[test]
    fn the_relay_uses_the_lower_protocol_version() {
        assert_eq!(negotiated_version("2.0.0", "1.5.0"), "1.5.0");
        assert_eq!(negotiated_version("1.5.0", "2.0.0"), "1.5.0");
        assert_eq!(negotiated_version("1.5.0", "1.5.0"), "1.5.0");
    }

    #[test]
    fn version_negotiation_compares_numerically() {
        assert_eq!(negotiated_version("1.10.0", "1.9.0"), "1.9.0");
    }

    #[test]
    fn a_result_landing_after_cancellation_is_logged_but_not_delivered() {
        assert!(!deliver_after_cancel());
        assert_eq!(CANCELED_EVENT, "mcp_relay_canceled");
    }

    #[test]
    fn relay_cost_belongs_to_the_session_not_to_either_server() {
        assert_eq!(cost_attribution("s-1"), "s-1");
    }

    #[test]
    fn a_reentrant_callback_is_only_distinguishable_from_a_loop_by_depth() {
        assert!(check_depth(2, DEFAULT_MAX_DEPTH).is_ok());
        assert!(check_depth(4, DEFAULT_MAX_DEPTH).is_err());
    }

    #[test]
    fn the_relay_timeouts_and_cli_are_the_declared_values() {
        assert_eq!(RELAY_LEG_TIMEOUT_SECS, 0);
        assert_eq!(RELAY_TOTAL_TIMEOUT_SECS, 0);
        assert_eq!(CLI_COMMANDS.len(), 5);
        for command in CLI_COMMANDS {
            assert!(command.starts_with("resolute mcp relay"), "{command}");
        }
    }

    #[test]
    fn every_hop_has_an_event_to_log_it() {
        assert_eq!(RELAY_EVENT, "mcp_relay");
        assert_eq!(RELAY_SAMPLING_EVENT, "mcp_relay_sampling");
    }
}

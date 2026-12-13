pub const MESSAGE_EVENT: &str = "agent_message";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageType {
    Question,
    Status,
    Result,
    Delegation,
}

impl MessageType {
    pub fn as_str(self) -> &'static str {
        match self {
            MessageType::Question => "question",
            MessageType::Status => "status",
            MessageType::Result => "result",
            MessageType::Delegation => "delegation",
        }
    }

    pub fn parse(raw: &str) -> Option<MessageType> {
        Some(match raw {
            "question" => MessageType::Question,
            "status" => MessageType::Status,
            "result" => MessageType::Result,
            "delegation" => MessageType::Delegation,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ApprovalKind { Individual, Session, Standing, Policy }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageApproval {
    kind: ApprovalKind,
    by: String,
    scope: Option<String>,
}

impl MessageApproval {
    pub(crate) fn recorded(events: &[crate::events::Event], call: &str) -> Option<Self> {
        let boundary = events.iter().rposition(|event| event.event_type == "tool_call" && event.payload.get("call_id").and_then(serde_json::Value::as_str) == Some(call))?;
        if events[boundary].payload.get("tool").and_then(serde_json::Value::as_str) != Some("SendMessage") { return None; }
        let event = events[boundary + 1..].iter().rev().find(|event| event.event_type == "perm_grant" && event.payload.get("call_id").and_then(serde_json::Value::as_str) == Some(call) && event.payload.get("tool").and_then(serde_json::Value::as_str) == Some("SendMessage"))?;
        let kind = match event.payload.get("decision")?.as_str()? {
            "granted" => ApprovalKind::Individual,
            "granted_session" | "granted_session_held" => ApprovalKind::Session,
            "granted_standing" | "granted_always" => ApprovalKind::Standing,
            "not_asked" => ApprovalKind::Policy,
            _ => return None,
        };
        let by = crate::cli::ui::sanitize::strip_control(event.payload.get("operator").and_then(serde_json::Value::as_str).unwrap_or("an unnamed client")).chars().take(256).collect();
        let scope = event.payload.get("scope").and_then(serde_json::Value::as_str).map(|scope| crate::cli::ui::sanitize::strip_control(scope).chars().take(4096).collect());
        Some(Self { kind, by, scope })
    }

    pub(crate) fn value(&self) -> serde_json::Value {
        serde_json::json!({"kind":match self.kind { ApprovalKind::Individual => "individual", ApprovalKind::Session => "session", ApprovalKind::Standing => "standing", ApprovalKind::Policy => "policy" },"by":self.by,"scope":self.scope})
    }

    pub(crate) fn from_value(value: &serde_json::Value) -> Option<Self> {
        let kind = match value["kind"].as_str()? { "individual" => ApprovalKind::Individual, "session" => ApprovalKind::Session, "standing" => ApprovalKind::Standing, "policy" => ApprovalKind::Policy, _ => return None };
        let by = value["by"].as_str()?;
        if by.len() > 1024 { return None; }
        let scope = match value.get("scope") { None | Some(serde_json::Value::Null) => None, Some(value) => Some(value.as_str()?.to_string()) };
        if scope.as_ref().is_some_and(|scope| scope.len() > 16384) { return None; }
        Some(Self { kind, by:crate::cli::ui::sanitize::strip_control(by), scope })
    }

    fn description(&self) -> String {
        match self.kind {
            ApprovalKind::Individual => format!("individual permission from {}", self.by),
            ApprovalKind::Session => format!("session grant from {}", self.by),
            ApprovalKind::Standing => format!("standing grant from {}", self.by),
            ApprovalKind::Policy => format!("policy {}; no individual permission", self.scope.as_deref().unwrap_or("not recorded")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub from: String,
    pub to: String,
    pub message_type: MessageType,
    pub content: String,
    pub priority: i64,
    pub sent_from_session: Option<String>,
    pub platform_origin: bool,
    pub approval: Option<MessageApproval>,
}

impl Message {
    pub fn sender_label(&self) -> String {
        if self.from == super::team::OPERATOR && let Some(session) = &self.sent_from_session {
            format!("model in session {session} ({})", self.approval.as_ref().map(MessageApproval::description).unwrap_or_else(|| "permission source not recorded".into()))
        } else { self.from.clone() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivery {
    Synchronous,
    Queued,
    Refused { reason: String },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Directory {
    teams: Vec<(String, String)>,
    grants: Vec<(String, String)>,
}

impl Directory {
    pub fn new() -> Directory {
        Directory::default()
    }

    pub fn join(&mut self, agent: &str, team: &str) {
        if !self.teams.iter().any(|(a, t)| a == agent && t == team) {
            self.teams.push((agent.to_string(), team.to_string()));
        }
    }

    pub fn grant(&mut self, from: &str, to: &str) {
        if !self.grants.iter().any(|(f, t)| f == from && t == to) {
            self.grants.push((from.to_string(), to.to_string()));
        }
    }

    pub fn teams_of(&self, agent: &str) -> Vec<&str> {
        self.teams
            .iter()
            .filter(|(a, _)| a == agent)
            .map(|(_, t)| t.as_str())
            .collect()
    }

    pub fn share_a_team(&self, first: &str, second: &str) -> bool {
        let theirs = self.teams_of(second);
        self.teams_of(first).iter().any(|t| theirs.contains(t))
    }

    pub fn may_message(&self, from: &str, to: &str) -> bool {
        if from == to {
            return true;
        }
        self.share_a_team(from, to) || self.grants.iter().any(|(f, t)| f == from && t == to)
    }
}

pub fn refusal(from: &str, to: &str) -> String {
    format!(
        "Agent `{from}` may not message `{to}`: different teams and no explicit grant. The operator can review shared team membership or deliberately run `resolute agent access grant {from} --can-message {to}` on the daemon host. The agent must not route around this access rule."
    )
}

pub fn deliver(directory: &Directory, message: &Message, recipient_active: bool) -> Delivery {
    if !directory.may_message(&message.from, &message.to) {
        return Delivery::Refused {
            reason: refusal(&message.from, &message.to),
        };
    }
    if recipient_active {
        Delivery::Synchronous
    } else {
        Delivery::Queued
    }
}

pub const BUS_IS_LOCAL: &str = "The message bus is the event log. A message is an event in both agents' logs; nothing is \
     serialized to a network and no broker is involved.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_approval_records_the_actual_decision_without_requiring_a_scope() {
        let event = |seq, kind, payload:serde_json::Value| crate::events::Event::new(seq, "t", "s_source", kind, payload.as_object().unwrap().clone());
        for (decision, expected) in [("granted", "individual"), ("granted_session", "session"), ("granted_session_held", "session"), ("granted_standing", "standing"), ("granted_always", "standing"), ("not_asked", "policy")] {
            let events = [event(0,"tool_call",serde_json::json!({"call_id":"c1","tool":"SendMessage"})),event(1,"perm_grant",serde_json::json!({"call_id":"c1","tool":"SendMessage","decision":decision,"operator":"local terminal"}))];
            let approval = MessageApproval::recorded(&events,"c1").unwrap();
            assert_eq!(approval.value()["kind"], expected);
            assert_eq!(MessageApproval::from_value(&approval.value()), Some(approval));
        }
    }

    #[test]
    fn a_repeated_model_call_does_not_inherit_an_earlier_permission() {
        let event = |seq, kind, payload:serde_json::Value| crate::events::Event::new(seq, "t", "s_source", kind, payload.as_object().unwrap().clone());
        let events = [event(0,"tool_call",serde_json::json!({"call_id":"c1","tool":"SendMessage"})),event(1,"perm_grant",serde_json::json!({"call_id":"c1","tool":"SendMessage","decision":"granted","operator":"local terminal"})),event(2,"tool_call",serde_json::json!({"call_id":"c1","tool":"SendMessage"}))];
        assert!(MessageApproval::recorded(&events,"c1").is_none());
    }


    fn message(from: &str, to: &str) -> Message {
        Message { approval: None,
            from: from.to_string(),
            to: to.to_string(),
            message_type: MessageType::Question,
            content: "is the parser done?".into(),
            priority: 0,
            platform_origin: false, sent_from_session: None,
        }
    }

    fn directory() -> Directory {
        let mut d = Directory::new();
        d.join("scout", "research");
        d.join("analyst", "research");
        d.join("auditor", "compliance");
        d
    }

    #[test]
    fn the_four_message_types_round_trip() {
        for kind in [
            MessageType::Question,
            MessageType::Status,
            MessageType::Result,
            MessageType::Delegation,
        ] {
            assert_eq!(MessageType::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(MessageType::parse("gossip"), None);
    }

    #[test]
    fn a_question_and_a_delegation_both_expect_a_result() {
        use super::super::bus::{ExpectedResponse, expected_response};
        for kind in [MessageType::Question, MessageType::Delegation] {
            assert_eq!(
                expected_response(kind),
                ExpectedResponse::Result,
                "{kind:?}"
            );
        }
        for kind in [MessageType::Status, MessageType::Result] {
            assert_eq!(expected_response(kind), ExpectedResponse::None, "{kind:?}");
        }
    }

    #[test]
    fn teammates_may_message_each_other_by_default() {
        assert!(directory().may_message("scout", "analyst"));
    }

    #[test]
    fn cross_team_needs_an_explicit_grant() {
        let mut d = directory();
        assert!(!d.may_message("scout", "auditor"));
        d.grant("scout", "auditor");
        assert!(d.may_message("scout", "auditor"));
    }

    #[test]
    fn a_grant_is_one_directional() {
        let mut d = directory();
        d.grant("scout", "auditor");
        assert!(d.may_message("scout", "auditor"));
        assert!(!d.may_message("auditor", "scout"));
    }

    #[test]
    fn an_agent_with_no_team_can_message_nobody_without_a_grant() {
        let d = directory();
        assert!(!d.may_message("stranger", "scout"));
        assert!(!d.may_message("scout", "stranger"));
    }

    #[test]
    fn an_agent_may_always_message_itself() {
        assert!(directory().may_message("scout", "scout"));
    }

    #[test]
    fn a_second_team_adds_reach_without_removing_any() {
        let mut d = directory();
        d.join("analyst", "compliance");
        assert_eq!(d.teams_of("analyst"), vec!["research", "compliance"]);
        assert!(d.may_message("scout", "analyst"));
        assert!(d.may_message("analyst", "auditor"));
    }

    #[test]
    fn a_directory_rebuilt_without_the_shared_team_ends_the_reach() {
        let mut d = Directory::new();
        d.join("scout", "research");
        d.join("auditor", "compliance");
        assert!(!d.may_message("scout", "analyst"));
        d.join("analyst", "research");
        assert!(d.may_message("scout", "analyst"));
    }

    #[test]
    fn one_shared_team_out_of_several_is_enough() {
        let mut d = directory();
        d.join("scout", "compliance");
        assert!(d.share_a_team("scout", "auditor"));
        assert!(d.may_message("scout", "auditor"));
    }

    #[test]
    fn joining_the_same_team_twice_is_one_membership() {
        let mut d = directory();
        d.join("scout", "research");
        assert_eq!(d.teams_of("scout"), vec!["research"]);
    }

    #[test]
    fn an_active_recipient_gets_the_message_synchronously() {
        assert_eq!(
            deliver(&directory(), &message("scout", "analyst"), true),
            Delivery::Synchronous
        );
    }

    #[test]
    fn a_sleeping_recipient_queues_rather_than_being_woken_by_the_bus() {
        assert_eq!(
            deliver(&directory(), &message("scout", "analyst"), false),
            Delivery::Queued
        );
    }

    #[test]
    fn an_ungranted_cross_team_message_is_refused_with_a_reason() {
        let Delivery::Refused { reason } =
            deliver(&directory(), &message("scout", "auditor"), true)
        else {
            panic!("should refuse");
        };
        assert!(reason.contains("scout"), "{reason}");
        assert!(reason.contains("auditor"), "{reason}");
        assert!(reason.contains("explicit grant"), "{reason}");
    }

    #[test]
    fn access_control_is_checked_before_activity() {
        for active in [true, false] {
            assert!(matches!(
                deliver(&directory(), &message("scout", "auditor"), active),
                Delivery::Refused { .. }
            ));
        }
    }

    #[test]
    fn the_bus_stays_on_the_machine() {
        assert!(BUS_IS_LOCAL.contains("event log"));
        assert!(BUS_IS_LOCAL.contains("no broker is involved"));
        assert_eq!(MESSAGE_EVENT, "agent_message");
    }
}

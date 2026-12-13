use serde_json::{Map, Value, json};

pub const METHOD: &str = "elicitation/create";

pub const ELICITATION_EVENT: &str = "mcp_elicitation";

pub const DEFAULT_TIMEOUT_SECS: u64 = 300;

pub const ACTION_ACCEPT: &str = "accept";
pub const ACTION_DECLINE: &str = "decline";
pub const ACTION_CANCEL: &str = "cancel";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Inbound,
    Outbound,
}

impl Direction {
    pub fn as_str(self) -> &'static str {
        match self {
            Direction::Inbound => "inbound",
            Direction::Outbound => "outbound",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Answered,
    Declined,
    TimedOut,
    NoRecipient,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Answered => "answered",
            Outcome::Declined => "declined",
            Outcome::TimedOut => "timeout",
            Outcome::NoRecipient => "no_recipient",
        }
    }

    pub fn action(self) -> &'static str {
        match self {
            Outcome::Answered => ACTION_ACCEPT,
            Outcome::Declined => ACTION_DECLINE,
            Outcome::TimedOut | Outcome::NoRecipient => ACTION_CANCEL,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settled {
    pub direction: Direction,
    pub peer: String,
    pub message: String,
    pub outcome: Outcome,
    pub duration_ms: u64,
}

impl Settled {
    pub fn payload(&self) -> Map<String, Value> {
        let mut out = Map::new();
        out.insert("direction".into(), json!(self.direction.as_str()));
        out.insert("peer".into(), json!(self.peer));
        out.insert("message".into(), json!(self.message));
        out.insert("outcome".into(), json!(self.outcome.as_str()));
        out.insert("duration_ms".into(), json!(self.duration_ms));
        out
    }
}

pub trait Prompter {
    fn elicit(&mut self, peer: &str, message: &str, schema: &Value) -> Result<Value, Outcome>;

    fn announce(&mut self, peer: &str, text: &str) {
        let _ = (peer, text);
    }
}

pub struct Handler<'a> {
    pub to: Option<&'a mut dyn Prompter>,
    pub settled: Vec<Settled>,
}

impl Handler<'_> {
    pub fn announce(&mut self, peer: &str, text: &str) {
        if let Some(prompter) = self.to.as_deref_mut() {
            prompter.announce(peer, text);
        }
    }

    pub fn serve(&mut self, peer: &str, params: &Value) -> (Outcome, Value) {
        let started = std::time::Instant::now();
        let message = params
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let schema = params
            .get("requestedSchema")
            .cloned()
            .unwrap_or(Value::Null);
        let (outcome, content) = match self.to.as_deref_mut() {
            Some(prompter) => match prompter.elicit(peer, &message, &schema) {
                Ok(content) => (Outcome::Answered, content),
                Err(outcome) => (outcome, Value::Null),
            },
            None => (Outcome::NoRecipient, Value::Null),
        };
        self.settled.push(Settled {
            direction: Direction::Inbound,
            peer: peer.to_string(),
            message,
            outcome,
            duration_ms: started.elapsed().as_millis() as u64,
        });
        (outcome, content)
    }
}

pub fn is_elicitation_request(message: &Value) -> Option<(u64, Value)> {
    if message.get("method").and_then(Value::as_str) != Some(METHOD) {
        return None;
    }
    let id = message.get("id").and_then(Value::as_u64)?;
    Some((id, message.get("params").cloned().unwrap_or(Value::Null)))
}

pub fn reply_for(id: u64, outcome: Outcome, content: Value) -> Value {
    let mut result = Map::new();
    result.insert("action".into(), json!(outcome.action()));
    if outcome == Outcome::Answered {
        result.insert(
            "content".into(),
            if content.is_null() {
                json!({})
            } else {
                content
            },
        );
    }
    json!({"jsonrpc": "2.0", "id": id, "result": Value::Object(result)})
}

pub trait Route: Send + Sync {
    fn elicit_remote(&self, message: &str, schema: &Value) -> (Outcome, Value);
}

pub fn is_client_answer(line: &str) -> Option<(u64, Value)> {
    let value: Value = serde_json::from_str(line.trim()).ok()?;
    let object = value.as_object()?;
    if object.contains_key("method") {
        return None;
    }
    if !object.contains_key("result") && !object.contains_key("error") {
        return None;
    }
    let id = object.get("id").and_then(Value::as_u64)?;
    Some((id, value))
}

pub fn read_client_answer(answer: &Value) -> (Outcome, Value) {
    let Some(result) = answer.get("result") else {
        return (Outcome::TimedOut, Value::Null);
    };
    match result.get("action").and_then(Value::as_str) {
        Some(ACTION_ACCEPT) => (
            Outcome::Answered,
            result.get("content").cloned().unwrap_or(Value::Null),
        ),
        Some(ACTION_DECLINE) => (Outcome::Declined, Value::Null),
        _ => (Outcome::TimedOut, Value::Null),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_timeout_is_five_minutes() {
        assert_eq!(DEFAULT_TIMEOUT_SECS, 300);
    }

    #[test]
    fn a_request_is_recognized_by_method_and_id() {
        let request = json!({
            "jsonrpc": "2.0", "id": 9, "method": METHOD,
            "params": {"message": "Which branch?"},
        });
        assert_eq!(is_elicitation_request(&request).map(|(id, _)| id), Some(9));
        assert!(is_elicitation_request(&json!({"jsonrpc": "2.0", "method": METHOD})).is_none());
        assert!(
            is_elicitation_request(&json!({"jsonrpc": "2.0", "id": 9, "result": {}})).is_none()
        );
    }

    #[test]
    fn an_expiry_and_an_absent_recipient_both_answer_cancel() {
        assert_eq!(Outcome::TimedOut.action(), ACTION_CANCEL);
        assert_eq!(Outcome::NoRecipient.action(), ACTION_CANCEL);
        assert_ne!(Outcome::TimedOut.as_str(), Outcome::NoRecipient.as_str());
        assert_eq!(Outcome::Declined.action(), ACTION_DECLINE);
        assert_eq!(Outcome::Answered.action(), ACTION_ACCEPT);
    }

    #[test]
    fn only_an_accepted_reply_carries_content() {
        let accepted = reply_for(4, Outcome::Answered, json!({"branch": "main"}));
        assert_eq!(accepted["result"]["action"], "accept");
        assert_eq!(accepted["result"]["content"]["branch"], "main");
        let canceled = reply_for(4, Outcome::TimedOut, Value::Null);
        assert_eq!(canceled["result"]["action"], "cancel");
        assert!(canceled["result"].get("content").is_none());
    }

    struct Scripted(Result<Value, Outcome>);

    impl Prompter for Scripted {
        fn elicit(
            &mut self,
            _peer: &str,
            _message: &str,
            _schema: &Value,
        ) -> Result<Value, Outcome> {
            self.0.clone()
        }
    }

    #[test]
    fn a_clients_answer_is_told_apart_from_a_clients_request() {
        let (id, _) = is_client_answer(r#"{"jsonrpc":"2.0","id":3,"result":{"action":"accept"}}"#)
            .expect("a response with an id and a result is an answer");
        assert_eq!(id, 3);
        assert!(is_client_answer(r#"{"jsonrpc":"2.0","id":3,"method":"tool.list"}"#).is_none());
        assert!(is_client_answer(r#"{"jsonrpc":"2.0","method":"ping"}"#).is_none());
        assert!(is_client_answer("hello").is_none());
    }

    #[test]
    fn only_an_explicit_accept_is_read_as_an_answer() {
        let accepted = serde_json::json!({
            "result": {"action": "accept", "content": {"branch": "main"}}
        });
        assert_eq!(
            read_client_answer(&accepted),
            (Outcome::Answered, serde_json::json!({"branch": "main"}))
        );
        let declined = serde_json::json!({"result": {"action": "decline"}});
        assert_eq!(read_client_answer(&declined).0, Outcome::Declined);
        for other in [
            serde_json::json!({"error": {"code": -32000, "message": "no"}}),
            serde_json::json!({"result": {"action": "cancel"}}),
            serde_json::json!({"result": {"action": "maybe"}}),
            serde_json::json!({"result": {}}),
        ] {
            assert_ne!(
                read_client_answer(&other).0,
                Outcome::Answered,
                "a non-answer was read as an answer: {other}"
            );
        }
    }

    #[test]
    fn a_session_with_nobody_to_ask_still_answers() {
        let mut handler = Handler {
            to: None,
            settled: Vec::new(),
        };
        let (outcome, _) = handler.serve("github", &json!({"message": "Which branch?"}));
        assert_eq!(outcome, Outcome::NoRecipient);
        assert_eq!(handler.settled.len(), 1);
        assert_eq!(handler.settled[0].direction, Direction::Inbound);
        assert_eq!(handler.settled[0].message, "Which branch?");
    }

    #[test]
    fn the_answer_is_not_written_into_the_payload() {
        let mut handler = Handler {
            to: Some(&mut Scripted(Ok(json!({"token": "tk-live-4451"})))),
            settled: Vec::new(),
        };
        let (outcome, content) = handler.serve("github", &json!({"message": "Your key?"}));
        assert_eq!(outcome, Outcome::Answered);
        assert_eq!(content["token"], "tk-live-4451");
        let payload = handler.settled[0].payload();
        let written = serde_json::to_string(&payload).unwrap();
        assert!(
            !written.contains("tk-live-4451"),
            "the answer reached the event payload: {written}"
        );
        assert_eq!(payload["outcome"], "answered");
        assert_eq!(payload["peer"], "github");
        assert_eq!(payload["direction"], "inbound");
    }
}

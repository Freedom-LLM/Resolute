pub(crate) mod auth;
pub mod chain;
pub mod clock;
pub mod log;
pub mod schema;

use std::collections::BTreeSet;

use serde_json::{Map, Value};

pub use schema::{EVENT_TYPE_COUNT, EVENT_TYPES};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayloadTy {
    Str,
    Int,
    Bool,
    NullableBool,
    Object,
    Array,
    Float,
    Free,
}

impl PayloadTy {
    fn accepts(&self, value: &Value) -> bool {
        match self {
            PayloadTy::Str => value.is_string(),
            PayloadTy::Int => value.is_i64() || value.is_u64(),
            PayloadTy::Bool => value.is_boolean(),
            PayloadTy::NullableBool => value.is_boolean() || value.is_null(),
            PayloadTy::Object => value.is_object(),
            PayloadTy::Array => value.is_array(),
            PayloadTy::Float => value.is_number(),
            PayloadTy::Free => true,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            PayloadTy::Str => "string",
            PayloadTy::Int => "int",
            PayloadTy::Bool => "bool",
            PayloadTy::NullableBool => "bool or null",
            PayloadTy::Object => "object",
            PayloadTy::Array => "array",
            PayloadTy::Float => "number",
            PayloadTy::Free => "any",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FieldSchema {
    pub name: &'static str,
    pub ty: PayloadTy,
    pub required: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct TypeSchema {
    pub name: &'static str,
    pub category: &'static str,
    pub fields: &'static [FieldSchema],
}

impl TypeSchema {
    pub fn field(&self, name: &str) -> Option<&'static FieldSchema> {
        self.fields.iter().find(|f| f.name == name)
    }

    pub fn may_spill(&self) -> bool {
        self.field("storage").is_some()
    }
}

pub fn call_of<'a>(events: &'a [Event], result: &Event) -> Option<&'a Event> {
    let call_id = result.payload.get("call_id").and_then(Value::as_str)?;
    events
        .iter()
        .filter(|e| {
            e.event_type == "tool_call"
                && e.seq < result.seq
                && e.payload.get("call_id").and_then(Value::as_str) == Some(call_id)
        })
        .max_by_key(|e| e.seq)
}

pub fn is_a_running_stub(event: &Event) -> bool {
    event.event_type == "tool_result"
        && event.payload.get("success").is_some_and(Value::is_null)
        && event.payload.get("result").and_then(|result| result.get("status")).and_then(Value::as_str) == Some("running")
}

pub fn result_of<'a>(events: &'a [Event], call: &Event) -> Option<&'a Event> {
    let call_id = call.payload.get("call_id").and_then(Value::as_str)?;
    let asked_again = events
        .iter()
        .filter(|e| {
            e.event_type == "tool_call"
                && e.seq > call.seq
                && e.payload.get("call_id").and_then(Value::as_str) == Some(call_id)
        })
        .map(|e| e.seq)
        .min()
        .unwrap_or(u64::MAX);
    events
        .iter()
        .filter(|e| {
            e.event_type == "tool_result"
                && !is_a_running_stub(e)
                && e.seq > call.seq
                && e.seq < asked_again
                && e.payload.get("call_id").and_then(Value::as_str) == Some(call_id)
        })
        .min_by_key(|e| e.seq)
}

pub fn lookup(name: &str) -> Option<&'static TypeSchema> {
    EVENT_TYPES.iter().find(|t| t.name == name)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Context {
    pub model_id: Option<String>,
    pub license_class: Option<LicenseClass>,
    pub action_class: Option<ActionClass>,
    pub gate: Option<String>,
    pub rebel_mode_bypass: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LicenseClass {
    Own,
    PermissiveReviewed,
    Restricted,
    Proprietary,
}

impl LicenseClass {
    pub fn as_str(self) -> &'static str {
        match self {
            LicenseClass::Own => "own",
            LicenseClass::PermissiveReviewed => "permissive-reviewed",
            LicenseClass::Restricted => "restricted",
            LicenseClass::Proprietary => "proprietary",
        }
    }

    pub fn parse(raw: &str) -> Option<LicenseClass> {
        Some(match raw {
            "own" => LicenseClass::Own,
            "permissive-reviewed" => LicenseClass::PermissiveReviewed,
            "restricted" => LicenseClass::Restricted,
            "proprietary" => LicenseClass::Proprietary,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionClass {
    Evidence,
    Verification,
    Write,
    Neutral,
}

pub const ALL_ACTION_CLASSES: [ActionClass; 4] = [
    ActionClass::Evidence,
    ActionClass::Verification,
    ActionClass::Write,
    ActionClass::Neutral,
];

impl ActionClass {
    pub fn as_str(self) -> &'static str {
        match self {
            ActionClass::Evidence => "evidence",
            ActionClass::Verification => "verification",
            ActionClass::Write => "write",
            ActionClass::Neutral => "neutral",
        }
    }

    pub fn parse(raw: &str) -> Option<ActionClass> {
        Some(match raw {
            "evidence" => ActionClass::Evidence,
            "verification" => ActionClass::Verification,
            "write" => ActionClass::Write,
            "neutral" => ActionClass::Neutral,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub seq: u64,
    pub ts: String,
    pub ts_ms: Option<u64>,
    pub session: String,
    pub event_type: String,
    pub context: Context,
    pub payload: Map<String, Value>,
}

impl Event {
    pub fn new(
        seq: u64,
        ts: impl Into<String>,
        session: impl Into<String>,
        event_type: impl Into<String>,
        payload: Map<String, Value>,
    ) -> Event {
        Event {
            seq,
            ts: ts.into(),
            ts_ms: None,
            session: session.into(),
            event_type: event_type.into(),
            context: Context::default(),
            payload,
        }
    }

    pub fn schema(&self) -> Option<&'static TypeSchema> {
        lookup(&self.event_type)
    }

    pub fn to_json(&self) -> String {
        let mut out = Map::new();
        out.insert("seq".into(), Value::from(self.seq));
        out.insert("ts".into(), Value::from(self.ts.clone()));
        if let Some(ts_ms) = self.ts_ms {
            out.insert("ts_ms".into(), Value::from(ts_ms));
        }
        out.insert("session".into(), Value::from(self.session.clone()));
        out.insert("type".into(), Value::from(self.event_type.clone()));

        if let Some(model_id) = &self.context.model_id {
            out.insert("model_id".into(), Value::from(model_id.clone()));
        }
        if let Some(license) = self.context.license_class {
            out.insert("license_class".into(), Value::from(license.as_str()));
        }
        if let Some(action) = self.context.action_class {
            out.insert("action_class".into(), Value::from(action.as_str()));
        }
        if let Some(gate) = &self.context.gate {
            out.insert("gate".into(), Value::from(gate.clone()));
        }
        if self.context.rebel_mode_bypass {
            out.insert(crate::sandbox::rebel::BYPASS_FLAG.into(), Value::from(true));
        }

        out.insert("payload".into(), Value::Object(self.payload.clone()));
        Value::Object(out).to_string()
    }

    pub fn from_json(line: &str) -> Result<Event, ParseError> {
        let value: Value = serde_json::from_str(line).map_err(|err| ParseError::Malformed {
            reason: err.to_string(),
        })?;
        let obj = value.as_object().ok_or(ParseError::NotAnObject)?;

        let seq = obj
            .get("seq")
            .and_then(Value::as_u64)
            .ok_or(ParseError::MissingField { field: "seq" })?;
        let ts = obj
            .get("ts")
            .and_then(Value::as_str)
            .ok_or(ParseError::MissingField { field: "ts" })?
            .to_string();
        let ts_ms = match obj.get("ts_ms") {
            None => None,
            Some(value) => Some(value.as_u64().ok_or_else(|| ParseError::Malformed { reason: "ts_ms is not a whole number of milliseconds".to_string() })?),
        };
        let session = obj
            .get("session")
            .and_then(Value::as_str)
            .ok_or(ParseError::MissingField { field: "session" })?
            .to_string();
        let event_type = obj
            .get("type")
            .and_then(Value::as_str)
            .ok_or(ParseError::MissingField { field: "type" })?
            .to_string();
        let payload = obj
            .get("payload")
            .and_then(Value::as_object)
            .cloned()
            .ok_or(ParseError::MissingField { field: "payload" })?;

        let context = Context {
            model_id: obj
                .get("model_id")
                .and_then(Value::as_str)
                .map(str::to_string),
            license_class: obj
                .get("license_class")
                .and_then(Value::as_str)
                .and_then(LicenseClass::parse),
            action_class: obj
                .get("action_class")
                .and_then(Value::as_str)
                .and_then(ActionClass::parse),
            gate: obj.get("gate").and_then(Value::as_str).map(str::to_string),
            rebel_mode_bypass: obj
                .get(crate::sandbox::rebel::BYPASS_FLAG)
                .and_then(Value::as_bool)
                .unwrap_or(false),
        };

        Ok(Event {
            seq,
            ts,
            ts_ms,
            session,
            event_type,
            context,
            payload,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseError {
    Malformed { reason: String },
    NotAnObject,
    MissingField { field: &'static str },
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::Malformed { reason } => write!(f, "not valid JSON: {reason}"),
            ParseError::NotAnObject => write!(f, "event record is not a JSON object"),
            ParseError::MissingField { field } => {
                write!(
                    f,
                    "event record is missing the required envelope field '{field}'"
                )
            }
        }
    }
}

impl std::error::Error for ParseError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValidationError {
    UnknownType {
        event_type: String,
    },
    MissingRequired {
        event_type: String,
        field: &'static str,
    },
    UnknownField {
        event_type: String,
        field: String,
    },
    WrongType {
        event_type: String,
        field: &'static str,
        expected: &'static str,
        found: &'static str,
    },
    SpilledWithoutHash {
        event_type: String,
    },
    TsMsDisagrees {
        ts: String,
        ts_ms: u64,
    },
    BadStorageValue {
        event_type: String,
        found: String,
    },
    BadOverrideRoute {
        found: String,
    },
    ResponseWithoutOperator {
        route: String,
    },
    OperatorWithoutResponse,
    OverrideRouteUnrecorded,
    BadOperatorResponse {
        found: String,
    },
}

fn quoted(names: &[&str]) -> String {
    names
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(", ")
}

impl std::fmt::Display for ValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let said = match self {
            ValidationError::UnknownType { event_type } => {
                format!(
                    "'{event_type}' is not one of the {EVENT_TYPE_COUNT} event types"
                )
            }
            ValidationError::MissingRequired { event_type, field } => format!(
                "{event_type} requires payload field '{field}', which is absent"
            ),
            ValidationError::UnknownField { event_type, field } => format!(
                "{event_type} has no payload field '{field}'. The daemon is the only \
                 writer, so this is a daemon bug rather than bad input."
            ),
            ValidationError::WrongType {
                event_type,
                field,
                expected,
                found,
            } => format!(
                "{event_type} payload field '{field}' should be {expected}, found {found}"
            ),
            ValidationError::TsMsDisagrees { ts, ts_ms } => format!(
                "ts_ms {ts_ms} does not fall within the second {ts} names; an event's millisecond time places it within its own second"
            ),
            ValidationError::SpilledWithoutHash { event_type } => format!(
                "{event_type} payload says storage = \"spilled\" but carries no \
                 blob_hash, so the content could never be found again"
            ),
            ValidationError::BadStorageValue { event_type, found } => format!(
                "{event_type} payload storage must be \"inline\" or \"spilled\", found \
                 \"{found}\""
            ),
            ValidationError::BadOverrideRoute { found } => format!(
                "catastrophic_override payload route must be one of {}, found \"{found}\"",
                quoted(&crate::sandbox::catastrophic::Route::ALL)
            ),
            ValidationError::ResponseWithoutOperator { route } => format!(
                "catastrophic_override took the \"{route}\" route, which prompts nobody, \
                 so it must not record an operator_response"
            ),
            ValidationError::OperatorWithoutResponse => format!(
                "catastrophic_override took the \"{}\" route, so it must record what the \
                 operator answered",
                crate::sandbox::catastrophic::Route::TypeBack { approved: true }.as_str()
            ),
            ValidationError::OverrideRouteUnrecorded => "catastrophic_override records an \
                operator_response but no route, so it cannot say whether a human was asked or \
                the command was let through without one. The answer it carries cannot be \
                attributed to anybody."
                .to_string(),
            ValidationError::BadOperatorResponse { found } => format!(
                "catastrophic_override payload operator_response must be one of {}, \
                 found \"{found}\"",
                quoted(&crate::sandbox::catastrophic::OPERATOR_ANSWERS)
            ),
        };
        f.write_str(&crate::cli::ui::sanitize::for_display(&said))
    }
}

impl std::error::Error for ValidationError {}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(n) => {
            if n.is_f64() {
                "number"
            } else {
                "int"
            }
        }
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

pub fn validate(event: &Event) -> Result<(), ValidationError> {
    let Some(schema) = lookup(&event.event_type) else {
        return Err(ValidationError::UnknownType {
            event_type: event.event_type.clone(),
        });
    };

    if let Some(ts_ms) = event.ts_ms {
        let second = clock::epoch_from_iso8601(&event.ts).and_then(|secs| u64::try_from(secs).ok());
        if second != Some(ts_ms / 1000) {
            return Err(ValidationError::TsMsDisagrees { ts: event.ts.clone(), ts_ms });
        }
    }

    if event.event_type == crate::sandbox::catastrophic::OVERRIDE_EVENT {
        let response = event
            .payload
            .get(crate::sandbox::catastrophic::OPERATOR_RESPONSE)
            .and_then(Value::as_str);
        if let Some(answer) = response
            && !crate::sandbox::catastrophic::OPERATOR_ANSWERS.contains(&answer)
        {
            return Err(ValidationError::BadOperatorResponse {
                found: answer.to_string(),
            });
        }
        let answered = response.is_some();
        match event.payload.get(crate::sandbox::catastrophic::ROUTE) {
            None if answered => return Err(ValidationError::OverrideRouteUnrecorded),
            Some(Value::String(route)) => {
                if !crate::sandbox::catastrophic::Route::ALL.contains(&route.as_str()) {
                    return Err(ValidationError::BadOverrideRoute {
                        found: route.clone(),
                    });
                }
                let prompted = route
                    == crate::sandbox::catastrophic::Route::TypeBack { approved: true }.as_str();
                match (prompted, answered) {
                    (true, false) => return Err(ValidationError::OperatorWithoutResponse),
                    (false, true) => {
                        return Err(ValidationError::ResponseWithoutOperator {
                            route: route.clone(),
                        });
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    for field in schema.fields {
        match event.payload.get(field.name) {
            None => {
                if field.required {
                    return Err(ValidationError::MissingRequired {
                        event_type: schema.name.to_string(),
                        field: field.name,
                    });
                }
            }
            Some(Value::Null) if !field.required => {}
            Some(value) => {
                if !field.ty.accepts(value) {
                    return Err(ValidationError::WrongType {
                        event_type: schema.name.to_string(),
                        field: field.name,
                        expected: field.ty.name(),
                        found: type_name(value),
                    });
                }
            }
        }
    }

    let known: BTreeSet<&str> = schema.fields.iter().map(|f| f.name).collect();
    for key in event.payload.keys() {
        if !known.contains(key.as_str()) {
            return Err(ValidationError::UnknownField {
                event_type: schema.name.to_string(),
                field: key.clone(),
            });
        }
    }

    if schema.may_spill()
        && let Some(storage) = event.payload.get("storage").and_then(Value::as_str)
    {
        match storage {
            "inline" => {}
            "spilled" => {
                if event
                    .payload
                    .get("blob_hash")
                    .and_then(Value::as_str)
                    .is_none()
                {
                    return Err(ValidationError::SpilledWithoutHash {
                        event_type: schema.name.to_string(),
                    });
                }
            }
            other => {
                return Err(ValidationError::BadStorageValue {
                    event_type: schema.name.to_string(),
                    found: other.to_string(),
                });
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {

    fn event(seq: u64, kind: &str, payload: serde_json::Value) -> super::Event {
        super::Event::new(seq, "2026-10-05T00:00:00Z", "s_result", kind, payload.as_object().unwrap().clone())
    }

    #[test]
    fn a_millisecond_time_rides_the_line_inside_its_own_second_and_the_chain_covers_it() {
        let root = crate::storage::scratch::root().join(format!("ts-ms-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        let layout = crate::storage::Layout::at(root.join("home"));
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        crate::storage::tree::ensure(&layout).unwrap();
        let mut session = crate::session::live::LiveSession::start(&layout, crate::storage::perms::Policy::default(), 4096, project.to_str().unwrap(), "test/model", serde_json::Map::new(), None, None, None, None).unwrap();
        session.user_msg("place me").unwrap();
        let path = layout.session_events(session.id());
        let id = session.id().to_string();
        drop(session);
        let body = std::fs::read_to_string(&path).unwrap();
        let events: Vec<super::Event> = body.lines().map(|line| super::Event::from_json(line).unwrap()).collect();
        let prompt = events.iter().find(|event| event.event_type == "user_msg").expect("the control failed: the prompt was not written");
        let ts_ms = prompt.ts_ms.unwrap_or_else(|| panic!("the prompt carries no ts_ms: {body}"));
        assert_eq!(super::clock::epoch_from_iso8601(&prompt.ts).map(|secs| secs as u64), Some(ts_ms / 1000), "ts_ms is not inside the second ts names");
        assert!(body.contains(&format!("\"ts_ms\":{ts_ms}")), "ts_ms is not in the written line");
        assert!(super::chain::verify(&path).holds(), "the control failed: the untouched log does not verify: {:?}", super::chain::verify(&path));
        let edited: Vec<String> = body.lines().map(|line| if line.contains("place me") { line.replace(&format!("\"ts_ms\":{ts_ms}"), &format!("\"ts_ms\":{}", ts_ms + 1)) } else { line.to_string() }).collect();
        std::fs::write(&path, edited.join("\n") + "\n").unwrap();
        let verdict = super::chain::verify(&path);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(verdict, super::chain::Verdict::Edited { seq: prompt.seq }, "an edited ts_ms in session {id} was not caught by the chain");
    }

    #[test]
    fn a_millisecond_time_outside_its_second_is_refused_and_a_line_without_one_still_reads() {
        let mut placed = event(1, "user_msg", serde_json::json!({"content": "x", "storage": "inline"}));
        let second = super::clock::epoch_from_iso8601(&placed.ts).unwrap() as u64;
        placed.ts_ms = Some(second * 1000 + 999);
        assert_eq!(super::validate(&placed), Ok(()), "the control failed: a time inside its second was refused");
        placed.ts_ms = Some(second * 1000 + 1000);
        assert!(matches!(super::validate(&placed), Err(super::ValidationError::TsMsDisagrees { .. })), "a ts_ms in the next second was taken");
        let old = super::Event::from_json(r#"{"seq":1,"ts":"2026-10-05T00:00:00Z","session":"s","type":"user_msg","payload":{"content":"x","storage":"inline"}}"#).unwrap();
        assert_eq!(old.ts_ms, None);
        assert!(!old.to_json().contains("ts_ms"), "a line written without ts_ms gains one when read and written back");
        assert!(super::Event::from_json(r#"{"seq":1,"ts":"2026-10-05T00:00:00Z","ts_ms":"soon","session":"s","type":"user_msg","payload":{}}"#).is_err());
    }

    #[test]
    fn the_result_of_a_backgrounded_call_is_its_answer_not_its_running_notice() {
        let call = event(1, "tool_call", serde_json::json!({"call_id": "c1", "tool": "Bash"}));
        let notice = event(2, "tool_result", serde_json::json!({"call_id": "c1", "success": null, "result": {"status": "running", "background_session_id": "pending_x"}}));
        let answer = event(3, "tool_result", serde_json::json!({"call_id": "c1", "success": true, "files_written": ["built.txt"], "result": {"status": "completed"}}));
        let events = vec![call.clone(), notice, answer];
        assert_eq!(super::result_of(&events, &call).map(|e| e.seq), Some(3), "a backgrounded call resolved to its running notice");
        let finished = event(4, "tool_result", serde_json::json!({"call_id": "c1", "success": true}));
        let control = vec![call.clone(), finished];
        assert_eq!(super::result_of(&control, &call).map(|e| e.seq), Some(4), "the control: an ordinary call lost its result");
        let waiting = vec![call.clone(), event(5, "tool_result", serde_json::json!({"call_id": "c1", "success": null, "result": {"status": "running"}}))];
        assert_eq!(super::result_of(&waiting, &call).map(|e| e.seq), None, "a call still in the background has an answer");
    }

    #[test]
    fn no_writer_spells_an_event_name_that_a_constant_already_declares() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        collect_rs(&root, &mut files);
        assert!(
            files.len() > 100,
            "the walk read {} files, so it is not reading the tree",
            files.len()
        );

        let declared = declared_event_constants(&files);
        assert!(
            declared.len() > 20,
            "only {} event constants found, so this check is pointed at nothing",
            declared.len()
        );

        let mut offenders = Vec::new();
        for path in &files {
            let Ok(text) = std::fs::read_to_string(path) else {
                continue;
            };
            let shipping = crate::reachability::strip_test_blocks(&text);
            for (number, line) in shipping.lines().enumerate() {
                let trimmed = line.trim_start();
                if trimmed.starts_with("//") {
                    continue;
                }
                for value in &declared {
                    let quoted = format!("\"{value}\"");
                    if !line.contains(&quoted) {
                        continue;
                    }
                    let used_as_event = line.contains("record(") || line.contains("event_type ==");
                    if used_as_event {
                        offenders.push(format!("{}:{} {value}", path.display(), number + 1));
                    }
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "these spell an event name a constant already declares, so a rename \
             would touch one and not the other:\n  {}",
            offenders.join("\n  ")
        );
    }

    fn declared_event_constants(files: &[std::path::PathBuf]) -> Vec<String> {
        let mut out = Vec::new();
        for path in files {
            let Ok(text) = std::fs::read_to_string(path) else {
                continue;
            };
            for line in text.lines() {
                let trimmed = line.trim_start();
                let Some(rest) = trimmed.strip_prefix("pub const ") else {
                    continue;
                };
                let Some((name, tail)) = rest.split_once(':') else {
                    continue;
                };
                if !name.contains("EVENT") || !tail.trim_start().starts_with("&str") {
                    continue;
                }
                let Some(open) = tail.find('"') else { continue };
                let after = &tail[open + 1..];
                let Some(close) = after.find('"') else {
                    continue;
                };
                let value = &after[..close];
                if value.is_empty() || value.contains(' ') {
                    continue;
                }
                out.push(value.to_string());
            }
        }
        out.sort();
        out.dedup();
        out
    }

    fn collect_rs(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_rs(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    use super::*;
    use serde_json::json;

    fn payload(value: Value) -> Map<String, Value> {
        value.as_object().cloned().expect("a JSON object")
    }

    fn session_start() -> Event {
        Event::new(
            0,
            "2026-07-17T14:03:22Z",
            "s_9f2c",
            "session_start",
            payload(json!({
                "project_path": "/home/user/project",
                "model_id": "z-ai/glm-5.2",
                "config_snapshot": {"default_mode": "deep-reasoning"},
                "pid": 18234
            })),
        )
    }

    #[test]
    fn the_event_catalog_carries_every_name_a_rule_requires() {
        assert_eq!(EVENT_TYPE_COUNT, 74);
        assert_eq!(EVENT_TYPES.len(), 74);
    }

    #[test]
    fn event_type_names_are_unique() {
        let unique: BTreeSet<&str> = EVENT_TYPES.iter().map(|t| t.name).collect();
        assert_eq!(unique.len(), EVENT_TYPES.len());
    }

    #[test]
    fn every_type_belongs_to_a_category() {
        for t in EVENT_TYPES {
            assert!(!t.category.is_empty(), "{} has no category", t.name);
        }
    }

    #[test]
    fn every_event_type_the_session_writes_is_declared() {
        for name in [
            "session_start",
            "user_msg",
            "model_turn",
            "model_request",
            "tool_call",
            "tool_result",
            "perm_request",
            "perm_grant",
            "private_network_approval",
            "subagent_spawn",
            "mode_change",
            "gate_change",
            "lock_engaged",
            "lock_released",
            "unlock_override",
            "error",
            "session_end",
            "memory_loaded",
            "memory_accessed",
            "context_pruned",
            "stub_retrieved",
            "pin",
            "unpin",
            "context_toggle",
            "plan_toggle",
            "skill_invoked",
            "skill_auto_loaded",
            "skill_spawn",
            "skill_loaded",
            "model_change",
            "model_fallback",
            "model_chain_exhausted",
            "canary_report",
            "canary_alert",
            "canary_complete",
            "canary_killed",
            "tool_budget_exceeded",
            "session_state_change",
            "resource_limit_hit",
            "file_restored",
            "catastrophic_override",
        ] {
            assert!(
                lookup(name).is_some(),
                "{name} should be a known event type"
            );
        }
    }

    #[test]
    fn the_four_spillable_types_are_the_declared_ones() {
        let spillable: BTreeSet<&str> = EVENT_TYPES
            .iter()
            .filter(|t| t.may_spill())
            .map(|t| t.name)
            .collect();
        assert!(spillable.contains("user_msg"));
        assert!(spillable.contains("model_turn"));
        assert!(spillable.contains("tool_result"));
        assert!(spillable.contains("stub_retrieved"));
    }

    #[test]
    fn the_envelope_carries_the_five_core_fields() {
        let json: Value = serde_json::from_str(&session_start().to_json()).unwrap();
        for field in ["seq", "ts", "session", "type", "payload"] {
            assert!(
                json.get(field).is_some(),
                "{field} should always be present"
            );
        }
    }

    #[test]
    fn contextual_fields_are_absent_not_null() {
        let line = session_start().to_json();
        let json: Value = serde_json::from_str(&line).unwrap();
        let envelope = json.as_object().unwrap();
        for field in [
            "model_id",
            "license_class",
            "action_class",
            "gate",
            crate::sandbox::rebel::BYPASS_FLAG,
        ] {
            assert!(
                !envelope.contains_key(field),
                "envelope {field} should be omitted, not written as null: {line}"
            );
        }
        assert_eq!(
            envelope.len(),
            5,
            "only the five core fields should be present: {line}"
        );
    }

    #[test]
    fn the_rebel_bypass_flag_is_on_the_envelope_and_absent_when_off() {
        let mut event = Event::new(1, "t", "s_1", "tool_call", Map::new());
        event.context.rebel_mode_bypass = true;
        let line = event.to_json();
        let json: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(json[crate::sandbox::rebel::BYPASS_FLAG], Value::Bool(true));

        assert!(Event::from_json(&line).unwrap().context.rebel_mode_bypass);

        let ordinary = Event::new(2, "t", "s_1", "tool_call", Map::new()).to_json();
        assert!(
            !ordinary.contains(crate::sandbox::rebel::BYPASS_FLAG),
            "{ordinary}"
        );
        assert!(
            !Event::from_json(&ordinary)
                .unwrap()
                .context
                .rebel_mode_bypass
        );
    }

    #[test]
    fn present_contextual_fields_are_written() {
        let mut event = session_start();
        event.context = Context {
            model_id: Some("test/model".into()),
            license_class: Some(LicenseClass::Own),
            action_class: Some(ActionClass::Evidence),
            gate: Some("INTEL".into()),
            rebel_mode_bypass: true,
        };
        let json: Value = serde_json::from_str(&event.to_json()).unwrap();
        assert_eq!(json[crate::sandbox::rebel::BYPASS_FLAG], true);
        assert_eq!(json["model_id"], "test/model");
        assert_eq!(json["license_class"], "own");
        assert_eq!(json["action_class"], "evidence");
        assert_eq!(json["gate"], "INTEL");
    }

    #[test]
    fn every_license_class_round_trips() {
        for class in [
            LicenseClass::Own,
            LicenseClass::PermissiveReviewed,
            LicenseClass::Restricted,
            LicenseClass::Proprietary,
        ] {
            assert_eq!(LicenseClass::parse(class.as_str()), Some(class));
        }
        assert_eq!(LicenseClass::parse("made-up"), None);
    }

    #[test]
    fn every_action_class_round_trips() {
        for class in ALL_ACTION_CLASSES {
            assert_eq!(ActionClass::parse(class.as_str()), Some(class));
        }
        assert_eq!(ActionClass::parse("made-up"), None);
    }

    #[test]
    fn the_list_of_action_classes_holds_every_one_the_enum_declares() {
        for class in ALL_ACTION_CLASSES {
            let named = match class {
                ActionClass::Evidence => "evidence",
                ActionClass::Verification => "verification",
                ActionClass::Write => "write",
                ActionClass::Neutral => "neutral",
            };
            assert_eq!(class.as_str(), named);
        }
        let mut seen: Vec<&str> = ALL_ACTION_CLASSES.iter().map(|c| c.as_str()).collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(
            seen.len(),
            ALL_ACTION_CLASSES.len(),
            "one class is listed twice, so a reader counting the list gets a number \
             no event can carry"
        );
    }

    #[test]
    fn an_event_round_trips_through_jsonl() {
        let mut original = session_start();
        original.context = Context {
            model_id: Some("m".into()),
            license_class: Some(LicenseClass::Proprietary),
            ..Context::default()
        };
        let parsed = Event::from_json(&original.to_json()).unwrap();
        assert_eq!(parsed, original);
    }

    #[test]
    fn a_jsonl_line_never_contains_a_newline() {
        let event = Event::new(
            1,
            "2026-07-17T14:03:23Z",
            "s_9f2c",
            "user_msg",
            payload(json!({"content": "line one\nline two", "storage": "inline"})),
        );
        let line = event.to_json();
        assert!(!line.contains('\n'), "{line}");
        assert_eq!(
            Event::from_json(&line).unwrap().payload["content"],
            "line one\nline two"
        );
    }

    #[test]
    fn reading_tolerates_an_unknown_payload_field() {
        let line = r#"{"seq":0,"ts":"2026-07-17T14:03:22Z","session":"s","type":"user_msg","payload":{"content":"hi","storage":"inline","future_field":1}}"#;
        let event = Event::from_json(line).expect("should parse");
        assert_eq!(event.payload["content"], "hi");
    }

    #[test]
    fn reading_tolerates_an_unknown_event_type() {
        let line = r#"{"seq":0,"ts":"2026-07-17T14:03:22Z","session":"s","type":"invented_later","payload":{}}"#;
        let event = Event::from_json(line).expect("should parse");
        assert_eq!(event.event_type, "invented_later");
        assert!(event.schema().is_none());
    }

    #[test]
    fn reading_tolerates_an_unknown_license_class() {
        let line = r#"{"seq":0,"ts":"t","session":"s","type":"user_msg","license_class":"future","payload":{"content":"x","storage":"inline"}}"#;
        let event = Event::from_json(line).unwrap();
        assert_eq!(event.context.license_class, None);
    }

    #[test]
    fn a_missing_envelope_field_is_still_an_error_on_read() {
        let line = r#"{"ts":"t","session":"s","type":"user_msg","payload":{}}"#;
        assert_eq!(
            Event::from_json(line),
            Err(ParseError::MissingField { field: "seq" })
        );
    }

    #[test]
    fn malformed_json_reports_rather_than_panicking() {
        assert!(matches!(
            Event::from_json("{not json"),
            Err(ParseError::Malformed { .. })
        ));
    }

    #[test]
    fn a_conforming_event_validates() {
        assert_eq!(validate(&session_start()), Ok(()));
    }

    #[test]
    fn an_unknown_event_type_is_refused() {
        let mut event = session_start();
        event.event_type = "not_a_real_type".into();
        assert!(matches!(
            validate(&event),
            Err(ValidationError::UnknownType { .. })
        ));
    }

    #[test]
    fn a_missing_required_field_is_refused() {
        let mut event = session_start();
        event.payload.remove("pid");
        assert_eq!(
            validate(&event),
            Err(ValidationError::MissingRequired {
                event_type: "session_start".into(),
                field: "pid"
            })
        );
    }

    #[test]
    fn a_missing_optional_field_is_fine() {
        let event = session_start();
        assert!(!event.payload.contains_key("mode"));
        assert_eq!(validate(&event), Ok(()));
    }

    #[test]
    fn an_unknown_payload_field_is_refused_on_write() {
        let mut event = session_start();
        event.payload.insert("typo_field".into(), json!(1));
        match validate(&event) {
            Err(ValidationError::UnknownField { field, .. }) => assert_eq!(field, "typo_field"),
            other => panic!("expected UnknownField, got {other:?}"),
        }
    }

    #[test]
    fn a_wrongly_typed_field_is_refused() {
        let mut event = session_start();
        event.payload.insert("pid".into(), json!("not an int"));
        match validate(&event) {
            Err(ValidationError::WrongType {
                field,
                expected,
                found,
                ..
            }) => {
                assert_eq!((field, expected, found), ("pid", "int", "string"));
            }
            other => panic!("expected WrongType, got {other:?}"),
        }
    }

    #[test]
    fn the_error_messages_say_what_is_wrong() {
        let mut event = session_start();
        event.payload.remove("project_path");
        let message = validate(&event).unwrap_err().to_string();
        assert!(message.contains("session_start"));
        assert!(message.contains("project_path"));
    }

    #[test]
    fn an_override_that_prompts_nobody_may_not_carry_an_operator_response() {
        let override_event = |route: &str, response: Option<&str>| {
            let mut body = json!({"command": "rm -rf /", "pattern_matched": "root"})
                .as_object()
                .cloned()
                .unwrap();
            body.insert(crate::sandbox::catastrophic::ROUTE.into(), json!(route));
            if let Some(answer) = response {
                body.insert(
                    crate::sandbox::catastrophic::OPERATOR_RESPONSE.into(),
                    json!(answer),
                );
            }
            Event::new(1, "t", "s", "catastrophic_override", body)
        };

        assert_eq!(validate(&override_event("rebel_bypass", None)), Ok(()));
        assert_eq!(validate(&override_event("type_back", Some("yes"))), Ok(()));
        assert_eq!(validate(&override_event("type_back", Some("no"))), Ok(()));

        assert_eq!(
            validate(&override_event("rebel_bypass", Some("yes"))),
            Err(ValidationError::ResponseWithoutOperator {
                route: "rebel_bypass".into()
            }),
            "a consent was recorded on a route that asks nobody"
        );
        assert_eq!(
            validate(&override_event("type_back", None)),
            Err(ValidationError::OperatorWithoutResponse),
            "a prompted command recorded no answer"
        );
        assert_eq!(
            validate(&override_event("sideways", None)),
            Err(ValidationError::BadOverrideRoute {
                found: "sideways".into()
            })
        );

        let bare = |response: Option<Value>| {
            let mut body = json!({"command": "rm -rf /", "pattern_matched": "root"})
                .as_object()
                .cloned()
                .unwrap();
            if let Some(answer) = response {
                body.insert(
                    crate::sandbox::catastrophic::OPERATOR_RESPONSE.into(),
                    answer,
                );
            }
            Event::new(1, "t", "s", "catastrophic_override", body)
        };

        assert_eq!(
            validate(&bare(Some(json!("yes")))),
            Err(ValidationError::OverrideRouteUnrecorded),
            "an answer with no route was accepted, so a reader could attribute it"
        );
        let message = validate(&bare(Some(json!("yes")))).unwrap_err().to_string();
        assert!(
            message.contains("cannot be attributed to anybody"),
            "the refusal reads as a malformed record rather than an unattributable \
             one: {message}"
        );
        assert_eq!(
            validate(&bare(None)),
            Err(ValidationError::MissingRequired {
                event_type: "catastrophic_override".into(),
                field: crate::sandbox::catastrophic::ROUTE
            }),
            "an override with no route at all validated"
        );

        let mut null_answer = json!({"command": "rm -rf /", "pattern_matched": "root"})
            .as_object()
            .cloned()
            .unwrap();
        null_answer.insert(
            crate::sandbox::catastrophic::ROUTE.into(),
            json!("type_back"),
        );
        null_answer.insert(
            crate::sandbox::catastrophic::OPERATOR_RESPONSE.into(),
            Value::Null,
        );
        assert_eq!(
            validate(&Event::new(
                1,
                "t",
                "s",
                "catastrophic_override",
                null_answer
            )),
            Err(ValidationError::OperatorWithoutResponse),
            "a null was accepted as an operator answer"
        );

        for wrong in ["maybe", "", "no thanks", "YES"] {
            assert_eq!(
                validate(&override_event("type_back", Some(wrong))),
                Err(ValidationError::BadOperatorResponse {
                    found: wrong.into()
                }),
                "`{wrong}` was accepted as an operator answer"
            );
        }
    }

    #[test]
    fn a_spilled_payload_without_a_hash_is_refused() {
        let event = Event::new(
            1,
            "t",
            "s",
            "user_msg",
            payload(json!({"content": "", "storage": "spilled"})),
        );
        assert_eq!(
            validate(&event),
            Err(ValidationError::SpilledWithoutHash {
                event_type: "user_msg".into()
            })
        );
    }

    #[test]
    fn a_spilled_payload_with_a_hash_validates() {
        let event = Event::new(
            1,
            "t",
            "s",
            "user_msg",
            payload(json!({
                "content": "",
                "storage": "spilled",
                "blob_hash": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
            })),
        );
        assert_eq!(validate(&event), Ok(()));
    }

    #[test]
    fn an_invented_storage_value_is_refused() {
        let event = Event::new(
            1,
            "t",
            "s",
            "user_msg",
            payload(json!({"content": "x", "storage": "compressed"})),
        );
        match validate(&event) {
            Err(ValidationError::BadStorageValue { found, .. }) => assert_eq!(found, "compressed"),
            other => panic!("expected BadStorageValue, got {other:?}"),
        }
    }

    #[test]
    fn every_registry_type_has_a_lookup() {
        for t in EVENT_TYPES {
            assert_eq!(lookup(t.name).map(|s| s.name), Some(t.name));
        }
        assert!(lookup("nope").is_none());
    }
}

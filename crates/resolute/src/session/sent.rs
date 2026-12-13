use serde_json::{Map, Value, json};

use crate::events::Event;
use crate::gateway::{CompletionRequest, Message};
use crate::storage::Layout;
use crate::storage::perms::Policy;

pub const EVENT: &str = "model_request";

pub const FULL_MANIFEST_EVERY: u64 = 64;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sent {
    pub seq: u64,
    pub parts: Vec<Value>,
    pub chained: u64,
}

pub struct Asked<'a> {
    pub request_id: &'a str,
    pub provider: &'a str,
    pub attempt: u32,
    pub fallback: usize,
}

pub fn new_request_id() -> String {
    format!("req_{}", crate::session::live::new_id())
}

fn part_of(message: &Message) -> Value {
    let mut part = Map::new();
    part.insert("role".into(), Value::from(message.role.as_str()));
    part.insert("content".into(), Value::from(message.content.clone()));
    if message.role == crate::gateway::Role::User {
        match message.said_by.as_deref() {
            Some(crate::gateway::SAID_BY_THE_OPERATOR) => {
                part.insert("operator".into(), Value::Bool(true));
            }
            Some(from) => {
                part.insert("from".into(), Value::from(from));
            }
            None => {
                part.insert("from".into(), Value::from(crate::session::live::FROM_RESOLUTE));
            }
        }
    }
    if let Some(call) = &message.call_id {
        part.insert("call_id".into(), Value::from(call.clone()));
    }
    if !message.tool_calls.is_empty() {
        part.insert("tool_calls".into(), Value::Array(message.tool_calls.iter().map(|call| call.to_json()).collect()));
    }
    if !message.images.is_empty() {
        let images = message
            .images
            .iter()
            .map(|image| json!({"media_type": image.media_type, "data_chars": image.data.len(), "sha256": crate::events::log::sha256_hex(image.data.as_bytes())}))
            .collect();
        part.insert("images".into(), Value::Array(images));
    }
    if let Some(native) = &message.provider_content {
        part.insert("provider_content".into(), native.encode_provider_content());
    }
    Value::Object(part)
}

fn kept(layout: &Layout, session: &str, policy: Policy, redactor: &crate::sandbox::redaction::Redactor, value: &Value) -> Result<String, String> {
    let said = redactor.redact(&value.to_string()).0;
    let held: Value = serde_json::from_str(&said).map_err(|why| format!("a part no longer reads as JSON once redacted ({why})"))?;
    crate::session::history::cache_before_content(layout, session, held.to_string().as_bytes(), policy).map_err(|why| why.to_string())
}

fn tool_name(tool: &Value) -> Option<String> {
    tool.get("name").or_else(|| tool.pointer("/function/name")).and_then(Value::as_str).map(str::to_string)
}

pub fn parameters_of(request: &CompletionRequest) -> Value {
    json!({
        "stream": request.stream,
        "temperature": request.temperature,
        "max_tokens": request.max_tokens,
        "top_p": request.top_p,
        "stop": request.stop,
        "extra": request.extra,
    })
}

pub fn recorded(layout: &Layout, session: &str, policy: Policy, redactor: &crate::sandbox::redaction::Redactor, request: &CompletionRequest, asked: &Asked, previous: Option<&Sent>) -> (Map<String, Value>, Option<Vec<Value>>) {
    let mut payload = Map::new();
    payload.insert("request_id".into(), Value::from(asked.request_id));
    payload.insert("model".into(), Value::from(request.model.clone()));
    payload.insert("provider".into(), Value::from(asked.provider));
    payload.insert("attempt".into(), Value::from(asked.attempt));
    payload.insert("fallback".into(), Value::from(asked.fallback as u64));
    payload.insert("parameters".into(), parameters_of(request));
    payload.insert("message_count".into(), Value::from(request.messages.len() as u64));
    let bytes = usize::try_from(crate::context::fit::request_bytes(request)).unwrap_or(usize::MAX);
    payload.insert("input_tokens_estimate".into(), Value::from(crate::context::manager::tokens_of(bytes)));
    payload.insert("tools_offered".into(), Value::Array(request.tools.iter().filter_map(tool_name).map(Value::from).collect()));
    let stored = (|| -> Result<(Value, Vec<Value>), String> {
        let mut parts = Vec::with_capacity(request.messages.len());
        for message in &request.messages {
            parts.push(json!({"role": message.role.as_str(), "hash": kept(layout, session, policy, redactor, &part_of(message))?}));
        }
        let tools = match request.tools.is_empty() {
            true => Value::Null,
            false => Value::from(kept(layout, session, policy, redactor, &Value::Array(request.tools.clone()))?),
        };
        let base = previous.filter(|previous| previous.chained + 1 < FULL_MANIFEST_EVERY);
        let keep = base.map(|previous| previous.parts.iter().zip(&parts).take_while(|(was, is)| was == is).count()).unwrap_or(0);
        let snapshot = json!({
            "base_seq": base.map(|previous| previous.seq),
            "keep": keep,
            "parts": parts[keep..],
            "tools": tools,
        });
        Ok((snapshot, parts))
    })();
    match stored {
        Ok((snapshot, parts)) => {
            payload.insert("snapshot".into(), snapshot);
            (payload, Some(parts))
        }
        Err(why) => {
            payload.insert("snapshot".into(), json!({"not_kept": format!("The request as sent was not kept: {why}")}));
            (payload, None)
        }
    }
}

fn blob(layout: &Layout, session: &str, hash: &str) -> Result<Value, String> {
    if !crate::events::log::is_sha256_hex(hash) {
        return Err(format!("`{hash}` is not a content hash"));
    }
    let path = layout.session_blob(session, hash);
    let bytes = crate::storage::atomic::read_regular(&path).map_err(|why| format!("{} cannot be read ({why})", path.display()))?;
    if crate::events::log::sha256_hex(&bytes) != hash {
        return Err(format!("{} no longer holds what was stored under its hash", path.display()));
    }
    serde_json::from_slice(&bytes).map_err(|why| format!("{} is not JSON ({why})", path.display()))
}

pub fn part_hashes(events: &[Event], seq: u64) -> Result<Vec<Value>, String> {
    let by_seq: std::collections::HashMap<u64, &Event> = events.iter().filter(|event| event.event_type == EVENT).map(|event| (event.seq, event)).collect();
    let mut chain = Vec::new();
    let mut at = Some(seq);
    while let Some(seq) = at {
        let event = by_seq.get(&seq).ok_or_else(|| format!("the request at seq {seq} is not in this log"))?;
        let snapshot = event.payload.get("snapshot").ok_or_else(|| format!("the request at seq {seq} carries no snapshot"))?;
        if let Some(why) = snapshot.get("not_kept").and_then(Value::as_str) {
            return Err(why.to_string());
        }
        let base = snapshot.get("base_seq").and_then(Value::as_u64);
        if base.is_some_and(|base| base >= seq) || chain.len() as u64 > FULL_MANIFEST_EVERY {
            return Err(format!("the request at seq {seq} names a base that cannot come before it"));
        }
        chain.push(snapshot);
        at = base;
    }
    let mut parts: Vec<Value> = Vec::new();
    for snapshot in chain.iter().rev() {
        let keep = snapshot.get("keep").and_then(Value::as_u64).unwrap_or(0) as usize;
        if keep > parts.len() {
            return Err("a request keeps more of its base than the base holds".to_string());
        }
        parts.truncate(keep);
        parts.extend(snapshot.get("parts").and_then(Value::as_array).cloned().unwrap_or_default());
    }
    Ok(parts)
}

pub const MOST_CONTENT_BYTES: usize = 64 * 1024;

fn cut_to(text: &str, most: usize) -> (String, bool) {
    if text.len() <= most {
        return (text.to_string(), false);
    }
    let mut at = most;
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    (text[..at].to_string(), true)
}

pub fn rebuilt(layout: &Layout, session: &str, events: &[Event], seq: u64) -> Value {
    let Some(event) = events.iter().find(|event| event.seq == seq && event.event_type == EVENT) else {
        return json!({"not_kept": format!("seq {seq} is not a model request")});
    };
    let parts = match part_hashes(events, seq) {
        Ok(parts) => parts,
        Err(why) => return json!({"not_kept": why}),
    };
    let mut missing = Vec::new();
    let mut cut = false;
    let mut system = Value::Null;
    let mut tool_names: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut messages = Vec::new();
    for (at, part) in parts.iter().enumerate() {
        let hash = part.get("hash").and_then(Value::as_str).unwrap_or_default();
        let stored = match blob(layout, session, hash) {
            Ok(stored) => stored,
            Err(why) => {
                missing.push(Value::from(why));
                json!({"role": part.get("role").cloned().unwrap_or(Value::Null), "content": "", "missing": hash})
            }
        };
        let role = stored.get("role").and_then(Value::as_str).unwrap_or_default().to_string();
        for call in stored.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
            if let (Some(id), Some(tool)) = (call.get("call_id").and_then(Value::as_str), call.get("tool").and_then(Value::as_str)) {
                tool_names.insert(id.to_string(), tool.to_string());
            }
        }
        let (content, was_cut) = cut_to(stored.get("content").and_then(Value::as_str).unwrap_or_default(), MOST_CONTENT_BYTES);
        cut |= was_cut;
        if at == 0 && role == "system" && stored.get("missing").is_none() {
            system = Value::from(content);
            continue;
        }
        let mut shown = Map::new();
        shown.insert("role".into(), Value::from(role.clone()));
        shown.insert("content".into(), Value::from(content));
        if let Some(call) = stored.get("call_id").and_then(Value::as_str) {
            shown.insert("tool_call_id".into(), Value::from(call));
            if let Some(tool) = tool_names.get(call).filter(|_| role == "tool") {
                shown.insert("name".into(), Value::from(tool.clone()));
            }
        }
        for key in ["from", "operator", "tool_calls", "images", "missing"] {
            if let Some(value) = stored.get(key) {
                shown.insert(key.into(), value.clone());
            }
        }
        messages.push(Value::Object(shown));
    }
    let tools: Vec<Value> = match event.payload.get("snapshot").and_then(|snapshot| snapshot.get("tools")).and_then(Value::as_str) {
        Some(hash) => match blob(layout, session, hash) {
            Ok(catalog) => catalog.as_array().into_iter().flatten().filter_map(tool_name).map(|name| json!({"name": name})).collect(),
            Err(why) => {
                missing.push(Value::from(why));
                Vec::new()
            }
        },
        None => Vec::new(),
    };
    json!({
        "system": system,
        "messages": messages,
        "tools": tools,
        "parameters": event.payload.get("parameters").cloned().unwrap_or(Value::Null),
        "cut": cut,
        "model": event.payload.get("model"),
        "missing": missing,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::Role;

    fn a_session(tag: &str, redactor: Option<crate::sandbox::redaction::Redactor>) -> (std::path::PathBuf, Layout, crate::session::live::LiveSession) {
        let root = crate::storage::scratch::root().join(format!("sent-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        let layout = Layout::at(root.join("home"));
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        crate::storage::tree::ensure(&layout).unwrap();
        let mut session = crate::session::live::LiveSession::start(&layout, Policy::default(), 4096, project.to_str().unwrap(), "test/model", Map::new(), None, None, None, None).unwrap();
        if let Some(redactor) = redactor {
            session.set_redactor(redactor);
        }
        (root, layout, session)
    }

    fn a_request(said: &[&str]) -> CompletionRequest {
        let mut messages = vec![Message::new(Role::System, "the system text")];
        messages.extend(said.iter().enumerate().map(|(at, text)| Message::new(if at % 2 == 0 { Role::User } else { Role::Assistant }, *text)));
        let mut request = CompletionRequest::new("test/model", messages);
        request.tools = vec![json!({"type": "function", "function": {"name": "Read", "parameters": {}}})];
        request.temperature = Some(0.25);
        request
    }

    fn blobs(layout: &Layout, session: &str) -> usize {
        std::fs::read_dir(layout.session_cache(session)).map(|entries| entries.count()).unwrap_or(0)
    }

    fn requests(session: &crate::session::live::LiveSession) -> Vec<Event> {
        session.events().into_iter().filter(|event| event.event_type == EVENT).collect()
    }

    #[test]
    fn each_part_is_stored_once_and_a_request_names_only_what_it_added() {
        let (root, layout, mut session) = a_session("once", None);
        let id = session.id().to_string();
        session.model_request(&a_request(&["list the files"]), "test", 0, 0).unwrap();
        let after_first = blobs(&layout, &id);
        session.model_request(&a_request(&["list the files", "Here they are.", "now read one"]), "test", 0, 0).unwrap();
        let after_second = blobs(&layout, &id);
        let held = requests(&session);
        let events = session.events();
        let rebuilt = rebuilt(&layout, &id, &events, held[1].seq);
        drop(session);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(after_first, 3, "the control failed: the system text, the prompt and the tool catalog are not three blobs");
        assert_eq!(after_second, 5, "a part sent twice was stored twice");
        let snapshot = &held[1].payload["snapshot"];
        assert_eq!(snapshot["base_seq"], json!(held[0].seq), "{snapshot}");
        assert_eq!(snapshot["keep"], json!(2), "{snapshot}");
        assert_eq!(snapshot["parts"].as_array().map(Vec::len), Some(2), "a request repeats the parts its base holds: {snapshot}");
        let said: Vec<&str> = rebuilt["messages"].as_array().unwrap().iter().filter_map(|message| message["content"].as_str()).collect();
        assert_eq!(said, vec!["list the files", "Here they are.", "now read one"], "{rebuilt}");
        assert_eq!(rebuilt["system"], json!("the system text"), "{rebuilt}");
        assert_eq!(rebuilt["parameters"]["temperature"], json!(0.25));
        assert_eq!(rebuilt["tools"], json!([{"name": "Read"}]), "{rebuilt}");
        assert_eq!(rebuilt["cut"], json!(false));
        assert_eq!(held[1].payload["tools_offered"], json!(["Read"]));
        assert_eq!(held[1].payload["message_count"], json!(4));
    }

    #[test]
    fn a_full_manifest_is_written_every_so_often_so_a_rebuild_reads_a_bounded_chain() {
        let (root, layout, mut session) = a_session("chain", None);
        let id = session.id().to_string();
        let mut said: Vec<String> = vec!["first".to_string()];
        for at in 0..FULL_MANIFEST_EVERY + 2 {
            said.push(format!("message {at}"));
            let words: Vec<&str> = said.iter().map(String::as_str).collect();
            session.model_request(&a_request(&words), "test", 0, 0).unwrap();
        }
        let held = requests(&session);
        let events = session.events();
        let last = rebuilt(&layout, &id, &events, held.last().unwrap().seq);
        drop(session);
        let _ = std::fs::remove_dir_all(&root);
        let full: Vec<usize> = held.iter().enumerate().filter(|(_, event)| event.payload["snapshot"]["base_seq"].is_null()).map(|(at, _)| at).collect();
        assert_eq!(full, vec![0, FULL_MANIFEST_EVERY as usize], "a full manifest is not written at the start and after the chain limit");
        assert_eq!(last["missing"], json!([]), "{last}");
        assert_eq!(last["messages"].as_array().map(Vec::len), Some(said.len()), "the last request does not rebuild whole");
    }

    #[test]
    fn project_credential_rotation_is_redacted_in_events_chronicle_and_outbound_fields() {
        if let Some(reason) = crate::enforcement::scratch_short_of(8 * 1024 * 1024) {
            crate::enforcement::stood_down("project credential fixture", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let (root, layout, mut session) = a_session("project-rotation", None);
        let path = root.join("project/.env");
        for secret in ["orchardglasspebble", "riverstonecopper"] {
            std::fs::write(&path, format!("SESSION_SALT={secret}\n")).unwrap();
            session.user_msg(&format!("value {secret}")).unwrap();
            session.model_request(&a_request(&[&format!("value {secret}")]), "test", 0, 0).unwrap();
        }
        let id = session.id().to_string();
        let events = session.events();
        let stored = std::fs::read_dir(layout.session_cache(&id)).unwrap().map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap_or_default()).collect::<String>();
        for secret in ["orchardglasspebble", "riverstonecopper"] {
            assert!(!events.iter().any(|event| event.to_json().contains(secret)), "credential reached event records");
            assert!(!stored.contains(secret), "credential reached Chronicle blobs");
        }
        assert!(stored.contains("REDACTED"));
        drop(session);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn what_is_stored_is_redacted_and_a_changed_blob_is_said_and_not_served() {
        let redactor = crate::sandbox::redaction::Redactor::new().with_known("fixture.token", "sk-planted-0042-secret");
        let (root, layout, mut session) = a_session("redacted", Some(redactor));
        let id = session.id().to_string();
        session.model_request(&a_request(&["the key is sk-planted-0042-secret"]), "test", 0, 0).unwrap();
        let held = requests(&session);
        let events = session.events();
        let mut stored = String::new();
        for entry in std::fs::read_dir(layout.session_cache(&id)).unwrap() {
            stored.push_str(&std::fs::read_to_string(entry.unwrap().path()).unwrap_or_default());
        }
        let whole = rebuilt(&layout, &id, &events, held[0].seq);
        let prompt = held[0].payload["snapshot"]["parts"][1]["hash"].as_str().unwrap().to_string();
        std::fs::write(layout.session_blob(&id, &prompt), b"{\"role\":\"user\",\"content\":\"not what was sent\"}").unwrap();
        let changed = rebuilt(&layout, &id, &events, held[0].seq);
        drop(session);
        let _ = std::fs::remove_dir_all(&root);
        assert!(stored.contains("the key is") && !stored.contains("sk-planted-0042-secret"), "a configured secret reached the blob cache: {stored}");
        assert!(!whole.to_string().contains("sk-planted-0042-secret"), "{whole}");
        assert_eq!(changed["messages"][0]["missing"], json!(prompt), "a blob changed after it was stored was served: {changed}");
        assert!(changed["missing"][0].as_str().is_some_and(|why| why.contains("no longer holds what was stored")), "{changed}");
    }

    #[test]
    fn a_retry_a_fallback_and_the_reply_name_the_request_and_nothing_after_the_reply_does() {
        let (root, _layout, mut session) = a_session("paired", None);
        let id = session.model_request(&a_request(&["hello"]), "test", 0, 0).unwrap();
        session.record("model_retry", json!({"model_id": "test/model", "attempt": 1, "waited_ms": 10, "why": "busy"}).as_object().cloned().unwrap()).unwrap();
        session.record("model_fallback", json!({"from_model": "test/model", "to_model": "test/other", "reason": "busy"}).as_object().cloned().unwrap()).unwrap();
        session.model_turn(Some("Hi."), &[], "stop", None, None, false, 5).unwrap();
        session.record("model_retry", json!({"model_id": "test/model", "attempt": 1, "waited_ms": 10, "why": "late"}).as_object().cloned().unwrap()).unwrap();
        let events = session.events();
        drop(session);
        let _ = std::fs::remove_dir_all(&root);
        let named = |kind: &str| events.iter().filter(|event| event.event_type == kind).map(|event| event.payload.get("request_id").cloned()).collect::<Vec<_>>();
        assert_eq!(named("model_retry"), vec![Some(json!(id)), None], "a retry does not name the request it repeats, or one after the reply names a closed request");
        assert_eq!(named("model_fallback"), vec![Some(json!(id))]);
        assert_eq!(named("model_turn"), vec![Some(json!(id))]);
        assert!(events.iter().find(|event| event.event_type == "model_turn").is_some_and(|turn| turn.payload.get("ttft_ms").is_none()), "a reply with no first token noted carries a time to first token");
    }

    #[test]
    fn each_message_in_the_operators_role_names_where_it_came_from_and_the_operators_own_words_name_nothing() {
        let (root, layout, mut session) = a_session("from", None);
        let id = session.id().to_string();
        session.user_msg("the words the operator typed").unwrap();
        session.said_to_the_model("a note from resolute", crate::session::live::FROM_RESOLUTE).unwrap();
        session.said_to_the_model("a message from another agent", crate::session::live::FROM_ANOTHER_AGENT).unwrap();
        let mut messages = vec![Message::new(Role::System, "the system text")];
        messages.extend(session.history(usize::MAX));
        messages.push(Message::new(Role::User, "a summary made by the context manager"));
        session.model_request(&CompletionRequest::new("test/model", messages), "test", 0, 0).unwrap();
        let events = session.events();
        let held = requests(&session);
        let rebuilt = rebuilt(&layout, &id, &events, held[0].seq);
        drop(session);
        let _ = std::fs::remove_dir_all(&root);
        let said: Vec<(Value, Value)> = rebuilt["messages"].as_array().unwrap().iter().map(|message| (message["content"].clone(), message.get("from").cloned().unwrap_or(Value::Null))).collect();
        let from_of = |text: &str| said.iter().find(|(content, _)| content.as_str().is_some_and(|content| content.contains(text))).map(|(_, from)| from.clone()).unwrap_or_else(|| panic!("`{text}` is not in the request: {rebuilt}"));
        assert_eq!(from_of("the words the operator typed"), Value::Null, "the operator's own words carry a source");
        let marked: Vec<&str> = rebuilt["messages"].as_array().unwrap().iter().filter(|message| message["operator"] == json!(true)).filter_map(|message| message["content"].as_str()).collect();
        assert_eq!(marked, vec!["the words the operator typed"], "only the operator's own words are marked as theirs: {rebuilt}");
        assert_eq!(from_of("a note from resolute"), json!("resolute"));
        assert_eq!(from_of("a message from another agent"), json!("agent"));
        assert_eq!(from_of("a summary made by the context manager"), json!("resolute"), "a message Resolute made reads as the operator's");
        assert_eq!(rebuilt["system"], json!("the system text"), "the system text is not given apart: {rebuilt}");
    }

    #[test]
    fn the_request_is_served_in_the_shape_the_page_reads_and_a_long_message_is_cut_and_said() {
        let (root, layout, mut session) = a_session("shape", None);
        let id = session.id().to_string();
        let call = crate::gateway::ToolCall::from_json(&json!({"call_id": "c1", "tool": "Read", "args": {"path": "a.txt"}})).unwrap();
        let mut request = a_request(&["read a.txt"]);
        request.messages.push(Message::assistant_calls("", vec![call]));
        request.messages.push(Message::tool_result("c1", "x".repeat(MOST_CONTENT_BYTES + 10)));
        session.model_request(&request, "test", 0, 0).unwrap();
        let events = session.events();
        let held = requests(&session);
        let whole = rebuilt(&layout, &id, &events, held[0].seq);
        drop(session);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(whole["system"], json!("the system text"), "{whole}");
        let roles: Vec<&str> = whole["messages"].as_array().unwrap().iter().filter_map(|message| message["role"].as_str()).collect();
        assert_eq!(roles, vec!["user", "assistant", "tool"], "{whole}");
        let result = &whole["messages"][2];
        assert_eq!(result["tool_call_id"], json!("c1"));
        assert_eq!(result["name"], json!("Read"), "a tool result is not named for the call it answers: {result}");
        assert_eq!(result["content"].as_str().map(str::len), Some(MOST_CONTENT_BYTES), "a long message was not cut to the cap");
        assert_eq!(whole["cut"], json!(true), "a request with a cut message does not say so");
        assert!(whole["parameters"].is_object() && whole["tools"] == json!([{"name": "Read"}]), "{whole}");
        assert!(whole["messages"][0].get("name").is_none() && whole["messages"][0].get("tool_call_id").is_none(), "a prompt carries a tool's fields");
    }

    #[test]
    fn a_base_that_does_not_come_before_its_request_is_refused() {
        let events = vec![Event::new(4, "2030-01-01T00:00:00Z", "s_x", EVENT, json!({"snapshot": {"base_seq": 4, "keep": 0, "parts": []}}).as_object().cloned().unwrap())];
        assert!(part_hashes(&events, 4).is_err_and(|why| why.contains("cannot come before it")));
        assert!(!crate::events::log::is_sha256_hex("../../meta.json") && !crate::events::log::is_sha256_hex(&"A".repeat(64)) && crate::events::log::is_sha256_hex(&"a".repeat(64)));
    }
}

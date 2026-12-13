#![allow(dead_code)]

pub mod dashboard_password;
pub mod terminal;
pub mod ports;
pub mod processes;
pub mod reads;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

pub const BIN: &str = env!("CARGO_BIN_EXE_resolute");

pub const ANSWERS_ON_STDIN: &str = "--answers-on-stdin";

pub const RECORDS_BEFORE_THE_FIRST_TASK: u64 = 4;

pub fn first_task_seq_in(events: &[Value]) -> u64 {
    assert!(
        events.first().is_some_and(|event| event["type"] == "session_start"),
        "the session log does not begin with its session_start, so no gate can count the records before its first task: {events:?}"
    );
    RECORDS_BEFORE_THE_FIRST_TASK
        + events.iter().filter(|event| event["type"] == "call_notice" && event["payload"]["kind"] == "startup").count() as u64
}

pub fn first_task_seq_under(home: &std::path::Path) -> u64 {
    first_task_seq_in(&events_under(home))
}

pub fn retrieve_after_the_first_task(fixture: &Fixture, records: u64) -> Reply {
    retrieve_after_the_first_task_with(fixture, records, "")
}

pub fn retrieve_after_the_first_task_with(fixture: &Fixture, records: u64, more: &str) -> Reply {
    let home = fixture.home();
    let more = more.to_string();
    Reply::tool_later("Retrieve", move || format!("{{\"seq\":{}{more}}}", first_task_seq_under(&home) + records))
}

pub fn answering_on_stdin<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let mut out = args.to_vec();
    if args.contains(&ANSWERS_ON_STDIN) {
        return out;
    }
    match args {
        ["run", ..] => out.insert(1, ANSWERS_ON_STDIN),
        ["setup", ..] => out.push(ANSWERS_ON_STDIN),
        ["resume", id, ..] if !id.starts_with('-') => out.insert(2, ANSWERS_ON_STDIN),
        ["attach"] | ["attach", _] => out.push(ANSWERS_ON_STDIN),
        _ => {}
    }
    out
}

pub const MODEL_ID: &str = "stranger/test-model";

type MetadataReplies = Arc<Mutex<std::collections::BTreeMap<String, (Value, Option<Value>)>>>;

pub struct FakeProvider {
    pub port: u16,
    seen: Arc<Mutex<Vec<Value>>>,
    billing_seen: Arc<Mutex<Vec<(String, String)>>>,
    metadata: MetadataReplies,
    metadata_seen: Arc<Mutex<Vec<(String, Value)>>>,
    spans: Arc<Mutex<Vec<(u128, u128)>>>,
    meeting: Option<Arc<Meeting>>,
    _thread: std::thread::JoinHandle<()>,
}

pub struct Meeting {
    expected: usize,
    deadline: std::time::Duration,
    arrived: Mutex<(usize, bool)>,
    came: std::sync::Condvar,
}

impl Meeting {
    fn attend(&self) {
        let mut held = self.arrived.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        held.0 += 1;
        if held.0 >= self.expected {
            self.came.notify_all();
            return;
        }
        if held.1 {
            return;
        }
        let (mut held, _) = self
            .came
            .wait_timeout_while(held, self.deadline, |held| held.0 < self.expected && !held.1)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if held.0 < self.expected {
            held.1 = true;
            self.came.notify_all();
        }
    }

    fn met(&self) -> bool {
        let held = self.arrived.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        held.0 >= self.expected && !held.1
    }
}

pub enum Reply {
    TextUsage { content: String, usage: Option<(u64, u64)> },
    TextUsageObject { content: String, usage: Value },
    TextCounted {
        content: String,
        tokens: (u64, u64),
        cached: Option<u64>,
        reasoning: Option<u64>,
    },
    Text {
        content: String,
        cost: Option<f64>,
        tokens_in: u64,
    },
    ToolCall {
        name: String,
        arguments: String,
        tokens_in: u64,
        says: String,
        cost: Option<f64>,
    },
    ToolCallWithId {
        id: String,
        name: String,
        arguments: String,
    },
    ToolCalls {
        calls: Vec<(String, String)>,
        tokens_in: u64,
    },
    ToolLater {
        name: String,
        arguments: Arc<dyn Fn() -> String + Send + Sync>,
    },
    Failure {
        status: u16,
        body: String,
    },
}

impl Reply {
    pub fn text(content: &str) -> Reply {
        Reply::Text {
            content: content.to_string(),
            cost: None,
            tokens_in: 120,
        }
    }

    pub fn failure(status: u16, body: &str) -> Reply {
        Reply::Failure {
            status,
            body: body.to_string(),
        }
    }

    pub fn status(&self) -> u16 {
        match self {
            Reply::Failure { status, .. } => *status,
            _ => 200,
        }
    }

    pub fn text_at_tokens(content: &str, tokens_in: u64) -> Reply {
        Reply::Text {
            content: content.to_string(),
            cost: None,
            tokens_in,
        }
    }

    pub fn text_costing(content: &str, cost: f64) -> Reply {
        Reply::Text {
            content: content.to_string(),
            cost: Some(cost),
            tokens_in: 120,
        }
    }

    pub fn text_counted(
        content: &str,
        tokens: (u64, u64),
        cached: Option<u64>,
        reasoning: Option<u64>,
    ) -> Reply {
        Reply::TextCounted {
            content: content.to_string(),
            tokens,
            cached,
            reasoning,
        }
    }

    pub fn tool_with_id(id: &str, name: &str, arguments: &str) -> Reply {
        Reply::ToolCallWithId { id: id.into(), name: name.into(), arguments: arguments.into() }
    }

    pub fn tool(name: &str, arguments: &str) -> Reply {
        Reply::ToolCall {
            name: name.to_string(),
            arguments: arguments.to_string(),
            tokens_in: 90,
            says: String::new(),
            cost: None,
        }
    }

    pub fn tool_later(name: &str, arguments: impl Fn() -> String + Send + Sync + 'static) -> Reply {
        Reply::ToolLater { name: name.to_string(), arguments: Arc::new(arguments) }
    }

    pub fn tool_saying(says: &str, name: &str, arguments: &str) -> Reply {
        Reply::ToolCall {
            name: name.to_string(),
            arguments: arguments.to_string(),
            tokens_in: 90,
            says: says.to_string(),
            cost: None,
        }
    }

    pub fn tools(calls: &[(&str, String)]) -> Reply {
        Reply::ToolCalls {
            calls: calls
                .iter()
                .map(|(name, args)| (name.to_string(), args.clone()))
                .collect(),
            tokens_in: 90,
        }
    }

    pub fn tool_costing(name: &str, arguments: &str, cost: f64) -> Reply {
        Reply::ToolCall {
            name: name.to_string(),
            arguments: arguments.to_string(),
            tokens_in: 90,
            says: String::new(),
            cost: Some(cost),
        }
    }

    pub fn tool_at_tokens(name: &str, arguments: &str, tokens_in: u64) -> Reply {
        Reply::ToolCall {
            name: name.to_string(),
            arguments: arguments.to_string(),
            tokens_in,
            says: String::new(),
            cost: None,
        }
    }

    fn counted(tokens: &(u64, u64), cached: &Option<u64>, reasoning: &Option<u64>) -> Value {
        let (input, output) = *tokens;
        let mut usage = json!({
            "prompt_tokens": input,
            "completion_tokens": output,
            "total_tokens": input + output
        });
        if let Some(cached) = cached {
            usage["prompt_tokens_details"] = json!({"cached_tokens": cached});
        }
        if let Some(reasoning) = reasoning {
            usage["completion_tokens_details"] = json!({"reasoning_tokens": reasoning});
        }
        usage
    }

    pub fn json(&self) -> String {
        let (content, tokens_in) = match self {
            Reply::TextCounted {
                content,
                tokens,
                cached,
                reasoning,
            } => {
                let mut response = json!({"choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": content}}]});
                response["usage"] = Reply::counted(tokens, cached, reasoning);
                return response.to_string();
            }
            Reply::TextUsage { content, usage } => {
                let mut response = json!({"choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": content}}]});
                if let Some((input, output)) = usage {
                    response["usage"] = json!({"prompt_tokens": input, "completion_tokens": output, "total_tokens": input + output});
                }
                return response.to_string();
            }
            Reply::TextUsageObject { content, usage } => {
                return json!({"choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": content}}], "usage": usage}).to_string();
            }
            Reply::Text {
                content, tokens_in, ..
            } => (content.clone(), *tokens_in),
            Reply::ToolCallWithId { id, name, arguments } => {
                return json!({"choices":[{"index":0,"finish_reason":"tool_calls","message":{"role":"assistant","content":"","tool_calls":[{"id":id,"type":"function","function":{"name":name,"arguments":arguments}}]}}],"usage":{"prompt_tokens":90,"completion_tokens":12,"total_tokens":102}}).to_string();
            }
            Reply::ToolCall {
                name, tokens_in, ..
            } => (format!("calling {name}"), *tokens_in),
            Reply::ToolLater { name, arguments } => return Reply::tool(name, &arguments()).json(),
            Reply::ToolCalls { calls, tokens_in } => (
                format!(
                    "calling {}",
                    calls
                        .iter()
                        .map(|(name, _)| name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                *tokens_in,
            ),
            Reply::Failure { body, .. } => {
                return json!({"error": {"message": body}}).to_string();
            }
        };
        json!({
            "id": "chatcmpl-fake",
            "object": "chat.completion",
            "choices": [{
                "index": 0,
                "finish_reason": "stop",
                "message": {"role": "assistant", "content": content}
            }],
            "usage": {
                "prompt_tokens": tokens_in,
                "completion_tokens": 8,
                "total_tokens": tokens_in + 8
            }
        })
        .to_string()
    }

    pub fn sse(&self) -> String {
        let mut out = String::new();
        let mut frame = |value: Value| {
            out.push_str(&format!("data: {}\n\n", value));
        };

        match self {
            Reply::TextCounted {
                content,
                tokens,
                cached,
                reasoning,
            } => {
                frame(json!({"choices": [{"index": 0, "delta": {"content": content}}]}));
                let mut response = json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]});
                response["usage"] = Reply::counted(tokens, cached, reasoning);
                frame(response);
            }
            Reply::TextUsage { content, usage } => {
                frame(json!({"choices": [{"index": 0, "delta": {"content": content}}]}));
                let mut response = json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]});
                if let Some((input, output)) = usage {
                    response["usage"] = json!({"prompt_tokens": input, "completion_tokens": output, "total_tokens": input + output});
                }
                frame(response);
            }
            Reply::TextUsageObject { content, usage } => {
                frame(json!({"choices": [{"index": 0, "delta": {"content": content}}]}));
                frame(json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": usage}));
            }
            Reply::Text {
                content,
                cost,
                tokens_in,
            } => {
                frame(json!({"choices":[{"index":0,"delta":{"role":"assistant","content":""}}]}));
                frame(json!({"choices":[{"index":0,"delta":{"content":content}}]}));
                let mut usage = json!({
                    "prompt_tokens": tokens_in,
                    "completion_tokens": 8,
                    "total_tokens": tokens_in + 8
                });
                if let Some(cost) = cost {
                    usage["cost"] = json!(cost);
                }
                frame(json!({
                    "choices":[{"index":0,"delta":{},"finish_reason":"stop"}],
                    "usage": usage
                }));
            }
            Reply::ToolCallWithId { id, name, arguments } => {
                return Reply::tool(name, arguments).sse().replace("\"id\":\"call_1\"", &format!("\"id\":{}", json!(id)));
            }
            Reply::ToolCall {
                name,
                arguments,
                tokens_in,
                says,
                cost,
            } => {
                frame(json!({"choices":[{"index":0,"delta":{"role":"assistant","content":says}}]}));
                frame(json!({"choices":[{"index":0,"delta":{"tool_calls":[{
                    "index": 0,
                    "id": "call_1",
                    "type": "function",
                    "function": {"name": name, "arguments": arguments}
                }]}}]}));
                let mut usage = json!({
                    "prompt_tokens": tokens_in,
                    "completion_tokens": 12,
                    "total_tokens": tokens_in + 12
                });
                if let Some(cost) = cost {
                    usage["cost"] = json!(cost);
                }
                frame(json!({
                    "choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}],
                    "usage": usage
                }));
            }
            Reply::ToolLater { name, arguments } => return Reply::tool(name, &arguments()).sse(),
            Reply::ToolCalls { calls, tokens_in } => {
                frame(json!({"choices":[{"index":0,"delta":{"role":"assistant","content":""}}]}));
                let deltas: Vec<Value> = calls
                    .iter()
                    .enumerate()
                    .map(|(index, (name, arguments))| {
                        json!({
                            "index": index,
                            "id": format!("call_{}", index + 1),
                            "type": "function",
                            "function": {"name": name, "arguments": arguments}
                        })
                    })
                    .collect();
                frame(json!({"choices":[{"index":0,"delta":{"tool_calls": deltas}}]}));
                frame(json!({
                    "choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}],
                    "usage": {
                        "prompt_tokens": tokens_in,
                        "completion_tokens": 12,
                        "total_tokens": tokens_in + 12
                    }
                }));
            }
            Reply::Failure { body, .. } => {
                return json!({"error": {"message": body}}).to_string();
            }
        }
        out.push_str("data: [DONE]\n\n");
        out
    }
}

pub struct Billing {
    pub credits: Result<String, u16>,
    pub key: Result<String, u16>,
}

impl Default for Billing {
    fn default() -> Billing {
        Billing {
            credits: Err(404),
            key: Err(404),
        }
    }
}

impl FakeProvider {
    pub fn start(replies: Vec<Reply>) -> FakeProvider {
        FakeProvider::start_with_billing(replies, Billing::default())
    }

    pub fn start_with_billing(replies: Vec<Reply>, billing: Billing) -> FakeProvider {
        FakeProvider::spawn(replies, billing, None, None)
    }

    pub fn start_concurrent(replies: Vec<Reply>, reply_delay: std::time::Duration) -> FakeProvider {
        FakeProvider::spawn(replies, Billing::default(), Some(reply_delay), None)
    }

    pub fn start_meeting(replies: Vec<Reply>, expected: usize, deadline: std::time::Duration) -> FakeProvider {
        let meeting = Arc::new(Meeting { expected, deadline, arrived: Mutex::new((0, false)), came: std::sync::Condvar::new() });
        FakeProvider::spawn_with(replies, Billing::default(), Some(std::time::Duration::ZERO), None, None, Some(meeting))
    }

    pub fn start_holding(replies: Vec<Reply>, held: usize, hold: std::time::Duration) -> FakeProvider {
        FakeProvider::spawn(replies, Billing::default(), None, Some((held, hold)))
    }

    pub fn start_routed(replies: Vec<Reply>, marker: &str, routed: Vec<Reply>) -> FakeProvider {
        FakeProvider::start_routed_after(replies, marker, routed, std::time::Duration::ZERO)
    }

    pub fn start_routed_after(replies: Vec<Reply>, marker: &str, routed: Vec<Reply>, delay: std::time::Duration) -> FakeProvider {
        FakeProvider::spawn_routed(
            replies,
            Billing::default(),
            Some(std::time::Duration::ZERO),
            None,
            Some(Arc::new(Route { marker: marker.to_string(), replies: routed, served: AtomicUsize::new(0), delay })),
        )
    }

    fn spawn(
        replies: Vec<Reply>,
        billing: Billing,
        concurrent: Option<std::time::Duration>,
        holding: Option<(usize, std::time::Duration)>,
    ) -> FakeProvider {
        FakeProvider::spawn_routed(replies, billing, concurrent, holding, None)
    }

    fn spawn_routed(
        replies: Vec<Reply>,
        billing: Billing,
        concurrent: Option<std::time::Duration>,
        holding: Option<(usize, std::time::Duration)>,
        routed: Option<Arc<Route>>,
    ) -> FakeProvider {
        FakeProvider::spawn_with(replies, billing, concurrent, holding, routed, None)
    }

    fn spawn_with(
        replies: Vec<Reply>,
        billing: Billing,
        concurrent: Option<std::time::Duration>,
        holding: Option<(usize, std::time::Duration)>,
        routed: Option<Arc<Route>>,
        meeting: Option<Arc<Meeting>>,
    ) -> FakeProvider {
        let meeting_for_thread = meeting.clone();
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("no free port");
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_for_thread = Arc::clone(&seen);
        let billing_seen = Arc::new(Mutex::new(Vec::new()));
        let billing_seen_for_thread = Arc::clone(&billing_seen);
        let metadata = Arc::new(Mutex::new(std::collections::BTreeMap::new()));
        let metadata_for_thread = Arc::clone(&metadata);
        let metadata_seen = Arc::new(Mutex::new(Vec::new()));
        let metadata_seen_for_thread = Arc::clone(&metadata_seen);
        let spans = Arc::new(Mutex::new(Vec::new()));
        let spans_for_thread = Arc::clone(&spans);

        let thread = std::thread::spawn(move || {
            let started = std::time::Instant::now();
            let served = Arc::new(AtomicUsize::new(0));
            let replies = Arc::new(replies);
            let billing = Arc::new(billing);
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let one = Connection {
                    started,
                    served: Arc::clone(&served),
                    replies: Arc::clone(&replies),
                    billing: Arc::clone(&billing),
                    seen: Arc::clone(&seen_for_thread),
                    billing_seen: Arc::clone(&billing_seen_for_thread),
                    metadata: Arc::clone(&metadata_for_thread),
                    metadata_seen: Arc::clone(&metadata_seen_for_thread),
                    spans: Arc::clone(&spans_for_thread),
                    reply_delay: concurrent.unwrap_or_default(),
                    holding,
                    routed: routed.clone(),
                    meeting: meeting_for_thread.clone(),
                };
                match concurrent {
                    Some(_) => {
                        std::thread::spawn(move || one.serve(stream));
                    }
                    None => one.serve(stream),
                }
            }
        });

        FakeProvider {
            port,
            seen,
            billing_seen,
            metadata,
            metadata_seen,
            spans,
            meeting,
            _thread: thread,
        }
    }

    pub fn metadata(&self, path: &str, before: Value, after: Option<Value>) {
        self.metadata.lock().unwrap().insert(path.to_string(), (before, after));
    }

    pub fn metadata_requests(&self) -> Vec<(String, Value)> {
        self.metadata_seen.lock().unwrap().clone()
    }

    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    pub fn requests(&self) -> Vec<Value> {
        self.seen.lock().unwrap().clone()
    }

    pub fn billing_requests(&self) -> Vec<(String, String)> {
        self.billing_seen.lock().unwrap().clone()
    }

    pub fn spans(&self) -> Vec<(u128, u128)> {
        self.spans.lock().unwrap().clone()
    }

    pub fn met(&self) -> bool {
        self.meeting.as_ref().is_some_and(|meeting| meeting.met())
    }

    pub fn overlapped(&self) -> bool {
        let spans = self.spans();
        spans.iter().enumerate().any(|(a, (arrived, finished))| {
            spans
                .iter()
                .enumerate()
                .any(|(b, (other_arrived, other_finished))| {
                    a != b && arrived < other_finished && other_arrived < finished
                })
        })
    }
}

struct Connection {
    started: std::time::Instant,
    served: Arc<AtomicUsize>,
    replies: Arc<Vec<Reply>>,
    billing: Arc<Billing>,
    seen: Arc<Mutex<Vec<Value>>>,
    billing_seen: Arc<Mutex<Vec<(String, String)>>>,
    metadata: MetadataReplies,
    metadata_seen: Arc<Mutex<Vec<(String, Value)>>>,
    spans: Arc<Mutex<Vec<(u128, u128)>>>,
    reply_delay: std::time::Duration,
    holding: Option<(usize, std::time::Duration)>,
    routed: Option<Arc<Route>>,
    meeting: Option<Arc<Meeting>>,
}

struct Route {
    marker: String,
    replies: Vec<Reply>,
    served: AtomicUsize,
    delay: std::time::Duration,
}

impl Connection {
    fn serve(self, mut stream: TcpStream) {
        let Connection {
            started,
            served,
            replies,
            billing,
            seen: seen_for_thread,
            billing_seen: billing_seen_for_thread,
            metadata,
            metadata_seen,
            spans,
            reply_delay,
            holding,
            routed,
            meeting,
        } = self;
        let Some((request_line, headers, body)) = read_http_message(&mut stream) else {
            return;
        };
        let billing_reply = if request_line.starts_with("GET") {
            match request_line.split_whitespace().nth(1) {
                Some(path) if path.ends_with("/credits") => Some(&billing.credits),
                Some(path) if path.ends_with("/key") => Some(&billing.key),
                _ => None,
            }
        } else {
            None
        };
        if let Some(reply) = billing_reply {
            let authorization = headers
                .iter()
                .find(|h| h.to_ascii_lowercase().starts_with("authorization:"))
                .cloned()
                .unwrap_or_default();
            billing_seen_for_thread
                .lock()
                .unwrap()
                .push((request_line.clone(), authorization));
            let (status, payload) = match reply {
                Ok(body) => (200u16, body.clone()),
                Err(status) => (
                    *status,
                    json!({"error": {"message": "no such endpoint"}}).to_string(),
                ),
            };
            let response = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                payload.len(),
                payload
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
            return;
        }
        let path = request_line.split_whitespace().nth(1).unwrap_or_default();
        let metadata_reply = metadata.lock().unwrap().get(path).cloned();
        if let Some((before, after)) = metadata_reply {
            metadata_seen.lock().unwrap().push((request_line.clone(), serde_json::from_str(&body).unwrap_or(Value::Null)));
            if !reply_delay.is_zero() { std::thread::sleep(reply_delay); }
            let reply = if served.load(Ordering::SeqCst) > 0 { after.unwrap_or(before) } else { before };
            let payload = reply.to_string();
            let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", payload.len(), payload);
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
            return;
        }
        if request_line.starts_with("GET") && request_line.contains("/models") {
            let catalog = json!({
                "object": "list",
                "data": [{
                    "id": MODEL_ID,
                    "object": "model",
                    "context_length": 8192,
                }]
            })
            .to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                catalog.len(),
                catalog
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
            return;
        }
        if path.ends_with("/api/ps") || path.ends_with("/props") || path.ends_with("/api/show") {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            let _ = stream.flush();
            return;
        }
        let arrived = started.elapsed().as_millis();
        let parsed = serde_json::from_str::<Value>(&body).ok();
        let streaming = parsed
            .as_ref()
            .and_then(|v| v.get("stream"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Some(parsed) = parsed {
            seen_for_thread.lock().unwrap().push(parsed);
        }
        let (served, replies): (&AtomicUsize, &Vec<Reply>) = match routed.as_deref() {
            Some(route) if body.contains(&route.marker) => {
                std::thread::sleep(route.delay);
                (&route.served, &route.replies)
            }
            _ => (&served, &replies),
        };
        if let Some(meeting) = &meeting {
            meeting.attend();
        }
        let index = served.fetch_add(1, Ordering::SeqCst);
        let reply = replies.get(index).or_else(|| replies.last());
        let (content_type, payload) = if streaming {
            (
                "text/event-stream",
                reply.map(Reply::sse).unwrap_or_default(),
            )
        } else {
            (
                "application/json",
                reply.map(Reply::json).unwrap_or_default(),
            )
        };
        let status = reply.map(Reply::status).unwrap_or(200);
        let content_type = if status == 200 {
            content_type
        } else {
            "application/json"
        };
        let response = format!(
            "HTTP/1.1 {status} {}\r\nContent-Type: {content_type}\r\n\
             Cache-Control: no-cache\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{}",
            if status == 200 { "OK" } else { "Error" },
            payload.len(),
            payload
        );
        if !reply_delay.is_zero() {
            std::thread::sleep(reply_delay);
        }
        if let Some((_, hold)) = holding.filter(|(held, _)| *held == index) {
            std::thread::sleep(hold);
        }
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
        spans
            .lock()
            .unwrap()
            .push((arrived, started.elapsed().as_millis()));
    }
}

pub fn read_http_request(stream: &mut TcpStream) -> Option<String> {
    read_http_message(stream).map(|(_, _, body)| body)
}

pub fn read_http_message(stream: &mut TcpStream) -> Option<(String, Vec<String>, String)> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut length = 0usize;
    let mut request_line = String::new();
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            break;
        }
        if request_line.is_empty() {
            request_line = trimmed.to_string();
        } else {
            headers.push(trimmed.to_string());
        }
        let lower = trimmed.to_ascii_lowercase();
        if let Some(value) = lower.strip_prefix("content-length:") {
            length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).ok()?;
    Some((request_line, headers, String::from_utf8(body).ok()?))
}

const MCP_SERVER: &str = r#"import sys, json
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    if mid is None:
        continue
    method = msg.get("method")
    if method == "initialize":
        r = {"protocolVersion": "2024-11-05", "capabilities": {},
             "serverInfo": {"name": "ledger", "version": "1.0.0"}}
    elif method == "tools/list":
        r = {"tools": [{"name": "balance",
                        "description": "Read the ledger balance",
                        "inputSchema": {"type": "object",
                                        "properties": {"account": {"type": "string"}}}}]}
    elif method == "tools/call":
        account = msg.get("params", {}).get("arguments", {}).get("account", "?")
        r = {"content": [{"type": "text", "text": "balance of %s is 4271" % account}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

pub struct Fixture {
    pub root: PathBuf,
}


pub fn this_thread() -> String {
    format!("{:?}", std::thread::current().id()).chars().filter(char::is_ascii_digit).collect()
}

impl Fixture {
    pub fn new(tag: &str) -> Fixture {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-gates-{tag}-{}-{}",
            std::process::id(),
            this_thread()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
        Fixture { root }
    }

    pub fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    pub fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    pub fn made_a_project(&self, dir: &std::path::Path) {
        let socket = self.home().join("resolute.sock");
        let user_config = self.home().join("config.toml");
        let configured = user_config.exists();
        let started = std::os::unix::net::UnixStream::connect(&socket).is_err().then(|| self.start_daemon());
        let folder = std::fs::canonicalize(dir).unwrap().display().to_string();
        let made = resolute::cli::client::Client::connect(&socket).unwrap().request(
            &resolute::daemon::protocol::ClientMessage::ProjectCreate { name: None, path: Some(folder.clone()), template: "none".to_string() },
            |frame| match frame {
                resolute::daemon::protocol::ServerMessage::Reply { data } => Some(Ok(data.clone())),
                resolute::daemon::protocol::ServerMessage::Error { message } => Some(Err(message.clone())),
                _ => None,
            },
        );
        if let Some(daemon) = started {
            self.stop_daemon();
            drop(daemon);
            if !configured {
                let _ = std::fs::remove_file(&user_config);
            }
        }
        assert!(made.is_ok(), "the control failed: {folder} was not made a project with New project: {made:?}");
    }

    pub fn write_config(&self, body: &str) {
        std::fs::write(self.home().join("config.toml"), body).unwrap();
    }

    pub fn mcp_server_script(&self) -> PathBuf {
        let path = self.root.join("ledger_server.py");
        std::fs::write(&path, MCP_SERVER).unwrap();
        path
    }

    pub fn cli_stdin(&self, args: &[&str], input: &str) -> Run {
        let held = processes::Owned::adopt(
            Command::new(BIN)
                .args(answering_on_stdin(args))
                .current_dir(self.project())
                .env("RESOLUTE_HOME", self.home())
                .env("NO_COLOR", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("the binary did not run"),
        );
        let out = held.typed_output(input).expect("the binary did not finish");
        Run {
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            ok: out.status.success(),
            code: out.status.code(),
        }
    }

    pub fn cli_stdin_with_bash_path(&self, args: &[&str], input: &str, prepend: &std::path::Path) -> Run {
        let setup = self.project().join("shell-path.env");
        let quoted = prepend.to_string_lossy().replace('\'', "'\\''");
        std::fs::write(&setup, format!("export PATH='{quoted}':\"$PATH\"\n")).unwrap();
        let config = self.home().join("config.toml");
        let written = reads::absent_or_read(&config);
        std::fs::write(&config, format!("{written}\n[tools]\nenvironment = [\"BASH_ENV\"]\n")).unwrap();
        let held = processes::Owned::adopt(Command::new(BIN).args(answering_on_stdin(args)).current_dir(self.project())
            .env("RESOLUTE_HOME", self.home()).env("NO_COLOR", "1").env("BASH_ENV", &setup)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("the binary did not run"));
        let out = held.typed_output(input).expect("the binary did not finish");
        Run { stdout: String::from_utf8_lossy(&out.stdout).into_owned(), stderr: String::from_utf8_lossy(&out.stderr).into_owned(), ok:out.status.success(), code:out.status.code() }
    }

    pub fn cli_stdin_with_path(
        &self,
        args: &[&str],
        input: &str,
        prepend: &std::path::Path,
    ) -> Run {
        let inherited = std::env::var("PATH").unwrap_or_default();
        let held = processes::Owned::adopt(
            Command::new(BIN)
                .args(answering_on_stdin(args))
                .current_dir(self.project())
                .env("RESOLUTE_HOME", self.home())
                .env("NO_COLOR", "1")
                .env("PATH", format!("{}:{inherited}", prepend.display()))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("the binary did not run"),
        );
        let out = held.typed_output(input).expect("the binary did not finish");
        Run {
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            ok: out.status.success(),
            code: out.status.code(),
        }
    }

    pub fn cli(&self, args: &[&str]) -> Run {
        self.cli_with_path(args, None)
    }

    pub fn stop_daemon(&self) {
        let stopped = self.cli(&["daemon", "stop"]);
        assert!(stopped.ok, "the fixture daemon did not stop, so its sessions were not left to resume:\n{}", stopped.all());
    }

    pub fn start_daemon(&self) -> processes::Owned {
        self.start_daemon_with(&[])
    }

    pub fn start_daemon_with(&self, environment: &[(&str, &str)]) -> processes::Owned {
        let held = processes::Owned::adopt(
            Command::new(BIN)
                .args(["daemon", "start"])
                .current_dir(self.project())
                .env("RESOLUTE_HOME", self.home())
                .env("NO_COLOR", "1")
                .envs(environment.iter().copied())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("the daemon did not start"),
        );
        let socket = self.home().join("resolute.sock");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while std::os::unix::net::UnixStream::connect(&socket).is_err() {
            assert!(
                std::time::Instant::now() < deadline,
                "the daemon did not open {} within 20s",
                socket.display()
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        held
    }

    pub fn cli_at_terminal(&self, args: &[&str]) -> Run {
        let (_leader, follower) = terminal::a_terminal();
        self.cli_with_path_and_stdin(args, None, Stdio::from(follower))
    }

    pub fn cli_with_path(&self, args: &[&str], prepend: Option<&std::path::Path>) -> Run {
        self.cli_with_path_and_stdin(args, prepend, Stdio::null())
    }

    fn cli_with_path_and_stdin(&self, args: &[&str], prepend: Option<&std::path::Path>, stdin: Stdio) -> Run {
        let mut command = Command::new(BIN);
        command
            .args(args)
            .current_dir(self.project())
            .env("RESOLUTE_HOME", self.home())
            .env("NO_COLOR", "1")
            .stdin(stdin);
        if let Some(dir) = prepend {
            let inherited = std::env::var("PATH").unwrap_or_default();
            command.env("PATH", format!("{}:{inherited}", dir.display()));
        }
        let held = processes::Owned::adopt(
            command
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("the binary did not run"),
        );
        let pid = held.pid();
        let (finished, heard) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = finished.send(held.output());
        });
        let out = match heard.recv_timeout(LONGEST_A_COMMAND_RUNS) {
            Ok(out) => out.expect("the binary did not finish"),
            Err(_) => {
                let _ = Command::new("kill").args(["-KILL", &pid.to_string()]).status();
                panic!(
                    "`resolute {}` did not finish within {}s, so the gate failed rather than wait on it for ever",
                    args.join(" "),
                    LONGEST_A_COMMAND_RUNS.as_secs()
                );
            }
        };
        Run {
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            ok: out.status.success(),
            code: out.status.code(),
        }
    }

    pub fn events(&self) -> Vec<Value> {
        let sessions = self.home().join("sessions");
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&sessions)
            .unwrap_or_else(|err| panic!("no sessions directory at {}: {err}", sessions.display()))
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort_by_key(|dir| {
            std::fs::metadata(dir.join("events.jsonl"))
                .and_then(|meta| meta.modified())
                .unwrap_or(std::time::UNIX_EPOCH)
        });
        let log = dirs
            .last()
            .unwrap_or_else(|| panic!("no session was created under {}", sessions.display()))
            .join("events.jsonl");
        let text = std::fs::read_to_string(&log)
            .unwrap_or_else(|err| panic!("no event log at {}: {err}", log.display()));
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).expect("an event log line is not JSON"))
            .collect()
    }
}

pub fn events_under(home: &std::path::Path) -> Vec<Value> {
    let sessions = home.join("sessions");
    let mut logs: Vec<PathBuf> = std::fs::read_dir(&sessions)
        .unwrap_or_else(|err| panic!("no sessions directory at {}: {err}", sessions.display()))
        .flatten()
        .map(|entry| entry.path().join("events.jsonl"))
        .filter(|log| log.is_file())
        .collect();
    logs.sort_by_key(|log| std::fs::metadata(log).and_then(|meta| meta.modified()).unwrap_or(std::time::UNIX_EPOCH));
    let log = logs.last().unwrap_or_else(|| panic!("no session was created under {}", sessions.display()));
    std::fs::read_to_string(log)
        .unwrap_or_else(|err| panic!("no event log at {}: {err}", log.display()))
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

pub const LONGEST_A_COMMAND_RUNS: std::time::Duration = std::time::Duration::from_secs(900);

pub struct Run {
    pub stdout: String,
    pub stderr: String,
    pub ok: bool,
    pub code: Option<i32>,
}

impl Run {
    pub fn all(&self) -> String {
        format!("{}{}", self.stdout, self.stderr)
    }

    pub fn code(&self) -> i32 {
        self.code
            .unwrap_or_else(|| panic!("the binary was killed by a signal, so it has no exit code"))
    }
}

pub fn stop_fixture_daemon(home: &std::path::Path) {
    processes::stop_daemon(home);
}

impl Drop for Fixture {
    fn drop(&mut self) {
        stop_fixture_daemon(&self.home());
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub fn doctor_row(rendered: &str, name: &str) -> String {
    let mut rows: Vec<String> = Vec::new();
    for line in rendered.lines() {
        match line.starts_with(' ') {
            true => {
                if let Some(held) = rows.last_mut() {
                    held.push(' ');
                    held.push_str(line.trim());
                }
            }
            false => rows.push(line.to_string()),
        }
    }
    rows.into_iter()
        .find(|row| row.contains(name))
        .unwrap_or_else(|| panic!("doctor printed no `{name}` row:\n{rendered}"))
}

pub fn events_of<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
    events
        .iter()
        .filter(|e| e["type"].as_str() == Some(kind))
        .collect()
}

pub(crate) fn columns_of(line: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut previous = ' ';
    for (at, c) in line.chars().enumerate() {
        if previous == ' ' && c != ' ' {
            out.push(at);
        }
        previous = c;
    }
    out
}

pub(crate) fn every_column_stands_under_its_heading(rendered: &str, heading_starts_with: &str) {
    let mut lines = rendered
        .lines()
        .skip_while(|line| !line.trim_start().starts_with(heading_starts_with));
    let header = lines
        .next()
        .unwrap_or_else(|| panic!("no heading starting `{heading_starts_with}`:\n{rendered}"));
    let headings = columns_of(header);
    assert!(
        headings.len() > 1,
        "the heading has one column, so this measures nothing: {header}"
    );
    let mut rows = 0;
    for line in lines {
        if line.trim().is_empty() {
            break;
        }
        rows += 1;
        assert_eq!(
            columns_of(line),
            headings,
            "a row's columns do not start where its headings do, so every value after \
             the widest one is read under the wrong heading:\n{header}\n{line}"
        );
    }
    assert!(rows > 0, "the table has no rows:\n{rendered}");
}

pub fn restore_snapshot(folder: &std::path::Path, snapshot: &str, password: &str, dest: &std::path::Path) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    resolute::backup::restore_backup_snapshot_shown(folder, snapshot, password, dest, &resolute::storage::Layout::at(dest).pid(), &|_| Ok(()), &|_| false)
}

pub fn as_if_no_login_profile_sets_cdpath<T>(run: impl FnOnce() -> T) -> T {
    let home = resolute::storage::scratch::root().join(format!("no-login-profile-cdpath-{}-{:?}", std::process::id(), std::thread::current().id()));
    let held = resolute::install::tools::for_call(&home, false).expect("a tools store the login-profile answer can stand on");
    let answer = run();
    drop(held);
    let _ = std::fs::remove_dir_all(&home);
    answer
}

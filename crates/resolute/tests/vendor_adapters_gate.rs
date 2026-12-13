mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use common::{Fixture, events_of};
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Vendor {
    Anthropic,
    Gemini,
}

enum Say {
    SignedTool { tool: &'static str, args: &'static str },
    Text(&'static str),
    Tool {
        tool: &'static str,
        args: &'static str,
    },
}

#[derive(Clone, Debug)]
struct Seen {
    line: String,
    headers: Vec<(String, String)>,
    body: Value,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

struct VendorProvider {
    port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
    _thread: std::thread::JoinHandle<()>,
}

impl VendorProvider {
    fn start(vendor: Vendor, script: Vec<Say>) -> VendorProvider {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("no free port");
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_for_thread = Arc::clone(&seen);

        let thread = std::thread::spawn(move || {
            let served = AtomicUsize::new(0);
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let Some(request) = read_request(&mut stream) else {
                    continue;
                };
                let checked_body = request.body.clone();
                seen_for_thread.lock().unwrap().push(request);
                let index = served.fetch_add(1, Ordering::SeqCst);
                let say = script.get(index).or_else(|| script.last());
                let require_replay = script.iter().any(|say| matches!(say, Say::SignedTool { .. }));
                let refusal = replay_refusal(vendor, &checked_body, index, require_replay);
                if let Some(why) = refusal {
                    let body = json!({"error":{"type":"invalid_request_error","message":why,"code":400}}).to_string();
                    let response = format!("HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    stream.write_all(response.as_bytes()).unwrap();
                    continue;
                }
                let payload = match (vendor, say) {
                    (Vendor::Anthropic, Some(say)) => anthropic_stream(say),
                    (Vendor::Gemini, Some(say)) => gemini_stream(say),
                    (_, None) => String::new(),
                };
                let content_type = match vendor {
                    Vendor::Anthropic => "text/event-stream",
                    Vendor::Gemini => "application/json",
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nCache-Control: no-cache\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                    payload.len(),
                    payload
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });

        VendorProvider {
            port,
            seen,
            _thread: thread,
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn requests(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Seen> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    let mut request_line = String::new();
    let mut headers = Vec::new();
    let mut length = 0usize;
    loop {
        line.clear();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let trimmed = line.trim_end().to_string();
        if trimmed.is_empty() {
            break;
        }
        if request_line.is_empty() {
            request_line = trimmed;
            continue;
        }
        let Some((name, value)) = trimmed.split_once(':') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim().to_string();
        if name == "content-length" {
            length = value.parse().unwrap_or(0);
        }
        headers.push((name, value));
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).ok()?;
    let body = String::from_utf8(body).ok()?;
    Some(Seen {
        line: request_line,
        headers,
        body: serde_json::from_str(&body).unwrap_or(Value::Null),
    })
}

fn anthropic_stream(say: &Say) -> String {
    if let Say::SignedTool { tool, args } = say {
        let mut out = anthropic_stream(&Say::Tool { tool, args }).replace("\"index\":0", "\"index\":2");
        let mut blocks = String::new();
        for (event, body) in [
            ("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"prefix "}})),
            ("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"reasoning"}})),
            ("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"opaque/"}})),
            ("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"signed=="}})),
            ("content_block_stop", json!({"type":"content_block_stop","index":0})),
            ("content_block_start", json!({"type":"content_block_start","index":1,"content_block":{"type":"redacted_thinking","data":"opaque/redacted=="}})),
            ("content_block_stop", json!({"type":"content_block_stop","index":1})),
        ] { blocks.push_str(&format!("event: {event}\ndata: {body}\n\n")); }
        let at = out.find("event: content_block_start").unwrap();
        out.insert_str(at, &blocks);
        return out;
    }
    let mut out = String::new();
    let mut frame = |event: &str, data: Value| {
        out.push_str(&format!("event: {event}\ndata: {data}\n\n"));
    };
    frame(
        "message_start",
        json!({
            "type": "message_start",
            "message": {"model": "claude-test", "usage": {"input_tokens": 90}}
        }),
    );
    match say {
        Say::Text(text) => {
            frame(
                "content_block_start",
                json!({"type": "content_block_start", "index": 0,
                       "content_block": {"type": "text", "text": ""}}),
            );
            let half = text.chars().count() / 2;
            let (head, tail): (String, String) = (text.chars().take(half).collect(), text.chars().skip(half).collect());
            for piece in [head, tail] {
                frame(
                    "content_block_delta",
                    json!({"type": "content_block_delta", "index": 0,
                           "delta": {"type": "text_delta", "text": piece}}),
                );
            }
            frame(
                "content_block_stop",
                json!({"type": "content_block_stop", "index": 0}),
            );
            frame(
                "message_delta",
                json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"},
                       "usage": {"output_tokens": 8}}),
            );
        }
        Say::SignedTool { .. } => unreachable!(),
        Say::Tool { tool, args } => {
            frame(
                "content_block_start",
                json!({"type": "content_block_start", "index": 0,
                       "content_block": {"type": "tool_use", "id": "toolu_gate", "name": tool}}),
            );
            let (head, tail) = args.split_at(args.len() / 2);
            for piece in [head, tail] {
                frame(
                    "content_block_delta",
                    json!({"type": "content_block_delta", "index": 0,
                           "delta": {"type": "input_json_delta", "partial_json": piece}}),
                );
            }
            frame(
                "content_block_stop",
                json!({"type": "content_block_stop", "index": 0}),
            );
            frame(
                "message_delta",
                json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"},
                       "usage": {"output_tokens": 12}}),
            );
        }
    }
    frame("message_stop", json!({"type": "message_stop"}));
    out
}

fn gemini_stream(say: &Say) -> String {
    if let Say::SignedTool { tool, args } = say {
        return json!([{"candidates":[{"content":{"role":"model","parts":[
            {"text":"provider thought","thought":true,"thoughtSignature":"text/signed=="},
            {"functionCall":{"name":tool,"id":"native/call==","args":serde_json::from_str::<Value>(args).unwrap()},"thoughtSignature":"call/signed=="}
        ]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":90,"candidatesTokenCount":12}}]).to_string();
    }
    let chunks: Vec<Value> = match say {
        Say::SignedTool { .. } => unreachable!(),
        Say::Text(text) => {
            let half = text.chars().count() / 2;
            let (head, tail): (String, String) = (text.chars().take(half).collect(), text.chars().skip(half).collect());
            vec![
                json!({
                    "candidates": [{"content": {"role": "model", "parts": [{"text": head}]}}],
                    "modelVersion": "gemini-test"
                }),
                json!({
                    "candidates": [{
                        "content": {"role": "model", "parts": [{"text": tail}]},
                        "finishReason": "STOP"
                    }],
                    "usageMetadata": {"promptTokenCount": 90, "candidatesTokenCount": 8}
                }),
            ]
        }
        Say::Tool { tool, args } => vec![json!({
            "candidates": [{
                "content": {"role": "model", "parts": [{
                    "functionCall": {
                        "name": tool,
                        "args": serde_json::from_str::<Value>(args).expect("args are JSON")
                    }
                }]},
                "finishReason": "STOP"
            }],
            "usageMetadata": {"promptTokenCount": 90, "candidatesTokenCount": 12}
        })],
    };
    let bodies: Vec<String> = chunks
        .iter()
        .map(|c| serde_json::to_string_pretty(c).unwrap())
        .collect();
    format!("[{}]", bodies.join(",\n"))
}

fn vendor_config(provider_key: &str, model_id: &str, base_url: &str, extra: &str) -> String {
    format!(
        "[model]\nbackend = \"{provider_key}\"\nid = \"{model_id}\"\n\
         base_url = \"{base_url}\"\napi_key = \"vendor-test-key\"\n{extra}"
    )
}

const WRITE_GRANT: &str = "\n[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n";

#[test]
fn an_anthropic_model_completes_a_turn_against_the_real_binary() {
    let provider = VendorProvider::start(Vendor::Anthropic, vec![Say::Text("Yes, that holds.")]);
    let fixture = Fixture::new("anthropicturn");
    fixture.write_config(&vendor_config(
        "anthropic",
        "claude-test",
        &provider.base_url(),
        "",
    ));

    let run = fixture.cli(&["run", "does the argument hold?"]);
    assert!(run.ok, "the run failed: {}\n{}", run.stdout, run.stderr);

    let events = fixture.events();
    let turns = events_of(&events, "model_turn");
    assert_eq!(turns.len(), 1, "{events:?}");
    assert_eq!(
        turns[0]["payload"]["content"].as_str(),
        Some("Yes, that holds."),
        "both text frames must reach the answer"
    );
    assert_eq!(turns[0]["payload"]["finish_reason"], "stop");
    assert_eq!(turns[0]["payload"]["tokens_in"], 90);
    assert_eq!(turns[0]["payload"]["tokens_out"], 8);
}

#[test]
fn the_anthropic_request_is_the_vendors_own_shape_on_the_wire() {
    let provider = VendorProvider::start(Vendor::Anthropic, vec![Say::Text("ok")]);
    let fixture = Fixture::new("anthropicwire");
    fixture.write_config(&vendor_config(
        "anthropic",
        "claude-test",
        &provider.base_url(),
        "",
    ));
    fixture.cli(&["run", "hello"]);

    let requests = provider.requests();
    let request = requests.first().expect("no request was made");

    assert!(
        request.line.starts_with("POST /v1/messages"),
        "wrong endpoint: {}",
        request.line
    );
    assert_eq!(request.header("x-api-key"), Some("vendor-test-key"));
    assert_eq!(request.header("anthropic-version"), Some("2023-06-01"));
    assert_eq!(request.header("authorization"), None);

    assert!(
        request.body["system"].is_string(),
        "the assembled context prefix must be the top-level system field: {}",
        request.body
    );
    assert!(request.body["max_tokens"].is_number(), "{}", request.body);
    assert_eq!(request.body["stream"], true);
    let roles: Vec<&str> = request.body["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .filter_map(|m| m["role"].as_str())
        .collect();
    assert!(
        !roles.contains(&"system"),
        "Anthropic rejects a system role inside messages: {roles:?}"
    );
}

#[test]
fn an_anthropic_tool_call_runs_and_its_result_goes_back_with_the_matching_id() {
    let provider = VendorProvider::start(
        Vendor::Anthropic,
        vec![
            Say::Tool {
                tool: "Write",
                args: r#"{"path":"notes.md","content":"landed"}"#,
            },
            Say::Text("Written."),
        ],
    );
    let fixture = Fixture::new("anthropictool");
    fixture.write_config(&vendor_config(
        "anthropic",
        "claude-test",
        &provider.base_url(),
        WRITE_GRANT,
    ));

    let run = fixture.cli(&["run", "write the note"]);
    assert!(run.ok, "{}\n{}", run.stdout, run.stderr);

    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    assert_eq!(results.len(), 1, "{events:?}");
    assert_eq!(results[0]["payload"]["success"], true);
    assert_eq!(
        std::fs::read_to_string(fixture.project().join("notes.md")).unwrap(),
        "landed",
        "the arguments must reassemble from their fragments"
    );

    let requests = provider.requests();
    assert_eq!(
        requests.len(),
        2,
        "the turn did not continue after the tool"
    );
    let messages = requests[1].body["messages"].as_array().expect("messages");
    let assistant = messages
        .iter()
        .find(|m| m["role"] == "assistant")
        .expect("the assistant turn must be replayed");
    let tool_use = assistant["content"]
        .as_array()
        .expect("content blocks")
        .iter()
        .find(|b| b["type"] == "tool_use")
        .expect("a tool_use block");
    assert_eq!(tool_use["id"], "toolu_gate");
    assert_eq!(tool_use["name"], "Write");

    let result_block = messages
        .iter()
        .flat_map(|m| m["content"].as_array().into_iter().flatten())
        .find(|b| b["type"] == "tool_result")
        .expect("a tool_result block");
    assert_eq!(
        result_block["tool_use_id"], "toolu_gate",
        "the id must match the call it answers"
    );
}

#[test]
fn a_gemini_model_completes_a_turn_against_the_real_binary() {
    let provider = VendorProvider::start(Vendor::Gemini, vec![Say::Text("Yes, that holds.")]);
    let fixture = Fixture::new("geminiturn");
    fixture.write_config(&vendor_config(
        "google",
        "gemini-test",
        &provider.base_url(),
        "",
    ));

    let run = fixture.cli(&["run", "does the argument hold?"]);
    assert!(run.ok, "the run failed: {}\n{}", run.stdout, run.stderr);

    let events = fixture.events();
    let turns = events_of(&events, "model_turn");
    assert_eq!(turns.len(), 1, "{events:?}");
    assert_eq!(
        turns[0]["payload"]["content"].as_str(),
        Some("Yes, that holds."),
        "the answer spans two array elements, each pretty-printed over lines"
    );
    assert_eq!(turns[0]["payload"]["tokens_in"], 90);
}

#[test]
fn the_gemini_request_puts_the_model_in_the_path_and_the_key_in_a_header() {
    let provider = VendorProvider::start(Vendor::Gemini, vec![Say::Text("ok")]);
    let fixture = Fixture::new("geminiwire");
    fixture.write_config(&vendor_config(
        "google",
        "gemini-test",
        &provider.base_url(),
        "",
    ));
    fixture.cli(&["run", "hello"]);

    let requests = provider.requests();
    let request = requests.first().expect("no request was made");

    assert!(
        request
            .line
            .contains("/v1beta/models/gemini-test:streamGenerateContent"),
        "wrong endpoint: {}",
        request.line
    );
    assert!(
        !request.line.contains("/v1beta/v1beta"),
        "the version segment was doubled: {}",
        request.line
    );
    assert_eq!(
        request.header("x-goog-api-key"),
        Some("vendor-test-key"),
        "the key does not travel in a header for this adapter"
    );
    assert!(
        !request.line.contains("vendor-test-key"),
        "the key is in a URL, which every error string, proxy and access log \
         repeats: {}",
        request.line
    );
    assert_eq!(request.header("authorization"), None);
    assert_eq!(request.header("x-api-key"), None);

    assert!(request.body["contents"].is_array(), "{}", request.body);
    assert!(request.body.get("messages").is_none(), "{}", request.body);
    assert!(request.body.get("model").is_none(), "{}", request.body);
    assert!(
        request.body["systemInstruction"]["parts"][0]["text"].is_string(),
        "the assembled context prefix must be systemInstruction: {}",
        request.body
    );
}

#[test]
fn a_gemini_tool_call_runs_and_its_result_goes_back_named_for_the_function() {
    let provider = VendorProvider::start(
        Vendor::Gemini,
        vec![
            Say::Tool {
                tool: "Write",
                args: r#"{"path":"notes.md","content":"landed"}"#,
            },
            Say::Text("Written."),
        ],
    );
    let fixture = Fixture::new("geminitool");
    fixture.write_config(&vendor_config(
        "google",
        "gemini-test",
        &provider.base_url(),
        WRITE_GRANT,
    ));

    let run = fixture.cli(&["run", "write the note"]);
    assert!(run.ok, "{}\n{}", run.stdout, run.stderr);

    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    assert_eq!(results.len(), 1, "{events:?}");
    assert_eq!(results[0]["payload"]["success"], true);
    assert_eq!(
        std::fs::read_to_string(fixture.project().join("notes.md")).unwrap(),
        "landed"
    );

    let requests = provider.requests();
    assert_eq!(
        requests.len(),
        2,
        "the turn did not continue after the tool"
    );
    let contents = requests[1].body["contents"].as_array().expect("contents");
    let response = contents
        .iter()
        .flat_map(|c| c["parts"].as_array().into_iter().flatten())
        .find_map(|p| p.get("functionResponse"))
        .expect("a functionResponse part");
    assert_eq!(
        response["name"], "Write",
        "the response is matched to the call by function name"
    );

    let model_turn = contents
        .iter()
        .find(|c| c["role"] == "model")
        .expect("the assistant turn must be replayed as role `model`");
    assert!(
        model_turn["parts"]
            .as_array()
            .expect("parts")
            .iter()
            .any(|p| p.get("functionCall").is_some()),
        "{model_turn}"
    );
}

#[test]
fn an_unknown_backend_still_fails_and_says_which_one() {
    let fixture = Fixture::new("unknownbackend");
    fixture.write_config(&vendor_config(
        "not-a-provider",
        "someone/model",
        "http://127.0.0.1:1",
        "",
    ));
    let run = fixture.cli(&["run", "hello"]);
    let output = format!("{}{}", run.stdout, run.stderr);
    assert!(
        output.contains("not-a-provider"),
        "the failure must name the backend: {output}"
    );
    assert!(
        !output.trim().is_empty(),
        "a refused backend must produce a message at all: {output:?}"
    );
}


fn replay_refusal(vendor: Vendor, body: &Value, index: usize, required: bool) -> Option<&'static str> {
    if vendor == Vendor::Anthropic {
        if let Some(budget) = body["thinking"]["budget_tokens"].as_u64()
            && body["max_tokens"].as_u64().unwrap_or(0) <= budget
        {
            return Some("max_tokens must exceed the thinking budget");
        }
        if required && index > 0 {
            let blocks = body["messages"].as_array().and_then(|messages| messages.iter().rev().find(|message| message["role"] == "assistant")).and_then(|message| message["content"].as_array());
            let Some(blocks) = blocks else { return Some("assistant thinking blocks are required with tool use"); };
            if blocks.first() != Some(&json!({"type":"thinking","thinking":"prefix reasoning","signature":"opaque/signed=="})) || blocks.get(1) != Some(&json!({"type":"redacted_thinking","data":"opaque/redacted=="})) || blocks.get(2).is_none_or(|block| block["type"] != "tool_use") {
                return Some("the original thinking blocks and signatures must precede tool use");
            }
        }
    } else if required && index > 0 {
        let parts = body["contents"].as_array().and_then(|contents| contents.iter().rev().find(|content| content["role"] == "model")).and_then(|content| content["parts"].as_array());
        let Some(parts) = parts else { return Some("a signed function call is required"); };
        if parts.first() != Some(&json!({"text":"provider thought","thought":true,"thoughtSignature":"text/signed=="})) || parts.get(1).is_none_or(|part| part["functionCall"].is_null() || part["thoughtSignature"] != "call/signed==") {
            return Some("thought signatures must remain on their original response parts");
        }
        if parts.get(1).is_none_or(|part| part["functionCall"]["id"] != "native/call==") { return Some("the original native function call id is required"); }
        let answer = body["contents"].as_array().and_then(|contents| contents.iter().rev().find(|content| content["parts"][0].get("functionResponse").is_some()));
        if answer.is_none_or(|answer| answer["parts"][0]["functionResponse"]["id"] != "native/call==") { return Some("the native function call id must return on its function response"); }
    }
    None
}

fn raw_provider_status(provider: &VendorProvider, body: Value) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", provider.port)).unwrap();
    stream.set_read_timeout(Some(std::time::Duration::from_secs(3))).unwrap();
    let body = body.to_string();
    write!(stream, "POST /v1/messages HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response.lines().next().unwrap().to_string()
}

#[test]
fn a_native_provider_refuses_missing_replay_and_accepts_the_original_blocks() {
    let started = std::time::Instant::now();
    for vendor in [Vendor::Anthropic, Vendor::Gemini] {
        let provider = VendorProvider::start(vendor, vec![Say::SignedTool { tool:"Write", args:r#"{"path":"note.md","content":"kept"}"# }, Say::Text("Accepted.")]);
        assert!(raw_provider_status(&provider, json!({"max_tokens":8192})).contains("200"));
        assert!(raw_provider_status(&provider, json!({"messages":[],"contents":[]})).contains("400"));
        let body = if vendor == Vendor::Anthropic { json!({"messages":[{"role":"assistant","content":[
            {"type":"thinking","thinking":"prefix reasoning","signature":"opaque/signed=="},
            {"type":"redacted_thinking","data":"opaque/redacted=="},{"type":"tool_use"}
        ]}]}) } else { json!({"contents":[{"role":"model","parts":[
            {"text":"provider thought","thought":true,"thoughtSignature":"text/signed=="},
            {"functionCall":{"name":"Write","id":"native/call=="},"thoughtSignature":"call/signed=="}
        ]},{"role":"user","parts":[{"functionResponse":{"name":"Write","id":"native/call==","response":{"result":"kept"}}}]}]}) };
        assert!(raw_provider_status(&provider, body.clone()).contains("200"));
        if vendor == Vendor::Gemini {
            let mut without_response_id = body.clone();
            without_response_id["contents"][1]["parts"][0]["functionResponse"].as_object_mut().unwrap().remove("id");
            assert!(raw_provider_status(&provider, without_response_id).contains("400"));
            let mut without_native_ids = body;
            without_native_ids["contents"][0]["parts"][1]["functionCall"].as_object_mut().unwrap().remove("id");
            without_native_ids["contents"][1]["parts"][0]["functionResponse"].as_object_mut().unwrap().remove("id");
            assert!(raw_provider_status(&provider, without_native_ids).contains("400"));
        }
    }
    eprintln!("Native replay refusal controls measured in {:?}", started.elapsed());
}

#[test]
fn an_anthropic_tool_follow_up_keeps_signed_and_redacted_thinking() {
    let started = std::time::Instant::now();
    let provider = VendorProvider::start(Vendor::Anthropic, vec![Say::SignedTool { tool:"Write", args:r#"{"path":"notes.md","content":"kept"}"# }, Say::Text("Replay accepted.")]);
    let fixture = Fixture::new("thinking-tool-replay");
    fixture.write_config(&vendor_config("anthropic", "claude-test", &provider.base_url(), &format!("reasoning_effort = \"medium\"\n{WRITE_GRANT}")));
    let run = fixture.cli(&["run", "write the note"]);
    assert!(run.all().contains("Replay accepted."), "{}", run.all());
    assert_eq!(provider.requests().len(), 2, "{}", run.all());
    assert_eq!(std::fs::read_to_string(fixture.project().join("notes.md")).unwrap(), "kept");
    eprintln!("Anthropic signed tool continuation measured in {:?}", started.elapsed());
}

#[test]
fn a_gemini_tool_follow_up_keeps_signatures_on_the_original_parts() {
    let started = std::time::Instant::now();
    let provider = VendorProvider::start(Vendor::Gemini, vec![Say::SignedTool { tool:"Write", args:r#"{"path":"notes.md","content":"kept"}"# }, Say::Text("Replay accepted.")]);
    let fixture = Fixture::new("signed-function-replay");
    fixture.write_config(&vendor_config("google", "gemini-test", &provider.base_url(), WRITE_GRANT));
    let run = fixture.cli(&["run", "write the note"]);
    assert!(run.all().contains("Replay accepted."), "{}", run.all());
    assert_eq!(provider.requests().len(), 2, "{}", run.all());
    assert_eq!(std::fs::read_to_string(fixture.project().join("notes.md")).unwrap(), "kept");
    eprintln!("Gemini signed tool continuation measured in {:?}", started.elapsed());
}

#[test]
fn the_anthropic_thinking_budget_leaves_room_within_the_output_ceiling() {
    let started = std::time::Instant::now();
    for (effort, cap) in [("medium", None), ("high", None), ("max", None), ("high", Some(6000))] {
        let provider = VendorProvider::start(Vendor::Anthropic, vec![Say::Text("Budget accepted.")]);
        let fixture = Fixture::new(&format!("thinking-ceiling-{effort}-{cap:?}"));
        let limit = cap.map(|cap| format!("max_tokens = {cap}\n")).unwrap_or_default();
        fixture.write_config(&vendor_config("anthropic", "claude-test", &provider.base_url(), &format!("reasoning_effort = \"{effort}\"\n{limit}")));
        let run = fixture.cli(&["run", "answer the question"]);
        assert!(run.all().contains("Budget accepted."), "{effort}, {cap:?}: {}", run.all());
        let requests = provider.requests();
        assert_eq!(requests.len(), 1, "{}", run.all());
        let body = &requests[0].body;
        assert!(body["max_tokens"].as_u64().unwrap() > body["thinking"]["budget_tokens"].as_u64().unwrap());
        if let Some(cap) = cap { assert_eq!(body["max_tokens"], cap); }
        let room = body["max_tokens"].as_u64().unwrap() - body["thinking"]["budget_tokens"].as_u64().unwrap();
        let wanted = cap.map_or(4096, |cap: u64| 4096.min(cap - 1024));
        assert!(room >= wanted, "{effort}, {cap:?}: the thinking budget leaves {room} tokens for the answer, so a turn that thinks to its budget is cut off before it answers: {body}");
        if effort == "max" && cap.is_none() {
            assert!(body["max_tokens"].as_u64().unwrap() <= 32_000, "the default output ceiling at the top effort is above the 32,000 some Claude models allow, so every turn is refused: {body}");
            assert!(body["thinking"]["budget_tokens"].as_u64().unwrap() >= 16_384, "the top effort was cut below the high effort's budget: {body}");
        }
    }
    eprintln!("Anthropic thinking/output ceilings measured in {:?}", started.elapsed());
}


#[test]
fn a_small_output_ceiling_refuses_an_impossible_manual_thinking_budget() {
    let started = std::time::Instant::now();
    for cap in [1024, 1025] {
        let provider = VendorProvider::start(Vendor::Anthropic, vec![Say::Text("Budget accepted.")]);
        let fixture = Fixture::new(&format!("small-thinking-ceiling-{cap}"));
        fixture.write_config(&vendor_config("anthropic", "claude-test", &provider.base_url(), &format!("reasoning_effort = \"medium\"\nmax_tokens = {cap}\n")));
        let run = fixture.cli(&["run", "answer the question"]);
        if cap == 1024 {
            assert!(provider.requests().is_empty(), "an impossible thinking budget reached the provider: {}", run.all());
            assert!(run.all().contains("1024") && run.all().contains("max_tokens"), "{}", run.all());
        } else {
            assert!(run.all().contains("Budget accepted."), "{}", run.all());
            assert_eq!(provider.requests()[0].body["thinking"]["budget_tokens"], 1024);
        }
    }
    eprintln!("Manual thinking minimum measured in {:?}", started.elapsed());
}

#[test]
fn a_one_character_wide_reply_streams_from_both_builders() {
    for reply in ["é", "ok", "日本"] {
        assert!(anthropic_stream(&Say::Text(reply)).contains("text_delta"), "{reply}");
        assert!(gemini_stream(&Say::Text(reply)).contains("candidates"), "{reply}");
    }
}

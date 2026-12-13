use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}};
use std::time::{Duration, Instant};
use resolute::gateway::{self, AdapterError, BackendAdapter, CompletionRequest, StreamChunk};
use tokio_stream::StreamExt;

#[path = "common/reads.rs"]
mod reads;

struct Proxy {
    url: String,
    count: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Proxy {
    fn new(status: u16, header: &str, body: &str, kind: &str, recover: bool, trickle: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind local response proxy");
        listener.set_nonblocking(true).expect("bound accept loop");
        let address = listener.local_addr().expect("proxy address");
        let count = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let seen = count.clone();
        let done = stop.clone();
        let header = header.to_string();
        let body = body.to_string();
        let kind = kind.to_string();
        let worker = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(90);
            while !done.load(Ordering::SeqCst) && Instant::now() < deadline {
                let mut stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => { std::thread::sleep(Duration::from_millis(2)); continue; }
                    Err(error) => panic!("accept failed: {error}"),
                };
                stream.set_read_timeout(Some(Duration::from_secs(3))).expect("bound request read");
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).expect("read request headers");
                    request.push(byte[0]);
                }
                let text = String::from_utf8(request).expect("request headers");
                let length = text.lines().find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length: ").map(str::to_string)).expect("request length").parse::<usize>().expect("numeric length");
                let mut payload = vec![0; length];
                stream.read_exact(&mut payload).expect("read request body");
                let attempt = seen.fetch_add(1, Ordering::SeqCst) + 1;
                println!("PROXY attempt={attempt} request={:?}", text.lines().next().expect("request line"));
                let (status, reply) = if recover && attempt > 1 { (200, success(&kind)) } else { (status, body.clone()) };
                if status == 0 { continue; }
                let content_type = match header.to_ascii_lowercase().contains("content-type:") {
                    true => "",
                    false if kind == "gemini" => "Content-Type: application/json\r\n",
                    false => "Content-Type: text/event-stream\r\n",
                };
                let reply_head = format!("HTTP/1.1 {status} Response\r\n{content_type}Content-Length: {}\r\n{header}Connection: close\r\n\r\n", if trickle { reply.len() * 8 } else { reply.len() });
                stream.write_all(reply_head.as_bytes()).expect("write response headers");
                for _ in 0..if trickle { 8 } else { 1 } {
                    if trickle { std::thread::sleep(Duration::from_millis(400)); }
                    if let Err(error) = stream.write_all(reply.as_bytes()) {
                        println!("PROXY client closed response: {error}");
                        break;
                    }
                }
            }
        });
        Self { url: format!("http://{address}"), count, stop, worker: Some(worker) }
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.worker.take().expect("worker present").join().expect("proxy finished");
    }
}

fn success(kind: &str) -> String {
    match kind {
        "anthropic" => "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":1}}}\n\nevent: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".into(),
        "gemini" => "[{\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"done\"}]},\"finishReason\":\"STOP\"}]}]".into(),
        _ => "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".into(),
    }
}

fn adapter(kind: &str, url: &str, timeout: u64) -> Box<dyn BackendAdapter> {
    match kind {
        "anthropic" => Box::new(gateway::anthropic::Adapter::new(url, None, timeout).expect("adapter")),
        "gemini" => Box::new(gateway::gemini::Adapter::new(url, None, timeout).expect("adapter")),
        "llama_cpp" => Box::new(gateway::openai::Adapter::for_backend(gateway::AdapterId::LlamaCpp, url, None, timeout).expect("adapter")),
        _ => Box::new(gateway::openai::Adapter::new(url, None, timeout).expect("adapter")),
    }
}

async fn attempt(adapter: &dyn BackendAdapter) -> Result<(), AdapterError> {
    let mut request = CompletionRequest::new("test/model", Vec::new());
    request.stream = true;
    let mut stream = adapter.complete(request);
    while let Some(chunk) = stream.next().await {
        if matches!(chunk?, StreamChunk::Completion(_)) { return Ok(()); }
    }
    panic!("adapter ended without completion or error");
}

#[tokio::test]
async fn provider_rate_limits_keep_their_words_and_retry_delay() {
    for kind in ["openai", "anthropic", "gemini", "llama_cpp"] {
        for words in ["Rate limit exceeded: free-models-per-day", "Transient request limit reached"] {
            let body = serde_json::json!({"error": {"message": words}}).to_string();
            let proxy = Proxy::new(429, "Retry-After: 7\r\n", &body, kind, false, false);
            let err = attempt(adapter(kind, &proxy.url, 5).as_ref()).await.expect_err("provider refused");
            assert_eq!(err.kind(), "rate_limit");
            assert!(err.to_string().contains(words), "{kind}: {err}");
            assert!(err.to_string().contains("7s"), "{kind}: {err}");
            let notice = gateway::fallback::retry_notice(&err, "test/model", 1, Duration::from_secs(7), &Default::default());
            assert!(notice.contains(words), "{kind}: {notice}");
        }
    }
}

#[tokio::test]
async fn provider_tool_route_refusals_explain_the_route() {
    for status in [400, 404] {
        for words in ["No endpoints found that support tool use", "This route does not support tool calls"] {
            let body = serde_json::json!({"error": {"message": words}}).to_string();
            let proxy = Proxy::new(status, "", &body, "openai", false, false);
            let err = attempt(adapter("openai", &proxy.url, 5).as_ref()).await.expect_err("provider refused");
            let shown = err.to_string();
            assert!(shown.contains("this model, as routed by the provider, does not accept tool calls; choose a model that does, or a provider route that offers tools"), "{shown}");
            assert!(shown.contains(words), "{shown}");
            assert!(!shown.contains("base_url"), "{shown}");
        }
    }
}

fn offering(tools: usize, from_mcp: usize) -> CompletionRequest {
    let mut request = CompletionRequest::new("test/model", Vec::new());
    request.stream = true;
    request.tools = (0..tools)
        .map(|n| {
            let name = if n < tools - from_mcp { format!("native_{n}") } else { format!("mcp__big__tool_{n}") };
            serde_json::json!({"type": "function", "function": {"name": name, "parameters": {"type": "object"}}})
        })
        .collect();
    request
}

async fn attempt_offering(adapter: &dyn BackendAdapter, request: CompletionRequest) -> Result<(), AdapterError> {
    let mut stream = adapter.complete(request);
    while let Some(chunk) = stream.next().await {
        if matches!(chunk?, StreamChunk::Completion(_)) { return Ok(()); }
    }
    panic!("adapter ended without completion or error");
}

#[tokio::test]
async fn a_provider_refusing_too_many_tools_says_how_many_the_turn_offered_and_how_to_offer_fewer() {
    let words = "Invalid 'tools': array too long. Expected an array with maximum length 128, but got an array with length 160 instead.";
    for kind in ["openai", "llama_cpp"] {
        let body = serde_json::json!({"error": {"message": words, "type": "invalid_request_error", "param": "tools"}}).to_string();
        let proxy = Proxy::new(400, "", &body, kind, true, false);
        let err = attempt_offering(adapter(kind, &proxy.url, 5).as_ref(), offering(160, 130)).await.expect_err("provider refused");
        let shown = err.to_string();
        assert_eq!(proxy.count.load(Ordering::SeqCst), 1, "{kind}: a refusal of too many tools was sent again: {shown}");
        assert!(!err.may_retry() && !err.may_fall_back(), "{kind}: a refusal of too many tools may be retried or fall back: {shown}");
        for said in ["160 tools", "130 of them from connected MCP servers", "Remove an MCP server", "and start a new session", words] {
            assert!(shown.contains(said), "{kind}: the refusal of too many tools does not say {said:?}: {shown}");
        }
        for retired in ["tools_per_server", "Tools per server", "Settings -> MCP"] {
            assert!(!shown.contains(retired), "{kind}: the refusal of too many tools still points at the retired tool limit ({retired:?}): {shown}");
        }
    }
    let proxy = Proxy::new(400, "", &serde_json::json!({"error": {"message": words}}).to_string(), "openai", false, false);
    let shown = attempt_offering(adapter("openai", &proxy.url, 5).as_ref(), offering(140, 0)).await.expect_err("provider refused").to_string();
    assert!(shown.contains("140 tools") && shown.contains(words), "a refusal of too many tools with none from MCP servers does not give the count: {shown}");
    assert!(!shown.contains("MCP"), "a refusal of too many tools with none from MCP servers points at MCP: {shown}");
    let other = "Invalid 'messages': array too long. Expected an array with maximum length 2048, but got an array with length 4096 instead.";
    let body = serde_json::json!({"error": {"message": other}}).to_string();
    let proxy = Proxy::new(400, "", &body, "openai", false, false);
    let err = attempt_offering(adapter("openai", &proxy.url, 5).as_ref(), offering(160, 130)).await.expect_err("provider refused");
    let shown = err.to_string();
    assert!(shown.contains(other) && !shown.contains("Remove an MCP server"), "the control failed: a refusal that is not about tools was read as one: {shown}");
}

#[tokio::test]
async fn provider_payment_refusals_explain_billing_and_balance() {
    for kind in ["openai", "anthropic", "gemini", "llama_cpp"] {
        let words = "Insufficient credits for this request";
        let body = serde_json::json!({"error": {"message": words}}).to_string();
        let proxy = Proxy::new(402, "", &body, kind, false, false);
        let err = attempt(adapter(kind, &proxy.url, 5).as_ref()).await.expect_err("provider refused");
        let shown = err.to_string();
        assert!(shown.contains("provider declined to bill this call"), "{kind}: {shown}");
        assert!(shown.contains(words), "{kind}: {shown}");
        assert!(shown.contains("resolute usage --balance"), "{kind}: {shown}");
        assert!(!shown.contains("invalid request"), "{kind}: {shown}");
    }
}


#[tokio::test]
async fn deterministic_content_is_one_request() {
    for kind in ["openai", "anthropic", "gemini", "llama_cpp"] {
        let wrong_shape = if kind == "gemini" { "[{}]" } else { "data: {}\n\n" };
        for body in ["", "<html>not a model stream</html>", wrong_shape] {
            let proxy = Proxy::new(200, "", body, kind, false, false);
            let client = adapter(kind, &proxy.url, 3);
            let error = attempt(client.as_ref()).await.expect_err("content fault");
            let policy = gateway::fallback::policy_for(&error);
            for _ in 0..policy.retries { let _ = attempt(client.as_ref()).await; }
            println!("CONTENT adapter={kind} body={body:?} class={} requests={}", error.kind(), proxy.count.load(Ordering::SeqCst));
            assert_eq!(proxy.count.load(Ordering::SeqCst), 1);
            assert_eq!(error.kind(), "parse_error");
        }
    }
}

#[tokio::test]
async fn a_body_that_is_not_a_stream_says_what_came_back_instead() {
    let proxy = Proxy::new(
        200,
        "Content-Type: text/html\r\n",
        "<html>an address that serves pages, not a model</html>",
        "openai",
        false,
        false,
    );
    let client = adapter("openai", &proxy.url, 3);
    let error = attempt(client.as_ref()).await.expect_err("content fault");
    let policy = gateway::fallback::policy_for(&error);
    for _ in 0..policy.retries {
        let _ = attempt(client.as_ref()).await;
    }

    assert_eq!(
        proxy.count.load(Ordering::SeqCst),
        1,
        "an address that answers with a document rather than a stream was asked again, which \
         cannot change the answer and costs the operator the whole backoff before they are told"
    );
    let said = error.to_string();
    assert!(
        said.contains("text/html"),
        "the operator is not told what came back, so an address that serves pages reads as a \
         network problem rather than the wrong address: {said}"
    );
    assert!(
        said.contains("text/event-stream"),
        "the operator is not told what was expected, so they have nothing to compare against: \
         {said}"
    );
}

#[tokio::test]
async fn every_status_row_is_driven_through_the_proxy() {
    for status in 300..=600 {
        let proxy = Proxy::new(status, "", "{}", "openai", false, false);
        let client = adapter("openai", &proxy.url, 3);
        let error = attempt(client.as_ref()).await.expect_err("status fault");
        let policy = gateway::fallback::policy_for(&error);
        for _ in 0..policy.retries { let _ = attempt(client.as_ref()).await; }
        println!("STATUS {status} class={} disposition={:?} retries={} backoff={:?} fallback={} requests={}", error.kind(), error.disposition(), policy.retries, gateway::fallback::backoff_for(&error, 1), policy.may_fall_back, proxy.count.load(Ordering::SeqCst));
        let expected = match status { 408 | 429 | 500 | 502..=504 => 4, 529 => 2, _ => 1 };
        assert_eq!(proxy.count.load(Ordering::SeqCst), expected, "HTTP {status}");
    }
}

#[tokio::test]
async fn retry_after_delays_a_successful_retry_on_every_adapter() {
    for kind in ["openai", "anthropic", "gemini", "llama_cpp"] {
        for status in [429, 503, 529] {
            let proxy = Proxy::new(status, "Retry-After: 1\r\n", "{}", kind, true, false);
            let client = adapter(kind, &proxy.url, 5);
            let error = attempt(client.as_ref()).await.expect_err("first attempt fails");
            let delay = gateway::fallback::backoff_for(&error, 1);
            assert!(gateway::fallback::policy_for(&error).retries > 0, "{error}");
            assert_eq!(delay, Duration::from_secs(1), "{kind} HTTP {status}");
            let started = Instant::now();
            tokio::time::sleep(delay).await;
            attempt(client.as_ref()).await.expect("transient failure recovers");
            println!("RETRY adapter={kind} status={status} elapsed={:?} requests={}", started.elapsed(), proxy.count.load(Ordering::SeqCst));
            assert!(started.elapsed() >= delay);
            assert_eq!(proxy.count.load(Ordering::SeqCst), 2);
        }
    }
}

#[tokio::test]
async fn a_trickle_cannot_extend_the_whole_attempt_deadline() {
    for kind in ["openai", "anthropic", "gemini", "llama_cpp"] {
    let body = if kind == "gemini" { " " } else { ": heartbeat\n\n" };
    let proxy = Proxy::new(200, "", body, kind, false, true);
    let client = adapter(kind, &proxy.url, 1);
    let started = Instant::now();
    let error = attempt(client.as_ref()).await.expect_err("deadline stops the trickle");
    let elapsed = started.elapsed();
    println!("DEADLINE adapter={kind} elapsed={elapsed:?} class={}", error.kind());
    assert!(elapsed < Duration::from_secs(2), "trickle ran past whole-attempt deadline: {elapsed:?}");
    assert_eq!(error.kind(), "network_error");
    }
}

#[tokio::test]
async fn a_connection_reset_retries_and_completes() {
    let proxy = Proxy::new(0, "", "", "openai", true, false);
    let client = adapter("openai", &proxy.url, 3);
    let error = attempt(client.as_ref()).await.expect_err("reset fails the first attempt");
    assert_eq!(error.kind(), "network_error");
    assert_eq!(gateway::fallback::policy_for(&error).retries, 3);
    attempt(client.as_ref()).await.expect("next attempt completes");
    assert_eq!(proxy.count.load(Ordering::SeqCst), 2);
    println!("RESET class={} requests=2 completed=true", error.kind());
}

#[tokio::test]
async fn a_stream_cut_while_the_model_was_still_reasoning_retries_and_completes() {
    let frame = |field: &str, said: &str| format!("data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"\",\"{field}\":\"{said}\"}},\"finish_reason\":null}}]}}\n\n");
    for field in ["reasoning", "reasoning_content"] {
        let cut = [frame(field, "Reading"), frame(field, " the board"), frame(field, " first.")].concat();
        let proxy = Proxy::new(200, "", &cut, "openai", true, false);
        let client = adapter("openai", &proxy.url, 3);
        let error = attempt(client.as_ref()).await.expect_err("a cut stream is not a completion");
        assert_eq!(
            error.kind(),
            "network_error",
            "a stream the provider cut while its model was reasoning (`{field}`) was taken as a reply nobody can read, which ends the session instead of trying again: {error:?}"
        );
        assert!(gateway::fallback::policy_for(&error).retries > 0);
        attempt(client.as_ref()).await.expect("the next attempt completes");
        assert_eq!(proxy.count.load(Ordering::SeqCst), 2);
    }
    let proxy = Proxy::new(200, "", "data: {}\n\ndata: {}\n\n", "openai", false, false);
    let error = attempt(adapter("openai", &proxy.url, 3).as_ref()).await.expect_err("empty frames");
    assert_eq!(error.kind(), "parse_error", "control: frames that hold nothing at all are no longer a parse error");
}

#[tokio::test]
async fn a_stream_cut_while_a_claude_or_gemini_model_was_thinking_retries_and_completes() {
    let anthropic = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"Reading the board first.\"}}\n\n",
    );
    let gemini = "[{\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Reading the board first.\",\"thought\":true}]}}]},";
    for (kind, cut) in [("anthropic", anthropic), ("gemini", gemini)] {
        let proxy = Proxy::new(200, "", cut, kind, true, false);
        let client = adapter(kind, &proxy.url, 3);
        let error = attempt(client.as_ref()).await.expect_err("a cut stream is not a completion");
        assert_eq!(
            error.kind(),
            "network_error",
            "a {kind} stream cut while its model was thinking was taken as a reply nobody can read, which ends the session instead of trying again: {error:?}"
        );
        attempt(client.as_ref()).await.expect("the next attempt completes");
        assert_eq!(proxy.count.load(Ordering::SeqCst), 2, "{kind}");
    }
}

#[tokio::test]
async fn a_refusal_the_model_streams_reaches_the_session_as_its_answer() {
    let refusal = "data: {\"choices\":[{\"index\":0,\"delta\":{\"refusal\":\"That request is declined.\"},\"finish_reason\":null}]}\n\ndata: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    let proxy = Proxy::new(200, "", refusal, "openai", false, false);
    let client = adapter("openai", &proxy.url, 3);
    let mut request = CompletionRequest::new("test/model", Vec::new());
    request.stream = true;
    let mut stream = client.complete(request);
    let mut said = String::new();
    while let Some(chunk) = stream.next().await {
        if let StreamChunk::TextDelta(text) = chunk.expect("the refusal stream completes") {
            said.push_str(&text);
        }
    }
    assert_eq!(said, "That request is declined.", "a refusal the model streamed never reached the session");
}

#[tokio::test]
async fn http_dates_are_preserved_on_every_adapter() {
    for kind in ["openai", "anthropic", "gemini", "llama_cpp"] {
        let proxy = Proxy::new(429, "Retry-After: Sun, 06 Nov 1994 08:49:37 GMT\r\n", "{}", kind, true, false);
        let client = adapter(kind, &proxy.url, 3);
        let error = attempt(client.as_ref()).await.expect_err("first attempt fails");
        assert_eq!(gateway::fallback::backoff_for(&error, 1), Duration::ZERO);
        attempt(client.as_ref()).await.expect("expired date permits retry now");
        println!("HTTP_DATE adapter={kind} delay=0 requests={}", proxy.count.load(Ordering::SeqCst));
    }
}

#[test]
fn every_error_disposition_agrees_with_its_policy() {
    let errors = [
        AdapterError::NetworkError("reset".into()),
        AdapterError::AuthError("credentials".into()),
        AdapterError::RateLimitError { retry_after: None, detail: String::new() },
        AdapterError::ModelNotFound("model".into()),
        AdapterError::ModelOverloaded("capacity".into()),
        AdapterError::ModelRefusal("refusal".into()),
        AdapterError::PermissionDenied("model permission".into()),
        AdapterError::InvalidRequest("request".into()),
        AdapterError::ParseError("body".into()),
        AdapterError::BackendError("unclassified server error".into()),
        AdapterError::Unknown("unclassified status".into()),
        gateway::error::from_status(503, "capacity", false, None),
    ];
    for error in &errors {
        let policy = gateway::fallback::policy_for(error);
        println!("CLASS {} disposition={:?} retries={} backoff={:?} fallback={}", error.kind(), error.disposition(), policy.retries, gateway::fallback::backoff_for(error, 1), policy.may_fall_back);
        assert_eq!(error.may_retry(), policy.retries > 0, "{error}");
        assert_eq!(error.may_fall_back(), policy.may_fall_back, "{error}");
    }
    let dispositions: std::collections::BTreeSet<String> = errors.iter().map(|error| format!("{:?}", error.disposition())).collect();
    assert!(
        dispositions.len() > 1,
        "every error here has the same disposition, so the agreement asserted above holds \
         trivially and this gate is measuring nothing: {dispositions:?}"
    );
}

#[tokio::test]
async fn retry_after_distinguishes_temporary_payload_and_server_errors() {
    for status in [413, 599] {
        let proxy = Proxy::new(status, "Retry-After: 1\r\n", "{}", "openai", true, false);
        let client = adapter("openai", &proxy.url, 3);
        let error = attempt(client.as_ref()).await.expect_err("first attempt fails");
        assert_eq!(gateway::fallback::policy_for(&error).retries, 3);
        let delay = gateway::fallback::backoff_for(&error, 1);
        assert_eq!(delay, Duration::from_secs(1));
        tokio::time::sleep(delay).await;
        attempt(client.as_ref()).await.expect("explicitly temporary error recovers");
        println!("TEMPORARY HTTP {status} delay={delay:?} requests={}", proxy.count.load(Ordering::SeqCst));
    }
}

#[tokio::test]
async fn a_retry_after_longer_than_the_model_timeout_is_not_waited_out_on_any_adapter() {
    for kind in ["openai", "anthropic", "gemini", "llama_cpp"] {
        let proxy = Proxy::new(429, "Retry-After: 100000\r\n", "{}", kind, true, false);
        let client = adapter(kind, &proxy.url, 5);
        let error = attempt(client.as_ref()).await.expect_err("first attempt fails");
        let longest = client.attempt_timeout();
        assert_eq!(longest, Some(Duration::from_secs(5)), "{kind} does not say how long one attempt may take");
        let limits = resolute::gateway::manifest::Fallback::default();
        let progress = gateway::fallback::Progress::default();
        let alone = gateway::fallback::next_step(&error, "test/model", &[], &limits, &progress, longest);
        assert!(
            matches!(&alone, gateway::fallback::Step::SessionError { notice } if notice.contains("100000s")),
            "{kind}: a provider asking for a wait of 100000s held the turn: {alone:?}"
        );
        let chained = gateway::fallback::next_step(&error, "test/model", &["other/model".to_string()], &limits, &progress, longest);
        assert!(matches!(chained, gateway::fallback::Step::FallBack { .. }), "{kind}: a fallback model was configured and not used: {chained:?}");
        println!("LONG_WAIT adapter={kind} asked=100000s longest={longest:?} -> {alone:?}");
    }
}

fn a_provider_that_stalls(kind: &str, answers_first: bool) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind stalling provider");
    let address = listener.local_addr().expect("stalling provider address");
    let first = match kind {
        "anthropic" => "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":1}}}\n\n",
        "gemini" => "[{\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"par\"}]}}]}",
        _ => "data: {\"choices\":[{\"delta\":{\"content\":\"par\"}}]}\n\n",
    };
    let content_type = if kind == "gemini" { "application/json" } else { "text/event-stream" };
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else { return };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
        let mut request = Vec::new();
        let mut byte = [0];
        while !request.ends_with(b"\r\n\r\n") && stream.read_exact(&mut byte).is_ok() {
            request.push(byte[0]);
        }
        if answers_first {
            let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nConnection: close\r\n\r\n{first}").as_bytes());
            let _ = stream.flush();
        }
        std::thread::sleep(Duration::from_secs(6));
    });
    format!("http://{address}")
}

#[tokio::test]
async fn an_attempt_that_runs_past_the_model_timeout_is_one_timeout_on_every_adapter() {
    for kind in ["openai", "anthropic", "gemini", "llama_cpp"] {
        for answers_first in [false, true] {
            let url = a_provider_that_stalls(kind, answers_first);
            let client = adapter(kind, &url, 1);
            let started = Instant::now();
            let error = attempt(client.as_ref()).await.expect_err("a stalled provider cannot complete");
            let took = started.elapsed();
            println!("STALL adapter={kind} answers_first={answers_first} took={took:?} error={error}");
            assert!(took < Duration::from_secs(3), "{kind}: a 1s attempt ran {took:?}");
            assert!(
                error.is_timeout(),
                "{kind} (answered first: {answers_first}): an attempt that ran out of time is not known as a timeout, so the session log records no timeout for it: {error}"
            );
            assert!(
                error.to_string().contains("1s limit (`model_timeout_sec`"),
                "{kind} (answered first: {answers_first}): the timeout does not name the limit it ran past: {error}"
            );
        }
    }
}

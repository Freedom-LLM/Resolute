use std::time::Duration;

use serde_json::{Map, Value};

use super::error::{self, AdapterError};
use super::{
    CompletionRequest, CompletionResponse, FinishReason, StreamChunk, ToolCall, ToolCallDelta,
    Usage,
};

pub const PATH: &str = "/v1beta/models/{model}:generateContent";

const VERSION_SEGMENT: &str = "/v1beta";

const STREAM_METHOD: &str = ":streamGenerateContent";
const UNARY_METHOD: &str = ":generateContent";

pub fn endpoint(base_url: &str, model: &str, stream: bool) -> String {
    let base = base_url.trim_end_matches('/');
    let base = base.strip_suffix(VERSION_SEGMENT).unwrap_or(base);
    let method = if stream { STREAM_METHOD } else { UNARY_METHOD };
    format!(
        "{base}{}{}",
        PATH.replace("{model}", &path_segment(model))
            .trim_end_matches(UNARY_METHOD),
        method
    )
}

fn path_segment(model: &str) -> String {
    let mut out = String::with_capacity(model.len());
    for byte in model.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                out.push(byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

pub fn api_key_header(api_key: &str) -> (&'static str, String) {
    ("x-goog-api-key", api_key.to_string())
}

pub fn finish_reason(raw: &str) -> Option<FinishReason> {
    Some(match raw {
        "STOP" => FinishReason::Stop,
        "MAX_TOKENS" => FinishReason::Length,
        "SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII"
        | "IMAGE_SAFETY" | "IMAGE_PROHIBITED_CONTENT" => {
            FinishReason::ContentFilter
        }
        "MALFORMED_FUNCTION_CALL" => FinishReason::Error,
        _ => return None,
    })
}

pub const CALL_MARK: char = '#';

pub fn call_id_for(name: &str) -> String {
    format!("{name}{CALL_MARK}{:x}", super::fresh_call_number())
}

pub fn name_of_call(call_id: &str) -> &str {
    call_id.split_once(CALL_MARK).map_or(call_id, |(name, _)| name)
}

#[derive(Debug, Default)]
pub struct Mapper {
    reasoned: usize,
    provider_parts: Vec<Value>,
    calls: Vec<ToolCall>,
    text: String,
    finish: Option<FinishReason>,
    usage: Option<Usage>,
    usage_object: Option<Value>,
    served_model: Option<String>,
    finished: bool,
    next_index: u32,
}

impl Mapper {
    pub fn new() -> Mapper {
        Mapper::default()
    }

    pub fn saw_finish(&self) -> bool {
        self.finished
    }

    pub fn chunk(&mut self, data: &str) -> Result<Vec<StreamChunk>, AdapterError> {
        let value: Value = serde_json::from_str(data)
            .map_err(|e| AdapterError::ParseError(format!("malformed stream chunk: {e}")))?;
        if !["candidates", "error", "usageMetadata", "promptFeedback"]
            .iter()
            .any(|key| value.get(key).is_some())
        {
            return Err(AdapterError::ParseError(
                "stream chunk has no response fields".into(),
            ));
        }
        let mut out = Vec::new();

        if let Some(err) = value.get("error") {
            let message = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("the provider reported an error mid-stream")
                .to_string();
            let code = err.get("code").and_then(Value::as_u64).unwrap_or(0) as u16;
            return Err(error::from_status(code, &message, false,
                    None,
                ));
        }

        if value
            .get("promptFeedback")
            .and_then(|feedback| feedback.get("blockReason"))
            .and_then(Value::as_str)
            .is_some_and(|reason| !reason.is_empty())
        {
            self.finished = true;
            self.finish = Some(FinishReason::ContentFilter);
        }

        if let Some(model) = value.get("modelVersion").and_then(Value::as_str)
            && !model.is_empty()
        {
            self.served_model = Some(model.to_string());
        }
        if let Some(usage) = value.get("usageMetadata").and_then(parse_usage) {
            self.usage = Some(usage);
        }
        if let Some(object) = value.get("usageMetadata").filter(|usage| usage.is_object()) {
            self.usage_object = Some(object.clone());
        }

        for candidate in value
            .get("candidates")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            for part in candidate
                .get("content")
                .and_then(|c| c.get("parts"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                self.provider_parts.push(part.clone());
                let is_thought = part.get("thought").and_then(Value::as_bool) == Some(true);
                if let Some(thought) = part.get("text").and_then(Value::as_str).filter(|text| is_thought && !text.is_empty()) {
                    self.reasoned += 1;
                    out.push(StreamChunk::ReasoningDelta(thought.to_string()));
                }
                if let Some(text) = part.get("text").and_then(Value::as_str)
                    && !text.is_empty()
                    && !is_thought
                {
                    self.text.push_str(text);
                    out.push(StreamChunk::TextDelta(text.to_string()));
                }
                if let Some(call) = part.get("functionCall") {
                    out.push(StreamChunk::ToolCallDelta(self.function_call(call)?));
                }
            }
            if let Some(reason) = candidate.get("finishReason").and_then(Value::as_str) {
                self.finished = true;
                self.finish = Some(finish_reason(reason).unwrap_or(FinishReason::Error));
            }
        }
        Ok(out)
    }

    fn function_call(&mut self, call: &Value) -> Result<ToolCallDelta, AdapterError> {
        let Some(name) = call.get("name").and_then(Value::as_str) else {
            return Err(AdapterError::ParseError(
                "a function call arrived without a name".into(),
            ));
        };
        let args = match call.get("args") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(map)) => map.clone(),
            Some(other) => {
                return Err(AdapterError::ParseError(format!(
                    "function call `{name}` sent arguments as {}, expected an object",
                    kind_of(other)
                )));
            }
        };
        let index = self.next_index;
        self.next_index += 1;
        let call_id = call_id_for(name);
        self.calls.push(ToolCall {
            tool: name.to_string(),
            args: args.clone(),
            call_id: call_id.clone(),
        });
        Ok(ToolCallDelta {
            index,
            call_id: Some(call_id),
            tool: Some(name.to_string()),
            args_fragment: Value::Object(args).to_string(),
        })
    }

    pub fn finish(self, latency_ms: u64) -> Result<CompletionResponse, AdapterError> {
        let finish = match self.finish {
            Some(FinishReason::Stop) if !self.calls.is_empty() => FinishReason::ToolCalls,
            Some(reason) => reason,
            None if self.calls.is_empty() => FinishReason::Stop,
            None => FinishReason::ToolCalls,
        };

        Ok(CompletionResponse {
            provider_content: (!self.provider_parts.is_empty()).then_some(super::ProviderContent::Gemini(self.provider_parts)),
            content: (!self.text.is_empty()).then_some(self.text),
            tool_calls: self.calls,
            finish_reason: finish,
            usage: self.usage,
            served_model: self.served_model,
            served_by: None,
            latency_ms,
            usage_object: self.usage_object,
            usage_not_asked: false,
        })
    }
}

fn kind_of(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

fn parse_usage(v: &Value) -> Option<Usage> {
    let tokens_in = v.get("promptTokenCount").and_then(Value::as_u64)?;
    let tokens_out = v.get("candidatesTokenCount").and_then(Value::as_u64)?;
    let count = |key: &str| v.get(key).and_then(Value::as_u64);
    Some(Usage {
        tokens_in_scope: None,
        tokens_in: Some(tokens_in),
        tokens_out: Some(tokens_out),
        total_tokens: count("totalTokenCount"),
        cost: None,
        cached_tokens: count("cachedContentTokenCount"),
        cache_write_tokens: None,
        reasoning_tokens: count("thoughtsTokenCount"),
    })
}

pub struct Adapter {
    client: reqwest::Client,
    base_url: String,
    api_key: Option<String>,
    turn_timeout: Duration,
}

impl Adapter {
    pub fn new(
        base_url: impl Into<String>,
        api_key: Option<String>,
        model_timeout_sec: u64,
    ) -> Result<Adapter, AdapterError> {
        let client = crate::security::outbound::a_client_that_stays_where_it_was_sent()
            .connect_timeout(super::openai::CONNECT_TIMEOUT)
            .build()
            .map_err(|e| AdapterError::BackendError(format!("HTTP client not available: {e}")))?;
        Ok(Adapter {
            client,
            base_url: base_url.into(),
            api_key,
            turn_timeout: Duration::from_secs(model_timeout_sec),
        })
    }

    fn authed(&self, mut builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if let Some(key) = &self.api_key {
            let (name, value) = api_key_header(key);
            builder = builder.header(name, value);
        }
        builder
    }
}

impl super::BackendAdapter for Adapter {
    fn id(&self) -> &str {
        super::AdapterId::GoogleGemini.as_str()
    }

    fn endpoint(&self) -> super::EndpointIdentity {
        super::EndpointIdentity::of_adapter_and_base_url(self.id(), &self.base_url)
    }

    fn attempt_timeout(&self) -> Option<Duration> {
        (!self.turn_timeout.is_zero()).then_some(self.turn_timeout)
    }

    fn capabilities(&self) -> super::AdapterCapabilities {
        super::AdapterCapabilities::for_adapter(super::AdapterId::GoogleGemini)
    }

    fn complete(
        &self,
        request: CompletionRequest,
    ) -> super::BoxStream<'_, Result<StreamChunk, AdapterError>> {
        use tokio_stream::wrappers::ReceiverStream;
        if let Some(refused) = super::local_listener::refused_by_another_account(&self.base_url) {
            return Box::pin(tokio_stream::once(Err(refused)));
        }

        let (tx, rx) = tokio::sync::mpsc::channel(64);
        let url = endpoint(&self.base_url, &request.model, request.stream);
        let client_request = self
            .authed(self.client.post(url))
            .json(&super::vendors::gemini(&request));
        let idle = match request.is_retry {
            true if !self.turn_timeout.is_zero() => super::retry_timeout(self.turn_timeout.as_secs()),
            _ => self.turn_timeout,
        };

        let model = request.model.clone();
        tokio::spawn(async move {
            if let Err(err) = stream_turn(client_request, idle, &tx, &model).await {
                let _ = tx.send(Err(err)).await;
            }
        });

        Box::pin(ReceiverStream::new(rx))
    }

    fn list_models(&self) -> super::BoxFuture<'_, Result<Vec<super::ModelInfo>, AdapterError>> {
        Box::pin(async {
            Err(AdapterError::InvalidRequest(
                "The google_gemini adapter does not declare model listing. \
                 Add the model by id with `resolute models add`."
                    .into(),
            ))
        })
    }

    fn health_check(&self) -> super::BoxFuture<'_, Result<bool, AdapterError>> {
        if let Some(refused) = super::local_listener::refused_by_another_account(&self.base_url) {
            return Box::pin(async move { Err(refused) });
        }
        let base = self.base_url.trim_end_matches('/');
        let base = base.strip_suffix(VERSION_SEGMENT).unwrap_or(base);
        let builder = self.authed(self.client.get(format!("{base}{VERSION_SEGMENT}/models")));
        Box::pin(async move {
            match builder.timeout(if self.turn_timeout.is_zero() { Duration::from_secs(30) } else { self.turn_timeout }).send().await {
                Ok(_) => Ok(true),
                Err(err) => match map_transport_error(err) {
                    AdapterError::NetworkError(_) | AdapterError::ConnectionRefused(_) => Ok(false),
                    other => Err(other),
                },
            }
        })
    }
}

async fn stream_turn(
    request: reqwest::RequestBuilder,
    idle: Duration,
    tx: &tokio::sync::mpsc::Sender<Result<StreamChunk, AdapterError>>,
    model: &str,
) -> Result<(), AdapterError> {
    use tokio_stream::StreamExt;

    let started = std::time::Instant::now();
    let mut notified = false;
    let request = if idle.is_zero() { request } else { request.timeout(idle) };
    let response = super::wait_for_attempt(request.send(), idle, started, &mut notified, tx)
        .await?
        .map_err(|err| within(err, idle))?;

    let status = response.status();
    if !status.is_success() {
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let detail = crate::security::outbound::read_peer_error_text(response).await.unwrap_or_else(|why| format!("The provider error body could not be read: {why}"));
        return Err(error::from_response_status(
            status.as_u16(),
            retry_after.as_deref(),
            &detail,
            false,
            Some(model),
        ));
    }

    if let Some(content_type) = response.headers().get(reqwest::header::CONTENT_TYPE) {
        let actual = content_type.to_str().unwrap_or("<invalid>");
        if !actual
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .eq_ignore_ascii_case("application/json")
        {
            return Err(AdapterError::ParseError(format!(
                "expected application/json, received Content-Type {actual}"
            )));
        }
    }
    let mut received_bytes = 0usize;
    let mut received_frames = 0usize;
    let mut carried = 0usize;
    let mut parser = super::sse::JsonStreamParser::new();
    let mut mapper = Mapper::new();
    let mut bytes = response.bytes_stream();

    loop {
        let next = super::wait_for_attempt(bytes.next(), idle, started, &mut notified, tx).await?;
        let Some(piece) = next else { break };
        let piece = piece.map_err(|err| super::error::reading_response_body(err, idle))?;
        if piece.len() > super::sse::MAX_STREAM_BYTES.saturating_sub(received_bytes) {
            return Err(AdapterError::ParseError("The provider stream exceeds the 64 MiB byte limit.".into()));
        }
        received_bytes += piece.len();

        let values = parser.push(&piece);
        parser.value_within_byte_limit().map_err(AdapterError::ParseError)?;
        for value in values {
            received_frames += 1;
            for chunk in mapper.chunk(&value)? {
                carried += 1;
                if tx.send(Ok(chunk)).await.is_err() {
                    return Ok(());
                }
            }
        }
    }

    if let Some(value) = parser.finish() {
        received_frames += 1;
        for chunk in mapper.chunk(&value)? {
            carried += 1;
            let _ = tx.send(Ok(chunk)).await;
        }
    }

    if !mapper.saw_finish() {
        return Err(super::error::a_stream_that_never_finished(
            received_frames,
            carried + mapper.reasoned,
        ));
    }

    let response = mapper.finish(started.elapsed().as_millis() as u64)?;
    let _ = tx
        .send(Ok(StreamChunk::Completion(Box::new(response))))
        .await;
    Ok(())
}

fn within(err: reqwest::Error, limit: Duration) -> AdapterError {
    match err.is_timeout() {
        true => super::error::the_attempt_ran_out(limit),
        false => map_transport_error(err),
    }
}

fn map_transport_error(err: reqwest::Error) -> AdapterError {
    if err.is_timeout() {
        AdapterError::NetworkError(format!("{}{err}", crate::gateway::error::TIMED_OUT))
    } else if err.is_connect() {
        if crate::gateway::error::is_connection_refused(&err) {
            AdapterError::ConnectionRefused(format!("could not connect: {err}"))
        } else {
            AdapterError::NetworkError(format!("could not connect: {err}"))
        }
    } else if err.is_decode() {
        AdapterError::ParseError(format!("could not decode the response: {err}"))
    } else {
        AdapterError::NetworkError(err.to_string())
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn a_cut_response_body_is_a_retryable_transport_failure() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let peer = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut chunk = [0; 1024];
            while !request.windows(4).any(|end| end == b"\r\n\r\n") {
                let read = socket.read(&mut chunk).unwrap();
                if read == 0 { break; }
                request.extend_from_slice(&chunk[..read]);
            }
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 4096\r\nConnection: close\r\n\r\n[{\"candidates\":[").unwrap();
        });
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        let request = reqwest::Client::new().get(format!("http://{address}"));
        let error = super::stream_turn(request, std::time::Duration::from_secs(5), &tx, "sample").await.unwrap_err();
        peer.join().unwrap();
        assert!(matches!(&error, super::AdapterError::NetworkError(said) if said.contains("response body")), "a truncated body was classified as {error:?}");
        assert!(error.may_retry());
        drop(tx);
        while rx.recv().await.is_some() {}
    }

    #[test]
    fn a_model_id_reaches_the_server_as_the_model_it_names() {
        for model in ["gemini-2.0#exp", "gemini?x=1", "a%2Fb", "spaced model", "plain-model"] {
            let url = super::endpoint("https://generativelanguage.example", model, false);
            let parsed = reqwest::Url::parse(&url).unwrap_or_else(|err| panic!("`{model}` made an address that does not parse ({err}): {url}"));
            assert_eq!(parsed.query(), None, "`{model}` put a query on the request: {url}");
            assert_eq!(parsed.fragment(), None, "`{model}` cut the request at a fragment: {url}");
            let path = parsed.path();
            let named = path
                .strip_prefix("/v1beta/models/")
                .and_then(|rest| rest.strip_suffix(":generateContent"))
                .unwrap_or_else(|| panic!("`{model}` changed the path: {path}"));
            assert_eq!(percent_decoded(named), model, "the server is asked for another model: {url}");
        }
    }

    fn percent_decoded(text: &str) -> String {
        let bytes = text.as_bytes();
        let mut out = Vec::new();
        let mut at = 0;
        while at < bytes.len() {
            if bytes[at] == b'%' && let Some(byte) = bytes.get(at + 1..at + 3).and_then(|hex| std::str::from_utf8(hex).ok()).and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                out.push(byte);
                at += 3;
            } else {
                out.push(bytes[at]);
                at += 1;
            }
        }
        String::from_utf8(out).unwrap()
    }

    use super::*;

    #[test]
    fn a_percent_before_a_wide_character_is_kept_as_written() {
        assert_eq!(percent_decoded("a%2Fb"), "a/b");
        assert_eq!(percent_decoded("%é1"), "%é1");
        assert_eq!(percent_decoded("x%1é"), "x%1é");
    }
    use crate::gateway::{BackendAdapter, Message, Role};

    #[test]
    fn the_endpoint_is_produced_exactly() {
        assert_eq!(
            endpoint(
                "https://generativelanguage.googleapis.com",
                "gemini-1.5-pro",
                false
            ),
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-1.5-pro:generateContent"
        );
    }

    #[test]
    fn the_catalogs_base_url_does_not_double_the_version_segment() {
        let from_catalog = endpoint(
            "https://generativelanguage.googleapis.com/v1beta",
            "gemini-1.5-pro",
            false,
        );
        let from_host = endpoint(
            "https://generativelanguage.googleapis.com",
            "gemini-1.5-pro",
            false,
        );
        assert_eq!(from_catalog, from_host);
        assert!(!from_catalog.contains("/v1beta/v1beta"), "{from_catalog}");
    }

    #[test]
    fn a_trailing_slash_makes_no_difference() {
        assert_eq!(
            endpoint(
                "https://generativelanguage.googleapis.com/v1beta/",
                "m",
                true
            ),
            endpoint("https://generativelanguage.googleapis.com", "m", true)
        );
    }

    #[test]
    fn the_model_id_travels_in_the_path_and_the_streaming_method_is_used() {
        let url = endpoint(
            "https://generativelanguage.googleapis.com",
            "gemini-2.0",
            true,
        );
        assert!(
            url.ends_with("/models/gemini-2.0:streamGenerateContent"),
            "{url}"
        );
    }

    #[test]
    fn auth_is_a_header_so_it_is_not_in_a_url_anything_can_echo() {
        let (name, value) = api_key_header("AIza-secret");
        assert_eq!(name, "x-goog-api-key");
        assert_eq!(value, "AIza-secret");
    }

    #[test]
    fn the_adapter_reports_its_id_and_the_capability_row() {
        let adapter = Adapter::new("https://generativelanguage.googleapis.com", None, 60).unwrap();
        assert_eq!(adapter.id(), "google_gemini");
        assert!(adapter.capabilities().streaming);
        assert!(
            !adapter.capabilities().model_listing,
            "the capability table does not give gemini model listing"
        );
    }

    fn run(stream: &str) -> Result<(Vec<StreamChunk>, Mapper), AdapterError> {
        let mut parser = crate::gateway::sse::JsonStreamParser::new();
        let mut mapper = Mapper::new();
        let mut out = Vec::new();
        let mut values = parser.push(stream.as_bytes());
        values.extend(parser.finish());
        for value in values {
            out.extend(mapper.chunk(&value)?);
        }
        Ok((out, mapper))
    }

    const TEXT_STREAM: &str = concat!(
        r#"[{"candidates":[{"content":{"role":"model","parts":[{"text":"Hel"}]}}],"#,
        r#""modelVersion":"gemini-2.0-flash"}"#,
        ",\n",
        r#"{"candidates":[{"content":{"parts":[{"text":"lo"}]},"finishReason":"STOP"}],"#,
        r#""usageMetadata":{"promptTokenCount":11,"candidatesTokenCount":2}}]"#,
    );

    #[test]
    fn a_prompt_the_provider_blocked_ends_as_stopped_by_its_filter() {
        let blocked = r#"[{"promptFeedback":{"blockReason":"PROHIBITED_CONTENT"},"usageMetadata":{"promptTokenCount":11}}]"#;
        let (_, mapper) = run(blocked).expect("a blocked prompt is an answer, not a stream nobody can read");
        assert!(mapper.saw_finish(), "a blocked prompt left the stream unfinished, which ends the session as unreadable");
        let response = mapper.finish(1).expect("the blocked response completes");
        assert_eq!(response.finish_reason, FinishReason::ContentFilter);
        let (_, plain) = run(TEXT_STREAM).expect("control");
        assert_eq!(plain.finish(1).expect("control").finish_reason, FinishReason::Stop, "control: an ordinary answer is not a filter stop");
    }

    #[test]
    fn the_cache_and_thinking_counts_this_backend_spells_its_own_way_are_read() {
        let counted = concat!(
            r#"[{"candidates":[{"content":{"parts":[{"text":"x"}]},"finishReason":"STOP"}],"#,
            r#""usageMetadata":{"promptTokenCount":11,"candidatesTokenCount":2,"#,
            r#""cachedContentTokenCount":9,"thoughtsTokenCount":4}}]"#,
        );
        let usage = run(counted).unwrap().1.finish(1).unwrap().usage.expect("usage");
        assert_eq!(usage.cached_tokens, Some(9));
        assert_eq!(usage.reasoning_tokens, Some(4));
        let plain = run(TEXT_STREAM).unwrap().1.finish(1).unwrap().usage.expect("usage");
        assert_eq!(
            (plain.cached_tokens, plain.reasoning_tokens),
            (None, None),
            "a reply that says nothing about caching or thinking is read as a count of zero"
        );
    }

    #[test]
    fn the_usage_metadata_is_kept_as_the_provider_wrote_it() {
        let counted = concat!(
            r#"[{"candidates":[{"content":{"parts":[{"text":"x"}]},"finishReason":"STOP"}],"#,
            r#""usageMetadata":{"promptTokenCount":11,"candidatesTokenCount":2,"#,
            r#""promptTokensDetails":[{"modality":"TEXT","tokenCount":11}]}}]"#,
        );
        assert_eq!(
            run(counted).unwrap().1.finish(1).unwrap().usage_object,
            Some(serde_json::json!({
                "promptTokenCount": 11,
                "candidatesTokenCount": 2,
                "promptTokensDetails": [{"modality": "TEXT", "tokenCount": 11}]
            }))
        );
    }

    #[test]
    fn text_parts_reach_the_operator_and_assemble_into_the_answer() {
        let (chunks, mapper) = run(TEXT_STREAM).unwrap();
        let text: Vec<&str> = chunks
            .iter()
            .filter_map(|c| match c {
                StreamChunk::TextDelta(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, vec!["Hel", "lo"]);
        assert!(mapper.saw_finish());
        let response = mapper.finish(9).unwrap();
        assert_eq!(response.content.as_deref(), Some("Hello"));
        assert_eq!(response.finish_reason, FinishReason::Stop);
        assert_eq!(response.served_model.as_deref(), Some("gemini-2.0-flash"));
        let usage = response.usage.expect("usageMetadata was present");
        assert_eq!((usage.tokens_in, usage.tokens_out), (Some(11), Some(2)));
        assert_eq!(usage.cost, None, "no locally computed cost");
        assert!(
            !crate::gateway::usage::capabilities("google_gemini").supports_per_request_cost,
            "this backend reads no cost from a response and is declared to report one"
        );
    }

    #[test]
    fn a_function_call_arrives_whole_and_needs_no_reassembly() {
        let stream = concat!(
            r#"{"candidates":[{"content":{"parts":[{"functionCall":"#,
            r#"{"name":"Glob","args":{"pattern":"*.rs"}}}]},"finishReason":"STOP"}]}"#,
        );
        let (_, mapper) = run(stream).unwrap();
        let response = mapper.finish(1).unwrap();
        assert_eq!(response.tool_calls.len(), 1);
        assert_eq!(response.tool_calls[0].tool, "Glob");
        assert_eq!(response.tool_calls[0].args["pattern"], "*.rs");
        assert_eq!(response.finish_reason, FinishReason::ToolCalls);
    }

    #[test]
    fn the_call_id_is_the_function_name_so_the_result_matches() {
        let stream = r#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":"Read"}}]},"finishReason":"STOP"}]}"#;
        let (_, mapper) = run(stream).unwrap();
        let call = mapper.finish(1).unwrap().tool_calls.remove(0);
        assert_eq!(name_of_call(&call.call_id), "Read");
        let (_, again) = run(stream).unwrap();
        let second = again.finish(1).unwrap().tool_calls.remove(0);
        assert_ne!(
            second.call_id, call.call_id,
            "two calls of one function share an id, so an answer to the first question can approve the second"
        );
        assert!(call.args.is_empty(), "no args is not malformed args");

        let reply = super::super::vendors::gemini(&CompletionRequest::new(
            "gemini-2.0",
            vec![Message {
                provider_content: None,
                role: Role::Tool,
                content: "{}".into(),
                call_id: Some(call.call_id.clone()),
                tool_calls: Vec::new(),
                images: Vec::new(),
                said_by: None,
            }],
        ));
        assert_eq!(
            reply["contents"][0]["parts"][0]["functionResponse"]["name"], "Read",
            "the round trip is what the id is for"
        );
    }

    #[test]
    fn a_thinking_part_is_not_concatenated_into_the_answer() {
        let stream = concat!(
            r#"{"candidates":[{"content":{"parts":["#,
            r#"{"text":"weighing it up","thought":true},{"text":"Done."}"#,
            r#"]},"finishReason":"STOP"}]}"#,
        );
        let (_, mapper) = run(stream).unwrap();
        assert_eq!(mapper.finish(1).unwrap().content.as_deref(), Some("Done."));
    }

    #[test]
    fn a_safety_stop_is_a_content_filter() {
        let stream = r#"{"candidates":[{"content":{"parts":[]},"finishReason":"SAFETY"}]}"#;
        let (_, mapper) = run(stream).unwrap();
        assert_eq!(
            mapper.finish(1).unwrap().finish_reason,
            FinishReason::ContentFilter
        );
    }

    #[test]
    fn a_finish_reason_the_adapter_does_not_know_is_not_recorded_as_a_clean_stop() {
        for (reason, expected) in [
            ("STOP", FinishReason::Stop),
            ("IMAGE_SAFETY", FinishReason::ContentFilter),
            ("OTHER", FinishReason::Error),
            ("FINISH_REASON_UNSPECIFIED", FinishReason::Error),
        ] {
            let stream = format!(
                r#"{{"candidates":[{{"content":{{"parts":[{{"text":"partial"}}]}},"finishReason":"{reason}"}}]}}"#
            );
            let (_, mapper) = run(&stream).unwrap();
            let response = mapper.finish(1).unwrap();
            assert_eq!(response.finish_reason, expected, "finishReason `{reason}` was recorded as {:?}", response.finish_reason);
        }
    }

    #[test]
    fn every_finish_reason_gemini_sends_maps_to_a_declared_one() {
        assert_eq!(finish_reason("STOP"), Some(FinishReason::Stop));
        assert_eq!(finish_reason("MAX_TOKENS"), Some(FinishReason::Length));
        for blocked in ["SAFETY", "RECITATION", "BLOCKLIST", "PROHIBITED_CONTENT"] {
            assert_eq!(
                finish_reason(blocked),
                Some(FinishReason::ContentFilter),
                "{blocked}"
            );
        }
        assert_eq!(finish_reason("SOMETHING_NEW"), None);
    }

    #[test]
    fn an_in_band_error_object_fails_the_turn() {
        let stream =
            r#"{"error":{"code":429,"message":"Quota exceeded","status":"RESOURCE_EXHAUSTED"}}"#;
        let err = run(stream).unwrap_err();
        assert!(
            matches!(err, AdapterError::RateLimitError { .. }),
            "{err:?}"
        );
    }

    #[test]
    fn a_stream_that_ends_before_a_finish_reason_is_incomplete() {
        let stream = r#"{"candidates":[{"content":{"parts":[{"text":"half"}]}}]}"#;
        let (_, mapper) = run(stream).unwrap();
        assert!(
            !mapper.saw_finish(),
            "an unexpected end of stream must yield a NetworkError"
        );
    }

    #[test]
    fn a_function_call_with_a_non_object_args_is_a_parse_error() {
        let stream = r#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":"Bash","args":"rm -rf /"}}]}}]}"#;
        assert!(matches!(run(stream), Err(AdapterError::ParseError(_))));
    }

    #[test]
    fn the_request_body_is_the_shape_the_api_takes() {
        let request = CompletionRequest::new("gemini-2.0", vec![Message::new(Role::User, "hi")]);
        let body = super::super::vendors::gemini(&request);
        assert!(body["contents"].is_array());
        assert!(body.get("model").is_none(), "the id belongs in the path");
    }
}

#[cfg(test)]
mod peer_input_bounds {
    use super::*;
    #[test]
    fn a_peer_event_is_refused_before_it_exceeds_the_byte_limit() {
        let started=std::time::Instant::now();
        for large in [false,true] {
            let text=if large {"x".repeat(16*1024*1024+1)} else {"control".to_string()};
            let (url,peer)=crate::security::outbound::peer_reply_for_bound("application/json",serde_json::json!([{"candidates":[{"content":{"parts":[{"text":text}]},"finishReason":"STOP"}]}]).to_string());
            let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            let answer=runtime.block_on(async {
                let client=crate::security::outbound::a_client_that_stays_where_it_was_sent().build().unwrap();
                let request=client.get(&url);
                let (tx,mut rx)=tokio::sync::mpsc::channel(64);
                let reader=tokio::spawn(async move {while rx.recv().await.is_some() {}});
                let answer=stream_turn(request, std::time::Duration::from_secs(10), &tx, "fixture").await;
                drop(tx);reader.await.unwrap();answer
            });
            let sent=peer.join().unwrap();
            eprintln!("peer gemini event: large={large} bytes_sent={sent} elapsed={:?}",started.elapsed());
            if large {assert!(answer.as_ref().err().is_some_and(|why|why.to_string().contains("byte limit")),"oversized provider event was accepted: {}",answer.is_ok());}
            else {assert!(answer.is_ok(),"small stream control: {answer:?}");}
        }
    }

    #[test]
    fn a_peer_health_check_cannot_hold_the_caller_past_its_deadline() {
        use crate::gateway::BackendAdapter;
        let (url,peer)=crate::security::outbound::peer_holds_header_for_bound();
        let adapter=Adapter::new(url,None,1).unwrap();
        let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();let started=std::time::Instant::now();
        let answered=runtime.block_on(async {tokio::time::timeout(std::time::Duration::from_millis(1500),adapter.health_check()).await});
        let elapsed=started.elapsed();peer.join().unwrap();
        eprintln!("peer gemini health_check: completed={} elapsed={elapsed:?}",answered.is_ok());
        assert!(answered.is_ok(),"the peer held health_check beyond the configured one-second deadline");
    }
}

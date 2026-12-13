use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Map, Value};

use super::error::{self, AdapterError};
use super::{
    CompletionRequest, CompletionResponse, FinishReason, StreamChunk, ToolCall, ToolCallDelta,
    Usage,
};

pub const PATH: &str = "/v1/messages";

pub const VERSION: &str = "2023-06-01";

pub fn endpoint(base_url: &str) -> String {
    format!("{}{}", base_url.trim_end_matches('/'), PATH)
}

pub fn auth_headers(api_key: &str) -> [(&'static str, String); 2] {
    [
        ("x-api-key", api_key.to_string()),
        ("anthropic-version", VERSION.to_string()),
    ]
}

pub fn stop_reason(raw: &str) -> Option<FinishReason> {
    Some(match raw {
        "end_turn" | "stop_sequence" => FinishReason::Stop,
        "tool_use" => FinishReason::ToolCalls,
        "max_tokens" => FinishReason::Length,
        "refusal" => FinishReason::ContentFilter,
        "model_context_window_exceeded" => FinishReason::Length,
        _ => return None,
    })
}

#[derive(Debug, Default)]
struct Block {
    call_id: Option<String>,
    tool: Option<String>,
    args_fragment: String,
}

#[derive(Debug, Default)]
pub struct Mapper {
    reasoned: usize,
    provider_blocks: BTreeMap<u32, Value>,
    blocks: BTreeMap<u32, Block>,
    calls: Vec<ToolCall>,
    text: String,
    finish: Option<FinishReason>,
    tokens_in: Option<u64>,
    cached_tokens: Option<u64>,
    cache_write_tokens: Option<u64>,
    tokens_out: Option<u64>,
    usage_object: Option<Map<String, Value>>,
    served_model: Option<String>,
    stopped: bool,
}

impl Mapper {
    pub fn new() -> Mapper {
        Mapper::default()
    }

    pub fn saw_message_stop(&self) -> bool {
        self.stopped
    }

    fn keep_reported_usage_keys(&mut self, reported: Option<&Value>) {
        if let Some(Value::Object(fields)) = reported {
            let kept = self.usage_object.get_or_insert_with(Map::new);
            for (key, value) in fields {
                kept.insert(key.clone(), value.clone());
            }
        }
    }

    pub fn frame(
        &mut self,
        event: Option<&str>,
        data: &str,
    ) -> Result<Vec<StreamChunk>, AdapterError> {
        let value: Value = serde_json::from_str(data)
            .map_err(|e| AdapterError::ParseError(format!("malformed stream frame: {e}")))?;
        let kind = event
            .or_else(|| value.get("type").and_then(Value::as_str))
            .unwrap_or_default()
            .to_string();
        if kind.is_empty() || !value.is_object() {
            return Err(AdapterError::ParseError(
                "stream frame requires an event type and object data".into(),
            ));
        }
        let mut out = Vec::new();

        match kind.as_str() {
            "message_start" => {
                let message = value.get("message");
                if let Some(model) = message.and_then(|m| m.get("model")).and_then(Value::as_str)
                    && !model.is_empty()
                {
                    self.served_model = Some(model.to_string());
                }
                let reported = |key: &str| {
                    message
                        .and_then(|m| m.get("usage"))
                        .and_then(|u| u.get(key))
                        .and_then(Value::as_u64)
                };
                self.cached_tokens = reported("cache_read_input_tokens");
                self.cache_write_tokens = reported("cache_creation_input_tokens");
                if let Some(n) = reported("input_tokens") {
                    self.tokens_in = Some(n + self.cached_tokens.unwrap_or(0) + self.cache_write_tokens.unwrap_or(0));
                }
                self.keep_reported_usage_keys(message.and_then(|m| m.get("usage")));
            }
            "content_block_start" => {
                let index = index_of(&value);
                let block = value.get("content_block");
                if let Some(block) = block { self.provider_blocks.insert(index, block.clone()); }
                if matches!(block.and_then(|b| b.get("type")).and_then(Value::as_str), Some("thinking" | "redacted_thinking")) {
                    self.reasoned += 1;
                }
                if block.and_then(|b| b.get("type")).and_then(Value::as_str) == Some("tool_use") {
                    let entry = self.blocks.entry(index).or_default();
                    entry.call_id = block
                        .and_then(|b| b.get("id"))
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    entry.tool = block
                        .and_then(|b| b.get("name"))
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    out.push(StreamChunk::ToolCallDelta(ToolCallDelta {
                        index,
                        call_id: entry.call_id.clone(),
                        tool: entry.tool.clone(),
                        args_fragment: String::new(),
                    }));
                }
            }
            "content_block_delta" => {
                let index = index_of(&value);
                let delta = value.get("delta");
                let delta_type = delta
                    .and_then(|d| d.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                match delta_type {
                    "text_delta" => {
                        if let Some(text) =
                            delta.and_then(|d| d.get("text")).and_then(Value::as_str)
                            && !text.is_empty()
                        {
                            self.append_provider_fragment(index, "text", text)?;
                            self.text.push_str(text);
                            out.push(StreamChunk::TextDelta(text.to_string()));
                        }
                    }
                    "input_json_delta" => {
                        let fragment = delta
                            .and_then(|d| d.get("partial_json"))
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        let entry = self.blocks.entry(index).or_default();
                        entry.args_fragment.push_str(fragment);
                        out.push(StreamChunk::ToolCallDelta(ToolCallDelta {
                            index,
                            call_id: entry.call_id.clone(),
                            tool: entry.tool.clone(),
                            args_fragment: fragment.to_string(),
                        }));
                    }
                    "thinking_delta" | "signature_delta" => {
                        self.reasoned += 1;
                        let field = if delta_type == "thinking_delta" { "thinking" } else { "signature" };
                        if let Some(fragment) = delta.and_then(|delta| delta.get(field)).and_then(Value::as_str) {
                            self.append_provider_fragment(index, field, fragment)?;
                            if delta_type == "thinking_delta" && !fragment.is_empty() {
                                out.push(StreamChunk::ReasoningDelta(fragment.to_string()));
                            }
                        }
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                let index = index_of(&value);
                if let Some(block) = self.blocks.remove(&index) {
                    let call = assemble(index, block)?;
                    if let Some(block) = self.provider_blocks.get_mut(&index).and_then(Value::as_object_mut) {
                        block.insert("input".into(), Value::Object(call.args.clone()));
                    }
                    self.calls.push(call);
                }
            }
            "message_delta" => {
                if let Some(reason) = value
                    .get("delta")
                    .and_then(|d| d.get("stop_reason"))
                    .and_then(Value::as_str)
                {
                    self.finish = Some(stop_reason(reason).unwrap_or(FinishReason::Error));
                }
                if let Some(n) = value
                    .get("usage")
                    .and_then(|u| u.get("output_tokens"))
                    .and_then(Value::as_u64)
                {
                    self.tokens_out = Some(n);
                }
                self.keep_reported_usage_keys(value.get("usage"));
            }
            "message_stop" => self.stopped = true,
            "error" => {
                let error = value.get("error");
                let kind = error
                    .and_then(|e| e.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("error");
                let message = error
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("the provider reported an error mid-stream")
                    .to_string();
                return Err(in_stream_error(kind, message));
            }
            _ => {}
        }
        Ok(out)
    }

    fn append_provider_fragment(&mut self, index: u32, field: &str, fragment: &str) -> Result<(), AdapterError> {
        let Some(block) = self.provider_blocks.get_mut(&index).and_then(Value::as_object_mut) else { return Ok(()); };
        let current = block.entry(field).or_insert_with(|| Value::String(String::new()));
        let current = current.as_str().ok_or_else(|| AdapterError::ParseError(format!("Content block {index} carried a non-text {field}.")))?;
        let next = format!("{current}{fragment}");
        block.insert(field.into(), Value::String(next));
        Ok(())
    }

    pub fn finish(self, latency_ms: u64) -> Result<CompletionResponse, AdapterError> {
        if let Some((index, _)) = self.blocks.into_iter().next() {
            return Err(AdapterError::ParseError(format!(
                "content block {index} never closed, so its tool call is incomplete"
            )));
        }

        let finish = self.finish.unwrap_or(if self.calls.is_empty() {
            FinishReason::Stop
        } else {
            FinishReason::ToolCalls
        });

        let usage = match (self.tokens_in, self.tokens_out) {
            (Some(tokens_in), Some(tokens_out)) => Some(Usage {
                tokens_in_scope: Some("prompt_including_cache"),
                tokens_in: Some(tokens_in),
                tokens_out: Some(tokens_out),
                total_tokens: None,
                cost: None,
                cached_tokens: self.cached_tokens,
                cache_write_tokens: self.cache_write_tokens,
                reasoning_tokens: None,
            }),
            _ => None,
        };

        Ok(CompletionResponse {

            provider_content: (!self.provider_blocks.is_empty()).then(|| super::ProviderContent::Anthropic(self.provider_blocks.into_values().collect())),
            content: (!self.text.is_empty()).then_some(self.text),
            tool_calls: self.calls,
            finish_reason: finish,
            usage,
            served_model: self.served_model,
            served_by: None,
            latency_ms,
            usage_object: self.usage_object.map(Value::Object),
            usage_not_asked: false,
        })
    }
}

fn index_of(value: &Value) -> u32 {
    value.get("index").and_then(Value::as_u64).unwrap_or(0) as u32
}

fn assemble(index: u32, block: Block) -> Result<ToolCall, AdapterError> {
    let Some(tool) = block.tool else {
        return Err(AdapterError::ParseError(format!(
            "content block {index} streamed tool arguments but never a name"
        )));
    };
    let raw = block.args_fragment.trim();
    let args = if raw.is_empty() {
        Map::new()
    } else {
        match serde_json::from_str::<Value>(raw) {
            Ok(Value::Object(map)) => map,
            Ok(_) => {
                return Err(AdapterError::ParseError(format!(
                    "tool call {index} arguments did not reassemble into an object"
                )));
            }
            Err(e) => {
                return Err(AdapterError::ParseError(format!(
                    "tool call {index} arguments did not reassemble into valid JSON: {e}"
                )));
            }
        }
    };
    Ok(ToolCall {
        tool,
        args,
        call_id: block.call_id.unwrap_or_else(|| format!("call_{index}_{:x}", super::fresh_call_number())),
    })
}

fn in_stream_error(kind: &str, message: String) -> AdapterError {
    match kind {
        "overloaded_error" => AdapterError::ModelOverloaded(message),
        "rate_limit_error" => AdapterError::RateLimitError { retry_after: None, detail: message },
        "authentication_error" => AdapterError::AuthError(message),
        "permission_error" => AdapterError::PermissionDenied(message),
        "not_found_error" => AdapterError::ModelNotFound(message),
        "invalid_request_error" => error::invalid_or_too_long(message),
        "api_error" => AdapterError::BackendError(message),
        _ => AdapterError::Unknown(message),
    }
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
            for (name, value) in auth_headers(key) {
                builder = builder.header(name, value);
            }
        } else {
            builder = builder.header("anthropic-version", VERSION);
        }
        builder
    }
}

impl super::BackendAdapter for Adapter {
    fn id(&self) -> &str {
        super::AdapterId::AnthropicNative.as_str()
    }

    fn endpoint(&self) -> super::EndpointIdentity {
        super::EndpointIdentity::of_adapter_and_base_url(self.id(), &self.base_url)
    }

    fn attempt_timeout(&self) -> Option<Duration> {
        (!self.turn_timeout.is_zero()).then_some(self.turn_timeout)
    }

    fn capabilities(&self) -> super::AdapterCapabilities {
        super::AdapterCapabilities::for_adapter(super::AdapterId::AnthropicNative)
    }

    fn complete(
        &self,
        request: CompletionRequest,
    ) -> super::BoxStream<'_, Result<StreamChunk, AdapterError>> {
        use tokio_stream::wrappers::ReceiverStream;
        if let Some(refused) = super::local_listener::refused_by_another_account(&self.base_url) {
            return Box::pin(tokio_stream::once(Err(refused)));
        }

        if request.extra.get("thinking").and_then(|thinking| thinking.get("budget_tokens")).is_some() && request.max_tokens.is_some_and(|ceiling| ceiling <= 1024) {
            return Box::pin(tokio_stream::once(Err(AdapterError::InvalidRequest("Anthropic manual thinking needs max_tokens above 1024. Increase max_tokens or disable reasoning_effort.".into()))));
        }

        let (tx, rx) = tokio::sync::mpsc::channel(64);
        let client_request = self
            .authed(self.client.post(endpoint(&self.base_url)))
            .json(&super::vendors::anthropic(&request, request.stream));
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
        if let Some(refused) = super::local_listener::refused_by_another_account(&self.base_url) {
            return Box::pin(async move { Err(refused) });
        }
        let url = format!("{}/v1/models", self.base_url.trim_end_matches('/'));
        let builder = self.authed(self.client.get(&url));
        Box::pin(async move {
            let response = builder.timeout(if self.turn_timeout.is_zero() { Duration::from_secs(30) } else { self.turn_timeout }).send().await.map_err(map_transport_error)?;
            let status = response.status();
            if !status.is_success() {
                let retry_after = response
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok());
                return Err(error::from_response_status(
                    status.as_u16(),
                    retry_after,
                    "",
                    false,
                    None,
                ));
            }
            let value: Value = crate::security::outbound::read_peer_json(response).await
                .map_err(|e| AdapterError::ParseError(format!("model list was not JSON: {e}")))?;
            Ok(value
                .get("data")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|m| {
                    Some(super::ModelInfo {
                        id: m.get("id")?.as_str()?.to_string(),
                        context_window: None,
                    })
                })
                .collect())
        })
    }

    fn health_check(&self) -> super::BoxFuture<'_, Result<bool, AdapterError>> {
        let models = self.list_models();
        Box::pin(async move {
            match models.await {
                Ok(_) => Ok(true),
                Err(AdapterError::AuthError(_)) => Ok(true),
                Err(AdapterError::NetworkError(_) | AdapterError::ConnectionRefused(_)) => {
                    Ok(false)
                }
                Err(other) => Err(other),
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
            .eq_ignore_ascii_case("text/event-stream")
        {
            return Err(AdapterError::ParseError(format!(
                "expected text/event-stream, received Content-Type {actual}"
            )));
        }
    }
    let mut received_bytes = 0usize;
    let mut received_frames = 0usize;
    let mut carried = 0usize;
    let mut parser = super::sse::FrameParser::new();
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

        let frames = parser.push(&piece);
        parser.frame_within_byte_limit().map_err(AdapterError::ParseError)?;
        for frame in frames {
            received_frames += 1;
            for chunk in mapper.frame(frame.event.as_deref(), &frame.data)? {
                carried += 1;
                if tx.send(Ok(chunk)).await.is_err() {
                    return Ok(());
                }
            }
        }
    }

    if let Some(frame) = parser.finish() {
        received_frames += 1;
        for chunk in mapper.frame(frame.event.as_deref(), &frame.data)? {
            carried += 1;
            let _ = tx.send(Ok(chunk)).await;
        }
    }

    if !mapper.saw_message_stop() {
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
    use super::*;
    use crate::gateway::{BackendAdapter, Message, Role};

    #[test]
    fn the_endpoint_is_produced_exactly() {
        assert_eq!(
            endpoint("https://api.anthropic.com"),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            endpoint("https://api.anthropic.com/"),
            "https://api.anthropic.com/v1/messages"
        );
    }

    #[test]
    fn auth_is_the_key_header_and_the_pinned_version() {
        let headers = auth_headers("tk-ant-secret");
        assert_eq!(headers[0].0, "x-api-key");
        assert_eq!(headers[0].1, "tk-ant-secret");
        assert_eq!(headers[1], ("anthropic-version", "2023-06-01".to_string()));
        assert!(headers.iter().all(|(name, _)| *name != "Authorization"));
    }

    #[test]
    fn the_adapter_reports_its_id_and_the_capability_row() {
        let adapter = Adapter::new("https://api.anthropic.com", None, 60).unwrap();
        assert_eq!(adapter.id(), "anthropic");
        assert!(adapter.capabilities().streaming);
        assert!(adapter.capabilities().model_listing);
    }

    fn run(stream: &str) -> Result<(Vec<StreamChunk>, Mapper), AdapterError> {
        let mut parser = crate::gateway::sse::FrameParser::new();
        let mut mapper = Mapper::new();
        let mut out = Vec::new();
        let mut frames = parser.push(stream.as_bytes());
        frames.extend(parser.finish());
        for frame in frames {
            out.extend(mapper.frame(frame.event.as_deref(), &frame.data)?);
        }
        Ok((out, mapper))
    }

    const TEXT_STREAM: &str = concat!(
        "event: message_start\n",
        r#"data: {"type":"message_start","message":{"model":"claude-sonnet-4","usage":{"input_tokens":42}}}"#,
        "\n\n",
        "event: content_block_start\n",
        r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
        "\n\n",
        "event: content_block_delta\n",
        r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hel"}}"#,
        "\n\n",
        "event: content_block_delta\n",
        r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"lo"}}"#,
        "\n\n",
        "event: content_block_stop\n",
        r#"data: {"type":"content_block_stop","index":0}"#,
        "\n\n",
        "event: message_delta\n",
        r#"data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":7}}"#,
        "\n\n",
        "event: message_stop\n",
        r#"data: {"type":"message_stop"}"#,
        "\n\n",
    );

    #[test]
    fn text_deltas_reach_the_operator_and_assemble_into_the_answer() {
        let (chunks, mapper) = run(TEXT_STREAM).unwrap();
        let text: Vec<&str> = chunks
            .iter()
            .filter_map(|c| match c {
                StreamChunk::TextDelta(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, vec!["Hel", "lo"], "text is never buffered");
        assert!(mapper.saw_message_stop());
        let response = mapper.finish(12).unwrap();
        assert_eq!(response.content.as_deref(), Some("Hello"));
        assert_eq!(response.finish_reason, FinishReason::Stop);
        assert_eq!(response.served_model.as_deref(), Some("claude-sonnet-4"));
    }

    #[test]
    fn the_usage_objects_of_both_events_are_kept_as_the_provider_wrote_them() {
        let stream = concat!(
            "event: message_start\n",
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":42,"output_tokens":1,"service_tier":"standard"}}}"#,
            "\n\n",
            "event: message_delta\n",
            r#"data: {"type":"message_delta","usage":{"output_tokens":7}}"#,
            "\n\n",
        );
        let kept = run(stream).unwrap().1.finish(1).unwrap().usage_object;
        assert_eq!(
            kept,
            Some(serde_json::json!({"input_tokens": 42, "output_tokens": 7, "service_tier": "standard"})),
            "the later event's count stands and every other key is kept as written"
        );
        let silent = concat!(
            "event: message_start\n",
            r#"data: {"type":"message_start","message":{"model":"m"}}"#,
            "\n\n",
        );
        assert_eq!(run(silent).unwrap().1.finish(1).unwrap().usage_object, None);
    }

    #[test]
    fn usage_comes_from_two_different_events_and_needs_both() {
        let (_, mapper) = run(TEXT_STREAM).unwrap();
        let usage = mapper
            .finish(1)
            .unwrap()
            .usage
            .expect("both halves arrived");
        assert_eq!(usage.tokens_in, Some(42), "message_start carries the input count");
        assert_eq!(
            usage.tokens_out, Some(7),
            "message_delta carries the output count"
        );
        assert_eq!(usage.cost, None);
        assert!(
            !crate::gateway::usage::capabilities("anthropic").supports_per_request_cost,
            "this backend reads no cost from a response and is declared to report one"
        );
    }

    #[test]
    fn the_input_count_holds_what_the_cache_read_and_wrote_as_the_other_backends_do() {
        let cached = concat!(
            "event: message_start\n",
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":42,"cache_read_input_tokens":40,"cache_creation_input_tokens":8}}}"#,
            "\n\n",
            "event: message_delta\n",
            r#"data: {"type":"message_delta","usage":{"output_tokens":7}}"#,
            "\n\n",
            "event: message_stop\n",
            r#"data: {"type":"message_stop"}"#,
            "\n\n",
        );
        let usage = run(cached).unwrap().1.finish(1).unwrap().usage.expect("usage");
        let plain = run(TEXT_STREAM).unwrap().1.finish(1).unwrap().usage.expect("usage");
        assert_eq!(usage.tokens_in, Some(90), "the prompt the model read was counted without the part the cache served or stored");
        assert_eq!((usage.cached_tokens, usage.cache_write_tokens), (Some(40), Some(8)));
        assert_eq!(plain.tokens_in, Some(42), "the control failed: a stream with no cache counts changed its input count");
    }

    #[test]
    fn the_cache_counts_this_backend_spells_its_own_way_are_read() {
        let cached = concat!(
            "event: message_start\n",
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":42,"cache_read_input_tokens":40,"cache_creation_input_tokens":8}}}"#,
            "\n\n",
            "event: message_delta\n",
            r#"data: {"type":"message_delta","usage":{"output_tokens":7}}"#,
            "\n\n",
            "event: message_stop\n",
            r#"data: {"type":"message_stop"}"#,
            "\n\n",
        );
        let usage = run(cached).unwrap().1.finish(1).unwrap().usage.expect("usage");
        assert_eq!(usage.cached_tokens, Some(40));
        assert_eq!(usage.cache_write_tokens, Some(8));
        let plain = run(TEXT_STREAM).unwrap().1.finish(1).unwrap().usage.expect("usage");
        assert_eq!(
            (plain.cached_tokens, plain.cache_write_tokens),
            (None, None),
            "a stream that says nothing about caching is read as a count of zero"
        );
    }

    #[test]
    fn a_stream_that_reports_only_input_tokens_reports_no_usage_at_all() {
        let truncated = concat!(
            "event: message_start\n",
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":42}}}"#,
            "\n\n",
            "event: message_stop\n",
            r#"data: {"type":"message_stop"}"#,
            "\n\n",
        );
        let (_, mapper) = run(truncated).unwrap();
        assert_eq!(mapper.finish(1).unwrap().usage, None);
    }

    const TOOL_STREAM: &str = concat!(
        "event: message_start\n",
        r#"data: {"type":"message_start","message":{"model":"claude-sonnet-4"}}"#,
        "\n\n",
        "event: content_block_start\n",
        r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_1","name":"Glob"}}"#,
        "\n\n",
        "event: content_block_delta\n",
        r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"pattern\":"}}"#,
        "\n\n",
        "event: content_block_delta\n",
        r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"\"*.rs\"}"}}"#,
        "\n\n",
        "event: content_block_stop\n",
        r#"data: {"type":"content_block_stop","index":0}"#,
        "\n\n",
        "event: message_delta\n",
        r#"data: {"type":"message_delta","delta":{"stop_reason":"tool_use"}}"#,
        "\n\n",
        "event: message_stop\n",
        r#"data: {"type":"message_stop"}"#,
        "\n\n",
    );

    #[test]
    fn a_tool_call_assembles_from_its_json_fragments() {
        let (_, mapper) = run(TOOL_STREAM).unwrap();
        let response = mapper.finish(3).unwrap();
        assert_eq!(response.finish_reason, FinishReason::ToolCalls);
        assert_eq!(response.tool_calls.len(), 1);
        let call = &response.tool_calls[0];
        assert_eq!(call.tool, "Glob");
        assert_eq!(call.call_id, "toolu_1");
        assert_eq!(call.args["pattern"], "*.rs");
    }

    #[test]
    fn the_name_and_id_are_announced_before_any_argument_byte() {
        let (chunks, _) = run(TOOL_STREAM).unwrap();
        let first = chunks
            .iter()
            .find_map(|c| match c {
                StreamChunk::ToolCallDelta(d) => Some(d),
                _ => None,
            })
            .expect("a tool call delta");
        assert_eq!(first.tool.as_deref(), Some("Glob"));
        assert_eq!(first.call_id.as_deref(), Some("toolu_1"));
        assert!(first.args_fragment.is_empty());
    }

    #[test]
    fn two_tool_calls_do_not_splice_their_arguments_together() {
        let stream = concat!(
            "event: content_block_start\n",
            r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"a","name":"Read"}}"#,
            "\n\n",
            "event: content_block_start\n",
            r#"data: {"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"b","name":"Write"}}"#,
            "\n\n",
            "event: content_block_delta\n",
            r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"a.md\"}"}}"#,
            "\n\n",
            "event: content_block_delta\n",
            r#"data: {"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"b.md\"}"}}"#,
            "\n\n",
            "event: content_block_stop\n",
            r#"data: {"type":"content_block_stop","index":1}"#,
            "\n\n",
            "event: content_block_stop\n",
            r#"data: {"type":"content_block_stop","index":0}"#,
            "\n\n",
            "event: message_stop\n",
            r#"data: {"type":"message_stop"}"#,
            "\n\n",
        );
        let (_, mapper) = run(stream).unwrap();
        let calls = mapper.finish(1).unwrap().tool_calls;
        assert_eq!(calls.len(), 2);
        let by_id = |id: &str| {
            calls
                .iter()
                .find(|c| c.call_id == id)
                .unwrap_or_else(|| panic!("no call {id}"))
        };
        assert_eq!(by_id("a").args["path"], "a.md");
        assert_eq!(by_id("b").args["path"], "b.md");
    }

    #[test]
    fn a_block_that_never_closed_is_a_parse_error_not_a_half_written_call() {
        let stream = concat!(
            "event: content_block_start\n",
            r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"a","name":"Bash"}}"#,
            "\n\n",
            "event: content_block_delta\n",
            r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"cmd\":\"rm -r"}}"#,
            "\n\n",
            "event: message_stop\n",
            r#"data: {"type":"message_stop"}"#,
            "\n\n",
        );
        let (_, mapper) = run(stream).unwrap();
        assert!(matches!(mapper.finish(1), Err(AdapterError::ParseError(_))));
    }

    #[test]
    fn extended_thinking_is_not_concatenated_into_the_answer() {
        let stream = concat!(
            "event: content_block_delta\n",
            r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"weighing it up"}}"#,
            "\n\n",
            "event: content_block_delta\n",
            r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Done."}}"#,
            "\n\n",
            "event: message_stop\n",
            r#"data: {"type":"message_stop"}"#,
            "\n\n",
        );
        let (_, mapper) = run(stream).unwrap();
        assert_eq!(mapper.finish(1).unwrap().content.as_deref(), Some("Done."));
    }

    #[test]
    fn an_unknown_event_is_ignored_rather_than_failing_the_turn() {
        let stream = concat!(
            "event: ping\n",
            r#"data: {"type":"ping"}"#,
            "\n\n",
            "event: message_stop\n",
            r#"data: {"type":"message_stop"}"#,
            "\n\n",
        );
        assert!(run(stream).is_ok());
    }

    #[test]
    fn an_in_stream_error_event_fails_the_turn_with_its_own_disposition() {
        let stream = concat!(
            "event: error\n",
            r#"data: {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
            "\n\n",
        );
        let err = run(stream).unwrap_err();
        assert!(matches!(err, AdapterError::ModelOverloaded(_)), "{err:?}");
        assert_eq!(
            err.disposition(),
            crate::gateway::Disposition::RetryThenFallback
        );
    }

    #[test]
    fn an_authentication_error_mid_stream_never_falls_back() {
        let stream = concat!(
            "event: error\n",
            r#"data: {"type":"error","error":{"type":"authentication_error","message":"bad key"}}"#,
            "\n\n",
        );
        let err = run(stream).unwrap_err();
        assert_eq!(err.disposition(), crate::gateway::Disposition::NoFallback);
    }

    #[test]
    fn there_is_no_done_sentinel_so_completeness_is_message_stop() {
        let mut parser = crate::gateway::sse::FrameParser::new();
        parser.push(TEXT_STREAM.as_bytes());
        assert!(!parser.saw_done(), "Anthropic sends no [DONE]");
        let (_, mapper) = run(TEXT_STREAM).unwrap();
        assert!(mapper.saw_message_stop());
    }

    #[test]
    fn a_stream_cut_off_before_message_stop_is_incomplete() {
        let (_, mapper) = run(concat!(
            "event: content_block_delta\n",
            r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"half"}}"#,
            "\n\n",
        ))
        .unwrap();
        assert!(
            !mapper.saw_message_stop(),
            "a truncated stream is a failure, not a short answer"
        );
    }

    #[test]
    fn the_event_line_is_optional_because_the_payload_repeats_it() {
        let mut mapper = Mapper::new();
        mapper
            .frame(
                None,
                r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hi"}}"#,
            )
            .unwrap();
        mapper.frame(None, r#"{"type":"message_stop"}"#).unwrap();
        assert!(mapper.saw_message_stop());
        assert_eq!(mapper.finish(1).unwrap().content.as_deref(), Some("hi"));
    }

    #[test]
    fn a_stop_reason_that_is_not_a_clean_end_is_not_recorded_as_one() {
        for (reason, expected) in [
            ("model_context_window_exceeded", FinishReason::Length),
            ("pause_turn", FinishReason::Error),
            ("something_new", FinishReason::Error),
        ] {
            let stream = TEXT_STREAM.replace("\"stop_reason\":\"end_turn\"", &format!("\"stop_reason\":\"{reason}\""));
            assert!(stream.contains(reason), "the control failed");
            let (_, mapper) = run(&stream).unwrap();
            let response = mapper.finish(1).unwrap();
            assert_eq!(response.finish_reason, expected, "stop_reason `{reason}` was recorded as {:?}", response.finish_reason);
        }
    }

    #[test]
    fn every_stop_reason_anthropic_sends_maps_to_a_declared_one() {
        assert_eq!(stop_reason("end_turn"), Some(FinishReason::Stop));
        assert_eq!(stop_reason("stop_sequence"), Some(FinishReason::Stop));
        assert_eq!(stop_reason("tool_use"), Some(FinishReason::ToolCalls));
        assert_eq!(stop_reason("max_tokens"), Some(FinishReason::Length));
        assert_eq!(stop_reason("refusal"), Some(FinishReason::ContentFilter));
        assert_eq!(stop_reason("something_new"), None);
    }

    #[test]
    fn a_529_is_an_overload_and_falls_back() {
        let err = error::from_response_status(529, None, "Overloaded", false, None);
        assert!(matches!(err, AdapterError::ModelOverloaded(_)), "{err:?}");
        assert_eq!(
            err.disposition(),
            crate::gateway::Disposition::RetryThenFallback
        );
    }

    #[test]
    fn the_request_body_is_the_shape_the_api_takes() {
        let request =
            CompletionRequest::new("claude-sonnet-4", vec![Message::new(Role::User, "hi")]);
        let body = super::super::vendors::anthropic(&request, true);
        assert_eq!(body["stream"], true);
        assert_eq!(body["model"], "claude-sonnet-4");
        assert!(body["max_tokens"].is_number(), "Anthropic requires it");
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
            let (url,peer)=crate::security::outbound::peer_reply_for_bound("text/event-stream",format!("event: message_start\ndata: {}\n\nevent: content_block_delta\ndata: {}\n\nevent: message_delta\ndata: {}\n\nevent: message_stop\ndata: {}\n\n",serde_json::json!({"type":"message_start","message":{"usage":{"input_tokens":1}}}),serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}}),serde_json::json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}),serde_json::json!({"type":"message_stop"})));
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
            eprintln!("peer anthropic event: large={large} bytes_sent={sent} elapsed={:?}",started.elapsed());
            if large {assert!(answer.as_ref().err().is_some_and(|why|why.to_string().contains("byte limit")),"oversized provider event was accepted: {}",answer.is_ok());}
            else {assert!(answer.is_ok(),"small stream control: {answer:?}");}
        }
    }

    #[test]
    fn a_peer_model_list_is_refused_before_it_exceeds_the_byte_limit() {
        use crate::gateway::BackendAdapter;
        let started=std::time::Instant::now();
        for large in [false,true] {
            let text=if large {"x".repeat(16*1024*1024+1)} else {"control".to_string()};
            let (url,peer)=crate::security::outbound::peer_reply_for_bound("application/json",serde_json::json!({"data":[],"extra":text}).to_string());
            let adapter=Adapter::new(url,None,10).unwrap();
            let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            let answer=runtime.block_on(adapter.list_models());
            let sent=peer.join().unwrap();
            eprintln!("peer anthropic model list: large={large} bytes_sent={sent} elapsed={:?}",started.elapsed());
            if large {assert!(answer.as_ref().err().is_some_and(|why|why.to_string().contains("byte limit")),"oversized model list was accepted: {}",answer.is_ok());}
            else {assert!(answer.is_ok(),"small model list control: {answer:?}");}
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
        eprintln!("peer anthropic health_check: completed={} elapsed={elapsed:?}",answered.is_ok());
        assert!(answered.is_ok(),"the peer held health_check beyond the configured one-second deadline");
    }

    #[test]
    fn a_peer_list_models_cannot_hold_the_caller_past_its_deadline() {
        use crate::gateway::BackendAdapter;
        let (url,peer)=crate::security::outbound::peer_holds_header_for_bound();
        let adapter=Adapter::new(url,None,1).unwrap();
        let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();let started=std::time::Instant::now();
        let answered=runtime.block_on(async {tokio::time::timeout(std::time::Duration::from_millis(1500),adapter.list_models()).await});
        let elapsed=started.elapsed();peer.join().unwrap();
        eprintln!("peer anthropic list_models: completed={} elapsed={elapsed:?}",answered.is_ok());
        assert!(answered.is_ok(),"the peer held list_models beyond the configured one-second deadline");
    }
}

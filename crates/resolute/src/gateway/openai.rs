use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::error::{self, AdapterError};
use super::{
    CompletionRequest, CompletionResponse, FinishReason, StreamChunk, ToolCall, ToolCallDelta,
    Usage,
};

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

pub const PATH: &str = "/chat/completions";

pub fn endpoint(base_url: &str) -> String {
    format!("{}{}", base_url.trim_end_matches('/'), PATH)
}

pub fn auth_header(api_key: &str) -> (&'static str, String) {
    ("Authorization", format!("Bearer {api_key}"))
}

fn message(m: &super::Message) -> Value {
    let mut out = Map::new();
    out.insert("role".into(), json!(m.role.as_str()));
    out.insert("content".into(), json!(m.content));
    if !m.tool_calls.is_empty() {
        out.insert(
            "tool_calls".into(),
            Value::Array(
                m.tool_calls
                    .iter()
                    .map(|c| {
                        json!({
                            "id": c.call_id,
                            "type": "function",
                            "function": {
                                "name": c.tool,
                                "arguments": Value::Object(c.args.clone()).to_string(),
                            }
                        })
                    })
                    .collect(),
            ),
        );
    }
    if let Some(id) = &m.call_id {
        out.insert("tool_call_id".into(), json!(id));
    }
    Value::Object(out)
}

fn images_the_tool_returned(m: &super::Message) -> Option<Value> {
    if m.role != super::Role::Tool || m.images.is_empty() {
        return None;
    }
    let mut parts = vec![json!({"type": "text", "text": TOOL_IMAGES_PREFACE})];
    parts.extend(m.images.iter().map(|image| {
        json!({
            "type": "image_url",
            "image_url": {"url": format!("data:{};base64,{}", image.media_type, image.data)},
        })
    }));
    Some(json!({"role": "user", "content": parts}))
}

pub const TOOL_IMAGES_PREFACE: &str = "The images the tool calls above returned:";

fn in_the_order_a_server_accepts(messages: &[super::Message]) -> Vec<Value> {
    let mut sent = Vec::new();
    let mut images_held = Vec::new();
    for m in messages {
        if m.role != super::Role::Tool {
            sent.append(&mut images_held);
        }
        sent.push(message(m));
        images_held.extend(images_the_tool_returned(m));
    }
    sent.append(&mut images_held);
    sent
}

pub fn body(request: &CompletionRequest, stream: bool) -> Value {
    let mut map = Map::new();
    map.insert("model".into(), json!(request.model));
    map.insert(
        "messages".into(),
        Value::Array(in_the_order_a_server_accepts(&request.messages)),
    );
    map.insert("stream".into(), json!(stream));
    if stream {
        map.insert("stream_options".into(), json!({ "include_usage": true }));
    }

    if !request.tools.is_empty() {
        map.insert("tools".into(), Value::Array(request.tools.clone()));
    }
    if let Some(t) = request.temperature {
        map.insert("temperature".into(), json!(t));
    }
    if let Some(t) = request.max_tokens {
        map.insert("max_tokens".into(), json!(t));
    }
    if let Some(p) = request.top_p {
        map.insert("top_p".into(), json!(p));
    }
    if !request.stop.is_empty() {
        map.insert("stop".into(), json!(request.stop));
    }
    for (k, v) in &request.extra {
        map.entry(k.clone()).or_insert_with(|| v.clone());
    }
    Value::Object(map)
}

fn in_stream_error(reported: &Value) -> AdapterError {
    let message = reported
        .get("message")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| reported.to_string());
    if let Some(status) = reported
        .get("code")
        .and_then(Value::as_u64)
        .and_then(|code| u16::try_from(code).ok())
        .filter(|code| (100..=599).contains(code))
    {
        return error::from_response_status(status, None, &message, true, None);
    }
    match reported.get("type").and_then(Value::as_str).unwrap_or_default() {
        "authentication_error" => AdapterError::AuthError(message),
        "permission_error" | "insufficient_quota" => AdapterError::PermissionDenied(message),
        "rate_limit_exceeded" | "rate_limit_error" => {
            AdapterError::RateLimitError { retry_after: None, detail: message }
        }
        "invalid_request_error" => error::invalid_or_too_long(message),
        "not_found_error" => AdapterError::ModelNotFound(message),
        "overloaded_error" => AdapterError::ModelOverloaded(message),
        "server_error" | "api_error" => AdapterError::BackendError(message),
        _ => AdapterError::BackendError(message),
    }
}

#[derive(Debug, Default)]
pub struct Mapper {
    reasoned: usize,
    calls: BTreeMap<u32, ToolCallDelta>,
    text: String,
    finish: Option<FinishReason>,
    raw_finish: Option<String>,
    usage: Option<Usage>,
    usage_object: Option<Value>,
    served_model: Option<String>,
    served_by: Option<String>,
    last_index: Option<u32>,
}

impl Mapper {
    pub fn new() -> Mapper {
        Mapper::default()
    }

    pub fn frame(&mut self, data: &str) -> Result<Vec<StreamChunk>, AdapterError> {
        let value: Value = serde_json::from_str(data)
            .map_err(|e| AdapterError::ParseError(format!("malformed stream frame: {e}")))?;
        if let Some(reported) = value.get("error") {
            return Err(in_stream_error(reported));
        }
        if !value.get("choices").is_some_and(Value::is_array)
            && !value.get("usage").is_some_and(Value::is_object)
        {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();

        if let Some(usage) = value.get("usage").and_then(parse_usage) {
            self.usage = Some(usage);
        }
        if let Some(object) = value.get("usage").filter(|usage| usage.is_object()) {
            self.usage_object = Some(object.clone());
        }

        if let Some(model) = value.get("model").and_then(Value::as_str)
            && !model.is_empty()
        {
            self.served_model = Some(model.to_string());
        }
        if let Some(provider) = value.get("provider").and_then(Value::as_str)
            && !provider.is_empty()
        {
            self.served_by = Some(provider.to_string());
        }

        let choices = value.get("choices").and_then(Value::as_array);
        for choice in choices.into_iter().flatten() {
            if let Some(delta) = choice.get("delta") {
                if let Some(thought) = ["reasoning", "reasoning_content"]
                    .iter()
                    .find_map(|field| delta.get(*field).and_then(Value::as_str).filter(|said| !said.is_empty()))
                {
                    self.reasoned += 1;
                    out.push(StreamChunk::ReasoningDelta(thought.to_string()));
                }
                for said in ["content", "refusal"] {
                    if let Some(text) = delta.get(said).and_then(Value::as_str)
                        && !text.is_empty()
                    {
                        self.text.push_str(text);
                        out.push(StreamChunk::TextDelta(text.to_string()));
                    }
                }
                for (position, raw) in delta
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    out.push(StreamChunk::ToolCallDelta(self.tool_call(raw, position)));
                }
            }
            if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
                self.raw_finish = Some(reason.to_string());
                self.finish = Some(match reason.to_ascii_lowercase().as_str() {
                    "function_call" => FinishReason::ToolCalls,
                    other => FinishReason::parse(other).unwrap_or(FinishReason::Error),
                });
            }
        }
        Ok(out)
    }

    fn tool_call(&mut self, raw: &Value, position: usize) -> ToolCallDelta {
        let id = raw.get("id").and_then(Value::as_str).filter(|id| !id.is_empty());
        let index = match raw.get("index").and_then(Value::as_u64) {
            Some(index) => index as u32,
            None => match id {
                Some(id) => match self.calls.iter().find(|(_, held)| held.call_id.as_deref() == Some(id)) {
                    Some((index, _)) => *index,
                    None if self.calls.values().any(|held| held.call_id.is_some()) => {
                        self.calls.keys().max().map_or(0, |last| last + 1).max(position as u32)
                    }
                    None => position as u32,
                },
                None => self.last_index.unwrap_or(position as u32),
            },
        };
        self.last_index = Some(index);
        let entry = self.calls.entry(index).or_insert_with(|| ToolCallDelta {
            index,
            ..ToolCallDelta::default()
        });

        if let Some(id) = raw.get("id").and_then(Value::as_str)
            && !id.is_empty()
        {
            entry.call_id = Some(id.to_string());
        }
        let function = raw.get("function");
        if let Some(name) = function.and_then(|f| f.get("name")).and_then(Value::as_str)
            && !name.is_empty()
        {
            entry.tool = Some(name.to_string());
        }
        let fragment = match function.and_then(|f| f.get("arguments")) {
            Some(Value::String(text)) => text.clone(),
            Some(object @ Value::Object(_)) => object.to_string(),
            _ => String::new(),
        };
        let fragment = fragment.as_str();
        entry.args_fragment.push_str(fragment);

        ToolCallDelta {
            index,
            call_id: entry.call_id.clone(),
            tool: entry.tool.clone(),
            args_fragment: fragment.to_string(),
        }
    }

    pub fn finish_notice(&self) -> Option<String> {
        let raw = self.raw_finish.as_deref()?;
        (self.finish == Some(FinishReason::Error) && !raw.eq_ignore_ascii_case("error") && self.calls.is_empty() && !self.text.is_empty())
            .then(|| format!("The provider finished with unrecognized finish_reason `{raw}`. Its text is kept as the answer; no tool calls were supplied."))
    }

    pub fn finish(self, latency_ms: u64) -> Result<CompletionResponse, AdapterError> {
        if self.finish == Some(FinishReason::Error)
            && (self.raw_finish.as_deref().is_some_and(|raw| raw.eq_ignore_ascii_case("error")) || !self.calls.is_empty())
        {
            return Err(AdapterError::BackendError(format!("The provider ended its reply with finish_reason `{}`. The reply was not completed and none of its tool calls ran.", self.raw_finish.as_deref().unwrap_or("error"))));
        }
        let mut tool_calls = Vec::new();
        for (index, delta) in self.calls {
            let Some(tool) = delta.tool else {
                return Err(AdapterError::ParseError(format!(
                    "tool call {index} streamed arguments but never a name"
                )));
            };
            let raw = delta.args_fragment.trim();
            let unreadable = |why: String| Map::from_iter([(super::UNREADABLE_ARGUMENTS.to_string(), Value::String(why))]);
            let args = if raw.is_empty() {
                Map::new()
            } else {
                match serde_json::from_str::<Value>(raw) {
                    Ok(Value::Object(map)) => map,
                    Ok(other) => unreadable(format!("they parsed as {}, not as one JSON object", kind_of(&other))),
                    Err(e) => unreadable(format!("they did not reassemble into valid JSON ({e})")),
                }
            };
            tool_calls.push(ToolCall {
                tool,
                args,
                call_id: delta.call_id.unwrap_or_else(|| format!("call_{index}_{:x}", super::fresh_call_number())),
            });
        }

        let finish = self.finish.filter(|finish| *finish != FinishReason::Error).unwrap_or(if tool_calls.is_empty() {
            FinishReason::Stop
        } else {
            FinishReason::ToolCalls
        });

        Ok(CompletionResponse {

            provider_content: None,
            content: (!self.text.is_empty()).then_some(self.text),
            tool_calls,
            finish_reason: finish,
            usage: self.usage,
            served_model: self.served_model,
            served_by: self.served_by,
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
    let tokens_in = v.get("prompt_tokens").and_then(Value::as_u64);
    let tokens_out = v.get("completion_tokens").and_then(Value::as_u64);
    let under = |group: &str, key: &str| {
        v.get(group)
            .and_then(|held| held.get(key))
            .and_then(Value::as_u64)
    };
    let usage = Usage {
        tokens_in_scope: None,
        tokens_in,
        tokens_out,
        total_tokens: v.get("total_tokens").and_then(Value::as_u64),
        cost: v.get("cost").and_then(Value::as_f64),
        cached_tokens: under("prompt_tokens_details", "cached_tokens"),
        cache_write_tokens: None,
        reasoning_tokens: under("completion_tokens_details", "reasoning_tokens"),
    };
    (usage.tokens_in.is_some() || usage.tokens_out.is_some() || usage.total_tokens.is_some()
        || usage.cost.is_some() || usage.cached_tokens.is_some() || usage.reasoning_tokens.is_some())
        .then_some(usage)
}

pub struct Adapter {
    client: reqwest::Client,
    base_url: String,
    api_key: Option<String>,
    turn_timeout: Duration,
    backend: super::AdapterId,
}

impl Adapter {
    pub fn new(
        base_url: impl Into<String>,
        api_key: Option<String>,
        model_timeout_sec: u64,
    ) -> Result<Adapter, AdapterError> {
        Adapter::for_backend(
            super::AdapterId::OpenAiCompat,
            base_url,
            api_key,
            model_timeout_sec,
        )
    }

    pub fn for_backend(
        backend: super::AdapterId,
        base_url: impl Into<String>,
        api_key: Option<String>,
        model_timeout_sec: u64,
    ) -> Result<Adapter, AdapterError> {
        let client = crate::security::outbound::a_client_that_stays_where_it_was_sent()
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|e| AdapterError::BackendError(format!("HTTP client not available: {e}")))?;
        Ok(Adapter {
            client,
            base_url: base_url.into(),
            api_key,
            turn_timeout: Duration::from_secs(model_timeout_sec),
            backend,
        })
    }

}

impl super::BackendAdapter for Adapter {
    fn id(&self) -> &str {
        self.backend.as_str()
    }

    fn endpoint(&self) -> super::EndpointIdentity {
        super::EndpointIdentity::of_adapter_and_base_url(self.id(), &self.base_url)
    }

    fn attempt_timeout(&self) -> Option<Duration> {
        (!self.turn_timeout.is_zero()).then_some(self.turn_timeout)
    }

    fn capabilities(&self) -> super::AdapterCapabilities {
        let declared = super::AdapterCapabilities::for_adapter(self.backend);
        match self.backend {
            super::AdapterId::LlamaCpp => declared.with_server_mode(),
            _ => declared,
        }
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
        let client = self.client.clone();
        let url = endpoint(&self.base_url);
        let base_url = self.base_url.clone();
        let api_key = self.api_key.clone();
        let stream = request.stream;
        let payload = body(&request, stream);
        let idle = match request.is_retry {
            true if !self.turn_timeout.is_zero() => super::retry_timeout(self.turn_timeout.as_secs()),
            _ => self.turn_timeout,
        };

        tokio::spawn(async move {
            let outcome = stream_asking_for_usage(
                &client,
                &url,
                &base_url,
                api_key.as_deref(),
                payload,
                stream,
                idle,
                &tx,
            )
            .await;
            if let Err(err) = outcome {
                let _ = tx.send(Err(err)).await;
            }
        });

        Box::pin(ReceiverStream::new(rx))
    }

    fn list_models(&self) -> super::BoxFuture<'_, Result<Vec<super::ModelInfo>, AdapterError>> {
        if let Some(refused) = super::local_listener::refused_by_another_account(&self.base_url) {
            return Box::pin(async move { Err(refused) });
        }
        let url = format!("{}/models", self.base_url.trim_end_matches('/'));
        let mut builder = self.client.get(&url);
        if let Some(key) = &self.api_key {
            let (name, value) = auth_header(key);
            builder = builder.header(name, value);
        }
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
                        context_window: m
                            .get("context_length")
                            .and_then(Value::as_u64)
                            .map(|n| n as u32),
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

fn usage_option_rejected() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
    static REJECTED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::OnceLock::new();
    REJECTED.get_or_init(Default::default)
}

fn build_request(
    client: &reqwest::Client,
    url: &str,
    api_key: Option<&str>,
    payload: &Value,
) -> reqwest::RequestBuilder {
    let mut builder = client.post(url);
    if let Some(key) = api_key {
        let (name, value) = auth_header(key);
        builder = builder.header(name, value);
    }
    builder.json(payload)
}

async fn stream_asking_for_usage(
    client: &reqwest::Client,
    url: &str,
    base_url: &str,
    api_key: Option<&str>,
    mut payload: Value,
    stream: bool,
    idle: Duration,
    tx: &tokio::sync::mpsc::Sender<Result<StreamChunk, AdapterError>>,
) -> Result<(), AdapterError> {
    let offered = stream && payload.get("stream_options").is_some();
    let mut asked_usage = offered;
    if asked_usage
        && usage_option_rejected()
            .lock()
            .is_ok_and(|set| set.contains(base_url))
    {
        if let Some(obj) = payload.as_object_mut() {
            obj.remove("stream_options");
        }
        asked_usage = false;
    }

    let model = payload.get("model").and_then(Value::as_str).unwrap_or_default().to_string();
    let first = build_request(client, url, api_key, &payload);
    let sent = match stream_turn(first, idle, tx, offered && !asked_usage, &model).await {
        Err(AdapterError::InvalidRequest(detail))
            if asked_usage && detail.contains("stream_options") =>
        {
            if let Ok(mut set) = usage_option_rejected().lock() {
                set.insert(base_url.to_string());
            }
            if let Some(obj) = payload.as_object_mut() {
                obj.remove("stream_options");
            }
            let retry = build_request(client, url, api_key, &payload);
            stream_turn(retry, idle, tx, true, &model).await
        }
        other => other,
    };
    sent.map_err(|refused| error::too_many_tools_offered(refused, payload.get("tools").and_then(Value::as_array).map_or(&[], Vec::as_slice)))
}

async fn stream_turn(
    request: reqwest::RequestBuilder,
    idle: Duration,
    tx: &tokio::sync::mpsc::Sender<Result<StreamChunk, AdapterError>>,
    usage_not_asked: bool,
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
            for chunk in mapper.frame(&frame.data)? {
                carried += 1;
                if tx.send(Ok(chunk)).await.is_err() {
                    return Ok(());
                }
            }
        }
    }

    if let Some(frame) = parser.finish() {
        received_frames += 1;
        for chunk in mapper.frame(&frame.data)? {
            carried += 1;
            let _ = tx.send(Ok(chunk)).await;
        }
    }

    if !parser.saw_done() {
        return Err(super::error::a_stream_that_never_finished(
            received_frames,
            carried + mapper.reasoned,
        ));
    }

    let notice = mapper.finish_notice();
    let mut response = mapper.finish(started.elapsed().as_millis() as u64)?;
    if let Some(notice) = notice {
        let _ = tx.send(Ok(StreamChunk::Notice(notice))).await;
    }
    response.usage_not_asked = usage_not_asked;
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
    use crate::gateway::{Message, Role};

    #[test]
    fn a_trailing_slash_makes_no_difference() {
        let want = "https://openrouter.ai/api/v1/chat/completions";
        assert_eq!(endpoint("https://openrouter.ai/api/v1"), want);
        assert_eq!(endpoint("https://openrouter.ai/api/v1/"), want);
        assert_eq!(endpoint("https://openrouter.ai/api/v1///"), want);
    }

    #[test]
    fn each_base_url_shape_produces_the_declared_endpoint() {
        assert_eq!(
            endpoint("http://localhost:8080/v1"),
            "http://localhost:8080/v1/chat/completions"
        );
        assert_eq!(
            endpoint("http://localhost:11434/v1"),
            "http://localhost:11434/v1/chat/completions"
        );
    }

    #[test]
    fn auth_is_a_bearer_header_and_nothing_else() {
        let (name, value) = auth_header("tk-or-v1-secret");
        assert_eq!(name, "Authorization");
        assert_eq!(value, "Bearer tk-or-v1-secret");
    }

    fn req() -> CompletionRequest {
        CompletionRequest::new("z-ai/glm-4.6", vec![Message::new(Role::User, "hello")])
    }

    #[test]
    fn a_tool_result_carries_its_call_id_onto_the_wire() {
        let r = CompletionRequest::new(
            "m",
            vec![
                Message::new(Role::User, "read it"),
                Message::tool_result("call_a", "file contents"),
            ],
        );
        let b = body(&r, true);
        assert!(b["messages"][0].get("tool_call_id").is_none());
        assert_eq!(b["messages"][1]["role"], "tool");
        assert_eq!(b["messages"][1]["tool_call_id"], "call_a");
    }

    #[test]
    fn the_body_carries_the_model_and_messages() {
        let b = body(&req(), true);
        assert_eq!(b["model"], "z-ai/glm-4.6");
        assert_eq!(b["messages"][0]["role"], "user");
        assert_eq!(b["messages"][0]["content"], "hello");
        assert_eq!(b["stream"], true);
    }

    #[test]
    fn absent_sampling_fields_are_omitted_not_nulled() {
        let b = body(&req(), false);
        assert!(b.get("temperature").is_none());
        assert!(b.get("max_tokens").is_none());
        assert!(b.get("top_p").is_none());
        assert!(b.get("stop").is_none());
        assert!(b.get("tools").is_none());
        assert_eq!(b["stream"], false);
    }

    #[test]
    fn extra_fields_pass_through_but_cannot_hijack_the_request() {
        let mut r = req();
        r.extra.insert("reasoning_effort".into(), json!("high"));
        r.extra.insert("model".into(), json!("someone-elses-model"));
        let b = body(&r, true);
        assert_eq!(b["reasoning_effort"], "high");
        assert_eq!(
            b["model"], "z-ai/glm-4.6",
            "an extra key must not overwrite the model that was actually selected"
        );
    }

    fn text_frame(s: &str) -> String {
        json!({"choices":[{"delta":{"content": s}}]}).to_string()
    }

    #[test]
    fn text_deltas_map_straight_through() {
        let mut m = Mapper::new();
        let out = m.frame(&text_frame("Hel")).unwrap();
        assert_eq!(out, vec![StreamChunk::TextDelta("Hel".into())]);
        m.frame(&text_frame("lo")).unwrap();
        let response = m.finish(5).unwrap();
        assert_eq!(response.content.as_deref(), Some("Hello"));
        assert_eq!(response.finish_reason, FinishReason::Stop);
    }

    #[test]
    fn an_empty_content_delta_emits_nothing() {
        let mut m = Mapper::new();
        let out = m
            .frame(&json!({"choices":[{"delta":{"role":"assistant","content":""}}]}).to_string())
            .unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn malformed_json_in_a_frame_is_a_parse_error() {
        let mut m = Mapper::new();
        let err = m.frame("{not json").unwrap_err();
        assert!(matches!(err, AdapterError::ParseError(_)));
    }

    #[test]
    fn an_unknown_text_finish_is_kept_with_a_notice() {
        for (reason, expected) in [
            ("stop", FinishReason::Stop),
            ("STOP", FinishReason::Stop),
            ("end_turn", FinishReason::Error),
            ("eos", FinishReason::Error),
            ("length", FinishReason::Length),
            ("function_call", FinishReason::ToolCalls),
            ("something_new", FinishReason::Error),
        ] {
            let mut m = Mapper::new();
            m.frame(&json!({"choices":[{"delta":{"content":"partial"}}]}).to_string())
                .unwrap();
            m.frame(&json!({"choices":[{"finish_reason":reason}]}).to_string())
                .unwrap();
            if expected == FinishReason::Error {
                assert!(m.finish_notice().is_some_and(|notice| notice.contains(reason)));
                let response = m.finish(1).unwrap();
                assert_eq!(response.content.as_deref(), Some("partial"));
                assert_eq!(response.finish_reason, FinishReason::Stop);
            } else {
                let response = m.finish(1).unwrap();
                assert_eq!(response.content.as_deref(), Some("partial"));
                assert_eq!(response.finish_reason, expected, "finish_reason `{reason}` was recorded as {:?}", response.finish_reason);
            }
        }
    }

    #[test]
    fn an_explicit_error_refuses_text_without_tools() {
        let mut mapper = Mapper::new();
        mapper.frame(&json!({"choices":[{"delta":{"content":"partial"},"finish_reason":"error"}]}).to_string()).unwrap();
        assert!(mapper.finish_notice().is_none());
        assert!(mapper.finish(1).unwrap_err().to_string().contains("finish_reason `error`"));
    }

    #[test]
    fn an_error_finish_refuses_even_a_complete_tool_call_and_keeps_the_raw_reason() {
        for reason in ["error", "ERROR", "unrecognized_finish"] {
            let mut mapper = Mapper::new();
            mapper.frame(&json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c_write","function":{"name":"Write","arguments":"{\"path\":\"output.txt\",\"content\":\"changed\"}"}}]},"finish_reason":reason}]}).to_string()).unwrap();
            let why = mapper.finish(1).unwrap_err().to_string();
            assert!(why.contains(reason) && why.contains("none of its tool calls ran"), "{why}");
        }
        let mut malformed = Mapper::new();
        assert!(matches!(malformed.frame("not JSON"), Err(AdapterError::ParseError(_))));
    }

    #[test]
    fn tool_call_arguments_reassemble_across_frames() {
        let mut m = Mapper::new();
        m.frame(
            &json!({"choices":[{"delta":{"tool_calls":[
                {"index":0,"id":"call_a","function":{"name":"Read","arguments":"{\"pa"}}
            ]}}]})
            .to_string(),
        )
        .unwrap();
        m.frame(
            &json!({"choices":[{"delta":{"tool_calls":[
                {"index":0,"function":{"arguments":"th\":\"/tmp/x\"}"}}
            ]}}]})
            .to_string(),
        )
        .unwrap();
        m.frame(&json!({"choices":[{"finish_reason":"tool_calls"}]}).to_string())
            .unwrap();

        let response = m.finish(9).unwrap();
        assert_eq!(response.tool_calls.len(), 1);
        assert_eq!(response.tool_calls[0].tool, "Read");
        assert_eq!(response.tool_calls[0].call_id, "call_a");
        assert_eq!(response.tool_calls[0].args["path"], "/tmp/x");
        assert_eq!(response.finish_reason, FinishReason::ToolCalls);
    }

    #[test]
    fn two_concurrent_tool_calls_do_not_splice_into_each_other() {
        let mut m = Mapper::new();
        m.frame(
            &json!({"choices":[{"delta":{"tool_calls":[
                {"index":0,"id":"a","function":{"name":"Read","arguments":"{\"path\":\""}},
                {"index":1,"id":"b","function":{"name":"Write","arguments":"{\"path\":\""}}
            ]}}]})
            .to_string(),
        )
        .unwrap();
        m.frame(
            &json!({"choices":[{"delta":{"tool_calls":[
                {"index":1,"function":{"arguments":"/two\"}"}},
                {"index":0,"function":{"arguments":"/one\"}"}}
            ]}}]})
            .to_string(),
        )
        .unwrap();

        let response = m.finish(1).unwrap();
        assert_eq!(response.tool_calls.len(), 2);
        let read = response
            .tool_calls
            .iter()
            .find(|c| c.tool == "Read")
            .unwrap();
        let write = response
            .tool_calls
            .iter()
            .find(|c| c.tool == "Write")
            .unwrap();
        assert_eq!(read.args["path"], "/one");
        assert_eq!(write.args["path"], "/two");
    }

    #[test]
    fn a_tool_call_with_no_arguments_is_not_a_parse_failure() {
        let mut m = Mapper::new();
        m.frame(
            &json!({"choices":[{"delta":{"tool_calls":[
                {"index":0,"id":"c","function":{"name":"ListSessions","arguments":""}}
            ]}}]})
            .to_string(),
        )
        .unwrap();
        let response = m.finish(1).unwrap();
        assert!(response.tool_calls[0].args.is_empty());
    }

    #[test]
    fn arguments_that_never_reassemble_into_json_are_reported_not_guessed() {
        let mut m = Mapper::new();
        m.frame(
            &json!({"choices":[{"delta":{"tool_calls":[
                {"index":0,"id":"c","function":{"name":"Read","arguments":"{\"path\":"}}
            ]}}]})
            .to_string(),
        )
        .unwrap();
        let response = m.finish(1).unwrap();
        let reported = response.tool_calls[0].args[super::super::UNREADABLE_ARGUMENTS].as_str().unwrap_or_default().to_string();
        assert!(reported.contains("reassemble"), "the call does not carry why its arguments were refused: {reported}");
        assert!(!response.tool_calls[0].args.contains_key("path"), "arguments that did not parse were guessed at");
    }

    #[test]
    fn arguments_that_parse_to_a_non_object_are_rejected() {
        let mut m = Mapper::new();
        m.frame(
            &json!({"choices":[{"delta":{"tool_calls":[
                {"index":0,"id":"c","function":{"name":"Read","arguments":"[1,2]"}}
            ]}}]})
            .to_string(),
        )
        .unwrap();
        let response = m.finish(1).unwrap();
        let reported = response.tool_calls[0].args[super::super::UNREADABLE_ARGUMENTS].as_str().unwrap_or_default().to_string();
        assert!(reported.contains("array"), "{reported}");
    }

    #[test]
    fn the_served_model_and_host_are_carried_off_the_wire() {
        let mut m = Mapper::new();
        m.frame(
            &json!({
                "model": "openai/gpt-oss-120b",
                "provider": "DeepInfra",
                "choices": [{"index": 0, "delta": {"content": "hi"}}]
            })
            .to_string(),
        )
        .unwrap();
        let response = m.finish(3).unwrap();
        assert_eq!(
            response.served_model.as_deref(),
            Some("openai/gpt-oss-120b")
        );
        assert_eq!(response.served_by.as_deref(), Some("DeepInfra"));
    }

    #[test]
    fn a_provider_that_reports_neither_leaves_both_absent() {
        let mut m = Mapper::new();
        m.frame(&text_frame("hi")).unwrap();
        let response = m.finish(3).unwrap();
        assert_eq!(response.served_model, None);
        assert_eq!(response.served_by, None);
    }

    #[test]
    fn the_host_that_finished_the_turn_is_the_one_reported() {
        let mut m = Mapper::new();
        m.frame(&json!({"model": "a/one", "provider": "First", "choices": []}).to_string())
            .unwrap();
        m.frame(&json!({"model": "a/two", "provider": "Second", "choices": []}).to_string())
            .unwrap();
        let response = m.finish(3).unwrap();
        assert_eq!(response.served_model.as_deref(), Some("a/two"));
        assert_eq!(response.served_by.as_deref(), Some("Second"));
    }

    #[test]
    fn the_usage_object_is_kept_as_the_provider_wrote_it() {
        let reported = json!({
            "prompt_tokens": 11,
            "completion_tokens": 4,
            "total_tokens": 15,
            "cost": 0.000123,
            "is_byok": false,
            "cost_details": {"upstream_inference_cost": 0.0001}
        });
        let mut m = Mapper::new();
        m.frame(&text_frame("hi")).unwrap();
        m.frame(&json!({"choices": [], "usage": reported}).to_string())
            .unwrap();
        assert_eq!(m.finish(3).unwrap().usage_object, Some(reported));

        let mut m = Mapper::new();
        m.frame(&text_frame("hi")).unwrap();
        assert_eq!(m.finish(3).unwrap().usage_object, None);
    }

    #[test]
    fn usage_is_carried_when_the_provider_sends_it_and_absent_when_not() {
        let mut m = Mapper::new();
        m.frame(&text_frame("hi")).unwrap();
        m.frame(
            &json!({"choices":[],"usage":{"prompt_tokens":11,"completion_tokens":4}}).to_string(),
        )
        .unwrap();
        let response = m.finish(3).unwrap();
        assert_eq!(
            response.usage,
            Some(Usage {
        tokens_in_scope: None,
                cached_tokens: None,
                cache_write_tokens: None,
                reasoning_tokens: None,
                tokens_in: Some(11),
                tokens_out: Some(4),
                total_tokens: None,
                cost: None
            })
        );

        let mut m = Mapper::new();
        m.frame(&text_frame("hi")).unwrap();
        assert_eq!(
            m.finish(3).unwrap().usage,
            None,
            "absent usage stays absent"
        );
    }

    #[test]
    fn a_missing_index_is_treated_as_the_only_call() {
        let mut m = Mapper::new();
        m.frame(
            &json!({"choices":[{"delta":{"tool_calls":[
                {"id":"c","function":{"name":"Read","arguments":"{\"path\":\"/x\"}"}}
            ]}}]})
            .to_string(),
        )
        .unwrap();
        let response = m.finish(1).unwrap();
        assert_eq!(response.tool_calls.len(), 1);
        assert_eq!(response.tool_calls[0].args["path"], "/x");
    }

    #[test]
    fn images_a_tool_returned_follow_every_tool_message_of_their_run() {
        let mut first = super::super::Message::tool_result("a", "an image");
        first.images.push(super::super::ImagePart { media_type: "image/png".into(), data: "AAAA".into() });
        let mut asked = super::super::Message::new(super::super::Role::Assistant, "");
        asked.tool_calls = vec![
            super::super::ToolCall { tool: "Read".into(), args: Map::new(), call_id: "a".into() },
            super::super::ToolCall { tool: "Read".into(), args: Map::new(), call_id: "b".into() },
        ];
        let request = CompletionRequest {
            messages: vec![asked, first, super::super::Message::tool_result("b", "text"), super::super::Message::new(super::super::Role::User, "next")],
            ..req()
        };
        let sent = body(&request, true);
        let roles: Vec<&str> = sent["messages"].as_array().unwrap().iter().map(|m| m["role"].as_str().unwrap()).collect();
        assert_eq!(roles, vec!["assistant", "tool", "tool", "user", "user"], "an image message split the tool messages that answer one assistant message");
    }

    #[test]
    fn calls_a_local_server_streams_without_an_index_stay_separate_calls() {
        let mut together = Mapper::new();
        together
            .frame(
                &json!({"choices":[{"delta":{"tool_calls":[
                    {"id":"a","function":{"name":"Read","arguments":"{\"path\":\"x\"}"}},
                    {"id":"b","function":{"name":"Read","arguments":"{\"path\":\"y\"}"}}
                ]}}]})
                .to_string(),
            )
            .unwrap();
        let mut apart = Mapper::new();
        for (id, path) in [("a", "x"), ("b", "y")] {
            apart
                .frame(
                    &json!({"choices":[{"delta":{"tool_calls":[
                        {"id":id,"function":{"name":"Read","arguments":format!("{{\"path\":\"{path}\"}}")}}
                    ]}}]})
                    .to_string(),
                )
                .unwrap();
        }
        for (shape, mapper) in [("in one delta", together), ("in two deltas", apart)] {
            let response = mapper.finish(1).unwrap();
            let read: Vec<(String, Value)> = response.tool_calls.iter().map(|call| (call.call_id.clone(), call.args["path"].clone())).collect();
            assert_eq!(read, vec![("a".to_string(), json!("x")), ("b".to_string(), json!("y"))], "two calls streamed without an index {shape} were not kept apart");
        }
    }

    #[test]
    fn arguments_sent_as_an_object_are_the_calls_arguments() {
        let mut m = Mapper::new();
        m.frame(
            &json!({"choices":[{"delta":{"tool_calls":[
                {"index":0,"id":"a","function":{"name":"Read","arguments":{"path":"a.rs"}}}
            ]}}]})
            .to_string(),
        )
        .unwrap();
        let response = m.finish(1).unwrap();
        assert_eq!(response.tool_calls[0].args["path"], "a.rs", "arguments a server sent as an object were dropped");
    }

    #[test]
    fn arguments_that_are_not_one_object_are_refused_to_the_model_not_the_session() {
        for broken in ["{\"path\": \"a.rs\"", "{'path': 'a'}", "null"] {
            let mut m = Mapper::new();
            m.frame(
                &json!({"choices":[{"delta":{"tool_calls":[
                    {"index":0,"id":"a","function":{"name":"Read","arguments":broken}}
                ]}}]})
                .to_string(),
            )
            .unwrap();
            let response = m.finish(1).unwrap_or_else(|why| panic!("`{broken}` as a call's arguments ended the reply: {why:?}"));
            let refused = crate::tools::exec::preflight("Read", &Value::Object(response.tool_calls[0].args.clone()))
                .expect_err("a call whose arguments could not be read was let through");
            assert!(refused.contains("could not be read") && refused.contains("Nothing was run"), "{refused}");
        }
    }

    #[test]
    fn a_tool_call_that_never_names_a_tool_is_an_error_not_a_silent_drop() {
        let mut m = Mapper::new();
        m.frame(
            &json!({"choices":[{"delta":{"tool_calls":[
                {"index":0,"function":{"arguments":"{}"}}
            ]}}]})
            .to_string(),
        )
        .unwrap();
        assert!(m.finish(1).is_err());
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
            let (url,peer)=crate::security::outbound::peer_reply_for_bound("text/event-stream",format!("data: {}\n\ndata: {}\n\ndata: [DONE]\n\n", serde_json::json!({"choices":[{"index":0,"delta":{"content":text}}]}), serde_json::json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]})));
            let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            let answer=runtime.block_on(async {
                let client=crate::security::outbound::a_client_that_stays_where_it_was_sent().build().unwrap();
                let request=client.get(&url);
                let (tx,mut rx)=tokio::sync::mpsc::channel(64);
                let reader=tokio::spawn(async move {while rx.recv().await.is_some() {}});
                let answer=stream_turn(request, std::time::Duration::from_secs(10), &tx, false, "fixture").await;
                drop(tx);reader.await.unwrap();answer
            });
            let sent=peer.join().unwrap();
            eprintln!("peer openai event: large={large} bytes_sent={sent} elapsed={:?}",started.elapsed());
            if large {assert!(answer.as_ref().err().is_some_and(|why|why.to_string().contains("byte limit")),"oversized provider event was accepted: {}",answer.is_ok());}
            else {assert!(answer.is_ok(),"small stream control: {answer:?}");}
        }
    }

    #[test]
    fn a_rate_limit_whose_body_is_cut_is_still_a_rate_limit() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1/chat/completions", listener.local_addr().unwrap());
        let peer = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
            let mut head = Vec::new();
            let mut byte = [0];
            while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                head.push(byte[0]);
            }
            stream.write_all(b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 7\r\nContent-Length: 1000\r\n\r\n{\"error\":").unwrap();
        });
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let answer = runtime.block_on(async {
            let request = crate::security::outbound::a_client_that_stays_where_it_was_sent().build().unwrap().get(&url);
            let (tx, mut rx) = tokio::sync::mpsc::channel(64);
            let reader = tokio::spawn(async move { while rx.recv().await.is_some() {} });
            let answer = stream_turn(request, std::time::Duration::from_secs(10), &tx, false, "fixture").await;
            drop(tx);
            reader.await.unwrap();
            answer
        });
        peer.join().unwrap();
        assert!(matches!(answer, Err(AdapterError::RateLimitError { .. })), "a 429 whose body was cut short was not reported as a rate limit: {answer:?}");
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
            eprintln!("peer openai model list: large={large} bytes_sent={sent} elapsed={:?}",started.elapsed());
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
        eprintln!("peer openai health_check: completed={} elapsed={elapsed:?}",answered.is_ok());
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
        eprintln!("peer openai list_models: completed={} elapsed={elapsed:?}",answered.is_ok());
        assert!(answered.is_ok(),"the peer held list_models beyond the configured one-second deadline");
    }

    #[test]
    fn a_peer_stream_of_small_events_cannot_exceed_the_total_byte_limit() {
        let started=std::time::Instant::now();
        let event=format!("data: {}\n\n",serde_json::json!({"choices":[{"index":0,"delta":{"content":"x".repeat(16384)}}]}));
        let mut body=event.repeat(4097);
        body.push_str(&format!("data: {}\n\ndata: [DONE]\n\n",serde_json::json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]})));
        let (url,peer)=crate::security::outbound::peer_reply_for_bound("text/event-stream",body);
        let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let answer=runtime.block_on(async {
            let request=crate::security::outbound::a_client_that_stays_where_it_was_sent().build().unwrap().get(url);
            let (tx,mut rx)=tokio::sync::mpsc::channel(64);let consumer=tokio::spawn(async move {while rx.recv().await.is_some(){}});
            let answer=stream_turn(request,std::time::Duration::from_secs(20),&tx,false,"fixture").await;
            drop(tx);consumer.await.unwrap();answer
        });
        let sent=peer.join().unwrap();eprintln!("peer small-event stream: bytes_sent={sent} accepted={} elapsed={:?}",answer.is_ok(),started.elapsed());
        assert!(answer.as_ref().err().is_some_and(|why|why.to_string().contains("byte limit")),"individually small frames grew an unlimited complete reply");
    }
}

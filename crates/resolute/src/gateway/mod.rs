pub mod anthropic;
pub mod billing;
pub mod capabilities;
pub mod catalog;
pub mod error;
pub mod fallback;
pub mod gemini;
pub mod local_listener;
pub mod manifest;
pub mod openai;
pub mod registry;
pub mod sampling;
pub mod sse;
pub mod store;
pub mod usage;
pub mod vendors;
pub(crate) mod window;

use std::collections::BTreeMap;

pub fn fresh_call_number() -> u128 {
    initial_call_number(0)
}

use std::future::Future;
use std::pin::Pin;

use serde_json::{Map, Value};
use tokio_stream::Stream;

pub use capabilities::AdapterCapabilities;
pub use error::{AdapterError, Disposition};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AdapterId {
    OpenAiCompat,
    AnthropicNative,
    GoogleGemini,
    LlamaCpp,
}

pub const ALL_ADAPTERS: [AdapterId; 4] = [
    AdapterId::OpenAiCompat,
    AdapterId::AnthropicNative,
    AdapterId::GoogleGemini,
    AdapterId::LlamaCpp,
];

impl AdapterId {
    pub fn as_str(self) -> &'static str {
        match self {
            AdapterId::OpenAiCompat => "openai_compat",
            AdapterId::AnthropicNative => "anthropic",
            AdapterId::GoogleGemini => "google_gemini",
            AdapterId::LlamaCpp => "llama_cpp",
        }
    }

    pub fn parse(raw: &str) -> Option<AdapterId> {
        ALL_ADAPTERS.into_iter().find(|a| a.as_str() == raw)
    }
}

pub fn construct_adapter(
    adapter: AdapterId,
    base_url: String,
    api_key: Option<String>,
    timeout_sec: u64,
) -> Result<Box<dyn BackendAdapter>, AdapterError> {
    match adapter {
        AdapterId::AnthropicNative => anthropic::Adapter::new(base_url, api_key, timeout_sec)
            .map(|built| Box::new(built) as Box<dyn BackendAdapter>),
        AdapterId::GoogleGemini => gemini::Adapter::new(base_url, api_key, timeout_sec)
            .map(|built| Box::new(built) as Box<dyn BackendAdapter>),
        id @ (AdapterId::OpenAiCompat | AdapterId::LlamaCpp) => {
            openai::Adapter::for_backend(id, base_url, api_key, timeout_sec)
                .map(|built| Box::new(built) as Box<dyn BackendAdapter>)
        }
    }
}

pub fn adapter_for_provider(provider: &str) -> Option<AdapterId> {
    crate::cli::providers::find(provider).map(|known| known.adapter)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Tool => "tool",
        }
    }

    pub fn parse(raw: &str) -> Option<Role> {
        Some(match raw {
            "system" => Role::System,
            "user" => Role::User,
            "assistant" => Role::Assistant,
            "tool" => Role::Tool,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImagePart {
    pub media_type: String,
    pub data: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProviderContent {
    Anthropic(Vec<Value>),
    Gemini(Vec<Value>),
}

impl ProviderContent {
    pub fn encode_provider_content(&self) -> Value {
        match self {
            Self::Anthropic(blocks) => serde_json::json!({"anthropic": blocks}),
            Self::Gemini(parts) => serde_json::json!({"gemini": parts}),
        }
    }

    pub fn decode_provider_content(value: &Value) -> Option<Self> {
        if let Some(blocks) = value.get("anthropic").and_then(Value::as_array) {
            Some(Self::Anthropic(blocks.clone()))
        } else {
            value.get("gemini").and_then(Value::as_array).map(|parts| Self::Gemini(parts.clone()))
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub provider_content: Option<ProviderContent>,
    pub role: Role,
    pub content: String,
    pub call_id: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub images: Vec<ImagePart>,
    pub said_by: Option<String>,
}

pub const SAID_BY_THE_OPERATOR: &str = "operator";
pub const SAID_BY_A_TOOL: &str = "tool";
pub const SAID_BY_A_SKILL: &str = "skill";
pub const SAID_IN_A_SUMMARY: &str = "summary";

impl Message {
    pub fn new(role: Role, content: impl Into<String>) -> Message {
        Message {
            provider_content: None,
            role,
            content: content.into(),
            call_id: None,
            tool_calls: Vec::new(),
            images: Vec::new(),
            said_by: None,
        }
    }

    pub fn said_by(mut self, who: &str) -> Message {
        self.said_by = Some(who.to_string());
        self
    }

    pub fn assistant_calls(content: impl Into<String>, tool_calls: Vec<ToolCall>) -> Message {
        Message {
            provider_content: None,
            role: Role::Assistant,
            content: content.into(),
            call_id: None,
            tool_calls,
            images: Vec::new(),
            said_by: None,
        }
    }

    pub fn tool_result(call_id: impl Into<String>, content: impl Into<String>) -> Message {
        Message {
            provider_content: None,
            role: Role::Tool,
            content: content.into(),
            call_id: Some(call_id.into()),
            tool_calls: Vec::new(),
            images: Vec::new(),
            said_by: None,
        }
    }
}

pub const UNREADABLE_ARGUMENTS: &str = "__unreadable_arguments";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCall {
    pub tool: String,
    pub args: Map<String, Value>,
    pub call_id: String,
}

impl ToolCall {
    pub fn to_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("tool".into(), Value::from(self.tool.clone()));
        out.insert("args".into(), Value::Object(self.args.clone()));
        out.insert("call_id".into(), Value::from(self.call_id.clone()));
        Value::Object(out)
    }

    pub fn from_json(value: &Value) -> Option<ToolCall> {
        let obj = value.as_object()?;
        Some(ToolCall {
            tool: obj.get("tool")?.as_str()?.to_string(),
            args: obj.get("args")?.as_object()?.clone(),
            call_id: obj.get("call_id")?.as_str()?.to_string(),
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompletionRequest {
    pub model: String,
    pub messages: Vec<Message>,
    pub tools: Vec<Value>,
    pub temperature: Option<f64>,
    pub max_tokens: Option<u32>,
    pub stream: bool,
    pub stop: Vec<String>,
    pub top_p: Option<f64>,
    pub extra: Map<String, Value>,
    pub is_retry: bool,
}

impl CompletionRequest {
    pub fn new(model: impl Into<String>, messages: Vec<Message>) -> CompletionRequest {
        CompletionRequest {
            model: model.into(),
            messages,
            tools: Vec::new(),
            temperature: None,
            max_tokens: None,
            stream: false,
            stop: Vec::new(),
            top_p: None,
            extra: Map::new(),
            is_retry: false,
        }
    }

    pub fn on_retry(mut self, retries_used: u32) -> CompletionRequest {
        self.is_retry = retries_used > 0;
        self
    }

    pub fn with_streaming(mut self, caps: &AdapterCapabilities) -> CompletionRequest {
        self.stream = caps.streaming;
        self
    }
}

pub fn no_tool_calls_notice(model: &str) -> String {
    format!(
        "No tools were offered to `{model}` this turn: its manifest declares \
         `capabilities.tool_calls = false`. It can answer in prose but cannot read \
         a file or run a command. Set that field to `true` in the model's manifest \
         if the backend does support tool calling."
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FinishReason {
    Stop,
    ToolCalls,
    Length,
    ContentFilter,
    Error,
}

impl FinishReason {
    pub fn as_str(self) -> &'static str {
        match self {
            FinishReason::Stop => "stop",
            FinishReason::ToolCalls => "tool_calls",
            FinishReason::Length => "length",
            FinishReason::ContentFilter => "content_filter",
            FinishReason::Error => "error",
        }
    }

    pub fn parse(raw: &str) -> Option<FinishReason> {
        Some(match raw.to_ascii_lowercase().as_str() {
            "stop" => FinishReason::Stop,
            "tool_calls" => FinishReason::ToolCalls,
            "length" => FinishReason::Length,
            "content_filter" => FinishReason::ContentFilter,
            "error" => FinishReason::Error,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub tokens_in: Option<u64>,
    pub tokens_in_scope: Option<&'static str>,
    pub tokens_out: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cost: Option<f64>,
    pub cached_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompletionResponse {
    pub provider_content: Option<ProviderContent>,
    pub content: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub finish_reason: FinishReason,
    pub usage: Option<Usage>,
    pub served_model: Option<String>,
    pub served_by: Option<String>,
    pub latency_ms: u64,
    pub usage_object: Option<Value>,
    pub usage_not_asked: bool,
}

impl CompletionResponse {
    pub fn text(content: impl Into<String>, latency_ms: u64) -> CompletionResponse {
        CompletionResponse {
            provider_content: None,
            content: Some(content.into()),
            tool_calls: Vec::new(),
            finish_reason: FinishReason::Stop,
            usage: None,
            served_model: None,
            served_by: None,
            latency_ms,
            usage_object: None,
            usage_not_asked: false,
        }
    }

    pub fn calls(tool_calls: Vec<ToolCall>, latency_ms: u64) -> CompletionResponse {
        CompletionResponse {
            provider_content: None,
            content: None,
            tool_calls,
            finish_reason: FinishReason::ToolCalls,
            usage: None,
            served_model: None,
            served_by: None,
            latency_ms,
            usage_object: None,
            usage_not_asked: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelInfo {
    pub id: String,
    pub context_window: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolCallDelta {
    pub index: u32,
    pub call_id: Option<String>,
    pub tool: Option<String>,
    pub args_fragment: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StreamChunk {
    Notice(String),
    TextDelta(String),
    ReasoningDelta(String),
    ToolCallDelta(ToolCallDelta),
    Completion(Box<CompletionResponse>),
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub type BoxStream<'a, T> = Pin<Box<dyn Stream<Item = T> + Send + 'a>>;

pub async fn wait_for_attempt<F: std::future::Future>(
    future: F,
    limit: std::time::Duration,
    started: std::time::Instant,
    notified: &mut bool,
    tx: &tokio::sync::mpsc::Sender<Result<StreamChunk, AdapterError>>,
) -> Result<F::Output, AdapterError> {
    let waiting = async {
        tokio::select! { answer = future => Some(answer), _ = tx.closed() => None }
    };
    let canceled = || AdapterError::NetworkError("The model request was canceled.".into());
    tokio::pin!(waiting);
    let deadline = (!limit.is_zero()).then(|| tokio::time::Instant::now() + limit.saturating_sub(started.elapsed()));
    let attempt = async {
        if !*notified {
            let left = std::time::Duration::from_secs(60).saturating_sub(started.elapsed());
            if let Ok(answer) = tokio::time::timeout(left, &mut waiting).await { return answer.ok_or_else(canceled); }
            *notified = true;
            let _ = tx.send(Ok(StreamChunk::Notice("This model request has taken more than 60 s; it is still running.".into()))).await;
        }
        waiting.await.ok_or_else(canceled)
    };
    match deadline {
        Some(deadline) => tokio::time::timeout_at(deadline, attempt).await.map_err(|_| error::the_attempt_ran_out(limit))?,
        None => attempt.await,
    }
}

pub fn retry_timeout(model_timeout_sec: u64) -> std::time::Duration {
    std::time::Duration::from_secs((model_timeout_sec / 2).max(1))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndpointIdentity(String);

impl EndpointIdentity {
    pub fn of_adapter_and_base_url(adapter: &str, base_url: &str) -> Self {
        let digest = ring::digest::digest(&ring::digest::SHA256, format!("{adapter}\0{}", base_url.trim_end_matches('/')).as_bytes());
        let hex: String = digest.as_ref().iter().take(16).map(|byte| format!("{byte:02x}")).collect();
        Self(format!("{adapter}:{hex}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub trait BackendAdapter: Send + Sync {
    fn id(&self) -> &str;

    fn endpoint(&self) -> EndpointIdentity;

    fn complete(
        &self,
        request: CompletionRequest,
    ) -> BoxStream<'_, Result<StreamChunk, AdapterError>>;

    fn list_models(&self) -> BoxFuture<'_, Result<Vec<ModelInfo>, AdapterError>>;

    fn health_check(&self) -> BoxFuture<'_, Result<bool, AdapterError>>;

    fn capabilities(&self) -> AdapterCapabilities;

    fn attempt_timeout(&self) -> Option<std::time::Duration> {
        None
    }
}

pub struct Registry {
    adapters: BTreeMap<String, Box<dyn BackendAdapter>>,
}

impl Default for Registry {
    fn default() -> Registry {
        Registry::new()
    }
}

impl Registry {
    pub fn new() -> Registry {
        Registry {
            adapters: BTreeMap::new(),
        }
    }

    pub fn register(&mut self, adapter: Box<dyn BackendAdapter>) {
        self.adapters.insert(adapter.id().to_string(), adapter);
    }

    pub fn get(&self, id: &str) -> Option<&dyn BackendAdapter> {
        self.adapters.get(id).map(|a| a.as_ref())
    }

    pub fn for_backend(&self, backend: &str) -> Result<&dyn BackendAdapter, AdapterError> {
        self.get(backend).ok_or_else(|| {
            AdapterError::InvalidRequest(format!(
                "No adapter named '{backend}'. The adapters this build has are {}, and a \
                 model can use only those.",
                ALL_ADAPTERS
                    .iter()
                    .map(|a| a.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })
    }

    pub fn ids(&self) -> Vec<&str> {
        self.adapters.keys().map(String::as_str).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    #[test]
    fn finish_reasons_are_case_insensitive() {
        for (raw, expected) in [("STOP", super::FinishReason::Stop), ("Tool_Calls", super::FinishReason::ToolCalls), ("ERROR", super::FinishReason::Error)] {
            assert_eq!(super::FinishReason::parse(raw), Some(expected));
        }
        assert_eq!(super::FinishReason::parse("eos"), None);
    }

    #[test]
    fn the_retry_window_is_half_and_never_zero() {
        assert_eq!(super::retry_timeout(60), Duration::from_secs(30));
        assert_eq!(super::retry_timeout(40), Duration::from_secs(20));
        assert_eq!(super::retry_timeout(1), Duration::from_secs(1));
    }

    #[test]
    fn a_retry_asks_for_the_shortened_window_and_a_first_attempt_does_not() {
        let first = super::CompletionRequest::new("m", Vec::new()).on_retry(0);
        assert!(!first.is_retry, "attempt one is not a retry");
        for used in 1..=3 {
            assert!(
                super::CompletionRequest::new("m", Vec::new())
                    .on_retry(used)
                    .is_retry,
                "retry {used} must ask for the shortened window"
            );
        }
    }

    use super::*;
    use serde_json::json;

    struct Fake(AdapterId);

    impl BackendAdapter for Fake {
        fn endpoint(&self) -> crate::gateway::EndpointIdentity { crate::gateway::EndpointIdentity::of_adapter_and_base_url("Fake", "test://fake") }
        fn id(&self) -> &str {
            self.0.as_str()
        }
        fn complete(
            &self,
            _r: CompletionRequest,
        ) -> BoxStream<'_, Result<StreamChunk, AdapterError>> {
            Box::pin(tokio_stream::iter(vec![
                Ok(StreamChunk::TextDelta("hello".into())),
                Ok(StreamChunk::Completion(Box::new(CompletionResponse::text(
                    "hello", 12,
                )))),
            ]))
        }
        fn list_models(&self) -> BoxFuture<'_, Result<Vec<ModelInfo>, AdapterError>> {
            Box::pin(async {
                Ok(vec![ModelInfo {
                    id: "m".into(),
                    context_window: Some(128_000),
                }])
            })
        }
        fn health_check(&self) -> BoxFuture<'_, Result<bool, AdapterError>> {
            Box::pin(async { Ok(true) })
        }
        fn capabilities(&self) -> AdapterCapabilities {
            AdapterCapabilities::for_adapter(self.0)
        }
    }

    fn call() -> ToolCall {
        ToolCall {
            tool: "Read".into(),
            args: json!({"path": "/tmp/x"}).as_object().cloned().unwrap(),
            call_id: "c_01".into(),
        }
    }

    #[test]
    fn the_inventory_is_the_declared_four() {
        assert_eq!(ALL_ADAPTERS.len(), 4);
        for (id, name) in [
            (AdapterId::OpenAiCompat, "openai_compat"),
            (AdapterId::AnthropicNative, "anthropic"),
            (AdapterId::GoogleGemini, "google_gemini"),
            (AdapterId::LlamaCpp, "llama_cpp"),
        ] {
            assert_eq!(id.as_str(), name);
            assert_eq!(AdapterId::parse(name), Some(id));
        }
        assert_eq!(AdapterId::parse("invented"), None);
    }

    #[test]
    fn provider_selection_matches_the_declared_table() {
        for provider in [
            "openrouter",
            "openai",
            "deepseek",
            "zai",
            "moonshot",
            "custom",
            "ollama",
            "vllm",
        ] {
            assert_eq!(
                adapter_for_provider(provider),
                Some(AdapterId::OpenAiCompat),
                "{provider}"
            );
        }
        assert_eq!(
            adapter_for_provider("anthropic"),
            Some(AdapterId::AnthropicNative)
        );
        assert_eq!(
            adapter_for_provider("google"),
            Some(AdapterId::GoogleGemini)
        );
        assert_eq!(adapter_for_provider("llamacpp"), Some(AdapterId::LlamaCpp));
        assert_eq!(adapter_for_provider("nonesuch"), None);
    }

    #[test]
    fn every_first_run_provider_resolves_to_an_adapter() {
        for provider in crate::setup::model::PROVIDERS {
            assert!(
                adapter_for_provider(provider.id).is_some(),
                "wizard offers '{}' but no adapter serves it",
                provider.id
            );
        }
        for backend in ["ollama", "llamacpp", "vllm"] {
            assert!(adapter_for_provider(backend).is_some(), "{backend}");
        }
    }

    #[test]
    fn a_tool_call_round_trips_in_the_event_log_shape() {
        let original = call();
        let json = original.to_json();
        assert_eq!(json["tool"], "Read");
        assert_eq!(json["call_id"], "c_01");
        assert_eq!(ToolCall::from_json(&json), Some(original));
    }

    #[test]
    fn a_malformed_tool_call_does_not_parse() {
        assert_eq!(ToolCall::from_json(&json!({"tool": "Read"})), None);
        assert_eq!(ToolCall::from_json(&json!("not an object")), None);
    }

    #[test]
    fn streaming_is_off_unless_the_backend_declares_it() {
        let request = CompletionRequest::new("m", vec![Message::new(Role::User, "hi")]);
        assert!(!request.stream, "default is false");

        let streaming = request
            .clone()
            .with_streaming(&AdapterCapabilities::for_adapter(AdapterId::OpenAiCompat));
        assert!(streaming.stream);

        let batch = request.with_streaming(&AdapterCapabilities::for_adapter(AdapterId::LlamaCpp));
        assert!(
            !batch.stream,
            "llama.cpp does not stream unless in server mode"
        );
    }

    #[test]
    fn every_adapter_the_product_can_build_streams() {
        for id in ALL_ADAPTERS {
            let declared = AdapterCapabilities::for_adapter(id);
            let effective = match id {
                AdapterId::LlamaCpp => declared.with_server_mode(),
                _ => declared,
            };
            assert!(
                effective.streaming,
                "{id:?} does not stream, so the gateway's batch mode is now required: \
                 send the request, wait for the full response and display it"
            );
        }
    }

    #[test]
    fn extra_is_the_only_escape_hatch() {
        let mut request = CompletionRequest::new("m", vec![]);
        request
            .extra
            .insert("thinking".into(), json!({"type": "enabled"}));
        assert_eq!(request.extra["thinking"]["type"], "enabled");
    }

    #[test]
    fn every_role_round_trips() {
        for role in [Role::System, Role::User, Role::Assistant, Role::Tool] {
            assert_eq!(Role::parse(role.as_str()), Some(role));
        }
        assert_eq!(Role::parse("invented"), None);
    }

    #[test]
    fn a_tool_message_carries_the_call_it_answers() {
        let message = Message::tool_result("c_01", "file contents");
        assert_eq!(message.role, Role::Tool);
        assert_eq!(message.call_id.as_deref(), Some("c_01"));
    }

    #[test]
    fn every_finish_reason_round_trips() {
        for reason in [
            FinishReason::Stop,
            FinishReason::ToolCalls,
            FinishReason::Length,
            FinishReason::ContentFilter,
            FinishReason::Error,
        ] {
            assert_eq!(FinishReason::parse(reason.as_str()), Some(reason));
        }
        assert_eq!(FinishReason::parse("invented"), None);
    }

    #[test]
    fn the_registry_resolves_a_registered_adapter() {
        let mut registry = Registry::new();
        registry.register(Box::new(Fake(AdapterId::OpenAiCompat)));
        assert!(registry.for_backend("openai_compat").is_ok());
        assert_eq!(registry.ids(), vec!["openai_compat"]);
    }

    #[test]
    fn an_unknown_backend_names_what_is_available() {
        let registry = Registry::new();
        let err = match registry.for_backend("mystery") {
            Ok(_) => panic!("an unregistered backend must not resolve"),
            Err(err) => err,
        };
        let message = err.to_string();
        assert!(message.contains("mystery"));
        assert!(message.contains("openai_compat"));
        assert!(
            !message.contains("plugin"),
            "the message sends the operator to install an adapter as a plugin, which \
             nothing in this build can do: {message}"
        );
        assert!(!err.may_fall_back());
    }

    #[tokio::test]
    async fn an_adapter_reports_its_own_id_and_capabilities() {
        use tokio_stream::StreamExt;

        let adapter = Fake(AdapterId::AnthropicNative);
        assert_eq!(adapter.id(), "anthropic");
        assert!(adapter.capabilities().streaming);

        let chunks: Vec<_> = adapter
            .complete(CompletionRequest::new("m", vec![]))
            .collect::<Result<Vec<_>, _>>()
            .await
            .unwrap();
        match chunks.last().unwrap() {
            StreamChunk::Completion(response) => assert_eq!(response.latency_ms, 12),
            other => panic!("expected a Completion chunk last, got {other:?}"),
        }
        assert!(adapter.health_check().await.unwrap());
        assert_eq!(adapter.list_models().await.unwrap().len(), 1);
    }
}

fn initial_call_number(_clock: u64) -> u128 {
    let mut bytes = [0u8; 16];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes)
        .expect("The machine gave no random bytes for a call identifier; no call can be issued. Ask the operator to repair the random source.");
    u128::from_le_bytes(bytes)
}
#[cfg(test)]
mod durable_values {
 #[test]
 fn generated_call_ids_do_not_repeat_when_a_restart_repeats_the_clock() {
  let mut ids=std::collections::HashSet::new();
  for _ in 0..64 { assert!(ids.insert(super::initial_call_number(10_000)), "a restarted adapter reissued the call number from the same wall clock"); }
 }
}

#[cfg(test)]
mod finite_attempt_notice_tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test(start_paused = true)]
    async fn a_finite_attempt_reports_waiting_and_keeps_its_absolute_deadline() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        let task = tokio::spawn(async move {
            let mut notified = false;
            wait_for_attempt(std::future::pending::<()>(), Duration::from_secs(120), std::time::Instant::now(), &mut notified, &tx).await
        });
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(61)).await;
        tokio::task::yield_now().await;
        assert!(matches!(rx.try_recv(), Ok(Ok(StreamChunk::Notice(said))) if said.contains("60 s") && said.contains("still running")));
        assert!(!task.is_finished());
        tokio::time::advance(Duration::from_secs(58)).await;
        tokio::task::yield_now().await;
        assert!(!task.is_finished(), "the notice shortened the original deadline");
        tokio::time::advance(Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        assert!(task.is_finished(), "the notice extended the original deadline");
        assert!(error::is_an_attempt_that_ran_out(&task.await.unwrap().unwrap_err()));
        assert!(rx.try_recv().is_err(), "a still-running notice was sent twice");
    }
}

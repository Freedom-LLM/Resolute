use std::io;

use super::prompt::{Choice, Prompt};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Provider {
    pub id: &'static str,
    pub label: &'static str,
    pub key_env: &'static str,
}

pub const PROVIDERS: &[Provider] = &[
    Provider {
        id: "openrouter",
        label: "OpenRouter",
        key_env: "OPENROUTER_API_KEY",
    },
    Provider {
        id: "anthropic",
        label: "Anthropic",
        key_env: "ANTHROPIC_API_KEY",
    },
    Provider {
        id: "openai",
        label: "OpenAI",
        key_env: "OPENAI_API_KEY",
    },
    Provider {
        id: "xai",
        label: "xAI (Grok)",
        key_env: "XAI_API_KEY",
    },
    Provider {
        id: "google",
        label: "Google Gemini",
        key_env: "GOOGLE_API_KEY",
    },
    Provider {
        id: "zai",
        label: "Z.ai (GLM)",
        key_env: "GLM_API_KEY",
    },
    Provider {
        id: "moonshot",
        label: "Moonshot (Kimi)",
        key_env: "MOONSHOT_API_KEY",
    },
    Provider {
        id: "deepseek",
        label: "DeepSeek",
        key_env: "DEEPSEEK_API_KEY",
    },
    Provider {
        id: crate::cli::providers::OWN_PROVIDER_KEY,
        label: crate::cli::providers::CONFIGURE_YOUR_OWN,
        key_env: "RESOLUTE_API_KEY",
    },
];

pub fn provider(id: &str) -> Option<&'static Provider> {
    PROVIDERS.iter().find(|p| p.id == id)
}

fn license_for_provider(provider: &str) -> String {
    crate::gateway::registry::class_for_provider(provider)
        .as_str()
        .to_string()
}

fn ask_license_class(p: &mut dyn Prompt) -> io::Result<String> {
    loop {
        let answer = p.input(
            "License class, logged on every turn (own, permissive-reviewed, restricted, proprietary) [proprietary]",
            false,
        )?;
        let trimmed = answer.trim();
        if trimmed.is_empty() {
            return Ok(crate::events::LicenseClass::Proprietary
                .as_str()
                .to_string());
        }
        if let Some(class) = crate::events::LicenseClass::parse(trimmed) {
            return Ok(class.as_str().to_string());
        }
        p.say(
            "Type own, permissive-reviewed, restricted or proprietary.",
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyStorage {
    EnvVar,
    SecretsFile,
}

pub trait Probe {
    fn list_models(&mut self, provider: &Provider, api_key: &str, at: &str) -> Option<Vec<String>>;
    fn vllm_models(&mut self, base_url: &str) -> Option<Vec<String>>;
    fn test_prompt(&mut self, model: &ModelConfig) -> Result<String, String>;
    fn reach_the_backend(&mut self) -> Reach;
    fn context_window(&mut self, _backend: &str, _base_url: &str, _model: &str) -> Option<u32> { None }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reach {
    Answered(String),
    Busy(String),
    Refused(String),
}

pub struct LiveProbe;

const PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

impl LiveProbe {
    fn ids(base_url: &str, api_key: Option<&str>) -> Option<Vec<String>> {
        let entries = crate::gateway::catalog::fetch(base_url, api_key, PROBE_TIMEOUT).ok()?;
        Some(entries.into_iter().map(|entry| entry.id).collect())
    }
}

impl Probe for LiveProbe {
    fn list_models(&mut self, _provider: &Provider, api_key: &str, at: &str) -> Option<Vec<String>> {
        let key = (!api_key.trim().is_empty()).then_some(api_key);
        LiveProbe::ids(at, key)
    }

    fn vllm_models(&mut self, base_url: &str) -> Option<Vec<String>> {
        LiveProbe::ids(base_url, None)
    }

    fn context_window(&mut self, backend: &str, base_url: &str, model: &str) -> Option<u32> {
        crate::gateway::window::reported(crate::gateway::adapter_for_provider(backend)?, backend, base_url, None, model).map(|report| report.bound)
    }

    fn test_prompt(&mut self, model: &ModelConfig) -> Result<String, String> {
        let base_url = match model.base_url.as_deref() {
            Some(url) => url.to_string(),
            None => crate::cli::providers::find(&model.backend)
                .map(|p| p.base_url.to_string())
                .ok_or_else(|| format!("No endpoint is known for backend `{}`.", model.backend))?,
        };
        let adapter = crate::gateway::adapter_for_provider(&model.backend)
            .ok_or_else(|| format!("No adapter serves provider `{}`.", model.backend))?;
        let api_key = match (&model.key_storage, model.key_value.clone()) {
            (Some(KeyStorage::EnvVar), Some(reference)) => {
                let name = reference
                    .strip_prefix("${")
                    .and_then(|name| name.strip_suffix('}'))
                    .unwrap_or(&reference);
                std::env::var(name).ok()
            }
            (_, other) => other,
        };
        ask(adapter, &base_url, api_key, &model.model_id).map_err(|err| err.to_string())
    }

    fn reach_the_backend(&mut self) -> Reach {
        let cwd = std::env::current_dir().unwrap_or_default();
        let config = match crate::config::load_for_cwd(&cwd) {
            Ok(config) => config,
            Err(err) => {
                return Reach::Refused(format!(
                    "Configuration does not load; no request sent: {}",
                    err.to_string().trim()
                ));
            }
        };
        let get = |path: &str| {
            config
                .get(path)
                .and_then(|entry| entry.node.as_str())
                .map(str::to_string)
        };
        let (Some(backend), Some(model_id)) = (get("model.backend"), get("model.id")) else {
            return Reach::Refused(
                "`model.backend` and `model.id` are not both set. Fix: resolute setup model"
                    .into(),
            );
        };
        let Some(adapter) = crate::gateway::adapter_for_provider(&backend) else {
            return Reach::Refused(format!(
                "No adapter serves provider `{backend}`. Fix: resolute setup model"
            ));
        };
        let Some(base_url) = get("model.base_url").or_else(|| {
            crate::cli::providers::find(&backend)
                .map(|known| known.base_url.to_string())
                .filter(|url| !url.is_empty())
        }) else {
            return Reach::Refused(format!(
                "Provider `{backend}` has no `base_url`. Fix: set one under `[model]` in config.toml."
            ));
        };
        let asked = ask(adapter, &base_url, get("model.api_key"), &model_id);
        reach_from(asked, &model_id, &backend, &base_url)
    }
}

pub fn reach_from(
    asked: Result<String, crate::gateway::AdapterError>,
    model_id: &str,
    backend: &str,
    base_url: &str,
) -> Reach {
    use crate::gateway::AdapterError;
    match asked {
        Ok(_) => Reach::Answered(format!("{model_id} via {backend} answered")),
        Err(
            err @ (AdapterError::RateLimitError { .. }
            | AdapterError::ModelOverloaded(_)
            | AdapterError::TransientHttp { .. }),
        ) => Reach::Busy(format!(
            "{base_url} is busy ({err}). Retry shortly: resolute setup doctor"
        )),
        Err(err @ (AdapterError::AuthError(_) | AdapterError::PermissionDenied(_))) => {
            Reach::Refused(format!(
                "{base_url} refused the API key ({err}). Fix: check the key, then resolute setup model"
            ))
        }
        Err(err) => Reach::Refused(format!("{model_id} via {backend} did not answer: {err}")),
    }
}

fn ask(
    adapter: crate::gateway::AdapterId,
    base_url: &str,
    api_key: Option<String>,
    model_id: &str,
) -> Result<String, crate::gateway::AdapterError> {
    use crate::gateway::{AdapterError, CompletionRequest, Message, Role, StreamChunk};
    use tokio_stream::StreamExt;

    let built = crate::gateway::construct_adapter(
        adapter,
        base_url.to_string(),
        api_key,
        PROBE_TIMEOUT.as_secs(),
    )?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| AdapterError::Unknown(format!("no async runtime: {err}")))?;
    runtime.block_on(async {
        let request = CompletionRequest::new(model_id, vec![Message::new(Role::User, "Hello")])
            .with_streaming(&built.capabilities());
        let mut said = String::new();
        let answered = tokio::time::timeout(PROBE_TIMEOUT, async {
            let mut stream = built.complete(request);
            while let Some(chunk) = stream.next().await {
                match chunk? {
                    StreamChunk::TextDelta(text) => said.push_str(&text),
                    StreamChunk::Completion(done) => {
                        if said.is_empty() {
                            said = done.content.unwrap_or_default();
                        }
                        break;
                    }
                    StreamChunk::Notice(message) => eprintln!("{message}"),
                    StreamChunk::ToolCallDelta(_) | StreamChunk::ReasoningDelta(_) => {}
                }
            }
            Ok::<(), AdapterError>(())
        })
        .await;
        match answered {
            Ok(finished) => finished.map(|()| said.trim().to_string()),
            Err(_) => Err(AdapterError::NetworkError(format!(
                "{}no answer from {base_url} in {}s",
                crate::gateway::error::TIMED_OUT,
                PROBE_TIMEOUT.as_secs()
            ))),
        }
    })
}

pub struct OfflineProbe;

impl Probe for OfflineProbe {
    fn list_models(&mut self, _provider: &Provider, _api_key: &str, _at: &str) -> Option<Vec<String>> {
        None
    }
    fn vllm_models(&mut self, _base_url: &str) -> Option<Vec<String>> {
        None
    }
    fn test_prompt(&mut self, _model: &ModelConfig) -> Result<String, String> {
        Err("Offline, so the test message was not sent.".into())
    }
    fn reach_the_backend(&mut self) -> Reach {
        Reach::Refused("Offline, so the backend was not asked.".into())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelConfig {
    pub backend: String,
    pub model_id: String,
    pub license_class: String,
    pub key_storage: Option<KeyStorage>,
    pub key_value: Option<String>,
    pub base_url: Option<String>,
    pub context_length: Option<u32>,
    pub own_label: Option<String>,
}

pub const VLLM_DEFAULT_URL: &str = "http://localhost:8000/v1";
pub const LLAMACPP_DEFAULT_URL: &str = "http://localhost:8080";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step1 {
    Configured(Box<ModelConfig>),
    Skipped,
}

const PATH_MENU: &[Choice] = &[
    Choice::new("api", "API provider"),
    Choice::new("local", "Local backend"),
    Choice::new("skip", "Skip (configure later)"),
];

const PROVIDER_MENU: &[Choice] = &[
    Choice::new("openrouter", "OpenRouter"),
    Choice::new("anthropic", "Anthropic"),
    Choice::new("openai", "OpenAI"),
    Choice::new("xai", "xAI (Grok)"),
    Choice::new("google", "Google Gemini"),
    Choice::new("zai", "Z.ai (GLM)"),
    Choice::new("moonshot", "Moonshot (Kimi)"),
    Choice::new("deepseek", "DeepSeek"),
    Choice::noted(
        "custom",
        crate::cli::providers::CONFIGURE_YOUR_OWN,
        "Any OpenAI-compatible API, listed under the name you give it",
    ),
    Choice::new("skip", "Skip (configure later)"),
];

const STORAGE_MENU: &[Choice] = &[
    Choice::noted(
        "env",
        "Reference an environment variable",
        "Not for a daemon started at login (it cannot see this shell's variables)",
    ),
    Choice::new("secrets", "Store in the secrets file"),
];

const LOCAL_MENU: &[Choice] = &[
    Choice::new("ollama", "Ollama (recommended)"),
    Choice::new("llamacpp", "llama.cpp (a running llama-server)"),
    Choice::new("vllm", "vLLM (server)"),
    Choice::new("skip", "Skip (configure later)"),
];

pub fn run(
    p: &mut dyn Prompt,
    probe: &mut dyn Probe,
    ollama: &dyn OllamaSource,
) -> io::Result<Step1> {
    p.say("");
    p.say("Step 1: model");

    match p.select("Where does the model run?", PATH_MENU)? {
        "api" => api_path(p, probe),
        "local" => local_path(p, probe, ollama),
        _ => {
            p.say("Model: skipped. Configure later: resolute setup model");
            Ok(Step1::Skipped)
        }
    }
}

fn api_path(p: &mut dyn Prompt, probe: &mut dyn Probe) -> io::Result<Step1> {
    let id = p.select("Select your model provider:", PROVIDER_MENU)?;
    if id == "skip" {
        return Ok(Step1::Skipped);
    }
    let provider = provider(id).expect("the menu only offers known provider ids");
    let yours = provider.id == crate::cli::providers::OWN_PROVIDER_KEY;
    let own_label = if yours { Some(ask_for_a_name_of_your_own(p)?) } else { None };

    let base_url = if yours {
        Some(endpoint_address(p)?)
    } else {
        None
    };
    let asked_at = match &base_url {
        Some(url) => url.clone(),
        None => crate::cli::providers::find(provider.id)
            .map(|known| known.base_url.to_string())
            .unwrap_or_default(),
    };

    let (storage, key_value, api_key) = loop {
        let storage = match p.select(
            "API key: environment variable or secrets file?",
            STORAGE_MENU,
        )? {
            "env" => KeyStorage::EnvVar,
            _ => KeyStorage::SecretsFile,
        };
        match storage {
            KeyStorage::EnvVar => {
                let name = p.input(
                    &format!(
                        "Environment variable holding the key [{}]",
                        provider.key_env
                    ),
                    false,
                )?;
                let name = if name.trim().is_empty() {
                    provider.key_env.to_string()
                } else {
                    name.trim().to_string()
                };
                let live = std::env::var(&name).unwrap_or_default();
                if live.trim().is_empty() {
                    p.say(&format!(
                        "${name} is not set in this shell; not written (an unset reference stops every configuration load). Choose another place, or set it and run resolute setup model again."
                    ));
                    continue;
                }
                p.say(&format!(
                    "For start at login: put `{name}=<the key>` in ~/.config/environment.d/resolute.conf and run `systemctl --user import-environment {name}`; without ${name} that daemon cannot load its configuration."
                ));
                break (storage, format!("${{{name}}}"), live);
            }
            KeyStorage::SecretsFile => {
                let key = loop {
                    let key = p.input("API key", true)?;
                    if !key.trim().is_empty() {
                        break key.trim().to_string();
                    }
                    p.say("A key is required.");
                };
                break (storage, key.clone(), key);
            }
        }
    };

    let model_id = choose_model_id(p, probe.list_models(provider, &api_key, &asked_at), &asked_at)?;
    say_the_window_is_unknown(p);

    Ok(Step1::Configured(Box::new(ModelConfig {
        backend: match &own_label {
            Some(named) => crate::cli::providers::a_name_for_your_own(named).map_err(io::Error::other)?,
            None => provider.id.to_string(),
        },
        model_id,
        license_class: if yours {
            ask_license_class(p)?
        } else {
            license_for_provider(provider.id)
        },
        key_storage: Some(storage),
        key_value: Some(key_value),
        base_url,
        context_length: None,
        own_label,
    })))
}

fn ask_for_a_name_of_your_own(p: &mut dyn Prompt) -> io::Result<String> {
    loop {
        let typed = p.input("Provider name (shown in the provider list)", false)?;
        match crate::cli::providers::a_name_for_your_own(&typed) {
            Ok(_) => return Ok(typed.trim().to_string()),
            Err(why) => p.say(&format!("{why}.")),
        }
    }
}

fn an_address_resolute_can_send_to(typed: &str) -> bool {
    reqwest::Url::parse(typed).ok().is_some_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some_and(|host| !host.is_empty())
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
    })
}

fn not_an_address(p: &mut dyn Prompt, typed: &str) {
    p.say(&format!(
        "`{typed}` is not an address Resolute can send to. Needs http:// or https:// and a host; no user name, password or `#`. Example: https://llm.example.com/v1"
    ));
}

fn endpoint_address(p: &mut dyn Prompt) -> io::Result<String> {
    loop {
        let typed = p.input("Base URL", false)?;
        let typed = typed.trim();
        if an_address_resolute_can_send_to(typed) {
            return Ok(typed.trim_end_matches('/').to_string());
        }
        not_an_address(p, typed);
    }
}

fn local_server_address(p: &mut dyn Prompt, asked: &str, default: &str) -> io::Result<String> {
    loop {
        let raw = p.input(&format!("{asked} [{default}]"), false)?;
        let url = if raw.trim().is_empty() { default.to_string() } else { raw.trim().to_string() };
        if an_address_resolute_can_send_to(&url) {
            return Ok(url);
        }
        not_an_address(p, &url);
    }
}

fn choose_model_id(p: &mut dyn Prompt, listed: Option<Vec<String>>, asked_at: &str) -> io::Result<String> {
    match listed {
        Some(models) if !models.is_empty() => {
            p.say("");
            p.say("Available models:");
            for (n, model) in models.iter().enumerate() {
                p.say(&format!("  {}. {model}", n + 1));
            }
            loop {
                let answer = p.input("Model (number or ID)", false)?;
                if let Ok(n) = answer.parse::<usize>()
                    && n >= 1
                    && n <= models.len()
                {
                    return Ok(models[n - 1].clone());
                }
                if !answer.is_empty() {
                    return Ok(answer);
                }
                p.say("Enter a number from the list or a model ID.");
            }
        }
        Some(_) => {
            p.say(&format!("{asked_at} lists no model."));
            require_nonempty(p, "Enter model ID manually")
        }
        None => {
            p.say(&format!(
                "Could not fetch model list from {asked_at} (check the address and key)."
            ));
            require_nonempty(p, "Enter model ID manually")
        }
    }
}

fn require_nonempty(p: &mut dyn Prompt, question: &str) -> io::Result<String> {
    loop {
        let answer = p.input(question, false)?;
        if !answer.trim().is_empty() {
            return Ok(answer.trim().to_string());
        }
        p.say("A value is required.");
    }
}

pub trait OllamaSource {
    fn installed_models(&self) -> Option<Vec<String>>;
}

const OLLAMA_LIST_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

pub struct OllamaCommand;

impl OllamaSource for OllamaCommand {
    fn installed_models(&self) -> Option<Vec<String>> {
        OllamaAt(None).installed_models()
    }
}

pub struct OllamaAt(pub Option<String>);

impl OllamaAt {
    pub fn ollama_command(&self) -> std::process::Command {
        let mut command = std::process::Command::new("ollama");
        if let Some(server) = &self.0 {
            command.env("OLLAMA_HOST", server);
        }
        command
    }
}

impl OllamaSource for OllamaAt {
    fn installed_models(&self) -> Option<Vec<String>> {
        let mut child = self
            .ollama_command()
            .arg("list")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;
        let mut stdout = child.stdout.take()?;
        let read = std::thread::spawn(move || {
            let mut text = Vec::new();
            std::io::Read::read_to_end(&mut stdout, &mut text).map(|_| text)
        });
        let deadline = std::time::Instant::now() + OLLAMA_LIST_WAIT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(50)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        };
        if !status.success() {
            return None;
        }
        let output = read.join().ok()?.ok()?;
        let text = String::from_utf8_lossy(&output);
        let models: Vec<String> = text
            .lines()
            .skip(1)
            .filter_map(|line| line.split_whitespace().next())
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect();
        Some(models)
    }
}

fn local_path(
    p: &mut dyn Prompt,
    probe: &mut dyn Probe,
    ollama: &dyn OllamaSource,
) -> io::Result<Step1> {
    match p.select("Select your local backend:", LOCAL_MENU)? {
        "ollama" => {
            match ollama.installed_models() {
                Some(models) if !models.is_empty() => {
                    let model_id = choose_from(p, &models, "Model (number)")?;
                    say_the_window_is_unknown(p);
                    Ok(local_config("ollama", model_id, ollama_base_url(std::env::var("OLLAMA_HOST").ok().as_deref()), None))
                }
                Some(_) => {
                    p.say("Ollama: no models pulled.");
                    let model_id =
                        require_nonempty(p, "Model name (pull with `ollama pull`)")?;
                    say_the_window_is_unknown(p);
                    Ok(local_config("ollama", model_id, ollama_base_url(std::env::var("OLLAMA_HOST").ok().as_deref()), None))
                }
                None => {
                    p.say("Ollama did not answer `ollama list` (not installed or not running). Install it from your package manager or start it, then run resolute setup again.");
                    Ok(Step1::Skipped)
                }
            }
        }
        "llamacpp" => {
            p.say(&format!("Requires a running server: `llama-server -m <model>.gguf` (default {LLAMACPP_DEFAULT_URL})"));
            let url = local_server_address(p, "llama.cpp server URL", LLAMACPP_DEFAULT_URL)?;
            match probe.vllm_models(&url) {
                Some(models) if !models.is_empty() => {
                    let model_id = choose_from(p, &models, "Model (number)")?;
                    let window = probe.context_window("llamacpp", &url, &model_id);
                    if window.is_none() { say_the_window_is_unknown(p); }
                    Ok(local_config(
                        "llamacpp",
                        model_id,
                        Some(url),
                        window,
                    ))
                }
                listed => {
                    p.say(&match listed {
                        Some(_) => format!("llama.cpp at {url} lists no model."),
                        None => format!("No llama.cpp server answered at {url}."),
                    });
                    let mut kept = kept_until_it_runs(p, "llamacpp", url, None, "Model: skipped. Start `llama-server -m <model>.gguf`, then: resolute setup model")?;
                    if let Step1::Configured(model) = &mut kept {
                        model.context_length = model.base_url.as_deref().and_then(|url| probe.context_window("llamacpp", url, &model.model_id));
                        if model.context_length.is_none() { say_the_window_is_unknown(p); }
                    }
                    Ok(kept)
                }
            }
        }
        "vllm" => {
            let url = local_server_address(p, "vLLM server URL", VLLM_DEFAULT_URL)?;
            match probe.vllm_models(&url) {
                Some(models) if !models.is_empty() => {
                    let model_id = choose_from(p, &models, "Model (number)")?;
                    Ok(local_config("vllm", model_id, Some(url), None))
                }
                _ => {
                    p.say(&format!(
                        "vLLM at {url} lists no model (unreachable, refused or none served)."
                    ));
                    kept_until_it_runs(p, "vllm", url, None, "Model: skipped. Start the server with a model, then: resolute setup model")
                }
            }
        }
        _ => Ok(Step1::Skipped),
    }
}

fn say_the_window_is_unknown(p: &mut dyn Prompt) {
    p.say("Context window: not known. Set: model.context_length in config.toml");
}


fn kept_until_it_runs(p: &mut dyn Prompt, backend: &str, url: String, context_length: Option<u32>, otherwise: &str) -> io::Result<Step1> {
    if p.confirm(&format!("Keep {url} and name its model now?"), true)? {
        let named = p.input("Model name (as the server lists it)", false)?;
        if !named.trim().is_empty() {
            return Ok(local_config(backend, named.trim().to_string(), Some(url), context_length));
        }
    }
    p.say(otherwise);
    Ok(Step1::Skipped)
}

pub fn ollama_base_url(host: Option<&str>) -> Option<String> {
    let host = host.map(str::trim).filter(|host| !host.is_empty())?;
    let named_a_scheme = host.contains("://");
    let with_scheme = if named_a_scheme { host.to_string() } else { format!("http://{host}") };
    let (scheme, rest) = with_scheme.split_once("://")?;
    let authority = rest.split('/').next().unwrap_or(rest);
    let authority = match authority.strip_prefix("0.0.0.0") {
        Some(port) => format!("localhost{port}"),
        None => authority.to_string(),
    };
    let authority = if named_a_scheme || (authority.rsplit_once(':').is_some_and(|(_, port)| port.parse::<u16>().is_ok()) && !authority.ends_with(']')) {
        authority
    } else {
        format!("{authority}:11434")
    };
    Some(format!("{scheme}://{authority}/v1"))
}

fn local_config(
    backend: &str,
    model_id: String,
    base_url: Option<String>,
    context_length: Option<u32>,
) -> Step1 {
    Step1::Configured(Box::new(ModelConfig {
        backend: backend.to_string(),
        model_id,
        license_class: license_for_provider(backend),
        key_storage: None,
        key_value: None,
        base_url,
        context_length,
        own_label: None,
    }))
}

fn choose_from(p: &mut dyn Prompt, models: &[String], question: &str) -> io::Result<String> {
    p.say("");
    for (n, model) in models.iter().enumerate() {
        p.say(&format!("  {}. {model}", n + 1));
    }
    loop {
        let answer = p.input(question, false)?;
        if let Ok(n) = answer.parse::<usize>()
            && n >= 1
            && n <= models.len()
        {
            return Ok(models[n - 1].clone());
        }
        if !answer.trim().is_empty() {
            return Ok(answer.trim().to_string());
        }
        p.say("Pick a number from the list.");
    }
}

pub fn offer_test_prompt(
    p: &mut dyn Prompt,
    probe: &mut dyn Probe,
    model: &ModelConfig,
) -> io::Result<()> {
    let wanted = match p.confirm("Send a test message?", true) {
        Ok(wanted) => wanted,
        Err(why) if why.kind() == io::ErrorKind::UnexpectedEof => false,
        Err(why) => return Err(why),
    };
    if !wanted {
        return Ok(());
    }
    match probe.test_prompt(model) {
        Ok(reply) => {
            p.say(&format!("Model replied: {reply}"));
            p.say(match model.key_value.as_deref().is_some_and(|key| !key.trim().is_empty()) {
                true => "The model answered from this shell (with this shell's key).",
                false => "The model answered from this shell (no key).",
            });
        }
        Err(err) => {
            p.say(&format!("Test message failed: {err}"));
            p.say("Reconfigure: resolute setup model");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::prompt::Scripted;

    struct NoOllama;
    impl OllamaSource for NoOllama {
        fn installed_models(&self) -> Option<Vec<String>> {
            None
        }
    }

    struct FakeOllama(Vec<&'static str>);
    impl OllamaSource for FakeOllama {
        fn installed_models(&self) -> Option<Vec<String>> {
            Some(self.0.iter().map(|s| s.to_string()).collect())
        }
    }

    struct ListingProbe(Vec<&'static str>);
    impl Probe for ListingProbe {
        fn list_models(&mut self, _p: &Provider, _k: &str, _at: &str) -> Option<Vec<String>> {
            Some(self.0.iter().map(|s| s.to_string()).collect())
        }
        fn vllm_models(&mut self, _u: &str) -> Option<Vec<String>> {
            Some(self.0.iter().map(|s| s.to_string()).collect())
        }
        fn test_prompt(&mut self, _m: &ModelConfig) -> Result<String, String> {
            Ok("Hello".into())
        }
        fn reach_the_backend(&mut self) -> Reach {
            Reach::Answered("answered".into())
        }
    }

    fn configured(step: Step1) -> ModelConfig {
        match step {
            Step1::Configured(c) => *c,
            Step1::Skipped => panic!("expected a configured model"),
        }
    }

    #[test]
    fn a_llama_cpp_server_that_does_not_answer_is_not_called_configured() {
        let mut p = Scripted::new(&["local", "llamacpp", "", "n"]);
        let step = run(&mut p, &mut OfflineProbe, &NoOllama).map_err(|err| err.to_string());
        let said = p.output();
        assert!(matches!(step, Ok(Step1::Skipped)), "a llama.cpp backend nothing answers was configured: {said}");
        assert!(said.contains("llama-server") && said.contains("http://localhost:8080"), "the operator is not told what to start or where: {said}");
        assert!(!said.contains("GGUF"), "the operator is asked for a model file Resolute does not open: {said}");
        assert!(p.exhausted(), "{said}");
    }

    #[test]
    fn a_server_that_answered_with_no_models_is_not_said_to_have_not_answered() {
        for (answers, unseen) in [
            (vec!["local", "llamacpp", "", "y", "qwen3-8b.gguf"], "No llama.cpp server answered"),
            (vec!["api", "openrouter", "secrets", "fixture-key", "some/model"], "Could not fetch"),
        ] {
            let mut p = Scripted::new(&answers);
            let cfg = configured(run(&mut p, &mut ListingProbe(vec![]), &NoOllama).unwrap());
            let said = p.output();
            assert!(!cfg.model_id.is_empty(), "the control failed: {said}");
            assert!(
                !said.contains(unseen),
                "a server that answered with an empty list is reported as one that did not answer: {said}"
            );
            assert!(said.contains("no model"), "{said}");
            assert!(p.exhausted(), "{said}");
        }
    }

    #[test]
    fn guarded_window_an_unmeasured_llama_limit_is_left_unknown() {
        for (probe, answers) in [(ListingProbe(vec!["qwen3-8b.gguf"]), vec!["local", "llamacpp", "", "1"]), (ListingProbe(vec![]), vec!["local", "llamacpp", "", "y", "qwen3-8b.gguf"])] {
            let mut probe = probe;
            let mut p = Scripted::new(&answers);
            let cfg = configured(run(&mut p, &mut probe, &NoOllama).unwrap());
            let said = p.output();
            assert_eq!(cfg.context_length, None, "an unmeasured server window was invented: {said}");
            assert!(said.contains("not known") && said.contains("model.context_length"), "setup did not explain its unknown window: {said}");
            assert!(p.exhausted(), "{said}");
        }
    }

    #[test]
    fn a_llama_cpp_server_that_answers_is_configured_at_its_address() {
        let mut probe = ListingProbe(vec!["qwen3-8b.gguf"]);
        let mut p = Scripted::new(&["local", "llamacpp", "", "1"]);
        let cfg = configured(run(&mut p, &mut probe, &NoOllama).unwrap());
        assert_eq!(cfg.backend, "llamacpp");
        assert_eq!(cfg.model_id, "qwen3-8b.gguf");
        assert_eq!(cfg.base_url.as_deref(), Some("http://localhost:8080"));
        assert!(p.exhausted(), "{}", p.output());
    }

    #[test]
    fn a_key_in_an_environment_variable_that_is_not_set_is_not_written_as_a_reference() {
        let mut p = Scripted::new(&["api", "openrouter", "env", "RESOLUTE_SETUP_TEST_NEVER_SET", "secrets", "tk-test-1", "some-model"]);
        let step = run(&mut p, &mut OfflineProbe, &NoOllama).map_err(|err| err.to_string());
        let said = p.output();
        let cfg = configured(step.unwrap_or_else(|err| panic!("{err}: {said}")));
        assert_eq!(cfg.key_storage, Some(KeyStorage::SecretsFile), "a reference to an unset variable was written, and every config load refuses it: {said}");
        assert_eq!(cfg.key_value.as_deref(), Some("tk-test-1"));
        assert!(said.contains("RESOLUTE_SETUP_TEST_NEVER_SET"), "{said}");
        assert!(p.exhausted(), "{said}");
    }

    #[test]
    fn a_custom_endpoint_is_an_address_and_its_key_is_not_empty() {
        let mut p = Scripted::new(&["api", "custom", "", "!!!", "Example", "llm.example/v1", "https://llm.example/v1", "secrets", "", "tk-test-2", "m-1", ""]);
        let step = run(&mut p, &mut OfflineProbe, &NoOllama).map_err(|err| err.to_string());
        let said = p.output();
        let cfg = configured(step.unwrap_or_else(|err| panic!("{err}: {said}")));
        assert_eq!(cfg.base_url.as_deref(), Some("https://llm.example/v1"), "{said}");
        assert_eq!(cfg.key_value.as_deref(), Some("tk-test-2"), "an empty key was taken: {said}");
        assert!(said.contains("https://llm.example/v1") && !said.contains("API key may be invalid"), "a model list that could not be read blames the key instead of naming where it asked: {said}");
        assert!(p.exhausted(), "{said}");
    }

    #[test]
    fn the_provider_table_matches_what_is_declared() {
        assert_eq!(PROVIDERS.len(), 9);
        for (id, env) in [
            ("openrouter", "OPENROUTER_API_KEY"),
            ("anthropic", "ANTHROPIC_API_KEY"),
            ("openai", "OPENAI_API_KEY"),
            ("xai", "XAI_API_KEY"),
            ("google", "GOOGLE_API_KEY"),
            ("deepseek", "DEEPSEEK_API_KEY"),
            ("zai", "GLM_API_KEY"),
            ("moonshot", "MOONSHOT_API_KEY"),
        ] {
            assert_eq!(provider(id).expect(id).key_env, env, "{id}");
        }
    }

    #[test]
    fn the_api_path_defaults_key_storage_to_an_env_var_reference() {
        let mut p = Scripted::new(&["api", "openrouter", "env", "PATH", "gpt-oss-120b"]);
        let step = run(&mut p, &mut OfflineProbe, &NoOllama).unwrap();
        let cfg = configured(step);

        assert_eq!(cfg.key_storage, Some(KeyStorage::EnvVar));
        assert_eq!(cfg.key_value.as_deref(), Some("${PATH}"));
        assert_eq!(cfg.model_id, "gpt-oss-120b");
        assert!(p.exhausted());
    }

    #[test]
    fn the_api_path_says_the_window_is_not_known_when_it_records_none() {
        let mut p = Scripted::new(&["api", "openrouter", "env", "PATH", "z-ai/glm-5.3"]);
        let cfg = configured(run(&mut p, &mut OfflineProbe, &NoOllama).unwrap());
        let said = p.output();
        assert_eq!(cfg.context_length, None, "the control failed: the API path recorded a window: {said}");
        assert!(said.contains("Context window: not known") && said.contains("model.context_length"), "the API path records no context window and does not say so: {said}");
        assert!(p.exhausted(), "{said}");
    }

    #[test]
    fn an_api_provider_is_always_proprietary() {
        let mut p = Scripted::new(&["api", "anthropic", "env", "PATH", "claude-x"]);
        let cfg = configured(run(&mut p, &mut OfflineProbe, &NoOllama).unwrap());
        assert_eq!(cfg.license_class, "proprietary");
        assert!(
            !p.output().to_lowercase().contains("license"),
            "license class must never be shown to the operator"
        );
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }

    #[test]
    fn a_failed_model_list_falls_back_to_manual_entry() {
        let mut p = Scripted::new(&["api", "openai", "env", "PATH", "gpt-5"]);
        let cfg = configured(run(&mut p, &mut OfflineProbe, &NoOllama).unwrap());
        assert_eq!(cfg.model_id, "gpt-5");
        assert!(p.output().contains("Could not fetch model list"));
        assert!(p.output().contains("Enter model ID manually"));
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }

    #[test]
    fn a_fetched_model_list_can_be_picked_by_number() {
        let mut probe = ListingProbe(vec!["alpha-1", "beta-2"]);
        let mut p = Scripted::new(&["api", "openrouter", "secrets", "tk-test", "2"]);
        let cfg = configured(run(&mut p, &mut probe, &NoOllama).unwrap());
        assert_eq!(cfg.model_id, "beta-2");
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }

    #[test]
    fn a_typed_id_always_beats_the_list() {
        let mut probe = ListingProbe(vec!["alpha-1"]);
        let mut p = Scripted::new(&["api", "openrouter", "secrets", "tk-test", "something-else"]);
        let cfg = configured(run(&mut p, &mut probe, &NoOllama).unwrap());
        assert_eq!(cfg.model_id, "something-else");
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }

    #[test]
    fn a_custom_endpoint_asks_for_the_license_class_and_takes_proprietary_on_enter() {
        let mut default = Scripted::new(&[
            "api",
            "custom",
            "Example",
            "http://endpoint.example/v1",
            "secrets",
            "tk-x",
            "local-model",
            "",
        ]);
        let cfg = configured(run(&mut default, &mut OfflineProbe, &NoOllama).unwrap());
        assert_eq!(
            cfg.license_class, "proprietary",
            "a custom endpoint must default to proprietary when the operator presses enter"
        );
        assert!(
            default.output().to_lowercase().contains("license class"),
            "the wizard must ask a custom endpoint for its license class rather than guessing one"
        );

        let mut chosen = Scripted::new(&[
            "api",
            "custom",
            "Example",
            "http://endpoint.example/v1",
            "secrets",
            "tk-x",
            "local-model",
            "own",
        ]);
        let cfg = configured(run(&mut chosen, &mut OfflineProbe, &NoOllama).unwrap());
        assert_eq!(
            cfg.license_class, "own",
            "a custom endpoint must record the license class the operator chose, not proprietary"
        );
    }

    #[test]
    fn the_custom_endpoint_asks_for_a_base_url() {
        let mut p = Scripted::new(&[
            "api",
            "custom",
            "Example",
            "http://endpoint.example/v1",
            "secrets",
            "tk-x",
            "local-model",
            "",
        ]);
        let cfg = configured(run(&mut p, &mut OfflineProbe, &NoOllama).unwrap());
        assert_eq!(cfg.base_url.as_deref(), Some("http://endpoint.example/v1"));
        assert_eq!(cfg.license_class, "proprietary");
        assert_eq!(
            (cfg.backend.as_str(), cfg.own_label.as_deref()),
            ("example", Some("Example")),
            "a provider configured as your own is not kept under the name it was given"
        );
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }

    #[test]
    fn setup_never_offers_to_store_the_key_in_config_toml() {
        let mut p = Scripted::new(&["api", "openai", "secrets", "tk-secret", "gpt-5"]);
        let cfg = configured(run(&mut p, &mut OfflineProbe, &NoOllama).unwrap());
        let asked = p.output();
        assert!(!asked.to_lowercase().contains("inline"), "setup still offers to write the key into config.toml:\n{asked}");
        assert_eq!(cfg.key_storage, Some(KeyStorage::SecretsFile));
        assert_eq!(cfg.key_value.as_deref(), Some("tk-secret"));
        assert!(p.exhausted(), "the wizard did not ask everything this test scripted");
    }

    #[test]
    fn skipping_at_the_top_configures_nothing() {
        let mut p = Scripted::new(&["skip"]);
        assert_eq!(
            run(&mut p, &mut OfflineProbe, &NoOllama).unwrap(),
            Step1::Skipped
        );
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }

    #[test]
    fn skipping_at_the_provider_menu_configures_nothing() {
        let mut p = Scripted::new(&["api", "skip"]);
        assert_eq!(
            run(&mut p, &mut OfflineProbe, &NoOllama).unwrap(),
            Step1::Skipped
        );
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }

    #[test]
    fn ollama_lists_installed_models_and_is_own_class() {
        let ollama = FakeOllama(vec!["llama3:8b", "qwen:7b"]);
        let mut p = Scripted::new(&["local", "ollama", "1"]);
        let cfg = configured(run(&mut p, &mut OfflineProbe, &ollama).unwrap());
        assert_eq!(cfg.backend, "ollama");
        assert_eq!(cfg.model_id, "llama3:8b");
        assert_eq!(cfg.license_class, "own");
        assert!(p.output().contains("Context window: not known") && p.output().contains("model.context_length"), "the status line will show 0/? for this model and setup did not say why: {}", p.output());
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }

    #[test]
    fn the_key_storage_menu_says_what_the_environment_choice_costs_at_login() {
        let env = STORAGE_MENU.iter().find(|choice| choice.id == "env").expect("the env choice");
        let note = env.note.unwrap_or_default();
        assert!(note.contains("started at login"), "the choice that breaks a login-started daemon is offered without its cost: {note}");
        assert!(!note.contains("Recommended"), "{note}");
    }

    #[test]
    fn a_missing_ollama_says_where_to_get_it() {
        let mut p = Scripted::new(&["local", "ollama"]);
        let step = run(&mut p, &mut OfflineProbe, &NoOllama).unwrap();
        assert_eq!(step, Step1::Skipped);
        assert!(p.output().contains("Ollama did not answer `ollama list`"));
        assert!(p.output().contains("Install it from your package manager"));
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }

    #[test]
    fn the_local_servers_setup_offers_are_the_addresses_the_provider_list_calls() {
        assert_eq!(Some(VLLM_DEFAULT_URL), crate::cli::providers::find("vllm").map(|held| held.base_url), "a bare Enter on the vLLM address writes one the OpenAI-compatible adapter cannot call");
        assert_eq!(ollama_base_url(None), None, "with no OLLAMA_HOST the provider list's own address is used");
        assert_eq!(ollama_base_url(Some("gpu-box:11434")).as_deref(), Some("http://gpu-box:11434/v1"));
        assert_eq!(ollama_base_url(Some("http://192.0.2.10:11434")).as_deref(), Some("http://192.0.2.10:11434/v1"));
        assert_eq!(ollama_base_url(Some("https://ollama.example")).as_deref(), Some("https://ollama.example/v1"), "a scheme named without a port takes that scheme's port, as Ollama itself reads it");
        assert_eq!(ollama_base_url(Some("gpu-box")).as_deref(), Some("http://gpu-box:11434/v1"));
        assert_eq!(ollama_base_url(Some("0.0.0.0:11434")).as_deref(), Some("http://localhost:11434/v1"));
    }

    #[test]
    fn vllm_defaults_the_url_on_a_bare_enter() {
        let mut probe = ListingProbe(vec!["served-model"]);
        let mut p = Scripted::new(&["local", "vllm", "", "1"]);
        let cfg = configured(run(&mut p, &mut probe, &NoOllama).unwrap());
        assert_eq!(cfg.base_url.as_deref(), Some(VLLM_DEFAULT_URL));
        assert_eq!(cfg.model_id, "served-model");
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }

    #[test]
    fn a_local_server_not_running_yet_keeps_its_address_and_the_model_named() {
        for (backend, url) in [("llamacpp", "http://localhost:8080"), ("vllm", "http://localhost:9999")] {
            let mut p = Scripted::new(&["local", backend, url, "y", "qwen-local"]);
            let cfg = configured(run(&mut p, &mut OfflineProbe, &NoOllama).unwrap());
            assert_eq!((cfg.base_url.as_deref(), cfg.model_id.as_str()), (Some(url), "qwen-local"), "{backend}: an address typed before its server runs was dropped:\n{}", p.output());
            assert!(p.exhausted(), "{backend}: the wizard did not ask everything this test scripted");
        }
    }

    #[test]
    fn an_unreachable_vllm_says_so_and_continues() {
        let mut p = Scripted::new(&["local", "vllm", "http://localhost:9999", "n"]);
        let step = run(&mut p, &mut OfflineProbe, &NoOllama).unwrap();
        assert_eq!(step, Step1::Skipped);
        assert!(
            p.output()
                .contains("vLLM at http://localhost:9999 lists no model")
        );
        assert!(p.output().contains("configure later"));
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }

    #[test]
    fn no_freedom_llm_model_is_ever_offered_or_defaulted() {
        let mut p = Scripted::new(&["api", "openrouter", "env", "PATH", "whatever"]);
        run(&mut p, &mut OfflineProbe, &NoOllama).unwrap();
        let shown = p.output().to_lowercase();
        for name in [
            "freedom",
            "pathfinder",
            "minuteman",
        ] {
            assert!(!shown.contains(name), "{name} must not be offered");
        }
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }

    #[test]
    fn the_test_prompt_defaults_to_yes_and_reports_success() {
        let mut probe = ListingProbe(vec![]);
        let cfg = ModelConfig {
            backend: "openrouter".into(),
            model_id: "m".into(),
            license_class: "proprietary".to_string(),
            key_storage: Some(KeyStorage::EnvVar),
            key_value: Some("${K}".into()),
            base_url: None,
            context_length: None,
            own_label: None,
        };
        let mut p = Scripted::new(&[""]);
        offer_test_prompt(&mut p, &mut probe, &cfg).unwrap();
        assert!(p.output().contains("answered from this shell"), "the test message proves this shell's key, not the product: {}", p.output());
        assert!(!p.output().contains("Model is working."));
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }

    #[test]
    fn a_local_model_with_no_key_is_not_said_to_have_answered_with_a_key() {
        let cfg = ModelConfig {
            backend: "vllm".into(),
            model_id: "m".into(),
            license_class: "open_weights".to_string(),
            key_storage: None,
            key_value: None,
            base_url: Some(VLLM_DEFAULT_URL.into()),
            context_length: None,
            own_label: None,
        };
        let mut p = Scripted::new(&[""]);
        offer_test_prompt(&mut p, &mut ListingProbe(vec![]), &cfg).unwrap();
        let said = p.output();
        assert!(said.contains("answered from this shell"), "the control failed: the local model's answer was not reported: {said}");
        assert!(!said.contains("the key this shell holds"), "a local model set up with no key is said to have answered with a key: {said}");
        assert!(said.contains("no key"), "a local model set up with no key is not told it answered with none: {said}");
    }

    #[test]
    fn a_failed_test_prompt_points_at_reconfiguration() {
        let cfg = ModelConfig {
            backend: "openrouter".into(),
            model_id: "m".into(),
            license_class: "proprietary".to_string(),
            key_storage: None,
            key_value: None,
            base_url: None,
            context_length: None,
            own_label: None,
        };
        let mut p = Scripted::new(&["y"]);
        offer_test_prompt(&mut p, &mut OfflineProbe, &cfg).unwrap();
        assert!(p.output().contains("Test message failed"));
        assert!(p.output().contains("resolute setup model"));
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }

    #[test]
    fn declining_the_test_prompt_sends_nothing() {
        struct Exploding;
        impl Probe for Exploding {
            fn list_models(&mut self, _p: &Provider, _k: &str, _at: &str) -> Option<Vec<String>> {
                None
            }
            fn vllm_models(&mut self, _u: &str) -> Option<Vec<String>> {
                None
            }
            fn test_prompt(&mut self, _m: &ModelConfig) -> Result<String, String> {
                panic!("no test message should be sent when the operator declines");
            }
            fn reach_the_backend(&mut self) -> Reach {
                Reach::Answered("answered".into())
            }
        }
        let cfg = ModelConfig {
            backend: "openrouter".into(),
            model_id: "m".into(),
            license_class: "proprietary".to_string(),
            key_storage: None,
            key_value: None,
            base_url: None,
            context_length: None,
            own_label: None,
        };
        let mut p = Scripted::new(&["n"]);
        offer_test_prompt(&mut p, &mut Exploding, &cfg).unwrap();
        assert!(
            p.exhausted(),
            "the wizard did not ask everything this test scripted"
        );
    }
}

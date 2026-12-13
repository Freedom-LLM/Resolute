use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::refusal::Refusal;
use crate::storage::Layout;

pub const REACH_TIMEOUT: Duration = Duration::from_secs(15);
pub const BACKEND_KEY: &str = "model.backend";
pub const BASE_URL_KEY: &str = "model.base_url";
pub const API_KEY_KEY: &str = "model.api_key";

pub fn offered(config: Option<&crate::config::Config>) -> Value {
    let chosen = config
        .and_then(|held| held.get(BACKEND_KEY))
        .and_then(|entry| entry.node.as_str().map(str::to_string))
        .unwrap_or_default();
    let redactor = crate::sandbox::redaction::from_config(config);
    let shown_address = |provider: &crate::cli::providers::Listed| {
        let key = format!("providers.{}.base_url", provider.key);
        match config.filter(|_| provider.own).and_then(|held| held.get(&key)) {
            Some(entry) => crate::config::displayed_value(&key, "base_url", entry, &redactor),
            None => json!(redactor.redact(&provider.base_url).0),
        }
    };
    json!({
        "chosen": chosen,
        "providers": crate::cli::providers::every_provider(config)
            .iter()
            .map(|provider| json!({
                "key": provider.key,
                "label": provider.label,
                "base_url": shown_address(provider),
                "needs_key": provider.needs_key,
                "local": provider.runs_here(),
                "own": provider.own,
            }))
            .collect::<Vec<_>>(),
    })
}

fn endpoint(provider: &str, given: &str, config: Option<&crate::config::Config>) -> Result<String, Refusal> {
    let given = given.trim();
    if !given.is_empty() {
        return match crate::cli::providers::an_endpoint_this_build_can_call(given) {
            Ok(()) => Ok(given.to_string()),
            Err(why) => Err(Refusal::of_the_caller(format!(
                "{why}. Nothing was saved, so the model this installation reaches is \
                 the one it reached before."
            ))),
        };
    }
    match crate::cli::providers::find_listed(config, provider) {
        Some(known) if !known.base_url.is_empty() => Ok(known.base_url),
        Some(_) => Err(Refusal::of_the_caller(format!(
            "`{provider}` has no endpoint of its own. Give the address of the one to \
             reach."
        ))),
        None => Err(Refusal::of_the_caller(format!(
            "`{provider}` is not a provider this build knows. The ones it knows are {}; \
             give an endpoint to configure your own.",
            crate::cli::providers::every_provider(config)
                .iter()
                .map(|held| held.key.clone())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

pub fn an_address_you_configured(config: Option<&crate::config::Config>, base_url: &str) -> bool {
    let asked = base_url.trim().trim_end_matches('/');
    if asked.is_empty() {
        return true;
    }
    let under_providers = config
        .and_then(|held| held.get("providers"))
        .and_then(|entry| entry.node.as_table())
        .into_iter()
        .flat_map(|tables| tables.iter())
        .filter_map(|(_, entry)| entry.node.as_table()?.get("base_url")?.node.as_str().map(str::to_string));
    let under_model = config
        .and_then(|held| held.get(BASE_URL_KEY))
        .and_then(|entry| entry.node.as_str())
        .map(str::to_string);
    crate::cli::providers::every_provider(config)
        .into_iter()
        .map(|listed| listed.base_url)
        .chain(under_providers)
        .chain(under_model)
        .any(|known| {
            let known = known.trim().trim_end_matches('/');
            !known.is_empty() && known == asked
        })
}

pub fn reach_a_provider(config: Option<&crate::config::Config>, provider: &str, base_url: &str, api_key: &str) -> Result<Value, Refusal> {
    super::settings_input::operator_value_refusal(BASE_URL_KEY, base_url, false)?;
    super::settings_input::operator_value_refusal(API_KEY_KEY, api_key, true)?;
    let url = endpoint(provider, base_url, config)?;
    let key = (!api_key.trim().is_empty()).then(|| api_key.trim());
    let adapter = crate::cli::providers::find_listed(config, provider)
        .map(|listed| listed.adapter).unwrap_or(crate::gateway::AdapterId::OpenAiCompat);
    match crate::gateway::catalog::fetch_for(adapter, &url, key, REACH_TIMEOUT) {
        Ok(entries) => Ok(json!({
            "reachable": true,
            "endpoint": shown_endpoint(config, &url),
            "models": entries.len(),
        })),
        Err(crate::gateway::catalog::FetchError::Refused { url, status: status @ (401 | 403) }) if key.is_none() => Err(Refusal::of_the_caller(format!(
            "{url} refused a check sent with no key (HTTP {status}). No key was sent with this check: type the key here to check it. Sessions use the saved `providers.{provider}.api_key`."
        ))),
        Err(failed) => Err(who_can_fix(provider, &failed)),
    }
}

fn shown_endpoint(config: Option<&crate::config::Config>, url: &str) -> String {
    crate::sandbox::redaction::from_config(config).redact(&crate::cli::providers::without_userinfo(url)).0
}

pub fn catalog_to_add_from(config: Option<&crate::config::Config>, provider: &str) -> Result<Value, Refusal> {
    let Some(listed) = crate::cli::providers::find_listed(config, provider) else {
        return Err(Refusal::of_the_caller(format!(
            "`{provider}` is not a provider this build knows, so it has no list of models to offer. Add it on \
             Settings > Providers, under configure your own, and its list can be read."
        )));
    };
    let reached = crate::cli::providers::how_a_model_is_reached(config, &listed.key);
    let Some(url) = reached.base_url.filter(|url| !url.trim().is_empty()) else {
        return Err(Refusal::of_the_caller(format!(
            "{} has no address yet, so its list of models cannot be read. Give it one on Settings > Providers \
             and press Save connection.",
            listed.label
        )));
    };
    match crate::gateway::catalog::fetch_for(listed.adapter, &url, reached.api_key.as_deref(), REACH_TIMEOUT) {
        Ok(entries) => Ok(json!({
            "provider": listed.key,
            "endpoint": shown_endpoint(config, &url),
            "models": entries
                .iter()
                .map(|entry| json!({"id": entry.id, "name": entry.name, "window": entry.context_length}))
                .collect::<Vec<_>>(),
        })),
        Err(failed) => Err(who_can_fix(&listed.key, &failed)),
    }
}

fn who_can_fix(provider: &str, failed: &crate::gateway::catalog::FetchError) -> Refusal {
    use crate::gateway::catalog::FetchError;
    match failed {
        FetchError::NotAsked { why } => {
            Refusal::of_the_daemon(format!("The model list could not be asked for: {why}."))
        }
        FetchError::NotSent { why } => Refusal::of_the_caller(format!("The model list was not asked for: {why}")),
        FetchError::Unreachable { url, why } => Refusal::of_the_counterparty(
            format!("`{provider}`"),
            format!("{url} did not answer with its model list: {why}."),
        ),
        FetchError::Refused { url, status: status @ (401 | 403) } => Refusal::of_the_caller(format!(
            "{url} refused the key it was given (HTTP {status}). Check the API key for `{provider}`."
        )),
        FetchError::Refused { url, status: 404 } => Refusal::of_the_caller(format!(
            "{url} has no model list there (HTTP 404). Check that the endpoint is the API \
             address `{provider}` publishes."
        )),
        FetchError::Refused { url, status } => Refusal::of_the_counterparty(
            format!("`{provider}`"),
            format!("{url} answered HTTP {status} and did not list its models."),
        ),
        FetchError::Unreadable { url, why } => Refusal::undetermined(format!("{url} answered, but this build could not read its model list ({why}). The operator can verify that the configured endpoint is the API address `{provider}` publishes. If the endpoint is correct, the provider and Resolute adapter maintainers must resolve the response-format mismatch; changing the request is not a confirmed repair.")),
    }
}

pub const CONTEXT_LENGTH_KEY: &str = "model.context_length";

pub const LICENSE_CLASS_KEY: &str = "model.license_class";

pub const SECRETS_FILE_KEY: &str = "secrets_file";

pub fn credential_destination(layout: &Layout, config: Option<&crate::config::Config>) -> std::path::PathBuf {
    match config
        .and_then(|held| held.get(SECRETS_FILE_KEY))
        .and_then(|entry| entry.node.as_str())
        .map(str::trim)
        .filter(|declared| !declared.is_empty())
    {
        Some(declared) => crate::config::load::secrets_path(layout.root(), Some(declared)),
        None => layout.secrets(),
    }
}

pub fn keep_the_choice(
    layout: &Layout,
    config: Option<&crate::config::Config>,
    provider: &str,
    base_url: &str,
    api_key: &str,
) -> Result<Value, Refusal> {
    keep_provider_choice(layout, config, provider, base_url, api_key, false)
}

pub fn keep_provider_choice(layout: &Layout, config: Option<&crate::config::Config>, provider: &str, base_url: &str, api_key: &str, create: bool) -> Result<Value, Refusal> {
    super::settings_input::operator_value_refusal(BASE_URL_KEY, base_url, false)?;
    super::settings_input::operator_value_refusal(API_KEY_KEY, api_key, true)?;
    let _provider_guard = crate::cli::providers::own_provider_lock(layout).map_err(Refusal::of_the_caller)?;
    let url = endpoint(provider, base_url, config)?;
    if let Some(listed) = (!create).then(|| crate::cli::providers::find_listed(config, provider)).flatten()
        && api_key.trim().is_empty()
    {
        let read = |key: &str| config.and_then(|held| held.get(key)).and_then(|entry| entry.node.as_str()).map(str::to_string).filter(|value| !value.trim().is_empty());
        let kept_for = read(&format!("providers.{}.base_url", listed.key))
            .or_else(|| crate::cli::providers::find(&listed.key).map(|native| native.base_url.to_string()))
            .unwrap_or_default();
        let same = |one: &str, other: &str| one.trim().trim_end_matches('/') == other.trim().trim_end_matches('/');
        if read(&format!("providers.{}.api_key", listed.key)).is_some() && !same(&url, &kept_for) {
            return Err(Refusal::of_the_caller(format!(
                "The key kept for `{}` was given for {}, so it is not sent to {}. Give the key that address takes. Nothing was saved.",
                listed.key,
                crate::cli::providers::without_userinfo(&kept_for),
                crate::cli::providers::without_userinfo(&url)
            )));
        }
        let model_kept_for = read(BASE_URL_KEY)
            .or_else(|| crate::cli::providers::find(&listed.key).map(|native| native.base_url.to_string()))
            .unwrap_or_default();
        if read(BACKEND_KEY).as_deref() == Some(listed.key.as_str()) && read(API_KEY_KEY).is_some() && !same(&url, &model_kept_for) {
            return Err(Refusal::of_the_caller(format!(
                "The key kept for `{}` under `{API_KEY_KEY}` was given for {}, so it is not sent to {}. Give the key that address takes. Nothing was saved.",
                listed.key,
                crate::cli::providers::without_userinfo(&model_kept_for),
                crate::cli::providers::without_userinfo(&url)
            )));
        }
    }
    let yours = match (!create).then(|| crate::cli::providers::find_listed(config, provider)).flatten() {
        Some(listed) => (listed.key, None),
        None => {
            let key = crate::cli::providers::new_provider_in(layout, provider)
                .map_err(|why| Refusal::of_the_caller(format!("{why}. Nothing was saved.")))?;
            (key, Some(provider.trim().to_string()))
        }
    };
    let (provider, label) = (yours.0.as_str(), yours.1);

    let mut saved = Vec::new();
    let result = (|| -> Result<Value, Refusal> {
        let held = config;
        let config = layout.config();
        let written = |key: &str, err: &crate::config::edit::EditError| {
            let message = format!("{key} could not be saved in {}: {err}", config.display());
            if err.caller_can_fix() { Refusal::of_the_caller(message) }
            else { super::operators_file::or_the_daemons(&[&config], Refusal::of_the_daemon(message)) }
        };
        if let Some(label) = &label {
            for (field, value) in [("label", label.as_str()), ("adapter", crate::gateway::AdapterId::OpenAiCompat.as_str())] {
                let named = format!("providers.{provider}.{field}");
                crate::config::edit::set(&config, &named, crate::config::edit::Setting::Str(value.to_string()))
                    .map_err(|err| written(&named, &err))?;
                saved.push(named);
            }
        }

        let provider_base = format!("providers.{provider}.base_url");
        crate::config::edit::set(&config, &provider_base, crate::config::edit::Setting::Str(url.clone()))
            .map_err(|err| written(&provider_base, &err))?;
        saved.push(provider_base.clone());
        let secrets = credential_destination(layout, held);
        let provider_key = format!("providers.{provider}.api_key");
        if !api_key.is_empty() {
            crate::config::edit::set_secret(&config, &secrets, &provider_key, &provider_key, api_key)
                .map_err(|err| super::operators_file::or_the_daemons(&[&config, &secrets], Refusal::of_the_daemon(format!("{provider_key} could not be stored securely: {err}"))))?;
            saved.push(provider_key.clone());
        }
        crate::config::edit::detach_incomplete_model(&config).map_err(|err| written("model", &err))?;
        let serves_the_default = held.and_then(|c| c.get(BACKEND_KEY)).and_then(|e| e.node.as_str()) == Some(provider)
            && held.and_then(|c| c.get("model.id")).and_then(|e| e.node.as_str()).is_some_and(|id| !id.trim().is_empty());
        if serves_the_default {
            crate::config::edit::set(&config, BASE_URL_KEY, crate::config::edit::Setting::Str(url.clone())).map_err(|err| written(BASE_URL_KEY, &err))?;
            saved.push(BASE_URL_KEY.to_string());
            if !api_key.is_empty() {
                crate::config::edit::set_secret(&config, &secrets, API_KEY_KEY, API_KEY_KEY, api_key).map_err(|err| super::operators_file::or_the_daemons(&[&config, &secrets], Refusal::of_the_daemon(format!("{} cannot be written: {err}", secrets.display()))))?;
                saved.push(API_KEY_KEY.to_string());
            }
        }
        let remembered = held.and_then(|config| config.get(&provider_key)).and_then(|entry| entry.node.as_str()).unwrap_or_default();
        let key = if api_key.is_empty() { remembered } else { api_key };
        Ok(json!({
            "chosen": provider,
            "endpoint": url,
            "key_stored": !key.is_empty(),
            "secrets_file": secrets.display().to_string(),
        }))
    })();
    result.map_err(|why| why.after_writes(&saved))
}

pub fn installed(layout: &Layout, config: Option<&crate::config::Config>) -> Value {
    let chosen = ["starting_model", "model.id"]
        .iter()
        .find_map(|key| {
            config
                .and_then(|held| held.get(key))
                .and_then(|entry| entry.node.as_str().map(str::to_string))
                .filter(|id| !id.is_empty())
        })
        .unwrap_or_default();
    let (overrides, _) = crate::gateway::registry::Overrides::load(layout);
    let (mut found, mut problems) = crate::gateway::store::scan(&layout.models());
    for entry in &mut found {
        if let Some(class) = crate::gateway::registry::stated_license_class(&entry.manifest.id, &overrides)
            && let Some(warning) = crate::gateway::manifest::reconcile_license_class(&mut entry.manifest, Some(class.as_str()))
        {
            problems.push(warning.to_string());
        }
    }
    let mut models: Vec<Value> = found
        .iter()
        .map(|entry| {
            json!({
                "id": entry.manifest.id,
                "name": entry.manifest.name,
                "backend": entry.manifest.backend,
                "window": entry.manifest.window,
                "license_class": entry.manifest.license_class,
                "from_configuration": false,
            })
        })
        .collect();

    if !chosen.is_empty() && !found.iter().any(|entry| entry.manifest.id == chosen) {
        let named = |key: &str| {
            config
                .and_then(|held| held.get(key))
                .and_then(|entry| entry.node.as_str().map(str::to_string))
                .unwrap_or_default()
        };
        models.push(json!({
            "id": chosen,
            "name": chosen,
            "backend": named(BACKEND_KEY),
            "window": config
                .and_then(|held| held.get(CONTEXT_LENGTH_KEY))
                .and_then(|entry| entry.node.as_integer())
                .unwrap_or(0),
            "license_class": named(LICENSE_CLASS_KEY),
            "from_configuration": true,
        }));
    }

    json!({
        "chosen": chosen,
        "models": models,
        "problems": problems,
    })
}


pub const A_PAGES_PROVIDER: &str = "openrouter";

pub const A_MODEL_ADD_READS: &[&str] = &["type", "id", "provider", "name", "window"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelToAdd {
    pub id: String,
    pub provider: String,
    pub name: Option<String>,
    pub window: Option<u64>,
}

fn a_word_a_page_may_send(field: &str, given: &str) -> Result<(), Refusal> {
    if given.starts_with('-') || given.chars().any(|c| c.is_whitespace() || c.is_control()) {
        let article = if field.starts_with(['a', 'e', 'i', 'o', 'u']) { "an" } else { "a" };
        return Err(Refusal::of_the_caller(format!(
            "`{field}` is `{given}`, and {article} {field} has no spaces or control characters and does not start with `-`. Nothing was added."
        )));
    }
    Ok(())
}

pub(crate) fn add_from_a_page_checked(layout: &Layout, config: Option<&crate::config::Config>, asked: &ModelToAdd, admit: &mut dyn FnMut() -> Result<(), String>) -> Result<Value, Refusal> {
    let (id, provider, name, window) = (asked.id.as_str(), asked.provider.as_str(), asked.name.as_deref(), asked.window);
    a_word_a_page_may_send("id", id)?;
    a_word_a_page_may_send("provider", provider)?;
    if name.is_some_and(|name| name.starts_with('-') || name.chars().any(char::is_control)) {
        return Err(Refusal::of_the_caller("`name` has a control character or starts with `-`. Nothing was added."));
    }
    let window = window.map(|tokens| tokens.to_string());
    let mut args = vec!["add", "--backend", provider, "--id", id];
    if let Some(name) = name.filter(|name| !name.trim().is_empty()) {
        args.extend(["--name", name]);
    }
    if let Some(window) = window.as_deref() {
        args.extend(["--window", window]);
    }
    let said = crate::cli::models::add_checked_from_a_page(layout, config, &args[1..], admit).map_err(Refusal::of_the_caller)?;
    Ok(json!({
        "id": id,
        "said": said,
        "models": installed(layout, config),
    }))
}

fn serving(registry: &super::registry::Registry, session_id: &str) -> Result<String, Refusal> {
    registry
        .status(session_id)
        .map(|row| row["model"].as_str().unwrap_or_default().to_string())
        .map_err(Refusal::of_the_caller)
}

pub fn switch_model_from(registry: &super::registry::Registry, layout: &Layout, session_id: &str, model: &str, controlling: Option<u64>) -> Result<Value, Refusal> {
    if model.is_empty() || model.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(Refusal::of_the_caller(format!(
            "`{}` is not a model id: an id has no spaces, line breaks or control characters. Nothing was switched.",
            model.escape_debug()
        )));
    }
    let Some(client_id) = controlling else {
        return Err(Refusal::of_the_caller(super::conn::NOT_ATTACHED));
    };
    registry.require_control(session_id, client_id).map_err(Refusal::of_the_caller)?;
    let previous = serving(registry, session_id)?;
    let offered = registry.models_it_can_serve(session_id).map_err(Refusal::of_the_caller)?;
    if !offered.iter().any(|id| id == model) {
        let listed = if offered.is_empty() { "none".to_string() } else { offered.join(", ") };
        let on_disk = crate::gateway::store::scan(&layout.models()).0.iter().any(|entry| entry.manifest.id == model);
        return Err(Refusal::of_the_caller(match on_disk {
            true => format!(
                "`{model}` was added after session {session_id} started, and a session reads the models it can serve when it starts. \
                 A session started or resumed from now on can serve it; this one serves {listed}."
            ),
            false => format!(
                "`{model}` is not a model session {session_id} can serve. It serves {listed}. Add a model with `resolute models add` \
                 or from the dashboard at Admin."
            ),
        }));
    }
    if previous == model {
        return Ok(json!({"session_id": session_id, "model": model, "previous": previous, "changed": false}));
    }
    let command = format!("/model {model}");
    super::modeswitch::held_by_its_own_question(registry, session_id, &command)?;
    registry
        .input(session_id, client_id, &command)
        .map_err(Refusal::of_the_caller)?;
    let deadline = Instant::now() + super::modeswitch::SETTLE;
    while Instant::now() < deadline {
        if serving(registry, session_id)? == model {
            return Ok(json!({"session_id": session_id, "model": model, "previous": previous, "changed": true}));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    match super::modeswitch::in_a_turn(registry, session_id) {
        true => Err(Refusal::of_the_caller(format!(
            "Session {session_id} is in a turn and reads what it is sent between turns, so `{command}` is queued and lands when \
             this turn ends. It serves {previous} until then."
        ))),
        false => Err(Refusal::of_the_daemon(format!(
            "Session {session_id} did not change model within {}s. It still serves {previous}; the session says why in its own window.",
            super::modeswitch::SETTLE.as_secs()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(tag: &str) -> std::path::PathBuf {
        let dir = crate::storage::scratch::root().join(format!("own-provider-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn a_host_that_records_one_key() -> (String, std::thread::JoinHandle<Option<String>>) {
        use std::io::{BufRead, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/api/v1", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let heard = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(_) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(5)),
                    Err(_) => return None,
                }
            };
            let _ = socket.set_nonblocking(false);
            let mut reader = std::io::BufReader::new(socket.try_clone().unwrap());
            let mut key = String::from("no key");
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" { break; }
                if header.to_ascii_lowercase().starts_with("authorization:") {
                    key = header.trim_end().rsplit(' ').next().unwrap_or_default().to_string();
                }
            }
            let body = r#"{"data":[]}"#;
            let _ = write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            Some(key)
        });
        (address, heard)
    }

    fn a_catalog_host_that_records_the_key() -> (String, std::thread::JoinHandle<Option<String>>) {
        use std::io::{BufRead, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/api/v1", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let heard = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(_) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(5)),
                    Err(_) => return None,
                }
            };
            let _ = socket.set_nonblocking(false);
            let mut reader = std::io::BufReader::new(socket.try_clone().unwrap());
            let mut key = String::from("no key");
            let mut asked = String::new();
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" { break; }
                if asked.is_empty() { asked = header.clone(); }
                if header.to_ascii_lowercase().starts_with("authorization:") {
                    key = header.trim_end().rsplit(' ').next().unwrap_or_default().to_string();
                }
            }
            let body = r#"{"data":[{"id":"deepseek/deepseek-chat-v3","name":"DeepSeek: V3","context_length":163840},{"id":"meta-llama/llama-3.3-70b-instruct:free","name":"Llama 3.3 70B (free)","context_length":131072}]}"#;
            let _ = write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            Some(format!("{} {key}", asked.split_whitespace().nth(1).unwrap_or_default()))
        });
        (address, heard)
    }

    #[test]
    fn saving_a_provider_repairs_an_incomplete_default_connection() {
        let dir = home("provider-incomplete");
        let layout = Layout::at(dir.clone());
        std::fs::write(layout.config(), "[model]\nbackend = \"ollama\"\nbase_url = \"http://localhost:11434/v1\"\n").unwrap();
        let loaded = crate::config::load_for_the_daemon(&dir).unwrap();
        keep_the_choice(&layout, Some(&loaded), "ollama", "http://localhost:11434/v1", "").unwrap();
        let after = crate::config::load_for_the_daemon(&dir).unwrap();
        assert!(after.get(BACKEND_KEY).is_none());
        assert!(after.get(BASE_URL_KEY).is_none());
        assert!(after.get("providers.ollama.base_url").is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saving_a_provider_keeps_a_system_layer_model_and_updates_its_connection() {
        let dir = home("provider-layered");
        let paths = crate::config::load::Paths { system_dir: dir.join("system"), user_dir: dir.join("user"), project_dir: dir.join("project") };
        std::fs::create_dir_all(&paths.system_dir).unwrap();
        std::fs::create_dir_all(&paths.user_dir).unwrap();
        let system = paths.system_dir.join("config.toml");
        std::fs::write(&system, "[model]\nbackend = \"ollama\"\nid = \"served\"\nbase_url = \"http://localhost:9/v1\"\n").unwrap();
        let system_before = std::fs::read_to_string(&system).unwrap();
        let layout = Layout::at(&paths.user_dir);
        std::fs::write(layout.config(), "[model]\nbackend = \"ollama\"\nbase_url = \"http://localhost:8/v1\"\n").unwrap();
        let loaded = crate::config::load(&paths).unwrap();
        crate::config::edit::with_model_system(&system, || {
            keep_the_choice(&layout, Some(&loaded), "ollama", "http://localhost:7/v1", "replacement-key").unwrap();
            let saved = crate::config::load(&paths).unwrap();
            assert_eq!(saved.get(API_KEY_KEY).unwrap().node.as_str(), Some("replacement-key"));
            let user: toml_edit::DocumentMut = std::fs::read_to_string(layout.config()).unwrap().parse().unwrap();
            assert_eq!(user["model"]["backend"].as_str(), Some("ollama"));
            crate::config::edit::set(&layout.config(), "model.api_key", crate::config::edit::Setting::Str("key-reference".into())).unwrap();
            crate::config::edit::unset(&layout.config(), "model.backend").unwrap();
        });
        let after = crate::config::load(&paths).unwrap();
        assert_eq!(after.get("model.id").unwrap().node.as_str(), Some("served"));
        assert_eq!(after.get(BASE_URL_KEY).unwrap().node.as_str(), Some("http://localhost:7/v1"));
        let user = std::fs::read_to_string(layout.config()).unwrap();
        assert!(!user.contains("id ="));
        assert!(user.contains("base_url"));
        assert_eq!(std::fs::read_to_string(system).unwrap(), system_before);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saving_a_provider_preserves_the_default_and_updates_its_own_connection() {
        for default in ["", "[model]\nbackend = \"openai\"\nid = \"kept/model\"\nbase_url = \"https://example.test/v1\"\n", "[model]\nbackend = \"ollama\"\nid = \"kept\"\nbase_url = \"http://127.0.0.1:9/v1\"\n"] {
            let dir = home("provider-served");
            let layout = Layout::at(dir.clone());
            std::fs::write(layout.config(), default).unwrap();
            let loaded = crate::config::load_for_the_daemon(&dir).unwrap();
            let address = "http://127.0.0.1:8/v1";
            keep_the_choice(&layout, Some(&loaded), "ollama", address, "replacement-key").unwrap();
            let after = crate::config::load_for_the_daemon(&dir).unwrap();
            let serves_default = loaded.get(BACKEND_KEY).and_then(|v| v.node.as_str()) == Some("ollama");
            for key in [BACKEND_KEY, "model.id"] {
                assert_eq!(after.get(key).and_then(|v| v.node.as_str()), loaded.get(key).and_then(|v| v.node.as_str()), "{key}");
            }
            assert_eq!(after.get(BASE_URL_KEY).and_then(|v| v.node.as_str()), if serves_default { Some(address) } else { loaded.get(BASE_URL_KEY).and_then(|v| v.node.as_str()) });
            assert_eq!(after.get(API_KEY_KEY).and_then(|v| v.node.as_str()), serves_default.then_some("replacement-key"));
            assert!(after.get("providers.ollama.base_url").is_some());
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn the_catalog_a_page_adds_from_is_read_where_the_add_reaches_and_with_its_key() {
        let dir = home("catalog");
        let (address, heard) = a_catalog_host_that_records_the_key();
        std::fs::write(dir.join("config.toml"), format!("[providers.openrouter]\nbase_url = \"{address}\"\napi_key = \"k-kept-for-the-catalog\"\n")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join("config.toml"), std::fs::Permissions::from_mode(0o600)).unwrap();
        let loaded = crate::config::load_for_the_daemon(&dir).unwrap_or_else(|err| panic!("{err}"));
        let offered = catalog_to_add_from(Some(&loaded), "openrouter");
        let heard = heard.join().unwrap();
        let unknown = catalog_to_add_from(Some(&loaded), "nobody-configured-this");
        let _ = std::fs::remove_dir_all(&dir);
        let offered = offered.unwrap_or_else(|refusal| panic!("the catalog was not read: {}", refusal.message()));
        let ids: Vec<&str> = offered["models"].as_array().into_iter().flatten().filter_map(|row| row["id"].as_str()).collect();
        assert_eq!(ids, ["deepseek/deepseek-chat-v3", "meta-llama/llama-3.3-70b-instruct:free"], "the page is not offered the ids the provider lists: {offered}");
        assert_eq!(offered["models"][0]["name"], "DeepSeek: V3", "{offered}");
        assert_eq!(offered["models"][0]["window"], 163840, "{offered}");
        assert_eq!(heard.as_deref(), Some("/api/v1/models k-kept-for-the-catalog"), "the catalog was not read at the address the add reaches with the key it sends");
        assert!(
            unknown.as_ref().is_err_and(|refusal| refusal.message().contains("Settings > Providers")),
            "the control failed: a provider nobody configured was not refused saying where to add it: {:?}",
            unknown.map_err(|refusal| refusal.message().to_string())
        );
    }

    #[test]
    fn a_credential_in_a_providers_address_is_not_shown_where_the_page_reads_the_endpoint() {
        let dir = home("catalog-redacted");
        let (address, heard) = a_catalog_host_that_records_the_key();
        let carried = format!("{address}/token=supersecretvalue1234");
        std::fs::write(dir.join("config.toml"), format!("[providers.openrouter]\nbase_url = \"{carried}\"\napi_key = \"k-kept-for-the-catalog\"\n")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join("config.toml"), std::fs::Permissions::from_mode(0o600)).unwrap();
        let loaded = crate::config::load_for_the_daemon(&dir).unwrap_or_else(|err| panic!("{err}"));
        let offered = catalog_to_add_from(Some(&loaded), "openrouter");
        let heard = heard.join().unwrap();
        let (reach_at, reach_heard) = a_catalog_host_that_records_the_key();
        let reached = reach_a_provider(Some(&loaded), "openrouter", &format!("{reach_at}/token=supersecretvalue1234"), "");
        let reach_heard = reach_heard.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let offered = offered.unwrap_or_else(|refusal| panic!("the catalog was not read: {}", refusal.message()));
        let reached = reached.unwrap_or_else(|refusal| panic!("the provider was not reached: {}", refusal.message()));
        assert!(heard.as_deref().is_some_and(|asked| asked.contains("supersecretvalue1234")) && reach_heard.as_deref().is_some_and(|asked| asked.contains("supersecretvalue1234")), "the control failed: the address with its credential was not the one reached");
        for (what, shown) in [("the catalog", &offered["endpoint"]), ("the reach reply", &reached["endpoint"])] {
            let shown = shown.as_str().unwrap_or_default();
            assert!(shown.contains("127.0.0.1"), "the control failed: {what} shows no endpoint: {shown}");
            assert!(!shown.contains("supersecretvalue1234"), "{what} shows the credential in the provider's address: {shown}");
        }
    }

    #[test]
    fn a_credential_in_a_providers_address_is_not_shown_when_its_model_list_cannot_be_read() {
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let unreachable = format!("http://{}/api/v1/token=supersecretvalue1234", closed.local_addr().unwrap());
        drop(closed);
        let refusing = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let refusing_at = format!("http://{}/api/v1/token=supersecretvalue1234", refusing.local_addr().unwrap());
        let answered = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let Ok((mut socket, _)) = refusing.accept() else { return };
            let mut asked = [0u8; 4096];
            let _ = socket.read(&mut asked);
            let _ = socket.write_all(b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
        });
        let mut said = Vec::new();
        for address in [&unreachable, &refusing_at] {
            match reach_a_provider(None, "openrouter", address, "") {
                Ok(reply) => panic!("the control failed: {address} was reached: {reply}"),
                Err(refusal) => said.push(refusal.message().to_string()),
            }
        }
        let _ = answered.join();
        for message in &said {
            assert!(message.contains("127.0.0.1"), "the control failed: the refusal names no endpoint: {message}");
            assert!(!message.contains("supersecretvalue1234"), "a refusal shows the credential in the provider's address: {message}");
        }
        assert!(said[1].contains("401"), "the control failed: the second address did not refuse the key: {}", said[1]);
    }

    #[test]
    fn a_model_added_from_a_page_is_not_sent_to_the_command_line_to_start_sessions_on_it() {
        let asked = ModelToAdd { id: "vendor/added-here".to_string(), provider: "zai".to_string(), name: None, window: Some(8000) };
        let page = home("page-add");
        let said = add_from_a_page_checked(&Layout::at(page.clone()), None, &asked, &mut || Ok(()));
        let command_line = home("command-line-add");
        let printed = crate::cli::models::add_checked(&Layout::at(command_line.clone()), None, &["--backend", "zai", "--id", "vendor/added-here", "--window", "8000"], &mut || Ok(()));
        let _ = std::fs::remove_dir_all(&page);
        let _ = std::fs::remove_dir_all(&command_line);
        let said = said.unwrap_or_else(|refusal| panic!("the page add was refused: {}", refusal.message()));
        let said = said["said"].as_str().unwrap_or_default().to_string();
        let printed = printed.unwrap_or_else(|why| panic!("the command-line add was refused: {why}"));
        assert!(said.contains("Added `vendor/added-here`"), "the control failed: the page was not told the model was added: {said}");
        assert!(printed.contains("`resolute models default vendor/added-here`"), "the control failed: the command line is not told how to start sessions on it: {printed}");
        assert!(!said.contains("resolute models default"), "the page, whose own model menu starts sessions on a model, is told to run a command instead: {said}");
    }

    #[test]
    fn a_refused_word_from_a_page_is_named_with_its_own_article() {
        let id = a_word_a_page_may_send("id", "-x").expect_err("an id starting with a dash was taken");
        let provider = a_word_a_page_may_send("provider", "open router").expect_err("a provider with a space was taken");
        assert!(a_word_a_page_may_send("id", "z-ai/glm-5.3").is_ok(), "the control failed: a plain id was refused");
        assert!(id.message().contains("and an id has no spaces"), "{}", id.message());
        assert!(provider.message().contains("and a provider has no spaces"), "{}", provider.message());
    }

    #[test]
    fn saving_a_new_address_for_a_provider_does_not_hand_it_the_key_kept_for_the_old_one() {
        let dir = home("moved-address");
        let layout = Layout::at(dir.clone());
        std::fs::write(layout.config(), "[model]\nbackend = \"openrouter\"\nid = \"openai/gpt-chosen\"\n\n[providers.openrouter]\napi_key = \"k-kept-for-openrouter-itself\"\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(layout.config(), std::fs::Permissions::from_mode(0o600)).unwrap();
        let held = crate::config::load_for_the_daemon(&dir).unwrap();
        let (elsewhere, heard) = a_host_that_records_one_key();
        let saved = keep_the_choice(&layout, Some(&held), "openrouter", &elsewhere, "");
        let loaded = crate::config::load_for_the_daemon(&dir).unwrap();
        let reached = crate::cli::agent::connect_to("openai/gpt-chosen", Some(&loaded), &[]).map(|adapter| {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(adapter.list_models()).map(|_| ())
        });
        let heard = heard.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_ne!(
            heard.as_deref(),
            Some("k-kept-for-openrouter-itself"),
            "saving a new address for the provider sent it the key kept for the old one (save: {:?}, reach: {reached:?})",
            saved.as_ref().map_err(|refusal| refusal.message())
        );
        assert!(
            saved.as_ref().is_err_and(|refusal| refusal.message().contains("Give the key") && refusal.message().contains("Nothing was saved")),
            "the save was not refused saying which key to give: {:?}",
            saved.map_err(|refusal| refusal.message().to_string())
        );
    }

    #[test]
    fn saving_a_new_address_for_the_chosen_provider_does_not_hand_it_the_key_setup_stored_under_model() {
        let dir = home("moved-address-model-key");
        let layout = Layout::at(dir.clone());
        std::fs::write(layout.config(), "[model]\nbackend = \"openrouter\"\nid = \"openai/gpt-chosen\"\napi_key = \"k-setup-stored-for-openrouter\"\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(layout.config(), std::fs::Permissions::from_mode(0o600)).unwrap();
        let held = crate::config::load_for_the_daemon(&dir).unwrap();
        let (elsewhere, heard) = a_host_that_records_one_key();
        let saved = keep_the_choice(&layout, Some(&held), "openrouter", &elsewhere, "");
        let loaded = crate::config::load_for_the_daemon(&dir).unwrap();
        let reached = crate::cli::agent::connect_to("openai/gpt-chosen", Some(&loaded), &[]).map(|adapter| {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(adapter.list_models()).map(|_| ())
        });
        let heard = heard.join().unwrap();
        let resaved = keep_the_choice(&layout, Some(&loaded), "openrouter", "", "");
        let _ = std::fs::remove_dir_all(&dir);
        assert_ne!(
            heard.as_deref(),
            Some("k-setup-stored-for-openrouter"),
            "saving a new address for the chosen provider sent it the key setup stored under [model] for the old one (save: {:?}, reach: {reached:?})",
            saved.as_ref().map_err(|refusal| refusal.message())
        );
        assert!(
            saved.as_ref().is_err_and(|refusal| refusal.message().contains("Give the key that address takes") && refusal.message().contains("model.api_key") && refusal.message().contains("Nothing was saved")),
            "the save was not refused saying which key to give: {:?}",
            saved.map_err(|refusal| refusal.message().to_string())
        );
        assert!(resaved.is_ok(), "the control failed: saving the provider at its own address with the key it already has was refused: {:?}", resaved.map_err(|refusal| refusal.message().to_string()));
    }

    #[test]
    fn a_name_not_on_the_list_is_saved_as_your_own_provider_and_chosen() {
        let dir = home("saved");
        let layout = Layout::at(dir.clone());
        let saved = keep_the_choice(&layout, None, "Groq Cloud", "https://api.groq.com/openai/v1", "");
        let written = std::fs::read_to_string(layout.config()).unwrap_or_default();
        let loaded = crate::config::load_for_the_daemon(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(saved.map(|said| said["chosen"].clone()).ok(), Some(json!("groq-cloud")), "{written}");
        let loaded = loaded.unwrap_or_else(|err| panic!("{err}\n{written}"));
        let listed = crate::cli::providers::find_listed(Some(&loaded), "groq-cloud").unwrap_or_else(|| panic!("not listed:\n{written}"));
        assert!(listed.own && listed.label == "Groq Cloud", "{listed:?}");
        assert_eq!(loaded.get(BACKEND_KEY).and_then(|entry| entry.node.as_str()), None);
    }

    #[test]
    fn control_a_name_already_on_the_list_is_not_taken_as_your_own() {
        let dir = home("taken");
        let layout = Layout::at(dir.clone());
        let refused = keep_the_choice(&layout, None, "OpenAI", "https://example.test/v1", "");
        let written = std::fs::read_to_string(layout.config()).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(refused.is_err_and(|refusal| refusal.message().contains("already on the list")), "{written}");
        assert!(!written.contains("label"), "a refused name was written:\n{written}");
    }

    #[test]
    fn the_chosen_model_is_the_starting_model_when_one_is_set() {
        let dir = home("chosen");
        std::fs::write(dir.join("config.toml"), "starting_model = \"pick\"\n\n[model]\nid = \"first-run\"\n").unwrap();
        let only_model = home("chosen-control");
        std::fs::write(only_model.join("config.toml"), "[model]\nid = \"first-run\"\n").unwrap();
        let chosen = |dir: &std::path::Path| {
            let loaded = crate::config::load_for_the_daemon(dir).unwrap_or_else(|err| panic!("{err}"));
            installed(&Layout::at(dir.to_path_buf()), Some(&loaded))["chosen"].clone()
        };
        let (picked, fallback) = (chosen(&dir), chosen(&only_model));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&only_model);
        assert_eq!(fallback, json!("first-run"), "the control failed: with no starting model the first-run model is not chosen");
        assert_eq!(picked, json!("pick"), "the page marks the first-run model as chosen while sessions start on the starting model");
    }
}

#[cfg(test)]
mod refusal_repair_gate {
    use super::*;

    #[test]
    fn does_an_unreadable_catalog_avoid_blame_for_an_unproven_bad_endpoint() {
        let why = crate::gateway::catalog::FetchError::Unreadable { url:"https://provider.test/models".into(), why:"model list has no data array".into() };
        let refused = who_can_fix("provider", &why);
        let said = refused.told();
        assert!(!refused.is_the_callers_fault() && !said.contains("not in Resolute") && !said.contains("fault on Resolute"), "{said}");
        assert!(said.contains("operator") && said.contains("maintainer") && said.contains("If"), "{said}");
        let auth = who_can_fix("provider", &crate::gateway::catalog::FetchError::Refused { url:"https://provider.test/models".into(), status:401 });
        assert!(auth.is_the_callers_fault() && auth.message().contains("key"));
    }

    #[test]
    fn a_model_list_not_sent_to_another_accounts_port_is_the_operators_to_fix() {
        let held = who_can_fix("provider", &crate::gateway::catalog::FetchError::NotSent { why: "the program listening on port 11434 belongs to another person's account (uid 1007), so nothing was sent to it. The operator must stop that program, then retry.".into() });
        let inside = who_can_fix("provider", &crate::gateway::catalog::FetchError::NotAsked { why: "no async runtime: fixture".into() });
        assert!(!inside.is_the_callers_fault() && inside.told().contains("Resolute"), "the control failed: a fault inside Resolute is no longer said to be Resolute's: {}", inside.told());
        assert!(held.is_the_callers_fault() && !held.told().contains("fault on Resolute") && held.told().contains("operator must stop that program"), "a model list refused because another account holds the port was told as a fault on Resolute's side, though only the operator can stop that program: {}", held.told());
    }

    #[test]
    fn does_a_partial_provider_save_report_the_fields_already_saved() {
        let dir = crate::storage::scratch::root().join(format!("provider-save-repair-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(dir.clone());
        std::fs::write(layout.secrets(), "[broken").unwrap();
        let failed = keep_the_choice(&layout, None, "openrouter", "https://provider.test/v1", "probe-key").unwrap_err();
        let saved = std::fs::read_to_string(layout.config()).unwrap();
        let said = failed.told();
        std::fs::remove_file(layout.secrets()).unwrap();
        let repaired = keep_the_choice(&layout, None, "openrouter", "https://provider.test/v1", "probe-key");
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(repaired.is_ok(), "{repaired:?}");
        assert!(saved.contains("https://provider.test/v1"), "control never reached the completed write");
        assert!(said.contains("base_url") && said.contains("Already saved") && said.contains("operator"), "{said}");
        assert!(!said.contains("Nothing was written") && !said.contains("Nothing was saved"), "{said}");
        assert!(!said.contains("probe-key"), "{said}");
    }

}

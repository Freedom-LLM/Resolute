use std::time::Duration;

use serde_json::Value;

const DEADLINE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy)]
enum Runtime {
    Ollama,
    Llama,
    Compatible,
}

#[derive(Clone, Copy)]
pub(crate) struct Reported {
    pub bound: u32,
    pub loaded: bool,
}

pub(crate) fn reported(
    adapter: super::AdapterId,
    provider: &str,
    base_url: &str,
    api_key: Option<&str>,
    model: &str,
) -> Option<Reported> {
    let kind = match (adapter, provider) {
        (super::AdapterId::LlamaCpp, _) => Runtime::Llama,
        (_, "ollama") => Runtime::Ollama,
        (_, "vllm") => Runtime::Compatible,
        (super::AdapterId::OpenAiCompat, key) if key == crate::cli::providers::OWN_PROVIDER_KEY || crate::cli::providers::find(key).is_none() => Runtime::Compatible,
        _ => return None,
    };
    let base = base_url.trim_end_matches('/');
    let root = base.strip_suffix("/v1").unwrap_or(base).to_string();
    let api_key = api_key.map(str::to_string);
    let model = model.to_string();
    std::thread::Builder::new().spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().ok()?;
        let result = runtime.block_on(async {
            tokio::time::timeout(DEADLINE, async {
                let client = crate::security::outbound::a_client_that_stays_where_it_was_sent()
                    .connect_timeout(DEADLINE).timeout(DEADLINE).build().ok()?;
                read_runtime_window(&client, kind, &root, api_key.as_deref(), &model).await
            }).await.ok().flatten()
        });
        runtime.shutdown_background();
        result
    }).ok()?.join().ok().flatten()
}

fn positive(value: Option<&Value>) -> Option<u32> {
    value.and_then(Value::as_u64).filter(|n| *n > 0).map(|n| n.min(u32::MAX as u64) as u32)
}

async fn window_metadata_reply(request: reqwest::RequestBuilder, key: Option<&str>) -> Option<Value> {
    let request = match key {
        Some(key) => {
            let (name, value) = super::openai::auth_header(key);
            request.header(name, value)
        }
        None => request,
    };
    let response = request.send().await.ok()?;
    if !response.status().is_success() { return None; }
    crate::security::outbound::read_peer_json(response).await.ok()
}

async fn read_runtime_window(client: &reqwest::Client, kind: Runtime, root: &str, key: Option<&str>, model: &str) -> Option<Reported> {
    if super::local_listener::a_local_endpoint_another_account_holds(root).is_some() {
        return None;
    }
    match kind {
        Runtime::Llama => {
            let props = window_metadata_reply(client.get(format!("{root}/props")), key).await?;
            positive(props.get("default_generation_settings")?.get("n_ctx")).map(|bound| Reported { bound, loaded: true })
        }
        Runtime::Compatible => {
            if let Some(catalog) = window_metadata_reply(client.get(format!("{root}/v1/models")), key).await
                && let Some(models) = catalog.get("data").and_then(Value::as_array)
                && let Some(window) = models.iter().filter(|entry| entry.get("id").and_then(Value::as_str) == Some(model))
                    .filter_map(|entry| positive(entry.get("max_model_len"))).min()
            {
                return Some(Reported { bound: window, loaded: true });
            }
            ollama(client, root, key, model).await
        }
        Runtime::Ollama => ollama(client, root, key, model).await,
    }
}

async fn ollama(client: &reqwest::Client, root: &str, key: Option<&str>, model: &str) -> Option<Reported> {
    let running = window_metadata_reply(client.get(format!("{root}/api/ps")), key).await?;
    let models = running.get("models")?.as_array()?;
    let with_latest = format!("{model}:latest");
    let untagged = !model.rsplit('/').next().unwrap_or(model).contains(':');
    let matching: Vec<_> = models.iter().filter(|entry| {
        ["name", "model"].iter().any(|field| entry.get(*field).and_then(Value::as_str)
            .is_some_and(|name| name == model || (untagged && name == with_latest)))
    }).collect();
    if !matching.is_empty() {
        return matching.iter().filter_map(|entry| positive(entry.get("context_length"))).min().map(|bound| Reported { bound, loaded: true });
    }
    let shown = window_metadata_reply(client.post(format!("{root}/api/show")).json(&serde_json::json!({"model":model})), key).await?;
    let info = shown.get("model_info")?.as_object()?;
    let architecture = info.get("general.architecture").and_then(Value::as_str);
    let bound = match architecture {
        Some(name) => positive(info.get(&format!("{name}.context_length"))),
        None => info.iter().filter(|(name, _)| name.ends_with(".context_length")).filter_map(|(_, value)| positive(Some(value))).min(),
    }?;
    Some(Reported { bound: bound.min(crate::context::fit::UNKNOWN_WINDOW), loaded: false })
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_metadata_attempt_holds_one_two_second_deadline() {
        assert_eq!(super::DEADLINE, std::time::Duration::from_secs(2));
        use std::io::{BufRead, BufReader, Write};
        use std::sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}};
        use std::time::{Duration, Instant};

        fn measured(compatible: bool, delay: Duration) -> (Option<super::Reported>, Duration, usize) {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            listener.set_nonblocking(true).unwrap();
            let done = Arc::new(AtomicBool::new(false));
            let contacts = Arc::new(AtomicUsize::new(0));
            let stopped = done.clone();
            let counted = contacts.clone();
            let peer = std::thread::spawn(move || {
                let until = Instant::now() + Duration::from_secs(8);
                while !stopped.load(Ordering::SeqCst) && counted.load(Ordering::SeqCst) < if compatible { 3 } else { 1 } {
                    assert!(Instant::now() < until, "metadata fixture exceeded its wall limit");
                    let (mut socket, _) = match listener.accept() {
                        Ok(socket) => socket,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                            continue;
                        }
                        Err(error) => panic!("{error}"),
                    };
                    socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                    let mut reader = BufReader::new(socket.try_clone().unwrap());
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let path = line.split_whitespace().nth(1).unwrap().to_string();
                    loop {
                        let mut header = String::new();
                        reader.read_line(&mut header).unwrap();
                        if header == "\r\n" || header.is_empty() { break; }
                    }
                    counted.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(delay);
                    let body = match path.as_str() {
                        "/props" => r#"{"default_generation_settings":{"n_ctx":8192}}"#,
                        "/v1/models" => r#"{"data":[]}"#,
                        "/api/ps" => r#"{"models":[]}"#,
                        "/api/show" => r#"{"model_info":{"general.architecture":"llama","llama.context_length":8192}}"#,
                        _ => panic!("unexpected metadata path {path}"),
                    };
                    let _ = write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                }
            });
            let started = Instant::now();
            let (adapter, provider) = if compatible {
                (crate::gateway::AdapterId::OpenAiCompat, "vllm")
            } else {
                (crate::gateway::AdapterId::LlamaCpp, "llamacpp")
            };
            let result = super::reported(adapter, provider, &format!("http://{address}/v1"), None, "fixture");
            let elapsed = started.elapsed();
            done.store(true, Ordering::SeqCst);
            peer.join().unwrap();
            (result, elapsed, contacts.load(Ordering::SeqCst))
        }

        let (control, _, contacts) = measured(false, Duration::ZERO);
        assert_eq!(control.map(|answer| (answer.bound, answer.loaded)), Some((8192, true)));
        assert_eq!(contacts, 1);
        for (compatible, delay, minimum_contacts) in [
            (false, Duration::from_secs(3), 1),
            (true, Duration::from_millis(1100), 2),
        ] {
            let (answer, elapsed, contacts) = measured(compatible, delay);
            eprintln!("metadata compatible={compatible} contacts={contacts} reply={} elapsed={elapsed:?}", answer.is_some());
            assert!(contacts >= minimum_contacts, "the stalled metadata path was not reached");
            assert!(answer.is_none(), "metadata was accepted after the whole-attempt deadline");
            assert!(elapsed < Duration::from_millis(2500), "runtime metadata exceeded its two-second whole-attempt deadline");
        }
    }
}

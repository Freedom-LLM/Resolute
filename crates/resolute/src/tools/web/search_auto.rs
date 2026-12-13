fn daemon_uid() -> u32 {
    // SAFETY: geteuid reads the calling account identity without accessing memory.
    unsafe { libc::geteuid() }
}

fn trusted_listener(table: &str, port: u16, uid: u32) -> Option<u32> {
    crate::gateway::local_listener::listeners(table)
        .into_iter()
        .find(|held| matches!(held.address, "0100007F" | "00000000") && held.port == port && (held.uid == 0 || held.uid == uid))
        .map(|held| held.uid)
}

fn local_owner(port: u16) -> Option<u32> {
    let table = std::fs::read_to_string("/proc/net/tcp").ok()?;
    trusted_listener(&table, port, daemon_uid())
}

use super::{Settings, block_on, host_port, post_json, Auth};
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;

thread_local! {
    static SEARCH_SPEND: std::cell::RefCell<Vec<(String, serde_json::Map<String, Value>)>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub(crate) fn take_search_spend() -> Vec<(String, serde_json::Map<String, Value>)> {
    SEARCH_SPEND.with(|held| std::mem::take(&mut *held.borrow_mut()))
}

fn record_search_spend(model: &str, usage: &Value, results: usize, requested: i64) {
    let mut payload = json!({
        "source":"OpenRouter web search", "provider":"openrouter", "model_id":model,
        "usage":usage, "result_count":results, "requested_results":requested.clamp(1,5),
        "exa_cost_estimate_usd":requested.clamp(1,5) as f64 * 0.004,
        "price_status":"published rate, unconfirmed",
    }).as_object().unwrap().clone();
    for (from, to) in [("prompt_tokens", "tokens_in"), ("completion_tokens", "tokens_out"), ("total_tokens", "total_tokens")] {
        if let Some(value) = usage.get(from).and_then(Value::as_u64) { payload.insert(to.into(), value.into()); }
    }
    if let Some(cost) = usage.get("cost").and_then(Value::as_f64).filter(|cost| cost.is_finite() && *cost >= 0.0) {
        payload.insert("cost".into(), cost.into());
    }
    SEARCH_SPEND.with(|held| held.borrow_mut().push(("auxiliary_spend".into(), payload)));
}

pub(super) fn client(settings: &Settings, url: &reqwest::Url) -> Result<reqwest::Client, String> {
    let looked_up = std::time::Instant::now();
    let (host, _port, pinned) = super::provider_destination(settings, url)?;
    let spent = looked_up.elapsed();
    if pinned.is_empty() { return Err("WebSearch: no checked address was resolved".into()); }
    super::http_builder_after(settings, spent).user_agent(&settings.user_agent).resolve_to_addrs(&host, &pinned).retry(reqwest::retry::never()).no_proxy().build().map_err(|why| settings.search_unanswered(&why))
}

fn html_text(html: &str) -> String {
    let tags = regex::Regex::new("(?s)<[^>]*>").unwrap();
    super::decode_entities(&tags.replace_all(html, "")).split_whitespace().collect::<Vec<_>>().join(" ")
}

fn duckduckgo_results(html: &str, limit: usize) -> Vec<Value> {
    let anchors = regex::Regex::new(r#"(?is)<a\b([^>]*class=["'][^"']*\bresult__a\b[^"']*["'][^>]*)>(.*?)</a>"#).unwrap();
    let href = regex::Regex::new(r#"(?is)\bhref=["']([^"']*)["']"#).unwrap();
    let snippet = regex::Regex::new(r#"(?is)<(?:a|div|span)\b[^>]*class=["'][^"']*\bresult__snippet\b[^"']*["'][^>]*>(.*?)</(?:a|div|span)>"#).unwrap();
    let found = anchors.captures_iter(html).collect::<Vec<_>>();
    found.iter().enumerate().filter_map(|(index, item)| {
        let raw = super::decode_entities(href.captures(&item[1])?.get(1)?.as_str());
        let mut url = reqwest::Url::parse("https://html.duckduckgo.com/").ok()?.join(&raw).ok()?;
        if matches!(url.host_str(), Some("duckduckgo.com" | "html.duckduckgo.com")) && url.path() == "/l/" {
            let destination = url.query_pairs().find(|(key, _)| key == "uddg")?.1.into_owned();
            url = reqwest::Url::parse(&destination).ok()?;
        }
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() { return None; }
        let start = item.get(0)?.end();
        let end = found.get(index + 1).and_then(|next| next.get(0)).map_or(html.len(), |next| next.start());
        let summary = snippet.captures(&html[start..end]).map(|held| html_text(&held[1])).unwrap_or_default();
        Some(json!({"title": html_text(&item[2]), "url": url.as_str(), "snippet": summary}))
    }).take(limit).collect()
}

fn page(settings: &Settings, url: reqwest::Url) -> Result<String, String> {
    let client = client(settings, &url)?;
    block_on(async {
        let response = client.get(url).header("Accept", "text/html").send().await.map_err(|why| format!("WebSearch: {}", settings.search_unanswered(&why)))?;
        if !response.status().is_success() { return Err(format!("WebSearch: search returned HTTP {}", response.status())); }
        crate::security::outbound::read_peer_text(response).await
    })?
}

fn local_engine(settings: &Settings, address: &str) -> Option<(Settings, u32)> {
    local_engine_owned(settings, address, local_owner)
}

fn local_engine_owned(settings: &Settings, address: &str, owner_of: impl FnOnce(u16) -> Option<u32>) -> Option<(Settings, u32)> {
    let url = reqwest::Url::parse(address).ok()?;
    let (host, port) = host_port(&url).ok()?;
    if !host.parse::<std::net::IpAddr>().ok()?.is_loopback() { return None; }
    if settings.allowlist.configuration_is_unreadable() || (settings.allowlist.is_configured() && !settings.allowlist.permits(&host, port)) { return None; }
    let owner = owner_of(port)?;
    let mut local = Settings { timeout: Duration::from_millis(300).min(settings.timeout_if_bounded()), base_url: Some(address.into()), provider: "searxng".into(), api_key: None, ..settings.clone() };
    if !local.allowlist.is_configured() {
        let audit = local.allowlist.connection_audit();
        local.allowlist = crate::security::egress::Allowlist::parse(&[format!("{host}:{port}")]).ok()?;
        local.allowlist.set_connection_audit(audit).ok()?;
    }
    let body = page(&local, url).ok()?;
    let marker = regex::Regex::new(r#"(?is)<meta\s+[^>]*name=["']generator["'][^>]*content=["']searxng(?:/|["'])"#).unwrap();
    if !marker.is_match(&body) { return None; }
    local.timeout = settings.timeout;
    Some((local, owner))
}

impl Settings {
    fn timeout_if_bounded(&self) -> Duration { if self.timeout.is_zero() { Duration::MAX } else { self.timeout } }
}

fn provider_model(config: &crate::config::Config) -> Option<(String, String, String)> {
    let backend = config.get("model.backend")?.node.as_str()?;
    if backend != "openrouter" { return None; }
    let id = config.get("model.id")?.node.as_str()?.to_string();
    let reached = crate::cli::providers::how_this_model_is_reached(Some(config), Some(&id), backend);
    Some((reached.base_url?, reached.api_key.filter(|key| !key.trim().is_empty())?, id))
}

fn openrouter(settings: &Settings, base: &str, key: &str, model: &str, query: &str, limit: i64) -> Result<Vec<Value>, String> {
    if let Some(why) = crate::gateway::local_listener::a_local_endpoint_another_account_holds(base) {
        return Err(format!("WebSearch: {why}"));
    }
    let url = format!("{}/chat/completions", base.trim_end_matches('/'));
    let reply = post_json(settings, &url, Auth::Bearer(key), json!({"model":model,"max_tokens":512,"usage":{"include":true},"messages":[{"role":"user","content":format!("Search the web for: {query}. Return a concise answer with source citations.")}],"plugins":[{"id":"web","engine":"exa","max_results":limit.clamp(1,5)}]}));
    let body = match reply {
        Ok(body) => body,
        Err(why) => { record_search_spend(model, &Value::Null, 0, limit); return Err(why); }
    };
    let message = &body["choices"][0]["message"];
    let rows = message["annotations"].as_array().into_iter().flatten().filter_map(|row| {
        let citation = row.get("url_citation")?;
        let url = reqwest::Url::parse(citation.get("url")?.as_str()?).ok()?;
        if !matches!(url.scheme(), "https" | "http") { return None; }
        Some(json!({"url":url.as_str(),"title":citation["title"].as_str().unwrap_or(url.as_str()),"snippet":citation["content"].as_str().unwrap_or_default()}))
    }).take(limit.clamp(1,20) as usize).collect::<Vec<_>>();
    record_search_spend(model, &body["usage"], rows.len(), limit);
    if rows.is_empty() { return Err("WebSearch: OpenRouter returned no search citations; no results were invented. Try a more specific query.".into()); }
    Ok(rows)
}

pub(super) fn search(settings: &Settings, cwd: &Path, query: &str, limit: i64) -> Result<(Vec<Value>, String), String> {
    let config = crate::config::held::for_the_session(cwd).map_err(|why| why.to_string())?;
    search_with(settings, &config, query, limit, "http://127.0.0.1:8888/", "https://html.duckduckgo.com/html/")
}

fn search_with(settings: &Settings, config: &crate::config::Config, query: &str, limit: i64, local: &str, duckduckgo: &str) -> Result<(Vec<Value>, String), String> {
    if let Some((base, key, model)) = provider_model(config) {
        let url = reqwest::Url::parse(&base).map_err(|why| why.to_string())?;
        let (host, port) = host_port(&url)?;
        if !settings.allowlist.permits_full_egress(&host, port) {
            return Err(crate::security::egress::restriction_refusal("WebSearch", &host));
        }
        return openrouter(settings, &base, &key, &model, query, limit).map(|rows| (rows, "OpenRouter web search, using the model provider's existing key; its Exa price is an estimate at the published rate, not confirmed by the provider; usage and result counts are recorded as auxiliary spend. No separate official search provider is configured; SearXNG can be installed locally.".into()));
    }
    if let Some((local, owner)) = local_engine(settings, local) {
        let port = reqwest::Url::parse(local.base_url.as_deref().unwrap_or_default()).ok().and_then(|url| url.port_or_known_default()).unwrap_or(8888);
        if local_owner(port) == Some(owner) {
            return super::searxng(&local, query, limit).map(|rows| (rows, format!("Automatically detected local SearXNG on port 8888, listener owner uid {owner}. No separate official search provider is configured.")));
        }
    }
    let mut url = reqwest::Url::parse(duckduckgo).map_err(|why| why.to_string())?;
    url.query_pairs_mut().append_pair("q", query);
    let html = page(settings, url)?;
    let rows = duckduckgo_results(&html, limit.clamp(1,20) as usize);
    if rows.is_empty() && !html.contains("no-results") && !html.contains("No results") {
        return Err("WebSearch: DuckDuckGo returned no readable results (it may be blocking automated requests). No official search provider is configured. The operator can install SearXNG locally on port 8888 or configure a search provider with `/web-config`; do not repeatedly retry this page.".into());
    }
    Ok((rows, "DuckDuckGo plain HTML, best effort. No official search provider is configured. The operator can install local SearXNG on port 8888; it is detected automatically.".into()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn native_search_carries_usage_on_success_and_failure() {
        let root = crate::storage::scratch::root().join(format!("search-native-provider-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&root).unwrap();
        for (body, success) in [(r#"{"usage":{"cost":0.03},"choices":[{"message":{"annotations":[{"url_citation":{"url":"https://example.org/"}}]}}]}"#, true), (r#"{"usage":{"cost":0.01},"choices":[{"message":{}}]}"#, false)] {
            let (address, task) = fixture(vec![("application/json", body)]);
            let port = reqwest::Url::parse(&address).unwrap().port().unwrap();
            let config = crate::config::from_str_for_test(&format!("[model]\nbackend = \"openrouter\"\nid = \"model/test\"\nbase_url = \"{address}\"\napi_key = \"existing-key\"\n[network]\negress_allowlist = [\"127.0.0.1:{port}\"]\n"));
            let egress = crate::security::egress::from_config(&config);
            let _held = crate::config::held::hold_for_this_session(&root, config);
            let layout = crate::storage::Layout::at(root.join("home"));
            std::fs::create_dir_all(layout.root()).unwrap();
            let context = crate::tools::exec::SessionContext { operator_answered: false, unconfined_rebel_lift: false, evidence: false, canary_control: None, layout: &layout, project_path: root.to_str().unwrap(), session_id: "s_fixture", call_id: "c_search", policy: Default::default(), agent: None, seq: 0, project: None, reporting_enabled: false, queue_limits: Default::default(), egress: &egress, sandbox: false, granted_paths: Vec::new(), message_approval: None };
            let outcome = crate::tools::exec::run_with("WebSearch", &serde_json::json!({"query":"fixture"}), &root, Some(&context));
            assert!(!outcome.events.is_empty(), "no auxiliary event: {:?}", outcome.error);
            task.join().unwrap();
            assert_eq!(outcome.success, success, "{:?}", outcome.error);
            assert_eq!(outcome.events.len(), 1);
            assert_eq!(outcome.events[0].0, "auxiliary_spend");
            assert!(outcome.events[0].1.contains_key("cost"));
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn openrouter_usage_and_result_count_are_carried_even_without_citations() {
        let _ = super::take_search_spend();
        let body = r#"{"usage":{"prompt_tokens":12,"completion_tokens":4,"total_tokens":16,"cost":0.022},"choices":[{"message":{"annotations":[{"url_citation":{"url":"https://example.org/"}}]}}]}"#;
        let (address, task) = fixture(vec![("application/json", body)]);
        assert_eq!(super::openrouter(&settings(&address), &address, "key", "model/test", "query", 5).unwrap().len(), 1);
        task.join().unwrap();
        let events = super::take_search_spend();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, "auxiliary_spend");
        assert_eq!(events[0].1["usage"]["prompt_tokens"], 12);
        assert_eq!(events[0].1["cost"], 0.022);
        assert_eq!(events[0].1["result_count"], 1);
        assert_eq!(events[0].1["requested_results"], 5);
        assert_eq!(events[0].1["model_id"], "model/test");
        let recorded = crate::events::Event::new(1, crate::events::clock::now_iso8601(), "s_fixture", "auxiliary_spend", events[0].1.clone());
        assert_eq!(crate::events::validate(&recorded).map_err(|why| why.to_string()), Ok(()), "the search spend this producer emits is refused by the session log: {:?}", events[0].1);
        let (address, task) = fixture(vec![("application/json", r#"{"choices":[{"message":{}}]}"#)]);
        assert!(super::openrouter(&settings(&address), &address, "key", "model/test", "query", 5).is_err());
        task.join().unwrap();
        let events = super::take_search_spend();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].1["result_count"], 0);
        assert!(!events[0].1.contains_key("cost"));
    }

    #[test]
    fn an_openrouter_search_to_a_local_port_another_person_holds_is_not_sent() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = format!("http://{}/api/v1", listener.local_addr().unwrap());
        let real = super::daemon_uid();
        if real == 0 {
            crate::enforcement::stood_down("an OpenRouter search to a local port another account holds", Some("this run is root, which every rule trusts, so no listener here belongs to another person; the operator runs it as an ordinary account"), "cargo test --lib tools::web::search_auto:: as an ordinary account");
            return;
        }
        let sent = crate::gateway::local_listener::as_if_run_by_with_every_account_a_person(real.wrapping_add(1), || super::openrouter(&settings(&address), &address, "fixture-key", "model/test", "query", 5));
        assert!(matches!(&sent, Err(why) if why.contains("another person's account")), "the web search request, with the model key, was sent to a local port another account holds: {sent:?}");
        assert_eq!(listener.accept().map(|_| ()).unwrap_err().kind(), std::io::ErrorKind::WouldBlock, "the web search request reached the listener another account holds");
    }

    #[test]
    fn a_foreign_fixture_listener_receives_no_request() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        let row = format!("0: 0100007F:{:04X} 00000000:0000 0A 0 0 0 {} 0 12345", listener.local_addr().unwrap().port(), super::daemon_uid() + 1);
        assert!(super::local_engine_owned(&settings(&address), &address, |port| super::trusted_listener(&row, port, super::daemon_uid())).is_none());
        assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        let (address, task) = fixture(vec![("text/html", include_str!("../../../tests/fixtures/search/searxng.html")), ("application/json", include_str!("../../../tests/fixtures/search/searxng.json"))]);
        let config = crate::config::from_str_for_test(r#"[model]
backend = "custom"
id = "local"
"#);
        let (_, notice) = super::search_with(&settings(&address), &config, "query", 5, &address, "http://127.0.0.1:9/").unwrap();
        assert!(notice.contains(&format!("owner uid {}", super::daemon_uid())), "{notice}");
        assert_eq!(task.join().unwrap().len(), 2);
    }

    #[test]
    fn listener_owner_must_be_root_or_this_uid() {
        let row = |uid| format!("  0: 0100007F:22B8 00000000:0000 0A 00000000:00000000 00:00000000 00000000 {uid} 0 12345 1");
        assert_eq!(super::trusted_listener(&row(1003), 8888, 1003), Some(1003));
        assert_eq!(super::trusted_listener(&row(0), 8888, 1003), Some(0));
        assert_eq!(super::trusted_listener(&row(1004), 8888, 1003), None);
        assert_eq!(super::trusted_listener(&row(1003).replace("0100007F", "00000000"), 8888, 1003), Some(1003));
        assert_eq!(super::trusted_listener(&row(1003).replace("0A", "01"), 8888, 1003), None);
    }

    #[test]
    fn restricted_openrouter_names_the_missing_destination() {
        let config = crate::config::from_str_for_test(r#"[model]
backend = "openrouter"
id = "model/test"
api_key = "existing-key"
"#);
        let settings = super::Settings::from_config(&crate::config::from_str_for_test("[network]\negress_allowlist = []\n"));
        let why = super::search_with(&settings, &config, "query", 5, "http://127.0.0.1:9/", "http://127.0.0.1:9/").unwrap_err();
        assert!(why.contains("openrouter.ai is not in network.egress_allowlist"), "{why}");
    }

    fn fixture(replies: Vec<(&'static str, &'static str)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let task = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for (content_type, body) in replies {
                let began = std::time::Instant::now();
                let (mut socket, _) = loop {
                    match listener.accept() {
                        Ok(accepted) => break accepted,
                        Err(why) if why.kind() == std::io::ErrorKind::WouldBlock && began.elapsed() < std::time::Duration::from_secs(5) => std::thread::sleep(std::time::Duration::from_millis(5)),
                        Err(why) => panic!("fixture received no request: {why}"),
                    }
                };
                socket.set_read_timeout(Some(std::time::Duration::from_secs(3))).unwrap();
                let mut bytes = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let read = socket.read(&mut chunk).unwrap();
                    assert!(read > 0);
                    bytes.extend_from_slice(&chunk[..read]);
                    if let Some(at) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&bytes[..at]);
                        let length = head.lines().find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").and_then(|value| value.trim().parse::<usize>().ok())).unwrap_or(0);
                        if bytes.len() >= at + 4 + length { break; }
                    }
                }
                seen.push(String::from_utf8(bytes).unwrap());
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
            seen
        });
        (address, task)
    }

    fn settings(address: &str) -> super::Settings {
        let port = reqwest::Url::parse(address).unwrap().port().unwrap();
        super::Settings::from_config(&crate::config::from_str_for_test(&format!("[network]\negress_allowlist = [\"127.0.0.1:{port}\"]\n")))
    }

    #[test]
    fn recorded_local_engine_is_detected_and_queried_without_sending_a_key() {
        let (address, task) = fixture(vec![("text/html", include_str!("../../../tests/fixtures/search/searxng.html")), ("application/json", include_str!("../../../tests/fixtures/search/searxng.json"))]);
        let configured = settings(&address);
        let (engine, owner) = super::local_engine(&configured, &address).expect("recorded SearXNG was not detected");
        assert_eq!(owner, super::daemon_uid());
        let results = super::super::searxng(&engine, "rust", 3).unwrap();
        assert_eq!(results[0]["title"], "Learn Rust");
        let requests = task.join().unwrap();
        assert!(requests[0].starts_with("GET / HTTP/1.1"));
        assert!(requests[1].starts_with("GET /search?q=rust&format=json HTTP/1.1"));
        assert!(!requests.join("").to_lowercase().contains("authorization:"));
        let (address, task) = fixture(vec![("text/html", "<html><title>Other local service</title></html>")]);
        assert!(super::local_engine(&settings(&address), &address).is_none());
        assert_eq!(task.join().unwrap().len(), 1);
    }

    #[test]
    fn automatic_search_honors_closed_egress_and_refuses_private_provider_addresses() {
        let closed = super::Settings::from_config(&crate::config::from_str_for_test("[network]\negress_allowlist = []\n"));
        assert!(super::local_engine(&closed, "http://127.0.0.1:8888/").is_none());
        assert!(super::client(&closed, &reqwest::Url::parse("https://html.duckduckgo.com/html/").unwrap()).is_err());
        let open = super::Settings::from_config(&crate::config::from_str_for_test(""));
        assert!(super::client(&open, &reqwest::Url::parse("http://127.0.0.1:9/").unwrap()).is_err());
    }

    #[test]
    fn openrouter_search_uses_existing_credentials_and_returns_only_citations() {
        let body = r#"{"choices":[{"message":{"annotations":[{"type":"url_citation","url_citation":{"url":"https://www.rust-lang.org/learn","title":"Learn Rust","content":"A language for everyone."}}]}}]}"#;
        let (address, task) = fixture(vec![("application/json", body)]);
        let rows = super::openrouter(&settings(&address), address.trim_end_matches('/'), "existing-key", "model/test", "rust", 10).unwrap();
        assert_eq!(rows[0]["url"], "https://www.rust-lang.org/learn");
        let requests = task.join().unwrap();
        assert!(requests[0].to_lowercase().contains("authorization: bearer existing-key"));
        let request: serde_json::Value = serde_json::from_str(requests[0].split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(request["model"], "model/test");
        assert_eq!(request["plugins"][0]["engine"], "exa");
        assert_eq!(request["plugins"][0]["max_results"], 5);
        let config = crate::config::from_str_for_test("[model]\nbackend = \"custom\"\nid = \"local\"\n");
        assert!(super::provider_model(&config).is_none());
    }

    #[test]
    fn automatic_selection_uses_openrouter_before_any_fallback() {
        let body = r#"{"choices":[{"message":{"annotations":[{"url_citation":{"url":"https://example.org/","title":"Source"}}]}}]}"#;
        let (address, task) = fixture(vec![("application/json", body)]);
        let config = crate::config::from_str_for_test(&format!("[model]\nbackend = \"openrouter\"\nid = \"model/test\"\nbase_url = \"{address}\"\napi_key = \"existing-key\"\n"));
        let (rows, notice) = super::search_with(&settings(&address), &config, "query", 5, "http://127.0.0.1:9/", "http://127.0.0.1:9/").unwrap();
        assert_eq!(rows.len(), 1);
        assert!(notice.contains("OpenRouter"));
        assert_eq!(task.join().unwrap().len(), 1);
    }

    #[test]
    fn automatic_fallback_uses_the_recorded_plain_page_and_reports_the_engine() {
        let (address, task) = fixture(vec![("text/html", "<html>Not SearXNG</html>"), ("text/html", include_str!("../../../tests/fixtures/search/duckduckgo.html"))]);
        let config = crate::config::from_str_for_test("[model]\nbackend = \"custom\"\nid = \"local\"\n");
        let (rows, notice) = super::search_with(&settings(&address), &config, "rust & tools", 10, &address, &address).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(notice.contains("DuckDuckGo"));
        assert!(notice.contains("No official search provider"));
        assert!(notice.contains("SearXNG"));
        let requests = task.join().unwrap();
        assert!(requests[1].starts_with("GET /?q=rust+%26+tools HTTP/1.1"), "{}", requests[1]);
    }

    #[test]
    fn recorded_duckduckgo_results_keep_titles_links_and_snippets() {
        let html = include_str!("../../../tests/fixtures/search/duckduckgo.html");
        assert!(super::duckduckgo_results("<html>No results</html>", 10).is_empty());
        let rows = super::duckduckgo_results(html, 10);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["title"], "Learn Rust & tools");
        assert_eq!(rows[0]["url"], "https://www.rust-lang.org/learn");
        assert_eq!(rows[0]["snippet"], "A language for everyone.");
        assert_eq!(rows[1]["url"], "https://example.org/guide?q=one&x=two");
        assert_eq!(super::duckduckgo_results(html, 1).len(), 1);
    }
}

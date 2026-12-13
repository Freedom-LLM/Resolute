mod common;

use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{FakeProvider, Fixture, Reply};
use serde_json::json;

const ADDED: &str = "z-ai/glm-5.3";
const THE_PROVIDERS_OWN: &str = "openrouter.ai:443";

struct Proxy {
    port: u16,
    asked: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
}

impl Proxy {
    fn refusing_everything() -> Proxy {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (heard, stopping) = (Arc::clone(&asked), Arc::clone(&stop));
        std::thread::spawn(move || {
            while !stopping.load(Ordering::SeqCst) {
                let mut socket = match listener.accept() {
                    Ok((socket, _)) => socket,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                    Err(_) => return,
                };
                let _ = socket.set_nonblocking(false);
                let _ = socket.set_read_timeout(Some(Duration::from_secs(5)));
                let mut line = String::new();
                let _ = BufReader::new(socket.try_clone().unwrap()).read_line(&mut line);
                heard.lock().unwrap().push(line.split_whitespace().take(2).collect::<Vec<_>>().join(" "));
                let _ = socket.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        });
        Proxy { port, asked, stop }
    }

    fn address(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    fn asked_within(&self, seconds: u64) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(seconds);
        while self.asked().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        self.asked()
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn a_home_setup_left_on_openrouter(tag: &str, more: &str) -> Fixture {
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "model_max_retries = 0\n\n[model]\nbackend = \"openrouter\"\nid = \"openai/gpt-chosen\"\napi_key = \"secrets:openrouter.api_key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n{more}"
    ));
    let secrets = fixture.home().join("secrets.toml");
    std::fs::write(&secrets, "[openrouter]\napi_key = \"the-key-setup-stored\"\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&secrets, std::fs::Permissions::from_mode(0o600)).unwrap();
    let added = fixture.cli(&["models", "add", "--backend", "openrouter", "--id", ADDED, "--window", "200000"]);
    assert!(added.ok, "the control failed: the model could not be added:\n{}", added.all());
    fixture
}

fn a_daemon_behind(fixture: &Fixture, proxy: &Proxy) -> common::processes::Owned {
    let address = proxy.address();
    fixture.start_daemon_with(&[("HTTPS_PROXY", address.as_str()), ("https_proxy", address.as_str()), ("NO_PROXY", ""), ("no_proxy", "")])
}

fn what_the_tools_answered(fixture: &Fixture) -> Vec<String> {
    common::reads::absent_or_list(&fixture.home().join("sessions"))
        .iter()
        .flat_map(|session| common::reads::absent_or_read(&session.path().join("events.jsonl")).lines().map(str::to_string).collect::<Vec<_>>())
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(&line).ok())
        .filter(|event| event["type"] == "tool_result" || event["type"] == "subagent_spawn")
        .map(|event| event["payload"].to_string())
        .collect()
}

fn only_the_providers_own_address(asked: &[String]) -> bool {
    !asked.is_empty() && asked.iter().all(|line| line == &format!("CONNECT {THE_PROVIDERS_OWN}"))
}

#[test]
fn a_typed_switch_to_a_model_added_after_setup_reaches_the_providers_own_address() {
    let fixture = a_home_setup_left_on_openrouter("added-model-typed", "");
    let proxy = Proxy::refusing_everything();
    let _daemon = a_daemon_behind(&fixture, &proxy);
    let run = fixture.cli_stdin(&["run", "--no-setup"], &format!("/model {ADDED}\nhello\n"));
    let asked = proxy.asked_within(20);
    assert!(
        only_the_providers_own_address(&asked),
        "a typed `/model` switch to a model added after setup did not reach the provider's own address: {asked:?}\n{}",
        run.all()
    );
    let _ = fixture.cli(&["daemon", "stop"]);
}

#[test]
fn a_page_switch_to_a_model_added_after_setup_reaches_the_providers_own_address() {
    let fixture = a_home_setup_left_on_openrouter("added-model-page", "");
    let proxy = Proxy::refusing_everything();
    let _daemon = a_daemon_behind(&fixture, &proxy);
    let run = fixture.cli(&["run", "--detach", "look"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}", run.all()))
        .to_string();
    let first = proxy.asked_within(20);
    assert!(only_the_providers_own_address(&first), "the control failed: the first turn did not go out through the proxy: {first:?}");
    let before = first.len();

    let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
    stream.set_read_timeout(Some(Duration::from_secs(40))).unwrap();
    let mut frames = BufReader::new(stream.try_clone().unwrap()).lines();
    let mut ask = |message: serde_json::Value| -> serde_json::Value {
        (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
        loop {
            let frame: serde_json::Value = serde_json::from_str(&frames.next().expect("a frame").expect("a line")).expect("json");
            if ["reply", "error", "attached"].contains(&frame["type"].as_str().unwrap_or_default()) {
                return frame;
            }
        }
    };
    let attached = ask(json!({"type": "session.attach", "session_id": session, "view": "events"}));
    assert_eq!(attached["type"], "attached", "{attached}");
    let deadline = Instant::now() + Duration::from_secs(20);
    let switched = loop {
        let switched = ask(json!({"type": "model.set", "session_id": session, "model": ADDED}));
        if switched["type"] == "reply" || Instant::now() > deadline {
            break switched;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    assert_eq!(switched["data"]["changed"], true, "the page could not switch to the added model: {switched}");
    (&stream).write_all(format!("{}\n", json!({"type": "input", "session_id": session, "text": "again"})).as_bytes()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while proxy.asked().len() == before && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let asked = proxy.asked();
    assert!(
        asked.len() > before && only_the_providers_own_address(&asked),
        "a page switch to a model added after setup did not reach the provider's own address: {asked:?}"
    );
    let _ = fixture.cli(&["daemon", "stop"]);
}

#[test]
fn a_child_spawned_on_a_model_added_after_setup_reaches_the_providers_own_address() {
    let parent = FakeProvider::start(vec![
        Reply::tool("Spawn", &json!({"goal": "check one thing", "model": ADDED, "wait": true, "max_turns": 1}).to_string()),
        Reply::text("Done."),
    ]);
    let fixture = a_home_setup_left_on_openrouter(
        "added-model-spawn",
        &format!("\n[providers.parentprov]\nbase_url = \"{}\"\napi_key = \"parent-key\"\n", parent.base_url()),
    );
    let dir = fixture.home().join("models").join("local").join("parent");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("manifest.toml"),
        "[model]\nid = \"local/parent\"\nname = \"parent\"\nbackend = \"openai_compat\"\nlicense_class = \"own\"\n\n\
         [connection]\nconfig_key = \"parentprov\"\n\n[context]\nwindow = 65536\n\n[capabilities]\ninstruction_tier = \"high\"\n",
    )
    .unwrap();
    let proxy = Proxy::refusing_everything();
    let _daemon = a_daemon_behind(&fixture, &proxy);
    let run = fixture.cli_stdin(&["run", "--no-setup", "--model", "local/parent"], "spawn a child\ny\n");
    let asked = proxy.asked_within(20);
    assert!(!parent.requests().is_empty(), "the control failed: the parent model was never asked:\n{}", run.all());
    assert!(
        only_the_providers_own_address(&asked),
        "a child spawned on a model added after setup did not reach the provider's own address: {asked:?}\n{:?}\n{}",
        what_the_tools_answered(&fixture),
        run.all()
    );
    let _ = fixture.cli(&["daemon", "stop"]);
}

#[test]
fn control_an_address_the_operator_wrote_for_the_provider_still_wins() {
    let written = FakeProvider::start(vec![Reply::text("From the written address.")]);
    let fixture = a_home_setup_left_on_openrouter(
        "added-model-written",
        &format!("\n[providers.openrouter]\nbase_url = \"{}\"\napi_key = \"the-key-written-by-hand\"\n", written.base_url()),
    );
    let proxy = Proxy::refusing_everything();
    let _daemon = a_daemon_behind(&fixture, &proxy);
    let run = fixture.cli_stdin(&["run", "--no-setup"], &format!("/model {ADDED}\nhello\n"));
    let deadline = Instant::now() + Duration::from_secs(20);
    while !written.requests().iter().any(|request| request["model"] == ADDED) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        written.requests().iter().any(|request| request["model"] == ADDED),
        "the switched model did not reach the address the operator wrote: {:?}\n{}",
        written.requests(),
        run.all()
    );
    assert!(proxy.asked().is_empty(), "the provider's own address was used although the operator wrote one: {:?}", proxy.asked());
    let _ = fixture.cli(&["daemon", "stop"]);
}

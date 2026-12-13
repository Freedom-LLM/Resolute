mod common;

use std::io::{BufRead, BufReader, Write};
use std::time::Duration;

use common::{FakeProvider, Fixture};
use serde_json::{Value, json};

fn install(fixture: &Fixture, id: &str) {
    let dir = resolute::gateway::store::dir_for(&resolute::storage::Layout::at(fixture.home()).models(), id).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("manifest.toml"),
        format!(
            "[model]\nid = \"{id}\"\nname = \"{id}\"\nbackend = \"openai_compat\"\nlicense_class = \"open_weights\"\n\n\
             [connection]\nconfig_key = \"otherprov\"\n\n[context]\nwindow = 65536\n\n[capabilities]\ninstruction_tier = \"high\"\n"
        ),
    )
    .unwrap();
}

fn ask(socket: &std::path::Path, message: Value) -> Value {
    let stream = std::os::unix::net::UnixStream::connect(socket).expect("the daemon socket");
    stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    let mut lines = BufReader::new(&stream).lines();
    loop {
        let line = lines.next().expect("a reply").expect("a readable reply");
        let frame: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        if frame["type"] == "reply" || frame["type"] == "error" {
            return frame;
        }
    }
}

#[test]
fn a_running_sessions_status_names_the_models_it_can_serve_and_not_one_added_after_it_started() {
    let provider = FakeProvider::start(vec![]);
    let fixture = Fixture::new("status-can-serve");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{base}\"\napi_key = \"test-key\"\n\n\
         [providers.otherprov]\nbase_url = \"{base}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        base = provider.base_url()
    ));
    install(&fixture, "other/model");
    let _daemon = fixture.start_daemon();
    let socket = fixture.home().join("resolute.sock");
    let started = ask(&socket, json!({"type": "session.start", "project_path": fixture.project().display().to_string(), "model": "", "detach": true}));
    let id = started["data"]["session_id"].as_str().unwrap_or_else(|| panic!("the control failed: no session: {started}")).to_string();
    install(&fixture, "late/model");
    let models = ask(&socket, json!({"type": "models"}));
    assert!(models.to_string().contains("late/model"), "the control failed: the model added after the session started is not listed: {models}");
    let status = ask(&socket, json!({"type": "status", "session_id": id}));
    let can_serve: Vec<String> = status["data"]["can_serve"]
        .as_array()
        .unwrap_or_else(|| panic!("a running session's status does not name the models it can serve, so the page offers every installed model and has the daemon refuse the ones it cannot: {status}"))
        .iter()
        .filter_map(|row| row.as_str().map(str::to_string))
        .collect();
    assert!(can_serve.iter().any(|model| model == "other/model"), "a model installed before the session started is not among those it can serve: {can_serve:?}");
    assert!(!can_serve.iter().any(|model| model == "late/model"), "a model added after the session started is named as one it can serve, though a switch to it is refused: {can_serve:?}");
}

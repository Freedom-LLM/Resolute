mod common;

use std::io::{BufRead, BufReader, Write};

use common::{FakeProvider, Fixture, Reply};

fn install_mode_setting_temperature(fixture: &Fixture, name: &str, temperature: f64) {
    let dir = fixture.home().join("modes").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[mode]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"A mode\"\n\
             license = \"AGPL-3.0\"\n\
             touched_fields = [\"temperature\"]\n\
             [layers]\nfull = \"full.md\"\n\
             [sampling]\ntemperature = {temperature}\n\
             [policy]\nenforce_gates = []\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("full.md"), "# The mode\n\nWork carefully.\n").unwrap();
}

fn ask(socket: &std::path::Path, message: serde_json::Value) -> serde_json::Value {
    let stream = std::os::unix::net::UnixStream::connect(socket).expect("the daemon socket");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(40))).unwrap();
    (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    for line in BufReader::new(&stream).lines() {
        let frame: serde_json::Value = serde_json::from_str(&line.expect("a frame")).expect("json");
        if frame["type"] == "reply" || frame["type"] == "error" {
            return frame;
        }
    }
    panic!("the daemon closed without answering {message}");
}

#[test]
fn a_mode_whose_values_clash_with_an_active_one_is_refused_before_the_session_is_asked() {
    let provider = FakeProvider::start(vec![Reply::text("On it.")]);
    let fixture = Fixture::new("page-mode-clash");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    install_mode_setting_temperature(&fixture, "warm", 0.9);
    install_mode_setting_temperature(&fixture, "cool", 0.1);
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--mode", "warm", "look"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}", run.all()))
        .to_string();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while provider.requests().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let socket = fixture.home().join("resolute.sock");
    let started = std::time::Instant::now();
    let answer = ask(
        &socket,
        serde_json::json!({"type": "mode.set", "session_id": session, "mode": "cool", "activate": true}),
    );
    let took = started.elapsed();
    let events = fixture.events();
    let _ = fixture.cli(&["daemon", "stop"]);

    let said = answer["message"].as_str().unwrap_or_default();
    assert!(
        answer["type"] == "error" && said.contains("temperature") && said.contains("`warm`"),
        "a mode that needs a precedence choice was not refused with the choice it needs: {answer}"
    );
    assert!(
        took < std::time::Duration::from_secs(5),
        "the refusal came only after waiting on the session ({took:?}), so the session was asked first: {answer}"
    );
    assert!(
        !events.iter().any(|event| event["type"] == "mode_conflict_prompt"),
        "the session was put a question the page cannot answer"
    );
}

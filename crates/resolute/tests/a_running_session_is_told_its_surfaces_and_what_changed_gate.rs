mod common;

use std::io::Write;

use common::{FakeProvider, Fixture, Reply};
use serde_json::{Value, json};

fn wait_for(what: &str, within: std::time::Duration, done: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + within;
    while std::time::Instant::now() < deadline {
        if done() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    panic!("{what}");
}

#[test]
fn the_next_request_says_where_the_operator_is_and_carries_a_name_and_a_project_added_mid_session() {
    let provider = FakeProvider::start(vec![Reply::text("First."), Reply::text("Second.")]);
    let fixture = Fixture::new("surfaces-and-refresh");
    let config = |name: &str| format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n\n[operator]\nname = \"{name}\"\n",
        provider.base_url()
    );
    fixture.write_config(&config("Desk One"));
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run.stdout.split_whitespace().find(|word| word.starts_with("s_")).unwrap_or_else(|| panic!("run --detach named no session: {}", run.all())).to_string();
    let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
    let send = |message: Value| (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    send(json!({"type": "session.attach", "session_id": session, "view": "rendered", "cols": 100, "rows": 30}));
    std::thread::sleep(std::time::Duration::from_millis(500));
    send(json!({"type": "input", "session_id": session, "text": "hello"}));
    wait_for("the first prompt never reached the model", std::time::Duration::from_secs(30), || !provider.requests().is_empty());
    let first = provider.requests()[0].to_string();
    let terminal = if ["SSH_CONNECTION", "SSH_TTY"].iter().any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty())) {
        "The operator reaches you through: a terminal over ssh from another machine (in control)"
    } else {
        "The operator reaches you through: a terminal on this machine (in control)"
    };
    assert!(first.contains(terminal), "the model is not told where the operator reaches it: {first}");
    assert!(first.contains("The operator is called Desk One."), "the control failed: the name set at the start is not in the first request");
    assert!(!first.contains("Since your last turn your instructions changed"), "the first prompt was told its instructions changed");
    fixture.write_config(&config("Desk Two"));
    std::fs::create_dir_all(fixture.project().join(".resolute")).unwrap();
    std::fs::write(fixture.project().join(".resolute/project.toml"), "[project]\nname = 'ledger'\nsummary = 'A ledger'\n[[metric]]\nname = 'entries'\nreporter = 'worker'\ntype = 'number'\nsummary = 'Recorded entries'\n").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    send(json!({"type": "input", "session_id": session, "text": "and now"}));
    wait_for("the second prompt never reached the model", std::time::Duration::from_secs(30), || provider.requests().len() >= 2);
    let second = provider.requests()[1].to_string();
    let system = provider.requests()[1]["messages"][0]["content"].as_str().unwrap_or_default().to_string();
    let _ = fixture.cli(&["daemon", "stop"]);
    assert!(system.contains("The operator is called Desk Two.") && !system.contains("The operator is called Desk One."), "a name changed mid-session did not reach the next request's instructions: {system}");
    assert!(second.contains("This folder has a project.toml now (project `ledger`)"), "a project.toml written mid-session was not picked up: {second}");
    assert!(!first.contains("project.toml now"), "the control failed: the first request already spoke of a project");
    assert!(second.contains("Since your last turn your instructions changed.") && second.contains("Now: The operator is called Desk Two."), "the model was not told what changed: {second}");
}

#[test]
fn a_project_definition_there_from_the_start_and_changed_mid_session_is_taken_up_at_the_next_prompt() {
    let provider = FakeProvider::start(vec![Reply::text("First."), Reply::text("Second.")]);
    let fixture = Fixture::new("definition-changed");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    std::fs::create_dir_all(fixture.project().join(".resolute")).unwrap();
    std::fs::write(fixture.project().join(".resolute/project.toml"), "[project]\nname = 'ledger'\nsummary = 'A ledger'\n").unwrap();
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run.stdout.split_whitespace().find(|word| word.starts_with("s_")).unwrap_or_else(|| panic!("run --detach named no session: {}", run.all())).to_string();
    let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
    let send = |message: Value| (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    send(json!({"type": "session.attach", "session_id": session, "view": "rendered", "cols": 100, "rows": 30}));
    std::thread::sleep(std::time::Duration::from_millis(500));
    send(json!({"type": "input", "session_id": session, "text": "hello"}));
    wait_for("the first prompt never reached the model", std::time::Duration::from_secs(30), || !provider.requests().is_empty());
    let first = provider.requests()[0].to_string();
    std::fs::write(fixture.project().join(".resolute/project.toml"), "[project]\nname = 'ledger'\nsummary = 'A ledger'\n[[metric]]\nname = 'entries'\nreporter = 'worker'\ntype = 'number'\nsummary = 'Recorded entries'\n").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    send(json!({"type": "input", "session_id": session, "text": "and now"}));
    wait_for("the second prompt never reached the model", std::time::Duration::from_secs(30), || provider.requests().len() >= 2);
    let second = provider.requests()[1].to_string();
    let _ = fixture.cli(&["daemon", "stop"]);
    assert!(!first.contains("project.toml now") && !first.contains("project.toml changed"), "the control failed: a definition there from the start was announced as new: {first}");
    assert!(
        second.contains("This folder's project.toml changed (project `ledger`)"),
        "a metric declared mid-session in a definition the session already held was never taken up, so every Report waits for a new session: {second}"
    );
}

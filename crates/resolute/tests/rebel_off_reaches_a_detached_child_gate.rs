mod common;

use std::io::Write;

use common::{FakeProvider, Fixture, Reply, events_of};
use serde_json::{Value, json};

fn every_log(fixture: &Fixture) -> Vec<(String, Vec<Value>)> {
    let sessions = fixture.home().join("sessions");
    common::reads::absent_or_list(&sessions)
        .into_iter()
        .map(|entry| (entry.file_name().to_string_lossy().to_string(), common::reads::absent_or_read(&entry.path().join("events.jsonl"))))
        .filter(|(_, text)| !text.is_empty())
        .map(|(id, text)| (id, text.lines().filter(|line| !line.trim().is_empty()).filter_map(|line| serde_json::from_str(line).ok()).collect()))
        .collect()
}

fn the_child(fixture: &Fixture) -> Option<(String, Vec<Value>)> {
    every_log(fixture).into_iter().find(|(_, log)| {
        events_of(log, "session_start").iter().any(|start| start["payload"].get("parent_session").and_then(Value::as_str).is_some())
    })
}

fn wait_for(what: &str, within: std::time::Duration, mut done: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + within;
    while std::time::Instant::now() < deadline {
        if done() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    panic!("{what}");
}

#[derive(Clone, Copy, PartialEq)]
enum Off {
    Kept,
    Typed,
    Keys,
}

fn the_childs_second_write(tag: &str, off: Off) -> (bool, Vec<Value>) {
    let provider = FakeProvider::start_routed_after(
        vec![
            Reply::tool("Spawn", &json!({"goal": "make the \"two\" scratch folders", "wait": false, "canary": {"expected_sec": 120}}).to_string()),
            Reply::text("Started."),
        ],
        "the \\\"two\\\" scratch",
        vec![
            Reply::tool("Bash", &json!({"command": "mkdir scratch-one"}).to_string()),
            Reply::tool("Bash", &json!({"command": "mkdir scratch-two"}).to_string()),
            Reply::text("Child done."),
        ],
        std::time::Duration::from_secs(3),
    );
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run.stdout.split_whitespace().find(|word| word.starts_with("s_")).unwrap_or_else(|| panic!("run --detach named no session: {}", run.all())).to_string();
    let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
    let send = |message: Value| (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    send(json!({"type": "session.attach", "session_id": session, "view": "events"}));
    send(json!({"type": "input", "session_id": session, "text": "/rebel"}));
    std::thread::sleep(std::time::Duration::from_millis(500));
    send(json!({"type": "input", "session_id": session, "text": "REBEL"}));
    std::thread::sleep(std::time::Duration::from_millis(500));
    send(json!({"type": "input", "session_id": session, "text": "make them"}));
    let dump = |fixture: &Fixture| every_log(fixture).into_iter().map(|(id, log)| format!("{id}: {}", log.iter().map(|event| format!("{} {}", event["type"].as_str().unwrap_or(""), event["payload"].to_string().chars().take(160).collect::<String>())).collect::<Vec<_>>().join("\n  "))).collect::<Vec<_>>().join("\n");
    let started = std::time::Instant::now();
    while started.elapsed() < std::time::Duration::from_secs(60) && !the_child(&fixture).is_some_and(|(_, log)| events_of(&log, "tool_result").iter().any(|result| result["payload"]["tool"] == "Bash")) {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    wait_for(&format!("the child never ran its first write:\n{}", dump(&fixture)), std::time::Duration::from_secs(1), || {
        the_child(&fixture).is_some_and(|(_, log)| events_of(&log, "tool_result").iter().any(|result| result["payload"]["tool"] == "Bash"))
    });
    let (child, first) = the_child(&fixture).unwrap();
    assert!(events_of(&first, "perm_request").is_empty(), "the control failed: the child's first write was asked about under its parent's Rebel");
    match off {
        Off::Kept => {}
        Off::Typed => send(json!({"type": "input", "session_id": session, "text": "/rebel off"})),
        Off::Keys => send(json!({"type": "keys", "session_id": session, "bytes": "/rebel off\r".bytes().map(|byte| format!("{byte:02x}")).collect::<String>()})),
    }
    let mut asked = false;
    wait_for("the child's second write neither ran nor was asked about", std::time::Duration::from_secs(60), || {
        let log = every_log(&fixture).into_iter().find(|(id, _)| *id == child).map(|(_, log)| log).unwrap_or_default();
        asked = !events_of(&log, "perm_request").is_empty();
        asked || events_of(&log, "tool_result").iter().filter(|result| result["payload"]["tool"] == "Bash").count() >= 2
    });
    if asked {
        let _ = fixture.cli(&["session", "approve", &child, "no"]);
    }
    let log = every_log(&fixture).into_iter().find(|(id, _)| *id == child).map(|(_, log)| log).unwrap_or_default();
    let _ = fixture.cli(&["daemon", "stop"]);
    (asked, log)
}

#[test]
fn control_a_detached_child_keeps_its_parents_rebel_while_the_parent_keeps_it() {
    let (asked, log) = the_childs_second_write("child-rebel-kept", Off::Kept);
    assert!(!asked, "the control failed: the child's second write was asked about with Rebel still on in its parent: {:?}", events_of(&log, "perm_request"));
}

#[test]
fn turning_rebel_off_in_the_parent_reaches_its_detached_child() {
    let (asked, log) = the_childs_second_write("child-rebel-off", Off::Typed);
    assert!(asked, "the parent turned Rebel Mode off and its detached child's next write still ran unasked: {:?}", events_of(&log, "perm_grant"));
    assert!(
        events_of(&log, "mode_change").iter().any(|change| change["payload"]["action"] == "deactivate" && change["payload"]["operator"].as_str().is_some_and(|said| said.contains("the session that started this one"))),
        "the child's log does not say its Rebel Mode was turned off from its parent: {:?}",
        events_of(&log, "mode_change")
    );
}

#[test]
fn rebel_off_typed_as_keys_in_the_parents_own_terminal_reaches_its_detached_child() {
    let (asked, log) = the_childs_second_write("child-rebel-off-keys", Off::Keys);
    assert!(asked, "Rebel Mode turned off from the parent's own terminal and its detached child's next write still ran unasked: {:?}", events_of(&log, "perm_grant"));
}

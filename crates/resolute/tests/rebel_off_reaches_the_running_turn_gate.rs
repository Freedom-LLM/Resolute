mod common;
#[path = "common/mcp.rs"]
mod mcp;

use std::io::{BufRead, BufReader, Write};

use common::{FakeProvider, Fixture, Reply};
use serde_json::{Value, json};

fn a_force_push() -> Reply {
    Reply::ToolCall {
        name: "Bash".to_string(),
        arguments: json!({"command": "git push --force origin main"}).to_string(),
        tokens_in: 40,
        says: String::new(),
        cost: None,
    }
}

fn hear_until(lines: &mut impl Iterator<Item = std::io::Result<String>>, heard: &mut Vec<String>, done: &dyn Fn(&str) -> bool, within: std::time::Duration) -> bool {
    let deadline = std::time::Instant::now() + within;
    while std::time::Instant::now() < deadline {
        if done("") {
            return true;
        }
        let Some(Ok(line)) = lines.next() else { continue };
        heard.push(line.clone());
        if done(&line) {
            return true;
        }
    }
    false
}

struct Second {
    asked: bool,
    pushes_run: usize,
    heard: Vec<String>,
}

fn the_second_force_push_after(tag: &str, turn_it_off: impl Fn(&dyn Fn(Value), &str, &std::path::Path, &str)) -> Second {
    let provider = FakeProvider::start_holding(vec![a_force_push(), Reply::text("write"), a_force_push(), Reply::text("write"), Reply::text("Done.")], 2, std::time::Duration::from_secs(4));
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n\n[mcp_server]\nenabled = true\n",
        provider.base_url()
    ));
    let generated = fixture.cli_at_terminal(&["mcp", "server", "token", "generate"]);
    let token = generated.stdout.lines().map(str::trim).find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit())).unwrap_or_else(|| panic!("no client token was generated: {}", generated.all())).to_string();
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}", run.all()))
        .to_string();
    let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
    stream.set_read_timeout(Some(std::time::Duration::from_millis(250))).unwrap();
    let send = |message: Value| (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    let mut lines = BufReader::new(&stream).lines();
    let mut heard = Vec::new();
    send(json!({"type": "session.attach", "session_id": session, "view": "events"}));
    send(json!({"type": "input", "session_id": session, "text": "/rebel"}));
    assert!(hear_until(&mut lines, &mut heard, &|line| line.contains("Type REBEL to continue"), std::time::Duration::from_secs(20)), "the control failed: Rebel Mode never asked for its type-back");
    send(json!({"type": "input", "session_id": session, "text": "REBEL"}));
    assert!(hear_until(&mut lines, &mut heard, &|line| line.contains("Patriot"), std::time::Duration::from_secs(20)), "the control failed: Rebel Mode did not turn on");
    send(json!({"type": "input", "session_id": session, "text": "push it"}));
    assert!(hear_until(&mut lines, &mut heard, &|_| provider.requests().len() >= 3, std::time::Duration::from_secs(30)), "the control failed: the first force push never came back to the model");
    let asked_before = heard.iter().any(|line| line.contains("Overwrites remote history"));
    assert!(!asked_before, "the control failed: the first force push was asked about while Rebel Mode was on");
    assert!(heard.iter().any(|line| line.contains("\"rebel_mode_bypass\":true")), "the control failed: the first force push did not run on the bypass");
    turn_it_off(&send, &session, &fixture.home(), &token);
    let asked = hear_until(&mut lines, &mut heard, &|line| line.contains("Overwrites remote history"), std::time::Duration::from_secs(15));
    let _ = fixture.cli(&["daemon", "stop"]);
    let pushes_run = heard.iter().filter(|line| line.contains("\"type\":\"tool_result\"") && line.contains("not a git repository")).count();
    Second { asked, pushes_run, heard }
}

fn was_asked_not_bypassed(second: Second, road: &str) {
    assert!(
        second.asked && second.pushes_run == 1,
        "after Rebel Mode was turned off {road} during the turn, the next force push in that turn ran on the bypass (asked: {}, force pushes run: {}):\n{}",
        second.asked,
        second.pushes_run,
        second.heard.join("\n")
    );
}

#[test]
fn rebel_off_typed_into_the_session_reaches_the_next_call_of_the_running_turn() {
    let second = the_second_force_push_after("rebel-off-typed", |send: &dyn Fn(Value), session: &str, _: &std::path::Path, _: &str| {
        send(json!({"type": "input", "session_id": session, "text": "/rebel off"}));
    });
    was_asked_not_bypassed(second, "by typing `/rebel off`");
}

#[test]
fn rebel_off_from_the_mode_switch_reaches_the_next_call_of_the_running_turn() {
    let second = the_second_force_push_after("rebel-off-switch", |send: &dyn Fn(Value), session: &str, _: &std::path::Path, _: &str| {
        send(json!({"type": "mode.set", "session_id": session, "mode": "rebel", "activate": false}));
    });
    was_asked_not_bypassed(second, "from the mode switch");
}

#[test]
fn rebel_off_from_an_mcp_client_reaches_the_next_call_of_the_running_turn() {
    let second = the_second_force_push_after("rebel-off-mcp", |_: &dyn Fn(Value), session: &str, home: &std::path::Path, token: &str| {
        let mut client = mcp::Client::connect(&home.join("mcp.sock"));
        assert!(client.authenticate(token, "switching-client").get("error").is_none(), "the control failed: the client token was refused");
        client.call("mode.deactivate", json!({"session_id": session, "mode": "rebel"}));
    });
    was_asked_not_bypassed(second, "by an MCP client");
}

#[test]
fn rebel_off_typed_with_extra_slashes_reaches_the_next_call_of_the_running_turn() {
    let second = the_second_force_push_after("rebel-off-slashes", |send: &dyn Fn(Value), session: &str, _: &std::path::Path, _: &str| {
        send(json!({"type": "input", "session_id": session, "text": "///rebel off"}));
    });
    was_asked_not_bypassed(second, "by typing `///rebel off`");
}

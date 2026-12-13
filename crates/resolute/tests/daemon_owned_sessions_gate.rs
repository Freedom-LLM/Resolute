mod common;

use common::{BIN, FakeProvider, Fixture, Reply};
use resolute::daemon::protocol::{ClientMessage, ServerMessage};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[track_caller]
fn wait(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !ready() {
        assert!(Instant::now() < deadline, "the daemon road never reached its measured state");
        std::thread::sleep(Duration::from_millis(20));
    }
}

struct Appliance(std::path::PathBuf);
impl Drop for Appliance {
    fn drop(&mut self) {
        let _ = Command::new(BIN).args(["daemon", "stop"]).env("RESOLUTE_HOME", &self.0)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
}

fn client(fixture: &Fixture) -> resolute::cli::client::Client {
    resolute::cli::client::Client::connect(&fixture.home().join("resolute.sock")).unwrap()
}

fn request(client: &resolute::cli::client::Client, message: ClientMessage) -> serde_json::Value {
    client.request(&message, |frame| match frame {
        ServerMessage::Reply { data } => Some(Ok(data.clone())),
        _ => None,
    }).unwrap()
}

#[test]
fn a_cli_session_starts_the_daemon_and_the_cli_and_page_read_the_same_work() {
    let fixture = Fixture::new("daemon-owned-log");
    let provider = FakeProvider::start(vec![Reply::text("Shared work marker.")]);
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[daemon]\nshutdown_grace_secs = 1\n", provider.base_url()));
    let _appliance = Appliance(fixture.home());
    assert!(!fixture.home().join("resolute.sock").exists());
    let run = fixture.cli_stdin(&["run", "--json", "--no-setup", "record shared work"], "");
    assert_eq!(run.code, Some(0), "{}{}", run.stdout, run.stderr);
    assert!(fixture.home().join("resolute.sock").exists(), "the CLI ran a local session instead of starting the daemon");
    assert!(fixture.home().join("resolute.pid").exists());
    let layout = resolute::storage::Layout::at(fixture.home());
    let rows = resolute::cli::sessions_cmd::scan(&layout);
    let id = rows.last().unwrap().id.clone();
    let first = request(&client(&fixture), ClientMessage::SessionEvents { session_id: id.clone(), from_seq: Some(0) });
    let page = events_from_page(&fixture, &id);
    let again = request(&client(&fixture), ClientMessage::SessionEvents { session_id: id, from_seq: Some(0) });
    assert_eq!(first["events"], page["events"]);
    assert_eq!(first["events"], again["events"]);
    assert!(first.to_string().contains("Shared work marker."));
    assert!(run.stdout.lines().filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok()).any(|event| event.to_string().contains("Shared work marker.")));
}

#[test]
fn an_unbindable_daemon_socket_refuses_without_starting_local_work() {
    let fixture = Fixture::new("daemon-owned-refusal");
    let denied = fixture.project().join("not-a-directory");
    std::fs::write(&denied, "a file").unwrap();
    fixture.write_config(&format!("[daemon]\nsocket_path = \"{}/control.sock\"\n", denied.display()));
    let run = fixture.cli(&["run", "--no-setup", "do not lose this task"]);
    assert_ne!(run.code, Some(0));
    assert!(run.stderr.contains("daemon") && run.stderr.contains("socket") && run.stderr.contains("operator"), "{}{}", run.stdout, run.stderr);
    assert!(resolute::cli::sessions_cmd::scan(&resolute::storage::Layout::at(fixture.home())).is_empty(), "a local session was silently started");
}

#[test]
fn closing_the_starting_terminal_preserves_a_daemon_session_that_can_be_attached() {
    let fixture = Fixture::new("daemon-owned-close");
    fixture.write_config("[daemon]\nshutdown_grace_secs = 1\n");
    let _appliance = Appliance(fixture.home());
    let mut run = common::processes::Owned::adopt(Command::new(BIN).args(["run", "--no-setup"])
        .env("RESOLUTE_HOME", fixture.home()).current_dir(fixture.project())
        .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    wait(|| fixture.home().join("resolute.sock").exists());
    let layout = resolute::storage::Layout::at(fixture.home());
    wait(|| !resolute::cli::sessions_cmd::scan(&layout).is_empty());
    let id = resolute::cli::sessions_cmd::scan(&layout).last().unwrap().id.clone();
    wait(|| {
        let wire = client(&fixture);
        wire.request(&ClientMessage::Status { session_id: id.clone() }, |frame| match frame { ServerMessage::Reply { data } => Some(Ok(data["clients"].as_u64().unwrap_or(0) > 0)), _ => None }).unwrap_or(false)
    });
    wait(|| request(&client(&fixture), ClientMessage::Status { session_id: id.clone() })["state"] == "waiting_user_input");
    drop(run.take_stdin());
    let _ = run.kill();
    let _ = run.wait();
    drop(run);
    wait(|| request(&client(&fixture), ClientMessage::Status { session_id: id.clone() })["clients"] == 0);
    std::thread::sleep(Duration::from_millis(250));
    let wire = client(&fixture);
    let status = request(&wire, ClientMessage::Status { session_id: id.clone() });
    assert_eq!(status["worker_running"], true, "the terminal close ended the daemon worker: {status}");
    assert_ne!(status["state"], "detached", "a live appliance worker was labeled detached: {status}");
    assert!(request(&client(&fixture), ClientMessage::List { all: false }).to_string().contains(&id), "the running session vanished from the daemon list");
    wire.send(&ClientMessage::SessionAttach { session_id: id.clone(), view: resolute::daemon::protocol::View::Events, cols: 80, rows: 24 }).unwrap();
    let accepted = wire.request(&ClientMessage::DaemonStatus, |frame| match frame {
        ServerMessage::Attached { session_id, .. } => Some(Ok(session_id.clone())),
        _ => None,
    }).unwrap();
    assert_eq!(accepted, id);
}

#[test]
fn the_starting_terminal_stops_a_turn_and_a_later_attachment_disconnects() {
    use std::io::Write;
    let fixture = Fixture::new("daemon-owned-interrupt");
    let provider = FakeProvider::start(vec![Reply::tool("Write", &serde_json::json!({"path":"never-written", "content":"denied"}).to_string()), Reply::text("Canceled control.")]);
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[daemon]\nshutdown_grace_secs = 1\n", provider.base_url()));
    let _appliance = Appliance(fixture.home());
    let mut run = common::processes::Owned::adopt(Command::new(BIN).args(["run", "--no-setup", "write the file"])
        .env("RESOLUTE_HOME", fixture.home()).current_dir(fixture.project())
        .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    let mut keys = run.take_stdin().unwrap();
    let layout = resolute::storage::Layout::at(fixture.home());
    wait(|| !resolute::cli::sessions_cmd::scan(&layout).is_empty());
    let id = resolute::cli::sessions_cmd::scan(&layout).last().unwrap().id.clone();
    wait(|| common::reads::absent_or_read(&layout.session_events(&id)).contains("\"perm_request\""));
    wait(|| {
        let status = request(&client(&fixture), ClientMessage::Status { session_id: id.clone() });
        status["clients"].as_u64().unwrap_or(0) > 0 && !status["pending_call_id"].is_null()
    });
    keys.write_all(b"\x03").unwrap(); keys.flush().unwrap();
    wait(|| request(&client(&fixture), ClientMessage::Status { session_id: id.clone() })["pending_call_id"].is_null());
    assert!(!fixture.project().join("never-written").exists());
    assert_eq!(request(&client(&fixture), ClientMessage::Status { session_id: id.clone() })["clients"], 1, "the first Ctrl-C disconnected the starter");
    keys.write_all(b"\x03").unwrap(); keys.flush().unwrap();
    wait(|| request(&client(&fixture), ClientMessage::Status { session_id: id.clone() })["clients"]==0);
    let _ = run.wait();
    let attached = client(&fixture);
    attached.request(&ClientMessage::SessionAttach { session_id: id.clone(), view: resolute::daemon::protocol::View::Rendered, cols:80, rows:24 }, |frame| match frame { ServerMessage::Attached { .. } => Some(Ok(())), _ => None }).unwrap();
    assert_eq!((), ());
    attached.send(&ClientMessage::Keys { session_id: id.clone(), bytes: b"\x03".to_vec(), typed: false }).unwrap();
    wait(|| request(&client(&fixture), ClientMessage::Status { session_id: id.clone() })["clients"]==0);
    let status = request(&client(&fixture), ClientMessage::Status { session_id: id });
    assert!(!status.to_string().contains("killed"), "{status}");
}

#[test]
fn a_cli_agent_wake_is_executed_and_recorded_by_the_daemon() {
    let fixture = Fixture::new("daemon-owned-wake");
    let provider = FakeProvider::start_holding(vec![Reply::text("Wake stayed in the appliance.")], 0, Duration::from_secs(3));
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[daemon]\nshutdown_grace_secs = 1\n", provider.base_url()));
    let _appliance = Appliance(fixture.home());
    let package = fixture.root.join("agent-package"); std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("resolute.toml"), "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Checks a wake\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"researcher\"\npersona = \"Check the work.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n").unwrap();
    assert!(fixture.cli(&["agent", "install", package.to_str().unwrap()]).ok);
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);
    let wake = common::processes::Owned::adopt(Command::new(BIN).args(["agent", "wake", "scout", "--about", "measure daemon ownership"])
        .env("RESOLUTE_HOME", fixture.home()).current_dir(fixture.project()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
    wait(|| fixture.home().join("resolute.sock").exists());
    wait(|| !provider.requests().is_empty());
    let layout = resolute::storage::Layout::at(fixture.home());
    let id = resolute::cli::sessions_cmd::scan(&layout).last().unwrap().id.clone();
    let live = request(&client(&fixture), ClientMessage::List { all: false });
    assert!(live.to_string().contains(&id), "the daemon did not register its live wake: {live}");
    let watcher = client(&fixture);
    watcher.request(&ClientMessage::SessionAttach { session_id:id.clone(), view:resolute::daemon::protocol::View::Events, cols:80, rows:24 }, |frame| match frame { ServerMessage::Attached {..} => Some(Ok(())), _ => None }).unwrap();
    let done = wake.output().unwrap();
    assert!(done.status.success(), "{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
    let listed = request(&client(&fixture), ClientMessage::List { all: true });
    assert!(listed.to_string().contains(&id), "the daemon lost its completed wake: {listed}");
    assert!(std::fs::read_to_string(layout.session_events(&id)).unwrap().contains("Wake stayed in the appliance."));
}

fn events_from_page(fixture: &Fixture, id: &str) -> serde_json::Value {
    use std::io::{Read, Write};
    let dashboard = request(&client(fixture), ClientMessage::Dashboard);
    let (url, launch) = dashboard["url"].as_str().unwrap().split_once("#t=").unwrap();
    let address = url.strip_prefix("http://").unwrap().trim_end_matches('/');
    let post = |path: &str, token: &str, value: serde_json::Value| {
        let body = value.to_string();
        let mut wire = std::net::TcpStream::connect(address).unwrap();
        wire.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(wire, "POST {path} HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\nX-Resolute-Token: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        use std::io::BufRead;
        let mut reader = std::io::BufReader::new(wire);
        let mut status = String::new(); reader.read_line(&mut status).unwrap();
        assert!(status.starts_with("HTTP/1.1 200"), "{status}");
        let mut length = None;
        loop {
            let mut line = String::new(); reader.read_line(&mut line).unwrap();
            if line == "\r\n" { break; }
            if let Some((key, value)) = line.split_once(':')
                && key.eq_ignore_ascii_case("content-length") { length = Some(value.trim().parse::<usize>().unwrap()); }
        }
        let mut answer = vec![0; length.unwrap()]; reader.read_exact(&mut answer).unwrap();
        serde_json::from_slice::<serde_json::Value>(&answer).unwrap()
    };
    let hello = post("/api/hello", "", serde_json::json!({"launch":launch}));
    common::dashboard_password::unlock(address, address, &hello);
    let token = hello["token"].as_str().unwrap();
    post("/api/call", token, ClientMessage::SessionAttach { session_id:id.into(), view:resolute::daemon::protocol::View::Events, cols:80, rows:24 }.to_json());
    let response = post("/api/call", token, ClientMessage::SessionEvents { session_id:id.into(), from_seq:Some(0) }.to_json());
    let data = response["messages"].as_array().unwrap().iter().find_map(|message| message.get("data")).unwrap().clone();
    post("/api/bye", token, serde_json::json!({}));
    data
}

#[test]
fn a_piped_permission_answer_reaches_the_daemon_and_eof_refuses_an_unanswered_call() {
    for (tag, answer, written) in [("pipe-allow", "y\n", true), ("pipe-deny", "n\n", false), ("pipe-eof", "", false), ("pipe-late-eof", "", false)] {
        let fixture = Fixture::new(tag);
        let provider = FakeProvider::start_holding(vec![Reply::tool("Write", "{\"path\":\"permission-marker\",\"content\":\"allowed\"}"), Reply::text("Turn completed.")], 0, Duration::from_millis(350));
        fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[daemon]\nshutdown_grace_secs = 1\n", provider.base_url()));
        let _appliance = Appliance(fixture.home());
        let run = if tag == "pipe-late-eof" {
            let mut child = common::processes::Owned::adopt(Command::new(BIN).args(["run", "--no-setup", "--answers-on-stdin", "write the marker"])
                .env("RESOLUTE_HOME", fixture.home()).current_dir(fixture.project()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
            let keyboard = child.take_stdin().unwrap();
            let layout = resolute::storage::Layout::at(fixture.home());
            wait(|| !resolute::cli::sessions_cmd::scan(&layout).is_empty());
            let id = resolute::cli::sessions_cmd::scan(&layout).last().unwrap().id.clone();
            wait(|| common::reads::absent_or_read(&layout.session_events(&id)).contains("\"perm_request\""));
            std::thread::sleep(Duration::from_millis(150));
            drop(keyboard);
            let output = child.output().unwrap();
            common::Run { stdout: String::from_utf8_lossy(&output.stdout).into_owned(), stderr: String::from_utf8_lossy(&output.stderr).into_owned(), ok: output.status.success(), code: output.status.code() }
        } else { fixture.cli_stdin(&["run", "--no-setup", "write the marker"], answer) };
        assert_eq!(run.code, Some(0), "{}{}", run.stdout, run.stderr);
        assert_eq!(fixture.project().join("permission-marker").exists(), written, "the pipe answer was not used for its permission: {}{}", run.stdout, run.stderr);
        let events = fixture.events();
        assert_eq!(events.iter().filter(|event| event["type"] == "user_msg").count(), 1, "an answer became a second task: {events:?}");
        assert!(events.iter().any(|event| event["type"] == "perm_request"));
        assert!(fixture.home().join("resolute.pid").exists());
    }
}

#[test]
fn stopping_a_model_turn_in_the_starting_terminal_allows_the_next_turn() {
    use std::io::Write;
    let fixture = Fixture::new("starter-next-turn");
    let provider = FakeProvider::start_holding(vec![Reply::text("Interrupted reply."), Reply::text("Next turn survived.")], 0, Duration::from_secs(3));
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[daemon]\nshutdown_grace_secs = 1\n", provider.base_url()));
    let _appliance = Appliance(fixture.home());
    let mut run = common::processes::Owned::adopt(Command::new(BIN).args(["run", "--no-setup", "first turn"])
        .env("RESOLUTE_HOME", fixture.home()).current_dir(fixture.project())
        .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    let mut keys = run.take_stdin().unwrap();
    wait(|| !provider.requests().is_empty());
    let layout = resolute::storage::Layout::at(fixture.home());
    let id = resolute::cli::sessions_cmd::scan(&layout).last().unwrap().id.clone();
    wait(|| request(&client(&fixture), ClientMessage::Status { session_id: id.clone() })["clients"] == 1);
    keys.write_all(b"\x03").unwrap(); keys.flush().unwrap();
    wait(|| request(&client(&fixture), ClientMessage::Status { session_id: id.clone() })["state"] == "waiting_user_input");
    assert_eq!(request(&client(&fixture), ClientMessage::Status { session_id: id.clone() })["clients"], 1);
    keys.write_all(b"second turn\n").unwrap(); keys.flush().unwrap();
    wait(|| common::reads::absent_or_read(&layout.session_events(&id)).contains("Next turn survived."));
    let status = |id: &str| client(&fixture).request(&ClientMessage::Status { session_id: id.to_string() }, |frame| match frame {
        ServerMessage::Reply { data } => Some(Ok(data.clone())),
        _ => None,
    });
    wait(|| status(&id).is_ok_and(|row| row["state"] == "waiting_user_input"));
    keys.write_all(b"\x03").unwrap(); keys.flush().unwrap();
    wait(|| match status(&id) {
        Ok(row) => row["clients"] == 0,
        Err(why) => panic!("the session ended when its starting terminal disconnected at an idle prompt, where it is left in the daemon: {why}"),
    });
    let _ = run.wait();
}

#[test]
fn terminating_an_agent_kills_its_session_in_the_daemon_at_once() {
    let fixture = Fixture::new("daemon-owned-terminate");
    let provider = FakeProvider::start_holding(vec![Reply::text("This answer arrives after the agent was terminated.")], 0, Duration::from_secs(60));
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[daemon]\nshutdown_grace_secs = 1\n", provider.base_url()));
    let _appliance = Appliance(fixture.home());
    let package = fixture.root.join("agent-package"); std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("resolute.toml"), "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Checks a terminate\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"researcher\"\npersona = \"Check the work.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n").unwrap();
    assert!(fixture.cli(&["agent", "install", package.to_str().unwrap()]).ok);
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);
    let wake = common::processes::Owned::adopt(Command::new(BIN).args(["agent", "wake", "scout", "--about", "a long piece of work"])
        .env("RESOLUTE_HOME", fixture.home()).current_dir(fixture.project()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
    wait(|| !provider.requests().is_empty());
    let layout = resolute::storage::Layout::at(fixture.home());
    let id = resolute::cli::sessions_cmd::scan(&layout).last().unwrap().id.clone();
    assert!(request(&client(&fixture), ClientMessage::List { all: false }).to_string().contains(&id), "the control: the agent's session is not live in the daemon");

    let begun = Instant::now();
    let terminated = fixture.cli(&["agent", "terminate", "scout"]);
    println!("$ resolute agent terminate scout\n{}", terminated.all());
    assert!(terminated.ok, "{}", terminated.all());
    assert!(terminated.all().contains(&format!("Killed 1 session(s) of `scout`: {id}")), "terminate did not kill the agent's open session: {}", terminated.all());
    wait(|| resolute::cli::sessions_cmd::scan(&layout).iter().any(|row| row.id == id && row.state.is_terminal()));
    let settled = resolute::cli::sessions_cmd::scan(&layout).into_iter().find(|row| row.id == id).unwrap().state;
    assert_eq!(settled, resolute::session::state::State::Killed, "the terminated agent's session did not end as killed");
    let took = begun.elapsed();
    println!("session settled {took:?} after terminate, while its model call was held for 60 s");
    assert!(took < Duration::from_secs(30), "the session ran on until its held model call returned: {took:?}");
    let events = std::fs::read_to_string(layout.session_events(&id)).unwrap();
    assert!(!events.contains("This answer arrives after the agent was terminated."), "the terminated session took its next answer");
    let said = wake.output().unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&said.stdout), String::from_utf8_lossy(&said.stderr));
    println!("the waiting wake said: {said}");
    assert!(said.contains("killed by the operator"), "the command that woke the agent was not told it was killed: {said}");
}

#[test]
fn a_woken_agent_killed_after_it_spoke_is_not_reported_as_having_answered() {
    let fixture = Fixture::new("daemon-owned-killed-after-speaking");
    let provider = FakeProvider::start_holding(
        vec![
            Reply::tool_saying("Let me look at the notes first.", "Read", r#"{"path":"notes.txt"}"#),
            Reply::text("This answer arrives after the session was killed."),
        ],
        1,
        Duration::from_secs(60),
    );
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[daemon]\nshutdown_grace_secs = 1\n", provider.base_url()));
    let _appliance = Appliance(fixture.home());
    let package = fixture.root.join("agent-package"); std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("resolute.toml"), "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Checks a kill mid-task\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"researcher\"\npersona = \"Check the work.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n").unwrap();
    assert!(fixture.cli(&["agent", "install", package.to_str().unwrap()]).ok);
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);
    let wake = common::processes::Owned::adopt(Command::new(BIN).args(["agent", "wake", "scout", "--about", "a piece of work"])
        .env("RESOLUTE_HOME", fixture.home()).current_dir(fixture.project()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
    wait(|| provider.requests().len() >= 2);
    let layout = resolute::storage::Layout::at(fixture.home());
    let id = resolute::cli::sessions_cmd::scan(&layout).last().unwrap().id.clone();
    assert!(
        std::fs::read_to_string(layout.session_events(&id)).unwrap().contains("Let me look at the notes first."),
        "control: the agent did not say anything before it was killed, so this proves nothing"
    );
    let killed = fixture.cli(&["kill", &id, "--reason", "stopped mid-task"]);
    assert!(killed.ok, "{}", killed.all());
    let ran = wake.output().unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&ran.stdout), String::from_utf8_lossy(&ran.stderr));
    println!("the waiting wake said: {said}");
    assert!(
        !ran.status.success() && said.contains("did not answer") && !said.contains("woke and worked it"),
        "a session killed mid-task was reported as having worked: {said}"
    );
    assert!(said.contains("killed by the operator"), "the command that woke the agent was not told it was killed: {said}");
}

#[test]
fn a_woken_agent_whose_next_model_call_failed_after_it_spoke_is_not_reported_as_having_worked() {
    let fixture = Fixture::new("daemon-owned-failed-after-speaking");
    let provider = FakeProvider::start(vec![
        Reply::tool_saying("Looking at the notes first.", "Read", r#"{"path":"notes.txt"}"#),
        Reply::failure(400, "{\"error\": {\"message\": \"this request cannot be served\"}}"),
    ]);
    fixture.write_config(&format!("model_max_retries = 0\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[daemon]\nshutdown_grace_secs = 1\n", provider.base_url()));
    let _appliance = Appliance(fixture.home());
    let package = fixture.root.join("agent-package"); std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("resolute.toml"), "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Checks a failed call mid-task\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"researcher\"\npersona = \"Check the work.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n").unwrap();
    assert!(fixture.cli(&["agent", "install", package.to_str().unwrap()]).ok);
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);
    let woke = fixture.cli(&["agent", "wake", "scout", "--about", "a piece of work"]);
    let said = woke.all();
    println!("{said}");
    assert_eq!(provider.requests().len(), 2, "control: the agent did not speak and then call the model again, so this proves nothing");
    assert!(
        !woke.ok && said.contains("did not answer") && !said.contains("woke and worked it"),
        "a wake whose model call failed after the agent spoke was reported as having worked: {said}"
    );
}

#[test]
fn an_agent_session_started_through_the_daemon_counts_against_the_agents_own_limit() {
    let fixture = Fixture::new("daemon-owned-agent-cap");
    let provider = FakeProvider::start(vec![Reply::text("Ready.")]);
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[dashboard]\nenabled = false\n[daemon]\nshutdown_grace_secs = 1\n", provider.base_url()));
    let _appliance = Appliance(fixture.home());
    let package = fixture.root.join("agent-package"); std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("resolute.toml"), "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Holds one session\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"researcher\"\npersona = \"Check the work.\"\n[runtime]\nmax_concurrent_sessions = 1\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n").unwrap();
    assert!(fixture.cli(&["agent", "install", package.to_str().unwrap()]).ok);
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);
    let granted = fixture.cli(&["agent", "access", "grant", "scout", "--projects", fixture.project().to_str().unwrap()]);
    assert!(granted.ok, "{}", granted.all());
    let _daemon = fixture.start_daemon();
    wait(|| fixture.home().join("resolute.sock").exists());
    let start = |agent: Option<&str>| {
        client(&fixture).request(
            &ClientMessage::SessionStart {
                project_path: fixture.project().display().to_string(),
                model: String::new(),
                detach: true,
                task: None,
                asked: resolute::daemon::protocol::Asked { agent: agent.map(str::to_string), ..Default::default() },
                resume: None,
            },
            |frame| match frame {
                ServerMessage::Reply { data } => Some(Ok(data["session_id"].as_str().unwrap_or_default().to_string())),
                ServerMessage::Error { message } => Some(Err(message.clone())),
                _ => None,
            },
        )
    };
    let first = start(Some("scout"));
    assert!(first.is_ok(), "the control: the agent's first session did not start: {first:?}");
    let second = start(Some("scout"));
    println!("second session of scout: {second:?}");
    assert!(second.as_ref().is_err_and(|why| why.contains("max_concurrent_sessions")), "a second session of an agent whose limit is one started: {second:?}");
    let plain = start(None);
    assert!(plain.is_ok(), "the control: a session with no agent was refused: {plain:?}");
}

#[test]
fn terminating_an_agent_stops_the_tool_its_woken_session_is_running() {
    let marker = format!("sleep 3{}", std::process::id() % 1000 + 1000);
    let fixture = Fixture::new("daemon-owned-terminate-tool");
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &serde_json::json!({"command": &marker}).to_string()),
        Reply::text("The tool finished."),
    ]);
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[daemon]\nshutdown_grace_secs = 1\n\n[[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n", provider.base_url()));
    let _appliance = Appliance(fixture.home());
    let package = fixture.root.join("agent-package"); std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("resolute.toml"), "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Runs a long tool\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"researcher\"\npersona = \"Check the work.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n").unwrap();
    assert!(fixture.cli(&["agent", "install", package.to_str().unwrap()]).ok);
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);
    let wake = common::processes::Owned::adopt(Command::new(BIN).args(["agent", "wake", "scout", "--about", "a long tool"])
        .env("RESOLUTE_HOME", fixture.home()).current_dir(fixture.project()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
    let layout = resolute::storage::Layout::at(fixture.home());
    wait(|| resolute::cli::sessions_cmd::scan(&layout).iter().any(|row| common::reads::absent_or_read(&layout.session_events(&row.id)).contains("\"perm_request\"")));
    let id = resolute::cli::sessions_cmd::scan(&layout).into_iter().find(|row| row.agent.as_deref() == Some("scout")).unwrap().id;
    let approver = client(&fixture);
    approver.request(&ClientMessage::SessionAttach { session_id: id.clone(), view: resolute::daemon::protocol::View::Events, cols: 80, rows: 24 }, |frame| match frame { ServerMessage::Attached { .. } => Some(Ok(())), _ => None }).unwrap();
    wait(|| client(&fixture).request(&ClientMessage::Status { session_id: id.clone() }, |frame| match frame { ServerMessage::Reply { data } => Some(Ok(data["pending_call_id"].as_str().is_some_and(|id| id.strip_prefix("call_1").is_some_and(|rest| rest.starts_with(":question:"))))), _ => None }).unwrap());
    let raw_call = fixture.cli(&["session", "approve", &id, "yes", "--call", "call_1"]);
    assert!(!raw_call.ok, "a model call id was substituted for the issued question id");
    let question_id = client(&fixture).request(&ClientMessage::Status { session_id: id.clone() }, |frame| match frame { ServerMessage::Reply { data } => Some(Ok(data["pending_call_id"].as_str().unwrap().to_string())), _ => None }).unwrap();
    approver.request(&ClientMessage::PermDecide { session_id: id.clone(), call_id: question_id, answer: resolute::daemon::protocol::Answer::Once, typed: None, reason: None }, |frame| match frame { ServerMessage::Reply { data } => Some(Ok(data["decided"] == "once")), ServerMessage::Error { message } => Some(Err(message.clone())), _ => None }).unwrap();
    let owner = std::fs::read_to_string("/proc/self/status").unwrap().lines().find_map(|line| line.strip_prefix("Uid:")).and_then(|ids| ids.split_whitespace().next()).unwrap().to_string();
    let exact = format!("^{marker}$");
    let tools = || -> Vec<String> {
        std::process::Command::new("pgrep").args(["-u", &owner, "-f", &exact]).output()
            .map(|out| String::from_utf8_lossy(&out.stdout).split_whitespace().map(str::to_string).collect()).unwrap_or_default()
    };
    let running = || !tools().is_empty();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !running() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(50)); }
    if !running() {
        let layout = resolute::storage::Layout::at(fixture.home());
        let logged: String = resolute::cli::sessions_cmd::scan(&layout).iter().map(|row| common::reads::absent_or_read(&layout.session_events(&row.id))).collect();
        panic!("the control: the woken session's tool never started:\n{logged}");
    }
    let terminated = fixture.cli(&["agent", "terminate", "scout"]);
    println!("{}", terminated.all());
    let deadline = Instant::now() + Duration::from_secs(15);
    while running() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(100)); }
    let survived = running();
    if survived { for pid in tools() { let _ = std::process::Command::new("kill").arg(&pid).status(); } }
    let _ = wake.output();
    assert!(!survived, "the woken session was killed and the tool it was running went on");
}

#[test]
fn session_start_and_directory_check_refuse_protected_workspaces_only_with_the_sandbox_on() {
    let mut failures = Vec::new();
    for sandbox in [true, false] {
        let fixture = Fixture::new(&format!("daemon-workspace-{sandbox}"));
        let provider = FakeProvider::start(vec![Reply::text("Workspace control.")]);
        fixture.write_config(&format!("sandbox = {sandbox}\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[dashboard]\nenabled = false\n[daemon]\nshutdown_grace_secs = 1\n", provider.base_url()));
        let _appliance = Appliance(fixture.home());
        let user_home = fixture.root.display().to_string();
        let _daemon = fixture.start_daemon_with(&[("HOME", &user_home)]);
        let inside = fixture.home().join("sessions");
        std::fs::create_dir_all(&inside).unwrap();
        let own = fixture.home().join("agent-folders/scout/work");
        std::fs::create_dir_all(&own).unwrap();
        for project in [&fixture.project(), &own, &fixture.root, &fixture.home(), &inside] {
            let protected = project == &fixture.root || project == &fixture.home() || project == &inside;
            let should_refuse = sandbox && protected;
            let started = client(&fixture).request(&ClientMessage::SessionStart {
                project_path: project.display().to_string(), model: String::new(), detach: true,
                task: None, asked: Default::default(), resume: None,
            }, |frame| match frame {
                ServerMessage::Reply { data } => Some(Ok(data.clone())),
                ServerMessage::Error { message } => Some(Err(message.clone())),
                _ => None,
            });
            eprintln!("session start: sandbox={sandbox} folder={} refused={}", project.display(), started.is_err());
            if started.is_err() != should_refuse { failures.push(format!("sandbox={sandbox} start {}: {started:?}", project.display())); }
            if let Err(why) = &started {
                assert!(why.contains("Start Resolute in the folder the work lives in"), "{why}");
            }
            let checked = client(&fixture).request(&ClientMessage::CheckDirectory { path: project.display().to_string() }, |frame| match frame {
                ServerMessage::Reply { data } => Some(Ok(data.clone())),
                ServerMessage::Error { message } => Some(Err(message.clone())),
                _ => None,
            });
            if checked.is_err() != should_refuse { failures.push(format!("sandbox={sandbox} directory {}: {checked:?}", project.display())); }
            match checked {
                Err(why) => assert!(why.contains("Start Resolute in the folder the work lives in"), "{why}"),
                Ok(data) => assert_eq!(data["writable"], true, "directory check control: {data}"),
            }
        }
        let output = common::processes::Owned::adopt(Command::new(BIN).args(["run", "--detach", "--no-setup", "say hi"])
            .env("HOME", &fixture.root).env("RESOLUTE_HOME", fixture.home()).current_dir(&fixture.root)
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()).output().unwrap();
        if output.status.success() == sandbox { failures.push(format!("sandbox={sandbox} detached CLI: {}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))); }
        if sandbox && !output.status.success() {
            assert!(String::from_utf8_lossy(&output.stderr).contains("Start Resolute in the folder the work lives in"));
        }
    }
    assert!(failures.is_empty(), "workspace boundaries failed: {failures:?}");
}

#[test]
fn a_resume_typed_at_home_runs_in_its_recorded_project() {
    let fixture = Fixture::new("resume-at-home");
    let provider = FakeProvider::start(vec![Reply::text("Resumed in the project.")]);
    fixture.write_config(&format!("model_max_retries = 0\nsandbox = true\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[dashboard]\nenabled = false\n[daemon]\nshutdown_grace_secs = 1\n", provider.base_url()));
    let mut daemon = fixture.start_daemon();
    let started = request(&client(&fixture), ClientMessage::SessionStart { project_path:fixture.project().display().to_string(), model:String::new(), detach:true, task:None, asked:Default::default(), resume:None });
    let id = started["session_id"].as_str().unwrap().to_string();
    wait(|| request(&client(&fixture), ClientMessage::Status { session_id:id.clone() })["state"] == "waiting_user_input");
    fixture.stop_daemon();
    assert!(daemon.wait().unwrap().success());
    let layout = resolute::storage::Layout::at(fixture.home());
    assert_eq!(resolute::session::Meta::read(&layout, &id).unwrap().state, resolute::session::state::State::Detached);
    let home = fixture.root.display().to_string();
    let _daemon = fixture.start_daemon_with(&[("HOME", &home)]);
    let resumed = common::processes::Owned::adopt(Command::new(BIN).args(["resume", &id, "--detach", "continue the project"])
        .current_dir(&fixture.root).env("HOME", &fixture.root).env("RESOLUTE_HOME", fixture.home()).env("NO_COLOR", "1")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()).output().unwrap();
    assert!(resumed.status.success(), "resume typed at home was refused: {}", String::from_utf8_lossy(&resumed.stderr));
    assert_eq!(String::from_utf8_lossy(&resumed.stdout).lines().next(), Some(id.as_str()));
    assert_eq!(std::path::PathBuf::from(resolute::session::Meta::read(&layout, &id).unwrap().project_path), fixture.project());
    wait(|| std::fs::read_to_string(layout.session_events(&id)).unwrap().contains("Resumed in the project."));
}

#[test]
fn an_agent_started_at_home_uses_its_own_work_folder() {
    let fixture = Fixture::new("agent-start-location");
    fixture.write_config("sandbox = true\n[dashboard]\nenabled = false\n[daemon]\nshutdown_grace_secs = 1\n");
    let package = fixture.root.join("agent-package");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("resolute.toml"), "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Checks its work folder\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"researcher\"\npersona = \"Check the work.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n").unwrap();
    assert!(fixture.cli(&["agent", "install", package.to_str().unwrap()]).ok);
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);
    let home = fixture.root.display().to_string();
    let _daemon = fixture.start_daemon_with(&[("HOME", &home)]);
    let started = client(&fixture).request(&ClientMessage::SessionStart {
        project_path: home, model: String::new(), detach: true, task: None,
        asked: resolute::daemon::protocol::Asked { agent: Some("scout".into()), ..Default::default() }, resume: None,
    }, |frame| match frame { ServerMessage::Reply { data } => Some(Ok(data.clone())), ServerMessage::Error { message } => Some(Err(message.clone())), _ => None });
    assert!(started.is_ok(), "the caller's home was checked before the agent chose its own folder: {started:?}");
    let id = started.unwrap()["session_id"].as_str().unwrap().to_string();
    let layout = resolute::storage::Layout::at(fixture.home());
    let meta = resolute::session::Meta::read(&layout, &id).unwrap();
    assert_eq!(std::path::PathBuf::from(meta.project_path), fixture.home().join("agent-folders/scout"));
}

#[test]
fn a_failed_session_receives_no_input_after_its_end_on_any_daemon_road() {
    let fixture = Fixture::new("failed-input-roads");
    let provider = FakeProvider::start(vec![Reply::failure(200, "data: {not a readable model reply\n\n"), Reply::text("A new coordinator works.")]);
    fixture.write_config(&format!("model_max_retries = 0\nsandbox = true\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[dashboard]\nenabled = false\n[daemon]\nshutdown_grace_secs = 1\n", provider.base_url()));
    let _daemon = fixture.start_daemon();
    let wire = client(&fixture);
    let started = request(&wire, ClientMessage::SessionStart { project_path: fixture.project().display().to_string(), model: String::new(), detach: false, task: Some("measure an unreadable reply".into()), asked: Default::default(), resume: None });
    let id = started["session_id"].as_str().unwrap().to_string();
    let layout = resolute::storage::Layout::at(fixture.home());
    let path = layout.session_events(&id);
    wait(|| request(&client(&fixture), ClientMessage::Status { session_id:id.clone() })["state"] == "failed" && common::reads::absent_or_read(&path).contains("session_end"));
    let before = std::fs::read(&path).unwrap();
    assert!(String::from_utf8_lossy(&before).contains("session_end"), "the fake never ended its session");
    let mut failures = Vec::new();
    wire.send(&ClientMessage::Input { input_id: None, session_id:id.clone(), text:"late attached input".into() }).unwrap();
    let input = wire.request(&ClientMessage::DaemonStatus, |frame| match frame { ServerMessage::Reply {..} => Some(Ok(None)), _ => None }).unwrap_or_else(Some);
    if !input.as_ref().is_some_and(|why| why.contains("has ended") && why.contains("new")) { failures.push(format!("attached input did not name the ended session and remedy: {input:?}")); }
    let mode = client(&fixture).request(&ClientMessage::ModeSet { session_id:id.clone(), mode:"deep-reasoning".into(), activate:true }, |frame| match frame { ServerMessage::Reply {..} => Some(Ok(String::new())), _ => None }).unwrap_or_else(|why| why);
    if !mode.contains("has ended") || !mode.contains("new") { failures.push(format!("mode road: {mode}")); }
    let resumed = client(&fixture).request(&ClientMessage::SessionStart { project_path:fixture.project().display().to_string(), model:String::new(), detach:true, task:Some("late start task".into()), asked:Default::default(), resume:Some(id.clone()) }, |frame| match frame { ServerMessage::Reply {..} => Some(Ok(None)), _ => None }).unwrap_or_else(Some);
    if resumed.is_none() { failures.push("session.start handed a task to its ended session".into()); }
    let created = request(&client(&fixture), ClientMessage::ProjectCreate { name:None, path:Some(fixture.project().display().to_string()), template:"none".into() });
    assert!(created.is_object());
    resolute::projects::set_coordinator(&fixture.home(), &fixture.project(), &id).unwrap();
    let asked = request(&client(&fixture), ClientMessage::ProjectAsk { project_path:fixture.project().display().to_string(), text:"ask after failure".into() });
    if asked["session_id"] == id || asked["started"] != true { failures.push(format!("project ask reused its ended coordinator: {asked}")); }
    std::thread::sleep(Duration::from_millis(100));
    if std::fs::read(&path).unwrap() != before { failures.push("an input road wrote after session_end".into()); }
    assert!(failures.is_empty(), "ended-session roads failed: {failures:?}");
}

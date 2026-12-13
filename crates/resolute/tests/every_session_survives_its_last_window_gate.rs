mod common;

use common::Fixture;
use resolute::daemon::protocol::{ClientMessage, ServerMessage};
use std::time::{Duration, Instant};

#[track_caller]
fn wait(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !ready() {
        assert!(Instant::now() < deadline, "the daemon road never reached its measured state");
        std::thread::sleep(Duration::from_millis(20));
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
fn every_start_keeps_a_worker_after_its_last_attachment_leaves() {
    use resolute::daemon::protocol::{Asked, View};
    for detach in [false, true] {
        let fixture = Fixture::new(if detach { "live-detached-start" } else { "live-client-start" });
        fixture.write_config("[dashboard]\nenabled = false\n[daemon]\nshutdown_grace_secs = 1\n");
        let _daemon = fixture.start_daemon();
        let wire = client(&fixture);
        let start = request(&wire, ClientMessage::SessionStart {
            project_path: fixture.project().display().to_string(), model: String::new(),
            detach, task: None, asked: Asked::default(), resume: None,
        });
        let id = start["session_id"].as_str().unwrap().to_string();
        let wire = if detach { drop(wire); client(&fixture) } else { wire };
        if detach {
            wire.request(&ClientMessage::SessionAttach { session_id: id.clone(), view: View::Rendered, cols: 80, rows: 24 }, |frame| match frame {
                ServerMessage::Attached { .. } => Some(Ok(())), _ => None,
            }).unwrap();
        }
        wait(|| request(&client(&fixture), ClientMessage::Status { session_id: id.clone() })["state"] == "waiting_user_input");
        drop(wire);
        wait(|| request(&client(&fixture), ClientMessage::Status { session_id: id.clone() })["clients"] == 0);
        std::thread::sleep(Duration::from_millis(300));
        let status = request(&client(&fixture), ClientMessage::Status { session_id: id.clone() });
        assert_eq!(status["worker_running"], true, "{status}");
        assert_eq!(status["state"], "waiting_user_input", "{status}");
        assert!(request(&client(&fixture), ClientMessage::List { all: false }).to_string().contains(&id));
        let again = client(&fixture);
        again.request(&ClientMessage::SessionAttach { session_id: id.clone(), view: View::Rendered, cols: 80, rows: 24 }, |frame| match frame {
            ServerMessage::Attached { .. } => Some(Ok(())), _ => None,
        }).unwrap();
        assert_eq!(request(&client(&fixture), ClientMessage::Status { session_id: id.clone() })["worker_running"], true);
        fixture.cli(&["kill", &id]);
    }
}

#[path = "common/mcp.rs"]
mod mcp;

#[test]
fn an_mcp_started_session_survives_its_clients_disconnect() {
    let fixture = Fixture::new("live-mcp-start");
    fixture.write_config("[mcp_server]\nenabled = true\n[dashboard]\nenabled = false\n[daemon]\nshutdown_grace_secs = 1\n");
    let token = fixture.cli_at_terminal(&["mcp", "server", "token", "generate"]);
    assert!(token.ok, "{}", token.all());
    let token = token.stdout.lines().map(str::trim).find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit())).unwrap();
    let _daemon = fixture.start_daemon();
    wait(|| fixture.home().join("mcp.sock").exists());
    let mut wire = mcp::Client::connect(&fixture.home().join("mcp.sock"));
    assert!(wire.authenticate(token, "live-client").get("error").is_none());
    let started = wire.call("session.start", serde_json::json!({"project_path": fixture.project().display().to_string()}));
    let id = started["result"]["session_id"].as_str().unwrap().to_string();
    let attached = wire.call("session.attach", serde_json::json!({"session_id": id}));
    assert!(attached.get("error").is_none(), "{attached}");
    wait(|| request(&client(&fixture), ClientMessage::Status { session_id: id.clone() })["state"] == "waiting_user_input");
    drop(wire);
    wait(|| request(&client(&fixture), ClientMessage::Status { session_id: id.clone() })["clients"] == 0);
    std::thread::sleep(Duration::from_millis(300));
    let status = request(&client(&fixture), ClientMessage::Status { session_id: id.clone() });
    assert_eq!(status["worker_running"], true, "{status}");
    assert_eq!(status["state"], "waiting_user_input", "{status}");
    let again = client(&fixture);
    again.request(&ClientMessage::SessionAttach { session_id: id.clone(), view: resolute::daemon::protocol::View::Rendered, cols: 80, rows: 24 }, |frame| match frame {
        ServerMessage::Attached { .. } => Some(Ok(())), _ => None,
    }).unwrap();
    fixture.cli(&["kill", &id]);
}

fn post(address: &str, path: &str, token: &str, body: serde_json::Value) -> serde_json::Value {
    use std::io::{Read, Write};
    let body = body.to_string();
    let mut wire = std::net::TcpStream::connect(address).unwrap();
    wire.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    write!(wire, "POST {path} HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\nX-Resolute-Token: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    let mut answer = String::new(); wire.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    serde_json::from_str(answer.split_once("\r\n\r\n").unwrap().1).unwrap()
}

#[test]
fn a_page_started_session_survives_the_page_closing() {
    let fixture = Fixture::new("live-page-start");
    fixture.write_config("[daemon]\nshutdown_grace_secs = 1\n");
    let _daemon = fixture.start_daemon();
    let dashboard = request(&client(&fixture), ClientMessage::Dashboard);
    let (url, launch) = dashboard["url"].as_str().unwrap().split_once("#t=").unwrap();
    let address = url.strip_prefix("http://").unwrap().trim_end_matches('/');
    let hello = post(address, "/api/hello", "", serde_json::json!({"launch": launch}));
    common::dashboard_password::unlock(address, address, &hello);
    let token = hello["token"].as_str().unwrap();
    let started = post(address, "/api/call", token, ClientMessage::SessionStart {
        project_path: fixture.project().display().to_string(), model: String::new(), detach: false,
        task: None, asked: Default::default(), resume: None,
    }.to_json());
    let id = started["messages"].as_array().unwrap().iter().find_map(|message| message["data"]["session_id"].as_str()).unwrap_or_else(|| panic!("{started}")).to_string();
    wait(|| request(&client(&fixture), ClientMessage::Status { session_id: id.clone() })["state"] == "waiting_user_input");
    post(address, "/api/bye", token, serde_json::json!({}));
    wait(|| request(&client(&fixture), ClientMessage::Status { session_id: id.clone() })["clients"] == 0);
    std::thread::sleep(Duration::from_millis(300));
    let status = request(&client(&fixture), ClientMessage::Status { session_id: id.clone() });
    assert_eq!(status["worker_running"], true, "{status}");
    assert_eq!(status["state"], "waiting_user_input", "{status}");
    let again = client(&fixture);
    again.request(&ClientMessage::SessionAttach { session_id: id.clone(), view: resolute::daemon::protocol::View::Rendered, cols: 80, rows: 24 }, |frame| match frame {
        ServerMessage::Attached { .. } => Some(Ok(())), _ => None,
    }).unwrap();
    fixture.cli(&["kill", &id]);
}

#[test]
fn a_detached_cli_start_keeps_its_question_for_another_window() {
    let fixture = Fixture::new("live-question-any-window");
    let provider = common::FakeProvider::start(vec![common::Reply::tool("Write", r#"{"path":"answered-from-another-window","content":"approved"}"#), common::Reply::text("The answer reached the session.")]);
    fixture.write_config(&format!("[dashboard]\nenabled = false\n[daemon]\nshutdown_grace_secs = 1\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n", provider.base_url()));
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup", "write the requested file"]);
    assert!(run.ok, "{}", run.all());
    let id = run.stdout.split_whitespace().find(|word| word.starts_with("s_")).unwrap().to_string();
    wait(|| request(&client(&fixture), ClientMessage::Status { session_id: id.clone() })["pending_call_id"].is_string());
    let window = client(&fixture);
    window.request(&ClientMessage::SessionAttach { session_id: id.clone(), view: resolute::daemon::protocol::View::Rendered, cols: 80, rows: 24 }, |frame| match frame {
        ServerMessage::Attached { .. } => Some(Ok(())), _ => None,
    }).unwrap();
    drop(window);
    wait(|| request(&client(&fixture), ClientMessage::Status { session_id: id.clone() })["clients"] == 0);
    let status = request(&client(&fixture), ClientMessage::Status { session_id: id.clone() });
    assert_eq!(status["worker_running"], true, "{status}");
    let call_id = status["pending_call_id"].as_str().unwrap();
    let answer = fixture.cli(&["session", "approve", &id, "yes", "--call", call_id]);
    assert!(answer.ok, "{}", answer.all());
    wait(|| fixture.project().join("answered-from-another-window").exists());
    assert_eq!(std::fs::read_to_string(fixture.project().join("answered-from-another-window")).unwrap(), "approved");
    wait(|| request(&client(&fixture), ClientMessage::Status { session_id: id.clone() })["state"] == "waiting_user_input");
    fixture.cli(&["kill", &id]);
}

#[test]
fn a_full_daemon_names_idle_places_and_the_deliberate_way_to_free_them() {
    let fixture = Fixture::new("idle-place-guidance");
    fixture.write_config("[dashboard]\nenabled = false\n[daemon]\nmax_concurrent_sessions = 1\nshutdown_grace_secs = 1\n");
    let _daemon = fixture.start_daemon();
    let start = |wire: &resolute::cli::client::Client| request(wire, ClientMessage::SessionStart { project_path: fixture.project().display().to_string(), model:String::new(), detach:true, task:None, asked:Default::default(), resume:None });
    let one = start(&client(&fixture));
    let id = one["session_id"].as_str().unwrap().to_string();
    wait(|| request(&client(&fixture), ClientMessage::Status { session_id:id.clone() })["state"] == "waiting_user_input");
    let second = start(&client(&fixture));
    let queued = second["session_id"].as_str().unwrap().to_string();
    assert_eq!(second["queued_behind"],0);
    let notice = second["admission_notice"].as_str().expect("the queue names no holder");
    assert!(notice.contains(&format!("resolute end {id}")), "{notice}");
    assert!(notice.starts_with("Session queued: this daemon has 1 session place, 1 held by live sessions, and 0 sessions queued ahead of you."), "{notice}");
    assert!(notice.contains("It starts when a session ends") && notice.contains("resolute sessions") && notice.contains("resolute end <id>") && notice.contains(&format!("resolute kill {queued}")), "{notice}");
    let status = request(&client(&fixture), ClientMessage::Status { session_id:queued.clone() });
    assert!(status["admission_notice"].as_str().unwrap().contains(&id));
    assert!(fixture.cli(&["end", &id]).ok);
    wait(|| request(&client(&fixture), ClientMessage::Status { session_id:queued.clone() })["state"] != "queued");
    fixture.cli(&["kill", &queued]);
}

#[test]
fn piped_clients_read_one_queue_message_naming_the_live_idle_holder() {
    use std::process::{Command, Stdio};
    let fixture = Fixture::new("piped-queue-guidance");
    let provider = common::FakeProvider::start(vec![]);
    fixture.write_config(&format!("[dashboard]\nenabled = false\n[daemon]\nmax_concurrent_sessions = 1\nshutdown_grace_secs = 1\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n", provider.base_url()));
    let _daemon = fixture.start_daemon();
    let first = fixture.cli_stdin(&["run", "--no-setup"], "");
    assert!(first.ok, "{}", first.all());
    let list = request(&client(&fixture), ClientMessage::List { all: false });
    let id = list["sessions"][0]["session_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(first.stdout.contains(&id), "{}", first.all());
    wait(|| {
        let status = request(
            &client(&fixture),
            ClientMessage::Status {
                session_id: id.clone(),
            },
        );
        status["state"] == "waiting_user_input" && status["clients"] == 0
    });
    let output = fixture.root.join("queued-client-output");
    let errors = fixture.root.join("queued-client-errors");
    let second = common::processes::Owned::adopt(
        Command::new(common::BIN)
            .args(["run", "--no-setup", common::ANSWERS_ON_STDIN])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::piped())
            .stdout(std::fs::File::create(&output).unwrap())
            .stderr(std::fs::File::create(&errors).unwrap())
            .spawn()
            .unwrap(),
    );
    let mut queued = String::new();
    wait(|| {
        let list = request(&client(&fixture), ClientMessage::List { all: false });
        if let Some(row) = list["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["state"] == "queued")
        {
            queued = row["session_id"].as_str().unwrap().to_string();
            true
        } else {
            false
        }
    });
    let expected = "Session queued: this daemon has 1 session place, 1 held by live sessions, and 0 sessions queued ahead of you.";
    wait(|| std::fs::read_to_string(&output).unwrap().contains(expected));
    let detached = fixture.cli_stdin(&["run", "--detach", "--no-setup"], "");
    assert!(detached.ok, "{}", detached.all());
    assert!(
        detached
            .stdout
            .contains("1 held by live sessions, and 1 session queued ahead of you."),
        "{}",
        detached.all()
    );
    assert_eq!(
        detached.stdout.matches("Session queued:").count(),
        1,
        "{}",
        detached.all()
    );
    let last = detached
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap();
    assert!(fixture.cli(&["kill", last]).ok);
    assert!(fixture.cli(&["kill", &queued]).ok);
    let _ = second.output().unwrap();
    let said = std::fs::read_to_string(&output).unwrap();
    assert_eq!(said.matches("Session queued").count(), 1, "{said}");
    assert!(
        said.contains("It starts when a session ends")
            && said.contains("resolute sessions")
            && said.contains("resolute end <id>")
            && said.contains(&format!("resolute end {id}"))
            && said.contains(&format!("resolute kill {queued}")),
        "{said}"
    );
    assert!(fixture.cli(&["end", &id]).ok);
    assert!(
        provider.requests().is_empty(),
        "an idle queue check called a model"
    );
}

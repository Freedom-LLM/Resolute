mod common;

use common::Fixture;
use resolute::daemon::protocol::{ClientMessage, ServerMessage};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const HEADING: &str = "When a session record cannot be used";

fn a_telegram_that_keeps_what_it_is_sent() -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("no free port");
    let port = listener.local_addr().unwrap().port();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let kept = sent.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let kept = kept.clone();
            std::thread::spawn(move || {
                let mut stream = stream;
                stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
                let mut held = Vec::new();
                let mut buffer = [0u8; 8192];
                while let Ok(read) = stream.read(&mut buffer) {
                    if read == 0 {
                        break;
                    }
                    held.extend_from_slice(&buffer[..read]);
                    let text = String::from_utf8_lossy(&held).to_string();
                    if let Some((head, body)) = text.split_once("\r\n\r\n") {
                        let length = head.lines().find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").map(|n| n.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                        if body.len() >= length {
                            break;
                        }
                    }
                }
                let text = String::from_utf8_lossy(&held).to_string();
                if text.contains("sendMessage") {
                    kept.lock().unwrap().push(text);
                }
                let answer = r#"{"ok":true,"result":{"message_id":1,"date":0,"chat":{"id":12345,"type":"private"}}}"#;
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len());
            });
        }
    });
    (port, sent)
}

fn a_home_with_a_newer_automation_store(tag: &str, port: u16) -> Fixture {
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n\n\
         [schedule]\nreminder_delivery = \"telegram\"\nreminder_destination = \"12345\"\n\n\
         [platforms.telegram]\ntoken = \"test-token\"\napi_base_url = \"http://127.0.0.1:{port}\"\n"
    ));
    let dir = fixture.home().join("automations");
    std::fs::create_dir_all(&dir).unwrap();
    let db = rusqlite::Connection::open(dir.join(resolute::storage::stores::AUTOMATIONS_FILE)).unwrap();
    db.execute_batch("CREATE TABLE schema_version (version INTEGER NOT NULL); INSERT INTO schema_version (version) VALUES (99);").unwrap();
    fixture
}

fn over_the_socket(f: &Fixture, message: ClientMessage) -> Value {
    resolute::cli::client::Client::connect(&f.home().join("resolute.sock"))
        .unwrap()
        .request(&message, |frame| match frame {
            ServerMessage::Reply { data } => Some(Ok(data.clone())),
            ServerMessage::Error { message } => Some(Err(message.clone())),
            _ => None,
        })
        .unwrap()
}

#[test]
fn a_store_held_out_at_start_is_told_once_on_the_reminder_channel_with_what_to_do() {
    let (port, sent) = a_telegram_that_keeps_what_it_is_sent();
    let f = a_home_with_a_newer_automation_store("held-out-told", port);
    let _daemon = f.start_daemon();
    let by = Instant::now() + Duration::from_secs(20);
    while Instant::now() < by && !sent.lock().unwrap().iter().any(|text| text.contains("schema v99")) {
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_secs(2));
    let told: Vec<String> = sent.lock().unwrap().iter().filter(|text| text.contains("schema v99")).cloned().collect();
    assert_eq!(told.len(), 1, "a store the daemon held out at start was not told once on the reminder channel: {told:?}");
    assert!(told[0].contains(HEADING), "the notice on the reminder channel does not say where the manual says what to do: {}", told[0]);
}

#[test]
fn a_page_is_told_a_store_held_out_and_where_the_manual_says_what_to_do() {
    let (port, _sent) = a_telegram_that_keeps_what_it_is_sent();
    let f = a_home_with_a_newer_automation_store("held-out-page", port);
    let _daemon = f.start_daemon();
    let dashboard = over_the_socket(&f, ClientMessage::Dashboard);
    let (url, launch) = dashboard["url"].as_str().unwrap().split_once("#t=").unwrap();
    let address = url.strip_prefix("http://").unwrap().trim_end_matches('/').to_string();
    let post = |route: &str, token: &str, body: Value| -> Value {
        let body = body.to_string();
        let mut wire = std::net::TcpStream::connect(&address).unwrap();
        wire.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let carried = if token.is_empty() { String::new() } else { format!("X-Resolute-Token: {token}\r\n") };
        write!(wire, "POST {route} HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\n{carried}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        let mut answer = String::new();
        wire.read_to_string(&mut answer).unwrap();
        serde_json::from_str(answer.split_once("\r\n\r\n").unwrap().1).unwrap_or(Value::Null)
    };
    let hello = post("/api/hello", "", json!({"launch": launch}));
    common::dashboard_password::unlock(&address, &address, &hello);
    let token = hello["token"].as_str().unwrap().to_string();
    let answer = post("/api/call", &token, json!({"type": "daemon.status"}));
    let status = answer["messages"].as_array().and_then(|frames| frames.iter().find(|frame| frame["type"] == "reply")).cloned().unwrap_or(answer);
    let held = status["data"]["held_out"].as_array().cloned().unwrap_or_default();
    let named = held.iter().filter_map(Value::as_str).find(|said| said.contains("schema v99")).unwrap_or_else(|| panic!("the control failed: a page asking the daemon's status is not told the store it holds out: {status}")).to_string();
    assert!(named.contains(HEADING), "the page is told a store is held out and not where the manual says what to do: {named}");
}

#[test]
fn the_page_shows_a_banner_for_each_store_the_daemon_holds_out() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    let held = common::processes::Owned::adopt(
        std::process::Command::new("timeout")
            .args(["--kill-after=2", "120", "node", "dashboard/tests/held-out.cjs"])
            .current_dir(root)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the held-out harness starts"),
    );
    let output = held.output().expect("the held-out harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(), "{said}");
    assert_eq!(said.matches("PASS ").count(), 1, "the harness passed without saying what it measured: {said}");
}

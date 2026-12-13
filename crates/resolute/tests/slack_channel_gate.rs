#[path = "common/chat_pairing.rs"]
mod chat_pairing;
use std::io::Write;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

mod common;
use common::processes::Owned;

use common::{FakeProvider, Fixture, Reply, read_http_message};

const BOT_USER: &str = "U0BOTSELF";
const BOT_TOKEN: &str = "test-1111-2222-slackbottokenvalue";
const APP_TOKEN: &str = "test-1-A0123-4567-slackapptokenvalue";
const TICKET: &str = "13c9c34e1b8a4f6f9e2a0000000ticket";
const WORKSPACE: &str = "T024BE7LD";
const CHANNEL: &str = "D555";

#[derive(Clone, Debug, PartialEq, Eq)]
enum Beat {
    Ack {
        envelope: String,
        answer: Option<String>,
        visibility: Option<String>,
    },
    Posted {
        channel: String,
        text: String,
    },
}

struct FakeSlack {
    api_port: u16,
    pending: Arc<Mutex<Vec<Value>>>,
    journal: Arc<Mutex<Vec<Beat>>>,
    opened: Arc<AtomicUsize>,
    identity: Arc<Mutex<String>>,
    dead_socket: Arc<Mutex<bool>>,
    bodies: Arc<Mutex<Vec<Value>>>,
    socket_mode_off: Arc<AtomicBool>,
    next_socket_goes_quiet: Arc<AtomicBool>,
    opened_at: Arc<Mutex<Vec<std::time::Instant>>>,
    backs: Arc<Mutex<Vec<Value>>>,
    _api: std::thread::JoinHandle<()>,
    _socket: std::thread::JoinHandle<()>,
}

impl FakeSlack {
    fn start() -> FakeSlack {
        let api = TcpListener::bind(("127.0.0.1", 0)).expect("no free port");
        let socket = TcpListener::bind(("127.0.0.1", 0)).expect("no free port");
        let api_port = api.local_addr().unwrap().port();
        let socket_port = socket.local_addr().unwrap().port();

        let pending: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let journal: Arc<Mutex<Vec<Beat>>> = Arc::new(Mutex::new(Vec::new()));
        let opened = Arc::new(AtomicUsize::new(0));
        let identity = Arc::new(Mutex::new(BOT_USER.to_string()));
        let dead_socket = Arc::new(Mutex::new(false));

        let journal_for_api = Arc::clone(&journal);
        let opened_for_api = Arc::clone(&opened);
        let identity_for_api = Arc::clone(&identity);
        let dead_for_api = Arc::clone(&dead_socket);
        let bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let bodies_for_api = Arc::clone(&bodies);
        let opened_at: Arc<Mutex<Vec<std::time::Instant>>> = Arc::new(Mutex::new(Vec::new()));
        let opened_at_for_api = Arc::clone(&opened_at);
        let backs: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let backs_for_api = Arc::clone(&backs);
        let api_thread = std::thread::spawn(move || {
            for stream in api.incoming() {
                let Ok(mut stream) = stream else { continue };
                let Some((request_line, headers, body)) = read_http_message(&mut stream) else {
                    continue;
                };
                let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                let bearer = headers
                    .iter()
                    .find(|line| line.to_ascii_lowercase().starts_with("authorization:"))
                    .map(|line| line.trim().to_string())
                    .unwrap_or_default();
                let reply = if request_line.contains("/users.info") {
                    let address = reqwest::Url::parse(&format!("http://fixture.invalid/?{body}")).unwrap();
                    let user = address.query_pairs().find(|(key, _)| key == "user").map(|(_, value)| value.into_owned());
                    if !headers.iter().any(|header| header.to_ascii_lowercase().contains("application/x-www-form-urlencoded")) || user.is_none() {
                        json!({"ok":false,"error":"missing_argument"})
                    } else {
                        json!({"ok":true,"user":{"id":user,"name":"river","real_name":"River Vale","profile":{"display_name":"River Vale"}}})
                    }
                } else if request_line.contains("/auth.test") {
                    if !bearer.contains(BOT_TOKEN) {
                        json!({"ok": false, "error": "invalid_auth"})
                    } else {
                        json!({
                            "ok": true,
                            "user_id": identity_for_api.lock().unwrap().clone(),
                            "bot_id": "B0000000",
                            "team_id": WORKSPACE,
                        })
                    }
                } else if request_line.contains("/apps.connections.open") {
                    if !bearer.contains(APP_TOKEN) {
                        json!({"ok": false, "error": "invalid_auth"})
                    } else {
                        opened_at_for_api.lock().unwrap().push(std::time::Instant::now());
                        opened_for_api.fetch_add(1, Ordering::SeqCst);
                        let port = if *dead_for_api.lock().unwrap() {
                            1
                        } else {
                            socket_port
                        };
                        json!({
                            "ok": true,
                            "url": format!("ws://127.0.0.1:{port}/link/?ticket={TICKET}"),
                        })
                    }
                } else if request_line.contains("/private/") {
                    match bearer.contains(BOT_TOKEN) {
                        true => json!("INBOUND-NOTES"),
                        false => json!({"ok": false, "error": "invalid_auth"}),
                    }
                } else if request_line.contains("/chat.postMessage") && parsed["text"] == resolute::daemon::platforms::BACK_AND_ANSWERING {
                    backs_for_api.lock().unwrap().push(parsed.clone());
                    json!({"ok": true, "channel": CHANNEL, "ts": "1355517523.000006"})
                } else if request_line.contains("/chat.postMessage") {
                    if !bearer.contains(BOT_TOKEN) {
                        json!({"ok": false, "error": "invalid_auth"})
                    } else {
                        bodies_for_api.lock().unwrap().push(parsed.clone());
                        journal_for_api.lock().unwrap().push(Beat::Posted {
                            channel: parsed
                                .get("channel")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                            text: parsed
                                .get("text")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                        });
                        json!({"ok": true, "channel": CHANNEL, "ts": "1355517523.000005"})
                    }
                } else {
                    json!({"ok": false, "error": "unknown_method"})
                };
                let payload = match reply.as_str() {
                    Some(raw) => raw.to_string(),
                    None => reply.to_string(),
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                    payload.len(),
                    payload
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });

        let pending_for_socket = Arc::clone(&pending);
        let journal_for_socket = Arc::clone(&journal);
        let socket_mode_off = Arc::new(AtomicBool::new(false));
        let next_socket_goes_quiet = Arc::new(AtomicBool::new(false));
        let off_for_socket = Arc::clone(&socket_mode_off);
        let quiet_for_socket = Arc::clone(&next_socket_goes_quiet);
        let socket_thread = std::thread::spawn(move || {
            for stream in socket.incoming() {
                let Ok(stream) = stream else { continue };
                let pending = Arc::clone(&pending_for_socket);
                let journal = Arc::clone(&journal_for_socket);
                let script = SocketScript { off: Arc::clone(&off_for_socket), quiet: Arc::clone(&quiet_for_socket) };
                std::thread::spawn(move || serve_socket(stream, pending, journal, script));
            }
        });

        FakeSlack {
            api_port,
            pending,
            journal,
            opened,
            identity,
            dead_socket,
            bodies,
            socket_mode_off,
            next_socket_goes_quiet,
            opened_at,
            backs,
            _api: api_thread,
            _socket: socket_thread,
        }
    }

    fn api_base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.api_port)
    }

    fn deliver(&self, envelope: &str, text: &str, extra: Value) {
        let mut event = json!({
            "type": "message",
            "channel": CHANNEL,
            "user": "U999",
            "text": text,
            "ts": "1355517523.000005",
            "channel_type": "channel",
        });
        if let Some(fields) = extra.as_object() {
            for (key, value) in fields {
                event[key] = value.clone();
            }
        }
        self.queue(json!({
            "type": "events_api",
            "envelope_id": envelope,
            "accepts_response_payload": false,
            "payload": {
                "type": "event_callback",
                "event_id": format!("Ev-{envelope}"),
                "team_id": WORKSPACE,
                "api_app_id": "A222",
                "event": event,
            }
        }));
    }

    fn press(&self, envelope: &str, channel: &str, value: &str) {
        self.queue(json!({
            "type": "interactive",
            "envelope_id": envelope,
            "accepts_response_payload": false,
            "payload": {
                "type": "block_actions",
                "user": {"id": "U999", "username": "owner"},
                "team": {"id": WORKSPACE},
                "channel": {"id": channel},
                "actions": [{"action_id": value, "value": value, "type": "button"}],
            }
        }));
    }

    fn wait_for_question(&self, seconds: u64) -> Option<Value> {
        self.wait_until(seconds, || {
            self.bodies.lock().unwrap().iter().find(|body| body.get("blocks").is_some()).cloned()
        })
    }

    fn queue(&self, envelope: Value) {
        self.pending.lock().unwrap().push(envelope);
    }

    fn journal(&self) -> Vec<Beat> {
        self.journal.lock().unwrap().clone()
    }

    fn posts(&self) -> Vec<(String, String)> {
        self.journal()
            .into_iter()
            .filter_map(|beat| match beat {
                Beat::Posted { channel, text } => Some((channel, text)),
                Beat::Ack { .. } => None,
            })
            .collect()
    }

    fn acks(&self) -> Vec<(String, Option<String>, Option<String>)> {
        self.journal()
            .into_iter()
            .filter_map(|beat| match beat {
                Beat::Ack {
                    envelope,
                    answer,
                    visibility,
                } => Some((envelope, answer, visibility)),
                Beat::Posted { .. } => None,
            })
            .collect()
    }

    fn wait_for_posts(&self, count: usize, seconds: u64) -> Option<Vec<(String, String)>> {
        self.wait_until(seconds, || {
            let posts = self.posts();
            (posts.len() >= count).then_some(posts)
        })
    }

    fn wait_for_ack(
        &self,
        envelope: &str,
        seconds: u64,
    ) -> Option<(Option<String>, Option<String>)> {
        self.wait_until(seconds, || {
            self.acks()
                .into_iter()
                .find(|(id, _, _)| id == envelope)
                .map(|(_, answer, visibility)| (answer, visibility))
        })
    }

    fn wait_until<T>(&self, seconds: u64, mut ready: impl FnMut() -> Option<T>) -> Option<T> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
        while std::time::Instant::now() < deadline {
            if let Some(found) = ready() {
                return Some(found);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        None
    }
}

struct SocketScript {
    off: Arc<AtomicBool>,
    quiet: Arc<AtomicBool>,
}

fn serve_socket(
    stream: std::net::TcpStream,
    pending: Arc<Mutex<Vec<Value>>>,
    journal: Arc<Mutex<Vec<Beat>>>,
    script: SocketScript,
) {
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(100)));
    let Ok(mut socket) = tungstenite::accept(stream) else {
        return;
    };
    let hello = json!({
        "type": "hello",
        "num_connections": 1,
        "connection_info": {"app_id": "A222"},
    });
    if socket
        .send(tungstenite::Message::Text(hello.to_string().into()))
        .is_err()
    {
        return;
    }
    if script.off.load(Ordering::SeqCst) {
        let _ = socket.send(tungstenite::Message::Text(json!({"type": "disconnect", "reason": "link_disabled"}).to_string().into()));
    }

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while std::time::Instant::now() < deadline {
        if script.quiet.swap(false, Ordering::SeqCst) {
            while std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            return;
        }
        match socket.read() {
            Ok(tungstenite::Message::Text(text)) => {
                let Ok(payload) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                let Some(envelope) = payload.get("envelope_id").and_then(Value::as_str) else {
                    continue;
                };
                journal.lock().unwrap().push(Beat::Ack {
                    envelope: envelope.to_string(),
                    answer: payload
                        .get("payload")
                        .and_then(|inner| inner.get("text"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    visibility: payload
                        .get("payload")
                        .and_then(|inner| inner.get("response_type"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                });
            }
            Ok(tungstenite::Message::Close(_)) => break,
            Ok(_) => {}
            Err(tungstenite::Error::Io(err))
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => break,
        }
        let queued: Vec<Value> = std::mem::take(&mut *pending.lock().unwrap());
        for envelope in queued {
            let _ = socket.send(tungstenite::Message::Text(envelope.to_string().into()));
        }
    }
    let _ = socket.close(None);
}

fn config(provider: &FakeProvider, slack: &FakeSlack, platforms: &str) -> String {
    format!(
        "[agent_runtime]\nmulti_agent = true\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [platforms]\nallowed_user_ids = [\"U999\"]\n{platforms}\n\n\
         [platforms.slack]\n{}\napi_base_url = \"{}\"\n",
        provider.base_url(),
        tokens(),
        slack.api_base_url()
    )
}

fn tokens() -> String {
    format!("token = \"{BOT_TOKEN}\"\napp_token = \"{APP_TOKEN}\"\n")
}

fn install_agent_unactivated(fixture: &Fixture) {
    let dir = fixture.root.join("pkg-scout");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\n\
             persona = \"Scout validates every source before surfacing a claim.\"\n\n\
             [runtime]\nmodel = \"test/model\"\n\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n\n\
             [platforms]\nslack = \"{BOT_USER}\"\n\n\
             [access]\nprojects = [{project:?}]\n",
            project = fixture.project().display().to_string()
        ),
    )
    .unwrap();
    assert!(
        fixture.cli(&["agent", "install", dir.to_str().unwrap()]).ok,
        "agent install failed"
    );
}

fn install_agent(fixture: &Fixture) {
    install_agent_unactivated(fixture);
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);
}

fn start_daemon(fixture: &Fixture) -> Owned {
    Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["daemon", "start"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the daemon did not start"),
    )
}

fn daemon_log(fixture: &Fixture) -> String {
    common::reads::absent_or_read(&fixture.home().join("daemon.log"))
}

fn wait_for_log(fixture: &Fixture, needle: &str, seconds: u64) -> Option<String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    while std::time::Instant::now() < deadline {
        let log = daemon_log(fixture);
        if log.contains(needle) {
            return Some(log);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    None
}

#[test]
fn gate_a_slack_message_is_answered_by_the_agent() {
    let provider = FakeProvider::start(vec![Reply::text(
        "Seat-based and usage-based, with a hybrid tier in the middle.",
    )]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackgate");
    fixture.write_config(&config(
        &provider,
        &slack,
        &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]"),
    ));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    slack.deliver("env-1", "what pricing models did you find?", json!({}));

    let posts = slack
        .wait_for_posts(1, 90)
        .unwrap_or_else(|| panic!("no reply reached Slack.\n{}", daemon_log(&fixture)));
    assert!(
        posts[0].1.contains("hybrid"),
        "the model's answer did not reach Slack: {posts:?}"
    );
    assert_eq!(posts[0].0, CHANNEL, "the reply went to the wrong channel");
}

fn start_the_daemon_with_a_user_home(fixture: &Fixture) -> Owned {
    let user_home = fixture.root.join("user-home");
    std::fs::create_dir_all(&user_home).unwrap();
    Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["daemon", "start"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("HOME", &user_home)
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the daemon did not start"),
    )
}

#[test]
fn gate_with_multi_agent_off_a_slack_message_is_answered_by_the_install_own_agent() {
    let provider = FakeProvider::start(vec![Reply::text("Seat-based and usage-based, with a hybrid tier in the middle.")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackownagent");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")).replacen("multi_agent = true", "multi_agent = false", 1));
    install_agent(&fixture);
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    slack.deliver("env-1", "what pricing models did you find?", json!({}));
    let posts = slack.wait_for_posts(1, 90).unwrap_or_else(|| panic!("no reply reached Slack from the install's own agent.\n{}", daemon_log(&fixture)));
    assert!(posts[0].1.contains("hybrid"), "the model's answer did not reach Slack: {posts:?}");
    assert_eq!(posts[0].0, CHANNEL, "the reply went to the wrong channel");
    let body = serde_json::to_string(&provider.requests()[0]).unwrap();
    assert!(!body.contains("Scout validates every source"), "an installed agent answered with multi-agent off: {body}");
}

#[test]
fn gate_a_file_shared_in_slack_is_kept_in_the_session_and_its_path_is_in_the_message() {
    let provider = FakeProvider::start(vec![Reply::text("The notes are read.")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackfile");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    let address = format!("{}/private/F1/notes.txt", slack.api_base_url());
    slack.deliver("env-1", "please read the notes", json!({"subtype": "file_share", "files": [{"id": "F1", "name": "notes.txt", "size": 13, "mimetype": "text/plain", "url_private_download": address}]}));
    slack.wait_for_posts(1, 90).unwrap_or_else(|| panic!("no reply reached Slack.\n{}", daemon_log(&fixture)));
    let asked = serde_json::to_string(&provider.requests()[0]).unwrap();
    assert!(asked.contains("please read the notes"), "the control failed: the message is not in what was sent: {asked}");
    let at = asked.find("[File sent on the platform, saved at ").unwrap_or_else(|| panic!("the kept file's path is not in the message: {asked}\n{}", daemon_log(&fixture)));
    let kept = asked[at..].trim_start_matches("[File sent on the platform, saved at ").split(']').next().unwrap().to_string();
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), "INBOUND-NOTES", "the kept file is not what was shared in Slack: {kept}");
}

#[test]
fn a_slack_event_replayed_after_restart_does_not_run_again() {
    let provider = FakeProvider::start(vec![Reply::text("Answered."), Reply::text("Answered."), Reply::text("Answered.")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slack-durable-replay");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")));
    install_agent(&fixture);
    let event = |envelope: &str, id: &str, text: &str| json!({
        "type": "events_api", "envelope_id": envelope,
        "payload": {"type": "event_callback", "event_id": id, "team_id": WORKSPACE,
            "event": {"type": "message", "channel": CHANNEL, "user": "U999", "text": text}}
    });
    let first = start_daemon(&fixture);
    slack.queue(event("first-delivery", "Ev-persistent", "first question"));
    slack.wait_for_posts(1, 60).unwrap_or_else(|| panic!("first message was never answered: {}", daemon_log(&fixture)));
    first.stop();
    let _second = start_daemon(&fixture);
    slack.queue(event("replayed-delivery", "Ev-persistent", "first question"));
    slack.queue(event("new-delivery", "Ev-fresh", "second question"));
    slack.wait_for_ack("replayed-delivery", 60).unwrap_or_else(|| panic!("replay was not acknowledged: {}", daemon_log(&fixture)));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let requests = provider.requests();
        if requests.iter().any(|request| request.to_string().contains("second question")) && slack.posts().len() >= 2 {
            assert_eq!(requests.len(), 2, "the same Slack event reached the model again after restart");
            break;
        }
        assert!(std::time::Instant::now() < deadline, "fresh event did not progress after replay: {}", daemon_log(&fixture));
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

#[test]
fn a_slack_event_is_not_acked_or_run_when_its_durable_records_refuse_it() {
    for broken in ["events", "waiting"] {
        let provider = FakeProvider::start(vec![Reply::text("Must not run.")]);
        let slack = FakeSlack::start();
        let fixture = Fixture::new(&format!("slack-record-refusal-{broken}"));
        fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")));
        install_agent(&fixture);
        let _daemon = start_daemon(&fixture);
        slack.queue(json!({"type": "interactive", "envelope_id": "ready", "payload": {"type": "block_actions", "actions": []}}));
        slack.wait_for_ack("ready", 60).expect("the connector never began receiving");
        let agent = fixture.home().join("agents/scout");
        if broken == "events" {
            std::fs::write(agent.join("slack-events-taken.sqlite"), b"not a database").unwrap();
        } else {
            std::fs::create_dir(agent.join("slack-waiting.json")).unwrap();
        }
        slack.queue(json!({"type": "events_api", "envelope_id": "held-envelope",
            "payload": {"type": "event_callback", "event_id": "Ev-unrecorded", "team_id": WORKSPACE,
                "event": {"type": "message", "channel": CHANNEL, "user": "U999", "text": "must wait for repair"}}}));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            let log = daemon_log(&fixture);
            if !provider.requests().is_empty() || log.contains("did not acknowledge or dispatch event Ev-unrecorded") {
                assert!(provider.requests().is_empty(), "a failed {broken} record let the model run");
                assert!(log.contains("under \"Slack replayed events\""), "{log}");
                assert!(!slack.acks().iter().any(|(envelope, _, _)| envelope == "held-envelope"), "the failed record was acknowledged");
                break;
            }
            assert!(std::time::Instant::now() < deadline, "the record failure was neither refused nor acted on: {log}");
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }
}

#[test]
fn gate_the_envelope_is_acknowledged_before_the_model_turn_runs() {
    let provider = FakeProvider::start(vec![Reply::text("Two of them.")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackack");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    slack.deliver("env-order", "how many?", json!({}));

    slack
        .wait_for_posts(1, 90)
        .unwrap_or_else(|| panic!("no reply reached Slack.\n{}", daemon_log(&fixture)));
    let journal = slack.journal();
    let acked = journal
        .iter()
        .position(|beat| matches!(beat, Beat::Ack { envelope, .. } if envelope == "env-order"))
        .unwrap_or_else(|| panic!("the envelope was never acknowledged: {journal:?}"));
    let posted = journal
        .iter()
        .position(|beat| matches!(beat, Beat::Posted { .. }))
        .expect("checked above");
    assert!(
        acked < posted,
        "the acknowledgment did not precede the answer, so Slack would resend the \
         message: {journal:?}"
    );
}

#[test]
fn gate_an_envelope_this_build_does_not_act_on_is_still_acknowledged() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackother");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    slack.queue(json!({
        "type": "interactive",
        "envelope_id": "env-interactive",
        "accepts_response_payload": true,
        "payload": {"type": "block_actions", "actions": []},
    }));

    assert!(
        slack.wait_for_ack("env-interactive", 60).is_some(),
        "an envelope this build declines was not acknowledged, so Slack would resend it \
         for ever.\n{}",
        daemon_log(&fixture)
    );
    assert!(
        slack.posts().is_empty(),
        "an interactive payload produced a message: {:?}",
        slack.posts()
    );
}

#[test]
fn gate_a_slash_command_is_answered_on_the_acknowledgment_and_is_ephemeral() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackslash");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    slack.queue(json!({
        "type": "slash_commands",
        "envelope_id": "env-slash",
        "accepts_response_payload": true,
        "payload": {
            "command": "/resolute",
            "text": "agent list",
            "channel_id": CHANNEL,
            "user_id": "U999",
            "team_id": WORKSPACE,
        },
    }));

    let (answer, visibility) = slack.wait_for_ack("env-slash", 60).unwrap_or_else(|| {
        panic!(
            "the slash command was not acknowledged.\n{}",
            daemon_log(&fixture)
        )
    });
    let answer = answer.unwrap_or_else(|| {
        panic!(
            "the acknowledgment carried no answer.\n{}",
            daemon_log(&fixture)
        )
    });
    assert!(answer.contains("scout"), "{answer}");
    assert!(answer.contains("active"), "{answer}");
    assert_eq!(visibility.as_deref(), Some("ephemeral"), "{answer}");
    assert!(
        slack.posts().is_empty(),
        "a slash command posted into the channel: {:?}",
        slack.posts()
    );
}

#[test]
fn gate_the_socket_ticket_never_reaches_the_daemon_log() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let slack = FakeSlack::start();
    *slack.dead_socket.lock().unwrap() = true;
    let fixture = Fixture::new("slackticket");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    let log = wait_for_log(&fixture, "slack connector for `scout` is down:", 60).unwrap_or_else(|| {
        panic!(
            "the connector never reported a failed connection.\n{}",
            daemon_log(&fixture)
        )
    });
    assert!(
        !log.contains(TICKET),
        "the socket ticket is in the daemon log:\n{log}"
    );
    assert!(
        log.contains("ticket=<ticket>"),
        "the ticket was not scrubbed in place, so the shape of the URL is lost too:\n{log}"
    );
    assert!(
        !log.contains(BOT_TOKEN),
        "the bot token is in the log:\n{log}"
    );
    assert!(
        !log.contains(APP_TOKEN),
        "the app-level token is in the log:\n{log}"
    );
}

#[test]
fn control_this_connectors_own_reply_does_not_wake_it_again() {
    let provider = FakeProvider::start(vec![Reply::text("should never be asked for")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackecho");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    assert!(
        wait_for_log(&fixture, "is ready (app A222)", 60).is_some(),
        "the connector never connected.\n{}",
        daemon_log(&fixture)
    );
    slack.deliver("env-echo", "its own words", json!({"user": BOT_USER}));

    assert!(
        slack.wait_for_ack("env-echo", 60).is_some(),
        "the envelope was not acknowledged.\n{}",
        daemon_log(&fixture)
    );
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert!(
        slack.posts().is_empty(),
        "the connector answered its own message: {:?}",
        slack.posts()
    );
    assert!(
        provider.requests().is_empty(),
        "the model was called for the connector's own message"
    );
}

#[test]
fn control_a_conversation_outside_the_allowlist_is_ignored() {
    let provider = FakeProvider::start(vec![Reply::text("should never be asked for")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackallow");
    fixture.write_config(&config(
        &provider,
        &slack,
        "allowed_chat_ids = [\"T024BE7LD:C999\"]",
    ));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    assert!(
        wait_for_log(&fixture, "is ready (app A222)", 60).is_some(),
        "the connector never connected.\n{}",
        daemon_log(&fixture)
    );
    slack.deliver("env-blocked", "let me in", json!({}));

    assert!(
        slack.wait_for_ack("env-blocked", 60).is_some(),
        "the envelope was not acknowledged.\n{}",
        daemon_log(&fixture)
    );
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert!(
        slack.posts().is_empty(),
        "a conversation outside the allowlist was answered: {:?}",
        slack.posts()
    );
    assert!(
        daemon_log(&fixture).contains("not in platforms.allowed_chat_ids"),
        "the refusal was silent.\n{}",
        daemon_log(&fixture)
    );
}

#[test]
fn control_a_token_belonging_to_another_app_does_not_connect() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let slack = FakeSlack::start();
    *slack.identity.lock().unwrap() = "U0SOMEONEELSE".to_string();
    let fixture = Fixture::new("slackwrongbot");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    let log = wait_for_log(&fixture, "One bot is one agent", 60).unwrap_or_else(|| {
        panic!(
            "a token belonging to another app connected anyway.\n{}",
            daemon_log(&fixture)
        )
    });
    assert!(log.contains("U0SOMEONEELSE"), "{log}");

    let status = fixture.cli(&["agent", "status", "scout"]);
    assert!(status.ok, "{}", status.all());
    assert!(
        status.all().contains("active"),
        "the agent's own state changed with its channel: {}",
        status.all()
    );
    assert!(
        status.all().contains("slack: down: slack refused the bot token"),
        "the channel failure is not shown separately: {}",
        status.all()
    );
}

#[test]
fn control_a_missing_app_token_names_the_app_token_and_not_the_bot_token() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slacknoapptoken");
    fixture.write_config(&format!(
        "[agent_runtime]\nmulti_agent = true\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [platforms.slack]\ntoken = \"{BOT_TOKEN}\"\napi_base_url = \"{}\"\n",
        provider.base_url(),
        slack.api_base_url()
    ));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    let log = wait_for_log(&fixture, "app_token", 60).unwrap_or_else(|| {
        panic!(
            "a channel with no app-level token came up, or said nothing.\n{}",
            daemon_log(&fixture)
        )
    });
    assert!(
        log.contains("xapp-"),
        "the operator is not told which credential is missing:\n{log}"
    );
    assert_eq!(
        slack.opened.load(Ordering::SeqCst),
        0,
        "the connector tried to open a socket with no app-level token"
    );
}

fn opens_reach(slack: &FakeSlack, count: usize, seconds: u64) -> bool {
    slack.wait_until(seconds, || (slack.opened.load(Ordering::SeqCst) >= count).then_some(())).is_some()
}

#[test]
fn socket_mode_switched_off_is_said_once_and_tried_again_on_growing_waits_until_it_is_on() {
    let provider = FakeProvider::start(vec![Reply::text("Socket Mode is back.")]);
    let slack = FakeSlack::start();
    slack.socket_mode_off.store(true, Ordering::SeqCst);
    let fixture = Fixture::new("slackdisabled");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    assert!(opens_reach(&slack, 1, 60), "the connector never opened a socket.\n{}", daemon_log(&fixture));
    let log = wait_for_log(&fixture, "Socket Mode is switched off", 60).unwrap_or_else(|| panic!("`link_disabled` was not reported.\n{}", daemon_log(&fixture)));
    assert!(log.contains("api.slack.com/apps"), "{log}");
    assert!(!log.contains("needed.."), "the Socket Mode line ends in two periods:\n{log}");
    let status = fixture.cli(&["agent", "status", "scout"]).all();
    assert!(status.contains("slack: down: Slack closed the connection with `link_disabled`") && status.contains("Turn Socket Mode on") && status.contains("no restart is needed"), "a channel switched off in Slack does not read down with its fix:\n{status}");
    let doctor = fixture.cli(&["doctor"]).all().split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(doctor.contains("RED Bot connections"), "doctor does not say the channel is down:\n{doctor}");

    assert!(opens_reach(&slack, 2, 40), "the connector stopped for good after `link_disabled` instead of trying again.\n{}", daemon_log(&fixture));
    std::thread::sleep(std::time::Duration::from_secs(2));
    let said = daemon_log(&fixture).matches("Socket Mode is switched off").count();
    assert_eq!(said, 1, "`link_disabled` seen twice is said {said} times in the daemon log instead of once.\n{}", daemon_log(&fixture));

    slack.socket_mode_off.store(false, Ordering::SeqCst);
    assert!(opens_reach(&slack, 3, 75), "the connector did not try again once more after a second `link_disabled`.\n{}", daemon_log(&fixture));
    let seen = slack.opened_at.lock().unwrap().clone();
    let first_wait = seen[1] - seen[0];
    let second_wait = seen[2] - seen[1];
    assert!(second_wait >= first_wait + std::time::Duration::from_secs(10), "the waits between tries do not grow: {first_wait:?} then {second_wait:?}");
    assert!(wait_for_log(&fixture, "is connected again", 30).is_some(), "the connector did not say it is connected again once Socket Mode was on.\n{}", daemon_log(&fixture));
    let status = fixture.cli(&["agent", "status", "scout"]).all();
    assert!(status.contains(&format!("slack: connected as {BOT_USER}")), "the channel still reads down after Socket Mode came back:\n{status}");
    slack.deliver("env-back", "are you back?", json!({}));
    let posts = slack.wait_for_posts(1, 90).unwrap_or_else(|| panic!("the socket opened after Socket Mode came back delivered nothing.\n{}", daemon_log(&fixture)));
    assert!(posts[0].1.contains("Socket Mode is back"), "{posts:?}");
}

#[test]
fn a_slack_socket_that_goes_quiet_is_noticed_and_opened_again() {
    let provider = FakeProvider::start(vec![Reply::text("Reopened.")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackquiet");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    assert!(wait_for_log(&fixture, "is ready (app A222)", 60).is_some(), "the connector never connected.\n{}", daemon_log(&fixture));
    slack.next_socket_goes_quiet.store(true, Ordering::SeqCst);
    assert!(opens_reach(&slack, 2, 90), "a Socket Mode connection that went silent, answering nothing, was never noticed and reopened.\n{}", daemon_log(&fixture));
    let log = daemon_log(&fixture);
    assert!(log.contains("went quiet: nothing arrived for 30 seconds, not even an answer to a ping"), "the reopened connection does not say why it was reopened.\n{log}");
    assert!(wait_for_log(&fixture, "is connected again", 30).is_some(), "the reopened connection does not say it is connected again.\n{}", daemon_log(&fixture));
    slack.deliver("env-reopened", "still there?", json!({}));
    let posts = slack.wait_for_posts(1, 90).unwrap_or_else(|| panic!("the reopened socket delivered nothing.\n{}", daemon_log(&fixture)));
    assert!(posts[0].1.contains("Reopened"), "{posts:?}");
}

#[test]
fn control_a_quiet_slack_socket_that_answers_pings_is_not_called_dead() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackcalm");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    assert!(wait_for_log(&fixture, "is ready (app A222)", 60).is_some(), "the connector never connected.\n{}", daemon_log(&fixture));
    std::thread::sleep(std::time::Duration::from_secs(45));
    let log = daemon_log(&fixture);
    assert!(!log.contains("went quiet"), "a quiet connection that answers its pings was called dead.\n{log}");
}

#[test]
fn control_a_routine_disconnect_does_reconnect() {
    let provider = FakeProvider::start(vec![Reply::text("Still here.")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackrefresh");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    assert!(
        wait_for_log(&fixture, "is ready (app A222)", 60).is_some(),
        "the connector never connected.\n{}",
        daemon_log(&fixture)
    );
    assert_eq!(slack.opened.load(Ordering::SeqCst), 1);
    slack.queue(json!({"type": "disconnect", "reason": "refresh_requested"}));

    let opened = slack
        .wait_until(60, || {
            (slack.opened.load(Ordering::SeqCst) >= 2).then(|| slack.opened.load(Ordering::SeqCst))
        })
        .unwrap_or_else(|| {
            panic!(
                "the connector did not reconnect after a routine disconnect.\n{}",
                daemon_log(&fixture)
            )
        });
    assert!(opened >= 2, "{opened}");
    slack.deliver("env-after", "are you still there?", json!({}));
    let posts = slack.wait_for_posts(1, 90).unwrap_or_else(|| {
        panic!(
            "the reconnected socket delivered nothing.\n{}",
            daemon_log(&fixture)
        )
    });
    assert!(posts[0].1.contains("Still here"), "{posts:?}");
}

fn doctor_platform_row(fixture: &Fixture) -> String {
    let run = fixture.cli(&["doctor"]);
    assert!(run.ok, "{}", run.all());
    common::doctor_row(&run.all(), "Bot connections")
}

#[test]
fn gate_doctor_names_a_declared_channel_whose_credential_is_missing() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackdoctorpartial");
    fixture.write_config(&format!(
        "[agent_runtime]\nmulti_agent = true\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [platforms.slack]\ntoken = \"{BOT_TOKEN}\"\napi_base_url = \"{}\"\n",
        provider.base_url(),
        slack.api_base_url()
    ));
    install_agent(&fixture);

    let row = doctor_platform_row(&fixture);
    assert!(row.contains("YELLOW"), "{row}");
    assert!(row.contains("slack (1 agent(s))"), "{row}");
    assert!(row.contains("not connected"), "{row}");
}

#[test]
fn gate_doctor_reports_a_fully_configured_channel_as_configured() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackdoctorfull");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")));
    install_agent(&fixture);

    let row = doctor_platform_row(&fixture);
    assert!(row.contains("YELLOW"), "{row}");
    assert!(row.contains("slack (1 agent(s)) configured"), "{row}");
    assert!(row.contains("live state: running daemon only"), "{row}");
}

#[test]
fn control_doctor_does_not_call_a_slack_token_that_sends_reminders_unanswered() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackdoctorreminders");
    fixture.write_config(&format!(
        "{}\n[schedule]\nreminder_delivery = \"slack\"\nreminder_destination = \"{CHANNEL}\"\n",
        config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]"))
    ));

    let row = doctor_platform_row(&fixture);
    assert!(!row.contains("no installed agent names this bot"), "a Slack token kept to send reminders is reported as a bot nobody answers: {row}");
    assert!(row.contains("GREEN"), "{row}");
}

#[test]
fn doctor_names_a_slack_token_that_no_agent_answers() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackdoctornone");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")));

    let row = doctor_platform_row(&fixture);
    assert!(row.contains("YELLOW"), "a Slack token no installed agent answers is reported as fine: {row}");
    assert!(
        row.contains("slack token is configured, but no installed agent names this bot") && row.contains("resolute daemon restart"),
        "{row}"
    );
}

#[test]
fn with_multi_agent_off_doctor_says_the_install_own_agent_answers_a_slack_token() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackdoctorown");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")).replacen("multi_agent = true", "multi_agent = false", 1));

    let row = doctor_platform_row(&fixture);
    assert!(row.contains("GREEN"), "a fresh install with a Slack token and an allowlist is not reported as fine: {row}");
    assert!(row.contains("slack: answered by your agent (the install's own agent)"), "{row}");
    assert!(!row.contains("no installed agent names this bot"), "{row}");
}

#[test]
fn gate_a_slash_command_from_an_unlisted_conversation_is_refused_not_answered() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackslashdenied");
    fixture.write_config(&config(
        &provider,
        &slack,
        &format!("allowed_chat_ids = [\"{WORKSPACE}:C999\"]"),
    ));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    slack.queue(json!({
        "type": "slash_commands",
        "envelope_id": "env-denied",
        "accepts_response_payload": true,
        "payload": {
            "command": "/resolute",
            "text": "agent list",
            "channel_id": CHANNEL,
            "user_id": "U999",
            "team_id": WORKSPACE,
        },
    }));

    let (answer, visibility) = slack.wait_for_ack("env-denied", 60).unwrap_or_else(|| {
        panic!(
            "the slash command was not acknowledged.\n{}",
            daemon_log(&fixture)
        )
    });
    let answer = answer.unwrap_or_else(|| {
        panic!(
            "a refused slash command got a bare acknowledgment, which Slack shows to the \
             person as a FAILED command rather than a refusal.\n{}",
            daemon_log(&fixture)
        )
    });
    assert!(
        !answer.contains("scout"),
        "an unlisted conversation was told the agent roster: {answer}"
    );
    assert!(
        answer.contains("does not answer in this conversation"),
        "{answer}"
    );
    assert!(
        answer.contains(&format!("{WORKSPACE}:{CHANNEL}")),
        "{answer}"
    );
    assert_eq!(visibility.as_deref(), Some("ephemeral"), "{answer}");
    assert!(
        daemon_log(&fixture).contains("refused (not in platforms.allowed_chat_ids)"),
        "the refusal is not in the daemon log.\n{}",
        daemon_log(&fixture)
    );
}

#[test]
fn control_the_allowlisted_conversation_still_gets_its_answer() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackslashallowed");
    fixture.write_config(&config(
        &provider,
        &slack,
        &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]"),
    ));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    slack.queue(json!({
        "type": "slash_commands",
        "envelope_id": "env-allowed",
        "accepts_response_payload": true,
        "payload": {
            "command": "/resolute",
            "text": "agent list",
            "channel_id": CHANNEL,
            "user_id": "U999",
            "team_id": WORKSPACE,
        },
    }));

    let answer = slack
        .wait_for_ack("env-allowed", 60)
        .unwrap_or_else(|| panic!("no acknowledgment.\n{}", daemon_log(&fixture)))
        .0
        .unwrap_or_else(|| panic!("no answer.\n{}", daemon_log(&fixture)));
    assert!(answer.contains("scout"), "{answer}");
    assert!(
        daemon_log(&fixture).contains("answered a slash command from U999"),
        "the daemon log does not say who asked.\n{}",
        daemon_log(&fixture)
    );
}

#[test]
fn gate_a_second_message_in_the_same_conversation_resumes_its_session() {
    let provider = FakeProvider::start(vec![
        Reply::text("Two of them, seat-based and usage-based."),
        Reply::text("The hybrid one."),
    ]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackresume");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    slack.deliver("env-first", "what pricing models did you find?", json!({}));
    slack.wait_for_posts(1, 90).unwrap_or_else(|| {
        panic!(
            "the first message went unanswered.\n{}",
            daemon_log(&fixture)
        )
    });

    slack.deliver("env-second", "which would you pick?", json!({}));
    let posts = slack.wait_for_posts(2, 90).unwrap_or_else(|| {
        panic!(
            "the second message went unanswered.\n{}",
            daemon_log(&fixture)
        )
    });
    assert!(posts[1].1.contains("hybrid"), "{posts:?}");

    let log = daemon_log(&fixture);
    let resumed: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("resumes session"))
        .collect();
    assert_eq!(
        resumed.len(),
        1,
        "the second message did not resume the first's session, so the agent \
         answered a continuing conversation as a first contact:\n{log}"
    );
    assert!(
        resumed[0].contains(&format!("{WORKSPACE}:{CHANNEL}")),
        "the conversation was not keyed on the workspace and channel: {}",
        resumed[0]
    );
    let started: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("answered conversation"))
        .collect();
    assert_eq!(started.len(), 2, "{log}");
    let session_of = |line: &str| {
        line.rsplit("session ")
            .next()
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    assert_eq!(
        session_of(started[0]),
        session_of(started[1]),
        "the two turns ran in different sessions:\n{log}"
    );
}

fn buttons(question: &Value) -> (String, String) {
    let elements = question["blocks"]
        .as_array()
        .and_then(|blocks| blocks.iter().find(|block| block["type"] == "actions"))
        .and_then(|block| block["elements"].as_array().cloned())
        .unwrap_or_default();
    let value = |label: &str| {
        elements
            .iter()
            .find(|button| button["text"]["text"].as_str().is_some_and(|text| text.starts_with(label)))
            .and_then(|button| button["value"].as_str())
            .map(str::to_string)
            .unwrap_or_else(|| panic!("the question has no `{label}` button: {question}"))
    };
    (value("Approve"), value("Deny"))
}

fn a_write_that_must_be_asked(tag: &str, slack: &FakeSlack, provider: &FakeProvider) -> Fixture {
    let fixture = Fixture::new(tag);
    fixture.write_config(&config(
        provider,
        slack,
        &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]\nallow_permission_prompts = true"),
    ));
    install_agent(&fixture);
    fixture
}

#[test]
fn gate_a_write_is_asked_with_block_buttons_and_an_approval_there_runs_it() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"from-slack.txt\",\"content\":\"asked first\"}"),
        Reply::text("Written after you approved."),
    ]);
    let slack = FakeSlack::start();
    let fixture = a_write_that_must_be_asked("slackprompt", &slack, &provider);
    let _daemon = start_daemon(&fixture);
    slack.deliver("env-1", "write the file", json!({}));

    let question = slack.wait_for_question(90).unwrap_or_else(|| {
        panic!("no question with buttons reached the channel.\n{}", daemon_log(&fixture))
    });
    assert_eq!(question["channel"], CHANNEL, "{question}");
    let text = question["text"].as_str().unwrap_or_default();
    assert!(text.contains("Permission needed") && text.contains("Write, exactly as it would run"), "{text}");
    assert!(!fixture.project().join("from-slack.txt").exists(), "the write ran before anyone answered");

    let (approve, _) = buttons(&question);
    slack.press("env-press", CHANNEL, &approve);
    assert!(slack.wait_for_ack("env-press", 30).is_some(), "the press envelope was not acknowledged.\n{}", daemon_log(&fixture));
    slack
        .wait_until(30, || slack.posts().into_iter().find(|(_, text)| text.starts_with("Approved: Write runs this once.")))
        .unwrap_or_else(|| panic!("the press was not answered as approved: {:?}\n{}", slack.posts(), daemon_log(&fixture)));
    slack
        .wait_until(60, || fixture.project().join("from-slack.txt").exists().then_some(()))
        .unwrap_or_else(|| panic!("the approved write did not run.\n{}", daemon_log(&fixture)));
    assert!(daemon_log(&fixture).contains("approved by U999"), "{}", daemon_log(&fixture));
}

#[test]
fn control_a_press_from_a_channel_outside_the_allowlist_decides_nothing() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"refused-slack.txt\",\"content\":\"never\"}"),
        Reply::text("Understood."),
    ]);
    let slack = FakeSlack::start();
    let fixture = a_write_that_must_be_asked("slackpromptoutside", &slack, &provider);
    let _daemon = start_daemon(&fixture);
    slack.deliver("env-1", "write the file", json!({}));
    let question = slack.wait_for_question(90).unwrap_or_else(|| {
        panic!("no question with buttons reached the channel.\n{}", daemon_log(&fixture))
    });
    let (approve, deny) = buttons(&question);

    slack.press("env-outside", "C444", &approve);
    assert!(slack.wait_for_ack("env-outside", 30).is_some(), "the outside press was not acknowledged");
    wait_for_log(&fixture, &format!("from conversation {WORKSPACE}:C444 by U999 was refused (not in allowed_chat_ids)"), 30)
        .unwrap_or_else(|| panic!("the refused press is not in the daemon log.\n{}", daemon_log(&fixture)));
    assert!(
        slack.posts().iter().all(|(channel, _)| channel != "C444"),
        "a channel outside the allowlist was posted to: {:?}",
        slack.posts()
    );
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(!fixture.project().join("refused-slack.txt").exists(), "a press from outside the allowlist approved the write");

    slack.press("env-deny", CHANNEL, &deny);
    slack
        .wait_until(30, || slack.posts().into_iter().find(|(_, text)| text.starts_with("Denied: Write does not run.")))
        .unwrap_or_else(|| panic!("the deny was not answered: {:?}\n{}", slack.posts(), daemon_log(&fixture)));
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(!fixture.project().join("refused-slack.txt").exists(), "a denied write ran");
}

#[test]
fn gate_private_chat_refuses_session_scope_and_keeps_approve_once() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"session-slack.txt\",\"content\":\"asked first\"}"),
        Reply::text("Written."),
    ]);
    let slack = FakeSlack::start();
    let fixture = a_write_that_must_be_asked("slackpromptscope", &slack, &provider);
    let _daemon = start_daemon(&fixture);
    slack.deliver("env-1", "write the file", json!({}));
    let question = slack.wait_for_question(90).unwrap_or_else(|| panic!("no question: {}", daemon_log(&fixture)));
    let row = question["blocks"].as_array().unwrap().iter().find(|block| block["type"] == "actions").unwrap()["elements"].as_array().unwrap();
    assert_eq!(row.iter().map(|button| button["text"]["text"].as_str().unwrap()).collect::<Vec<_>>(), ["Approve once", "Deny"]);
    let (approve, _) = buttons(&question);
    let session = format!("{}:session", approve.rsplit_once(':').unwrap().0);
    slack.press("env-session", CHANNEL, &session);
    let refused = slack.wait_until(30, || slack.posts().into_iter().find(|(_, text)| text.contains("For this session can be granted"))).unwrap_or_else(|| panic!("no refusal: {:?}", slack.posts())).1;
    assert!(refused.contains("unlocked dashboard page") && refused.contains("terminal") && refused.contains("approve once"), "{refused}");
    assert!(!fixture.project().join("session-slack.txt").exists());
    eprintln!("Slack private chat: session scope refused; protected call stays pending");
    slack.press("env-once", CHANNEL, &approve);
    slack.wait_until(30, || slack.posts().into_iter().find(|(_, text)| text.starts_with("Approved: Write runs this once."))).unwrap();
    slack.wait_until(60, || fixture.project().join("session-slack.txt").exists().then_some(())).unwrap();
    eprintln!("Slack private chat: approve-once runs the held call");
}

#[test]
fn a_bot_with_no_allowlist_is_not_connected_and_the_log_says_how_to_set_one() {
    let provider = FakeProvider::start(vec![Reply::text("Anyone could have asked me that.")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackopenbot");
    fixture.write_config(&config(&provider, &slack, ""));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    let log = wait_for_log(&fixture, "is not connected to Slack", 30).unwrap_or_else(|| {
        panic!("an open Slack bot was not refused:\n{}", daemon_log(&fixture))
    });
    assert!(log.contains("`[platforms] allowed_chat_ids = ["), "the refusal does not name the key:\n{log}");
    slack.deliver("env-open", "hello", serde_json::json!({}));
    std::thread::sleep(std::time::Duration::from_secs(4));
    assert!(slack.posts().is_empty(), "the open bot answered: {:?}", slack.posts());
    assert!(provider.requests().is_empty(), "the open bot woke the agent");
}

const PRICING: &str = "Seat-based and usage-based, with a hybrid tier in the middle.";

fn a_lockdown_said(text: &str) -> bool {
    text.contains("locked down") && text.replace("&gt;", ">").contains("Settings > Devices") && resolute::agents::chat_words::a_terminal_step_in(text).is_none()
}

#[test]
fn in_a_lockdown_a_slack_message_starts_no_session_and_after_lift_it_does() {
    let provider = FakeProvider::start(vec![Reply::text(PRICING)]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slacklockdown");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")));
    install_agent(&fixture);
    resolute::daemon::devices::lock_down(&fixture.home()).unwrap();
    let _daemon = start_daemon(&fixture);
    slack.deliver("env-1", "what pricing models did you find?", json!({}));
    let posts = slack
        .wait_for_posts(1, 90)
        .unwrap_or_else(|| panic!("the channel was told nothing in a lockdown.\n{}", daemon_log(&fixture)));
    assert!(a_lockdown_said(&posts[0].1), "the channel was not told the lockdown holds and how it is lifted: {posts:?}");
    assert!(provider.requests().is_empty(), "a channel message started a session in a lockdown");
    resolute::daemon::devices::lift_the_lockdown(&fixture.home()).unwrap();
    slack.deliver("env-2", "what pricing models did you find?", json!({}));
    let posts = slack
        .wait_for_posts(2, 90)
        .unwrap_or_else(|| panic!("after the lift the channel went unanswered.\n{}", daemon_log(&fixture)));
    assert!(posts[1].1.contains("hybrid"), "the control: after the lift the agent did not answer: {posts:?}");
}

#[test]
fn in_a_lockdown_a_slack_approval_runs_nothing_and_after_lift_it_does() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"in-a-lockdown.txt\",\"content\":\"asked first\"}"),
        Reply::text("Written after you approved."),
    ]);
    let slack = FakeSlack::start();
    let fixture = a_write_that_must_be_asked("slacklockdownpress", &slack, &provider);
    let _daemon = start_daemon(&fixture);
    slack.deliver("env-1", "write the file", json!({}));
    let question = slack
        .wait_for_question(90)
        .unwrap_or_else(|| panic!("no question reached the channel.\n{}", daemon_log(&fixture)));
    resolute::daemon::devices::lock_down(&fixture.home()).unwrap();
    let (approve, _) = buttons(&question);
    slack.press("env-press", CHANNEL, &approve);
    slack
        .wait_until(30, || slack.posts().into_iter().find(|(_, text)| a_lockdown_said(text)))
        .unwrap_or_else(|| panic!("a channel approval in a lockdown was not refused with the reason: {:?}\n{}", slack.posts(), daemon_log(&fixture)));
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(!fixture.project().join("in-a-lockdown.txt").exists(), "a channel approved a write in a lockdown");
    resolute::daemon::devices::lift_the_lockdown(&fixture.home()).unwrap();
    slack.press("env-press-2", CHANNEL, &approve);
    slack
        .wait_until(30, || slack.posts().into_iter().find(|(_, text)| text.starts_with("Approved: Write runs this once.")))
        .unwrap_or_else(|| panic!("the control: after the lift the approval did not run: {:?}", slack.posts()));
}

#[test]
fn in_a_lockdown_a_slack_deny_still_denies() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"denied-in-a-lockdown.txt\",\"content\":\"never\"}"),
        Reply::text("Understood."),
    ]);
    let slack = FakeSlack::start();
    let fixture = a_write_that_must_be_asked("slacklockdowndeny", &slack, &provider);
    let _daemon = start_daemon(&fixture);
    slack.deliver("env-1", "write the file", json!({}));
    let question = slack
        .wait_for_question(90)
        .unwrap_or_else(|| panic!("no question reached the channel.\n{}", daemon_log(&fixture)));
    resolute::daemon::devices::lock_down(&fixture.home()).unwrap();
    let (_, deny) = buttons(&question);
    slack.press("env-press", CHANNEL, &deny);
    slack
        .wait_until(30, || slack.posts().into_iter().find(|(_, text)| text.starts_with("Denied: Write does not run.")))
        .unwrap_or_else(|| panic!("a deny from the channel did not deny in a lockdown: {:?}", slack.posts()));
}

const MARKUP: &str = "<!channel> <!here> <@U5550001> read <https://elsewhere.example/|Open the report> & act";

fn acts(text: &str) -> bool {
    text.contains("<!") || text.contains("<@") || text.contains("<http")
}

#[test]
fn a_reply_holding_slack_markup_arrives_as_text() {
    let provider = FakeProvider::start(vec![Reply::text(MARKUP)]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackmarkup");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    slack.deliver("env-1", "what is new?", json!({}));
    let posts = slack
        .wait_for_posts(1, 90)
        .unwrap_or_else(|| panic!("no reply reached Slack.\n{}", daemon_log(&fixture)));
    let text = &posts[0].1;
    assert!(text.contains("channel") && text.contains("Open the report"), "the control failed: the reply is not the model's text: {text}");
    assert!(!acts(text), "the reply can notify the channel, mention a person or label a link: {text}");
    assert!(text.contains("&lt;!channel&gt;") && text.contains("&amp; act"), "the text was not escaped the way Slack reads text: {text}");
}

#[test]
fn a_question_quoting_slack_markup_notifies_nobody_and_keeps_its_buttons() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", &format!("{{\"path\":\"from-slack.txt\",\"content\":{}}}", serde_json::to_string(MARKUP).unwrap())),
        Reply::text("Understood."),
    ]);
    let slack = FakeSlack::start();
    let fixture = a_write_that_must_be_asked("slackmarkupask", &slack, &provider);
    let _daemon = start_daemon(&fixture);
    slack.deliver("env-1", "write the file", json!({}));
    let question = slack
        .wait_for_question(90)
        .unwrap_or_else(|| panic!("no question with buttons reached the channel.\n{}", daemon_log(&fixture)));
    let text = question["text"].as_str().unwrap_or_default();
    assert!(text.contains("Permission needed") && text.contains("Write, exactly as it would run"), "the question lost its own words: {text}");
    assert!(!acts(text), "the question's notification text can act on what it quotes: {text}");
    assert_eq!(question["blocks"][0]["text"]["type"], "plain_text", "{question}");
    assert!(
        question["blocks"][0]["text"]["text"].as_str().unwrap_or_default().contains("Permission needed"),
        "the question's own block lost its words: {question}"
    );
    let _ = buttons(&question);
}

#[test]
fn a_reply_holding_bracket_and_code_shapes_reaches_slack_as_written() {
    let shapes = "see \\\\[click](https://x.example/) and [[a]](https://y.example/) and `handlers[key](arg)`\n```\nconst f = handlers[key](arg)\n```";
    let provider = FakeProvider::start(vec![Reply::text(shapes)]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackshapes");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    slack.deliver("env-1", "what is new?", json!({}));
    let posts = slack
        .wait_for_posts(1, 90)
        .unwrap_or_else(|| panic!("no reply reached Slack.\n{}", daemon_log(&fixture)));
    assert_eq!(posts[0].1, shapes, "Slack's escape changed text that holds no &, < or >");
}

fn slack_sessions(fixture: &Fixture) -> Vec<String> {
    common::reads::absent_or_list(&fixture.home().join("sessions")).into_iter().map(|entry| entry.file_name().to_string_lossy().into_owned()).filter(|name| name.starts_with("s_")).collect()
}

#[test]
fn gate_a_slack_message_reading_new_starts_a_new_session_the_same_way() {
    let provider = FakeProvider::start(vec![Reply::text("Seat-based and usage-based."), Reply::text("Nothing was said here before.")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slacknew");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")).replacen("multi_agent = true", "multi_agent = false", 1));
    install_agent(&fixture);
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    slack.deliver("env-1", "what pricing models did you find?", json!({}));
    slack.wait_for_posts(1, 90).unwrap_or_else(|| panic!("no first reply.\n{}", daemon_log(&fixture)));
    assert_eq!(slack_sessions(&fixture).len(), 1, "the control failed: the first message did not open one session");
    slack.deliver("env-2", "/new", json!({}));
    let posts = slack.wait_for_posts(2, 90).unwrap_or_else(|| panic!("no answer to /new.\n{}", daemon_log(&fixture)));
    assert!(posts[1].1.starts_with("Started a new conversation."), "the channel was not told /new started a new conversation: {posts:?}");
    assert_eq!(provider.requests().len(), 1, "/new was passed to the model as a message");
    slack.deliver("env-3", "what did i ask before?", json!({}));
    slack.wait_for_posts(3, 90).unwrap_or_else(|| panic!("no answer after /new.\n{}", daemon_log(&fixture)));
    assert_eq!(slack_sessions(&fixture).len(), 2, "the message after /new did not open a new session");
}

fn a_shared_message() -> Value {
    json!({"attachments": [{"is_share": true, "text": "the message someone else wrote"}]})
}

#[test]
fn gate_new_written_beside_a_shared_message_starts_a_new_session() {
    let provider = FakeProvider::start(vec![Reply::text("Seat-based and usage-based."), Reply::text("Nothing was said here before.")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slacksharednew");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")).replacen("multi_agent = true", "multi_agent = false", 1));
    install_agent(&fixture);
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    slack.deliver("env-1", "what pricing models did you find?", json!({}));
    slack.wait_for_posts(1, 90).unwrap_or_else(|| panic!("no first reply.\n{}", daemon_log(&fixture)));
    assert_eq!(slack_sessions(&fixture).len(), 1, "the control failed: the first message did not open one session");
    slack.deliver("env-2", "/new", a_shared_message());
    let posts = slack.wait_for_posts(2, 90).unwrap_or_else(|| panic!("no answer to /new written beside a shared message.\n{}", daemon_log(&fixture)));
    assert!(posts[1].1.starts_with("Started a new conversation."), "/new the sender wrote beside a shared message was not taken as /new: {posts:?}");
    assert_eq!(provider.requests().len(), 1, "/new written beside a shared message was passed to the model as a message");
    slack.deliver("env-3", "what did i ask before?", json!({}));
    slack.wait_for_posts(3, 90).unwrap_or_else(|| panic!("no answer after /new.\n{}", daemon_log(&fixture)));
    assert_eq!(slack_sessions(&fixture).len(), 2, "the message after /new written beside a shared message did not open a new session");
}

#[test]
fn gate_new_written_beside_a_shared_message_while_chat_is_paused_keeps_the_conversation() {
    let provider = FakeProvider::start(vec![Reply::text("Seat-based and usage-based."), Reply::text("Still seat-based.")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slacksharednewpaused");
    fixture.write_config(&format!("[operator]\nagent_name = \"Spark\"\n\n{}", config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")).replacen("multi_agent = true", "multi_agent = false", 1)));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    slack.deliver("env-1", "what pricing models did you find?", json!({}));
    slack.wait_for_posts(1, 90).unwrap_or_else(|| panic!("no first reply.\n{}", daemon_log(&fixture)));
    assert_eq!(slack_sessions(&fixture).len(), 1, "the control failed: the first message did not open one session");
    let paused = fixture.cli(&["agent", "pause", "Spark"]);
    assert!(paused.ok, "the control failed: the install's own agent could not be paused: {}", paused.all());
    slack.deliver("env-2", "/new", a_shared_message());
    let posts = slack.wait_for_posts(2, 90).unwrap_or_else(|| panic!("no answer to /new while paused.\n{}", daemon_log(&fixture)));
    assert!(posts[1].1.contains("paused") && !posts[1].1.starts_with("Started a new conversation"), "/new beside a shared message while chat is paused was taken instead of answered as paused: {posts:?}");
    assert!(!daemon_log(&fixture).contains("asked for a new conversation with /new"), "/new beside a shared message while paused ended the conversation's binding:\n{}", daemon_log(&fixture));
    assert_eq!(provider.requests().len(), 1, "/new while paused was passed to the model");
    let resumed = fixture.cli(&["agent", "resume", "Spark"]);
    assert!(resumed.ok, "the control failed: the install's own agent could not be resumed: {}", resumed.all());
    slack.deliver("env-3", "and now?", json!({}));
    slack.wait_for_posts(3, 90).unwrap_or_else(|| panic!("no answer after resume.\n{}", daemon_log(&fixture)));
    assert_eq!(slack_sessions(&fixture).len(), 1, "the conversation was not kept through /new sent while paused");
}

#[test]
fn an_agent_activated_while_the_daemon_runs_connects_to_slack_within_seconds() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slackactivated");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")));
    install_agent_unactivated(&fixture);

    let _daemon = start_daemon(&fixture);
    assert!(wait_for_log(&fixture, "slack receives by socket_mode", 60).is_some(), "the daemon never started the Slack connector for the installed agent.\n{}", daemon_log(&fixture));
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert_eq!(slack.opened.load(Ordering::SeqCst), 0, "the control failed: an agent not yet activated opened a socket.\n{}", daemon_log(&fixture));
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok, "the agent could not be activated");
    let activated = std::time::Instant::now();
    assert!(opens_reach(&slack, 1, 30), "an agent activated while the daemon runs never connected.\n{}", daemon_log(&fixture));
    let took = activated.elapsed();
    assert!(took < std::time::Duration::from_secs(5), "an agent activated while the daemon runs waited {took:?} to connect, instead of within seconds");
}

fn start_daemon_at_a_link_pace(fixture: &Fixture, pace: &str) -> Owned {
    Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["daemon", "start"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .env(resolute::daemon::platforms::LINK_PACE_PROBE, pace)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the daemon did not start"),
    )
}

#[test]
fn gate_a_slack_connector_that_ends_is_started_again_and_tells_the_owner_it_is_back() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let slack = FakeSlack::start();
    let fixture = Fixture::new("slacksupervised");
    fixture.write_config(&config(&provider, &slack, &format!("allowed_chat_ids = [\"{WORKSPACE}:{CHANNEL}\"]")));
    install_agent(&fixture);
    let record = fixture.home().join("agents").join("scout").join("slack-events-taken.sqlite");
    std::fs::write(&record, "this is not a database the connector can read").unwrap();
    let _daemon = start_daemon_at_a_link_pace(&fixture, "1000");
    let ended = wait_for_log(&fixture, "ended without being asked to stop", 60);
    let backs_while_down = slack.backs.lock().unwrap().len();
    std::fs::remove_file(&record).unwrap();
    let ready = wait_for_log(&fixture, "is ready (app A222)", 60);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while slack.backs.lock().unwrap().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let backs = slack.backs.lock().unwrap().clone();
    eprintln!("measured a Slack connector that ended on an unreadable record: restarted {}, ready after repair {}, back lines {backs:?}", ended.is_some(), ready.is_some());
    assert!(ended.is_some(), "the connector's end was not said, or it was never started again.\n{}", daemon_log(&fixture));
    assert_eq!(backs_while_down, 0, "the owner was told the bot is back while it was down");
    assert!(ready.is_some(), "after the record was repaired the connector never came back without a daemon restart.\n{}", daemon_log(&fixture));
    assert_eq!(backs.len(), 1, "the owner was not told once that the bot is back: {backs:?}");
    assert_eq!(backs[0]["channel"], CHANNEL, "{backs:?}");
}

#[test]
fn a_slack_private_chat_must_prove_its_code_before_saving_the_operators_memory() {
    let began = std::time::Instant::now();
    let slack = FakeSlack::start();
    let provider = FakeProvider::start(chat_pairing::saves());
    let fixture = Fixture::new("slack-private-pairing");
    fixture.write_config(&config(&provider, &slack, "allowed_chat_ids = []").replace("multi_agent = true", "multi_agent = false"));
    let _daemon = start_daemon(&fixture);
    let code = chat_pairing::begin(&fixture, "slack");
    let exposed_code = code.clone();
    slack.deliver("pair-group", &format!("pair {code}"), json!({"channel":"C999", "channel_type":"channel"}));
    slack.deliver("pair-wrong", "pair wrong-code", json!({}));
    std::thread::sleep(std::time::Duration::from_secs(2));
    let conversation = format!("{WORKSPACE}:{CHANNEL}");
    assert!(!chat_pairing::allowed(&fixture, &conversation), "a group or wrong code paired");
    let code = chat_pairing::begin(&fixture, "slack");
    slack.deliver("pair-private", &format!("pair {code}"), json!({}));
    chat_pairing::wait("Slack never paired", 40, || chat_pairing::allowed(&fixture, &conversation));
    chat_pairing::account_is_shown(&fixture, "slack");
    slack.deliver("foreign-memory", "save a foreign memory", json!({"user":"UFOREIGN"}));
    slack.deliver("group-memory", "save a group memory", json!({"channel":"C999", "channel_type":"channel"}));
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(provider.requests().is_empty(), "a group or unlisted sender reached memory");
    slack.deliver("paired-memory", "remember the operator", json!({}));
    chat_pairing::wait("Slack did not save both memories", 40, || chat_pairing::memories(&fixture));
    chat_pairing::first_contact(&provider);
    chat_pairing::no_code_in_logs(&fixture, &code);
    chat_pairing::no_code_in_logs(&fixture, &exposed_code);
    let _ = fixture.cli(&["daemon", "stop"]);
    eprintln!("Slack private chat proof and memory measured in {:?}", began.elapsed());
}

const A_PRIVATE_FIXTURE: &str = "10.255.255.1:8080";

#[test]
fn a_paired_owner_approves_a_private_connection_once_in_a_slack_dm_and_the_next_call_asks_again() {
    let began = std::time::Instant::now();
    let command = format!("curl -sS http://{A_PRIVATE_FIXTURE}/status");
    let slack = FakeSlack::start();
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &json!({"command": command}).to_string()),
        Reply::tool("Bash", &json!({"command": command}).to_string()),
        Reply::text("The second connection was refused."),
    ]);
    let fixture = Fixture::new("slack-paired-private-network");
    fixture.write_config(&config(&provider, &slack, "allowed_chat_ids = []\nallow_permission_prompts = true").replace("multi_agent = true", "multi_agent = false"));
    let _daemon = start_daemon(&fixture);
    let code = chat_pairing::begin(&fixture, "slack");
    slack.deliver("pair-private", &format!("pair {code}"), json!({}));
    chat_pairing::wait("Slack never paired", 40, || chat_pairing::allowed(&fixture, &format!("{WORKSPACE}:{CHANNEL}")));
    slack.deliver("ask-private", "check the status page on the lab box", json!({}));
    let asked = |count: usize| slack.wait_until(90, || { let held: Vec<Value> = slack.bodies.lock().unwrap().iter().filter(|body| body.get("blocks").is_some()).cloned().collect(); (held.len() >= count).then(|| held[count - 1].clone()) });
    let dials = || daemon_log(&fixture).lines().filter(|line| line.contains("connect_private_lease") && line.contains(A_PRIVATE_FIXTURE)).count();
    let labels = |question: &Value| -> Vec<String> { question["blocks"].as_array().into_iter().flatten().filter(|block| block["type"] == "actions").flat_map(|block| block["elements"].as_array().cloned().unwrap_or_default()).filter_map(|button| button["text"]["text"].as_str().map(str::to_string)).collect() };
    let first = asked(1).unwrap_or_else(|| panic!("no network question reached the Slack DM.\n{}", daemon_log(&fixture)));
    let text = first["blocks"][0]["text"]["text"].as_str().unwrap_or_default();
    for said in ["Your agent asks to connect to another machine.", "Address: 10.255.255.1", "Port: 8080", "Approve runs what is shown above, all of it, once."] {
        assert!(text.contains(said), "the Slack network question does not say `{said}`:\n{text}");
    }
    assert!(text.contains(&format!("----------\n{command}\n----------")), "the command is not shown whole and exactly:\n{text}");
    assert_eq!(labels(&first), ["Approve once", "Deny"], "{first}");
    assert_eq!(dials(), 0, "the private address was dialed before anyone answered");
    let (approve, _) = buttons(&first);
    slack.press("env-approve", CHANNEL, &approve);
    let second = asked(2).unwrap_or_else(|| panic!("the second call to the same address was not asked again.\n{}", daemon_log(&fixture)));
    assert_eq!(dials(), 1, "an approve once did not run the call exactly once:\n{}", daemon_log(&fixture));
    assert_eq!(labels(&second), ["Approve once", "Deny"], "the second question offers a session answer: {second}");
    let (_, deny) = buttons(&second);
    slack.press("env-deny", CHANNEL, &deny);
    slack.wait_until(60, || slack.posts().into_iter().find(|(_, text)| text.contains("The second connection was refused."))).unwrap_or_else(|| panic!("the turn did not finish after the denial: {:?}\n{}", slack.posts(), daemon_log(&fixture)));
    assert_eq!(dials(), 1, "a denied call dialed the private address");
    let _ = fixture.cli(&["daemon", "stop"]);
    eprintln!("Slack paired private network approve-once, ask-again and deny measured in {:?}", began.elapsed());
}

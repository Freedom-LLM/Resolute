#[path = "common/chat_pairing.rs"]
mod chat_pairing;
use std::io::Write;
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

mod common;
use common::processes::Owned;

use common::{FakeProvider, Fixture, Reply};

const APPLICATION: &str = "1234567890";
const TOKEN: &str = "discord-bot-token-value";
const GUILD: &str = "999";
const CHANNEL: &str = "555";

struct FakeDiscord {
    rest_port: u16,
    gateway_port: u16,
    pending: Arc<Mutex<Vec<Value>>>,
    sent: Arc<Mutex<Vec<Value>>>,
    received: Arc<Mutex<Vec<Value>>>,
    authorized: Arc<AtomicUsize>,
    channel_type: Arc<AtomicUsize>,
    refuse_identity: Arc<std::sync::atomic::AtomicBool>,
    another_bot: Arc<std::sync::atomic::AtomicBool>,
    gateway_refuses: Arc<std::sync::atomic::AtomicBool>,
    gateway_connects: Arc<AtomicUsize>,
    next_gateway_goes_quiet: Arc<std::sync::atomic::AtomicBool>,
    timeline: Arc<Mutex<Vec<(std::time::Instant, String, Value)>>>,
    hello_interval: Arc<std::sync::atomic::AtomicU64>,
    _rest: std::thread::JoinHandle<()>,
    _gateway: std::thread::JoinHandle<()>,
}

impl FakeDiscord {
    fn start() -> FakeDiscord {
        let rest = TcpListener::bind(("127.0.0.1", 0)).expect("no free port");
        let gateway = TcpListener::bind(("127.0.0.1", 0)).expect("no free port");
        let rest_port = rest.local_addr().unwrap().port();
        let gateway_port = gateway.local_addr().unwrap().port();

        let pending: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let sent: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let received: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let authorized = Arc::new(AtomicUsize::new(0));
        let channel_type = Arc::new(AtomicUsize::new(1));
        let type_for_rest = Arc::clone(&channel_type);

        let sent_for_rest = Arc::clone(&sent);
        let authorized_for_rest = Arc::clone(&authorized);
        let refuse_identity = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let refusing_for_rest = Arc::clone(&refuse_identity);
        let another_bot = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let another_for_rest = Arc::clone(&another_bot);
        let timeline: Arc<Mutex<Vec<(std::time::Instant, String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
        let timeline_for_rest = Arc::clone(&timeline);
        let rest_thread = std::thread::spawn(move || {
            for stream in rest.incoming() {
                let Ok(mut stream) = stream else { continue };
                let Some((request_line, headers, body)) = read_http_message(&mut stream) else {
                    continue;
                };
                if headers
                    .iter()
                    .any(|line| line.to_ascii_lowercase().starts_with("authorization: bot "))
                {
                    authorized_for_rest.fetch_add(1, Ordering::SeqCst);
                }
                let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                if request_line.contains("/typing") || request_line.contains("/messages") {
                    let path = request_line.split_whitespace().nth(1).unwrap_or_default().to_string();
                    timeline_for_rest.lock().unwrap().push((std::time::Instant::now(), path, parsed.clone()));
                }
                let refused = request_line.contains("/users/@me") && refusing_for_rest.load(Ordering::SeqCst);
                let reply = if refused {
                    json!({"message": "401: Unauthorized", "code": 0})
                } else if request_line.contains("/users/@me") && another_for_rest.load(Ordering::SeqCst) {
                    json!({"id": "5550001112", "username": "someone-elses-bot", "bot": true})
                } else if request_line.contains("/users/@me") {
                    json!({"id": APPLICATION, "username": "scout-bot", "bot": true})
                } else if request_line.starts_with("GET ") && request_line.contains("/channels/") {
                    json!({"id":CHANNEL,"type":type_for_rest.load(Ordering::SeqCst)})
                } else if request_line.contains("/users/") {
                    json!({"id":"42","username":"river","global_name":"River Vale"})
                } else if request_line.contains("/applications/@me") {
                    json!({"id": APPLICATION, "name": "scout"})
                } else if request_line.contains("/callback") {
                    sent_for_rest.lock().unwrap().push(json!({
                        "callback": parsed.get("data").and_then(|d| d.get("content")).cloned()
                            .unwrap_or(Value::Null),
                        "flags": parsed.get("data").and_then(|d| d.get("flags")).cloned()
                            .unwrap_or(Value::Null),
                        "allowed_mentions": parsed.get("data").and_then(|d| d.get("allowed_mentions")).cloned()
                            .unwrap_or(Value::Null),
                    }));
                    Value::Null
                } else if request_line.contains("/attachments/") {
                    json!("INBOUND-NOTES")
                } else if request_line.contains("/messages") {
                    sent_for_rest.lock().unwrap().push(parsed.clone());
                    json!({"id": "1", "content": parsed.get("content").cloned().unwrap_or(Value::Null)})
                } else {
                    json!({"message": "unknown route"})
                };
                let payload = match reply.as_str() {
                    Some(raw) => raw.to_string(),
                    None => reply.to_string(),
                };
                let response = format!(
                    "HTTP/1.1 {} \r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                    if refused { "401 Unauthorized" } else { "200 OK" },
                    payload.len(),
                    payload
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });

        let pending_for_gateway = Arc::clone(&pending);
        let received_for_gateway = Arc::clone(&received);
        let gateway_refuses = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let gateway_connects = Arc::new(AtomicUsize::new(0));
        let refusing_for_gateway = Arc::clone(&gateway_refuses);
        let connects_for_gateway = Arc::clone(&gateway_connects);
        let next_gateway_goes_quiet = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let quiet_for_gateway = Arc::clone(&next_gateway_goes_quiet);
        let hello_interval = Arc::new(std::sync::atomic::AtomicU64::new(900));
        let interval_for_gateway = Arc::clone(&hello_interval);
        let gateway_thread = std::thread::spawn(move || {
            for stream in gateway.incoming() {
                let Ok(stream) = stream else { continue };
                connects_for_gateway.fetch_add(1, Ordering::SeqCst);
                let pending = Arc::clone(&pending_for_gateway);
                let received = Arc::clone(&received_for_gateway);
                let refusing = refusing_for_gateway.load(Ordering::SeqCst);
                let quiet = Arc::clone(&quiet_for_gateway);
                let interval = interval_for_gateway.load(Ordering::SeqCst);
                std::thread::spawn(move || serve_gateway(stream, pending, received, refusing, quiet, interval));
            }
        });

        FakeDiscord {
            rest_port,
            gateway_port,
            pending,
            sent,
            received,
            authorized,
            channel_type,
            refuse_identity,
            another_bot,
            gateway_refuses,
            gateway_connects,
            next_gateway_goes_quiet,
            timeline,
            hello_interval,
            _rest: rest_thread,
            _gateway: gateway_thread,
        }
    }

    fn api_base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.rest_port)
    }

    fn gateway_url(&self) -> String {
        format!("ws://127.0.0.1:{}", self.gateway_port)
    }

    fn deliver(&self, sequence: u64, text: &str, from_bot: bool) {
        self.pending.lock().unwrap().push(json!({
            "op": 0,
            "s": sequence,
            "t": "MESSAGE_CREATE",
            "d": {
                "id": sequence.to_string(),
                "channel_id": CHANNEL,
                "guild_id": GUILD,
                "content": text,
                "author": {"id": "42", "username": "member", "bot": from_bot}
            }
        }));
    }

    fn deliver_attachment(&self, sequence: u64, text: &str, file_name: &str) {
        self.pending.lock().unwrap().push(json!({
            "op": 0,
            "s": sequence,
            "t": "MESSAGE_CREATE",
            "d": {
                "id": sequence.to_string(),
                "channel_id": CHANNEL,
                "guild_id": GUILD,
                "content": text,
                "author": {"id": "42", "username": "member", "bot": false},
                "attachments": [{"id": "9", "filename": file_name, "size": 13, "content_type": "text/plain", "url": format!("{}/attachments/{CHANNEL}/9/{file_name}", self.api_base_url())}]
            }
        }));
    }

    fn sent(&self) -> Vec<Value> {
        self.sent.lock().unwrap().clone()
    }

    fn timeline(&self) -> Vec<(std::time::Instant, String, Value)> {
        self.timeline.lock().unwrap().clone()
    }

    fn deliver_interaction(&self, sequence: u64, channel: &str) {
        self.pending.lock().unwrap().push(json!({
            "op": 0,
            "s": sequence,
            "t": "INTERACTION_CREATE",
            "d": {
                "id": format!("i{sequence}"),
                "token": "interaction-token",
                "member": {"user": {"id": "42"}},
                "type": 2,
                "channel_id": channel,
                "guild_id": GUILD,
                "data": {
                    "name": "resolute",
                    "options": [{
                        "name": "agent",
                        "type": 2,
                        "options": [{"name": "list", "type": 1}],
                    }],
                },
            }
        }));
    }

    fn press(&self, sequence: u64, channel: &str, custom_id: &str) {
        self.pending.lock().unwrap().push(json!({
            "op": 0,
            "s": sequence,
            "t": "INTERACTION_CREATE",
            "d": {
                "id": format!("p{sequence}"),
                "token": "press-token",
                "type": 3,
                "channel_id": channel,
                "guild_id": GUILD,
                "member": {"user": {"id": "42", "username": "member"}},
                "data": {"custom_id": custom_id, "component_type": 2},
            }
        }));
    }

    fn wait_for_question(&self, seconds: u64) -> Option<Value> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
        while std::time::Instant::now() < deadline {
            if let Some(asked) = self.sent().into_iter().find(|sent| sent.get("components").is_some()) {
                return Some(asked);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        None
    }

    fn wait_for_callback_saying(&self, said: &str, seconds: u64) -> Option<String> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
        while std::time::Instant::now() < deadline {
            if let Some(found) = self.callbacks().into_iter().find(|body| body.contains(said)) {
                return Some(found);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        None
    }

    fn callbacks(&self) -> Vec<String> {
        self.sent()
            .into_iter()
            .filter_map(|body| {
                body.get("callback")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect()
    }

    fn wait_for_callback(&self, seconds: u64) -> Option<String> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
        while std::time::Instant::now() < deadline {
            if let Some(first) = self.callbacks().into_iter().next() {
                return Some(first);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        None
    }

    fn received(&self) -> Vec<Value> {
        self.received.lock().unwrap().clone()
    }

    fn wait_for_replies(&self, count: usize, seconds: u64) -> Option<Vec<Value>> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
        while std::time::Instant::now() < deadline {
            let sent = self.sent();
            if sent.len() >= count {
                return Some(sent);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        None
    }

    fn wait_for_op(&self, opcode: u64, seconds: u64) -> Option<Value> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
        while std::time::Instant::now() < deadline {
            if let Some(found) = self
                .received()
                .into_iter()
                .find(|payload| payload.get("op").and_then(Value::as_u64) == Some(opcode))
            {
                return Some(found);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        None
    }

    fn count_op(&self, opcode: u64) -> usize {
        self.received()
            .iter()
            .filter(|payload| payload.get("op").and_then(Value::as_u64) == Some(opcode))
            .count()
    }
}

fn serve_gateway(
    stream: std::net::TcpStream,
    pending: Arc<Mutex<Vec<Value>>>,
    received: Arc<Mutex<Vec<Value>>>,
    refusing: bool,
    quiet: Arc<std::sync::atomic::AtomicBool>,
    interval: u64,
) {
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(100)));
    let Ok(mut socket) = tungstenite::accept(stream) else {
        return;
    };
    let hello = json!({"op": 10, "d": {"heartbeat_interval": interval}});
    if socket
        .send(tungstenite::Message::Text(hello.to_string().into()))
        .is_err()
    {
        return;
    }

    let mut ready_sent = false;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while std::time::Instant::now() < deadline {
        if ready_sent && quiet.swap(false, Ordering::SeqCst) {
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
                let opcode = payload
                    .get("op")
                    .and_then(Value::as_u64)
                    .unwrap_or(u64::MAX);
                received.lock().unwrap().push(payload);
                match opcode {
                    2 if refusing => {
                        let _ = socket.close(Some(tungstenite::protocol::CloseFrame {
                            code: tungstenite::protocol::frame::coding::CloseCode::from(4004),
                            reason: "Authentication failed.".into(),
                        }));
                        let _ = socket.flush();
                        std::thread::sleep(std::time::Duration::from_millis(200));
                        return;
                    }
                    2 | 6 => {
                        if !ready_sent {
                            let ready = json!({
                                "op": 0, "s": 1, "t": "READY",
                                "d": {"session_id": "gateway-session", "user": {"id": APPLICATION}}
                            });
                            let _ =
                                socket.send(tungstenite::Message::Text(ready.to_string().into()));
                            ready_sent = true;
                        }
                    }
                    1 => {
                        let ack = json!({"op": 11});
                        let _ = socket.send(tungstenite::Message::Text(ack.to_string().into()));
                    }
                    _ => {}
                }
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
        if ready_sent {
            let queued: Vec<Value> = std::mem::take(&mut *pending.lock().unwrap());
            for dispatch in queued {
                let _ = socket.send(tungstenite::Message::Text(dispatch.to_string().into()));
            }
        }
    }
    let _ = socket.close(None);
}

fn read_http_message(stream: &mut std::net::TcpStream) -> Option<(String, Vec<String>, String)> {
    use std::io::Read;
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let read = loop { match stream.read(&mut chunk) { Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue, other => break other.ok()? } };
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        let text = String::from_utf8_lossy(&buffer).to_string();
        let Some(head_end) = text.find("\r\n\r\n") else {
            continue;
        };
        let head = &text[..head_end];
        let body_so_far = &text[head_end + 4..];
        let length: usize = head
            .lines()
            .find(|line| line.to_ascii_lowercase().starts_with("content-length:"))
            .and_then(|line| line.split(':').nth(1))
            .and_then(|value| value.trim().parse().ok())
            .unwrap_or(0);
        if body_so_far.len() >= length {
            let mut lines = head.lines();
            let request_line = lines.next().unwrap_or_default().to_string();
            let headers: Vec<String> = lines.map(str::to_string).collect();
            return Some((request_line, headers, body_so_far[..length].to_string()));
        }
    }
    None
}

fn config(provider: &FakeProvider, discord: &FakeDiscord, allowed: &str) -> String {
    format!(
        "[agent_runtime]\nmulti_agent = true\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [platforms]\nallowed_user_ids = [\"42\"]\n{allowed}\n\n\
         [platforms.discord]\ntoken = \"{TOKEN}\"\napi_base_url = \"{}\"\n\
         gateway_url = \"{}\"\n",
        provider.base_url(),
        discord.api_base_url(),
        discord.gateway_url()
    )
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
             [platforms]\ndiscord = \"{APPLICATION}\"\n"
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
fn gate_with_multi_agent_off_a_discord_message_is_answered_by_the_install_own_agent() {
    let provider = FakeProvider::start(vec![Reply::text("Seat-based and usage-based, with a hybrid tier in the middle.")]);
    let discord = FakeDiscord::start();
    let fixture = Fixture::new("discordownagent");
    fixture.write_config(&config(&provider, &discord, &format!("allowed_chat_ids = [\"{GUILD}:{CHANNEL}\"]")).replacen("multi_agent = true", "multi_agent = false", 1));
    install_agent(&fixture);
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    discord.deliver(2, "what pricing models did you find?", false);
    let sent = discord.wait_for_replies(1, 90).unwrap_or_else(|| panic!("no reply reached Discord from the install's own agent.\n{}", daemon_log(&fixture)));
    assert!(sent[0]["content"].as_str().unwrap_or_default().contains("hybrid"), "the reply is not what the model said: {:?}", sent[0]);
    let body = serde_json::to_string(&provider.requests()[0]).unwrap();
    assert!(body.contains("what pricing models did you find?"), "the platform message is not in what was sent: {body}");
    assert!(!body.contains("Scout validates every source"), "an installed agent answered with multi-agent off: {body}");
}

#[test]
fn gate_a_discord_message_is_answered_by_the_agent() {
    let provider = FakeProvider::start(vec![Reply::text(
        "Seat-based and usage-based, with a hybrid tier in the middle.",
    )]);
    let discord = FakeDiscord::start();
    let fixture = Fixture::new("discordgate");
    fixture.write_config(&config(
        &provider,
        &discord,
        &format!("allowed_chat_ids = [\"{GUILD}:{CHANNEL}\"]"),
    ));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    discord.deliver(2, "what pricing models did you find?", false);

    let sent = discord
        .wait_for_replies(1, 90)
        .unwrap_or_else(|| panic!("no reply reached Discord.\n{}", daemon_log(&fixture)));
    assert!(
        sent[0]["content"]
            .as_str()
            .unwrap_or_default()
            .contains("hybrid"),
        "the reply is not what the model said: {:?}",
        sent[0]
    );

    let requests = provider.requests();
    assert!(!requests.is_empty(), "the agent never called the model");
    let body = serde_json::to_string(&requests[0]).unwrap();
    assert!(
        body.contains("what pricing models did you find?"),
        "the platform message is not in what was sent: {body}"
    );
    assert!(
        body.contains("Scout validates every source"),
        "the agent's persona did not reach the model: {body}"
    );

    assert_eq!(discord.sent().len(), 1);
    assert!(
        discord.authorized.load(Ordering::SeqCst) >= 1,
        "no request carried an `Authorization: Bot` header"
    );

    let status = fixture.cli(&["agent", "status", "scout"]);
    assert!(status.ok, "agent status failed: {}", status.all());
    assert!(
        status
            .stdout
            .contains(&format!("discord: connected as application {APPLICATION}")),
        "status does not show the live Discord channel: {}",
        status.stdout
    );
    assert!(
        !status.stdout.contains("telegram:"),
        "status claims a Telegram channel this agent does not have: {}",
        status.stdout
    );
}

#[test]
fn gate_a_file_attached_in_discord_is_kept_in_the_session_and_its_path_is_in_the_message() {
    let provider = FakeProvider::start(vec![Reply::text("The notes are read.")]);
    let discord = FakeDiscord::start();
    let fixture = Fixture::new("discordfile");
    fixture.write_config(&config(&provider, &discord, &format!("allowed_chat_ids = [\"{GUILD}:{CHANNEL}\"]")));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    discord.deliver_attachment(2, "please read the notes", "notes.txt");
    discord.wait_for_replies(1, 90).unwrap_or_else(|| panic!("no reply reached Discord.\n{}", daemon_log(&fixture)));
    let asked = serde_json::to_string(&provider.requests()[0]).unwrap();
    assert!(asked.contains("please read the notes"), "the control failed: the message is not in what was sent: {asked}");
    let at = asked.find("[File sent on the platform, saved at ").unwrap_or_else(|| panic!("the kept file's path is not in the message: {asked}\n{}", daemon_log(&fixture)));
    let kept = asked[at..].trim_start_matches("[File sent on the platform, saved at ").split(']').next().unwrap().to_string();
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), "INBOUND-NOTES", "the kept file is not what was attached in Discord: {kept}");
}

#[test]
fn gate_the_connector_identifies_with_message_content_and_keeps_the_socket_alive() {
    let provider = FakeProvider::start(vec![Reply::text("Noted.")]);
    let discord = FakeDiscord::start();
    let fixture = Fixture::new("discordidentify");
    fixture.write_config(&config(&provider, &discord, &format!("allowed_chat_ids = [\"{GUILD}:{CHANNEL}\"]")));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);

    let identify = discord
        .wait_for_op(2, 60)
        .unwrap_or_else(|| panic!("the connector never identified.\n{}", daemon_log(&fixture)));
    let intents = identify["d"]["intents"].as_u64().unwrap_or_default();
    assert_eq!(
        intents & (1 << 15),
        1 << 15,
        "IDENTIFY did not ask for MESSAGE_CONTENT: {identify}"
    );
    assert_eq!(
        intents & (1 << 9),
        1 << 9,
        "IDENTIFY did not ask for GUILD_MESSAGES: {identify}"
    );
    assert_eq!(
        identify["d"]["token"].as_str(),
        Some(TOKEN),
        "IDENTIFY did not carry the configured token"
    );

    assert!(
        discord.wait_for_op(1, 30).is_some(),
        "the connector sent no heartbeat.\n{}",
        daemon_log(&fixture)
    );
    std::thread::sleep(std::time::Duration::from_secs(3));
    let beats = discord.count_op(1);
    assert!(
        beats >= 2,
        "only {beats} heartbeat(s) in three seconds of a 900ms interval: the \
         connector is not keeping the connection alive.\n{}",
        daemon_log(&fixture)
    );
}

#[test]
fn control_the_bots_own_message_is_not_answered() {
    let provider = FakeProvider::start(vec![Reply::text("This reply is never reached.")]);
    let discord = FakeDiscord::start();
    let fixture = Fixture::new("discordecho");
    fixture.write_config(&config(&provider, &discord, &format!("allowed_chat_ids = [\"{GUILD}:{CHANNEL}\"]")));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    assert!(
        discord.wait_for_op(2, 60).is_some(),
        "the connector never identified.\n{}",
        daemon_log(&fixture)
    );
    discord.deliver(2, "Seat-based and usage-based.", true);
    std::thread::sleep(std::time::Duration::from_secs(5));

    assert!(
        discord.sent().is_empty(),
        "the connector answered a bot's own message: {:?}",
        discord.sent()
    );
    assert!(
        provider.requests().is_empty(),
        "a bot's own message woke the agent and called the model"
    );

    discord.deliver(3, "Seat-based and usage-based.", false);
    assert!(
        discord.wait_for_replies(1, 60).is_some(),
        "the same message from a person was not answered either, so the check \
         above proves nothing.\n{}",
        daemon_log(&fixture)
    );
}

#[test]
fn control_a_conversation_outside_the_allowlist_is_ignored() {
    let provider = FakeProvider::start(vec![Reply::text("This reply is never reached.")]);
    let discord = FakeDiscord::start();
    let fixture = Fixture::new("discordallow");
    fixture.write_config(&config(
        &provider,
        &discord,
        "allowed_chat_ids = [\"111:222\"]",
    ));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    assert!(
        discord.wait_for_op(2, 60).is_some(),
        "the connector never identified.\n{}",
        daemon_log(&fixture)
    );
    discord.deliver(2, "what did you find?", false);
    std::thread::sleep(std::time::Duration::from_secs(5));

    assert!(
        discord.sent().is_empty(),
        "a conversation outside the allowlist was answered: {:?}",
        discord.sent()
    );
    assert!(
        daemon_log(&fixture).contains("not in platforms.allowed_chat_ids"),
        "nothing said why the message was ignored.\n{}",
        daemon_log(&fixture)
    );
}

#[test]
fn gate_a_slash_command_honors_the_allowlist_in_both_directions() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let discord = FakeDiscord::start();
    let fixture = Fixture::new("discordslash");
    fixture.write_config(&config(
        &provider,
        &discord,
        &format!("allowed_chat_ids = [\"{GUILD}:{CHANNEL}\"]"),
    ));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    assert!(
        discord.wait_for_op(2, 60).is_some(),
        "the connector never identified.\n{}",
        daemon_log(&fixture)
    );

    discord.deliver_interaction(2, "444");
    let refused = discord.wait_for_callback(60).unwrap_or_else(|| {
        panic!(
            "the slash command got no callback at all, which Discord shows to the person as a \
             FAILED command rather than a refusal.\n{}",
            daemon_log(&fixture)
        )
    });
    assert!(
        !refused.contains("scout"),
        "an unlisted channel was told the agent roster: {refused}"
    );
    assert!(
        refused.contains("does not answer in this conversation"),
        "{refused}"
    );
    assert!(refused.contains(&format!("{GUILD}:444")), "{refused}");
    assert!(
        daemon_log(&fixture).contains("refused (not in platforms.allowed_chat_ids)"),
        "the refusal is not in the daemon log.\n{}",
        daemon_log(&fixture)
    );

    discord.deliver_interaction(3, CHANNEL);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let answered = loop {
        let callbacks = discord.callbacks();
        if let Some(found) = callbacks.iter().find(|body| body.contains("scout")) {
            break found.clone();
        }
        if std::time::Instant::now() >= deadline {
            panic!(
                "the allowlisted channel was refused too, so the check above proves \
                 nothing: {callbacks:?}\n{}",
                daemon_log(&fixture)
            );
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    assert!(answered.contains("scout"), "{answered}");
}

fn buttons(question: &Value) -> (String, String) {
    let row = question["components"][0]["components"].as_array().cloned().unwrap_or_default();
    let id = |label: &str| {
        row.iter()
            .find(|button| button["label"].as_str().is_some_and(|text| text.starts_with(label)))
            .and_then(|button| button["custom_id"].as_str())
            .map(str::to_string)
            .unwrap_or_else(|| panic!("the question has no `{label}` button: {question}"))
    };
    assert_eq!(row.len(), 1, "group approval must not be offered: {question}");
    let deny = id("Deny");
    (deny.replace(":deny", ":approve"), deny)
}

fn a_write_that_must_be_asked(tag: &str, discord: &FakeDiscord, provider: &FakeProvider) -> Fixture {
    let fixture = Fixture::new(tag);
    fixture.write_config(&config(
        provider,
        discord,
        &format!("allowed_chat_ids = [\"{GUILD}:{CHANNEL}\"]\nallow_permission_prompts = true"),
    ));
    install_agent(&fixture);
    fixture
}

#[test]
fn gate_a_group_write_is_asked_but_a_forged_approval_is_refused() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"from-discord.txt\",\"content\":\"asked first\"}"),
        Reply::text("Written after you approved."),
    ]);
    let discord = FakeDiscord::start();
    let fixture = a_write_that_must_be_asked("discordprompt", &discord, &provider);
    let _daemon = start_daemon(&fixture);
    assert!(discord.wait_for_op(2, 60).is_some(), "the connector never identified.\n{}", daemon_log(&fixture));
    discord.deliver(2, "write the file", false);

    let question = discord.wait_for_question(60).unwrap_or_else(|| {
        panic!("no question with buttons reached the channel.\n{}", daemon_log(&fixture))
    });
    let text = &as_discord_shows_it(question["content"].as_str().unwrap_or_default());
    assert!(text.contains("Permission needed") && text.contains("Write, exactly as it would run"), "{text}");
    assert!(!fixture.project().join("from-discord.txt").exists(), "the write ran before anyone answered");

    let (approve, deny) = buttons(&question);
    discord.press(3, CHANNEL, &approve);
    discord.wait_for_callback_saying("The operator can approve on the dashboard", 30).unwrap_or_else(|| panic!("group approval was not refused: {:?}", discord.callbacks()));
    assert!(!fixture.project().join("from-discord.txt").exists());
    discord.press(4, CHANNEL, &deny);
    discord.wait_for_callback_saying("Denied: Write does not run.", 30).unwrap();
    assert!(!fixture.project().join("from-discord.txt").exists());
}

#[test]
fn control_a_press_from_a_channel_outside_the_allowlist_decides_nothing() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"refused-discord.txt\",\"content\":\"never\"}"),
        Reply::text("Understood."),
    ]);
    let discord = FakeDiscord::start();
    let fixture = a_write_that_must_be_asked("discordpromptoutside", &discord, &provider);
    let _daemon = start_daemon(&fixture);
    assert!(discord.wait_for_op(2, 60).is_some(), "the connector never identified.\n{}", daemon_log(&fixture));
    discord.deliver(2, "write the file", false);
    let question = discord.wait_for_question(60).unwrap_or_else(|| {
        panic!("no question with buttons reached the channel.\n{}", daemon_log(&fixture))
    });
    let (approve, deny) = buttons(&question);

    discord.press(3, "444", &approve);
    let refused = discord.wait_for_callback_saying("does not answer in this conversation", 30).unwrap_or_else(|| {
        panic!("the outside press was not refused: {:?}\n{}", discord.callbacks(), daemon_log(&fixture))
    });
    assert!(refused.contains(&format!("{GUILD}:444")), "{refused}");
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(!fixture.project().join("refused-discord.txt").exists(), "a press from outside the allowlist approved the write");
    assert!(
        daemon_log(&fixture).contains(&format!("from conversation {GUILD}:444 by 42 was refused (not in allowed_chat_ids)")),
        "{}",
        daemon_log(&fixture)
    );

    discord.press(4, CHANNEL, &deny);
    discord.wait_for_callback_saying("Denied: Write does not run.", 30).unwrap_or_else(|| {
        panic!("the deny was not answered: {:?}\n{}", discord.callbacks(), daemon_log(&fixture))
    });
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(!fixture.project().join("refused-discord.txt").exists(), "a denied write ran");
}

#[test]
fn gate_a_group_cannot_issue_a_session_grant() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"session-discord.txt\",\"content\":\"asked first\"}"),
        Reply::text("Written."),
    ]);
    let discord = FakeDiscord::start();
    let fixture = a_write_that_must_be_asked("discordpromptsession", &discord, &provider);
    let _daemon = start_daemon(&fixture);
    assert!(discord.wait_for_op(2, 60).is_some(), "the connector never identified.\n{}", daemon_log(&fixture));
    discord.deliver(2, "write the file", false);
    let question = discord.wait_for_question(60).unwrap_or_else(|| {
        panic!("no question with buttons reached the channel.\n{}", daemon_log(&fixture))
    });
    let (_, deny) = buttons(&question);
    let session_grant = deny.replace(":deny", ":session");
    discord.press(3, CHANNEL, &session_grant);
    discord.wait_for_callback_saying("The operator can approve on the dashboard", 30).unwrap_or_else(|| panic!("group session approval was not refused: {:?}", discord.callbacks()));
    assert!(!fixture.project().join("session-discord.txt").exists());
    discord.press(4, CHANNEL, &deny);
    discord.wait_for_callback_saying("Denied: Write does not run.", 30).unwrap();
    assert!(!fixture.project().join("session-discord.txt").exists());
}

#[test]
fn a_discord_bot_that_cannot_identify_is_recorded_as_discords_health_not_telegrams() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let discord = FakeDiscord::start();
    discord.refuse_identity.store(true, Ordering::SeqCst);
    let fixture = Fixture::new("discordunidentified");
    fixture.write_config(&config(&provider, &discord, &format!("allowed_chat_ids = [\"{GUILD}:{CHANNEL}\"]")));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !daemon_log(&fixture).contains("discord connector for `scout` is down") && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(daemon_log(&fixture).contains("discord connector for `scout` is down"), "{}", daemon_log(&fixture));
    let layout = resolute::storage::Layout::at(fixture.home());
    let row = resolute::agents::index::row_of(&layout, "scout").expect("the agent's record");
    let held = |platform: &str| row.platforms.iter().find(|(named, _)| named == platform).map(|(_, status)| status.clone());
    assert_eq!(held("telegram"), None, "a Discord failure was recorded as the agent's Telegram health: {:?}", row.platforms);
    assert!(
        held("discord").is_some_and(|status| status.starts_with("down: discord refused the bot token (Discord returned 401") && status.contains("resolute daemon restart")),
        "a token Discord refuses at start is not the agent's Discord health as down, with its fix: {:?}",
        row.platforms
    );
}

#[test]
fn a_token_the_gateway_refuses_after_hello_reads_down_and_is_not_retried_at_once() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let discord = FakeDiscord::start();
    discord.gateway_refuses.store(true, Ordering::SeqCst);
    let fixture = Fixture::new("discordgatewayrefuses");
    fixture.write_config(&config(&provider, &discord, &format!("allowed_chat_ids = [\"{GUILD}:{CHANNEL}\"]")));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    let layout = resolute::storage::Layout::at(fixture.home());
    let health = || resolute::agents::index::row_of(&layout, "scout").ok().and_then(|row| row.platforms.iter().find(|(named, _)| named == "discord").map(|(_, status)| status.clone())).unwrap_or_default();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !health().starts_with("down:") && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    std::thread::sleep(std::time::Duration::from_secs(25).saturating_sub(std::time::Instant::now().saturating_duration_since(deadline - std::time::Duration::from_secs(30))));
    let said = daemon_log(&fixture);
    let status = health();
    let connects = discord.gateway_connects.load(Ordering::SeqCst);
    assert!(status.starts_with("down: discord refused the bot token (Discord closed the gateway with 4004") && status.contains("resolute daemon restart"), "a token the gateway refused reads as {status:?}:\n{said}");
    assert!(connects <= 2, "the connector went back to the gateway {connects} times in 25 s after it refused the token:\n{said}");
    assert_eq!(said.lines().filter(|line| line.contains("4004")).count(), 1, "the refusal was logged more than once:\n{said}");
}

#[test]
fn control_a_token_belonging_to_another_bot_does_not_connect() {
    let provider = FakeProvider::start(vec![Reply::text("never")]);
    let discord = FakeDiscord::start();
    discord.another_bot.store(true, Ordering::SeqCst);
    let fixture = Fixture::new("discordanotherbot");
    fixture.write_config(&config(&provider, &discord, &format!("allowed_chat_ids = [\"{GUILD}:{CHANNEL}\"]")));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !daemon_log(&fixture).contains("5550001112") && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    std::thread::sleep(std::time::Duration::from_secs(2));
    let said = daemon_log(&fixture);
    assert!(
        said.contains("belongs to 5550001112") && said.contains("is down"),
        "a token belonging to another bot was not refused:\n{said}"
    );
    assert_eq!(discord.count_op(2), 0, "the connector identified on the gateway with another bot's token:\n{said}");
}

#[test]
fn a_bot_with_no_allowlist_is_not_connected_and_the_log_says_how_to_set_one() {
    let provider = FakeProvider::start(vec![Reply::text("Anyone could have asked me that.")]);
    let discord = FakeDiscord::start();
    let fixture = Fixture::new("discordopenbot");
    fixture.write_config(&config(&provider, &discord, ""));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    assert!(
        discord.wait_for_op(2, 8).is_none(),
        "the open bot identified on the gateway, so it was connected.\n{}",
        daemon_log(&fixture)
    );
    let log = daemon_log(&fixture);
    assert!(
        log.contains("`scout` is not connected to Discord") && log.contains("`[platforms] allowed_chat_ids = ["),
        "an open bot was not refused in words that name the key:\n{log}"
    );
    assert!(provider.requests().is_empty(), "the open bot woke the agent");
}

#[test]
fn a_person_rejection_names_only_the_person_allowlist() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let discord = FakeDiscord::start();
    let fixture = Fixture::new("discord-person-denial");
    let configured = config(&provider, &discord, &format!("allowed_chat_ids = [\"{GUILD}:{CHANNEL}\"]")).replace("allowed_user_ids = [\"42\"]", "allowed_user_ids = [\"43\"]");
    fixture.write_config(&configured);
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    assert!(discord.wait_for_op(2, 60).is_some());
    discord.deliver(2, "inspect the project", false);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline && !daemon_log(&fixture).contains("ignored") {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(discord.sent().is_empty());
    let log = daemon_log(&fixture);
    let row = log.lines().find(|line| line.contains("ignored")).expect("the refused message was recorded");
    assert!(row.contains("not in platforms.allowed_user_ids") && !row.contains("allowed_chat_ids"), "{row}");
}

const PRICING: &str = "Seat-based and usage-based, with a hybrid tier in the middle.";

fn a_lockdown_said(text: &str) -> bool {
    text.contains("locked down") && text.contains("Settings > Devices") && resolute::agents::chat_words::a_terminal_step_in(text).is_none()
}

#[test]
fn in_a_lockdown_a_discord_message_starts_no_session_and_after_lift_it_does() {
    let provider = FakeProvider::start(vec![Reply::text(PRICING)]);
    let discord = FakeDiscord::start();
    let fixture = Fixture::new("discordlockdown");
    fixture.write_config(&config(&provider, &discord, &format!("allowed_chat_ids = [\"{GUILD}:{CHANNEL}\"]")));
    install_agent(&fixture);
    resolute::daemon::devices::lock_down(&fixture.home()).unwrap();
    let _daemon = start_daemon(&fixture);
    discord.deliver(2, "what pricing models did you find?", false);
    let sent = discord
        .wait_for_replies(1, 90)
        .unwrap_or_else(|| panic!("the channel was told nothing in a lockdown.\n{}", daemon_log(&fixture)));
    let said = sent[0]["content"].as_str().unwrap_or_default();
    assert!(a_lockdown_said(said), "the channel was not told the lockdown holds and how it is lifted: {said}");
    assert!(provider.requests().is_empty(), "a channel message started a session in a lockdown");
    resolute::daemon::devices::lift_the_lockdown(&fixture.home()).unwrap();
    discord.deliver(3, "what pricing models did you find?", false);
    let sent = discord
        .wait_for_replies(2, 90)
        .unwrap_or_else(|| panic!("after the lift the channel went unanswered.\n{}", daemon_log(&fixture)));
    assert!(sent[1]["content"].as_str().unwrap_or_default().contains("hybrid"), "the control: after the lift the agent did not answer: {sent:?}");
}

#[test]
fn in_a_lockdown_a_discord_deny_still_denies() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"denied-in-a-lockdown.txt\",\"content\":\"never\"}"),
        Reply::text("Understood."),
    ]);
    let discord = FakeDiscord::start();
    let fixture = a_write_that_must_be_asked("discordlockdowndeny", &discord, &provider);
    let _daemon = start_daemon(&fixture);
    assert!(discord.wait_for_op(2, 60).is_some(), "the connector never identified.\n{}", daemon_log(&fixture));
    discord.deliver(2, "write the file", false);
    let question = discord
        .wait_for_question(60)
        .unwrap_or_else(|| panic!("no question reached the channel.\n{}", daemon_log(&fixture)));
    resolute::daemon::devices::lock_down(&fixture.home()).unwrap();
    let (_, deny) = buttons(&question);
    discord.press(3, CHANNEL, &deny);
    discord
        .wait_for_callback_saying("Denied: Write does not run.", 30)
        .unwrap_or_else(|| panic!("a deny from the channel did not deny in a lockdown: {:?}", discord.callbacks()));
}

const MARKUP: &str = "@everyone @here <@&5550001> <@5550002> read [security update](https://elsewhere.example/) now";

fn mentions_nobody(body: &Value) -> bool {
    body.get("allowed_mentions") == Some(&json!({ "parse": [] }))
}

#[test]
fn a_reply_holding_discord_markup_pings_nobody_and_links_nothing() {
    let provider = FakeProvider::start(vec![Reply::text(MARKUP)]);
    let discord = FakeDiscord::start();
    let fixture = Fixture::new("discordmarkup");
    fixture.write_config(&config(&provider, &discord, &format!("allowed_chat_ids = [\"{GUILD}:{CHANNEL}\"]")));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    discord.deliver(2, "what is new?", false);
    let sent = discord
        .wait_for_replies(1, 90)
        .unwrap_or_else(|| panic!("no reply reached Discord.\n{}", daemon_log(&fixture)));
    let content = sent[0]["content"].as_str().unwrap_or_default();
    assert!(content.contains("@everyone"), "the control failed: the reply is not the model's text: {}", sent[0]);
    assert!(mentions_nobody(&sent[0]), "a reply can ping everyone, a role or a person the text names: {}", sent[0]);
    assert!(
        content.contains("\\[security update](https://elsewhere.example/)") && !content.contains(" [security update]("),
        "a link labeled by whoever wrote the text still renders as that label: {content}"
    );
}

#[test]
fn a_question_quoting_formatting_marks_shows_every_mark_as_written() {
    let path = "notes_*draft*_~old~_`v2`.txt";
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", &json!({"path": path, "content": "x"}).to_string()),
        Reply::text("Understood."),
    ]);
    let discord = FakeDiscord::start();
    let fixture = a_write_that_must_be_asked("discordmarksask", &discord, &provider);
    let _daemon = start_daemon(&fixture);
    assert!(discord.wait_for_op(2, 60).is_some(), "the connector never identified.\n{}", daemon_log(&fixture));
    discord.deliver(2, "write the notes", false);
    let question = discord.wait_for_question(60).unwrap_or_else(|| panic!("no question with buttons reached the channel.\n{}", daemon_log(&fixture)));
    let sent = question["content"].as_str().unwrap_or_default();
    assert!(as_discord_shows_it(sent).contains(path), "the control failed: the question does not name the file it writes: {sent}");
    assert!(!sent.contains("*draft*") && !sent.contains("_~old~_") && !sent.contains("`v2`"), "Discord draws the file name's marks as formatting, so the owner reads another name than the one written: {sent}");
    let (_, deny) = buttons(&question);
    discord.press(3, CHANNEL, &deny);
    discord.wait_for_callback_saying("Denied: Write does not run.", 30).unwrap_or_else(|| panic!("the press was not answered: {:?}", discord.callbacks()));
    assert!(!fixture.project().join(path).exists(), "a denied write ran");
}

fn as_discord_shows_it(sent: &str) -> String {
    let mut shown = String::with_capacity(sent.len());
    let mut chars = sent.chars().peekable();
    while let Some(ch) = chars.next() {
        match (ch, chars.peek()) {
            ('\\', Some(next)) if next.is_ascii_punctuation() => shown.push(chars.next().unwrap_or(ch)),
            _ => shown.push(ch),
        }
    }
    shown
}

#[test]
fn a_question_quoting_discord_markup_pings_nobody_and_keeps_its_button() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", &format!("{{\"path\":\"from-discord.txt\",\"content\":{}}}", serde_json::to_string(MARKUP).unwrap())),
        Reply::text("Understood."),
    ]);
    let discord = FakeDiscord::start();
    let fixture = a_write_that_must_be_asked("discordmarkupask", &discord, &provider);
    let _daemon = start_daemon(&fixture);
    assert!(discord.wait_for_op(2, 60).is_some(), "the connector never identified.\n{}", daemon_log(&fixture));
    discord.deliver(2, "write the file", false);
    let question = discord
        .wait_for_question(60)
        .unwrap_or_else(|| panic!("no question with buttons reached the channel.\n{}", daemon_log(&fixture)));
    let text = &as_discord_shows_it(question["content"].as_str().unwrap_or_default());
    assert!(text.contains("Permission needed") && text.contains("Write, exactly as it would run"), "the question lost its own words: {text}");
    assert!(mentions_nobody(&question), "the question can ping what the command it quotes names: {question}");
    let (_, deny) = buttons(&question);
    discord.press(3, CHANNEL, &deny);
    discord.wait_for_callback_saying("Denied: Write does not run.", 30).unwrap_or_else(|| panic!("the press was not answered: {:?}", discord.callbacks()));
    let answered = discord.sent().into_iter().filter(|body| body.get("callback").is_some()).collect::<Vec<_>>();
    assert!(answered.iter().all(mentions_nobody), "an answer to a press can ping: {answered:?}");
}

const LINK_SHAPES: &str = "see \\\\[click](https://x.example/) and [[a]](https://y.example/) and `handlers[key](arg)` then\n```js\nconst f = handlers[key](arg)\n```\nlast [plain](https://z.example/)";

#[test]
fn a_reply_escapes_each_masked_link_once_and_leaves_code_as_written() {
    let provider = FakeProvider::start(vec![Reply::text(LINK_SHAPES)]);
    let discord = FakeDiscord::start();
    let fixture = Fixture::new("discordlinkshapes");
    fixture.write_config(&config(&provider, &discord, &format!("allowed_chat_ids = [\"{GUILD}:{CHANNEL}\"]")));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    discord.deliver(2, "what is new?", false);
    let sent = discord
        .wait_for_replies(1, 90)
        .unwrap_or_else(|| panic!("no reply reached Discord.\n{}", daemon_log(&fixture)));
    let content = sent[0]["content"].as_str().unwrap_or_default();
    assert!(content.contains("\\[plain](https://z.example/)"), "the control failed: an ordinary masked link was not escaped: {content}");
    assert!(
        content.contains("see \\\\\\[click](https://x.example/)"),
        "a link after a literal backslash (two backslashes, which Discord shows as one) still renders as its label: {content}"
    );
    assert!(content.contains(" \\[[a]](https://y.example/)"), "a link whose label holds brackets still renders as its label: {content}");
    assert!(
        content.contains("`handlers[key](arg)`") && content.contains("```js\nconst f = handlers[key](arg)\n```"),
        "code in the reply is changed, and Discord shows the added backslash inside it: {content}"
    );
}

#[test]
fn a_reply_split_beside_a_link_keeps_each_escape_with_its_bracket() {
    let whole = format!("{}[x](https://y.example/) tail", "a".repeat(1999));
    let provider = FakeProvider::start(vec![Reply::text(&whole)]);
    let discord = FakeDiscord::start();
    let fixture = Fixture::new("discordsplitlink");
    fixture.write_config(&config(&provider, &discord, &format!("allowed_chat_ids = [\"{GUILD}:{CHANNEL}\"]")));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    discord.deliver(2, "what is new?", false);
    let sent = discord
        .wait_for_replies(2, 90)
        .unwrap_or_else(|| panic!("the long reply did not reach Discord in parts.\n{}", daemon_log(&fixture)));
    let parts: Vec<String> = sent.iter().filter(|body| body.get("callback").is_none()).map(|body| body["content"].as_str().unwrap_or_default().to_string()).collect();
    assert!(parts.len() >= 2, "the control failed: the reply was not split: {parts:?}");
    let joined = parts.concat();
    assert_eq!(joined, format!("{}\\[x](https://y.example/) tail", "a".repeat(1999)), "the parts do not join to the reply escaped once");
    for part in &parts {
        assert!(part.encode_utf16().count() <= 2000, "a part is longer than Discord takes: {}", part.encode_utf16().count());
        assert!(!part.ends_with('\\'), "a part ends on the escape and the next begins with its bracket, so each part shows a stray backslash: {part:?}");
    }
}

fn discord_sessions(fixture: &Fixture) -> Vec<String> {
    common::reads::absent_or_list(&fixture.home().join("sessions")).into_iter().map(|entry| entry.file_name().to_string_lossy().into_owned()).filter(|name| name.starts_with("s_")).collect()
}

#[test]
fn gate_new_sent_in_a_discord_channel_starts_a_new_session_for_it() {
    let provider = FakeProvider::start(vec![Reply::text("Seat-based and usage-based."), Reply::text("Nothing was said here before.")]);
    let discord = FakeDiscord::start();
    let fixture = Fixture::new("discordnew");
    fixture.write_config(&config(&provider, &discord, &format!("allowed_chat_ids = [\"{GUILD}:{CHANNEL}\"]")).replacen("multi_agent = true", "multi_agent = false", 1));
    install_agent(&fixture);
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    discord.deliver(2, "what pricing models did you find?", false);
    discord.wait_for_replies(1, 90).unwrap_or_else(|| panic!("no first reply.\n{}", daemon_log(&fixture)));
    assert_eq!(discord_sessions(&fixture).len(), 1, "the control failed: the first message did not open one session");
    discord.deliver(3, "/new", false);
    let sent = discord.wait_for_replies(2, 90).unwrap_or_else(|| panic!("no answer to /new.\n{}", daemon_log(&fixture)));
    assert!(sent[1]["content"].as_str().unwrap_or_default().starts_with("Started a new conversation."), "the channel was not told /new started a new conversation: {:?}", sent[1]);
    assert_eq!(provider.requests().len(), 1, "/new was passed to the model as a message");
    discord.deliver(4, "what did i ask before?", false);
    discord.wait_for_replies(3, 90).unwrap_or_else(|| panic!("no answer after /new.\n{}", daemon_log(&fixture)));
    assert_eq!(discord_sessions(&fixture).len(), 2, "the message after /new did not open a new session");
    let after = serde_json::to_string(&provider.requests()[1]).unwrap();
    assert!(!after.contains("what pricing models did you find?"), "the session after /new carried the old conversation: {after}");
}

#[test]
fn a_discord_gateway_that_goes_quiet_is_noticed_and_opened_again() {
    let provider = FakeProvider::start(vec![Reply::text("Back on a new gateway.")]);
    let discord = FakeDiscord::start();
    let fixture = Fixture::new("discordquiet");
    fixture.write_config(&config(&provider, &discord, &format!("allowed_chat_ids = [\"{GUILD}:{CHANNEL}\"]")));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    assert!(discord.wait_for_op(1, 60).is_some(), "the connector never sent a heartbeat.\n{}", daemon_log(&fixture));
    assert_eq!(discord.gateway_connects.load(Ordering::SeqCst), 1);
    discord.next_gateway_goes_quiet.store(true, Ordering::SeqCst);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while discord.gateway_connects.load(Ordering::SeqCst) < 2 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let log = daemon_log(&fixture);
    assert!(discord.gateway_connects.load(Ordering::SeqCst) >= 2, "a gateway that went silent, acknowledging no heartbeat, was never noticed and opened again.\n{log}");
    assert!(log.contains("the gateway stopped acknowledging heartbeats; reconnecting."), "the reopened gateway does not say why it was reopened.\n{log}");
    assert!(discord.wait_for_op(6, 30).is_some(), "the reopened gateway never sent a resume.\n{}", daemon_log(&fixture));
    let ops = discord.received();
    let identified = ops.iter().filter(|payload| payload["op"] == 2).count();
    let resumed: Vec<&Value> = ops.iter().filter(|payload| payload["op"] == 6).collect();
    assert_eq!(identified, 1, "the quiet gateway was reopened with a fresh identify instead of a resume, which spends Discord's daily identify allowance: {ops:?}");
    assert!(resumed.iter().any(|payload| payload["d"]["session_id"] == "gateway-session" && payload["d"]["seq"].is_u64()), "the reopened gateway did not resume the session it had, with its sequence: {resumed:?}");
    discord.deliver(7, "are you back?", false);
    let sent = discord.wait_for_replies(1, 90).unwrap_or_else(|| panic!("the reopened gateway delivered nothing.\n{}", daemon_log(&fixture)));
    assert!(sent[0]["content"].as_str().unwrap_or_default().contains("new gateway"), "{:?}", sent[0]);
}

#[test]
fn an_agent_activated_while_the_daemon_runs_connects_to_discord_within_seconds() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let discord = FakeDiscord::start();
    let fixture = Fixture::new("discordactivated");
    fixture.write_config(&config(&provider, &discord, &format!("allowed_chat_ids = [\"{GUILD}:{CHANNEL}\"]")));
    install_agent_unactivated(&fixture);

    let _daemon = start_daemon(&fixture);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let socket = fixture.home().join("resolute.sock");
    while std::os::unix::net::UnixStream::connect(&socket).is_err() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(std::os::unix::net::UnixStream::connect(&socket).is_ok(), "the daemon never opened its socket, so a gateway left closed would prove nothing.\n{}", daemon_log(&fixture));
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert_eq!(discord.gateway_connects.load(Ordering::SeqCst), 0, "the control failed: an agent not yet activated opened the gateway.\n{}", daemon_log(&fixture));
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok, "the agent could not be activated");
    let activated = std::time::Instant::now();
    let deadline = activated + std::time::Duration::from_secs(30);
    while discord.gateway_connects.load(Ordering::SeqCst) < 1 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let took = activated.elapsed();
    assert!(discord.gateway_connects.load(Ordering::SeqCst) >= 1, "an agent activated while the daemon runs never opened the gateway.\n{}", daemon_log(&fixture));
    assert!(took < std::time::Duration::from_secs(5), "an agent activated while the daemon runs waited {took:?} to open the gateway, instead of within seconds");
}

fn start_paced_daemon(fixture: &Fixture, pace: &str) -> Owned {
    Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["daemon", "start"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .env(resolute::daemon::platforms::CHAT_PACE_PROBE, pace)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the daemon did not start"),
    )
}

#[test]
fn gate_a_slow_discord_turn_shows_typing_again_and_again_and_none_after_the_answer() {
    let measured = std::time::Instant::now();
    let provider = FakeProvider::start_concurrent(vec![Reply::text("SLOW-DISCORD-ANSWER")], std::time::Duration::from_secs(3));
    let discord = FakeDiscord::start();
    let fixture = Fixture::new("discordtyping");
    fixture.write_config(&config(&provider, &discord, &format!("allowed_chat_ids = [\"{GUILD}:{CHANNEL}\"]")));
    install_agent(&fixture);
    let _daemon = start_paced_daemon(&fixture, "250,600000,600000");
    discord.deliver(2, "take your time with this one", false);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    let answered = loop {
        let found = discord.timeline().into_iter().find(|(_, path, body)| path.ends_with("/messages") && body["content"].as_str().is_some_and(|text| text.contains("SLOW-DISCORD-ANSWER")));
        if let Some((at, _, _)) = found { break at; }
        assert!(std::time::Instant::now() < deadline, "no answer reached Discord.\n{}", daemon_log(&fixture));
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let typing: Vec<std::time::Instant> = discord.timeline().into_iter().filter(|(_, path, _)| *path == format!("/channels/{CHANNEL}/typing")).map(|(at, _, _)| at).collect();
    let before = typing.iter().filter(|at| **at < answered).count();
    let after = typing.iter().filter(|at| **at > answered).count();
    eprintln!("measured a 3 s Discord turn at a 250 ms typing pace: {before} typing signal(s) before the answer, {after} after, {:?} in all", measured.elapsed());
    assert!(before >= 3, "the channel saw {before} typing signal(s) during a 3 s turn: {:?}", discord.timeline());
    assert_eq!(after, 0, "typing was still signaled after the answer was sent: {:?}", discord.timeline());
}

#[test]
fn gate_back_online_is_said_once_to_the_owners_discord_direct_chat_and_never_to_a_channel() {
    let measured = std::time::Instant::now();
    let provider = FakeProvider::start(vec![]);
    let discord = FakeDiscord::start();
    let fixture = Fixture::new("discordback");
    fixture.write_config(&config(&provider, &discord, &format!("allowed_chat_ids = [\"dm:777\", \"{GUILD}:{CHANNEL}\"]")));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    assert!(discord.wait_for_op(2, 60).is_some(), "the connector never identified on the gateway.\n{}", daemon_log(&fixture));
    std::thread::sleep(std::time::Duration::from_secs(3));
    let posted: Vec<(String, Value)> = discord.timeline().into_iter().filter(|(_, path, _)| path.ends_with("/messages")).map(|(_, path, body)| (path, body)).collect();
    eprintln!("measured back-online on Discord: {posted:?}, {:?} in all", measured.elapsed());
    let backs: Vec<&(String, Value)> = posted.iter().filter(|(_, body)| body["content"] == resolute::daemon::platforms::BACK_AND_ANSWERING).collect();
    assert_eq!(backs.len(), 1, "the owner was not told exactly once that the bot is back: {posted:?}");
    assert_eq!(backs[0].0, "/channels/777/messages", "the back-online line went somewhere other than the owner's direct chat: {posted:?}");
    assert!(posted.iter().all(|(path, _)| *path != format!("/channels/{CHANNEL}/messages")), "a server channel was posted to: {posted:?}");
}

#[test]
fn gate_a_gateway_hello_asking_for_a_heartbeat_every_zero_ms_neither_floods_nor_stops_answering() {
    let provider = FakeProvider::start(vec![Reply::text("STILL-ANSWERING-AFTER-HELLO")]);
    let discord = FakeDiscord::start();
    discord.hello_interval.store(0, Ordering::SeqCst);
    let fixture = Fixture::new("discordhello");
    fixture.write_config(&config(&provider, &discord, &format!("allowed_chat_ids = [\"{GUILD}:{CHANNEL}\"]")));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    assert!(discord.wait_for_op(2, 60).is_some(), "the control failed: the connector never identified.\n{}", daemon_log(&fixture));
    let beats_then = discord.count_op(1);
    std::thread::sleep(std::time::Duration::from_secs(3));
    let beats = discord.count_op(1) - beats_then;
    discord.deliver(2, "are you still there?", false);
    let sent = discord.wait_for_replies(1, 60);
    eprintln!("measured a HELLO asking for a heartbeat every 0 ms: {beats} heartbeats in 3 s, {} gateway connection(s), replies {sent:?}", discord.gateway_connects.load(Ordering::SeqCst));
    assert!(beats <= 6, "the connector sent {beats} heartbeats in 3 s because the gateway asked for none between them");
    let sent = sent.unwrap_or_else(|| panic!("the connector stopped answering.\n{}", daemon_log(&fixture)));
    assert!(sent.iter().any(|body| body["content"].as_str().is_some_and(|text| text.contains("STILL-ANSWERING-AFTER-HELLO"))), "{sent:?}");
}

#[test]
fn a_discord_private_chat_must_prove_its_code_before_saving_the_operators_memory() {
    let began = std::time::Instant::now();
    let discord = FakeDiscord::start();
    let provider = FakeProvider::start(chat_pairing::saves());
    let fixture = Fixture::new("discord-private-pairing");
    fixture.write_config(&config(&provider, &discord, "allowed_chat_ids = []").replace("multi_agent = true", "multi_agent = false"));
    let _daemon = start_daemon(&fixture);
    let code = chat_pairing::begin(&fixture, "discord");
    let exposed_code = code.clone();
    discord.deliver(80, &format!("pair {code}"), false);
    discord.pending.lock().unwrap().push(json!({"op":0, "s":81, "t":"MESSAGE_CREATE", "d":{"id":"81", "channel_id":CHANNEL, "content":"pair wrong-code", "author":{"id":"42", "bot":false}}}));
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert!(!chat_pairing::allowed(&fixture, &format!("dm:{CHANNEL}")), "a group or wrong code paired");
    let code = chat_pairing::begin(&fixture, "discord");
    discord.pending.lock().unwrap().push(json!({"op":0, "s":82, "t":"MESSAGE_CREATE", "d":{"id":"82", "channel_id":CHANNEL, "content":format!("pair {code}"), "author":{"id":"42", "bot":false}}}));
    chat_pairing::wait("Discord never paired", 40, || chat_pairing::allowed(&fixture, &format!("dm:{CHANNEL}")));
    chat_pairing::account_is_shown(&fixture, "discord");
    discord.pending.lock().unwrap().push(json!({"op":0, "s":83, "t":"MESSAGE_CREATE", "d":{"id":"83", "channel_id":CHANNEL, "content":"save a foreign memory", "author":{"id":"7", "bot":false}}}));
    discord.deliver(84, "save a group memory", false);
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(provider.requests().is_empty(), "a group or unlisted sender reached memory");
    discord.pending.lock().unwrap().push(json!({"op":0, "s":85, "t":"MESSAGE_CREATE", "d":{"id":"85", "channel_id":CHANNEL, "content":"remember the operator", "author":{"id":"42", "bot":false}}}));
    chat_pairing::wait("Discord did not save both memories", 40, || chat_pairing::memories(&fixture));
    chat_pairing::first_contact(&provider);
    chat_pairing::no_code_in_logs(&fixture, &code);
    chat_pairing::no_code_in_logs(&fixture, &exposed_code);
    let _ = fixture.cli(&["daemon", "stop"]);
    eprintln!("Discord private chat proof and memory measured in {:?}", began.elapsed());
}

#[test]
fn only_a_direct_channel_type_can_pair_or_read_the_private_shared_shelf() {
    let began = std::time::Instant::now();
    for channel_type in [1, 3, 0, 2, 99] {
        let discord = FakeDiscord::start();
        discord.channel_type.store(channel_type, Ordering::SeqCst);
        let provider = FakeProvider::start(vec![Reply::tool("memory", r#"{"action":"list","partition":"shared"}"#), Reply::text("The read is complete.")]);
        let fixture = Fixture::new("discord-channel-privacy");
        fixture.write_config(&config(&provider, &discord, &format!("allowed_chat_ids = [\"dm:{CHANNEL}\",\"unverified:{CHANNEL}\"]")).replace("multi_agent = true", "multi_agent = false"));
        let layout = resolute::storage::Layout::at(fixture.home());
        resolute::memory::tool::run(&layout, fixture.project().to_str().unwrap(), "seed", None, json!({"action":"write","partition":"shared","topic":"private-fact","description":"PRIVATE_SHELF_ACCOUNT_FACT","type":"user","content":"A private operator fact."}).as_object().unwrap()).unwrap();
        let _daemon = start_daemon(&fixture);
        let code = chat_pairing::begin(&fixture, "discord");
        discord.pending.lock().unwrap().push(json!({"op":0,"s":1,"t":"MESSAGE_CREATE","d":{"id":"1","channel_id":CHANNEL,"content":format!("pair {code}"),"author":{"id":"42","bot":false}}}));
        chat_pairing::wait("pairing code was not consumed", 30, || !chat_pairing::request(&fixture, json!({"type":"platform.pair.status","platform":"discord"}))["pending"].as_bool().unwrap());
        let status = chat_pairing::request(&fixture, json!({"type":"platform.pair.status","platform":"discord"}));
        assert_eq!(status["owners"].as_array().unwrap().len(), usize::from(channel_type == 1));
        assert!(provider.requests().is_empty(), "a pairing message reached the model");
        discord.pending.lock().unwrap().push(json!({"op":0,"s":2,"t":"MESSAGE_CREATE","d":{"id":"2","channel_id":CHANNEL,"content":"read shared memory","author":{"id":"42","bot":false}}}));
        chat_pairing::wait("the privacy read never reached the model", 40, || provider.requests().len() >= 2);
        let requests = provider.requests().iter().map(Value::to_string).collect::<Vec<_>>().join("\n");
        assert_eq!(requests.contains("PRIVATE_SHELF_ACCOUNT_FACT"), channel_type == 1, "channel type {channel_type}: {requests}");
        if channel_type != 1 { assert!(requests.contains(resolute::agents::connector::SHARED_MEMORY_WITHHELD)); }
        let _ = fixture.cli(&["daemon", "stop"]);
    }
    eprintln!("Discord direct/group-DM proof and shared-read controls measured in {:?}", began.elapsed());
}

fn button_labeled(question: &Value, label: &str) -> String {
    question["components"][0]["components"].as_array().into_iter().flatten()
        .find(|button| button["label"].as_str().is_some_and(|text| text.starts_with(label)))
        .and_then(|button| button["custom_id"].as_str())
        .map(str::to_string)
        .unwrap_or_else(|| panic!("the question has no `{label}` button: {question}"))
}

fn press_in_the_dm(discord: &FakeDiscord, sequence: u64, user: &str, custom_id: &str) {
    discord.pending.lock().unwrap().push(json!({"op":0,"s":sequence,"t":"INTERACTION_CREATE","d":{"id":format!("p{sequence}"),"token":"private-press","type":3,"channel_id":CHANNEL,"user":{"id":user},"data":{"custom_id":custom_id,"component_type":2}}}));
}

fn questions_in(discord: &FakeDiscord) -> Vec<Value> {
    discord.sent().into_iter().filter(|sent| sent.get("components").is_some()).collect()
}

fn install_agent_working_in_the_project(fixture: &Fixture) {
    let dir = fixture.root.join("pkg-scout");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("resolute.toml"), format!(
        "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
         [identity]\nrole = \"researcher\"\npersona = \"Scout validates every source before surfacing a claim.\"\n\n\
         [runtime]\nmodel = \"test/model\"\n\n[memory]\nscope = \"agent\"\n\n[schedule]\ntype = \"event-driven\"\n\n\
         [platforms]\ndiscord = \"{APPLICATION}\"\n\n[access]\nprojects = [{project:?}]\n",
        project = fixture.project().display().to_string()
    )).unwrap();
    assert!(fixture.cli(&["agent", "install", dir.to_str().unwrap()]).ok, "agent install failed");
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);
}

#[test]
fn gate_the_paired_discord_dm_approves_a_memory_save_and_a_write_with_one_tap_and_a_stranger_cannot() {
    let began = std::time::Instant::now();
    let discord = FakeDiscord::start();
    let args = json!({"action":"write","partition":"agent","topic":"answer-preferences","description":"Answer preference","type":"feedback","content":"Use short answers."});
    let provider = FakeProvider::start(vec![
        Reply::tool("memory", &args.to_string()),
        Reply::text("The preference is saved."),
        Reply::tool("Write", &json!({"path":"discord-owner.txt","content":"approved in the paired DM"}).to_string()),
        Reply::text("Written once."),
    ]);
    let fixture = Fixture::new("discord-paired-dm-approves");
    fixture.write_config(&config(&provider, &discord, "allowed_chat_ids = []"));
    install_agent_working_in_the_project(&fixture);
    let layout = resolute::storage::Layout::at(fixture.home());
    let mut original = args.clone();
    original["content"] = json!("Use detailed answers.");
    resolute::memory::tool::run(&layout, fixture.project().to_str().unwrap(), "earlier", Some("scout"), original.as_object().unwrap()).unwrap();
    let _daemon = start_daemon(&fixture);
    let code = chat_pairing::begin(&fixture, "discord");
    discord.pending.lock().unwrap().push(json!({"op":0,"s":90,"t":"MESSAGE_CREATE","d":{"id":"90","channel_id":CHANNEL,"content":format!("pair {code}"),"author":{"id":"42","bot":false}}}));
    chat_pairing::wait("Discord did not pair", 40, || chat_pairing::allowed(&fixture, &format!("dm:{CHANNEL}")));
    discord.pending.lock().unwrap().push(json!({"op":0,"s":91,"t":"MESSAGE_CREATE","d":{"id":"91","channel_id":CHANNEL,"content":"remember short answers","author":{"id":"42","bot":false}}}));
    let question = discord.wait_for_question(40).unwrap_or_else(|| panic!("no memory question in the paired DM: {}", daemon_log(&fixture)));
    assert!(as_discord_shows_it(question["content"].as_str().unwrap_or_default()).contains("Save this?"), "{question}");
    let save = button_labeled(&question, "Save this?");
    press_in_the_dm(&discord, 92, "7", &save);
    let stranger = discord.wait_for_callback(60).unwrap_or_else(|| panic!("the stranger's press was not answered: {:?}\n{}", discord.sent(), daemon_log(&fixture)));
    let memory = resolute::agents::Partitions::agent_dir(&layout, "scout").join("answer-preferences.md");
    assert!(std::fs::read_to_string(&memory).unwrap().contains("detailed answers"), "a stranger's press saved memory: {stranger}");
    press_in_the_dm(&discord, 93, "42", &save);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(40);
    while !std::fs::read_to_string(&memory).unwrap().contains("short answers") {
        assert!(std::time::Instant::now() < deadline, "the paired owner's tap did not save the memory; press answers {:?}\n{}", discord.callbacks(), daemon_log(&fixture));
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    discord.pending.lock().unwrap().push(json!({"op":0,"s":94,"t":"MESSAGE_CREATE","d":{"id":"94","channel_id":CHANNEL,"content":"write the file","author":{"id":"42","bot":false}}}));
    chat_pairing::wait("the write was not asked in the paired DM", 60, || questions_in(&discord).len() >= 2);
    let write = questions_in(&discord)[1].clone();
    assert!(as_discord_shows_it(write["content"].as_str().unwrap_or_default()).contains("discord-owner.txt"), "{write}");
    press_in_the_dm(&discord, 95, "42", &button_labeled(&write, "Approve"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let written = || -> Option<std::path::PathBuf> {
        let mut folders = vec![fixture.root.clone()];
        while let Some(folder) = folders.pop() {
            for entry in common::reads::absent_or_list(&folder) {
                let path = entry.path();
                if path.file_name().is_some_and(|name| name == "discord-owner.txt") { return Some(path); }
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) { folders.push(path); }
            }
        }
        None
    };
    while written().is_none() {
        assert!(std::time::Instant::now() < deadline, "the owner's approved write did not run; press answers {:?}; the model was told {:?}", discord.callbacks(), provider.requests().last().and_then(|wire| wire["messages"].as_array().and_then(|all| all.last().cloned())));
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    eprintln!("measured: paired Discord DM: stranger press answered {stranger:?} and saved nothing; owner tap saved the memory; owner approved the write and it ran at {:?}; in {:?}", written(), began.elapsed());
    let _ = fixture.cli(&["daemon","stop"]);
}

#[test]
fn with_owner_chat_approvals_off_a_paired_discord_memory_save_requires_dashboard_approval() {
    let began = std::time::Instant::now();
    let discord = FakeDiscord::start();
    let args = json!({"action":"write","partition":"shared","topic":"answer-preferences","description":"Answer preference","type":"feedback","content":"Use short answers."});
    let provider = FakeProvider::start(vec![Reply::tool("memory", &args.to_string()), Reply::text("The change was denied.")]);
    let fixture = Fixture::new("discord-memory-dashboard-approval");
    fixture.write_config(&config(&provider, &discord, "allowed_chat_ids = []\nowner_chat_approvals = false").replace("multi_agent = true", "multi_agent = false"));
    let layout = resolute::storage::Layout::at(fixture.home());
    let mut original = args.clone();
    original["content"] = json!("Use detailed answers.");
    resolute::memory::tool::run(&layout, fixture.project().to_str().unwrap(), "earlier", None, original.as_object().unwrap()).unwrap();
    let _daemon = start_daemon(&fixture);
    let code = chat_pairing::begin(&fixture, "discord");
    discord.pending.lock().unwrap().push(json!({"op":0,"s":90,"t":"MESSAGE_CREATE","d":{"id":"90","channel_id":CHANNEL,"content":format!("pair {code}"),"author":{"id":"42","bot":false}}}));
    chat_pairing::wait("Discord did not pair", 40, || chat_pairing::allowed(&fixture, &format!("dm:{CHANNEL}")));
    discord.pending.lock().unwrap().push(json!({"op":0,"s":91,"t":"MESSAGE_CREATE","d":{"id":"91","channel_id":CHANNEL,"content":"remember short answers","author":{"id":"42","bot":false}}}));
    let question = discord.wait_for_question(40).unwrap_or_else(|| panic!("no dashboard-only memory question: {}", daemon_log(&fixture)));
    let text = &as_discord_shows_it(question["content"].as_str().unwrap());
    assert!(text.contains("operator approves") && text.contains("dashboard") && !text.contains("Save this?") && !text.contains("Approve runs"), "{question}");
    let (approve, deny) = buttons(&question);
    for (sequence, action) in [(92, approve), (93, deny)] {
        discord.pending.lock().unwrap().push(json!({"op":0,"s":sequence,"t":"INTERACTION_CREATE","d":{"id":format!("p{sequence}"),"token":"private-press","type":3,"channel_id":CHANNEL,"user":{"id":"42"},"data":{"custom_id":action,"component_type":2}}}));
        if sequence == 92 {
            discord.wait_for_callback_saying("dashboard", 30).expect("a forged Discord approval was not refused");
            assert!(std::fs::read_to_string(resolute::memory::shared_dir(&layout).join("answer-preferences.md")).unwrap().contains("detailed answers"));
        }
    }
    chat_pairing::wait("the denial did not return to the agent", 40, || provider.requests().len() >= 2);
    assert!(std::fs::read_to_string(resolute::memory::shared_dir(&layout).join("answer-preferences.md")).unwrap().contains("detailed answers"));
    chat_pairing::no_code_in_logs(&fixture, &code);
    let _ = fixture.cli(&["daemon","stop"]);
    eprintln!("Discord dashboard-only memory approval measured in {:?}", began.elapsed());
}

#[test]
fn a_paired_owners_private_connection_in_a_discord_dm_names_the_machine_offers_only_approve_once_and_a_denial_dials_nothing() {
    let began = std::time::Instant::now();
    let command = "curl -sS http://10.255.255.1:8080/status";
    let discord = FakeDiscord::start();
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &json!({"command": command}).to_string()),
        Reply::text("The connection was refused."),
    ]);
    let fixture = Fixture::new("discord-paired-private-network");
    fixture.write_config(&config(&provider, &discord, "allowed_chat_ids = []\nallow_permission_prompts = true").replace("multi_agent = true", "multi_agent = false"));
    let _daemon = start_daemon(&fixture);
    let code = chat_pairing::begin(&fixture, "discord");
    discord.pending.lock().unwrap().push(json!({"op":0, "s":1, "t":"MESSAGE_CREATE", "d":{"id":"1", "channel_id":CHANNEL, "content":format!("pair {code}"), "author":{"id":"42", "bot":false}}}));
    chat_pairing::wait("Discord never paired", 40, || chat_pairing::allowed(&fixture, &format!("dm:{CHANNEL}")));
    discord.pending.lock().unwrap().push(json!({"op":0, "s":2, "t":"MESSAGE_CREATE", "d":{"id":"2", "channel_id":CHANNEL, "content":"check the status page on the lab box", "author":{"id":"42", "bot":false}}}));
    let question = discord.wait_for_question(60).unwrap_or_else(|| panic!("no network question reached the Discord DM.\n{}", daemon_log(&fixture)));
    let shown = as_discord_shows_it(question["content"].as_str().unwrap_or_default());
    for said in ["Your agent asks to connect to another machine.", "Address: 10.255.255.1", "Port: 8080", command] {
        assert!(shown.contains(said), "the Discord network question does not say `{said}`:\n{shown}");
    }
    let row = question["components"][0]["components"].as_array().cloned().unwrap_or_default();
    let labels: Vec<&str> = row.iter().filter_map(|button| button["label"].as_str()).collect();
    assert_eq!(labels, ["Approve once", "Deny"], "the paired owner's Discord DM is not offered exactly approve once and deny: {question}");
    let deny = row.iter().find(|button| button["label"] == "Deny").and_then(|button| button["custom_id"].as_str()).unwrap().to_string();
    discord.pending.lock().unwrap().push(json!({"op":0, "s":3, "t":"INTERACTION_CREATE", "d":{"id":"p3", "token":"press-token", "type":3, "channel_id":CHANNEL, "user":{"id":"42", "username":"owner"}, "data":{"custom_id":deny, "component_type":2}}}));
    discord.wait_for_callback_saying("Denied", 30).unwrap_or_else(|| panic!("the denial was not answered: {:?}", discord.callbacks()));
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert!(!daemon_log(&fixture).lines().any(|line| line.contains("connect_private_lease")), "a denied call dialed the private address");
    let _ = fixture.cli(&["daemon", "stop"]);
    eprintln!("Discord paired private network question and denial measured in {:?}", began.elapsed());
}

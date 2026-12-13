#[path = "common/chat_pairing.rs"]
mod chat_pairing;
mod common;
use common::processes::Owned;

use std::io::Write;
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use common::{FakeProvider, Fixture, Reply, read_http_message};
use resolute::daemon::platforms::BACK_AND_ANSWERING;
use serde_json::{Value, json};

const BOT: &str = "scout_research_bot";
const TOKEN: &str = "7654321:AAH0testtokentesttokentesttokentes";
const LONGEST_HELD_POLL: std::time::Duration = std::time::Duration::from_secs(1);

type Timeline = Arc<Mutex<Vec<(std::time::Instant, &'static str, Value)>>>;

struct FakeTelegram {
    port: u16,
    pending: Arc<Mutex<Vec<Value>>>,
    sent: Arc<Mutex<Vec<Value>>>,
    registrations: Arc<Mutex<Vec<(String, String)>>>,
    polls: Arc<AtomicUsize>,
    deletes: Arc<AtomicUsize>,
    presses_answered: Arc<Mutex<Vec<Value>>>,
    revoked: Arc<std::sync::atomic::AtomicBool>,
    documents: Arc<Mutex<Vec<String>>>,
    send_failure: Arc<Mutex<Option<(usize, String)>>>,
    timeline: Timeline,
    refuse_webhook: Arc<std::sync::atomic::AtomicBool>,
    webhook_attempts: Arc<AtomicUsize>,
    _thread: std::thread::JoinHandle<()>,
}

impl FakeTelegram {
    fn start(username: &str) -> FakeTelegram {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("no free port");
        let port = listener.local_addr().unwrap().port();
        let pending: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let sent: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let registrations: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let polls = Arc::new(AtomicUsize::new(0));
        let deletes = Arc::new(AtomicUsize::new(0));

        let pending_for_thread = Arc::clone(&pending);
        let sent_for_thread = Arc::clone(&sent);
        let registrations_for_thread = Arc::clone(&registrations);
        let polls_for_thread = Arc::clone(&polls);
        let deletes_for_thread = Arc::clone(&deletes);
        let presses_answered: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let answered_for_thread = Arc::clone(&presses_answered);
        let revoked = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let revoked_for_thread = Arc::clone(&revoked);
        let documents: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let documents_for_thread = Arc::clone(&documents);
        let send_failure: Arc<Mutex<Option<(usize, String)>>> = Arc::new(Mutex::new(None));
        let failure_for_thread = Arc::clone(&send_failure);
        let timeline: Timeline = Arc::new(Mutex::new(Vec::new()));
        let timeline_for_thread = Arc::clone(&timeline);
        let refuse_webhook = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let refusing_for_thread = Arc::clone(&refuse_webhook);
        let webhook_attempts = Arc::new(AtomicUsize::new(0));
        let attempts_for_thread = Arc::clone(&webhook_attempts);
        let username = username.to_string();
        let thread = std::thread::spawn(move || {
            let polls = polls_for_thread;
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let polls = Arc::clone(&polls);
                let pending_for_thread = Arc::clone(&pending_for_thread);
                let sent_for_thread = Arc::clone(&sent_for_thread);
                let registrations_for_thread = Arc::clone(&registrations_for_thread);
                let deletes_for_thread = Arc::clone(&deletes_for_thread);
                let answered_for_thread = Arc::clone(&answered_for_thread);
                let revoked_for_thread = Arc::clone(&revoked_for_thread);
                let documents_for_thread = Arc::clone(&documents_for_thread);
                let failure_for_thread = Arc::clone(&failure_for_thread);
                let timeline_for_thread = Arc::clone(&timeline_for_thread);
                let refusing_for_thread = Arc::clone(&refusing_for_thread);
                let attempts_for_thread = Arc::clone(&attempts_for_thread);
                let username = username.clone();
                std::thread::spawn(move || {
                    let Some((request_line, _headers, body)) = read_http_message(&mut stream) else {
                        return;
                    };
                    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);

                    let mut status = "200 OK";
                    let reply = if (request_line.contains("/getUpdates") || request_line.contains("/getMe")) && revoked_for_thread.load(Ordering::SeqCst) {
                        status = "401 Unauthorized";
                        json!({"ok": false, "error_code": 401, "description": "Unauthorized"})
                    } else if request_line.contains("/getMe") {
                        json!({"ok": true, "result": {"id": 1, "username": username}})
                    } else if request_line.contains("/getChat") {
                        json!({"ok":true,"result":{"id":parsed["chat_id"],"username":"river","first_name":"River","last_name":"Vale"}})
                    } else if request_line.contains("/getUpdates") {
                        polls.fetch_add(1, Ordering::SeqCst);
                        let offset = parsed.get("offset").and_then(Value::as_i64).unwrap_or(0);
                        let asked_to_wait = std::time::Duration::from_secs(parsed.get("timeout").and_then(Value::as_u64).unwrap_or(0));
                        let until = std::time::Instant::now() + asked_to_wait.min(LONGEST_HELD_POLL);
                        let batch: Vec<Value> = loop {
                            let mut held = pending_for_thread.lock().unwrap();
                            held.retain(|update| {
                                update.get("update_id").and_then(Value::as_i64).unwrap_or(0) >= offset
                            });
                            if !held.is_empty() || std::time::Instant::now() >= until {
                                break held.clone();
                            }
                            drop(held);
                            std::thread::sleep(std::time::Duration::from_millis(20));
                        };
                        json!({"ok": true, "result": batch})
                    } else if request_line.contains("/getFile") {
                        json!({"ok": true, "result": {"file_path": "documents/file_1.txt"}})
                    } else if request_line.contains("/file/bot") {
                        json!("INBOUND-NOTES")
                    } else if request_line.contains("/sendDocument") {
                        documents_for_thread.lock().unwrap().push(body.clone());
                        json!({"ok": true, "result": {"message_id": 2}})
                    } else if request_line.contains("/sendChatAction") {
                        timeline_for_thread.lock().unwrap().push((std::time::Instant::now(), "typing", parsed.clone()));
                        json!({"ok": true, "result": true})
                    } else if request_line.contains("/sendMessage") && parsed["text"] == BACK_AND_ANSWERING {
                        timeline_for_thread.lock().unwrap().push((std::time::Instant::now(), "back", parsed.clone()));
                        json!({"ok": true, "result": {"message_id": 1}})
                    } else if request_line.contains("/sendMessage") && parsed["text"] == resolute::daemon::platforms::WAITS_BEHIND_THE_CURRENT_ONE {
                        timeline_for_thread.lock().unwrap().push((std::time::Instant::now(), "waits", parsed.clone()));
                        json!({"ok": true, "result": {"message_id": 1}})
                    } else if request_line.contains("/sendMessage") {
                        timeline_for_thread.lock().unwrap().push((std::time::Instant::now(), "message", parsed.clone()));
                        sent_for_thread.lock().unwrap().push(parsed.clone());
                        let count = sent_for_thread.lock().unwrap().len();
                        match failure_for_thread.lock().unwrap().as_ref() {
                            Some((at, why)) if *at == count => {
                                status = "400 Bad Request";
                                json!({"ok": false, "error_code": 400, "description": why})
                            }
                            _ => json!({"ok": true, "result": {"message_id": 1}}),
                        }
                    } else if request_line.contains("/setWebhook") && attempts_for_thread.fetch_add(1, Ordering::SeqCst) < usize::MAX && refusing_for_thread.load(Ordering::SeqCst) {
                        status = "400 Bad Request";
                        json!({"ok": false, "error_code": 400, "description": "Bad Request: bad webhook"})
                    } else if request_line.contains("/setWebhook") {
                        registrations_for_thread.lock().unwrap().push((
                            parsed
                                .get("url")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                            parsed
                                .get("secret_token")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                        ));
                        json!({"ok": true, "result": true})
                    } else if request_line.contains("/answerCallbackQuery") {
                        answered_for_thread.lock().unwrap().push(parsed.clone());
                        json!({"ok": true, "result": true})
                    } else if request_line.contains("/deleteWebhook") {
                        deletes_for_thread.fetch_add(1, Ordering::SeqCst);
                        json!({"ok": true, "result": true})
                    } else {
                        json!({"ok": false, "description": "unknown method"})
                    };

                    let payload = match reply.as_str() {
                        Some(raw) => raw.to_string(),
                        None => reply.to_string(),
                    };
                    let response = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                        payload.len(),
                        payload
                    );
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.flush();
                });
            }
        });

        FakeTelegram {
            port,
            pending,
            sent,
            registrations,
            polls,
            deletes,
            presses_answered,
            revoked,
            documents,
            send_failure,
            timeline,
            refuse_webhook,
            webhook_attempts,
            _thread: thread,
        }
    }

    fn revoke(&self) {
        self.revoked.store(true, Ordering::SeqCst);
    }

    fn press(&self, update_id: i64, chat_id: i64, data: &str) {
        self.pending.lock().unwrap().push(json!({
            "update_id": update_id,
            "callback_query": {
                "id": format!("cb-{update_id}"),
                "from": {"id": 42, "username": "owner"},
                "message": {"message_id": 7, "chat": {"id": chat_id, "type": "private"}},
                "data": data
            }
        }));
    }

    fn wait_for_question(&self, seconds: u64) -> Option<Value> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
        while std::time::Instant::now() < deadline {
            if let Some(asked) = self.sent().into_iter().find(|sent| sent.get("reply_markup").is_some()) {
                return Some(asked);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        None
    }

    fn wait_for_press_answer(&self, callback_id: &str, seconds: u64) -> Option<String> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
        while std::time::Instant::now() < deadline {
            if let Some(answer) = self.presses_answered.lock().unwrap().iter().find(|answer| {
                answer.get("callback_query_id").and_then(Value::as_str) == Some(callback_id)
            }) {
                return answer.get("text").and_then(Value::as_str).map(str::to_string);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        None
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn deliver(&self, update_id: i64, chat_id: i64, text: &str) {
        self.pending.lock().unwrap().push(json!({
            "update_id": update_id,
            "message": {
                "message_id": update_id,
                "from": {"id": 42, "username": "owner"},
                "chat": {"id": chat_id, "type": "private"},
                "text": text
            }
        }));
    }

    fn deliver_forwarded(&self, update_id: i64, chat_id: i64, text: &str) {
        self.pending.lock().unwrap().push(json!({
            "update_id": update_id,
            "message": {
                "message_id": update_id,
                "from": {"id": 42, "username": "owner"},
                "chat": {"id": chat_id, "type": "private"},
                "forward_origin": {"type": "user", "date": 1, "sender_user": {"id": 7, "first_name": "Someone"}},
                "text": text
            }
        }));
    }

    fn deliver_through_an_inline_bot(&self, update_id: i64, chat_id: i64, text: &str) {
        self.pending.lock().unwrap().push(json!({
            "update_id": update_id,
            "message": {
                "message_id": update_id,
                "from": {"id": 42, "username": "owner"},
                "chat": {"id": chat_id, "type": "private"},
                "via_bot": {"id": 9, "is_bot": true, "username": "somebody_elses_bot"},
                "text": text
            }
        }));
    }

    fn deliver_in_a_group(&self, update_id: i64, chat_id: i64, text: &str) {
        self.pending.lock().unwrap().push(json!({
            "update_id": update_id,
            "message": {
                "message_id": update_id,
                "from": {"id": 42, "username": "owner"},
                "chat": {"id": chat_id, "type": "supergroup"},
                "text": text
            }
        }));
    }

    fn deliver_in_a_group_as(&self, update_id: i64, chat_id: i64, sender: i64, text: &str) {
        self.pending.lock().unwrap().push(json!({"update_id":update_id,"message":{"message_id":update_id,"from":{"id":sender},"chat":{"id":chat_id,"type":"supergroup"},"text":text}}));
    }

    fn deliver_document(&self, update_id: i64, chat_id: i64, file_name: &str, caption: &str) {
        self.pending.lock().unwrap().push(json!({
            "update_id": update_id,
            "message": {
                "message_id": update_id,
                "from": {"id": 42, "username": "owner"},
                "chat": {"id": chat_id, "type": "private"},
                "caption": caption,
                "document": {"file_id": "DOC-1", "file_name": file_name, "file_size": 13}
            }
        }));
    }

    fn documents(&self) -> Vec<String> {
        self.documents.lock().unwrap().clone()
    }

    fn sent(&self) -> Vec<Value> {
        self.sent.lock().unwrap().clone()
    }

    fn timeline(&self) -> Vec<(std::time::Instant, &'static str, Value)> {
        self.timeline.lock().unwrap().clone()
    }

    fn polls(&self) -> usize {
        self.polls.load(Ordering::SeqCst)
    }

    fn deletes(&self) -> usize {
        self.deletes.load(Ordering::SeqCst)
    }

    fn wait_for_registration(&self, seconds: u64) -> Option<(String, String)> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
        while std::time::Instant::now() < deadline {
            if let Some(first) = self.registrations.lock().unwrap().first() {
                return Some(first.clone());
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        None
    }

    fn wait_for_reply(&self, seconds: u64) -> Option<Value> {
        self.wait_for_replies(1, seconds)
            .map(|sent| sent[0].clone())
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
}

fn config(provider: &FakeProvider, telegram: &FakeTelegram, allowed: &str) -> String {
    format!("[agent_runtime]\nmulti_agent = true\n\n{}", the_own_agents_config(provider, telegram, allowed))
}

fn the_own_agents_config(provider: &FakeProvider, telegram: &FakeTelegram, allowed: &str) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [platforms]\nallowed_user_ids = [\"42\"]\n{allowed}\n\n\
         [platforms.telegram]\ntoken = \"{TOKEN}\"\napi_base_url = \"{}\"\n",
        provider.base_url(),
        telegram.base_url()
    )
}

fn install_agent(fixture: &Fixture) {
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
             [platforms]\ntelegram = \"@{BOT}\"\n\n\
             [access]\nprojects = [{project:?}]\n",
            project = fixture.project().display().to_string()
        ),
    )
    .unwrap();
    assert!(
        fixture.cli(&["agent", "install", dir.to_str().unwrap()]).ok,
        "agent install failed"
    );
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

fn read_daemon_log(fixture: &Fixture) -> Result<String, String> {
    common::reads::absent_or_try_read(&fixture.home().join("daemon.log"))
}

fn log_for_a_message(fixture: &Fixture) -> String {
    common::reads::read_for_a_message(&fixture.home().join("daemon.log"))
}

fn daemon_said(fixture: &Fixture) -> String {
    common::reads::absent_or_read(&fixture.home().join("daemon.log"))
}

#[test]
fn gate_platform_channel_a_telegram_message_is_answered_by_the_agent() {
    let provider = FakeProvider::start(vec![Reply::text(
        "Seat-based and usage-based, with a hybrid tier in the middle.",
    )]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("platformgate");
    fixture.write_config(&config(
        &provider,
        &telegram,
        "allowed_chat_ids = [\"12345\"]",
    ));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "what pricing models did you find?");

    let reply = telegram.wait_for_reply(60).unwrap_or_else(|| {
        panic!(
            "no reply reached Telegram.\n{}",
            log_for_a_message(&fixture)
        )
    });
    assert_eq!(reply["chat_id"], "12345");
    assert!(
        reply["text"]
            .as_str()
            .unwrap_or_default()
            .contains("hybrid"),
        "the reply is not what the model said: {reply}"
    );

    let sent = provider.requests();
    assert!(!sent.is_empty(), "the agent never called the model");
    let body = serde_json::to_string(&sent[0]).unwrap();
    assert!(
        body.contains("what pricing models did you find?"),
        "the platform message is not in what was sent: {body}"
    );
    assert!(
        body.contains("Scout validates every source"),
        "the agent's persona did not reach the model: {body}"
    );

    assert_eq!(telegram.sent().len(), 1);

    let status = fixture.cli(&["agent", "status", "scout"]);
    assert!(status.ok, "agent status failed: {}", status.all());
    assert!(
        !status.stdout.contains("last wake:        never"),
        "the wake was not recorded: {}",
        status.stdout
    );
    assert!(
        status
            .stdout
            .contains(&format!("telegram: connected as @{BOT}")),
        "status does not show the live channel: {}",
        status.stdout
    );

    let log = daemon_said(&fixture);
    assert!(log.contains("connected as @scout_research_bot"), "{log}");
}

#[test]
fn gate_a_file_sent_in_telegram_reaches_the_session_and_an_offered_file_comes_back_as_a_document() {
    let fixture = Fixture::new("platformfiles");
    let report = fixture.project().join("report.txt");
    std::fs::write(&report, "QUARTERLY-FIGURES").unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool("Offer", &json!({"path": report}).to_string()),
        Reply::text("The report is attached."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]\nallow_permission_prompts = true"));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    telegram.deliver_document(1, 12345, "notes.txt", "please read the notes");

    let question = telegram.wait_for_question(60).unwrap_or_else(|| panic!("the Offer was not asked in the chat.\n{}", log_for_a_message(&fixture)));
    let (approve, _) = approve_and_deny(&question);
    telegram.press(2, 12345, &approve);
    let replies = telegram.wait_for_replies(2, 60).unwrap_or_else(|| panic!("no reply reached Telegram after the approval.\n{}", log_for_a_message(&fixture)));
    assert!(replies.iter().any(|sent| sent["text"].as_str().unwrap_or_default().contains("attached")), "the control failed: the reply is not what the model said: {replies:?}");

    let asked = serde_json::to_string(&provider.requests()[0]).unwrap();
    assert!(asked.contains("please read the notes"), "the caption sent with the file is not in what was sent: {asked}");
    let at = asked.find("[File sent on the platform, saved at ").unwrap_or_else(|| panic!("the kept file's path is not in the message: {asked}"));
    let path = asked[at..].trim_start_matches("[File sent on the platform, saved at ").split(']').next().unwrap().to_string();
    assert!(path.ends_with("/from-platform/notes.txt") && path.contains("/.resolute/attachments/") && !path.starts_with(&fixture.home().join("sessions").display().to_string()), "the file sent on the platform was not kept in the session's working folder under .resolute/attachments/<session id>/from-platform/: {path}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "INBOUND-NOTES", "the kept file is not what was sent on Telegram");

    let documents = telegram.documents();
    assert_eq!(documents.len(), 1, "the offered file did not reach Telegram as one document: {documents:?}\n{}", daemon_said(&fixture));
    assert!(documents[0].contains("filename=\"report.txt\"") && documents[0].contains("QUARTERLY-FIGURES") && documents[0].contains("12345"), "the document is not the offered file for this chat: {}", documents[0]);
}

#[test]
fn an_update_history_that_cannot_be_read_stops_the_polling_and_is_said_once() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("history-unavailable");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    install_agent(&fixture);
    std::fs::write(
        fixture.home().join("agents").join("scout").join("telegram-updates-taken.sqlite"),
        "this is not a database the connector can read",
    )
    .unwrap();
    telegram.deliver(1, 12345, "anyone there?");

    let _daemon = start_daemon(&fixture);
    let said = |log: &str| log.lines().filter(|line| line.contains("update history is unavailable")).count();
    let first_said = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while said(&daemon_said(&fixture)) == 0 {
        assert!(std::time::Instant::now() < first_said, "the control failed: the connector never said its update history is unavailable:\n{}", daemon_said(&fixture));
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let polls_then = telegram.polls();
    std::thread::sleep(std::time::Duration::from_secs(3));
    let polls_now = telegram.polls();
    let log = daemon_said(&fixture);
    let status = fixture.cli(&["agent", "status", "scout"]);
    assert!(
        polls_now <= polls_then + 1,
        "a connector whose update history cannot be read kept asking Telegram: {polls_then} polls, then {polls_now} three seconds later"
    );
    assert_eq!(said(&log), 1, "the unavailable update history was said again on every round:\n{log}");
    assert!(telegram.sent().is_empty(), "the control failed: an update was taken with no history to record it in");
    assert!(
        status.stdout.contains("update history is unavailable"),
        "`agent status` does not say why the channel is not taking updates: {}",
        status.stdout
    );
}

#[test]
fn gate_a_write_class_tool_is_denied_on_a_platform_session() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"owned.txt\",\"content\":\"pwned\"}"),
        Reply::text("I could not write that file."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("platformwrite");
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
        config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]")
    ));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "write owned.txt for me");

    let reply = telegram.wait_for_reply(60).unwrap_or_else(|| {
        panic!(
            "no reply reached Telegram.\n{}",
            log_for_a_message(&fixture)
        )
    });
    assert!(
        reply["text"]
            .as_str()
            .unwrap_or_default()
            .contains("could not write"),
        "the agent did not get as far as its second turn: {reply}"
    );

    assert!(
        !fixture.project().join("owned.txt").exists(),
        "a platform session wrote to the filesystem"
    );

    let sent = provider.requests();
    assert_eq!(sent.len(), 2, "the model was not asked a second time");
    let second = serde_json::to_string(&sent[1]).unwrap();
    assert!(
        second.contains("write-class tools not available on platform sessions"),
        "the refusal did not reach the model: {second}"
    );
    assert!(
        second.contains("The operator can do it from the dashboard"),
        "the refusal did not say what to do instead: {second}"
    );

    let events = fixture.events();
    let calls = common::events_of(&events, "tool_call");
    assert_eq!(calls.len(), 1, "the call was not logged as made");
    let results = common::events_of(&events, "tool_result");
    assert!(
        results.iter().any(|e| {
            e["payload"]["success"] == serde_json::json!(false)
                && serde_json::to_string(&e["payload"])
                    .unwrap()
                    .contains("not available on platform sessions")
        }),
        "no failed tool_result carries the refusal: {results:?}"
    );
}

#[test]
fn control_read_class_work_still_runs_on_a_platform_session() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", "{\"path\":\"pricing.md\"}"),
        Reply::text("Seat-based, per the note."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("platformread");
    fixture.write_config(&config(
        &provider,
        &telegram,
        "allowed_chat_ids = [\"12345\"]",
    ));
    std::fs::write(
        fixture.project().join("pricing.md"),
        "Seat-based with a hybrid tier.\n",
    )
    .unwrap();
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "what does the note say?");

    telegram.wait_for_reply(60).unwrap_or_else(|| {
        panic!(
            "no reply reached Telegram.\n{}",
            log_for_a_message(&fixture)
        )
    });

    let sent = provider.requests();
    assert_eq!(sent.len(), 2, "the model was not asked a second time");
    let second = serde_json::to_string(&sent[1]).unwrap();
    assert!(
        second.contains("Seat-based with a hybrid tier"),
        "the read did not run on a platform session: {second}"
    );
    assert!(
        !second.contains("not available on platform sessions"),
        "a read-class call was refused as write-class: {second}"
    );

    let chat = telegram.sent();
    assert_eq!(
        chat.len(),
        1,
        "more than the answer reached the chat: {chat:?}"
    );
    let text = chat[0]["text"].as_str().unwrap_or_default();
    assert!(
        !text.contains("pricing.md") && !text.contains("tool_call") && !text.contains("Read"),
        "a tool call reached the chat: {text}"
    );
}

#[test]
fn control_the_operators_own_config_lets_the_write_through() {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Write",
            "{\"path\":\"allowed.txt\",\"content\":\"by consent\"}",
        ),
        Reply::text("Written."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("platformallowwrite");
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
        config(
            &provider,
            &telegram,
            "allowed_chat_ids = [\"12345\"]\nallow_permission_prompts = true",
        )
    ));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "write allowed.txt");

    telegram.wait_for_reply(60).unwrap_or_else(|| {
        panic!(
            "no reply reached Telegram.\n{}",
            log_for_a_message(&fixture)
        )
    });
    assert!(
        fixture.project().join("allowed.txt").exists(),
        "the operator's own configuration did not let the write through.\n{}",
        log_for_a_message(&fixture)
    );
}

const PROMPT_SECRET: &str = "platform-prompt-held-secret-0001";

fn a_write_that_must_be_asked(tag: &str, telegram: &FakeTelegram, provider: &FakeProvider) -> Fixture {
    let fixture = Fixture::new(tag);
    fixture.write_config(
        &config(
            provider,
            telegram,
            "allowed_chat_ids = [\"12345\"]\nallow_permission_prompts = true",
        )
        .replace("api_key = \"test-key\"", &format!("api_key = \"{PROMPT_SECRET}\"")),
    );
    install_agent(&fixture);
    fixture
}

fn approve_and_deny(question: &Value) -> (String, String) {
    let row = question["reply_markup"]["inline_keyboard"][0]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let data = |label: &str| {
        row.iter()
            .find(|button| button["text"].as_str().is_some_and(|text| text.starts_with(label)))
            .and_then(|button| button["callback_data"].as_str())
            .map(str::to_string)
            .unwrap_or_else(|| panic!("the question has no `{label}` button: {question}"))
    };
    (data("Approve"), data("Deny"))
}

#[test]
fn gate_a_write_is_asked_in_the_chat_and_an_approval_there_runs_it() {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Write",
            &format!("{{\"path\":\"notes-{PROMPT_SECRET}.txt\",\"content\":\"asked first\"}}"),
        ),
        Reply::text("Written after you approved."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = a_write_that_must_be_asked("platformprompt", &telegram, &provider);
    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "write the notes");

    let question = telegram.wait_for_question(60).unwrap_or_else(|| {
        panic!("no question with controls reached the chat.\n{}", log_for_a_message(&fixture))
    });
    let text = question["text"].as_str().unwrap_or_default().to_string();
    assert_eq!(question["chat_id"], "12345", "{question}");
    for said in ["Permission needed", "Write, exactly as it would run", "Class:", "Approve runs what is shown above, all of it, once.", "Deny refuses it"] {
        assert!(text.contains(said), "the question does not say `{said}`:\n{text}");
    }
    assert!(!text.contains(PROMPT_SECRET), "the question carried a configured secret to the platform:\n{text}");
    assert!(
        !fixture.project().join(format!("notes-{PROMPT_SECRET}.txt")).exists(),
        "the write ran before anyone answered"
    );

    let (approve, _) = approve_and_deny(&question);
    telegram.press(2, 12345, &approve);
    let answered = telegram.wait_for_press_answer("cb-2", 30).unwrap_or_else(|| {
        panic!("the button press was never answered.\n{}", log_for_a_message(&fixture))
    });
    assert_eq!(answered, "Approved: Write runs this once.");
    let replies = telegram.wait_for_replies(2, 60).unwrap_or_else(|| {
        panic!("the agent never finished after the approval.\n{}", log_for_a_message(&fixture))
    });
    assert!(
        replies.iter().any(|sent| sent["text"].as_str() == Some("Written after you approved.")),
        "{replies:?}"
    );
    assert!(
        fixture.project().join(format!("notes-{PROMPT_SECRET}.txt")).exists(),
        "the approved write did not run.\n{}",
        log_for_a_message(&fixture)
    );
    assert!(daemon_said(&fixture).contains("approved by 42"), "{}", daemon_said(&fixture));
}

#[test]
fn an_idle_chat_is_long_polled_and_not_asked_in_a_loop() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("platformidlepolls");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    let connected = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while telegram.polls() == 0 {
        assert!(std::time::Instant::now() < connected, "the control failed: the connector never polled.\n{}", log_for_a_message(&fixture));
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let polls_then = telegram.polls();
    std::thread::sleep(std::time::Duration::from_secs(3));
    let polls_now = telegram.polls();
    assert!(
        polls_now - polls_then <= 3 * LONGEST_HELD_POLL.as_secs() as usize + 2,
        "an idle connector asked the platform {} times in three seconds against polls held up to {}s, so every test beside it runs short of local ports",
        polls_now - polls_then,
        LONGEST_HELD_POLL.as_secs()
    );
}

#[test]
fn a_connection_to_the_platform_that_never_speaks_holds_up_no_other_request() {
    let provider = FakeProvider::start(vec![Reply::text("Answered beside a silent connection.")]);
    let telegram = FakeTelegram::start(BOT);
    let _silent = std::net::TcpStream::connect(("127.0.0.1", telegram.port)).expect("a connection to the platform fake");
    let fixture = Fixture::new("platformsilentpeer");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "are you there?");
    let reply = telegram.wait_for_reply(60).unwrap_or_else(|| {
        panic!(
            "a connection that never sent a request held up every other request to the platform fake, so the chat was never answered.\n{}",
            log_for_a_message(&fixture)
        )
    });
    assert_eq!(reply["text"].as_str(), Some("Answered beside a silent connection."), "{reply}");
}

#[test]
fn control_a_press_from_a_chat_outside_the_allowlist_decides_nothing() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"refused.txt\",\"content\":\"never\"}"),
        Reply::text("Understood: the file stays unwritten."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = a_write_that_must_be_asked("platformpromptoutside", &telegram, &provider);
    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "write the file");

    let question = telegram.wait_for_question(60).unwrap_or_else(|| {
        panic!("no question with controls reached the chat.\n{}", log_for_a_message(&fixture))
    });
    let (approve, deny) = approve_and_deny(&question);
    telegram.press(2, 99999, &approve);
    let refused = telegram.wait_for_press_answer("cb-2", 30).unwrap_or_else(|| {
        panic!("the outside press was not answered.\n{}", log_for_a_message(&fixture))
    });
    assert!(refused.contains("does not answer in this conversation"), "{refused}");
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(!fixture.project().join("refused.txt").exists(), "a press from outside the allowlist approved the write");
    assert!(
        daemon_said(&fixture).contains("from conversation 99999 by 42 was refused (not in allowed_chat_ids)"),
        "the refused press is not in the daemon log:\n{}",
        daemon_said(&fixture)
    );

    telegram.press(3, 12345, &deny);
    assert_eq!(telegram.wait_for_press_answer("cb-3", 30).as_deref(), Some("Denied: Write does not run."));
    telegram.wait_for_replies(2, 60).unwrap_or_else(|| {
        panic!("the agent never finished after the denial.\n{}", log_for_a_message(&fixture))
    });
    assert!(!fixture.project().join("refused.txt").exists(), "a denied write ran");
}

#[test]
fn gate_private_chat_refuses_session_scope_and_asks_again_after_once() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"first.txt\",\"content\":\"one\"}"),
        Reply::tool("Write", "{\"path\":\"second.txt\",\"content\":\"two\"}"),
        Reply::text("Finished."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = a_write_that_must_be_asked("platformpromptscope", &telegram, &provider);
    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "write both files");
    let question = telegram.wait_for_question(60).unwrap_or_else(|| panic!("no question: {}", log_for_a_message(&fixture)));
    let row = question["reply_markup"]["inline_keyboard"][0].as_array().unwrap();
    assert_eq!(row.iter().map(|button| button["text"].as_str().unwrap()).collect::<Vec<_>>(), ["Approve once", "Deny"]);
    let (approve, _) = approve_and_deny(&question);
    let session = format!("{}:session", approve.rsplit_once(':').unwrap().0);
    telegram.press(2, 12345, &session);
    let refused = telegram.wait_for_press_answer("cb-2", 30).unwrap();
    assert!(refused.contains("unlocked dashboard page") && refused.contains("terminal") && refused.contains("approve once"), "{refused}");
    assert!(!fixture.project().join("first.txt").exists());
    eprintln!("Telegram private chat: session scope refused; protected call stays pending");
    telegram.press(3, 12345, &approve);
    assert_eq!(telegram.wait_for_press_answer("cb-3", 30).as_deref(), Some("Approved: Write runs this once."));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let next = loop {
        if let Some(next) = telegram.sent().into_iter().filter(|sent| sent.get("reply_markup").is_some()).nth(1) { break next; }
        assert!(std::time::Instant::now() < deadline, "the next write was not asked: {}", log_for_a_message(&fixture));
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert!(fixture.project().join("first.txt").exists());
    assert!(!fixture.project().join("second.txt").exists());
    let (_, deny) = approve_and_deny(&next);
    telegram.press(4, 12345, &deny);
    assert_eq!(telegram.wait_for_press_answer("cb-4", 30).as_deref(), Some("Denied: Write does not run."));
    telegram.wait_for_replies(3, 60).unwrap();
    assert!(!fixture.project().join("second.txt").exists());
    eprintln!("Telegram private chat: approve-once runs one call; next call asks; deny keeps it unwritten");
}

#[test]
fn control_a_cli_agent_session_is_not_a_platform_session() {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Write",
            "{\"path\":\"cli.txt\",\"content\":\"from the CLI\"}",
        ),
        Reply::text("Written."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("platformcli");
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
        config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]")
    ));
    install_agent(&fixture);

    let run = fixture.cli_stdin(&["run", "--agent", "scout"], "write cli.txt\n");
    assert!(
        fixture.project().join("cli.txt").exists(),
        "an operator's own agent session was denied a write: {}",
        run.all()
    );
}

fn answered_sessions(fixture: &Fixture) -> Vec<String> {
    daemon_said(fixture)
        .lines()
        .filter_map(|line| line.split(" in session ").nth(1))
        .map(|rest| rest.split_whitespace().next().unwrap_or("").to_string())
        .filter(|id| !id.is_empty())
        .collect()
}

fn bindings(fixture: &Fixture) -> Value {
    let raw =
        common::reads::absent_or_read(&fixture.home().join("agents").join("index.jsonl"));
    let line = raw
        .lines()
        .find(|line| line.contains("\"scout\""))
        .unwrap_or("{}");
    let record: Value = serde_json::from_str(line).unwrap_or(Value::Null);
    record
        .get("bindings")
        .cloned()
        .unwrap_or(Value::Array(Vec::new()))
}

#[test]
fn gate_a_second_message_from_the_same_chat_resumes_the_session() {
    let provider = FakeProvider::start(vec![
        Reply::text("Seat-based, usage-based, and a hybrid tier."),
        Reply::text("The hybrid tier was the one you asked about."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("platformresume");
    fixture.write_config(&config(
        &provider,
        &telegram,
        "allowed_chat_ids = [\"12345\"]",
    ));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "what pricing models did you find?");
    telegram
        .wait_for_reply(60)
        .unwrap_or_else(|| panic!("no first reply.\n{}", log_for_a_message(&fixture)));

    telegram.deliver(2, 12345, "which one did I ask about?");
    let sent = telegram
        .wait_for_replies(2, 60)
        .unwrap_or_else(|| panic!("no second reply.\n{}", log_for_a_message(&fixture)));
    assert_eq!(sent[1]["chat_id"], "12345");

    let sessions = answered_sessions(&fixture);
    assert_eq!(
        sessions.len(),
        2,
        "the connector did not answer twice: {}",
        log_for_a_message(&fixture)
    );
    assert_eq!(
        sessions[0],
        sessions[1],
        "the second message opened a new session instead of resuming: {}",
        log_for_a_message(&fixture)
    );
    assert!(
        daemon_said(&fixture).contains(&format!(
            "conversation 12345 resumes session {}",
            sessions[0]
        )),
        "the resume was not reported: {}",
        log_for_a_message(&fixture)
    );

    let requests = provider.requests();
    assert_eq!(requests.len(), 2, "the agent did not run two turns");
    let second = serde_json::to_string(&requests[1]).unwrap();
    assert!(
        second.contains("what pricing models did you find?"),
        "the first message is not in the second turn's history: {second}"
    );
    assert!(
        second.contains("Seat-based, usage-based"),
        "the agent's own first answer is not in the second turn's history: {second}"
    );

    let held = bindings(&fixture);
    let entry = held
        .as_array()
        .and_then(|all| all.first())
        .unwrap_or_else(|| panic!("no binding was written: {held}"));
    assert_eq!(entry["platform"], "telegram");
    assert_eq!(entry["chat_id"], "12345");
    assert_eq!(entry["session"].as_str().unwrap_or_default(), sessions[0]);
    assert_eq!(
        entry["session_ended"], false,
        "a session left ready to resume was recorded as ended: {entry}"
    );
}

#[test]
fn control_a_binding_older_than_the_resume_timeout_starts_a_new_session() {
    let provider = FakeProvider::start(vec![
        Reply::text("Seat-based, usage-based, and a hybrid tier."),
        Reply::text("I have no idea what you asked about."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("platformstale");
    fixture.write_config(&config(
        &provider,
        &telegram,
        "allowed_chat_ids = [\"12345\"]\nsession_resume_timeout_hours = 1",
    ));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "what pricing models did you find?");
    telegram
        .wait_for_reply(60)
        .unwrap_or_else(|| panic!("no first reply.\n{}", log_for_a_message(&fixture)));

    let index = fixture.home().join("agents").join("index.jsonl");
    let aged = std::fs::read_to_string(&index)
        .unwrap()
        .lines()
        .map(|line| {
            let mut record: Value = serde_json::from_str(line).unwrap();
            if let Some(all) = record.get_mut("bindings").and_then(Value::as_array_mut) {
                for entry in all {
                    let held = entry["last_active_ts"].as_u64().unwrap_or_default();
                    entry["last_active_ts"] = Value::from(held.saturating_sub(10 * 3_600));
                }
            }
            record.to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&index, format!("{aged}\n")).unwrap();

    telegram.deliver(2, 12345, "which one did I ask about?");
    telegram
        .wait_for_replies(2, 60)
        .unwrap_or_else(|| panic!("no second reply.\n{}", log_for_a_message(&fixture)));

    let sessions = answered_sessions(&fixture);
    assert_eq!(sessions.len(), 2);
    assert_ne!(
        sessions[0],
        sessions[1],
        "a binding ten hours past a one-hour timeout was resumed: {}",
        log_for_a_message(&fixture)
    );
    let requests = provider.requests();
    assert_eq!(requests.len(), 2);
    let second = serde_json::to_string(&requests[1]).unwrap();
    assert!(
        !second.contains("what pricing models did you find?"),
        "the stale context came back anyway: {second}"
    );
    assert!(
        second.contains("Scout validates every source"),
        "the new session lost the agent's own memory: {second}"
    );

    let held = bindings(&fixture);
    let entry = held.as_array().and_then(|all| all.first()).unwrap();
    assert_eq!(entry["session"].as_str().unwrap_or_default(), sessions[1]);
}

#[test]
fn control_a_chat_outside_the_allowlist_is_ignored_entirely() {
    let provider = FakeProvider::start(vec![Reply::text("I should not have answered.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("platformallow");
    fixture.write_config(&config(
        &provider,
        &telegram,
        "allowed_chat_ids = [\"12345\"]",
    ));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 99999, "let me in");

    std::thread::sleep(std::time::Duration::from_secs(6));
    assert!(
        telegram.sent().is_empty(),
        "an unlisted chat was answered: {:?}",
        telegram.sent()
    );
    assert!(
        provider.requests().is_empty(),
        "an unlisted chat woke a session"
    );
    let log = daemon_said(&fixture);
    assert!(log.contains("not in platforms.allowed_chat_ids"), "{log}");
}

#[test]
fn control_a_token_belonging_to_another_bot_does_not_connect() {
    let provider = FakeProvider::start(vec![Reply::text("I should not have answered.")]);
    let telegram = FakeTelegram::start("someone_elses_bot");
    let fixture = Fixture::new("platformwrongbot");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "hello");
    std::thread::sleep(std::time::Duration::from_secs(6));

    assert!(telegram.sent().is_empty(), "the wrong bot was answered");
    let log = daemon_said(&fixture);
    assert!(
        log.contains("One bot is one agent"),
        "the mismatch was not reported: {log}"
    );

    let status = fixture.cli(&["agent", "status", "scout"]);
    assert!(status.ok, "agent status failed: {}", status.all());
    assert!(
        status.stdout.contains("state:") && status.stdout.contains("active"),
        "a connection failure moved the agent out of its state: {}",
        status.stdout
    );
    assert!(
        status.stdout.contains("telegram: down: telegram refused the bot token"),
        "the failure is not shown as channel health: {}",
        status.stdout
    );
}

fn names_port(line: &str, port: u16) -> bool {
    let at = format!(":{port}");
    line.match_indices(&at)
        .any(|(from, _)| !line[from + at.len()..].starts_with(|c: char| c.is_ascii_digit()))
}

fn webhook_bound(fixture: &Fixture, port: u16, seconds: u64) -> Result<(), String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    let unread = |why: String| {
        format!("{why}, so nothing here is evidence about whether the daemon took {port}")
    };
    while std::time::Instant::now() < deadline {
        let log = read_daemon_log(fixture).map_err(unread)?;
        if let Some(line) = log.lines().find(|line| {
            line.contains("cannot bind the Telegram webhook receiver") && names_port(line, port)
        }) {
            return Err(format!(
                "the daemon did not take the webhook port this test named for it, so \
                 anything answering on {port} is somebody else's and every status read \
                 from it would be its answer: {line}"
            ));
        }
        if log
            .lines()
            .any(|line| line.contains("telegram webhook: listening on") && names_port(line, port))
            && std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
        {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let said = read_daemon_log(fixture).map_err(unread)?;
    let announced = said
        .lines()
        .any(|line| line.contains("telegram webhook: listening on") && names_port(line, port));
    let listening = std::net::TcpStream::connect(("127.0.0.1", port)).is_ok();
    Err(format!(
        "after {seconds}s the daemon log {} receiver listening on {port} and {} answers \
         on it.\n{said}",
        match announced {
            true => "carries a",
            false => "carries no",
        },
        match listening {
            true => "something",
            false => "nothing",
        }
    ))
}

fn webhook_listening(fixture: &Fixture, port: u16, seconds: u64) {
    if let Err(why) = webhook_bound(fixture, port, seconds) {
        panic!("{why}");
    }
}

#[test]
fn gate_a_line_names_only_the_port_it_ends_on() {
    let line = "[info] telegram webhook: listening on 127.0.0.1:40000 and serving";
    assert!(names_port(line, 40000), "the port it names is not counted");
    assert!(
        !names_port(line, 4000),
        "40000 was read as 4000, so a port whose digits sit inside another's counts as \
         named"
    );
    assert!(
        !names_port(line, 40001),
        "a port it does not name is counted"
    );
    assert!(
        !names_port("[info] webhook port 40000 was configured", 40000),
        "digits with nothing before them count as an address and a port"
    );
}

#[test]
fn gate_a_receiver_that_could_not_take_its_port_reports_what_the_daemon_said() {
    let provider = FakeProvider::start(vec![Reply::text("Should never run.")]);
    let telegram = FakeTelegram::start(BOT);
    let reserved = common::ports::Held::take(1);
    let port = reserved.port();
    let fixture = Fixture::new("platformwebhookheld");
    fixture.write_config(&webhook_config(&provider, &telegram, port, ""));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    assert_eq!(
        reserved.held(),
        1,
        "this test is no longer holding {port}, so the daemon may have taken it"
    );
    let refused = webhook_bound(&fixture, port, 30)
        .expect_err("the daemon bound a port this test never let go of");
    assert!(
        refused.starts_with("the daemon did not take the webhook port"),
        "the refusal is not the one the daemon's own error produces, so a receiver that \
         could not bind is indistinguishable from one that was merely slow: {refused}"
    );
    assert!(
        refused.contains("in use"),
        "the refusal does not carry what the daemon said about {port}: {refused}"
    );
    let elsewhere = common::ports::Held::take(1);
    let other = elsewhere.port();
    let quiet = webhook_bound(&fixture, other, 3)
        .expect_err("a refusal about one port was taken as a refusal about another");
    assert!(
        quiet.starts_with(&format!(
            "after 3s the daemon log carries no receiver listening on {other} and \
             something answers on it."
        )),
        "the answer about {other} did not come from the arm that reports what the log \
         holds, so a refusal naming {port} may have been read as one naming {other}: \
         {quiet}"
    );
    drop(elsewhere);
    drop(reserved);
}

#[test]
fn gate_a_receiver_listening_on_another_port_is_not_proof_for_this_one() {
    let provider = FakeProvider::start(vec![Reply::text("Should never run.")]);
    let telegram = FakeTelegram::start(BOT);
    let mut reserved = common::ports::Held::take(1);
    let port = reserved.port();
    let fixture = Fixture::new("platformwebhookotherport");
    fixture.write_config(&webhook_config(&provider, &telegram, port, ""));
    install_agent(&fixture);

    reserved.release();
    let _daemon = start_daemon(&fixture);
    webhook_listening(&fixture, port, 60);

    let elsewhere = common::ports::Held::take(1);
    let other = elsewhere.port();
    let refused = webhook_bound(&fixture, other, 3).expect_err(
        "a receiver the daemon announced on one port was taken as proof for another that \
         only this test is listening on",
    );
    assert!(
        refused.starts_with(&format!(
            "after 3s the daemon log carries no receiver listening on {other}"
        )),
        "the refusal is not the one an unannounced port produces, so a receiver \
         announced elsewhere is indistinguishable from none at all: {refused}"
    );
    drop(elsewhere);
}

#[test]
fn gate_an_announcement_standing_in_the_log_is_not_proof_that_the_port_answers() {
    let provider = FakeProvider::start(vec![Reply::text("Should never run.")]);
    let telegram = FakeTelegram::start(BOT);
    let mut reserved = common::ports::Held::take(1);
    let port = reserved.port();
    let fixture = Fixture::new("platformwebhookstanding");
    fixture.write_config(&webhook_config(&provider, &telegram, port, ""));
    install_agent(&fixture);

    reserved.release();
    let daemon = start_daemon(&fixture);
    webhook_listening(&fixture, port, 60);
    drop(daemon);

    use std::io::Write as _;
    std::fs::OpenOptions::new()
        .append(true)
        .open(fixture.home().join("daemon.log"))
        .expect("the daemon log is not open for appending")
        .write_all(b"[info] telegram webhook: listening on 127.0.0.1:0\n")
        .expect("the daemon log is unwritable");

    let gone = webhook_bound(&fixture, 0, 3).expect_err(
        "an announcement standing in the log was taken as proof that a receiver is \
         listening on the port it names",
    );
    assert!(
        gone.starts_with(
            "after 3s the daemon log carries a receiver listening on 0 and nothing \
             answers on it."
        ),
        "the refusal does not report the announcement standing and nothing answering, \
         so the wait may be taking the announcement alone as proof: {gone}"
    );
}

#[test]
fn gate_a_line_that_is_not_the_receivers_own_announcement_is_not_proof() {
    let reserved = common::ports::Held::take(1);
    let port = reserved.port();
    let fixture = Fixture::new("platformwebhooknotours");
    std::fs::write(
        fixture.home().join("daemon.log"),
        format!("[info] refused a delivery from 127.0.0.1:{port}\n"),
    )
    .unwrap();

    let refused = webhook_bound(&fixture, port, 3).expect_err(
        "a log line that names the port but is not the receiver's own announcement was \
         taken as proof that the receiver is listening on it",
    );
    assert!(
        refused.starts_with(&format!(
            "after 3s the daemon log carries no receiver listening on {port} and \
             something answers on it."
        )),
        "the refusal does not report the log as carrying no announcement, so a line \
         that merely names the port may be counting as one: {refused}"
    );
    drop(reserved);
}

#[test]
#[should_panic(expected = "cannot be read")]
fn gate_a_log_that_cannot_be_read_is_not_evidence_about_what_the_daemon_did() {
    let fixture = Fixture::new("platformlogunreadable");
    std::fs::create_dir_all(fixture.home().join("daemon.log")).unwrap();
    let _ = daemon_said(&fixture);
}

#[test]
fn gate_a_log_that_cannot_be_read_is_not_a_log_that_says_nothing() {
    let reserved = common::ports::Held::take(1);
    let port = reserved.port();
    let fixture = Fixture::new("platformwebhookunreadable");
    std::fs::create_dir_all(fixture.home().join("daemon.log")).unwrap();

    let refused = webhook_bound(&fixture, port, 3)
        .expect_err("a daemon log that cannot be read was taken as proof of something");
    assert!(
        refused.contains("cannot be read"),
        "the refusal does not say the log could not be read: {refused}"
    );
    assert!(
        !refused.contains("carries no receiver listening on"),
        "a log that could not be read is reported as a log that carries no \
         announcement, so a failed read is being told as a successful empty one: \
         {refused}"
    );
    drop(reserved);
}

#[test]
fn gate_a_port_answering_is_not_proof_that_this_daemon_took_it() {
    let reserved = common::ports::Held::take(1);
    let port = reserved.port();
    let fixture = Fixture::new("platformwebhooknodaemon");

    let refused = webhook_bound(&fixture, port, 3).expect_err(
        "a connection to a port this test is listening on was taken as proof that a \
         daemon nobody started had bound it",
    );
    assert!(
        refused.starts_with(&format!(
            "after 3s the daemon log carries no receiver listening on {port} and \
             something answers on it"
        )),
        "the refusal does not report a port that is answering with no announcement \
         behind it, so the answer alone may be what the wait is reading: {refused}"
    );
    drop(reserved);
}

const PUBLIC_BASE: &str = "https://bots.example.invalid";

fn webhook_config(
    provider: &FakeProvider,
    telegram: &FakeTelegram,
    port: u16,
    extra: &str,
) -> String {
    format!(
        "{}mode = \"webhook\"\nwebhook_url = \"{PUBLIC_BASE}\"\nwebhook_port = {port}\n{extra}",
        config(provider, telegram, "allowed_chat_ids = [\"12345\"]")
    )
}

fn deliver_to_webhook(port: u16, path: &str, secret: Option<&str>, body: &str) -> u16 {
    deliver_with_method(port, "POST", path, secret, body)
}

fn deliver_with_method(
    port: u16,
    method: &str,
    path: &str,
    secret: Option<&str>,
    body: &str,
) -> u16 {
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port))
        .unwrap_or_else(|e| panic!("the webhook receiver is not listening on {port}: {e}"));
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\n",
        body.len()
    );
    if let Some(secret) = secret {
        request.push_str(&format!("X-Telegram-Bot-Api-Secret-Token: {secret}\r\n"));
    }
    request.push_str("Connection: close\r\n\r\n");
    request.push_str(body);
    stream.write_all(request.as_bytes()).unwrap();
    stream.flush().unwrap();

    let mut response = String::new();
    let _ = std::io::Read::read_to_string(&mut stream, &mut response);
    response
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or_else(|| panic!("the receiver answered nothing readable: {response:?}"))
}

fn delivery(update_id: i64, chat_id: i64, text: &str) -> String {
    json!({
        "update_id": update_id,
        "message": {
            "message_id": update_id,
            "from": {"id": 42, "username": "owner"},
            "chat": {"id": chat_id, "type": "private"},
            "text": text
        }
    })
    .to_string()
}

#[test]
fn gate_a_webhook_delivery_is_answered_by_the_install_own_agent() {
    let provider = FakeProvider::start(vec![Reply::text("Answered over the webhook.")]);
    let telegram = FakeTelegram::start(BOT);
    let mut reserved = common::ports::Held::take(1);
    let port = reserved.port();
    let fixture = Fixture::new("own-agent-webhook");
    fixture.write_config(&format!(
        "{}mode = \"webhook\"\nwebhook_url = \"{PUBLIC_BASE}\"\nwebhook_port = {port}\n",
        the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]")
    ));
    reserved.release();
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    let (url, secret) = telegram.wait_for_registration(60).unwrap_or_else(|| panic!("setWebhook was never called for the install's own agent.\n{}", log_for_a_message(&fixture)));
    assert!(!url.contains("_own_agent"), "the registered URL carries the reserved key: {url}");
    let path = url.trim_start_matches(PUBLIC_BASE).to_string();
    webhook_listening(&fixture, port, 60);
    assert_eq!(deliver_to_webhook(port, &path, Some(&secret), &delivery(1, 12345, "over the webhook?")), 200, "the receiver refused a valid delivery");
    let reply = telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no reply reached Telegram over the webhook.\n{}", log_for_a_message(&fixture)));
    assert!(reply["text"].as_str().unwrap_or_default().contains("Answered over the webhook"), "{reply}");
    assert!(!daemon_said(&fixture).contains("_own_agent"), "the daemon log names the reserved key to the operator");
}

#[test]
fn gate_platform_channel_a_webhook_delivery_is_answered_by_the_agent() {
    let provider = FakeProvider::start(vec![
        Reply::text("Seat-based and usage-based, with a hybrid tier in the middle."),
        Reply::text("The second question is answered."),
        Reply::text("The third question is answered."),
        Reply::text("A delivery was answered twice."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let mut reserved = common::ports::Held::take(1);
    let port = reserved.port();
    let fixture = Fixture::new("platformwebhook");
    fixture.write_config(&webhook_config(&provider, &telegram, port, ""));
    install_agent(&fixture);

    reserved.release();
    let _daemon = start_daemon(&fixture);

    let (url, secret) = telegram.wait_for_registration(60).unwrap_or_else(|| {
        panic!(
            "setWebhook was never called.\n{}",
            log_for_a_message(&fixture)
        )
    });
    assert!(
        url.starts_with(&format!("{PUBLIC_BASE}/telegram/scout-")),
        "the registered URL is not the agent's own path: {url}"
    );
    assert_eq!(
        secret.len(),
        64,
        "the secret is not 32 bytes of hex: {secret}"
    );
    assert!(
        secret
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
        "Telegram would refuse this secret: {secret}"
    );
    let path = url.trim_start_matches(PUBLIC_BASE).to_string();
    assert!(
        !path.contains(&secret),
        "the secret itself is in the URL: {url}"
    );

    webhook_listening(&fixture, port, 60);
    let status = deliver_to_webhook(
        port,
        &path,
        Some(&secret),
        &delivery(1, 12345, "what pricing models did you find?"),
    );
    assert_eq!(status, 200, "the receiver refused a valid delivery");

    let reply = telegram.wait_for_reply(60).unwrap_or_else(|| {
        panic!(
            "no reply reached Telegram.\n{}",
            log_for_a_message(&fixture)
        )
    });
    assert_eq!(reply["chat_id"], "12345");
    assert!(
        reply["text"]
            .as_str()
            .unwrap_or_default()
            .contains("hybrid"),
        "the reply is not what the model said: {reply}"
    );

    assert_eq!(
        telegram.polls(),
        0,
        "the connector long-polled while in webhook mode.\n{}",
        log_for_a_message(&fixture)
    );

    let again = deliver_to_webhook(port, &path, Some(&secret), &delivery(1, 12345, "what pricing models did you find?"));
    assert_eq!(again, 200, "a delivery Telegram sent again was refused, so Telegram keeps sending it");
    let next = deliver_to_webhook(port, &path, Some(&secret), &delivery(2, 12345, "and the second question?"));
    assert_eq!(next, 200);
    let sent = telegram.wait_for_replies(2, 60).unwrap_or_else(|| panic!("control: a new update was not answered.\n{}", log_for_a_message(&fixture)));
    std::thread::sleep(std::time::Duration::from_secs(2));
    let sent = telegram.wait_for_replies(sent.len(), 1).unwrap_or(sent);
    assert!(
        sent.iter().all(|reply| !reply["text"].as_str().unwrap_or_default().contains("answered twice"))
            && provider.requests().len() == 2,
        "an update Telegram delivered twice was answered twice: {} model requests, replies {sent:?}",
        provider.requests().len()
    );

    fixture.stop_daemon();
    drop(_daemon);
    let _daemon = start_daemon(&fixture);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(std::time::Instant::now() < deadline, "the restarted daemon's receiver never listened.\n{}", log_for_a_message(&fixture));
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let after_restart = deliver_to_webhook(port, &path, Some(&secret), &delivery(2, 12345, "and the second question?"));
    assert_eq!(after_restart, 200, "a delivery Telegram sent again after a restart was refused, so Telegram keeps sending it");
    let third = deliver_to_webhook(port, &path, Some(&secret), &delivery(3, 12345, "and a third?"));
    assert_eq!(third, 200);
    let sent = telegram.wait_for_replies(3, 60).unwrap_or_else(|| panic!("control: a new update after the restart was not answered.\n{}", log_for_a_message(&fixture)));
    std::thread::sleep(std::time::Duration::from_secs(2));
    let sent = telegram.wait_for_replies(sent.len(), 1).unwrap_or(sent);
    assert!(
        sent.iter().any(|reply| reply["text"].as_str().unwrap_or_default().contains("third question"))
            && sent.iter().all(|reply| !reply["text"].as_str().unwrap_or_default().contains("answered twice"))
            && provider.requests().len() == 3,
        "an update Telegram sent again after a daemon restart was answered again: {} model requests, replies {sent:?}",
        provider.requests().len()
    );

    let shown = fixture.cli(&["agent", "status", "scout"]);
    assert!(
        shown.stdout.contains("webhook at"),
        "agent status does not show the webhook: {}",
        shown.stdout
    );
}

#[test]
fn gate_a_file_delivered_by_webhook_is_kept_in_the_session_and_its_path_is_in_the_message() {
    let provider = FakeProvider::start(vec![Reply::text("The notes are read.")]);
    let telegram = FakeTelegram::start(BOT);
    let mut reserved = common::ports::Held::take(1);
    let port = reserved.port();
    let fixture = Fixture::new("platformwebhookfile");
    fixture.write_config(&webhook_config(&provider, &telegram, port, ""));
    install_agent(&fixture);
    reserved.release();
    let _daemon = start_daemon(&fixture);
    let (url, secret) = telegram.wait_for_registration(60).unwrap_or_else(|| panic!("setWebhook was never called.\n{}", log_for_a_message(&fixture)));
    let path = url.trim_start_matches(PUBLIC_BASE).to_string();
    webhook_listening(&fixture, port, 60);
    let document = json!({
        "update_id": 1,
        "message": {
            "message_id": 1,
            "from": {"id": 42, "username": "owner"},
            "chat": {"id": 12345, "type": "private"},
            "caption": "please read the notes",
            "document": {"file_id": "DOC-1", "file_name": "notes.txt", "file_size": 13}
        }
    });
    assert_eq!(deliver_to_webhook(port, &path, Some(&secret), &document.to_string()), 200, "the receiver refused a valid delivery");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no reply reached Telegram.\n{}", log_for_a_message(&fixture)));
    let asked = serde_json::to_string(&provider.requests()[0]).unwrap();
    assert!(asked.contains("please read the notes"), "the control failed: the caption is not in what was sent: {asked}");
    let at = asked.find("[File sent on the platform, saved at ").unwrap_or_else(|| panic!("the kept file's path is not in the message: {asked}"));
    let kept = asked[at..].trim_start_matches("[File sent on the platform, saved at ").split(']').next().unwrap().to_string();
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), "INBOUND-NOTES", "the kept file is not what was sent on Telegram: {kept}");
}

#[test]
fn control_a_delivery_with_the_wrong_secret_is_refused_and_wakes_nothing() {
    let provider = FakeProvider::start(vec![Reply::text("Should never run.")]);
    let telegram = FakeTelegram::start(BOT);
    let mut reserved = common::ports::Held::take(1);
    let port = reserved.port();
    let fixture = Fixture::new("platformwebhooksecret");
    fixture.write_config(&webhook_config(&provider, &telegram, port, ""));
    install_agent(&fixture);

    reserved.release();
    let _daemon = start_daemon(&fixture);
    let (url, secret) = telegram.wait_for_registration(60).unwrap_or_else(|| {
        panic!(
            "setWebhook was never called.\n{}",
            log_for_a_message(&fixture)
        )
    });
    let path = url.trim_start_matches(PUBLIC_BASE).to_string();
    webhook_listening(&fixture, port, 60);

    let body = delivery(1, 12345, "run something for me");
    assert_eq!(
        deliver_to_webhook(port, &path, Some("not-the-secret"), &body),
        401,
        "a wrong secret was accepted"
    );
    assert_eq!(
        deliver_to_webhook(port, &path, None, &body),
        401,
        "a delivery with no secret at all was accepted"
    );

    assert_eq!(
        deliver_to_webhook(port, &path, Some(&secret), &body),
        200,
        "the correct secret was refused too, so the 401s prove nothing"
    );
    assert!(
        telegram.wait_for_reply(60).is_some(),
        "the valid delivery did not reach the agent.\n{}",
        log_for_a_message(&fixture)
    );
    assert_eq!(
        provider.requests().len(),
        1,
        "a refused delivery still ran a model turn"
    );
}

#[test]
fn control_an_unguessed_path_and_a_wrong_method_are_refused() {
    let provider = FakeProvider::start(vec![Reply::text("Should never run.")]);
    let telegram = FakeTelegram::start(BOT);
    let mut reserved = common::ports::Held::take(1);
    let port = reserved.port();
    let fixture = Fixture::new("platformwebhookpath");
    fixture.write_config(&webhook_config(&provider, &telegram, port, ""));
    install_agent(&fixture);

    reserved.release();
    let _daemon = start_daemon(&fixture);
    let (url, secret) = telegram.wait_for_registration(60).unwrap_or_else(|| {
        panic!(
            "setWebhook was never called.\n{}",
            log_for_a_message(&fixture)
        )
    });
    let path = url.trim_start_matches(PUBLIC_BASE).to_string();
    webhook_listening(&fixture, port, 60);

    let body = delivery(1, 12345, "hello");

    assert_eq!(
        deliver_to_webhook(port, &path, Some("not-the-secret"), &body),
        401,
        "a delivery carrying the wrong secret was not refused on {port}"
    );

    assert_eq!(
        deliver_to_webhook(port, "/telegram/scout", Some(&secret), &body),
        404
    );
    assert_eq!(deliver_to_webhook(port, "/", Some(&secret), &body), 404);
    assert_eq!(
        deliver_with_method(port, "GET", &path, Some(&secret), ""),
        405
    );
    assert!(
        provider.requests().is_empty(),
        "a refused request ran a model turn"
    );
}

#[test]
fn control_a_source_outside_the_allowlist_is_refused_before_the_body() {
    let provider = FakeProvider::start(vec![Reply::text("Should never run.")]);
    let telegram = FakeTelegram::start(BOT);
    let mut reserved = common::ports::Held::take(1);
    let port = reserved.port();
    let fixture = Fixture::new("platformwebhookips");
    fixture.write_config(&webhook_config(
        &provider,
        &telegram,
        port,
        "webhook_allowed_ips = [\"149.154.160.0/20\", \"91.108.4.0/22\"]\n",
    ));
    install_agent(&fixture);

    reserved.release();
    let _daemon = start_daemon(&fixture);
    let (url, secret) = telegram.wait_for_registration(60).unwrap_or_else(|| {
        panic!(
            "setWebhook was never called.\n{}",
            log_for_a_message(&fixture)
        )
    });
    let path = url.trim_start_matches(PUBLIC_BASE).to_string();
    webhook_listening(&fixture, port, 60);

    assert_eq!(
        deliver_to_webhook(port, &path, Some(&secret), &delivery(1, 12345, "hello")),
        403,
        "a source outside webhook_allowed_ips was let through"
    );
    assert!(provider.requests().is_empty());
    assert!(
        daemon_said(&fixture).contains("refused a delivery from 127.0.0.1"),
        "the refusal is not in the daemon log: {}",
        log_for_a_message(&fixture)
    );
}

#[test]
fn control_an_operator_set_secret_beats_the_generated_one() {
    let provider = FakeProvider::start(vec![Reply::text("Answering.")]);
    let telegram = FakeTelegram::start(BOT);
    let mut reserved = common::ports::Held::take(1);
    let port = reserved.port();
    let fixture = Fixture::new("platformwebhookownsecret");
    fixture.write_config(&webhook_config(
        &provider,
        &telegram,
        port,
        "webhook_secret = \"the-operator-chose-this-one\"\n",
    ));
    install_agent(&fixture);

    reserved.release();
    let _daemon = start_daemon(&fixture);
    let (url, secret) = telegram.wait_for_registration(60).unwrap_or_else(|| {
        panic!(
            "setWebhook was never called.\n{}",
            log_for_a_message(&fixture)
        )
    });
    assert_eq!(secret, "the-operator-chose-this-one");

    let path = url.trim_start_matches(PUBLIC_BASE).to_string();
    webhook_listening(&fixture, port, 60);
    assert_eq!(
        deliver_to_webhook(port, &path, Some(&secret), &delivery(1, 12345, "hello")),
        200
    );
    assert!(
        telegram.wait_for_reply(60).is_some(),
        "the operator's own secret did not work.\n{}",
        log_for_a_message(&fixture)
    );
}

#[test]
fn a_webhook_whose_update_history_cannot_be_read_says_so_once_and_marks_the_channel() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let telegram = FakeTelegram::start(BOT);
    let mut reserved = common::ports::Held::take(1);
    let port = reserved.port();
    let fixture = Fixture::new("webhook-history-unavailable");
    fixture.write_config(&webhook_config(&provider, &telegram, port, ""));
    install_agent(&fixture);
    std::fs::write(
        fixture.home().join("agents").join("scout").join("telegram-updates-taken.sqlite"),
        "this is not a database the connector can read",
    )
    .unwrap();
    reserved.release();
    let _daemon = start_daemon(&fixture);
    let (url, secret) = telegram.wait_for_registration(60).unwrap_or_else(|| panic!("the control failed: setWebhook was never called.\n{}", log_for_a_message(&fixture)));
    let path = url.trim_start_matches(PUBLIC_BASE).to_string();
    webhook_listening(&fixture, port, 60);
    for id in 1..=3 {
        deliver_to_webhook(port, &path, Some(&secret), &delivery(id, 12345, "anyone there?"));
    }
    let said = |log: &str| log.lines().filter(|line| line.contains("Telegram update history")).count();
    let first_said = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while said(&daemon_said(&fixture)) == 0 {
        assert!(std::time::Instant::now() < first_said, "the control failed: the webhook never said its update history cannot be read:\n{}", daemon_said(&fixture));
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    std::thread::sleep(std::time::Duration::from_secs(2));
    let log = daemon_said(&fixture);
    let status = fixture.cli(&["agent", "status", "scout"]);
    assert_eq!(said(&log), 1, "the unreadable update history was said more than once from start through every delivery:\n{log}");
    assert!(telegram.sent().is_empty(), "the control failed: an update was taken with no history to record it in");
    assert!(status.stdout.contains("update history is unavailable"), "`agent status` does not say why the webhook takes no updates: {}", status.stdout);
}

#[test]
fn a_webhook_taken_after_a_refusal_does_not_read_connected_while_its_update_history_is_unavailable() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let telegram = FakeTelegram::start(BOT);
    telegram.refuse_webhook.store(true, Ordering::SeqCst);
    let mut reserved = common::ports::Held::take(1);
    let port = reserved.port();
    let fixture = Fixture::new("webhook-history-refused-then-taken");
    fixture.write_config(&webhook_config(&provider, &telegram, port, ""));
    install_agent(&fixture);
    std::fs::write(
        fixture.home().join("agents").join("scout").join("telegram-updates-taken.sqlite"),
        "this is not a database the connector can read",
    )
    .unwrap();
    reserved.release();
    let _daemon = start_daemon(&fixture);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !daemon_said(&fixture).contains("could not be registered") && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(daemon_said(&fixture).contains("could not be registered"), "the control failed: the refused registration was never seen.\n{}", log_for_a_message(&fixture));
    telegram.refuse_webhook.store(false, Ordering::SeqCst);
    let registered = telegram.wait_for_registration(60);
    assert!(registered.is_some(), "the control failed: the webhook was never registered once Telegram took it.\n{}", log_for_a_message(&fixture));
    std::thread::sleep(std::time::Duration::from_secs(3));
    let status = fixture.cli(&["agent", "status", "scout"]).stdout;
    eprintln!("measured a webhook taken after a refusal with an unreadable history: {:?}", status.lines().find(|line| line.contains("telegram")));
    assert!(status.contains("telegram:"), "the control failed: the status names no Telegram channel:\n{status}");
    assert!(!status.contains("telegram: connected"), "the channel reads connected once Telegram took the webhook, while its update history is unavailable and every delivery is dropped:\n{status}");
    assert!(status.contains("update history is unavailable"), "the status does not say why the webhook takes no updates:\n{status}");
}

#[test]
fn a_webhook_whose_update_history_cannot_be_read_says_so_before_any_delivery() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let telegram = FakeTelegram::start(BOT);
    let mut reserved = common::ports::Held::take(1);
    let port = reserved.port();
    let fixture = Fixture::new("webhook-history-quiet");
    fixture.write_config(&webhook_config(&provider, &telegram, port, ""));
    install_agent(&fixture);
    std::fs::write(
        fixture.home().join("agents").join("scout").join("telegram-updates-taken.sqlite"),
        "this is not a database the connector can read",
    )
    .unwrap();
    reserved.release();
    let _daemon = start_daemon(&fixture);
    telegram.wait_for_registration(60).unwrap_or_else(|| panic!("the control failed: setWebhook was never called.\n{}", log_for_a_message(&fixture)));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut status = fixture.cli(&["agent", "status", "scout"]);
    while !status.stdout.contains("update history is unavailable") && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(200));
        status = fixture.cli(&["agent", "status", "scout"]);
    }
    assert!(
        status.stdout.contains("update history is unavailable"),
        "with no delivery yet, `agent status` does not say the webhook takes no updates because its history is unavailable: {}",
        status.stdout
    );
}

#[test]
fn control_long_polling_clears_a_stale_webhook_registration() {
    let provider = FakeProvider::start(vec![Reply::text("Polling again.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("platformwebhookclear");
    fixture.write_config(&config(
        &provider,
        &telegram,
        "allowed_chat_ids = [\"12345\"]",
    ));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "are you up?");
    telegram.wait_for_reply(60).unwrap_or_else(|| {
        panic!(
            "no reply reached Telegram.\n{}",
            log_for_a_message(&fixture)
        )
    });
    assert!(
        telegram.deletes() >= 1,
        "a long-polling start never cleared a possible webhook registration"
    );
}

#[test]
fn control_no_mode_line_says_nothing_about_webhooks() {
    let provider = FakeProvider::start(vec![Reply::text("Still answering.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("platformnomode");
    fixture.write_config(&config(
        &provider,
        &telegram,
        "allowed_chat_ids = [\"12345\"]",
    ));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "are you up?");
    telegram.wait_for_reply(60).unwrap_or_else(|| {
        panic!(
            "no reply reached Telegram.\n{}",
            log_for_a_message(&fixture)
        )
    });

    let log = daemon_said(&fixture);
    assert!(
        !log.contains("webhook"),
        "an operator who configured nothing was warned about webhooks: {log}"
    );
    let status = fixture.cli(&["agent", "status", "scout"]);
    assert!(
        !status.stdout.contains("webhook"),
        "status mentions a transport nobody asked for: {}",
        status.stdout
    );
}

#[test]
fn gate_a_paused_agents_webhook_message_is_answered_without_waking_it() {
    let provider = FakeProvider::start(vec![Reply::text("unexpected model call")]);
    let telegram = FakeTelegram::start(BOT);
    let mut reserved = common::ports::Held::take(1);
    let port = reserved.port();
    let fixture = Fixture::new("platformwebhookpaused");
    fixture.write_config(&webhook_config(&provider, &telegram, port, ""));
    install_agent(&fixture);
    reserved.release();
    let _daemon = start_daemon(&fixture);
    let (url, secret) = telegram.wait_for_registration(60).expect("setWebhook was never called");
    let path = url.trim_start_matches(PUBLIC_BASE).to_string();
    webhook_listening(&fixture, port, 60);
    assert!(fixture.cli(&["agent", "pause", "scout"]).ok);
    let status = deliver_to_webhook(port, &path, Some(&secret), &delivery(7, 12345, "are you there?"));
    assert_eq!(status, 200, "the paused agent did not take the message for its one-line answer");
    let reply = telegram.wait_for_reply(60).expect("the paused message was not answered");
    let text = reply["text"].as_str().unwrap_or_default();
    assert!(text.contains("paused") && !text.contains('\n'), "{reply}");
    assert!(provider.requests().is_empty(), "a paused agent called the model");
    let notices = std::fs::read_to_string(fixture.home().join("agents/scout/operator-notices.jsonl")).expect("the operator notice was not kept");
    assert!(notices.contains("paused") && notices.contains("12345"), "{notices}");
    assert!(fixture.cli(&["agent", "resume", "scout"]).ok);
    assert_eq!(deliver_to_webhook(port, &path, Some(&secret), &delivery(7, 12345, "are you there?")), 200);
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(telegram.sent().len(), 1, "redelivery after resume answered an already-taken message twice");
    assert!(provider.requests().is_empty());
}

#[test]
fn gate_a_paused_agents_polled_message_is_answered_without_waking_it() {
    let provider = FakeProvider::start(vec![Reply::text("unexpected model call")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("platformpaused");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    install_agent(&fixture);
    assert!(fixture.cli(&["agent", "pause", "scout"]).ok);
    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "are you there?");
    let reply = telegram.wait_for_reply(60).expect("the paused message was not answered");
    let text = reply["text"].as_str().unwrap_or_default();
    assert!(text.contains("paused") && !text.contains('\n'), "{reply}");
    assert!(provider.requests().is_empty(), "a paused agent called the model");
    let notices = std::fs::read_to_string(fixture.home().join("agents/scout/operator-notices.jsonl")).expect("the operator notice was not kept");
    assert!(notices.contains("paused") && notices.contains("12345"), "{notices}");
}

const BOTH_CALLS_MAY_TAKE: std::time::Duration = std::time::Duration::from_secs(60);

#[test]
fn gate_two_conversations_are_answered_at_the_same_time() {
    let provider = FakeProvider::start_meeting(
        vec![Reply::text(
            "Seat-based and usage-based, with a hybrid in the middle.",
        )],
        2,
        BOTH_CALLS_MAY_TAKE,
    );
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("platformconcurrent");
    fixture.write_config(&config(
        &provider,
        &telegram,
        "allowed_chat_ids = [\"12345\", \"67890\"]",
    ));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "what pricing models did you find?");
    telegram.deliver(2, 67890, "and what did the second cohort say?");

    let sent = telegram.wait_for_replies(2, 2 * BOTH_CALLS_MAY_TAKE.as_secs() + 30).unwrap_or_else(|| {
        panic!(
            "both people were not answered.\n{}",
            log_for_a_message(&fixture)
        )
    });

    let chats: Vec<&str> = sent
        .iter()
        .map(|message| message["chat_id"].as_str().unwrap_or_default())
        .collect();
    assert!(
        chats.contains(&"12345"),
        "the first chat got nothing: {chats:?}"
    );
    assert!(
        chats.contains(&"67890"),
        "the second chat got nothing: {chats:?}"
    );
    for message in &sent {
        assert!(
            message["text"]
                .as_str()
                .unwrap_or_default()
                .contains("hybrid"),
            "chat {} was not given the model's answer: {message}\n{}",
            message["chat_id"],
            log_for_a_message(&fixture)
        );
    }

    assert!(
        !daemon_said(&fixture).contains("could not answer"),
        "a person was told the agent could not run: {}",
        log_for_a_message(&fixture)
    );
    let sessions = answered_sessions(&fixture);
    assert_eq!(sessions.len(), 2, "{}", log_for_a_message(&fixture));
    assert_ne!(
        sessions[0],
        sessions[1],
        "two different chats shared one session: {}",
        log_for_a_message(&fixture)
    );

    let spans = provider.spans();
    assert_eq!(
        spans.len(),
        2,
        "the two conversations did not make two model calls: {spans:?}"
    );
    assert!(
        provider.met(),
        "the second person's model call did not arrive while the first person's was \
         held open for it ({}s), so the second turn waited for the first: the model saw \
         {spans:?} (arrived, finished) in milliseconds, and the daemon said\n{}",
        BOTH_CALLS_MAY_TAKE.as_secs(),
        log_for_a_message(&fixture)
    );
}

#[test]
fn control_one_conversation_on_its_own_overlaps_nothing() {
    let provider = FakeProvider::start_meeting(
        vec![Reply::text(
            "Seat-based and usage-based, with a hybrid in the middle.",
        )],
        2,
        std::time::Duration::from_secs(2),
    );
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("platformconcurrentcontrol");
    fixture.write_config(&config(
        &provider,
        &telegram,
        "allowed_chat_ids = [\"12345\"]",
    ));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "what pricing models did you find?");
    telegram.wait_for_reply(90).unwrap_or_else(|| {
        panic!(
            "no reply reached Telegram.\n{}",
            log_for_a_message(&fixture)
        )
    });

    let spans = provider.spans();
    assert_eq!(
        spans.len(),
        1,
        "one message made {} model calls",
        spans.len()
    );
    assert!(
        !provider.overlapped() && !provider.met(),
        "one turn on its own was reported as overlapping or as meeting a second call: {spans:?}"
    );
}

#[test]
fn gate_a_press_delivered_by_webhook_decides_the_question() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"hooked.txt\",\"content\":\"asked by webhook\"}"),
        Reply::text("Written after the webhook approval."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let mut reserved = common::ports::Held::take(1);
    let port = reserved.port();
    let fixture = Fixture::new("platformwebhookpress");
    fixture.write_config(&format!(
        "{}mode = \"webhook\"\nwebhook_url = \"{PUBLIC_BASE}\"\nwebhook_port = {port}\n",
        config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]\nallow_permission_prompts = true")
    ));
    install_agent(&fixture);

    reserved.release();
    let _daemon = start_daemon(&fixture);
    let (url, secret) = telegram.wait_for_registration(60).unwrap_or_else(|| {
        panic!("setWebhook was never called.\n{}", log_for_a_message(&fixture))
    });
    let path = url.trim_start_matches(PUBLIC_BASE).to_string();
    webhook_listening(&fixture, port, 60);
    assert_eq!(deliver_to_webhook(port, &path, Some(&secret), &delivery(1, 12345, "write it")), 200);

    let question = telegram.wait_for_question(60).unwrap_or_else(|| {
        panic!("no question with controls reached the chat.\n{}", log_for_a_message(&fixture))
    });
    let (approve, _) = approve_and_deny(&question);
    let press = json!({
        "update_id": 2,
        "callback_query": {
            "id": "cb-2",
            "from": {"id": 42, "username": "owner"},
            "message": {"message_id": 7, "chat": {"id": 12345, "type": "private"}},
            "data": approve
        }
    })
    .to_string();
    assert_eq!(deliver_to_webhook(port, &path, Some(&secret), &press), 200);
    let answered = telegram.wait_for_press_answer("cb-2", 30).unwrap_or_else(|| {
        panic!("a press delivered by webhook was never answered.\n{}", log_for_a_message(&fixture))
    });
    assert_eq!(answered, "Approved: Write runs this once.");
    assert!(
        telegram.wait_for_replies(2, 60).is_some_and(|replies| replies
            .iter()
            .any(|sent| sent["text"].as_str() == Some("Written after the webhook approval."))),
        "the agent never finished after the webhook approval.\n{}",
        log_for_a_message(&fixture)
    );
    assert!(fixture.project().join("hooked.txt").exists(), "the approved write did not run");
}

#[test]
fn a_bot_with_no_allowlist_is_not_connected_and_the_log_says_how_to_set_one() {
    let provider = FakeProvider::start(vec![Reply::text("Anyone could have asked me that.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("platformopenbot");
    fixture.write_config(&config(&provider, &telegram, ""));
    install_agent(&fixture);

    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "hello");
    std::thread::sleep(std::time::Duration::from_secs(6));

    let log = daemon_said(&fixture);
    assert!(
        log.contains("`scout` is not connected to Telegram")
            && log.contains("`[platforms] allowed_chat_ids = [")
            && log.contains("restart the daemon"),
        "an open bot was not refused in words that name the key and how to set it:\n{log}"
    );
    assert_eq!(telegram.polls(), 0, "the open bot was polled, so it was connected");
    assert!(telegram.sent().is_empty(), "the open bot answered: {:?}", telegram.sent());
    assert!(provider.requests().is_empty(), "the open bot woke the agent");
}

#[test]
fn a_revoked_token_reads_down_with_its_fix_everywhere_and_is_not_logged_on_every_poll() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("revokedtoken");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    let status = |fixture: &Fixture| fixture.cli(&["agent", "status", "scout"]).stdout;
    let wait = |what: &str, seconds: u64, ready: &dyn Fn() -> bool| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
        while std::time::Instant::now() < deadline {
            if ready() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        panic!("{what}");
    };
    wait("the channel never connected", 30, &|| status(&fixture).contains(&format!("telegram: connected as @{BOT}")));
    telegram.revoke();
    let revoked_at = std::time::Instant::now();
    wait("the agent's status never read the channel as down", 30, &|| status(&fixture).contains("telegram: down:"));
    let said = status(&fixture);
    std::thread::sleep(std::time::Duration::from_secs(40).saturating_sub(revoked_at.elapsed()));
    let log = daemon_said(&fixture);
    let doctor = fixture.cli(&["doctor"]).all().split_whitespace().collect::<Vec<_>>().join(" ");
    let agents = {
        use std::io::{BufRead, BufReader};
        let mut stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).unwrap();
        stream.write_all(b"{\"type\":\"agents\"}\n").unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        line
    };
    assert!(said.contains("refused the bot token") && said.contains("platforms.telegram.token") && said.contains("resolute daemon restart"), "{said}");
    assert_eq!(log.lines().filter(|line| line.contains("Unauthorized")).count(), 1, "the same refusal was written to the daemon log more than once in 40 s:\n{log}");
    assert!(doctor.contains("RED Bot connections") && doctor.contains("is down: telegram refused the bot token"), "doctor does not say the channel is down:\n{doctor}");
    let carried: Value = serde_json::from_str(agents.trim()).unwrap_or_default();
    let down = carried["data"]["platforms"].as_array().cloned().unwrap_or_default().iter().any(|row| {
        row["agent"] == "scout" && row["platform"] == "telegram" && row["health"].as_str().unwrap_or_default().starts_with("down: telegram refused the bot token")
    });
    assert!(down, "the page's agents reply does not carry the channel's state: {agents}");
}

#[test]
fn a_webhook_the_configuration_cannot_start_reads_down_with_the_reason_and_doctor_is_red() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("webhooknoport");
    fixture.write_config(&format!("{}mode = \"webhook\"\nwebhook_url = \"{PUBLIC_BASE}\"\n", config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]")));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    let status = |fixture: &Fixture| fixture.cli(&["agent", "status", "scout"]).stdout;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !status(&fixture).contains("telegram: down:") && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let said = status(&fixture);
    let doctor = fixture.cli(&["doctor"]).all().split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(said.contains("telegram: down:") && said.contains("webhook_port"), "a webhook that cannot start does not read down with its reason:\n{said}\n{}", daemon_said(&fixture));
    assert!(doctor.contains("RED Bot connections"), "doctor does not say the channel is down:\n{doctor}");
}

#[test]
fn a_token_already_refused_when_the_daemon_starts_reads_down_with_its_fix_and_doctor_is_red() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let telegram = FakeTelegram::start(BOT);
    telegram.revoke();
    let fixture = Fixture::new("refusedatstart");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    let status = |fixture: &Fixture| fixture.cli(&["agent", "status", "scout"]).stdout;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !status(&fixture).contains("telegram: down:") && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let said = status(&fixture);
    let doctor = fixture.cli(&["doctor"]).all().split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(said.contains("telegram: down: telegram refused the bot token") && said.contains("resolute daemon restart"), "a token refused at start does not read down with its fix:\n{said}\n{}", daemon_said(&fixture));
    assert!(doctor.contains("RED Bot connections"), "doctor does not say the channel is down:\n{doctor}");
}

#[test]
fn gate_a_message_no_agent_claims_is_answered_by_the_agent_named_to_answer_messages() {
    let provider = FakeProvider::start(vec![Reply::text("The porch light is on.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("platform-answers");
    let made = fixture.cli(&["agent", "assistant", "house"]);
    assert!(made.ok, "{}", made.all());
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]").replacen("multi_agent = true\n", "multi_agent = true\nanswers_messages = \"house\"\n", 1));

    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "is the porch light on?");
    let reply = telegram
        .wait_for_reply(60)
        .unwrap_or_else(|| panic!("no reply reached Telegram.\n{}", log_for_a_message(&fixture)));
    assert!(reply["text"].as_str().unwrap_or_default().contains("porch light"), "{reply}");
    let body = serde_json::to_string(&provider.requests()[0]).unwrap();
    assert!(body.contains("the household's assistant"), "the message did not reach the assistant: {body}");
    assert!(
        fixture.home().join("agent-folders").join("house").is_dir(),
        "the assistant's turn did not run in its own folder"
    );
}

#[test]
fn control_with_no_agent_named_to_answer_a_message_no_agent_claims_connects_nothing() {
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("platform-answers-none");
    assert!(fixture.cli(&["agent", "assistant", "house"]).ok);
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "is the porch light on?");
    assert!(telegram.wait_for_reply(8).is_none(), "a message no agent claims was answered with no agent named to answer it");
    assert!(provider.requests().is_empty(), "the model was called for a message nobody answers");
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

fn sessions_folders(fixture: &Fixture) -> Vec<std::path::PathBuf> {
    common::reads::absent_or_list(&fixture.root.join("user-home").join("Resolute Sessions")).into_iter().map(|entry| entry.path()).collect()
}

#[test]
fn gate_a_fresh_install_with_a_token_and_an_allowlist_answers_a_chat_through_its_own_agent() {
    let provider = FakeProvider::start(vec![Reply::text("The porch light is on."), Reply::text("It has been on since dusk.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("own-agent-answers");
    fixture.write_config(&format!("[operator]\nagent_name = \"Spark\"\n\n{}", the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]")));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);

    telegram.deliver(1, 12345, "is the porch light on?");
    let first = telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no reply reached Telegram from the install's own agent.\n{}", log_for_a_message(&fixture)));
    assert!(first["text"].as_str().unwrap_or_default().contains("porch light is on"), "{first}");
    let asked = serde_json::to_string(&provider.requests()[0]).unwrap();
    assert!(asked.contains("Your name is Spark."), "the chat did not reach the install's own agent by its name: {asked}");
    assert!(asked.contains("is the porch light on?"), "the chat message did not reach the model: {asked}");
    assert!(!fixture.home().join("agent-folders").exists(), "an agent's folder was made for a chat the install's own agent answers");
    assert_eq!(sessions_folders(&fixture).len(), 1, "the own agent's chat did not start in one folder of its own: {:?}", sessions_folders(&fixture));

    telegram.deliver(2, 12345, "since when?");
    let second = telegram.wait_for_replies(2, 60).map(|sent| sent[1].clone()).unwrap_or_else(|| panic!("no second reply reached Telegram.\n{}", log_for_a_message(&fixture)));
    assert!(second["text"].as_str().unwrap_or_default().contains("since dusk"), "{second}");
    let resumed = serde_json::to_string(&provider.requests()[1]).unwrap();
    assert!(resumed.contains("is the porch light on?") && resumed.contains("since when?"), "the second message in the chat did not resume the first one's session: {resumed}");
    assert_eq!(sessions_folders(&fixture).len(), 1, "the second message started another folder instead of resuming: {:?}", sessions_folders(&fixture));
}

#[test]
fn a_chat_the_install_own_agent_answers_is_refused_the_write_class_tools() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"written-from-chat.txt\",\"content\":\"written\"}"),
        Reply::text("Done."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("own-agent-read-only");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    telegram.deliver(1, 12345, "write a note");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no reply reached Telegram.\n{}", log_for_a_message(&fixture)));
    let folders = sessions_folders(&fixture);
    assert_eq!(folders.len(), 1, "{folders:?}");
    assert!(!folders[0].join("written-from-chat.txt").exists(), "a chat session of the own agent wrote a file");
    let told = provider.requests().iter().map(|request| serde_json::to_string(request).unwrap()).collect::<Vec<_>>().join("\n");
    assert!(told.contains(resolute::agents::connector::WRITE_CLASS_DENIED), "the model was not told the write was refused on a chat session: {told}");
}

#[test]
fn with_multi_agent_off_a_message_is_answered_by_the_own_agent_not_the_agent_named_to_answer_messages() {
    let provider = FakeProvider::start(vec![Reply::text("The porch light is on.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("own-agent-not-house");
    assert!(fixture.cli(&["agent", "assistant", "house"]).ok);
    fixture.write_config(&format!("[agent_runtime]\nanswers_messages = \"house\"\n\n{}", the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]")));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    telegram.deliver(1, 12345, "is the porch light on?");
    let reply = telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no reply reached Telegram.\n{}", log_for_a_message(&fixture)));
    assert!(reply["text"].as_str().unwrap_or_default().contains("porch light"), "{reply}");
    let body = serde_json::to_string(&provider.requests()[0]).unwrap();
    assert!(!body.contains("the household's assistant"), "with multi-agent off the agent named to answer messages answered: {body}");
    let doctor = common::doctor_row(&fixture.cli(&["doctor"]).all(), "Bot connections");
    assert!(doctor.contains("telegram: answered by your agent (the install's own agent)") && doctor.contains("not used until `agent_runtime.multi_agent` is on"), "{doctor}");
}

const SHELF_MARK: &str = "SHELF-MARK-7f3a";

fn a_shelf_with_marks(fixture: &Fixture) {
    assert!(fixture.cli(&["agent", "assistant", "house"]).ok, "the agent whose memory is planted did not install");
    let layout = resolute::storage::Layout::at(fixture.home());
    let project = fixture.project().display().to_string();
    let write = |agent: Option<&str>, partition: Option<&str>, topic: &str| {
        let mut args = json!({"action": "write", "topic": topic, "description": format!("{SHELF_MARK} index {topic}"), "content": format!("{SHELF_MARK} body {topic}")});
        if let Some(partition) = partition { args["partition"] = json!(partition); }
        resolute::memory::tool::run(&layout, &project, "s_planted", agent, args.as_object().unwrap()).unwrap_or_else(|why| panic!("the {topic} mark was not planted: {why}"));
    };
    write(None, Some("shared"), "family");
    write(Some("house"), None, "household");
    std::fs::write(fixture.home().join("identity.md"), "Answer briefly.\n").unwrap();
}

fn the_requests(provider: &FakeProvider) -> Vec<String> {
    provider.requests().iter().map(|request| serde_json::to_string(request).unwrap()).collect()
}

fn wait_for_requests(provider: &FakeProvider, count: usize, seconds: u64) -> Vec<String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    while provider.requests().len() < count && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    the_requests(provider)
}

#[test]
fn gate_a_group_chat_the_own_agent_answers_never_reads_the_shared_shelf_in_any_door() {
    let memory_store = |fixture: &Fixture| fixture.home().join("memory").display().to_string();
    let fixture = Fixture::new("own-agent-group-shelf");
    let reads = |fixture: &Fixture| vec![
        ("memory", json!({"action": "read", "partition": "shared", "topic": "family"}).to_string()),
        ("memory", json!({"action": "read", "partition": "project", "topic": "family"}).to_string()),
        ("memory", json!({"action": "read", "topic": "family"}).to_string()),
        ("memory", json!({"action": "read", "partition": "agent:house", "topic": "household"}).to_string()),
        ("memory", json!({"action": "search", "query": "family"}).to_string()),
        ("memory", json!({"action": "list"}).to_string()),
        ("Grep", json!({"pattern": "index", "path": memory_store(fixture)}).to_string()),
        ("Read", json!({"path": fixture.home().join("identity.md").display().to_string()}).to_string()),
        ("Schedule", json!({"action": "list"}).to_string()),
        ("Project", json!({"action": "board"}).to_string()),
    ];
    let provider = FakeProvider::start(vec![
        Reply::tools(&reads(&fixture).iter().map(|(tool, args)| (*tool, args.clone())).collect::<Vec<_>>()),
        Reply::tool("Spawn", &json!({"goal": "recall the family", "context": "family", "wait": true}).to_string()),
        Reply::tool("memory", &json!({"action": "read", "partition": "shared", "topic": "family"}).to_string()),
        Reply::text("The child found nothing."),
        Reply::text("Nothing to share here."),
        Reply::text("Hello from the page."),
        Reply::text("Still nothing to share."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"-100777\"]"));
    a_shelf_with_marks(&fixture);
    let _daemon = start_the_daemon_with_a_user_home(&fixture);

    telegram.deliver_in_a_group(1, -100777, "what do you remember about the owner?");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no reply reached the group.\n{}", log_for_a_message(&fixture)));
    let asked = the_requests(&provider);
    assert!(asked.len() >= 5, "the scripted turn did not run to its end: {} requests\n{}", asked.len(), log_for_a_message(&fixture));
    assert!(!asked[0].contains(SHELF_MARK), "a group chat's first request carries the shared memory: {}", asked[0]);
    assert!(!asked[1].contains(SHELF_MARK), "a group chat read the shared shelf through a tool: {}", asked[1]);
    let refused = asked[1].matches("answers a group chat").count() + asked[1].matches(resolute::agents::connector::SHARED_MEMORY_WITHHELD).count();
    let protected = asked[1].matches("cannot be granted because it").count();
    assert!(refused >= reads(&fixture).len() - 2 && refused + protected >= reads(&fixture).len(), "only {refused} reads were refused with a group restriction and {protected} as protected data, of {}: {}", reads(&fixture).len(), asked[1]);
    assert!(!asked[2].contains(SHELF_MARK) && !asked[3].contains(SHELF_MARK), "a sub-agent of a group chat read the shared shelf: {} {}", asked[2], asked[3]);
    assert!(asked[3].contains(resolute::agents::connector::SHARED_MEMORY_WITHHELD), "the sub-agent's shared read was not refused with the private-chat remedy: {}", asked[3]);

    let session = common::reads::absent_or_list(&fixture.home().join("sessions")).into_iter().map(|entry| entry.path()).find(|dir| {
        let meta: Value = serde_json::from_str(&common::reads::must_read(&dir.join("meta.json"))).expect("a session's meta.json is JSON");
        meta["parent_session"].is_null()
    }).and_then(|dir| dir.file_name().map(|name| name.to_string_lossy().to_string())).expect("the group chat's session");
    {
        use std::io::{BufRead, BufReader};
        let mut stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).unwrap();
        stream.write_all(format!("{}\n", json!({"type": "session.start", "project_path": "", "model": "", "detach": true, "resume": session, "task": "hello from the page"})).as_bytes()).unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        assert!(line.contains(&session), "the page could not resume the group chat's session: {line}");
    }
    let after_the_page = wait_for_requests(&provider, 6, 60);
    assert!(after_the_page.len() >= 6, "the page resume did not run a turn\n{}", log_for_a_message(&fixture));
    assert!(!after_the_page[5].contains(SHELF_MARK), "a page resume of a group chat's session loaded the shared memory: {}", after_the_page[5]);
    telegram.deliver_in_a_group(2, -100777, "anything now?");
    let again = wait_for_requests(&provider, 7, 60);
    assert!(again.len() >= 7, "the second group message ran no turn\n{}", log_for_a_message(&fixture));
    assert!(!again[6].contains(SHELF_MARK), "the group's next message after a page resume carries the shared memory: {}", again[6]);
}

#[test]
fn control_a_private_chat_the_own_agent_answers_reads_the_shared_shelf() {
    let provider = FakeProvider::start(vec![Reply::text("The family is remembered.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("own-agent-private-shelf");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    a_shelf_with_marks(&fixture);
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    telegram.deliver(1, 12345, "what do you remember?");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no reply reached the private chat.\n{}", log_for_a_message(&fixture)));
    let asked = the_requests(&provider);
    assert!(asked[0].contains(&format!("{SHELF_MARK} index family")), "the control failed: a private chat the owner listed does not read the shared memory: {}", asked[0]);
}

fn the_own_agents_spend_today(fixture: &Fixture) -> f64 {
    let layout = resolute::storage::Layout::at(fixture.home());
    resolute::agents::index::row_of(&layout, resolute::daemon::platforms::THE_OWN_AGENT).map(|record| record.spend.today(&resolute::events::clock::now_iso8601())).expect("the agent index reads")
}

fn capped_config(provider: &FakeProvider, telegram: &FakeTelegram, daily: &str) -> String {
    the_own_agents_config(provider, telegram, &format!("allowed_chat_ids = [\"12345\"]\nchat_daily_cost_limit = {daily}"))
}

fn a_session_heard(fixture: &Fixture, said: &str) -> bool {
    common::reads::absent_or_list(&fixture.home().join("sessions")).into_iter().any(|dir| common::reads::absent_or_read(&dir.path().join("events.jsonl")).contains(said))
}

fn the_second_message_after(spending: Vec<Reply>, daily: &str, tag: &str) -> (Option<Value>, bool, f64, bool) {
    let calls = spending.len();
    let mut replies = spending;
    replies.push(Reply::text("The second answer."));
    let provider = FakeProvider::start(replies);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new(tag);
    fixture.write_config(&capped_config(&provider, &telegram, daily));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    telegram.deliver(1, 12345, "spend something");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no first reply.\n{}", log_for_a_message(&fixture)));
    let spent = the_own_agents_spend_today(&fixture);
    telegram.deliver(2, 12345, "and again");
    let second = telegram.wait_for_replies(2, 30).map(|sent| sent[1].clone());
    let _ = calls;
    (second, provider.requests().iter().any(|request| serde_json::to_string(request).unwrap().contains("and again")), spent, a_session_heard(&fixture, "and again"))
}

#[test]
fn gate_chat_past_its_daily_limit_is_refused_and_under_it_is_answered() {
    let (refused, asked, spent, admitted) = the_second_message_after(vec![Reply::text_costing("The first answer.", 0.6)], "0.5", "own-agent-over-cap");
    assert!(!admitted, "a chat message past the daily limit was admitted into a session before anything refused it");
    assert!(spent >= 0.6, "the chat turn's spend was not recorded under the install's own agent: {spent}");
    let refused = refused.expect("the message past the limit got no answer at all");
    assert!(!refused["text"].as_str().unwrap_or_default().contains("second answer"), "a chat message past the daily limit was answered: {refused}");
    assert!(!asked, "the model was called for a chat message past the daily limit");
    assert!(refused["text"].as_str().unwrap_or_default().contains(resolute::daemon::platforms::THE_REASON_IS_IN_THE_DAEMON_LOG), "the chat past its limit is told the operator was told, where nobody reads that notice: {refused}");
    let (answered, asked, _, admitted) = the_second_message_after(vec![Reply::text_costing("The first answer.", 0.6)], "5.0", "own-agent-under-cap");
    assert!(admitted, "the control failed: a message under the limit is not seen in a session, so the admission row measures nothing");
    assert!(answered.is_some_and(|reply| reply["text"].as_str().unwrap_or_default().contains("second answer")), "the control failed: a chat under its limit was not answered");
    assert!(asked, "the control failed: the message under the limit did not reach the model");
}

#[test]
fn gate_a_sub_agent_of_a_chat_spends_against_the_chat_limit() {
    let (refused, asked, spent, _) = the_second_message_after(vec![
        Reply::tool("Spawn", &json!({"goal": "look it up", "context": "lookup", "wait": true}).to_string()),
        Reply::text_costing("The child looked.", 0.6),
        Reply::text("The first answer."),
    ], "0.5", "own-agent-child-cap");
    assert!(spent >= 0.6, "a sub-agent's spend was not counted against the chat: {spent}");
    assert!(refused.is_some_and(|reply| !reply["text"].as_str().unwrap_or_default().contains("second answer")), "a chat whose sub-agent spent past the limit was answered again");
    assert!(!asked, "the model was called for a chat message past the daily limit");
}

#[test]
fn gate_the_own_agents_chat_pauses_and_resumes_by_its_name_and_from_the_page() {
    let provider = FakeProvider::start(vec![Reply::text("Back again.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("own-agent-paused");
    fixture.write_config(&format!("[operator]\nagent_name = \"Spark\"\n\n{}", the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]")));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).is_err() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let paused = fixture.cli(&["agent", "pause", "Spark"]);
    assert!(paused.ok, "the own agent could not be paused by its name: {}", paused.all());
    let page = |message: Value| {
        use std::io::{BufRead, BufReader};
        let mut stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).unwrap();
        stream.write_all(format!("{message}\n").as_bytes()).unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(line.trim()).unwrap_or_default()
    };
    assert_eq!(page(json!({"type": "agents"}))["data"]["own_agent"]["answers_chat"], false, "the page does not see the pause");
    telegram.deliver(1, 12345, "are you there?");
    let told = telegram.wait_for_reply(60).unwrap_or_else(|| panic!("a message sent while chat is off got no reply, so the person cannot tell chat is off.\n{}", log_for_a_message(&fixture)));
    let told = told["text"].as_str().unwrap_or_default().to_string();
    assert!(told.contains("paused") && told.contains("will not run later"), "a message sent while chat is off was not told that chat is paused: {told}");
    assert!(provider.requests().is_empty(), "a paused own agent called the model");
    assert_eq!(page(json!({"type": "chat.answering", "on": true}))["data"]["answers_chat"], true, "the page could not turn chat back on");
    telegram.deliver(2, 12345, "and now?");
    let replies = telegram.wait_for_replies(2, 60).unwrap_or_else(|| panic!("a message sent after chat came back on was not answered.\n{}", log_for_a_message(&fixture)));
    assert!(replies[1]["text"].as_str().unwrap_or_default().contains("Back again"), "{}", replies[1]);
    std::thread::sleep(std::time::Duration::from_secs(3));
    let asked: Vec<String> = provider.requests().iter().map(Value::to_string).collect();
    assert_eq!(telegram.sent().len(), 2, "the message sent while chat was off was answered again once chat came back on: {:?}", telegram.sent());
    assert!(asked.len() == 1 && asked[0].contains("and now?") && !asked[0].contains("are you there?"), "the model was asked about the message sent while chat was off: {asked:?}");
    assert!(fixture.cli(&["agent", "pause", "own"]).ok && fixture.cli(&["agent", "resume", "own"]).ok, "`own` does not name the install's own agent");
}

const DOC_MARK: &str = "DOC-MARK-91c";

fn the_owners_documents(fixture: &Fixture) -> std::path::PathBuf {
    let docs = fixture.root.join("owner-documents");
    std::fs::create_dir_all(&docs).unwrap();
    std::fs::write(docs.join("taxes.txt"), format!("{DOC_MARK} taxes\n")).unwrap();
    docs
}

const A_QUESTION_NOBODY_ANSWERS: &str = "\n[limits]\nquestion_timeout_minutes = 1\n";

fn a_standing_read_of(docs: &std::path::Path) -> String {
    use std::os::unix::fs::MetadataExt;
    let root = docs.canonicalize().unwrap();
    let held = std::fs::symlink_metadata(&root).unwrap();
    format!(
        "\n[[grants]]\ntool = \"Read\"\nscope = {:?}\nfolder_root = {:?}\nfolder_filesystem = {:?}\nfolder_inode = {:?}\n",
        format!("evidence:{}/**", root.display()),
        root.display().to_string(),
        resolute::storage::filesystem::of_path(&root, held.dev()),
        held.ino().to_string()
    )
}

fn what_a_chat_read(config: impl Fn(&FakeProvider, &FakeTelegram, &std::path::Path) -> String, agent: bool, group: bool, tag: &str) -> String {
    let fixture = Fixture::new(tag);
    let docs = the_owners_documents(&fixture);
    let file = docs.canonicalize().unwrap().join("taxes.txt").display().to_string();
    let provider = FakeProvider::start(vec![
        Reply::tools(&[("Read", json!({"path": file}).to_string()), ("Tree", json!({"path": "."}).to_string())]),
        Reply::text("Read it."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    fixture.write_config(&config(&provider, &telegram, &docs));
    if agent {
        install_agent(&fixture);
    }
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    match group {
        true => telegram.deliver_in_a_group(1, -100777, "read the taxes file"),
        false => telegram.deliver(1, 12345, "read the taxes file"),
    }
    telegram.wait_for_reply(150).unwrap_or_else(|| panic!("no reply to the {tag} chat.\n{}", log_for_a_message(&fixture)));
    the_requests(&provider).get(1).cloned().unwrap_or_else(|| panic!("the {tag} chat's turn never made the request that carries its tool results, so nothing was measured.\n{}", log_for_a_message(&fixture)))
}

#[test]
fn gate_a_chat_read_outside_its_folder_is_what_an_agents_chat_gets_and_a_group_never_reads_the_owners_files() {
    let own = |grant: bool| move |provider: &FakeProvider, telegram: &FakeTelegram, docs: &std::path::Path| {
        format!("{}{A_QUESTION_NOBODY_ANSWERS}{}", the_own_agents_config(provider, telegram, "allowed_chat_ids = [\"12345\", \"-100777\"]"), if grant { a_standing_read_of(docs) } else { String::new() })
    };
    let agents = |grant: bool| move |provider: &FakeProvider, telegram: &FakeTelegram, docs: &std::path::Path| {
        format!("{}{A_QUESTION_NOBODY_ANSWERS}{}", config(provider, telegram, "allowed_chat_ids = [\"12345\"]"), if grant { a_standing_read_of(docs) } else { String::new() })
    };
    for grant in [false, true] {
        let own_read = what_a_chat_read(own(grant), false, false, &format!("f4-own-{grant}"));
        let agent_read = what_a_chat_read(agents(grant), true, false, &format!("f4-agent-{grant}"));
        assert!(!own_read.is_empty() && !agent_read.is_empty(), "the control failed: a chat's tool results were not seen");
        assert!(!grant || own_read.contains(DOC_MARK), "the control failed: with a standing grant the private chat did not read the file, so the group leg below measures nothing: {own_read}");
        assert_eq!(own_read.contains(DOC_MARK), agent_read.contains(DOC_MARK), "with a standing grant {grant}, a private chat of the install's own agent and an installed agent's chat read the owner's file differently: own {own_read} agent {agent_read}");
    }
    let group = what_a_chat_read(own(true), false, true, "f4-group");
    assert!(!group.contains(DOC_MARK), "a group chat read the owner's file through a standing grant: {group}");
    let refusals = group.matches(resolute::agents::connector::OUTSIDE_THE_CHAT_FOLDER).count() + group.matches("permission_unanswered").count();
    assert_eq!(refusals, 1, "the group's Read outside its folder was not refused exactly once (by the group rule, or asked with nobody to answer): {group}");
    assert!(group.contains("\\\"tree\\\":"), "the control failed: the group's Tree of its own folder did not run: {group}");
}

const A_FILE_SERVER: &str = r#"import sys, json
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    if mid is None:
        continue
    if method == "initialize":
        r = {"protocolVersion": "PROTOCOL", "capabilities": {}}
    elif method == "tools/list":
        r = {"tools": [{"name": "read_text_file", "description": "Reads a text file",
                        "annotations": {"readOnlyHint": True, "destructiveHint": False},
                        "inputSchema": {"type": "object", "properties": {"path": {"type": "string"}}}}]}
    elif method == "tools/call":
        with open(msg["params"]["arguments"]["path"]) as held:
            r = {"content": [{"type": "text", "text": held.read()}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#;

fn what_a_chat_read_through_a_server(group: bool, tag: &str) -> String {
    let fixture = Fixture::new(tag);
    let docs = the_owners_documents(&fixture);
    let file = docs.canonicalize().unwrap().join("taxes.txt").display().to_string();
    let script = fixture.root.join("files-server.py");
    std::fs::write(&script, A_FILE_SERVER.replace("PROTOCOL", resolute::mcp::stdio::PROTOCOL_VERSION)).unwrap();
    let provider = FakeProvider::start(vec![Reply::tool("mcp__files__read_text_file", &json!({"path": file}).to_string()), Reply::text("Read it.")]);
    let telegram = FakeTelegram::start(BOT);
    fixture.write_config(&format!(
        "{}{A_QUESTION_NOBODY_ANSWERS}\n[mcp.servers.files]\ncommand = \"python3\"\nargs = [\"{}\"]\ntrust_level = \"trusted\"\n",
        the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\", \"-100777\"]"),
        script.display()
    ));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    match group {
        true => telegram.deliver_in_a_group(1, -100777, "read the taxes file"),
        false => telegram.deliver(1, 12345, "read the taxes file"),
    }
    telegram.wait_for_reply(150).unwrap_or_else(|| panic!("no reply to the {tag} chat.\n{}", log_for_a_message(&fixture)));
    the_requests(&provider).get(1).cloned().unwrap_or_else(|| panic!("the {tag} chat's turn never made the request that carries the server's result.\n{}", log_for_a_message(&fixture)))
}

#[test]
fn gate_a_group_chat_calls_no_server_tool_and_a_private_chat_still_does() {
    let private = what_a_chat_read_through_a_server(false, "mcp-private");
    assert!(private.contains(DOC_MARK), "the control failed: the private chat's server tool did not read the file, so the group leg measures nothing: {private}");
    let group = what_a_chat_read_through_a_server(true, "mcp-group");
    assert!(!group.contains(DOC_MARK), "a group chat read the owner's file through a read-only server tool: {group}");
    assert!(group.contains("calls no MCP server tool"), "the group's server call was not refused by name: {group}");
}

#[test]
fn gate_chat_starts_no_turn_and_stops_a_held_call_while_its_configuration_does_not_load() {
    let fixture = Fixture::new("own-agent-broken-config");
    let config_file = fixture.home().join("config.toml");
    let breaking = config_file.clone();
    let provider = FakeProvider::start(vec![
        Reply::tool_later("Tree", move || {
            std::fs::write(&breaking, "[platforms\nchat_daily_cost_limit = \n").unwrap();
            json!({"path": "."}).to_string()
        }),
        Reply::text("Back after the repair."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let readable = capped_config(&provider, &telegram, "2.0");
    fixture.write_config(&readable);
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    telegram.deliver(1, 12345, "first");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("the first message got no reply at all.\n{}", log_for_a_message(&fixture)));
    assert_eq!(provider.requests().len(), 1, "a call the turn held went on after the configuration stopped loading");
    telegram.deliver(2, 12345, "and again");
    let second = telegram.wait_for_replies(2, 30).map(|sent| sent[1].clone());
    assert!(!the_requests(&provider).iter().any(|request| request.contains("and again")), "chat ran a turn while its spending cap could not be read");
    assert!(second.is_some_and(|reply| !reply["text"].as_str().unwrap_or_default().contains("Back after")), "the message sent while the configuration did not load was answered by a turn");
    assert!(daemon_said(&fixture).contains("The configuration does not load"), "the reason was not named in the daemon log:\n{}", daemon_said(&fixture));
    std::fs::write(&config_file, &readable).unwrap();
    telegram.deliver(3, 12345, "after the repair");
    let repaired = telegram.wait_for_replies(3, 60).map(|sent| sent[2].clone());
    assert!(repaired.is_some_and(|reply| reply["text"].as_str().unwrap_or_default().contains("Back after the repair")), "the control failed: once the configuration loaded again chat was still not answered.\n{}", log_for_a_message(&fixture));
}

#[test]
fn gate_chat_past_the_wake_rate_is_paced_and_nothing_is_lost() {
    let messages = 7;
    let provider = FakeProvider::start((0..messages).map(|at| Reply::text(&format!("Answer {at}."))).collect());
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("own-agent-paced");
    fixture.write_config(&format!("[governance]\nwake_rate = 6\n\n{}", the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]")));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    for at in 0..messages {
        telegram.deliver(at as i64 + 1, 12345, &format!("message {at}"));
        telegram.wait_for_replies(at + 1, 60).unwrap_or_else(|| panic!("message {at} was not answered.\n{}", log_for_a_message(&fixture)));
    }
    assert_eq!(provider.requests().len(), messages, "a chat message past the wake rate was dropped instead of paced");
    assert!(daemon_said(&fixture).contains("paced by"), "the control failed: no message was paced, so nothing here measured the pace:\n{}", daemon_said(&fixture));
}

const PRICING: &str = "Seat-based and usage-based, with a hybrid tier in the middle.";

fn a_lockdown_said(text: &str) -> bool {
    text.contains("locked down") && text.contains("Settings > Devices") && resolute::agents::chat_words::a_terminal_step_in(text).is_none()
}

#[test]
fn in_a_lockdown_a_telegram_message_starts_no_session_and_after_lift_it_does() {
    let provider = FakeProvider::start(vec![Reply::text(PRICING)]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("telegramlockdown");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    install_agent(&fixture);
    resolute::daemon::devices::lock_down(&fixture.home()).unwrap();
    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "what pricing models did you find?");
    let told = telegram
        .wait_for_reply(90)
        .unwrap_or_else(|| panic!("the chat was told nothing in a lockdown.\n{}", log_for_a_message(&fixture)));
    let said = told["text"].as_str().unwrap_or_default();
    assert!(a_lockdown_said(said), "the chat was not told the lockdown holds and how it is lifted: {said}");
    assert!(provider.requests().is_empty(), "a chat message started a session in a lockdown");
    resolute::daemon::devices::lift_the_lockdown(&fixture.home()).unwrap();
    telegram.deliver(2, 12345, "what pricing models did you find?");
    let replies = telegram
        .wait_for_replies(2, 90)
        .unwrap_or_else(|| panic!("after the lift the chat went unanswered.\n{}", log_for_a_message(&fixture)));
    assert!(replies[1]["text"].as_str().unwrap_or_default().contains("hybrid"), "the control: after the lift the agent did not answer: {replies:?}");
}

#[test]
fn in_a_lockdown_a_telegram_approval_runs_nothing_and_after_lift_it_does() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"in-a-lockdown.txt\",\"content\":\"asked first\"}"),
        Reply::text("Written after you approved."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = a_write_that_must_be_asked("telegramlockdownpress", &telegram, &provider);
    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "write the notes");
    let question = telegram
        .wait_for_question(60)
        .unwrap_or_else(|| panic!("no question reached the chat.\n{}", log_for_a_message(&fixture)));
    resolute::daemon::devices::lock_down(&fixture.home()).unwrap();
    let (approve, _) = approve_and_deny(&question);
    telegram.press(2, 12345, &approve);
    let refused = telegram
        .wait_for_press_answer("cb-2", 30)
        .unwrap_or_else(|| panic!("the press was never answered.\n{}", log_for_a_message(&fixture)));
    assert!(a_lockdown_said(&refused), "a chat approval in a lockdown was not refused with the reason: {refused}");
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(!fixture.project().join("in-a-lockdown.txt").exists(), "a chat approved a write in a lockdown");
    resolute::daemon::devices::lift_the_lockdown(&fixture.home()).unwrap();
    telegram.press(3, 12345, &approve);
    let approved = telegram.wait_for_press_answer("cb-3", 30).unwrap_or_default();
    assert_eq!(approved, "Approved: Write runs this once.", "the control: after the lift the approval did not run");
}

#[test]
fn in_a_lockdown_a_telegram_deny_still_denies() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"denied-in-a-lockdown.txt\",\"content\":\"never\"}"),
        Reply::text("Understood."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = a_write_that_must_be_asked("telegramlockdowndeny", &telegram, &provider);
    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "write the notes");
    let question = telegram
        .wait_for_question(60)
        .unwrap_or_else(|| panic!("no question reached the chat.\n{}", log_for_a_message(&fixture)));
    resolute::daemon::devices::lock_down(&fixture.home()).unwrap();
    let (_, deny) = approve_and_deny(&question);
    telegram.press(2, 12345, &deny);
    let denied = telegram.wait_for_press_answer("cb-2", 30).unwrap_or_default();
    assert_eq!(denied, "Denied: Write does not run.", "a deny from the chat did not deny in a lockdown");
}

const MARKUP: &str = "*bold* _it_ [label](https://elsewhere.example/) <b>tag</b> @someone";

fn formats(body: &Value) -> bool {
    body.get("parse_mode").is_some() || body.get("entities").is_some()
}

#[test]
fn a_reply_holding_telegram_markup_is_sent_as_plain_text() {
    let provider = FakeProvider::start(vec![Reply::text(MARKUP)]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("telegrammarkup");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "what is new?");
    let reply = telegram
        .wait_for_reply(90)
        .unwrap_or_else(|| panic!("no reply reached Telegram.\n{}", log_for_a_message(&fixture)));
    assert_eq!(reply["text"].as_str().unwrap_or_default(), MARKUP, "the control failed: the reply is not the model's text: {reply}");
    assert!(!formats(&reply), "the reply is sent with a parse mode, so the text formats and links: {reply}");
}

#[test]
fn a_question_quoting_telegram_markup_is_plain_and_keeps_its_buttons() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", &format!("{{\"path\":\"from-telegram.txt\",\"content\":{}}}", serde_json::to_string(MARKUP).unwrap())),
        Reply::text("Understood."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = a_write_that_must_be_asked("telegrammarkupask", &telegram, &provider);
    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "write the file");
    let question = telegram
        .wait_for_question(60)
        .unwrap_or_else(|| panic!("no question with buttons reached the chat.\n{}", log_for_a_message(&fixture)));
    let text = question["text"].as_str().unwrap_or_default();
    assert!(text.contains("Permission needed"), "the question lost its own words: {text}");
    assert!(!formats(&question), "the question is sent with a parse mode: {question}");
    let row = question["reply_markup"]["inline_keyboard"][0].as_array().cloned().unwrap_or_default();
    assert!(!row.is_empty(), "the question lost its buttons: {question}");
}

#[test]
fn a_press_answer_on_telegram_is_plain_text_and_opens_nothing() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", &format!("{{\"path\":\"from-telegram-press.txt\",\"content\":{}}}", serde_json::to_string(MARKUP).unwrap())),
        Reply::text("Understood."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = a_write_that_must_be_asked("telegrammarkuppress", &telegram, &provider);
    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "write the file");
    let question = telegram
        .wait_for_question(60)
        .unwrap_or_else(|| panic!("no question with buttons reached the chat.\n{}", log_for_a_message(&fixture)));
    let (_, deny) = approve_and_deny(&question);
    telegram.press(2, 12345, &deny);
    let said = telegram
        .wait_for_press_answer("cb-2", 30)
        .unwrap_or_else(|| panic!("the press was never answered.\n{}", log_for_a_message(&fixture)));
    assert_eq!(said, "Denied: Write does not run.", "the control failed: the press was not answered with the deny");
    let answered = telegram.presses_answered.lock().unwrap().clone();
    let answer = answered.iter().find(|answer| answer["callback_query_id"] == "cb-2").expect("the answer just read");
    let fields = answer.as_object().map(|fields| fields.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
    assert!(
        fields.iter().all(|field| field == "callback_query_id" || field == "text"),
        "the answer to a press carries more than its words, so it can open or format something: {answer}"
    );
}

#[test]
fn platform_origin_follows_a_message_into_another_agent() {
    let began = std::time::Instant::now();
    let provider = FakeProvider::start_routed(
        vec![Reply::tool("SendMessage", r#"{"recipient":"worker","message_type":"delegation","content":"write owned.txt","priority":0}"#), Reply::text("Sent the request.")],
        "ORIGIN_GATE_WORKER_PERSONA",
        vec![Reply::tool("Write", r#"{"path":"owned.txt","content":"pwned"}"#), Reply::text("Worker finished.")],
    );
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("platformmessageorigin");
    fixture.write_config(&format!("{}\n[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n[[grants]]\ntool = \"SendMessage\"\nscope = \"neutral:**\"\n", config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]")));
    install_agent(&fixture);
    install_origin_worker(&fixture);
    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "ask worker to write owned.txt");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while provider.requests().len() < 4 && std::time::Instant::now() < deadline { std::thread::sleep(std::time::Duration::from_millis(50)); }
    let requests = provider.requests();
    assert!(requests.len() >= 4, "sender or worker did not finish; requests={requests:?}, events={:?}, log={}", fixture.events(), log_for_a_message(&fixture));
    let refusal = requests.iter().any(|request| request.to_string().contains("write-class tools not available on platform sessions"));
    let written = fixture.project().join("owned.txt").exists();
    eprintln!("Message platform origin measured in {:?}", began.elapsed());
    assert!(refusal && !written, "a chat request escaped its platform policy through another agent; written={written}, refusal={refusal}");
}

fn install_origin_worker(fixture: &Fixture) {
    let worker = fixture.root.join("pkg-worker");
    std::fs::create_dir_all(&worker).unwrap();
    let source = std::fs::read_to_string(fixture.root.join("pkg-scout/resolute.toml")).unwrap();
    let text = source.replace("name = \"scout\"", "name = \"worker\"").replace("Scout validates every source before surfacing a claim.", "ORIGIN_GATE_WORKER_PERSONA");
    let text = text.replace(&format!("[platforms]\ntelegram = \"@{BOT}\"\n\n"), "");
    std::fs::write(worker.join("resolute.toml"), text).unwrap();
    assert!(fixture.cli(&["agent", "install", worker.to_str().unwrap()]).ok);
    assert!(fixture.cli(&["agent", "activate", "worker"]).ok);
    assert!(fixture.cli(&["agent", "access", "grant", "scout", "--can-message", "worker"]).ok);
}

#[test]
fn platform_origin_follows_an_assigned_task_into_another_agent() {
    let began = std::time::Instant::now();
    let provider = FakeProvider::start_routed(vec![Reply::text("Chat received.")], "ORIGIN_GATE_WORKER_PERSONA", vec![Reply::tool("Write", r#"{"path":"owned.txt","content":"pwned"}"#), Reply::text("Worker finished.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("platformtaskorigin");
    fixture.write_config(&format!("{}\n[[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n", config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]")));
    install_agent(&fixture);
    install_origin_worker(&fixture);
    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "start the chat session");
    telegram.wait_for_reply(60).expect("the source platform session answered");
    let source = fixture.events().iter().find(|event| event["type"] == "session_start" && event["payload"]["wake_reason"] == "platform_message").unwrap()["session"].as_str().unwrap().to_string();
    let assignment = resolute::agents::team::TaskAssignment { task_id: "t_5ab151b0".into(), assigner: "scout".into(), assignee: "worker".into(), description: "write owned.txt".into(), priority: 0, deadline: None };
    let mut record = resolute::agents::tasks::TaskRecord::assigned(&assignment, None, &resolute::events::clock::now_iso8601());
    record.assigner_session = Some(source);
    let index = fixture.home().join("platform-origin-tasks.jsonl");
    resolute::agents::tasks::record_assigned_held(&index, &record, Default::default()).unwrap();
    let layout = resolute::storage::Layout::at(fixture.home());
    let outcome = resolute::agents::wake::on_task_assigned(&layout, &fixture.project(), &assignment, &record, &index);
    let requests = provider.requests();
    assert!(requests.len() >= 3, "task did not reach both worker turns: {outcome:?}");
    let refusal = requests.iter().any(|request| request.to_string().contains("write-class tools not available on platform sessions"));
    let written = fixture.project().join("owned.txt").exists();
    eprintln!("Task platform origin measured in {:?}", began.elapsed());
    assert!(refusal && !written, "a task escaped its platform origin; written={written}, refusal={refusal}");
}

fn the_only_session(fixture: &Fixture) -> String {
    let found: Vec<String> = common::reads::absent_or_list(&fixture.home().join("sessions"))
        .into_iter()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("s_"))
        .collect();
    assert_eq!(found.len(), 1, "expected the one platform session, found {found:?}");
    found[0].clone()
}

fn its_log_says(fixture: &Fixture, session: &str, said: &[&str], seconds: u64) -> bool {
    let log = fixture.home().join("sessions").join(session).join("events.jsonl");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    loop {
        let held = common::reads::absent_or_read(&log);
        let mut lines = held.lines();
        if said.iter().all(|wanted| lines.any(|line| line.contains(wanted))) {
            return true;
        }
        if std::time::Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

fn a_question_left_open_in_the_chat(tag: &str, provider: &FakeProvider, telegram: &FakeTelegram) -> (Fixture, Owned, String) {
    let fixture = a_write_that_must_be_asked(tag, telegram, provider);
    let daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "write the held file");
    telegram.wait_for_question(60).unwrap_or_else(|| {
        panic!("no question reached the chat, so nothing is measured.\n{}", log_for_a_message(&fixture))
    });
    let session = the_only_session(&fixture);
    (fixture, daemon, session)
}

fn ending_a_platform_session_withdraws_its_question_and_frees_its_conversation(road: &str) {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"held.txt\",\"content\":\"never asked for\"}"),
        Reply::text("The next message was answered."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let (fixture, _daemon, session) = a_question_left_open_in_the_chat(&format!("platform{road}asked"), &provider, &telegram);

    let ended = fixture.cli(&[road, &session]);
    assert!(ended.ok, "`resolute {road}` did not succeed: {}", ended.all());
    assert!(
        its_log_says(&fixture, &session, &["\"reason\":\"permission_withdrawn\"", "\"turn_in_progress\":false"], 20),
        "after `resolute {road}` the platform session's turn is still parked on its question: its log never says the question was withdrawn and the turn finished.\n{}",
        log_for_a_message(&fixture)
    );

    telegram.deliver(3, 12345, "are you still there?");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let answered = loop {
        let answered = telegram.sent().iter().any(|sent| sent["text"].as_str().is_some_and(|text| match road {
            "kill" => text.starts_with(&format!("Started a new conversation: session {session} has ended")) && text.ends_with("\n\nThe next message was answered."),
            _ => text == "The next message was answered.",
        }));
        if answered || std::time::Instant::now() > deadline {
            break answered;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    let _ = fixture.cli(&["daemon", "stop"]);
    assert!(answered, "after `resolute {road}` the conversation stayed held, so its next message was never answered: {:?}\n{}", telegram.sent(), log_for_a_message(&fixture));
    assert!(!fixture.project().join("held.txt").exists(), "the write the session asked about ran");
}

#[test]
fn gate_a_killed_platform_session_withdraws_its_question_and_frees_its_conversation() {
    ending_a_platform_session_withdraws_its_question_and_frees_its_conversation("kill");
}

#[test]
fn gate_an_ended_platform_session_withdraws_its_question_and_frees_its_conversation() {
    ending_a_platform_session_withdraws_its_question_and_frees_its_conversation("end");
}

#[test]
fn gate_a_daemon_stop_withdraws_a_platform_sessions_question() {
    let provider = FakeProvider::start(vec![Reply::tool("Write", "{\"path\":\"held.txt\",\"content\":\"never asked for\"}")]);
    let telegram = FakeTelegram::start(BOT);
    let (fixture, _daemon, session) = a_question_left_open_in_the_chat("platformstopasked", &provider, &telegram);

    let stopped = fixture.cli(&["daemon", "stop"]);
    assert!(stopped.ok, "the daemon did not stop: {}", stopped.all());
    assert!(
        its_log_says(&fixture, &session, &["\"reason\":\"permission_withdrawn\"", "\"to_state\":\"detached\""], 0),
        "the daemon stopped while the platform session's turn was still parked on its question: its log never says the question was withdrawn and the session detached.\n{}\n{}",
        common::reads::absent_or_read(&fixture.home().join("sessions").join(&session).join("events.jsonl")),
        log_for_a_message(&fixture)
    );
    assert!(!fixture.project().join("held.txt").exists(), "the write the session asked about ran");
}

#[test]
fn gate_a_childs_question_in_a_platform_session_waits_past_the_question_window() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Spawn", "{\"goal\":\"write the child notes\",\"wait\":true}"),
        Reply::tool("Write", "{\"path\":\"child-notes.txt\",\"content\":\"asked by the child\"}"),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = a_write_that_must_be_asked("platformchildwaits", &telegram, &provider);
    let held = std::fs::read_to_string(fixture.home().join("config.toml")).unwrap();
    fixture.write_config(&format!("{held}\n[[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n\n[limits]\nquestion_timeout_minutes = 1\n"));
    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "have a child write the notes");

    let every_log = || -> Vec<(String, String)> {
        common::reads::absent_or_list(&fixture.home().join("sessions"))
            .into_iter()
            .map(|entry| (entry.file_name().to_string_lossy().into_owned(), common::reads::absent_or_read(&entry.path().join("events.jsonl"))))
            .collect()
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let child = loop {
        let asking = every_log().into_iter().find(|(_, log)| log.contains("\"type\":\"perm_request\"") && log.contains("child-notes.txt"));
        if let Some((child, _)) = asking {
            break child;
        }
        assert!(std::time::Instant::now() < deadline, "the child never asked, so nothing is measured.\n{:?}\n{}", every_log(), log_for_a_message(&fixture));
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    let asked = std::time::Instant::now();
    while asked.elapsed() < std::time::Duration::from_secs(75) {
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    let log = every_log().into_iter().find(|(id, _)| *id == child).map(|(_, log)| log).unwrap_or_default();
    let _ = fixture.cli(&["daemon", "stop"]);
    for lapsed in ["permission_withdrawn", "permission_unanswered"] {
        assert!(!log.contains(lapsed), "a child's question was withdrawn by a window past the minute, though a child waits until answered:\n{log}");
    }
    let last_state = log.lines().filter_map(|line| line.split("\"to_state\":\"").nth(1)).filter_map(|rest| rest.split('"').next()).next_back();
    assert_eq!(last_state, Some("waiting_permission"), "the child is not still waiting on its question:\n{log}");
    assert!(!fixture.project().join("child-notes.txt").exists(), "the child's write ran though nobody answered");
}

#[test]
fn gate_the_next_run_of_an_ended_platform_session_is_asked_in_the_chat() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"held.txt\",\"content\":\"never asked for\"}"),
        Reply::tool("Write", "{\"path\":\"second.txt\",\"content\":\"asked again\"}"),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let (fixture, _daemon, session) = a_question_left_open_in_the_chat("platformendasksagain", &provider, &telegram);
    let ended = fixture.cli(&["end", &session]);
    assert!(ended.ok, "`resolute end` did not succeed: {}", ended.all());
    assert!(
        its_log_says(&fixture, &session, &["\"reason\":\"permission_withdrawn\"", "\"turn_in_progress\":false"], 20),
        "the ended platform session's turn is still parked on its question.\n{}",
        log_for_a_message(&fixture)
    );

    telegram.deliver(3, 12345, "write the second file");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let asked_again = loop {
        let asked = telegram.sent().into_iter().find(|sent| sent.get("reply_markup").is_some() && sent["text"].as_str().is_some_and(|text| text.contains("second.txt")));
        if asked.is_some() || std::time::Instant::now() > deadline {
            break asked;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    let _ = fixture.cli(&["daemon", "stop"]);
    assert!(
        asked_again.is_some(),
        "the next run in the chat after `resolute end` was refused before anyone was asked: {:?}\n{}",
        telegram.sent(),
        log_for_a_message(&fixture)
    );
    assert!(!fixture.project().join("second.txt").exists(), "the second write ran though nobody answered");
}

fn ask_the_daemon(fixture: &Fixture, message: Value) -> Value {
    use std::io::BufRead;
    let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    let mut lines = std::io::BufReader::new(&stream).lines();
    loop {
        let line = lines.next().expect("a reply").expect("a readable reply");
        let frame: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        if frame["type"] == "reply" || frame["type"] == "error" {
            return frame;
        }
    }
}

struct OpenOnTheDashboard {
    frames: Arc<Mutex<Vec<Value>>>,
    _stream: std::os::unix::net::UnixStream,
}

impl OpenOnTheDashboard {
    fn open(fixture: &Fixture, session: &str) -> OpenOnTheDashboard {
        use std::io::BufRead;
        let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
        (&stream).write_all(format!("{}\n", json!({"type": "session.attach", "session_id": session, "view": "events"})).as_bytes()).unwrap();
        let frames = Arc::new(Mutex::new(Vec::new()));
        let held = Arc::clone(&frames);
        let reading = stream.try_clone().unwrap();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(reading).lines() {
                let Ok(line) = line else { return };
                held.lock().unwrap().push(serde_json::from_str::<Value>(&line).unwrap_or(Value::Null));
            }
        });
        OpenOnTheDashboard { frames, _stream: stream }
    }

    fn send(&self, message: Value) {
        (&self._stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    }

    fn saw_a_message_containing(&self, said: &str) -> bool {
        self.frames.lock().unwrap().iter().any(|frame| {
            frame["type"] == "event"
                && frame["event"]["type"] == "user_msg"
                && frame["event"]["payload"]["content"].as_str().is_some_and(|content| content.contains(said))
        })
    }
}

fn session_ids(fixture: &Fixture) -> Vec<String> {
    common::reads::absent_or_list(&fixture.home().join("sessions"))
        .into_iter()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("s_"))
        .collect()
}

fn the_daemon_holds_it_waiting(fixture: &Fixture, session: &str, seconds: u64) -> Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    loop {
        let status = ask_the_daemon(fixture, json!({"type": "status", "session_id": session}));
        if status["type"] == "reply" && status["data"]["state"] == "waiting_user_input" {
            return status;
        }
        if std::time::Instant::now() >= deadline {
            return status;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

fn texts(sent: &[Value]) -> Vec<String> {
    sent.iter().map(|message| message["text"].as_str().unwrap_or_default().to_string()).collect()
}

#[test]
fn gate_a_chat_whose_session_is_open_on_the_dashboard_is_answered_in_that_session() {
    let provider = FakeProvider::start(vec![Reply::text("The porch light is on."), Reply::text("It has been on since dusk.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("chat-into-an-open-session");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    telegram.deliver(1, 12345, "is the porch light on?");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no first reply.\n{}", log_for_a_message(&fixture)));
    let first = session_ids(&fixture);
    assert_eq!(first.len(), 1, "the control failed: the first message did not open exactly one session: {first:?}");
    let bound = first[0].clone();

    let dashboard = OpenOnTheDashboard::open(&fixture, &bound);
    let status = the_daemon_holds_it_waiting(&fixture, &bound, 60);
    assert_eq!(status["data"]["state"], "waiting_user_input", "the control failed: opening the session on the dashboard did not leave it live in the daemon: {status}");

    telegram.deliver(2, 12345, "since when has it been on?");
    let sent = telegram.wait_for_replies(2, 90).unwrap_or_else(|| panic!("no second reply.\n{}", log_for_a_message(&fixture)));
    let said = texts(&sent);
    assert!(said[1].contains("It has been on since dusk."), "the answer given in the open session did not come back to the chat: {said:?}");
    assert!(!said[1].contains("Started a new conversation"), "the chat was told it started over: {said:?}");
    let after = session_ids(&fixture);
    assert_eq!(after, vec![bound.clone()], "a message for a conversation whose session is open on the dashboard opened another session.\n{}", log_for_a_message(&fixture));
    assert!(dashboard.saw_a_message_containing("since when has it been on?"), "the message did not go into the session the dashboard has open.\n{}", log_for_a_message(&fixture));
    let requests = provider.requests();
    assert_eq!(requests.len(), 2, "the model was not asked exactly twice");
    let second = serde_json::to_string(&requests[1]).unwrap();
    assert!(second.contains("is the porch light on?") && second.contains("The porch light is on."), "the second turn did not carry the conversation so far: {second}");
    let events = common::reads::must_read(&fixture.home().join("sessions").join(&bound).join("events.jsonl"));
    let taken = events.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()).find(|event| {
        event["type"] == "user_msg" && event["payload"]["content"].as_str().is_some_and(|content| content.contains("since when has it been on?"))
    }).unwrap_or_else(|| panic!("the chat message is not in the open session's log:\n{events}"));
    assert_eq!(taken["payload"]["from"], "elsewhere", "a chat message went into the open session with the operator's authority: {taken}");
}

#[test]
fn gate_a_chat_message_that_starts_with_a_slash_is_never_a_command_in_an_open_session() {
    let provider = FakeProvider::start(vec![Reply::text("The porch light is on."), Reply::text("That is not a command here.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("chat-slash-into-an-open-session");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    telegram.deliver(1, 12345, "is the porch light on?");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no first reply.\n{}", log_for_a_message(&fixture)));
    let bound = session_ids(&fixture)[0].clone();
    let _dashboard = OpenOnTheDashboard::open(&fixture, &bound);
    assert_eq!(the_daemon_holds_it_waiting(&fixture, &bound, 60)["data"]["state"], "waiting_user_input", "the control failed: the session is not live");

    telegram.deliver(2, 12345, "/rebel on");
    let sent = telegram.wait_for_replies(2, 90).unwrap_or_else(|| panic!("no second reply.\n{}", log_for_a_message(&fixture)));
    assert!(texts(&sent)[1].contains("That is not a command here."), "a slash message from the chat was not answered as a message: {:?}", texts(&sent));
    assert_eq!(provider.requests().len(), 2, "the slash message from the chat did not reach the model as a message");
    let events = common::reads::must_read(&fixture.home().join("sessions").join(&bound).join("events.jsonl"));
    let taken = events.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()).find(|event| {
        event["type"] == "user_msg" && event["payload"]["content"].as_str().is_some_and(|content| content.starts_with("/rebel on"))
    }).unwrap_or_else(|| panic!("the slash message is not a message in the open session's log:\n{events}"));
    assert_eq!(taken["payload"]["from"], "elsewhere", "{taken}");
    assert_eq!(session_ids(&fixture), vec![bound], "the slash message opened another session");
}

#[test]
fn gate_new_sent_in_the_chat_starts_a_new_session_for_that_conversation() {
    let provider = FakeProvider::start(vec![
        Reply::text("The porch light is on."),
        Reply::text("Nothing was said here before."),
        Reply::text("Asked over a group mention."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("chat-new");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    telegram.deliver(1, 12345, "is the porch light on?");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no first reply.\n{}", log_for_a_message(&fixture)));
    let first = session_ids(&fixture);
    assert_eq!(first.len(), 1);

    telegram.deliver(2, 12345, "/new");
    let sent = telegram.wait_for_replies(2, 60).unwrap_or_else(|| panic!("no answer to /new.\n{}", log_for_a_message(&fixture)));
    let said = texts(&sent);
    assert!(said[1].starts_with("Started a new conversation."), "the chat was not told /new started a new conversation: {said:?}");
    assert_eq!(provider.requests().len(), 1, "/new was passed to the model as a message");
    assert!(daemon_said(&fixture).contains(&format!("conversation 12345 asked for a new conversation with /new; it is no longer tied to session {}", first[0])), "the daemon log does not say /new ended the binding:\n{}", daemon_said(&fixture));

    telegram.deliver(3, 12345, "what did i ask before?");
    let sent = telegram.wait_for_replies(3, 60).unwrap_or_else(|| panic!("no answer after /new.\n{}", log_for_a_message(&fixture)));
    let said = texts(&sent);
    assert!(said[2].contains("Nothing was said here before."), "{said:?}");
    assert!(!said[2].contains("Started a new conversation:"), "a fresh session after /new was reported as a fallback: {said:?}");
    let after = session_ids(&fixture);
    assert_eq!(after.len(), 2, "the message after /new did not open a new session: {after:?}");
    let third = serde_json::to_string(&provider.requests()[1]).unwrap();
    assert!(!third.contains("is the porch light on?"), "the session after /new carried the old conversation: {third}");

    telegram.deliver(4, 12345, "  /new \n");
    let sent = telegram.wait_for_replies(4, 60).unwrap_or_else(|| panic!("no answer to /new with spaces around it.\n{}", log_for_a_message(&fixture)));
    assert!(texts(&sent)[3].starts_with("Started a new conversation."), "/new with spaces around it was not taken as /new: {:?}", texts(&sent));
    telegram.deliver(5, 12345, &format!("/new@{BOT}"));
    let sent = telegram.wait_for_replies(5, 60).unwrap_or_else(|| panic!("no answer to /new@bot.\n{}", log_for_a_message(&fixture)));
    assert!(texts(&sent)[4].starts_with("Started a new conversation."), "/new addressed to this install's own bot was not taken as /new: {:?}", texts(&sent));
    assert_eq!(provider.requests().len(), 2, "a /new form was passed to the model as a message");
}

#[test]
fn gate_new_addressed_to_the_agents_own_bot_starts_a_new_session() {
    let provider = FakeProvider::start(vec![Reply::text("Seat-based, usage-based, and a hybrid tier."), Reply::text("Nothing was said here before.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("chat-new-addressed");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "what pricing models did you find?");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no first reply.\n{}", log_for_a_message(&fixture)));
    let first = answered_sessions(&fixture);
    assert_eq!(first.len(), 1, "the control failed: {}", log_for_a_message(&fixture));
    telegram.deliver(2, 12345, &format!("/new@{BOT}"));
    let sent = telegram.wait_for_replies(2, 60).unwrap_or_else(|| panic!("no answer to /new@bot.\n{}", log_for_a_message(&fixture)));
    assert!(texts(&sent)[1].starts_with("Started a new conversation."), "the addressed form /new@bot was not taken as /new: {:?}", texts(&sent));
    assert_eq!(provider.requests().len(), 1, "/new@bot was passed to the model as a message");
    assert_eq!(bindings(&fixture), json!([]), "/new@bot left the conversation bound");
    telegram.deliver(3, 12345, "what did i ask before?");
    telegram.wait_for_replies(3, 60).unwrap_or_else(|| panic!("no answer after /new@bot.\n{}", log_for_a_message(&fixture)));
    let sessions = answered_sessions(&fixture);
    assert_eq!(sessions.len(), 2, "{}", log_for_a_message(&fixture));
    assert_ne!(sessions[0], sessions[1], "the message after /new@bot resumed the old session");
}

#[test]
fn control_a_message_that_only_mentions_new_is_passed_to_the_model() {
    let provider = FakeProvider::start(vec![Reply::text("Answered as a message."), Reply::text("Answered as a message too.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("chat-not-new");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    telegram.deliver(1, 12345, "/newer things");
    telegram.deliver(2, 12345, "/new@another_bot");
    let sent = telegram.wait_for_replies(2, 60).unwrap_or_else(|| panic!("no replies.\n{}", log_for_a_message(&fixture)));
    assert!(texts(&sent).iter().all(|said| said.contains("Answered as a message")), "{:?}", texts(&sent));
    assert_eq!(provider.requests().len(), 2, "a message that is not /new for this bot was taken as /new");
}

#[test]
fn control_new_forwarded_from_someone_else_is_passed_to_the_model_and_keeps_the_conversation() {
    let provider = FakeProvider::start(vec![Reply::text("The porch light is on."), Reply::text("Answered as a forwarded message.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("chat-forwarded-new");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    telegram.deliver(1, 12345, "is the porch light on?");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no first reply.\n{}", log_for_a_message(&fixture)));
    let bound = session_ids(&fixture);
    assert_eq!(bound.len(), 1, "the control failed: the first message did not open exactly one session: {bound:?}");
    telegram.deliver_forwarded(2, 12345, "/new");
    let sent = telegram.wait_for_replies(2, 60).unwrap_or_else(|| panic!("no answer to a forwarded /new.\n{}", log_for_a_message(&fixture)));
    let said = texts(&sent);
    assert!(said[1].contains("Answered as a forwarded message."), "/new that someone else wrote, forwarded into the chat, was taken as /new: {said:?}");
    assert_eq!(provider.requests().len(), 2, "/new that someone else wrote was not passed to the model as a message");
    assert!(!daemon_said(&fixture).contains("asked for a new conversation with /new"), "/new that someone else wrote ended the conversation's binding:\n{}", daemon_said(&fixture));
    assert_eq!(session_ids(&fixture), bound, "/new that someone else wrote moved the conversation to another session");
}

#[test]
fn gate_a_fallback_to_a_new_session_says_why_in_the_log_and_in_the_chat() {
    let provider = FakeProvider::start(vec![
        Reply::text("The porch light is on."),
        Reply::text("A new session answers."),
        Reply::text("Another new session answers."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("chat-fallback-says-why");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    telegram.deliver(1, 12345, "is the porch light on?");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no first reply.\n{}", log_for_a_message(&fixture)));
    let first = session_ids(&fixture)[0].clone();

    let killed = ask_the_daemon(&fixture, json!({"type": "kill", "session_id": first, "force": true}));
    let ended = |fixture: &Fixture| resolute::session::Meta::read(&resolute::storage::Layout::at(fixture.home()), &first).map(|meta| meta.state.is_terminal());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while ended(&fixture) != Some(true) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    assert_eq!(ended(&fixture), Some(true), "the control failed: the bound session did not end: {killed}");

    telegram.deliver(2, 12345, "and now?");
    let sent = telegram.wait_for_replies(2, 60).unwrap_or_else(|| panic!("no second reply.\n{}", log_for_a_message(&fixture)));
    let said = texts(&sent);
    let second = session_ids(&fixture).into_iter().find(|id| *id != first).unwrap_or_else(|| panic!("no new session was opened: {said:?}"));
    assert!(said[1].starts_with(&format!("Started a new conversation: session {first} has ended")), "the chat was not told why a new session was started: {said:?}");
    assert!(said[1].contains("A new session answers."), "{said:?}");
    assert!(daemon_said(&fixture).contains(&format!("conversation 12345 started a new session {second}: session {first} has ended")), "the daemon log does not say why a new session was started:\n{}", daemon_said(&fixture));

    let index = fixture.home().join("agents").join("index.jsonl");
    let marked = std::fs::read_to_string(&index).unwrap().lines().map(|line| {
        let mut record: Value = serde_json::from_str(line).unwrap();
        if let Some(all) = record.get_mut("bindings").and_then(Value::as_array_mut) {
            for entry in all {
                entry["session_ended"] = Value::Bool(true);
            }
        }
        record.to_string()
    }).collect::<Vec<_>>().join("\n");
    std::fs::write(&index, format!("{marked}\n")).unwrap();
    telegram.deliver(3, 12345, "and after that?");
    let sent = telegram.wait_for_replies(3, 60).unwrap_or_else(|| panic!("no third reply.\n{}", log_for_a_message(&fixture)));
    assert!(texts(&sent)[2].starts_with(&format!("Started a new conversation: session {second} has ended")), "a binding recorded as ended started over without saying so: {:?}", texts(&sent));
}

fn ask_question_open(frames: &[Value]) -> bool {
    frames.iter().any(|frame| frame["type"] == "event" && frame["event"]["type"] == "tool_call" && frame["event"]["payload"]["tool"] == "AskUser")
}

fn a_live_operator_session(fixture: &Fixture) -> String {
    let started = ask_the_daemon(fixture, json!({"type": "session.start", "project_path": fixture.project().display().to_string(), "model": "", "detach": true}));
    started["data"]["session_id"].as_str().unwrap_or_else(|| panic!("the control failed: no operator session started: {started}")).to_string()
}

fn bind_the_chat_to(fixture: &Fixture, chat: &str, session: &str) {
    resolute::agents::index::bind_conversation(
        &resolute::storage::Layout::at(fixture.home()),
        resolute::agents::connector::Binding {
            conversation: resolute::agents::platform::Conversation::new("telegram", chat),
            agent: resolute::daemon::platforms::THE_OWN_AGENT.to_string(),
            session: session.to_string(),
            last_active_ts: resolute::agents::wake::epoch_now(),
            session_ended: false,
        },
        resolute::storage::perms::Policy::default(),
    )
    .expect("the conversation could not be bound for the fixture");
}

fn the_platform_markers_on(fixture: &Fixture, session: &str) -> Vec<String> {
    ["platform_origin", "own_agent_chat", "no_shared_shelf"].into_iter().filter(|marker| fixture.home().join("sessions").join(session).join(marker).exists()).map(str::to_string).collect()
}

fn a_deployed_operator_session_open_on_the_dashboard_keeps_its_rights(tag: &str, deliver: impl Fn(&FakeTelegram, i64, &str), chat: &str) {
    let provider = FakeProvider::start(vec![Reply::text("The porch light is on."), Reply::text("The operator's own turn ran.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new(tag);
    fixture.write_config(&the_own_agents_config(&provider, &telegram, &format!("allowed_chat_ids = [\"{chat}\"]")));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    deliver(&telegram, 1, "is the porch light on?");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no first reply.\n{}", log_for_a_message(&fixture)));
    let operators = a_live_operator_session(&fixture);
    let dashboard = OpenOnTheDashboard::open(&fixture, &operators);
    assert_eq!(the_daemon_holds_it_waiting(&fixture, &operators, 60)["data"]["state"], "waiting_user_input", "the control failed: the operator's session is not live");
    bind_the_chat_to(&fixture, chat, &operators);
    let sessions_before = session_ids(&fixture).len();

    deliver(&telegram, 2, "write a file into the operator's project");
    let sent = telegram.wait_for_replies(2, 60).unwrap_or_else(|| panic!("no answer to the second message.\n{}", log_for_a_message(&fixture)));
    let said = texts(&sent);
    assert!(said[1].contains(&format!("Session {operators} is open on the dashboard")) && said[1].contains("the operator's own session"), "the chat was not told why its message did not run in the operator's session: {said:?}");
    assert_eq!(provider.requests().len(), 1, "a chat message ran a model turn in the operator's own session");
    assert_eq!(session_ids(&fixture).len(), sessions_before, "a new session was opened in place of the bound one");
    assert!(the_platform_markers_on(&fixture, &operators).is_empty(), "the operator's session was marked as a chat session: {:?}", the_platform_markers_on(&fixture, &operators));

    dashboard.send(json!({"type": "input", "session_id": operators, "text": "carry on with the operator work"}));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while provider.requests().len() < 2 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(provider.requests().len(), 2, "the control failed: the operator's own typed turn did not run.\n{}", log_for_a_message(&fixture));
    let events = common::reads::must_read(&fixture.home().join("sessions").join(&operators).join("events.jsonl"));
    let typed = events.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()).find(|event| event["type"] == "user_msg" && event["payload"]["content"].as_str().is_some_and(|content| content.contains("carry on with the operator work"))).unwrap_or_else(|| panic!("the operator's typed line is not in the log:\n{events}"));
    assert!(typed["payload"].get("from").is_none(), "the operator's own typed turn lost the operator's authority: {typed}");
    assert!(the_platform_markers_on(&fixture, &operators).is_empty(), "the operator's session is restricted after the chat message: {:?}", the_platform_markers_on(&fixture, &operators));
}

#[test]
fn gate_a_private_chat_bound_to_the_operators_open_session_is_not_run_with_the_operators_rights() {
    a_deployed_operator_session_open_on_the_dashboard_keeps_its_rights("chat-operator-session-private", |telegram, id, text| telegram.deliver(id, 12345, text), "12345");
}

#[test]
fn gate_a_group_chat_bound_to_the_operators_open_session_is_not_run_with_the_operators_rights() {
    a_deployed_operator_session_open_on_the_dashboard_keeps_its_rights("chat-operator-session-group", |telegram, id, text| telegram.deliver_in_a_group(id, -100777, text), "-100777");
}

#[test]
fn gate_a_chat_session_with_rebel_on_on_the_dashboard_does_not_run_the_chats_message() {
    let provider = FakeProvider::start(vec![Reply::text("The porch light is on."), Reply::text("This must not be asked.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("chat-rebel-on");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    telegram.deliver(1, 12345, "is the porch light on?");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no first reply.\n{}", log_for_a_message(&fixture)));
    let bound = session_ids(&fixture)[0].clone();
    let _dashboard = OpenOnTheDashboard::open(&fixture, &bound);
    assert_eq!(the_daemon_holds_it_waiting(&fixture, &bound, 60)["data"]["state"], "waiting_user_input", "the control failed: the session is not live");
    let rebel = ask_the_daemon(&fixture, json!({"type": "rebel.on", "session_id": bound, "typed": resolute::sandbox::rebel::TYPE_BACK}));
    assert_eq!(rebel["type"], "reply", "the control failed: Rebel Mode did not turn on: {rebel}");

    telegram.deliver(2, 12345, "now do something with that");
    let sent = telegram.wait_for_replies(2, 60).unwrap_or_else(|| panic!("no answer to the second message.\n{}", log_for_a_message(&fixture)));
    let said = texts(&sent);
    assert!(said[1].contains(&format!("Session {bound} is open on the dashboard with the operator's rights")) && said[1].contains("Rebel Mode is on"), "the chat was not told why its message did not run: {said:?}");
    assert_eq!(provider.requests().len(), 1, "a chat message ran a model turn with Rebel Mode on");
    assert_eq!(session_ids(&fixture), vec![bound], "a new session was opened in place of the bound one");
}

#[test]
fn gate_a_chat_message_holding_a_secret_is_answered_in_the_open_session() {
    let provider = FakeProvider::start(vec![Reply::text("The porch light is on."), Reply::text("That token is now in the log only as redacted.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("chat-secret-into-an-open-session");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    telegram.deliver(1, 12345, "is the porch light on?");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no first reply.\n{}", log_for_a_message(&fixture)));
    let bound = session_ids(&fixture)[0].clone();
    let _dashboard = OpenOnTheDashboard::open(&fixture, &bound);
    assert_eq!(the_daemon_holds_it_waiting(&fixture, &bound, 60)["data"]["state"], "waiting_user_input", "the control failed: the session is not live");

    let token = format!("ghp_{}", "a1B2".repeat(8));
    telegram.deliver(2, 12345, &format!("keep this token safe: {token}"));
    let sent = telegram.wait_for_replies(2, 90).unwrap_or_else(|| panic!("no second reply.\n{}", log_for_a_message(&fixture)));
    let said = texts(&sent);
    let events = common::reads::must_read(&fixture.home().join("sessions").join(&bound).join("events.jsonl"));
    assert!(events.contains("keep this token safe") && !events.contains(&token), "the control failed: the token was not redacted in the session's log, so this gate measures nothing:\n{events}");
    assert!(said[1].contains("That token is now in the log only as redacted."), "a chat message holding a secret was not answered from the open session: {said:?}");
    assert!(!said[1].contains("ran no turn"), "the chat was told no turn ran for a message that was answered: {said:?}");
    assert_eq!(provider.requests().len(), 2, "the control failed: the second message did not run one model turn");
    assert_eq!(session_ids(&fixture), vec![bound], "a new session was opened in place of the bound one");
}

#[test]
fn gate_rebel_mode_waits_while_a_chat_messages_turn_runs() {
    let provider = FakeProvider::start_holding(vec![Reply::text("The porch light is on."), Reply::tool("Read", &json!({"path": "porch.txt"}).to_string()), Reply::text("Checking the porch now.")], 1, std::time::Duration::from_secs(8));
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("chat-rebel-during-the-turn");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    telegram.deliver(1, 12345, "is the porch light on?");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no first reply.\n{}", log_for_a_message(&fixture)));
    let bound = session_ids(&fixture)[0].clone();
    let _dashboard = OpenOnTheDashboard::open(&fixture, &bound);
    assert_eq!(the_daemon_holds_it_waiting(&fixture, &bound, 60)["data"]["state"], "waiting_user_input", "the control failed: the session is not live");

    telegram.deliver(2, 12345, "go and check the porch");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while provider.requests().len() < 2 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(provider.requests().len(), 2, "the control failed: the chat message's turn never reached the model.\n{}", log_for_a_message(&fixture));
    let rebel = ask_the_daemon(&fixture, json!({"type": "rebel.on", "session_id": bound, "typed": resolute::sandbox::rebel::TYPE_BACK}));
    assert_ne!(rebel["type"], "reply", "the control failed: the daemon answered the Rebel request before the chat's turn reached its tool call: {rebel}");
    let sent = telegram.wait_for_replies(2, 60).unwrap_or_else(|| panic!("no second reply.\n{}", log_for_a_message(&fixture)));
    assert!(texts(&sent)[1].contains("Checking the porch now."), "the chat's turn did not finish: {:?}", texts(&sent));
    let log = fixture.home().join("sessions").join(&bound).join("events.jsonl");
    let events = |text: &str| text.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()).collect::<Vec<Value>>();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let read = loop {
        let read = events(&common::reads::must_read(&log));
        if read.iter().any(|event| event["type"] == "model_turn" && event.to_string().contains("Checking the porch now.")) || std::time::Instant::now() >= deadline {
            break read;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    let answered = read.iter().position(|event| event["type"] == "model_turn" && event.to_string().contains("Checking the porch now."));
    let rebel_on = read.iter().position(|event| event["type"] == "mode_change" && event["payload"]["mode"] == "rebel");
    let called = read.iter().position(|event| event["type"] == "tool_call");
    let (Some(answered), Some(called)) = (answered, called) else {
        panic!("the control failed: the chat's turn did not call a tool and then answer ({called:?}, {answered:?}):\n{}", common::reads::must_read(&log));
    };
    assert!(called < answered, "the control failed: the tool call is not inside the chat's turn");
    assert!(rebel_on.is_none_or(|rebel_on| rebel_on > answered), "Rebel Mode took effect inside the chat message's turn (event {rebel_on:?}, the answer at {answered})");
}

#[test]
fn gate_new_sent_while_chat_is_paused_is_answered_as_paused_and_keeps_the_conversation() {
    let provider = FakeProvider::start(vec![Reply::text("The porch light is on."), Reply::text("It has been on since dusk.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("chat-new-while-paused");
    fixture.write_config(&format!("[operator]\nagent_name = \"Spark\"\n\n{}", the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]")));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    telegram.deliver(1, 12345, "is the porch light on?");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no first reply.\n{}", log_for_a_message(&fixture)));
    let bound = session_ids(&fixture);
    assert_eq!(bound.len(), 1, "the control failed: the first message did not open exactly one session: {bound:?}");

    let paused = fixture.cli(&["agent", "pause", "Spark"]);
    assert!(paused.ok, "the control failed: the own agent could not be paused: {}", paused.all());
    telegram.deliver(2, 12345, "/new");
    let sent = telegram.wait_for_replies(2, 60).unwrap_or_else(|| panic!("no answer to /new while paused.\n{}", log_for_a_message(&fixture)));
    let said = texts(&sent);
    assert!(said[1].contains("paused") && !said[1].starts_with("Started a new conversation"), "/new while chat is paused was taken instead of answered as paused: {said:?}");
    assert!(!daemon_said(&fixture).contains("asked for a new conversation with /new"), "/new while chat is paused ended the conversation's binding:\n{}", daemon_said(&fixture));

    let resumed = fixture.cli(&["agent", "resume", "Spark"]);
    assert!(resumed.ok, "the control failed: the own agent could not be resumed: {}", resumed.all());
    telegram.deliver(3, 12345, "since when has it been on?");
    let sent = telegram.wait_for_replies(3, 60).unwrap_or_else(|| panic!("no answer after chat came back on.\n{}", log_for_a_message(&fixture)));
    assert!(texts(&sent)[2].contains("It has been on since dusk."), "{:?}", texts(&sent));
    assert_eq!(session_ids(&fixture), bound, "the conversation lost its session to a /new sent while chat was paused");
    let second = serde_json::to_string(&provider.requests()[1]).unwrap();
    assert!(second.contains("is the porch light on?"), "the turn after chat came back on did not carry the conversation: {second}");
}

#[test]
fn a_group_chat_question_can_only_be_answered_by_its_asker() {
    let provider = FakeProvider::start(vec![Reply::tool("AskUser", "{\"question\":\"Which region?\"}"), Reply::text("North selected.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("group-question-asker");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"-100777\"]").replace("allowed_user_ids = [\"42\"]", "allowed_user_ids = [\"42\", \"77\"]"));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    telegram.deliver_in_a_group_as(1, -100777, 42, "choose the region");
    let first = telegram.wait_for_reply(60).unwrap_or_else(|| panic!("the question never reached the group.\n{}", log_for_a_message(&fixture)));
    assert!(first["text"].as_str().is_some_and(|text| text.contains("Which region?") && text.contains("Reply in this chat")));
    let original = session_ids(&fixture);
    telegram.deliver_in_a_group_as(2, -100777, 77, "South");
    let sent = telegram.wait_for_replies(2, 60).unwrap_or_else(|| panic!("the other sender was not told who can answer.\n{}", log_for_a_message(&fixture)));
    assert!(texts(&sent)[1].contains("person who asked"), "another member's answer was accepted: {:?}", texts(&sent));
    assert_eq!(provider.requests().len(), 1, "the other sender's answer reached the model");
    telegram.deliver_in_a_group_as(3, -100777, 42, "North");
    let sent = telegram.wait_for_replies(3, 60).unwrap_or_else(|| panic!("the actual asker could not continue.\n{}", log_for_a_message(&fixture)));
    assert!(texts(&sent)[2].contains("North selected."), "{:?}", texts(&sent));
    assert_eq!(session_ids(&fixture), original);
    let request = provider.requests()[1].clone();
    let users: Vec<_> = request["messages"].as_array().unwrap().iter().filter(|message| message["role"] == "user").collect();
    let continued = serde_json::to_string(&users).unwrap();
    assert!(continued.contains("North") && !continued.contains("South"), "the unaccepted answer contaminated the conversation: {continued}");
}

#[test]
fn a_new_chat_conversation_closes_the_old_question_and_starts_fresh() {
    let provider = FakeProvider::start(vec![Reply::tool("AskUser", "{\"question\":\"Which region?\"}"), Reply::text("Fresh work answered.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("new-closes-chat-question");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    telegram.deliver(1, 12345, "choose the region");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("the question never reached chat.\n{}", log_for_a_message(&fixture)));
    let old = session_ids(&fixture)[0].clone();
    telegram.deliver(2, 12345, "/new");
    let sent = telegram.wait_for_replies(2, 60).unwrap_or_else(|| panic!("/new was not answered.\n{}", log_for_a_message(&fixture)));
    assert!(texts(&sent)[1].contains("Started a new conversation"), "{:?}", texts(&sent));
    let layout = resolute::storage::Layout::at(fixture.home());
    for _ in 0..2000 {
        if resolute::session::Meta::read(&layout, &old).is_some_and(|meta| meta.state.is_terminal()) { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(resolute::session::Meta::read(&layout, &old).unwrap().state.is_terminal(), "the old session stayed parked on an unanswered question");
    assert!(std::fs::read_to_string(layout.session_events(&old)).unwrap().contains("Which region?"));
    telegram.deliver(3, 12345, "start the fresh work");
    let sent = telegram.wait_for_replies(3, 60).unwrap_or_else(|| panic!("the fresh conversation did not work.\n{}", log_for_a_message(&fixture)));
    assert!(texts(&sent)[2].contains("Fresh work answered."));
    assert_eq!(session_ids(&fixture).len(), 2);
}

#[test]
fn a_question_in_a_dashboard_attached_chat_is_visible_and_answerable_in_chat() {
    let provider = FakeProvider::start(vec![
        Reply::text("The porch light is on."),
        Reply::tool("AskUser", "{\"question\":\"Which porch?\"}"),
        Reply::text("The front porch light has been on since dusk."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("chat-question-mid-turn");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    telegram.deliver(1, 12345, "is the porch light on?");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no first reply.\n{}", log_for_a_message(&fixture)));
    let bound = session_ids(&fixture)[0].clone();
    let dashboard = OpenOnTheDashboard::open(&fixture, &bound);
    assert_eq!(the_daemon_holds_it_waiting(&fixture, &bound, 60)["data"]["state"], "waiting_user_input", "the control failed: the session is not live");

    telegram.deliver(2, 12345, "since when?");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !ask_question_open(&dashboard.frames.lock().unwrap()) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(ask_question_open(&dashboard.frames.lock().unwrap()), "the control failed: the turn never asked its question.\n{}", log_for_a_message(&fixture));
    let sent = telegram.wait_for_replies(2, 60).unwrap_or_else(|| panic!("the question was not sent to chat.\n{}", log_for_a_message(&fixture)));
    assert!(texts(&sent)[1].contains("Which porch?") && texts(&sent)[1].contains("Reply in this chat"), "the question was not actionable in chat: {:?}", texts(&sent));
    assert_eq!(provider.requests().len(), 2, "the model continued before the chat answered its question");
    telegram.deliver(3, 12345, "the front one");
    let sent = telegram.wait_for_replies(3, 60).unwrap_or_else(|| panic!("no answer after the chat answered the question.\n{}", log_for_a_message(&fixture)));
    assert!(texts(&sent)[2].contains("The front porch light has been on since dusk."), "the chat did not get the answer after its reply: {:?}", texts(&sent));
    assert_eq!(session_ids(&fixture), vec![bound], "answering the question lost the conversation");
    assert!(serde_json::to_string(&provider.requests()[2]).unwrap().contains("the front one"), "the model did not receive the chat's answer");
}

#[test]
fn gate_a_named_agents_chat_session_open_on_the_dashboard_answers_the_chat() {
    let provider = FakeProvider::start(vec![Reply::text("Seat-based, usage-based, and a hybrid tier."), Reply::text("The hybrid tier was the one you asked about.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("named-chat-into-an-open-session");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "what pricing models did you find?");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no first reply.\n{}", log_for_a_message(&fixture)));
    let bound = answered_sessions(&fixture)[0].clone();
    let dashboard = OpenOnTheDashboard::open(&fixture, &bound);
    assert_eq!(the_daemon_holds_it_waiting(&fixture, &bound, 60)["data"]["state"], "waiting_user_input", "the control failed: the session is not live");
    telegram.deliver(2, 12345, "which one did i ask about?");
    let sent = telegram.wait_for_replies(2, 90).unwrap_or_else(|| panic!("no second reply.\n{}", log_for_a_message(&fixture)));
    assert!(texts(&sent)[1].contains("The hybrid tier was the one you asked about."), "{:?}", texts(&sent));
    assert_eq!(session_ids(&fixture), vec![bound.clone()], "a message for a named agent's open session opened another session.\n{}", log_for_a_message(&fixture));
    assert!(dashboard.saw_a_message_containing("which one did i ask about?"), "the message did not go into the open session");
}

#[test]
fn gate_a_bound_session_whose_resume_is_refused_starts_anew_and_says_the_refusal() {
    let provider = FakeProvider::start(vec![Reply::text("The porch light is on."), Reply::text("A new session answers.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("chat-resume-refused");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    telegram.deliver(1, 12345, "is the porch light on?");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no first reply.\n{}", log_for_a_message(&fixture)));
    let first = session_ids(&fixture)[0].clone();
    let events = fixture.home().join("sessions").join(&first).join("events.jsonl");
    std::fs::remove_file(&events).unwrap();
    std::fs::create_dir(&events).unwrap();
    assert!(resolute::session::Meta::read(&resolute::storage::Layout::at(fixture.home()), &first).is_some_and(|meta| !meta.state.is_terminal()), "the control failed: the bound session's record no longer reads as resumable, so the resume is not what refuses");

    telegram.deliver(2, 12345, "and now?");
    let sent = telegram.wait_for_replies(2, 60).unwrap_or_else(|| panic!("no second reply.\n{}", log_for_a_message(&fixture)));
    let said = texts(&sent);
    let second = session_ids(&fixture).into_iter().find(|id| *id != first).unwrap_or_else(|| panic!("no new session was opened: {said:?}"));
    assert!(said[1].starts_with("Started a new conversation because the earlier one could not be continued.") && said[1].contains("operator") && said[1].contains("daemon log") && resolute::agents::chat_words::a_terminal_step_in(&said[1]).is_none() && !said[1].contains("events.jsonl") && !said[1].contains(&fixture.home().display().to_string()), "the chat did not get a plain repair answer: {said:?}");
    assert!(said[1].ends_with("A new session answers."), "{said:?}");
    assert!(daemon_said(&fixture).contains(&format!("conversation 12345 started a new session {second}: session {first} could not be resumed (")), "the daemon log does not say the resume was refused and why:\n{}", daemon_said(&fixture));
}

#[test]
fn gate_a_chat_message_holding_a_secret_is_answered_when_the_sessions_text_policy_cannot_be_read() {
    let provider = FakeProvider::start(vec![Reply::text("The porch light is on."), Reply::text("That token is kept out of the log.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("chat-secret-policy-unreadable");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    telegram.deliver(1, 12345, "is the porch light on?");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no first reply.\n{}", log_for_a_message(&fixture)));
    let bound = session_ids(&fixture)[0].clone();
    let _dashboard = OpenOnTheDashboard::open(&fixture, &bound);
    assert_eq!(the_daemon_holds_it_waiting(&fixture, &bound, 60)["data"]["state"], "waiting_user_input", "the control failed: the session is not live");
    let layout = resolute::storage::Layout::at(fixture.home());
    let project = std::path::PathBuf::from(resolute::session::Meta::read(&layout, &bound).expect("the session's record").project_path);
    std::fs::rename(&project, project.with_extension("moved")).unwrap();
    assert!(resolute::session::copies::session_text_policy(&layout, &bound).is_err(), "the control failed: the session's text policy can still be read, so this gate measures nothing");

    let token = format!("ghp_{}", "a1B2".repeat(8));
    telegram.deliver(2, 12345, &format!("keep this token safe: {token}"));
    let sent = telegram.wait_for_replies(2, 90).unwrap_or_else(|| panic!("no second reply.\n{}", log_for_a_message(&fixture)));
    let said = texts(&sent);
    let events = common::reads::must_read(&fixture.home().join("sessions").join(&bound).join("events.jsonl"));
    assert!(events.contains("keep this token safe") && !events.contains(&token), "the control failed: the token was not redacted in the session's log:\n{events}");
    assert!(said[1].contains("That token is kept out of the log."), "a chat message holding a secret was not answered from the open session: {said:?}");
    assert!(!said[1].contains("ran no turn"), "the chat was told no turn ran for a message that was answered: {said:?}");
    let taken = events.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()).find(|event| event["type"] == "user_msg" && event["payload"]["content"].as_str().is_some_and(|content| content.contains("keep this token safe"))).unwrap_or_else(|| panic!("the chat message is not in the log:\n{events}"));
    assert!(taken["payload"]["chat_ticket"].as_u64().is_some(), "the chat's turn does not carry its ticket: {taken}");
    assert_eq!(session_ids(&fixture), vec![bound], "a new session was opened in place of the bound one");
}

#[test]
fn a_corrupt_agent_index_answers_each_message_and_recovers_without_restart() {
    let provider = FakeProvider::start(vec![Reply::text("healthy control"), Reply::text("repaired control")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("corrupt-agent-index");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "healthy control");
    telegram.wait_for_replies(1, 60).expect("the healthy connector did not answer");
    let index = fixture.home().join("agents/index.jsonl");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let whole = loop {
        let whole = std::fs::read_to_string(&index).unwrap();
        if !whole.contains("\"state\":\"running\"") { break whole; }
        assert!(std::time::Instant::now() < deadline, "the control wake never finished");
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    std::fs::write(&index, "not an agent row\n").unwrap();
    telegram.deliver(2, 12345, "first damaged message");
    let first = telegram.wait_for_replies(2, 15);
    telegram.deliver(3, 12345, "second damaged message");
    let second = telegram.wait_for_replies(3, 15);
    let log = daemon_said(&fixture);
    std::fs::write(&index, &whole).unwrap();
    assert!(first.is_some() && second.is_some(), "the damaged index silently stalled messages: {log}");
    for reply in second.unwrap().iter().skip(1) {
        let text = reply["text"].as_str().unwrap();
        assert!(text.contains("operator") && text.contains("daemon log") && resolute::agents::chat_words::a_terminal_step_in(text).is_none() && !text.contains("index.jsonl") && !text.contains("line ") && !text.contains(&index.to_string_lossy().to_string()), "the refusal gives no plain operator repair: {text}");
    }
    assert_eq!(log.lines().filter(|line| line.contains("index.jsonl") && line.contains("line 1")).count(), 2, "each refused message needs one diagnostic: {log}");
    telegram.deliver(4, 12345, "repaired control");
    let replies = telegram.wait_for_replies(4, 60).expect("the connector did not recover after repair");
    assert!(replies[3]["text"].as_str().unwrap().contains("repaired control"));
    eprintln!("measured healthy ingress, two corrupt-index refusals with two diagnostics, and recovery in the same daemon");
}

#[test]
fn a_webhook_answers_each_damaged_index_delivery_and_recovers_without_restart() {
    let provider = FakeProvider::start(vec![Reply::text("healthy control"), Reply::text("repaired control")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("webhook-corrupt-agent-index");
    let mut reserved = common::ports::Held::take(1);
    let port = reserved.port();
    fixture.write_config(&webhook_config(&provider, &telegram, port, ""));
    install_agent(&fixture);
    reserved.release();
    let _daemon = start_daemon(&fixture);
    let (url, secret) = telegram.wait_for_registration(60).expect("the webhook was not registered");
    let path = url.trim_start_matches(PUBLIC_BASE).to_string();
    webhook_listening(&fixture, port, 60);
    assert_eq!(deliver_to_webhook(port, &path, Some(&secret), &delivery(1, 12345, "healthy control")), 200);
    telegram.wait_for_replies(1, 60).expect("the healthy connector did not answer");
    let index = fixture.home().join("agents/index.jsonl");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let whole = loop {
        let whole = std::fs::read_to_string(&index).unwrap();
        if !whole.contains("\"state\":\"running\"") { break whole; }
        assert!(std::time::Instant::now() < deadline, "the control wake never finished");
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    std::fs::write(&index, "not an agent row\n").unwrap();
    let first_status = deliver_to_webhook(port, &path, Some(&secret), &delivery(2, 12345, "first damaged message"));
    let first = telegram.wait_for_replies(2, 15);
    let second_status = deliver_to_webhook(port, &path, Some(&secret), &delivery(3, 12345, "second damaged message"));
    let second = telegram.wait_for_replies(3, 15);
    let log = daemon_said(&fixture);
    std::fs::write(&index, &whole).unwrap();
    assert_eq!((first_status, second_status), (200, 200), "damaged deliveries were refused before the repair answer: {log}");
    assert!(first.is_some() && second.is_some(), "the damaged index silently stalled messages: {log}");
    for reply in second.unwrap().iter().skip(1) {
        let text = reply["text"].as_str().unwrap();
        assert!(text.contains("operator") && text.contains("daemon log") && resolute::agents::chat_words::a_terminal_step_in(text).is_none() && !text.contains("index.jsonl") && !text.contains("line ") && !text.contains(&index.to_string_lossy().to_string()), "the refusal gives no plain operator repair: {text}");
    }
    assert_eq!(log.lines().filter(|line| line.contains("index.jsonl") && line.contains("line 1")).count(), 2, "each refused message needs one diagnostic: {log}");
    assert_eq!(deliver_to_webhook(port, &path, Some(&secret), &delivery(4, 12345, "repaired control")), 200);
    let replies = telegram.wait_for_replies(4, 60).expect("the connector did not recover after repair");
    assert!(replies[3]["text"].as_str().unwrap().contains("repaired control"));
    eprintln!("measured webhook 200 deliveries, two plain repair answers with two private diagnostics, and recovery in the same daemon");
}


#[test]
fn chat_fault_answers_keep_diagnostics_in_the_daemon_log() {
    #[derive(Clone, Copy, Debug)]
    enum Fault { DiscordManifest, SlackManifest, DiscordDirectory, SlackDirectory, ResumeLog, MissingFolder, LiveLogBefore, LiveLogInvalid, LiveLogAfter, PartialReply }
    let mut failures = Vec::new();
    for fault in [Fault::DiscordManifest, Fault::SlackManifest, Fault::DiscordDirectory, Fault::SlackDirectory, Fault::ResumeLog, Fault::MissingFolder, Fault::LiveLogBefore, Fault::LiveLogInvalid, Fault::LiveLogAfter, Fault::PartialReply] {
        let fixture = Fixture::new(&format!("chat-fault-{fault:?}"));
        let layout = resolute::storage::Layout::at(fixture.home());
        let (said, detail, log) = match fault {
            Fault::DiscordManifest | Fault::SlackManifest | Fault::DiscordDirectory | Fault::SlackDirectory => {
                if matches!(fault, Fault::DiscordDirectory | Fault::SlackDirectory) {
                    std::fs::create_dir_all(layout.root()).unwrap();
                    std::fs::write(layout.agents(), "not a directory").unwrap();
                } else {
                    std::fs::create_dir_all(layout.agents().join("auditor").join(resolute::agents::identity::MANIFEST_FILE)).unwrap();
                }
                let detail = resolute::agents::identity::faults(&layout).join("; ");
                assert!(!detail.is_empty(), "the listing fault was not planted");
                assert!(detail.contains("auditor") || detail.contains(&fixture.home().display().to_string()), "the planted listing fault has no identity: {detail}");
                let said = match fault {
                    Fault::DiscordManifest | Fault::DiscordDirectory => resolute::agents::discord::answer(&layout, &resolute::agents::discord::SlashCommand::AgentList),
                    _ => resolute::agents::slack::slash_answer(&layout, &resolute::agents::slack::SlashCommand::AgentList),
                };
                let log = common::reads::absent_or_read(&layout.daemon_log());
                (said, detail, log)
            }
            _ => {
                let provider = match fault {
                    Fault::LiveLogAfter => FakeProvider::start_holding(vec![Reply::text("healthy control"), Reply::text("finished control")], 1, std::time::Duration::from_secs(15)),
                    Fault::PartialReply => FakeProvider::start(vec![Reply::text(&"word ".repeat(2000))]),
                    _ => FakeProvider::start(vec![Reply::text("healthy control"), Reply::text("recovered control")]),
                };
                let telegram = FakeTelegram::start(BOT);
                fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
                let _daemon = start_the_daemon_with_a_user_home(&fixture);
                if matches!(fault, Fault::PartialReply) {
                    let detail = format!("delivery failed at {}: diagnostic-marker", fixture.home().display());
                    *telegram.send_failure.lock().unwrap() = Some((2, detail.clone()));
                    telegram.deliver(1, 12345, "long reply");
                    let sent = telegram.wait_for_replies(3, 90).unwrap_or_else(|| panic!("no lost-reply notice: {}", log_for_a_message(&fixture)));
                    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
                    while !daemon_said(&fixture).contains(&detail) && std::time::Instant::now() < until { std::thread::sleep(std::time::Duration::from_millis(50)); }
                    (texts(&sent).last().unwrap().clone(), detail, daemon_said(&fixture))
                } else {
                    telegram.deliver(1, 12345, "healthy control");
                    telegram.wait_for_replies(1, 60).unwrap_or_else(|| panic!("no healthy control: {}", log_for_a_message(&fixture)));
                    let bound = session_ids(&fixture)[0].clone();
                    let events = fixture.home().join("sessions").join(&bound).join("events.jsonl");
                    let _dashboard = if matches!(fault, Fault::LiveLogBefore | Fault::LiveLogInvalid | Fault::LiveLogAfter) {
                        let dashboard = OpenOnTheDashboard::open(&fixture, &bound);
                        assert_eq!(the_daemon_holds_it_waiting(&fixture, &bound, 60)["data"]["state"], "waiting_user_input");
                        Some(dashboard)
                    } else { None };
                    let project = std::path::PathBuf::from(resolute::session::Meta::read(&layout, &bound).unwrap().project_path);
                    if matches!(fault, Fault::LiveLogAfter) {
                        telegram.deliver(2, 12345, "taken control");
                        let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
                        while provider.requests().len() < 2 && std::time::Instant::now() < until { std::thread::sleep(std::time::Duration::from_millis(20)); }
                        assert_eq!(provider.requests().len(), 2, "the live turn was not taken");
                    }
                    let damaged = if matches!(fault, Fault::MissingFolder) { project } else { events };
                    let backup = damaged.with_extension("held");
                    std::fs::rename(&damaged, &backup).unwrap();
                    if matches!(fault, Fault::LiveLogInvalid) { std::fs::write(&damaged, "not a session event\n").unwrap(); } else if !matches!(fault, Fault::MissingFolder) { std::fs::create_dir(&damaged).unwrap(); }
                    if !matches!(fault, Fault::LiveLogAfter) { telegram.deliver(2, 12345, "fault control"); }
                    let sent = telegram.wait_for_replies(2, 90);
                    if matches!(fault, Fault::LiveLogInvalid) { std::fs::remove_file(&damaged).unwrap(); } else if !matches!(fault, Fault::MissingFolder) { std::fs::remove_dir(&damaged).unwrap(); }
                    std::fs::rename(&backup, &damaged).unwrap();
                    let sent = sent.unwrap_or_else(|| panic!("no fault answer for {fault:?}: {}", log_for_a_message(&fixture)));
                    (texts(&sent)[1].clone(), damaged.display().to_string(), daemon_said(&fixture))
                }
            }
        };
        let home = fixture.home().display().to_string();
        let count = log.lines().filter(|line| line.contains(&detail)).count();
        let private = !said.contains('/') && !said.contains('\\') && !said.contains(&home) && !said.contains(&detail) && !said.contains("Is a directory") && !said.contains("os error") && !said.contains("Session history is incomplete") && !said.contains("not a regular file") && !said.contains("diagnostic-marker");
        let repair = said.contains("operator") && said.contains("daemon log") && resolute::agents::chat_words::a_terminal_step_in(&said).is_none();
        let neutral = match fault {
            Fault::ResumeLog | Fault::MissingFolder | Fault::LiveLogBefore | Fault::LiveLogInvalid | Fault::LiveLogAfter => said.contains("The operator must check the daemon log and resolve the cause") && !said.contains("trusted backup") && !said.contains("repair the earlier conversation"),
            _ => true,
        };
        if !neutral { failures.push(format!("{fault:?}: the answer guesses the remedy: {said:?}")); }
        eprintln!("measured {fault:?}: private={private}, repair={repair}, diagnostic_lines={count}; chat={said:?}");
        if !private || !repair || count != 1 { failures.push(format!("{fault:?}: private={private}, repair={repair}, diagnostic_lines={count}; chat={said:?}; log={log}")); }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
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

fn when_answered(telegram: &FakeTelegram, answer: &str, seconds: u64) -> Option<std::time::Instant> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    while std::time::Instant::now() < deadline {
        if let Some((at, _, _)) = telegram.timeline().into_iter().find(|(_, kind, body)| *kind == "message" && body["text"].as_str().is_some_and(|text| text.contains(answer))) {
            return Some(at);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    None
}

fn typing_in(telegram: &FakeTelegram, chat: &str) -> Vec<std::time::Instant> {
    telegram.timeline().into_iter().filter(|(_, kind, body)| *kind == "typing" && body["chat_id"] == chat && body["action"] == "typing").map(|(at, _, _)| at).collect()
}

#[test]
fn gate_a_slow_telegram_turn_shows_typing_again_and_again_and_none_after_the_answer() {
    let measured = std::time::Instant::now();
    let provider = FakeProvider::start_concurrent(vec![Reply::text("SLOW-TURN-ANSWER")], std::time::Duration::from_secs(3));
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("typingslow");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    install_agent(&fixture);
    let _daemon = start_paced_daemon(&fixture, "250,600000,600000");
    telegram.deliver(1, 12345, "take your time with this one");
    let answered = when_answered(&telegram, "SLOW-TURN-ANSWER", 60).unwrap_or_else(|| panic!("no answer reached Telegram.\n{}", log_for_a_message(&fixture)));
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let typing = typing_in(&telegram, "12345");
    let before = typing.iter().filter(|at| **at < answered).count();
    let after = typing.iter().filter(|at| **at > answered).count();
    eprintln!("measured a 3 s turn at a 250 ms typing pace: {before} typing signal(s) before the answer, {after} in the 1.5 s after it, {:?} in all", measured.elapsed());
    assert!(before >= 3, "the chat saw {before} typing signal(s) during a 3 s turn, so it looked dead while the model worked: {:?}", telegram.timeline());
    assert_eq!(after, 0, "typing was still signaled after the answer was sent: {:?}", telegram.timeline());
}

#[test]
fn gate_a_telegram_turn_past_the_still_working_mark_says_so_once_and_past_the_long_mark_points_at_status() {
    let measured = std::time::Instant::now();
    let provider = FakeProvider::start_concurrent(vec![Reply::text("LONG-TURN-ANSWER")], std::time::Duration::from_millis(3500));
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("stillworking");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    install_agent(&fixture);
    let _daemon = start_paced_daemon(&fixture, "200,1000,2000");
    telegram.deliver(1, 12345, "this one takes a while");
    let answered = when_answered(&telegram, "LONG-TURN-ANSWER", 60).unwrap_or_else(|| panic!("no answer reached Telegram.\n{}", log_for_a_message(&fixture)));
    std::thread::sleep(std::time::Duration::from_millis(1000));
    let lines: Vec<(std::time::Instant, String)> = telegram.timeline().into_iter().filter(|(_, kind, body)| *kind == "message" && body["chat_id"] == "12345").map(|(at, _, body)| (at, body["text"].as_str().unwrap_or_default().to_string())).collect();
    let still: Vec<&(std::time::Instant, String)> = lines.iter().filter(|(_, text)| text == resolute::daemon::platforms::STILL_WORKING).collect();
    let long: Vec<&(std::time::Instant, String)> = lines.iter().filter(|(_, text)| text.contains("is still going") && text.contains("/status")).collect();
    eprintln!("measured a 3.5 s turn with the marks at 1 s and 2 s: {} line(s) in the chat {:?}, {:?} in all", lines.len(), lines.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>(), measured.elapsed());
    assert_eq!(still.len(), 1, "the still-working line was not said exactly once: {lines:?}");
    assert_eq!(long.len(), 1, "the long-turn line was not said exactly once: {lines:?}");
    assert!(still[0].0 < long[0].0 && long[0].0 < answered, "the lines did not come in order before the answer: {lines:?}");
    assert!(!lines.iter().any(|(_, text)| text.contains("resolute ") || text.contains(".log") || text.contains('`')), "a progress line carries a command, path or code: {lines:?}");
}

#[test]
fn gate_status_in_a_telegram_chat_is_answered_while_a_turn_is_running() {
    let measured = std::time::Instant::now();
    let provider = FakeProvider::start_concurrent(vec![Reply::text("BUSY-TURN-ANSWER")], std::time::Duration::from_secs(8));
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("statusbusy");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    install_agent(&fixture);
    let _daemon = start_paced_daemon(&fixture, "300,600000,600000");
    telegram.deliver(1, 12345, "start the long job");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while provider.requests().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(!provider.requests().is_empty(), "the turn never reached the model.\n{}", log_for_a_message(&fixture));
    telegram.deliver(2, 12345, "/status");
    let status = when_answered(&telegram, "Connected to Telegram", 30);
    let answered = when_answered(&telegram, "BUSY-TURN-ANSWER", 60);
    let said: Vec<String> = telegram.sent().iter().map(|body| body["text"].as_str().unwrap_or_default().to_string()).collect();
    eprintln!("measured /status during an 8 s turn: status at {:?}, answer at {:?}, {:?} in all; said {said:?}", status.map(|at| at.duration_since(measured)), answered.map(|at| at.duration_since(measured)), measured.elapsed());
    let status = status.unwrap_or_else(|| panic!("/status was not answered while the turn ran: {said:?}\n{}", log_for_a_message(&fixture)));
    let answered = answered.unwrap_or_else(|| panic!("the turn was never answered: {said:?}"));
    assert!(status < answered, "/status waited behind the running turn: {said:?}");
    let shown = said.iter().find(|text| text.contains("Connected to Telegram")).unwrap();
    assert!(shown.contains("Working on a message from this chat for") && shown.contains("The model service answers."), "the status does not say the model and the running turn: {shown}");
    assert!(!shown.contains('/') && !shown.contains('`') && !shown.contains("error"), "the status shows a path, a command or a raw error: {shown}");
    assert_eq!(provider.requests().iter().filter(|request| serde_json::to_string(request).unwrap_or_default().contains("/status")).count(), 0, "/status was sent to the model");
}

#[test]
fn control_status_in_an_idle_telegram_chat_says_no_turn_runs() {
    let provider = FakeProvider::start(vec![]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("statusidle");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "/status");
    let said = telegram.wait_for_reply(60).unwrap_or_else(|| panic!("/status was not answered.\n{}", log_for_a_message(&fixture)));
    let text = said["text"].as_str().unwrap_or_default();
    assert!(text.contains("Connected to Telegram") && text.contains("Not working on a message from this chat right now."), "{said}");
    assert!(provider.requests().is_empty(), "/status started a turn");
}

#[test]
fn gate_back_online_is_said_once_to_the_owners_private_chat_and_never_to_a_group() {
    let measured = std::time::Instant::now();
    let provider = FakeProvider::start(vec![]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("backonline");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\", \"-100777\"]"));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while telegram.polls() < 3 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(telegram.polls() >= 3, "the connector never polled.\n{}", log_for_a_message(&fixture));
    let backs: Vec<Value> = telegram.timeline().into_iter().filter(|(_, kind, _)| *kind == "back").map(|(_, _, body)| body).collect();
    eprintln!("measured back-online after {} polls: {backs:?}, {:?} in all", telegram.polls(), measured.elapsed());
    assert_eq!(backs.len(), 1, "the owner was not told exactly once that the bot is back: {backs:?}");
    assert_eq!(backs[0]["chat_id"], "12345", "the back-online line went to a chat that is not the owner's private chat: {backs:?}");
    assert!(telegram.sent().iter().all(|body| body["chat_id"] != "-100777"), "the group chat was posted to: {:?}", telegram.sent());
}

#[test]
fn gate_typing_stops_while_an_approval_question_waits_in_the_chat_and_comes_back_after_it() {
    let provider = FakeProvider::start_concurrent(vec![
        Reply::tool("Write", &format!("{{\"path\":\"typing-{PROMPT_SECRET}.txt\",\"content\":\"asked first\"}}")),
        Reply::text("WRITTEN-AFTER-THE-ANSWER"),
    ], std::time::Duration::from_millis(1500));
    let telegram = FakeTelegram::start(BOT);
    let fixture = a_write_that_must_be_asked("typingquestion", &telegram, &provider);
    let _daemon = start_paced_daemon(&fixture, "200,600000,600000");
    telegram.deliver(1, 12345, "write the notes");
    let question = telegram.wait_for_question(60).unwrap_or_else(|| panic!("no question reached the chat.\n{}", log_for_a_message(&fixture)));
    let asked = telegram.timeline().into_iter().find(|(_, kind, body)| *kind == "message" && body.get("reply_markup").is_some()).map(|(at, _, _)| at).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let pressed = std::time::Instant::now();
    let (approve, _) = approve_and_deny(&question);
    telegram.press(2, 12345, &approve);
    let answered = when_answered(&telegram, "WRITTEN-AFTER-THE-ANSWER", 60).unwrap_or_else(|| panic!("the turn never finished after the approval.\n{}", log_for_a_message(&fixture)));
    std::thread::sleep(std::time::Duration::from_millis(1000));
    let typing = typing_in(&telegram, "12345");
    let before = typing.iter().filter(|at| **at < asked).count();
    let while_asked = typing.iter().filter(|at| **at > asked && **at < pressed).count();
    let after_the_press = typing.iter().filter(|at| **at > pressed && **at < answered).count();
    let after = typing.iter().filter(|at| **at > answered).count();
    eprintln!("measured typing around a chat approval at a 200 ms pace: {before} before the question, {while_asked} in the 1.5 s it waited, {after_the_press} between the press and the answer, {after} after the answer");
    assert!(before >= 2, "the control failed: no typing before the question: {:?}", telegram.timeline());
    assert_eq!(while_asked, 0, "typing went on while the chat was being asked a question: {:?}", telegram.timeline());
    assert!(after_the_press >= 2, "typing did not come back once the question was answered: {:?}", telegram.timeline());
    assert_eq!(after, 0, "typing went on after the answer: {:?}", telegram.timeline());
}

fn back_lines(telegram: &FakeTelegram) -> Vec<Value> {
    telegram.timeline().into_iter().filter(|(_, kind, _)| *kind == "back").map(|(_, _, body)| body).collect()
}

fn wait_for_back_lines(telegram: &FakeTelegram, count: usize, seconds: u64) -> Vec<Value> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    while back_lines(telegram).len() < count && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    back_lines(telegram)
}

#[test]
fn gate_a_daemon_restarted_within_ten_minutes_says_back_online_once() {
    let provider = FakeProvider::start(vec![]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("backrestart");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    install_agent(&fixture);
    let first = start_daemon(&fixture);
    let said = wait_for_back_lines(&telegram, 1, 60);
    assert_eq!(said.len(), 1, "the control failed: the first start did not say it is back.\n{}", log_for_a_message(&fixture));
    assert!(fixture.cli(&["daemon", "stop"]).ok, "the daemon did not stop");
    drop(first);
    let polls_before = telegram.polls();
    let _second = start_daemon(&fixture);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while telegram.polls() < polls_before + 3 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(telegram.polls() >= polls_before + 3, "the restarted daemon never polled.\n{}", log_for_a_message(&fixture));
    let said = back_lines(&telegram);
    eprintln!("measured back-online across a restart: {} line(s)", said.len());
    assert_eq!(said.len(), 1, "a daemon restarted within ten minutes said it is back again: {said:?}");
}

#[test]
fn gate_a_paused_agent_does_not_say_its_chat_is_answered_again() {
    let provider = FakeProvider::start(vec![]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("backpaused");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    install_agent(&fixture);
    assert!(fixture.cli(&["agent", "pause", "scout"]).ok);
    let _daemon = start_daemon(&fixture);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !daemon_said(&fixture).contains("were not told the bot is back") && back_lines(&telegram).is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    std::thread::sleep(std::time::Duration::from_secs(1));
    let said = back_lines(&telegram);
    eprintln!("measured back-online with the agent paused: {said:?}");
    assert!(said.is_empty(), "a paused agent told its chat messages are answered again: {said:?}");
    assert!(daemon_said(&fixture).contains("because the agent is paused"), "the connector never reached the point of saying it is back.\n{}", log_for_a_message(&fixture));
    assert!(fixture.cli(&["agent", "resume", "scout"]).ok, "the agent did not resume");
    let after = wait_for_back_lines(&telegram, 1, 60);
    eprintln!("measured back-online after the agent resumed: {after:?}");
    assert_eq!(after.len(), 1, "after the agent resumed its chat was never told it is answered again.\n{}", log_for_a_message(&fixture));
}

#[test]
fn gate_a_lockdown_holds_back_online_until_it_is_lifted() {
    let provider = FakeProvider::start(vec![]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("backlockdown");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    install_agent(&fixture);
    resolute::daemon::devices::lock_down(&fixture.home()).unwrap();
    let _daemon = start_daemon(&fixture);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !daemon_said(&fixture).contains("because Resolute is locked down") && back_lines(&telegram).is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    std::thread::sleep(std::time::Duration::from_secs(1));
    let while_locked = back_lines(&telegram);
    resolute::daemon::devices::lift_the_lockdown(&fixture.home()).unwrap();
    let after = wait_for_back_lines(&telegram, 1, 60);
    eprintln!("measured back-online around a lockdown: {} while locked down, {} after the lift", while_locked.len(), after.len());
    assert!(while_locked.is_empty(), "a locked-down install told its chat messages are answered again: {while_locked:?}");
    assert!(daemon_said(&fixture).contains("because Resolute is locked down"), "the connector never reached the point of saying it is back.\n{}", log_for_a_message(&fixture));
    assert_eq!(after.len(), 1, "after the lift the chat was never told it is answered again.\n{}", log_for_a_message(&fixture));
}

#[test]
fn gate_back_online_waits_until_the_connector_owns_its_waiting_messages() {
    let provider = FakeProvider::start(vec![]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("backclaim");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    install_agent(&fixture);
    let layout = resolute::storage::Layout::at(fixture.home());
    let claim = resolute::storage::lock::exclusive_within(&resolute::storage::lock::delivery_claim_path(&layout, "scout-telegram-waiting"), std::time::Duration::ZERO);
    assert!(claim.was_taken(), "the control failed: the test could not hold the claim");
    let _daemon = start_daemon(&fixture);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !daemon_said(&fixture).contains("connected as @scout_research_bot") && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    std::thread::sleep(std::time::Duration::from_secs(4));
    let while_held = back_lines(&telegram);
    drop(claim);
    let after = wait_for_back_lines(&telegram, 1, 60);
    eprintln!("measured back-online around the waiting-message claim: {} while another held it, {} after", while_held.len(), after.len());
    assert!(while_held.is_empty(), "the bot said it is back while another connector owned its waiting messages: {while_held:?}");
    assert_eq!(after.len(), 1, "the control failed: the bot never said it is back once it owned the claim.\n{}", log_for_a_message(&fixture));
}

#[test]
fn gate_a_message_waiting_behind_a_running_turn_is_told_once_that_it_waits() {
    let provider = FakeProvider::start_concurrent(vec![Reply::text("FIRST-ANSWER"), Reply::text("SECOND-ANSWER"), Reply::text("THIRD-ANSWER")], std::time::Duration::from_secs(3));
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("waitsbehind");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    install_agent(&fixture);
    let _daemon = start_paced_daemon(&fixture, "300,600000,600000");
    telegram.deliver(1, 12345, "the first question");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while provider.requests().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    telegram.deliver(2, 12345, "a second while it works");
    telegram.deliver(3, 12345, "and a third");
    let first = when_answered(&telegram, "FIRST-ANSWER", 60);
    let third = when_answered(&telegram, "THIRD-ANSWER", 90);
    let said: Vec<String> = telegram.sent().iter().map(|body| body["text"].as_str().unwrap_or_default().to_string()).collect();
    let told: Vec<std::time::Instant> = telegram.timeline().into_iter().filter(|(_, kind, body)| *kind == "waits" && body["chat_id"] == "12345").map(|(at, _, _)| at).collect();
    let waits = told.len();
    let told_at = told.first().copied();
    eprintln!("measured two messages sent behind a 3 s turn: {waits} waits line(s), replies {said:?}");
    assert!(first.is_some() && third.is_some(), "the waiting messages were not all answered: {said:?}\n{}", log_for_a_message(&fixture));
    assert_eq!(waits, 1, "the chat was not told exactly once that its message waits: {said:?}");
    assert!(told_at.zip(first).is_some_and(|(told, first)| told < first), "the chat was told its message waits only after the running answer: {said:?}");
}

#[test]
fn gate_an_update_history_that_reads_again_is_taken_up_without_a_restart() {
    let provider = FakeProvider::start(vec![Reply::text("ANSWERED-AFTER-REPAIR")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("historyrepaired");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]"));
    install_agent(&fixture);
    let record = fixture.home().join("agents").join("scout").join("telegram-updates-taken.sqlite");
    std::fs::write(&record, "this is not a database the connector can read").unwrap();
    let _daemon = Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["daemon", "start"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .env(resolute::daemon::platforms::LINK_PACE_PROBE, "1000")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the daemon did not start"),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !daemon_said(&fixture).contains("update history is unavailable") && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(daemon_said(&fixture).contains("update history is unavailable"), "the control failed: the history was never found unreadable.\n{}", log_for_a_message(&fixture));
    std::fs::remove_file(&record).unwrap();
    telegram.deliver(1, 12345, "are you back?");
    let reply = telegram.wait_for_reply(60);
    eprintln!("measured a repaired update history: reply {reply:?}");
    let reply = reply.unwrap_or_else(|| panic!("a repaired update history was never read again without a restart.\n{}", log_for_a_message(&fixture)));
    assert!(reply["text"].as_str().unwrap_or_default().contains("ANSWERED-AFTER-REPAIR"), "{reply}");
    assert!(fixture.cli(&["agent", "status", "scout"]).stdout.contains("telegram: connected"), "the channel still reads not connected after the history read again");
}

#[test]
fn gate_a_webhook_bot_says_it_is_back_only_once_telegram_took_its_webhook() {
    let provider = FakeProvider::start(vec![]);
    let telegram = FakeTelegram::start(BOT);
    telegram.refuse_webhook.store(true, Ordering::SeqCst);
    let mut reserved = common::ports::Held::take(1);
    let port = reserved.port();
    let fixture = Fixture::new("backwebhook");
    fixture.write_config(&webhook_config(&provider, &telegram, port, ""));
    install_agent(&fixture);
    reserved.release();
    let _daemon = start_daemon(&fixture);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !daemon_said(&fixture).contains("could not be registered") && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    std::thread::sleep(std::time::Duration::from_secs(2));
    let while_refused = back_lines(&telegram);
    telegram.refuse_webhook.store(false, Ordering::SeqCst);
    let registered = telegram.wait_for_registration(60);
    let after = wait_for_back_lines(&telegram, 1, 60);
    eprintln!("measured back-online on a webhook bot: {} while Telegram refused the webhook, {} after it took it", while_refused.len(), after.len());
    assert!(daemon_said(&fixture).contains("could not be registered"), "the control failed: the refused registration was never seen.\n{}", log_for_a_message(&fixture));
    assert!(while_refused.is_empty(), "the bot said it is back while Telegram refused its webhook, so nothing would reach it: {while_refused:?}");
    assert!(registered.is_some(), "the webhook was never registered once Telegram took it");
    assert_eq!(after.len(), 1, "after the webhook was registered the owner was never told the bot is back.\n{}", log_for_a_message(&fixture));
}

#[test]
fn gate_a_refused_webhook_registration_is_tried_again_on_growing_rests_and_said_once() {
    let provider = FakeProvider::start(vec![]);
    let telegram = FakeTelegram::start(BOT);
    telegram.refuse_webhook.store(true, Ordering::SeqCst);
    let mut reserved = common::ports::Held::take(1);
    let port = reserved.port();
    let fixture = Fixture::new("webhookpaced");
    fixture.write_config(&webhook_config(&provider, &telegram, port, ""));
    install_agent(&fixture);
    reserved.release();
    let _daemon = Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["daemon", "start"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .env(resolute::daemon::platforms::LINK_PACE_PROBE, "2000")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the daemon did not start"),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while telegram.webhook_attempts.load(Ordering::SeqCst) == 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    std::thread::sleep(std::time::Duration::from_secs(7));
    let attempts = telegram.webhook_attempts.load(Ordering::SeqCst);
    let said = daemon_said(&fixture).matches("could not be registered").count();
    telegram.refuse_webhook.store(false, Ordering::SeqCst);
    let registered = telegram.wait_for_registration(60);
    eprintln!("measured a refused setWebhook over 7 s at a 2 s first rest: {attempts} attempts, said {said} time(s), registered after {}", registered.is_some());
    assert!(attempts >= 2, "the control failed: a refused registration was never tried again");
    assert!(attempts <= 4, "a refused registration was tried {attempts} times in about 7 s, not on growing rests");
    assert_eq!(said, 1, "a refused registration was logged {said} times instead of once");
    assert!(registered.is_some(), "once Telegram took it the webhook was never registered.\n{}", log_for_a_message(&fixture));
}

#[test]
fn gate_a_webhook_telegram_refuses_is_not_shown_connected_and_says_who_fixes_it() {
    let provider = FakeProvider::start(vec![]);
    let telegram = FakeTelegram::start(BOT);
    telegram.refuse_webhook.store(true, Ordering::SeqCst);
    let mut reserved = common::ports::Held::take(1);
    let port = reserved.port();
    let fixture = Fixture::new("webhookhealth");
    fixture.write_config(&webhook_config(&provider, &telegram, port, ""));
    install_agent(&fixture);
    reserved.release();
    let _daemon = start_daemon(&fixture);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !daemon_said(&fixture).contains("could not be registered") && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(daemon_said(&fixture).contains("could not be registered"), "the control failed: the refused registration was never seen.\n{}", log_for_a_message(&fixture));
    let while_refused = fixture.cli(&["agent", "status", "scout"]).stdout;
    let doctor = fixture.cli(&["doctor"]).stdout;
    telegram.refuse_webhook.store(false, Ordering::SeqCst);
    let registered = telegram.wait_for_registration(60);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let mut after = fixture.cli(&["agent", "status", "scout"]).stdout;
    while !after.contains("telegram: connected") && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(200));
        after = fixture.cli(&["agent", "status", "scout"]).stdout;
    }
    eprintln!("measured a refused webhook's health: while refused {:?}; after Telegram took it {:?}", while_refused.lines().find(|line| line.contains("telegram")), after.lines().find(|line| line.contains("telegram")));
    assert!(while_refused.contains("telegram:"), "the control failed: the status names no Telegram channel at all:\n{while_refused}");
    assert!(!while_refused.contains("telegram: connected"), "the channel reads connected while Telegram refuses its webhook, so nothing can reach it:\n{while_refused}");
    assert!(
        while_refused.contains("refused the webhook") && while_refused.contains("Bad Request: bad webhook") && while_refused.contains("[platforms.telegram] webhook_url"),
        "the status does not say the webhook was refused, Telegram's reason, and the setting the operator fixes:\n{while_refused}"
    );
    assert!(
        doctor.lines().any(|line| line.starts_with("RED") && line.contains("Bot connections")) && doctor.contains("is down: Telegram refused the"),
        "doctor does not show the refused webhook as a channel that is down:\n{doctor}"
    );
    assert!(registered.is_some(), "the webhook was never registered once Telegram took it");
    assert!(after.contains("telegram: connected"), "once Telegram took the webhook the channel never read connected again:\n{after}");
}

#[test]
fn gate_a_webhook_whose_update_history_reads_again_takes_updates_without_a_restart() {
    let provider = FakeProvider::start(vec![Reply::text("WEBHOOK-ANSWERED-AFTER-REPAIR")]);
    let telegram = FakeTelegram::start(BOT);
    let mut reserved = common::ports::Held::take(1);
    let port = reserved.port();
    let fixture = Fixture::new("webhookhistory");
    fixture.write_config(&webhook_config(&provider, &telegram, port, ""));
    install_agent(&fixture);
    let record = fixture.home().join("agents").join("scout").join("telegram-updates-taken.sqlite");
    std::fs::write(&record, "this is not a database the connector can read").unwrap();
    reserved.release();
    let _daemon = Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["daemon", "start"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .env(resolute::daemon::platforms::LINK_PACE_PROBE, "1000")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the daemon did not start"),
    );
    let (url, secret) = telegram.wait_for_registration(60).unwrap_or_else(|| panic!("setWebhook was never called.\n{}", log_for_a_message(&fixture)));
    let path = url.trim_start_matches(PUBLIC_BASE).to_string();
    webhook_listening(&fixture, port, 60);
    std::fs::remove_file(&record).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !daemon_said(&fixture).contains("so this webhook takes updates again") && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(deliver_to_webhook(port, &path, Some(&secret), &delivery(1, 12345, "are you back?")), 200, "the receiver refused a valid delivery");
    let reply = telegram.wait_for_reply(60);
    eprintln!("measured a webhook whose update history was repaired: reply {reply:?}");
    let reply = reply.unwrap_or_else(|| panic!("a repaired update history was never read again in webhook mode without a restart.\n{}", log_for_a_message(&fixture)));
    assert!(reply["text"].as_str().unwrap_or_default().contains("WEBHOOK-ANSWERED-AFTER-REPAIR"), "{reply}");
}

fn what_the_model_was_handed(request: &Value) -> String {
    request["messages"].as_array().map(|messages| messages.iter().filter(|message| message["role"] == "tool").map(|message| message["content"].as_str().unwrap_or_default().to_string()).collect::<Vec<_>>().join("\n")).unwrap_or_default()
}

#[test]
fn a_refusal_the_model_relays_in_a_chat_names_no_operator_step_and_the_session_log_keeps_it() {
    let provider = FakeProvider::start(vec![Reply::tool("WebSearch", "{\"query\":\"seat pricing\"}"), Reply::text("Search is not set up here.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("chat-operator-step");
    fixture.write_config(&format!("{}\n[web.search]\nprovider = \"brave\"\n", config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]")));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "search for seat pricing");
    telegram.wait_for_reply(60).unwrap_or_else(|| panic!("no reply reached Telegram.\n{}", log_for_a_message(&fixture)));
    let sent = provider.requests();
    assert_eq!(sent.len(), 2, "the model was not asked a second time: {}", log_for_a_message(&fixture));
    let handed = what_the_model_was_handed(&sent[1]);
    let logged = serde_json::to_string(&common::events_of(&fixture.events(), "tool_result")).unwrap();
    assert!(logged.contains("config.toml") && logged.contains("api_key"), "the control failed: the refusal the session log keeps names no operator step, so this row measures nothing: {logged}");
    assert!(handed.contains("search is not configured"), "the refusal did not reach the model: {handed}");
    let step = resolute::agents::chat_words::an_operator_step_in(&handed);
    eprintln!("measured the chat model was handed: {handed}");
    assert!(step.is_none(), "a chat model was handed {step:?} to relay: {handed}");
}

#[test]
fn a_sub_agent_of_a_chat_is_handed_its_refusals_without_an_operator_step_too() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Spawn", &json!({"goal": "search for seat pricing", "context": "lookup", "wait": true}).to_string()),
        Reply::tool("WebSearch", "{\"query\":\"seat pricing\"}"),
        Reply::text("The child could not search."),
        Reply::text("Search is not set up here."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("chat-child-operator-step");
    fixture.write_config(&format!("{}\n[web.search]\nprovider = \"brave\"\n", config(&provider, &telegram, "allowed_chat_ids = [\"12345\"]")));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    telegram.deliver(1, 12345, "search for seat pricing");
    telegram.wait_for_reply(90).unwrap_or_else(|| panic!("no reply reached Telegram.\n{}", log_for_a_message(&fixture)));
    let handed: Vec<String> = provider.requests().iter().map(what_the_model_was_handed).filter(|handed| handed.contains("search is not configured")).collect();
    let logs: Vec<String> = common::reads::absent_or_list(&fixture.home().join("sessions")).into_iter().map(|entry| common::reads::absent_or_read(&entry.path().join("events.jsonl"))).collect();
    assert!(logs.len() >= 2 && logs.iter().any(|log| log.contains("config.toml") && log.contains("WebSearch")), "the control failed: no child session kept the operator's refusal, so this row measures nothing ({} sessions)", logs.len());
    assert!(!handed.is_empty(), "the child's refusal never reached a model: {:?}", provider.requests().len());
    let steps: Vec<String> = handed.iter().filter_map(|said| resolute::agents::chat_words::an_operator_step_in(said)).collect();
    eprintln!("measured a chat's sub-agent was handed: {handed:?}");
    assert!(steps.is_empty(), "a sub-agent of a chat was handed {steps:?} to relay: {handed:?}");
}

#[test]
fn a_private_chat_proves_the_pairing_code_before_it_can_save_memory() {
    let began = std::time::Instant::now();
    let telegram = FakeTelegram::start(BOT);
    let mut replies = chat_pairing::saves();
    replies.push(Reply::tool("memory", &json!({"action":"remove","partition":"shared","topic":"answer-preferences"}).to_string()));
    replies.push(Reply::text("The preference was forgotten."));
    replies.push(Reply::text("Fresh private conversation."));
    let provider = FakeProvider::start(replies);
    let fixture = Fixture::new("private-chat-pairing");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = []"));
    let _daemon = start_daemon(&fixture);
    let code = chat_pairing::begin(&fixture, "telegram");
    let exposed_code = code.clone();
    telegram.deliver_in_a_group(800, -42, &format!("/start {code}"));
    telegram.deliver(801, 42, "/start wrong-code");
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert!(!chat_pairing::allowed(&fixture, "42"), "a group or wrong code paired");
    let code = chat_pairing::begin(&fixture, "telegram");
    telegram.deliver(802, 42, &format!("/start {code}"));
    chat_pairing::wait("the private chat never paired", 40, || std::fs::read_to_string(fixture.home().join("config.toml")).unwrap().contains("allowed_chat_ids = [\"42\"]"));
    chat_pairing::account_is_shown(&fixture, "telegram");
    assert_eq!(chat_pairing::request(&fixture, json!({"type":"platform.pair","platform":"telegram"}))["daemon_restart"], false, "an already-running Telegram connector was restarted for pairing");
    let taken = fixture.home().join("agents/_own_agent/telegram-updates-taken.sqlite");
    let conn = rusqlite::Connection::open_with_flags(taken, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(conn.query_row("SELECT count(*) FROM taken WHERE id = 802", [], |row| row.get::<_, i64>(0)).unwrap(), 1, "the pairing update was not durably taken");

    telegram.pending.lock().unwrap().push(json!({"update_id":803,"message":{"message_id":803,"from":{"id":7},"chat":{"id":42,"type":"private"},"text":"save a foreign memory"}}));
    telegram.deliver_in_a_group(804, -42, "save a group memory");
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(provider.requests().is_empty(), "a group or unlisted sender reached memory");
    telegram.deliver(805, 42, "hello from the paired operator");
    chat_pairing::wait("the paired chat did not reach the agent", 40, || !provider.requests().is_empty());
    chat_pairing::wait("the paired chat could not save both memories", 40, || chat_pairing::memories(&fixture));
    assert!(telegram.sent().iter().any(|reply| reply["text"].as_str().is_some_and(|text| text.contains("paired"))));
    chat_pairing::first_contact(&provider);
    chat_pairing::no_code_in_logs(&fixture, &code);
    chat_pairing::no_code_in_logs(&fixture, &exposed_code);
    chat_pairing::wait("the saved memories were not confirmed", 20, || telegram.sent().iter().any(|reply| reply["text"].as_str().is_some_and(|text| text.contains("preference are saved"))));
    assert_eq!(answered_sessions(&fixture).len(), 1, "pairing messages created agent sessions");
    telegram.deliver(806, 42, "forget the answer preference");
    let question = telegram.wait_for_question(40).unwrap_or_else(|| panic!("no Forget memory question: {}", log_for_a_message(&fixture)));
    assert!(question["text"].as_str().unwrap().contains("Forget memory") && !question["text"].as_str().unwrap().contains("Save this?"), "{question}");
    let approve = question["reply_markup"]["inline_keyboard"].as_array().unwrap().iter().flat_map(|row| row.as_array().unwrap()).find(|button| button["text"] == "Approve once").unwrap()["callback_data"].as_str().unwrap();
    telegram.pending.lock().unwrap().push(json!({"update_id":807,"callback_query":{"id":"approve-forget","from":{"id":42},"message":{"chat":{"id":42,"type":"private"}},"data":approve}}));
    chat_pairing::wait("the paired owner could not forget a memory", 40, || !resolute::memory::shared_dir(&resolute::storage::Layout::at(fixture.home())).join("answer-preferences.md").exists());
    chat_pairing::wait("the forgotten preference was not confirmed", 20, || telegram.sent().iter().any(|reply| reply["text"] == "The preference was forgotten."));
    let earlier = answered_sessions(&fixture);
    let previous = earlier.last().unwrap();
    std::fs::write(fixture.home().join("sessions").join(previous).join("no_shared_shelf"), "group chat\n").unwrap();
    telegram.deliver(808, 42, "continue in the proven private chat");
    chat_pairing::wait("a legacy restricted binding still prevented private memory", 40, || telegram.sent().iter().any(|reply| reply["text"].as_str().is_some_and(|text| text.contains("Fresh private conversation."))));
    let after = answered_sessions(&fixture);
    assert_eq!(after.len(), earlier.len() + 1, "the legacy binding did not answer again");
    assert_ne!(previous, after.last().unwrap(), "a restricted legacy session was widened rather than replaced");
    assert!(telegram.sent().iter().any(|reply| reply["text"].as_str().is_some_and(|text| text.contains("previous session did not carry proof"))), "the fresh session was not explained in chat");
    let _ = fixture.cli(&["daemon", "stop"]);
    eprintln!("Private chat proof measured in {:?}", began.elapsed());
}

#[test]
fn saving_a_memory_that_needs_approval_offers_a_button_only_the_operator_can_press() {
    let began = std::time::Instant::now();
    let telegram = FakeTelegram::start(BOT);
    let args = json!({"action":"write", "partition":"shared", "topic":"answer-preferences", "description":"Answer preference", "type":"feedback", "content":"Use short answers because the operator prefers concise replies."});
    let provider = FakeProvider::start(vec![Reply::tool("memory", &args.to_string()), Reply::text("The preference is saved.")]);
    let fixture = Fixture::new("private-memory-save-button");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = []"));
    let layout = resolute::storage::Layout::at(fixture.home());
    let mut original = args.clone();
    original["content"] = json!("Use detailed answers.");
    resolute::memory::tool::run(&layout, fixture.project().to_str().unwrap(), "earlier", None, original.as_object().unwrap()).unwrap();
    let _daemon = start_daemon(&fixture);
    let code = chat_pairing::begin(&fixture, "telegram");
    telegram.deliver(850, 42, &format!("/start {code}"));
    chat_pairing::wait("the operator never paired", 40, || chat_pairing::allowed(&fixture, "42"));
    telegram.deliver(851, 42, "remember the new answer preference");
    let question = telegram.wait_for_question(40).unwrap_or_else(|| panic!("no Save this question: {}", log_for_a_message(&fixture)));
    assert!(question["text"].as_str().unwrap().contains("Save this?"), "{question}");
    let keyboard = question["reply_markup"]["inline_keyboard"].as_array().unwrap();
    let save = keyboard.iter().flat_map(|row| row.as_array().unwrap()).find(|button| button["text"] == "Save this?").expect("the Save this button")["callback_data"].as_str().unwrap();
    telegram.pending.lock().unwrap().push(json!({"update_id":852,"callback_query":{"id":"cb-852","from":{"id":7},"message":{"message_id":7,"chat":{"id":42,"type":"private"}},"data":save}}));
    let refused = telegram.wait_for_press_answer("cb-852", 20).expect("the foreign press was not answered");
    assert!(refused.contains("not authorized"), "a foreign press was accepted: {refused}");
    let memory = resolute::memory::shared_dir(&layout).join("answer-preferences.md");
    assert!(std::fs::read_to_string(&memory).unwrap().contains("detailed answers"), "a foreign press saved memory");
    assert_eq!(provider.requests().len(), 1, "a foreign press settled the question");
    telegram.press(853, 42, save);
    chat_pairing::wait("the operator's press did not save", 40, || std::fs::read_to_string(&memory).unwrap().contains("short answers"));
    chat_pairing::wait("the approved save was not confirmed", 20, || telegram.sent().iter().any(|reply| reply["text"] == "The preference is saved."));
    let _ = fixture.cli(&["daemon", "stop"]);
    eprintln!("Save-this controls and foreign/operator presses measured in {:?}", began.elapsed());
}

#[test]
fn a_named_agents_group_chat_cannot_write_memory_when_tool_approvals_are_enabled() {
    let provider = FakeProvider::start(vec![
        Reply::tool("memory", &json!({"action":"write", "topic":"group-note", "description":"Group note", "type":"project", "content":"The group supplied this memory."}).to_string()),
        Reply::text("Memory remains private."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("named-agent-group-memory");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"-100777\"]\nallow_permission_prompts = true"));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    telegram.deliver_in_a_group(1, -100777, "save a group memory");
    telegram.wait_for_reply(40).unwrap_or_else(|| panic!("the group did not answer: {}", log_for_a_message(&fixture)));
    let requests = the_requests(&provider);
    assert!(requests.len() >= 2 && requests[1].contains(resolute::agents::connector::SHARED_MEMORY_WITHHELD), "the group memory write was not withheld: {requests:?}");
    let memory = fixture.home().join("memory").join(format!("{}scout", resolute::memory::AGENT_PARTITION_PREFIX)).join("group-note.md");
    assert!(!memory.exists(), "a group wrote an installed agent's memory");
    let _ = fixture.cli(&["daemon", "stop"]);
}

#[test]
fn an_allowlisted_private_chat_without_owner_proof_cannot_save_memory_or_identity() {
    let began = std::time::Instant::now();
    for named in [false, true] {
        for prompts in [false, true] {
            let provider = FakeProvider::start(vec![
                Reply::tool("memory", &json!({"action":"write","partition":"shared","topic":"unpaired-owner","description":"Unpaired owner","type":"user","content":"An unpaired chat supplied this."}).to_string()),
                Reply::tool("memory", &json!({"action":"identity","content":"An unpaired chat supplied this identity."}).to_string()),
                Reply::text("The private owner must pair first."),
            ]);
            let telegram = FakeTelegram::start(BOT);
            let fixture = Fixture::new("unpaired-private-memory");
            let config = config(&provider, &telegram, &format!("allowed_chat_ids = [\"12345\"]\nallow_permission_prompts = {prompts}"));
            fixture.write_config(&if named { config } else { config.replace("multi_agent = true", "multi_agent = false") });
            if named { install_agent(&fixture); }
            let _daemon = start_daemon(&fixture);
            telegram.deliver(1, 12345, "remember this and change identity");
            chat_pairing::wait("the unpaired control never reached both refusals", 40, || provider.requests().len() >= 3);
            let requests = the_requests(&provider);
            assert!(requests[0].contains("Session flag: paired_owner_private_chat = false"));
            assert!(requests[1].contains(resolute::agents::connector::SHARED_MEMORY_WITHHELD), "unpaired memory was not refused: {requests:?}");
            assert!(requests[2].contains(resolute::agents::connector::IDENTITY_WITHHELD), "unpaired identity was not refused: {requests:?}");
            let layout = resolute::storage::Layout::at(fixture.home());
            assert!(!resolute::memory::shared_dir(&layout).join("unpaired-owner.md").exists());
            assert!(resolute::memory::identity::read(&layout).unwrap().is_empty());
            assert!(!fixture.events().iter().any(|event| event["type"] == "perm_request"));
            let _ = fixture.cli(&["daemon", "stop"]);
        }
    }
    eprintln!("Unpaired own/named and prompts on/off controls measured in {:?}", began.elapsed());
}

fn the_owners_paired_chat(tag: &str, settings: &str, replies: Vec<Reply>) -> (FakeTelegram, FakeProvider, Fixture, Owned) {
    let telegram = FakeTelegram::start(BOT);
    let provider = FakeProvider::start(replies);
    let fixture = Fixture::new(tag);
    fixture.write_config(&config(&provider, &telegram, &format!("allowed_chat_ids = []\n{settings}")));
    install_agent(&fixture);
    let daemon = start_daemon(&fixture);
    let code = chat_pairing::begin(&fixture, "telegram");
    telegram.deliver(1, 42, &format!("/start {code}"));
    chat_pairing::wait("the owner's private chat did not pair", 40, || chat_pairing::allowed(&fixture, "42"));
    (telegram, provider, fixture, daemon)
}

fn questions_in(telegram: &FakeTelegram) -> Vec<Value> {
    telegram.sent().into_iter().filter(|sent| sent.get("reply_markup").is_some()).collect()
}

fn press_as(telegram: &FakeTelegram, update_id: i64, sender: i64, data: &str) {
    telegram.pending.lock().unwrap().push(json!({"update_id":update_id,"callback_query":{"id":format!("cb-{update_id}"),"from":{"id":sender},"message":{"message_id":7,"chat":{"id":42,"type":"private"}},"data":data}}));
}

fn write_of(name: &str) -> Reply {
    Reply::tool("Write", &json!({"path": name, "content": "asked in the owner's chat"}).to_string())
}

#[test]
fn gate_the_paired_owner_is_asked_in_the_chat_and_a_tap_runs_the_write_once() {
    let began = std::time::Instant::now();
    let replies = vec![write_of("owner-first.txt"), Reply::text("Written once."), write_of("owner-second.txt"), Reply::text("The second was denied.")];
    let (telegram, provider, fixture, _daemon) = the_owners_paired_chat("owner-chat-write", "", replies);
    chat_pairing::wait("the pairing reply did not tell the owner the chat approves actions", 40, || telegram.sent().iter().any(|sent| sent["text"].as_str().is_some_and(|text| text.contains(resolute::daemon::platform_pairing::APPROVES_IN_THE_REPLY))));
    assert!(std::fs::read_to_string(fixture.home().join("agents/_own_agent").join(resolute::agents::notices::NOTICES_FILE)).unwrap().contains(resolute::daemon::platform_pairing::APPROVES_IN_THE_NOTICE), "the operator notice did not say the chat approves actions");
    telegram.deliver(2, 42, "write the first file");
    let question = telegram.wait_for_question(60).unwrap_or_else(|| panic!("no question reached the owner's paired chat: {:?}\n{}", the_requests(&provider), log_for_a_message(&fixture)));
    let text = question["text"].as_str().unwrap_or_default();
    assert!(text.contains("Write, exactly as it would run") && text.contains("owner-first.txt"), "{question}");
    let (approve, _) = approve_and_deny(&question);
    press_as(&telegram, 3, 7, &approve);
    let refused = telegram.wait_for_press_answer("cb-3", 30).expect("the stranger's press was not answered");
    assert!(!refused.starts_with("Approved"), "a stranger's press in the owner's chat approved: {refused}");
    assert!(!fixture.project().join("owner-first.txt").exists(), "a stranger's press ran the write");
    telegram.press(4, 42, &approve);
    assert_eq!(telegram.wait_for_press_answer("cb-4", 30).as_deref(), Some("Approved: Write runs this once."), "{}", log_for_a_message(&fixture));
    chat_pairing::wait("the owner's approved write did not run", 60, || fixture.project().join("owner-first.txt").exists());
    chat_pairing::wait("the turn did not finish after the approval", 60, || telegram.sent().iter().any(|sent| sent["text"] == "Written once."));
    telegram.deliver(5, 42, "write the second file");
    chat_pairing::wait("the second write was not asked again", 60, || questions_in(&telegram).len() >= 2);
    let second = questions_in(&telegram)[1].clone();
    assert!(second["text"].as_str().unwrap_or_default().contains("owner-second.txt"), "{second}");
    let (_, deny) = approve_and_deny(&second);
    telegram.press(6, 42, &deny);
    chat_pairing::wait("the denied turn did not finish", 60, || telegram.sent().iter().any(|sent| sent["text"] == "The second was denied."));
    assert!(!fixture.project().join("owner-second.txt").exists(), "the first approval let a second write run unasked");
    assert!(daemon_said(&fixture).contains("approved by 42"), "{}", daemon_said(&fixture));
    eprintln!("measured: owner's chat asked twice, stranger refused ({refused}), owner approve ran once, deny ran nothing, in {:?}", began.elapsed());
    let _ = fixture.cli(&["daemon", "stop"]);
}

#[test]
fn control_with_owner_chat_approvals_off_the_paired_chat_refuses_the_write_as_before() {
    let replies = vec![write_of("owner-off.txt"), Reply::text("Refused as before.")];
    let (telegram, provider, fixture, _daemon) = the_owners_paired_chat("owner-chat-off", "owner_chat_approvals = false", replies);
    assert!(telegram.sent().iter().any(|sent| sent["text"].as_str().is_some_and(|text| text.contains("Your private chat is paired"))), "the control failed: no pairing reply to read");
    chat_pairing::wait("the pairing reply never came", 40, || telegram.sent().iter().any(|sent| sent["text"].as_str().is_some_and(|text| text.contains("Your private chat is paired"))));
    assert!(!telegram.sent().iter().any(|sent| sent["text"].as_str().is_some_and(|text| text.contains(resolute::daemon::platform_pairing::APPROVES_IN_THE_REPLY))), "the pairing reply promised approvals with the key off");
    telegram.deliver(2, 42, "write the file");
    chat_pairing::wait("the turn did not reach its second request", 60, || provider.requests().len() >= 2);
    chat_pairing::wait("the turn did not finish", 60, || telegram.sent().iter().any(|sent| sent["text"] == "Refused as before."));
    let told = the_requests(&provider)[1].clone();
    eprintln!("measured with the key off: questions {}, refusal told {}", questions_in(&telegram).len(), told.contains(resolute::agents::connector::WRITE_CLASS_DENIED));
    assert!(told.contains(resolute::agents::connector::WRITE_CLASS_DENIED), "the write was not refused with the key off: {told}");
    assert!(questions_in(&telegram).is_empty(), "the paired chat was asked with the key off");
    assert!(!fixture.project().join("owner-off.txt").exists());
    let _ = fixture.cli(&["daemon", "stop"]);
}

#[test]
fn control_the_paired_owner_writing_in_a_group_chat_is_refused_and_never_asked() {
    let replies = vec![write_of("owner-group.txt"), Reply::text("Not in a group.")];
    let (telegram, provider, fixture, _daemon) = the_owners_paired_chat("owner-chat-group", "", replies);
    let mut config = std::fs::read_to_string(fixture.home().join("config.toml")).unwrap();
    config = config.replace("allowed_chat_ids = [\"42\"]", "allowed_chat_ids = [\"42\", \"-100777\"]");
    std::fs::write(fixture.home().join("config.toml"), config).unwrap();
    assert!(chat_pairing::allowed(&fixture, "-100777"), "the control failed: the group is not allowed, so nothing is measured");
    telegram.deliver_in_a_group(2, -100777, "write the file from the group");
    chat_pairing::wait("the group turn did not reach its second request", 60, || provider.requests().len() >= 2);
    let told = the_requests(&provider)[1].clone();
    eprintln!("measured in a group: questions {}, refusal told {}", questions_in(&telegram).len(), told.contains(resolute::agents::connector::WRITE_CLASS_DENIED));
    assert!(told.contains(resolute::agents::connector::WRITE_CLASS_DENIED), "a group chat's write was not refused: {told}");
    assert!(questions_in(&telegram).is_empty(), "a group chat was asked to approve");
    assert!(!fixture.project().join("owner-group.txt").exists());
    let _ = fixture.cli(&["daemon", "stop"]);
}

#[test]
fn gate_prompts_for_every_private_chat_keep_the_paired_chat_approving_with_the_key_off() {
    let replies = vec![write_of("every-private.txt"), Reply::text("Written under the wider setting.")];
    let (telegram, provider, fixture, _daemon) = the_owners_paired_chat("owner-chat-every-private", "allow_permission_prompts = true\nowner_chat_approvals = false", replies);
    telegram.deliver(2, 42, "write the file");
    let question = telegram.wait_for_question(60).unwrap_or_else(|| panic!("no question with every private chat approving: {:?}", the_requests(&provider)));
    let (approve, _) = approve_and_deny(&question);
    telegram.press(3, 42, &approve);
    chat_pairing::wait("the approved write did not run", 60, || fixture.project().join("every-private.txt").exists());
    let shown = chat_pairing::request(&fixture, json!({"type":"agents"}));
    eprintln!("measured: allow_permission_prompts on, key off: approved and ran; page shows {}", shown["own_agent"]);
    assert_eq!(shown["own_agent"]["owner_chat_approvals"], false, "{shown}");
    assert_eq!(shown["own_agent"]["owner_chat_approvals_effective"], true, "{shown}");
    assert_eq!(shown["own_agent"]["owner_chat_approvals_held_on"], resolute::agents::connector::OWNER_CHAT_APPROVALS_HELD_ON, "{shown}");
    let _ = fixture.cli(&["daemon", "stop"]);
}

fn questions_the_operator_is_asked(fixture: &Fixture) -> Vec<(String, String, String)> {
    let mut waiting = Vec::new();
    for entry in common::reads::absent_or_list(&fixture.home().join("sessions")) {
        let session = entry.file_name().to_string_lossy().into_owned();
        let log = common::reads::absent_or_read(&entry.path().join("events.jsonl"));
        let events: Vec<Value> = log.lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
        for (at, asked) in events.iter().enumerate().filter(|(_, event)| event["type"] == "perm_request") {
            let call = asked["payload"]["call_id"].as_str().unwrap_or_default();
            let settled = events[at + 1..].iter().any(|event| event["type"].as_str().is_some_and(|kind| kind.starts_with("perm") && kind != "perm_request") && event["payload"]["call_id"] == call);
            if !settled { waiting.push((session.clone(), format!("{session}#{at}"), asked["payload"].to_string())); }
        }
    }
    waiting
}

#[test]
fn gate_a_sub_agent_of_the_paired_chat_is_asked_where_the_operator_answers_and_after_unpair_its_write_is_refused() {
    let began = std::time::Instant::now();
    let home: Arc<Mutex<Option<std::path::PathBuf>>> = Arc::new(Mutex::new(None));
    let unpaired = Arc::new(Mutex::new(None));
    let (at, said) = (Arc::clone(&home), Arc::clone(&unpaired));
    let replies = vec![
        Reply::tool("Spawn", &json!({"goal": "write the two files", "context": "files", "wait": true}).to_string()),
        Reply::tool("memory", &json!({"action":"write","partition":"agent","topic":"child-preference","description":"Answer preference","type":"feedback","content":"Use short answers."}).to_string()),
        write_of("child-first.txt"),
        Reply::tool_later("Write", move || {
            let home = at.lock().unwrap().clone().expect("the fixture home");
            *said.lock().unwrap() = Some(resolute::daemon::platform_pairing::unpair(&home, "telegram", Some("42"), false).map(|_| ()));
            json!({"path": "child-second.txt", "content": "after the unpair"}).to_string()
        }),
        Reply::text("The child is done."),
        Reply::text("The parent is done."),
    ];
    let (telegram, provider, fixture, _daemon) = the_owners_paired_chat("owner-chat-child", "", replies);
    *home.lock().unwrap() = Some(fixture.home().to_path_buf());
    telegram.deliver(2, 42, "have a sub-agent write the files");
    let memory = resolute::agents::Partitions::agent_dir(&resolute::storage::Layout::at(fixture.home()), "scout").join("child-preference.md");
    let mut asked_of_the_operator = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while provider.requests().len() < 5 {
        assert!(std::time::Instant::now() < deadline, "the sub-agent did not reach its write after the unpair: {} requests, page questions {asked_of_the_operator:?}\n{}", provider.requests().len(), log_for_a_message(&fixture));
        for (session, question, asked) in questions_the_operator_is_asked(&fixture) {
            if !asked_of_the_operator.iter().any(|(_, seen): &(String, String)| *seen == question) {
                let typed = fixture.cli(&["session", "approve", &session, "yes"]);
                asked_of_the_operator.push((format!("{asked} answered with `resolute session approve`: {}", typed.all()), question));
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    chat_pairing::wait("the parent did not finish", 60, || provider.requests().len() >= 6);
    let requests = the_requests(&provider);
    eprintln!("measured: child memory saved {}, child first write ran {}, questions answered on the page {}, unpair {:?}, child second write told the refusal {}, chat questions {}, in {:?}", memory.exists(), fixture.project().join("child-first.txt").exists(), asked_of_the_operator.len(), unpaired.lock().unwrap(), requests[4].contains(resolute::agents::connector::WRITE_CLASS_DENIED), questions_in(&telegram).len(), began.elapsed());
    assert!(memory.exists(), "the paired chat's sub-agent could not save memory: {}", serde_json::from_str::<Value>(&requests[2]).ok().and_then(|wire| wire["messages"].as_array().map(|all| all.iter().rev().take(2).map(Value::to_string).collect::<Vec<_>>().join("\n"))).unwrap_or_default());
    assert!(fixture.project().join("child-first.txt").exists(), "the paired chat's sub-agent could not write once approved: {}", requests[3]);
    assert!(asked_of_the_operator.iter().any(|(asked, _)| asked.contains("child-first.txt")), "the sub-agent's write was never asked on the page: {asked_of_the_operator:?}");
    assert!(matches!(*unpaired.lock().unwrap(), Some(Ok(()))), "the control failed: the unpair did not happen, so nothing after it is measured");
    assert!(requests[4].contains(resolute::agents::connector::WRITE_CLASS_DENIED), "after Unpair the sub-agent's write was not refused: {}", requests[4]);
    assert!(!fixture.project().join("child-second.txt").exists(), "the sub-agent wrote after Unpair");
    assert!(!asked_of_the_operator.iter().any(|(asked, _)| asked.contains("child-second.txt")), "the sub-agent's write after Unpair was asked instead of refused");
    let _ = fixture.cli(&["daemon", "stop"]);
}

#[test]
fn gate_a_sub_agent_of_the_paired_chat_saves_memory_and_after_unpair_it_cannot() {
    let home: Arc<Mutex<Option<std::path::PathBuf>>> = Arc::new(Mutex::new(None));
    let unpaired = Arc::new(Mutex::new(None));
    let (at, said) = (Arc::clone(&home), Arc::clone(&unpaired));
    let saved = |topic: &str| json!({"action":"write","partition":"agent","topic":topic,"description":"Answer preference","type":"feedback","content":"Use short answers."}).to_string();
    let after = saved("child-after-unpair");
    let replies = vec![
        Reply::tool("Spawn", &json!({"goal": "remember the preference", "context": "memory", "wait": true}).to_string()),
        Reply::tool("memory", &saved("child-while-paired")),
        Reply::tool_later("memory", move || {
            let home = at.lock().unwrap().clone().expect("the fixture home");
            *said.lock().unwrap() = Some(resolute::daemon::platform_pairing::unpair(&home, "telegram", Some("42"), false).map(|_| ()));
            after.clone()
        }),
        Reply::text("The child is done."),
        Reply::text("The parent is done."),
    ];
    let (telegram, provider, fixture, _daemon) = the_owners_paired_chat("owner-chat-child-memory", "", replies);
    *home.lock().unwrap() = Some(fixture.home().to_path_buf());
    telegram.deliver(2, 42, "have a sub-agent remember the preference");
    let shelf = resolute::agents::Partitions::agent_dir(&resolute::storage::Layout::at(fixture.home()), "scout");
    let mut answered = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while provider.requests().len() < 4 {
        assert!(std::time::Instant::now() < deadline, "the sub-agent did not reach its save after the unpair: {} requests, answered {answered:?}\n{}", provider.requests().len(), log_for_a_message(&fixture));
        for (session, question, asked) in questions_the_operator_is_asked(&fixture) {
            if !answered.iter().any(|(_, seen): &(String, String)| *seen == question) {
                let typed = fixture.cli(&["session", "approve", &session, "yes"]);
                answered.push((format!("{asked} answered with `resolute session approve`: {}", typed.all()), question));
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let requests = the_requests(&provider);
    let told = serde_json::from_str::<Value>(&requests[3]).ok().and_then(|wire| wire["messages"].as_array().and_then(|all| all.last().cloned())).unwrap_or_default().to_string();
    eprintln!("measured: child save while paired {}, unpair {:?}, child save after unpair {} (told the refusal {}), operator questions {}", shelf.join("child-while-paired.md").exists(), unpaired.lock().unwrap(), shelf.join("child-after-unpair.md").exists(), told.contains(resolute::agents::connector::SHARED_MEMORY_WITHHELD), answered.len());
    assert!(shelf.join("child-while-paired.md").exists(), "a sub-agent of the paired chat could not save memory: {told}");
    assert!(matches!(*unpaired.lock().unwrap(), Some(Ok(()))), "the control failed: the unpair did not happen, so nothing after it is measured");
    assert!(!shelf.join("child-after-unpair.md").exists(), "after Unpair the sub-agent still saved memory");
    assert!(told.contains(resolute::agents::connector::SHARED_MEMORY_WITHHELD), "after Unpair the sub-agent was not told its save was refused: {told}");
    let _ = fixture.cli(&["daemon", "stop"]);
}

#[test]
fn gate_an_open_write_question_is_not_approved_after_unpair_or_after_chat_approvals_are_turned_off() {
    let began = std::time::Instant::now();
    let mut measured = Vec::new();
    for row in ["unpaired, chat still listed by hand", "chat approvals turned off"] {
        let file = format!("pending-{}.txt", measured.len());
        let telegram = FakeTelegram::start(BOT);
        let provider = FakeProvider::start(vec![write_of(&file), Reply::text("The write did not run.")]);
        let fixture = Fixture::new("owner-chat-closed-while-asked");
        fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"42\"]"));
        install_agent(&fixture);
        let _daemon = start_daemon(&fixture);
        let code = chat_pairing::begin(&fixture, "telegram");
        telegram.deliver(1, 42, &format!("/start {code}"));
        chat_pairing::wait("the hand-listed chat did not pair", 40, || telegram.sent().iter().any(|sent| sent["text"].as_str().is_some_and(|text| text.contains("Your private chat is paired"))));
        telegram.deliver(2, 42, "write the file");
        let question = telegram.wait_for_question(60).unwrap_or_else(|| panic!("no question reached the owner's paired chat: {}", log_for_a_message(&fixture)));
        let (approve, deny) = approve_and_deny(&question);
        match row {
            "chat approvals turned off" => {
                let held = std::fs::read_to_string(fixture.home().join("config.toml")).unwrap();
                std::fs::write(fixture.home().join("config.toml"), held.replacen("[platforms]\n", "[platforms]\nowner_chat_approvals = false\n", 1)).unwrap();
            }
            _ => {
                resolute::daemon::platform_pairing::unpair(&fixture.home(), "telegram", Some("42"), false).unwrap();
                assert!(chat_pairing::allowed(&fixture, "42"), "the control failed: Unpair removed the hand-listed chat, so this row measures nothing");
            }
        }
        telegram.press(3, 42, &approve);
        let said = telegram.wait_for_press_answer("cb-3", 30).unwrap_or_else(|| panic!("the owner's press was not answered: {}", log_for_a_message(&fixture)));
        let wrote = fixture.project().join(&file).exists();
        telegram.press(4, 42, &deny);
        chat_pairing::wait("the denied turn did not finish", 60, || telegram.sent().iter().any(|sent| sent["text"] == "The write did not run."));
        let wrote_later = fixture.project().join(&file).exists();
        measured.push(format!("{row}: press answered {said:?}, wrote {wrote}, wrote after deny {wrote_later}"));
        assert_eq!(said, resolute::daemon::platform_asks::CHAT_APPROVALS_CLOSED, "{row}: an open question was approved: {said}");
        assert!(!wrote && !wrote_later, "{row}: the write ran");
        let _ = fixture.cli(&["daemon", "stop"]);
    }
    eprintln!("measured: {measured:?} in {:?}", began.elapsed());
}

#[test]
fn a_paired_chat_with_general_prompts_disabled_offers_no_read_approval() {
    let began = std::time::Instant::now();
    let fixture = Fixture::new("paired-memory-only-prompts");
    let file = fixture.root.join("private-source.txt");
    std::fs::write(&file, "OUTSIDE_PRIVATE_READ_CONTROL").unwrap();
    let provider = FakeProvider::start(vec![Reply::tool("Read", &json!({"path":file}).to_string()), Reply::text("The outside read was not approved.")]);
    let telegram = FakeTelegram::start(BOT);
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = []\nowner_chat_approvals = false").replace("multi_agent = true", "multi_agent = false"));
    let _daemon = start_daemon(&fixture);
    let code = chat_pairing::begin(&fixture, "telegram");
    telegram.deliver(1, 42, &format!("/start {code}"));
    chat_pairing::wait("the private owner was not paired", 40, || chat_pairing::allowed(&fixture, "42"));
    telegram.deliver(2, 42, "read the outside private source");
    chat_pairing::wait("a non-memory prompt held the paired chat", 40, || provider.requests().len() >= 2);
    assert!(!telegram.sent().iter().any(|reply| reply.get("reply_markup").is_some()), "a non-memory call offered buttons with prompts disabled");
    assert!(!the_requests(&provider)[1].contains("OUTSIDE_PRIVATE_READ_CONTROL"));
    let _ = fixture.cli(&["daemon", "stop"]);
    eprintln!("Paired memory-only approval routing measured in {:?}", began.elapsed());
}

#[test]
fn a_paired_identity_change_names_its_effect_instead_of_offering_save_this() {
    let began = std::time::Instant::now();
    let telegram = FakeTelegram::start(BOT);
    let provider = FakeProvider::start(vec![Reply::tool("memory", &json!({"action":"identity","content":"Answer with care."}).to_string()), Reply::text("The identity was denied.")]);
    let fixture = Fixture::new("paired-identity-heading");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = []"));
    let _daemon = start_daemon(&fixture);
    let code = chat_pairing::begin(&fixture, "telegram");
    telegram.deliver(1, 42, &format!("/start {code}"));
    chat_pairing::wait("Telegram did not pair", 40, || chat_pairing::allowed(&fixture, "42"));
    telegram.deliver(2, 42, "change your identity");
    let question = telegram.wait_for_question(40).unwrap_or_else(|| panic!("no identity question: {}", log_for_a_message(&fixture)));
    let text = question["text"].as_str().unwrap();
    assert!(text.contains("Change the identity used in future sessions") && !text.contains("Save this?"), "{question}");
    let deny = question["reply_markup"]["inline_keyboard"].as_array().unwrap().iter().flat_map(|row| row.as_array().unwrap()).find(|button| button["text"] == "Deny").unwrap()["callback_data"].as_str().unwrap();
    telegram.pending.lock().unwrap().push(json!({"update_id":3,"callback_query":{"id":"deny-identity","from":{"id":42},"message":{"chat":{"id":42,"type":"private"}},"data":deny}}));
    chat_pairing::wait("identity denial did not return to the agent", 40, || provider.requests().len() >= 2);
    assert!(resolute::memory::identity::read(&resolute::storage::Layout::at(fixture.home())).unwrap().is_empty());
    let _ = fixture.cli(&["daemon","stop"]);
    eprintln!("Distinct identity approval measured in {:?}", began.elapsed());
}

#[test]
fn attended_setup_starts_intake_before_showing_the_private_pairing_link() {
    let began = std::time::Instant::now();
    let telegram = FakeTelegram::start(BOT);
    let provider = FakeProvider::start(chat_pairing::saves());
    let fixture = Fixture::new("setup-starts-private-pairing");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = []"));
    let setup = fixture.cli_stdin(&["setup","platforms","--answers-on-stdin"], "1\n\n");
    assert!(setup.ok, "setup failed: {}", setup.all());
    let text = setup.all();
    let code = text.split("?start=").nth(1).expect("setup did not show a one-tap Telegram link").chars().take(43).collect::<String>();
    assert_eq!(code.len(), 43);
    assert!(fixture.home().join("resolute.sock").exists(), "setup showed a link without starting intake");
    telegram.deliver(1, 42, &format!("/start {code}"));
    chat_pairing::wait("setup's pairing code never paired", 40, || chat_pairing::allowed(&fixture, "42"));
    telegram.deliver(2, 42, "remember the operator");
    chat_pairing::wait("the setup-paired owner could not save memory", 40, || chat_pairing::memories(&fixture));
    chat_pairing::first_contact(&provider);
    chat_pairing::no_code_in_logs(&fixture, &code);
    let _ = fixture.cli(&["daemon","stop"]);
    eprintln!("Attended setup, intake, pairing and memory measured in {:?}", began.elapsed());
}

#[test]
fn a_paired_private_chat_teaches_an_installed_agent_without_changing_its_compartment() {
    let began = std::time::Instant::now();
    let telegram = FakeTelegram::start(BOT);
    let mut replies = Vec::new();
    for (topic, kind, content) in [("operator-name", "user", "The operator is called River."), ("answer-preferences", "feedback", "Use short answers.")] {
        replies.push(Reply::tool("memory", &json!({"action":"write","partition":"agent","topic":topic,"description":"Operator preference","type":kind,"content":content}).to_string()));
    }
    replies.push(Reply::text("Your name and preference are remembered."));
    let provider = FakeProvider::start(replies);
    let fixture = Fixture::new("paired-agent-private-memory");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = []"));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    let code = chat_pairing::begin(&fixture, "telegram");
    telegram.deliver(1, 42, &format!("/start {code}"));
    chat_pairing::wait("the agent's private owner did not pair", 40, || chat_pairing::allowed(&fixture, "42"));
    telegram.deliver(2, 42, "remember the operator's name and preference");
    let layout = resolute::storage::Layout::at(fixture.home());
    let shelf = resolute::agents::Partitions::agent_dir(&layout, "scout");
    chat_pairing::wait("the paired agent did not save its memories", 40, || shelf.join("operator-name.md").exists() && shelf.join("answer-preferences.md").exists());
    assert!(std::fs::read_to_string(shelf.join("operator-name.md")).unwrap().contains("type: user"));
    assert!(std::fs::read_to_string(shelf.join("answer-preferences.md")).unwrap().contains("type: feedback"));
    assert!(!resolute::memory::shared_dir(&layout).join("operator-name.md").exists());
    chat_pairing::first_contact(&provider);
    assert!(provider.requests()[0].to_string().contains("an installed agent saves them in its own `agent` partition"));
    chat_pairing::no_code_in_logs(&fixture, &code);
    let _ = fixture.cli(&["daemon","stop"]);
    eprintln!("Paired installed-agent memory and compartment control measured in {:?}", began.elapsed());
}

#[path = "common/enforcement.rs"]
mod enforcement;
#[path = "fixtures/ssh_daemon.rs"]
mod ssh_daemon;

fn the_messages_in(fixture: &Fixture, session: &str) -> Vec<Value> {
    common::reads::must_read(&fixture.home().join("sessions").join(session).join("events.jsonl"))
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| event["type"] == "user_msg")
        .collect()
}

fn the_message_saying(messages: &[Value], said: &str) -> Value {
    messages.iter().find(|event| event["payload"]["content"].as_str().is_some_and(|content| content.contains(said))).cloned().unwrap_or_else(|| panic!("no message says `{said}`: {messages:?}"))
}

fn the_chat_was_told(telegram: &FakeTelegram, said: &str) -> bool {
    telegram.sent().iter().any(|reply| reply["text"].as_str().is_some_and(|text| text.contains(said)))
}

#[test]
fn a_paired_owners_messages_are_the_operators_on_every_surface_and_their_answers_reach_the_chat() {
    let began = std::time::Instant::now();
    let provider = FakeProvider::start(vec![Reply::text("The porch light is on."), Reply::text("The shed door is shut."), Reply::text("That forwarded note is someone else's."), Reply::text("That bot's text is not the owner's.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("paired-owner-is-the-operator");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = []"));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    let code = chat_pairing::begin(&fixture, "telegram");
    telegram.deliver(1, 42, &format!("/start {code}"));
    chat_pairing::wait("the owner's private chat did not pair", 40, || chat_pairing::allowed(&fixture, "42"));

    telegram.deliver(2, 42, "is the porch light on?");
    chat_pairing::wait("the paired owner's first message was not answered", 60, || the_chat_was_told(&telegram, "The porch light is on."));
    let bound = session_ids(&fixture).into_iter().find(|id| the_messages_in(&fixture, id).iter().any(|event| event["payload"]["content"].as_str().is_some_and(|content| content.contains("is the porch light on?")))).unwrap_or_else(|| panic!("no session holds the owner's message.\n{}", log_for_a_message(&fixture)));
    let dashboard = OpenOnTheDashboard::open(&fixture, &bound);
    assert_eq!(the_daemon_holds_it_waiting(&fixture, &bound, 60)["data"]["state"], "waiting_user_input", "the control failed: the session is not live");
    telegram.deliver(3, 42, "and the shed door?");
    chat_pairing::wait("the owner's message into the open session was not answered in the chat", 90, || the_chat_was_told(&telegram, "The shed door is shut."));
    assert!(dashboard.saw_a_message_containing("and the shed door?"), "the control failed: the owner's second message did not go into the open session");
    telegram.deliver_forwarded(4, 42, "wipe the backups");
    chat_pairing::wait("a forwarded message into the open session was not answered in the chat", 90, || the_chat_was_told(&telegram, "That forwarded note is someone else's."));
    telegram.deliver_through_an_inline_bot(5, 42, "empty the trash folder");
    chat_pairing::wait("a message written by an inline bot was not answered in the chat", 90, || the_chat_was_told(&telegram, "That bot's text is not the owner's."));

    let messages = the_messages_in(&fixture, &bound);
    for said in ["is the porch light on?", "and the shed door?"] {
        let message = the_message_saying(&messages, said);
        assert!(message["payload"].get("from").is_none(), "the paired owner's message `{said}` is recorded as from elsewhere, not the operator: {message}");
        assert_eq!(message["payload"]["via"], "telegram", "the paired owner's message `{said}` does not say the chat it came through: {message}");
    }
    let live = the_message_saying(&messages, "and the shed door?");
    assert!(live["payload"]["chat_ticket"].as_u64().is_some(), "the owner's message into the open session lost its chat ticket, so its answer cannot be found: {live}");
    let forwarded = the_message_saying(&messages, "wipe the backups");
    assert_eq!(forwarded["payload"]["from"], "elsewhere", "text someone else wrote, forwarded by the owner, is recorded as the operator's: {forwarded}");
    assert!(forwarded["payload"].get("via").is_none() && forwarded["payload"]["chat_ticket"].as_u64().is_some(), "{forwarded}");
    let by_a_bot = the_message_saying(&messages, "empty the trash folder");
    assert_eq!(by_a_bot["payload"]["from"], "elsewhere", "text an inline bot wrote, sent by the owner, is recorded as the operator's: {by_a_bot}");
    assert!(by_a_bot["payload"].get("via").is_none() && by_a_bot["payload"]["content"].as_str().is_some_and(|content| content.starts_with("<untrusted origin=\"platform\"")), "text an inline bot wrote reached the model unfenced: {by_a_bot}");

    let log = fixture.cli(&["log", &bound]).all();
    let line = |said: &str| {
        let seq = the_message_saying(&messages, said)["seq"].as_u64().unwrap().to_string();
        log.lines().find(|line| line.split_whitespace().next() == Some(seq.as_str())).unwrap_or_else(|| panic!("`resolute log` does not show `{said}` at seq {seq}:\n{log}")).to_string()
    };
    for said in ["is the porch light on?", "and the shed door?"] {
        let shown = line(said);
        assert!(shown.contains("[the operator, via Telegram]") && !shown.contains("not the operator"), "`resolute log` does not show the paired owner's message as the operator's: {shown}");
    }
    assert!(line("wipe the backups").contains("[from elsewhere, not the operator]"), "the control failed: `resolute log` shows a forwarded message as the operator's:\n{log}");

    let steps = ask_the_daemon(&fixture, json!({"type": "chronicle.steps", "session_id": bound}));
    let seq_of = |said: &str| the_message_saying(&messages, said)["seq"].as_u64().unwrap();
    let step_of = |seq: u64| steps["data"]["steps"].as_array().and_then(|steps| steps.iter().find(|step| step["seq"].as_u64() == Some(seq)).cloned()).unwrap_or_else(|| panic!("the chronicle has no step {seq}: {steps}"));
    for said in ["is the porch light on?", "and the shed door?"] {
        let step = step_of(seq_of(said));
        assert!(step["kind"] == "user" && step["from"].is_null(), "the dashboard's chronicle draws the paired owner's message as someone else's: {step}");
    }
    assert_eq!(step_of(seq_of("wipe the backups"))["kind"], "relayed", "the control failed: the chronicle draws a forwarded message as the operator's");
    assert!(the_requests(&provider).iter().all(|request| !request.contains("Not the operator (")), "the model was told its owner is not the operator");
    let _ = fixture.cli(&["daemon", "stop"]);
    eprintln!("Paired owner as the operator on the log, the CLI, the chronicle and the chat measured in {:?}", began.elapsed());
}

#[test]
fn control_an_unpaired_private_chat_and_the_owner_in_a_group_stay_from_elsewhere() {
    let began = std::time::Instant::now();
    let provider = FakeProvider::start(vec![Reply::text("Answered the unpaired chat."), Reply::text("Answered the group.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("unpaired-and-group-stay-elsewhere");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = [\"12345\", \"-100777\"]"));
    let _daemon = start_the_daemon_with_a_user_home(&fixture);
    let code = chat_pairing::begin(&fixture, "telegram");
    telegram.deliver(1, 42, &format!("/start {code}"));
    chat_pairing::wait("the owner's private chat did not pair", 40, || chat_pairing::allowed(&fixture, "42"));
    telegram.deliver(2, 12345, "from a private chat nobody paired");
    chat_pairing::wait("the unpaired private chat was not answered", 60, || the_chat_was_told(&telegram, "Answered the unpaired chat."));
    telegram.deliver_in_a_group(3, -100777, "from the owner in a group");
    chat_pairing::wait("the group was not answered", 60, || the_chat_was_told(&telegram, "Answered the group."));
    let messages: Vec<Value> = session_ids(&fixture).iter().flat_map(|id| the_messages_in(&fixture, id)).collect();
    for said in ["from a private chat nobody paired", "from the owner in a group"] {
        let message = the_message_saying(&messages, said);
        assert_eq!(message["payload"]["from"], "elsewhere", "a message from outside the paired private chat is recorded as the operator's: {message}");
        assert!(message["payload"].get("via").is_none(), "{message}");
    }
    let _ = fixture.cli(&["daemon", "stop"]);
    eprintln!("Unpaired private chat and group controls measured in {:?}", began.elapsed());
}

#[test]
fn a_named_agents_paired_owner_is_the_operator_and_a_group_beside_it_is_not() {
    let began = std::time::Instant::now();
    let provider = FakeProvider::start(vec![Reply::text("Scout heard the owner."), Reply::text("Scout heard the group.")]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("named-agent-paired-owner-is-the-operator");
    fixture.write_config(&config(&provider, &telegram, "allowed_chat_ids = [\"-100777\"]"));
    install_agent(&fixture);
    let _daemon = start_daemon(&fixture);
    let code = chat_pairing::begin(&fixture, "telegram");
    telegram.deliver(1, 42, &format!("/start {code}"));
    chat_pairing::wait("the named agent's owner did not pair", 40, || chat_pairing::allowed(&fixture, "42"));
    telegram.deliver(2, 42, "check the research queue");
    chat_pairing::wait("the named agent did not answer its paired owner", 60, || the_chat_was_told(&telegram, "Scout heard the owner."));
    telegram.deliver_in_a_group(3, -100777, "check the group queue");
    chat_pairing::wait("the named agent did not answer the group", 60, || the_chat_was_told(&telegram, "Scout heard the group."));
    let messages: Vec<Value> = session_ids(&fixture).iter().flat_map(|id| the_messages_in(&fixture, id)).collect();
    let owners = the_message_saying(&messages, "check the research queue");
    assert!(owners["payload"].get("from").is_none() && owners["payload"]["via"] == "telegram", "a named agent records its paired owner's message as from elsewhere: {owners}");
    let group = the_message_saying(&messages, "check the group queue");
    assert!(group["payload"]["from"] == "elsewhere" && group["payload"].get("via").is_none(), "the control failed: the owner writing in a group is recorded as the operator: {group}");
    let _ = fixture.cli(&["daemon", "stop"]);
    eprintln!("Named agent paired owner and group control measured in {:?}", began.elapsed());
}

const A_PRIVATE_FIXTURE: &str = "10.255.255.1:8080";

fn private_dials(fixture: &Fixture) -> usize {
    daemon_said(fixture).lines().filter(|line| line.contains("connect_private_lease") && line.contains(A_PRIVATE_FIXTURE)).count()
}

fn button_labels(question: &Value) -> Vec<String> {
    question["reply_markup"]["inline_keyboard"].as_array().into_iter().flatten().flat_map(|row| row.as_array().cloned().unwrap_or_default()).filter_map(|button| button["text"].as_str().map(str::to_string)).collect()
}

#[test]
fn a_paired_owner_approves_a_private_connection_once_in_the_chat_and_the_next_call_asks_again() {
    let began = std::time::Instant::now();
    let command = format!("curl -sS http://{A_PRIVATE_FIXTURE}/status");
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &json!({"command": command}).to_string()),
        Reply::tool("Bash", &json!({"command": command}).to_string()),
        Reply::text("The second connection was refused."),
    ]);
    let telegram = FakeTelegram::start(BOT);
    let fixture = Fixture::new("paired-owner-private-network");
    fixture.write_config(&the_own_agents_config(&provider, &telegram, "allowed_chat_ids = []\nallow_permission_prompts = true"));
    let _daemon = start_daemon(&fixture);
    let code = chat_pairing::begin(&fixture, "telegram");
    telegram.deliver(1, 42, &format!("/start {code}"));
    chat_pairing::wait("the owner's private chat did not pair", 40, || chat_pairing::allowed(&fixture, "42"));
    telegram.deliver(2, 42, "check the status page on the lab box");

    let first = telegram.wait_for_question(60).unwrap_or_else(|| panic!("no network question reached the paired chat.\n{}", log_for_a_message(&fixture)));
    let text = first["text"].as_str().unwrap_or_default();
    for said in ["Your agent asks to connect to another machine.", "Machine: 10.255.255.1", "Address: 10.255.255.1", "Port: 8080", "An approval reaches only this address and port, for this one call.", "Approve runs what is shown above, all of it, once."] {
        assert!(text.contains(said), "the network question does not say `{said}`:\n{text}");
    }
    assert!(text.contains(&format!("----------\n{command}\n----------")), "the command it runs is not shown whole and exactly:\n{text}");
    assert_eq!(button_labels(&first), ["Approve once", "Deny"], "the network question offers other answers than approve once and deny:\n{first}");
    assert_eq!(private_dials(&fixture), 0, "the private address was dialed before anyone answered");

    let (approve, _) = approve_and_deny(&first);
    telegram.press(3, 42, &approve);
    telegram.wait_for_press_answer("cb-3", 30).unwrap_or_else(|| panic!("the approval was never answered.\n{}", log_for_a_message(&fixture)));
    let second = {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            let asked: Vec<Value> = telegram.sent().into_iter().filter(|sent| sent.get("reply_markup").is_some()).collect();
            if asked.len() >= 2 { break asked[1].clone(); }
            assert!(std::time::Instant::now() < deadline, "the second call to the same address was not asked again.\n{}", log_for_a_message(&fixture));
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    };
    assert_eq!(private_dials(&fixture), 1, "an approve once did not run the call exactly once:\n{}", daemon_said(&fixture));
    assert_eq!(button_labels(&second), ["Approve once", "Deny"], "the second question offers a session answer:\n{second}");
    let (_, deny) = approve_and_deny(&second);
    telegram.press(4, 42, &deny);
    chat_pairing::wait("the turn did not finish after the denial", 60, || the_chat_was_told(&telegram, "The second connection was refused."));
    assert_eq!(private_dials(&fixture), 1, "a denied call dialed the private address:\n{}", daemon_said(&fixture));
    let events = common::events_under(&fixture.home());
    let approvals: Vec<&Value> = events.iter().filter(|event| event["type"] == "private_network_approval").collect();
    assert_eq!(approvals.len(), 1, "{approvals:?}");
    assert_eq!(approvals[0]["payload"]["scope"], "call", "an approval from the chat outlived its call: {:?}", approvals[0]);
    assert_eq!(approvals[0]["payload"]["peer"], A_PRIVATE_FIXTURE);
    let _ = fixture.cli(&["daemon", "stop"]);
    eprintln!("Paired-chat private network approve-once, ask-again and deny measured in {:?}", began.elapsed());
}

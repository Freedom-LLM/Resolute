mod common;

use common::{ANSWERS_ON_STDIN, FakeProvider, Fixture, Reply};
use resolute::daemon::protocol::{Asked, ClientMessage, ServerMessage, View};
use serde_json::{Value, json};
use std::io::{BufRead, Read, Write};
use std::time::{Duration, Instant};

#[track_caller]
fn wait(what: &str, mut ready: impl FnMut() -> bool) {
    let by = Instant::now() + Duration::from_secs(30);
    while !ready() {
        assert!(Instant::now() < by, "{what} did not happen within 30 seconds");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn connect(f: &Fixture) -> resolute::cli::client::Client {
    resolute::cli::client::Client::connect(&f.home().join("resolute.sock")).unwrap()
}

fn request(c: &resolute::cli::client::Client, message: ClientMessage) -> Value {
    c.request(&message, |frame| match frame {
        ServerMessage::Reply { data } => Some(Ok(data.clone())),
        ServerMessage::Error { message } => Some(Err(message.clone())),
        _ => None,
    })
    .unwrap()
}

fn status(f: &Fixture, id: &str) -> Value {
    request(&connect(f), ClientMessage::Status { session_id: id.into() })
}

fn start(f: &Fixture, task: Option<&str>) -> String {
    request(
        &connect(f),
        ClientMessage::SessionStart {
            project_path: f.project().display().to_string(),
            model: "test/model".into(),
            detach: true,
            task: task.map(str::to_string),
            asked: Asked::default(),
            resume: None,
        },
    )["session_id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn an_unattended_session_waiting_on_a_write(tag: &str) -> (Fixture, FakeProvider, common::processes::Owned, String, String) {
    let f = Fixture::new(tag);
    let p = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"guarded.txt\",\"content\":\"written\"}"),
        Reply::text("Done."),
    ]);
    f.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[daemon]\nshutdown_grace_secs = 1\n",
        p.base_url()
    ));
    let daemon = f.start_daemon();
    let id = start(&f, Some("write the guarded file"));
    wait("the unattended session's question", || status(&f, &id)["waiting_permission"] == true);
    let call = status(&f, &id)["pending_call_id"].as_str().unwrap().to_string();
    (f, p, daemon, id, call)
}

struct Page {
    address: String,
    token: String,
}

impl Page {
    fn open(f: &Fixture) -> Page {
        if !resolute::daemon::credentials::is_set(&f.home()) { resolute::daemon::credentials::set_the_password(&f.home(), "correct horse battery").unwrap(); }
        let dashboard = request(&connect(f), ClientMessage::Dashboard);
        let (url, launch) = dashboard["url"].as_str().unwrap().split_once("#t=").unwrap();
        let address = url.strip_prefix("http://").unwrap().trim_end_matches('/').to_string();
        let mut page = Page { address, token: String::new() };
        let hello = page.post("/api/hello", json!({"launch": launch}));
        page.token = hello["token"].as_str().unwrap_or_else(|| panic!("the page was not let in: {hello}")).to_string();
        common::dashboard_password::unlock(&page.address, &page.address, &hello);
        page
    }

    fn open_as_a_browser_does(f: &Fixture, key: &str) -> Page {
        if !resolute::daemon::credentials::is_set(&f.home()) { resolute::daemon::credentials::set_the_password(&f.home(), "correct horse battery").unwrap(); }
        let dashboard = request(&connect(f), ClientMessage::Dashboard);
        let (url, launch) = dashboard["url"].as_str().unwrap().split_once("#t=").unwrap();
        let address = url.strip_prefix("http://").unwrap().trim_end_matches('/').to_string();
        let mut page = Page { address, token: String::new() };
        let hello = page.post("/api/hello", json!({"launch": launch, "sign_in_key": key, "label": "Chrome on Linux"}));
        assert!(hello["device_id"].is_string(), "the control failed: the page was not paired as a device the way a browser's first visit pairs it: {hello}");
        page.token = hello["token"].as_str().unwrap_or_else(|| panic!("the page was not let in: {hello}")).to_string();
        common::dashboard_password::unlock(&page.address, &page.address, &hello);
        page
    }

    fn stream(&self) -> Heard {
        let mut wire = std::net::TcpStream::connect(&self.address).unwrap();
        write!(wire, "GET /api/stream HTTP/1.1\r\nHost: {address}\r\nX-Resolute-Token: {token}\r\n\r\n", address = self.address, token = self.token).unwrap();
        let mut reader = std::io::BufReader::new(wire);
        let mut header = String::new();
        while !header.ends_with("\r\n\r\n") {
            assert_ne!(reader.read_line(&mut header).unwrap(), 0, "the page's stream closed before its header ended: {header}");
        }
        assert!(header.starts_with("HTTP/1.1 200"), "the page's stream was refused: {header}");
        Heard::from(reader)
    }

    fn post(&self, route: &str, request: Value) -> Value {
        let body = request.to_string();
        let mut wire = std::net::TcpStream::connect(&self.address).unwrap();
        wire.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        write!(
            wire,
            "POST {route} HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\nX-Resolute-Token: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len(),
            address = self.address,
            token = self.token,
        )
        .unwrap();
        let mut answer = String::new();
        wire.read_to_string(&mut answer).unwrap();
        let (_, body) = answer.split_once("\r\n\r\n").unwrap();
        serde_json::from_str(body).unwrap_or_else(|_| panic!("the page got an answer it cannot read: {answer}"))
    }

    fn said(&self, request: Value) -> Value {
        let answer = self.post("/api/call", request);
        answer["messages"].as_array().and_then(|frames| frames.iter().find(|frame| frame["type"] == "reply" || frame["type"] == "error")).cloned().unwrap_or(answer)
    }

    fn waiting(&self) -> Value {
        self.said(json!({"type": "waiting"}))
    }
}

#[derive(Clone)]
struct Heard(std::sync::Arc<std::sync::Mutex<Vec<Value>>>);

impl Heard {
    fn from(reader: impl BufRead + Send + 'static) -> Heard {
        let heard = Heard(Default::default());
        let held = heard.0.clone();
        std::thread::spawn(move || {
            for line in reader.lines() {
                let Ok(line) = line else { return };
                if let Ok(frame) = serde_json::from_str::<Value>(line.trim()) {
                    held.lock().unwrap().push(frame);
                }
            }
        });
        heard
    }

    fn of(&self, kind: &str) -> Vec<Value> {
        self.0.lock().unwrap().iter().filter(|frame| frame["type"] == kind).cloned().collect()
    }
}

fn a_terminal_holding(f: &Fixture, id: &str) -> (std::os::unix::net::UnixStream, Heard) {
    let wire = std::os::unix::net::UnixStream::connect(f.home().join("resolute.sock")).unwrap();
    let heard = Heard::from(std::io::BufReader::new(wire.try_clone().unwrap()));
    writeln!(&wire, "{}", json!({"type": "session.attach", "session_id": id, "view": "rendered", "cols": 100, "rows": 30})).unwrap();
    wait("the terminal to attach", || heard.of("attached").iter().any(|frame| frame["role"] == "interactive"));
    (wire, heard)
}

fn names(waiting: &Value, id: &str, call: &str) -> bool {
    waiting["data"]["waiting"].as_array().is_some_and(|items| {
        items.iter().any(|item| item["kind"] == "permission" && item["session_id"] == id && item["request"]["call_id"] == call && item["request"]["type"] == "perm.request")
    })
}

#[test]
fn a_page_that_opens_is_shown_a_question_asked_while_nothing_was_attached_and_answers_it_there() {
    let (f, _p, _daemon, id, call) = an_unattended_session_waiting_on_a_write("waits-page");
    let page = Page::open(&f);
    let waiting = page.waiting();
    assert!(names(&waiting, &id, &call), "a page that opened after the session asked, with nothing attached to it, was not shown the question: {waiting}");
    let watcher = connect(&f);
    watcher
        .request(&ClientMessage::SessionAttach { session_id: id.clone(), view: View::Rendered, cols: 80, rows: 24 }, |frame| match frame {
            ServerMessage::Attached { .. } => Some(Ok(())),
            _ => None,
        })
        .unwrap();
    let attended = page.waiting();
    assert!(!names(&attended, &id, &call), "a question in a session a terminal is attached to was listed as waiting for someone: {attended}");
    drop(watcher);
    wait("the terminal leaving", || status(&f, &id)["clients"] == 0);
    assert!(names(&page.waiting(), &id, &call), "the control failed: the question was not listed again once the terminal left");
    let opened = page.said(json!({"type": "session.attach", "session_id": id, "view": "events", "cols": 80, "rows": 24}));
    assert_ne!(opened["type"], "error", "the page could not open the session its question came from: {opened}");
    let decided = page.said(json!({"type": "perm.decide", "session_id": id, "call_id": call, "answer": "deny"}));
    assert_eq!(decided["type"], "reply", "the question shown to the page could not be answered from it: {decided}");
    wait("the turn the answer let go on ending", || status(&f, &id)["input_waiting"] == true);
    assert!(!f.project().join("guarded.txt").exists(), "the denied write ran");
    assert!(!names(&page.waiting(), &id, &call), "an answered question is still listed as waiting");
}

#[test]
fn an_approved_device_watching_the_session_can_answer_its_pending_question() {
    let (f, _p, _daemon, id, call) = an_unattended_session_waiting_on_a_write("waits-read-device");
    let page = Page::open(&f);
    let (pairing, code) = resolute::daemon::devices::ask_to_pair(&f.home(), "Tablet", "10.0.0.9").unwrap();
    let approved = f.cli(&["devices", "approve", &code]);
    assert!(approved.ok, "the device was not paired at read:\n{}", approved.all());
    let unsigned = Page { address: page.address.clone(), token: String::new() };
    let after = unsigned.post("/api/pair/wait", json!({"pairing": pairing}));
    let secret = after["device"].as_str().unwrap_or_else(|| panic!("no device secret: {after}")).to_string();
    let signed = unsigned.post("/api/hello", json!({"device": secret}));
    common::dashboard_password::unlock(&unsigned.address, &unsigned.address, &signed);
    let device = Page { address: page.address.clone(), token: signed["token"].as_str().unwrap_or_else(|| panic!("the device was not let in: {signed}")).to_string() };
    let watching = device.said(json!({"type": "session.attach", "session_id": id, "view": "events", "cols": 80, "rows": 24}));
    assert_ne!(watching["type"], "error", "the control failed: the device at read could not watch the session: {watching}");
    wait("the device watching", || status(&f, &id)["clients"] == 1);
    let decided = device.said(json!({"type":"perm.decide", "session_id":id, "call_id":call, "answer":"once"}));
    assert_ne!(decided["type"], "error", "the approved browser could not answer its pending question: {decided}");
    wait("the approved call to finish", || status(&f, &id)["input_waiting"] == true);
    assert!(f.project().join("guarded.txt").exists(), "the approved write did not run");
}

#[test]
fn a_terminal_that_attaches_is_told_of_a_question_waiting_in_another_session() {
    let (f, _p, _daemon, id, call) = an_unattended_session_waiting_on_a_write("waits-terminal");
    let other = start(&f, None);
    let attached = f.cli_stdin(&["attach", ANSWERS_ON_STDIN, &other], "");
    let said = format!("{}{}", attached.stdout, attached.stderr);
    assert!(said.contains(&format!("Session {id} is waiting for an answer")), "a terminal that attached to another session was not told of the question waiting with nothing attached:\n{said}");
    assert!(said.contains(&format!("resolute session approve {id} <yes|no|session|always|folder> --call {call}")), "the terminal was not told how to answer it from there:\n{said}");
    let answered = f.cli(&["session", "approve", &id, "no", "--call", &call]);
    assert!(answered.ok, "the command the terminal was given does not answer the question:\n{}", answered.all());
    wait("the turn the answer let go on ending", || status(&f, &id)["input_waiting"] == true);
    assert!(!f.project().join("guarded.txt").exists(), "the denied write ran");
}

#[test]
fn a_page_watching_a_session_a_terminal_holds_is_asked_and_its_answer_settles_it_at_the_terminal() {
    let f = Fixture::new("watching-page-asked");
    let p = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"guarded.txt\",\"content\":\"written\"}"),
        Reply::text("Done."),
    ]);
    f.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[daemon]\nshutdown_grace_secs = 1\n",
        p.base_url()
    ));
    let _daemon = f.start_daemon();
    let id = start(&f, None);
    let (terminal, at_the_terminal) = a_terminal_holding(&f, &id);
    let page = Page::open_as_a_browser_does(&f, &"5a".repeat(32));
    let on_the_page = page.stream();
    let watching = page.said(json!({"type": "session.attach", "session_id": id, "view": "events", "cols": 80, "rows": 24}));
    assert_ne!(watching["type"], "error", "the page could not watch the session: {watching}");
    wait("the page to watch", || on_the_page.of("attached").iter().any(|frame| frame["role"] == "read_only"));
    writeln!(&terminal, "{}", json!({"type": "input", "session_id": id, "text": "write the guarded file"})).unwrap();
    wait("the terminal to be asked", || !at_the_terminal.of("perm.request").is_empty());
    let asked = at_the_terminal.of("perm.request")[0]["call_id"].as_str().unwrap().to_string();
    let by = Instant::now() + Duration::from_secs(5);
    while on_the_page.of("perm.request").is_empty() && Instant::now() < by {
        std::thread::sleep(Duration::from_millis(50));
    }
    let shown = on_the_page.of("perm.request");
    assert!(shown.iter().any(|frame| frame["call_id"] == asked.as_str()), "a page watching a session a terminal holds was never shown its question, though the manual says a watching page can answer it; the page heard: {:?}", on_the_page.of("event").len());
    let decided = page.said(json!({"type": "perm.decide", "session_id": id, "call_id": asked, "answer": "once"}));
    assert_eq!(decided["type"], "reply", "the page could not answer the question it was shown: {decided}");
    wait("the terminal to be told the page answered", || at_the_terminal.of("perm.resolved").iter().any(|frame| frame["call_id"] == asked.as_str()));
    wait("the allowed write", || f.project().join("guarded.txt").exists());
    eprintln!("a terminal held the session; the watching page was asked, answered, and the terminal was told: {}", at_the_terminal.of("perm.resolved")[0]);
}

#[test]
fn a_page_that_answers_a_question_is_told_once_that_it_was_settled() {
    let f = Fixture::new("settled-once");
    let p = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"guarded.txt\",\"content\":\"written\"}"),
        Reply::text("Done."),
    ]);
    f.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[daemon]\nshutdown_grace_secs = 1\n",
        p.base_url()
    ));
    let _daemon = f.start_daemon();
    let page = Page::open_as_a_browser_does(&f, &"6b".repeat(32));
    let on_the_page = page.stream();
    let id = start(&f, None);
    let opened = page.said(json!({"type": "session.attach", "session_id": id, "view": "events", "cols": 80, "rows": 24}));
    assert_ne!(opened["type"], "error", "the page could not open the session: {opened}");
    wait("the page to hold the session", || on_the_page.of("attached").iter().any(|frame| frame["role"] == "interactive"));
    let typed = page.said(json!({"type": "input", "session_id": id, "text": "write the guarded file"}));
    assert_ne!(typed["type"], "error", "the page holding the session could not give it work: {typed}");
    wait("the page to be shown the question", || !on_the_page.of("perm.request").is_empty());
    let asked = on_the_page.of("perm.request")[0]["call_id"].as_str().unwrap().to_string();
    let decided = page.said(json!({"type": "perm.decide", "session_id": id, "call_id": asked, "answer": "deny"}));
    assert_eq!(decided["type"], "reply", "{decided}");
    wait("the page to be told it was settled", || !on_the_page.of("perm.resolved").is_empty());
    wait("the turn the answer let go on ending", || status(&f, &id)["input_waiting"] == true);
    std::thread::sleep(Duration::from_millis(500));
    let told = on_the_page.of("perm.resolved");
    assert_eq!(told.len(), 1, "the page was told {} times that one question was settled, so it drew its own answer as settled by another client: {told:?}", told.len());
}

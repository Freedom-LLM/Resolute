mod common;

use common::{ANSWERS_ON_STDIN, FakeProvider, Fixture, Reply};
use resolute::daemon::protocol::{Asked, ClientMessage, ServerMessage};
use resolute::storage::{Layout, perms::Policy};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::time::Duration;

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

    fn at_read(f: &Fixture, page: &Page) -> Page {
        let (pairing, code) = resolute::daemon::devices::ask_to_pair(&f.home(), "Tablet", "192.0.2.9").unwrap();
        let approved = f.cli(&["devices", "approve", &code]);
        assert!(approved.ok, "the device was not paired at read:\n{}", approved.all());
        let unsigned = Page { address: page.address.clone(), token: String::new() };
        let after = unsigned.post("/api/pair/wait", json!({"pairing": pairing}));
        let secret = after["device"].as_str().unwrap_or_else(|| panic!("no device secret: {after}")).to_string();
        let signed = unsigned.post("/api/hello", json!({"device": secret}));
        common::dashboard_password::unlock(&page.address, &page.address, &signed);
        Page { address: page.address.clone(), token: signed["token"].as_str().unwrap_or_else(|| panic!("the device was not let in: {signed}")).to_string() }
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
}

fn a_daemon_with_a_session(tag: &str) -> (Fixture, FakeProvider, common::processes::Owned, String) {
    let f = Fixture::new(tag);
    let p = FakeProvider::start(vec![Reply::text("Done.")]);
    f.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[daemon]\nshutdown_grace_secs = 1\n",
        p.base_url()
    ));
    let daemon = f.start_daemon();
    let id = request(
        &connect(&f),
        ClientMessage::SessionStart {
            project_path: f.project().display().to_string(),
            model: "test/model".into(),
            detach: true,
            task: None,
            asked: Asked::default(),
            resume: None,
        },
    )["session_id"]
        .as_str()
        .unwrap()
        .to_string();
    (f, p, daemon, id)
}

fn a_canary_that_chirped(f: &Fixture, id: &str, session: &str, job: &str) -> String {
    let layout = Layout::at(f.home());
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let at = resolute::events::clock::now_iso8601();
    let canary = resolute::tools::canary::state::Canary::from_value(&json!({
        "canary_id": id,
        "name": job,
        "session": session,
        "project": f.project().display().to_string(),
        "target_type": "job",
        "target": job,
        "interval_sec": 3600,
        "metrics": [],
        "alert_conditions": ["runtime_over=60"],
        "completion_criteria": ["process_exit"],
        "status": "active",
        "created_at": at,
        "created_unix": now,
        "cursor": {"last_check_unix": now},
    }))
    .unwrap();
    resolute::tools::canary::state::save(&layout, Policy::default(), &canary).unwrap();
    resolute::tools::canary::state::append_report(
        &layout,
        Policy::default(),
        id,
        &json!({"ts": at, "metrics": {"runtime_sec": 75}, "alerts": [{"alert": "runtime_over", "alert_value": "runtime_sec=75"}]}),
    )
    .unwrap();
    at
}

fn the_alert_in(waiting: &Value, canary: &str) -> Option<Value> {
    waiting["data"]["waiting"].as_array()?.iter().find(|item| item["kind"] == "canary" && item["canary_id"] == canary).cloned()
}

#[test]
fn a_page_that_opens_is_shown_a_canary_alert_waiting_for_the_owner_until_it_is_seen() {
    let (f, _p, _daemon, session) = a_daemon_with_a_session("canary-waits-page");
    let at = a_canary_that_chirped(&f, "c_watched", &session, "j_train");
    let page = Page::open(&f);
    let waiting = page.said(json!({"type": "waiting"}));
    let alert = the_alert_in(&waiting, "c_watched").unwrap_or_else(|| panic!("a page that opened after a canary chirped was not shown the alert: {waiting}"));
    assert_eq!(alert["session_id"], json!(session), "{alert}");
    assert_eq!(alert["job"], "j_train", "{alert}");
    assert_eq!(alert["alert"], "runtime_over", "{alert}");
    assert_eq!(alert["at"], json!(at), "{alert}");
    assert!(alert["what_to_do"].as_str().is_some_and(|said| said.contains("Canaries")), "the alert does not say what to do about it: {alert}");
    let unsaid = page.said(json!({"type": "canary.act", "canary_id": "c_watched", "action": "seen"}));
    assert_eq!(unsaid["type"], "error", "alerts were marked seen without saying which alert the owner was shown: {unsaid}");
    let seen = page.said(json!({"type": "canary.act", "canary_id": "c_watched", "action": "seen", "through": at}));
    assert_eq!(seen["type"], "reply", "the owner could not mark the alert seen: {seen}");
    let after = page.said(json!({"type": "waiting"}));
    assert!(the_alert_in(&after, "c_watched").is_none(), "an alert the owner has seen is still waiting for them: {after}");
}

#[test]
fn a_terminal_that_attaches_is_told_what_a_canary_said() {
    let (f, _p, _daemon, session) = a_daemon_with_a_session("canary-waits-terminal");
    a_canary_that_chirped(&f, "c_told", &session, "j_build");
    let attached = f.cli_stdin(&["attach", ANSWERS_ON_STDIN, &session], "");
    let said = format!("{}{}", attached.stdout, attached.stderr);
    assert!(said.contains("Canary `j_build`") && said.contains("runtime_over") && said.contains(&session), "a terminal that attached was not told what the canary said, for which job and session:\n{said}");
    assert!(said.contains("Canaries"), "the terminal was not told what to do about the alert:\n{said}");
    let at = said.split("resolute canary seen c_told --through ").nth(1).and_then(|rest| rest.split('`').next()).unwrap_or_else(|| panic!("the terminal was not told how to mark the alert seen from there:\n{said}")).to_string();
    let marked = f.cli(&["canary", "seen", "c_told", "--through", &at]);
    assert!(marked.ok, "the command the terminal was given does not mark the alert seen:\n{}", marked.all());
    let again = f.cli_stdin(&["attach", ANSWERS_ON_STDIN, &session], "");
    assert!(!format!("{}{}", again.stdout, again.stderr).contains("Canary `j_build`"), "an alert marked seen from the terminal is told again at the next attach");
}

#[test]
fn marking_seen_keeps_an_alert_that_came_after_the_one_the_owner_was_shown() {
    let (f, _p, _daemon, session) = a_daemon_with_a_session("canary-seen-later");
    let shown = a_canary_that_chirped(&f, "c_twice", &session, "j_twice");
    let page = Page::open(&f);
    assert!(the_alert_in(&page.said(json!({"type": "waiting"})), "c_twice").is_some(), "the control failed: the first alert was not shown");
    std::thread::sleep(Duration::from_millis(1100));
    resolute::tools::canary::state::append_report(
        &Layout::at(f.home()),
        Policy::default(),
        "c_twice",
        &json!({"ts": resolute::events::clock::now_iso8601(), "metrics": {"runtime_sec": 140}, "alerts": [{"alert": "runtime_over", "alert_value": "runtime_sec=140"}]}),
    )
    .unwrap();
    let seen = page.said(json!({"type": "canary.act", "canary_id": "c_twice", "action": "seen", "through": shown}));
    assert_eq!(seen["type"], "reply", "{seen}");
    let after = page.said(json!({"type": "waiting"}));
    let still = the_alert_in(&after, "c_twice").unwrap_or_else(|| panic!("an alert that came after the one the owner was shown was swallowed by marking the first seen: {after}"));
    assert_eq!(still["alert_value"], "runtime_sec=140", "{still}");
}

#[test]
fn stopping_a_canary_by_id_never_stops_a_namesake() {
    let (f, _p, _daemon, session) = a_daemon_with_a_session("canary-namesake");
    a_canary_that_chirped(&f, "c_done", &session, "build");
    a_canary_that_chirped(&f, "c_running", &session, "build");
    let layout = Layout::at(f.home());
    let mut done = resolute::tools::canary::state::load(&layout, "c_done").unwrap();
    done.status = resolute::tools::canary::state::COMPLETE.to_string();
    resolute::tools::canary::state::save(&layout, Policy::default(), &done).unwrap();
    let page = Page::open(&f);
    let refused = page.said(json!({"type": "canary.act", "canary_id": "c_done", "action": "stop"}));
    assert_eq!(refused["type"], "error", "stopping a canary that is not watching was reported as done: {refused}");
    let namesake = resolute::tools::canary::state::load(&layout, "c_running").unwrap();
    assert!(namesake.active(), "stopping one canary stopped another of the same name");
}

#[test]
fn the_canaries_view_lists_each_canary_with_its_rules_last_sample_alerts_and_state() {
    let (f, _p, _daemon, session) = a_daemon_with_a_session("canary-view");
    a_canary_that_chirped(&f, "c_live", &session, "j_live");
    a_canary_that_chirped(&f, "c_left", "s_ended0000", "j_left");
    let page = Page::open(&f);
    let listed = page.said(json!({"type": "canaries"}));
    assert_eq!(listed["type"], "reply", "the page could not list the canaries: {listed}");
    let rows = listed["data"]["canaries"].as_array().cloned().unwrap_or_default();
    let row = |id: &str| rows.iter().find(|row| row["canary_id"] == id).cloned().unwrap_or_else(|| panic!("canary {id} is not listed: {listed}"));
    let live = row("c_live");
    assert_eq!(live["session_id"], json!(session), "{live}");
    assert_eq!(live["job"], "j_live", "{live}");
    assert_eq!(live["state"], "active", "{live}");
    assert!(live["rules"].as_array().is_some_and(|rules| rules.iter().any(|rule| rule == "runtime_over=60")), "the canary's rules are not shown: {live}");
    assert_eq!(live["last_sample"]["metrics"]["runtime_sec"], 75, "the canary's last sample is not shown: {live}");
    assert!(live["alerts"].as_array().is_some_and(|alerts| alerts.iter().any(|alert| alert["alert"] == "runtime_over")), "the canary's alerts are not shown: {live}");
    assert_eq!(row("c_left")["state"], "ended", "a canary of a session that has ended is not shown ended: {listed}");
}

#[test]
fn a_canary_of_a_session_detached_before_this_daemon_started_is_not_shown_ended() {
    let (f, _p, _daemon, _session) = a_daemon_with_a_session("canary-view-detached");
    let layout = Layout::at(f.home());
    let earlier = "s_detached00000000000000000000000";
    resolute::session::Meta {
        session_id: earlier.to_string(),
        state: resolute::session::State::Detached,
        project_path: f.project().display().to_string(),
        model_id: "test/model".to_string(),
        parent_session: None,
        last_seq: 0,
        log_version: resolute::session::SESSION_LOG_VERSION,
        min_reader: 1,
    }
    .write(&layout, Policy::default())
    .unwrap();
    a_canary_that_chirped(&f, "c_waiting", earlier, "j_waiting");
    let page = Page::open(&f);
    let listed = page.said(json!({"type": "canaries"}));
    let rows = listed["data"]["canaries"].as_array().cloned().unwrap_or_default();
    let waiting = rows.iter().find(|row| row["canary_id"] == "c_waiting").cloned().unwrap_or_else(|| panic!("the canary is not listed: {listed}"));
    assert_eq!(
        waiting["state"], "active",
        "a canary of a session that is detached and can be resumed was shown ended, though it still watches and wakes that session: {waiting}"
    );
}

#[test]
fn stopping_a_canary_needs_its_session_open_and_stopping_its_job_needs_the_job_here() {
    let (f, _p, _daemon, session) = a_daemon_with_a_session("canary-stop");
    a_canary_that_chirped(&f, "c_stop", &session, "j_stop");
    let page = Page::open(&f);
    let device = Page::at_read(&f, &page);
    let refused = device.said(json!({"type": "canary.act", "canary_id": "c_stop", "action": "stop"}));
    assert_eq!(refused["message"].as_str(), Some(resolute::daemon::conn::NOT_WATCHING), "an approved browser acted without watching the session: {refused}");
    let unwatched = page.said(json!({"type": "canary.act", "canary_id": "c_stop", "action": "stop"}));
    assert_eq!(unwatched["message"].as_str(), Some(resolute::daemon::conn::NOT_WATCHING), "a page not watching the canary's session stopped it: {unwatched}");
    let watched = page.said(json!({"type": "session.attach", "session_id": session, "view": "events"}));
    assert_ne!(watched["type"], "error", "the control failed: the owner's page could not watch the session: {watched}");
    let missing = page.said(json!({"type": "canary.act", "canary_id": "c_stop", "action": "stop_job"}));
    assert_eq!(missing["type"], "error", "stopping a job this daemon does not hold was reported as done: {missing}");
    let still = resolute::tools::canary::state::load(&Layout::at(f.home()), "c_stop").unwrap();
    assert!(still.active(), "the control failed: a refused stop changed the canary");
    let stopped = page.said(json!({"type": "canary.act", "canary_id": "c_stop", "action": "stop"}));
    assert_eq!(stopped["type"], "reply", "the owner could not stop the canary: {stopped}");
    let after = resolute::tools::canary::state::load(&Layout::at(f.home()), "c_stop").unwrap();
    assert!(!after.active() && after.killed_by.as_deref() == Some("operator"), "the canary the owner stopped is still watching: {:?}", after.status);
}

#[test]
fn the_page_shows_the_canaries_and_the_alerts_waiting_and_acts_only_at_write() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    let held = common::processes::Owned::adopt(
        std::process::Command::new("timeout")
            .args(["--kill-after=2", "120", "node", "dashboard/tests/canaries.cjs"])
            .current_dir(root)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the canaries harness starts"),
    );
    let output = held.output().expect("the canaries harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(), "{said}");
    assert_eq!(said.matches("PASS ").count(), 7, "the harness passed without saying what it measured: {said}");
    for line in said.lines().filter_map(|line| line.strip_prefix("SENT ")) {
        resolute::daemon::protocol::ClientMessage::parse(line).unwrap_or_else(|why| panic!("the page sent {line} and the daemon cannot read it: {why}"));
    }
}

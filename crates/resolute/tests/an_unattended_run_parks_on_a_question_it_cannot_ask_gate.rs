mod common;

use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

use common::{FakeProvider, Fixture, Reply};

fn a_cron_far_from_now() -> String {
    let hour = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() / 3600 + 12) % 24;
    format!("0 {hour} * * *")
}

fn ask(socket: &std::path::Path, message: serde_json::Value) -> serde_json::Value {
    let stream = std::os::unix::net::UnixStream::connect(socket).expect("the daemon socket");
    stream.set_read_timeout(Some(Duration::from_secs(40))).unwrap();
    (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    for line in BufReader::new(&stream).lines() {
        let frame: serde_json::Value = serde_json::from_str(&line.expect("a frame")).expect("json");
        if frame["type"] == "reply" || frame["type"] == "error" {
            return frame;
        }
    }
    panic!("the daemon closed without answering {message}");
}

fn run_once(fixture: &Fixture, name: &str) -> String {
    let socket = fixture.home().join("resolute.sock");
    let created = ask(
        &socket,
        serde_json::json!({"type": "store", "store": "automations", "action": "create", "args": {
            "name": name, "cron": a_cron_far_from_now(), "instructions": "write the marker file", "delivery": "dashboard"
        }}),
    );
    let id = created["data"]["id"].as_i64().or_else(|| created["data"]["automation"]["id"].as_i64()).expect("an automation id");
    let fired = ask(&socket, serde_json::json!({"type": "automation.test", "id": id}));
    assert_eq!(fired["data"]["refused"], false, "the control failed: the run did not start: {fired}");
    let outcome = fired["data"]["outcome"].as_str().unwrap_or_default().to_string();
    outcome.split_whitespace().find(|word| word.starts_with("s_")).expect("the session the run opened").to_string()
}

fn the_run_line(fixture: &Fixture, session: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        let runs = fixture.cli(&["automations", "runs"]).all();
        if let Some(line) = runs.lines().find(|line| line.contains(session) && !line.contains(" started ")) {
            return line.to_string();
        }
        assert!(Instant::now() < deadline, "the run never settled:\n{runs}\n{}\n{}", fixture.cli(&["daemon", "status"]).all(), fixture.cli(&["log", session]).all());
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[test]
fn a_run_without_a_client_waits_for_an_attached_answer_and_delivers() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\":\"echo parked > not-covered.txt\"}"),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("automation-parks");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let session = run_once(&fixture, "uncovered");
    let deadline=Instant::now()+Duration::from_secs(20);
    loop {
        let row=ask(&fixture.home().join("resolute.sock"),serde_json::json!({"type":"status","session_id":session}));
        assert_ne!(row["type"],"error","the automation ended instead of waiting: {row}");
        if row["data"]["waiting_permission"]==true { break; }
        assert!(Instant::now()<deadline,"the automation never asked: {row}");
        std::thread::sleep(Duration::from_millis(25));
    }
    std::thread::sleep(Duration::from_millis(300));
    assert!(!fixture.project().join("not-covered.txt").exists());
    let held=fixture.cli(&["automations","runs"]).all();
    assert!(held.contains("started") && held.contains(&session),"the waiting automation released its slot: {held}");
    let sessions=fixture.cli(&["sessions"]).all();
    assert!(sessions.contains(&session) && sessions.contains("waiting_permission"),"the waiting automation was not listed: {sessions}");
    let answer=fixture.cli_stdin(&["attach",common::ANSWERS_ON_STDIN,&session],"y\n");
    assert!(answer.ok,"{}{}",answer.stdout,answer.stderr);
    assert!(fixture.project().join("not-covered.txt").exists(),"the permission answer did not resume the automation");
    let line=the_run_line(&fixture,&session);
    assert!(line.contains("delivered"),"the answered automation was not delivered: {line}");
}

#[test]
fn a_run_a_standing_grant_covers_runs_unattended_and_delivers() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\":\"echo covered > covered.txt\"}"),
        Reply::text("Written."),
    ]);
    let fixture = Fixture::new("automation-covered");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let session = run_once(&fixture, "covered");
    let line = the_run_line(&fixture, &session);
    println!("run: {line}");
    assert!(fixture.project().join("covered.txt").exists(), "the control failed: the covered write did not run");
    assert!(line.contains("delivered"), "the control failed: a covered run did not deliver: {line}");
    let ended = std::fs::read_to_string(fixture.home().join("sessions").join(&session).join("events.jsonl")).unwrap();
    let completed = ended
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|e| e["type"] == "session_state_change" && e["payload"]["to_state"] == "completed")
        .unwrap_or_else(|| panic!("the covered run's session did not end completed:\n{ended}"));
    assert_eq!(
        completed["payload"]["reason"], "task_complete",
        "an unattended run that finished its work is logged as ended by an operator nobody was: {completed}"
    );
}


#[test]
fn control_the_operators_minute_window_parks_an_unanswered_automation() {
    let fixture=Fixture::new("automation-minute-control");
    let provider=FakeProvider::start(vec![Reply::tool("Write","{\"path\":\"unanswered.txt\",\"content\":\"must not run\"}"),Reply::text("No permission answer.")]);
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[daemon]\nshutdown_grace_secs = 1\n[limits]\nquestion_timeout_minutes = 1\n",provider.base_url()));
    let _daemon=fixture.start_daemon();let session=run_once(&fixture,"minute window");let started=Instant::now();
    loop {
        let lines=fixture.cli(&["automations","runs"]).all();
        if let Some(line)=lines.lines().find(|line|line.contains(&session)&&!line.contains(" started ")) {
            assert!(started.elapsed()>=Duration::from_secs(55),"the window lapsed early: {line}");
            assert!(line.contains("parked"),"the unanswered automation was not parked: {line}");break;
        }
        assert!(started.elapsed()<Duration::from_secs(90),"the minute window did not settle its automation: {lines}");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!fixture.project().join("unanswered.txt").exists());
}

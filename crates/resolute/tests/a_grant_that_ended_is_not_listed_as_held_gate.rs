mod common;

use common::{FakeProvider, Fixture, Reply};
use std::io::{BufRead, BufReader, Write};

struct Watching {
    stream: std::os::unix::net::UnixStream,
    lines: std::io::Lines<BufReader<std::os::unix::net::UnixStream>>,
    session: String,
}

impl Watching {
    fn open(fixture: &Fixture) -> Watching {
        let run = fixture.cli(&["run", "--detach", "--no-setup"]);
        let session = run
            .stdout
            .split_whitespace()
            .find(|word| word.starts_with("s_"))
            .unwrap_or_else(|| panic!("run --detach named no session: {}", run.all()))
            .to_string();
        let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
        stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
        let lines = BufReader::new(stream.try_clone().expect("a second handle")).lines();
        let mut watching = Watching { stream, lines, session };
        watching.send(serde_json::json!({"type": "session.attach", "view": "events"}));
        watching
    }

    fn send(&mut self, mut message: serde_json::Value) {
        message["session_id"] = serde_json::Value::from(self.session.clone());
        self.stream.write_all(format!("{message}\n").as_bytes()).unwrap();
    }

    fn until(&mut self, wanted: &dyn Fn(&serde_json::Value) -> bool) -> serde_json::Value {
        for line in self.lines.by_ref() {
            let Ok(line) = line else { break };
            let frame: serde_json::Value = serde_json::from_str(&line).unwrap_or(serde_json::Value::Null);
            if wanted(&frame) {
                return frame;
            }
        }
        serde_json::Value::Null
    }

    fn a_write_granted_for_the_session(&mut self) {
        self.send(serde_json::json!({"type": "input", "text": "Write the file."}));
        let asked = self.until(&|frame| frame["type"] == "perm.request");
        assert!(!asked.is_null(), "the session never asked about the write, so nothing is measured");
        self.send(serde_json::json!({"type": "perm.decide", "call_id": asked["call_id"], "answer": "s"}));
        let written = self.until(&|frame| frame["type"] == "event" && frame.to_string().contains("Written."));
        assert!(!written.is_null(), "the session never finished the turn that wrote the file");
    }

    fn held(&mut self) -> Vec<serde_json::Value> {
        self.send(serde_json::json!({"type": "session.grants"}));
        let answered = self.until(&|frame| frame["type"] == "reply" || frame["type"] == "error");
        assert_eq!(answered["type"], "reply", "the grants were not listed: {answered}");
        answered["data"]["grants"].as_array().cloned().unwrap_or_default()
    }
}

fn daemon_for(tag: &str) -> (Fixture, FakeProvider, common::processes::Owned) {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", &serde_json::json!({"path": "one.txt", "content": "one"}).to_string()),
        Reply::text("Written."),
    ]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let daemon = fixture.start_daemon();
    (fixture, provider, daemon)
}

#[test]
fn a_grant_revoked_from_a_page_leaves_the_list_of_what_the_session_holds() {
    let (fixture, _provider, _daemon) = daemon_for("revoked-listed");
    let mut page = Watching::open(&fixture);
    page.a_write_granted_for_the_session();
    let before = page.held();
    assert_eq!(before.len(), 1, "the control failed: the session grant was not listed: {before:?}");
    let id = before[0]["id"].to_string();
    page.send(serde_json::json!({"type": "grant.revoke", "grant_id": id}));
    let revoked = page.until(&|frame| frame["type"] == "reply" || frame["type"] == "error");
    assert_eq!(revoked["type"], "reply", "the revoke was refused: {revoked}");
    let after = page.held();
    let _ = fixture.cli(&["daemon", "stop"]);
    assert!(after.is_empty(), "a grant revoked a moment ago is still listed as held: {after:?}");
}

#[test]
fn clear_records_the_end_of_every_session_grant_it_drops() {
    let (fixture, _provider, _daemon) = daemon_for("cleared-listed");
    let mut page = Watching::open(&fixture);
    page.a_write_granted_for_the_session();
    let before = page.held();
    assert_eq!(before.len(), 1, "the control failed: the session grant was not listed: {before:?}");
    page.send(serde_json::json!({"type": "input", "text": "/clear"}));
    let cleared = page.until(&|frame| frame["type"] == "said" && frame["text"].as_str().is_some_and(|text| text.contains("Cleared")));
    assert!(!cleared.is_null(), "/clear never answered");
    let after = page.held();
    let log = common::reads::must_read(&fixture.home().join("sessions").join(&page.session).join("events.jsonl"));
    let _ = fixture.cli(&["daemon", "stop"]);
    assert!(after.is_empty(), "/clear dropped the session grants, yet they are listed as held: {after:?}");
    assert!(
        log.lines().any(|line| line.contains("\"grant_revoked\"") && line.contains(&format!("\"grant_id\":\"{}\"", before[0]["id"]))),
        "/clear dropped a session grant and the log does not say so:\n{log}"
    );
}

#[test]
fn a_resume_records_the_end_of_the_session_grants_it_does_not_carry() {
    let (fixture, _provider, daemon) = daemon_for("resumed-listed");
    let mut page = Watching::open(&fixture);
    page.a_write_granted_for_the_session();
    let before = page.held();
    assert_eq!(before.len(), 1, "the control failed: the session grant was not listed: {before:?}");
    let session = page.session.clone();
    drop(page);
    let _ = fixture.cli(&["daemon", "stop"]);
    drop(daemon);
    let resumed = fixture.cli(&["resume", &session, "--no-setup"]);
    let listed = fixture.cli(&["grants", "list", &session]);
    let log = common::reads::must_read(&fixture.home().join("sessions").join(&session).join("events.jsonl"));
    let id = before[0]["id"].to_string();
    assert!(
        log.lines().any(|line| line.contains("\"grant_revoked\"") && line.contains(&format!("\"grant_id\":\"{id}\""))),
        "a resume dropped a session grant and the log does not say so:\n{}\n{log}",
        resumed.all()
    );
    assert!(
        resumed.all().contains("do not carry over a resume"),
        "the operator was not told which grants a resume did not carry:\n{}",
        resumed.all()
    );
    assert!(
        listed.all().contains("has no recorded session grants"),
        "a grant a resume dropped is still listed as held:\n{}",
        listed.all()
    );
}

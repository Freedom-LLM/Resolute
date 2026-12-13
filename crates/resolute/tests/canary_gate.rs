#[path = "common/reads.rs"]
mod reads;

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use resolute::storage::Layout;
use resolute::storage::perms::Policy;
use resolute::tools::canary::{actions, state};

#[path = "common/processes.rs"]
mod process_guard;
use process_guard::Owned;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-canary-gate-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
        std::fs::write(
            root.join("home/config.toml"),
            "[daemon]\nshutdown_grace_secs = 1\n",
        )
        .unwrap();
        Fixture { root }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    fn layout(&self) -> Layout {
        Layout::at(self.home())
    }

    fn socket(&self) -> PathBuf {
        self.home().join("resolute.sock")
    }

    fn cli(&self, args: &[&str]) -> (String, bool) {
        let out = Command::new(BIN)
            .args(args)
            .current_dir(self.project())
            .env("RESOLUTE_HOME", self.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
            .expect("the binary did not run");
        (
            String::from_utf8_lossy(&out.stdout).into_owned(),
            out.status.success(),
        )
    }

    fn start_daemon(&self) -> Owned {
        let daemon = Owned::adopt(
            Command::new(BIN)
                .args(["daemon", "start"])
                .current_dir(self.project())
                .env("RESOLUTE_HOME", self.home())
                .env("NO_COLOR", "1")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("the daemon did not start"),
        );
        wait_until(|| self.socket().exists(), "the daemon socket to appear");
        daemon
    }

    fn stop_daemon(&self, daemon: Owned) {
        daemon.stop();
    }

    fn create(&self, session: &str, args: &[(&str, Value)]) -> String {
        let map: serde_json::Map<String, Value> = args
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        resolute::session::Meta {
            session_id: session.to_string(),
            state: resolute::session::State::Running,
            project_path: self.project().display().to_string(),
            model_id: "test/model".to_string(),
            parent_session: None,
            last_seq: 0,
            log_version: resolute::session::SESSION_LOG_VERSION,
            min_reader: resolute::session::SESSION_LOG_VERSION,
        }
        .write(&self.layout(), Policy::default())
        .expect("the creating session's meta");
        let ran = actions::run(&self.layout(), Policy::default(), session, None, actions::By::Operator, &map)
            .expect("the canary was not created");
        let _ = std::fs::remove_dir_all(self.layout().session(session));
        ran.result["canary_id"].as_str().unwrap().to_string()
    }

    fn reports(&self, id: &str) -> Vec<Value> {
        let path = state::reports_path(&self.layout(), id);
        let text = reads::absent_or_read(&path);
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).expect("a report line is not JSON"))
            .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn wait_until<F: Fn() -> bool>(predicate: F, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(40);
    while Instant::now() < deadline {
        if predicate() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("timed out waiting for {what}");
}

fn spawn_target() -> Child {
    Command::new("sleep")
        .arg("120")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("could not spawn a process to watch")
}

#[test]
fn the_daemon_reports_metrics_and_fires_an_alert_when_the_condition_is_met() {
    let fixture = Fixture::new("alert");
    let mut target = spawn_target();
    let pid = target.id();

    let id = fixture.create(
        "s_gate",
        &[
            ("action", json!("create")),
            ("name", json!("process_watch")),
            ("target_type", json!("process")),
            ("target", json!(pid.to_string())),
            ("interval_sec", json!(5)),
            (
                "metrics",
                json!(["alive", "cpu_percent", "memory_mb", "runtime_sec"]),
            ),
            ("alert_conditions", json!(["process_dead"])),
            ("completion_criteria", json!(["process_exit"])),
        ],
    );

    let daemon = fixture.start_daemon();

    wait_until(
        || !fixture.reports(&id).is_empty(),
        "the daemon to take its first check",
    );
    let first = fixture.reports(&id).remove(0);
    assert_eq!(
        first["metrics"]["alive"],
        json!(true),
        "the target was running and the canary said so: {first}"
    );
    assert!(
        first["metrics"]["runtime_sec"].is_number(),
        "metrics are reported, not stubbed: {first}"
    );

    let _ = target.kill();
    let _ = target.wait();

    wait_until(
        || {
            state::load(&fixture.layout(), &id)
                .map(|c| !c.active())
                .unwrap_or(false)
        },
        "the canary to notice its target died",
    );

    let canary = state::load(&fixture.layout(), &id).expect("the canary record");
    assert_eq!(canary.status, state::COMPLETE, "the target exited");
    assert_eq!(canary.completed_by.as_deref(), Some("process_exit"));
    assert!(
        canary.checks >= 2,
        "the daemon kept checking on its own: {} checks",
        canary.checks
    );

    let queued: Vec<&str> = canary
        .pending
        .iter()
        .filter_map(|e| e["type"].as_str())
        .collect();
    assert!(
        queued.contains(&"canary_report"),
        "no report event was queued: {queued:?}"
    );
    assert!(
        queued.contains(&"canary_alert"),
        "the alert did not fire: {queued:?}"
    );
    assert!(
        queued.contains(&"canary_complete"),
        "completion was not surfaced: {queued:?}"
    );

    for event in &canary.pending {
        let payload = event["payload"].as_object().cloned().unwrap_or_default();
        let record = resolute::events::Event::new(
            0,
            "1970-01-01T00:00:00Z".to_string(),
            "s_gate".to_string(),
            event["type"].as_str().unwrap(),
            payload,
        );
        resolute::events::validate(&record)
            .unwrap_or_else(|e| panic!("{} is not a valid event: {e:?}", event["type"]));
    }

    let alert = canary
        .pending
        .iter()
        .find(|e| e["type"] == json!("canary_alert"))
        .expect("the alert");
    assert_eq!(alert["payload"]["alert"], json!("process_dead"));
    assert_eq!(alert["payload"]["canary_name"], json!("process_watch"));

    fixture.stop_daemon(daemon);
}

#[test]
fn a_canary_keeps_watching_when_its_creating_session_is_nowhere() {
    let fixture = Fixture::new("outlive");
    let log = fixture.project().join("build.log");
    std::fs::write(&log, "Document 1 complete\n").unwrap();

    let id = fixture.create(
        "s_never_existed",
        &[
            ("action", json!("create")),
            ("name", json!("build_watch")),
            ("target_type", json!("file")),
            ("target", json!(log.to_str().unwrap())),
            ("interval_sec", json!(5)),
            ("metrics", json!(["size_bytes", "pattern_count", "rate"])),
            ("extract_pattern", json!(r"Document \d+ complete")),
            ("completion_criteria", json!(["items_reached=3"])),
        ],
    );

    let daemon = fixture.start_daemon();
    wait_until(
        || !fixture.reports(&id).is_empty(),
        "the first check of a canary with no session",
    );

    std::fs::write(
        &log,
        "Document 1 complete\nDocument 2 complete\nDocument 3 complete\n",
    )
    .unwrap();

    wait_until(
        || {
            state::load(&fixture.layout(), &id)
                .map(|c| c.status == state::COMPLETE)
                .unwrap_or(false)
        },
        "the canary to reach its declared total",
    );

    let canary = state::load(&fixture.layout(), &id).expect("the record");
    assert_eq!(canary.completed_by.as_deref(), Some("items_reached"));
    assert_eq!(canary.final_metrics["pattern_count"], json!(3));

    let (out, ok) = fixture.cli(&["canary", "list", "--all"]);
    assert!(ok, "{out}");
    assert!(out.contains("build_watch"), "{out}");
    assert!(out.contains("complete"), "{out}");

    fixture.stop_daemon(daemon);
}

#[test]
fn the_operator_backstop_reaches_a_canary_no_agent_can() {
    let fixture = Fixture::new("orphan");
    let log = fixture.project().join("x.log");
    std::fs::write(&log, "x\n").unwrap();

    let id = fixture.create(
        "s_dead",
        &[
            ("action", json!("create")),
            ("name", json!("abandoned")),
            ("target_type", json!("file")),
            ("target", json!(log.to_str().unwrap())),
            ("interval_sec", json!(5)),
            ("metrics", json!(["size_bytes"])),
            ("completion_criteria", json!(["file_stalled=2"])),
        ],
    );

    let (out, ok) = fixture.cli(&["canary", "clean", "--orphaned"]);
    assert!(ok, "{out}");
    assert!(out.contains("No orphaned canaries"), "{out}");

    let daemon = fixture.start_daemon();
    wait_until(
        || {
            state::load(&fixture.layout(), &id)
                .map(|c| !c.active())
                .unwrap_or(false)
        },
        "the unchanging file to stall the canary out",
    );
    fixture.stop_daemon(daemon);

    let (out, ok) = fixture.cli(&["canary", "clean", "--orphaned"]);
    assert!(ok, "{out}");
    assert!(out.contains("abandoned"), "{out}");
    assert!(out.contains("Nothing was deleted"), "{out}");
    assert!(state::load(&fixture.layout(), &id).is_ok(), "still there");

    let (out, ok) = fixture.cli(&["canary", "clean", "--orphaned", "--yes"]);
    assert!(ok, "{out}");
    assert!(out.contains("Removed 1"), "{out}");
    assert!(state::load(&fixture.layout(), &id).is_err(), "and now gone");
}

#[test]
fn a_refused_canary_acknowledgment_is_reported_without_replaying_the_record() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new("acknowledgment");
    let layout = fixture.layout();
    let mut session = resolute::session::live::LiveSession::start(&layout, Policy::default(), 4096, fixture.project().to_str().unwrap(), "test/model", Default::default(), None, None, None, None).unwrap();
    let mut canary = state::Canary::from_value(&json!({"canary_id":"c_receipt","name":"watch","session":session.id(),"target_type":"file","target":"watched","interval_sec":5,"status":"killed","created_at":"","created_unix":1})).unwrap();
    let payload = json!({"canary_id":canary.id,"canary_name":canary.name,"killed_by":"daemon","reason":"finished"}).as_object().unwrap().clone();
    canary.pending.push(resolute::tools::canary::sample::queued("canary_killed", payload));
    state::save(&layout, Policy::default(), &canary).unwrap();
    let handed = resolute::daemon::canaries::drain_for_session(&layout, Policy::default(), session.id());
    assert_eq!(handed.len(), 1);
    let directory = state::dir(&layout, &canary.id);
    let permission = std::fs::metadata(&directory).unwrap().permissions();
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o555)).unwrap();
    let refused = session.record(&handed[0].0, handed[0].1.clone());
    std::fs::set_permissions(&directory, permission).unwrap();
    let diagnostic = refused.expect_err("a refused acknowledgment was silently accepted").to_string();
    assert!(diagnostic.contains("accepted event is still queued") && diagnostic.contains("operator repairs the canary store permissions or frees disk space") && diagnostic.contains("identity prevents a duplicate log record"), "{diagnostic}");
    assert_eq!(resolute::daemon::canaries::drain_for_session(&layout, Policy::default(), session.id()), handed);
    let accepted = || session.events().into_iter().filter(|event| event.event_type == "canary_killed").count();
    assert_eq!(accepted(), 1, "the accepted record was lost");
    session.record(&handed[0].0, handed[0].1.clone()).unwrap();
    assert!(resolute::daemon::canaries::drain_for_session(&layout, Policy::default(), session.id()).is_empty());
    assert_eq!(session.events().iter().filter(|event| event.event_type == "canary_killed").count(), 1, "retry appended a duplicate");
    let mut fresh = state::load(&layout, &canary.id).unwrap();
    let payload = json!({"canary_id":canary.id,"canary_name":canary.name,"killed_by":"daemon","reason":"ordinary"}).as_object().unwrap().clone();
    fresh.pending.push(resolute::tools::canary::sample::queued("canary_killed", payload));
    state::save(&layout, Policy::default(), &fresh).unwrap();
    let ordinary = resolute::daemon::canaries::drain_for_session(&layout, Policy::default(), session.id());
    assert_eq!(ordinary.len(), 1);
    assert_ne!(ordinary[0].1["canary_event_id"], handed[0].1["canary_event_id"]);
    session.record(&ordinary[0].0, ordinary[0].1.clone()).unwrap();
    assert!(resolute::daemon::canaries::drain_for_session(&layout, Policy::default(), session.id()).is_empty());
    assert_eq!(session.events().iter().filter(|event| event.event_type == "canary_killed").count(), 2);
}

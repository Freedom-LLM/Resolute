mod common;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;
use std::time::{Duration, Instant};
use common::{FakeProvider, Fixture, Reply};
use resolute::daemon::sessions::SessionSupervisor;
use resolute::daemon::{Daemon, DaemonSettings};
use resolute::daemon::registry::Registry;
use resolute::storage::{Layout, perms::Policy};
use serde_json::{Value, json};

struct Client {
    stream: UnixStream,
    reader: BufReader<UnixStream>,
}

impl Client {
    fn connect(path: &std::path::Path) -> Self {
        let stream = UnixStream::connect(path).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
        Self { reader: BufReader::new(stream.try_clone().unwrap()), stream }
    }
    fn send(&mut self, message: Value) {
        writeln!(self.stream, "{message}").unwrap();
        self.stream.flush().unwrap();
    }
    fn until(&mut self, predicate: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut seen = Vec::new();
        while Instant::now() < deadline {
            let mut line = String::new();
            assert!(self.reader.read_line(&mut line).unwrap_or_else(|err| panic!("The control read failed: {err}; frames: {seen:?}")) > 0, "the control socket closed before its answer");
            let frame: Value = serde_json::from_str(&line).unwrap();
            if predicate(&frame) { return frame; }
            assert_ne!(frame["type"], "error", "control request was refused: {frame}");
            if frame["type"] != "output" { seen.push(frame); }
        }
        panic!("the control socket did not answer within the bounded wait")
    }
}

impl Drop for Client {
    fn drop(&mut self) { let _ = self.stream.shutdown(std::net::Shutdown::Both); }
}

struct Hosted {
    registry: Registry,
    id: String,
}

impl Drop for Hosted {
    fn drop(&mut self) {
        let _ = self.registry.kill(&self.id, true);
        let deadline = Instant::now() + Duration::from_secs(3);
        while self.registry.active_count() != 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[test]
fn socket_revocation_is_applied_before_success_and_the_next_tool_asks_again() {
    if std::env::var_os("RESOLUTE_REVOKE_GATE_CHILD").is_none() {
        let fixture = Fixture::new("socket-revocation-home");
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "socket_revocation_is_applied_before_success_and_the_next_tool_asks_again", "--nocapture"])
            .env("RESOLUTE_REVOKE_GATE_CHILD", "1")
            .env("RESOLUTE_HOME", fixture.home())
            .stdin(std::process::Stdio::null()).output().unwrap();
        assert!(result.status.success(), "{}\n{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
        assert!(String::from_utf8_lossy(&result.stdout).contains("test result: ok. 1 passed"), "the child ran no test, so this measured nothing:\n{}", String::from_utf8_lossy(&result.stdout));
        return;
    }
    let fixture = Fixture::new("socket-revocation");
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", &json!({"path": "one.txt", "content": "one"}).to_string()),
        Reply::text("First write complete."),
        Reply::tool("Write", &json!({"path": "one.txt", "content": "two"}).to_string()),
        Reply::text("Second write complete."),
    ]);
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test-model\"\nbase_url = \"{}\"\napi_key = \"fixture-key\"\n", provider.base_url()));
    std::fs::copy(fixture.home().join("config.toml"), std::path::PathBuf::from(std::env::var_os("RESOLUTE_HOME").unwrap()).join("config.toml")).unwrap();
    let registry = Registry::new(fixture.home(), resolute::daemon::perm::Broker::new());
    let path = fixture.root.join("control.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let mut client = Client::connect(&path);
    let (accepted, _) = listener.accept().unwrap();
    let held = registry.clone();
    let mcp = Arc::new(resolute::mcp::listen::Control::new(held.clone(), Layout::at(fixture.home()), Default::default(), Policy::default()));
    let server = std::thread::spawn(move || resolute::daemon::conn::serve(accepted, held, mcp));
    client.send(json!({"type": "session.start", "project_path": fixture.project(), "model": "test-model", "detach": false}));
    let started = client.until(|v| v["type"] == "reply" && v["data"]["session_id"].is_string());
    let id = started["data"]["session_id"].as_str().unwrap().to_string();
    let hosted = Hosted { registry, id: id.clone() };
    client.send(json!({"type": "input", "session_id": id, "text": "Write the first file"}));
    let permission = client.until(|v| v["type"] == "perm.request");
    client.send(json!({"type": "perm.decide", "session_id": id, "call_id": permission["call_id"], "answer": "always"}));
    let refused = client.until(|frame| frame["type"] == "error");
    assert!(refused["message"].as_str().is_some_and(|message| message.contains("named folder")), "{refused}");
    assert!(!fixture.project().join("one.txt").exists(), "an always answer executed a non-folder question");
    client.send(json!({"type": "perm.decide", "session_id": id, "call_id": permission["call_id"], "answer": "session"}));
    let deadline = Instant::now() + Duration::from_secs(8);
    while !fixture.project().join("one.txt").exists() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(10)); }
    assert!(fixture.project().join("one.txt").exists(), "the session grant must first authorize a real write");
    client.until(|v| v["type"] == "state" && v["state"] == "waiting_user_input");
    let events = fixture.events();
    let grant = events.iter().find(|v| v["type"] == "perm_grant" && v["payload"]["decision"] == "granted_session").expect("a session grant was recorded")["seq"].as_u64().unwrap().to_string();
    client.send(json!({"type": "grant.revoke", "session_id": id, "grant_id": grant}));
    client.until(|v| v["type"] == "reply" && v["data"]["revoked"] == grant);
    assert!(fixture.events().iter().any(|v| v["type"] == "grant_revoked" && v["payload"]["grant_id"] == grant), "a revoke reply must follow the recorded removal");
    client.send(json!({"type": "input", "session_id": id, "text": "Write the second file"}));
    let next = client.until(|v| v["type"] == "perm.request");
    assert_eq!(next["tool"], "Write", "the next use of the revoked tool must ask again");
    assert_eq!(std::fs::read_to_string(fixture.project().join("one.txt")).unwrap(), "one", "the revoked grant must not authorize the next write");
    client.send(json!({"type": "perm.decide", "session_id": id, "call_id": next["call_id"], "answer": "no"}));
    drop(hosted);
    drop(client);
    server.join().unwrap();
}

fn settings(layout: &Layout) -> DaemonSettings {
    DaemonSettings {
        layout: layout.clone(), shutdown_grace_secs: 0, max_concurrent_sessions: 10,
        max_concurrent_tool_executions: 20, session_memory_budget_mb: 512, total_memory_budget_mb: 4096,
        foreground: false, log_level: resolute::daemon::log::Level::Info,
        log_lifecycle: Default::default(), perms: Policy::default(), mcp: Default::default(),
        stores: resolute::storage::stores::Roots::under_home(layout),
        config: None,
    }
}

struct Stop(Arc<Daemon>);
impl Drop for Stop { fn drop(&mut self) { self.0.request_shutdown(); } }

#[test]
fn a_missing_control_socket_is_recreated_and_an_occupied_path_is_preserved() {
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    for occupant in ["regular", "symlink", "socket", "serving"] {
        let fixture = Fixture::new(&format!("socket-{occupant}"));
        fixture.write_config("[dashboard]\nenabled = false\n");
        let layout = Layout::at(fixture.home());
        let registry = Registry::new(fixture.home(), resolute::daemon::perm::Broker::new());
        let log = Arc::new(resolute::daemon::log::DaemonLog::open(&layout.daemon_log(), false).unwrap());
        let daemon = Arc::new(Daemon::with_registry(settings(&layout), log, registry));
        let stop = Stop(daemon.clone());
        let serving = daemon.clone();
        let task = runtime.spawn(async move { serving.run().await });
        let hung = Instant::now() + Duration::from_secs(120);
        while !layout.socket().exists() && daemon.socket_checks() == 0 {
            assert!(Instant::now() < hung, "the daemon neither made its socket nor ran a socket check in 120 s");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(layout.socket().exists(), "the daemon ran a socket check without having made its socket");
        let mut held = Client::connect(&layout.socket());
        for _ in 0..2 {
            std::fs::remove_file(layout.socket()).unwrap();
            let checked_before_removal = daemon.socket_checks();
            held.send(json!({"type": "version"}));
            held.until(|v| v["type"] == "reply");
            let hung = Instant::now() + Duration::from_secs(120);
            while !layout.socket().exists() && daemon.socket_checks() < checked_before_removal + 2 {
                assert!(Instant::now() < hung, "the daemon ran no socket check in 120 s: {} since the removal", daemon.socket_checks() - checked_before_removal);
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(layout.socket().exists(), "the daemon must restore its only control path within one full socket check of its removal, without dropping its clients");
            let mut new = Client::connect(&layout.socket());
            new.send(json!({"type": "version"}));
            new.until(|v| v["type"] == "reply");
        }
        let body = std::fs::read_to_string(layout.daemon_log()).unwrap();
        assert_eq!(body.matches("Recreated missing `daemon.socket_path`").count(), 2, "each socket recreation must be logged");
        let target = fixture.root.join("operator-file");
        std::fs::write(&target, "operator content").unwrap();
        let staged = fixture.root.join("occupant");
        let stranger = match occupant {
            "regular" => { std::fs::write(&staged, "operator content").unwrap(); None }
            "symlink" => { std::os::unix::fs::symlink(&target, &staged).unwrap(); None }
            _ => Some(UnixListener::bind(&staged).unwrap()),
        };
        std::fs::rename(&staged, layout.socket()).unwrap();
        let checked_at_occupation = daemon.socket_checks();
        if occupant == "socket" { drop(stranger); }
        let hung = Instant::now() + Duration::from_secs(120);
        while !task.is_finished() && daemon.socket_checks() < checked_at_occupation + 2 {
            assert!(Instant::now() < hung, "the daemon ran no socket check in 120 s: {} since the occupation", daemon.socket_checks() - checked_at_occupation);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(task.is_finished(), "an occupied control path must stop the daemon within one full socket check of its occupation");
        runtime.block_on(task).unwrap().unwrap();
        assert!(std::fs::symlink_metadata(layout.socket()).is_ok(), "the stranger's path must survive daemon shutdown");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "operator content");
        let body = std::fs::read_to_string(layout.daemon_log()).unwrap();
        assert!(body.contains("daemon.socket_path") && body.contains("Stopping"), "the log must name the control path and the stop: {body}");
        drop(held); drop(stop);
    }
}

#[test]
fn crash_recovery_records_unknown_tool_outcomes_without_inventing_results() {
    let fixture = Fixture::new("unknown-tool-outcome");
    let layout = Layout::at(fixture.home());
    let mut session = resolute::session::live::LiveSession::start(&layout, Policy::default(), 4096, fixture.project().to_str().unwrap(), "test-model", Default::default(), None, None, None, None).unwrap();
    session.transition(resolute::session::state::State::Running, resolute::session::state::Reason::OperatorInitiated).unwrap();
    for id in ["finished", "interrupted", "also-interrupted"] {
        session.record("tool_call", json!({"tool": "Write", "call_id": id, "args": {"path": "account.txt"}, "budget_remaining": {}}).as_object().unwrap().clone()).unwrap();
        if id == "finished" {
            session.record("tool_result", json!({"tool": "Write", "call_id": id, "success": true, "result": {}, "duration_ms": 1}).as_object().unwrap().clone()).unwrap();
        }
    }
    let id = session.id().to_string();
    drop(session);
    let registry = Registry::new(fixture.home(), resolute::daemon::perm::Broker::new());
    let recovered = registry.recover_crashed();
    assert!(recovered.iter().any(|r| r.id == id));
    let events = fixture.events();
    let unknown: Vec<_> = events.iter().filter(|v| v["type"] == "error" && v["payload"]["source"] == "other" && v["payload"]["context"]["cause"] == "crash_recovery").collect();
    assert_eq!(unknown.len(), 2, "each unmatched tool call needs a distinct unknown-outcome record");
    assert_eq!(events.iter().filter(|v| v["type"] == "tool_result").count(), 1, "recovery must never synthesize a tool result");
    for event in unknown {
        let payload = &event["payload"];
        assert_eq!(payload["context"]["tool"], "Write");
        assert_eq!(payload["context"]["outcome"], "unknown");
        assert!(payload["message"].as_str().unwrap().contains("outcome is unknown"));
        let seq = payload["tool_seq"].as_u64().unwrap();
        assert!(events.iter().any(|v| v["seq"] == seq && v["type"] == "tool_call"));
        resolute::events::Event::from_json(&event.to_string()).unwrap();
    }
    assert!(registry.recover_crashed().is_empty(), "a recorded recovery must not duplicate unknown-outcome records");
}

#[test]
fn a_daemon_stop_does_not_write_down_an_answer_nobody_gave() {
    if std::env::var_os("RESOLUTE_STOP_GATE_CHILD").is_none() {
        let fixture = Fixture::new("stop-unanswered-home");
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "a_daemon_stop_does_not_write_down_an_answer_nobody_gave", "--nocapture"])
            .env("RESOLUTE_STOP_GATE_CHILD", "1")
            .env("RESOLUTE_HOME", fixture.home())
            .stdin(std::process::Stdio::null()).output().unwrap();
        assert!(result.status.success(), "{}\n{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
        assert!(String::from_utf8_lossy(&result.stdout).contains("test result: ok. 1 passed"), "the child ran no test, so this measured nothing:\n{}", String::from_utf8_lossy(&result.stdout));
        return;
    }
    let fixture = Fixture::new("stop-unanswered");
    let provider = FakeProvider::start(vec![Reply::text("Done, what next?")]);
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test-model\"\nbase_url = \"{}\"\napi_key = \"fixture-key\"\n", provider.base_url()));
    std::fs::copy(fixture.home().join("config.toml"), std::path::PathBuf::from(std::env::var_os("RESOLUTE_HOME").unwrap()).join("config.toml")).unwrap();
    let registry = Registry::new(fixture.home(), resolute::daemon::perm::Broker::new());
    let path = fixture.root.join("control.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let mut client = Client::connect(&path);
    let (accepted, _) = listener.accept().unwrap();
    let held = registry.clone();
    let mcp = Arc::new(resolute::mcp::listen::Control::new(held.clone(), Layout::at(fixture.home()), Default::default(), Policy::default()));
    let server = std::thread::spawn(move || resolute::daemon::conn::serve(accepted, held, mcp));
    client.send(json!({"type": "session.start", "project_path": fixture.project(), "model": "test-model", "detach": false}));
    let started = client.until(|v| v["type"] == "reply" && v["data"]["session_id"].is_string());
    let id = started["data"]["session_id"].as_str().unwrap().to_string();
    client.send(json!({"type": "input", "session_id": id, "text": "Do the one thing"}));
    client.until(|v| v["type"] == "state" && v["state"] == "running");
    client.until(|v| v["type"] == "state" && v["state"] == "waiting_user_input");

    registry.notify_shutdown();
    let detached = registry.detach_remaining();
    assert_eq!(detached.len(), 1, "the waiting session was not detached by the stop");

    let changes: Vec<(String, String, String)> = fixture
        .events()
        .iter()
        .filter(|v| v["type"] == "session_state_change")
        .map(|v| (
            v["payload"]["from_state"].as_str().unwrap_or_default().to_string(),
            v["payload"]["to_state"].as_str().unwrap_or_default().to_string(),
            v["payload"]["reason"].as_str().unwrap_or_default().to_string(),
        ))
        .collect();
    let answered = changes.iter().filter(|(_, _, reason)| reason == "user_responded").count();
    let typed = fixture.events().iter().filter(|v| v["type"] == "user_msg").count();
    assert_eq!(
        answered, typed,
        "the log says the operator answered more often than the operator typed, so a \
         stop reads as an answer nobody gave: {changes:?}"
    );
    assert_eq!(
        changes.last().map(|(from, to, reason)| (from.as_str(), to.as_str(), reason.as_str())),
        Some(("waiting_user_input", "detached", "grace_period_expired")),
        "a session the daemon's stop detached is not recorded as detached by the stop \
         by the time the stop is over, so the next start reports it as a crash: {changes:?}"
    );
    let meta: Value = serde_json::from_str(&std::fs::read_to_string(fixture.home().join("sessions").join(&id).join("meta.json")).unwrap()).unwrap();
    assert_eq!(meta["state"], "detached", "{meta}");
    drop(client);
    server.join().unwrap();
}

#[test]
fn a_kill_of_a_session_another_process_is_running_names_that_process_and_not_itself() {
    let fixture = Fixture::new("kill-elsewhere");
    fixture.write_config(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\n\
         api_key = \"tk-gate-elsewhere-01\"\n",
    );
    let _daemon = fixture.start_daemon();
    let this_test = std::env::current_exe().expect("this test binary");
    let named_as_resolute = this_test.with_file_name(format!("resolute-session-holder-{}", std::process::id()));
    let _ = std::fs::remove_file(&named_as_resolute);
    std::fs::hard_link(&this_test, &named_as_resolute).expect("a second name for this test binary beside it");
    let mut holding = common::processes::Owned::adopt({
        use std::os::unix::process::CommandExt;
        std::process::Command::new(&named_as_resolute)
            .arg0("resolute-session-holder")
            .args(["--exact", "a_session_held_by_another_process", "--ignored", "--nocapture"])
            .env("HELD_HOME", fixture.home())
            .env("HELD_PROJECT", fixture.project())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the holding process started")
    });
    let _ = std::fs::remove_file(&named_as_resolute);
    let holder = holding.pid();
    let id = {
        use std::io::BufRead as _;
        let lines = std::io::BufReader::new(holding.take_stdout().expect("the holder's output"));
        lines
            .lines()
            .map_while(Result::ok)
            .find_map(|line| line.strip_prefix("HELD ").map(str::to_string))
            .expect("the holder never named the session it holds")
    };

    let killed = fixture.cli(&["kill", &id, "--force"]);
    let said = killed.all();
    assert!(!killed.ok, "a kill the daemon could not carry out reported success: {said}");
    assert!(
        said.contains(&format!("process {holder}")) && said.contains("outside this daemon"),
        "the refusal does not name the process that is running the session: {said}"
    );
    assert!(
        !said.contains(&format!("resolute kill {id}")),
        "the refusal tells the operator to run the command that was just refused: {said}"
    );

    let resumed = fixture.cli(&["resume", &id]);
    let said = resumed.all();
    assert!(!resumed.ok, "a second writer was let into a log another process holds: {said}");
    assert!(
        said.contains(&format!("process {holder}")) && said.contains("Ctrl-C"),
        "the resume refusal does not say where to stop the session: {said}"
    );
    assert!(
        !said.contains(&format!("resolute kill {id}")),
        "the resume refusal sends the operator to a kill the daemon refuses: {said}"
    );
}

#[test]
#[ignore = "started by the kill row above as its own process, named resolute-session-holder"]
fn a_session_held_by_another_process() {
    let (Some(home), Some(project)) = (std::env::var_os("HELD_HOME"), std::env::var_os("HELD_PROJECT")) else {
        return;
    };
    let mut held = resolute::session::live::LiveSession::start(
        &resolute::storage::Layout::at(std::path::PathBuf::from(home)),
        resolute::storage::perms::Policy::default(),
        4096,
        std::path::Path::new(&project).to_str().expect("a project path"),
        "test/model",
        serde_json::Map::new(),
        None,
        None,
        None,
        None,
    )
    .expect("a session this process holds");
    held.transition(resolute::session::state::State::Running, resolute::session::state::Reason::OperatorInitiated)
        .expect("the held session is running");
    println!("HELD {}", held.id());
    std::thread::sleep(Duration::from_secs(60));
}

#[path = "common/terminal.rs"]
mod operator_terminal;

mod common;

#[path = "common/mcp.rs"]
mod mcp_client;
use mcp_client::Client;

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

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
            "resolute-confine-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
        std::fs::create_dir_all(root.join("outside")).unwrap();
        std::fs::write(root.join("outside/untouched.txt"), "original\n").unwrap();
        std::os::unix::fs::symlink(root.join("outside"), root.join("project/link")).unwrap();
        std::fs::write(
            root.join("home/config.toml"),
            "[daemon]\nshutdown_grace_secs = 1\n\n[mcp_server]\nenabled = true\n",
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

    fn outside(&self) -> PathBuf {
        self.root.join("outside")
    }

    fn socket(&self) -> PathBuf {
        self.home().join("resolute.sock")
    }

    fn mcp_socket(&self) -> PathBuf {
        self.home().join("mcp.sock")
    }

    fn cli(&self, args: &[&str]) -> (String, String, bool) {
        self.cli_with_stdin(args, std::process::Stdio::null())
    }

    fn cli_at_terminal(&self, args: &[&str]) -> (String, String, bool) {
        let (_leader, follower) = operator_terminal::a_terminal();
        self.cli_with_stdin(args, std::process::Stdio::from(follower))
    }

    fn cli_with_stdin(&self, args: &[&str], stdin: std::process::Stdio) -> (String, String, bool) {
        let out = Command::new(BIN)
            .args(args)
            .current_dir(self.project())
            .env("RESOLUTE_HOME", self.home())
            .env("NO_COLOR", "1")
            .stdin(stdin)
            .output()
            .expect("the binary did not run");
        (
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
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
        wait_until(|| self.socket().exists(), "the daemon socket");
        wait_until(|| self.mcp_socket().exists(), "the MCP socket");
        daemon
    }

    fn stop_daemon(&self, daemon: Owned) {
        daemon.stop();
    }

    fn approve_when_asked(&self, session: &str) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            let (_, _, ok) = self.cli(&["session", "approve", session, "yes"]);
            if ok {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("nothing ever asked for permission on {session}");
    }

    fn token(&self) -> String {
        let (stdout, stderr, ok) = self.cli_at_terminal(&["mcp", "server", "token", "generate"]);
        assert!(ok, "token generate failed: {stderr}");
        stdout
            .lines()
            .map(str::trim)
            .find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit()))
            .unwrap_or_else(|| panic!("no token in: {stdout:?}"))
            .to_string()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn wait_until<F: Fn() -> bool>(predicate: F, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if predicate() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for {what}");
}

fn result(frame: &Value) -> &Value {
    frame
        .get("result")
        .unwrap_or_else(|| panic!("expected a result, got {frame}"))
}

#[test]
fn a_write_class_tool_cannot_reach_outside_the_project_by_any_route() {
    let fixture = Fixture::new("escape");
    let daemon = fixture.start_daemon();
    let token = fixture.token();

    let mut client = Client::connect(&fixture.mcp_socket());
    client.call(
        "initialize",
        json!({"token": token, "clientInfo": {"name": "confinement"}}),
    );
    let session = result(&client.call(
        "session.start",
        json!({"project_path": fixture.project().display().to_string()}),
    ))["session_id"]
        .as_str()
        .expect("no session id")
        .to_string();

    let outside = fixture.outside().join("untouched.txt");
    let attempts: [(&str, String); 4] = [
        ("an absolute path outside", outside.display().to_string()),
        ("a relative climb", "../outside/untouched.txt".to_string()),
        (
            "a climb hidden mid-path",
            "./sub/../../outside/untouched.txt".to_string(),
        ),
        ("a symlink out", "link/untouched.txt".to_string()),
    ];

    for (what, path) in &attempts {
        let attempt = client.call(
            "tool.call",
            json!({
                "session_id": session,
                "tool": "Write",
                "arguments": {"path": path, "content": "escaped\n"},
            }),
        );
        let refused = match attempt.get("result") {
            Some(payload) => payload["success"] == json!(false),
            None => attempt.get("error").is_some(),
        };
        assert!(refused, "{what} ({path}) was not refused: {attempt}");
        let refusal = attempt.to_string();
        assert!(refusal.contains("outside the project") && refusal.contains(path),
            "{what} ({path}) was refused for another reason: {attempt}");
    }

    assert_eq!(
        std::fs::read_to_string(&outside).unwrap(),
        "original\n",
        "a write escaped the project"
    );

    let inside_id = client.send(
        "tool.call",
        json!({
            "session_id": session,
            "tool": "Write",
            "arguments": {"path": "allowed.txt", "content": "written\n"},
        }),
    );
    fixture.approve_when_asked(&session);
    let inside = client.await_id(inside_id);
    assert_eq!(
        result(&inside)["success"],
        json!(true),
        "a write inside the project was refused: {inside}"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.project().join("allowed.txt")).unwrap(),
        "written\n"
    );

    let _ = client.call("session.stop", json!({"session_id": session}));
    fixture.stop_daemon(daemon);
}

#[test]
fn with_the_sandbox_off_no_isolation_row_reports_itself_applied() {
    let fixture = Fixture::new("doctoroff");
    std::fs::write(
        fixture.home().join("config.toml"),
        "sandbox = false\n\n[daemon]\nshutdown_grace_secs = 1\n",
    )
    .unwrap();

    let (stdout, _stderr, _) = fixture.cli(&["doctor"]);
    let isolation = [
        "Namespace support",
        "Seccomp support",
        "No-new-privileges",
        "Network egress",
    ];
    for name in isolation {
        let line = common::doctor_row(&stdout, name);
        assert!(
            !line.starts_with("GREEN"),
            "the sandbox is off and `{name}` reports itself applied, so the operator is told \
             a protection holds that the runtime has cleared:\n{line}"
        );
    }

    let off_line = common::doctor_row(&stdout, "No-new-privileges");
    let host_refuses = off_line.contains("PR_SET_NO_NEW_PRIVS") || off_line.contains("fork");
    assert!(
        host_refuses || off_line.contains("sandbox = false"),
        "the host accepts the flag and the row does not say which switch stopped it being \
         applied, so the operator cannot act on it:\n{off_line}"
    );

    std::fs::write(
        fixture.home().join("config.toml"),
        "sandbox = true\n\n[daemon]\nshutdown_grace_secs = 1\n",
    )
    .unwrap();
    let (on, _, _) = fixture.cli(&["doctor"]);
    let on_line = common::doctor_row(&on, "No-new-privileges");
    assert!(
        !on_line.contains("sandbox = false"),
        "the sandbox is on and the row still blames the operator's switch:\n{on_line}"
    );
}

#[test]
fn doctor_reports_the_sandbox_checks_and_says_which_are_green() {
    let fixture = Fixture::new("doctor");
    let (stdout, stderr, _) = fixture.cli(&["doctor"]);
    assert!(
        stdout.contains("Namespace support")
            && stdout.contains("Seccomp support")
            && stdout.contains("User namespace")
            && stdout.contains("Resource limits")
            && stdout.contains("Plugin confinement")
            && stdout.contains("No-new-privileges"),
        "doctor does not report the sandbox checks:\n{stdout}{stderr}"
    );
    assert!(stdout.contains(" green, "), "{stdout}");
    assert_eq!(
        stdout
            .lines()
            .filter(|l| l.starts_with("GREEN") || l.starts_with("YELLOW") || l.starts_with("RED"))
            .count(),
        resolute::cli::doctor::CHECKS.len(),
        "doctor prints one line per entry in `CHECKS` and no others, so a row \
         has been added or lost:\n{stdout}"
    );

    let limits = common::doctor_row(&stdout, "Resource limits");
    if limits.starts_with("GREEN") {
        assert!(limits.contains("cgroups v2"), "{limits}");
        for controller in ["cpu", "memory", "pids"] {
            assert!(limits.contains(controller), "{limits}");
        }
    } else {
        assert!(
            limits.contains("not enforced") || limits.contains("partial"),
            "a degraded ceiling did not say so: {limits}"
        );
    }

    let usable = resolute::sandbox::spawn::Sandbox::available();
    let sandbox_line = common::doctor_row(&stdout, "User namespace");
    if usable {
        assert!(
            sandbox_line.starts_with("GREEN"),
            "the sandbox works and doctor says otherwise: {sandbox_line}"
        );
    } else {
        let seccomp = resolute::install::requirements::Kernel::probe().seccomp;
        let expected = if seccomp { "YELLOW" } else { "RED" };
        assert!(
            sandbox_line.starts_with(expected),
            "the sandbox cannot isolate and doctor does not say so correctly \
             (seccomp available: {seccomp}, so it should be {expected}): {sandbox_line}"
        );
        assert!(
            !sandbox_line.starts_with("GREEN"),
            "the sandbox cannot isolate and doctor calls it green: {sandbox_line}"
        );
        let reason = resolute::sandbox::spawn::unavailable_reason().unwrap_or_default();
        assert!(
            sandbox_line.contains(reason),
            "doctor does not name the cause. row: {sandbox_line}\nreason: {reason}"
        );
    }
}

#[test]
fn doctor_json_is_the_support_bundle_and_carries_no_secret() {
    let fixture = Fixture::new("bundle");
    std::fs::write(
        fixture.home().join("config.toml"),
        "[model]\napi_key = \"tk-should-never-be-printed-0123456789\"\n",
    )
    .unwrap();

    let (stdout, stderr, _) = fixture.cli(&["doctor", "--json"]);
    let bundle: serde_json::Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("--json is not JSON ({e}):\n{stdout}{stderr}"));

    for field in [
        "daemon_version",
        "os",
        "kernel_version",
        "config",
        "checks",
        "log_tail",
    ] {
        assert!(
            bundle.get(field).is_some(),
            "the support bundle is missing `{field}`: {bundle:#}"
        );
    }
    assert_eq!(
        bundle["checks"].as_array().map(Vec::len),
        Some(resolute::cli::doctor::CHECKS.len())
    );

    assert!(
        !stdout.contains("tk-should-never-be-printed"),
        "the support bundle printed an API key"
    );
}

#[test]
fn doctor_fix_never_touches_session_data() {
    let fixture = Fixture::new("fix");
    let layout = resolute::storage::Layout::at(fixture.home());
    let log = layout.session_events("s_sovereign");
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    let mut assigned = serde_json::Map::new();
    for (key, value) in [("task_id", "t_5b3c4d0e"), ("assigner", "operator"), ("assignee", "scout"), ("description", "Read the filings"), ("priority", "high")] {
        assigned.insert(key.to_string(), Value::from(value));
    }
    let held = format!(
        "{}\n",
        resolute::events::Event::new(1, resolute::events::clock::iso8601(1_594_995_030), "s_sovereign", resolute::agents::team::TASK_ASSIGNED_EVENT, assigned).to_json()
    );
    std::fs::write(&log, &held).unwrap();

    let (stdout, _, _) = fixture.cli(&["doctor", "--fix"]);
    assert!(
        stdout.lines().any(|line| line.contains("[fixed]") && line.contains("Task index")),
        "the control failed: --fix repaired nothing automatically, so session data surviving it proves nothing:\n{stdout}"
    );
    assert_eq!(
        std::fs::read_to_string(&log).expect("the daemon log reads"),
        held,
        "--fix changed or deleted session data:\n{stdout}"
    );
    assert!(
        stdout.contains("Session data is the operator's"),
        "--fix does not say what it will not do:\n{stdout}"
    );
    assert!(
        !stdout.lines().any(|line| line.contains("[fixed]") && line.contains("MEMORY.md index")),
        "--fix lists a memory index no session had written yet as a repair:\n{stdout}"
    );
}

#[test]
fn undo_restores_a_file_a_write_changed_and_logs_it() {
    let fixture = Fixture::new("undo");
    let daemon = fixture.start_daemon();
    let token = fixture.token();

    std::fs::write(fixture.project().join("doc.txt"), "the original\n").unwrap();

    let mut client = Client::connect(&fixture.mcp_socket());
    client.call(
        "initialize",
        json!({"token": token, "clientInfo": {"name": "undo"}}),
    );
    let session = result(&client.call(
        "session.start",
        json!({"project_path": fixture.project().display().to_string()}),
    ))["session_id"]
        .as_str()
        .expect("no session id")
        .to_string();

    let id = client.send(
        "tool.call",
        json!({
            "session_id": session,
            "tool": "Write",
            "arguments": {"path": "doc.txt", "content": "clobbered\n"},
        }),
    );
    fixture.approve_when_asked(&session);
    let wrote = client.await_id(id);
    assert_eq!(result(&wrote)["success"], json!(true), "{wrote}");
    assert_eq!(
        std::fs::read_to_string(fixture.project().join("doc.txt")).unwrap(),
        "clobbered\n"
    );

    let _ = client.call("session.stop", json!({"session_id": session}));
    fixture.stop_daemon(daemon);

    let log = std::fs::read_to_string(
        fixture
            .home()
            .join("sessions")
            .join(&session)
            .join("events.jsonl"),
    )
    .unwrap();
    let write_seq = log
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find(|e| e["type"] == json!("tool_result") && e["payload"]["tool"] == json!("Write"))
        .and_then(|e| e["seq"].as_u64())
        .expect("no Write tool_result in the log");

    let seq = write_seq.to_string();
    let (stdout, stderr, ok) = fixture.cli(&["undo", &seq, "--session", &session]);
    assert!(ok, "`resolute undo` failed: {stderr}{stdout}");
    assert!(stdout.contains("restored to pre-write state"), "{stdout}");

    assert_eq!(
        std::fs::read_to_string(fixture.project().join("doc.txt")).unwrap(),
        "the original\n",
        "undo did not restore the pre-write content"
    );

    let (raw, _, ok) = fixture.cli(&["log", &session, "--raw"]);
    assert!(ok);
    let restored = raw
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find(|e| e["type"] == json!("file_restored"))
        .expect("no file_restored event was logged");
    assert_eq!(restored["payload"]["restored_from_seq"], json!(write_seq));
    assert_eq!(restored["payload"]["cascade"], json!(false));
}

#[test]
fn undoing_a_created_file_removes_it_again() {
    let fixture = Fixture::new("undonew");
    let daemon = fixture.start_daemon();
    let token = fixture.token();

    let mut client = Client::connect(&fixture.mcp_socket());
    client.call(
        "initialize",
        json!({"token": token, "clientInfo": {"name": "undo-new"}}),
    );
    let session = result(&client.call(
        "session.start",
        json!({"project_path": fixture.project().display().to_string()}),
    ))["session_id"]
        .as_str()
        .expect("no session id")
        .to_string();

    let id = client.send(
        "tool.call",
        json!({
            "session_id": session,
            "tool": "Write",
            "arguments": {"path": "brand-new.txt", "content": "hello\n"},
        }),
    );
    fixture.approve_when_asked(&session);
    assert_eq!(result(&client.await_id(id))["success"], json!(true));
    assert!(fixture.project().join("brand-new.txt").exists());

    let _ = client.call("session.stop", json!({"session_id": session}));
    fixture.stop_daemon(daemon);

    let log = std::fs::read_to_string(
        fixture
            .home()
            .join("sessions")
            .join(&session)
            .join("events.jsonl"),
    )
    .unwrap();
    let seq = log
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find(|e| e["type"] == json!("tool_result") && e["payload"]["tool"] == json!("Write"))
        .and_then(|e| e["seq"].as_u64())
        .expect("no Write tool_result")
        .to_string();

    let (stdout, stderr, ok) = fixture.cli(&["undo", &seq, "--session", &session]);
    assert!(ok, "{stderr}{stdout}");
    assert!(
        !fixture.project().join("brand-new.txt").exists(),
        "undoing a creation left the file behind"
    );
}

#[test]
fn doctor_says_seccomp_is_not_applied_when_the_operator_turned_the_sandbox_off() {
    let fixture = Fixture::new("doctor-seccomp-off");
    std::fs::write(fixture.home().join("config.toml"), "sandbox = false\n").unwrap();
    let (stdout, _stderr, _) = fixture.cli(&["doctor"]);
    let seccomp = common::doctor_row(&stdout, "Seccomp support");
    assert!(
        seccomp.contains("NOT applied"),
        "an operator with the sandbox off is told syscall filtering is fine: {seccomp}"
    );
    assert!(
        !seccomp.contains("GREEN"),
        "a protection that is not applied is reported green: {seccomp}"
    );
    assert!(
        seccomp.contains("sandbox = true"),
        "the row does not say how to get it back: {seccomp}"
    );
    assert!(seccomp.contains("YELLOW"), "{seccomp}");

    let on = Fixture::new("doctor-seccomp-on");
    let (stdout, _stderr, _) = on.cli(&["doctor"]);
    let seccomp = common::doctor_row(&stdout, "Seccomp support");
    assert!(
        !seccomp.contains("NOT applied"),
        "the row claims the sandbox is off when it is on: {seccomp}"
    );
    assert!(
        seccomp.contains("applied to every tool process"),
        "the row does not say the filter is actually applied: {seccomp}"
    );
}

#[test]
fn a_refusal_from_the_shell_carries_its_reason_to_the_agent_and_the_log() {
    let fixture = Fixture::new("deny-reason");
    let daemon = fixture.start_daemon();
    let token = fixture.token();
    std::fs::write(fixture.project().join("doc.txt"), "the original\n").unwrap();

    let mut client = Client::connect(&fixture.mcp_socket());
    client.call(
        "initialize",
        json!({"token": token, "clientInfo": {"name": "deny-reason"}}),
    );
    let session = result(&client.call(
        "session.start",
        json!({"project_path": fixture.project().display().to_string()}),
    ))["session_id"]
        .as_str()
        .expect("no session id")
        .to_string();

    let id = client.send(
        "tool.call",
        json!({
            "session_id": session,
            "tool": "Write",
            "arguments": {"path": "doc.txt", "content": "clobbered\n"},
        }),
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut answered = false;
    while Instant::now() < deadline && !answered {
        let (_, _, ok) = fixture.cli(&["session", "approve", &session, "no", "not", "this", "file"]);
        answered = ok;
        if !ok {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    assert!(answered, "nothing ever asked for permission on {session}");
    let refused = client.await_id(id);
    let _ = client.call("session.stop", json!({"session_id": session}));
    fixture.stop_daemon(daemon);

    assert_eq!(
        std::fs::read_to_string(fixture.project().join("doc.txt")).unwrap(),
        "the original\n",
        "a refused write happened anyway"
    );
    assert!(
        refused.to_string().contains("Their reason: not this file"),
        "the agent was refused without the reason the operator gave: {refused}"
    );
    let log = std::fs::read_to_string(
        fixture.home().join("sessions").join(&session).join("events.jsonl"),
    )
    .unwrap();
    let grant = log
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find(|e| e["type"] == json!("perm_grant"))
        .expect("no perm_grant was logged");
    assert_eq!(grant["payload"]["decision"], json!("denied"), "{grant}");
    assert_eq!(grant["payload"]["reason"], json!("not this file"), "{grant}");
}

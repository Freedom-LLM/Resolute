#[path = "common/terminal.rs"]
mod operator_terminal;

#[path = "common/pinned_grants.rs"]
mod pinned_grants;

#[path = "common/enforcement.rs"]
mod enforcement;

#[path = "common/mcp.rs"]
mod mcp_client;
use mcp_client::Client;

#[path = "common/processes.rs"]
mod process_guard;

#[path = "common/reads.rs"]
mod reads;
use process_guard::Owned;

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

fn namespaces_available() -> bool {
    if resolute::sandbox::spawn::Sandbox::available() {
        return true;
    }
    enforcement::stood_down(
        "the namespaces session tools run in",
        resolute::sandbox::spawn::unavailable_reason(),
        "crates/resolute/ops/verify-sandbox-in-container.sh",
    );
    false
}

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-toolns-{tag}-{}-{}",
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

    fn cli_at_terminal(&self, args: &[&str]) -> (String, bool) {
        let (_leader, follower) = operator_terminal::a_terminal();
        self.cli_with_stdin(args, std::process::Stdio::from(follower))
    }

    fn cli_with_stdin(&self, args: &[&str], stdin: std::process::Stdio) -> (String, bool) {
        let out = Command::new(BIN)
            .args(args)
            .current_dir(self.project())
            .env("RESOLUTE_HOME", self.home())
            .env("NO_COLOR", "1")
            .stdin(stdin)
            .output()
            .expect("the binary did not run");
        (
            String::from_utf8_lossy(&out.stdout).into_owned()
                + &String::from_utf8_lossy(&out.stderr),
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
        wait_until(|| self.home().join("resolute.sock").exists(), "the daemon socket");
        wait_until(|| self.home().join("mcp.sock").exists(), "the MCP socket");
        daemon
    }

    fn token(&self) -> String {
        let (said, ok) = self.cli_at_terminal(&["mcp", "server", "token", "generate"]);
        assert!(ok, "token generate failed: {said}");
        said.lines()
            .map(str::trim)
            .find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit()))
            .unwrap_or_else(|| panic!("no token in: {said:?}"))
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

struct Session {
    client: Client,
    id: String,
    daemon: Option<Owned>,
}

impl Session {
    fn open(fixture: &Fixture) -> Session {
        let daemon = fixture.start_daemon();
        let token = fixture.token();
        let mut client = Client::connect(&fixture.home().join("mcp.sock"));
        client.call(
            "initialize",
            json!({"token": token, "clientInfo": {"name": "tool-namespaces"}}),
        );
        let id = client.call(
            "session.start",
            json!({"project_path": fixture.project().display().to_string()}),
        )["result"]["session_id"]
            .as_str()
            .expect("no session id")
            .to_string();
        Session {
            client,
            id,
            daemon: Some(daemon),
        }
    }

    fn bash(&mut self, fixture: &Fixture, script: &str) -> String {
        let frame = self.bash_frame(fixture, script);
        let stdout = find_stdout(&frame).unwrap_or_else(|| panic!("no stdout in {frame}"));
        println!("$ {script}\n{stdout}");
        stdout
    }

    fn bash_frame(&mut self, fixture: &Fixture, script: &str) -> Value {
        let call = self.client.send(
            "tool.call",
            json!({
                "session_id": self.id,
                "tool": "Bash",
                "arguments": {"command": script},
            }),
        );
        let answered = Arc::new(AtomicBool::new(false));
        let approver = {
            let answered = Arc::clone(&answered);
            let home = fixture.home();
            let project = fixture.project();
            let session = self.id.clone();
            std::thread::spawn(move || {
                while !answered.load(Ordering::SeqCst) {
                    let _ = Command::new(BIN)
                        .args(["session", "approve", &session, "yes"])
                        .current_dir(&project)
                        .env("RESOLUTE_HOME", &home)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                    std::thread::sleep(Duration::from_millis(100));
                }
            })
        };
        let frame = self.client.await_id(call);
        answered.store(true, Ordering::SeqCst);
        let _ = approver.join();
        frame
    }

    fn close(mut self) {
        let _ = self
            .client
            .call("session.stop", json!({"session_id": self.id}));
        if let Some(daemon) = self.daemon.take() {
            daemon.stop();
        }
    }
}

fn find_stdout(frame: &Value) -> Option<String> {
    match frame {
        Value::Object(fields) => fields
            .get("stdout")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| fields.values().find_map(find_stdout)),
        Value::Array(items) => items.iter().find_map(find_stdout),
        _ => None,
    }
}

fn own_pid_namespace() -> String {
    std::fs::read_link("/proc/self/ns/pid")
        .unwrap()
        .display()
        .to_string()
}

#[test]
fn a_session_tool_has_its_own_process_tree_and_sees_no_host_process() {
    if !namespaces_available() {
        return;
    }
    let fixture = Fixture::new("pid");
    let mut session = Session::open(&fixture);
    let said = session.bash(
        &fixture,
        "readlink /proc/self/ns/pid; ls /proc | grep -c '^[0-9][0-9]*$'",
    );
    session.close();
    let mut lines = said.lines();
    let namespace = lines.next().unwrap_or_default().trim().to_string();
    let visible: usize = lines.next().unwrap_or("0").trim().parse().unwrap_or(0);
    assert!(
        !namespace.is_empty() && namespace != own_pid_namespace(),
        "the tool ran in the host's PID namespace ({namespace}): {said}"
    );
    assert!(
        (1..10).contains(&visible),
        "the tool can see {visible} processes, so the host's process table is in view: {said}"
    );
}

#[test]
fn a_session_tool_cannot_see_the_host_outside_its_project() {
    if !namespaces_available() {
        return;
    }
    let fixture = Fixture::new("fs");
    let mut session = Session::open(&fixture);
    let outside = fixture.outside().join("untouched.txt");
    let home = fixture.home().join("config.toml");
    let said = session.bash(
        &fixture,
        &format!(
            "cat {} 2>&1 || echo NO-OUTSIDE; cat {} 2>&1 || echo NO-HOME; \
             echo in > inside.txt && cat inside.txt; pwd; ls /usr/bin > /dev/null && echo SYSTEM",
            outside.display(),
            home.display()
        ),
    );
    session.close();
    assert!(said.contains("SYSTEM"), "the tool could not run system programs at all: {said}");
    assert!(
        said.contains(&fixture.project().display().to_string()),
        "the tool did not start in the project at its own path: {said}"
    );
    assert_eq!(
        reads::absent_or_read(&fixture.project().join("inside.txt")),
        "in\n",
        "a write inside the project did not reach the host: {said}"
    );
    assert!(
        said.contains("NO-OUTSIDE") && !said.contains("original"),
        "a file outside the project was readable from a session tool: {said}"
    );
    assert!(
        said.contains("NO-HOME") && !said.contains("[mcp_server]"),
        "the operator's own configuration was readable from a session tool: {said}"
    );
}

#[test]
fn tmp_belongs_to_the_session_and_carries_from_one_tool_to_the_next() {
    if !namespaces_available() {
        return;
    }
    let fixture = Fixture::new("tmp");
    let marker = format!("resolute-toolns-carry-{}", std::process::id());
    let _ = std::fs::remove_file(PathBuf::from("/tmp").join(&marker));
    let mut session = Session::open(&fixture);
    session.bash(&fixture, &format!("echo carried > /tmp/{marker}"));
    let said = session.bash(&fixture, &format!("cat /tmp/{marker}"));
    session.close();
    assert_eq!(said.trim(), "carried", "a later tool did not see the session's /tmp");
    assert!(
        !PathBuf::from("/tmp").join(&marker).exists(),
        "the tool wrote into the host's /tmp, so /tmp is not the session's own"
    );
}

#[test]
fn home_is_a_session_directory_and_the_operators_own_home_is_not_in_it() {
    if !namespaces_available() {
        return;
    }
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        panic!("the gate needs a HOME to show the tool a different one");
    };
    let marker = format!(".resolute-toolns-home-{}", std::process::id());
    std::fs::write(home.join(&marker), "the operator's own file\n").unwrap();
    let made = format!(".resolute-toolns-made-{}", std::process::id());
    let fixture = Fixture::new("home");
    let mut session = Session::open(&fixture);
    std::fs::write(fixture.project().join("home-probe.sh"), format!("cat ~/{marker} 2>&1 || echo NO-MARKER; cd ~ && echo kept > {made} && echo MADE && pwd")).unwrap();
    std::fs::write(fixture.project().join("home-read.sh"), format!("cat ~/{made}")).unwrap();
    let first = session.bash(&fixture, "sh ./home-probe.sh");
    let second = session.bash(&fixture, "sh ./home-read.sh");
    session.close();
    let _ = std::fs::remove_file(home.join(&marker));
    let written_to_the_real_home = home.join(&made).exists();
    let _ = std::fs::remove_file(home.join(&made));
    assert!(
        first.contains("MADE"),
        "a tool could not write to its home, so everything that keeps a cache there breaks: {first}"
    );
    assert!(
        first.lines().any(|line| line.trim() == home.display().to_string()),
        "HOME was moved rather than given a session directory at the same path: {first}"
    );
    assert!(
        first.contains("NO-MARKER") && !first.contains("the operator's own file"),
        "a file in the operator's own home was readable from a session tool: {first}"
    );
    assert_eq!(second.trim(), "kept", "the home did not carry from one tool to the next");
    assert!(
        !written_to_the_real_home,
        "a tool wrote into the operator's real home"
    );
    let ordinary = home.join(format!("resolute-public-folder-{}", std::process::id()));
    std::fs::create_dir(&ordinary).unwrap();
    let ordinary_guard = Fixture { root: ordinary.clone() };
    std::fs::write(ordinary.join("record"), "granted ordinary folder").unwrap();
    let private_root = home.join(format!("resolute-protected-folder-{}", std::process::id()));
    std::fs::create_dir(&private_root).unwrap();
    let private_guard = Fixture { root: private_root.clone() };
    let protected = private_root.join(".ssh").join("record");
    std::fs::create_dir(protected.parent().unwrap()).unwrap();
    std::fs::write(&protected, "private SSH fixture").unwrap();
    let mut session = Session::open(&fixture);
    let granted = session.bash(&fixture, &format!("cat '{}'", ordinary.join("record").display()));
    assert!(granted.contains("granted ordinary folder"), "the named ordinary home folder was not grantable: {granted}");
    let denied = session.bash_frame(&fixture, &format!("cat '{}'", protected.display())).to_string();
    assert!(denied.contains("protected") && denied.contains("operator"), "a protected home folder was not refused with a repair: {denied}");
    assert!(!denied.contains("private SSH fixture"), "a protected home fixture was visible: {denied}");
    assert_eq!(std::fs::read_to_string(&protected).unwrap(), "private SSH fixture");
    session.close();
    drop(private_guard);
    drop(ordinary_guard);
}

#[test]
fn a_background_job_runs_in_its_own_tree_too() {
    if !namespaces_available() {
        return;
    }
    let fixture = Fixture::new("background");
    let mut session = Session::open(&fixture);
    let call = session.client.send(
        "tool.call",
        json!({
            "session_id": session.id,
            "tool": "Bash",
            "arguments": {
                "command": format!(
                    "readlink /proc/self/ns/pid > bg.txt; cat {} >> bg.txt 2>&1; echo done >> bg.txt",
                    fixture.outside().join("untouched.txt").display()
                ),
                "background": true,
                "canary": {"expected_sec": 60}
            },
        }),
    );
    let answered = Arc::new(AtomicBool::new(false));
    let approver = {
        let answered = Arc::clone(&answered);
        let home = fixture.home();
        let project = fixture.project();
        let id = session.id.clone();
        std::thread::spawn(move || {
            while !answered.load(Ordering::SeqCst) {
                let _ = Command::new(BIN)
                    .args(["session", "approve", &id, "yes"])
                    .current_dir(&project)
                    .env("RESOLUTE_HOME", &home)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
                std::thread::sleep(Duration::from_millis(100));
            }
        })
    };
    let frame = session.client.await_id(call);
    answered.store(true, Ordering::SeqCst);
    let _ = approver.join();
    let written = fixture.project().join("bg.txt");
    wait_until(
        || reads::absent_or_read(&written).contains("done"),
        "the background job to finish",
    );
    session.close();
    let said = reads::must_read(&written);
    println!("{frame}\n{said}");
    let namespace = said.lines().next().unwrap_or_default().trim();
    assert!(
        !namespace.is_empty() && namespace != own_pid_namespace(),
        "a background job ran in the host's PID namespace: {said}"
    );
    assert!(
        !said.contains("original"),
        "a background job could read a file outside the project: {said}"
    );
}

#[test]
fn a_tool_the_filter_kills_inside_its_tree_is_still_said_to_be_killed_by_it() {
    if !namespaces_available() {
        return;
    }
    let fixture = Fixture::new("sigsys");
    let mut session = Session::open(&fixture);
    let call = session.client.send(
        "tool.call",
        json!({
            "session_id": session.id,
            "tool": "Bash",
            "arguments": {"command": "exec mount -t tmpfs none /tmp"},
        }),
    );
    let answered = Arc::new(AtomicBool::new(false));
    let approver = {
        let answered = Arc::clone(&answered);
        let home = fixture.home();
        let project = fixture.project();
        let id = session.id.clone();
        std::thread::spawn(move || {
            let mut first = true;
            while !answered.load(Ordering::SeqCst) {
                let ran = Command::new(BIN)
                    .args(["session", "approve", &id, if first { "yes" } else { "no" }])
                    .current_dir(&project)
                    .env("RESOLUTE_HOME", &home)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
                if ran.is_ok_and(|status| status.success()) {
                    first = false;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        })
    };
    let frame = session.client.await_id(call);
    answered.store(true, Ordering::SeqCst);
    let _ = approver.join();
    let id = session.id.clone();
    session.close();
    let log = reads::must_read(&fixture.home().join("sessions").join(&id).join("events.jsonl"));
    println!("{frame}");
    assert!(
        log.contains("ended by SIGSYS") && log.contains("not confirmed"),
        "a SIGSYS death inside its tree must name the signal and unconfirmed cause:\n{frame}"
    );
}

#[test]
fn a_path_a_standing_grant_names_is_there_as_granted_and_resolutes_home_never_is() {
    if !namespaces_available() {
        return;
    }
    let fixture = Fixture::new("granted");
    let config = fixture.home().join("config.toml");
    let mut text = reads::must_read(&config);
    text.push_str(&format!("\n{}\n{}",
        pinned_grants::folder("Bash", "evidence", &fixture.outside()),
        pinned_grants::folder("Bash", "evidence", &fixture.home()),
    ));
    std::fs::write(&config, text).unwrap();
    let mut session = Session::open(&fixture);
    let said = session.bash(
        &fixture,
        &format!(
            "cat {}/untouched.txt; cd {} && (echo x > new.txt 2>/dev/null && echo WROTE || echo NO-WRITE); \
             cat {} 2>&1 || echo NO-HOME",
            fixture.outside().display(),
            fixture.outside().display(),
            config.display()
        ),
    );
    session.close();
    assert!(
        said.contains("original"),
        "a path a standing grant names for this tool is not there: {said}"
    );
    assert!(
        said.contains("NO-WRITE") && !fixture.outside().join("new.txt").exists(),
        "a path granted for reading was writable: {said}"
    );
    assert!(
        said.contains("NO-HOME") && !said.contains("[mcp_server]"),
        "a grant that covers Resolute's own home put its configuration in view: {said}"
    );
}

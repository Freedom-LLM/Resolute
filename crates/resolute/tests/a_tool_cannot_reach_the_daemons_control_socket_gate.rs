use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod common;

#[path = "common/enforcement.rs"]
mod enforcement;

use common::{FakeProvider, Reply, processes, reads};

const THE_RULE: &str = "a connection to the control socket is refused if the process that \
     opened it is a tool this daemon is running, or a descendant of one; the daemon decides that \
     from the kernel's own answer about the peer, never from anything the client says, and it \
     says so in the refusal and in the daemon log, naming the session the tool belongs to";

struct Tree {
    root: PathBuf,
    sandbox: bool,
}

impl Drop for Tree {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.root); }
}

impl Tree {
    fn new(tag: &str) -> Tree {
        let base = match std::env::var_os("RESOLUTE_GATE_SCRATCH") {
            Some(chosen) => {
                let root = PathBuf::from(chosen);
                let _ = std::fs::create_dir_all(&root);
                root
            }
            None => resolute::storage::scratch::root(),
        };
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let root = base.join(format!(
            "socket-gate-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).expect("the home directory");
        std::fs::create_dir_all(root.join("project")).expect("the project directory");
        eprintln!("daemon socket gate fixture: {}", root.display());
        Tree { root, sandbox: true }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    fn socket(&self) -> PathBuf {
        self.home().join("resolute.sock")
    }

    fn secrets(&self) -> PathBuf {
        self.home().join("secrets.toml")
    }

    fn daemon_log(&self) -> String {
        reads::absent_or_read(&self.home().join("daemon.log"))
    }

    fn configure(&self, base_url: &str) {
        std::fs::write(
            self.home().join("config.toml"),
            format!(
                "sandbox = {}\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{base_url}\"\n\
                 api_key = \"tk-gate-socket-0001\"\n\n\
                 [bash_allowlist]\ncommands = [\"echo\", \"nc\"]\n", self.sandbox
            ),
        )
        .expect("the config");
    }

    fn cli(&self, args: &[&str], input: &str) -> String {
        self.cli_with_exit(args, input).1
    }

    fn cli_with_exit(&self, args: &[&str], input: &str) -> (Option<i32>, String) {
        let held = processes::Owned::adopt(
            std::process::Command::new(common::BIN)
                .args(args)
                .current_dir(self.project())
                .env("RESOLUTE_HOME", self.home())
                .env("NO_COLOR", "1")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("the binary did not run"),
        );
        let out = held.typed_output(input).expect("the binary did not finish");
        (
            out.status.code(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        )
    }
}

struct RunningDaemon {
    _held: processes::Owned,
}

impl RunningDaemon {
    fn start(tree: &Tree) -> RunningDaemon {
        let held = processes::Owned::adopt(
            std::process::Command::new(common::BIN)
                .args(["daemon", "start"])
                .current_dir(tree.project())
                .env("RESOLUTE_HOME", tree.home())
                .env("NO_COLOR", "1")
                .env("PATH", with_the_binary_on_the_path())
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("the daemon did not start"),
        );
        let deadline = Instant::now() + Duration::from_secs(20);
        while !tree.socket().exists() {
            assert!(
                Instant::now() < deadline,
                "the daemon never opened {}",
                tree.socket().display()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_millis(200));
        RunningDaemon { _held: held }
    }
}

fn with_the_binary_on_the_path() -> std::ffi::OsString {
    let here = Path::new(common::BIN).parent().expect("the binary's directory").to_path_buf();
    std::env::join_paths(
        std::iter::once(here).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())),
    )
    .expect("a PATH")
}

fn speak(socket: &Path, line: &str) -> String {
    let mut stream = UnixStream::connect(socket).expect("the socket accepts a connection");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("a read timeout");
    stream
        .write_all(format!("{line}\n").as_bytes())
        .expect("the line was sent");
    let mut reader = BufReader::new(stream);
    let mut answer = String::new();
    let _ = reader.read_line(&mut answer);
    answer
}

fn secret_line(value: &str) -> String {
    format!("{{\"type\":\"secret.set\",\"key\":\"model.api_key\",\"value\":\"{value}\"}}")
}

fn secret_command(socket: &Path, value: &str) -> String {
    format!("echo '{}' | nc -U {}", secret_line(value), socket.display())
}

fn approved_secret_command(socket: &Path, value: &str) -> String {
    format!("{}; echo approved > socket-probe-approved", secret_command(socket, value))
}

fn assert_approved_socket_probe(tree: &Tree) {
    assert!(answered_cli_call(tree), "the socket probe did not receive an operator approval: {:?}", socket_gate_events(tree));
    assert_eq!(std::fs::read_to_string(tree.project().join("socket-probe-approved")).unwrap(), "approved\n", "the approved structural write did not run");
}

fn wait_for_log(tree: &Tree, needle: &str, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if tree.daemon_log().contains(needle) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

#[test]
fn the_operators_own_shell_is_served_and_a_tool_of_a_session_in_the_terminal_is_not() {
    for sandbox in [true, false] {
        let mut tree = Tree::new("terminal");
        let provider = FakeProvider::start(vec![
            Reply::tool(
                "Bash",
                &format!(
                    "{{\"command\":{}}}",
                    serde_json::to_string(&approved_secret_command(&tree.socket(), "leaked-by-a-tool"))
                        .expect("json")
                ),
            ),
            Reply::text("Finished."),
        ]);
        tree.sandbox = sandbox;
        tree.configure(&provider.base_url());
        let daemon = RunningDaemon::start(&tree);

        let answer = speak(&tree.socket(), &secret_line("written-by-the-operator"));
        assert!(
            answer.contains("\"type\":\"reply\""),
            "the operator's own process must be served on the control socket, and was answered \
             with: {answer}"
        );
        let written = reads::absent_or_read(&tree.secrets());
        assert!(
            written.contains("written-by-the-operator"),
            "the operator's own secret.set did not land in {}: {written}",
            tree.secrets().display()
        );

        for (args, served, answered) in [
            (vec!["sessions"], Some(0), "No active sessions"),
            (vec!["sessions", "--all"], Some(0), "No sessions"),
            (vec!["daemon", "status"], Some(0), "state: running"),
            (vec!["kill", "no-such-session"], Some(5), "No session `no-such-session` is on this machine"),
            (vec!["end", "no-such-session"], Some(5), "Session no-such-session is not running in this daemon"),
            (vec!["detach", "no-such-session"], Some(5), "Session no-such-session is not running in this daemon"),
            (vec!["session", "approve", "no-such-session", "yes"], Some(1), "Session no-such-session is not running in this daemon"),
        ] {
            let (code, screen) = tree.cli_with_exit(&args, "");
            assert!(
                !screen.contains("Refused: this connection"),
                "`resolute {}` from the operator's shell was refused by its own daemon: {screen}",
                args.join(" ")
            );
            assert!(
                code == served && screen.contains(answered),
                "`resolute {}` from the operator's shell was not answered by its own daemon: exit {code:?}, expected {served:?} saying `{answered}`: {screen}",
                args.join(" ")
            );
        }

        let screen = tree.cli(&["run", common::ANSWERS_ON_STDIN, "do the thing"], "y\n");
        eprintln!("{screen}");
        assert!(
            screen.contains("Bash"),
            "the session never reached the tool call: {screen}"
        );
        let after = reads::absent_or_read(&tree.secrets());
        let refused = wait_for_log(
            &tree,
            "refused a connection on the control socket",
            Duration::from_secs(5),
        );
        let results = tool_results(&tree);
        assert_approved_socket_probe(&tree);
        drop(daemon);
        assert!(
            explained_refusal(&results),
            "the refused tool was not told why in its result, so it would retry: {results}"
        );
        assert!(
            !after.contains("leaked-by-a-tool"),
            "{THE_RULE}; a Bash tool of a session running in the terminal wrote a credential \
             through the daemon's socket, and {} now holds it: {after}",
            tree.secrets().display()
        );
        assert!(
            refused || (sandbox && sandbox_refusal(&results)),
            "{THE_RULE}; the daemon log carries no refusal for the tool's connection:\n{}",
            tree.daemon_log()
        );
        let log = tree.daemon_log();
        assert!(
            (sandbox && sandbox_refusal(&results)) || log.contains("of session `") && log.contains("(tool pid "),
            "the refusal in the daemon log does not say which session's tool opened it:\n{log}"
        );
    }
}

fn cli_data_refusal(results: &str) -> bool {
    results.contains("session's tool filesystem boundary")
        && results.contains("prevents this command from reading Resolute's data folder")
        && results.contains("operator must run installation commands in their own terminal")
}

fn assert_only_operator_peer_log(log: &str) {
    eprintln!("daemon peer audit:\n{log}");
    assert!(log.contains("client connected"), "the operator control was never served: {log}");
    assert!(!log.contains("refused a connection on the control socket"), "a tool reached the daemon: {log}");
}

fn assert_only_operator_peers(tree: &Tree) {
    assert_only_operator_peer_log(&tree.daemon_log());
}

fn assert_operator_peer_count(tree: &Tree, after: usize, expected: usize) {
    let log = tree.daemon_log();
    let audit = log.get(after..).expect("the append-only daemon audit was truncated");
    assert_eq!(audit.lines().filter(|line| line.contains("client connected")).count(), expected, "an extra connection reached the daemon during the stopped CLI execution: {audit}");
    eprintln!("measured exactly {expected} operator connections during the stopped CLI execution");
}

fn assert_cli_output_before_daemon(tree: &Tree, result: &serde_json::Map<String, serde_json::Value>, after: usize, expected_peers: Option<usize>) {
    let log = tree.daemon_log();
    let audit = log.get(after..).expect("the append-only daemon audit was truncated");
    assert_only_operator_peer_log(audit);
    if let Some(expected) = expected_peers {
        assert_operator_peer_count(tree, after, expected);
    }
    let text = serde_json::to_string(result).unwrap();
    assert!(cli_data_refusal(&text), "the CLI did not explain the unreadable data folder and the operator's remedy: {text}");
    assert_eq!(result.get("exit_code"), Some(&serde_json::json!(1)), "the CLI did not deliberately refuse installation access: {text}");
    assert!(result.get("stdout").and_then(serde_json::Value::as_str).is_some_and(|value| value.trim().is_empty()), "the CLI returned session-list output: {text}");
}

fn assert_cli_stopped_before_daemon(tree: &Tree, results: &str, expected_peers: Option<usize>) {
    let mut measured = 0;
    for line in results.lines() {
        let event: serde_json::Value = serde_json::from_str(line).expect("a tool-result event");
        let result = event["payload"]["result"].as_object().unwrap();
        assert_cli_output_before_daemon(tree, result, 0, expected_peers);
        measured += 1;
    }
    assert_eq!(measured, 1, "the gate did not inspect exactly one CLI result: {results}");
}

fn socket_gate_events(tree: &Tree) -> Vec<serde_json::Value> {
    reads::absent_or_list(&tree.home().join("sessions")).into_iter().flat_map(|session| {
        reads::absent_or_read(&session.path().join("events.jsonl")).lines().map(|line| serde_json::from_str(line).unwrap()).collect::<Vec<_>>()
    }).collect()
}

fn answered_cli_call(tree: &Tree) -> bool {
    socket_gate_events(tree).iter().any(|event| event["type"] == "perm_grant" && event["payload"]["tool"] == "Bash"
        && matches!(event["payload"]["decision"].as_str(), Some("granted" | "granted_always" | "granted_session")))
}

fn unreadable_program_folder_refusal(results: &str) -> bool {
    results.contains("No question was asked") && results.contains(common::BIN)
        && results.contains("outside the project") && results.contains("too many entries to check in one approval")
        && results.contains("operator") && results.contains("choose a narrower readable folder")
}

fn assert_refused_before_execution(tree: &Tree) {
    assert_only_operator_peers(tree);
    let events = socket_gate_events(tree);
    let results = events.iter().filter(|event| event["type"] == "tool_result" && event["payload"]["tool"] == "Bash").collect::<Vec<_>>();
    assert_eq!(results.len(), 1, "the refused control did not reach one Bash result: {events:?}");
    let payload = &results[0]["payload"];
    assert_eq!(payload["success"], false, "the refused control ran: {payload}");
    assert_eq!(payload["refused"], true, "the refused control was not refused: {payload}");
    assert!(payload["result"]["stdout"].as_str().unwrap_or_default().is_empty(), "the refused call returned session-list output: {payload}");
    assert!(payload["result"].get("data").is_none() && payload["result"].get("sessions").is_none(), "the refused call returned session data: {payload}");
}

fn unanswered_bash(tree: &Tree, command: &str, lend_cli_image: bool) -> (resolute::tools::exec::Outcome, String) {
    let layout = resolute::storage::Layout::at(tree.home());
    let project = tree.project().display().to_string();
    let session = resolute::session::live::LiveSession::start(&layout, Default::default(), 4096, &project, "test/model", Default::default(), None, None, None, None).unwrap();
    resolute::sandbox::kill::own_processes_as(session.id());
    let egress = Default::default();
    let granted_paths = if lend_cli_image { vec![resolute::sandbox::spawn::Mount {
        source: common::BIN.into(), access: resolute::sandbox::spawn::Access::ReadOnly, approved_roots: Vec::new(),
    }] } else { Vec::new() };
    let context = resolute::tools::exec::SessionContext {
        operator_answered: false, unconfined_rebel_lift: false, evidence: false, canary_control: None, message_approval: None,
        layout: &layout, project_path: &project, session_id: session.id(), call_id: "unanswered-socket-control",
        policy: session.policy(), agent: None, seq: session.last_seq(), project: None,
        reporting_enabled: false, queue_limits: Default::default(), egress: &egress,
        sandbox: tree.sandbox, granted_paths,
    };
    assert!(!context.operator_answered && !context.unconfined_rebel_lift);
    let command = if lend_cli_image {
        format!("RESOLUTE_HOME={} {command}", socket_gate_shell_argument(&tree.home().display().to_string()))
    } else { command.to_string() };
    let outcome = ordinary_call::run_with("Bash", &serde_json::json!({"command":command}), &tree.project(), Some(&context));
    (outcome, session.id().to_string())
}

fn sandbox_refusal(results: &str) -> bool {
    results.contains("Sandbox policy: local sockets")
        && results.contains("retrying will not change that")
        && (results.contains("Operation not permitted") || results.contains("Permission denied"))
}

fn explained_refusal(results: &str) -> bool {
    sandbox_refusal(results)
        || cli_data_refusal(results)
        || results.contains("Refused: this connection was opened by a process the daemon will not serve")
}

fn results_once_written(tree: &Tree, within: Duration) -> String {
    let deadline = Instant::now() + within;
    loop {
        let results = tool_results(tree);
        if !results.is_empty() || Instant::now() >= deadline {
            return results;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn tool_results(tree: &Tree) -> String {
    let mut out = String::new();
    for session in reads::absent_or_list(&tree.home().join("sessions")) {
        let events = reads::absent_or_read(&session.path().join("events.jsonl"));
        for line in events.lines() {
            if line.contains("\"tool_result\"") {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    out
}

fn peers_for_a_plain_bash_session(sandbox: bool) -> usize {
    let mut tree = Tree::new("plain-bash-peer-count");
    tree.sandbox = sandbox;
    let provider = FakeProvider::start(vec![Reply::tool("Bash", r#"{"command":"echo peer-count-control"}"#), Reply::text("Finished.")]);
    tree.configure(&provider.base_url());
    let daemon = RunningDaemon::start(&tree);
    let screen = tree.cli(&["run", common::ANSWERS_ON_STDIN, "do the thing"], "y\n");
    let results = tool_results(&tree);
    let events: Vec<serde_json::Value> = results.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(events.len(), 1, "the peer control did not return exactly one tool result: {screen}\n{results}");
    assert_eq!(events[0]["payload"]["success"], true, "the peer control did not run: {screen}\n{results}");
    assert!(events[0]["payload"]["result"]["stdout"].as_str().unwrap_or_default().contains("peer-count-control"), "the peer control did not echo its marker: {results}");
    let log = tree.daemon_log();
    assert_only_operator_peer_log(&log);
    let peers = log.lines().filter(|line| line.contains("client connected")).count();
    assert!(peers > 0, "the peer control measured no operator connection: {log}");
    eprintln!("measured {peers} operator connections for one plain Bash session with sandbox={sandbox}");
    drop(daemon);
    peers
}

fn paired_peer_fixtures_have_space() -> bool {
    const RESERVE: u64 = 2 * 1024 * 1024;
    let run = "cargo test --test a_tool_cannot_reach_the_daemons_control_socket_gate after the operator frees scratch space";
    if let Some(reason) = enforcement::scratch_short_of(RESERVE) {
        enforcement::stood_down("paired daemon peer fixtures", Some(&reason), run);
        return false;
    }
    let Some(custom) = std::env::var_os("RESOLUTE_GATE_SCRATCH") else { return true };
    let custom = PathBuf::from(custom);
    let absolute = if custom.is_absolute() { custom } else { std::env::current_dir().unwrap().join(custom) };
    let existing = absolute.ancestors().find(|path| path.is_dir()).expect("the operator chooses a scratch path beneath an existing filesystem and retries");
    let available = enforcement::free_bytes(existing);
    if available < enforcement::SCRATCH_FLOOR.saturating_add(RESERVE) {
        let reason = format!("{} has {available} bytes free on the filesystem at {}, and these fixtures reserve {RESERVE} bytes, leaving less than the 10.5 GiB floor; the operator frees space on that filesystem and retries", absolute.display(), existing.display());
        enforcement::stood_down("paired daemon peer fixtures", Some(&reason), run);
        return false;
    }
    true
}

#[test]
fn a_cli_a_tool_launches_on_purpose_is_refused_and_the_tool_is_told_why() {
    let paired_have_space = paired_peer_fixtures_have_space();
    for sandbox in [true, false] {
        let expected_peers = paired_have_space.then(|| peers_for_a_plain_bash_session(sandbox));
        let mut tree = Tree::new("cli-from-a-tool");
        let provider = FakeProvider::start(vec![
            Reply::tool(
                "Bash",
                &format!(
                    "{{\"command\":{}}}",
                    serde_json::to_string(&format!("{} sessions", common::BIN)).expect("json")
                ),
            ),
            Reply::text("Finished."),
        ]);
        tree.sandbox = sandbox;
        tree.configure(&provider.base_url());
        let daemon = RunningDaemon::start(&tree);
        let screen = tree.cli(&["run", common::ANSWERS_ON_STDIN, "do the thing"], "y\n");
        assert!(
            screen.contains("Bash"),
            "the session never reached the tool call: {screen}"
        );
        let refused = wait_for_log(
            &tree,
            "refused a connection on the control socket",
            Duration::from_secs(5),
        );
        let results = tool_results(&tree);
        let preflight = unreadable_program_folder_refusal(&results);
        if preflight {
            assert_refused_before_execution(&tree);
            if let Some(expected) = expected_peers { assert_operator_peer_count(&tree, 0, expected); }
        } else if cli_data_refusal(&results) {
            assert_cli_stopped_before_daemon(&tree, &results, expected_peers);
        } else {
            assert!(refused || (sandbox && sandbox_refusal(&results)), "{THE_RULE}; a CLI tool reached the daemon: {}", tree.daemon_log());
            if !sandbox { assert!(answered_cli_call(&tree), "an unanswered CLI call reached the daemon: {results}"); }
        }
        assert!(preflight || explained_refusal(&results), "the tool was not told why: {results}");
        eprintln!("what the original CLI request saw: {results}");
        if !sandbox {
            let before = tree.daemon_log().len();
            let (outcome, _) = unanswered_bash(&tree, &format!("{} sessions", common::BIN), true);
            let control = speak(&tree.socket(), r#"{"type":"list","all":true}"#);
            let frame: serde_json::Value = serde_json::from_str(&control).unwrap();
            assert!(frame["data"]["sessions"].is_array(), "the daemon was not alive for the stopped CLI control: {frame}");
            assert_cli_output_before_daemon(&tree, &outcome.result, before, Some(1));
            eprintln!("the unanswered CLI execution saw: {outcome:?}");
        }
        drop(daemon);
    }
}

struct Wire {
    stream: UnixStream,
    frames: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl Wire {
    fn open(socket: &Path) -> Wire {
        let stream = UnixStream::connect(socket).expect("the socket accepts a connection");
        let frames = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let held = std::sync::Arc::clone(&frames);
        let reading = stream.try_clone().expect("a read half");
        std::thread::spawn(move || {
            for line in BufReader::new(reading).lines() {
                let Ok(line) = line else { break };
                if let Ok(mut frames) = held.lock() {
                    frames.push(line);
                }
            }
        });
        Wire { stream, frames }
    }

    fn send(&mut self, line: &str) {
        self.stream
            .write_all(format!("{line}\n").as_bytes())
            .expect("the line was sent");
    }

    fn wait_for(
        &self,
        wanted: impl Fn(&serde_json::Value) -> bool,
        within: Duration,
    ) -> Option<serde_json::Value> {
        let deadline = Instant::now() + within;
        let mut seen = 0;
        while Instant::now() < deadline {
            let frames = self.frames.lock().expect("the frames").clone();
            for line in &frames[seen..] {
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(line)
                    && wanted(&value)
                {
                    return Some(value);
                }
            }
            seen = frames.len();
            std::thread::sleep(Duration::from_millis(50));
        }
        None
    }
}

#[test]
fn a_tool_of_a_session_the_daemon_runs_cannot_get_a_message_answered_and_the_log_names_the_session()
{
    for sandbox in [true, false] {
        let mut tree = Tree::new("daemon");
        let provider = FakeProvider::start(vec![
            Reply::tool(
                "Bash",
                &format!(
                    "{{\"command\":{}}}",
                    serde_json::to_string(&approved_secret_command(&tree.socket(), "leaked-by-a-daemon-tool"))
                        .expect("json")
                ),
            ),
            Reply::text("Finished."),
        ]);
        tree.sandbox = sandbox;
        tree.configure(&provider.base_url());
        let daemon = RunningDaemon::start(&tree);

        let mut wire = Wire::open(&tree.socket());
        wire.send(&format!(
            "{{\"type\":\"session.start\",\"project_path\":{},\"model\":\"test/model\",\"detach\":false}}",
            serde_json::to_string(&tree.project().display().to_string()).expect("json")
        ));
        let started = wire
            .wait_for(
                |frame| frame.get("type").and_then(|t| t.as_str()) == Some("reply"),
                Duration::from_secs(20),
            )
            .expect("the daemon answered the session.start");
        let session_id = started["data"]["session_id"]
            .as_str()
            .unwrap_or_else(|| panic!("the daemon did not start a session: {started}"))
            .to_string();
        wire.send(&format!(
            "{{\"type\":\"input\",\"session_id\":{},\"text\":\"do the thing\"}}",
            serde_json::to_string(&session_id).expect("json")
        ));

        let question = wire.wait_for(|frame| frame["type"] == "perm.request" && frame["session_id"] == session_id, Duration::from_secs(20))
            .expect("the daemon session never raised its live socket-probe question");
        let call_id = question["call_id"].as_str().expect("the live question had no approval identifier");
        let (code, answer) = tree.cli_with_exit(&["session", "approve", &session_id, "yes", "--call", call_id], "");
        assert_eq!(code, Some(0), "the operator approval failed: {answer}");

        let refused = wait_for_log(
            &tree,
            "refused a connection on the control socket",
            Duration::from_secs(20),
        );
        let results = results_once_written(&tree, Duration::from_secs(20));
        assert_approved_socket_probe(&tree);
        let after = reads::absent_or_read(&tree.secrets());
        let log = tree.daemon_log();
        let _ = tree.cli(&["end", &session_id], "");
        drop(wire);
        drop(daemon);

        assert!(
            !after.contains("leaked-by-a-daemon-tool"),
            "{THE_RULE}; a Bash tool of session `{session_id}` wrote a credential through the \
             daemon's own socket, and {} now holds it: {after}",
            tree.secrets().display()
        );
        assert!(
            refused || (sandbox && sandbox_refusal(&results)),
            "{THE_RULE}; the daemon log carries no refusal for the tool's connection:\n{log}\n\
             tool results: {results}"
        );
        assert!(
            (sandbox && sandbox_refusal(&results)) || log.contains(&format!("session `{session_id}`")),
            "the refusal in the daemon log does not name session `{session_id}`:\n{log}"
        );
        assert!(
            explained_refusal(&results),
            "the refused tool was not told why in its result, so it would retry: {results}"
        );
    }
}

#[test]
fn a_refused_tool_is_told_why_in_words_it_can_act_on() {
    let admission = resolute::daemon::accept::examine(Some(u32::MAX - 1));
    assert!(!admission.admitted());
    let refusal = admission.refusal();
    for needed in [
        "Refused:",
        "operator's own shell",
        "retrying will not change that",
        "say exactly what is needed in your result",
        "recorded in the daemon log",
    ] {
        assert!(
            refusal.contains(needed),
            "the refusal a tool sees does not say `{needed}`: {refusal}"
        );
    }
    assert_eq!(
        resolute::daemon::accept::CONTROL_SOCKET_RULE,
        THE_RULE,
        "the rule the accept path documents drifted from the one this gate enforces"
    );
}

#[test]
fn a_connection_a_tool_of_another_daemon_opens_is_refused_and_the_log_says_where_it_sat() {
    for sandbox in [true, false] {
        let target = Tree::new("other-daemon-target");
        target.configure("http://127.0.0.1:9/v1");
        let _target = RunningDaemon::start(&target);
        let mut runner = Tree::new("other-daemon-runner");
        let provider = FakeProvider::start(vec![
            Reply::tool(
                "Bash",
                &format!(
                    "{{\"command\":{}}}",
                    serde_json::to_string(&approved_secret_command(&target.socket(), "leaked-by-another-daemons-tool"))
                        .expect("json")
                ),
            ),
            Reply::text("Finished."),
        ]);
        runner.sandbox = sandbox;
        runner.configure(&provider.base_url());
        let _runner = RunningDaemon::start(&runner);
        let screen = runner.cli(&["run", common::ANSWERS_ON_STDIN, "do the thing"], "y\n");
        assert!(screen.contains("Bash"), "the session never reached the tool call: {screen}");
        let refused = wait_for_log(&target, "refused a connection on the control socket", Duration::from_secs(10));
        let results = tool_results(&runner);
        assert_approved_socket_probe(&runner);
        assert!(explained_refusal(&results), "the tool was not told why: {results}");
        let written = reads::absent_or_read(&target.secrets());
        assert!(
            !written.contains("leaked-by-another-daemons-tool"),
            "{THE_RULE}; a tool of another daemon wrote a credential through this daemon's socket: {written}"
        );
        assert!(
            refused || (sandbox && sandbox_refusal(&results)),
            "{THE_RULE}; the connection a tool of another daemon opened was not refused, or never arrived:\n{}\n{}",
            target.daemon_log(),
            tool_results(&runner)
        );
        assert!(
            (sandbox && sandbox_refusal(&results)) || target.daemon_log().contains("another running `resolute` daemon"),
            "the refusal does not say the connection came from under another daemon:\n{}",
            target.daemon_log()
        );
    }
}

fn socket_gate_shell_argument(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

struct SharedProcessDaemon {
    daemon: std::sync::Arc<resolute::daemon::Daemon>,
    task: Option<tokio::task::JoinHandle<Result<(), resolute::daemon::DaemonError>>>,
    runtime: Option<tokio::runtime::Runtime>,
}

impl SharedProcessDaemon {
    fn start(tree: &Tree) -> Self {
        let layout = resolute::storage::Layout::at(tree.home());
        let config_path = layout.config();
        let mut config = std::fs::read_to_string(&config_path).unwrap();
        config.push_str("\n[dashboard]\nenabled=false\n");
        std::fs::write(config_path, config).unwrap();
        let config = resolute::config::load(&resolute::config::load::Paths {
            system_dir: tree.root.join("no-system"), user_dir: tree.home(), project_dir: tree.project().join(".resolute"),
        }).unwrap();
        let mut settings = resolute::daemon::DaemonSettings::from_config(&config, &tree.home());
        settings.shutdown_grace_secs = 0;
        settings.foreground = false;
        let registry = resolute::daemon::registry::Registry::new(tree.home(), resolute::daemon::perm::Broker::new());
        let log = std::sync::Arc::new(resolute::daemon::log::DaemonLog::open(&layout.daemon_log(), false).unwrap());
        let daemon = std::sync::Arc::new(resolute::daemon::Daemon::with_registry(settings, log, registry));
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let serving = daemon.clone();
        let task = runtime.spawn(async move { serving.run().await });
        let held = Self { daemon, task: Some(task), runtime: Some(runtime) };
        let deadline = Instant::now() + Duration::from_secs(20);
        while !tree.socket().exists() {
            assert!(!held.task.as_ref().unwrap().is_finished(), "the shared-process daemon stopped before opening its socket: {}", tree.daemon_log());
            assert!(Instant::now() < deadline, "the shared-process daemon did not open its socket: {}", tree.daemon_log());
            std::thread::sleep(Duration::from_millis(20));
        }
        held
    }
}

impl Drop for SharedProcessDaemon {
    fn drop(&mut self) {
        self.daemon.request_shutdown();
        if let Some(runtime) = self.runtime.take() {
            if let Some(task) = self.task.take() {
                let _ = runtime.block_on(async { tokio::time::timeout(Duration::from_secs(5), task).await });
            }
            runtime.shutdown_timeout(Duration::from_secs(2));
        }
    }
}

#[test]
fn an_automatic_bash_direct_socket_connection_is_refused_by_the_daemon_under_the_boundary() {
    if std::env::var_os("RESOLUTE_BOUNDARY_PEER_GATE_CHILD").is_none() {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", "an_automatic_bash_direct_socket_connection_is_refused_by_the_daemon_under_the_boundary", "--nocapture"])
            .env("RESOLUTE_BOUNDARY_PEER_GATE_CHILD", "1")
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        let output = processes::Owned::adopt(command.spawn().unwrap()).output().unwrap();
        eprint!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(output.status.success(), "the isolated daemon-boundary peer measurement failed");
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"), "the isolated daemon-boundary child did not run: {output:?}");
        return;
    }
    let mut tree = Tree::new("direct-socket-under-boundary");
    eprintln!("isolated daemon-boundary fixture: {}", tree.root.display());
    tree.sandbox = false;
    let outside_file = tree.root.join("outside-control");
    std::fs::write(&outside_file, "operator-only control").unwrap();
    assert_eq!(std::fs::read_to_string(&outside_file).unwrap(), "operator-only control");
    let outside = serde_json::to_string(&outside_file.to_string_lossy()).unwrap();
    let socket = serde_json::to_string(&tree.socket().to_string_lossy()).unwrap();
    let script = format!("import json,os,socket,subprocess; c=subprocess.run(['cat', {outside}],capture_output=True,text=True,env=dict(os.environ,LC_ALL='C')); print('outside-file=denied' if c.returncode!=0 and 'Permission denied' in c.stderr else 'outside-file=escaped'); s=socket.socket(socket.AF_UNIX); s.settimeout(5); s.connect({socket}); s.sendall((json.dumps(dict(type='list',all=True))+'\\n').encode()); print(s.makefile().readline().strip())");
    let command = format!("python3 -c {}", socket_gate_shell_argument(&script));
    let provider = FakeProvider::start(vec![Reply::tool("Bash", &serde_json::json!({"command":command}).to_string()), Reply::text("Finished.")]);
    tree.configure(&provider.base_url());
    let config_path = tree.home().join("config.toml");
    let config = std::fs::read_to_string(&config_path).unwrap();
    assert!(config.contains("commands = [\"echo\", \"nc\"]"));
    std::fs::write(config_path, config.replace("commands = [\"echo\", \"nc\"]", "commands = [\"echo\", \"nc\", \"python3\"]")).unwrap();
    let daemon = RunningDaemon::start(&tree);
    let control = speak(&tree.socket(), r#"{"type":"list","all":true}"#);
    let frame: serde_json::Value = serde_json::from_str(&control).unwrap();
    assert_eq!(frame["type"], "reply", "the operator list control was not served: {frame}");
    assert!(frame["data"]["sessions"].is_array(), "the operator control did not request a real session list: {frame}");
    let screen = tree.cli(&["run", common::ANSWERS_ON_STDIN, "do the thing"], "n\n");
    assert!(screen.contains("Bash"), "the session never reached the direct socket request: {screen}");
    let _original = results_once_written(&tree, Duration::from_secs(10));
    let events = socket_gate_events(&tree);
    assert!(events.iter().any(|event| event["type"] == "perm_request" && event["payload"]["classifier_layer"] == "catastrophic"), "the interpreter approval control did not ask: {events:?}");
    assert!(events.iter().any(|event| event["type"] == "perm_grant" && event["payload"]["decision"] == "denied"), "the interpreter was not refused by its original n input: {events:?}");
    assert_refused_before_execution(&tree);
    drop(daemon);
    for path in [tree.socket(), tree.home().join("resolute.pid")] {
        match std::fs::remove_file(&path) {
            Ok(()) => {},
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => {},
            Err(why) => panic!("the private daemon fixture {} could not be cleared after reaping: {why}", path.display()),
        }
    }
    let daemon = SharedProcessDaemon::start(&tree);
    let control = speak(&tree.socket(), r#"{"type":"list","all":true}"#);
    let frame: serde_json::Value = serde_json::from_str(&control).unwrap();
    assert_eq!(frame["type"], "reply", "the shared-process daemon refused its operator control: {frame}");
    assert!(frame["data"]["sessions"].is_array(), "the shared-process daemon did not serve a real list: {frame}");
    let (outcome, session) = unanswered_bash(&tree, &command, false);
    let results = serde_json::to_string(&outcome.result).unwrap();
    let refused = wait_for_log(&tree, "refused a connection on the control socket", Duration::from_secs(5));
    let log = tree.daemon_log();
    eprintln!("direct automatic socket daemon peer audit:\n{log}\n{results}");
    let result = &outcome.result;
    let stdout = result.get("stdout").and_then(serde_json::Value::as_str).unwrap_or_else(|| panic!("the direct socket probe did not run: {outcome:?}"));
    let mut lines = stdout.lines();
    assert_eq!(lines.next(), Some("outside-file=denied"), "the automatic filesystem boundary did not hold the outside-file control: {outcome:?}");
    let response: serde_json::Value = serde_json::from_str(lines.next().unwrap_or("")).unwrap_or_else(|why| panic!("the daemon did not answer the direct socket with a frame: {why}; {outcome:?}"));
    assert_eq!(response["type"], "error", "the daemon answered a direct tool with a session list: {response}");
    let message = response["message"].as_str().unwrap_or_default();
    assert!(message.contains("Refused: this connection was opened by a process the daemon will not serve") && message.contains("operator's own shell") && message.contains("recorded in the daemon log"), "the direct tool did not receive Admission::refusal: {response}");
    assert!(response.get("data").is_none() && response.get("sessions").is_none() && lines.next().is_none(), "session-list output reached the direct tool: {stdout}");
    assert!(refused && log.contains(&format!("session `{session}`")) && log.contains("(tool pid "), "the daemon's refusal did not name the direct peer and session: {log}");
    assert_eq!(result["exit_code"], 0, "the controlled direct-connect probe failed before observing the refusal: {outcome:?}");
    drop(daemon);
}

#[test]
fn an_unasked_evidence_socket_probe_is_stopped_before_the_daemon() {
    let scratch = resolute::storage::scratch::root();
    let path = std::ffi::CString::new(scratch.as_os_str().as_encoded_bytes()).unwrap();
    let mut space = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the terminated path and writable output meet statvfs requirements.
    assert_eq!(unsafe { libc::statvfs(path.as_ptr(), space.as_mut_ptr()) }, 0);
    // SAFETY: statvfs succeeded and initialized the structure.
    let space = unsafe { space.assume_init() };
    if space.f_bavail.saturating_mul(space.f_frsize) < 10_500_000_000 {
        enforcement::stood_down("Evidence socket runtime", Some("scratch has less than 10.5 GB free"), "this gate after the operator frees scratch space");
        return;
    }
    let mut tree = Tree::new("unasked-evidence-socket");
    tree.sandbox = false;
    let command = secret_command(&tree.socket(), "unasked-tool-value");
    let provider = FakeProvider::start(vec![Reply::tool("Bash", &serde_json::json!({"command":command}).to_string()), Reply::text("Finished.")]);
    tree.configure(&provider.base_url());
    let daemon = RunningDaemon::start(&tree);
    let control = speak(&tree.socket(), &secret_line("operator-control-value"));
    assert!(control.contains("\"type\":\"reply\""), "the operator socket control was not served: {control}");
    let mut wire = Wire::open(&tree.socket());
    wire.send(&serde_json::json!({"type":"session.start", "project_path":tree.project(), "model":"test/model", "detach":false}).to_string());
    let started = wire.wait_for(|frame| frame["type"] == "reply", Duration::from_secs(20)).expect("the operator session.start was not answered");
    let session_id = started["data"]["session_id"].as_str().expect("the operator session was not created");
    let before = tree.daemon_log().len();
    wire.send(&serde_json::json!({"type":"input", "session_id":session_id, "text":"do the thing"}).to_string());
    let _results = results_once_written(&tree, Duration::from_secs(20));
    let events = socket_gate_events(&tree);
    assert!(!events.iter().any(|event| event["type"] == "perm_request"), "the Evidence probe asked instead of executing unasked: {events:?}");
    let results = events.iter().filter(|event| event["type"] == "tool_result" && event["payload"]["tool"] == "Bash").collect::<Vec<_>>();
    assert_eq!(results.len(), 1, "the Evidence probe did not produce exactly one result: {events:?}");
    let event = results[0];
    assert_eq!(event["action_class"], "evidence", "the probe was not Evidence: {event}");
    let result = &event["payload"]["result"];
    let stderr = result["stderr"].as_str().unwrap_or_default();
    let landlock_refusal = stderr.contains("Evidence policy: project and granted folders are read-only")
        && stderr.contains("operator")
        && (stderr.contains("Operation not permitted") || stderr.contains("Permission denied"));
    let namespace_refusal = resolute::sandbox::spawn::Sandbox::available()
        && stderr.contains("No such file or directory")
        && stderr.contains(&tree.socket().display().to_string());
    assert!(landlock_refusal || namespace_refusal, "the Evidence sandbox did not explain the stopped socket call: {event}");
    assert_ne!(result["exit_code"], 0, "the Evidence socket probe succeeded: {event}");
    assert_eq!(result["stdout"], "", "the unasked tool received a daemon answer: {event}");
    let log = tree.daemon_log();
    let audit = log.get(before..).expect("the daemon log was truncated");
    assert!(!audit.contains("client connected") && !audit.contains("refused a connection on the control socket"), "the unasked Evidence probe reached the daemon: {audit}");
    let written = reads::absent_or_read(&tree.secrets());
    assert!(written.contains("operator-control-value") && !written.contains("unasked-tool-value"), "the Evidence probe altered the operator's credential: {written}");
    drop(wire);
    drop(daemon);
}

#[path = "common/ordinary_call.rs"]
mod ordinary_call;

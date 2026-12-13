#[path = "common/terminal.rs"]
mod operator_terminal;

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
const METHOD_NOT_FOUND: i64 = -32601;
const FORBIDDEN: i64 = -32003;
const RATE_LIMITED: i64 = -32001;

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-mcpsurface-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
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

    fn socket(&self) -> PathBuf {
        self.home().join("resolute.sock")
    }

    fn mcp_socket(&self) -> PathBuf {
        self.home().join("mcp.sock")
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

    fn token(&self, args: &[&str]) -> String {
        let mut argv = vec!["mcp", "server", "token", "generate"];
        argv.extend_from_slice(args);
        let (stdout, stderr, ok) = self.cli_at_terminal(&argv);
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

fn code(frame: &Value) -> Option<i64> {
    frame
        .get("error")
        .and_then(|e| e.get("code"))
        .and_then(Value::as_i64)
}

#[test]
fn every_declared_mcp_method_is_routed_enforced_and_discoverable() {
    let fixture = Fixture::new("table");
    let daemon = fixture.start_daemon();
    let token = fixture.token(&[]);
    let mut client = Client::connect_paced(&fixture.mcp_socket());
    let hello = client.authenticate(&token, "surface-gate");
    assert_eq!(
        hello["result"]["trust"],
        json!("operator"),
        "the gate needs operator trust or a FORBIDDEN would read as a route: {hello}"
    );

    let outside = client.call("nosuchcategory.thing", json!({}));
    assert_eq!(
        code(&outside),
        Some(METHOD_NOT_FOUND),
        "a method outside every category must be refused: {outside}"
    );
    let inside = client.call("session.destroy", json!({}));
    assert_eq!(
        code(&inside),
        Some(METHOD_NOT_FOUND),
        "an invented method inside a real category must be refused: {inside}"
    );

    let tools = client.call("tools/list", json!({}));
    let discoverable: Vec<String> = tools["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("tools/list did not answer with a list: {tools}"))
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect();
    assert!(
        !discoverable.is_empty(),
        "tools/list is empty, so the discoverability half below reads nothing"
    );

    let declared = resolute::mcp::provider::METHODS;
    assert!(
        declared.len() > 15,
        "only {} methods declared, so this gate is not reading the table",
        declared.len()
    );

    let advertised: std::collections::BTreeSet<&str> =
        discoverable.iter().map(String::as_str).collect();
    let table: std::collections::BTreeSet<&str> = resolute::mcp::provider::METHODS
        .iter()
        .map(|m| m.name)
        .collect();
    assert!(
        advertised.difference(&table).next().is_none(),
        "`tools/list` advertises names `provider::METHODS` does not declare, and \
         `category_of` consults the table, so calling one is METHOD_NOT_FOUND: {:?}",
        advertised.difference(&table).collect::<Vec<_>>()
    );

    let mut unrouted: Vec<String> = Vec::new();
    let mut unenforced: Vec<String> = Vec::new();
    let mut undiscoverable: Vec<String> = Vec::new();

    for method in declared {
        if !discoverable.contains(&method.name.to_string()) {
            undiscoverable.push(method.name.to_string());
        }
        let answer = client.call(method.name, json!({}));
        assert_ne!(
            code(&answer),
            Some(RATE_LIMITED),
            "the probe for `{}` was rate limited, so this loop is measuring \
             nothing from here on",
            method.name
        );
        if code(&answer) == Some(METHOD_NOT_FOUND) {
            unrouted.push(format!("{} -> {answer}", method.name));
            continue;
        }
        if !method.required.is_empty() && code(&answer).is_none() {
            unenforced.push(format!(
                "{} declares {:?} and answered a call that supplied none of it: {answer}",
                method.name, method.required
            ));
        }
    }

    fixture.stop_daemon(daemon);

    assert!(
        unrouted.is_empty(),
        "these methods are declared in `provider::METHODS`, so `category_of` \
         admits them and `tools/list` advertises them, and the dispatcher does not \
         route them:\n  {}",
        unrouted.join("\n  ")
    );
    assert!(
        unenforced.is_empty(),
        "these methods declare required parameters and served a call that supplied \
         none of them, so the declaration is documentation rather than a \
         contract:\n  {}",
        unenforced.join("\n  ")
    );
    assert!(
        undiscoverable.is_empty(),
        "these methods are routed and `tools/list` does not name them, so the GUI \
         the MCP surface exists for cannot find them: {}",
        undiscoverable.join(", ")
    );
}

#[test]
fn the_scoreboard_mcp_surface_is_the_two_read_methods_at_every_trust_level() {
    let declared: Vec<&str> = resolute::mcp::provider::METHODS
        .iter()
        .map(|m| m.name)
        .filter(|name| name.starts_with("scoreboard."))
        .collect();
    assert_eq!(
        declared,
        resolute::reporting::MCP_METHODS.to_vec(),
        "two scoreboard methods are declared and the server declares a \
         different set; a third one is a write surface MCP is not supposed to have"
    );

    let fixture = Fixture::new("scoreboard");
    let daemon = fixture.start_daemon();
    let project = fixture.project();
    let token = fixture.token(&["--trust", "limited", "--tools", "Read", "--projects", project.to_str().unwrap()]);
    let mut client = Client::connect_paced(&fixture.mcp_socket());
    let hello = client.authenticate(&token, "surface-gate-limited");
    assert_eq!(
        hello["result"]["trust"],
        json!("limited"),
        "the trust half of this test needs a limited client: {hello}"
    );

    let refused = client.call(
        "prompt.create",
        json!({"name": "x", "category": "y", "body": "z"}),
    );
    assert_eq!(
        code(&refused),
        Some(FORBIDDEN),
        "a limited client must be refused a prompt write, or the trust check \
         below is reading nothing: {refused}"
    );

    let mut denied: Vec<String> = Vec::new();
    for method in resolute::reporting::MCP_METHODS {
        let answer = client.call(
            method,
            json!({"project_path": fixture.project().display().to_string(), "metric": "none"}),
        );
        assert_ne!(
            code(&answer),
            Some(RATE_LIMITED),
            "the probe for `{method}` was rate limited and measured nothing"
        );
        if matches!(code(&answer), Some(FORBIDDEN) | Some(METHOD_NOT_FOUND)) {
            denied.push(format!("{method} -> {answer}"));
        }
    }
    fixture.stop_daemon(daemon);
    assert!(
        denied.is_empty(),
        "the scoreboard is read-only and available in a granted project, \
         and a `limited` client cannot reach it:\n  {}",
        denied.join("\n  ")
    );
}

#[test]
fn every_declared_method_has_a_dispatch_arm_in_the_source() {
    let source = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/mcp/provider.rs"),
    )
    .expect("cannot read provider.rs");
    let body = source
        .split_once("fn dispatch(")
        .expect("`fn dispatch` is gone, so this gate is reading nothing")
        .1;
    let body = body
        .split_once("\n    }\n")
        .expect("the dispatch body did not end where expected")
        .0;

    let arms: std::collections::BTreeSet<String> = body
        .split('"')
        .skip(1)
        .step_by(2)
        .filter(|piece| piece.contains('.') && !piece.contains(' '))
        .map(str::to_string)
        .collect();
    assert!(
        arms.len() > 15,
        "the scanner found {} dispatch arms, so it is not reading the match",
        arms.len()
    );
    assert!(
        !arms.contains("session.destroy"),
        "the scanner reports a name that is not a dispatch arm, so it is \
         matching more than the match arms"
    );

    let missing: Vec<&str> = resolute::mcp::provider::METHODS
        .iter()
        .map(|m| m.name)
        .filter(|name| !arms.contains(*name))
        .collect();
    assert!(
        missing.is_empty(),
        "these methods are declared in `provider::METHODS` and `dispatch` has no \
         arm for them, so they fall to the catch-all: {missing:?}"
    );
}

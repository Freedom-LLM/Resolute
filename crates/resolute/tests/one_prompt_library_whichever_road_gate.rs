#[path = "common/terminal.rs"]
mod operator_terminal;

#[path = "common/mcp.rs"]
mod mcp_client;
use mcp_client::Client;

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::json;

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
            "resolute-onelibrary-{tag}-{}-{}",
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
            format!("[daemon]\nshutdown_grace_secs = 1\n\n[mcp_server]\nenabled = true\n\n[stores]\nprompts = \"{}\"\n", root.join("elsewhere").display()),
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

    fn cli(&self, args: &[&str]) -> (String, bool) {
        self.cli_with_stdin(args, std::process::Stdio::null())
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
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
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

    fn token(&self) -> String {
        let (text, ok) = self.cli_at_terminal(&["mcp", "server", "token", "generate"]);
        assert!(ok, "token generate failed: {text}");
        text.lines()
            .map(str::trim)
            .find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit()))
            .unwrap_or_else(|| panic!("no token in: {text:?}"))
            .to_string()
    }

    fn kept(&self) -> PathBuf {
        self.root.join("elsewhere").join("library.db")
    }

    fn at_home(&self) -> PathBuf {
        self.home().join("prompts").join("library.db")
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


#[test]
fn gate_a_prompt_made_at_the_terminal_lands_in_the_library_the_configuration_names() {
    let fixture = Fixture::new("terminal");
    let (made, ok) = fixture.cli(&["prompt", "new", "terminal-road", "--category", "roads", "--body", "b"]);
    let (listed, _) = fixture.cli(&["prompt", "list"]);
    println!("{made}\n{listed}");
    assert!(ok, "{made}");
    assert!(fixture.kept().is_file(), "the prompt did not go to the library `stores.prompts` names: {made}");
    assert!(!fixture.at_home().exists(), "a second library was made at home: {made}");
    assert!(listed.contains("terminal-road"), "{listed}");
}

#[test]
fn gate_a_prompt_made_over_mcp_lands_in_the_same_library_the_terminal_reads() {
    let fixture = Fixture::new("mcp");
    let daemon = fixture.start_daemon();
    let token = fixture.token();
    let mut client = Client::connect_paced(&fixture.mcp_socket());
    let hello = client.call("initialize", json!({"token": token, "clientInfo": {"name": "one-library-gate"}}));
    assert_eq!(hello["result"]["trust"], "operator", "{hello}");
    let created = client.call("prompt.create", json!({"name": "mcp-road", "category": "roads", "body": "hello"}));
    drop(daemon);
    let (listed, _) = fixture.cli(&["prompt", "list"]);
    println!("{created}\n{listed}");
    assert!(created.get("error").is_none(), "{created}");
    assert!(fixture.kept().is_file(), "an MCP client's prompt did not go to the library the page uses: {created}");
    assert!(!fixture.at_home().exists(), "an MCP client's prompt went to a second library at home: {created}");
    assert!(listed.contains("mcp-road"), "the terminal does not see what an MCP client wrote: {listed}");
}

#[test]
fn gate_a_rename_at_the_terminal_keeps_the_body_and_opens_no_editor() {
    let fixture = Fixture::new("rename");
    let (made, ok) = fixture.cli(&["prompt", "new", "old-name", "--category", "roads", "--body", "kept body"]);
    assert!(ok, "{made}");
    let id = made
        .rsplit("as id ")
        .next()
        .and_then(|tail| tail.trim().trim_end_matches('.').parse::<i64>().ok())
        .unwrap_or_else(|| panic!("no id in: {made}"));
    let out = Command::new(BIN)
        .args(["prompt", "edit", &id.to_string(), "--name", "new-name"])
        .current_dir(fixture.project())
        .env("RESOLUTE_HOME", fixture.home())
        .env("NO_COLOR", "1")
        .env("EDITOR", "false")
        .stdin(Stdio::null())
        .output()
        .expect("the binary did not run");
    let renamed = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let (shown, _) = fixture.cli(&["prompt", "show", &id.to_string()]);
    println!("{renamed}\n{shown}");
    assert!(out.status.success(), "a rename asked for an editor: {renamed}");
    assert!(shown.contains("new-name"), "{shown}");
    assert!(shown.contains("kept body"), "the rename lost the body: {shown}");
}

fn page_store_call(socket: &std::path::Path, message: serde_json::Value) -> serde_json::Value {
    use std::io::{BufRead, BufReader, Write};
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

#[test]
fn gate_a_library_moved_in_the_configuration_is_the_one_the_page_writes_without_a_restart() {
    let fixture = Fixture::new("moved");
    let _daemon = fixture.start_daemon();
    let before = page_store_call(&fixture.socket(), json!({"type": "store", "store": "prompts", "action": "create", "args": {"name": "before-move", "category": "roads", "body": "b"}}));
    assert!(fixture.kept().is_file(), "the control failed: the page did not write the configured library: {before}");

    let moved = fixture.root.join("moved-to");
    std::fs::write(
        fixture.home().join("config.toml"),
        format!("[daemon]\nshutdown_grace_secs = 1\n\n[mcp_server]\nenabled = true\n\n[stores]\nprompts = \"{}\"\n", moved.display()),
    )
    .unwrap();
    let after = page_store_call(&fixture.socket(), json!({"type": "store", "store": "prompts", "action": "create", "args": {"name": "after-move", "category": "roads", "body": "b"}}));
    let (listed, _) = fixture.cli(&["prompt", "list"]);
    println!("{after}\n{listed}");
    assert!(moved.join("library.db").is_file(), "the page kept writing the library the daemon started with: {after}");
    assert!(listed.contains("after-move"), "the terminal and the page use different libraries until a restart: {listed}");
}

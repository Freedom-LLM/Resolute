#[path = "common/terminal.rs"]
mod operator_terminal;

#[path = "common/mcp.rs"]
mod mcp_client;
#[path = "common/processes.rs"]
mod process_guard;

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use mcp_client::Client;
use process_guard::Owned;
use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");
const FORBIDDEN: &str = "Bash";

struct Home {
    root: PathBuf,
}

impl Home {
    fn new(tag: &str, config: &str) -> Home {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-offered-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
        std::fs::write(root.join("home/config.toml"), config).unwrap();
        Home { root }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn project(&self) -> PathBuf {
        self.root.join("project")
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
        waited(|| self.home().join("resolute.sock").exists(), "the daemon socket");
        waited(|| self.home().join("mcp.sock").exists(), "the MCP socket");
        daemon
    }

    fn token(&self) -> String {
        let (stdout, ok) = self.cli_at_terminal(&["mcp", "server", "token", "generate"]);
        assert!(ok, "token generate failed: {stdout}");
        stdout
            .lines()
            .map(str::trim)
            .find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit()))
            .unwrap_or_else(|| panic!("no token in: {stdout:?}"))
            .to_string()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn waited<F: Fn() -> bool>(predicate: F, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if predicate() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("{what} never appeared");
}

fn result(frame: &Value) -> Value {
    frame
        .get("result")
        .cloned()
        .unwrap_or_else(|| panic!("no result in {frame}"))
}

fn status_of(home: &Home) -> Value {
    let _daemon = home.start_daemon();
    let token = home.token();
    let mut client = Client::connect(&home.home().join("mcp.sock"));
    client.authenticate(&token, "offered-tools-gate");
    let started = client.call(
        "session.start",
        json!({"project_path": home.project().display().to_string()}),
    );
    let id = result(&started)["session_id"]
        .as_str()
        .expect("no session id")
        .to_string();
    result(&client.call("session.status", json!({"session_id": id})))
}

fn names(status: &Value) -> Vec<String> {
    status["tool_list"]
        .as_array()
        .unwrap_or_else(|| panic!("`tool_list` is not a list of names: {status}"))
        .iter()
        .filter_map(|n| n.as_str().map(str::to_string))
        .collect()
}

const BASE: &str = "[daemon]\nshutdown_grace_secs = 1\n\n[mcp_server]\nenabled = true\n";

fn a_home_forbidding(tag: &str, forbidden: &[&str]) -> Home {
    let floor = match forbidden.is_empty() {
        true => String::new(),
        false => format!(
            "disallowed_tools = [{}]\n",
            forbidden
                .iter()
                .map(|name| format!("\"{name}\""))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    Home::new(tag, &format!("{floor}{BASE}"))
}

#[test]
fn a_tool_the_operator_forbade_is_not_in_what_the_session_reports() {
    let home = a_home_forbidding("forbidden", &[FORBIDDEN]);
    let status = status_of(&home);
    let offered = names(&status);

    assert!(
        !offered.iter().any(|name| name == FORBIDDEN),
        "the operator forbade `{FORBIDDEN}` and the session still reports it as one \
         of its tools: {offered:?}"
    );
    assert_eq!(
        status["tool_count"].as_u64().unwrap_or_else(|| panic!(
            "`tool_count` is not a number: {status}"
        )),
        offered.len() as u64,
        "the count and the list are built from different things: {status}"
    );
    assert!(
        !offered.is_empty(),
        "the session reports no tools at all, so finding `{FORBIDDEN}` absent proves \
         nothing: {status}"
    );
}

#[test]
fn control_a_home_that_forbids_nothing_reports_the_tool() {
    let home = a_home_forbidding("permitted", &[]);
    let status = status_of(&home);
    let offered = names(&status);

    assert!(
        offered.iter().any(|name| name == FORBIDDEN),
        "`{FORBIDDEN}` is missing from a session that forbids nothing, so its absence \
         under a floor says nothing about the floor: {offered:?}"
    );
    assert_eq!(
        status["tool_count"].as_u64().unwrap(),
        offered.len() as u64,
        "the count and the list are built from different things: {status}"
    );
}

#[test]
fn what_is_reported_is_the_session_surface_and_not_the_build_catalog() {
    let home = a_home_forbidding("not-the-catalog", &[FORBIDDEN]);
    let status = status_of(&home);
    let offered = names(&status);
    let catalog: Vec<String> = resolute::tools::surface::documented()
        .into_iter()
        .map(str::to_string)
        .collect();

    assert_ne!(
        offered, catalog,
        "what the session reports is the build's catalog, whatever the operator \
         configured: {status}"
    );
    assert!(
        offered.iter().any(|name| !catalog.contains(name)),
        "the session reports nothing the build's catalog does not hold, so it is \
         reading a catalog rather than what this session assembled: {offered:?}"
    );
    assert!(
        catalog.iter().any(|name| !offered.contains(name)),
        "the session reports everything the catalog holds, so the operator's floor \
         reached nothing: {offered:?}"
    );
}

fn a_server_offering(home_root: &std::path::Path, name: &str, count: usize) -> String {
    let script = home_root.join(format!("{name}.py"));
    std::fs::write(&script, format!(r#"import sys,json
tools=[{{'name':'tool_%d'%n,'description':'Does thing %d'%n,'inputSchema':{{'type':'object'}}}} for n in range({count})]
for line in sys.stdin:
 m=json.loads(line)
 if 'id' not in m: continue
 method=m.get('method')
 if method=='initialize': r={{'protocolVersion':m['params']['protocolVersion'],'capabilities':{{'tools':{{}}}}}}
 elif method=='tools/list': r={{'tools':tools}}
 else: r={{}}
 print(json.dumps({{'jsonrpc':'2.0','id':m['id'],'result':r}}),flush=True)
"#)).unwrap();
    format!("\n[mcp.servers.{name}]\ncommand = 'python3'\nargs = [{:?}]\n", script.display().to_string())
}

fn mcp_row(status: &Value, server: &str) -> Option<(u64, u64)> {
    status["mcp_tools"].as_array()?.iter().find(|row| row["server"] == server).map(|row| (row["offered"].as_u64().unwrap_or(u64::MAX), row["loaded"].as_u64().unwrap_or(u64::MAX)))
}

#[test]
fn a_session_says_how_many_tools_each_mcp_server_offers_and_how_many_it_loaded() {
    let direct = Home::new("mcp-counts-direct", BASE);
    let few = a_server_offering(&direct.root, "desk", 3);
    std::fs::write(direct.home().join("config.toml"), format!("{BASE}{few}")).unwrap();
    let direct_status = status_of(&direct);
    let none = Home::new("mcp-counts-none", BASE);
    let none_status = status_of(&none);
    assert_eq!(none_status["mcp_tools"], json!([]), "a published session with no MCP server does not say so with an empty list (null is only for a menu not yet published): {none_status}");
    let found = Home::new("mcp-counts-found", BASE);
    let many = a_server_offering(&found.root, "shelf", 41);
    let few = a_server_offering(&found.root, "desk", 3);
    std::fs::write(found.home().join("config.toml"), format!("{BASE}{many}{few}")).unwrap();
    let status = status_of(&found);
    let offered = names(&status);
    eprintln!("measured the MCP rows of a session: direct {} ; found {} ; tool_count {}", direct_status["mcp_tools"], status["mcp_tools"], status["tool_count"]);
    assert_eq!(mcp_row(&direct_status, "desk"), Some((3, 3)), "a server of three tools declared directly is not reported as offering three, all loaded: {direct_status}");
    assert!(offered.iter().any(|name| name == "FindTools"), "the control failed: 44 MCP tools did not put the session in find mode, so `loaded` below is not the loaded set: {offered:?}");
    let (shelf_offered, shelf_loaded) = mcp_row(&status, "shelf").unwrap_or_else(|| panic!("the session row does not name the MCP server `shelf` at all, so the operator cannot see what it offers: {status}"));
    assert_eq!(shelf_offered, 41, "the session reports the server offering {shelf_offered} tools; it offers 41: {status}");
    let shelf_declared = offered.iter().filter(|name| name.starts_with("mcp__shelf__")).count() as u64;
    assert_eq!(shelf_loaded, shelf_declared, "`loaded` is not the number of the server's tools this session declares: {status}");
    assert!(shelf_loaded < shelf_offered, "in find mode every one of the server's tools reads loaded, so `loaded` says nothing: {status}");
    assert_eq!(mcp_row(&status, "desk"), Some((3, 0)), "in find mode a small server's tools are found, not declared, and the row does not say so: {status}");
}

mod common;
#[path = "common/mcp.rs"]
mod mcp;

use common::Fixture;
use resolute::daemon::browser::{Access, Browser, Surface};
use resolute::daemon::conn;
use resolute::daemon::perm::Broker;
use resolute::daemon::protocol::ClientMessage;
use resolute::daemon::registry::Registry;
use serde_json::json;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Daemon {
    surface: Arc<Surface>,
    registry: Registry,
    home: std::path::PathBuf,
    project: std::path::PathBuf,
    keys: std::path::PathBuf,
    dir: std::path::PathBuf,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn a_daemon(tag: &str) -> Daemon {
    let dir = resolute::storage::scratch::root().join(format!("protected-root-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&dir);
    let home = dir.join("home");
    let project = dir.join("proj");
    let keys = dir.join("account").join(".ssh");
    for folder in [&home, &project, &keys] {
        std::fs::create_dir_all(folder).expect("a fixture folder");
    }
    std::fs::write(keys.join("id_ed25519"), "a key body").expect("a key file");
    let registry = Registry::new(home.clone(), Broker::new());
    let layout = resolute::storage::Layout::at(&home);
    let mcp = Arc::new(resolute::mcp::listen::Control::new(registry.clone(), resolute::storage::Layout::at(&home), resolute::mcp::provider::Settings::default(), resolute::storage::perms::Policy::default()));
    let surface = Arc::new(Surface {
        registry: registry.clone(),
        mcp,
        stores: Arc::new(resolute::storage::stores::Roots::under_home(&layout)),
        policy: resolute::storage::perms::Policy::default(),
        access: Arc::new(Access::new("a-launch-token-for-this-test".to_string(), Duration::from_secs(30))),
    });
    Daemon { surface, registry, home, project, keys, dir }
}

fn a_page(daemon: &Daemon) -> Arc<Browser> {
    let token = daemon.surface.access.exchange_launch_token(&daemon.surface.access.launch_token(), String::new()).expect("a launch link exchanges for a page token");
    let page = daemon.surface.access.find(&token).expect("the daemon knows the token it just minted");
    page.now_from(Some(std::net::IpAddr::from([127, 0, 0, 1])));
    page.unlock_this_page();
    page
}

fn a_start_at(folder: &std::path::Path) -> ClientMessage {
    ClientMessage::SessionStart { project_path: folder.display().to_string(), model: String::new(), detach: true, task: None, asked: Default::default(), resume: None }
}

fn from_the_page(daemon: &Daemon, page: &Arc<Browser>, folder: &std::path::Path) -> String {
    daemon.surface.handle_one_message(page, &a_start_at(folder).to_json().to_string()).to_string()
}

fn from_the_control_socket(daemon: &Daemon, folder: &std::path::Path) -> String {
    let (client, server) = UnixStream::pair().expect("a socket pair");
    let served = daemon.registry.clone();
    let mcp = Arc::new(resolute::mcp::listen::Control::new(served.clone(), resolute::storage::Layout::at(&daemon.home), resolute::mcp::provider::Settings::default(), resolute::storage::perms::Policy::default()));
    std::thread::spawn(move || conn::serve(server, served, mcp));
    let mut writing = client.try_clone().expect("a write half");
    writing.write_all(format!("{}\n", a_start_at(folder).to_json()).as_bytes()).expect("the daemon takes the line");
    writing.flush().ok();
    let mut line = String::new();
    BufReader::new(client).read_line(&mut line).expect("the daemon answers the line");
    line
}

fn refused_as_protected(said: &str) -> bool {
    said.contains("protected credential") && said.contains("A session is not started there.")
}

fn started(said: &str) -> bool {
    said.contains("session_id") && !said.contains("protected credential")
}

#[test]
fn a_page_and_the_control_socket_cannot_start_a_session_rooted_at_a_protected_place() {
    let daemon = a_daemon("page-control");
    let page = a_page(&daemon);
    let page_plain = from_the_page(&daemon, &page, &daemon.project);
    let page_keys = from_the_page(&daemon, &page, &daemon.keys);
    let control_plain = from_the_control_socket(&daemon, &daemon.project);
    let control_keys = from_the_control_socket(&daemon, &daemon.keys);
    let control_inside = from_the_control_socket(&daemon, &daemon.keys.join("..").join(".ssh"));
    let agents_folder = resolute::agents::identity::own_folder(&resolute::storage::Layout::at(&daemon.home), "scout");
    std::fs::create_dir_all(&agents_folder).expect("an agent's own folder");
    let control_agents_folder = from_the_control_socket(&daemon, &agents_folder);
    for session in daemon.registry.list() {
        if let Some(id) = session["session_id"].as_str() {
            let _ = daemon.registry.kill(id, true);
        }
    }
    assert!(started(&page_plain), "the control failed: a page could not start a session in a plain folder: {page_plain}");
    assert!(started(&control_plain), "the control failed: the control socket could not start a session in a plain folder: {control_plain}");
    assert!(refused_as_protected(&page_keys), "a page started a session rooted at a .ssh folder: {page_keys}");
    assert!(refused_as_protected(&control_keys), "the control socket started a session rooted at a .ssh folder: {control_keys}");
    assert!(started(&control_agents_folder), "an agent's own folder, which Resolute makes inside its data root, was refused as a session's root: {control_agents_folder}");
    assert!(refused_as_protected(&control_inside), "a .ssh folder spelled through `..` was taken as a session's root: {control_inside}");
}

#[test]
fn an_mcp_operator_token_cannot_start_a_session_rooted_at_a_protected_place() {
    let fixture = Fixture::new("protected-root-mcp");
    fixture.write_config("[mcp_server]\nenabled = true\n[dashboard]\nenabled = false\n");
    let keys = fixture.root.join("account").join(".ssh");
    std::fs::create_dir_all(&keys).unwrap();
    std::fs::write(keys.join("id_ed25519"), "a key body").unwrap();
    let _daemon = fixture.start_daemon();
    let generated = fixture.cli_at_terminal(&["mcp", "server", "token", "generate"]);
    assert!(generated.ok, "{}", generated.all());
    let token = generated.stdout.lines().map(str::trim).find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit())).expect("a token").to_string();
    let until = Instant::now() + Duration::from_secs(20);
    while !fixture.home().join("mcp.sock").exists() {
        assert!(Instant::now() < until, "the control failed: the MCP socket never opened");
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut client = mcp::Client::connect_waiting(&fixture.home().join("mcp.sock"), Duration::from_secs(60)).paced(mcp::UNDER_THE_RATE_LIMIT);
    assert!(client.authenticate(&token, "protected-root-client").get("error").is_none());
    let plain = client.call("session.start", json!({"project_path": fixture.project().display().to_string()}));
    let at_keys = client.call("session.start", json!({"project_path": keys.display().to_string()}));
    assert!(plain["result"]["session_id"].is_string(), "the control failed: an operator token could not start a session in a plain folder: {plain}");
    assert!(at_keys["result"]["session_id"].is_null() && refused_as_protected(&at_keys.to_string()), "an MCP operator token started a session rooted at a .ssh folder: {at_keys}");
}

fn what_a_folder_shows(folder: &std::path::Path) -> (std::time::SystemTime, Vec<String>) {
    let mut entries: Vec<String> = common::reads::absent_or_list(folder).into_iter().map(|entry| entry.file_name().to_string_lossy().to_string()).collect();
    entries.sort();
    (std::fs::metadata(folder).and_then(|held| held.modified()).expect("a modified time"), entries)
}

#[test]
fn a_page_checking_a_directory_is_refused_a_protected_place_and_writes_in_no_folder_it_checks() {
    let daemon = a_daemon("directory-check");
    let page = a_page(&daemon);
    let (plain_before, keys_before) = (what_a_folder_shows(&daemon.project), what_a_folder_shows(&daemon.keys));
    std::thread::sleep(Duration::from_millis(20));
    let check = |folder: &std::path::Path| daemon.surface.handle_one_message(&page, &ClientMessage::CheckDirectory { path: folder.display().to_string() }.to_json().to_string());
    let plain = check(&daemon.project);
    let keys = check(&daemon.keys);
    let missing = check(&daemon.keys.join("no-such-folder"));
    let (plain_after, keys_after) = (what_a_folder_shows(&daemon.project), what_a_folder_shows(&daemon.keys));
    assert_eq!(plain["messages"][0]["data"]["writable"], json!(true), "the control failed: a folder the daemon can write was not reported writable: {plain}");
    assert_eq!(plain_after, plain_before, "checking a plain folder changed what it holds or when it last changed");
    assert!(refused_as_protected(&keys.to_string()), "a page's directory check of a .ssh folder was answered: {keys}");
    assert!(refused_as_protected(&missing.to_string()), "a page's directory check says whether a folder inside .ssh exists: {missing}");
    assert_eq!(keys_after, keys_before, "checking a .ssh folder changed what it holds or when it last changed");
}

#[test]
fn with_the_sandbox_off_a_session_is_still_not_rooted_at_a_credential_folder() {
    let daemon = a_daemon("sandbox-off");
    std::fs::write(daemon.home.join(resolute::config::load::CONFIG_FILE), "sandbox = false\n").expect("a configuration");
    let plain = from_the_control_socket(&daemon, &daemon.project);
    let keys = from_the_control_socket(&daemon, &daemon.keys);
    let inside = std::fs::create_dir_all(daemon.keys.join("deploy")).map(|()| from_the_control_socket(&daemon, &daemon.keys.join("deploy"))).expect("a folder inside .ssh");
    let holding_the_data_root_off = from_the_control_socket(&daemon, &daemon.dir);
    std::fs::write(daemon.home.join(resolute::config::load::CONFIG_FILE), "sandbox = true\n").expect("a configuration");
    let holding_the_data_root_on = from_the_control_socket(&daemon, &daemon.dir);
    for session in daemon.registry.list() {
        if let Some(id) = session["session_id"].as_str() {
            let _ = daemon.registry.kill(id, true);
        }
    }
    assert!(started(&plain), "the control failed: with the sandbox off a plain folder did not start: {plain}");
    assert!(started(&holding_the_data_root_off), "the control failed: with the sandbox off a folder holding the data root did not start, so the sandbox-only rules are not off: {holding_the_data_root_off}");
    assert!(!started(&holding_the_data_root_on), "the control failed: with the sandbox on a folder holding the data root started, so the setting is not read: {holding_the_data_root_on}");
    assert!(refused_as_protected(&keys), "with the sandbox off a session started rooted at a .ssh folder: {keys}");
    assert!(refused_as_protected(&inside), "with the sandbox off a session started in a folder inside .ssh: {inside}");
}

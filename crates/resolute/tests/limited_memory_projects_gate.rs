mod common;
#[path = "common/mcp.rs"]
mod mcp;

use common::Fixture;
use serde_json::json;
use std::time::Duration;
use std::os::unix::fs::PermissionsExt;

fn memory_reply(method: &str, granted: bool, legacy: bool) {
    let fixture = Fixture::new("limited-memory-projects");
    fixture.write_config("[mcp_server]\nenabled = true\n[dashboard]\nenabled = false\n");
    let layout = resolute::storage::Layout::at(fixture.home());
    let own = std::fs::canonicalize(fixture.project()).unwrap();
    let foreign = fixture.root.join("other-project");
    std::fs::create_dir_all(&foreign).unwrap();
    let foreign = std::fs::canonicalize(foreign).unwrap();
    fixture.made_a_project(&own);
    fixture.made_a_project(&foreign);
    for (project, marker) in [(&own, "amber-project-marker"), (&foreign, "cobalt-project-marker")] {
        resolute::memory::tool::run(&layout, project.to_str().unwrap(), "fixture", None,
            json!({"action":"write","topic":"notes","description":marker,"content":marker}).as_object().unwrap()).unwrap();
    }
    let plaintext = "d".repeat(64);
    let path = resolute::mcp::tokens::store_path(&layout);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut stored = json!({"version":1,"tokens":[{"id":"tok_project","hash":resolute::events::log::sha256_hex(plaintext.as_bytes()),"created":0,"trust":"limited","tools":["memory"],"projects":if granted { vec![own.display().to_string()] } else { Vec::<String>::new() }}]});
    if legacy { stored["tokens"][0].as_object_mut().unwrap().remove("projects"); }
    std::fs::write(&path, stored.to_string()).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let _daemon = fixture.start_daemon();
    let mut client = mcp::Client::connect_waiting(&fixture.home().join("mcp.sock"), Duration::from_secs(30)).paced(mcp::UNDER_THE_RATE_LIMIT);
    assert!(client.authenticate(&plaintext, "project-reader").get("error").is_none());
    let own_reply = client.call(method, json!({"project_path":own,"query":"project-marker"}));
    if granted {
        assert!(own_reply.to_string().contains("amber-project-marker"), "the granted project was not readable: {own_reply}");
    } else {
        assert_eq!(own_reply["error"]["code"], -32003, "an unbound token read memory: {own_reply}");
    }
    let foreign_reply = client.call(method, json!({"project_path":foreign,"query":"project-marker"}));
    assert_eq!(foreign_reply["error"]["code"], -32003, "a project-limited token read another project's memory: {foreign_reply}");
    let said = foreign_reply["error"]["message"].as_str().unwrap();
    assert!(said.contains("--projects") && said.contains("Manual: MCP"), "the refusal names no owner procedure: {said}");
}

#[test]
fn a_limited_search_reads_its_granted_project_and_refuses_another() { memory_reply("memory.search", true, false); }

#[test]
fn a_limited_summary_reads_its_granted_project_and_refuses_another() { memory_reply("memory.summary", true, false); }

#[test]
fn a_limited_token_without_project_grants_reads_no_memory() { memory_reply("memory.summary", false, false); }

#[test]
fn a_native_memory_call_is_held_to_the_tokens_projects() {
    let fixture = Fixture::new("limited-native-memory");
    let provider = common::FakeProvider::start(vec![common::Reply::text("Ready.")]);
    fixture.write_config(&format!("[model]\nbackend = 'custom'\nid = 'test/model'\nbase_url = '{}'\napi_key = 'fixture-token'\n[mcp_server]\nenabled = true\n", provider.base_url()));
    let layout = resolute::storage::Layout::at(fixture.home());
    let own = std::fs::canonicalize(fixture.project()).unwrap();
    let foreign = fixture.root.join("other-project");
    std::fs::create_dir_all(&foreign).unwrap();
    let foreign = std::fs::canonicalize(foreign).unwrap();
    fixture.made_a_project(&own);
    fixture.made_a_project(&foreign);
    for (project, marker) in [(&own, "amber-native-marker"), (&foreign, "cobalt-native-marker")] {
        resolute::memory::tool::run(&layout, project.to_str().unwrap(), "fixture", None,
            json!({"action":"write","topic":"notes","description":marker,"content":marker}).as_object().unwrap()).unwrap();
    }
    let generated = fixture.cli_at_terminal(&["mcp", "server", "token", "generate"]);
    assert!(generated.ok, "{}", generated.all());
    let operator = generated.stdout.lines().map(str::trim).find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit())).unwrap().to_string();
    let path = resolute::mcp::tokens::store_path(&layout);
    let mut stored: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let plaintext = "e".repeat(64);
    stored["tokens"].as_array_mut().unwrap().push(json!({"id":"tok_native","hash":resolute::events::log::sha256_hex(plaintext.as_bytes()),"created":0,"trust":"limited","tools":["memory"],"projects":[own]}));
    std::fs::write(path, stored.to_string()).unwrap();
    let _daemon = fixture.start_daemon();
    let mut owner = mcp::Client::connect_waiting(&fixture.home().join("mcp.sock"), Duration::from_secs(30)).paced(mcp::UNDER_THE_RATE_LIMIT);
    assert!(owner.authenticate(&operator, "owner").get("error").is_none());
    let own_started = owner.call("session.start", json!({"project_path":own}));
    let foreign_started = owner.call("session.start", json!({"project_path":foreign}));
    let own_id = own_started["result"]["session_id"].as_str().unwrap_or_else(|| panic!("{own_started}"));
    let foreign_id = foreign_started["result"]["session_id"].as_str().unwrap_or_else(|| panic!("{foreign_started}"));
    let mut client = mcp::Client::connect_waiting(&fixture.home().join("mcp.sock"), Duration::from_secs(30)).paced(mcp::UNDER_THE_RATE_LIMIT);
    assert!(client.authenticate(&plaintext, "project-reader").get("error").is_none());
    let own_reply = client.call("tool.call", json!({"session_id":own_id,"tool":"memory","arguments":{"action":"list"}}));
    assert!(own_reply.to_string().contains("amber-native-marker"), "the granted native read failed: {own_reply}");
    let foreign_reply = client.call("tool.call", json!({"session_id":foreign_id,"tool":"memory","arguments":{"action":"list"}}));
    assert_eq!(foreign_reply["error"]["code"], -32003, "native memory bypassed project binding: {foreign_reply}");
    assert!(foreign_reply["error"]["message"].as_str().unwrap().contains("Manual: MCP"));
    let subscription = client.call("events.subscribe", json!({"session_id":foreign_id}));
    assert_eq!(subscription["error"]["code"], -32003, "a foreign-project event subscription was admitted: {subscription}");
}

#[test]
fn a_legacy_limited_token_reads_no_memory_until_the_owner_issues_project_grants() {
    memory_reply("memory.search", false, true);
}

fn plaintext(output: &str) -> &str {
    output.lines().map(str::trim).find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit())).unwrap()
}

#[test]
fn project_grants_are_canonical_owner_choices_and_survive_rotation() {
    let fixture = Fixture::new("issued-memory-projects");
    let alias = fixture.root.join("project-alias");
    std::os::unix::fs::symlink(fixture.project(), &alias).unwrap();
    let other = fixture.root.join("other-project");
    std::fs::create_dir_all(&other).unwrap();
    let issued = fixture.cli_at_terminal(&["mcp", "server", "token", "generate", "--trust", "limited", "--tools", "memory", "--projects", alias.to_str().unwrap(), other.to_str().unwrap()]);
    assert!(issued.ok, "the owner could not issue project grants: {}", issued.all());
    let layout = resolute::storage::Layout::at(fixture.home());
    let path = resolute::mcp::tokens::store_path(&layout);
    let before = resolute::mcp::tokens::Store::load(&path);
    let token = before.verify(plaintext(&issued.stdout)).unwrap();
    let stored: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let projects = json!([std::fs::canonicalize(fixture.project()).unwrap(), std::fs::canonicalize(other).unwrap()]);
    assert_eq!(stored["tokens"][0]["projects"], projects, "the grant kept aliases instead of project roots");
    let rotated = fixture.cli_at_terminal(&["mcp", "server", "token", "rotate", &token.id]);
    assert!(rotated.ok, "{}", rotated.all());
    let after = resolute::mcp::tokens::Store::load(&path);
    assert!(after.verify(plaintext(&issued.stdout)).is_none(), "rotation kept the old credential");
    assert!(after.verify(plaintext(&rotated.stdout)).is_some(), "rotation did not issue a working credential");
    let stored: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(stored["tokens"][0]["projects"], projects, "rotation changed the owner's grants");
}

#[test]
fn invalid_project_grant_options_name_the_owner_procedure_and_issue_nothing() {
    let fixture = Fixture::new("project-grant-options");
    let project = fixture.project();
    let file = fixture.root.join("ordinary-file");
    std::fs::write(&file, "a file is not a project directory").unwrap();
    let absent = fixture.root.join("absent-project");
    for args in [
        vec!["mcp", "server", "token", "generate", "--trust", "limited", "--tools", "memory", "--projects"],
        vec!["mcp", "server", "token", "generate", "--trust", "limited", "--tools", "memory", "--projects", file.to_str().unwrap()],
        vec!["mcp", "server", "token", "generate", "--trust", "limited", "--tools", "memory", "--projects", absent.to_str().unwrap()],
        vec!["mcp", "server", "token", "generate", "--projects", project.to_str().unwrap()],
    ] {
        let refused = fixture.cli_at_terminal(&args);
        assert!(!refused.ok, "invalid project grant options issued a token: {}", refused.all());
        assert!(refused.all().contains("Manual: MCP"), "{}", refused.all());
    }
    let layout = resolute::storage::Layout::at(fixture.home());
    assert!(resolute::mcp::tokens::Store::load(resolute::mcp::tokens::store_path(&layout)).is_empty());
}

#[test]
fn an_mcp_client_waits_for_a_listener_that_has_not_bound_yet() {
    let fixture = Fixture::new("delayed-mcp-listener");
    let path = fixture.root.join("delayed.sock");
    assert!(!path.exists(), "the control requires a socket that has not appeared");
    let server_path = path.clone();
    let (hold, ready) = std::sync::mpsc::channel::<()>();
    let server = std::thread::spawn(move || {
        assert!(matches!(ready.recv_timeout(Duration::from_millis(150)), Err(std::sync::mpsc::RecvTimeoutError::Timeout)));
        std::os::unix::net::UnixListener::bind(server_path).unwrap()
    });
    let connected = std::panic::catch_unwind(|| mcp::Client::connect_waiting(&path, Duration::from_secs(2)));
    let listener = server.join().unwrap();
    drop(hold);
    let client = connected.expect("the client must wait for the delayed MCP listener");
    assert_eq!(client.read.get_ref().read_timeout().unwrap(), Some(Duration::from_secs(2)));
    drop(listener);
}

#[test]
fn an_absent_mcp_listener_fails_with_its_path_before_the_deadline_runs_away() {
    let fixture = Fixture::new("absent-mcp-listener");
    let path = fixture.root.join("absent.sock");
    let began = std::time::Instant::now();
    let failure = std::panic::catch_unwind(|| mcp::wait_for_socket(&path, Duration::from_millis(80)))
        .expect_err("an absent socket cannot be connected");
    let elapsed = began.elapsed();
    let said = failure.downcast_ref::<String>().expect("a formatted readiness failure");
    assert!(said.contains(path.to_str().unwrap()) && said.contains("nothing listened") && said.contains("daemon or fixture") && said.contains("log"), "{said}");
    assert!(elapsed >= Duration::from_millis(80), "the readiness deadline was not used: {elapsed:?}");
    assert!(elapsed < Duration::from_secs(2), "the absent listener wait was unbounded: {elapsed:?}");
}

#[test]
fn an_existing_mcp_socket_path_without_a_listener_is_retried() {
    let fixture = Fixture::new("rebound-mcp-listener");
    let path = fixture.root.join("rebound.sock");
    drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
    assert_eq!(std::os::unix::net::UnixStream::connect(&path).unwrap_err().kind(), std::io::ErrorKind::ConnectionRefused);
    let server_path = path.clone();
    let (hold, ready) = std::sync::mpsc::channel::<()>();
    let server = std::thread::spawn(move || {
        assert!(matches!(ready.recv_timeout(Duration::from_millis(150)), Err(std::sync::mpsc::RecvTimeoutError::Timeout)));
        std::fs::remove_file(&server_path).unwrap();
        std::os::unix::net::UnixListener::bind(server_path).unwrap()
    });
    let connected = std::panic::catch_unwind(|| mcp::wait_for_socket(&path, Duration::from_secs(2)));
    let listener = server.join().unwrap();
    drop(hold);
    connected.expect("the refused listener must be retried");
    drop(listener);
}

#[test]
fn an_invalid_mcp_socket_path_reports_an_immediate_connection_error() {
    let fixture = Fixture::new("invalid-mcp-path");
    let parent = fixture.root.join("file");
    std::fs::write(&parent, "not a directory").unwrap();
    let path = parent.join("mcp.sock");
    let error = std::os::unix::net::UnixStream::connect(&path).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::NotADirectory);
    let began = std::time::Instant::now();
    let failure = std::panic::catch_unwind(|| mcp::wait_for_socket(&path, Duration::from_secs(20)))
        .expect_err("an invalid path cannot be connected");
    let said = failure.downcast_ref::<String>().unwrap();
    assert!(said.contains(path.to_str().unwrap()) && said.contains("at once") && said.contains(&error.to_string()), "{said}");
    assert!(said.contains("owner") && said.contains("path"), "{said}");
    assert!(!said.contains("within") && !said.contains("nothing listened"), "{said}");
    assert!(began.elapsed() < Duration::from_secs(2), "an invalid path must fail at once");
}

#[test]
fn a_forbidden_mcp_socket_reports_an_immediate_permission_error() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new("forbidden-mcp-path");
    let path = fixture.root.join("forbidden.sock");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    let error = std::os::unix::net::UnixStream::connect(&path).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    let began = std::time::Instant::now();
    let failure = std::panic::catch_unwind(|| mcp::wait_for_socket(&path, Duration::from_secs(20)))
        .expect_err("a forbidden socket cannot be connected");
    drop(listener);
    let said = failure.downcast_ref::<String>().unwrap();
    assert!(said.contains(path.to_str().unwrap()) && said.contains("at once") && said.contains(&error.to_string()), "{said}");
    assert!(said.contains("owner") && said.contains("permissions"), "{said}");
    assert!(!said.contains("within") && !said.contains("nothing listened"), "{said}");
    assert!(began.elapsed() < Duration::from_secs(2), "a forbidden socket must fail at once");
}

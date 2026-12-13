mod common;
#[path = "common/mcp.rs"]
mod mcp;

use common::Fixture;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

fn a_client(fixture: &Fixture) -> mcp::Client {
    let generated = fixture.cli_at_terminal(&["mcp", "server", "token", "generate"]);
    assert!(generated.ok, "{}", generated.all());
    let token = generated.stdout.lines().map(str::trim).find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit())).unwrap().to_string();
    let until = Instant::now() + Duration::from_secs(20);
    while !fixture.home().join("mcp.sock").exists() {
        assert!(Instant::now() < until, "the control failed: the MCP socket never opened");
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut client = mcp::Client::connect_waiting(&fixture.home().join("mcp.sock"), Duration::from_secs(60)).paced(mcp::UNDER_THE_RATE_LIMIT);
    assert!(client.authenticate(&token, "spelling-client").get("error").is_none());
    client
}

fn the_start_of(fixture: &Fixture, session: &str) -> Value {
    let text = common::reads::must_read(&fixture.home().join("sessions").join(session).join("events.jsonl"));
    text.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()).find(|event| event["type"] == "session_start").expect("a session_start")["payload"].clone()
}

fn what_the_data_root_holds(fixture: &Fixture) -> Vec<String> {
    let mut held: Vec<String> = common::reads::absent_or_list(&fixture.home()).into_iter().map(|entry| entry.file_name().to_string_lossy().to_string()).filter(|name| !name.ends_with(".sock") && !name.ends_with(".pid") && !name.ends_with(".log")).collect();
    held.sort();
    held
}

#[test]
fn a_project_spelled_with_dot_dot_is_stored_as_where_it_leads_and_never_as_a_memory_partition_above_its_own() {
    let fixture = Fixture::new("project-dot-dot");
    fixture.write_config("sandbox = false\n[mcp_server]\nenabled = true\n[dashboard]\nenabled = false\n");
    let _daemon = fixture.start_daemon();
    let mut client = a_client(&fixture);
    let fine = client.call("session.start", json!({"project_path": fixture.project().display().to_string()}));
    assert!(fine["result"]["session_id"].is_string(), "the control failed: a session in the project was not started: {fine}");
    let before = what_the_data_root_holds(&fixture);
    let mut wrong = Vec::new();
    for (spelled, leads_to) in [("/..", std::path::PathBuf::from("/")), ("..", std::fs::canonicalize(fixture.project().join("..")).unwrap())] {
        let started = client.call("session.start", json!({"project_path": spelled}));
        let Some(session) = started["result"]["session_id"].as_str() else { continue };
        let stored = the_start_of(&fixture, session)["project_path"].as_str().unwrap_or_default().to_string();
        if stored != leads_to.display().to_string() {
            wrong.push(format!("`{spelled}` started session {session} with project_path {stored:?}, not where it leads ({})", leads_to.display()));
        }
        if resolute::memory::legacy_project_path_key(&stored) == ".." {
            wrong.push(format!("`{spelled}` gives session {session} the memory partition `..`, which is the data root itself"));
        }
    }
    assert_eq!(what_the_data_root_holds(&fixture), before, "starting a session at a folder holding the data root changed what the data root holds");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_project_reached_through_a_link_is_stored_as_where_it_leads() {
    let fixture = Fixture::new("project-through-link");
    fixture.write_config("sandbox = false\n[mcp_server]\nenabled = true\n[dashboard]\nenabled = false\n");
    let linked = fixture.root.join("linked-project");
    std::os::unix::fs::symlink(fixture.project(), &linked).unwrap();
    let _daemon = fixture.start_daemon();
    let mut client = a_client(&fixture);
    let direct = client.call("session.start", json!({"project_path": fixture.project().display().to_string()}));
    let direct = direct["result"]["session_id"].as_str().unwrap_or_else(|| panic!("the control failed: {direct}")).to_string();
    let canonical = std::fs::canonicalize(fixture.project()).unwrap().display().to_string();
    assert_eq!(the_start_of(&fixture, &direct)["project_path"], canonical, "the control failed: a project given by its own path was not stored as that path");
    let through = client.call("session.start", json!({"project_path": linked.display().to_string()}));
    let through = through["result"]["session_id"].as_str().unwrap_or_else(|| panic!("a project reached through a link was refused: {through}")).to_string();
    assert_eq!(the_start_of(&fixture, &through)["project_path"], canonical, "a project reached through a link was stored by the link's spelling, which is reopened later and can lead somewhere else");
}

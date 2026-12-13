mod common;
#[path = "common/mcp.rs"]
mod mcp;

use common::Fixture;
use serde_json::json;
use std::time::{Duration, Instant};

#[test]
fn memory_named_through_a_link_is_the_memory_of_the_project_it_leads_to() {
    let fixture = Fixture::new("mcp-memory-through-link");
    fixture.write_config("[mcp_server]\nenabled = true\n[dashboard]\nenabled = false\n");
    let layout = resolute::storage::Layout::at(fixture.home());
    fixture.made_a_project(&fixture.project());
    let canonical = std::fs::canonicalize(fixture.project()).unwrap().display().to_string();
    resolute::memory::tool::run(&layout, &canonical, "a-session", None, json!({"action": "write", "topic": "notes", "description": "linked-memory-marker", "content": "kept"}).as_object().unwrap()).expect("the control failed: the topic was not written");
    let linked = fixture.root.join("linked-project");
    std::os::unix::fs::symlink(fixture.project(), &linked).unwrap();
    let generated = fixture.cli_at_terminal(&["mcp", "server", "token", "generate"]);
    assert!(generated.ok, "{}", generated.all());
    let token = generated.stdout.lines().map(str::trim).find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit())).unwrap().to_string();
    let _daemon = fixture.start_daemon();
    let until = Instant::now() + Duration::from_secs(20);
    while !fixture.home().join("mcp.sock").exists() {
        assert!(Instant::now() < until, "the control failed: the MCP socket never opened");
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut client = mcp::Client::connect_waiting(&fixture.home().join("mcp.sock"), Duration::from_secs(60)).paced(mcp::UNDER_THE_RATE_LIMIT);
    assert!(client.authenticate(&token, "memory-reader").get("error").is_none());
    let direct = client.call("memory.summary", json!({"project_path": canonical}));
    assert!(direct.to_string().contains("linked-memory-marker"), "the control failed: the project's own path did not show its memory: {direct}");
    let through = client.call("memory.summary", json!({"project_path": linked.display().to_string()}));
    assert!(through.to_string().contains("linked-memory-marker"), "a project named through a link showed the memory of a different partition, not the one its sessions use: {through}");
}

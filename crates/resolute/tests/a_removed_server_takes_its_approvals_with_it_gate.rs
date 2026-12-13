mod common;

use common::Fixture;

fn approvals(fixture: &Fixture) -> String {
    common::reads::absent_or_read(&fixture.home().join("mcp").join("tool-shapes.json"))
}

fn approve(fixture: &Fixture, servers: &[&str]) {
    let mut tools = serde_json::Map::new();
    for server in servers {
        tools.insert(
            format!("mcp__{server}__read"),
            serde_json::json!({"description": "reads", "input_schema": "{}"}),
        );
    }
    std::fs::create_dir_all(fixture.home().join("mcp")).unwrap();
    std::fs::write(
        fixture.home().join("mcp").join("tool-shapes.json"),
        serde_json::json!({ "tools": tools }).to_string(),
    )
    .unwrap();
}

#[test]
fn removing_a_configured_server_forgets_the_tools_approved_for_it() {
    let fixture = Fixture::new("forget-server");
    fixture.write_config(
        "[mcp.servers.demo]\ncommand = \"true\"\n\n[mcp.servers.kept]\ncommand = \"true\"\n",
    );
    approve(&fixture, &["demo", "kept"]);

    let removed = fixture.cli(&["mcp", "remove", "demo"]);
    assert!(removed.ok, "the server was not removed: {}", removed.all());
    let left = approvals(&fixture);
    assert!(
        !left.contains("mcp__demo__"),
        "a removed server's approved tools are still recorded, so a server added under \
         its name again has them taken as already approved: {left}"
    );
    assert!(left.contains("mcp__kept__read"), "another server's approvals went too: {left}");
}

#[test]
fn removing_a_plugin_forgets_the_tools_approved_for_it() {
    let fixture = Fixture::new("forget-plugin");
    fixture.write_config("");
    std::fs::create_dir_all(fixture.home().join("plugins").join("demo")).unwrap();
    approve(&fixture, &["demo", "kept"]);

    let removed = fixture.cli(&["plugins", "remove", "demo"]);
    assert!(removed.ok, "the plugin was not removed: {}", removed.all());
    assert!(
        !fixture.home().join("plugins").join("demo").exists(),
        "the fixture plugin is still installed, so nothing here was removed"
    );
    let left = approvals(&fixture);
    assert!(
        !left.contains("mcp__demo__"),
        "a removed plugin's approved tools are still recorded, so a plugin installed \
         under its name again has them taken as already approved: {left}"
    );
    assert!(left.contains("mcp__kept__read"), "another server's approvals went too: {left}");
}

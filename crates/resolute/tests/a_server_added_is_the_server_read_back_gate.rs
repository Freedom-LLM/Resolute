mod common;

use common::Fixture;

fn fresh(tag: &str) -> Fixture {
    let fixture = Fixture::new(tag);
    fixture.write_config("[dashboard]\nenabled = false\n");
    fixture
}

#[test]
fn gate_a_server_name_the_config_cannot_hold_as_one_key_is_refused_by_name() {
    for name in ["dotted.server", "a__b"] {
        let fixture = fresh(&format!("mcp-name-{}", name.replace('.', "-")));
        let added = fixture.cli(&["mcp", "add", name, "--command", "echo"]);
        let checked = fixture.cli(&["config", "check"]);
        let listed = fixture.cli(&["mcp", "list"]);
        let said = format!("{}\n{}\n{}", added.all(), checked.all(), listed.all());
        println!("{said}");

        assert!(checked.ok, "the configuration no longer loads after `mcp add {name}`: {said}");
        assert!(!added.ok, "`{name}` was written, and it does not read back as `{name}`: {said}");
        assert!(added.all().contains(name), "the refusal does not name the server: {said}");
        assert!(!listed.all().contains("dotted "), "a server nobody added is listed: {said}");
    }
}

#[test]
fn gate_a_value_the_config_would_read_as_a_reference_is_refused_rather_than_written() {
    for value in ["${HOME}/server.js", "secrets:token"] {
        let fixture = fresh("mcp-reference-value");
        let added = fixture.cli(&["mcp", "add", "srv", "--command", "node", "--args", value]);
        let checked = fixture.cli(&["config", "check"]);
        let said = format!("{}\n{}", added.all(), checked.all());
        println!("{said}");

        assert!(checked.ok, "one `mcp add` argument made the whole configuration refuse to load: {said}");
        assert!(!added.ok, "`{value}` was written as an argument and reads back as a reference: {said}");
        assert!(added.all().contains("config.toml"), "the refusal does not say where a reference is written: {said}");
    }
}

#[test]
fn control_a_plain_server_is_added_and_read_back_as_itself() {
    let fixture = fresh("mcp-plain");
    let added = fixture.cli(&["mcp", "add", "plain-srv", "--command", "node", "--args", "server.js"]);
    let checked = fixture.cli(&["config", "check"]);
    let listed = fixture.cli(&["mcp", "list"]);
    let said = format!("{}\n{}\n{}", added.all(), checked.all(), listed.all());
    println!("{said}");

    assert!(added.ok && checked.ok, "{said}");
    assert!(listed.all().contains("plain-srv"), "{said}");
}

#[test]
fn gate_a_transport_refusal_and_the_usage_name_every_transport_the_parser_takes() {
    let fixture = fresh("mcp-transport-names");
    let refused = fixture.cli(&["mcp", "add", "srv", "--transport", "carrier-pigeon", "--command", "node"]);
    let usage = fixture.cli(&["mcp", "add"]);
    let said = format!("{}\n{}", refused.all(), usage.all());
    println!("{said}");

    assert!(!refused.ok, "{said}");
    for name in ["`http`", "`ws`"] {
        assert!(refused.all().contains(name), "a refused transport is not told that {name} is taken: {said}");
    }
    assert!(usage.all().contains("|http|") && usage.all().contains("|ws]"), "the usage line leaves out a transport the parser takes: {said}");
}

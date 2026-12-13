mod common;

use common::Fixture;

fn relay_config(enabled: bool) -> String {
    format!(
        "[[mcp_relay]]\nid = \"a-to-b\"\nsource = \"alpha\"\ntarget = \"bravo\"\n\
         allowed_tools = [\"search\"]\nenabled = {enabled}\nleg_timeout_sec = 7\n"
    )
}

fn log_with_relay(fixture: &Fixture, id: &str) {
    let dir = fixture.home().join("sessions").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    let lines = [
        format!(r#"{{"seq":1,"ts":"{}","session":"SID","type":"session_start","payload":{{"model":"test/model","project":"/tmp","config_snapshot":{{}}}}}}"#, resolute::events::clock::iso8601(0)),
        format!(r#"{{"seq":2,"ts":"{}","session":"SID","type":"tool_call","payload":{{"tool":"Read","args":{{}},"call_id":"c1","action_class":"evidence"}}}}"#, resolute::events::clock::iso8601(1)),
        format!(r#"{{"seq":3,"ts":"{}","session":"SID","type":"mcp_relay","payload":{{"source_server":"alpha","target_server":"bravo","tool":"search","result_size":12,"duration_ms":5,"depth":1}}}}"#, resolute::events::clock::iso8601(2)),
        format!(r#"{{"seq":4,"ts":"{}","session":"SID","type":"mcp_relay_depth_exceeded","payload":{{"source_server":"alpha","target_server":"bravo","tool":"search","depth":4,"max_depth":3}}}}"#, resolute::events::clock::iso8601(3)),
    ];
    std::fs::write(
        dir.join("events.jsonl"),
        lines
            .iter()
            .map(|l| l.replace("SID", id))
            .collect::<Vec<String>>()
            .join("\n")
            + "\n",
    )
    .unwrap();
}

#[test]
fn the_relay_flag_filters_the_log_instead_of_being_ignored() {
    let fixture = Fixture::new("relay-filter");
    let id = "s_11111111";
    log_with_relay(&fixture, id);

    let all = fixture.cli(&["log", id]);
    assert!(all.all().contains("tool_call"), "{}", all.all());
    assert!(all.all().contains("mcp_relay"), "{}", all.all());

    let relayed = fixture.cli(&["log", id, "--relay"]);
    let text = relayed.all();
    assert!(
        text.contains("mcp_relay"),
        "the relay event is gone: {text}"
    );
    assert!(
        text.contains("mcp_relay_depth_exceeded"),
        "a relay event type was left out of the filter: {text}"
    );
    assert!(
        !text.contains("tool_call"),
        "--relay showed events that are not relay events: {text}"
    );
    assert!(
        !text.contains("session_start"),
        "--relay showed events that are not relay events: {text}"
    );
}

#[test]
fn relay_status_says_what_is_live_and_under_which_deadline() {
    let fixture = Fixture::new("relay-status");
    fixture.write_config(&relay_config(true));

    let run = fixture.cli(&["mcp", "relay", "status"]);
    let text = run.all();
    assert!(text.contains("alpha"), "{text}");
    assert!(text.contains("bravo"), "{text}");
    assert!(text.contains("7s per leg"), "{text}");
    assert!(text.contains("no total limit"), "{text}");
}

#[test]
fn relay_status_distinguishes_configured_from_enabled() {
    let fixture = Fixture::new("relay-inactive");
    fixture.write_config(&relay_config(false));

    let text = fixture.cli(&["mcp", "relay", "status"]).all();
    assert!(text.contains("No relay is active"), "{text}");
    assert!(text.contains("relay enable"), "{text}");
}

#[test]
fn relay_test_is_a_dry_run_that_names_what_it_could_not_check() {
    let fixture = Fixture::new("relay-test");
    fixture.write_config(&relay_config(true));

    let run = fixture.cli(&["mcp", "relay", "test", "a-to-b"]);
    let text = run.all();
    assert!(text.contains("NOT A CONFIGURED MCP SERVER"), "{text}");
    assert!(text.contains("alpha"), "{text}");
    assert!(text.contains("Effective trust"), "{text}");
}

#[test]
fn relay_test_on_an_unknown_rule_fails_and_lists_what_exists() {
    let fixture = Fixture::new("relay-unknown");
    fixture.write_config(&relay_config(true));

    let run = fixture.cli(&["mcp", "relay", "test", "nope"]);
    assert!(!run.ok, "an unknown rule id must not exit 0");
    assert!(run.all().contains("a-to-b"), "{}", run.all());
}

#[test]
fn the_usage_line_names_all_five_declared_commands() {
    let fixture = Fixture::new("relay-usage");
    fixture.write_config(&relay_config(true));

    let text = fixture.cli(&["mcp", "relay", "wat"]).all();
    for command in ["list", "enable", "disable", "status", "test"] {
        assert!(text.contains(command), "usage omits `{command}`: {text}");
    }
}

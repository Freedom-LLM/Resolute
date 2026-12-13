mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn config(provider: &FakeProvider, extra: &str) -> String {
    format!(
        "{extra}\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-nolimits-0001\"\n",
        provider.base_url()
    )
}

fn reads_in_one_turn(fixture: &Fixture, count: usize) -> Reply {
    std::fs::write(fixture.project().join("notes.txt"), "a line\n").unwrap();
    let calls: Vec<(&str, String)> = (0..count)
        .map(|_| ("Read", "{\"path\":\"notes.txt\"}".to_string()))
        .collect();
    Reply::tools(&calls)
}

fn refused_for_a_budget(fixture: &Fixture) -> usize {
    events_of(&fixture.events(), "resource_limit_hit")
        .iter()
        .filter(|event| event.to_string().contains("turn"))
        .count()
}

fn read_results(fixture: &Fixture) -> usize {
    events_of(&fixture.events(), "tool_result")
        .iter()
        .filter(|event| event["payload"]["tool"] == "Read" && event["payload"]["success"] == true)
        .count()
}

#[test]
fn a_default_session_runs_past_twenty_tool_calls_in_one_turn() {
    let fixture = Fixture::new("nolimits-turn");
    let provider = FakeProvider::start(vec![reads_in_one_turn(&fixture, 25), Reply::text("Done.")]);
    fixture.write_config(&config(&provider, ""));
    let run = fixture.cli_stdin(&["run", "read it many times"], "");
    assert_eq!(
        read_results(&fixture),
        25,
        "a session with no configured limit stopped tool calls inside one turn:\n{}",
        run.all()
    );
    assert_eq!(refused_for_a_budget(&fixture), 0, "a default session hit a per-turn limit");
}

#[test]
fn control_a_per_turn_limit_the_operator_sets_still_binds() {
    let fixture = Fixture::new("nolimits-configured");
    let provider = FakeProvider::start(vec![reads_in_one_turn(&fixture, 5), Reply::text("Done.")]);
    fixture.write_config(&config(&provider, "max_tool_calls_per_turn = 3"));
    let run = fixture.cli_stdin(&["run", "read it many times"], "");
    assert_eq!(
        read_results(&fixture),
        3,
        "the operator's per-turn limit of 3 did not hold:\n{}",
        run.all()
    );
}

#[test]
fn a_child_given_no_limit_is_recorded_with_none() {
    let fixture = Fixture::new("nolimits-child");
    let provider = FakeProvider::start(vec![
        Reply::tool("Spawn", "{\"goal\":\"say hello\"}"),
        Reply::text("hello"),
        Reply::text("Done."),
    ]);
    fixture.write_config(&config(&provider, ""));
    let run = fixture.cli_stdin(&["run", "delegate it"], "y\n");
    let spawned = events_of(&fixture.events(), "subagent_spawn")
        .into_iter()
        .next()
        .cloned()
        .unwrap_or_else(|| panic!("no child was spawned, so this measured nothing:\n{}", run.all()));
    assert!(
        spawned["payload"].get("max_turns").is_none() && spawned["payload"].get("timeout_sec").is_none(),
        "a child the model gave no limit was given one by default: {spawned}"
    );
}

#[test]
fn the_grep_size_setting_moves_the_line() {
    for (tag, extra, searched) in [
        ("nolimits-grep-default", "", true),
        ("nolimits-grep-set", "[limits]\ngrep_file_bytes = 10", false),
    ] {
        let fixture = Fixture::new(tag);
        std::fs::write(fixture.project().join("big.txt"), "the needle sits in a file longer than ten bytes\n").unwrap();
        let provider = FakeProvider::start(vec![
            Reply::tool("Grep", "{\"pattern\":\"needle\",\"path\":\".\"}"),
            Reply::text("Done."),
        ]);
        fixture.write_config(&config(&provider, extra));
        let run = fixture.cli_stdin(&["run", "find the needle"], "");
        let found = events_of(&fixture.events(), "tool_result")
            .iter()
            .any(|event| event["payload"]["tool"] == "Grep" && event.to_string().contains("sits in a file"));
        assert_eq!(found, searched, "{tag}: the file was {}searched:\n{}", if found { "" } else { "not " }, run.all());
    }
}

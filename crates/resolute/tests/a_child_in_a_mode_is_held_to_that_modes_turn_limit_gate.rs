mod common;

use common::{FakeProvider, Fixture, Reply};
#[path = "common/reads.rs"]
mod reads;

fn child_bash_calls(fixture: &Fixture) -> usize {
    reads::absent_or_list(&fixture.home().join("sessions"))
        .into_iter()
        .map(|entry| {
            reads::absent_or_read(&entry.path().join("events.jsonl"))
                .lines()
                .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
                .collect::<Vec<_>>()
        })
        .filter(|events| {
            events.first().is_some_and(|start| start["type"] == "session_start" && start["payload"]["parent_session"].is_string())
        })
        .map(|events| events.iter().filter(|e| e["type"] == "tool_call" && e["payload"]["tool"] == "Bash").count())
        .sum()
}

fn a_child_spawned_in(tag: &str, max_turns: Option<u32>) -> (Fixture, usize, String) {
    let fixture = Fixture::new(tag);
    let mode = fixture.home().join("modes").join("short");
    std::fs::create_dir_all(&mode).unwrap();
    std::fs::write(mode.join("short-full.md"), "Work briefly.\n").unwrap();
    std::fs::write(
        mode.join("resolute.toml"),
        format!(
            "[mode]\nname = \"short\"\nversion = \"1.0.0\"\nsummary = \"Short work\"\nlicense = \"AGPL-3.0\"\n\n\
             [layers]\nfull = \"short-full.md\"\n\n[policy]\nenforce_gates = []\n{}",
            max_turns.map(|n| format!("max_turns = {n}\n")).unwrap_or_default()
        ),
    )
    .unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool("Spawn", "{\"goal\":\"look around\",\"mode\":\"short\",\"max_turns\":5}"),
        Reply::tool("Bash", "{\"command\":\"echo one\"}"),
        Reply::tool("Bash", "{\"command\":\"echo two\"}"),
        Reply::tool("Bash", "{\"command\":\"echo three\"}"),
        Reply::text("REPORT: looked."),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n",
        provider.base_url()
    ));
    let run = fixture.cli(&["run", "--no-setup", "get a second opinion"]);
    let calls = child_bash_calls(&fixture);
    (fixture, calls, run.all())
}

#[test]
fn a_child_running_in_a_mode_with_a_turn_limit_stops_at_it() {
    let (_fixture, calls, said) = a_child_spawned_in("child-mode-turns", Some(1));
    assert!(calls <= 1, "a child in a mode limited to one turn made {calls} Bash calls:\n{said}");
}

#[test]
fn control_a_child_in_a_mode_with_no_limit_runs_its_turns() {
    let (_fixture, calls, said) = a_child_spawned_in("child-mode-free", None);
    assert!(calls >= 2, "the control: a child with no mode limit made only {calls} Bash calls, so the limit above proves nothing:\n{said}");
}

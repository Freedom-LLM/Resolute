mod common;

use common::{FakeProvider, Fixture, Reply};
#[path = "common/reads.rs"]
mod reads;

fn a_session_logs_an_error_saying(fixture: &Fixture, needle: &str) -> bool {
    reads::absent_or_list(&fixture.home().join("sessions"))
        .into_iter()
        .any(|entry| {
            reads::absent_or_read(&entry.path().join("events.jsonl"))
                .lines()
                .filter(|l| !l.trim().is_empty())
                .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
                .any(|e| e["type"] == "error"
                    && e["payload"]["message"].as_str().unwrap_or_default().contains(needle))
        })
}

#[test]
fn a_child_whose_time_runs_out_between_cycles_records_the_reason_in_its_own_log() {
    let fixture = Fixture::new("child-out-of-time");
    let provider = FakeProvider::start(vec![
        Reply::tool("Spawn", "{\"goal\":\"take a long look\",\"timeout_sec\":1}"),
        Reply::tool("Bash", "{\"command\":\"sleep 20\"}"),
        Reply::text("REPORT: looked."),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n\n\
         [bash_allowlist]\ncommands = [\"+sleep\"]\n",
        provider.base_url()
    ));
    let run = fixture.cli(&["run", "get a second opinion"]);

    assert!(
        a_session_logs_an_error_saying(&fixture, "reached the time it was given"),
        "a child that ran out of time recorded no error in its own log:\n{}",
        run.all()
    );
}

#[test]
fn a_child_stopped_by_its_turn_limit_records_the_reason_in_its_own_log() {
    let fixture = Fixture::new("child-turn-limit");
    let provider = FakeProvider::start(vec![
        Reply::tool("Spawn", "{\"goal\":\"look once\",\"max_turns\":1}"),
        Reply::tool("Read", "{\"path\":\"a.txt\"}"),
        Reply::text("REPORT: looked."),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n",
        provider.base_url()
    ));
    let run = fixture.cli(&["run", "get a second opinion"]);
    assert!(
        a_session_logs_an_error_saying(&fixture, "the limit it was given"),
        "a child stopped by its turn limit recorded no error in its own log:\n{}",
        run.all()
    );
}

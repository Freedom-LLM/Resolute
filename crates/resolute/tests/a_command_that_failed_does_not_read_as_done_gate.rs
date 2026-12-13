mod common;

use common::{FakeProvider, Fixture, Reply};
use resolute::events::Event;

fn a_run_whose_command_exits_non_zero(tag: &str) -> Vec<serde_json::Value> {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Bash",
            &serde_json::json!({ "command": "ls ./nothing-of-this-name" }).to_string(),
        ),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n",
        provider.base_url(),
    ));
    fixture.cli(&["run", "list a directory"]);
    fixture.events()
}

#[test]
fn a_command_that_exits_non_zero_is_recorded_as_work_that_did_not_succeed() {
    let events = a_run_whose_command_exits_non_zero("nonzero");
    let done = events
        .iter()
        .find(|event| event["type"] == serde_json::json!("tool_result"))
        .expect("a tool result");
    assert!(
        done["payload"]["result"]["exit_code"].as_i64().unwrap_or(0) != 0,
        "the command under test exited zero, so this gate is measuring nothing: {done:#?}"
    );
    assert_eq!(
        done["payload"]["work_succeeded"],
        serde_json::json!(false),
        "a tool result for a command that exited non-zero carries no work_succeeded \
         of false, so the record does not distinguish a failed command from a \
         finished one: {done:#?}"
    );
}

#[test]
fn what_the_page_reads_is_what_the_product_decided() {
    let canvas = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("the repository root")
            .join("dashboard/src/components/Canvas.tsx"),
    )
    .expect("the page that draws a tool call");
    assert!(
        canvas.contains("payload.work_succeeded === false"),
        "the page does not read work_succeeded, so a tool call whose work failed draws \
         as one that succeeded"
    );
}

#[test]
fn the_run_explanation_reads_the_work_and_not_only_the_tool() {
    let turns = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/chronicle/turns.rs"),
    )
    .expect("the run explanation");
    let at = turns
        .find("run.success = ")
        .expect("something decides whether a tool call succeeded");
    let tail = &turns[at..(at + 400).min(turns.len())];
    assert!(
        tail.contains("work_succeeded"),
        "the run explanation answers from whether the tool ran, so a command that \
         failed is explained as one that worked:\n{tail}"
    );
}

#[test]
fn control_a_command_that_exits_zero_is_recorded_as_work_that_succeeded() {
    let fixture = Fixture::new("zero");
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Bash",
            &serde_json::json!({ "command": "ls ." }).to_string(),
        ),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key-that-is-long\"\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n",
        provider.base_url(),
    ));
    fixture.cli(&["run", "run a command that works"]);
    let done = fixture
        .events()
        .into_iter()
        .find(|event| event["type"] == serde_json::json!("tool_result"))
        .expect("a tool result");
    assert_eq!(
        done["payload"]["work_succeeded"],
        serde_json::json!(true),
        "a command that exited zero is recorded as work that failed: {done:#?}"
    );
}

fn scratch() -> std::path::PathBuf {
    let base = match std::env::var_os("RESOLUTE_GATE_SCRATCH") {
        Some(chosen) => std::path::PathBuf::from(chosen),
        None => resolute::storage::scratch::root(),
    };
    let dir = base.join(format!("failed-reads-back-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn tool_result_line(command: &str, cwd: &std::path::Path) -> String {
    let outcome =
        ordinary_call::run("Bash", &serde_json::json!({ "command": command }), cwd);
    let worked = resolute::tools::the_work_a_tool_did_succeeded(&outcome.result);
    let mut payload = serde_json::Map::new();
    payload.insert("call_id".into(), serde_json::Value::from("call_1"));
    payload.insert("tool".into(), serde_json::Value::from("Bash"));
    payload.insert("success".into(), serde_json::Value::from(outcome.success));
    if let Some(worked) = worked {
        payload.insert("work_succeeded".into(), serde_json::Value::from(worked));
    }
    payload.insert("result".into(), serde_json::Value::Object(outcome.result));
    payload.insert("duration_ms".into(), serde_json::Value::from(0));
    payload.insert("storage".into(), serde_json::Value::from("inline"));
    let event = Event::new(1, "2026-01-01T00:00:00Z", "s_1", "tool_result", payload);
    resolute::cli::sessions_cmd::render(&event)
}

#[test]
fn a_shell_command_that_exits_nonzero_reads_back_as_failed_not_as_work_that_was_done() {
    let dir = scratch();
    let failed = tool_result_line("sh -c 'exit 3'", &dir);
    assert!(
        failed.contains("FAILED"),
        "a Bash command that exited 3 succeeded as a tool call but failed at its work; the \
         operator's log must read it back as FAILED, not as work that was done: {failed}"
    );
    assert!(
        !failed.contains("Bash ok"),
        "the failed command was read back as `Bash ok`, which tells the operator work was done \
         that was not: {failed}"
    );

    let ok = tool_result_line("sh -c 'exit 0'", &dir);
    assert!(
        ok.contains("Bash ok"),
        "a command that exited zero must still read back as ok, or the reader cries wolf: {ok}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

fn a_row(id: &str) -> resolute::cli::sessions_cmd::Row {
    resolute::cli::sessions_cmd::Row {
        id: id.to_string(),
        state: resolute::session::state::State::Running,
        project: "proj".to_string(),
        model: "test/model".to_string(),
        fell_back_to: None,
        events: 1,
        started: "2026-01-01T00:00:00Z".to_string(),
        agent: Some("agent".to_string()),
        turns: 1,
        duration_sec: Some(1),
        last_activity: "now".to_string(),
        not_whole: None,
        first_words: None,
        first_words_from: None,
        first_words_via: None,
        name: None,
    }
}

#[test]
fn the_sessions_table_keeps_its_columns_under_an_identifier_wider_than_the_column() {
    let wide = "s_0123456789abcdef0123456789abcdef";
    let table = resolute::cli::sessions_cmd::sessions_table(&[a_row(wide)]);
    let mut lines = table.lines();
    let header = lines.next().expect("the table has a header");
    let row = lines.next().expect("the table has a row");

    let state_at = header
        .find("STATE")
        .expect("the header names a STATE column");
    assert_eq!(
        row.find("running"),
        Some(state_at),
        "an identifier wider than the identifier column pushed every later column out \
         of line with its heading:\n{table}"
    );
    assert!(
        row.starts_with(wide),
        "the identifier was cut to fit the column, so the operator cannot copy it into \
         `resolute kill` or `resolute log`:\n{table}"
    );
}

#[path = "common/ordinary_call.rs"]
mod ordinary_call;

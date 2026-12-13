mod common;

use common::{FakeProvider, Fixture, Reply};

#[test]
fn a_task_given_where_a_session_is_already_running_runs_in_a_fresh_session() {
    let provider = FakeProvider::start(vec![Reply::text("First."), Reply::text("Second.")]);
    let fixture = Fixture::new("daemon-run-already-here");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let first = fixture.cli(&["run", "--detach", "the first task"]);
    assert!(first.ok, "the control failed: run --detach did not start:\n{}", first.all());
    let first_id = first.stdout.trim().to_string();

    let second = fixture.cli_stdin(&["run", "the second task"], "");

    assert!(second.ok, "a task given beside a running session did not run:\n{}", second.all());
    assert!(
        !second.all().contains("already running here"),
        "the task was turned away because another session runs here:\n{}",
        second.all()
    );
    assert!(
        provider.requests().iter().any(|request| serde_json::to_string(request).unwrap_or_default().contains("the second task")),
        "the second task never reached the model, so it was not run"
    );
    assert!(
        !first_id.is_empty() && !second.all().contains(&first_id),
        "the second task was given to the session already running ({first_id}) rather than a fresh one:\n{}",
        second.all()
    );
}

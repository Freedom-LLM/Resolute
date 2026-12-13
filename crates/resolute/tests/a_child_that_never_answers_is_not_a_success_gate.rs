mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn spawn_result(tag: &str, child_reply: Reply) -> (serde_json::Value, String) {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![
        Reply::tool("Spawn", "{\"goal\":\"read the build log\"}"),
        child_reply,
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n",
        provider.base_url()
    ));
    let run = fixture.cli(&["run", "get a second opinion"]);
    let result = events_of(&fixture.events(), "tool_result")
        .into_iter()
        .find(|e| e["payload"]["tool"] == "Spawn")
        .cloned()
        .unwrap_or_else(|| panic!("the Spawn call has no result:\n{}", run.all()));
    (result, run.all())
}

#[test]
fn a_child_whose_model_never_answers_is_reported_as_failed() {
    let (result, screen) =
        spawn_result("child-dies-first-call", Reply::failure(401, "{\"error\":\"bad key\"}"));
    assert_eq!(
        result["payload"]["success"], false,
        "a child that never got one answer from its model was reported to the parent \
         as a success:\n{result}\n{screen}"
    );
}

#[test]
fn a_child_whose_model_answers_is_reported_as_completed() {
    let (result, screen) = spawn_result("child-answers", Reply::text("REPORT: the log is clean."));
    assert_eq!(
        result["payload"]["success"], true,
        "the control: a child that answered was not reported as completed:\n{result}\n{screen}"
    );
}

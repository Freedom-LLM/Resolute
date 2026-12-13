mod common;

use common::{FakeProvider, Fixture, Reply};
use serde_json::Value;

const STEPS: usize = 40;

fn a_session_with_a_bash_budget_of(tag: &str, budget: u32) -> (String, Vec<Value>) {
    let mut replies: Vec<Reply> = (0..STEPS)
        .map(|step| Reply::tool("Bash", &serde_json::json!({ "command": format!("echo step {step}") }).to_string()))
        .collect();
    replies.push(Reply::text("All finished."));
    let provider = FakeProvider::start(replies);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[tool_budgets]\nBash = {budget}\n",
        provider.base_url()
    ));
    let said = fixture.cli(&["run", "--no-setup", "Work through the steps."]).all();
    (said, fixture.events())
}

fn count(log: &[Value], kind: &str) -> usize {
    log.iter().filter(|event| event["type"] == kind).count()
}

#[test]
fn a_turn_whose_replies_the_budget_refuses_stops_and_names_the_budget() {
    let (said, log) = a_session_with_a_bash_budget_of("budget-held", 3);
    let refused = count(&log, "tool_budget_exceeded");
    assert!(refused >= 1, "the control failed: the budget never refused a call:\n{said}");
    assert!(
        refused <= crate_bound(),
        "the budget refused {refused} calls in a row and the turn kept asking the model; each refusal \
         is a model request that runs nothing:\n{said}"
    );
    assert!(said.contains("the tool budget"), "the turn stopped without saying the budget stopped it:\n{said}");
}

#[test]
fn control_a_budget_that_holds_lets_the_turn_run_on() {
    let (said, log) = a_session_with_a_bash_budget_of("budget-free", 100);
    assert_eq!(count(&log, "tool_budget_exceeded"), 0, "{said}");
    assert!(count(&log, "tool_result") >= STEPS, "a turn with budget to spare stopped early:\n{said}");
}

fn crate_bound() -> usize {
    resolute::session::turn::REPLIES_HELD_BACK_BEFORE_THE_TURN_STOPS
}

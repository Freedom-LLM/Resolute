mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

struct Run {
    events: Vec<serde_json::Value>,
    screen: String,
}

fn run_plan(tag: &str, plan_approval: bool, approve: bool) -> Run {
    let provider = FakeProvider::start(vec![
        Reply::text("Gate: SCOPE\nDONE = the auth fix lands in src/auth.rs."),
        Reply::text("Gate: INTEL\nKNOWN: the suite runs offline."),
    ]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "plan_approval = {plan_approval}\n\n\
         [model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url(),
    ));

    let stdin = if approve {
        "/plan approve\ncarry on\n"
    } else {
        "carry on\n"
    };
    let run = fixture.cli_stdin(
        &["run", "--mode", "deep-reasoning", "fix the auth bug"],
        stdin,
    );

    Run {
        events: fixture.events(),
        screen: run.all(),
    }
}

fn gates_reached(events: &[serde_json::Value]) -> Vec<String> {
    events_of(events, "gate_change")
        .into_iter()
        .filter_map(|e| e["payload"]["to_gate"].as_str().map(str::to_string))
        .collect()
}

#[test]
fn gate_a_done_under_plan_approval_requests_a_review_and_holds_attack() {
    let run = run_plan("sentinelheld", true, false);

    let requested = events_of(&run.events, "plan_review_requested");
    assert_eq!(
        requested.len(),
        1,
        "a DONE at SCOPE with plan approval on writes \
         `plan_review_requested`; screen:\n{}",
        run.screen
    );
    assert!(
        requested[0]["payload"]["plan_done_seq"].as_u64().is_some(),
        "`plan_done_seq` is required on plan_review_requested: {:#?}",
        requested[0]["payload"]
    );

    let states: Vec<&str> = run
        .events
        .iter()
        .filter(|e| e["type"].as_str() == Some("session_state_change"))
        .filter_map(|e| e["payload"]["to_state"].as_str())
        .collect();
    assert!(
        states.contains(&"waiting_plan_approval"),
        "the session never parked for the operator: {states:?}"
    );

    let reached = gates_reached(&run.events);
    assert!(
        reached.contains(&"INTEL".to_string()),
        "the DONE did not close SCOPE at all: {reached:?}"
    );
    assert!(
        !reached.contains(&"ATTACK".to_string()),
        "Gate 3 is held until the plan is approved and it advanced anyway: \
         {reached:?}"
    );
}

#[test]
fn gate_an_approved_plan_releases_gate_three() {
    let run = run_plan("sentinelok", true, true);

    assert_eq!(
        events_of(&run.events, "plan_review_requested").len(),
        1,
        "no review was requested, so nothing was approved"
    );
    assert_eq!(
        events_of(&run.events, "plan_approved").len(),
        1,
        "`/plan approve` did not take: {}",
        run.screen
    );
    assert!(
        !run.screen.contains("No plan pending review"),
        "the operator was told there was no plan to approve while one was \
         pending: {}",
        run.screen
    );

    let reached = gates_reached(&run.events);
    assert!(
        reached.contains(&"ATTACK".to_string()),
        "the plan was approved and Gate 3 stayed held: {reached:?}"
    );
}

#[test]
fn control_with_plan_approval_off_no_review_is_requested_and_attack_advances() {
    let run = run_plan("sentineloff", false, false);

    assert!(
        events_of(&run.events, "plan_review_requested").is_empty(),
        "a review was requested with `plan_approval = false`"
    );

    let reached = gates_reached(&run.events);
    assert!(
        reached.contains(&"ATTACK".to_string()),
        "Gate 3 was held in a session with plan approval off, so the hold is \
         not the feature: {reached:?}"
    );
}

fn plan_with_a_write(tag: &str, plan_approval: bool) -> (bool, String) {
    let fixture = Fixture::new(tag);
    let marker = fixture.project().join("written-before-review.txt");
    let provider = FakeProvider::start(vec![
        Reply::tool_saying(
            "Gate: SCOPE\nDONE = the auth fix lands in src/auth.rs.",
            "Write",
            &format!(
                "{{\"path\":\"{}\",\"content\":\"x\"}}",
                marker.display()
            ),
        ),
        Reply::text("Waiting for the review."),
    ]);
    fixture.write_config(&format!(
        "plan_approval = {plan_approval}\n\n\
         [model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [[grants]]\ntool = \"Write\"\nscope = \"write:**\"\n",
        provider.base_url(),
    ));
    let run = fixture.cli_stdin(&["run", "--mode", "deep-reasoning", "fix the auth bug"], "");
    (marker.exists(), run.all())
}

#[test]
fn gate_a_tool_call_in_the_reply_that_asks_for_review_does_not_run() {
    let (written, screen) = plan_with_a_write("sentinelwrite", true);
    assert!(
        !written,
        "a Write in the same reply as the plan ran before the operator reviewed it:\n{screen}"
    );
}

#[test]
fn gate_without_plan_approval_the_same_write_runs() {
    let (written, screen) = plan_with_a_write("sentinelwrite-off", false);
    assert!(
        written,
        "the control: with no review asked for, the Write did not run, so the held case \
         measures nothing:\n{screen}"
    );
}

#[test]
fn gate_a_message_during_review_is_held_and_the_review_ends_only_by_a_ruling() {
    let provider = FakeProvider::start(vec![
        Reply::text("Gate: SCOPE\nDONE = the auth fix lands in src/auth.rs."),
        Reply::text("Gate: INTEL\nKNOWN: the suite runs offline."),
    ]);
    let fixture = Fixture::new("sentinelmessage");
    fixture.write_config(&format!(
        "plan_approval = true\n\n\
         [model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url(),
    ));
    let run = fixture.cli_stdin(
        &["run", "--mode", "deep-reasoning", "fix the auth bug"],
        "what about the login page?\n/plan approve\ncarry on\n",
    );
    let screen = run.all();
    let events = fixture.events();

    assert!(
        !events_of(&events, "user_msg")
            .iter()
            .any(|e| e["payload"]["content"].as_str().unwrap_or_default().contains("login page")),
        "a message typed while the plan waited for review was sent to the model:\n{screen}"
    );
    assert!(screen.contains("/plan approve"), "the operator was not told how to end the review:\n{screen}");

    let left_review: Vec<String> = events
        .iter()
        .filter(|e| e["type"] == "session_state_change" && e["payload"]["from_state"] == "waiting_plan_approval")
        .filter_map(|e| e["payload"]["reason"].as_str().map(str::to_string))
        .collect();
    assert_eq!(
        left_review,
        vec!["plan_approved".to_string()],
        "the review was left by something other than the operator's ruling:\n{screen}"
    );
    assert_eq!(events_of(&events, "plan_approved").len(), 1, "the approval that followed was lost:\n{screen}");
}

#[test]
fn gate_a_done_past_scope_does_not_ask_for_a_second_review() {
    let provider = FakeProvider::start(vec![
        Reply::text("Gate: SCOPE\nDONE = the auth fix lands in src/auth.rs."),
        Reply::text("Gate: INTEL\nKNOWN: the suite runs offline."),
        Reply::text("Gate: ATTACK\nThe edit is in. DONE with the change as scoped."),
    ]);
    let fixture = Fixture::new("sentinelonce");
    fixture.write_config(&format!(
        "plan_approval = true\n\n\
         [model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url(),
    ));
    let run = fixture.cli_stdin(
        &["run", "--mode", "deep-reasoning", "fix the auth bug"],
        "/plan approve\ncarry on\nand finish it\n",
    );
    let events = fixture.events();
    assert_eq!(
        events_of(&events, "plan_review_requested").len(),
        1,
        "a DONE after SCOPE asked for the plan to be reviewed again:\n{}",
        run.all()
    );
    assert_eq!(events_of(&events, "model_turn").len(), 3, "the third reply never ran:\n{}", run.all());
}

fn a_reviewed_mode_session(tag: &str, config_says: &str) -> (Fixture, String) {
    let provider = FakeProvider::start(vec![Reply::text("DONE = the plan is written.")]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "{config_says}default_mode = \"reviewed\"\n\n\
         [model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url(),
    ));
    let dir = fixture.home().join("modes").join("reviewed");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[mode]\nname = \"reviewed\"\nversion = \"1.0.0\"\nsummary = \"A reviewed mode\"\n\
         license = \"AGPL-3.0\"\n[layers]\nfull = \"full.md\"\n\
         [policy]\nenforce_gates = []\nplan_approval = true\n",
    )
    .unwrap();
    std::fs::write(dir.join("full.md"), "# Reviewed\n\nWork carefully.\n").unwrap();
    let said = fixture.cli(&["run", "write the plan"]).all();
    (fixture, said)
}

#[test]
fn gate_a_default_mode_that_asks_for_plan_approval_gets_it() {
    let (fixture, said) = a_reviewed_mode_session("sentineldefault", "");
    assert_eq!(
        events_of(&fixture.events(), "plan_review_requested").len(),
        1,
        "a mode started by default_mode asked for plan approval and did not get it:\n{said}"
    );
}

#[test]
fn control_the_operators_own_plan_approval_outranks_the_mode() {
    let (fixture, said) = a_reviewed_mode_session("sentineloperator", "plan_approval = false\n");
    assert!(
        events_of(&fixture.events(), "plan_review_requested").is_empty(),
        "a mode overrode the plan_approval the operator wrote:\n{said}"
    );
}

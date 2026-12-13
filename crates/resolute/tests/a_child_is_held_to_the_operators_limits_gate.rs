mod common;

use common::processes::Owned;
use common::reads::{absent_or_list, absent_or_read};
use common::{ANSWERS_ON_STDIN, FakeProvider, Fixture, Reply, events_of};

const CHILD_MARKER: &str = "ledger\\nchild";

fn every_event(fixture: &Fixture) -> Vec<serde_json::Value> {
    absent_or_list(&fixture.home().join("sessions"))
        .into_iter()
        .flat_map(|session| {
            absent_or_read(&session.path().join("events.jsonl"))
                .lines()
                .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                .collect::<Vec<_>>()
        })
        .collect()
}

fn the_childs_write(fixture: &Fixture) -> Option<serde_json::Value> {
    every_event(fixture)
        .into_iter()
        .find(|event| event["type"] == "tool_result" && event["payload"]["tool"] == "Write")
}

fn spawn_args(wait: bool, mode: Option<&str>) -> String {
    let mut args = serde_json::json!({ "goal": "write the ledger", "context": "ledger\nchild", "wait": wait });
    if !wait { args["canary"] = serde_json::json!({"expected_sec": 60}); }
    if let Some(mode) = mode {
        args["mode"] = serde_json::Value::from(mode);
    }
    args.to_string()
}

fn configured(fixture: &Fixture, provider: &FakeProvider, extra: &str) {
    fixture.write_config(&format!(
        "{extra}\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\
         \n[[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n",
        provider.base_url()
    ));
}

struct Asked {
    fixture: Fixture,
    settled_after: Option<std::time::Duration>,
    asked: bool,
    spawned: bool,
}

fn a_childs_question_nobody_answers(tag: &str, wait: bool, extra: &str, watch_for: std::time::Duration) -> Asked {
    let provider = FakeProvider::start_routed(
        vec![Reply::tool("Spawn", &spawn_args(wait, None)), Reply::text("Finished.")],
        CHILD_MARKER,
        vec![
            Reply::tool("Write", "{\"path\":\"ledger.txt\",\"content\":\"written\"}"),
            Reply::text("REPORT: done."),
        ],
    );
    let fixture = Fixture::new(tag);
    configured(&fixture, &provider, extra);
    let said = std::fs::File::create(fixture.root.join("said.txt")).unwrap();
    let mut run = Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["run", "--no-setup", ANSWERS_ON_STDIN, "delegate the ledger"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(said.try_clone().unwrap())
            .stderr(said)
            .spawn()
            .expect("the binary starts"),
    );
    let held_open = run.take_stdin();
    let started = std::time::Instant::now();
    let mut settled_after = None;
    while started.elapsed() < watch_for {
        if the_childs_write(&fixture).is_some() {
            settled_after = Some(started.elapsed());
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let events = every_event(&fixture);
    let asked = events.iter().any(|event| event["type"] == "perm_request" && event["payload"]["tool"] == "Write");
    let spawned = !events_of(&events, "subagent_spawn").is_empty();
    drop(held_open);
    let closing = std::time::Instant::now();
    while run.try_wait().ok().flatten().is_none() && closing.elapsed() < std::time::Duration::from_secs(10) {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = run.kill();
    let _ = run.wait();
    common::stop_fixture_daemon(&fixture.home());
    Asked { fixture, settled_after, asked, spawned }
}

fn a_childs_question_outlasts_the_operators_window(tag: &str, wait: bool) {
    let waited = a_childs_question_nobody_answers(
        tag,
        wait,
        "[limits]\nquestion_timeout_minutes = 1\n",
        std::time::Duration::from_secs(80),
    );
    let said = common::reads::absent_or_read(&waited.fixture.root.join("said.txt"));
    assert!(waited.spawned, "the control failed: no sub-agent was started:\n{said}");
    assert!(waited.asked, "the control failed: the sub-agent's write was never asked about, so nothing here waited:\n{said}");
    if let Some(after) = waited.settled_after {
        let result = the_childs_write(&waited.fixture).map(|event| event.to_string()).unwrap_or_default();
        panic!("a sub-agent's permission question lapsed in the operator's one-minute window after {after:?} instead of waiting to be answered: {result}\n{said}");
    }
    assert!(!waited.fixture.project().join("ledger.txt").exists(), "the unanswered write ran");
}

#[test]
fn a_question_from_a_sub_agent_the_parent_waits_on_waits_past_the_operators_window() {
    a_childs_question_outlasts_the_operators_window("child-window-waited", true);
}

#[test]
fn a_question_from_a_sub_agent_in_the_background_waits_past_the_operators_window() {
    a_childs_question_outlasts_the_operators_window("child-window-background", false);
}

fn install_mode(fixture: &Fixture, name: &str, plan_approval: bool) {
    install_a_mode(fixture, name, plan_approval, true);
}

fn install_a_mode(fixture: &Fixture, name: &str, plan_approval: bool, gated: bool) {
    let dir = fixture.home().join("modes").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[mode]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"A mode\"\nlicense = \"AGPL-3.0\"\n\
             [layers]\nfull = \"full.md\"\n[policy]\nenforce_gates = [{}]\nplan_approval = {plan_approval}\n",
            if gated { "\"SCOPE\"" } else { "" }
        ),
    )
    .unwrap();
    let body = match gated {
        true => "# The mode\n\nWork in gates: SCOPE -> ATTACK -> VERIFY.\n",
        false => "# The mode\n\nPlan, then build.\n",
    };
    std::fs::write(dir.join("full.md"), body).unwrap();
}

fn a_child_where_plan_approval_applies(tag: &str, wait: bool, extra: &str, mode: Option<&str>) -> (String, bool, String) {
    let provider = FakeProvider::start_routed(
        vec![Reply::tool("Spawn", &spawn_args(wait, mode)), Reply::text("Finished.")],
        CHILD_MARKER,
        vec![Reply::text("REPORT: done.")],
    );
    let fixture = Fixture::new(tag);
    install_mode(&fixture, "planned", true);
    install_mode(&fixture, "unplanned", false);
    install_a_mode(&fixture, "ungated", true, false);
    configured(&fixture, &provider, extra);
    let run = fixture.cli(&["run", "--no-setup", "delegate the ledger"]);
    let events = every_event(&fixture);
    let spawn = events
        .iter()
        .find(|event| event["type"] == "tool_result" && event["payload"]["tool"] == "Spawn")
        .map(|event| event.to_string())
        .unwrap_or_default();
    let spawned = !events_of(&events, "subagent_spawn").is_empty();
    common::stop_fixture_daemon(&fixture.home());
    (spawn, spawned, run.all())
}

fn plan_approval_is_not_skipped_by_a_sub_agent(tag: &str, wait: bool, extra: &str, mode: Option<&str>) {
    let (control, control_spawned, control_said) = a_child_where_plan_approval_applies(&format!("{tag}-control"), wait, "", Some("unplanned"));
    assert!(control_spawned, "the control failed: a sub-agent in a mode without plan approval was not started: {control}\n{control_said}");
    assert!(!control.contains("plan approval"), "the control failed: a Spawn plan approval does not apply to names it: {control}");
    let (spawn, spawned, said) = a_child_where_plan_approval_applies(tag, wait, extra, mode);
    assert!(!spawned, "a sub-agent was started where plan approval applies, and nobody can review its plan: {spawn}\n{said}");
    assert!(spawn.contains("plan approval"), "the Spawn refusal does not name plan approval: {spawn}\n{said}");
}

#[test]
fn a_sub_agent_the_parent_waits_on_is_not_started_in_a_mode_that_asks_for_plan_approval() {
    plan_approval_is_not_skipped_by_a_sub_agent("child-plan-mode-waited", true, "", Some("planned"));
}

#[test]
fn a_sub_agent_in_the_background_is_not_started_in_a_mode_that_asks_for_plan_approval() {
    plan_approval_is_not_skipped_by_a_sub_agent("child-plan-mode-background", false, "", Some("planned"));
}

#[test]
fn a_sub_agent_is_not_started_when_the_operator_wrote_plan_approval() {
    plan_approval_is_not_skipped_by_a_sub_agent("child-plan-operator", true, "plan_approval = true\n", Some("unplanned"));
    let (spawn, _, said) = a_child_where_plan_approval_applies("child-plan-operator-remedy", true, "plan_approval = true\n", Some("unplanned"));
    assert!(
        !spawn.contains("in a mode without plan approval"),
        "a refusal caused by the operator's plan_approval tells the model to retry in a mode without plan approval, which is refused the same way: {spawn}\n{said}"
    );
    assert!(spawn.contains("your configuration"), "a refusal caused by the operator's plan_approval does not say it comes from the configuration: {spawn}\n{said}");
}

fn starts_where_plan_approval_holds_nothing(tag: &str, mode: Option<&str>) {
    let (spawn, spawned, said) = a_child_where_plan_approval_applies(tag, true, "plan_approval = true\n", mode);
    assert!(spawned, "a sub-agent whose plan approval would hold nothing, since its mode has no gates, was refused: {spawn}\n{said}");
    assert!(!spawn.contains("plan approval"), "a sub-agent plan approval holds nothing for was refused for plan approval: {spawn}\n{said}");
}

#[test]
fn a_sub_agent_with_no_mode_starts_under_the_operators_plan_approval() {
    starts_where_plan_approval_holds_nothing("child-plan-modeless", None);
}

#[test]
fn a_sub_agent_in_a_mode_without_gates_starts_though_the_mode_asks_for_plan_approval() {
    starts_where_plan_approval_holds_nothing("child-plan-ungated", Some("ungated"));
}

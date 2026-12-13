mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

fn install_mode(fixture: &Fixture, name: &str) {
    let dir = fixture.home().join("modes").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[mode]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"A mode\"\n\
             license = \"AGPL-3.0\"\n\
             [layers]\nfull = \"full.md\"\n\
             [policy]\nenforce_gates = []\n\
             [[fragment]]\ntrigger = \"failure_class_event\"\n\
             text = \"DIAGNOSE BEFORE RETRYING\"\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("full.md"), "# The mode\n\nWork carefully.\n").unwrap();
}

fn fired_triggers(events: &[serde_json::Value]) -> Vec<String> {
    events_of(events, "fragment_fired")
        .iter()
        .filter_map(|e| e["payload"]["trigger"].as_str().map(str::to_string))
        .collect()
}

#[test]
fn control_a_write_that_ran_and_failed_fires_the_failure_fragment() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", "{\"path\":\"adir\",\"content\":\"x\"}"),
        Reply::text("It failed."),
    ]);
    let fixture = Fixture::new("refusedcallcontrol");
    std::fs::create_dir_all(fixture.project().join("adir")).unwrap();
    install_mode(&fixture, "diagnostic");
    fixture.write_config(&format!(
        "default_mode = \"diagnostic\"\n{}\n\
         [[grants]]\ntool = \"Write\"\nscope = \"write:./**\"\n",
        model_config(&provider)
    ));

    let run = fixture.cli(&["run", "run the failing command"]);
    assert!(run.ok, "the session did not run: {}", run.all());

    let events = fixture.events();
    let result = events_of(&events, "tool_result")
        .into_iter()
        .find(|e| e["payload"]["tool"] == "Write")
        .unwrap_or_else(|| panic!("no Write tool_result at all: {events:#?}"));
    assert_eq!(
        result["payload"]["success"],
        serde_json::Value::Bool(false),
        "the control's tool did not fail, so it controls nothing: {result}"
    );
    assert!(
        fired_triggers(&events)
            .iter()
            .any(|t| t == "failure_class_event"),
        "the fragment did not fire for a tool that ran and failed, so this gate \
         is not measuring the trigger at all: {events:#?}"
    );
}

#[test]
fn gate_a_refused_call_is_a_failure_the_mode_is_told_about() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\":\"echo hello\",\"timeout\":10}"),
        Reply::text("I was refused."),
    ]);
    let fixture = Fixture::new("refusedcall");
    install_mode(&fixture, "diagnostic");
    fixture.write_config(&format!(
        "default_mode = \"diagnostic\"\n{}\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\
         [tool_budgets]\nBash = 0\n",
        model_config(&provider)
    ));

    let run = fixture.cli(&["run", "run the command"]);
    assert!(run.ok, "the session did not run: {}", run.all());

    let events = fixture.events();

    assert!(
        !events_of(&events, "tool_budget_exceeded").is_empty(),
        "the budget did not refuse the call, so this gate proves nothing: {events:#?}"
    );
    let result = events_of(&events, "tool_result")
        .into_iter()
        .find(|e| e["payload"]["tool"] == "Bash")
        .unwrap_or_else(|| panic!("no Bash tool_result at all: {events:#?}"));
    assert_eq!(
        result["payload"]["success"],
        serde_json::Value::Bool(false),
        "a refused call was not logged as a failure: {result}"
    );

    assert_eq!(
        result["payload"]["result"]["status"], "budget_exceeded",
        "the refusal carries no typed result, so the `budget_exceeded` result \
         exists only as a sentence: {result}"
    );
    assert_eq!(
        result["payload"]["result"]["limit_type"], "session",
        "the result does not say WHICH budget ran out: {result}"
    );
    let error = result["payload"]["error"].as_str().unwrap_or_default();
    assert!(
        error.contains("call budget is spent") && error.contains("Do not move this work to another tool"),
        "the typed result replaced the sentence instead of joining it: {result}"
    );

    assert!(
        fired_triggers(&events)
            .iter()
            .any(|t| t == "failure_class_event"),
        "a refused write wrote `success=false` and the mode's failure fragment \
         never fired, so the trigger sees a tool that ran and not a tool that \
         was refused: {events:#?}"
    );
}

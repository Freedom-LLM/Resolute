mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn woken(tag: &str, replies: Vec<Reply>, runtime: &str) -> (Fixture, FakeProvider, String) {
    let provider = FakeProvider::start(replies);
    let (fixture, said) = woken_by(provider.base_url(), tag, runtime);
    (fixture, provider, said)
}

fn woken_by(base_url: String, tag: &str, runtime: &str) -> (Fixture, String) {
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "model_max_retries = 0\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        base_url
    ));
    let dir = fixture.root.join("pkg-scout");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\n\
             persona = \"scout reads before it answers.\"\n\n\
             [runtime]\nmodel = \"test/model\"\n{runtime}\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n"
        ),
    )
    .unwrap();
    let installed = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(installed.ok, "the control failed: the agent did not install: {}", installed.all());
    let activated = fixture.cli(&["agent", "activate", "scout"]);
    assert!(activated.ok, "the control failed: the agent did not activate: {}", activated.all());
    let run = fixture.cli(&["agent", "wake", "scout", "Say hello."]);
    let said = run.all();
    (fixture, said)
}

fn ending(fixture: &Fixture) -> (String, String) {
    let events = fixture.events();
    let last = events_of(&events, "session_state_change")
        .last()
        .map(|change| (*change).clone())
        .expect("the wake's session recorded no state change");
    (
        last["payload"]["to_state"].as_str().unwrap_or_default().to_string(),
        last["payload"]["reason"].as_str().unwrap_or_default().to_string(),
    )
}

#[test]
fn control_a_wake_that_answered_is_recorded_as_a_finished_task() {
    let (fixture, _provider, said) = woken("wake-answered", vec![Reply::text("Hello.")], "");
    assert_eq!(
        ending(&fixture),
        ("completed".to_string(), "task_complete".to_string()),
        "{said}"
    );
}

#[test]
fn a_wake_whose_model_call_failed_is_recorded_as_failed_not_as_a_finished_task() {
    let failing = (0..6).map(|_| Reply::failure(500, "{\"error\":\"down\"}")).collect();
    let (fixture, provider, said) = woken("wake-model-failed", failing, "");
    assert!(!provider.requests().is_empty(), "the control failed: the wake never reached the model: {said}");
    let (state, reason) = ending(&fixture);
    assert_eq!(state, "failed", "a wake whose model call failed ended `{state}: {reason}`: {said}");
    assert_eq!(reason, "error");
}

#[test]
fn a_wake_stopped_by_its_turn_limit_is_recorded_as_failed_on_a_resource_limit() {
    let replies = vec![
        Reply::tool("Read", "{\"path\":\"missing-one.txt\"}"),
        Reply::tool("Read", "{\"path\":\"missing-two.txt\"}"),
        Reply::text("Hello."),
    ];
    let (fixture, provider, said) = woken("wake-turn-limit", replies, "max_turns = 1\n");
    assert!(!provider.requests().is_empty(), "the control failed: the wake never reached the model: {said}");
    let (state, reason) = ending(&fixture);
    let seen: Vec<String> = fixture
        .events()
        .iter()
        .map(|event| event["type"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(state, "failed", "a wake the turn limit stopped ended `{state}: {reason}`: {said}\n{seen:?}");
    assert_eq!(reason, "resource_limit");
}

#[test]
fn a_wake_its_time_limit_stopped_before_it_answered_is_recorded_as_failed() {
    let provider = FakeProvider::start_holding(
        vec![
            Reply::tool("Read", "{\"path\":\"missing.txt\"}"),
            Reply::text("Hello."),
        ],
        0,
        std::time::Duration::from_secs(2),
    );
    let (fixture, said) = woken_by(provider.base_url(), "wake-no-answer", "timeout_sec = 1\n");
    assert!(said.contains("did not answer"), "the control failed: the wake answered: {said}");
    let (state, reason) = ending(&fixture);
    let seen: Vec<String> = fixture
        .events()
        .iter()
        .map(|event| event["type"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(state, "failed", "a wake that never answered ended `{state}: {reason}`: {said}\n{seen:?}");
}

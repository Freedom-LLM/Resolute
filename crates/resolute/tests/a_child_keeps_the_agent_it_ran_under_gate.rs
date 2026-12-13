mod common;

use common::{FakeProvider, Fixture, Reply};
use serde_json::Value;

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

fn install_agent(fixture: &Fixture, name: &str) {
    let dir = fixture.root.join(format!("pkg-{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\n\
             persona = \"{name} validates every source before surfacing a claim.\"\n\n\
             [runtime]\nmodel = \"test/model\"\n\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n\n\
             [access]\nprojects = [{project:?}]\n",
            project = fixture.project().display().to_string()
        ),
    )
    .unwrap();
    let installed = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(installed.ok, "agent install failed: {}", installed.all());
    let activated = fixture.cli(&["agent", "activate", name]);
    assert!(activated.ok, "agent activate failed: {}", activated.all());
}

fn starts(fixture: &Fixture) -> Vec<(String, Value)> {
    let sessions = fixture.home().join("sessions");
    std::fs::read_dir(&sessions)
        .unwrap()
        .flatten()
        .filter_map(|entry| {
            let text = common::reads::absent_or_read(&entry.path().join("events.jsonl"));
            let start: Value = text.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()).find(|event| event["type"] == "session_start")?;
            Some((entry.file_name().to_string_lossy().to_string(), start["payload"].clone()))
        })
        .collect()
}

#[test]
fn a_child_spawned_by_an_agent_is_resumed_as_that_agent() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Spawn", &serde_json::json!({"goal": "list the samples", "wait": true}).to_string()),
        Reply::text("The child listed three samples."),
        Reply::text("The parent read the child's list."),
    ]);
    let fixture = Fixture::new("child-keeps-agent");
    fixture.write_config(&format!("{}\n[[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n", model_config(&provider)));
    install_agent(&fixture, "scout");
    let run = fixture.cli_stdin(&["run", "--agent", "scout"], "List the samples\n");
    let started = starts(&fixture);
    let parent = started.iter().find(|(_, start)| start.get("parent_session").is_none());
    assert_eq!(parent.map(|(_, start)| start["agent"].clone()), Some(Value::from("scout")), "the control failed: the parent did not run as the agent:\n{}", run.all());
    let (child, _) = started.iter().find(|(_, start)| start.get("parent_session").is_some()).unwrap_or_else(|| panic!("the control failed: no child was spawned:\n{}", run.all()));
    let layout = resolute::storage::Layout::at(fixture.home());
    let resumed_as = resolute::session::chosen::the_agent_a_resume_runs_as(&layout, child, None);
    assert_eq!(resumed_as, Ok(Some("scout".to_string())), "a child spawned by agent `scout` would be resumed as no agent, without that agent's limits or its refusal of house devices");
}

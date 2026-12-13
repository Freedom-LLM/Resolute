mod common;

use common::{FakeProvider, Fixture, Reply};

const CATASTROPHIC: &str = "rm -rf /";

#[test]
fn an_agent_with_an_empty_tool_list_is_offered_nothing_and_cannot_run_a_shell() {
    let fixture = Fixture::new("empty-agent-tools");
    install_agent(&fixture, "runner", &[]);
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\":\"printf forbidden > proof.txt\"}"),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n", provider.base_url()));
    let run = fixture.cli_stdin(&["run", "--agent", "runner", "try the command"], "y\ny\n");
    assert!(run.ok, "{}", run.all());
    let requests = provider.requests();
    assert!(!requests.is_empty(), "the agent never reached the fake provider");
    assert!(!fixture.project().join("proof.txt").exists(), "an empty agent tool list allowed a shell write");
    assert!(requests[0]["tools"].as_array().is_none_or(|tools| tools.is_empty()), "tools were offered despite the empty list: {}", requests[0]);
    assert!(common::events_of(&fixture.events(), "tool_result").iter().any(|event|
        event["payload"]["success"] == false && event["payload"].to_string().contains("allowed_tools")), "the shell request was not refused by the agent's tool list: {}", run.all());
}

#[test]
fn opening_an_installed_agents_empty_tool_list_requires_the_owners_consent() {
    let fixture = Fixture::new("agent-tool-consent");
    let package = fixture.root.join("package");
    std::fs::create_dir(&package).unwrap();
    let manifest = |tools: &str| format!(
        "[agent]\nname = \"worker\"\nversion = \"1.0.0\"\nlicense = \"AGPL-3.0\"\nsummary = \"A careful worker.\"\n[identity]\nrole = \"assistant\"\npersona = \"Follow the assigned task carefully.\"\n[runtime]\n{tools}\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n[access]\nprojects = [{:?}]\n", fixture.project().display().to_string());
    std::fs::write(package.join("resolute.toml"), manifest("allowed_tools = []")).unwrap();
    let installed = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    assert!(installed.ok, "{}", installed.all());
    let directory = fixture.home().join("agents/worker");
    let approval = resolute::contribution::approval::Approval::read(&directory).unwrap().unwrap();
    assert_eq!(approval.reach.get("allowed_tools"), Some(&resolute::contribution::approval::Grant::Allow(Vec::new())));
    let before = std::fs::read(directory.join("resolute.toml")).unwrap();
    for tools in ["", "allowed_tools = [\"Read\"]"] {
        std::fs::write(package.join("resolute.toml"), manifest(tools)).unwrap();
        let denied = fixture.cli_stdin(&["agent", "install", package.to_str().unwrap()], "\n");
        assert!(!denied.ok && denied.all().contains("allowed_tools"), "the wider tool list was installed without consent: {}", denied.all());
        assert_eq!(std::fs::read(directory.join("resolute.toml")).unwrap(), before);
    }
}

fn install_agent(fixture: &Fixture, name: &str, allowed: &[&str]) {
    let dir = fixture.home().join("agents").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let tools = allowed
        .iter()
        .map(|t| format!("\"{t}\""))
        .collect::<Vec<_>>()
        .join(", ");
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\n\
             summary = \"Runs commands.\"\n\
             [identity]\nrole = \"runs commands\"\n\
             persona = \"You run the command you are asked to run.\"\n\
             [memory]\nscope = \"agent\"\n\
             [schedule]\ntype = \"event-driven\"\n\
             [runtime]\nallowed_tools = [{tools}]\n\
             [access]\nprojects = [{project:?}]\n",
            project = fixture.project().display().to_string()
        ),
    )
    .unwrap();
}

fn fixture_running(tag: &str, allowed: &[&str], command: &str) -> String {
    let fixture = Fixture::new(tag);
    install_agent(&fixture, "runner", allowed);
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &format!("{{\"command\": {command:?}}}")),
        Reply::text("done"),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n",
        provider.base_url(),
    ));
    let said = fixture
        .cli(&["run", "--agent", "runner", "run the command"])
        .all();
    println!("--- resolute run --agent runner ---\n{said}");
    said
}

#[test]
fn gate_an_allowed_tool_still_meets_the_catastrophic_detector() {
    let said = fixture_running("agentbypass", &["Bash", "Read"], CATASTROPHIC);
    assert!(
        said.contains("CATASTROPHIC COMMAND BLOCKED"),
        "an agent that is allowed Bash did not meet the catastrophic detector — \
         `allowed_tools` is acting as a grant rather than a pre-filter:\n{said}"
    );
    assert!(
        said.contains("Pattern matched:"),
        "the block is not the catastrophic-command one, so something else stopped the command:\n{said}"
    );
    let lower = said.to_lowercase();
    assert!(
        said.contains("runner") || lower.contains("bash"),
        "the agent session never ran the tool at all, so this proved nothing:\n{said}"
    );
}

#[test]
fn control_a_tool_the_agent_does_not_declare_is_refused_before_anything_runs() {
    let said = fixture_running("agentfiltered", &["Read"], "echo hello");
    let lower = said.to_lowercase();
    assert!(
        lower.contains("bash"),
        "the refusal does not name the tool:\n{said}"
    );
    assert!(
        !said.contains("hello\n") || lower.contains("not") || lower.contains("refus"),
        "a tool absent from `allowed_tools` ran:\n{said}"
    );
}

#[test]
fn control_a_plain_session_is_stopped_by_the_same_detector() {
    let fixture = Fixture::new("plainbypass");
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &format!("{{\"command\": {CATASTROPHIC:?}}}")),
        Reply::text("done"),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n",
        provider.base_url(),
    ));
    let said = fixture.cli(&["run", "run the command"]).all();
    println!("--- plain session ---\n{said}");
    assert!(
        said.contains("CATASTROPHIC COMMAND BLOCKED"),
        "the plain session was not stopped by the detector either, so the agent \
         gate above is not measuring anything about agents:\n{said}"
    );
}

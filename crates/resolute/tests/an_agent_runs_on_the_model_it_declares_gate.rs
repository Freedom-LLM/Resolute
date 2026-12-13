mod common;

use common::{FakeProvider, Fixture, Reply};

fn an_agent_on(fixture: &Fixture, model: &str) {
    let dir = fixture.root.join("pkg-scout");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\npersona = \"Scout reads and reports.\"\n\n\
             [runtime]\nmodel = \"{model}\"\n\n[memory]\nscope = \"agent\"\n\n[schedule]\ntype = \"event-driven\"\n\n\
             [access]\nprojects = [{project:?}]\n",
            project = fixture.project().display().to_string()
        ),
    )
    .unwrap();
    let installed = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(installed.ok, "the control failed: the agent was not installed: {}", installed.all());
}

#[test]
fn an_agent_run_from_the_terminal_runs_on_the_model_its_manifest_declares() {
    let configured = FakeProvider::start(vec![Reply::text("From the configured model.")]);
    let its_own = FakeProvider::start(vec![Reply::text("From the agent's own model.")]);
    let fixture = Fixture::new("agent-declared-model");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [providers.deepseek]\nbase_url = \"{}\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        configured.base_url(),
        its_own.base_url()
    ));
    let added = fixture.cli(&["models", "add", "--backend", "deepseek", "--id", "own/agent-model", "--window", "200000"]);
    assert!(added.ok, "the control failed: the agent's model was not added: {}", added.all());
    an_agent_on(&fixture, "own/agent-model");
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--agent", "scout", "--no-setup", "hello"]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while its_own.requests().is_empty() && configured.requests().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = fixture.cli(&["daemon", "stop"]);
    assert!(
        configured.requests().is_empty(),
        "an agent that declares `own/agent-model` was run on the configured model instead: {:?}\n{}",
        configured.requests().iter().map(|request| request["model"].clone()).collect::<Vec<_>>(),
        run.all()
    );
    assert!(
        its_own.requests().iter().any(|request| request["model"] == "own/agent-model"),
        "the agent's own model was never asked:\n{}",
        run.all()
    );
}

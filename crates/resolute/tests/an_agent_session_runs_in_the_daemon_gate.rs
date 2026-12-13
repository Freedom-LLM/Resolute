mod common;

use common::{FakeProvider, Fixture, Reply};

const PERSONA: &str = "Scout validates every source before surfacing a claim.";

fn install_scout(fixture: &Fixture) {
    install_scout_declaring(fixture, "mode = \"deep-reasoning\"\n");
}

fn install_scout_declaring(fixture: &Fixture, mode_line: &str) {
    let dir = fixture.root.join("pkg-scout");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\npersona = \"{PERSONA}\"\n\n\
             [runtime]\nmodel = \"test/model\"\n{mode_line}\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n\n\
             [access]\nprojects = [{project:?}]\n",
            project = fixture.project().display().to_string()
        ),
    )
    .unwrap();
    let installed = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(installed.ok, "agent install failed: {}", installed.all());
}

#[test]
fn a_session_started_in_the_daemon_as_an_agent_runs_as_that_agent() {
    let provider = FakeProvider::start(vec![Reply::text("Looked."), Reply::text("Looked.")]);
    let fixture = Fixture::new("daemon-agent");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    install_scout(&fixture);

    let _daemon = fixture.start_daemon();
    let attached = fixture.cli_stdin(&["run", "--agent", "scout", "look"], "");
    let events = fixture.events();
    let sent: String = provider.requests().iter().map(|request| request.to_string()).collect();
    let stopped = fixture.cli(&["daemon", "stop"]);

    assert!(
        attached.all().contains("Looked."),
        "the daemon session never answered, so nothing below is measured:\n{}\n{}",
        attached.all(),
        stopped.all()
    );
    assert!(
        attached.all().contains("Running as agent `scout`"),
        "the attached terminal was not told which agent the session runs as:\n{}",
        attached.all()
    );
    assert!(sent.contains(PERSONA), "the agent's persona never reached the model:\n{sent}");
    let start = events
        .iter()
        .find(|event| event["type"] == "session_start")
        .expect("a session_start event");
    assert_eq!(start["payload"]["agent"], "scout", "the session log does not name its agent: {start}");
    assert!(
        events.iter().any(|event| event["type"] == "mode_change" && event["payload"]["mode"] == "deep-reasoning"),
        "the agent's declared mode was not activated in the daemon session"
    );
}

#[test]
fn a_session_started_in_the_terminal_as_an_agent_carries_its_persona() {
    let provider = FakeProvider::start(vec![Reply::text("Looked.")]);
    let fixture = Fixture::new("terminal-agent-persona");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    install_scout(&fixture);
    let run = fixture.cli_stdin(&["run", "--agent", "scout", "look"], "");
    let sent: String = provider.requests().iter().map(|request| request.to_string()).collect();
    assert!(
        run.all().contains("Looked."),
        "the session never answered, so nothing below is measured:\n{}",
        run.all()
    );
    assert!(sent.contains(PERSONA), "an agent session started with --agent never gave the model its persona:\n{sent}");
}

#[test]
fn an_agent_session_keeps_its_persona_when_its_modes_change() {
    let provider = FakeProvider::start(vec![Reply::text("Looked."), Reply::text("Again.")]);
    let fixture = Fixture::new("agent-persona-mode-change");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    install_scout_declaring(&fixture, "");
    let run = fixture.cli_stdin(&["run", "--agent", "scout"], "look\n/mode deep-reasoning\nagain\n");
    let requests = provider.requests();
    assert!(
        requests.len() >= 2 && run.all().contains("Again."),
        "the second turn never ran, so nothing below is measured:\n{}",
        run.all()
    );
    let after = requests.last().map(|request| request.to_string()).unwrap_or_default();
    assert!(
        after.contains("DEEP REASONING MODE"),
        "the control: the mode did not come on, so this is not the rebuilt prompt:\n{}",
        run.all()
    );
    assert!(
        after.contains(PERSONA),
        "the prompt rebuilt for a mode change dropped the agent's persona:\n{after}"
    );
}

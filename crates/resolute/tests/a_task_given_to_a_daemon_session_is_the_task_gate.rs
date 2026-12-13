mod common;

use common::{FakeProvider, Fixture, Reply};

const TASK: &str = "fix the failing build in src";

fn user_messages(provider: &FakeProvider) -> Vec<String> {
    provider
        .requests()
        .iter()
        .flat_map(|request| request["messages"].as_array().cloned().unwrap_or_default())
        .filter(|message| message["role"] == "user")
        .filter_map(|message| message["content"].as_str().map(str::to_string))
        .collect()
}

#[test]
fn a_task_given_to_a_detached_daemon_session_is_the_task_that_runs() {
    let provider = FakeProvider::start(vec![Reply::text("On it.")]);
    let fixture = Fixture::new("daemon-task");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));

    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", TASK]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while provider.requests().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let said = user_messages(&provider);
    let stopped = fixture.cli(&["daemon", "stop"]);

    assert!(
        said.iter().any(|message| message.contains(TASK)),
        "the task given on the command line never reached the model. It was sent:\n{said:?}\n\
         run: {}\nstop: {}",
        run.all(),
        stopped.all()
    );
    assert!(
        !said.iter().any(|message| message.trim() == "run"),
        "the verb was sent to the model as the task: {said:?}"
    );
}

#[test]
fn a_mode_given_to_a_daemon_session_is_the_mode_it_runs_in_and_an_unknown_one_is_refused() {
    let provider = FakeProvider::start(vec![Reply::text("On it.")]);
    let fixture = Fixture::new("daemon-mode");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));

    let _daemon = fixture.start_daemon();
    let unknown = fixture.cli(&["run", "--detach", "--mode", "no-such-mode", TASK]);
    let sessions = fixture.home().join("sessions");
    let started_by_the_refusal = std::fs::read_dir(&sessions).map(|entries| entries.count()).unwrap_or(0);
    let run = fixture.cli(&["run", "--detach", "--mode", "deep-reasoning", TASK]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while provider.requests().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let events = fixture.events();
    let stopped = fixture.cli(&["daemon", "stop"]);

    assert!(
        unknown.code() != 0 && unknown.all().contains("No mode named `no-such-mode`"),
        "a mode that is not installed was not refused by the daemon:\n{}",
        unknown.all()
    );
    assert_eq!(
        started_by_the_refusal, 0,
        "a refused mode still left a session behind in {}",
        sessions.display()
    );
    assert!(
        !provider.requests().is_empty(),
        "the session with a known mode never reached the model, so nothing below is measured:\n{}\n{}",
        run.all(),
        stopped.all()
    );
    let activated = events.iter().any(|event| {
        event["type"] == "mode_change"
            && event["payload"]["action"] == "activate"
            && event["payload"]["mode"] == "deep-reasoning"
    });
    assert!(
        activated,
        "`--mode deep-reasoning` reached the daemon and the session ran without it:\n{}",
        events.iter().map(|e| e["type"].to_string()).collect::<Vec<_>>().join(" ")
    );
}

#[test]
fn the_default_mode_is_the_mode_a_daemon_session_starts_in() {
    let provider = FakeProvider::start(vec![Reply::text("On it.")]);
    let fixture = Fixture::new("daemon-default-mode");
    fixture.write_config(&format!(
        "default_mode = \"deep-reasoning\"\n\n\
         [model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));

    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", TASK]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while provider.requests().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let events = fixture.events();
    let stopped = fixture.cli(&["daemon", "stop"]);

    assert!(
        !provider.requests().is_empty(),
        "the session never reached the model, so nothing below is measured:\n{}\n{}",
        run.all(),
        stopped.all()
    );
    assert!(
        events.iter().any(|event| event["type"] == "mode_change" && event["payload"]["mode"] == "deep-reasoning"),
        "a daemon session started without the configured default mode:\n{}",
        events.iter().map(|e| e["type"].to_string()).collect::<Vec<_>>().join(" ")
    );
}

#[test]
fn a_daemon_session_shows_the_configuration_warnings_a_terminal_session_shows() {
    let provider = FakeProvider::start(vec![Reply::text("On it."), Reply::text("On it.")]);
    let fixture = Fixture::new("daemon-notices");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n\n[no_such_table_here]\nkey = 1\n",
        provider.base_url()
    ));

    let in_the_terminal = fixture.cli_stdin(&["run", "--no-setup", TASK], "");
    let _daemon = fixture.start_daemon();
    let attached = fixture.cli_stdin(&["run", TASK], "");
    let stopped = fixture.cli(&["daemon", "stop"]);
    let warned = |screen: &str| screen.contains("Unknown key 'no_such_table_here'");

    assert!(
        warned(&in_the_terminal.all()),
        "the control: a terminal session shows the configuration warning:\n{}",
        in_the_terminal.all()
    );
    assert!(
        !provider.requests().is_empty() && attached.all().contains("On it."),
        "the daemon session never answered, so nothing below is measured:\n{}\n{}",
        attached.all(),
        stopped.all()
    );
    assert!(
        warned(&attached.all()),
        "a daemon session hid a configuration warning a terminal session shows:\n{}",
        attached.all()
    );
}

mod common;

use common::{FakeProvider, Fixture, Reply};

fn an_agent(fixture: &Fixture, name: &str, runtime: &str) {
    let dir = fixture.home().join("agents").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\nsummary = \"Keeps watch.\"\n\
             [identity]\nrole = \"keeps watch\"\npersona = \"You keep watch.\"\n\
             [memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n[runtime]\n{runtime}\n"
        ),
    )
    .unwrap();
}

fn state(fixture: &Fixture, name: &str) -> String {
    let status = fixture.cli(&["agent", "status", name]);
    assert!(status.ok, "{}", status.all());
    status.stdout.lines().find(|line| line.trim_start().starts_with("state:")).unwrap_or_default().to_string()
}

#[test]
fn setup_keeps_the_own_agent_without_offering_another() {
    let fixture = Fixture::new("setup-own-agent");
    let said = fixture.cli_stdin(&["setup", "assistant"], "y\nHouse\n1\n");
    assert!(said.ok, "{}", said.all());
    assert!(!said.all().contains("Add the household assistant?"), "{}", said.all());
    assert!(!said.all().contains("Who answers incoming chat messages?"), "{}", said.all());
    assert!(!fixture.home().join("agents/house/resolute.toml").exists());
    let config = common::reads::absent_or_read(&fixture.home().join("config.toml"));
    let parsed = config.parse::<toml_edit::DocumentMut>().unwrap();
    assert!(parsed.get("agent_runtime").and_then(|runtime| runtime.get("answers_messages")).is_none(), "{config}");
}

#[test]
fn assistant_chat_hints_follow_the_multi_agent_setting() {
    for enabled in [false, true] {
        let fixture = Fixture::new(if enabled { "assistant-multi-agent" } else { "assistant-own-agent" });
        fixture.write_config(&format!("[agent_runtime]\nmulti_agent = {enabled}\n"));
        let made = fixture.cli(&["agent", "assistant", "house"]);
        assert!(made.ok, "{}", made.all());
        let access = fixture.cli(&["agent", "access", "show", "house"]);
        assert!(access.ok, "{}", access.all());
        assert!(access.stdout.contains("home_devices: yes"), "{}", access.all());
        assert!(access.stdout.contains("agent-folders"), "{}", access.all());
        assert!(!state(&fixture, "house").contains("registered"), "the assistant was made and not armed");
        assert!(fixture.home().join("agents/house/resolute.toml").exists());
        if enabled {
            assert!(made.stdout.contains("resolute config set agent_runtime.answers_messages house"), "{}", made.all());
        } else {
            assert!(made.stdout.contains("will not answer chat") && made.stdout.contains("resolute config set agent_runtime.multi_agent true"), "{}", made.all());
        }
        assert!(made.stdout.contains("resolute daemon restart"), "{}", made.all());
        let config = std::fs::read_to_string(fixture.home().join("config.toml")).unwrap();
        assert!(!config.contains("answers_messages"), "{config}");
    }
}

#[test]
fn the_assistant_is_refused_a_project_folder_it_was_not_given() {
    let fixture = Fixture::new("assistant-no-project");
    let provider = FakeProvider::start(vec![Reply::text("unused")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let made = fixture.cli(&["agent", "assistant", "house"]);
    assert!(made.ok, "{}", made.all());
    assert!(made.stdout.contains("does not read your shared memory") && made.stdout.contains("resolute agent access grant house --shared-memory"), "making the assistant does not say it does not read the shared memory: {}", made.all());
    assert!(
        made.stdout.contains("resolute config set agent_runtime.multi_agent true") && made.stdout.contains("resolute daemon restart"),
        "making the assistant names no command that has it answer chat messages, or not the restart that applies it: {}",
        made.all()
    );
    let refused = fixture.cli(&["run", "--no-setup", "--agent", "house", "tidy this repository"]);
    assert!(!refused.ok, "the assistant ran in a project folder: {}", refused.all());
    assert!(refused.all().contains("not in its assigned projects"), "{}", refused.all());
    assert!(provider.requests().is_empty(), "the model was called for a refused session");

    let project = fixture.project().display().to_string();
    assert!(fixture.cli(&["agent", "access", "grant", "house", "--projects", &project]).ok);
    let given = fixture.cli(&["run", "--no-setup", "--agent", "house", "tidy this repository"]);
    assert!(given.ok, "the assistant given this project still could not run in it: {}", given.all());
}

#[test]
fn an_always_on_agent_is_armed_when_the_daemon_starts_and_a_paused_one_stays_paused() {
    let fixture = Fixture::new("always-on");
    fixture.write_config("");
    an_agent(&fixture, "keeper", "always_on = true");
    an_agent(&fixture, "napper", "always_on = true");
    an_agent(&fixture, "plain", "");
    assert!(fixture.cli(&["agent", "activate", "napper"]).ok);
    assert!(fixture.cli(&["agent", "pause", "napper"]).ok);
    assert!(state(&fixture, "keeper").contains("registered"), "the control: keeper was armed before any daemon started");

    let _daemon = fixture.start_daemon();
    assert!(!state(&fixture, "keeper").contains("registered"), "an always-on agent was not armed when the daemon started");
    assert!(state(&fixture, "napper").contains("paused"), "an always-on agent its owner paused was armed again");
    assert!(state(&fixture, "plain").contains("registered"), "an agent that is not always on was armed");
}

#[test]
fn the_assistant_sets_a_reminder_the_daemon_will_raise_and_reads_a_local_time_in_the_operators_zone() {
    let fixture = Fixture::new("assistant-reminder");
    let provider = FakeProvider::start(vec![
        Reply::tool("Schedule", r#"{"action": "create", "title": "Bins out", "starts": "2031-03-04T19:00:00+00:00", "duration_secs": 600, "reminder_secs": 1800}"#),
        Reply::tool("Schedule", r#"{"action": "create", "title": "Local hour", "starts": "2031-03-04T19:00:00"}"#),
        Reply::tool("Schedule", r#"{"action": "create", "title": "Skipped hour", "starts": "2031-03-09T02:30:00"}"#),
        Reply::text("The bins reminder is set."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[operator]\ntime_zone = \"America/Denver\"\n",
        provider.base_url()
    ));
    assert!(fixture.cli(&["agent", "assistant", "house"]).ok);
    let folder = fixture.home().join("agent-folders").join("house");
    std::fs::create_dir_all(&folder).unwrap();
    let out = common::processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["run", "--no-setup", "--answers-on-stdin", "--agent", "house", "put the bins reminder in"])
            .current_dir(&folder)
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    )
    .typed_output("y\ny\ny\n")
    .unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let store = resolute::storage::schedule::Schedule::at(fixture.home().join("schedule"), resolute::storage::perms::Policy::default()).unwrap();
    let due = store.reminders_between(1_930_414_000, 1_930_418_000).unwrap();
    assert_eq!(due.iter().map(|reminder| reminder.title.as_str()).collect::<Vec<_>>(), vec!["Bins out"], "the reminder is not one the daemon will raise:\n{said}");
    assert_eq!(due[0].fires_at, 1_930_415_400, "the reminder fires at the wrong moment:\n{said}");
    let local = store.all().unwrap().into_iter().find(|event| event.title == "Local hour").unwrap_or_else(|| panic!("a time with no offset was refused rather than read in the operator's zone:\n{said}"));
    assert_eq!(local.starts_at, 1_930_442_400, "19:00 in Denver in March is 02:00 UTC the next day:\n{said}");
    assert_eq!(local.zone, "America/Denver", "the event does not keep the operator's zone for its repeats");
    assert!(store.all().unwrap().iter().all(|event| event.title != "Skipped hour"), "an hour the clocks skip was stored:\n{said}");
    let requests = serde_json::to_string(&provider.requests()).unwrap();
    assert!(requests.contains("does not exist in America/Denver"), "the model was not told why the skipped hour was refused");
    let offered: Vec<String> = provider.requests()[0]["tools"]
        .as_array()
        .map(|tools| tools.iter().filter_map(|tool| tool["function"]["name"].as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    assert!(offered.iter().any(|name| name == "Schedule"), "the assistant was not offered the calendar: {offered:?}");
    for work in ["Bash", "Write", "Edit", "Project"] {
        assert!(!offered.iter().any(|name| name == work), "the assistant was offered {work}, which it may not call: {offered:?}");
    }
}

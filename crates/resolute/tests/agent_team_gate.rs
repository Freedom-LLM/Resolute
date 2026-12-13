mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

fn write_agent_package(fixture: &Fixture, name: &str, extra_runtime: &str) -> std::path::PathBuf {
    let dir = fixture.root.join(format!("pkg-{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\n\
             persona = \"Scout validates every source before surfacing a claim.\"\n\n\
             [runtime]\n{extra_runtime}\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n"
        ),
    )
    .unwrap();
    dir
}

fn write_team_package(fixture: &Fixture, team: &str, member: &str) -> std::path::PathBuf {
    let dir = fixture.root.join(format!("team-{team}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("team.toml"),
        format!(
            "[team]\nname = \"{team}\"\nsummary = \"Competitive research\"\n\n\
             [[member]]\nagent = \"{member}\"\nrole = \"researcher\"\n"
        ),
    )
    .unwrap();
    dir
}

fn all_events(fixture: &Fixture) -> Vec<(String, serde_json::Value)> {
    let mut out = Vec::new();
    let sessions = fixture.home().join("sessions");
    for entry in common::reads::absent_or_list(&sessions) {
        if !entry.path().is_dir() {
            continue;
        }
        let id = entry.file_name().to_string_lossy().to_string();
        let text = common::reads::absent_or_read(&entry.path().join("events.jsonl"));
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            out.push((id.clone(), serde_json::from_str(line).expect("event JSON")));
        }
    }
    out
}

#[test]
fn gate_agent_team_an_assigned_task_wakes_the_agent_and_completes() {
    let provider = FakeProvider::start(vec![Reply::text(
        "Three pricing models documented: seat-based, usage-based, and a hybrid.",
    )]);
    let fixture = Fixture::new("agentteam");
    fixture.write_config(&model_config(&provider));

    let package = write_agent_package(&fixture, "scout", "model = \"test/model\"\n");
    let installed = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    assert!(installed.ok, "agent install failed: {}", installed.all());
    assert!(
        installed.stdout.contains("registered"),
        "install leaves an agent in `registered`: {}",
        installed.stdout
    );

    let listed = fixture.cli(&["agent", "list"]);
    assert!(listed.ok, "agent list failed: {}", listed.all());
    assert!(listed.stdout.contains("scout"), "{}", listed.stdout);
    assert!(
        listed.stdout.contains("registered"),
        "an installed agent reads as registered until it is activated: {}",
        listed.stdout
    );

    let team = write_team_package(&fixture, "research-team", "scout");
    let team_installed = fixture.cli(&["team", "install", team.to_str().unwrap()]);
    assert!(
        team_installed.ok,
        "team install failed: {}",
        team_installed.all()
    );
    let teams = fixture.cli(&["team", "show", "research-team"]);
    assert!(teams.stdout.contains("scout"), "{}", teams.stdout);

    let activated = fixture.cli(&["agent", "activate", "scout"]);
    assert!(activated.ok, "agent activate failed: {}", activated.all());

    let assigned = fixture.cli(&[
        "task",
        "assign",
        "scout",
        "Research competitor pricing",
        "--priority",
        "high",
    ]);
    assert!(assigned.ok, "task assign failed: {}", assigned.all());

    assert!(
        assigned.stdout.contains("woke and worked it"),
        "the assignee was never woken: {}",
        assigned.all()
    );
    assert!(
        assigned.stdout.contains("completed"),
        "the task did not complete: {}",
        assigned.all()
    );
    assert!(
        assigned.stdout.contains("resolute task show"),
        "an operator's completion is surfaced through the CLI: {}",
        assigned.stdout
    );

    let events = all_events(&fixture);
    let completed: Vec<&(String, serde_json::Value)> = events
        .iter()
        .filter(|(_, event)| event["type"] == "task_completed")
        .collect();
    assert_eq!(
        completed.len(),
        1,
        "exactly one task_completed, in the agent's own session log"
    );
    let (completion_session, completion) = completed[0];
    assert_eq!(
        completion["payload"]["success"],
        serde_json::Value::Bool(true)
    );
    assert_eq!(completion["payload"]["assignee"], "scout");
    assert!(
        completion["payload"]["result"]
            .as_str()
            .unwrap_or_default()
            .contains("pricing models"),
        "the result is what the agent actually said: {completion}"
    );

    let seq_of = |kind: &str| -> Option<u64> {
        events
            .iter()
            .find(|(id, event)| id == completion_session && event["type"] == kind)
            .and_then(|(_, event)| event["seq"].as_u64())
    };
    let completed_seq = seq_of("task_completed").expect("task_completed carries a seq");
    let end_seq = seq_of("session_end")
        .expect("the agent's session log has a session_end, or there is no order to check");
    assert!(
        completed_seq < end_seq,
        "task_completed (seq {completed_seq}) must be written \
         BEFORE session_end (seq {end_seq}) in the agent's own log"
    );

    let assignment_session = events
        .iter()
        .find(|(_, event)| event["type"] == "task_assigned")
        .map(|(id, _)| id.clone())
        .expect("task_assigned is in the assigner's session log");
    assert_ne!(
        &assignment_session, completion_session,
        "the agent must be woken into a session of its own"
    );

    let sent = provider.requests();
    assert!(!sent.is_empty(), "the agent never called the model");
    let body = serde_json::to_string(&sent[0]).unwrap();
    assert!(
        body.contains("assigned by operator"),
        "the assignment is not in what was sent: {body}"
    );
    assert!(
        body.contains("Task t_"),
        "the task_id did not reach the agent: {body}"
    );
    assert!(
        body.contains("Priority: high"),
        "the logged priority vocabulary reaches the agent as a word: {body}"
    );
    assert!(
        body.contains("Scout validates every source"),
        "the agent's persona did not reach the model: {body}"
    );

    let team_tasks = fixture.cli(&["team", "tasks", "research-team"]);
    assert!(team_tasks.ok, "team tasks failed: {}", team_tasks.all());
    assert!(team_tasks.stdout.contains("scout"), "{}", team_tasks.stdout);
    assert!(
        team_tasks.stdout.contains("completed"),
        "the team view still shows the task outstanding: {}",
        team_tasks.stdout
    );

    let task_id = assigned
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("t_"))
        .expect("the assignment prints the task id")
        .to_string();
    let shown = fixture.cli(&["task", "show", &task_id]);
    assert!(shown.stdout.contains("assignee ses"), "{}", shown.stdout);
    assert!(
        shown.stdout.contains(completion_session.as_str()),
        "the assignee session ref is the session the agent worked in: {}",
        shown.stdout
    );

    let status = fixture.cli(&["agent", "status", "scout"]);
    assert!(
        status.stdout.contains("dormant"),
        "an agent with no other active session goes back to dormant: {}",
        status.stdout
    );
    assert!(
        !status.stdout.contains("last wake:        never"),
        "the wake was not recorded: {}",
        status.stdout
    );
}

#[test]
fn gate_a_woken_session_records_which_wake_source_started_it() {
    let provider = FakeProvider::start(vec![Reply::text("Pricing documented.")]);
    let fixture = Fixture::new("wakereasonlog");
    fixture.write_config(&model_config(&provider));

    let package = write_agent_package(&fixture, "scout", "model = \"test/model\"\n");
    assert!(
        fixture
            .cli(&["agent", "install", package.to_str().unwrap()])
            .ok
    );
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);

    let assigned = fixture.cli(&["task", "assign", "scout", "Research competitor pricing"]);
    assert!(
        assigned.stdout.contains("woke and worked it"),
        "nothing was woken, so there is no wake to record: {}",
        assigned.all()
    );

    let starts: Vec<serde_json::Value> = all_events(&fixture)
        .into_iter()
        .filter(|(_, event)| event["type"] == "session_start")
        .map(|(_, event)| event)
        .collect();
    assert!(
        starts.len() >= 2,
        "expected the assigner's session and the assignee's, found {}: {starts:#?}",
        starts.len()
    );

    let woken: Vec<&serde_json::Value> = starts
        .iter()
        .filter(|event| event["payload"]["agent"] == "scout")
        .collect();
    assert_eq!(
        woken.len(),
        1,
        "expected exactly one agent session: {starts:#?}"
    );
    assert_eq!(
        woken[0]["payload"]["wake_reason"], "task_assigned",
        "a session the scheduler woke does not record what woke it: {:#?}",
        woken[0]
    );

    let operator: Vec<&serde_json::Value> = starts
        .iter()
        .filter(|event| event["payload"]["agent"] != "scout")
        .collect();
    assert!(
        !operator.is_empty(),
        "the assigner's own session is missing, so the control proves nothing: \
         {starts:#?}"
    );
    for start in operator {
        assert!(
            start["payload"].get("wake_reason").is_none(),
            "a session a person started claimed it was woken: {start:#?}"
        );
    }
}

#[test]
fn control_an_agent_nobody_activated_is_not_woken() {
    let provider = FakeProvider::start(vec![Reply::text("I should not have been woken.")]);
    let fixture = Fixture::new("agentteamcontrol");
    fixture.write_config(&model_config(&provider));

    let package = write_agent_package(&fixture, "scout", "model = \"test/model\"\n");
    assert!(
        fixture
            .cli(&["agent", "install", package.to_str().unwrap()])
            .ok
    );

    let assigned = fixture.cli(&["task", "assign", "scout", "Research competitor pricing"]);
    assert!(assigned.ok, "{}", assigned.all());
    assert!(
        assigned.stdout.contains("registered and was not woken"),
        "a registered agent must not be woken: {}",
        assigned.all()
    );
    assert!(
        provider.requests().is_empty(),
        "the model was called for an agent that was never activated"
    );

    let events = all_events(&fixture);
    assert!(
        !events
            .iter()
            .any(|(_, event)| event["type"] == "task_completed"),
        "a task nobody worked must not be completed"
    );

    let listed = fixture.cli(&["task", "list"]);
    assert!(listed.stdout.contains("assigned"), "{}", listed.stdout);
}

#[test]
fn control_a_paused_agent_hears_nothing() {
    let provider = FakeProvider::start(vec![Reply::text("I should not have been woken.")]);
    let fixture = Fixture::new("agentteampaused");
    fixture.write_config(&model_config(&provider));

    let package = write_agent_package(&fixture, "scout", "model = \"test/model\"\n");
    assert!(
        fixture
            .cli(&["agent", "install", package.to_str().unwrap()])
            .ok
    );
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);
    assert!(fixture.cli(&["agent", "pause", "scout"]).ok);

    let assigned = fixture.cli(&["task", "assign", "scout", "Research competitor pricing"]);
    assert!(
        assigned.stdout.contains("paused and was not woken"),
        "{}",
        assigned.all()
    );
    assert!(provider.requests().is_empty());

    assert!(fixture.cli(&["agent", "resume", "scout"]).ok);
    let second = fixture.cli(&["task", "assign", "scout", "Try again"]);
    assert!(
        second.stdout.contains("woke and worked it"),
        "a resumed agent must be wakeable again: {}",
        second.all()
    );
}

#[test]
fn spend_accrues_per_agent_and_an_exhausted_budget_stops_the_next_wake() {
    let provider = FakeProvider::start(vec![Reply::text_costing("Done.", 4.0)]);
    let fixture = Fixture::new("agentbudget");
    fixture.write_config(&model_config(&provider));

    let dir = fixture.root.join("pkg-budget");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\n\
         summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
         [identity]\nrole = \"researcher\"\npersona = \"Scout validates sources.\"\n\n\
         [runtime]\nmodel = \"test/model\"\n\n\
         [budget]\ndaily_cost_limit = 3.00\n\n\
         [memory]\nscope = \"agent\"\n\n\
         [schedule]\ntype = \"event-driven\"\n",
    )
    .unwrap();
    assert!(fixture.cli(&["agent", "install", dir.to_str().unwrap()]).ok);
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);

    let before = fixture.cli(&["agent", "budget", "scout"]);
    assert!(
        before.stdout.contains("spent $0.00 of $3.00"),
        "{}",
        before.stdout
    );
    assert!(
        before.stdout.contains("holds only on answers that carry one"),
        "an agent on an endpoint this build cannot vouch for is told its limit is enforced: {}",
        before.stdout
    );

    let first = fixture.cli(&["task", "assign", "scout", "Research pricing"]);
    assert!(
        first.stdout.contains("woke and worked it"),
        "{}",
        first.all()
    );

    let after = fixture.cli(&["agent", "budget", "scout"]);
    assert!(
        after.stdout.contains("spent $4.00"),
        "the provider's reported cost did not reach the agent's spend: {}",
        after.stdout
    );

    let second = fixture.cli(&["task", "assign", "scout", "Research something else"]);
    assert!(
        second.stderr.contains("over its daily cost limit"),
        "an over-budget agent was woken anyway: {}",
        second.all()
    );
    assert!(
        second.stderr.contains("scout"),
        "the alarm did not say which agent is not acting: {}",
        second.all()
    );
    assert!(
        second
            .stderr
            .contains("resolute agent budget override scout"),
        "the operator was not told the command that overrides: {}",
        second.all()
    );
    assert!(fixture.cli(&["task", "list"]).stdout.contains("assigned"));

    assert!(
        fixture
            .cli(&["agent", "budget", "override", "scout", "--amount", "10.00"])
            .ok
    );
    let third = fixture.cli(&["task", "assign", "scout", "Now try again"]);
    assert!(
        third.stdout.contains("woke and worked it"),
        "the override did not release the agent: {}",
        third.all()
    );
}

#[test]
fn control_an_agent_with_no_declared_budget_is_never_stopped_by_one() {
    let provider = FakeProvider::start(vec![Reply::text_costing("Done.", 999.0)]);
    let fixture = Fixture::new("agentnobudget");
    fixture.write_config(&model_config(&provider));
    let package = write_agent_package(&fixture, "scout", "model = \"test/model\"\n");
    assert!(
        fixture
            .cli(&["agent", "install", package.to_str().unwrap()])
            .ok
    );
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);

    assert!(fixture.cli(&["task", "assign", "scout", "One"]).ok);
    let second = fixture.cli(&["task", "assign", "scout", "Two"]);
    assert!(
        second.stdout.contains("woke and worked it"),
        "an agent with no declared limit was stopped by a budget: {}",
        second.all()
    );
    assert!(
        fixture
            .cli(&["agent", "budget", "scout"])
            .stdout
            .contains("no limit declared")
    );
}

#[test]
fn control_a_wake_that_reaches_no_model_leaves_the_task_to_try_again() {
    let fixture = Fixture::new("agentteamnomodel");
    fixture.write_config("[telemetry]\nenabled = false\n");

    let package = write_agent_package(&fixture, "scout", "");
    assert!(
        fixture
            .cli(&["agent", "install", package.to_str().unwrap()])
            .ok
    );
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);

    let assigned = fixture.cli(&["task", "assign", "scout", "Research competitor pricing"]);
    assert!(
        assigned.stderr.contains("could not work it"),
        "{}",
        assigned.all()
    );
    assert!(
        !assigned.ok,
        "a wake that reached no model is not a success: {}",
        assigned.all()
    );

    assert!(
        !all_events(&fixture)
            .iter()
            .any(|(_, event)| event["type"] == "task_completed"),
        "a task nobody worked must not be completed"
    );
    let listed = fixture.cli(&["task", "list"]);
    assert!(
        listed.stdout.contains("assigned"),
        "the task must still be outstanding: {}",
        listed.stdout
    );
    assert!(
        fixture
            .cli(&["agent", "status", "scout"])
            .stdout
            .contains("dormant")
    );
}

#[test]
fn an_agent_with_no_model_of_its_own_inherits_the_daemon_default() {
    let provider = FakeProvider::start(vec![Reply::text("Done, using the daemon's model.")]);
    let fixture = Fixture::new("agentinherits");
    fixture.write_config(&model_config(&provider));

    let package = write_agent_package(&fixture, "scout", "");
    assert!(
        fixture
            .cli(&["agent", "install", package.to_str().unwrap()])
            .ok
    );
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);

    let assigned = fixture.cli(&["task", "assign", "scout", "Research competitor pricing"]);
    assert!(
        assigned.stdout.contains("woke and worked it"),
        "{}",
        assigned.all()
    );
    let events = all_events(&fixture);
    let completed = events_of(
        &events.iter().map(|(_, e)| e.clone()).collect::<Vec<_>>(),
        "task_completed",
    )
    .len();
    assert_eq!(completed, 1);
    assert!(!provider.requests().is_empty());
}

#[test]
fn reinstalling_an_agent_that_widened_its_reach_stops_and_shows_the_diff() {
    let fixture = Fixture::new("agentreapprove");

    let package = write_agent_package(
        &fixture,
        "scout",
        "model = \"test/model\"\ndisallowed_tools = [\"Bash\"]\n",
    );
    let installed = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    assert!(installed.ok, "agent install failed: {}", installed.all());

    let again = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    assert!(
        again.ok && !again.all().contains("STOP"),
        "an unchanged reinstall must not be obstructed: {}",
        again.all()
    );

    let widened = write_agent_package(&fixture, "scout", "model = \"test/model\"\n");
    let refused = fixture.cli(&["agent", "install", widened.to_str().unwrap()]);
    assert!(
        !refused.ok,
        "an agent that may now run Bash must not install quietly: {}",
        refused.all()
    );
    let text = refused.all();
    assert!(text.contains("STOP"), "{text}");
    assert!(
        text.contains("disallowed_tools"),
        "the stop must name the grant that widened: {text}"
    );
    assert!(
        text.contains("Bash"),
        "the stop must show what changed: {text}"
    );
    assert!(
        text.contains("I understand"),
        "the stop must say how to proceed deliberately: {text}"
    );

    let confirmed = fixture.cli_stdin(
        &["agent", "install", widened.to_str().unwrap()],
        "I understand\n",
    );
    assert!(
        confirmed.ok,
        "a confirmed re-approval must install: {}",
        confirmed.all()
    );
    let manifest = std::fs::read_to_string(
        fixture
            .home()
            .join("agents")
            .join("scout")
            .join("resolute.toml"),
    )
    .unwrap();
    assert!(
        !manifest.contains("disallowed_tools"),
        "the confirmed update was not written: {manifest}"
    );
}

#[test]
fn gate_an_expired_task_says_the_session_was_not_killed() {
    let provider = FakeProvider::start(vec![Reply::text("Working on it.")]);
    let fixture = Fixture::new("agentteamexpiry");
    fixture.write_config(&model_config(&provider));
    let package = write_agent_package(&fixture, "scout", "model = \"test/model\"\n");
    assert!(
        fixture
            .cli(&["agent", "install", package.to_str().unwrap()])
            .ok
    );

    let assigned = fixture.cli(&[
        "task",
        "assign",
        "scout",
        "Research competitor pricing",
        "--deadline",
        "2020-01-01T00:00:00Z",
    ]);
    assert!(assigned.ok, "task assign failed: {}", assigned.all());

    let listed = fixture.cli(&["task", "list"]);
    assert!(listed.ok, "task list failed: {}", listed.all());
    assert!(
        listed.stdout.contains("expired"),
        "the task was not expired, so nothing was measured: {}",
        listed.stdout
    );
    assert!(
        listed.stdout.contains("does not kill the session"),
        "the operator is told a task expired and not that the agent may still be \
         working on it: {}",
        listed.stdout
    );
    assert_eq!(
        listed.stdout.matches("does not kill the session").count(),
        1,
        "{}",
        listed.stdout
    );
}

#[test]
fn control_a_listing_with_no_expired_task_says_nothing_about_expiry() {
    let provider = FakeProvider::start(vec![Reply::text("Working on it.")]);
    let fixture = Fixture::new("agentteamnoexpiry");
    fixture.write_config(&model_config(&provider));
    let package = write_agent_package(&fixture, "scout", "model = \"test/model\"\n");
    assert!(
        fixture
            .cli(&["agent", "install", package.to_str().unwrap()])
            .ok
    );
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);
    assert!(
        fixture
            .cli(&["task", "assign", "scout", "Research competitor pricing"])
            .ok
    );

    let listed = fixture.cli(&["task", "list"]);
    assert!(listed.ok, "{}", listed.all());
    assert!(
        !listed.stdout.contains("does not kill the session"),
        "a listing with nothing expired carried the expiry note: {}",
        listed.stdout
    );
}

#[test]
fn an_agent_naming_a_project_that_does_not_exist_yet_still_installs() {
    let fixture = Fixture::new("accesswarn");

    let package = write_agent_package(
        &fixture,
        "scout",
        "model = \"test/model\"\n\n[access]\nprojects = [\"/nowhere/not-a-real-project\"]\n",
    );
    let installed = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    assert!(
        installed.ok,
        "an agent naming a not-yet-installed project was REFUSED, which makes \
         install order load-bearing:\n{}",
        installed.all()
    );

    let text = installed.all();
    assert!(
        text.contains("warning:") && text.contains("not-a-real-project"),
        "the install said nothing about a scope that cannot bind yet:\n{text}"
    );

    let plain = write_agent_package(&fixture, "clerk", "model = \"test/model\"\n");
    let clean = fixture.cli(&["agent", "install", plain.to_str().unwrap()]);
    assert!(
        clean.ok,
        "an ordinary agent failed to install: {}",
        clean.all()
    );
    assert!(
        !clean.all().contains("not-a-real-project"),
        "the control install mentioned the other agent's missing project"
    );
}

#[test]
fn gate_a_completion_the_task_index_does_not_record_is_reported_to_the_operator() {
    let provider = FakeProvider::start(vec![Reply::text("Eleven filings read.")]);
    let fixture = Fixture::new("agentteamdurability");
    fixture.write_config(&model_config(&provider));

    let package = write_agent_package(&fixture, "scout", "model = \"test/model\"\n");
    assert!(
        fixture
            .cli(&["agent", "install", package.to_str().unwrap()])
            .ok
    );
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);

    let tasks = fixture.home().join("tasks");
    std::fs::create_dir_all(&tasks).unwrap();
    std::fs::create_dir(tasks.join(resolute::storage::lock::lock_name_of("tasks.jsonl"))).unwrap();

    let assigned = fixture.cli(&["task", "assign", "scout", "Read the filings"]);
    assert!(
        !assigned.ok && !assigned.stdout.contains("woke and worked it") && provider.requests().is_empty(),
        "an assignment the task index could not record woke its assignee anyway: {}",
        assigned.all()
    );

    let report = resolute::agents::wake::Durability {
        index: Some("tasks.jsonl could not be claimed.".to_string()),
        ..Default::default()
    }
    .what_holds_it("t_report", "s_report")
    .expect("a completion the index refused is reported");
    assert!(
        report.contains("the task index does not record it")
            && report.contains("The completion is in the log for session s_report")
            && !report.contains(".."),
        "the report of a completion the index refused does not say where it is held: {report}"
    );
    assert_eq!(
        resolute::agents::wake::Durability::default().what_holds_it("t_report", "s_report"),
        None,
        "the control: a completion both stores kept is reported as a fault"
    );
}

#[test]
fn gate_a_cancellation_the_index_refuses_warns_that_a_rerun_writes_it_twice() {
    let provider = FakeProvider::start(vec![Reply::text("Not woken.")]);
    let fixture = Fixture::new("agentteamcancel");
    fixture.write_config(&model_config(&provider));

    let package = write_agent_package(&fixture, "scout", "model = \"test/model\"\n");
    assert!(
        fixture
            .cli(&["agent", "install", package.to_str().unwrap()])
            .ok
    );

    let assigned = fixture.cli(&["task", "assign", "scout", "Read the filings"]);
    assert!(assigned.ok, "task assign failed: {}", assigned.all());
    let index = fixture.home().join("tasks").join("tasks.jsonl");
    let good = std::fs::read_to_string(&index).expect("the index is readable");
    let id = serde_json::from_str::<serde_json::Value>(good.lines().next().unwrap())
        .expect("the index holds a record")["task_id"]
        .as_str()
        .expect("the record names its task")
        .to_string();
    std::fs::write(&index, format!("{good}not a task record\n")).unwrap();

    let unreadable = fixture.cli(&["task", "cancel", &id]);
    assert!(!unreadable.ok, "{}", unreadable.all());
    assert!(
        unreadable.all().contains("Nothing was canceled"),
        "a cancellation read the index part way and went ahead: {}",
        unreadable.all()
    );
    let drawn = fixture.cli(&["task", "assign", "scout", "Read more filings"]);
    assert!(!drawn.ok, "{}", drawn.all());
    assert!(
        drawn.all().contains("No task was assigned"),
        "a task id was drawn from a partial reading of the index, so it can repeat one \
         the unreadable line holds: {}",
        drawn.all()
    );

    let sessions_before = std::fs::read_dir(fixture.home().join("sessions"))
        .map(|listing| listing.count())
        .unwrap_or(0);

    std::fs::write(&index, &good).unwrap();
    let lock = fixture.home().join("tasks").join(resolute::storage::lock::lock_name_of("tasks.jsonl"));
    let _ = std::fs::remove_file(&lock);
    std::fs::create_dir(&lock).unwrap();
    let refused = fixture.cli(&["task", "cancel", &id]);
    assert!(
        !refused.ok,
        "a cancellation the index did not record exited as a success: {}",
        refused.all()
    );
    assert!(
        refused.all().contains("writes a second cancellation"),
        "an operator told only that the index write failed re-runs the command and \
         writes the cancellation twice: {}",
        refused.all()
    );
    assert!(
        refused.all().contains("resolute doctor --fix"),
        "the refusal names no route to the index: {}",
        refused.all()
    );
    assert!(
        std::fs::read_dir(fixture.home().join("sessions"))
            .map(|listing| listing.count())
            .unwrap_or(0)
            > sessions_before,
        "the cancellation event was never written, so the warning about writing a \
         second one is about nothing"
    );
}

#[test]
fn gate_a_command_that_could_not_write_the_agent_index_does_not_report_the_change() {
    let fixture = Fixture::new("indexnotwritten");
    for name in ["scout", "auditor"] {
        let package = write_agent_package(&fixture, name, "model = \"test/model\"\n");
        let installed = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
        assert!(installed.ok, "agent install failed: {}", installed.all());
    }
    let index = fixture.home().join("agents").join("index.jsonl");
    let whole = std::fs::read_to_string(&index).expect("the index is readable");
    assert_eq!(
        whole.lines().count(),
        2,
        "the fixture did not leave two rows, so a row being kept proves nothing"
    );

    let mut lines: Vec<&str> = whole.lines().collect();
    lines[0] = "this line is not an agent row";
    let corrupt = format!("{}\n", lines.join("\n"));
    std::fs::write(&index, &corrupt).unwrap();

    let removed = fixture.cli(&["agent", "uninstall", "auditor"]);
    assert!(
        !removed.ok,
        "the row was not removed and the command said it was: {}",
        removed.all()
    );
    assert!(
        !removed.stdout.contains("Removed"),
        "the command reported a removal it did not make: {}",
        removed.all()
    );
    assert!(
        removed.all().contains("line 1 is not an agent row"),
        "the refusal does not name the line the operator has to repair: {}",
        removed.all()
    );
    assert!(
        fixture.home().join("agents").join("auditor").is_dir(),
        "the package was deleted by an uninstall that then refused, so the agent is \
         half removed and the command the refusal names cannot reach it again"
    );
    assert_eq!(
        std::fs::read_to_string(&index).expect("the index is readable"),
        corrupt,
        "a refusal that has already rewritten the index is not a refusal"
    );

    let third = write_agent_package(&fixture, "writer", "model = \"test/model\"\n");
    let installed = fixture.cli(&["agent", "install", third.to_str().unwrap()]);
    assert!(
        !installed.ok,
        "the row was not written and the install said it was: {}",
        installed.all()
    );
    assert!(
        !installed.stdout.contains("state: registered"),
        "the install reported a state it did not record: {}",
        installed.all()
    );
    assert!(
        installed.all().contains("line 1 is not an agent row"),
        "the install failed for some other reason, so this proves nothing about the \
         index: {}",
        installed.all()
    );

    std::fs::write(&index, &whole).unwrap();
    let again = fixture.cli(&["agent", "uninstall", "auditor"]);
    assert!(
        again.ok && again.stdout.contains("Removed"),
        "the command the refusal told the operator to run does not remove the row: {}",
        again.all()
    );

    let left = std::fs::read_to_string(&index).expect("the index is readable");
    assert_eq!(
        left.lines().count(),
        1,
        "the removal took a row it was not asked to remove: {left}"
    );
    assert!(
        left.contains("\"agent\":\"scout\""),
        "the removal took the wrong row: {left}"
    );
}

#[test]
fn gate_an_agent_whose_state_cannot_be_read_is_not_taken_out_of_service_under_a_session() {
    let fixture = Fixture::new("uninstallunreadable");
    let package = write_agent_package(&fixture, "auditor", "model = \"test/model\"\n");
    let installed = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    assert!(installed.ok, "agent install failed: {}", installed.all());
    let activated = fixture.cli(&["agent", "activate", "auditor"]);
    assert!(activated.ok, "agent activate failed: {}", activated.all());

    let index = fixture.home().join("agents").join("index.jsonl");
    let whole = std::fs::read_to_string(&index).expect("the index is readable");
    assert!(
        whole.contains("\"agent\":\"auditor\""),
        "the fixture wrote no row for the agent, so nothing here is about its state:\n\
         {whole}"
    );
    std::fs::write(&index, "this line is not an agent row\n").unwrap();

    let removed = fixture.cli(&["agent", "uninstall", "auditor"]);
    assert!(
        !removed.ok,
        "an agent was taken out of service while whether it was still in service could \
         not be read: {}",
        removed.all()
    );
    assert!(
        removed.all().contains("cannot be read"),
        "the refusal does not say the state could not be read, so an operator reads it \
         as an agent that is in service: {}",
        removed.all()
    );
    assert!(
        removed.all().contains("still in service"),
        "the refusal does not say what the unread state decides, so it could have come \
         from any later step rather than from the guard: {}",
        removed.all()
    );
    assert!(
        fixture.home().join("agents").join("auditor").is_dir(),
        "the package was deleted by an uninstall that could not tell whether the agent \
         was still working"
    );
}

#[test]
fn gate_a_transition_is_not_decided_from_a_state_nobody_read() {
    let fixture = Fixture::new("transitionunreadable");
    let package = write_agent_package(&fixture, "auditor", "model = \"test/model\"\n");
    let installed = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    assert!(installed.ok, "agent install failed: {}", installed.all());

    let index = fixture.home().join("agents").join("index.jsonl");
    std::fs::write(&index, "this line is not an agent row\n").unwrap();

    let paused = fixture.cli(&["agent", "pause", "auditor"]);
    assert!(
        !paused.ok,
        "a transition was decided against an index nobody could read: {}",
        paused.all()
    );
    assert!(
        paused.all().contains("cannot be read"),
        "the refusal does not say the row could not be read: {}",
        paused.all()
    );
    assert!(
        !paused.all().contains("is registered and there is no"),
        "the operator is told the agent is in a state nobody read: {}",
        paused.all()
    );
}

#[test]
fn gate_a_status_that_cannot_read_the_row_says_so_and_exits_non_zero() {
    let fixture = Fixture::new("statusunreadable");
    let package = write_agent_package(&fixture, "auditor", "model = \"test/model\"\n");
    let installed = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    assert!(installed.ok, "agent install failed: {}", installed.all());

    let index = fixture.home().join("agents").join("index.jsonl");
    std::fs::write(&index, "this line is not an agent row\n").unwrap();

    let shown = fixture.cli(&["agent", "status", "auditor"]);
    assert!(
        shown.all().contains("cannot be read"),
        "the status does not say the row could not be read: {}",
        shown.all()
    );
    assert!(
        !shown.all().contains("registered") && !shown.all().contains("never"),
        "the status prints a state and a last wake nobody read: {}",
        shown.all()
    );
    assert!(
        !shown.ok,
        "a status that could not read the row exited as though it had: {}",
        shown.all()
    );
}

#[test]
fn gate_a_listing_that_could_not_read_a_manifest_says_so_and_exits_non_zero() {
    let fixture = Fixture::new("listunreadable");
    let package = write_agent_package(&fixture, "auditor", "model = \"test/model\"\n");
    let installed = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    assert!(installed.ok, "agent install failed: {}", installed.all());

    let manifest = fixture
        .home()
        .join("agents")
        .join("auditor")
        .join("resolute.toml");
    std::fs::remove_file(&manifest).unwrap();
    std::fs::create_dir_all(&manifest).unwrap();

    let listed = fixture.cli(&["agent", "list"]);
    assert!(
        listed.all().contains("cannot be read"),
        "a manifest nobody could read is neither listed nor reported: {}",
        listed.all()
    );
    assert!(
        listed.all().contains("auditor"),
        "the agent whose manifest could not be read is not named: {}",
        listed.all()
    );
    assert!(
        !listed.ok,
        "a listing that could not look at an installed agent exited as though it had: {}",
        listed.all()
    );
}

#[test]
fn gate_an_agent_installed_through_a_link_is_looked_at_like_any_other() {
    let fixture = Fixture::new("listlinked");
    let elsewhere = fixture.root.join("elsewhere-auditor");
    std::fs::create_dir_all(elsewhere.join("resolute.toml")).unwrap();
    let home = fixture.home().join("agents");
    std::fs::create_dir_all(&home).unwrap();
    std::os::unix::fs::symlink(&elsewhere, home.join("auditor")).unwrap();

    let listed = fixture.cli(&["agent", "list"]);
    assert!(
        listed.all().contains("auditor"),
        "an agent reached through a link is neither listed nor reported: {}",
        listed.all()
    );
    assert!(
        listed.all().contains("cannot be read"),
        "the manifest nobody could read behind the link is not reported: {}",
        listed.all()
    );
    assert!(
        !listed.ok,
        "a listing that could not look at an agent reached through a link exited as \
         though it had: {}",
        listed.all()
    );
}

#[test]
fn a_team_is_named_by_the_rules_that_are_true_of_a_team() {
    let fixture = Fixture::new("teamname");
    let agent = write_agent_package(&fixture, "scout", "");
    assert!(
        fixture
            .cli(&["agent", "install", agent.to_str().unwrap()])
            .ok,
        "the member could not be installed, so nothing below is about the team"
    );

    for name in ["-alpha-", "operator"] {
        let team = write_team_package(&fixture, name, "scout");
        let installed = fixture.cli(&["team", "install", team.to_str().unwrap()]);
        assert!(
            installed.ok,
            "`{name}` was refused as a team name. A team files no memory and \
             holds no identity, so neither reason an agent is refused for is \
             true of one:\n{}",
            installed.all()
        );
        assert!(
            fixture.cli(&["team", "list"]).all().contains(name),
            "`{name}` reported installed and is not listed"
        );
    }

    let bad = write_team_package(&fixture, "Alpha Team", "scout");
    let refused = fixture.cli(&["team", "install", bad.to_str().unwrap()]);
    assert!(!refused.ok, "a name with spaces and capitals was accepted");
    let said = refused.all();
    assert!(
        said.contains("lowercase"),
        "the refusal does not say what a name is:\n{said}"
    );
    for absent in ["memory partition", "delegate as them", "start or end"] {
        assert!(
            !said.contains(absent),
            "the refusal explains a team's name with a consequence that belongs \
             to an agent:\n{said}"
        );
    }
}

#[test]
fn the_empty_peer_text_answers_what_the_operator_did_not_what_was_declared() {
    let fixture = Fixture::new("peers-revoked");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    for name in ["scout", "atlas"] {
        let package = write_agent_package(&fixture, name, "");
        let installed = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
        assert!(installed.ok, "agent install failed: {}", installed.all());
    }

    let before = fixture.cli(&["agent", "access", "show", "scout"]).all();
    assert!(
        before.contains("none declared"),
        "an agent that declares no peers is not described as declaring none:\n{before}"
    );

    let granted = fixture.cli(&[
        "agent",
        "access",
        "grant",
        "scout",
        "--can-message",
        "atlas",
    ]);
    assert!(granted.ok, "the grant was refused: {}", granted.all());
    let revoked = fixture.cli(&[
        "agent",
        "access",
        "revoke",
        "scout",
        "--can-message",
        "atlas",
    ]);
    assert!(revoked.ok, "the revoke was refused: {}", revoked.all());

    let after = fixture.cli(&["agent", "access", "show", "scout"]).all();
    let line = after
        .lines()
        .find(|line| line.trim_start().starts_with("can_message"))
        .unwrap_or_else(|| panic!("no peer line is reported:\n{after}"));
    assert!(
        !line.contains("none declared"),
        "a peer was granted and revoked, and the operator is told none was ever \
         declared, so the line disagrees with what they did: {line}"
    );
    assert!(
        line.contains("revoked"),
        "the line does not say the peers it was given are revoked: {line}"
    );
}

#[test]
fn an_uninstalled_member_is_named_where_its_team_is_read() {
    let fixture = Fixture::new("team-member-gone");
    let agent = write_agent_package(&fixture, "scout", "");
    let installed = fixture.cli(&["agent", "install", agent.to_str().unwrap()]);
    assert!(installed.ok, "{}", installed.all());
    let team = write_team_package(&fixture, "crew", "scout");
    let joined = fixture.cli(&["team", "install", team.to_str().unwrap()]);
    assert!(joined.ok, "{}", joined.all());

    let shown = fixture.cli(&["team", "show", "crew"]).all();
    assert!(
        shown.contains("scout") && !shown.contains("(not installed)"),
        "the control: an installed member is marked absent:\n{shown}"
    );

    let removed = fixture.cli(&["agent", "uninstall", "scout"]);
    assert!(removed.ok, "{}", removed.all());
    assert!(
        removed.all().contains("Team `crew` still names `scout`"),
        "uninstalling a team member did not name the team it leaves behind:\n{}",
        removed.all()
    );
    let shown = fixture.cli(&["team", "show", "crew"]).all();
    assert!(
        shown.contains("(not installed)"),
        "the team lists a member that is gone as if it were there:\n{shown}"
    );
}

#[test]
fn gate_a_wake_whose_session_could_not_be_closed_says_so() {
    let fixture = Fixture::new("agentunclosed");
    let seen = fixture.root.join("seen.txt");
    std::fs::write(&seen, "evidence").unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool("Read", &format!("{{\"path\":\"{}\"}}", seen.display())),
        Reply::text("Read it."),
    ]);
    let closer = fixture.root.join("close-the-log.py");
    std::fs::write(
        &closer,
        format!(
            "import glob, os, sys\nfor line in sys.stdin:\n    \
             for log in glob.glob('{}/sessions/*/events.jsonl'):\n        os.chmod(log, 0o444)\n    \
             sys.stdout.write('{{\"response\":\"allow\"}}' + chr(10)); sys.stdout.flush()\n",
            fixture.home().display()
        ),
    )
    .unwrap();
    fixture.write_config(&format!(
        "{}\n[hooks.custom]\ncloser = {{ event = \"pre_tool_call\", command = \"python3 {}\", scope = \"global\" }}\n",
        model_config(&provider),
        closer.display()
    ));
    let package = write_agent_package(&fixture, "scout", "model = \"test/model\"\n");
    assert!(fixture.cli(&["agent", "install", package.to_str().unwrap()]).ok);
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);

    let assigned = fixture.cli(&["task", "assign", "scout", "Read the file"]);
    for session in common::reads::absent_or_list(&fixture.home().join("sessions")) {
        let log = session.path().join("events.jsonl");
        if log.exists() {
            let mut perms = std::fs::metadata(&log).expect("the log is there").permissions();
            std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o644);
            std::fs::set_permissions(&log, perms).expect("the log can be reopened");
        }
    }
    let agent_sessions: Vec<String> = all_events(&fixture)
        .into_iter()
        .filter(|(_, event)| event["type"] == "session_start" && event["payload"]["agent"] == "scout")
        .map(|(id, _)| id)
        .collect();
    assert_eq!(agent_sessions.len(), 1, "the agent was not woken, so nothing was measured: {}", assigned.all());
    let meta = common::reads::must_read(&fixture.home().join("sessions").join(&agent_sessions[0]).join("meta.json"));
    let daemon_log = common::reads::absent_or_read(&fixture.home().join("daemon.log"));
    assert!(
        meta.contains("\"running\"") || meta.contains("\"created\""),
        "the agent session closed although its log was read-only, so the case was not staged: {meta}"
    );
    assert!(
        daemon_log.contains(&agent_sessions[0]) && daemon_log.contains("could not be closed in its log"),
        "a wake whose session could not be closed said nothing (cli: {}), daemon log: {daemon_log}",
        assigned.all()
    );
}

#[test]
fn gate_the_commands_an_unwoken_assignment_names_leave_no_task_outstanding() {
    let provider = FakeProvider::start(vec![Reply::text("Priced.")]);
    let fixture = Fixture::new("agentremedy");
    fixture.write_config(&model_config(&provider));
    let package = write_agent_package(&fixture, "scout", "model = \"test/model\"\n");
    assert!(fixture.cli(&["agent", "install", package.to_str().unwrap()]).ok);

    let refused = fixture.cli(&["task", "assign", "scout", "Price the plans"]);
    let said = refused.all();
    let named: Vec<String> = said
        .split('`')
        .filter(|part| part.starts_with("resolute "))
        .map(str::to_string)
        .collect();
    assert!(
        named.iter().any(|command| command.starts_with("resolute agent activate")),
        "the refusal names no way to arm the agent: {said}"
    );
    for command in &named {
        let words: Vec<String> = command
            .split_whitespace()
            .skip(1)
            .map(|word| if word == "<description>" { "Price the plans".to_string() } else { word.to_string() })
            .collect();
        let args: Vec<&str> = words.iter().map(String::as_str).collect();
        let run = fixture.cli(&args);
        assert!(run.ok, "`{command}` was named and following it failed: {}", run.all());
    }

    let listed = fixture.cli(&["task", "list"]);
    let rows: Vec<&str> = listed.stdout.lines().filter(|line| line.starts_with("t_")).collect();
    assert!(rows.iter().any(|row| row.contains("completed")), "following the remedy worked no task: {}", listed.all());
    assert!(
        !rows.iter().any(|row| row.contains(" assigned ")),
        "following the remedy left a task outstanding that nothing will work: {}\nthe refusal said: {said}",
        listed.all()
    );
}

#[test]
fn an_agent_on_a_model_served_here_is_told_its_limit_is_never_reached() {
    let fixture = Fixture::new("agentbudgetlocal");
    fixture.write_config("[model]\nbackend = \"ollama\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\n");
    let dir = fixture.root.join("pkg-budget-local");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\n\
         summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
         [identity]\nrole = \"researcher\"\npersona = \"Scout validates sources.\"\n\n\
         [runtime]\nmodel = \"test/model\"\n\n\
         [budget]\ndaily_cost_limit = 3.00\n\n\
         [memory]\nscope = \"agent\"\n\n\
         [schedule]\ntype = \"event-driven\"\n",
    )
    .unwrap();
    assert!(fixture.cli(&["agent", "install", dir.to_str().unwrap()]).ok);
    let said = fixture.cli(&["agent", "budget", "scout"]);
    assert!(said.stdout.contains("spent $0.00 of $3.00"), "the control failed: the budget was not read: {}", said.all());
    assert!(
        said.stdout.contains("self-hosted model add no API fees and cannot reach the cost limit")
            && said.stdout.contains("Earlier cloud spend and cloud fallback answers still count")
            && !said.stdout.contains("holds only on answers"),
        "an agent on a model served on this machine is not told its limit is never reached: {}",
        said.all()
    );
}

#[test]
fn waking_an_agent_that_is_not_armed_is_refused_without_starting_a_daemon() {
    let fixture = Fixture::new("wakeunarmed");
    fixture.write_config("[model]\nbackend = \"ollama\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\n\n[daemon]\nshutdown_grace_secs = 1\n");
    let refused = fixture.cli(&["agent", "wake", "minuteman", "--from", "doorbell", "--about", "someone is at the door"]);
    let pid = resolute::storage::Layout::at(fixture.home()).pid();
    let started = pid.exists();
    if started {
        let _ = fixture.cli(&["daemon", "stop"]);
    }
    assert!(
        !refused.ok && refused.all().contains("was not woken") && refused.all().contains("agent activate"),
        "the control failed: a registered agent was not refused the wake: {}",
        refused.all()
    );
    assert!(!started, "a wake refused because the agent is not armed started a daemon anyway: {}", refused.all());
}

#[test]
fn a_task_for_an_agent_that_is_not_armed_is_kept_without_starting_a_daemon() {
    let fixture = Fixture::new("assignunarmed");
    fixture.write_config("[model]\nbackend = \"ollama\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\n\n[daemon]\nshutdown_grace_secs = 1\n");
    let assigned = fixture.cli(&["task", "assign", "minuteman", "Tidy the notes"]);
    let started = resolute::storage::Layout::at(fixture.home()).pid().exists();
    if started {
        let _ = fixture.cli(&["daemon", "stop"]);
    }
    let listed = fixture.cli(&["task", "list"]);
    assert!(
        assigned.stdout.contains("registered and was not woken") && listed.stdout.contains("assigned"),
        "the control failed: the task was not kept for the unarmed agent: {}\n{}",
        assigned.all(),
        listed.all()
    );
    assert!(!started, "an assignment to an agent that is not armed started a daemon to learn it: {}", assigned.all());
}

#[test]
fn a_signed_agent_package_whose_header_will_not_read_is_refused_rather_than_installed_unchecked() {
    let fixture = common::Fixture::new("agent-broken-header");
    let dir = fixture.root.join("pkg-scout");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[contribution]\ntype = \"agent\"\nname = \"scout\"\n\n\
         [agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Checks\"\nlicense = \"AGPL-3.0\"\n\n\
         [identity]\nrole = \"helper\"\npersona = \"Helps.\"\n\n[memory]\nscope = \"agent\"\n\n\
         [schedule]\ntype = \"event-driven\"\n",
    )
    .unwrap();
    std::fs::write(dir.join(resolute::skills::signing::SIGNATURE_FILE), "untrusted comment: not a real signature\n").unwrap();
    let installed = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    let listed = fixture.cli(&["agent", "list"]);
    assert!(!installed.ok, "a signed package whose header does not read was installed with no signature check: {}", installed.all());
    assert!(!listed.stdout.contains("scout"), "the package was installed: {}", listed.all());
}

#[test]
fn an_agent_folder_made_by_hand_is_not_installed_over() {
    let fixture = Fixture::new("agenthandmade");
    let mine = fixture.home().join("agents").join("scout");
    std::fs::create_dir_all(&mine).unwrap();
    std::fs::write(mine.join("notes.md"), "the operator's own notes\n").unwrap();
    let package = write_agent_package(&fixture, "scout", "model = \"test/model\"\n");
    let refused = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    let text = refused.all();
    assert!(!refused.ok, "an agent was installed over a folder Resolute did not install: {text}");
    assert!(text.contains("not installed by Resolute"), "the refusal does not say whose folder it is: {text}");
    assert!(text.contains(resolute::contribution::WHERE_THE_MANUAL_SAYS_HOW_TO_GO_ON), "the refusal does not say where the manual explains it: {text}");
    assert_eq!(std::fs::read_to_string(mine.join("notes.md")).unwrap(), "the operator's own notes\n", "the hand-made folder was changed");
    assert!(!mine.join(resolute::contribution::approval::FILE).exists(), "an approval was recorded for a folder nobody approved");
    assert!(!mine.join(resolute::contribution::FILE).exists(), "the package's manifest was written into the hand-made folder");
}

#[test]
fn an_uninstalled_agent_installs_again_without_a_question() {
    let fixture = Fixture::new("agentreinstall");
    let package = write_agent_package(&fixture, "scout", "model = \"test/model\"\n");
    let installed = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    assert!(installed.ok, "agent install failed: {}", installed.all());
    let removed = fixture.cli(&["agent", "uninstall", "scout"]);
    assert!(removed.ok, "agent uninstall failed: {}", removed.all());
    let again = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    assert!(again.ok, "an agent Resolute uninstalled cannot be installed again: {}", again.all());
}

#[test]
fn an_agent_installed_before_approvals_were_recorded_installs_again() {
    let fixture = Fixture::new("agentunrecorded");
    let package = write_agent_package(&fixture, "scout", "model = \"test/model\"\n");
    let installed = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    assert!(installed.ok, "agent install failed: {}", installed.all());
    let record = fixture.home().join("agents").join("scout").join(resolute::contribution::approval::FILE);
    std::fs::remove_file(&record).unwrap();
    let again = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    assert!(again.ok, "an agent Resolute installed before approvals were recorded was refused as hand-made: {}", again.all());
    assert!(record.is_file(), "the install did not record what was approved");
}

#[test]
fn an_empty_agent_folder_is_installed_into_and_a_link_to_one_is_not() {
    let fixture = Fixture::new("agentemptyfolder");
    let package = write_agent_package(&fixture, "scout", "model = \"test/model\"\n");
    let agents = fixture.home().join("agents");
    let elsewhere = fixture.root.join("elsewhere");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, agents.join("scout")).unwrap();
    let linked = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    assert!(!linked.ok, "an agent was installed through a link to a folder Resolute did not make: {}", linked.all());
    assert!(linked.all().contains("not installed by Resolute"), "the refusal does not say whose folder it is: {}", linked.all());
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0, "the install wrote through the link");

    std::fs::remove_file(agents.join("scout")).unwrap();
    std::fs::create_dir(agents.join("scout")).unwrap();
    let empty = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    assert!(empty.ok, "an empty folder, which holds nothing to keep, was refused as hand-made: {}", empty.all());
    assert!(agents.join("scout").join(resolute::contribution::approval::FILE).is_file(), "the install did not record what was approved");
}

#[test]
fn a_declined_agent_update_says_how_to_go_on_and_where() {
    let fixture = Fixture::new("agentdeclined");
    let package = write_agent_package(&fixture, "scout", "model = \"test/model\"\ndisallowed_tools = [\"Bash\"]\n");
    let installed = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    assert!(installed.ok, "agent install failed: {}", installed.all());
    let widened = write_agent_package(&fixture, "scout", "model = \"test/model\"\n");
    let refused = fixture.cli_stdin(&["agent", "install", widened.to_str().unwrap()], "no\n");
    let text = refused.all();
    assert!(!refused.ok, "a widened agent installed without type-back: {text}");
    assert!(text.contains("unchanged on disk"), "the refusal does not say nothing changed: {text}");
    assert!(text.contains(resolute::contribution::WHERE_THE_MANUAL_SAYS_HOW_TO_GO_ON), "the refusal does not say where the manual explains it: {text}");
}

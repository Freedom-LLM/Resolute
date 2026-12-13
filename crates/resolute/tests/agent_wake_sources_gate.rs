mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

static IN_PROCESS_HOME: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn operator_config(fixture: &Fixture, body: &str) {
    fixture.write_config(body);
}

fn install_agent(fixture: &Fixture, name: &str) -> std::path::PathBuf {
    install_agent_with(fixture, name, &[], "")
}

fn install_agent_who_may_message(
    fixture: &Fixture,
    name: &str,
    can_message: &[&str],
) -> std::path::PathBuf {
    install_agent_with(fixture, name, can_message, "")
}

fn install_agent_subscribing_to(fixture: &Fixture, name: &str, hook: &str) -> std::path::PathBuf {
    install_agent_with(
        fixture,
        name,
        &[],
        &format!("[hooks]\nenabled = [\"{hook}\"]\n"),
    )
}

fn install_agent_with(
    fixture: &Fixture,
    name: &str,
    can_message: &[&str],
    extra: &str,
) -> std::path::PathBuf {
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
             [access]\ncan_message = [{peers}]\n\n{extra}",
            peers = can_message
                .iter()
                .map(|p| format!("\"{p}\""))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    )
    .unwrap();
    let installed = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(installed.ok, "agent install failed: {}", installed.all());
    dir
}

fn all_events(fixture: &Fixture) -> Vec<(String, serde_json::Value)> {
    let mut out = Vec::new();
    for entry in common::reads::absent_or_list(&fixture.home().join("sessions")) {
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

const MESSAGE: &str = "The cinnabar pricing table is ready for review.";

const SCOUT: &str = "scout validates every source";

fn settled_wakes(fixture: &Fixture, reason: &str, wanted: usize) -> Vec<(String, serde_json::Value)> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let events = all_events(fixture);
        let woken: Vec<String> = events
            .iter()
            .filter(|(_, e)| e["type"] == "session_start" && e["payload"]["wake_reason"] == reason)
            .map(|(id, _)| id.clone())
            .collect();
        let ended = woken.iter().filter(|id| events.iter().any(|(at, e)| at == *id && e["type"] == "session_end")).count();
        if (woken.len() >= wanted && ended == woken.len()) || std::time::Instant::now() > deadline {
            return events;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

fn send_call(to: &str, content: &str) -> Reply {
    Reply::tool(
        "SendMessage",
        &serde_json::json!({
            "recipient": to,
            "message_type": "status",
            "content": content,
        })
        .to_string(),
    )
}

#[test]
fn a_message_to_a_dormant_agent_wakes_it_and_it_reads_the_message() {
    let provider = FakeProvider::start_routed(
        vec![send_call("scout", MESSAGE), Reply::text("Sent.")],
        SCOUT,
        vec![Reply::text("Noted: the table goes up for review.")],
    );
    let fixture = Fixture::new("wake-message");
    fixture.write_config(&model_config(&provider));
    install_agent(&fixture, "scout");
    let activated = fixture.cli(&["agent", "activate", "scout"]);
    assert!(activated.ok, "agent activate failed: {}", activated.all());

    let run = fixture.cli_stdin(&["run", "tell scout the table is ready"], "y\n");
    let screen = run.all();
    println!("{screen}");

    assert!(
        screen.contains("is being woken"),
        "nothing woke the recipient: {screen}"
    );

    let events = settled_wakes(&fixture, "agent_message", 1);

    let woken: Vec<&(String, serde_json::Value)> = events
        .iter()
        .filter(|(_, e)| {
            e["type"] == "session_start" && e["payload"]["wake_reason"] == "agent_message"
        })
        .collect();
    assert_eq!(
        woken.len(),
        1,
        "exactly one session should have woken on an agent message: {events:#?}"
    );
    let woken_session = woken[0].0.clone();

    let sent = events
        .iter()
        .find(|(id, e)| id != &woken_session && e["type"] == "agent_message")
        .unwrap_or_else(|| panic!("the sender's copy was not written: {events:#?}"));
    assert_eq!(sent.1["payload"]["delivery"], "async", "{}", sent.1);
    assert_ne!(
        woken_session, sent.0,
        "the agent read the message in the sender's own session"
    );

    let operator_start = events
        .iter()
        .find(|(id, e)| *id == sent.0 && e["type"] == "session_start")
        .expect("the sender's session started");
    assert!(
        operator_start.1["payload"].get("wake_reason").is_none(),
        "a session a person started recorded a wake reason: {}",
        operator_start.1
    );

    let requests = provider.requests();
    let carrying = requests
        .iter()
        .filter(|r| {
            serde_json::to_string(r)
                .unwrap_or_default()
                .contains(MESSAGE)
        })
        .count();
    assert!(
        carrying >= 2,
        "the woken agent was never shown the message it was woken for. \
         Requests: {requests:#?}"
    );
    let preloaded = requests.iter().any(|r| {
        let body = serde_json::to_string(r).unwrap_or_default();
        body.contains(MESSAGE) && body.contains("validates every source")
    });
    assert!(
        preloaded,
        "the message did not arrive in the agent's own preload — the persona is \
         in the same slot, so a request carrying one and not the other is the \
         wrong session: {requests:#?}"
    );

    let queue = fixture
        .home()
        .join("agents")
        .join("scout")
        .join("message_queue.jsonl");
    let held = common::reads::absent_or_read(&queue);
    assert!(
        held.trim().is_empty(),
        "the queue still holds the message the wake already read: {held}"
    );
}

#[test]
fn the_sender_goes_on_while_the_agent_its_message_woke_is_still_working() {
    let provider = FakeProvider::start_routed_after(
        vec![send_call("scout", MESSAGE), Reply::text("Sent.")],
        SCOUT,
        vec![Reply::text("Noted: the table goes up for review.")],
        std::time::Duration::from_secs(8),
    );
    let fixture = Fixture::new("wake-message-apart");
    fixture.write_config(&model_config(&provider));
    install_agent(&fixture, "scout");
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);

    let begun = std::time::Instant::now();
    let run = fixture.cli_stdin(&["run", "tell scout the table is ready"], "y\n");
    let took = begun.elapsed();
    let screen = run.all();
    println!("{screen}\nthe sender's run took {took:?}; the woken agent's answer was held 8 s");
    assert!(screen.contains("Sent."), "the control: the sender's turn did not finish: {screen}");
    assert!(took < std::time::Duration::from_secs(7), "the sender waited for the woken agent's whole session: {took:?}");
    let events = settled_wakes(&fixture, "agent_message", 1);
    let woken = events
        .iter()
        .find(|(_, e)| e["type"] == "session_start" && e["payload"]["wake_reason"] == "agent_message")
        .map(|(id, _)| id.clone())
        .unwrap_or_else(|| panic!("no session woke for the message: {events:#?}"));
    assert!(
        events.iter().any(|(id, e)| *id == woken && e.to_string().contains("Noted: the table goes up for review.")),
        "the woken agent did not finish its own session after the sender went on: {events:#?}"
    );
}

#[test]
fn a_registered_agent_is_not_woken_and_the_message_stays_queued() {
    let provider = FakeProvider::start(vec![send_call("scout", MESSAGE), Reply::text("Sent.")]);
    let fixture = Fixture::new("wake-message-control");
    fixture.write_config(&model_config(&provider));
    install_agent(&fixture, "scout");

    let run = fixture.cli_stdin(&["run", "tell scout the table is ready"], "y\n");
    let screen = run.all();
    println!("{screen}");

    assert!(
        screen.contains("registered") && screen.contains("was not woken"),
        "a registered agent must not be woken, and the operator must be told: {screen}"
    );

    let events = all_events(&fixture);
    assert!(
        !events
            .iter()
            .any(|(_, e)| e["type"] == "session_start"
                && e["payload"].get("wake_reason").is_some()),
        "an un-armed agent was woken: {events:#?}"
    );

    let queue = fixture
        .home()
        .join("agents")
        .join("scout")
        .join("message_queue.jsonl");
    let held = common::reads::absent_or_read(&queue);
    assert!(
        held.contains(MESSAGE),
        "the message was neither delivered nor queued: {held:?}"
    );
}

#[test]
fn an_agent_that_sends_a_message_is_recorded_as_the_sender() {
    let provider = FakeProvider::start(vec![
        send_call("analyst", MESSAGE),
        Reply::text("Told analyst."),
    ]);
    let fixture = Fixture::new("wake-sender-identity");
    fixture.write_config(&format!(
        "{}\n[[grants]]\ntool = \"SendMessage\"\nscope = \"neutral:**\"\n",
        model_config(&provider)
    ));
    install_agent_who_may_message(&fixture, "scout", &["analyst"]);
    install_agent(&fixture, "analyst");
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);

    let assigned = fixture.cli(&["task", "assign", "scout", "Tell analyst about the table"]);
    let screen = assigned.all();
    println!("{screen}");
    assert!(
        screen.contains("woke and worked it"),
        "the assignee was never woken: {screen}"
    );

    let events = all_events(&fixture);
    let messages: Vec<&(String, serde_json::Value)> = events
        .iter()
        .filter(|(_, e)| e["type"] == "agent_message")
        .collect();
    assert_eq!(
        messages.len(),
        1,
        "exactly one message was sent: {events:#?}"
    );
    assert_eq!(
        messages[0].1["payload"]["sender"], "scout",
        "the log says somebody else sent the agent's own message: {}",
        messages[0].1
    );
    assert_eq!(messages[0].1["payload"]["recipient"], "analyst");

    let woken = events
        .iter()
        .find(|(_, e)| {
            e["type"] == "session_start" && e["payload"]["wake_reason"] == "task_assigned"
        })
        .expect("scout woke on the assignment");
    assert_eq!(
        messages[0].0, woken.0,
        "the message is in a different session from the agent that sent it"
    );

    let flat: Vec<serde_json::Value> = events.iter().map(|(_, e)| e.clone()).collect();
    assert!(!events_of(&flat, "agent_message").is_empty());
}

const ALLOWER: &str = r#"import sys, json
for line in sys.stdin:
    sys.stdout.write(json.dumps({"response": "allow"}) + "\n"); sys.stdout.flush()
"#;

#[test]
fn a_hook_fire_wakes_the_agent_that_subscribed_to_it_and_only_that_agent() {
    let fixture = Fixture::new("wake-hook");
    let note = fixture.project().join("note.txt");
    std::fs::write(&note, "the cinnabar note").unwrap();
    let script = fixture.root.join("watchdog.py");
    std::fs::write(&script, ALLOWER).unwrap();

    let read_call = || {
        Reply::tool(
            "Read",
            &serde_json::json!({ "path": note.display().to_string() }).to_string(),
        )
    };
    let provider = FakeProvider::start_routed(
        vec![read_call(), read_call(), Reply::text("Done.")],
        SCOUT,
        vec![Reply::text("Scout had a look.")],
    );
    fixture.write_config(&format!(
        "{}\n[hooks.custom.watchdog]\nevent = \"pre_tool_call\"\n\
         command = \"python3 {}\"\nscope = \"project\"\n",
        model_config(&provider),
        script.display()
    ));

    install_agent_subscribing_to(&fixture, "scout", "watchdog");
    install_agent(&fixture, "analyst");
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);
    assert!(fixture.cli(&["agent", "activate", "analyst"]).ok);

    let run = fixture.cli(&["run", "read the note twice"]);
    let screen = run.all();
    println!("{screen}");

    assert!(
        screen.contains("subscribes to the hook `watchdog` and is being woken"),
        "no hook fire ever woke anybody: {screen}"
    );
    assert!(
        !screen.contains("Agent `analyst`"),
        "an agent that subscribes to nothing was woken: {screen}"
    );

    let events = settled_wakes(&fixture, "hook_fired", 2);
    let fires = events
        .iter()
        .filter(|(_, e)| e["type"] == "hook_fired" && e["payload"]["hook"] == "watchdog")
        .count();
    assert_eq!(fires, 2, "the hook did not fire twice: {events:#?}");

    let woken: Vec<&(String, serde_json::Value)> = events
        .iter()
        .filter(|(_, e)| {
            e["type"] == "session_start" && e["payload"]["wake_reason"] == "hook_fired"
        })
        .collect();
    assert_eq!(
        woken.len(),
        2,
        "the hook fired twice and the agent was woken {} time(s) — a wake source \
         must not silently fail to fire, and that hook is configured to fire \
         on that event",
        woken.len()
    );
    for wake in &woken {
        assert_eq!(wake.1["payload"]["agent"], "scout");
    }

    let told = provider.requests().iter().any(|r| {
        let body = serde_json::to_string(r).unwrap_or_default();
        body.contains("the hook `watchdog` fired") && body.contains("validates every source")
    });
    assert!(
        told,
        "the woken agent was never told which hook woke it: {:#?}",
        provider.requests()
    );
}

#[test]
fn a_model_call_tried_again_does_not_wake_a_hook_subscriber_again() {
    let fixture = Fixture::new("wake-hook-retry");
    let script = fixture.root.join("watchdog.py");
    std::fs::write(&script, ALLOWER).unwrap();
    let provider = FakeProvider::start_routed(
        vec![Reply::failure(529, "overloaded"), Reply::text("Done.")],
        SCOUT,
        vec![Reply::text("Scout had a look.")],
    );
    fixture.write_config(&format!(
        "{}\n[hooks.custom.watchdog]\nevent = \"pre_model_turn\"\n\
         command = \"python3 {}\"\nscope = \"project\"\n",
        model_config(&provider),
        script.display()
    ));
    install_agent_subscribing_to(&fixture, "scout", "watchdog");
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);

    let run = fixture.cli(&["run", "say done"]);
    let screen = run.all();
    println!("{screen}");
    assert!(screen.contains("Done."), "control: the retried call never answered: {screen}");

    std::thread::sleep(std::time::Duration::from_secs(3));
    let events = settled_wakes(&fixture, "hook_fired", 1);
    let woken: Vec<&String> = events
        .iter()
        .filter(|(_, e)| e["type"] == "session_start" && e["payload"]["wake_reason"] == "hook_fired")
        .map(|(id, _)| id)
        .collect();
    let fires = events
        .iter()
        .filter(|(id, e)| !woken.contains(&id) && e["type"] == "hook_fired" && e["payload"]["hook"] == "watchdog")
        .count();
    assert_eq!(fires, 2, "control: the hook did not fire for the first attempt and the retry: {events:#?}");
    let woken = woken.len();
    assert_eq!(woken, 1, "one turn whose model call was tried twice woke the subscriber {woken} times");
}

#[test]
fn a_cron_schedule_wakes_the_agent_with_its_own_preload() {
    let provider = FakeProvider::start(vec![Reply::text("Ran the scheduled sweep.")]);
    let fixture = Fixture::new("wake-cron");
    operator_config(&fixture, &model_config(&provider));

    install_agent_with(&fixture, "scout", &[], "");
    let manifest = resolute::agents::identity::install_dir(
        &resolute::storage::Layout::at(fixture.home()),
        "scout",
    )
    .expect("an agent directory")
    .join(resolute::agents::identity::MANIFEST_FILE);
    let body = std::fs::read_to_string(&manifest)
        .unwrap_or_else(|err| panic!("no installed manifest at {}: {err}", manifest.display()))
        .replace(
            "type = \"event-driven\"",
            "type = \"cron\"\ncron = \"* * * * *\"\ntask = \"Count the open reviews.\"",
        );
    assert!(body.contains("* * * * *"), "the schedule was not rewritten");
    std::fs::write(&manifest, &body).unwrap();
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);

    let layout = resolute::storage::Layout::at(fixture.home());
    let _registry = resolute::daemon::registry::Registry::new(fixture.home(), resolute::daemon::perm::Broker::new());
    let policy = resolute::storage::perms::Policy::default();
    let held = IN_PROCESS_HOME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let previous = std::env::var_os("RESOLUTE_HOME");
    // SAFETY: `IN_PROCESS_HOME` is held across both sweeps, and every test in this
    // file that loads a configuration in this process rather than in a subprocess
    // with its own environment holds it while the variable is changed.
    unsafe { std::env::set_var("RESOLUTE_HOME", fixture.home()) };
    let fired = resolute::daemon::cron::sweep(&layout, policy, &fixture.project(), None);
    let again = resolute::daemon::cron::sweep(&layout, policy, &fixture.project(), None);
    until("the scheduled turn the sweep started did not end", || {
        resolute::agents::inflight::sessions_open("scout") == 0
    });
    // SAFETY: the same lock-held argument as above.
    unsafe {
        match previous {
            Some(value) => std::env::set_var("RESOLUTE_HOME", value),
            None => std::env::remove_var("RESOLUTE_HOME"),
        }
    }
    drop(held);
    assert_eq!(fired, 1, "the cron schedule woke nobody");
    assert_eq!(again, 0, "the same minute fired twice");

    let events = all_events(&fixture);
    let woken: Vec<&(String, serde_json::Value)> = events
        .iter()
        .filter(|(_, e)| {
            e["type"] == "session_start" && e["payload"]["wake_reason"] == "cron_fired"
        })
        .collect();
    assert_eq!(woken.len(), 1, "{events:#?}");
    assert_eq!(woken[0].1["payload"]["agent"], "scout");

    let told = provider.requests().iter().any(|r| {
        serde_json::to_string(r)
            .unwrap_or_default()
            .contains("You were woken by your schedule")
            && serde_json::to_string(r).unwrap_or_default().contains("Your scheduled task: Count the open reviews.")
    });
    assert!(
        told,
        "the agent was not handed the wake preload: {:#?}",
        provider.requests()
    );
    let asked = events.iter().any(|(id, e)| {
        *id == woken[0].0
            && e["type"] == "user_msg"
            && e["payload"]["content"]
                .as_str()
                .unwrap_or_default()
                .contains("You were woken by your schedule")
    });
    assert!(
        !asked,
        "the cron text arrived as a user message, which is a person asking"
    );
}

#[test]
fn an_event_driven_agent_is_never_woken_by_the_cron_sweep() {
    let provider = FakeProvider::start(vec![Reply::text("should never run")]);
    let fixture = Fixture::new("wake-cron-control");
    operator_config(&fixture, &model_config(&provider));
    install_agent(&fixture, "scout");
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);

    let layout = resolute::storage::Layout::at(fixture.home());
    let fired = resolute::daemon::cron::sweep(
        &layout,
        resolute::storage::perms::Policy::default(),
        &fixture.project(),
        None,
    );
    assert_eq!(fired, 0, "an event-driven agent was woken by a clock");
    assert!(
        provider.requests().is_empty(),
        "a session ran for an agent with no schedule: {:#?}",
        provider.requests()
    );
}

#[test]
fn gate_a_wake_over_the_rate_threshold_still_runs_and_says_so() {
    const RATE: usize = 12;
    let provider = FakeProvider::start(
        (0..=RATE)
            .map(|n| Reply::text(&format!("Worked number {n}.")))
            .collect(),
    );
    let fixture = Fixture::new("governance-pacing");
    fixture.write_config(&format!(
        "{}\n[governance]\nwake_rate = {RATE}\n",
        model_config(&provider)
    ));
    install_agent(&fixture, "scout");
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);

    for n in 0..RATE {
        let run = fixture.cli(&["task", "assign", "scout", &format!("Read number {n}")]);
        assert!(
            run.all().contains("woke and worked it"),
            "wake {n}, under the threshold, did not run: {}",
            run.all()
        );
    }
    let over = fixture.cli(&["task", "assign", "scout", "Read the one over the threshold"]);
    assert!(
        over.all().contains("woke and worked it"),
        "**the wake over the threshold did not run.** A threshold paces; it does \
         not wall: {}",
        over.all()
    );

    assert_eq!(
        provider.requests().len(),
        RATE + 1,
        "the wake over the threshold never reached the model"
    );

    let log = common::reads::absent_or_read(&fixture.home().join("daemon.log"));
    assert!(
        log.contains("governance:") && log.contains("threshold"),
        "nothing flagged the threshold to the operator:\n{log}"
    );
    assert!(
        log.contains("wake_rate"),
        "the flag does not say what to do about it (error copy):\n{log}"
    );
    assert!(
        log.matches("admission:").count() >= 2,
        "the admission point did not record its decisions:\n{log}"
    );

    let status = fixture.cli(&["agent", "status", "scout"]);
    assert!(
        status.stdout.contains("governance:"),
        "the flag never reached the operator's own surface: {}",
        status.stdout
    );
    assert!(
        status.stdout.contains("threshold"),
        "the flag reached the operator without saying what it was about: {}",
        status.stdout
    );
    let again = fixture.cli(&["agent", "status", "scout"]);
    assert!(
        !again.stdout.contains("governance:"),
        "the same flag arrived twice: {}",
        again.stdout
    );
}

#[test]
fn control_under_the_threshold_nothing_is_paced_and_nothing_is_flagged() {
    let provider = FakeProvider::start(vec![
        Reply::text("Worked the first."),
        Reply::text("Worked the second."),
    ]);
    let fixture = Fixture::new("governance-quiet");
    fixture.write_config(&model_config(&provider));
    install_agent(&fixture, "scout");
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);

    assert!(
        fixture
            .cli(&["task", "assign", "scout", "Read the first"])
            .all()
            .contains("woke and worked it")
    );
    assert!(
        fixture
            .cli(&["task", "assign", "scout", "Read the second"])
            .all()
            .contains("woke and worked it")
    );

    let log = common::reads::absent_or_read(&fixture.home().join("daemon.log"));
    assert!(
        !log.contains("governance:"),
        "a quiet agent was flagged to the operator:\n{log}"
    );
    assert!(!log.contains("paced by"), "a quiet agent was paced:\n{log}");
    assert!(
        log.contains("admission:") && log.contains("admitted"),
        "the admission point did not run at all:\n{log}"
    );
}

#[test]
fn gate_an_external_producer_can_wake_an_agent() {
    let provider = FakeProvider::start(vec![Reply::text("Someone is at the door.")]);
    let fixture = Fixture::new("external-event");
    fixture.write_config(&model_config(&provider));
    install_agent(&fixture, "scout");
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);

    let woke = fixture.cli(&[
        "agent",
        "wake",
        "scout",
        "--from",
        "front-door-camera",
        "--about",
        "motion at the gate",
    ]);
    assert!(
        woke.all().contains("woke and worked it"),
        "an external producer could not wake the agent: {}",
        woke.all()
    );

    let body = serde_json::to_string(&provider.requests()[0]).unwrap();
    assert!(
        body.contains("front-door-camera"),
        "the agent was not told which producer woke it: {body}"
    );
    assert!(
        body.contains("motion at the gate"),
        "the agent was not told what the producer reported: {body}"
    );

    let events = all_events(&fixture);
    assert!(
        events.iter().any(|(_, e)| {
            e["type"] == "session_start" && e["payload"]["wake_reason"] == "external_event"
        }),
        "no session_start carries the new wake reason: {events:#?}"
    );
}

#[test]
fn control_an_external_event_outranks_nothing_by_being_external() {
    let provider = FakeProvider::start(vec![Reply::text("I should not run.")]);
    let fixture = Fixture::new("external-event-paused");
    fixture.write_config(&model_config(&provider));
    install_agent(&fixture, "scout");
    assert!(fixture.cli(&["agent", "activate", "scout"]).ok);
    assert!(fixture.cli(&["agent", "pause", "scout"]).ok);

    let woke = fixture.cli(&["agent", "wake", "scout", "--from", "front-door-camera"]);
    assert!(
        !woke.all().contains("woke and worked it"),
        "a paused agent was woken by an external event: {}",
        woke.all()
    );
    assert!(
        woke.all().contains("paused"),
        "the producer was not told why nothing happened: {}",
        woke.all()
    );
    assert!(
        provider.requests().is_empty(),
        "a paused agent reached the model"
    );
}

fn until(what: &str, done: impl Fn() -> bool) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while !done() {
        assert!(std::time::Instant::now() < end, "{what} within two minutes");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[test]
fn gate_a_paced_cron_fire_waits_on_its_own_worker_not_on_the_clock() {
    const RATE: u32 = 6;
    let provider = FakeProvider::start(vec![Reply::text("Paced and done.")]);
    let fixture = Fixture::new("wake-cron-paced");
    fixture.write_config(&format!("{}\n[governance]\nwake_rate = {RATE}\n", model_config(&provider)));
    install_agent_with(&fixture, "pacedscout", &[], "");
    let layout = resolute::storage::Layout::at(fixture.home());
    let manifest = resolute::agents::identity::install_dir(&layout, "pacedscout")
        .expect("an agent directory")
        .join(resolute::agents::identity::MANIFEST_FILE);
    let body = std::fs::read_to_string(&manifest)
        .unwrap()
        .replace("type = \"event-driven\"", "type = \"cron\"\ncron = \"* * * * *\"");
    assert!(body.contains("* * * * *"), "the schedule was not rewritten");
    std::fs::write(&manifest, &body).unwrap();
    assert!(fixture.cli(&["agent", "activate", "pacedscout"]).ok);
    let _registry = resolute::daemon::registry::Registry::new(fixture.home(), resolute::daemon::perm::Broker::new());
    let policy = resolute::storage::perms::Policy::default();
    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    for _ in 0..RATE {
        resolute::agents::index::note_wake(&layout, "pacedscout", now_ms, policy).expect("a recent wake is recorded");
    }

    let held = IN_PROCESS_HOME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let previous = std::env::var_os("RESOLUTE_HOME");
    // SAFETY: `IN_PROCESS_HOME` is held until the variable is put back below.
    unsafe { std::env::set_var("RESOLUTE_HOME", fixture.home()) };
    let started = std::time::Instant::now();
    let fired = resolute::daemon::cron::sweep(&layout, policy, &fixture.project(), None);
    let clock_held_for = started.elapsed();
    until("the paced scheduled turn did not reach the model and end", || {
        provider.requests().len() == 1 && resolute::agents::inflight::sessions_open("pacedscout") == 0
    });
    // SAFETY: the same lock is still held.
    unsafe {
        match previous {
            Some(value) => std::env::set_var("RESOLUTE_HOME", value),
            None => std::env::remove_var("RESOLUTE_HOME"),
        }
    }
    drop(held);

    assert_eq!(fired, 1, "the paced cron fire was not started");
    assert!(
        clock_held_for < std::time::Duration::from_secs(5),
        "the clock thread slept out a {} s pace for one agent, and every other agent's minute waited on it ({clock_held_for:?})",
        60 / RATE
    );
    assert!(started.elapsed() >= std::time::Duration::from_secs(u64::from(60 / RATE)), "the control failed: the fire was not paced at all, so nothing was measured");
}

#[test]
fn gate_a_cron_fire_skips_while_the_agent_is_busy_with_people() {
    let provider = FakeProvider::start(vec![Reply::text("should never run")]);
    let fixture = Fixture::new("wake-cron-capacity");
    operator_config(&fixture, &model_config(&provider));
    install_agent_with(&fixture, "capacityscout", &[], "");
    let manifest = resolute::agents::identity::install_dir(
        &resolute::storage::Layout::at(fixture.home()),
        "capacityscout",
    )
    .expect("an agent directory")
    .join(resolute::agents::identity::MANIFEST_FILE);
    let body = std::fs::read_to_string(&manifest)
        .unwrap()
        .replace(
            "type = \"event-driven\"",
            "type = \"cron\"\ncron = \"* * * * *\"",
        )
        .replace(
            "[runtime]\nmodel",
            "[runtime]\nmax_concurrent_sessions = 1\nmodel",
        );
    assert!(
        body.contains("max_concurrent_sessions = 1") && body.contains("* * * * *"),
        "the manifest was not rewritten: {body}"
    );
    std::fs::write(&manifest, &body).unwrap();
    assert!(fixture.cli(&["agent", "activate", "capacityscout"]).ok);

    let layout = resolute::storage::Layout::at(fixture.home());
    let _registry = resolute::daemon::registry::Registry::new(fixture.home(), resolute::daemon::perm::Broker::new());
    let policy = resolute::storage::perms::Policy::default();

    let talking = resolute::agents::inflight::session_opened("capacityscout");
    assert_eq!(
        resolute::agents::inflight::sessions_open("capacityscout"),
        1
    );

    let daemon_log =
        resolute::daemon::log::DaemonLog::open(&fixture.home().join("daemon.log"), false)
            .expect("no daemon log");
    let fired =
        resolute::daemon::cron::sweep(&layout, policy, &fixture.project(), Some(&daemon_log));
    assert_eq!(
        fired, 0,
        "a cron job ran while the agent was at capacity with a person"
    );
    assert!(
        provider.requests().is_empty(),
        "a cron session reached the model: {:#?}",
        provider.requests()
    );

    let log = common::reads::absent_or_read(&fixture.home().join("daemon.log"));
    assert!(
        log.contains(
            "was not woken on `* * * * *`: a cron fire arrived while the agent was at \
                      capacity"
        ),
        "the skipped cron fire was not reported in the admission point's own words: {log}"
    );
    assert!(
        !log.contains("was not woken on `* * * * *`: the agent is running"),
        "the operator was told the agent's state instead of the reason: {log}"
    );
    assert!(
        log.contains("refused") && log.contains("at capacity"),
        "the admission decision was not logged: {log}"
    );
    let told = resolute::agents::notices::take_for(&layout, "capacityscout", policy).unwrap();
    assert!(
        told.iter().any(|notice| format!("{notice:?}").contains("did not happen")),
        "a scheduled run that did not happen was told only to the daemon log, not to the operator: {told:?}"
    );

    drop(talking);
    assert_eq!(
        resolute::agents::inflight::sessions_open("capacityscout"),
        0
    );
    let _ = resolute::agents::index::record_cron_fire(
        &layout,
        "capacityscout",
        "2000-01-01T00:00:00Z",
        policy,
    );
    let fired = resolute::daemon::cron::sweep(&layout, policy, &fixture.project(), None);
    until("the scheduled turn the sweep started did not reach the model and end", || {
        provider.requests().len() == 1 && resolute::agents::inflight::sessions_open("capacityscout") == 0
    });
    assert_eq!(
        fired,
        1,
        "the job did not run once the person's session had ended: {}",
        common::reads::absent_or_read(&fixture.home().join("daemon.log"))
    );
}

#[test]
fn gate_a_wake_that_arrives_at_capacity_is_held_and_runs_when_a_session_frees() {
    let provider = FakeProvider::start(vec![Reply::text("Checked the gate.")]);
    let fixture = Fixture::new("wake-held-at-capacity");
    operator_config(&fixture, &model_config(&provider));
    install_agent_with(&fixture, "heldscout", &[], "");
    let layout = resolute::storage::Layout::at(fixture.home());
    let _registry = resolute::daemon::registry::Registry::new(fixture.home(), resolute::daemon::perm::Broker::new());
    let manifest = resolute::agents::identity::install_dir(&layout, "heldscout")
        .expect("an agent directory")
        .join(resolute::agents::identity::MANIFEST_FILE);
    let body = std::fs::read_to_string(&manifest)
        .unwrap()
        .replace("[runtime]\nmodel", "[runtime]\nmax_concurrent_sessions = 1\nmodel");
    assert!(body.contains("max_concurrent_sessions = 1"), "the manifest was not rewritten");
    std::fs::write(&manifest, &body).unwrap();
    assert!(fixture.cli(&["agent", "activate", "heldscout"]).ok);
    let agent = resolute::agents::identity::installed(&layout)
        .into_iter()
        .find(|agent| agent.name == "heldscout")
        .expect("the agent loads");
    let policy = resolute::storage::perms::Policy::default();

    let held = IN_PROCESS_HOME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let previous = std::env::var_os("RESOLUTE_HOME");
    // SAFETY: `IN_PROCESS_HOME` is held until the variable is put back below.
    unsafe { std::env::set_var("RESOLUTE_HOME", fixture.home()) };

    let talking = resolute::agents::inflight::session_opened("heldscout");
    let outcome = resolute::agents::wake::on_external_event(
        &layout,
        &fixture.project(),
        &agent,
        "front-door-camera",
        Some("motion at the gate"),
    );
    let waiting_while_busy = resolute::agents::waiting::waiting_for(&layout, "heldscout")
        .expect("the held wakes read")
        .waiting
        .len();
    resolute::daemon::cron::sweep(&layout, policy, &fixture.project(), None);
    let still_held_while_busy = resolute::agents::waiting::waiting_for(&layout, "heldscout")
        .expect("the held wakes read")
        .waiting
        .len();
    let reached_while_busy = provider.requests().len();
    let status_while_busy = fixture.cli(&["agent", "status", "heldscout"]).all();
    drop(talking);
    resolute::daemon::cron::sweep(&layout, policy, &fixture.project(), None);
    until("the held wake was not taken and run", || {
        provider.requests().len() == 1 && resolute::agents::inflight::sessions_open("heldscout") == 0
    });
    let waiting_after = resolute::agents::waiting::waiting_for(&layout, "heldscout")
        .expect("the held wakes read")
        .waiting
        .len();

    // SAFETY: the same lock is still held.
    unsafe {
        match previous {
            Some(value) => std::env::set_var("RESOLUTE_HOME", value),
            None => std::env::remove_var("RESOLUTE_HOME"),
        }
    }
    drop(held);

    let said = format!("{outcome:?}");
    assert!(said.contains("is held and runs when a session is free"), "{said}");
    assert_eq!(waiting_while_busy, 1, "the wake was not held");
    assert!(
        status_while_busy.contains("held wakes:       1 waiting for a free session"),
        "the operator cannot see the held wake: {status_while_busy}"
    );
    assert_eq!(
        still_held_while_busy, 1,
        "a tick while the agent was still at capacity took the held wake"
    );
    assert_eq!(reached_while_busy, 0, "a wake ran past the concurrent session limit");
    assert_eq!(waiting_after, 0, "the held wake was never taken");
    let body = serde_json::to_string(&provider.requests()).unwrap();
    assert!(
        body.contains("motion at the gate"),
        "the held wake ran without what woke it: {body}"
    );
}

#[test]
fn status_reports_an_unclaimable_notice_lock_and_keeps_the_notice() {
    let started = std::time::Instant::now();
    let fixture = Fixture::new("notice-status");
    install_agent(&fixture, "scout");
    let layout = resolute::storage::Layout::at(fixture.home());
    let policy = resolute::storage::perms::Policy::default();
    resolute::agents::notices::file_a_notice(&layout, "scout", "retained notice", policy).unwrap();
    let file = resolute::agents::identity::install_dir(&layout, "scout").unwrap().join(resolute::agents::notices::NOTICES_FILE);
    let lock = resolute::storage::lock::lock_file_of(&file).unwrap();
    std::fs::remove_file(&lock).unwrap();
    std::fs::create_dir(&lock).unwrap();
    let status = fixture.cli(&["agent", "status", "scout"]);
    let before = std::fs::read_to_string(&file).unwrap();
    std::fs::remove_dir(&lock).unwrap();
    let repaired = fixture.cli(&["agent", "status", "scout"]);
    let again = fixture.cli(&["agent", "status", "scout"]);
    assert!(!status.ok, "an unreadable notice was reported as a complete status");
    assert!(status.stdout.contains("cannot be opened") && status.stdout.contains("repair it"), "{}", status.all());
    assert!(!status.stdout.contains("try again"), "{}", status.all());
    assert!(status.stdout.contains(&lock.display().to_string()), "{}", status.all());
    assert!(before.contains("retained notice"));
    assert!(repaired.stdout.contains("retained notice"), "{}", repaired.all());
    assert!(!again.stdout.contains("governance:"), "{}", again.all());
    eprintln!("notice status lock refusal and repaired once-only delivery measured in {:?}", started.elapsed());
}

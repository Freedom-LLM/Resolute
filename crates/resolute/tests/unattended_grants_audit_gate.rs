mod common;

use common::{FakeProvider, Fixture, Reply, processes, reads};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn request(fixture: &Fixture, message: Value) -> Value {
    let mut stream = UnixStream::connect(fixture.home().join("resolute.sock")).expect("daemon socket");
    stream.set_read_timeout(Some(Duration::from_secs(4))).expect("read deadline");
    writeln!(stream, "{message}").expect("request written");
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).expect("daemon reply before deadline");
    serde_json::from_str(&line).unwrap_or_else(|why| panic!("{line}: {why}"))
}

fn wait_for(mut condition: impl FnMut() -> bool, seconds: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < deadline {
        if condition() { return true; }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn scheduled_work_records_its_authority_and_waits_for_an_uncovered_call() {
    for granted in [true, false] {
        let provider = FakeProvider::start(vec![
            Reply::tool("Bash", r#"{"command":"printf automation > automation-output.txt"}"#),
            Reply::text("Automation finished."),
        ]);
        let fixture = Fixture::new(if granted { "scheduled-granted" } else { "scheduled-unanswered" });
        let grant = if granted { "[[grants]]\ntool = \"Bash\"\nscope = \"write:**\"\n" } else { "" };
        fixture.write_config(&format!(
            "model_timeout_sec = 2\nmodel_max_retries = 0\n{grant}\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:{}/v1\"\n[daemon]\nmax_concurrent_sessions = 1\nshutdown_grace_secs = 0\n[dashboard]\nport = 0\n",
            provider.port
        ));
        let store = resolute::storage::automations::Automations::at(
            fixture.home().join("automations"), resolute::storage::perms::Policy::default()
        ).expect("automation store");
        let id = store.create(&resolute::storage::automations::Draft {
            name: "Scheduled write".into(), enabled: true, cron: "* * * * *".into(),
            instructions: "Write the automation output.".into(), delivery: "dashboard".into(),
            ..Default::default()
        }).expect("scheduled automation");
        println!("CONFIG granted={granted}\n{}", reads::must_read(&fixture.home().join("config.toml")));
        let daemon = processes::Owned::adopt(Command::new(common::BIN)
            .args(["daemon", "start"]).env("RESOLUTE_HOME", fixture.home())
            .current_dir(fixture.project()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
            .spawn().expect("daemon start"));
        assert!(wait_for(|| UnixStream::connect(fixture.home().join("resolute.sock")).is_ok(), 15), "{}", reads::absent_or_read(&fixture.home().join("daemon.log")));
        assert!(wait_for(|| store.runs(Some(id), 1).map(|runs| runs.into_iter().next()).expect("read run").is_some_and(|run| !run.detail.trim().is_empty()), 20), "scheduler did not record its session");
        store.set_enabled(id, false).expect("disable next firing");
        let run = store.runs(Some(id), 1).map(|runs| runs.into_iter().next()).expect("read run").expect("fired run");
        let session = run.detail.trim();
        assert!(!session.is_empty(), "{run:?}");
        let events_path = fixture.home().join("sessions").join(session).join("events.jsonl");
        assert!(wait_for(|| reads::absent_or_read(&events_path).contains("tool_call"), 15), "no tool call");
        let settled = wait_for(|| {
            if granted { reads::absent_or_read(&fixture.project().join("automation-output.txt")) == "automation"
                && reads::absent_or_read(&events_path).contains("\"type\":\"tool_result\"") }
            else { request(&fixture, json!({"type":"status", "session_id":session}))["data"]["waiting_permission"] == true }
        }, 5);
        let status = request(&fixture, json!({"type":"status", "session_id":session}));
        println!("STATUS granted={granted}: {status}");
        let events = reads::must_read(&events_path);
        println!("EVENTS granted={granted}:\n{events}");
        for command in [vec!["grants", "show"], vec!["grants", "list"], vec!["log", session]] {
            let output = fixture.cli(&command);
            println!("$ resolute {}\n{}\nexit {:?}", command.join(" "), output.all(), output.code);
        }
        println!("FILE granted={granted}: {:?}", reads::absent_or_read(&fixture.project().join("automation-output.txt")));
        if granted {
            assert!(settled && reads::must_read(&fixture.project().join("automation-output.txt")) == "automation");
            assert!(!events.contains("\"type\":\"perm_request\""), "standing authority must not ask a client");
            assert!(events.contains("granted_standing"), "standing authority must be recorded");
        } else {
            assert!(settled, "the unattended permission question was not parked: {status}");
            assert!(!fixture.project().join("automation-output.txt").exists());
            assert_eq!(provider.requests().len(),1,"the parked question kept calling the model");
            assert!(!events.contains("session_end") && !events.contains("permission_unanswered"),"a parked question ended without an answer: {events}");
            assert!(!events.contains("\"type\":\"perm_grant\""),"no operator answered yet: {events}");
            let next=request(&fixture,json!({"type":"session.start","project_path":fixture.project(),"model":"","detach":true}));
            let next_id=next["data"]["session_id"].as_str().expect("the next session was queued");
            let queued=request(&fixture,json!({"type":"status","session_id":next_id}));
            assert_eq!(queued["data"]["state"],"queued","the waiting automation released its slot: {queued}");
            let answer=fixture.cli_stdin(&["attach",common::ANSWERS_ON_STDIN,session],"n\n");
            assert!(answer.ok,"{}",answer.all());
            assert!(wait_for(||reads::absent_or_read(&events_path).contains("permission_denied"),10));
            assert!(!fixture.project().join("automation-output.txt").exists(),"the declined call ran");
            assert!(wait_for(||request(&fixture,json!({"type":"status","session_id":next_id}))["data"]["state"]!="queued",10),"the answered automation did not release its slot");
        }
        drop(daemon);
    }
}

#[test]
fn each_grant_command_names_the_authority_it_omits() {
    let fixture = Fixture::new("grant-audit");
    fixture.write_config("[[grants]]\ntool = \"Bash\"\nscope = \"write:**\"\n");
    let mut failures = Vec::new();
    for args in [["grants", "show"], ["grants", "list"]] {
        let output = fixture.cli(&args);
        let said = output.all();
        println!("$ resolute {}\n{said}\nexit {:?}", args.join(" "), output.code);
        assert!(output.ok);
        if !(said.contains("Bash") || (said.contains("standing grants") && said.contains("resolute grants show"))) { failures.push(said.clone()); }
        if args[1] == "show"
            && !said.contains("resolute grants list") { failures.push(said); }
    }
    assert!(failures.is_empty(), "grant audit omissions: {}", failures.join("\n"));
}

#[test]
fn an_unreadable_config_is_not_an_empty_grant_audit() {
    let fixture = Fixture::new("unreadable-grant-audit");
    std::fs::create_dir(fixture.home().join("config.toml")).expect("unreadable config fixture");
    let output = fixture.cli(&["grants", "show"]);
    println!("$ resolute grants show\n{}\nexit {:?}", output.all(), output.code);
    assert!(!output.ok && output.all().contains("cannot be read"), "{}", output.all());
}

#[test]
fn a_live_canary_grant_is_shown_without_any_standing_config_grant() {
    let fixture = Fixture::new("canary-without-standing-grant");
    let canary = resolute::tools::canary::state::Canary::from_value(&json!({
        "canary_id":"watcher", "name":"Watch output", "session":"s_example",
        "target_type":"file", "target":"output.txt", "granted_target":"output.txt", "interval_sec":60,
        "status":"active", "created_at":"2025-01-01T00:00:00Z"
    })).expect("valid canary fixture");
    resolute::tools::canary::state::save(&resolute::storage::Layout::at(fixture.home()), resolute::storage::perms::Policy::default(), &canary).expect("save canary");
    for configured in [false, true] {
        if configured { fixture.write_config("model_timeout_sec = 2\n"); }
        let output = fixture.cli(&["grants", "show"]);
        println!("$ resolute grants show, config present={configured}\n{}\nexit {:?}", output.all(), output.code);
        assert!(output.ok && output.all().contains("Watch output") && output.all().contains("output.txt"), "{}", output.all());
    }
}

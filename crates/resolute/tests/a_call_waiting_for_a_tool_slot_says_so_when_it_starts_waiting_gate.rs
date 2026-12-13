mod common;

use std::time::{Duration, Instant};

use common::{FakeProvider, Fixture, Reply};
use serde_json::Value;

fn log_of(fixture: &Fixture, id: &str) -> Vec<Value> {
    common::reads::must_read(&fixture.home().join("sessions").join(id).join("events.jsonl"))
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn epoch(ts: &Value) -> i64 {
    resolute::events::clock::epoch_from_iso8601(ts.as_str().unwrap_or_default()).unwrap_or_else(|| panic!("not a timestamp: {ts}"))
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "{what} did not happen in 30s");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn started(fixture: &Fixture, task: &str) -> String {
    let run = fixture.cli(&["run", "--detach", task]);
    assert!(run.ok, "the control failed: run --detach did not start:\n{}", run.all());
    run.stdout.lines().next().unwrap_or_default().to_string()
}

#[test]
fn the_queued_event_is_written_when_the_wait_starts_and_names_its_call() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\":\"cat hold.fifo\"}"),
        Reply::tool("Bash", "{\"command\":\"cat notes.txt\"}"),
        Reply::text("Slept."),
        Reply::text("Echoed."),
    ]);
    let fixture = Fixture::new("tool-slot-queued");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nmax_concurrent_tool_executions = 1\nshutdown_grace_secs = 1\n\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\n[[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n",
        provider.base_url()
    ));
    std::fs::write(fixture.project().join("notes.txt"), "a note").unwrap();
    let fifo = fixture.project().join("hold.fifo");
    let made = std::process::Command::new("mkfifo").arg(&fifo).status().expect("mkfifo runs");
    assert!(made.success(), "the control failed: no fifo to hold the slot with");
    let _daemon = fixture.start_daemon();
    let holder = started(&fixture, "hold the slot");
    wait_for("the first session's call to start", || log_of(&fixture, &holder).iter().any(|e| e["type"] == "tool_call"));
    let waiter = started(&fixture, "wait for the slot");
    wait_for("the second session's call to be logged", || log_of(&fixture, &waiter).iter().any(|e| e["type"] == "tool_call"));
    std::thread::sleep(Duration::from_millis(500));
    let during = log_of(&fixture, &waiter);
    let held_result = log_of(&fixture, &holder).iter().any(|e| e["type"] == "tool_result");
    assert!(!held_result, "the control failed: the first call finished before the second was read, so nothing waited");
    let call = during.iter().find(|e| e["type"] == "tool_call").cloned().unwrap();
    let queued: Vec<&Value> = during
        .iter()
        .filter(|e| e["type"] == "resource_limit_hit" && e["payload"]["action_taken"] == "tool_queued")
        .collect();
    assert_eq!(queued.len(), 1, "while its call waits for the one slot, the log does not say it is queued: {during:#?}");
    assert_eq!(queued[0]["payload"]["call_id"], call["payload"]["call_id"], "the queued event does not name the call that waits: {:#?}", queued[0]);

    std::thread::sleep(Duration::from_millis(2500));
    std::fs::write(&fifo, "released").unwrap();
    wait_for("both calls to finish", || {
        log_of(&fixture, &holder).iter().any(|e| e["type"] == "tool_result") && log_of(&fixture, &waiter).iter().any(|e| e["type"] == "tool_result")
    });
    let first_done = log_of(&fixture, &holder).into_iter().find(|e| e["type"] == "tool_result").unwrap();
    println!(
        "queued at {}, the holder's result at {}, {} s apart",
        queued[0]["ts"],
        first_done["ts"],
        epoch(&first_done["ts"]) - epoch(&queued[0]["ts"])
    );
    assert!(
        epoch(&first_done["ts"]) - epoch(&queued[0]["ts"]) >= 2,
        "the queued event's time is not the start of the wait, which lasted until the holder's call was released 2.5 s later: {:#?} {:#?}",
        queued[0],
        first_done
    );
}

#[test]
fn a_session_killed_while_its_call_waits_for_a_slot_does_not_run_that_call() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", "{\"command\":\"cat hold.fifo\"}"),
        Reply::tool("Bash", "{\"command\":\"echo ran > ran-after-kill.txt\"}"),
        Reply::text("Released."),
        Reply::text("Should not be asked."),
    ]);
    let fixture = Fixture::new("tool-slot-kill");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nmax_concurrent_tool_executions = 1\nshutdown_grace_secs = 1\n\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\n[[grants]]\ntool = \"Bash\"\nscope = \"evidence:./**\"\n",
        provider.base_url()
    ));
    let fifo = fixture.project().join("hold.fifo");
    assert!(std::process::Command::new("mkfifo").arg(&fifo).status().expect("mkfifo runs").success());
    let _daemon = fixture.start_daemon();
    let holder = started(&fixture, "hold the slot");
    wait_for("the first session's call to start", || log_of(&fixture, &holder).iter().any(|e| e["type"] == "tool_call"));
    let waiter = started(&fixture, "wait for the slot");
    wait_for("the second call to queue", || log_of(&fixture, &waiter).iter().any(|e| e["type"] == "resource_limit_hit"));

    let asked = Instant::now();
    let killed = fixture.cli(&["kill", &waiter]);
    let took = asked.elapsed();
    println!("kill answered in {took:?}: {}", killed.all());
    assert!(
        killed.ok && took < Duration::from_secs(5),
        "`resolute kill` could not stop a session whose call was waiting for a tool slot (answered in {took:?}): {}",
        killed.all()
    );
    wait_for("the killed session to end", || log_of(&fixture, &waiter).iter().any(|e| e["type"] == "session_end"));
    println!("the killed session ended {:?} after the kill was asked", asked.elapsed());
    std::fs::write(&fifo, "released").unwrap();
    wait_for("the holder to finish", || log_of(&fixture, &holder).iter().any(|e| e["type"] == "tool_result"));
    std::thread::sleep(Duration::from_millis(1500));
    assert!(
        !fixture.project().join("ran-after-kill.txt").exists(),
        "a call whose session was killed while it waited for a slot ran anyway once the slot freed: {:#?}",
        log_of(&fixture, &waiter).iter().map(|e| format!("{} {}", e["type"], e["payload"])).collect::<Vec<_>>()
    );
}

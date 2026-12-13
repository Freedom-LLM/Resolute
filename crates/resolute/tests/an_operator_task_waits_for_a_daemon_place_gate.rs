mod common;
use common::{FakeProvider, Fixture, Reply};

fn exercise(ceiling: usize) {
    let provider = FakeProvider::start(vec![Reply::text("Sources reviewed.")]);
    let fixture = Fixture::new(&format!("operator-task-daemon-cap-{ceiling}"));
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[daemon]\nmax_concurrent_sessions = {ceiling}\nshutdown_grace_secs = 1\n", provider.base_url()));
    let package = fixture.root.join("worker-package");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("resolute.toml"), "[agent]\nname = \"worker\"\nversion = \"1.0.0\"\nsummary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"researcher\"\npersona = \"Validate sources.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n").unwrap();
    let installed = fixture.cli(&["agent", "install", package.to_str().unwrap()]);
    assert!(installed.ok, "{}", installed.all());
    let _daemon = fixture.start_daemon();
    let activated = fixture.cli(&["agent", "activate", "worker"]);
    assert!(activated.ok, "{}", activated.all());
    let live = fixture.cli(&["run", "--detach", "--no-setup"]);
    assert!(live.ok, "{}", live.all());
    let session = live.stdout.split_whitespace().find(|word| word.starts_with("s_")).unwrap().to_owned();
    let assigned = fixture.cli(&["task", "assign", "worker", "Review sources"]);
    if ceiling == 2 { assert!(assigned.ok, "{}", assigned.all()); }
    let layout = resolute::storage::Layout::at(fixture.home());
    let index = layout.tasks().join(resolute::agents::tasks::INDEX_FILE);
    let reading = resolute::agents::tasks::try_load(&index).unwrap();
    assert_eq!(reading.len(), 1);
    assert_eq!(reading[0].assigner, resolute::agents::team::OPERATOR);
    if ceiling == 1 {
        assert!(provider.requests().is_empty(), "a second session reached the model past the daemon ceiling: {}", assigned.all());
        assert!(!assigned.ok, "a held task was reported as already worked: {}", assigned.all());
        assert!(!assigned.all().contains("Do it once"), "a held task was prescribed a duplicate manual retry: {}", assigned.all());
        let held = resolute::agents::waiting::waiting_for(&layout, "worker").unwrap();
        assert_eq!(held.waiting.len(), 1, "operator task was not held: {}", assigned.all());
        assert!(assigned.all().contains("max_concurrent_sessions") && assigned.all().contains("held"), "{}", assigned.all());
        assert!(reading[0].completed_ts.is_none());
        let worker = resolute::agents::identity::installed(&layout).into_iter().find(|agent| agent.name == "worker").unwrap();
        let replayed = resolute::agents::wake::wake_one_waiting(&layout, &worker);
        assert!(matches!(replayed, Some(resolute::agents::wake::Outcome::Refused { .. })), "a held replay ran while the daemon remained full: {replayed:?}");
        assert!(provider.requests().is_empty());
        assert_eq!(resolute::agents::waiting::waiting_for(&layout, "worker").unwrap().waiting, held.waiting, "a full-daemon replay duplicated or lost the held task");
        assert_eq!(fixture.events().iter().filter(|event| event["type"] == "session_start" && event["payload"]["wake_reason"] == "task_assigned").count(), 0);
    } else {
        assert_eq!(provider.requests().len(), 1, "the free-slot control did not work: {}", assigned.all());
        assert_eq!(reading[0].success, Some(true));
    }
    let ended = fixture.cli(&["end", &session]);
    assert!(ended.ok, "{}", ended.all());
    let began = std::time::Instant::now();
    loop {
        let records = resolute::agents::tasks::try_load(&index).unwrap();
        if records[0].success == Some(true) { break; }
        assert!(began.elapsed() < std::time::Duration::from_secs(30), "held task did not complete after a daemon place freed: {records:?}");
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    assert_eq!(provider.requests().len(), 1, "the held task ran more than once");
    assert!(resolute::agents::waiting::waiting_for(&layout, "worker").unwrap().waiting.is_empty());
    fixture.stop_daemon();
    println!("daemon ceiling {ceiling}: one interactive session, operator task, one completion, measured in {:?}", began.elapsed());
}

#[test]
fn an_operator_task_waits_for_a_daemon_place() { exercise(1); }

#[test]
fn an_operator_task_starts_when_the_daemon_has_a_place() { exercise(2); }

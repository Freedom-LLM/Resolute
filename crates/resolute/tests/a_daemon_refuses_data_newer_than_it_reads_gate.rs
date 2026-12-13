mod common;

use common::Fixture;
use std::process::{Command, Stdio};

fn start_held(fixture: &Fixture) -> (Option<i32>, String, Option<common::processes::Owned>) {
    let mut held = common::processes::Owned::adopt(
        Command::new(common::BIN)
            .args(["daemon", "start"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the daemon did not start"),
    );
    let socket = fixture.home().join("resolute.sock");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        if let Some(status) = held.try_wait().unwrap() {
            let log = common::reads::absent_or_read(&fixture.home().join("daemon.log"));
            return (status.code(), log, None);
        }
        if std::os::unix::net::UnixStream::connect(&socket).is_ok() {
            let log = common::reads::absent_or_read(&fixture.home().join("daemon.log"));
            return (None, log, Some(held));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("the daemon neither opened its socket nor exited within 20s");
}

fn configured(tag: &str) -> Fixture {
    let fixture = Fixture::new(tag);
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    fixture
}

#[test]
fn a_session_log_newer_than_this_binary_is_held_out_and_every_other_session_is_served() {
    let fixture = configured("too-new-log");
    let layout = resolute::storage::Layout::at(fixture.home());
    let readable = resolute::session::live::LiveSession::start(&layout, resolute::storage::perms::Policy::default(), 4096, &fixture.project().display().to_string(), "test/model", Default::default(), None, None, None, None).unwrap();
    let readable_id = readable.id().to_string();
    drop(readable);
    let newer = fixture.home().join("sessions").join("s_0123456789abcdef");
    std::fs::create_dir_all(&newer).unwrap();
    std::fs::write(
        newer.join("meta.json"),
        r#"{"session_id":"s_0123456789abcdef","state":"detached","project_path":"/p","model_id":"m","last_seq":3,"log_version":2}"#,
    )
    .unwrap();
    let (code, log, daemon) = start_held(&fixture);
    let serving = daemon.is_some();
    assert_daemon_serves(&fixture);
    assert!(serving, "one session in a newer log format kept the daemon from starting (exit {code:?}):\n{log}");
    let status = call_daemon(&fixture, serde_json::json!({"type":"status", "session_id":readable_id}));
    assert_eq!(status["type"], "reply", "the readable session was not served by the live daemon: {status}");
    let listed = fixture.cli(&["sessions", "--all"]);
    let resumed = fixture.cli(&["resume", "s_0123456789abcdef"]);
    println!("{log}\n{}\n{}", listed.all(), resumed.all());
    assert!(
        log.contains("s_0123456789abcdef (v2)") && log.contains("held out"),
        "the daemon log does not name the session it held out and the format that wrote it:\n{log}"
    );
    assert!(listed.all().contains(&readable_id), "the session this binary reads was not served: {}", listed.all());
    assert!(!resumed.ok && resumed.all().contains("newer than this binary"), "the held-out session was opened, or refused without saying why: {}", resumed.all());
    assert_daemon_serves(&fixture);
}

#[test]
fn a_prompt_library_newer_than_this_binary_is_held_out_and_the_rest_is_served() {
    let fixture = configured("too-new-prompts");
    let dir = fixture.home().join("prompts");
    std::fs::create_dir_all(&dir).unwrap();
    let db = rusqlite::Connection::open(dir.join(resolute::storage::stores::PROMPTS_FILE)).unwrap();
    db.execute_batch("CREATE TABLE schema_version (version INTEGER NOT NULL); INSERT INTO schema_version (version) VALUES (3);")
        .unwrap();
    drop(db);
    let (code, log, daemon) = start_held(&fixture);
    let serving = daemon.is_some();
    assert!(serving, "a prompt library newer than this binary kept the daemon from starting (exit {code:?}):\n{log}");
    assert!(
        log.contains("Prompt library schema v3 is newer than this binary supports (v2)") && log.contains("started without the prompt library"),
        "the start does not say the prompt library is held out and why:\n{log}"
    );
    let automations = fixture.cli(&["automations", "list"]);
    assert!(automations.ok, "the control failed: the automations a newer prompt library does not touch were not served: {}", automations.all());
}

#[test]
fn an_automations_or_schedule_store_newer_than_this_binary_is_held_out_and_the_rest_is_served() {
    for (store, file, label, feature) in [
        ("automations", resolute::storage::stores::AUTOMATIONS_FILE, "Automation store", "automations"),
        ("schedule", resolute::storage::stores::SCHEDULE_FILE, "Schedule store", "the calendar and its reminders"),
    ] {
        let fixture = configured(&format!("too-new-{store}"));
        let dir = fixture.home().join(store);
        std::fs::create_dir_all(&dir).unwrap();
        let db = rusqlite::Connection::open(dir.join(file)).unwrap();
        db.execute_batch("CREATE TABLE schema_version (version INTEGER NOT NULL); INSERT INTO schema_version (version) VALUES (99);")
            .unwrap();
        drop(db);
        let (code, log, daemon) = start_held(&fixture);
        let serving = daemon.is_some();
        assert!(serving, "a {store} store newer than this binary kept the daemon from starting (exit {code:?}):\n{log}");
        assert!(
            log.contains(&format!("{label} schema v99 is newer than this binary supports")) && log.contains(&format!("started without {feature}")),
            "the start does not say the {store} store is held out and why:\n{log}"
        );
        let listed = fixture.cli(&["sessions", "--all"]);
        assert!(listed.ok, "the control failed: sessions were not served beside a held-out {store} store: {}", listed.all());
        if store == "automations" {
            let refused = fixture.cli(&["automations", "list"]);
            assert!(
                !refused.ok && refused.all().contains("schema v99 is newer than this binary supports"),
                "automations over a store this binary cannot read were not refused with the version that wrote it: {}",
                refused.all()
            );
        }
    }
}

#[test]
fn a_held_out_automation_store_is_said_once_and_stays_in_the_daemon_status() {
    let fixture = configured("too-new-automations-once");
    let dir = fixture.home().join("automations");
    std::fs::create_dir_all(&dir).unwrap();
    let db = rusqlite::Connection::open(dir.join(resolute::storage::stores::AUTOMATIONS_FILE)).unwrap();
    db.execute_batch("CREATE TABLE schema_version (version INTEGER NOT NULL); INSERT INTO schema_version (version) VALUES (99);")
        .unwrap();
    drop(db);
    let (code, log, daemon) = start_held(&fixture);
    assert!(daemon.is_some(), "the control failed: the daemon did not start (exit {code:?}):\n{log}");
    let named = |log: &str| log.lines().filter(|line| line.contains("Automation store schema v99")).count();
    assert!(named(&log) >= 1, "the control failed: start did not say it held the automation store out:\n{log}");
    std::thread::sleep(std::time::Duration::from_secs(25));
    let status = fixture.cli(&["daemon", "status"]);
    std::fs::remove_file(dir.join(resolute::storage::stores::AUTOMATIONS_FILE)).unwrap();
    let recovered = fixture.cli(&["daemon", "status"]);
    let log = common::reads::absent_or_read(&fixture.home().join("daemon.log"));
    drop(daemon);
    assert_eq!(named(&log), 1, "the held-out automation store was said more than once from start through the scheduler's ticks:\n{log}");
    assert!(
        status.all().contains("held out: ") && status.all().contains("Automation store schema v99"),
        "`daemon status` does not show the store the daemon holds out: {}",
        status.all()
    );
    assert!(
        recovered.ok && !recovered.all().contains("Automation store"),
        "`daemon status` still shows a store held out after it no longer is: {}",
        recovered.all()
    );
}

#[test]
fn a_held_out_schedule_is_said_once_from_start_through_the_sweeps() {
    let fixture = configured("too-new-schedule-once");
    let dir = fixture.home().join("schedule");
    std::fs::create_dir_all(&dir).unwrap();
    let db = rusqlite::Connection::open(dir.join(resolute::storage::stores::SCHEDULE_FILE)).unwrap();
    db.execute_batch("CREATE TABLE schema_version (version INTEGER NOT NULL); INSERT INTO schema_version (version) VALUES (99);")
        .unwrap();
    drop(db);
    let (code, log, daemon) = start_held(&fixture);
    assert!(daemon.is_some(), "the control failed: the daemon did not start (exit {code:?}):\n{log}");
    let named = |log: &str| log.lines().filter(|line| line.contains("Schedule store schema v99")).count();
    assert!(named(&log) >= 1, "the control failed: start did not say it held the schedule out:\n{log}");
    std::thread::sleep(std::time::Duration::from_secs(25));
    let log = common::reads::absent_or_read(&fixture.home().join("daemon.log"));
    drop(daemon);
    assert_eq!(named(&log), 1, "the held-out schedule was said more than once from start through the sweeps:\n{log}");
}

#[test]
fn a_store_only_its_opener_refuses_stays_in_the_daemon_status_until_it_opens() {
    let fixture = configured("old-automations-held");
    let dir = fixture.home().join("automations");
    std::fs::create_dir_all(&dir).unwrap();
    let db = rusqlite::Connection::open(dir.join(resolute::storage::stores::AUTOMATIONS_FILE)).unwrap();
    db.execute_batch("CREATE TABLE schema_version (version INTEGER NOT NULL); INSERT INTO schema_version (version) VALUES (1);")
        .unwrap();
    drop(db);
    let (code, log, daemon) = start_held(&fixture);
    assert!(daemon.is_some(), "the control failed: the daemon did not start (exit {code:?}):\n{log}");
    assert!(log.contains("started without automations"), "the control failed: start did not hold the old automation store out:\n{log}");
    let held = fixture.cli(&["daemon", "status"]);
    std::fs::remove_file(dir.join(resolute::storage::stores::AUTOMATIONS_FILE)).unwrap();
    let opens = fixture.cli(&["daemon", "status"]);
    drop(daemon);
    assert!(
        held.all().contains("held out: ") && held.all().contains("started without automations, and it is refused until this is fixed"),
        "`daemon status` does not show a store the daemon held out at start because a read-only look cannot see why: {}",
        held.all()
    );
    assert!(
        opens.ok && !opens.all().contains("started without automations"),
        "`daemon status` still shows a store held out after it opens: {}",
        opens.all()
    );
}

#[test]
fn a_backup_plan_the_configuration_takes_and_the_plan_refuses_is_said_once() {
    let fixture = Fixture::new("backup-plan-once");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n[backup]\nenabled = true\ntime = \"25:99\"\ndays = [\"every\"]\nfolder = \"/nowhere/backups\"\n");
    let (code, log, daemon) = start_held(&fixture);
    assert!(daemon.is_some(), "the control failed: the daemon did not start (exit {code:?}):\n{log}");
    let said = |log: &str| log.lines().filter(|line| line.contains("backup: Backup time requires HH:MM")).count();
    let first_said = std::time::Instant::now() + std::time::Duration::from_secs(40);
    while said(&common::reads::absent_or_read(&fixture.home().join("daemon.log"))) == 0 {
        assert!(std::time::Instant::now() < first_said, "the control failed: the backup tick never read the plan:\n{}", common::reads::absent_or_read(&fixture.home().join("daemon.log")));
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    std::thread::sleep(std::time::Duration::from_secs(25));
    let log = common::reads::absent_or_read(&fixture.home().join("daemon.log"));
    drop(daemon);
    assert_eq!(said(&log), 1, "a backup plan the configuration took and the plan refused was reported again on every tick:\n{log}");
}

#[test]
fn control_a_home_this_binary_reads_starts() {
    let fixture = configured("readable-home");
    let (_, log, daemon) = start_held(&fixture);
    let serving = daemon.is_some();
    assert_daemon_serves(&fixture);
    assert!(serving, "a home with nothing newer than this binary did not start:\n{log}");
}

#[test]
fn a_damaged_session_does_not_stop_other_sessions_from_starting() {
    let fixture = configured("damaged-session-isolation");
    let dir = fixture.home().join("sessions/s_damaged");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("meta.json"), "{broken").unwrap();
    let (_, log, daemon) = start_held(&fixture);
    let serving = daemon.is_some();
    assert_daemon_serves(&fixture);
    assert!(serving, "one damaged session stopped the daemon: {log}");
    let listed = fixture.cli(&["sessions"]);
    assert!(listed.all().contains("s_damaged"), "{}", listed.all());
    assert_daemon_serves(&fixture);
}

fn assert_daemon_serves(fixture: &Fixture) {
    let reply = call_daemon(fixture, serde_json::json!({"type":"daemon.status"}));
    assert_eq!(reply["type"], "reply", "the fixture daemon did not serve its caller: {reply}");
}

fn call_daemon(fixture: &Fixture, message: serde_json::Value) -> serde_json::Value {
    use std::io::{BufRead, Write};
    let mut wire = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).unwrap();
    wire.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
    writeln!(wire, "{message}").unwrap();
    let mut reader = std::io::BufReader::new(wire);
    loop {
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0, "the daemon closed before replying");
        let value: serde_json::Value = serde_json::from_str(&line).unwrap();
        if matches!(value["type"].as_str(), Some("reply" | "error")) { return value; }
    }
}

#[test]
fn a_compatible_newer_session_is_served_and_resumed_by_the_daemon() {
    let fixture = configured("compatible-session-daemon");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\napi_key = \"test-key\"\n");
    let layout = resolute::storage::Layout::at(fixture.home());
    let mut session = resolute::session::live::LiveSession::start(&layout, Default::default(), 4096, fixture.project().to_str().unwrap(), "test/model", serde_json::Map::new(), None, None, None, None).unwrap();
    session.transition(resolute::session::state::State::Running, resolute::session::state::Reason::OperatorInitiated).unwrap();
    session.detach(resolute::session::state::Reason::OperatorInitiated).unwrap();
    let id = session.id().to_string();
    drop(session);
    let mut meta: serde_json::Value = serde_json::from_slice(&std::fs::read(layout.session_meta(&id)).unwrap()).unwrap();
    meta["log_version"] = serde_json::json!(resolute::session::SESSION_LOG_VERSION + 1);
    meta["min_reader"] = serde_json::json!(resolute::session::SESSION_LOG_VERSION);
    std::fs::write(layout.session_meta(&id), meta.to_string()).unwrap();
    let mut daemon = common::processes::Owned::adopt(Command::new(common::BIN).args(["daemon", "start"]).current_dir(fixture.project()).env("RESOLUTE_HOME", fixture.home()).env("NO_COLOR", "1").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        assert!(daemon.try_wait().unwrap().is_none(), "the daemon refused a compatible newer session: {}", common::reads::absent_or_read(&layout.daemon_log()));
        if std::os::unix::net::UnixStream::connect(layout.socket()).is_ok() { break; }
        assert!(std::time::Instant::now() < deadline, "the compatible session's daemon did not serve");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let log = common::reads::absent_or_read(&layout.daemon_log());
    assert!(!log.contains(&id) || !log.contains("held out"), "a compatible session was reported as held out: {log}");
    let status = call_daemon(&fixture, serde_json::json!({"type":"status", "session_id":id}));
    assert_eq!(status["type"], "reply", "compatible status refused: {status}");
    let resumed = call_daemon(&fixture, serde_json::json!({"type":"session.start", "resume":id, "project_path":fixture.project(), "model":"test/model", "detach":true}));
    assert_eq!(resumed["type"], "reply", "compatible resume refused: {resumed}");
    assert_eq!(resumed["data"]["session_id"], id, "{resumed}");
    let after: serde_json::Value = serde_json::from_slice(&std::fs::read(layout.session_meta(&id)).unwrap()).unwrap();
    assert_eq!(after["log_version"], resolute::session::SESSION_LOG_VERSION + 1);
    assert_eq!(after["min_reader"], resolute::session::SESSION_LOG_VERSION);
    fixture.stop_daemon();
    daemon.wait().unwrap();
}

#[test]
fn a_session_with_an_unknown_reader_floor_is_held_out_while_the_daemon_serves() {
    let fixture = configured("unknown-session-reader");
    let dir = fixture.home().join("sessions/s_future");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("meta.json"), serde_json::json!({"session_id":"s_future", "state":"completed", "project_path":fixture.project(), "model_id":"test/model", "last_seq":0, "log_version":9, "min_reader":resolute::session::SESSION_LOG_VERSION + 1}).to_string()).unwrap();
    let (code, log, daemon) = start_held(&fixture);
    let serving = daemon.is_some();
    assert_daemon_serves(&fixture);
    assert!(serving, "an unknown session reader floor stopped the daemon (exit {code:?}): {log}");
    assert!(log.contains("s_future (v9)") && log.contains("held out"), "{log}");
    let resumed = fixture.cli(&["resume", "s_future"]);
    assert!(!resumed.ok && resumed.all().contains("newer than this binary") && resumed.all().contains("v9"), "{}", resumed.all());
    assert_daemon_serves(&fixture);
}

#[test]
fn a_completed_compatible_newer_session_is_ended_rather_than_held_out() {
    let fixture = configured("compatible-completed-session");
    let dir = fixture.home().join("sessions/s_future");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("meta.json"), serde_json::json!({"session_id":"s_future", "state":"completed", "project_path":fixture.project(), "model_id":"test/model", "last_seq":0, "log_version":9, "min_reader":1}).to_string()).unwrap();
    let (_, log, held) = start_held(&fixture);
    assert!(held.is_some(), "{log}");
    let reply = call_daemon(&fixture, serde_json::json!({"type":"session.start", "resume":"s_future", "project_path":fixture.project(), "model":"test/model", "detach":true}));
    let text = reply.to_string();
    assert!(text.contains("has already ended") && !text.contains("held out"), "{text}");
}

#[test]
fn compatible_newer_stores_are_served_and_unknown_readers_are_held_out() {
    use resolute::storage::{stores::{Store, Roots}, perms::Policy};
    for (store, file, writer, label) in [
        (Store::Schedule, resolute::storage::stores::SCHEDULE_FILE, resolute::storage::schedule::SCHEMA_VERSION, "Schedule store"),
        (Store::Automations, resolute::storage::stores::AUTOMATIONS_FILE, resolute::storage::automations::SCHEMA_VERSION, "Automation store"),
        (Store::Prompts, resolute::storage::stores::PROMPTS_FILE, resolute::storage::prompts::SCHEMA_VERSION, "Prompt library"),
    ] {
        let fixture = configured("store-reader-floor");
        let layout = resolute::storage::Layout::at(fixture.home());
        let roots = Roots::under_home(&layout);
        let root = roots.get(store);
        match store {
            Store::Schedule => { resolute::storage::schedule::Schedule::at(root, Policy::default()).unwrap(); }
            Store::Automations => { resolute::storage::automations::Automations::at(root, Policy::default()).unwrap(); }
            Store::Prompts => { resolute::storage::prompts::Library::open_at(&root.join(file), Policy::default()).unwrap(); }
            _ => unreachable!(),
        }
        let db = rusqlite::Connection::open(root.join(file)).unwrap();
        db.execute("UPDATE schema_version SET version = ?1, min_reader = ?2", rusqlite::params![writer + 1, writer]).unwrap();
        drop(db);
        assert!(resolute::daemon::stores_that_do_not_read(&roots).is_empty(), "a compatible store was marked held out");
        assert!(resolute::daemon::stores_held_out(&layout, &roots, Policy::default()).is_empty());
        let (_, log, held) = start_held(&fixture);
        assert!(held.is_some(), "{log}");
        assert!(!log.contains("started without"), "{log}");
        let status = fixture.cli(&["daemon", "status"]);
        assert!(status.ok && !status.all().contains("held out:"), "{}", status.all());
        fixture.stop_daemon();
        held.unwrap().wait().unwrap();
        let db = rusqlite::Connection::open(root.join(file)).unwrap();
        db.execute("UPDATE schema_version SET version = ?1, min_reader = ?1", [writer + 1]).unwrap();
        drop(db);
        assert!(!resolute::daemon::stores_held_out(&layout, &roots, Policy::default()).is_empty(), "an unknown store floor opened: {label}");
        assert!(resolute::daemon::stores_that_do_not_read(&roots).iter().any(|why| why.contains(label)));
        let (_, log, held) = start_held(&fixture);
        assert!(held.is_some() && log.contains("started without"), "{log}");
        let status = fixture.cli(&["daemon", "status"]);
        assert!(status.ok && status.all().contains("held out:"), "{}", status.all());
        fixture.stop_daemon();
        drop(held);
    }
}

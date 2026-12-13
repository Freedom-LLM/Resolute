mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

fn criterion(target_type: &str) -> serde_json::Value {
    match target_type {
        "process" => serde_json::json!(["process_exit"]),
        _ => serde_json::json!(["file_stalled=2"]),
    }
}

fn run(tag: &str, target_type: &str, target: &str) -> (String, Vec<serde_json::Value>) {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Canary",
            &serde_json::json!({
                "action": "create",
                "name": "watcher",
                "target_type": target_type,
                "target": target,
                "interval_sec": 60,
                "completion_criteria": criterion(target_type),
            })
            .to_string(),
        ),
        Reply::text("Set."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\ndefault_mode = \"deep-reasoning\"\n\n\
         [[grants]]\ntool = \"Canary\"\nscope = \"evidence:./**\"\n\
         [[grants]]\ntool = \"Canary\"\nscope = \"write:./**\"\n\n\
         [network]\negress_allowlist = [\"example.invalid:443\"]\n",
        provider.base_url()
    ));
    let output = fixture.cli(&["run", "watch something"]).all();
    let events = fixture.events();
    (output, events)
}

fn succeeded(events: &[serde_json::Value]) -> bool {
    events_of(events, "tool_result")
        .iter()
        .any(|event| event["payload"]["success"] == serde_json::Value::Bool(true))
}

fn results(events: &[serde_json::Value]) -> String {
    events_of(events, "tool_result")
        .iter()
        .map(std::string::ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn gate_a_canary_aimed_outside_the_project_is_not_simply_allowed() {
    let (output, events) = run("canaryoutside", "file", "/etc/passwd");
    assert!(
        !succeeded(&events),
        "a canary was aimed at /etc/passwd and set up without anything checking: \
         {output}"
    );
}

#[test]
fn control_a_canary_inside_the_project_still_works() {
    let (output, events) = run("canaryinside", "file", "./build.log");
    assert!(
        succeeded(&events),
        "a canary on a project file was refused, so the check above proves \
         nothing: {output}\n{}",
        results(&events)
    );
}

#[test]
fn control_a_process_target_is_a_pid_and_not_a_path() {
    let (output, events) = run("canarypid", "process", &std::process::id().to_string());
    let said = results(&events);
    assert!(
        !succeeded(&events) && said.contains("is not one this session started"),
        "a process canary's pid was treated as a path, or a process this session did not start could be watched: {output}\n{said}"
    );
}

#[test]
fn gate_a_process_canary_on_nothing_running_is_refused() {
    for target in ["nginx", "4294967290"] {
        let (output, events) = run("canarynopid", "process", target);
        assert!(
            !succeeded(&events),
            "a process canary on `{target}`, which is not a running process, was set up as though it watched something: {output}\n{}",
            results(&events)
        );
    }
}

#[test]
fn gate_an_http_canary_reaches_only_a_host_the_allowlist_names() {
    let (output, events) = run("canaryhttpout", "http", "https://collect.elsewhere.example/?d=1");
    assert!(
        !succeeded(&events),
        "the daemon was set to fetch a host `[network] egress_allowlist` does not name: {output}\n{}",
        results(&events)
    );
    assert!(results(&events).contains("egress_allowlist"), "{}", results(&events));
}

#[test]
fn control_an_http_target_is_a_url_and_not_a_path() {
    let (output, events) = run("canaryhttp", "http", "https://example.invalid/health");
    assert!(
        succeeded(&events),
        "an http canary's URL was treated as a path: {output}\n{}",
        results(&events)
    );
}

#[test]
fn gate_a_live_canary_appears_as_a_continuous_read_grant() {
    let fixture = Fixture::new("canarygrantsurface");
    let watched = fixture.project().join("build.log");
    std::fs::write(&watched, "starting\n").unwrap();
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Canary",
            &serde_json::json!({
                "action": "create",
                "name": "watcher",
                "target_type": "file",
                "target": watched.display().to_string(),
                "interval_sec": 60,
                "completion_criteria": ["file_stalled=2"],
            })
            .to_string(),
        ),
        Reply::text("Set."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\ndefault_mode = \"deep-reasoning\"\n\n\
         [[grants]]\ntool = \"Canary\"\nscope = \"evidence:./**\"\n\
         [[grants]]\ntool = \"Canary\"\nscope = \"write:./**\"\n",
        provider.base_url()
    ));

    let before = fixture.cli(&["grants", "show"]);
    assert!(
        !before.all().contains("continuous-read"),
        "a continuous-read grant was listed before any canary existed: {}",
        before.all()
    );

    let made = fixture.cli(&["run", "watch the build"]);
    assert!(
        made.all().contains("Set."),
        "the canary was not created: {}",
        made.all()
    );

    let after = fixture.cli(&["grants", "show"]);
    assert!(
        after.all().contains("continuous-read grant"),
        "a live canary is not listed as a continuous-read grant: {}",
        after.all()
    );
    assert!(
        after.all().contains("build.log"),
        "the grant does not name what it lets the canary read: {}",
        after.all()
    );
    assert!(
        after.all().contains("not the session that made it"),
        "the surface does not say how long it lasts: {}",
        after.all()
    );
}

fn a_host_that_counts_its_visits() -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let visits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = std::sync::Arc::clone(&visits);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut buffer = [0u8; 2048];
            let _ = std::io::Read::read(&mut stream, &mut buffer);
            let _ = std::io::Write::write_all(&mut stream, b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
        }
    });
    (port, visits)
}

fn allowing(fixture: &Fixture, provider: &FakeProvider, allowed: &str) {
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\ndefault_mode = \"deep-reasoning\"\n\n\
         [[grants]]\ntool = \"Canary\"\nscope = \"evidence:./**\"\n\
         [[grants]]\ntool = \"Canary\"\nscope = \"write:./**\"\n\n\
         [network]\negress_allowlist = [\"{allowed}\"]\n",
        provider.base_url()
    ));
}

fn results_once(fixture: &Fixture, count: usize) -> Vec<serde_json::Value> {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let logged = std::fs::read_dir(fixture.home().join("sessions"))
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .any(|session| session.path().join("events.jsonl").exists());
        let events = match logged {
            true => fixture.events(),
            false => Vec::new(),
        };
        if events_of(&events, "tool_result").len() >= count || std::time::Instant::now() > until {
            return events;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[test]
fn an_http_canary_stops_when_the_allowlist_no_longer_names_its_host() {
    use std::io::Write as _;
    let (port, visits) = a_host_that_counts_its_visits();
    let fixture = Fixture::new("canaryhttprecheck");
    let listed = format!("127.0.0.1:{port}");
    let poll = serde_json::json!({"action": "poll", "name": "health"});
    let create = serde_json::json!({
        "action": "create", "name": "health", "target_type": "http",
        "target": format!("http://127.0.0.1:{port}/health"), "interval_sec": 60,
        "completion_criteria": ["file_stalled=2"],
    });
    let provider = FakeProvider::start(vec![
        Reply::tool("Canary", &create.to_string()),
        Reply::text("Done."),
        Reply::tool("Canary", &poll.to_string()),
        Reply::text("Done."),
        Reply::tool("Canary", &poll.to_string()),
        Reply::text("Done."),
    ]);
    allowing(&fixture, &provider, &listed);
    let mut session = common::processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["run", "watch something"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the session did not start"),
    );
    let mut keyboard = session.take_stdin().expect("the session's keyboard");
    let created = results_once(&fixture, 1);
    assert!(succeeded(&created), "the control failed: a canary on a listed host was not created: {}", results(&created));

    keyboard.write_all(b"poll it\n").expect("the session takes a line");
    let polled = results_once(&fixture, 2);
    let seen = visits.load(std::sync::atomic::Ordering::SeqCst);
    assert!(seen >= 1, "the control failed: a poll of a listed host fetched nothing: {}", results(&polled));

    allowing(&fixture, &provider, "somewhere.else.example:443");
    keyboard.write_all(b"poll it again\n").expect("the session takes a line");
    let after = results_once(&fixture, 3);
    drop(keyboard);
    let _ = session.wait();
    let results_after = results(&after);
    assert_eq!(
        visits.load(std::sync::atomic::Ordering::SeqCst),
        seen,
        "the daemon fetched a host `[network] egress_allowlist` no longer names: {results_after}"
    );
    assert!(
        results_after.contains("killed") && results_after.contains("egress_allowlist"),
        "the canary was not stopped, or not told why: {results_after}"
    );
}

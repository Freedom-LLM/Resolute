mod common;

use common::Fixture;
use std::time::Duration;

#[test]
fn an_unconfigured_tool_has_no_hard_deadline() {
    let fixture = Fixture::new("default-tool-notice");
    assert_eq!(resolute::sandbox::kill::tool_timeout_in(&fixture.project(), "Bash", None), Duration::ZERO);
    assert_eq!(resolute::sandbox::kill::tool_timeout_in(&fixture.project(), "Scan", None), Duration::ZERO);
    assert_eq!(resolute::sandbox::kill::tool_timeout_in(&fixture.project(), "Bash", Some(2)), Duration::from_secs(2));
}

#[test]
fn the_one_exception_an_unset_web_total_is_a_hard_deadline_because_a_turn_that_never_ends_is_bounded() {
    assert_eq!(
        resolute::tools::web::WEB_TOTAL,
        Duration::from_secs(120),
        "an unset `web.timeout_secs` is the one unset call limit that is a hard deadline and not a notice: a page that trickles a byte inside every idle window would otherwise hold the turn with no end (order 4, a turn that never ends is bounded and told)"
    );
}

#[test]
fn unconfigured_container_and_migration_waits_have_no_hard_deadline() {
    assert_eq!(resolute::config::limits::container_build_timeout_secs(None), 0);
    assert_eq!(resolute::config::limits::container_action_timeout_secs(None), 0);
    assert_eq!(resolute::cli::team_cmd::migration_timeout(None), Duration::ZERO);
}

#[test]
fn a_default_model_attempt_announces_the_old_mark_and_accepts_its_answer() {
    let provider = common::FakeProvider::start_holding(vec![common::Reply::text("The late answer arrived.")], 0, Duration::from_secs(61));
    let fixture = Fixture::new("model-notice-answer");
    fixture.write_config(&format!("model_max_retries = 0\n[dashboard]\nenabled = false\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n", provider.base_url()));
    let result = fixture.cli_stdin(&["run", "wait for the answer"], "/end\n");
    assert!(result.ok, "{}", result.all());
    assert!(result.all().contains("more than 60 s"), "{}", result.all());
    assert!(result.all().contains("The late answer arrived."), "{}", result.all());
}

fn session(fixture: &Fixture) -> resolute::session::live::LiveSession {
    let layout = resolute::storage::Layout::at(fixture.home());
    resolute::storage::tree::ensure(&layout).unwrap();
    resolute::session::live::LiveSession::start(&layout, resolute::storage::perms::Policy::default(), 4096, &fixture.project().display().to_string(), "test/model", Default::default(), None, None, None, None).unwrap()
}

fn tool(fixture: &Fixture, session: &resolute::session::live::LiveSession, name: &str, args: serde_json::Value) -> resolute::tools::exec::Outcome {
    resolute::sandbox::kill::own_processes_as(session.id());
    let egress = resolute::config::held::held_now()
        .filter(|(project, _)| *project == fixture.project())
        .map(|(_, config)| resolute::security::egress::from_config(&config))
        .unwrap_or_default();
    let project = fixture.project().display().to_string();
    let context = resolute::tools::exec::SessionContext { operator_answered: false, unconfined_rebel_lift: false, evidence: false, canary_control: None, message_approval: None,
        layout: session.layout(), project_path: &project, session_id: session.id(), call_id: "",
        policy: session.policy(), agent: None, seq: session.last_seq(), project: None,
        reporting_enabled: false, queue_limits: Default::default(), egress: &egress,
        sandbox: false, granted_paths: Vec::new(),
    };
    resolute::tools::exec::run_on_ticket(resolute::tools::exec::tickets_for(1).pop().unwrap(), name, &args, &fixture.project(), Some(&context), resolute::sandbox::run::Waiver::None)
}

#[test]
fn a_shell_past_its_old_mark_can_be_waited_on_and_its_answer_is_kept() {
    let fixture = Fixture::new("shell-notice-kept");
    let session = session(&fixture);
    let held = resolute::config::held::hold_for_this_session(&fixture.project(), config(&fixture, ""));
    let result = tool(&fixture, &session, "Bash", serde_json::json!({"command": "sleep 301; echo preserved-answer"}));
    assert_eq!(result.result["status"], "running", "{:?}", result.error);
    assert!(result.result["notice"].as_str().unwrap().contains("more than 300 s"));
    assert!(result.result["notice"].as_str().unwrap().contains("Process with action `canary`"));
    assert!(result.result["notice"].as_str().unwrap().contains("Pass background_session_id as Process's session_id"));
    let id = result.result["background_session_id"].as_str().unwrap();
    let answer = tool(&fixture, &session, "Process", serde_json::json!({"action": "wait", "session_id": id, "timeout": 10}));
    assert!(answer.success, "{:?}", answer.error);
    assert!(answer.result["stdout"].as_str().unwrap().contains("preserved-answer"));
    let repeated = tool(&fixture, &session, "Process", serde_json::json!({"action": "poll", "session_id": id}));
    assert_eq!(answer.result, repeated.result);
    let kept: serde_json::Value = serde_json::from_slice(&std::fs::read(result.result["result_path"].as_str().unwrap()).unwrap()).unwrap();
    assert!(kept["result"]["stdout"].as_str().unwrap().contains("preserved-answer"));
    drop(held);
}

#[test]
fn a_deliberately_limited_shell_still_stops() {
    let fixture = Fixture::new("shell-hard-limit");
    let session = session(&fixture);
    let _held = resolute::config::held::hold_for_this_session(&fixture.project(), config(&fixture, ""));
    let started = std::time::Instant::now();
    let answer = tool(&fixture, &session, "Bash", serde_json::json!({"command": "sleep 30", "timeout": 1}));
    assert!(!answer.success);
    assert_eq!(answer.error.as_deref(), Some("timeout"));
    assert!(started.elapsed() < Duration::from_secs(10));
}

fn web_server() -> (std::net::TcpListener, String) {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://{}/answer", listener.local_addr().unwrap());
    (listener, url)
}

#[test]
fn a_web_fetch_past_its_old_mark_keeps_its_answer() {
    use std::io::Write;
    let fixture = Fixture::new("web-notice-kept");
    let session = session(&fixture);
    let (listener, url) = web_server();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        read_request(&mut stream);
        std::thread::sleep(Duration::from_secs(31));
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 16\r\nConnection: close\r\n\r\npreserved-answer").unwrap();
    });
    let _held = resolute::config::held::hold_for_this_session(&fixture.project(), config(&fixture, &format!("[network]\negress_allowlist = [\"{address}\"]\n")));
    let result = tool(&fixture, &session, "WebFetch", serde_json::json!({"url": url}));
    assert_eq!(result.result["status"], "running", "{:?}", result.error);
    assert!(result.result["notice"].as_str().unwrap().contains("more than 30 s"));
    let id = result.result["background_session_id"].as_str().unwrap();
    let answer = tool(&fixture, &session, "Process", serde_json::json!({"action": "wait", "session_id": id, "timeout": 10}));
    assert!(answer.success, "{:?}", answer.error);
    assert!(serde_json::to_string(&answer.result).unwrap().contains("preserved-answer"));
    server.join().unwrap();
}

fn read_request(stream: &mut std::net::TcpStream) {
    use std::io::Read;
    let mut request = Vec::new();
    let mut chunk = [0; 4096];
    while !request.windows(4).any(|end| end == b"\r\n\r\n") {
        let read = loop { match stream.read(&mut chunk) { Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue, other => break other.unwrap() } };
        if read == 0 { break; }
        request.extend_from_slice(&chunk[..read]);
    }
}

fn config(fixture: &Fixture, text: &str) -> resolute::config::Config {
    fixture.write_config(text);
    resolute::config::load(&resolute::config::load::Paths {
        system_dir: fixture.root.join("system"), user_dir: fixture.home(), project_dir: fixture.project().join(".resolute"),
    }).unwrap()
}

#[test]
fn a_pending_web_call_can_be_canceled_and_its_connection_closes() {
    use std::io::Read;
    let fixture = Fixture::new("web-notice-cancel");
    let session = session(&fixture);
    let (listener, url) = web_server();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(40))).unwrap();
        read_request(&mut stream);
        assert_eq!(stream.read(&mut [0; 4096]).unwrap(), 0, "cancel left the HTTP connection running");
    });
    let _held = resolute::config::held::hold_for_this_session(&fixture.project(), config(&fixture, &format!("[network]\negress_allowlist = [\"{address}\"]\n")));
    let result = tool(&fixture, &session, "WebFetch", serde_json::json!({"url": url}));
    let id = result.result["background_session_id"].as_str().unwrap();
    tool(&fixture, &session, "Process", serde_json::json!({"action": "kill", "session_id": id}));
    let answer = tool(&fixture, &session, "Process", serde_json::json!({"action": "wait", "session_id": id, "timeout": 5}));
    assert!(!answer.success, "{:?}", answer.result);
    assert!(answer.error.as_deref().unwrap().contains("canceled"));
    server.join().unwrap();
}

#[test]
fn a_pending_shell_can_be_canceled_without_losing_its_partial_output() {
    let fixture = Fixture::new("shell-notice-cancel");
    let session = session(&fixture);
    let _held = resolute::config::held::hold_for_this_session(&fixture.project(), config(&fixture, ""));
    let result = tool(&fixture, &session, "Bash", serde_json::json!({"command": "echo partial-answer; sleep 9999"}));
    let id = result.result["background_session_id"].as_str().unwrap();
    tool(&fixture, &session, "Process", serde_json::json!({"action": "kill", "session_id": id}));
    let answer = tool(&fixture, &session, "Process", serde_json::json!({"action": "wait", "session_id": id, "timeout": 5}));
    assert!(!answer.success);
    assert!(answer.error.as_deref().unwrap().contains("canceled"));
    assert!(answer.result["stdout"].as_str().unwrap().contains("partial-answer"));
}

#[test]
fn a_default_migration_process_waits_past_its_notice_and_returns_the_answer() {
    let mut command = std::process::Command::new("sh");
    command.args(["-c", "sleep 1.2; echo migration-answer"]);
    let result = resolute::sandbox::run::bounded_notifying(command, Duration::ZERO, Duration::from_secs(1), &Default::default()).unwrap();
    assert!(!result.timed_out);
    assert_eq!(result.exit_code, Some(0));
    assert!(String::from_utf8_lossy(&result.stdout).contains("migration-answer"));
}

#[test]
fn an_explicit_model_limit_still_cuts_the_attempt() {
    let provider = common::FakeProvider::start_holding(vec![common::Reply::text("Too late.")], 0, Duration::from_secs(4));
    let fixture = Fixture::new("model-hard-limit");
    fixture.write_config(&format!("model_timeout_sec = 1\nmodel_max_retries = 0\n[dashboard]\nenabled = false\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n", provider.base_url()));
    let started = std::time::Instant::now();
    let result = fixture.cli_stdin(&["run", "wait for the answer"], "/end\n");
    assert!(started.elapsed() < Duration::from_secs(4), "{}", result.all());
    assert!(!result.all().contains("Too late."), "{}", result.all());
    assert!(serde_json::to_string(&fixture.events()).unwrap().contains("timeout"));
}

#[test]
fn each_model_adapter_can_wait_without_a_hard_attempt_limit() {
    for id in resolute::gateway::ALL_ADAPTERS {
        let adapter = resolute::gateway::construct_adapter(id, "http://127.0.0.1:1".into(), None, 0).unwrap();
        assert_eq!(adapter.attempt_timeout(), None);
        let limited = resolute::gateway::construct_adapter(id, "http://127.0.0.1:1".into(), None, 2).unwrap();
        assert_eq!(limited.attempt_timeout(), Some(Duration::from_secs(2)));
    }
}

#[test]
fn a_timeout_the_model_asked_for_that_the_ceiling_cut_short_is_reported_as_the_operators_ceiling() {
    let fixture = Fixture::new("asked-timeout-under-ceiling");
    let session = session(&fixture);
    let _held = resolute::config::held::hold_for_this_session(&fixture.project(), config(&fixture, "[limits]\ntool_wall_time_max_secs = 1\n"));
    let started = std::time::Instant::now();
    let answer = tool(&fixture, &session, "Bash", serde_json::json!({"command": "sleep 30", "timeout": 30}));
    assert!(!answer.success);
    assert_eq!(answer.error.as_deref(), Some("The call ran past `limits.tool_wall_time_max_secs` (1 s), the operator's ceiling, and was canceled; split the work into shorter calls."));
    let pending_path_canceled_it = answer.result.contains_key("background_session_id");
    let exec_path_clamped_it = answer.result.get("timeout_asked_secs") == Some(&serde_json::json!(30)) && answer.result.get("timeout_used_secs") == Some(&serde_json::json!(1));
    assert!(pending_path_canceled_it || exec_path_clamped_it, "neither path reported the call: {:?}", answer.result);
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_written_tool_ceiling_still_limits_a_shell_without_an_argument() {
    let fixture = Fixture::new("written-tool-ceiling");
    let session = session(&fixture);
    let _held = resolute::config::held::hold_for_this_session(&fixture.project(), config(&fixture, "[limits]\ntool_wall_time_max_secs = 1\n"));
    let started = std::time::Instant::now();
    let answer = tool(&fixture, &session, "Bash", serde_json::json!({"command": "sleep 30"}));
    assert!(!answer.success);
    assert_eq!(answer.error.as_deref(), Some("The call ran past `limits.tool_wall_time_max_secs` (1 s), the operator's ceiling, and was canceled; split the work into shorter calls."));
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_written_migration_limit_still_stops_the_script() {
    let mut command = std::process::Command::new("sh");
    command.args(["-c", "sleep 30"]);
    let result = resolute::sandbox::run::bounded_notifying(command, Duration::from_secs(1), Duration::from_secs(600), &Default::default()).unwrap();
    assert!(result.timed_out);
}

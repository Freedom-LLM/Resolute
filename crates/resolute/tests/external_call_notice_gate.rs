mod common;
#[path = "common/mcp.rs"]
mod mcp;

use common::Fixture;
use serde_json::json;
use std::time::{Duration, Instant};
use resolute::daemon::protocol::{ClientMessage, ServerMessage};

fn request(fixture: &Fixture, message: ClientMessage) -> serde_json::Value {
    let client = resolute::cli::client::Client::connect(&fixture.home().join("resolute.sock")).unwrap();
    client.request(&message, |frame| match frame { ServerMessage::Reply { data } => Some(Ok(data.clone())), _ => None }).unwrap()
}

#[test]
fn the_waiting_mcp_client_is_notified_and_the_same_call_receives_its_answer() {
    let fixture = Fixture::new("external-call-notice-answer");
    fixture.write_config("[mcp_server]\nenabled = true\n[dashboard]\nenabled = false\n[daemon]\nshutdown_grace_secs = 1\n");
    let generated = fixture.cli_at_terminal(&["mcp", "server", "token", "generate"]);
    assert!(generated.ok, "{}", generated.all());
    let token = generated.stdout.lines().map(str::trim).find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit())).unwrap();
    let _daemon = fixture.start_daemon();
    let until = Instant::now() + Duration::from_secs(20);
    while !fixture.home().join("mcp.sock").exists() { assert!(Instant::now() < until); std::thread::sleep(Duration::from_millis(20)); }
    let mut client = mcp::Client::connect_waiting(&fixture.home().join("mcp.sock"), Duration::from_secs(330)).paced(mcp::UNDER_THE_RATE_LIMIT);
    assert!(client.authenticate(token, "waiting-client").get("error").is_none());
    let started = client.call("session.start", json!({"project_path": fixture.project().display().to_string()}));
    let session_id = started["result"]["session_id"].as_str().unwrap_or_else(|| panic!("session start failed: {started}")).to_string();
    let call = client.send("tool.call", json!({"session_id": session_id, "tool": "Write", "arguments": {"path": "approved-answer", "content": "preserved"}}));
    let until = Instant::now() + Duration::from_secs(20);
    let call_id = loop {
        let status = request(&fixture, ClientMessage::Status { session_id: session_id.clone() });
        if let Some(id) = status["pending_call_id"].as_str() { break id.to_string(); }
        assert!(Instant::now() < until, "{status}");
        std::thread::sleep(Duration::from_millis(20));
    };
    let notice = loop {
        let frame = client.next_frame();
        assert_ne!(frame["id"].as_u64(), Some(call), "the call ended before its notice: {frame}");
        if frame["method"] == "notifications/message" { break frame; }
    };
    assert!(notice["params"]["data"].as_str().unwrap().contains("more than 300 s"), "{notice}");
    assert!(!fixture.project().join("approved-answer").exists());
    let approved = fixture.cli(&["session", "approve", &session_id, "yes", "--call", &call_id]);
    assert!(approved.ok, "{}", approved.all());
    let answer = client.await_id(call);
    assert_eq!(answer["result"]["success"], true, "{answer}");
    assert_eq!(std::fs::read_to_string(fixture.project().join("approved-answer")).unwrap(), "preserved");
    fixture.cli(&["kill", &session_id]);
}

#[test]
fn a_disconnected_client_releases_the_provider_thread_while_its_session_stays_live() {
    let fixture = Fixture::new("external-call-disconnect");
    fixture.write_config("[mcp_server]\nenabled = true\n[dashboard]\nenabled = false\n[daemon]\nshutdown_grace_secs = 1\n");
    let generated = fixture.cli_at_terminal(&["mcp", "server", "token", "generate"]);
    let token = generated.stdout.lines().map(str::trim).find(|line| line.len()==64 && line.chars().all(|c| c.is_ascii_hexdigit())).unwrap();
    let daemon = fixture.start_daemon();
    let until = Instant::now()+Duration::from_secs(20);
    while !fixture.home().join("mcp.sock").exists() { assert!(Instant::now()<until); std::thread::sleep(Duration::from_millis(20)); }
    let mut client = mcp::Client::connect(&fixture.home().join("mcp.sock"));
    assert!(client.authenticate(token,"leaving-client").get("error").is_none());
    let started = client.call("session.start",json!({"project_path":fixture.project().display().to_string()}));
    let id = started["result"]["session_id"].as_str().unwrap_or_else(|| panic!("session start failed: {started}")).to_string();
    client.send("tool.call",json!({"session_id":id,"tool":"Write","arguments":{"path":"needs-answer","content":"answer"}}));
    let until = Instant::now()+Duration::from_secs(20);
    loop {
        if request(&fixture,ClientMessage::Status{session_id:id.clone()})["pending_call_id"].is_string() { break; }
        assert!(Instant::now()<until);std::thread::sleep(Duration::from_millis(20));
    }
    drop(client);
    let until = Instant::now()+Duration::from_secs(5);
    loop {
        let held = std::fs::read_dir(format!("/proc/{}/task",daemon.pid())).unwrap().map(|entry| entry.expect("the task entry is readable")).filter_map(|entry| common::reads::a_process_file(&entry.path().join("comm"))).filter(|bytes| matches!(std::str::from_utf8(bytes).unwrap().trim(),"mcp-conn"|"mcp-writer"|"mcp-call")).count();
        if held==0 { break; }
        assert!(Instant::now()<until,"{held} provider threads remain after their client left");std::thread::sleep(Duration::from_millis(30));
    }
    assert_eq!(request(&fixture,ClientMessage::Status{session_id:id.clone()})["worker_running"],true);
    fixture.cli(&["kill",&id]);
}

#[test]
fn a_long_check_is_verified_under_its_original_call_when_process_receives_it() {
    use std::os::unix::fs::PermissionsExt;
    let fixture=Fixture::new("long-check-accounting");
    let bin=fixture.project().join("bin");std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("pytest"),"sleep 301\nprintf check-passed\n").unwrap();
    std::fs::set_permissions(bin.join("pytest"),std::fs::Permissions::from_mode(0o755)).unwrap();
    let provider=common::FakeProvider::start(vec![common::Reply::tool("Bash",r#"{"command":"pytest -q"}"#),common::Reply::text("The check is still running.")]);
    fixture.write_config(&format!("[model]\nbackend='custom'\nid='test/model'\nbase_url='{}'\napi_key='fixture-key'\n[mcp_server]\nenabled=true\n[dashboard]\nenabled=false\n[bash_allowlist]\ncommands=['+pytest']\n[[grants]]\ntool='Bash'\nscope='write:./**'\n",provider.base_url()));
    let generated=fixture.cli_at_terminal(&["mcp","server","token","generate"]);
    let token=generated.stdout.lines().map(str::trim).find(|line|line.len()==64&&line.chars().all(|c|c.is_ascii_hexdigit())).unwrap();
    let started=fixture.cli_stdin_with_bash_path(&["run","--detach","run the check"],"",&bin);
    assert!(started.ok,"{}",started.all());
    let until=Instant::now()+Duration::from_secs(325);
    let (id,original,pending)=loop {
        let events=fixture.events();
        if let Some(event)=events.iter().find(|event|event["type"]=="tool_result"&&event["payload"]["tool"]=="Bash"&&event["payload"]["result"]["status"]=="running") {
            assert!(event["payload"]["success"].is_null(),"{event}");
            break (event["session"].as_str().unwrap().to_string(),event["payload"]["call_id"].as_str().unwrap().to_string(),event["payload"]["result"]["background_session_id"].as_str().unwrap().to_string());
        }
        assert!(Instant::now()<until,"the check never reached its notice");std::thread::sleep(Duration::from_millis(40));
    };
    let mut client=mcp::Client::connect(&fixture.home().join("mcp.sock"));assert!(client.authenticate(token,"check-reader").get("error").is_none());
    let submitted=client.send("tool.call",json!({"session_id":id,"tool":"Process","arguments":{"action":"wait","session_id":pending,"timeout":10}}));
    let (sender,receiver)=std::sync::mpsc::channel();
    let reader=std::thread::spawn(move || { sender.send(client.await_id(submitted)).unwrap(); });
    let until=Instant::now()+Duration::from_secs(30);
    let answer=loop {
        if let Ok(answer)=receiver.try_recv() { break answer; }
        let status=request(&fixture,ClientMessage::Status { session_id:id.clone() });
        if let Some(call)=status["pending_call_id"].as_str().filter(|call|call.starts_with("mcp_")) {
            let approved=fixture.cli(&["session","approve",&id,"yes","--call",call]);
            assert!(approved.ok,"{}",approved.all());
        }
        assert!(Instant::now()<until,"Process receipt did not settle: {status}; events: {:?}",fixture.events());
        std::thread::sleep(Duration::from_millis(30));
    };
    reader.join().unwrap();
    assert_eq!(answer["result"]["success"],true,"{answer}");
    assert_eq!(answer["result"]["result"]["exit_code"],0,"{answer}");
    let events=fixture.events();
    let complete=events.iter().find(|event|event["type"]=="tool_result"&&event["payload"]["call_id"]==original&&event["payload"]["result"]["status"]=="completed").expect("no completed original result");
    assert_eq!(complete["payload"]["success"],true);
    assert_eq!(complete["action_class"],"verification","{complete}");
    assert_eq!(complete["payload"]["result"]["exit_code"],0);
    assert!(complete["payload"]["result"]["stdout"].as_str().unwrap().contains("check-passed"));
    fixture.cli(&["kill",&id]);
}

#[test]
fn a_pending_model_call_does_not_block_the_next_tool_in_a_one_place_daemon() {
    let fixture=Fixture::new("pending-next-model-call");
    let provider=common::FakeProvider::start(vec![common::Reply::tool("Bash",r#"{"command":"sleep 9999"}"#),common::Reply::tool("Bash",r#"{"command":"printf next-answer"}"#),common::Reply::text("Both calls were admitted.")]);
    fixture.write_config(&format!("[model]\nbackend='custom'\nid='test/model'\nbase_url='{}'\napi_key='fixture-key'\n[daemon]\nmax_concurrent_tool_executions=1\n[dashboard]\nenabled=false\n[bash_allowlist]\ncommands=['+sleep','+printf']\n[[grants]]\ntool='Bash'\nscope='write:./**'\n",provider.base_url()));
    let started=fixture.cli_stdin(&["run","--detach","start the service and continue"],"");
    assert!(started.ok,"{}",started.all());
    let until=Instant::now()+Duration::from_secs(325);
    let received=loop {
        let events=fixture.events();
        if events.iter().any(|event|event["type"]=="tool_result"&&event["payload"]["result"]["stdout"].as_str().is_some_and(|out|out.contains("next-answer"))) { break true; }
        if Instant::now()>=until { break false; }
        std::thread::sleep(Duration::from_millis(40));
    };
    let events=fixture.events();
    for id in events.iter().filter(|event|event["type"]=="session_start").filter_map(|event|event["session"].as_str()) { fixture.cli(&["kill",id]); }
    assert!(received,"the pending call held the daemon tool place: {events:?}");
}

mod common;

use common::{FakeProvider, Fixture, Reply};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

fn request(f: &Fixture, message: Value) -> Value {
    let mut stream = UnixStream::connect(f.home().join("resolute.sock")).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    writeln!(stream, "{message}").unwrap();
    let mut reader = BufReader::new(stream);
    loop {
        let mut line = String::new();
        assert!(reader.read_line(&mut line).unwrap() > 0, "socket closed before reply");
        let frame: Value = serde_json::from_str(&line).unwrap();
        if matches!(frame["type"].as_str(), Some("reply" | "error" | "started")) { return frame; }
    }
}

#[track_caller]
fn wait(mut ready: impl FnMut() -> bool) {
    let by = Instant::now() + Duration::from_secs(15);
    while !ready() {
        assert!(Instant::now() < by, "session did not reach the measured state");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn socket_activation_decides_the_waiting_call_and_records_rebel_without_chat_echo() {
    let f = Fixture::new("rebel-question");
    let provider = FakeProvider::start(vec![Reply::tool("Write", r#"{"path":"rebel-marker","content":"allowed"}"#), Reply::text("Finished the measured write.")]);
    f.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[daemon]\nshutdown_grace_secs = 1\n", provider.base_url()));
    let _daemon = f.start_daemon();
    let started = request(&f, json!({"type":"session.start", "project_path":f.project(), "model":"test/model", "detach":true, "task":"write the marker"}));
    let id = started["data"]["session_id"].as_str().unwrap_or_else(|| panic!("{started}")).to_string();
    wait(|| f.events().iter().any(|e| e["type"] == "perm_request"));
    assert!(!f.project().join("rebel-marker").exists());
    let wrong = request(&f, json!({"type":"rebel.on", "session_id":id, "typed":"rebel"}));
    assert!(wrong["message"].as_str().unwrap_or_default().contains("Not activated. Rebel Mode is still off"), "{wrong}");
    assert!(!f.project().join("rebel-marker").exists());
    assert!(!f.events().iter().any(|e| e["type"] == "mode_change" && e["payload"]["action"] == "activate"));
    let mut watching = UnixStream::connect(f.home().join("resolute.sock")).unwrap();
    watching.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    writeln!(watching, "{}", json!({"type":"session.attach","session_id":id,"view":"events","cols":80,"rows":24})).unwrap();
    let mut watching = BufReader::new(watching);
    loop {
        let mut line = String::new(); watching.read_line(&mut line).unwrap();
        if serde_json::from_str::<Value>(&line).unwrap()["type"] == "attached" { break; }
    }
    let on = request(&f, json!({"type":"rebel.on", "session_id":id, "typed":"  REBEL\n"}));
    let confirmation = on["data"]["confirmation"].as_str().unwrap_or_else(|| panic!("{on}"));
    assert!(resolute::sandbox::rebel::CONFIRMATIONS.contains(&confirmation));
    wait(|| f.project().join("rebel-marker").exists());
    wait(|| f.events().iter().any(|e| e.to_string().contains("Finished the measured write")));
    writeln!(watching.get_mut(), "{}", json!({"type":"daemon.status"})).unwrap();
    let mut said = Vec::new();
    loop {
        let mut line = String::new(); assert!(watching.read_line(&mut line).unwrap() > 0);
        let frame: Value = serde_json::from_str(&line).unwrap();
        if frame["type"] == "said" { said.push(frame["text"].as_str().unwrap().to_string()); }
        if frame["type"] == "reply" { break; }
    }
    assert!(!said.iter().any(|text| resolute::sandbox::rebel::CONFIRMATIONS.iter().any(|line| text.contains(line))), "confirmation echoed to chat: {said:?}");
    let events = f.events();
    let change = events.iter().find(|e| e["type"] == "mode_change" && e["payload"]["action"] == "activate").unwrap();
    assert!(change["payload"]["operator"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(events.iter().any(|e| e["type"] == "tool_result" && e[resolute::sandbox::rebel::BYPASS_FLAG] == true), "live session did not flag the Rebel bypass");
    assert!(events.iter().any(|e| e["type"] == "perm_grant" && e["payload"]["decision"] == "granted" && e["payload"]["operator"] == "Rebel Mode" && e["payload"]["reason"].as_str().is_some_and(|s| s.contains("asked, then settled"))), "{events:?}");
    assert!(!events.iter().any(|e| matches!(e["type"].as_str(), Some("assistant_msg" | "notice")) && e.to_string().contains(confirmation)), "confirmation echoed in chat");
    let status = request(&f, json!({"type":"status", "session_id":id}));
    assert!(status["data"]["modes"].as_array().unwrap().iter().any(|m| m == resolute::cli::ui::statusbar::REBEL), "status bar did not publish Rebel: {status}");
}

fn configured(f: &Fixture, provider: &FakeProvider) {
    f.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[dashboard]\nport = 0\n[daemon]\nshutdown_grace_secs = 1\n", provider.base_url()));
}

fn start(f: &Fixture, task: Option<&str>) -> String {
    let frame = request(f, json!({"type":"session.start", "project_path":f.project(), "model":"test/model", "detach":true, "task":task}));
    frame["data"]["session_id"].as_str().unwrap_or_else(|| panic!("{frame}")).to_string()
}

#[test]
fn activation_without_a_question_is_immediate_and_ended_sessions_refuse() {
    let f = Fixture::new("rebel-idle");
    let provider = FakeProvider::start(vec![Reply::text("Unused model reply.")]);
    configured(&f, &provider);
    let _daemon = f.start_daemon();
    let id = start(&f, None);
    let on = request(&f, json!({"type":"rebel.on","session_id":id,"typed":"REBEL"}));
    assert!(on["data"]["confirmation"].is_string(), "{on}");
    assert!(provider.requests().is_empty(), "activation called the model");
    let ended = request(&f, json!({"type":"end", "session_id":id}));
    assert_ne!(ended["type"], "error", "{ended}");
    let refused = request(&f, json!({"type":"rebel.on","session_id":id,"typed":"REBEL"}));
    assert_eq!(refused["type"], "error", "{refused}");
    assert!(!request(&f, json!({"type":"rebel.on","session_id":"s_missing","typed":"REBEL"}))["data"]["confirmation"].is_string());
}

#[test]
fn activation_preserves_each_destructive_password_question_and_its_exact_command() {
    use resolute::sandbox::catastrophic as c;
    for (n, command, expected) in [
        (0, "if false; then rm -rf /; fi", "Recursive delete root"),
        (1, "if false; then dd if=/dev/zero of=/dev/sda; fi", "DD to disk"),
        (2, "if false; then userdel resolute_gate_user_does_not_exist; fi", c::DELETE_USER_ACCOUNT),
        (3, "if false; then ${u:-rm} -rf /; fi", c::UNREAD_DESTRUCTIVE),
    ] {
        assert_eq!(c::detect(command).unwrap().pattern, expected);
        let f = Fixture::new(&format!("rebel-destructive-{n}"));
        let provider = FakeProvider::start(vec![Reply::tool("Bash", &json!({"command":command}).to_string()), Reply::text("The denied command did not run.")]);
        configured(&f, &provider);
        let _daemon = f.start_daemon();
        let id = start(&f, if n >= 2 { Some("evaluate the supplied command") } else { None });
        if n < 2 {
            assert!(request(&f, json!({"type":"rebel.on","session_id":id,"typed":"REBEL"}))["data"]["confirmation"].is_string());
        }
        let driver = resolute::cli::client::Client::connect(&f.home().join("resolute.sock")).unwrap();
        driver.request(&resolute::daemon::protocol::ClientMessage::SessionAttach { session_id:id.clone(), view:resolute::daemon::protocol::View::Events, cols:80, rows:24 }, |frame| match frame { resolute::daemon::protocol::ServerMessage::Attached { .. } => Some(Ok(())), resolute::daemon::protocol::ServerMessage::Error { message } => Some(Err(message.clone())), _ => None }).unwrap();
        if n < 2 { driver.send(&resolute::daemon::protocol::ClientMessage::Input { input_id: None, session_id:id.clone(), text:"evaluate the supplied command".to_string() }).unwrap(); }
        wait(|| request(&f, json!({"type":"status","session_id":id}))["data"]["pending_confirm"] == true);
        let whole = driver.request(&resolute::daemon::protocol::ClientMessage::DaemonStatus, |frame| match frame {
            resolute::daemon::protocol::ServerMessage::PermRequest { .. } => Some(Ok(frame.to_json())),
            _ => None,
        }).unwrap();
        assert_eq!(whole["whole"], command, "whole command missing");
        assert_eq!(whole["needs_user_password"], true, "{whole}");
        assert_eq!(whole["needs"], json!("user_password"), "the password page alias disagrees: {whole}");
        assert!(request(&f, json!({"type":"rebel.on","session_id":id,"typed":"REBEL"}))["data"]["confirmation"].is_string());
        let status = request(&f, json!({"type":"status","session_id":id}));
        assert_eq!(status["data"]["pending_confirm"], true, "Rebel consumed the password question: {status}");
        assert_eq!(status["data"]["pending_needs_user_password"], true, "password scope: {status}");
        let call = status["data"]["pending_call_id"].as_str().unwrap();
        let bare = request(&f, json!({"type":"perm.decide","session_id":id,"call_id":call,"answer":"once"}));
        assert_eq!(bare["type"], "error", "{bare}");
        request(&f, json!({"type":"perm.decide","session_id":id,"call_id":call,"answer":"deny"}));
        wait(|| f.events().iter().any(|e| e["type"] == "tool_result"));
        assert!(!f.events().iter().any(|e| e["type"] == "perm_grant" && e["payload"]["decision"] == "not_asked"), "destructive call was silently granted");
    }
}

#[test]
fn wire_round_trip_requires_admin_and_a_watching_page() {
    use resolute::daemon::{levels::{Level, level_needed}, protocol::{ClientMessage, Reach}};
    let raw = json!({"type":"rebel.on","session_id":"s_control","typed":"REBEL"});
    let message = ClientMessage::parse(&raw.to_string()).unwrap();
    assert_eq!(message.to_json(), raw);
    assert_eq!(level_needed(&message), Level::Admin);
    assert!(matches!(message.reaches(), Reach::APageMustBeWatching("s_control")));
    assert!(ClientMessage::parse(&json!({"type":"rebel.on","session_id":"s_control"}).to_string()).is_err());
}

fn post(address: &str, path: &str, token: &str, body: Value) -> Value {
    use std::io::Read;
    let mut stream = std::net::TcpStream::connect(address).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let body = body.to_string();
    write!(stream,"POST {path} HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\nX-Resolute-Token: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
    let mut reply = Vec::new(); stream.read_to_end(&mut reply).unwrap();
    let start = reply.windows(4).position(|s| s == b"\r\n\r\n").unwrap() + 4;
    serde_json::from_slice(&reply[start..]).unwrap()
}

#[test]
fn a_signed_in_page_cannot_activate_a_session_it_only_watches() {
    use resolute::daemon::protocol::{ClientMessage, ServerMessage, View};
    let f = Fixture::new("rebel-page-control");
    let provider = FakeProvider::start(vec![Reply::text("Unused model reply.")]);
    configured(&f, &provider);
    let _daemon = f.start_daemon();
    let id = start(&f, None);
    let owner = resolute::cli::client::Client::connect(&f.home().join("resolute.sock")).unwrap();
    owner.request(&ClientMessage::SessionAttach { session_id:id.clone(), view:View::Events, cols:80, rows:24 }, |frame| match frame { ServerMessage::Attached { .. } => Some(Ok(())), _ => None }).unwrap();
    let dashboard = request(&f, json!({"type":"dashboard"}));
    let (url, launch) = dashboard["data"]["url"].as_str().unwrap().split_once("#t=").unwrap();
    let address = url.strip_prefix("http://").unwrap().trim_end_matches('/');
    let hello = post(address,"/api/hello","",json!({"launch":launch}));
    common::dashboard_password::unlock(address,address,&hello);
    let token = hello["token"].as_str().unwrap();
    let unattached = post(address,"/api/call",token,json!({"type":"rebel.on","session_id":id,"typed":"REBEL"}));
    assert!(unattached.to_string().contains("error"), "unattached page activated: {unattached}");
    post(address,"/api/call",token,json!({"type":"session.attach","session_id":id,"view":"events","cols":80,"rows":24}));
    let refused = post(address,"/api/call",token,json!({"type":"rebel.on","session_id":id,"typed":"REBEL"}));
    assert!(refused.to_string().contains("error"), "watcher activated: {refused}");
    assert!(!f.events().iter().any(|e| e["type"] == "mode_change"));
    let control = post(address,"/api/call",token,json!({"type":"control.take","session_id":id}));
    assert!(control.to_string().contains("in_control"), "control transfer failed: {control}");
    let on = post(address,"/api/call",token,json!({"type":"rebel.on","session_id":id,"typed":"REBEL"}));
    assert!(on.to_string().contains("confirmation"), "controlling page refused: {on}");
    assert!(provider.requests().is_empty());
}

#[test]
fn rebel_warning_question_and_confirmation_have_trusted_kinds() {
    let f=Fixture::new("rebel-kinds");
    let provider=FakeProvider::start(vec![Reply::text("Unused")]);
    configured(&f,&provider);
    let _daemon=f.start_daemon();
    let id=start(&f,None);
    let mut socket=UnixStream::connect(f.home().join("resolute.sock")).unwrap();
    socket.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    writeln!(socket,"{}",json!({"type":"session.attach","session_id":id,"view":"events"})).unwrap();
    let mut reader=BufReader::new(socket);
    let next_said=|reader:&mut BufReader<UnixStream>, wanted:&str| -> Value {
        loop { let mut line=String::new(); assert!(reader.read_line(&mut line).unwrap()>0); let value:Value=serde_json::from_str(&line).unwrap(); if value["type"]=="said" && value["text"].as_str().is_some_and(|s|s.contains(wanted)) {return value;} }
    };
    writeln!(reader.get_mut(),"{}",json!({"type":"input","session_id":id,"text":"/rebel"})).unwrap();
    let warning=next_said(&mut reader,"REBEL MODE");
    assert_eq!(warning["kind"],"rebel_warning","{warning}");
    let question=next_said(&mut reader,"Type REBEL to continue");
    assert_eq!(question["kind"],"rebel_question","{question}");
    writeln!(reader.get_mut(),"{}",json!({"type":"input","session_id":id,"text":"REBEL"})).unwrap();
    let confirmed=next_said(&mut reader,resolute::sandbox::rebel::CONFIRMATIONS[0]);
    assert_eq!(confirmed["kind"],"rebel_confirmed","{confirmed}");
    let reply=request(&f,json!({"type":"rebel.on","session_id":id,"typed":"REBEL"}));
    assert_eq!(reply["data"]["kind"],"rebel_confirmed","{reply}");
}

#[test]
fn a_type_back_that_needs_no_password_keeps_its_phrase_or_is_resolved_by_rebel() {
    for road in ["phrase","rebel"] {
        let f=Fixture::new(&format!("type-back-{road}"));
        let provider=FakeProvider::start(vec![Reply::tool("Bash",r#"{"command":"git push --force"}"#),Reply::text("Measured refusal from the empty project.")]);
        configured(&f,&provider);
        let _daemon=f.start_daemon();
        let id=start(&f,Some("try the supplied command"));
        wait(|| request(&f,json!({"type":"status","session_id":id}))["data"]["pending_confirm"]==true);
        let status=request(&f,json!({"type":"status","session_id":id}));
        assert_eq!(status["data"]["pending_needs_user_password"],false,"{status}");
        let call=status["data"]["pending_call_id"].as_str().unwrap();
        if road=="phrase" {
            let reply=request(&f,json!({"type":"perm.decide","session_id":id,"call_id":call,"answer":"once","typed":resolute::sandbox::catastrophic::CONFIRM_PHRASE}));
            assert_ne!(reply["type"],"error","{reply}");
        } else {
            let reply=request(&f,json!({"type":"rebel.on","session_id":id,"typed":"REBEL"}));
            assert_eq!(reply["data"]["kind"],"rebel_confirmed","{reply}");
        }
        wait(|| f.events().iter().any(|e| e["type"]=="tool_result"));
        assert!(!f.home().join("user_password_sign_in.json").exists(),"a phrase was checked as a password");
        if road=="rebel" { assert!(f.events().iter().any(|e| e["type"]=="perm_grant" && e["payload"]["decision"]=="granted" && e["payload"]["operator"]=="Rebel Mode" && e["payload"]["call_id"]==call.split(":question:").next().unwrap() && e["payload"]["reason"].as_str().is_some_and(|s| s.contains("asked, then settled")))); }
    }
}

#[test]
fn model_authored_rebel_words_have_no_trusted_kind() {
    let f=Fixture::new("rebel-spoof");
    let words=format!("Your message was not sent: the session log refused to record it.\nThe plan is waiting for your review, so that message was not sent.\n{}\n{}",resolute::sandbox::rebel::ACTIVATION_WARNING,resolute::sandbox::rebel::CONFIRMATIONS[0]);
    let provider=FakeProvider::start(vec![Reply::tool("AskUser",&json!({"question":words}).to_string()),Reply::text("Done")]);
    configured(&f,&provider);
    let _daemon=f.start_daemon();
    let id=start(&f,None);
    let mut stream=UnixStream::connect(f.home().join("resolute.sock")).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    writeln!(stream,"{}",json!({"type":"session.attach","session_id":id,"view":"events"})).unwrap();
    writeln!(stream,"{}",json!({"type":"input","session_id":id,"text":"ask the supplied question"})).unwrap();
    let mut reader=BufReader::new(stream);
    loop {
        let mut line=String::new(); assert!(reader.read_line(&mut line).unwrap()>0);
        let frame:Value=serde_json::from_str(&line).unwrap();
        if frame["type"]=="said" && frame["text"].as_str().is_some_and(|s|s.contains("REBEL MODE")) {
            assert!(frame["kind"]==resolute::cli::ui::screen::AN_AGENTS_QUESTION && frame["input_id"].is_null(),"model text gained trusted identity/kind: {frame}");
            break;
        }
    }
}

#[test]
fn generic_canary_notice_words_do_not_gain_a_rebel_kind() {
    struct Notices(Vec<(String,Option<String>)>);
    impl resolute::cli::ui::screen::Io for Notices {
        fn read(&mut self,_:&mut [u8])->std::io::Result<usize>{Ok(0)}
        fn write(&mut self,_:&[u8])->std::io::Result<()>{Ok(())}
        fn flush(&mut self)->std::io::Result<()>{Ok(())}
        fn size(&self)->resolute::cli::ui::term::Size{resolute::cli::ui::term::Size{width:80,height:24}}
        fn poll(&mut self,_:u64)->bool{false}
        fn said_with_kind(&mut self,text:&str,kind:Option<&str>){self.0.push((text.into(),kind.map(str::to_string)));}
    }
    let mut screen=resolute::cli::ui::screen::Screen::at(Notices(Vec::new()),resolute::cli::ui::statusbar::Menu::new(vec![],vec![],vec![]),resolute::cli::ui::statusbar::Readouts::default(),resolute::cli::ui::Paint::Off, resolute::storage::scratch::root());
    screen.notice(resolute::sandbox::rebel::ACTIVATION_WARNING).unwrap();
    screen.notice(resolute::sandbox::rebel::CONFIRMATIONS[0]).unwrap();
    screen.notice("The plan is waiting for your review, so that message was not sent.").unwrap();
    screen.notice("A queued message was not sent: the session ended.").unwrap();
    screen.notice("Your message was not sent: the session log refused to record it.").unwrap();
    assert_eq!(screen.io().0.len(),5);
    assert!(screen.io().0.iter().all(|(_,kind)|kind.is_none()));
    screen.notice_kind(resolute::sandbox::rebel::ACTIVATION_WARNING,"rebel_warning").unwrap();
    assert_eq!(screen.io().0[5].1.as_deref(),Some("rebel_warning"));
}

fn event_page(f: &Fixture, id: &str) -> BufReader<UnixStream> {
    let mut stream = UnixStream::connect(f.home().join("resolute.sock")).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    writeln!(stream,"{}",json!({"type":"session.attach","session_id":id,"view":"events","cols":80,"rows":24})).unwrap();
    let mut reader = BufReader::new(stream);
    loop {
        let mut line = String::new(); assert!(reader.read_line(&mut line).unwrap()>0);
        if serde_json::from_str::<Value>(&line).unwrap()["type"] == "attached" { return reader; }
    }
}

fn input(page: &mut BufReader<UnixStream>, id: &str, text: &str) -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let input_id = format!("measured:{}", NEXT.fetch_add(1,std::sync::atomic::Ordering::Relaxed));
    writeln!(page.get_mut(),"{}",json!({"type":"input","session_id":id,"text":format!("{text}\n"),"input_id":input_id})).unwrap();
    input_id
}

fn not_sent(page: &mut BufReader<UnixStream>, words: &str) -> Value {
    loop {
        let mut line = String::new(); assert!(page.read_line(&mut line).unwrap()>0);
        let frame: Value = serde_json::from_str(&line).unwrap();
        if frame["type"] == "said" && frame["text"].as_str().is_some_and(|text| text.contains(words)) {
            assert_eq!(frame["kind"],"input_not_sent","{frame}");
            assert!(frame["input_id"].as_str().is_some_and(|id|id.starts_with("measured:")),"refusal has no input identity: {frame}");
            return frame;
        }
    }
}

#[test]
fn an_operator_message_refused_during_plan_review_has_a_trusted_not_sent_kind() {
    let f = Fixture::new("not-sent-plan");
    let provider = FakeProvider::start(vec![Reply::text("Gate: SCOPE\nDONE = the authentication fix lands.")]);
    configured(&f,&provider);
    let _daemon = f.start_daemon();
    let id = start(&f,None);
    let mode = request(&f,json!({"type":"mode.set","session_id":id,"mode":"deep-reasoning","activate":true}));
    assert_ne!(mode["type"],"error","{mode}");
    let mut page = event_page(&f,&id);
    input(&mut page,&id,"/plan on");
    wait(|| f.events().iter().any(|e| e["type"] == "plan_toggle"));
    input(&mut page,&id,"fix authentication");
    wait(|| f.events().iter().any(|e| e["type"] == "plan_review_requested"));
    let text = format!("{}\nsecond line", "same queued message ".repeat(300));
    let first = input(&mut page,&id,&text);
    let second = input(&mut page,&id,&text);
    assert_ne!(first,second);
    assert_eq!(not_sent(&mut page,"that message was not sent")["input_id"],first);
    assert_eq!(not_sent(&mut page,"that message was not sent")["input_id"],second);
    assert_eq!(provider.requests().len(),1);
}

#[test]
fn an_unrecorded_operator_message_has_a_trusted_not_sent_kind() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new("not-sent-log");
    let provider = FakeProvider::start(vec![Reply::text("Must not be asked.")]);
    configured(&f,&provider);
    let _daemon = f.start_daemon();
    let id = start(&f,None);
    let mut page = event_page(&f,&id);
    let log = f.home().join("sessions").join(&id).join("events.jsonl");
    std::fs::set_permissions(&log,std::fs::Permissions::from_mode(0o444)).unwrap();
    let idle = input(&mut page,&id,"identical message");
    let queued = input(&mut page,&id,"identical message");
    assert_ne!(idle,queued);
    let refused = not_sent(&mut page,"Your message was not sent");
    assert_eq!(refused["input_id"],idle);
    assert_ne!(refused["input_id"],queued);
    assert_eq!(not_sent(&mut page,"Your message was not sent")["input_id"],queued);
    std::fs::set_permissions(&log,std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(provider.requests().is_empty());
}

#[test]
fn queued_input_dropped_when_the_session_ends_has_a_trusted_not_sent_kind() {
    let f = Fixture::new("not-sent-ended");
    let provider = FakeProvider::start(vec![Reply::tool("Write",r#"{"path":"must-not-write","content":"denied"}"#)]);
    configured(&f,&provider);
    let _daemon = f.start_daemon();
    let id = start(&f,Some("ask before writing"));
    wait(|| f.events().iter().any(|event| event["type"] == "perm_request"));
    let mut page = event_page(&f,&id);
    let queued = input(&mut page,&id,"queued until the question is answered");
    let other = input(&mut page,&id,"queued until the question is answered");
    assert_ne!(queued,other);
    let killed = request(&f,json!({"type":"kill","session_id":id,"force":false}));
    assert_ne!(killed["type"],"error","{killed}");
    assert_eq!(not_sent(&mut page,"message was not sent: the session ended")["input_id"],queued);
    assert!(!f.project().join("must-not-write").exists());
}

#[test]
fn a_queued_identity_survives_an_askuser_answer_and_is_not_replaced_by_that_answer() {
    let f = Fixture::new("not-sent-after-ask");
    let provider = FakeProvider::start_concurrent(vec![
        Reply::tool("AskUser",r#"{"question":"Ready to review the plan?"}"#),
        Reply::text("Gate: SCOPE\nDONE = the authentication fix lands."),
    ],Duration::from_millis(200));
    configured(&f,&provider);
    let _daemon = f.start_daemon();
    let id = start(&f,None);
    assert_ne!(request(&f,json!({"type":"mode.set","session_id":id,"mode":"deep-reasoning","activate":true}))["type"],"error");
    let mut page = event_page(&f,&id);
    input(&mut page,&id,"/plan on");
    wait(|| f.events().iter().any(|event| event["type"]=="plan_toggle"));
    input(&mut page,&id,"ask before reviewing");
    let queued = input(&mut page,&id,"queued while the answer is awaited");
    let question = loop {
        let mut line = String::new(); assert!(page.read_line(&mut line).unwrap()>0);
        let frame: Value = serde_json::from_str(&line).unwrap();
        if frame["type"]=="said" && frame["text"].as_str().is_some_and(|text|text.contains("Ready to review")) {
            assert!(frame["input_id"].is_null() && frame["kind"]==resolute::cli::ui::screen::AN_AGENTS_QUESTION,"{frame}");
            break request(&f,json!({"type":"status","session_id":id}))["data"]["question"].clone();
        }
    };
    writeln!(page.get_mut(),"{}",json!({"type":"answer","session_id":id,"text":"yes","secret":false,"question":question})).unwrap();
    assert_eq!(not_sent(&mut page,"that message was not sent")["input_id"],queued);
    assert_eq!(provider.requests().len(),2);
}

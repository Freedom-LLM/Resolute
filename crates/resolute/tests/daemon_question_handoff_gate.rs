mod common;

use common::{BIN, FakeProvider, Fixture, Reply};
use resolute::daemon::protocol::{Asked, ClientMessage, ServerMessage, View};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[track_caller]
fn wait(mut ready: impl FnMut() -> bool) {
    let by = Instant::now() + Duration::from_secs(20);
    while !ready() {
        assert!(Instant::now() < by, "the session did not reach the measured state");
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn connect(f: &Fixture) -> resolute::cli::client::Client {
    resolute::cli::client::Client::connect(&f.home().join("resolute.sock")).unwrap()
}
fn request(c: &resolute::cli::client::Client, message: ClientMessage) -> serde_json::Value {
    c.request(&message, |frame| match frame {
        ServerMessage::Reply { data } => Some(Ok(data.clone())),
        _ => None,
    }).unwrap()
}
fn status(f: &Fixture, id: &str) -> serde_json::Value {
    request(&connect(f), ClientMessage::Status { session_id: id.into() })
}
fn attach(c: &resolute::cli::client::Client, id: &str) {
    c.request(&ClientMessage::SessionAttach { session_id:id.into(), view:View::Rendered, cols:80, rows:24 }, |frame| match frame {
        ServerMessage::Attached {..} => Some(Ok(())), _ => None,
    }).unwrap();
}
fn configure(f: &Fixture, p: &FakeProvider, extra: &str) {
    f.write_config(&format!("[[grants]]\ntool = \"AskUser\"\nscope = \"neutral:**\"\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[daemon]\nshutdown_grace_secs = 1\n{extra}", p.base_url()));
}
fn start(c: &resolute::cli::client::Client, f: &Fixture) -> String {
    request(c, ClientMessage::SessionStart {project_path:f.project().display().to_string(), model:"test/model".into(), detach:true, task:None, asked:Asked::default(), resume:None})["session_id"].as_str().unwrap().to_string()
}
fn answer(f: &Fixture, id: &str) {
    let answer = f.cli_stdin(&["attach", common::ANSWERS_ON_STDIN, id], "handoff answer\ny\n");
    assert!(answer.ok, "{}{}", answer.stdout, answer.stderr);
    assert!(answer.stdout.contains("Keep this question open?"), "the next attach did not replay the open question: {}", answer.stdout);
    assert!(f.project().join("guarded.txt").exists(), "the answered question did not resume its guarded write: {}{}", answer.stdout, answer.stderr);
}

#[test]
fn a_question_survives_the_attached_clients_ctrl_c_and_the_next_attach_answers_it() {
    let f=Fixture::new("question-handoff");
    let p=FakeProvider::start(vec![Reply::tool("AskUser", "{\"question\":\"Keep this question open?\"}"), Reply::tool("Write", "{\"path\":\"guarded.txt\",\"content\":\"answered\"}"), Reply::text("Delivered.")]);
    configure(&f,&p,"");
    let _daemon=f.start_daemon();
    let creator=connect(&f); let id=start(&creator,&f); drop(creator);
    let first=connect(&f); attach(&first,&id);
    first.send(&ClientMessage::Input {input_id: None, session_id:id.clone(),text:"ask before the write".into()}).unwrap();
    wait(|| status(&f,&id)["asking"]==true);
    first.send(&ClientMessage::Keys {session_id:id.clone(),bytes:vec![3],typed:false}).unwrap();
    drop(first);
    wait(|| status(&f,&id)["clients"]==0);
    std::thread::sleep(Duration::from_millis(300));
    let held=status(&f,&id);
    assert_eq!(held["asking"],true,"the attached terminal declined the open question: {held}");
    assert_eq!(held["state"],"waiting_user_input","the detached question no longer waits: {held}");
    assert!(!f.project().join("guarded.txt").exists());
    answer(&f,&id);
}

#[test]
fn a_woken_agent_with_no_client_parks_its_question_and_an_attach_resumes_it() {
    let f=Fixture::new("wake-question-handoff");
    let p=FakeProvider::start(vec![Reply::tool("AskUser", "{\"question\":\"Keep this question open?\"}"), Reply::tool("Write", "{\"path\":\"guarded.txt\",\"content\":\"answered\"}"), Reply::text("Delivered.")]);
    configure(&f,&p,"");
    let package=f.root.join("package");std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("resolute.toml"),format!("[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Checks a wake\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"researcher\"\npersona = \"Check the work.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n[access]\nprojects = [{:?}]\n",f.project().display().to_string())).unwrap();
    assert!(f.cli(&["agent","install",package.to_str().unwrap()]).ok);
    assert!(f.cli(&["agent","activate","scout"]).ok);
    let wake=common::processes::Owned::adopt(Command::new(BIN).args(["agent","wake","scout","--about","ask first"]).env("RESOLUTE_HOME",f.home()).current_dir(f.project()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
    let layout=resolute::storage::Layout::at(f.home());
    wait(|| !resolute::cli::sessions_cmd::scan(&layout).is_empty());
    let id=resolute::cli::sessions_cmd::scan(&layout).last().unwrap().id.clone();
    wait(|| connect(&f).request(&ClientMessage::Status { session_id: id.clone() }, |frame| match frame {
        ServerMessage::Reply { data } => Some(Ok(data.clone())),
        _ => None,
    }).is_ok_and(|row| row["asking"]==true));
    assert_eq!(status(&f,&id)["state"],"waiting_user_input");
    let sessions=f.cli(&["sessions"]).all();
    assert!(sessions.contains(&id) && sessions.contains("waiting_user_input"),"the waiting wake is not visible in sessions: {sessions}");
    let listed=request(&connect(&f),ClientMessage::List {all:false});
    assert!(listed.to_string().contains("waiting_on_question") && listed.to_string().contains(&id),"the dashboard protocol does not name the waiting question: {listed}");
    assert!(!f.project().join("guarded.txt").exists());
    answer(&f,&id);
    assert!(wake.output().unwrap().status.success());
}


#[test]
fn control_an_idle_prompt_stays_live_when_its_terminal_leaves() {
    let f=Fixture::new("idle-handoff-control");
    let p=FakeProvider::start(vec![Reply::text("Unused control.")]);
    configure(&f,&p,"");
    let _daemon=f.start_daemon();
    let creator=connect(&f);let id=start(&creator,&f);drop(creator);
    let first=connect(&f);attach(&first,&id);
    wait(|| status(&f,&id)["input_waiting"]==true);
    assert_eq!(status(&f,&id)["asking"],false);
    first.send(&ClientMessage::Keys {session_id:id.clone(),bytes:vec![3],typed:false}).unwrap();drop(first);
    wait(|| status(&f,&id)["clients"]==0);
    std::thread::sleep(Duration::from_millis(300));
    let left=status(&f,&id);
    assert_eq!(left["worker_running"],true,"an idle session was stopped when its terminal left: {left}");
    assert_eq!(left["state"],"waiting_user_input","an idle session left by its terminal is not waiting for input: {left}");
    assert_eq!(left["asking"],false,"{left}");
}

#[test]
fn control_the_operators_minute_window_lapses_a_detached_question_unanswered() {
    let f=Fixture::new("question-minute-control");
    let p=FakeProvider::start(vec![Reply::tool("AskUser", "{\"question\":\"Keep this question open?\"}"),Reply::text("Window elapsed.")]);
    configure(&f,&p,"\n[limits]\nquestion_timeout_minutes = 1\n");
    let _daemon=f.start_daemon();
    let creator=connect(&f);let id=start(&creator,&f);drop(creator);
    let first=connect(&f);attach(&first,&id);
    first.send(&ClientMessage::Input {input_id: None, session_id:id.clone(),text:"ask then wait".into()}).unwrap();
    wait(|| status(&f,&id)["asking"]==true);
    let started=Instant::now();
    first.send(&ClientMessage::Keys {session_id:id.clone(),bytes:vec![3],typed:false}).unwrap();drop(first);
    let events=f.home().join("sessions").join(&id).join("events.jsonl");
    loop {
        let found=common::reads::must_read(&events).lines().filter_map(|line|serde_json::from_str::<serde_json::Value>(line).ok()).find(|event|event["type"]=="tool_result" && event["payload"]["tool"]=="AskUser");
        if let Some(result)=found {
            assert!(started.elapsed()>=Duration::from_secs(55),"the operator window lapsed early: {result}");
            assert_eq!(result["payload"]["success"],false,"{result}");break;
        }
        assert!(started.elapsed()<Duration::from_secs(85),"the one-minute question never lapsed");
        std::thread::sleep(Duration::from_millis(100));
    }
}


#[test]
fn a_wake_the_daemon_cannot_take_stays_queued_until_its_socket_is_fixed() {
    let f=Fixture::new("wake-queue-refusal");
    let p=FakeProvider::start(vec![Reply::text("Queued work resumed.")]);
    configure(&f,&p,"");
    let package=f.root.join("package");std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("resolute.toml"),"[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Checks a wake\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"researcher\"\npersona = \"Check the work.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n").unwrap();
    assert!(f.cli(&["agent","install",package.to_str().unwrap()]).ok);
    assert!(f.cli(&["agent","activate","scout"]).ok);
    let denied=f.root.join("not-a-directory");std::fs::write(&denied,"file").unwrap();
    let config=common::reads::must_read(&f.home().join("config.toml")).replace("shutdown_grace_secs = 1",&format!("shutdown_grace_secs = 1\nsocket_path = \"{}/control.sock\"",denied.display()));
    f.write_config(&config);
    let refused=f.cli(&["agent","wake","scout","--about","durable task marker"]);
    assert!(!refused.ok,"a wake ran despite an unbindable daemon socket");
    assert!(refused.all().contains("operator"),"the refusal names no operator remedy: {}",refused.all());
    let layout=resolute::storage::Layout::at(f.home());
    let held=resolute::agents::waiting::waiting_for(&layout,"scout").unwrap();
    assert_eq!(held.waiting.len(),1,"the refused wake lost its queued work");
    assert!(format!("{:?}",held.waiting).contains("durable task marker"));
    configure(&f,&p,"");let _daemon=f.start_daemon();
    wait(|| !resolute::cli::sessions_cmd::scan(&layout).is_empty());
    wait(|| resolute::agents::waiting::waiting_for(&layout,"scout").unwrap().waiting.is_empty());
    let asked=Instant::now();
    while asked.elapsed()<Duration::from_secs(30) && !p.requests().iter().any(|request|request.to_string().contains("durable task marker")) { std::thread::sleep(Duration::from_millis(100)); }
    assert!(p.requests().iter().any(|request|request.to_string().contains("durable task marker")),"the recovered wake lost its instructions");
}


#[test]
fn a_claimed_wake_that_cannot_be_admitted_is_put_back_in_its_queue() {
    let f=Fixture::new("wake-claim-retained");
    let p=FakeProvider::start(vec![Reply::text("Deferred work resumed.")]);configure(&f,&p,"");
    let package=f.root.join("package");std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("resolute.toml"),"[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Checks a wake\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"researcher\"\npersona = \"Check the work.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n").unwrap();
    assert!(f.cli(&["agent","install",package.to_str().unwrap()]).ok);
    assert!(f.cli(&["agent","activate","scout"]).ok);
    assert!(f.cli(&["agent","pause","scout"]).ok);
    let layout=resolute::storage::Layout::at(f.home());
    let held=resolute::agents::waiting::Waiting { causal_depth: 0, wake:resolute::agents::schedule::Wake::ExternalEvent {producer:"deferred producer".into()},cwd:f.project(),replay:resolute::agents::waiting::Replay::Preload {reason:"retained claim marker".into()},priority:0};
    resolute::agents::waiting::hold_wake(&layout,"scout",held,resolute::storage::perms::Policy::default()).unwrap();
    let _daemon=f.start_daemon();
    let _=request(&connect(&f),ClientMessage::AgentWake {project_path:f.project().display().to_string(),agent:"scout".into(),source:"waiting".into(),args:serde_json::json!({})});
    assert_eq!(resolute::agents::waiting::waiting_for(&layout,"scout").unwrap().waiting.len(),1,"admission destroyed a claimed wake");
    assert!(f.cli(&["agent","resume","scout"]).ok);
    wait(|| p.requests().iter().any(|request|request.to_string().contains("retained claim marker")));
    wait(|| resolute::agents::waiting::waiting_for(&layout,"scout").unwrap().waiting.is_empty());
}

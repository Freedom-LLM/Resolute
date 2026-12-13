mod common;

use std::io::{BufRead, BufReader, Write};

use common::{FakeProvider, Fixture, Reply};
use serde_json::{Value, json};

fn ask(socket: &std::path::Path, message: Value) -> Value {
    let stream = std::os::unix::net::UnixStream::connect(socket).expect("the daemon socket");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    for line in BufReader::new(&stream).lines() {
        let frame: Value = serde_json::from_str(&line.expect("a frame")).expect("json");
        if frame["type"] == "reply" || frame["type"] == "error" {
            return frame;
        }
    }
    panic!("the daemon closed without answering {message}");
}

fn log_lines(project: &std::path::Path) -> Vec<Value> {
    common::reads::must_read(&project.join(".resolute").join("project-log.jsonl"))
        .lines()
        .map(|line| serde_json::from_str(line).expect("a log line is json"))
        .collect()
}

fn log_records(project: &std::path::Path) -> Vec<Value> {
    log_lines(project).into_iter().filter(|line| line["seq"] != 0).collect()
}

#[test]
fn a_new_projects_log_begins_with_the_line_that_says_it_was_made_and_nothing_else_is_numbered_zero() {
    let fixture = Fixture::new("project-birth-line");
    fixture.made_a_project(&fixture.project());
    let lines = log_lines(fixture.project().as_path());
    assert_eq!(lines.len(), 1, "a project with no card holds more than its birth line: {lines:?}");
    assert_eq!((lines[0]["seq"].clone(), lines[0]["by"]["kind"].clone(), lines[0]["text"].clone()), (json!(0), json!("daemon"), json!("This project was made here.")), "the first line of a new project's log is not the daemon's birth line: {lines:?}");
}

#[test]
fn the_four_actions_over_the_socket_make_the_board_the_page_reads() {
    let fixture = Fixture::new("project-board");
    fixture.made_a_project(&fixture.project());
    fixture.write_config(
        "[operator]\nname = \"ops person\"\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"tk-board-0001\"\n",
    );
    let _daemon = fixture.start_daemon();
    let socket = fixture.home().join("resolute.sock");
    let project = fixture.project().display().to_string();
    let send = |message: Value| {
        let mut message = message;
        message["project_path"] = json!(project);
        ask(&socket, message)
    };

    let empty = send(json!({"type": "project.board"}));
    assert_eq!(empty["type"], "reply", "{empty}");
    assert_eq!(empty["data"]["goals"], json!([]), "{empty}");

    let goal = send(json!({"type": "project.add", "title": "Ship the page"}));
    let goal_id = goal["data"]["card"].as_str().unwrap_or_else(|| panic!("a goal id: {goal}")).to_string();
    let card = send(json!({
        "type": "project.add",
        "title": "Draw the board",
        "parent": goal_id,
        "checks": ["renders", {"text": "looks right", "person": true}],
        "by": {"kind": "agent", "name": "forged"},
    }));
    let card_id = card["data"]["card"].as_str().unwrap_or_else(|| panic!("a card id: {card}")).to_string();
    assert_eq!(
        card["data"]["ignored_fields"],
        json!(["by"]),
        "a request named who acted and was not told the name was not read: {card}"
    );
    let assigned = send(json!({"type": "project.assign", "card": card_id, "owner": {"kind": "agent", "name": "Worker"}}));
    assert_eq!(assigned["type"], "reply", "{assigned}");
    let checked = send(json!({"type": "project.check", "card": card_id, "index": 0, "proof": "screenshot"}));
    assert_eq!(checked["type"], "reply", "{checked}");
    let wrong = send(json!({"type": "project.check", "card": card_id, "index": 7}));
    assert_eq!(wrong["type"], "error", "a check that does not exist was recorded: {wrong}");
    assert!(wrong["message"].as_str().unwrap_or("").contains("no check 7"), "{wrong}");

    let board = send(json!({"type": "project.board"}));
    let data = &board["data"];
    let row = &data["goals"][0];
    assert_eq!(row["id"], goal_id.as_str(), "{board}");
    let drawn = &row["cards"][0];
    assert_eq!(drawn["column"], "waiting", "only the person's check remains: {drawn}");
    assert_eq!(drawn["checks"][0]["proof"], "screenshot");
    assert_eq!(row["progress"], json!({"passed": 1, "total": 2, "percent": 50, "partial":false}));
    assert_eq!(data["needs_you"][0]["kind"], "review", "{}", data["needs_you"]);
    assert_eq!(data["owners"][0]["owner"]["name"], "Worker");

    let records = log_records(fixture.project().as_path());
    assert_eq!(records.len(), 4, "the refused check was recorded: {records:?}");
    assert!(
        records.iter().all(|record| record["by"]["kind"] == "person" && record["by"]["name"] == "ops person"),
        "the daemon did not stamp the operator, by the name they gave, as who acted: {records:?}"
    );

    let report = send(json!({"type": "project.report", "card": card_id}));
    assert_eq!(report["data"]["records"].as_array().map(Vec::len), Some(3), "{report}");
    assert_eq!(report["data"]["goal"], goal_id.as_str());
}

#[test]
fn an_agent_cannot_write_the_project_log_with_its_file_tools() {
    let fixture = Fixture::new("project-log-write");
    fixture.made_a_project(&fixture.project());
    let log = fixture.project().join(".resolute").join("project-log.jsonl");
    let forged = "{\"seq\":1,\"action\":\"add\",\"card\":\"c1\",\"title\":\"forged\"}";
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", &json!({"path": log.display().to_string(), "content": forged}).to_string()),
        Reply::tool("Project", "{\"action\":\"add\",\"title\":\"Through the tool\"}"),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"tk-board-0003\"\n\n\
         [[grants]]\ntool = \"Write\"\nscope = \"write:**\"\n\n\
         [[grants]]\ntool = \"Project\"\nscope = \"write:**\"\n",
        provider.base_url(),
    ));
    let run = fixture.cli_stdin(&["run", "write the log"], "");
    let records = log_records(fixture.project().as_path());
    assert!(
        !records.iter().any(|record| record["title"] == "forged"),
        "the Write tool put a line in the project's log:\n{}",
        run.all()
    );
    assert!(
        records.iter().any(|record| record["title"] == "Through the tool"),
        "the control: the Project tool did not record its add:\n{}",
        run.all()
    );
}

#[test]
fn an_agent_adds_to_the_same_log_with_the_project_tool() {
    let fixture = Fixture::new("project-tool");
    fixture.made_a_project(&fixture.project());
    let provider = FakeProvider::start(vec![
        Reply::tool("Project", "{\"action\":\"add\",\"title\":\"Laid out by the agent\"}"),
        Reply::tool("Project", "{\"action\":\"board\"}"),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"tk-board-0002\"\n\n\
         [[grants]]\ntool = \"Project\"\nscope = \"write:**\"\n\n\
         [[grants]]\ntool = \"Project\"\nscope = \"read:**\"\n",
        provider.base_url(),
    ));
    let run = fixture.cli_stdin(&["run", "lay out the goals"], "");
    let records = log_records(fixture.project().as_path());
    assert_eq!(records.len(), 1, "the agent's add is not in the project's log:\n{}", run.all());
    assert_eq!(records[0]["by"]["kind"], "agent", "{records:?}");
    assert!(
        records[0]["by"]["session_id"].as_str().is_some_and(|id| id.starts_with("s_")),
        "the record does not name the session that acted: {records:?}"
    );
    let answered = provider.requests();
    let carried = answered
        .iter()
        .any(|request| request.to_string().contains("Laid out by the agent") && request.to_string().contains("\\\"goals\\\""));
    assert!(carried, "the board the tool read did not reach the model:\n{}", run.all());
}

#[test]
fn a_project_made_from_the_page_is_listed_at_once_and_its_log_reads_back() {
    let fixture = Fixture::new("project-create");
    let folder = fixture.root.join("work");
    fixture.write_config(&format!(
        "[stores]\nprojects = \"{}\"\n\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"tk-board-0004\"\n",
        folder.display()
    ));
    let _daemon = fixture.start_daemon();
    let socket = fixture.home().join("resolute.sock");
    let made = ask(&socket, json!({"type": "project.create", "name": "Garden", "template": "writing"}));
    let root = made["data"]["project_path"].as_str().unwrap_or_else(|| panic!("no project made: {made}")).to_string();
    assert_eq!(made["data"]["created"], true, "{made}");
    assert!(std::path::Path::new(&root).starts_with(std::fs::canonicalize(&folder).expect("the folder")), "{root}");
    assert!(std::path::Path::new(&root).join("drafts").is_dir(), "the template's folders were not made");
    let listed = ask(&socket, json!({"type": "projects"}));
    assert!(
        listed["data"]["projects"].as_array().expect("projects").iter().any(|row| row["path"] == root.as_str()),
        "a project with no session yet is not listed: {listed}"
    );
    for title in ["One", "Two", "Three"] {
        ask(&socket, json!({"type": "project.add", "project_path": root, "title": title}));
    }
    let page = ask(&socket, json!({"type": "project.log", "project_path": root, "limit": 2}));
    let titles: Vec<&str> = page["data"]["records"].as_array().expect("records").iter().filter_map(|record| record["title"].as_str()).collect();
    assert_eq!(titles, vec!["Three", "Two"], "{page}");
    assert_eq!(page["data"]["more"], true);
    let refused = ask(&socket, json!({"type": "project.create", "name": "a/b"}));
    assert_eq!(refused["type"], "error", "a name that is not a plain folder name made a project: {refused}");
}

#[test]
fn what_is_asked_of_a_project_goes_to_one_coordinator_that_opens_on_the_board() {
    let fixture = Fixture::new("project-ask");
    fixture.made_a_project(&fixture.project());
    let provider = FakeProvider::start(vec![Reply::text("On it."), Reply::text("Noted.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"tk-board-0005\"\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let socket = fixture.home().join("resolute.sock");
    let project = fixture.project().display().to_string();
    ask(&socket, json!({"type": "project.add", "project_path": project, "title": "Launch"}));
    ask(&socket, json!({"type": "project.note", "project_path": project, "kind": "handoff", "text": "Quotes are next."}));
    let first = ask(&socket, json!({"type": "project.ask", "project_path": project, "text": "Get three quotes"}));
    assert_eq!(first["data"]["started"], true, "{first}");
    let id = first["data"]["session_id"].as_str().expect("a coordinator").to_string();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while provider.requests().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let opened = provider.requests().first().map(|request| request.to_string()).unwrap_or_default();
    assert!(
        opened.contains("Get three quotes") && opened.contains("Quotes are next.") && opened.contains("Launch"),
        "the coordinator did not open on what was asked, the handoff and the board:\n{opened}"
    );
    let second = ask(&socket, json!({"type": "project.ask", "project_path": project, "text": "And a fourth"}));
    assert_eq!(second["data"]["started"], false, "a second request started a second coordinator: {second}");
    assert_eq!(second["data"]["session_id"], id.as_str());
    let board = ask(&socket, json!({"type": "project.board", "project_path": project}));
    assert_eq!(board["data"]["project"]["coordinator"]["session_id"], id.as_str(), "{board}");
    assert!(board["data"]["project"]["coordinator"]["state"].is_string(), "the coordinator's state is not on the board: {board}");
    assert_eq!(board["data"]["project"]["coordinator"]["last_turn_failed"], false, "{board}");
}

#[test]
fn a_request_waits_while_the_coordinator_waits_on_its_own_question() {
    let fixture = Fixture::new("project-ask-asking");
    fixture.made_a_project(&fixture.project());
    let provider = FakeProvider::start(vec![
        Reply::tool("AskUser", "{\"question\":\"Which supplier first?\"}"),
        Reply::text("Noted."),
        Reply::text("On the second request."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"tk-board-0009\"\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let socket = fixture.home().join("resolute.sock");
    let project = fixture.project().display().to_string();
    let first = ask(&socket, json!({"type": "project.ask", "project_path": project, "text": "Get quotes"}));
    let id = first["data"]["session_id"].as_str().expect("a coordinator").to_string();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut status = Value::Null;
    while std::time::Instant::now() < deadline {
        status = ask(&socket, json!({"type": "status", "session_id": id}));
        if status["data"]["asking"] == true {
            break;
        }
        if status["data"]["waiting_permission"] == true {
            let call = status["data"]["pending_call_id"].as_str().unwrap_or("").to_string();
            ask(&socket, json!({"type": "perm.decide", "session_id": id, "call_id": call, "answer": "once"}));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(status["data"]["asking"], true, "the coordinator never asked its question, so nothing was measured: {status}");
    let held = ask(&socket, json!({"type": "project.ask", "project_path": project, "text": "And a fourth"}));
    assert_eq!(held["type"], "error", "a request went to a coordinator waiting on its own question: {held}");
    assert!(held["message"].as_str().unwrap_or("").contains("its own question"), "{held}");
    assert!(
        !provider.requests().iter().any(|request| request.to_string().contains("And a fourth")),
        "the held request reached the model anyway"
    );
    let attached = std::os::unix::net::UnixStream::connect(&socket).expect("the daemon socket");
    attached.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    (&attached).write_all(format!("{}\n", json!({"type": "session.attach", "session_id": id, "view": "events"})).as_bytes()).unwrap();
    let mut lines = BufReader::new(&attached).lines();
    while let Some(Ok(line)) = lines.next() {
        if line.contains("\"attached\"") {
            break;
        }
    }
    (&attached).write_all(format!("{}\n", json!({"type": "answer", "session_id": id, "text": "Acme", "secret": false})).as_bytes()).unwrap();
    let deadline_answered = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::time::Instant::now() < deadline_answered {
        let now = ask(&socket, json!({"type": "status", "session_id": id}));
        if now["data"]["asking"] == false {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let mut taken = Value::Null;
    while std::time::Instant::now() < deadline + std::time::Duration::from_secs(20) {
        taken = ask(&socket, json!({"type": "project.ask", "project_path": project, "text": "Now the fourth"}));
        if taken["type"] == "reply" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    assert_eq!(taken["type"], "reply", "the control: once answered, the coordinator still refused a request: {taken}");
    assert_eq!(taken["data"]["session_id"], id.as_str(), "{taken}");
}

#[test]
fn a_coordinator_that_ended_without_a_handoff_leaves_one_for_the_next() {
    let fixture = Fixture::new("project-shift");
    fixture.made_a_project(&fixture.project());
    let provider = FakeProvider::start(vec![Reply::text("On it."), Reply::text("Fresh shift.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"tk-board-0006\"\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let socket = fixture.home().join("resolute.sock");
    let project = fixture.project().display().to_string();
    let first = ask(&socket, json!({"type": "project.ask", "project_path": project, "text": "Start"}));
    let id = first["data"]["session_id"].as_str().expect("a coordinator").to_string();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while provider.requests().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    ask(&socket, json!({"type": "kill", "session_id": id}));
    let mut second = Value::Null;
    while std::time::Instant::now() < deadline + std::time::Duration::from_secs(20) {
        second = ask(&socket, json!({"type": "project.ask", "project_path": project, "text": "Carry on"}));
        if second["data"]["started"] == true {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    assert_eq!(second["data"]["started"], true, "the ended coordinator was still taken as running: {second}");
    let records = log_records(fixture.project().as_path());
    assert!(
        records.iter().any(|record| record["kind"] == "handoff" && record["by"]["kind"] == "daemon" && record["text"].as_str().is_some_and(|text| text.contains(id.as_str()))),
        "the shift that left no handoff was given none: {records:?}"
    );
}

#[test]
fn a_cards_report_names_the_files_its_session_wrote() {
    let fixture = Fixture::new("project-files");
    fixture.made_a_project(&fixture.project());
    let written = fixture.project().join("notes.txt");
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", &json!({"path": written.display().to_string(), "content": "hello\n"}).to_string()),
        Reply::text("Done."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"tk-board-0007\"\n\n\
         [[grants]]\ntool = \"Write\"\nscope = \"write:**\"\n",
        provider.base_url()
    ));
    let run = fixture.cli_stdin(&["run", "write the notes"], "");
    let session = fixture
        .events()
        .first()
        .and_then(|event| event["session"].as_str().map(str::to_string))
        .unwrap_or_else(|| panic!("no session ran:\n{}", run.all()));
    let _daemon = fixture.start_daemon();
    let socket = fixture.home().join("resolute.sock");
    let project = fixture.project().display().to_string();
    let goal = ask(&socket, json!({"type": "project.add", "project_path": project, "title": "Notes"}));
    let card = ask(&socket, json!({"type": "project.add", "project_path": project, "title": "Write notes", "parent": goal["data"]["card"], "checks": ["written"]}));
    let id = card["data"]["card"].as_str().expect("a card").to_string();
    ask(&socket, json!({"type": "project.assign", "project_path": project, "card": id, "owner": {"kind": "agent", "name": "Writer"}, "session_id": session}));
    let report = ask(&socket, json!({"type": "project.report", "project_path": project, "card": id}));
    let files: Vec<&str> = report["data"]["files"].as_array().expect("files").iter().filter_map(Value::as_str).collect();
    assert!(
        files.iter().any(|file| file.ends_with("notes.txt")),
        "the card's report does not name the file its session wrote: {report}"
    );
}

#[test]
fn two_requests_at_once_start_one_coordinator() {
    let fixture = Fixture::new("project-ask-race");
    fixture.made_a_project(&fixture.project());
    let provider = FakeProvider::start(vec![Reply::text("One."), Reply::text("Two."), Reply::text("Three.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"tk-board-0008\"\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let socket = fixture.home().join("resolute.sock");
    let project = fixture.project().display().to_string();
    let replies: Vec<Value> = (0..4)
        .map(|at| {
            let socket = socket.clone();
            let project = project.clone();
            std::thread::spawn(move || ask(&socket, json!({"type": "project.ask", "project_path": project, "text": format!("Ask {at}")})))
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|held| held.join().expect("an ask"))
        .collect();
    let started = replies.iter().filter(|reply| reply["data"]["started"] == true).count();
    let ids: std::collections::BTreeSet<&str> = replies.iter().filter_map(|reply| reply["data"]["session_id"].as_str()).collect();
    assert_eq!((started, ids.len()), (1, 1), "requests at once started more than one coordinator: {replies:?}");
}

#[test]
fn a_projects_own_settings_are_read_and_written_and_yours_are_refused() {
    let fixture = Fixture::new("project-settings");
    fixture.write_config(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"tk-board-0009\"\n",
    );
    let _daemon = fixture.start_daemon();
    let socket = fixture.home().join("resolute.sock");
    let project = fixture.project().display().to_string();
    let set = ask(&socket, json!({"type": "project.setting.set", "project_path": project, "key": "max_turns", "value": "7"}));
    assert_eq!(set["type"], "reply", "{set}");
    let written = common::reads::must_read(&fixture.project().join(".resolute").join("config.toml"));
    assert!(written.contains("max_turns = 7"), "the project's settings file does not hold it:\n{written}");
    let read = ask(&socket, json!({"type": "project.settings", "project_path": project}));
    let row = read["data"]["settings"].as_array().expect("settings").iter().find(|row| row["key"] == "max_turns").cloned();
    assert_eq!(row.map(|row| row["value"].clone()), Some(json!(7)), "{read}");
    let no_mode = ask(&socket, json!({"type": "project.setting.set", "project_path": project, "key": "default_mode", "value": "not-a-mode"}));
    assert_eq!(no_mode["type"], "error", "a project's default mode was set to a mode that does not exist: {no_mode}");
    let refused = ask(&socket, json!({"type": "project.setting.set", "project_path": project, "key": "sandbox", "value": "false"}));
    assert_eq!(refused["type"], "error", "a project switched off your sandbox: {refused}");
    assert!(refused["message"].as_str().unwrap_or("").contains("not a project's to set"), "{refused}");
    assert!(
        !read["data"]["settings"].as_array().expect("settings").iter().any(|row| row["key"] == "sandbox"),
        "a key the project may not set was offered: {read}"
    );
}

#[test]
fn a_coordinator_whose_context_is_nearly_full_hands_over_to_a_fresh_one() {
    let fixture = Fixture::new("project-full");
    fixture.made_a_project(&fixture.project());
    let provider = FakeProvider::start(vec![Reply::text_at_tokens("On it.", 160_000), Reply::text("Fresh."), Reply::text("Again.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"tk-board-0010\"\ncontext_length = 200000\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let socket = fixture.home().join("resolute.sock");
    let project = fixture.project().display().to_string();
    let first = ask(&socket, json!({"type": "project.ask", "project_path": project, "text": "Start"}));
    let id = first["data"]["session_id"].as_str().expect("a coordinator").to_string();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let status = ask(&socket, json!({"type": "status", "session_id": id}));
        if status["data"]["readouts"]["context_used"].as_f64().is_some_and(|used| used >= 150_000.0) || std::time::Instant::now() > deadline {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let second = ask(&socket, json!({"type": "project.ask", "project_path": project, "text": "Carry on"}));
    assert_eq!(second["data"]["started"], true, "a coordinator with a nearly full context kept the shift: {second}");
    assert_ne!(second["data"]["session_id"], id.as_str(), "{second}");
}

#[test]
fn a_coordinator_mid_turn_keeps_the_request_until_its_turn_ends() {
    let fixture = Fixture::new("project-full-busy");
    fixture.made_a_project(&fixture.project());
    let provider = FakeProvider::start_holding(
        vec![Reply::text_at_tokens("On it.", 160_000), Reply::text("Working."), Reply::text("Carrying on.")],
        1,
        std::time::Duration::from_secs(4),
    );
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"tk-board-0011\"\ncontext_length = 200000\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let socket = fixture.home().join("resolute.sock");
    let project = fixture.project().display().to_string();
    let first = ask(&socket, json!({"type": "project.ask", "project_path": project, "text": "Start"}));
    let id = first["data"]["session_id"].as_str().expect("a coordinator").to_string();
    let state = |wanted: &str| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let status = ask(&socket, json!({"type": "status", "session_id": id}));
            let full = status["data"]["readouts"]["context_used"].as_f64().is_some_and(|used| used >= 150_000.0);
            if full && status["data"]["state"] == wanted {
                return;
            }
            assert!(std::time::Instant::now() < deadline, "control: the coordinator was never {wanted} with a full context: {status}");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    };
    state("waiting_user_input");
    let stream = std::os::unix::net::UnixStream::connect(&socket).expect("the daemon socket");
    (&stream).write_all(format!("{}\n", json!({"type": "session.attach", "session_id": id, "view": "events"})).as_bytes()).unwrap();
    (&stream).write_all(format!("{}\n", json!({"type": "input", "session_id": id, "text": "Keep going"})).as_bytes()).unwrap();
    state("running");
    let second = ask(&socket, json!({"type": "project.ask", "project_path": project, "text": "Carry on"}));
    assert_eq!(
        second["data"]["session_id"],
        id.as_str(),
        "a fresh coordinator was started while the last one was still mid-turn, so two worked the board at once: {second}"
    );
    assert_eq!(second["data"]["started"], false, "{second}");
}

#[test]
fn a_coordinator_waiting_on_a_permission_keeps_the_request_and_the_question() {
    let fixture = Fixture::new("project-full-asking");
    fixture.made_a_project(&fixture.project());
    let target = fixture.project().join("written.txt").display().to_string();
    let provider = FakeProvider::start(vec![
        Reply::text_at_tokens("On it.", 160_000),
        Reply::tool("Write", &json!({"path": target, "content": "kept"}).to_string()),
        Reply::text("Written."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"tk-board-0012\"\ncontext_length = 200000\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let socket = fixture.home().join("resolute.sock");
    let project = fixture.project().display().to_string();
    let first = ask(&socket, json!({"type": "project.ask", "project_path": project, "text": "Start"}));
    let id = first["data"]["session_id"].as_str().expect("a coordinator").to_string();
    let state = |wanted: &str| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let status = ask(&socket, json!({"type": "status", "session_id": id}));
            let full = status["data"]["readouts"]["context_used"].as_f64().is_some_and(|used| used >= 150_000.0);
            if full && status["data"]["state"] == wanted {
                return status;
            }
            assert!(std::time::Instant::now() < deadline, "control: the coordinator was never {wanted} with a full context: {status}");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    };
    state("waiting_user_input");
    let stream = std::os::unix::net::UnixStream::connect(&socket).expect("the daemon socket");
    (&stream).write_all(format!("{}\n", json!({"type": "session.attach", "session_id": id, "view": "events"})).as_bytes()).unwrap();
    (&stream).write_all(format!("{}\n", json!({"type": "input", "session_id": id, "text": "Write the file"})).as_bytes()).unwrap();
    state("waiting_permission");
    let second = ask(&socket, json!({"type": "project.ask", "project_path": project, "text": "Carry on"}));
    assert_eq!(
        second["data"]["session_id"],
        id.as_str(),
        "a fresh coordinator was started while the last one waited on a permission question: {second}"
    );
    let after = ask(&socket, json!({"type": "status", "session_id": id}));
    assert_eq!(after["data"]["state"], "waiting_permission", "the operator's open question was canceled by a project request: {after}");
}

#[test]
fn a_session_names_who_last_sent_it_work() {
    let fixture = Fixture::new("held-by");
    let provider = FakeProvider::start(vec![Reply::text("One."), Reply::text("Two.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"tk-board-0011\"\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let socket = fixture.home().join("resolute.sock");
    let project = fixture.project().display().to_string();
    let stream = std::os::unix::net::UnixStream::connect(&socket).expect("the daemon socket");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
    let send = |message: Value| (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    send(json!({"type": "session.start", "project_path": project, "model": "test/model", "view": "events"}));
    let mut id = String::new();
    for line in lines.by_ref() {
        let frame: Value = serde_json::from_str(&line.expect("a frame")).expect("json");
        if frame["type"] == "reply" {
            id = frame["data"]["session_id"].as_str().expect("a session").to_string();
            break;
        }
    }
    let before = ask(&socket, json!({"type": "status", "session_id": id}));
    assert_eq!(before["data"]["held_by"], Value::Null, "a session nobody has sent work to names a holder: {before}");
    send(json!({"type": "input", "session_id": id, "text": "hello\n"}));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut held = Value::Null;
    while std::time::Instant::now() < deadline {
        held = ask(&socket, json!({"type": "status", "session_id": id}))["data"]["held_by"].clone();
        if !held.is_null() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(held, json!({"kind": "machine"}), "input from this machine did not make it the session's holder");
}

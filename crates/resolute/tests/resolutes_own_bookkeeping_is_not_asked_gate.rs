mod common;

use common::{FakeProvider, Fixture, Reply, events_of};

#[test]
fn the_sessions_own_task_list_report_memory_snapshot_and_canary_put_no_question() {
    let calls: Vec<(&str, String)> = vec![
        ("Todo", serde_json::json!({"action": "create", "tasks": [{"content": "check the build"}]}).to_string()),
        ("Report", serde_json::json!({"metric": "measured", "value": 1}).to_string()),
        ("memory", serde_json::json!({"action": "write", "topic": "notes", "description": "a note", "content": "kept"}).to_string()),
        ("Snapshot", serde_json::json!({"action": "capture", "name": "before"}).to_string()),
        ("Canary", serde_json::json!({"action": "kill", "name": "none-such"}).to_string()),
        ("Write", serde_json::json!({"path": "b.txt", "content": "written"}).to_string()),
    ];
    let provider = FakeProvider::start(vec![Reply::tools(&calls), Reply::text("Done.")]);
    let fixture = Fixture::new("ownbookkeeping");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url(),
    ));
    let run = fixture.cli_stdin(&["run"], "keep track\n");
    let events = fixture.events();
    let id_of = |tool: &str| {
        events_of(&events, "tool_call")
            .iter()
            .find(|call| call["payload"]["tool"] == tool)
            .and_then(|call| call["payload"]["call_id"].as_str())
            .unwrap_or_else(|| panic!("the session made no {tool} call:\n{}", run.all()))
            .to_string()
    };
    let asked: Vec<String> = events_of(&events, "perm_request")
        .iter()
        .filter_map(|request| request["payload"]["call_id"].as_str().map(str::to_string))
        .collect();
    assert!(asked.contains(&id_of("Write")), "the control failed: a write to a project file is not asked about, so this run measures nothing: {asked:?}");
    for tool in ["Todo", "Report", "memory", "Snapshot", "Canary"] {
        let id = id_of(tool);
        assert!(!asked.contains(&id), "{tool} acting on the session's own items put a question to the operator");
        let why = events_of(&events, "perm_grant")
            .into_iter()
            .find(|grant| grant["payload"]["call_id"] == id.as_str())
            .unwrap_or_else(|| panic!("the log does not say why {tool} was not asked"));
        assert_eq!(why["payload"]["scope"], "own_bookkeeping", "{tool}: {why}");
    }
}

#[test]
fn a_memory_write_over_a_topic_another_session_made_is_asked_and_a_new_one_is_not() {
    let fixture = Fixture::new("ownbookkeeping-memory");
    let write = |topic: &str| ("memory", serde_json::json!({"action": "write", "topic": topic, "description": "a note", "content": "kept"}).to_string());
    let session = |calls: Vec<(&str, String)>, answers: &str, topics_to_recall_from: bool| {
        let recall = topics_to_recall_from.then(|| Reply::text(""));
        let provider = FakeProvider::start(recall.into_iter().chain([Reply::tools(&calls), Reply::text("Done.")]).collect());
        fixture.write_config(&format!(
            "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
            provider.base_url(),
        ));
        let run = fixture.cli_stdin(&["run", "--no-setup", "--answers-on-stdin", "keep notes"], answers);
        assert!(run.all().contains("Done."), "{}", run.all());
    };
    session(vec![write("shared")], "", false);
    session(vec![write("shared"), write("fresh")], "y\n", true);
    let events = fixture.events();
    let second = events.iter().rev().find(|event| event["type"] == "session_start").and_then(|event| event["session"].as_str()).unwrap().to_string();
    let in_second: Vec<&serde_json::Value> = events.iter().filter(|event| event["session"] == second.as_str()).collect();
    let call_for = |topic: &str| in_second.iter().find(|event| event["type"] == "tool_call" && event["payload"]["args"]["topic"] == topic).and_then(|event| event["payload"]["call_id"].as_str()).unwrap_or_else(|| panic!("no write of {topic}")).to_string();
    let asked: Vec<&str> = in_second.iter().filter(|event| event["type"] == "perm_request").filter_map(|event| event["payload"]["call_id"].as_str()).collect();
    assert!(asked.contains(&call_for("shared").as_str()), "a write over a topic another session made was not asked about: {asked:?}");
    assert!(!asked.contains(&call_for("fresh").as_str()), "a new topic of the session's own was asked about: {asked:?}");
}

fn the_topic_file(root: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    for entry in common::reads::absent_or_list(root) {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = the_topic_file(&path, name) {
                return Some(found);
            }
        } else if path.file_name().is_some_and(|file| file.to_string_lossy() == name) {
            return Some(path);
        }
    }
    None
}

fn a_session_writing_its_topic_twice(tag: &str, edit_between: bool) -> (Vec<serde_json::Value>, String) {
    let write = |content: &str| Reply::tool("memory", &serde_json::json!({"action": "write", "topic": "ledger", "description": "a note", "content": content}).to_string());
    let provider = FakeProvider::start_holding(vec![write("first"), write("second"), Reply::text("Done.")], 1, std::time::Duration::from_secs(3));
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url(),
    ));
    let home = fixture.home();
    let editor = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while std::time::Instant::now() < deadline {
            if let Some(path) = the_topic_file(&home, "ledger.md") {
                if edit_between {
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    let held = std::fs::read_to_string(&path).unwrap();
                    std::fs::write(&path, format!("{held}\nAdded by hand.\n")).unwrap();
                }
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        false
    });
    let run = fixture.cli_stdin(&["run", "--no-setup", "--answers-on-stdin", "keep the ledger"], "y\n");
    assert!(editor.join().unwrap(), "the control failed: the first write made no topic file:\n{}", run.all());
    (fixture.events(), run.all())
}

#[test]
fn a_sessions_second_write_to_its_own_topic_is_not_asked_and_one_after_a_hand_edit_is() {
    let asked = |events: &[serde_json::Value]| events.iter().filter(|event| event["type"] == "perm_request" && event["payload"]["tool"] == "memory").count();
    let (kept, said) = a_session_writing_its_topic_twice("ownbookkeeping-twice", false);
    assert_eq!(asked(&kept), 0, "a session writing again the topic it wrote was asked:\n{said}");
    let (edited, said) = a_session_writing_its_topic_twice("ownbookkeeping-edited", true);
    assert_eq!(asked(&edited), 1, "a write over a topic edited by hand since this session wrote it was not asked:\n{said}");
}

#[test]
fn a_reminder_that_wakes_the_session_itself_is_asked_and_one_for_the_operator_is_not() {
    let at = jiff::Timestamp::now().checked_add(jiff::SignedDuration::from_hours(2)).unwrap().to_string();
    let calls: Vec<(&str, String)> = vec![
        ("Schedule", serde_json::json!({"action": "create", "title": "Wake me", "starts": at, "reminder_secs": 60, "remind": "agent"}).to_string()),
        ("Schedule", serde_json::json!({"action": "create", "title": "Tell the operator", "starts": at, "reminder_secs": 60}).to_string()),
    ];
    let later = jiff::Timestamp::now().checked_add(jiff::SignedDuration::from_hours(3)).unwrap().to_string();
    let moved = vec![("Schedule", serde_json::json!({"action": "update", "id": 1, "title": "Wake me later", "starts": later}).to_string())];
    let provider = FakeProvider::start(vec![Reply::tools(&calls), Reply::tools(&moved), Reply::text("Done.")]);
    let fixture = Fixture::new("ownbookkeeping-wake");
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n", provider.base_url()));
    let run = fixture.cli_stdin(&["run", "--no-setup", "--answers-on-stdin", "set them"], "y\ny\n");
    let events = fixture.events();
    let asked: Vec<String> = events_of(&events, "perm_request").iter().filter_map(|request| request["payload"]["call_id"].as_str().map(str::to_string)).collect();
    let call_for = |title: &str| events_of(&events, "tool_call").iter().find(|call| call["payload"]["args"]["title"] == title).and_then(|call| call["payload"]["call_id"].as_str().map(str::to_string)).unwrap_or_else(|| panic!("no call for {title}:\n{}", run.all()));
    assert!(asked.contains(&call_for("Wake me")), "a reminder that wakes the session was set unasked: {asked:?}");
    assert!(!asked.contains(&call_for("Tell the operator")), "control: an operator's reminder was asked: {asked:?}");
    let after_the_move: Vec<&serde_json::Value> = events.iter().skip_while(|event| !(event["type"] == "tool_call" && event["payload"]["args"]["title"] == "Wake me later")).skip(1).take_while(|event| event["type"] != "tool_call").collect();
    assert!(!after_the_move.is_empty(), "the control failed: the session never moved its reminder:\n{}", run.all());
    assert!(after_the_move.iter().any(|event| event["type"] == "perm_request"), "moving a reminder that wakes the session itself, without naming who it reminds, was not asked: {after_the_move:?}");
}

#[test]
fn a_session_changes_and_removes_what_it_made_unasked_and_is_asked_about_the_operators_event() {
    let fixture = Fixture::new("ownbookkeeping-events");
    let at = jiff::Timestamp::now().checked_add(jiff::SignedDuration::from_hours(3)).unwrap().to_string();
    let theirs = resolute::tools::schedule::keep_the_calendar(&fixture.home(), serde_json::json!({"action": "create", "title": "The operator's", "starts": at}).as_object().unwrap()).unwrap();
    let theirs_id = theirs["id"].as_i64().unwrap();
    let mine_id = theirs_id + 1;
    let calls = vec![
        Reply::tool("Schedule", &serde_json::json!({"action": "create", "title": "Mine", "starts": at}).to_string()),
        Reply::tool("Schedule", &serde_json::json!({"action": "update", "id": mine_id, "title": "Mine, moved"}).to_string()),
        Reply::tool("Schedule", &serde_json::json!({"action": "delete", "id": mine_id}).to_string()),
        Reply::tool("memory", &serde_json::json!({"action": "write", "topic": "scratch", "description": "a note", "content": "kept"}).to_string()),
        Reply::tool("memory", &serde_json::json!({"action": "remove", "topic": "scratch"}).to_string()),
        Reply::tool("Schedule", &serde_json::json!({"action": "delete", "id": theirs_id}).to_string()),
        Reply::text("Done."),
    ];
    let provider = FakeProvider::start(calls);
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n", provider.base_url()));
    let run = fixture.cli_stdin(&["run", "--no-setup", "--answers-on-stdin", "tidy up"], "n\n");
    let events = fixture.events();
    let mut asked_after: Vec<(serde_json::Value, bool)> = Vec::new();
    for event in &events {
        match event["type"].as_str() {
            Some("tool_call") => asked_after.push((event["payload"]["args"].clone(), false)),
            Some("perm_request") => if let Some(last) = asked_after.last_mut() { last.1 = true; },
            _ => {}
        }
    }
    assert_eq!(asked_after.len(), 6, "the session did not make all six calls:\n{}", run.all());
    for (index, (args, asked)) in asked_after.iter().enumerate().take(5) {
        assert!(!asked, "call {index} ({args}) on the session's own item was asked");
    }
    let asked = asked_after[5].1;
    assert!(asked, "deleting an event the operator made was not asked:\n{}", run.all());
}

#[test]
fn an_event_the_operator_edited_after_the_session_made_it_is_asked_before_it_is_deleted() {
    let fixture = Fixture::new("ownbookkeeping-edited-event");
    let at = jiff::Timestamp::now().checked_add(jiff::SignedDuration::from_hours(3)).unwrap().to_string();
    let provider = FakeProvider::start_holding(
        vec![
            Reply::tool("Schedule", &serde_json::json!({"action": "create", "title": "Mine", "starts": at}).to_string()),
            Reply::tool("Schedule", &serde_json::json!({"action": "delete", "id": 1}).to_string()),
            Reply::text("Done."),
        ],
        1,
        std::time::Duration::from_secs(3),
    );
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n", provider.base_url()));
    let home = fixture.home();
    let editor = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while std::time::Instant::now() < deadline {
            let listed = resolute::tools::schedule::keep_the_calendar(&home, serde_json::json!({"action": "get", "id": 1}).as_object().unwrap());
            if let Ok(event) = listed {
                std::thread::sleep(std::time::Duration::from_millis(200));
                let mut change = serde_json::json!({"action": "update", "id": 1, "notes": "the operator added this"});
                if let Some(version) = event.get("version") { change["version"] = version.clone(); }
                return resolute::tools::schedule::keep_the_calendar(&home, change.as_object().unwrap()).is_ok();
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        false
    });
    let run = fixture.cli_stdin(&["run", "--no-setup", "--answers-on-stdin", "tidy up"], "n\n");
    assert!(editor.join().unwrap(), "the control failed: the operator's edit was not made:\n{}", run.all());
    let events = fixture.events();
    let mut asked_after: Vec<bool> = Vec::new();
    for event in &events {
        match event["type"].as_str() {
            Some("tool_call") => asked_after.push(false),
            Some("perm_request") => if let Some(last) = asked_after.last_mut() { *last = true; },
            _ => {}
        }
    }
    assert_eq!(asked_after, vec![false, true], "the create was asked, or the delete of an event the operator edited since ran unasked:\n{}", run.all());
}

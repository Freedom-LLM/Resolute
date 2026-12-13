use resolute::{chronicle::turns::{assemble_run, Window}, events::Event};
use serde_json::{Value, json};

fn event(seq: u64, kind: &str, payload: Value) -> Event {
    let event = Event::new(seq, resolute::events::clock::now_iso8601(), "s_pair", kind, payload.as_object().unwrap().clone());
    resolute::events::validate(&event).unwrap();
    event
}

#[test]
fn reused_ids_do_not_swap_out_of_order_results_from_different_tools() {
    let events = vec![
        event(0, "session_start", json!({"project_path": "/fixture", "model_id": "fixture", "config_snapshot": {}, "pid": 1})),
        event(1, "user_msg", json!({"content": "fixture", "storage": "inline"})),
        event(2, "model_turn", json!({"turn": 1, "finish_reason": "tool_calls", "latency_ms": 1, "storage": "inline"})),
        event(3, "tool_call", json!({"tool": "WebFetch", "call_id": "call_1", "args": {"url": "http://fixture.invalid/"}, "budget_remaining": {}})),
        event(4, "tool_result", json!({"tool": "WebFetch", "call_id": "call_1", "success": null, "result": {"status": "running"}, "duration_ms": 1, "storage": "inline"})),
        event(5, "model_turn", json!({"turn": 2, "finish_reason": "tool_calls", "latency_ms": 1, "storage": "inline"})),
        event(6, "tool_call", json!({"tool": "Read", "call_id": "call_1", "args": {"path": "note.txt"}, "budget_remaining": {}})),
        event(7, "tool_result", json!({"tool": "Read", "call_id": "call_1", "success": true, "result": {"content": "read control"}, "duration_ms": 7, "storage": "inline"})),
        event(8, "tool_result", json!({"tool": "WebFetch", "call_id": "call_1", "success": false, "result": {"content": "fetch control"}, "error": "cut transfer", "duration_ms": 80, "storage": "inline"})),
        event(9, "model_turn", json!({"turn": 3, "finish_reason": "stop", "latency_ms": 1, "storage": "inline"})),
    ];
    let root = resolute::storage::scratch::root().join(format!("result-pairing-{}", std::process::id()));
    let layout = resolute::storage::Layout::at(&root);
    std::fs::create_dir_all(layout.session("s_pair")).unwrap();
    std::fs::write(layout.session_events("s_pair"), events.iter().map(|event| event.to_json() + "\n").collect::<String>()).unwrap();
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    resolute::session::Meta {
        session_id: "s_pair".into(), state: resolute::session::State::Completed,
        project_path: project.canonicalize().unwrap().display().to_string(), model_id: "fixture".into(),
        parent_session: None, last_seq: 0, log_version: resolute::session::SESSION_LOG_VERSION,
        min_reader: resolute::session::SESSION_LOG_VERSION,
    }.write(&layout, resolute::storage::perms::Policy::default()).unwrap();
    let read = resolute::chronicle::read::run(&layout, "s_pair", 0, 100).unwrap();
    let exported = resolute::chronicle::export::build(&layout, "s_pair").unwrap();
    std::fs::remove_dir_all(root).unwrap();
    for tools in [&read["turns"][0]["tools"], &exported.document["run"]["turns"][0]["tools"]] {
        assert_eq!(tools[0]["result_seq"], 8);
        assert_eq!(tools[1]["result_seq"], 7);
        assert_eq!(tools[0]["success"], false);
        assert_eq!(tools[1]["success"], true);
    }
    let mut control = events.clone();
    for index in [6, 7] {
        control[index].payload.insert("call_id".into(), json!("call_2"));
    }
    let distinct = assemble_run("s_pair", &control, 0, Window::whole());
    assert_eq!(distinct.turns[0].tools[0].result_seq, Some(8));
    assert_eq!(distinct.turns[0].tools[1].result_seq, Some(7));
    let run = assemble_run("s_pair", &events, 0, Window::whole());
    let tools = &run.turns[0].tools;
    eprintln!("reused-ID results: {:?}", tools.iter().map(|tool| (&tool.tool, tool.result_seq)).collect::<Vec<_>>());
    assert_eq!(tools[0].result_seq, Some(8), "WebFetch was assigned Read's result");
    assert_eq!(tools[1].result_seq, Some(7));
    assert_eq!(tools[0].duration_ms, Some(80));
    assert_eq!(tools[1].duration_ms, Some(7));
    assert_eq!(tools[0].error.as_deref(), Some("cut transfer"));
}

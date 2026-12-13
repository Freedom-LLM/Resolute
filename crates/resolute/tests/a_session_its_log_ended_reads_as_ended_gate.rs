use resolute::daemon::protocol::ClientMessage;
use resolute::session::state::State;
use serde_json::json;

fn home(name: &str) -> std::path::PathBuf {
    let dir = resolute::storage::scratch::root().join(format!(
        "resolute-log-ended-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a home to write into");
    dir
}

fn a_session_whose_meta_says(layout: &resolute::storage::Layout, id: &str, meta: State, ended_as: Option<State>) {
    let policy = resolute::storage::perms::Policy::default();
    let mut log = resolute::events::log::EventLog::open(
        layout,
        id,
        policy,
        resolute::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
    )
    .expect("a log to write");
    let mut events = vec![
        ("session_start", json!({"project_path": "/tmp/project", "model_id": "test/model", "pid": 1, "config_snapshot": {}})),
        ("session_state_change", json!({"from_state": "created", "to_state": "running", "reason": "operator_initiated"})),
    ];
    if let Some(ended) = ended_as {
        events.push(("session_end", json!({"final_state": ended.as_str(), "total_turns": 0, "total_tool_calls": 0, "total_events": 3, "duration_sec": 2})));
    }
    for (at, (kind, body)) in events.into_iter().enumerate() {
        log.append(resolute::events::Event::new(
            0,
            format!("2020-01-01T00:00:0{at}Z"),
            id,
            kind,
            body.as_object().cloned().expect("an object"),
        ))
        .expect("the event to append");
    }
    resolute::session::Meta {
        session_id: id.to_string(),
        state: meta,
        project_path: "/tmp/project".into(),
        model_id: "test/model".into(),
        parent_session: None,
        last_seq: 0,
        log_version: resolute::session::SESSION_LOG_VERSION,
        min_reader: resolute::session::SESSION_LOG_VERSION,
    }
    .write(layout, policy)
    .expect("the meta to write");
}

fn ended(registry: &resolute::daemon::registry::Registry, id: &str) -> bool {
    resolute::daemon::conn::reads_a_session_that_has_ended(
        registry,
        &ClientMessage::Status { session_id: id.to_string() },
    )
}

#[test]
fn a_session_its_log_says_ended_is_read_as_ended_while_its_meta_still_says_running() {
    let dir = home("conn");
    let layout = resolute::storage::Layout::at(&dir);
    let registry = resolute::daemon::registry::Registry::new(dir.clone(), resolute::daemon::perm::Broker::new());

    a_session_whose_meta_says(&layout, "s_control_ended", State::Completed, Some(State::Completed));
    a_session_whose_meta_says(&layout, "s_control_running", State::Running, None);
    assert!(ended(&registry, "s_control_ended"), "the control failed: a session both records call completed is not read as ended");
    assert!(!ended(&registry, "s_control_running"), "the control failed: a session both records call running is read as ended");
    resolute::session::Meta {
        session_id: "s_meta_only".into(),
        state: State::Killed,
        project_path: "/tmp/project".into(),
        model_id: "test/model".into(),
        parent_session: None,
        last_seq: 0,
        log_version: resolute::session::SESSION_LOG_VERSION,
        min_reader: resolute::session::SESSION_LOG_VERSION,
    }
    .write(&layout, resolute::storage::perms::Policy::default())
    .expect("the meta to write");
    assert!(ended(&registry, "s_meta_only"), "a session with no log whose meta.json says killed is no longer read as ended");

    for final_state in [State::Completed, State::Failed, State::Killed] {
        let id = format!("s_stale_{}", final_state.as_str());
        a_session_whose_meta_says(&layout, &id, State::Running, Some(final_state));
        assert!(
            ended(&registry, &id),
            "session {id}'s log says it ended as `{}` and its meta.json, which failed to \
             follow, still says running; the daemon decided from meta.json alone, so a page \
             asking about a finished session is refused as if the session were still live",
            final_state.as_str()
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

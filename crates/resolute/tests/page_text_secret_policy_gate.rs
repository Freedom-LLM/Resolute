use resolute::storage::{Layout, perms::Policy};
use serde_json::json;

struct Fixture(std::path::PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = resolute::storage::scratch::root().join(format!("page-secret-policy-{}", resolute::session::live::new_id()));
        std::fs::create_dir_all(root.join("project")).unwrap();
        Self(root.canonicalize().unwrap())
    }
    fn layout(&self) -> Layout { Layout::at(self.0.join("home")) }
}
impl Drop for Fixture {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

fn meta(fixture: &Fixture, layout: &Layout, session: &str) {
    resolute::session::Meta {
        session_id: session.into(), state: resolute::session::State::Completed,
        project_path: fixture.0.join("project").display().to_string(), model_id: "fixture".into(),
        parent_session: None, last_seq: 0, log_version: resolute::session::SESSION_LOG_VERSION,
        min_reader: resolute::session::SESSION_LOG_VERSION,
    }.write(layout, Policy::default()).unwrap();
}

#[test]
fn replay_and_run_apply_secrets_registered_after_spilling_and_caching() {
    let fixture = Fixture::new();
    let layout = fixture.layout();
    let session = "s_policy";
    let secret = "opaque-value-for-private-policy";
    let ordinary = "ordinary-control";
    let mut log = resolute::events::log::EventLog::open(&layout, session, Policy::default(), 1).unwrap();
    meta(&fixture, &layout, session);
    let event = resolute::events::Event::new(0, resolute::events::clock::now_iso8601(), session, "user_msg", json!({"content": format!("{ordinary} {secret}"), "storage":"inline"}).as_object().unwrap().clone());
    let written = log.append(event).unwrap();
    assert_eq!(written.payload["storage"], "spilled");
    let replay = resolute::daemon::conn::redacted_events_for_a_page(&layout, session, 0).unwrap();
    assert!(replay.to_string().contains(secret));
    std::fs::write(layout.root().join("config.toml"), format!(r#"[model]
api_key = "{secret}"
"#)).unwrap();
    for answer in [
        resolute::daemon::conn::redacted_events_for_a_page(&layout, session, 0).unwrap(),
        resolute::chronicle::read::run(&layout, session, 0, 100).unwrap(),
    ] {
        let text = answer.to_string();
        assert!(!text.contains(secret), "{text}");
        assert!(text.contains(ordinary), "{text}");
    }
    std::fs::remove_dir_all(fixture.0.join("project")).unwrap();
    assert!(resolute::daemon::conn::redacted_events_for_a_page(&layout, session, 0).is_err());
    assert!(resolute::chronicle::read::run(&layout, session, 0, 100).is_err());
}

#[test]
fn identity_refuses_secret_writes_and_withholds_older_secret_text() {
    let fixture = Fixture::new();
    let layout = fixture.layout();
    std::fs::create_dir_all(layout.root()).unwrap();
    let secret = "opaque-value-for-private-identity";
    std::fs::write(layout.root().join("config.toml"), format!(r#"[model]
api_key = "{secret}"
"#)).unwrap();
    resolute::memory::identity::write(&layout, "ordinary identity").unwrap();
    let args = json!({"text": secret});
    assert!(resolute::memory::identity::dispatch(&layout, "set", args.as_object().unwrap()).unwrap_err().contains("secrets file"));
    let args = json!({"action":"identity", "content": secret});
    let refused = resolute::memory::tool::run(&layout, fixture.0.join("project").to_str().unwrap(), "s_identity", None, args.as_object().unwrap());
    assert!(refused.unwrap_err().contains("secrets file"));
    assert_eq!(resolute::memory::identity::read(&layout).unwrap(), "ordinary identity");
    std::fs::write(resolute::memory::identity::path(&layout), secret).unwrap();
    let refused = resolute::memory::identity::dispatch(&layout, "get", &serde_json::Map::new()).unwrap_err();
    assert!(!refused.contains(secret));
    assert!(refused.contains("withheld") && refused.contains("editor"));
    assert_eq!(std::fs::read_to_string(resolute::memory::identity::path(&layout)).unwrap(), secret);
}

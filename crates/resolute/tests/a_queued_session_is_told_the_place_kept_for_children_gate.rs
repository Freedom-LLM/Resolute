mod common;
use common::Fixture;
use resolute::daemon::protocol::{ClientMessage, ServerMessage};

fn client(fixture: &Fixture) -> resolute::cli::client::Client {
    resolute::cli::client::Client::connect(&fixture.home().join("resolute.sock")).expect("the daemon answers")
}

fn request(client: &resolute::cli::client::Client, message: ClientMessage) -> serde_json::Value {
    client
        .request(&message, |frame| match frame {
            ServerMessage::Reply { data } => Some(Ok(data.clone())),
            _ => None,
        })
        .expect("the daemon replied")
}

fn wait(mut ready: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !ready() {
        assert!(std::time::Instant::now() < deadline, "the daemon did not reach the state within 30s");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[test]
fn a_parent_queued_behind_the_place_kept_for_children_is_told_that_place_exists() {
    let fixture = Fixture::new("children-place");
    fixture.write_config("[dashboard]\nenabled = false\n[daemon]\nmax_concurrent_sessions = 2\nshutdown_grace_secs = 1\n");
    let _daemon = fixture.start_daemon();
    let start = |wire: &resolute::cli::client::Client| request(wire, ClientMessage::SessionStart { project_path: fixture.project().display().to_string(), model: String::new(), detach: true, task: None, asked: Default::default(), resume: None });
    let one = start(&client(&fixture));
    let id = one["session_id"].as_str().unwrap().to_string();
    wait(|| request(&client(&fixture), ClientMessage::Status { session_id: id.clone() })["state"] == "waiting_user_input");
    let second = start(&client(&fixture));
    let queued = second["session_id"].as_str().unwrap().to_string();
    let notice = second["admission_notice"].as_str().unwrap_or_default().to_string();
    fixture.cli(&["kill", &queued]);
    fixture.cli(&["kill", &id]);
    eprintln!("the second parent under a limit of two was told: {notice}");
    assert!(
        notice.starts_with("Session queued: this daemon has 2 session places"),
        "the control failed: a second parent under a limit of two, with one place kept for children, was not queued: {second}"
    );
    assert!(
        notice.starts_with("Session queued: this daemon has 2 session places, one of them kept for child sessions, 1 held by live sessions, and 0 sessions queued ahead of you."),
        "a parent queued with 2 places and 1 held is not told the other place is kept for children: {notice}"
    );
}

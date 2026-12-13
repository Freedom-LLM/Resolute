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

fn wait(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !ready() {
        assert!(std::time::Instant::now() < deadline, "{what} within 30s");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

const ONE_PLACE: &str = "[dashboard]\nenabled = false\n[daemon]\nmax_concurrent_sessions = 1\nshutdown_grace_secs = 1\n";

fn one_running_and_one_queued(fixture: &Fixture) -> (String, String) {
    let start = |wire: &resolute::cli::client::Client| request(wire, ClientMessage::SessionStart { project_path: fixture.project().display().to_string(), model: String::new(), detach: true, task: None, asked: Default::default(), resume: None });
    let running = start(&client(fixture))["session_id"].as_str().unwrap().to_string();
    wait("the first session did not settle", || request(&client(fixture), ClientMessage::Status { session_id: running.clone() })["state"] == "waiting_user_input");
    let second = start(&client(fixture));
    let queued = second["session_id"].as_str().unwrap().to_string();
    assert!(
        second["admission_notice"].as_str().unwrap_or_default().starts_with("Session queued"),
        "the control failed: a second session under a limit of one was not queued: {second}"
    );
    (running, queued)
}

fn listed_state(fixture: &Fixture, id: &str) -> String {
    let listed = fixture.cli(&["sessions", "--all"]);
    listed
        .stdout
        .lines()
        .find(|line| line.starts_with(id))
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or_else(|| panic!("`resolute sessions --all` does not list {id}: {}", listed.all()))
        .to_string()
}

#[test]
fn a_session_still_queued_when_the_daemon_stops_is_left_to_resume_not_killed() {
    let fixture = Fixture::new("queued-at-stop");
    fixture.write_config(ONE_PLACE);
    let daemon = fixture.start_daemon();
    let (running, queued) = one_running_and_one_queued(&fixture);
    fixture.stop_daemon();
    drop(daemon);
    let after_stop = listed_state(&fixture, &queued);
    assert_ne!(after_stop, "killed", "a session the operator never killed, still waiting for a place when the daemon stopped, is recorded as killed");
    let restarted = fixture.start_daemon();
    let settled = listed_state(&fixture, &queued);
    assert_eq!(settled, "detached", "a session left waiting by a daemon stop is not settled as detached, so `resolute resume` cannot pick it up");
    assert_eq!(listed_state(&fixture, &running), "detached", "the control: the session that held the place is detached by the stop");
    fixture.stop_daemon();
    drop(restarted);
}

#[test]
fn ending_a_queued_session_withdraws_it_at_once() {
    let fixture = Fixture::new("end-queued");
    fixture.write_config(ONE_PLACE);
    let daemon = fixture.start_daemon();
    let (running, queued) = one_running_and_one_queued(&fixture);
    let ended = fixture.cli(&["end", &queued]);
    assert!(ended.ok, "{}", ended.all());
    assert!(
        ended.stdout.contains("was still waiting for a place, so it was withdrawn") && !ended.stdout.contains("waiting for you"),
        "`resolute end` on a queued session says something other than what it did: {}",
        ended.all()
    );
    wait("a queued session `resolute end` was told to end was still waiting for a place, to run once one frees,", || {
        listed_state(&fixture, &queued) != "queued"
    });
    assert_eq!(
        request(&client(&fixture), ClientMessage::Status { session_id: running.clone() })["state"],
        "waiting_user_input",
        "the control: the session holding the place is still live, so no place freed to let the queued one go"
    );
    fixture.cli(&["kill", &running]);
    fixture.stop_daemon();
    drop(daemon);
}

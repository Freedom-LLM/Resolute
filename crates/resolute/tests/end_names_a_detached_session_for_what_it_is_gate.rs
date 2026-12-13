mod common;

use common::{FakeProvider, Fixture};

#[test]
fn end_of_a_session_detached_from_the_daemon_says_what_holds_it_and_how_to_take_it_up() {
    let provider = FakeProvider::start(vec![]);
    let fixture = Fixture::new("end-detached");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}", run.all()))
        .to_string();
    let mut terminal = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
    std::io::Write::write_all(
        &mut terminal,
        format!("{}\n", serde_json::json!({"type": "session.attach", "session_id": session, "view": "rendered", "cols": 80, "rows": 24})).as_bytes(),
    )
    .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(500));
    drop(terminal);
    fixture.stop_daemon();
    drop(daemon);
    let _daemon = fixture.start_daemon();
    let listed = fixture.cli(&["sessions", "--all"]).all();
    assert!(listed.contains(&session) && listed.contains("detached"), "the control failed: the daemon stop did not leave the session detached: {listed}");
    let ended = fixture.cli(&["end", &session]);
    let _ = fixture.cli(&["daemon", "stop"]);
    let said = ended.all();
    assert!(
        said.contains("detached") && said.contains(&format!("resolute attach {session}")),
        "end of a detached session does not say it is detached or how to take it up in this daemon: {said}"
    );
    assert!(!said.contains("no running daemon"), "end said no daemon is running while this daemon answered: {said}");
}

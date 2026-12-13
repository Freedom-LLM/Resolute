mod common;

use std::time::{Duration, Instant};

use common::{FakeProvider, Fixture, Reply, reads};

#[test]
fn ctrl_c_on_a_run_stops_its_turn_and_says_how_to_rejoin_the_session() {
    let fixture = Fixture::new("ctrl-c-detaches");
    let provider = FakeProvider::start_concurrent(vec![Reply::text("late")], Duration::from_secs(30));
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"tk-gate-ctrlc-0001\"\n",
        provider.base_url(),
    ));
    let run = common::processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["run", "wait for the model"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the run did not start"),
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    while provider.requests().is_empty() {
        assert!(Instant::now() < deadline, "the run never reached its model, so nothing here was measured");
        std::thread::sleep(Duration::from_millis(50));
    }
    let interrupted = Instant::now();
    let _ = std::process::Command::new("kill").args(["-INT", &run.pid().to_string()]).status();
    let out = run.typed_output("").expect("the run finished");
    let took = interrupted.elapsed();
    let screen = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));

    assert!(
        took < Duration::from_secs(10),
        "Ctrl-C left the run waiting on its model for {took:?}:\n{screen}"
    );
    assert!(
        screen.contains("Interrupted.") && screen.contains("resolute attach"),
        "the operator was not told the turn stopped and how to rejoin the session:\n{screen}"
    );
    let log = reads::absent_or_list(&fixture.home().join("sessions"))
        .into_iter()
        .map(|entry| reads::must_read(&entry.path().join("events.jsonl")))
        .collect::<String>();
    assert!(!log.contains("\"session_end\""), "Ctrl-C ended the session instead of leaving it in the daemon:\n{log}");
}

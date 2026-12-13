mod common;

use common::{FakeProvider, Fixture, Reply};

fn status(fixture: &Fixture) -> String {
    fixture.cli(&["daemon", "status"]).all()
}

#[test]
fn status_names_the_lifecycle_the_uptime_and_the_sessions_and_a_draining_daemon_says_so() {
    let provider = FakeProvider::start_concurrent(
        vec![Reply::text("done")],
        std::time::Duration::from_secs(8),
    );
    let fixture = Fixture::new("daemon-status");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 20\n",
        provider.base_url()
    ));
    let daemon = fixture.start_daemon();

    let idle = status(&fixture);
    for said in ["state: running", "uptime: ", "active sessions: 0", "detached sessions: 0"] {
        assert!(idle.contains(said), "`daemon status` does not say `{said}`:\n{idle}");
    }

    let reported = fixture.cli(&["daemon", "status", "--json"]);
    let reported: serde_json::Value = serde_json::from_str(&reported.stdout).unwrap_or_else(|_| panic!("{}", reported.all()));
    let tool_cgroups = resolute::sandbox::cgroup::Status::from_report(&reported["tool_cgroups"]);
    assert!(tool_cgroups.is_some(), "the daemon does not say what its tools' cgroup has: {reported}");
    let doctor = fixture.cli(&["doctor"]).all();
    for name in ["Resource limits", "Tool memory cap"] {
        let row = common::doctor_row(&doctor, name);
        assert!(row.contains(name), "doctor has no {name} row:\n{doctor}");
        assert!(!row.contains("this shell"), "with a daemon running, doctor measured its own shell: {row}");
    }

    let started = fixture.cli(&["run", "--detach", "take your time"]);
    assert!(started.ok, "{}", started.all());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while provider.requests().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let working = status(&fixture);
    assert!(
        working.contains("active sessions: 1") && working.contains("sessions by state: running 1"),
        "a session in the middle of a turn is not counted:\n{working}"
    );

    unsafe { libc::kill(daemon.pid() as i32, libc::SIGTERM) };
    std::thread::sleep(std::time::Duration::from_millis(500));
    let draining = status(&fixture);
    assert!(
        draining.contains("state: draining"),
        "a daemon in its shutdown drain is not said to be draining:\n{draining}"
    );
    let refused = fixture.cli(&["run", "--detach", "one more"]);
    assert!(
        !refused.ok && refused.all().contains("Daemon shutting down. Try again in a moment."),
        "a run during the drain was not told the daemon is shutting down:\n{}",
        refused.all()
    );
}

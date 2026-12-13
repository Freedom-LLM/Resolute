mod common;

use common::{FakeProvider, Fixture, Reply};
use std::time::{Duration, Instant};

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

#[test]
fn a_session_that_is_not_there_exits_not_found_from_every_command_that_names_it() {
    let fixture = Fixture::new("missing-session-exit");
    fixture.write_config("");
    let _daemon = fixture.start_daemon();
    let missing = "s_0123456789abcdef0123456789abcdef";
    let logged = fixture.cli(&["log", missing]);
    assert_eq!(logged.code(), 5, "the control failed: `log` of a missing session did not exit 5:\n{}", logged.all());
    let mut wrong = Vec::new();
    for args in [
        vec!["end", missing],
        vec!["detach", missing],
        vec!["kill", missing],
        vec!["grants", "revoke", "g_1", "--session", missing],
    ] {
        let run = fixture.cli(&args);
        if run.code() != 5 {
            wrong.push(format!("`resolute {}` exited {} for a session that is not there:\n{}", args.join(" "), run.code(), run.all()));
        }
    }
    let attached = fixture.cli_stdin(&["attach", missing], "");
    if attached.code() != 5 {
        wrong.push(format!("`resolute attach {missing}` exited {} for a session that is not there:\n{}", attached.code(), attached.all()));
    }
    if fixture.home().join("sessions").join(missing).exists() {
        wrong.push(format!("asking after a session that is not there left a folder for it at {}", fixture.home().join("sessions").join(missing).display()));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

#[test]
fn daemon_status_json_does_not_exit_zero_for_a_daemon_it_cannot_tell_about() {
    let fixture = Fixture::new("status-json-cannot-tell");
    fixture.write_config("");
    std::fs::write(fixture.home().join("resolute.pid"), "not a process id\n").unwrap();
    let text = fixture.cli(&["daemon", "status"]);
    assert!(text.all().contains("cannot tell") && text.code() != 0, "the control failed: the text form did not report a state it cannot tell with a failing exit:\n{}", text.all());
    let json = fixture.cli(&["daemon", "status", "--json"]);
    assert!(json.all().contains("cannot_tell"), "the control failed: the --json form did not report cannot_tell:\n{}", json.all());
    assert_eq!(json.code(), text.code(), "`daemon status --json` exits {} for a daemon whose state it cannot tell, where the text form exits {}:\n{}", json.code(), text.code(), json.all());
}

#[test]
fn a_run_cut_off_by_a_daemon_stop_does_not_exit_zero() {
    let provider = FakeProvider::start_holding(vec![Reply::text("This answer arrives after the daemon stopped.")], 0, Duration::from_secs(30));
    let fixture = Fixture::new("run-cut-off-exit");
    fixture.write_config(&format!("{}\n[daemon]\nshutdown_grace_secs = 0\n", model_config(&provider)));
    let _daemon = fixture.start_daemon();
    let running = std::thread::scope(|scope| {
        let run = scope.spawn(|| fixture.cli_stdin(&["run", "count the samples"], ""));
        let asked = Instant::now() + Duration::from_secs(60);
        while provider.requests().is_empty() {
            assert!(Instant::now() < asked, "the control failed: the run never asked the model");
            std::thread::sleep(Duration::from_millis(50));
        }
        let stopped = fixture.cli(&["daemon", "stop"]);
        assert!(stopped.ok, "the control failed: the daemon did not stop:\n{}", stopped.all());
        run.join().unwrap()
    });
    assert!(!running.all().contains("This answer arrives after the daemon stopped."), "the control failed: the turn finished before the daemon stopped, so nothing was cut off:\n{}", running.all());
    assert_ne!(running.code(), 0, "a run whose daemon stopped before it finished exited 0, so a script reads it as done:\n{}", running.all());
}

#[test]
fn a_session_folder_that_cannot_be_read_is_not_called_missing() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new("unreadable-sessions-exit");
    fixture.write_config("");
    let _daemon = fixture.start_daemon();
    let sessions = fixture.home().join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let missing = "s_0123456789abcdef0123456789abcdef";
    let control = fixture.cli(&["end", missing]);
    assert_eq!(control.code(), 5, "the control failed: `end` of a session that is not there did not exit 5:\n{}", control.all());
    let kept = std::fs::metadata(&sessions).unwrap().permissions().mode();
    std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o000)).unwrap();
    let shut = fixture.cli(&["end", missing]);
    std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(kept)).unwrap();
    assert_ne!(shut.code(), 5, "a session folder that could not be read was reported as a session that is not there (exit 5):\n{}", shut.all());
    assert_ne!(shut.code(), 0, "{}", shut.all());
}

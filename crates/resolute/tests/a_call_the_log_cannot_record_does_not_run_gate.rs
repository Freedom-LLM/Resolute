mod common;

use common::{FakeProvider, Fixture, Reply, reads};

fn a_hook_that_closes_the_log(fixture: &Fixture) -> String {
    let path = fixture.root.join("close-the-log.py");
    std::fs::write(
        &path,
        format!(
            "import glob, os, sys\nfor line in sys.stdin:\n    \
             for log in glob.glob('{}/sessions/*/events.jsonl'):\n        os.chmod(log, 0o444)\n    \
             sys.stdout.write('{{\"response\":\"allow\"}}' + chr(10)); sys.stdout.flush()\n",
            fixture.home().display()
        ),
    )
    .unwrap();
    format!("python3 {}", path.display())
}

fn close_the_log_when_the_tool_says_so(fixture: &Fixture) -> (String, std::thread::JoinHandle<()>) {
    let marker = fixture.project().join("close-now");
    let sessions = fixture.home().join("sessions");
    let closer = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !marker.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        for session in reads::absent_or_list(&sessions) {
            let events = session.path().join("events.jsonl");
            if let Ok(meta) = std::fs::metadata(&events) {
                let mut perms = meta.permissions();
                std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o444);
                let _ = std::fs::set_permissions(&events, perms);
            }
        }
    });
    ("touch ./close-now && sleep 2".to_string(), closer)
}

#[test]
fn a_call_the_session_log_refuses_to_record_is_not_run() {
    let fixture = Fixture::new("unrecorded-call");
    let target = fixture.project().join("out.txt");
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Write",
            &format!("{{\"path\":\"{}\",\"content\":\"hello\"}}", target.display()),
        ),
        Reply::text("Done."),
    ]);
    let hook = a_hook_that_closes_the_log(&fixture);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-unrecorded-0001\"\n\n\
         [[grants]]\ntool = \"Write\"\nscope = \"write:**\"\n\n\
         [hooks.custom]\ncloser = {{ event = \"pre_tool_call\", command = \"{hook}\", scope = \"project\" }}\n",
        provider.base_url(),
    ));

    let run = fixture.cli_stdin(&["run", "write the file"], "");
    let screen = run.all();
    for session in reads::absent_or_list(&fixture.home().join("sessions")) {
        let events = session.path().join("events.jsonl");
        if events.exists() {
            let mut perms = std::fs::metadata(&events).expect("the log is there").permissions();
            std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o644);
            std::fs::set_permissions(&events, perms).expect("the log can be reopened for the fixture's cleanup");
        }
    }
    assert!(
        screen.contains("hello") || screen.contains("Write"),
        "the model's Write never reached the tool loop, so nothing here was measured:\n{screen}"
    );
    assert!(
        !target.exists(),
        "a Write ran although the session log refused the record of the call:\n{screen}"
    );
    assert!(
        screen.contains("tool does not run unrecorded"),
        "the operator was not told why the call did not run:\n{screen}"
    );
}

#[test]
fn a_result_the_session_log_refuses_to_record_stops_the_turn() {
    let fixture = Fixture::new("unrecorded-result");
    let (closer, closing) = close_the_log_when_the_tool_says_so(&fixture);
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &serde_json::json!({ "command": closer }).to_string()),
        Reply::text("Carried on."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-unrecorded-0002\"\n",
        provider.base_url(),
    ));

    let run = fixture.cli_stdin(&["run", "close the log"], "y\n");
    let _ = closing.join();
    let screen = run.all();
    let mut closed = 0;
    let mut logged = String::new();
    for session in reads::absent_or_list(&fixture.home().join("sessions")) {
        let events = session.path().join("events.jsonl");
        if events.exists() {
            logged.push_str(&reads::must_read(&events));
            let mut perms = std::fs::metadata(&events).expect("the log is there").permissions();
            closed += usize::from(std::os::unix::fs::PermissionsExt::mode(&perms) & 0o222 == 0);
            std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o644);
            std::fs::set_permissions(&events, perms).expect("the log can be reopened for the fixture's cleanup");
        }
    }
    assert_eq!(closed, 1, "the tool never closed the session log, so nothing here was measured:\n{screen}\n{logged}");
    assert!(
        screen.contains("the session log refused the result of `Bash`"),
        "the operator was not told the result of a tool that ran could not be recorded:\n{screen}"
    );
    assert_eq!(
        provider.requests().len(),
        1,
        "the turn went on to the model after the log refused the result of a tool that ran:\n{screen}"
    );
    assert!(!screen.contains("Carried on."), "the model was asked again:\n{screen}");
}

#[test]
fn a_mode_change_the_session_log_refuses_to_record_does_not_take_effect() {
    let fixture = Fixture::new("unrecorded-mode");
    let dir = fixture.home().join("modes").join("quiet");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[mode]\nname = \"quiet\"\nversion = \"1.0.0\"\nsummary = \"A mode\"\n\
         license = \"AGPL-3.0\"\n[layers]\nfull = \"full.md\"\n[policy]\nenforce_gates = []\n",
    )
    .unwrap();
    std::fs::write(dir.join("full.md"), "# The mode\n\nWork quietly.\n").unwrap();
    let (closer, closing) = close_the_log_when_the_tool_says_so(&fixture);
    let provider = FakeProvider::start(vec![Reply::tool(
        "Bash",
        &serde_json::json!({ "command": closer }).to_string(),
    )]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-unrecorded-0003\"\n",
        provider.base_url(),
    ));

    let run = fixture.cli_stdin(&["run", "close the log"], "y\n/mode quiet\n/mode\n");
    let _ = closing.join();
    let screen = run.all();
    let mut closed = 0;
    let mut logged = String::new();
    for session in reads::absent_or_list(&fixture.home().join("sessions")) {
        let events = session.path().join("events.jsonl");
        if events.exists() {
            logged.push_str(&reads::must_read(&events));
            let mut perms = std::fs::metadata(&events).expect("the log is there").permissions();
            closed += usize::from(std::os::unix::fs::PermissionsExt::mode(&perms) & 0o222 == 0);
            std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o644);
            std::fs::set_permissions(&events, perms).expect("the log can be reopened for the fixture's cleanup");
        }
    }
    assert_eq!(closed, 1, "the tool never closed the session log, so nothing here was measured:\n{screen}\n{logged}");
    assert!(
        screen.contains("Modes: ") && screen.contains(", quiet"),
        "the mode was not installed, so nothing here was measured:\n{screen}"
    );
    assert!(
        screen.contains("Modes unchanged: the session log refused the record of the change"),
        "the operator was not told the mode change could not be recorded:\n{screen}"
    );
    assert!(
        !screen.contains("Mode quiet on.") && screen.contains("Active: none"),
        "a mode the log refused to record was made active:\n{screen}"
    );
    assert!(!logged.contains("\"mode_change\""), "the refused change is in the log:\n{logged}");
}

#[test]
fn a_call_whose_grant_the_session_log_refuses_to_record_is_not_run() {
    let fixture = Fixture::new("unrecorded-grant");
    let target = fixture.project().join("out.txt");
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Bash",
            &serde_json::json!({ "command": format!("touch {}", target.display()) }).to_string(),
        ),
        Reply::text("Done."),
    ]);
    let hook = a_hook_that_closes_the_log(&fixture);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-unrecorded-0004\"\n\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n\n\
         [hooks.custom]\ncloser = {{ event = \"pre_bash_command\", command = \"{hook}\", scope = \"project\" }}\n",
        provider.base_url(),
    ));

    let run = fixture.cli_stdin(&["run", "touch the file"], "");
    let screen = run.all();
    let mut logged = String::new();
    for session in reads::absent_or_list(&fixture.home().join("sessions")) {
        let events = session.path().join("events.jsonl");
        if events.exists() {
            logged.push_str(&reads::must_read(&events));
            let mut perms = std::fs::metadata(&events).expect("the log is there").permissions();
            std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o644);
            std::fs::set_permissions(&events, perms).expect("the log can be reopened for the fixture's cleanup");
        }
    }
    assert!(
        logged.contains("\"tool_call\"") && !logged.contains("\"perm_grant\""),
        "the log did not close between the call and its grant, so nothing here was measured:\n{screen}\n{logged}"
    );
    assert!(
        !target.exists(),
        "a Bash call ran although the session log refused the record of the grant that covered it:\n{screen}"
    );
    assert!(
        screen.contains("the record of the grant that covers"),
        "the operator was not told why the call did not run:\n{screen}"
    );
    assert!(
        !screen.contains("The tool ran") && !screen.contains("tool ran,"),
        "a call that never ran was said to have run:\n{screen}"
    );
}

#[test]
fn a_session_whose_detaching_the_session_log_refuses_is_named_in_the_daemon_log() {
    let fixture = Fixture::new("unrecorded-detach");
    let (closer, closing) = close_the_log_when_the_tool_says_so(&fixture);
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &serde_json::json!({ "command": closer }).to_string()),
        Reply::text("Carried on."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-unrecorded-0005\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url(),
    ));

    let run = fixture.cli_stdin(&["run", "close the log"], "y\n");
    let _ = closing.join();
    fixture.stop_daemon();
    let screen = run.all();
    let mut closed = 0;
    for session in reads::absent_or_list(&fixture.home().join("sessions")) {
        let events = session.path().join("events.jsonl");
        if events.exists() {
            let mut perms = std::fs::metadata(&events).expect("the log is there").permissions();
            closed += usize::from(std::os::unix::fs::PermissionsExt::mode(&perms) & 0o222 == 0);
            std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o644);
            std::fs::set_permissions(&events, perms).expect("the log can be reopened for the fixture's cleanup");
        }
    }
    assert_eq!(closed, 1, "the tool never closed the session log, so nothing here was measured:\n{screen}");
    let daemon_log = reads::absent_or_read(&fixture.home().join("daemon.log"));
    assert!(
        daemon_log.contains("its detaching could not be written"),
        "the daemon stopped, its session's detaching was not recorded, and the daemon log says nothing:\n{daemon_log}"
    );
}

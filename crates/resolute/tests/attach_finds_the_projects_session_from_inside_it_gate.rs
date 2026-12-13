mod common;

use common::{FakeProvider, Fixture, Reply};

fn bare_attach_from(fixture: &Fixture, dir: &std::path::Path) -> String {
    let said = fixture.root.join(format!("attach-said-{}", dir.file_name().and_then(|n| n.to_str()).unwrap_or("dir")));
    let mut attach = common::processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["attach"])
            .current_dir(dir)
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::fs::File::create(&said).unwrap())
            .spawn()
            .unwrap(),
    );
    let _keys = attach.take_stdin();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(6);
    while attach.try_wait().unwrap().is_none() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let _ = attach.kill();
    common::reads::absent_or_read(&said)
}

#[test]
fn bare_attach_from_a_folder_inside_the_project_finds_the_session_run_started() {
    let provider = FakeProvider::start(vec![Reply::text("On it.")]);
    let fixture = Fixture::new("attach-inside");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"tk-gate-attach-01\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    std::fs::create_dir_all(fixture.project().join(".resolute")).unwrap();
    fixture.made_a_project(&fixture.project());
    let inside = fixture.project().join("src").join("deep");
    std::fs::create_dir_all(&inside).unwrap();
    let outside = fixture.root.join("elsewhere");
    std::fs::create_dir_all(&outside).unwrap();
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "hello"]);
    let id = run.stdout.lines().next().unwrap_or_default().trim().to_string();
    assert!(id.starts_with("s_"), "the control failed: no session was started:\n{}", run.all());
    std::thread::sleep(std::time::Duration::from_secs(2));

    let from_inside = bare_attach_from(&fixture, &inside);
    let from_the_root = bare_attach_from(&fixture, &fixture.project());
    let from_outside = bare_attach_from(&fixture, &outside);
    let _ = fixture.cli(&["daemon", "stop"]);

    assert!(!from_the_root.contains("No live session"), "the control failed: bare attach at the project's top folder did not find its session:\n{from_the_root}");
    assert!(from_outside.contains("No live session"), "the control failed: a folder outside the project found a session:\n{from_outside}");
    assert!(
        !from_inside.contains("No live session"),
        "bare attach from a folder inside the project did not find the session `resolute run` started there:\n{from_inside}"
    );
}

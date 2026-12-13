mod common;

use common::{FakeProvider, Fixture, Reply};
use std::time::{Duration, Instant};

fn fake_runtime(fixture: &Fixture) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let dir = fixture.root.join("fakebin");
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("argv.log");
    let running = dir.join("running");
    let path = dir.join("docker");
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{log}'\n\
             case \"$1\" in\n\
             \x20 ps) want=$(printf '%s' \"$*\" | sed -n 's/.*label=resolute.session=\\([^ ]*\\).*/\\1/p'); \
             grep \" $want\\$\" '{running}' 2>/dev/null | cut -d' ' -f1 ;;\n\
             \x20 inspect) printf '%s\\n' '[{{\"HostConfig\":{{\"ReadonlyRootfs\":true}},\"Mounts\":[]}}]' ;;\n\
             \x20 image) printf '%s\\n' '[{{\"Config\":{{\"Volumes\":null}}}}]' ;;\n\
             esac\nexit 0\n",
            log = log.display(),
            running = running.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink(&path, dir.join("podman")).unwrap();
    (dir, log, running)
}

#[test]
fn a_stopped_daemon_stops_a_sessions_containers_and_a_resume_starts_them() {
    let provider = FakeProvider::start_holding(vec![Reply::text("Late answer."), Reply::text("Resumed.")], 0, Duration::from_secs(300));
    let fixture = Fixture::new("shutdown-containers");
    fixture.write_config(&format!("[model]\nbackend=\"custom\"\nid=\"test/model\"\nbase_url=\"{}\"\napi_key=\"test-key\"\n[daemon]\nshutdown_grace_secs=1\n", provider.base_url()));
    let (bin, log, running) = fake_runtime(&fixture);
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let mut daemon = fixture.start_daemon_with(&[("PATH", &path)]);
    let started = fixture.cli(&["run", "--detach", "--no-setup", "Run the service."]);
    assert!(started.ok, "{}", started.all());
    let id = started.stdout.split_whitespace().find(|word| word.starts_with("s_")).unwrap().to_string();
    let until = Instant::now() + Duration::from_secs(20);
    while provider.requests().is_empty() && Instant::now() < until { std::thread::sleep(Duration::from_millis(20)); }
    assert!(!provider.requests().is_empty(), "the provider request never began");
    std::fs::write(&running, format!("a1b2c3d4e5f6 {id}\n0f0f0f0f0f0f s_another\n")).unwrap();

    // SAFETY: this child is owned and has not been reaped, so its PID cannot be reused.
    assert_eq!(unsafe { libc::kill(daemon.pid() as i32, libc::SIGTERM) }, 0);
    let began = Instant::now();
    loop {
        if let Some(status) = daemon.try_wait().unwrap() { assert!(status.success(), "{status}"); break; }
        if began.elapsed() >= Duration::from_secs(20) { daemon.kill_hard(); panic!("the daemon did not stop"); }
        std::thread::sleep(Duration::from_millis(20));
    }
    let layout = resolute::storage::Layout::at(fixture.home());
    let calls = common::reads::absent_or_read(&log);
    assert!(calls.contains(&format!("ps -q --no-trunc --filter label=resolute.session={id}")), "the stop never asked the runtime for the session's containers:\n{calls}");
    assert!(calls.lines().any(|line| line.starts_with("stop ") && line.contains("a1b2c3d4e5f6")), "the session's running container outlived the daemon:\n{calls}\n{}", common::reads::must_read(&layout.daemon_log()));
    assert!(!calls.contains("0f0f0f0f0f0f"), "a container of a session this daemon did not hold was stopped:\n{calls}");
    assert!(common::reads::must_read(&layout.daemon_log()).contains("start again when the session is resumed"), "the daemon log does not say the containers were stopped");

    std::fs::write(&log, "").unwrap();
    let resumed = fixture.cli_stdin_with_path(&["resume", &id, "--no-setup"], "/end\n", &bin);
    let calls = common::reads::absent_or_read(&log);
    assert!(calls.lines().any(|line| line == "start a1b2c3d4e5f6"), "a resume did not start the container the stop had stopped:\n{calls}\n{}", resumed.all());
    assert!(resumed.all().contains("Started again the 1 container(s)"), "the resume did not say it started the container:\n{}", resumed.all());
    assert!(!layout.session(&id).join("containers_stopped_at_shutdown").exists(), "the record of stopped containers outlived the resume that started them");
}

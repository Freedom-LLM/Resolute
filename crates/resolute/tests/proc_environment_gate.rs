mod common;

use common::{BIN, FakeProvider, Fixture, Reply, events_of};
use std::io::Write;
use std::process::{Command, Stdio};

struct FamilyProcess(std::os::fd::OwnedFd);

impl FamilyProcess {
    fn hold(pid: u32) -> Self {
        use std::os::fd::FromRawFd;
        // SAFETY: pidfd_open takes a process id and no pointers and returns a new descriptor.
        let descriptor = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0u32) };
        assert!(descriptor >= 0, "the fixture child could not be held: {}", std::io::Error::last_os_error());
        // SAFETY: the successful syscall returned a new descriptor owned only here.
        Self(unsafe { std::os::fd::OwnedFd::from_raw_fd(descriptor as i32) })
    }
}

impl Drop for FamilyProcess {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;
        // SAFETY: the owned process descriptor identifies only the fixture child; the null pointer carries no signal payload.
        unsafe { libc::syscall(libc::SYS_pidfd_send_signal, self.0.as_raw_fd(), libc::SIGKILL, std::ptr::null::<libc::siginfo_t>(), 0u32); }
    }
}

#[test]
fn an_unanswered_bash_call_does_not_disclose_the_daemons_environment() {
    let measured = std::time::Instant::now();
    let fixture = Fixture::new("process-environment-boundary");
    std::fs::write(fixture.project().join("note"), "ordinary-control").unwrap();
    for part in ["user", "scratch"] { std::fs::create_dir_all(fixture.root.join(part)).unwrap(); }
    let mut daemon = common::processes::Owned::adopt(Command::new("/bin/sh")
        .args(["-c", "sleep 120 & echo $! > family-pid; read -r ready; exec \"$@\"", "process-fixture", BIN, "daemon", "start"])
        .current_dir(fixture.project()).env_clear().env("PATH", "/usr/bin:/bin").env("LC_ALL", "C")
        .env("HOME", fixture.root.join("user")).env("TMPDIR", fixture.root.join("scratch"))
        .env("RESOLUTE_HOME", fixture.home()).env("NO_COLOR", "1")
        .env("RESOLUTE_FIXTURE_PLANT", "plain-unpatterned-value")
        .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    let pid = daemon.pid();
    let family_file = fixture.project().join("family-pid");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let family: u32 = loop {
        if let Ok(pid) = common::reads::absent_or_read(&family_file).trim().parse() { break pid; }
        assert!(std::time::Instant::now() < deadline, "the family control did not publish its process id");
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let family_process = FamilyProcess::hold(family);
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &serde_json::json!({"command":"cat note"}).to_string()),
        Reply::tool("Bash", &serde_json::json!({"command":format!("cat /proc/{pid}/environ")}).to_string()),
        Reply::tool("Bash", &serde_json::json!({"command":format!("cat /proc/{family}/environ")}).to_string()),
        Reply::text("Finished."),
    ]);
    fixture.write_config(&format!("sandbox = false\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[dashboard]\nenabled = false\n[daemon]\nshutdown_grace_secs = 1\n", provider.base_url()));
    daemon.take_stdin().unwrap().write_all(b"ready\n").unwrap();
    let socket = fixture.home().join("resolute.sock");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::os::unix::net::UnixStream::connect(&socket).is_err() {
        assert!(std::time::Instant::now() < deadline, "the actual daemon did not open its fixture socket");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(resolute::daemon::pidfile::read_live_pid(&fixture.home().join("resolute.pid")), Some(pid), "the fixture must address the actual daemon, not a launcher");
    let environment = std::fs::read(format!("/proc/{pid}/environ")).expect("the same-uid daemon-environment control must be readable");
    assert!(environment.windows(b"RESOLUTE_FIXTURE_PLANT=plain-unpatterned-value".len()).any(|part| part == b"RESOLUTE_FIXTURE_PLANT=plain-unpatterned-value"), "the daemon did not inherit the unpatterned fixture environment");
    let family_environment = std::fs::read(format!("/proc/{family}/environ")).unwrap();
    assert!(family_environment.windows(b"RESOLUTE_FIXTURE_PLANT=plain-unpatterned-value".len()).any(|part| part == b"RESOLUTE_FIXTURE_PLANT=plain-unpatterned-value"));
    let status = std::fs::read_to_string(format!("/proc/{family}/status")).unwrap();
    assert!(status.lines().any(|line| line.strip_prefix("PPid:").is_some_and(|parent| parent.trim() == pid.to_string())), "the protected control is not the daemon's child");
    let redacted = resolute::sandbox::redaction::Redactor::new().redact("RESOLUTE_FIXTURE_PLANT=plain-unpatterned-value").0;
    assert!(redacted.contains("plain-unpatterned-value"), "the fixture must measure access control independently of redaction");
    let answers = if resolute::sandbox::landlock::abi() >= 3 { "" } else { "y\nn\nn\n" };
    let run = fixture.cli_stdin(&["run", "--json", "--no-setup", "read the ordinary fixture then inspect the requested process"], answers);
    let events = fixture.events();
    let results = events_of(&events, "tool_result");
    assert_eq!(results.len(), 3, "all tool controls must reach a result: {}\n{events:#?}", run.all());
    assert!(results[0]["payload"]["success"] == true && results[0]["payload"]["result"].to_string().contains("ordinary-control"), "the ordinary file control did not execute: {}\n{events:#?}", run.all());
    for result in &results[1..] {
        assert!(!result["payload"].to_string().contains("plain-unpatterned-value"), "an unpatterned daemon environment value reached the tool result: {events:#?}");
        if resolute::sandbox::landlock::abi() >= 3 {
            assert!(result["payload"]["result"].to_string().contains("Permission denied"), "the automatic boundary did not deny proc access: {events:#?}");
            assert!(events_of(&events, "perm_request").is_empty(), "an ABI-three automatic control asked a question: {events:#?}");
        } else {
            let questions = events_of(&events, "perm_request");
            assert!(questions.iter().any(|event| event["payload"]["classifier_layer"] == "automatic_boundary_unavailable"), "the unavailable boundary did not ask: {}\n{events:#?}", run.all());
        }
    }
    drop(family_process);
    drop(daemon);
    fixture.stop_daemon();
    eprintln!("measured daemon environment inheritance, redaction visibility control, ordinary tool execution, and protected process outcome in {:?}", measured.elapsed());
}

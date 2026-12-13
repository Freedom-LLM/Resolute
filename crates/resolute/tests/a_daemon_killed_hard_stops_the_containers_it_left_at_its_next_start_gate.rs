mod common;
#[path = "common/enforcement.rs"]
mod enforcement;

use common::{FakeProvider, Fixture, Reply};
use std::process::Command;
use std::time::{Duration, Instant};

const HALF: &str = "containers a daemon killed hard left running, stopped at its next start, against a real runtime";
const SCRIPT: &str = "crates/resolute/ops/verify-build-image-in-container.sh";

fn the_runtime_the_product_picks() -> Option<&'static str> {
    ["docker", "podman"].into_iter().find(|name| Command::new(name).arg("--version").output().is_ok_and(|done| done.status.success()))
}

struct Removed(&'static str, String);

impl Drop for Removed {
    fn drop(&mut self) {
        let _ = Command::new(self.0).args(["rm", "-f", &self.1]).output();
    }
}

fn running(runtime: &str, name: &str) -> bool {
    Command::new(runtime)
        .args(["inspect", "--format", "{{.State.Running}}", name])
        .output()
        .is_ok_and(|done| String::from_utf8_lossy(&done.stdout).trim() == "true")
}

fn wait_until(within: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    done()
}

fn left_as_it_was(_: &Fixture, _: &str) {}

fn its_meta_unreadable(fixture: &Fixture, session: &str) {
    std::fs::write(fixture.home().join("sessions").join(session).join("meta.json"), "{").unwrap();
}

#[test]
fn a_container_a_session_ran_is_stopped_and_named_when_the_daemon_starts_after_being_killed_hard() {
    stopped_and_named_at_the_next_start("crash-left-containers", left_as_it_was);
}

#[test]
fn a_container_of_a_session_crash_recovery_passes_over_is_stopped_and_named_when_the_daemon_starts_after_being_killed_hard() {
    stopped_and_named_at_the_next_start("crash-left-unrecovered", its_meta_unreadable);
}

fn stopped_and_named_at_the_next_start(name_of_the_home: &str, before_the_restart: fn(&Fixture, &str)) {
    let Some(runtime) = the_runtime_the_product_picks() else {
        enforcement::may_stand_down(enforcement::REQUIRE_BUILD_IMAGE, HALF, "neither docker nor podman answers on PATH", SCRIPT);
        return;
    };
    let fixture = Fixture::new(name_of_the_home);
    let provider = FakeProvider::start(vec![Reply::text("On it.")]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let first = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}{}", run.stdout, run.stderr))
        .to_string();
    let name = format!("resolute-{name_of_the_home}-{}", std::process::id());
    let started = Command::new(runtime)
        .args(["run", "-d", "--pull=never", "--label", &format!("resolute.session={session}"), "--name", &name, "docker.io/library/debian:12", "sleep", "300"])
        .output();
    let _removed = Removed(runtime, name.clone());
    let Some(id) = started.ok().filter(|done| done.status.success()).map(|done| String::from_utf8_lossy(&done.stdout).trim().to_string()) else {
        enforcement::may_stand_down(enforcement::REQUIRE_BUILD_IMAGE, HALF, "the runtime on PATH could not start a local debian:12 container for this account", SCRIPT);
        return;
    };

    first.kill_hard();
    assert!(running(runtime, &name), "the control failed: the container did not outlive the daemon, so nothing here shows a restart stopping it");
    before_the_restart(&fixture, &session);

    let _second = fixture.start_daemon();
    let stopped = wait_until(Duration::from_secs(90), || !running(runtime, &name));
    let read_the_log = || common::reads::absent_or_try_read(&fixture.home().join("daemon.log")).expect("the daemon log is readable");
    let names_it = |log: &str| log.lines().any(|line| line.contains("crash recovery") && line.contains(&session) && line.contains(&id));
    let named = wait_until(Duration::from_secs(30), || names_it(&read_the_log()));
    let log = read_the_log();
    assert!(stopped, "a container the session ran was still running after the daemon, killed hard, started again: {log}");
    assert!(named, "the daemon log does not name the container it stopped for the session a crash left: {log}");
    let record = fixture.home().join("sessions").join(&session).join("containers_stopped_at_shutdown");
    let kept = common::reads::absent_or_try_read(&record).expect("the record of stopped containers is readable");
    assert!(kept.lines().any(|line| line == id), "the stopped container was not recorded by its full id at {}, so a resume would not start it again: {kept:?}", record.display());
}

fn a_labeled_container(runtime: &'static str, session: &str, name: String) -> Option<Removed> {
    let started = Command::new(runtime)
        .args(["run", "-d", "--pull=never", "--label", &format!("resolute.session={session}"), "--name", &name, "docker.io/library/debian:12", "sleep", "300"])
        .output();
    let removed = Removed(runtime, name);
    started.ok().filter(|done| done.status.success()).map(|_| removed)
}

#[test]
fn a_container_of_a_session_another_process_is_running_is_left_alone_when_the_daemon_starts() {
    let Some(runtime) = the_runtime_the_product_picks() else {
        enforcement::may_stand_down(enforcement::REQUIRE_BUILD_IMAGE, HALF, "neither docker nor podman answers on PATH", SCRIPT);
        return;
    };
    let fixture = Fixture::new("crash-left-held-elsewhere");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:9/v1\"\napi_key = \"test-key\"\n");
    let this_test = std::env::current_exe().expect("this test binary");
    let named_as_resolute = this_test.with_file_name(format!("resolute-session-holder-{}", std::process::id()));
    let _ = std::fs::remove_file(&named_as_resolute);
    std::fs::hard_link(&this_test, &named_as_resolute).expect("a second name for this test binary beside it");
    let mut holding = common::processes::Owned::adopt({
        use std::os::unix::process::CommandExt;
        Command::new(&named_as_resolute)
            .arg0("resolute-session-holder")
            .args(["--exact", "a_session_held_by_another_process", "--ignored", "--nocapture"])
            .env("HELD_HOME", fixture.home())
            .env("HELD_PROJECT", fixture.project())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the holding process started")
    });
    let _ = std::fs::remove_file(&named_as_resolute);
    let held = {
        use std::io::BufRead as _;
        let lines = std::io::BufReader::new(holding.take_stdout().expect("the holder's output"));
        lines.lines().map_while(Result::ok).find_map(|line| line.strip_prefix("HELD ").map(str::to_string)).expect("the holder never named the session it holds")
    };
    let left = format!("s_left_by_a_killed_daemon_{}", std::process::id());
    std::fs::create_dir_all(fixture.home().join("sessions").join(&left)).unwrap();
    let held_name = format!("resolute-held-elsewhere-{}", std::process::id());
    let left_name = format!("resolute-left-behind-{}", std::process::id());
    let (Some(_held_container), Some(_left_container)) = (a_labeled_container(runtime, &held, held_name.clone()), a_labeled_container(runtime, &left, left_name.clone())) else {
        enforcement::may_stand_down(enforcement::REQUIRE_BUILD_IMAGE, HALF, "the runtime on PATH could not start a local debian:12 container for this account", SCRIPT);
        return;
    };

    let _daemon = fixture.start_daemon();
    let swept = wait_until(Duration::from_secs(90), || !running(runtime, &left_name));
    let still_running = running(runtime, &held_name);
    let log = common::reads::absent_or_try_read(&fixture.home().join("daemon.log")).expect("the daemon log is readable");
    drop(holding);
    assert!(swept, "the control failed: the start sweep did not stop a container left for a session no process holds: {log}");
    assert!(still_running, "the daemon's start sweep stopped a container of a session another process is running: {log}");
    assert!(!log.contains(&format!("crash recovery: session {held}")), "the daemon log says it stopped containers of the session another process is running: {log}");
}

#[test]
#[ignore = "started by the row above as its own process, named resolute-session-holder"]
fn a_session_held_by_another_process() {
    let (Some(home), Some(project)) = (std::env::var_os("HELD_HOME"), std::env::var_os("HELD_PROJECT")) else {
        return;
    };
    let mut held = resolute::session::live::LiveSession::start(
        &resolute::storage::Layout::at(std::path::PathBuf::from(home)),
        resolute::storage::perms::Policy::default(),
        4096,
        std::path::Path::new(&project).to_str().expect("a project path"),
        "test/model",
        serde_json::Map::new(),
        None,
        None,
        None,
        None,
    )
    .expect("a session this process holds");
    held.transition(resolute::session::state::State::Running, resolute::session::state::Reason::OperatorInitiated)
        .expect("the held session is running");
    println!("HELD {}", held.id());
    std::thread::sleep(Duration::from_secs(120));
}

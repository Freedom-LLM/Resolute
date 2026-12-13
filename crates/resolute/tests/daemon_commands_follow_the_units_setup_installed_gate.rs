#[path = "common/reads.rs"]
mod reads;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

struct Installed {
    root: PathBuf,
    home: PathBuf,
    bin_dir: PathBuf,
    config: PathBuf,
    calls: PathBuf,
    started: std::cell::RefCell<Option<std::process::Child>>,
}

const SOCKET_NOT_LISTENING: &str = "socket-not-listening";

const THE_UNITS_INVOCATION: &str = "0123456789abcdef0123456789abcdef";

const ANOTHER_SERVICES_INVOCATION: &str = "fedcba9876543210fedcba9876543210";

const INVOCATION_UNREADABLE: &str = "invocation-unreadable";

fn installed(tag: &str) -> Installed {
    installed_with(tag, 0)
}

fn installed_with(tag: &str, service_active: i32) -> Installed {
    let root = resolute::storage::scratch::root().join(format!("units-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let home = root.join("home");
    let bin_dir = root.join("bin");
    let config = root.join("xdg");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&bin_dir).unwrap();
    let unit = resolute::setup::systemd::unit_name_for(&resolute::storage::Layout::at(&home));
    let unit_dir = config.join("systemd").join("user");
    std::fs::create_dir_all(&unit_dir).unwrap();
    for kind in ["service", "socket"] {
        std::fs::write(unit_dir.join(format!("{unit}.{kind}")), "[Unit]\n").unwrap();
    }
    let calls = root.join("systemctl-calls");
    let stub = bin_dir.join("systemctl");
    std::fs::write(
        &stub,
        format!(
            "#!/bin/sh\necho \"$@\" >> '{}'\nif [ \"$2\" = is-active ] && [ \"$4\" = \"{unit}.service\" ]; then exit {service_active}; fi\nif [ \"$2\" = is-active ] && [ \"$4\" = \"{unit}.socket\" ] && [ -e '{}' ]; then exit 3; fi\nif [ \"$2\" = show ] && [ \"$3\" = --property=InvocationID ]; then [ -e '{unreadable}' ] && exit 1; echo {THE_UNITS_INVOCATION}; exit 0; fi\nif [ \"$2\" = show ]; then echo 0; exit 0; fi\nif [ \"$2\" = restart ] || {{ [ \"$2\" = start ] && [ \"$3\" = \"{unit}.service\" ] && [ ! -e '{unreadable}' ]; }}; then\n  INVOCATION_ID={THE_UNITS_INVOCATION} RESOLUTE_HOME='{}' nohup '{}' daemon start >/dev/null 2>&1 &\nfi\nexit 0\n",
            calls.display(),
            root.join(SOCKET_NOT_LISTENING).display(),
            home.display(),
            env!("CARGO_BIN_EXE_resolute"),
            unreadable = root.join(INVOCATION_UNREADABLE).display(),
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    Installed { root, home, bin_dir, config, calls, started: std::cell::RefCell::new(None) }
}

impl Installed {
    fn start_its_own_daemon(&self) -> u32 {
        std::fs::write(self.home.join("config.toml"), "[daemon]\nshutdown_grace_secs = 1\n").unwrap();
        let not_listening = self.root.join(SOCKET_NOT_LISTENING);
        std::fs::write(&not_listening, "").unwrap();
        let path = format!("{}:{}", self.bin_dir.display(), std::env::var("PATH").unwrap_or_default());
        let started = Command::new("timeout")
            .args(["--kill-after=5", "120", env!("CARGO_BIN_EXE_resolute"), "daemon", "start"])
            .env("RESOLUTE_HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.config)
            .env("PATH", path)
            .env_remove("INVOCATION_ID")
            .env_remove("RESOLUTE_UNIT")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        *self.started.borrow_mut() = Some(started);
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            if let resolute::daemon::pidfile::Daemon::Live(pid) = resolute::daemon::pidfile::daemon_at(&pid_file(&self.home)) {
                std::fs::remove_file(&not_listening).unwrap();
                return pid;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("the control failed: the daemon `resolute daemon start` started never wrote its pid")
    }
    fn unit(&self) -> String {
        resolute::setup::systemd::unit_name_for(&resolute::storage::Layout::at(&self.home))
    }
    fn run(&self, args: &[&str]) -> Output {
        let path = format!("{}:{}", self.bin_dir.display(), std::env::var("PATH").unwrap_or_default());
        Command::new("timeout")
            .args(["--kill-after=5", "60", env!("CARGO_BIN_EXE_resolute")])
            .args(args)
            .env("RESOLUTE_HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.config)
            .env("PATH", path)
            .env_remove("INVOCATION_ID")
            .env_remove("RESOLUTE_UNIT")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }
    fn calls(&self) -> String {
        reads::absent_or_read(&self.calls)
    }
}

impl Drop for Installed {
    fn drop(&mut self) {
        if let resolute::daemon::pidfile::Daemon::Live(pid) = resolute::daemon::pidfile::daemon_at(&self.home.join("resolute.pid")) {
            unsafe { libc::kill(pid as i32, libc::SIGTERM) };
            let deadline = Instant::now() + Duration::from_secs(20);
            while Instant::now() < deadline && matches!(resolute::daemon::pidfile::daemon_at(&self.home.join("resolute.pid")), resolute::daemon::pidfile::Daemon::Live(_)) {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        if let Some(mut started) = self.started.borrow_mut().take() {
            started.wait().expect("the daemon this test started was reaped");
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn said(output: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
}

fn pid_file(home: &Path) -> PathBuf {
    home.join("resolute.pid")
}

#[test]
fn stop_on_an_installed_unit_stops_the_socket_too_and_says_so() {
    let at = installed("stop");
    let unit = at.unit();
    let stopped = at.run(&["daemon", "stop"]);
    let words = said(&stopped);
    assert!(stopped.status.success(), "{words}");
    assert!(at.calls().contains(&format!("--user stop {unit}.socket {unit}.service")), "systemd was not asked to stop the units: {}\n{words}", at.calls());
    assert!(words.contains(&format!("systemd was asked to stop {unit}.service and {unit}.socket")) && words.contains("puts systemd back in charge"), "{words}");
    assert!(!words.contains("are stopped, so no") && !words.contains("Daemon stopped through systemd"), "the stop claims an outcome only the request proved: {words}");
}

#[test]
fn restart_on_an_installed_unit_restarts_the_service_and_not_a_terminal_daemon() {
    let at = installed("restart");
    let unit = at.unit();
    let restarted = at.run(&["daemon", "restart"]);
    let words = said(&restarted);
    assert!(restarted.status.success(), "{words}");
    assert!(at.calls().contains(&format!("--user restart {unit}.service")), "systemd was not asked to restart the service: {}\n{words}", at.calls());
    assert!(words.contains("restarted through systemd") && !words.contains("in this terminal"), "{words}");
    let pid: u32 = words
        .split("pid ")
        .nth(1)
        .and_then(|rest| rest.trim_end_matches(['.', '\n']).split('.').next())
        .and_then(|held| held.trim().parse().ok())
        .unwrap_or_else(|| panic!("the restart named no pid: {words}"));
    let comm = reads::absent_or_read(Path::new(&format!("/proc/{pid}/comm")));
    assert_eq!(comm.trim(), "resolute", "the pid the restart named is not a running daemon: {words}");
}

#[test]
fn status_names_an_armed_socket_and_a_daemon_it_cannot_tell_about() {
    let at = installed("status");
    let unit = at.unit();
    let armed = at.run(&["daemon", "status"]);
    let words = said(&armed);
    assert!(words.contains("state: waiting") && words.contains(&format!("{unit}.socket is listening")), "{words}");
    std::fs::write(pid_file(&at.home), "not a process id\n").unwrap();
    let unclear = at.run(&["daemon", "status"]);
    let words = said(&unclear);
    assert!(!unclear.status.success(), "{words}");
    assert!(words.contains("state: cannot tell") && !words.contains("state: stopped"), "{words}");
}

#[test]
fn a_daemon_systemd_did_not_start_is_stopped_directly_while_its_unit_starts_at_login() {
    let at = installed_with("own-daemon", 3);
    let unit = at.unit();
    let pid = at.start_its_own_daemon();
    let stopped = at.run(&["daemon", "stop"]);
    let words = said(&stopped);
    assert!(stopped.status.success(), "{words}");
    assert!(!at.calls().contains(&format!("stop {unit}.socket")), "a daemon `resolute daemon start` started was handed to systemd to stop, and systemd stops nothing of it: {}\n{words}", at.calls());
    assert!(words.contains("Daemon stopped."), "{words}");
    assert!(!Path::new(&format!("/proc/{pid}")).exists(), "the daemon (pid {pid}) is still running: {words}");
}

#[test]
fn a_systemd_stop_that_leaves_the_daemon_running_falls_back_to_the_direct_stop() {
    let at = installed_with("stop-left-it", 0);
    let unit = at.unit();
    let pid = at.start_its_own_daemon();
    let stopped = at.run(&["daemon", "stop"]);
    let words = said(&stopped);
    assert!(at.calls().contains(&format!("--user stop {unit}.socket {unit}.service")), "the control failed: systemd was not asked first: {}\n{words}", at.calls());
    assert!(stopped.status.success(), "a systemd stop that left the daemon running ended the command with the daemon still up: {words}");
    assert!(words.contains("Stopping it directly") && words.contains("Daemon stopped."), "the fall back to the direct stop is not said: {words}");
    assert!(words.contains("systemd was asked to stop") && words.contains("(pid "), "the fallback asserts more than was seen; say what was asked and what was still running: {words}");
    assert!(!words.contains("systemd stopped") && !words.contains("not systemd's"), "a systemd-run daemon that is slow to leave is told it was not systemd's: {words}");
    assert!(!Path::new(&format!("/proc/{pid}")).exists(), "the daemon (pid {pid}) is still running: {words}");
}

#[test]
fn a_systemd_stop_is_not_said_to_have_left_no_daemon_when_the_pidfile_cannot_be_read() {
    let at = installed("stop-cannot-tell");
    let unit = at.unit();
    std::fs::write(at.home.join("config.toml"), "[daemon]\nshutdown_grace_secs = 1\n").unwrap();
    std::fs::write(pid_file(&at.home), "not a process id\n").unwrap();
    let started = Instant::now();
    let stopped = at.run(&["daemon", "stop"]);
    let words = said(&stopped);
    eprintln!("`resolute daemon stop` through systemd with an unreadable pidfile, {:?}: {words}", started.elapsed());
    assert!(at.calls().contains(&format!("--user stop {unit}.socket {unit}.service")), "the control failed: systemd was not asked: {}\n{words}", at.calls());
    assert!(
        !words.contains("no daemon is running now"),
        "a pidfile that does not hold a process id is read as no daemon running after the systemd stop: {words}"
    );
    assert!(!stopped.status.success() && words.contains("cannot be told"), "{words}");
}

#[test]
fn a_start_by_the_unit_beside_a_daemon_systemd_did_not_start_ends_without_a_failure_systemd_restarts() {
    let at = installed_with("unit-start-beside", 3);
    let unit = at.unit();
    let pid = at.start_its_own_daemon();
    let started_by = |marked: bool| {
        let mut command = Command::new("timeout");
        command
            .args(["--kill-after=5", "60", env!("CARGO_BIN_EXE_resolute"), "daemon", "start"])
            .env("RESOLUTE_HOME", &at.home)
            .env("XDG_CONFIG_HOME", &at.config)
            .env("PATH", format!("{}:{}", at.bin_dir.display(), std::env::var("PATH").unwrap_or_default()))
            .env_remove("INVOCATION_ID")
            .env_remove("RESOLUTE_UNIT")
            .stdin(Stdio::null());
        if marked {
            command.env("INVOCATION_ID", THE_UNITS_INVOCATION).env("RESOLUTE_UNIT", &unit);
        }
        command.output().unwrap()
    };
    let by_hand = started_by(false);
    let by_the_unit = started_by(true);
    let (hand, unit_said) = (said(&by_hand), said(&by_the_unit));
    assert!(!by_hand.status.success() && hand.contains("already running"), "the control failed: a second start typed in a terminal beside a live daemon was not refused: {hand}");
    assert!(
        by_the_unit.status.success(),
        "a start of {unit}.service beside a daemon systemd did not start fails, and Restart=on-failure starts it again every few seconds without end: {:?} {unit_said}",
        by_the_unit.status
    );
    assert!(
        unit_said.contains(&format!("pid {pid}")) && unit_said.contains("resolute daemon stop") && unit_said.contains(&format!("systemctl --user start {unit}.service")),
        "the journal is not told which daemon holds the home or how to hand it to systemd: {unit_said}"
    );
    assert!(
        matches!(resolute::daemon::pidfile::daemon_at(&pid_file(&at.home)), resolute::daemon::pidfile::Daemon::Live(held) if held == pid),
        "the daemon started in a terminal did not survive the start by the unit: {unit_said}"
    );
}

#[test]
fn a_start_typed_in_a_shell_systemd_started_for_another_service_is_handed_to_the_unit() {
    let typed = |at: &Installed, invocation: &str| {
        std::fs::write(at.home.join("config.toml"), "[daemon]\nshutdown_grace_secs = 1\n").unwrap();
        Command::new("timeout")
            .args(["--kill-after=5", "60", env!("CARGO_BIN_EXE_resolute"), "daemon", "start"])
            .env("RESOLUTE_HOME", &at.home)
            .env("XDG_CONFIG_HOME", &at.config)
            .env("PATH", format!("{}:{}", at.bin_dir.display(), std::env::var("PATH").unwrap_or_default()))
            .env("INVOCATION_ID", invocation)
            .env_remove("RESOLUTE_UNIT")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    };
    let wait_for_a_pid = |at: &Installed| {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            if let resolute::daemon::pidfile::Daemon::Live(pid) = resolute::daemon::pidfile::daemon_at(&pid_file(&at.home)) { return Some(pid); }
            std::thread::sleep(Duration::from_millis(100));
        }
        None
    };
    let own = installed_with("own-invocation", 3);
    let own_unit = own.unit();
    *own.started.borrow_mut() = Some(typed(&own, THE_UNITS_INVOCATION));
    assert!(wait_for_a_pid(&own).is_some(), "the control failed: a start carrying the unit's own invocation did not start a daemon");
    assert!(!own.calls().contains(&format!("start {own_unit}.service")), "the control failed: a start carrying the unit's own invocation was handed back to the unit: {}", own.calls());

    let shell = installed_with("another-services-invocation", 3);
    let unit = shell.unit();
    let mut from_a_shell = typed(&shell, ANOTHER_SERVICES_INVOCATION);
    let pid = wait_for_a_pid(&shell);
    let handed = shell.calls().contains(&format!("--user start {unit}.service"));
    if !handed { let _ = from_a_shell.kill(); }
    let _ = from_a_shell.wait();
    assert!(handed, "a start typed in a shell that systemd started for another service was taken for {unit}.service's own start, so it ran a daemon beside the socket systemd listens on: {}", shell.calls());
    assert!(pid.is_some(), "the start handed to {unit}.service left no daemon running: {}", shell.calls());
}

#[test]
fn the_units_own_start_whose_invocation_cannot_be_read_is_taken_as_its_own() {
    let at = installed_with("invocation-unreadable", 3);
    let unit = at.unit();
    std::fs::write(at.root.join(INVOCATION_UNREADABLE), "").unwrap();
    std::fs::write(at.home.join("config.toml"), "[daemon]\nshutdown_grace_secs = 1\n").unwrap();
    let started = Command::new("timeout")
        .args(["--kill-after=5", "60", env!("CARGO_BIN_EXE_resolute"), "daemon", "start"])
        .env("RESOLUTE_HOME", &at.home)
        .env("XDG_CONFIG_HOME", &at.config)
        .env("PATH", format!("{}:{}", at.bin_dir.display(), std::env::var("PATH").unwrap_or_default()))
        .env("INVOCATION_ID", THE_UNITS_INVOCATION)
        .env("RESOLUTE_UNIT", &unit)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    *at.started.borrow_mut() = Some(started);
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut pid = None;
    while Instant::now() < deadline && pid.is_none() {
        if let resolute::daemon::pidfile::Daemon::Live(live) = resolute::daemon::pidfile::daemon_at(&pid_file(&at.home)) { pid = Some(live); }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(at.calls().contains("show --property=InvocationID"), "the control failed: the start never asked systemd for its unit's invocation: {}", at.calls());
    assert!(!at.calls().contains(&format!("start {unit}.service")), "{unit}.service's own start, whose invocation could not be read, was handed back to {unit}.service, so it waits for a daemon that never comes and Restart=on-failure starts it without end: {}", at.calls());
    assert!(pid.is_some(), "{unit}.service's own start whose invocation could not be read did not start a daemon: {}", at.calls());
    let running = Instant::now() + Duration::from_secs(20);
    while Instant::now() < running && !reads::absent_or_read(&at.home.join("daemon.log")).contains("starting -> running") {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(reads::absent_or_read(&at.home.join("daemon.log")).contains("starting -> running"), "the control failed: the daemon never said it was running, so how often it asked is not measured");
    assert_eq!(at.calls().matches("show --property=InvocationID").count(), 1, "one start asked systemd for its unit's invocation more than once: {}", at.calls());
}

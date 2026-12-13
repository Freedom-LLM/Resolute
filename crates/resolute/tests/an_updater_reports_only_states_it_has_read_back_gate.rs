mod common;

use resolute::update::apply::{self, Applied, Service};
use resolute::update::release::Fetched;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

fn binary(path: &std::path::Path, body: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn ahead() -> String {
    format!("{}.0.0", resolute::update::Version::current().major + 1)
}

fn release(body: &str) -> Fetched {
    Fetched {
        version: ahead(),
        artifact: "fixture".into(),
        binary: format!("#!/bin/sh\n{body}\n").into_bytes(),
        signature: "fixture signature".into(),
    }
}

struct Absent;
impl Service for Absent {
    fn daemon_running(&mut self) -> bool {
        false
    }
    fn restart(&mut self) -> Result<(), String> {
        panic!("no daemon to restart")
    }
    fn answering_pid(&mut self) -> Option<u32> {
        None
    }
    fn answering_pid_within(&mut self, _: std::time::Duration) -> Result<Option<u32>, String> {
        Ok(None)
    }
}

#[test]
fn an_answered_version_is_not_completion_when_the_installed_bytes_changed() {
    let fixture = common::Fixture::new("update-changed-after-version");
    let exe = fixture.root.join("resolute");
    binary(&exe, &format!("echo resolute {}", env!("CARGO_PKG_VERSION")));
    let before = std::fs::read(&exe).unwrap();
    let result = apply::install_release(
        &exe,
        &release(&format!("echo resolute {}; printf changed > \"$0\"", ahead())),
        &mut Absent,
        Duration::from_secs(2),
    );
    assert!(
        matches!(result, Ok(Applied::RolledBack { .. })),
        "changed bytes were called installed: {result:?}"
    );
    assert_eq!(std::fs::read(&exe).unwrap(), before);
    assert!(!apply::previous_of(&exe).exists());
}

struct Unanswered {
    starts: usize,
    previous: Option<std::path::PathBuf>,
}
impl Service for Unanswered {
    fn daemon_running(&mut self) -> bool {
        true
    }
    fn restart(&mut self) -> Result<(), String> {
        self.starts += 1;
        if self.starts == 1
            && let Some(path) = &self.previous
        {
            std::fs::write(path, b"damaged rollback bytes").unwrap();
        }
        Ok(())
    }
    fn answering_pid(&mut self) -> Option<u32> {
        None
    }
    fn answering_pid_within(&mut self, _: std::time::Duration) -> Result<Option<u32>, String> {
        Ok(None)
    }
}

#[test]
fn launching_the_previous_daemon_is_not_a_verified_restart() {
    let fixture = common::Fixture::new("update-unanswered-rollback");
    let exe = fixture.root.join("resolute");
    binary(&exe, &format!("echo resolute {}", env!("CARGO_PKG_VERSION")));
    let before = std::fs::read(&exe).unwrap();
    let result = apply::install_release(
        &exe,
        &release(&format!("echo resolute {}", ahead())),
        &mut Unanswered {
            starts: 0,
            previous: None,
        },
        Duration::from_millis(40),
    );
    assert!(
        result.is_err(),
        "a launched but unanswered rollback daemon was called complete: {result:?}"
    );
    assert_eq!(std::fs::read(&exe).unwrap(), before);
    assert!(!apply::previous_of(&exe).exists());
    let why = result.unwrap_err();
    assert!(
        why.contains("previous binary") && why.contains("operator"),
        "{why}"
    );
}

#[test]
fn a_changed_rollback_copy_is_not_reported_as_the_original_restored() {
    let fixture = common::Fixture::new("update-damaged-rollback");
    let exe = fixture.root.join("resolute");
    binary(&exe, &format!("echo resolute {}", env!("CARGO_PKG_VERSION")));
    let result = apply::install_release(
        &exe,
        &release(&format!("echo resolute {}", ahead())),
        &mut Unanswered {
            starts: 0,
            previous: Some(apply::previous_of(&exe)),
        },
        Duration::from_millis(40),
    );
    assert!(
        result.is_err(),
        "a corrupt rollback copy was called restored: {result:?}"
    );
    assert!(result.unwrap_err().contains("rollback"));
}

#[test]
fn a_socket_that_accepts_without_answering_cannot_outlast_the_updater_probe() {
    use std::io::{Read, Write};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let fixture = common::Fixture::new("update-silent-socket");
    let layout = resolute::storage::Layout::at(fixture.home());
    std::fs::create_dir_all(layout.socket().parent().unwrap()).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(layout.socket()).unwrap();
    let stopping = Arc::new(AtomicBool::new(false));
    let stop = stopping.clone();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 256];
        let _ = stream.read(&mut request);
        while !stop.load(Ordering::SeqCst) {
            if stream.write_all(b" ").is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    });
    let (send, receive) = std::sync::mpsc::channel();
    let mut service = resolute::update::service::Installed {
        layout,
        home: fixture.home(),
        exe: fixture.root.join("resolute"),
        stop_within: Duration::from_secs(1),
    };
    let client = std::thread::spawn(move || {
        send.send(service.answering_pid()).unwrap();
    });
    let answered = receive.recv_timeout(Duration::from_millis(750));
    stopping.store(true, Ordering::SeqCst);
    server.join().unwrap();
    client.join().unwrap();
    assert_eq!(
        answered.ok(),
        Some(None),
        "a silent/dripping socket held the updater past its bounded probe"
    );
}

#[test]
fn an_unreadable_pidfile_does_not_mean_the_old_daemon_stopped() {
    let fixture = common::Fixture::new("update-unreadable-pid");
    let layout = resolute::storage::Layout::at(fixture.home());
    std::fs::create_dir_all(layout.pid()).unwrap();
    let exe = fixture.root.join("resolute");
    let marker = fixture.root.join("duplicate-start");
    binary(&exe, &format!("touch '{}'", marker.display()));
    let mut service = resolute::update::service::Installed {
        layout,
        home: fixture.home(),
        exe,
        stop_within: Duration::from_millis(40),
    };
    let result = service.restart();
    assert!(
        result.is_err(),
        "an unreadable pidfile authorized a second daemon start"
    );
    assert!(result.unwrap_err().contains("operator"));
    assert!(!marker.exists());
}

#[test]
fn a_new_daemon_that_exits_at_once_restores_the_answering_original() {
    let fixture = common::Fixture::new("update-daemon-exits");
    fixture.write_config("");
    let exe = fixture.root.join("resolute");
    let original = std::fs::read(common::BIN).unwrap();
    std::fs::write(&exe, &original).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut service = resolute::update::service::Installed {
        layout: resolute::storage::Layout::at(fixture.home()),
        home: fixture.home(),
        exe: exe.clone(),
        stop_within: Duration::from_secs(3),
    };
    service.restart().unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while service.answering_pid().is_none() && std::time::Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        service.answering_pid().is_some(),
        "the original daemon did not answer"
    );
    let version = resolute::cli::version_cmd::version();
    let fetched = Fetched {
        version: version.into(),
        artifact: "exits-at-start".into(),
        binary: format!(
            "#!/bin/sh\nif [ \"$1\" = version ]; then echo resolute {version}; else exit 3; fi\n"
        )
        .into_bytes(),
        signature: "fixture".into(),
    };
    let applied = apply::install_release(&exe, &fetched, &mut service, Duration::from_secs(2));
    let pid = service.answering_pid();
    let restored_answered = pid.is_some_and(|pid| apply::runs_from(pid, &exe));
    fixture.stop_daemon();
    assert!(
        matches!(applied, Ok(Applied::RolledBack { .. })),
        "{applied:?}"
    );
    assert_eq!(std::fs::read(&exe).unwrap(), original);
    assert!(!apply::previous_of(&exe).exists());
    assert!(
        restored_answered,
        "rollback was reported before the restored daemon answered from the restored binary"
    );
}

struct RestartThatChangesTheRestoredState {
    inner: resolute::update::service::Installed,
    starts: usize,
    changed: bool,
    leaves_previous: bool,
}

impl Service for RestartThatChangesTheRestoredState {
    fn daemon_running(&mut self) -> bool {
        self.inner.daemon_running()
    }
    fn daemon_state(&mut self) -> Result<bool, String> {
        self.inner.daemon_state()
    }
    fn answering_pid(&mut self) -> Option<u32> {
        self.inner.answering_pid()
    }
    fn answering_pid_within(&mut self, within: Duration) -> Result<Option<u32>, String> {
        self.inner.answering_pid_within(within)
    }
    fn restart(&mut self) -> Result<(), String> {
        self.starts += 1;
        if self.starts == 2 {
            if self.leaves_previous {
                std::fs::write(
                    apply::previous_of(&self.inner.exe),
                    b"startup left another previous path",
                )
                .unwrap();
            } else {
                use std::io::Write;
                std::fs::OpenOptions::new()
                    .append(true)
                    .open(&self.inner.exe)
                    .unwrap()
                    .write_all(b"rollback startup changed the restored bytes")
                    .unwrap();
            }
            self.changed = true;
        }
        self.inner.restart()
    }
}

fn the_restored_state_is_read_back_after_startup(leaves_previous: bool) {
    let fixture = common::Fixture::new("update-rollback-start-changes-bytes");
    fixture.write_config("");
    let exe = fixture.root.join("resolute");
    let original = std::fs::read(common::BIN).unwrap();
    std::fs::write(&exe, &original).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut inner = resolute::update::service::Installed {
        layout: resolute::storage::Layout::at(fixture.home()),
        home: fixture.home(),
        exe: exe.clone(),
        stop_within: Duration::from_secs(3),
    };
    inner.restart().unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while inner.answering_pid().is_none() && std::time::Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        inner.answering_pid().is_some(),
        "the original daemon did not answer"
    );
    let version = resolute::cli::version_cmd::version();
    let fetched = Fetched {
        version: version.into(),
        artifact: "rollback-start-changes-bytes".into(),
        binary: format!(
            "#!/bin/sh\nif [ \"$1\" = version ]; then echo resolute {version}; else exit 3; fi\n"
        )
        .into_bytes(),
        signature: "fixture".into(),
    };
    let mut service = RestartThatChangesTheRestoredState {
        inner,
        starts: 0,
        changed: false,
        leaves_previous,
    };
    let applied = apply::install_release(&exe, &fetched, &mut service, Duration::from_secs(2));
    let answering = service
        .answering_pid()
        .is_some_and(|pid| apply::runs_from(pid, &exe));
    fixture.stop_daemon();
    assert!(
        service.changed && answering,
        "the control: changed restored bytes did not start an answering daemon"
    );
    if leaves_previous {
        assert!(
            apply::previous_of(&exe).exists(),
            "the control: no previous path was recreated"
        );
    } else {
        assert_ne!(
            std::fs::read(&exe).unwrap(),
            original,
            "the control: no restored bytes changed"
        );
    }
    assert!(
        applied.is_err(),
        "changed restored state was called a completed rollback: {applied:?}"
    );
    let why = applied.unwrap_err();
    assert!(
        why.contains("operator")
            && if leaves_previous {
                why.contains("previous binary path")
            } else {
                why.contains("restored original binary")
            },
        "{why}"
    );
}

#[test]
fn the_restored_bytes_are_read_back_after_the_old_daemon_restarts() {
    the_restored_state_is_read_back_after_startup(false);
}

#[test]
fn the_previous_path_is_checked_absent_after_the_old_daemon_restarts() {
    the_restored_state_is_read_back_after_startup(true);
}

#[test]
fn a_missing_pidfile_does_not_make_an_answering_daemon_absent() {
    let fixture = common::Fixture::new("update-live-daemon-missing-pid");
    fixture.write_config("");
    let exe = fixture.root.join("resolute");
    let original = std::fs::read(common::BIN).unwrap();
    std::fs::write(&exe, &original).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut service = resolute::update::service::Installed {
        layout: resolute::storage::Layout::at(fixture.home()),
        home: fixture.home(),
        exe: exe.clone(),
        stop_within: Duration::from_secs(3),
    };
    service.restart().unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while service.answering_pid().is_none() && std::time::Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    let pid = service
        .answering_pid()
        .expect("the control: the original daemon answers");
    let path = service.layout.pid();
    let saved = std::fs::read(&path).unwrap();
    let permissions = std::fs::metadata(&path).unwrap().permissions();
    std::fs::remove_file(&path).unwrap();
    let applied = apply::install_release(
        &exe,
        &release(&format!("echo resolute {}", ahead())),
        &mut service,
        Duration::from_secs(2),
    );
    let still_answering = service.answering_pid() == Some(pid);
    std::fs::write(&path, saved).unwrap();
    std::fs::set_permissions(&path, permissions).unwrap();
    fixture.stop_daemon();
    assert!(
        still_answering,
        "the control: deleting the pidfile stopped the daemon"
    );
    assert!(
        applied.is_err(),
        "an answering old daemon was called absent and left behind by a completed update: {applied:?}"
    );
    let why = applied.unwrap_err();
    assert!(why.contains("pidfile") && why.contains("operator"), "{why}");
    assert_eq!(std::fs::read(&exe).unwrap(), original);
    assert!(!apply::previous_of(&exe).exists());
}

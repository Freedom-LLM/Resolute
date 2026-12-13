mod common;

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use common::{FakeProvider, Fixture, Reply};

fn openpty() -> (OwnedFd, OwnedFd) {
    let mut master = -1;
    let mut slave = -1;
    let rc = unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) };
    assert_eq!(rc, 0, "openpty failed: {}", std::io::Error::last_os_error());
    unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) }
}

fn cooked(fd: &OwnedFd) -> bool {
    let mut now: libc::termios = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::tcgetattr(fd.as_raw_fd(), &mut now) }, 0);
    now.c_lflag & libc::ECHO != 0 && now.c_lflag & libc::ICANON != 0
}

fn attached_then_sent(signal: libc::c_int, tag: &str) -> bool {
    let provider = FakeProvider::start(vec![Reply::text("On it.")]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"tk-gate-signal-01\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "hello"]);
    let id = run.stdout.lines().next().unwrap_or_default().trim().to_string();
    assert!(id.starts_with("s_"), "the control failed: no session was started:\n{}", run.all());

    let (master, slave) = openpty();
    assert!(cooked(&slave), "the control failed: a fresh terminal is not in its ordinary mode");
    let mut command = std::process::Command::new(common::BIN);
    command
        .args(["attach", &id])
        .current_dir(fixture.project())
        .env("RESOLUTE_HOME", fixture.home())
        .env("NO_COLOR", "1")
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave.try_clone().unwrap());
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut command, || {
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = common::processes::Owned::adopt(command.spawn().expect("the binary did not run"));
    let reader = std::fs::File::from(master.try_clone().unwrap());
    std::thread::spawn(move || {
        let mut reader = reader;
        let mut sink = [0u8; 4096];
        while std::io::Read::read(&mut reader, &mut sink).is_ok_and(|n| n > 0) {}
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while cooked(&slave) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(!cooked(&slave), "the control failed: the attached terminal never went raw");

    unsafe { libc::kill(child.pid() as libc::pid_t, signal) };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut status = None;
    while status.is_none() && std::time::Instant::now() < deadline {
        status = child.try_wait().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(status.is_some(), "the control failed: the signal did not end the attached terminal");
    let given_back = cooked(&slave);
    let _ = fixture.cli(&["daemon", "stop"]);
    drop(master);
    given_back
}

#[test]
fn an_attached_terminal_ended_by_sigterm_gets_its_echo_and_line_editing_back() {
    assert!(attached_then_sent(libc::SIGTERM, "signal-term"), "SIGTERM to an attached terminal left it raw: no echo and no line editing at the shell");
}

#[test]
fn an_attached_terminal_ended_by_sighup_gets_its_echo_and_line_editing_back() {
    assert!(attached_then_sent(libc::SIGHUP, "signal-hup"), "SIGHUP to an attached terminal left it raw: no echo and no line editing at the shell");
}

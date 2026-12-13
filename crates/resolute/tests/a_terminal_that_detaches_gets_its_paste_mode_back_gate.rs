mod common;

use common::{FakeProvider, Fixture, Reply};

#[test]
fn a_terminal_that_detaches_from_a_session_gets_bracketed_paste_back_off() {
    let provider = FakeProvider::start(vec![Reply::text("On it.")]);
    let fixture = Fixture::new("detach-paste");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"tk-gate-paste-01\"\n\n[daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "hello"]);
    let id = run.stdout.lines().next().unwrap_or_default().trim().to_string();
    std::thread::sleep(std::time::Duration::from_secs(3));
    use std::os::fd::{FromRawFd, OwnedFd};
    let (mut master, mut slave) = (-1, -1);
    let size = libc::winsize { ws_row: 30, ws_col: 100, ws_xpixel: 0, ws_ypixel: 0 };
    // SAFETY: the descriptor output pointers and window size are valid for openpty.
    assert_eq!(unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), &size) }, 0);
    // SAFETY: openpty succeeded and both descriptors belong to this test.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    let mut attach = common::processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["attach", &id])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env_remove("NO_COLOR")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::from(slave))
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let _keys = attach.take_stdin();
    let mut out = std::fs::File::from(master);
    let reader = std::thread::spawn(move || {
        let mut all = Vec::new();
        let _ = std::io::Read::read_to_end(&mut out, &mut all);
        all
    });
    std::thread::sleep(std::time::Duration::from_secs(3));
    let detached = fixture.cli(&["detach", &id]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut status = None;
    while status.is_none() && std::time::Instant::now() < deadline {
        status = attach.try_wait().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let _ = attach.kill();
    let raw = String::from_utf8_lossy(&reader.join().unwrap()).into_owned();
    let _ = fixture.cli(&["daemon", "stop"]);
    let on = raw.rfind("\x1b[?2004h");
    let off = raw.rfind("\x1b[?2004l");
    assert!(
        detached.all().contains("detached"),
        "the control failed: the session was not detached from another shell: {}",
        detached.all()
    );
    assert!(status.is_some(), "the control failed: `resolute attach` did not end when the session was detached");
    assert!(on.is_some(), "the control failed: the session never turned bracketed paste on at the attached terminal");
    assert!(
        off > on,
        "the attached terminal was left with bracketed paste on after the session was detached, \
         so every paste at the shell arrives wrapped in escape codes"
    );
}

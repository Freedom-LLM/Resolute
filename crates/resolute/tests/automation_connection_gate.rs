mod common;

use common::{FakeProvider, Fixture, Reply, processes};
use resolute::storage::{automations::{Automations, Draft}, perms::Policy};
use std::io::Read;
use std::os::fd::FromRawFd;
use std::os::unix::ffi::OsStrExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn eventually(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !ready() {
        assert!(Instant::now() < deadline, "scheduler did not reach the required state");
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn an_idle_scheduler_keeps_its_connection_and_observes_new_work() {
    let provider = FakeProvider::start(vec![Reply::text("Scheduled result.")]);
    let fixture = Fixture::new("scheduler-connection");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:{}/v1\"\n[dashboard]\nenabled = false\n[daemon]\nshutdown_grace_secs = 0\n",
        provider.port
    ));
    let folder = fixture.home().join("automations");
    let store = Automations::at(&folder, Policy::default()).expect("store");
    let daemon = processes::Owned::adopt(Command::new(common::BIN)
        .args(["daemon", "start"]).env("RESOLUTE_HOME", fixture.home())
        .current_dir(fixture.project()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().expect("daemon"));
    eventually(|| store.swept_at().expect("sweep watermark").is_some());
    drop(store);
    // SAFETY: inotify_init1 takes only flags and returns a new descriptor.
    let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    assert!(fd >= 0, "inotify initialization: {}", std::io::Error::last_os_error());
    // SAFETY: the successful call returned an owned descriptor, transferred exactly once.
    let mut events = unsafe { std::fs::File::from_raw_fd(fd) };
    let path = std::ffi::CString::new(folder.as_os_str().as_bytes()).expect("watch path");
    // SAFETY: the descriptor is live and the path is a valid nul-terminated string.
    assert!(unsafe { libc::inotify_add_watch(fd, path.as_ptr(), libc::IN_OPEN | libc::IN_CREATE | libc::IN_DELETE) } >= 0);
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut buffer = [0u8; 8192];
    while Instant::now() < deadline {
        match events.read(&mut buffer) {
            Ok(n) => {
                let mut offset = 0;
                while offset + 16 <= n {
                    let mask = u32::from_ne_bytes(buffer[offset + 4..offset + 8].try_into().unwrap());
                    let len = u32::from_ne_bytes(buffer[offset + 12..offset + 16].try_into().unwrap()) as usize;
                    let name = &buffer[offset + 16..offset + 16 + len];
                    let name = String::from_utf8_lossy(name).trim_end_matches('\0').to_string();
                    assert!(!(name == "automations.db" && mask & libc::IN_OPEN != 0), "idle scheduler reopened its database");
                    assert!(!(name == "automations.db-wal" && mask & (libc::IN_CREATE | libc::IN_DELETE) != 0), "idle scheduler cycled its WAL");
                    offset += 16 + len;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(err) => panic!("inotify read: {err}"),
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    drop(events);
    let store = Automations::at(&folder, Policy::default()).expect("external writer");
    let id = store.create(&Draft {
        name: "New task".into(), enabled: true, cron: "* * * * *".into(),
        instructions: "Report status".into(), delivery: "dashboard".into(),
        ..Default::default()
    }).expect("new work");
    eventually(|| store.runs(Some(id), 1).map(|runs| runs.into_iter().next()).expect("run").is_some_and(|run| !run.detail.is_empty()));
    eventually(|| !provider.requests().is_empty());
    drop(daemon);
}

mod common;

use common::Fixture;
use resolute::storage::schedule::{Draft, Schedule};
use resolute::storage::stores::{Roots, Store};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn a_platform_that_never_answers() -> (u16, Arc<AtomicUsize>) {
    use std::io::Read;
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("no free port");
    let port = listener.local_addr().unwrap().port();
    let sends = Arc::new(AtomicUsize::new(0));
    let counted = sends.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let counted = counted.clone();
            std::thread::spawn(move || {
                let mut stream = stream;
                let mut buffer = [0u8; 8192];
                let read = stream.read(&mut buffer).unwrap_or(0);
                if String::from_utf8_lossy(&buffer[..read]).contains("sendMessage") {
                    counted.fetch_add(1, Ordering::SeqCst);
                }
                while stream.read(&mut buffer).is_ok_and(|read| read > 0) {}
            });
        }
    });
    (port, sends)
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

fn reminders_over(port: u16) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\n\n\
         [daemon]\nshutdown_grace_secs = 2\n\n\
         [schedule]\nreminder_delivery = \"telegram\"\nreminder_destination = \"12345\"\n\n\
         [platforms.telegram]\ntoken = \"test-token\"\napi_base_url = \"http://127.0.0.1:{port}\"\n"
    )
}

fn a_reminder_due_now(fixture: &Fixture, title: &str) {
    let roots = Roots::under_home(&resolute::storage::Layout::at(fixture.home()));
    roots.ensure().unwrap();
    let store = Schedule::at(roots.get(Store::Schedule), Default::default()).unwrap();
    store
        .create(&Draft {
            title: title.to_string(),
            location: String::new(),
            notes: String::new(),
            color: String::new(),
            starts_at: now() + 1795,
            duration_secs: 1800,
            all_day: false,
            repeat: "never".to_string(),
            reminder_secs: Some(1800),
            zone: String::new(),
        })
        .unwrap();
}

fn waits_for(what: impl Fn() -> bool, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if what() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    what()
}

#[test]
fn a_stop_says_which_reminder_send_it_cut() {
    let fixture = Fixture::new("stop-cuts-a-send");
    let (port, sends) = a_platform_that_never_answers();
    fixture.write_config(&reminders_over(port));
    a_reminder_due_now(&fixture, "Standup");
    let daemon = fixture.start_daemon();
    assert!(waits_for(|| sends.load(Ordering::SeqCst) > 0, Duration::from_secs(40)), "the control failed: the reminder never reached the platform");
    fixture.stop_daemon();
    drop(daemon);
    let log = common::reads::absent_or_read(&resolute::storage::Layout::at(fixture.home()).daemon_log());
    assert!(
        log.contains("scheduled work cut by the stop") && log.contains("reminder send"),
        "a stop cut a reminder send that was still under way and the daemon log does not say so:\n{log}"
    );
}

#[test]
fn a_backup_tick_keeps_its_minute_while_a_reminder_send_hangs() {
    let fixture = Fixture::new("backup-beside-a-hung-send");
    let (port, sends) = a_platform_that_never_answers();
    fixture.write_config(&reminders_over(port));
    for title in ["Standup", "Review", "Planning", "Retro", "Demo", "Sync"] {
        a_reminder_due_now(&fixture, title);
    }
    let daemon = fixture.start_daemon();
    assert!(waits_for(|| sends.load(Ordering::SeqCst) > 0, Duration::from_secs(40)), "the control failed: the reminder never reached the platform");
    let mut minute = (now() / 60 + 1) * 60;
    if minute - now() < 15 {
        minute += 60;
    }
    let time = format!("{:02}:{:02}", minute.rem_euclid(86400) / 3600, minute.rem_euclid(3600) / 60);
    let folder = fixture.root.join("backups");
    fixture.write_config(&format!(
        "{}\n[backup]\nenabled = true\ntime = \"{time}\"\ndays = [\"every\"]\nfolder = \"{}\"\n",
        reminders_over(port),
        folder.display()
    ));
    let status = fixture.home().join("backup-status.json");
    let ticked = waits_for(|| status.exists(), Duration::from_secs((minute + 40 - now()).max(1) as u64));
    fixture.stop_daemon();
    drop(daemon);
    let log = common::reads::absent_or_read(&resolute::storage::Layout::at(fixture.home()).daemon_log());
    assert!(ticked, "the backup due at {time} UTC did not run while a reminder send hung on a platform that never answers:\n{log}");
}

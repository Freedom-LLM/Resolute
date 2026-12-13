use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

const LOCK_NAME: &str = "device_record.lock";

pub const FILE: &str = "device_record.jsonl";
pub const CURSOR_FILE: &str = "device_record.cursor";


pub fn record_path(home: &Path) -> PathBuf {
    home.join(FILE)
}

pub struct Entry<'a> {
    pub device: &'a str,
    pub label: &'a str,
    pub level: &'a str,
    pub action: &'a str,
    pub session_id: Option<&'a str>,
    pub outcome: &'a str,
    pub at_home: bool,
}

pub const KEPT_FOR_SECS: i64 = 90 * 24 * 60 * 60;

fn open_record(path: &Path) -> std::io::Result<std::fs::File> {
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "The device record must be a regular file."));
    }
    Ok(file)
}

fn age_out(path:&Path, identity: &Path) -> Result<(), String> {
    static LAST: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<PathBuf,i64>>> = std::sync::OnceLock::new();
    let now=crate::projects::log_clock_now();
    let mut last=LAST.get_or_init(||std::sync::Mutex::new(std::collections::HashMap::new())).lock().unwrap_or_else(|e|e.into_inner());
    let previous=last.entry(identity.into()).or_insert(0);if *previous+60>now{return Ok(());}
    *previous=now;
    let mut file = match open_record(path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.to_string()),
    };
    let mut text = String::new();
    std::io::Read::read_to_string(&mut file, &mut text).map_err(|err| err.to_string())?;
    let cutoff=now-KEPT_FOR_SECS;
    let kept:String=text.lines().filter(|line|serde_json::from_str::<Value>(line).ok().and_then(|row|row["ts"].as_str().and_then(crate::events::clock::epoch_from_iso8601)).is_none_or(|at|at>=cutoff)).map(|line|format!("{line}\n")).collect();
    if kept!=text{crate::storage::atomic::write_replace(path,kept.as_bytes(),crate::storage::perms::Policy::configured_for_operator(),crate::storage::perms::Class::Data).map_err(|err| err.to_string())?;}
    Ok(())
}

pub fn append_an_entry(home: &Path, entry: &Entry) -> Result<(), String> {
    #[cfg(test)]
    { append_an_entry_checked(home, entry, &|| {}) }
    #[cfg(not(test))]
    { append_an_entry_checked(home, entry) }
}

fn append_an_entry_checked(home: &Path, entry: &Entry, #[cfg(test)] checked: &dyn Fn()) -> Result<(), String> {
    use std::os::fd::AsRawFd;
    let directory = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(home).map_err(|err| err.to_string())?;
    let held = PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), directory.as_raw_fd()));
    let path = record_path(&held);
    if std::fs::symlink_metadata(&path).is_ok_and(|found| found.file_type().is_symlink()) {
        return Err(format!("{} is a symbolic link, so nothing was recorded through it.", path.display()));
    }
    #[cfg(test)]
    checked();
    let lock=crate::storage::atomic::open_regular_for_write(std::fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600), libc::O_NOFOLLOW, &held.join(LOCK_NAME)).map_err(|error|error.to_string())?;
    // SAFETY: the descriptor remains open while the record is aged and appended.
    if unsafe {libc::flock(lock.as_raw_fd(),libc::LOCK_EX)}!=0{return Err(std::io::Error::last_os_error().to_string());}
    use std::io::{Read, BufRead};
    let cursor_path = held.join(CURSOR_FILE);
    let previous = match open_record(&cursor_path).and_then(|mut file| { let mut text=String::new(); file.read_to_string(&mut text)?; Ok(text) }) {
        Ok(text) => text.trim().parse::<u64>().map_err(|_| "The device record cursor cannot be read. Ask the operator to restore device_record.cursor from backup.".to_string())?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut highest=0;
            let mut skipped=0usize;
            match open_record(&path) {
                Ok(file) => for line in std::io::BufReader::new(file).split(b'\n') {
                    let line=line.map_err(|error|error.to_string())?;
                    if line.iter().all(u8::is_ascii_whitespace) { continue; }
                    match serde_json::from_slice::<Value>(&line).ok().map(|row| row.get("cursor").map(Value::as_u64)) {
                        Some(None) => {},
                        Some(Some(Some(cursor))) => highest=highest.max(cursor),
                        _ => skipped+=1,
                    }
                },
                Err(error) if error.kind()==std::io::ErrorKind::NotFound => {},
                Err(error) => return Err(error.to_string()),
            }
            if skipped>0 {
                crate::daemon::log::note(&crate::storage::Layout::at(home), &format!("The device record's cursor was seeded from its readable lines; {skipped} line{} in {} could not be read and {} skipped.", if skipped==1 {""} else {"s"}, record_path(home).display(), if skipped==1 {"was"} else {"were"}));
            }
            highest
        },
        Err(error) => return Err(format!("The device record cursor cannot be read: {error}")),
    };
    let clock=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|error|error.to_string())?.as_micros().min(u64::MAX as u128) as u64;
    let cursor = clock.max(previous.checked_add(1).ok_or("The device record cursor is exhausted. Ask the operator to archive the record before starting a new one.")?);
    crate::storage::atomic::write_replace(&cursor_path, cursor.to_string().as_bytes(), crate::storage::perms::Policy::new(0o600), crate::storage::perms::Class::Data).map_err(|error| format!("The device record cursor could not be reserved: {error}"))?;
    if let Err(why) = age_out(&path, &record_path(home)) {
        crate::daemon::log::note(&crate::storage::Layout::at(home), &format!("The device record at {} could not be trimmed to its last {} days ({why}). This entry was recorded anyway, and the record keeps every entry until a trim succeeds.", record_path(home).display(), KEPT_FOR_SECS / 86_400));
    }
    let line = json!({
        "cursor": cursor,
        "ts": crate::events::clock::now_iso8601(),
        "device": entry.device,
        "label": entry.label,
        "level": entry.level,
        "action": entry.action,
        "outcome": entry.outcome,
        "session_id": entry.session_id,
        "from": if entry.at_home { "home" } else { "away" },
    });
    crate::storage::atomic::append_line(&path, &line.to_string(), crate::storage::perms::Policy::configured_for_operator())
        .map_err(|err| format!("{} could not be written: {err}", path.display()))
}

pub fn last_work_of_each(home: &Path) -> std::collections::HashMap<String, Value> {
    latest_device_entries(home, true)
}

pub fn last_of_each(home: &Path) -> std::collections::HashMap<String, Value> {
    latest_device_entries(home, false)
}

fn latest_device_entries(home: &Path, work_only: bool) -> std::collections::HashMap<String, Value> {
    use std::io::BufRead;
    let mut last = std::collections::HashMap::new();
    let path = record_path(home);
    let Ok(file) = open_record(&path) else { return last; };
    let mut unread = 0usize;
    let mut fault = None;
    for line in std::io::BufReader::new(file).split(b'\n') {
        let bytes = match line {
            Ok(bytes) => bytes,
            Err(why) => { fault = Some(why.to_string()); break; }
        };
        if bytes.iter().all(u8::is_ascii_whitespace) { continue; }
        let row = match serde_json::from_slice::<Value>(&bytes) {
            Ok(row) => row,
            Err(_) => { unread += 1; continue; }
        };
        if (!work_only || (row["outcome"] == "done" && row["level"] != "read"))
            && let Some(device) = row.get("device").and_then(Value::as_str)
        { last.insert(device.to_string(), row); }
    }
    let layout = crate::storage::Layout::at(home);
    if let Ok(log) = crate::daemon::log::DaemonLog::open(&crate::daemon::log::file_this_process_writes(&layout), false) {
        let about = format!("device activity {}", path.display());
        let once = crate::daemon::log::once_a_change();
        match fault.as_deref() {
            Some(why) => { once.goes_wrong(&log, &about, format!("The retained device record at {} could not be read whole ({why}); its activity results are unavailable.", path.display())); return std::collections::HashMap::new(); }
            None if unread > 0 => once.goes_wrong(&log, &about, format!("The retained device record at {} has {unread} unreadable line{}; {} skipped. Activity results include only readable rows.", path.display(), if unread == 1 { "" } else { "s" }, if unread == 1 { "It was" } else { "They were" })),
            None => once.comes_right(&log, &about, "The retained device record reads whole again; its activity results are available."),
        }
    }
    if fault.is_some() { std::collections::HashMap::new() } else { last }
}

#[cfg(test)]
mod tests {
    #[test]
    fn write_paths_refuse_pipes_at_the_device_record_lock() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"", |path, fifo| {
            let home = path.with_file_name("home");
            let lock = home.join(super::LOCK_NAME);
            let result = crate::storage::atomic::regular_file_tests::relocated(path, &lock, || {
                super::append_an_entry(&home, &super::Entry { device: "tablet", label: "tablet", level: "read", action: "status", session_id: None, outcome: "done", at_home: true })
            });
            if fifo {
                let why = result.expect_err("a device record lock accepted a FIFO");
                assert!(why.contains("not a regular file") && why.contains(super::LOCK_NAME), "{why}");
            } else { result.unwrap(); }
        });
    }


    use super::*;

    #[test]
    fn unreadable_device_lines_are_said_once_until_the_record_changes() {
        let root = crate::storage::scratch::root().join(format!("device-record-notice-{}-{:?}", std::process::id(), std::thread::current().id()));
        let layout = crate::storage::Layout::at(&root);
        std::fs::create_dir_all(layout.daemon_log().parent().unwrap()).unwrap();
        let path = record_path(&root);
        let row = json!({"device":"tablet", "level":"write", "outcome":"done"}).to_string();
        std::fs::write(&path, [row.as_bytes(), b"\n\xff\n"].concat()).unwrap();
        let first = last_work_of_each(&root);
        last_of_each(&root);
        let log = std::fs::read_to_string(layout.daemon_log()).unwrap();
        assert_eq!(log.lines().filter(|line| line.contains("device record")).count(), 1, "every refresh repeated the unchanged problem: {log}");
        assert!(first.contains_key("tablet"), "one unreadable line hid a readable device row");
        std::fs::write(&path, [row.as_bytes(), b"\n\xff\n\xfe\n"].concat()).unwrap();
        last_of_each(&root);
        last_work_of_each(&root);
        let log = std::fs::read_to_string(layout.daemon_log()).unwrap();
        assert_eq!(log.lines().filter(|line| line.contains("skipped")).count(), 2, "a changed unreadable count was hidden or repeated: {log}");
        std::fs::write(&path, format!("{row}\n")).unwrap();
        last_of_each(&root);
        std::fs::write(&path, [row.as_bytes(), b"\n\xff\n"].concat()).unwrap();
        last_of_each(&root);
        last_of_each(&root);
        let log = std::fs::read_to_string(layout.daemon_log()).unwrap();
        assert_eq!(log.lines().filter(|line| line.contains("skipped")).count(), 3, "a fault after recovery was hidden or repeated: {log}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_record_replaced_after_its_link_check_is_not_read_or_copied() {
        let root = crate::storage::scratch::root().join(format!("device-record-hold-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&root).unwrap();
        let record = record_path(&root);
        let outside = root.join("outside");
        std::fs::write(&record, "").unwrap();
        let secret = format!("{{\"ts\":\"{}\",\"device\":\"outside-secret\",\"cursor\":900}}\n{{\"ts\":\"2000-01-01T00:00:00Z\"}}\n", crate::events::clock::now_iso8601());
        std::fs::write(&outside, &secret).unwrap();
        let result = append_an_entry_checked(&root, &Entry { device: "chosen", label: "Phone", level: "write", action: "setting.set", session_id: None, outcome: "done", at_home: true }, &|| {
            std::fs::rename(&record, root.join("held-record")).unwrap();
            std::os::unix::fs::symlink(&outside, &record).unwrap();
        });
        assert!(result.is_err(), "the replaced record was accepted: {result:?}");
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), secret);
        assert!(std::fs::symlink_metadata(&record).unwrap().file_type().is_symlink());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn what_a_device_did_is_appended_and_read_back_newest_first() {
        let dir = crate::storage::scratch::root().join(format!("device-record-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (action, at_home) in [("session.start", true), ("setting.set", false)] {
            append_an_entry(&dir, &Entry { device: "abc", label: "Tablet", level: "write", action, session_id: None, outcome: "done", at_home }).unwrap();
        }
        append_an_entry(&dir, &Entry { device: "xyz", label: "Phone", level: "read", action: "lockdown", session_id: None, outcome: "done", at_home: false }).unwrap();
        let last = last_of_each(&dir);
        let mine: Vec<Value> = std::fs::read_to_string(record_path(&dir))
            .unwrap()
            .lines()
            .rev()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|row| row["device"] == "abc")
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(last["abc"]["action"], "setting.set");
        assert_eq!(last["abc"]["from"], "away");
        assert_eq!(mine.len(), 2, "another device's row was counted as this one's");
        assert_eq!(mine[0]["action"], "setting.set", "the record does not read back newest first");
    }

    #[test]
    fn a_record_that_cannot_be_trimmed_still_takes_the_next_entry_and_says_so() {
        let dir = crate::storage::scratch::root().join(format!("device-record-untrimmable-{}", crate::session::live::new_id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("device_record.cursor"), "7").unwrap();
        std::fs::write(record_path(&dir), b"{\"cursor\":7,\"device\":\"abc\",\"label\":\"\xff\"}\n").unwrap();
        let appended = append_an_entry(&dir, &Entry { device: "xyz", label: "Phone", level: "write", action: "session.start", session_id: None, outcome: "done", at_home: true });
        let record = std::fs::read(record_path(&dir)).unwrap_or_default();
        let said = std::fs::read_to_string(crate::storage::Layout::at(&dir).daemon_log()).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(appended.is_ok(), "a trim that failed stopped the device record from taking anything new: {appended:?}");
        assert!(String::from_utf8_lossy(&record).contains("\"action\":\"session.start\""), "the entry is not in the record");
        assert!(said.contains("could not be trimmed"), "the failed trim was not said in the daemon log: {said:?}");
    }

    #[test]
    fn a_record_whose_last_line_was_torn_keeps_the_next_entry_whole() {
        let dir = crate::storage::scratch::root().join(format!("device-record-torn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        append_an_entry(&dir, &Entry { device: "abc", label: "Tablet", level: "write", action: "setting.set", session_id: None, outcome: "done", at_home: true }).unwrap();
        let mut held = std::fs::read(record_path(&dir)).unwrap();
        held.truncate(held.len() - 9);
        std::fs::write(record_path(&dir), held).unwrap();
        append_an_entry(&dir, &Entry { device: "xyz", label: "Phone", level: "write", action: "session.start", session_id: None, outcome: "done", at_home: true }).unwrap();
        let last = last_of_each(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            last.get("xyz").map(|row| row["action"].clone()),
            Some(Value::from("session.start")),
            "an entry appended after a torn line joined onto it and the record lost both"
        );
    }
}

#[cfg(test)]
mod durable_values {
    use super::*;

    #[test]
    fn an_aged_device_record_does_not_reset_the_event_cursor() {
        let root = crate::storage::scratch::root().join(format!("device-cursor-{}-{}", std::process::id(), crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let previous = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_micros() as u64 + 1_000_000_000;
        let old = json!({"cursor":previous,"ts":crate::events::clock::iso8601(crate::projects::log_clock_now()-KEPT_FOR_SECS-1),"device":"phone","outcome":"x".repeat(16_384)});
        std::fs::write(record_path(&root), format!("{old}\n")).unwrap();
        append_an_entry(&root, &Entry {device:"phone",label:"Phone",level:"write",action:"changed",session_id:None,outcome:"done",at_home:true}).unwrap();
        let rows = std::fs::read_to_string(record_path(&root)).unwrap();
        let latest: Value = serde_json::from_str(rows.lines().last().unwrap()).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(latest["cursor"].as_u64().unwrap() > previous, "retention and a backward clock made the event cursor retreat");
    }

    #[test]
    fn a_torn_line_and_no_cursor_file_do_not_stop_the_next_entry() {
        let dir = crate::storage::scratch::root().join(format!("device-record-seed-torn-{}", crate::session::live::new_id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(record_path(&dir), "{\"cursor\":5,\"device\":\"abc\",\"action\":\"input\"}\n{\"cursor\":9,\"dev\n").unwrap();
        let appended = append_an_entry(&dir, &Entry { device: "xyz", label: "Phone", level: "write", action: "device.wake", session_id: None, outcome: "done", at_home: true });
        let record = std::fs::read_to_string(record_path(&dir)).unwrap_or_default();
        let said = std::fs::read_to_string(crate::storage::Layout::at(&dir).daemon_log()).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(appended.is_ok(), "one torn line in a record with no cursor file refused the entry, and with it every device wake: {appended:?}");
        assert!(record.contains("\"action\":\"device.wake\""), "the wake is not in the record");
        assert!(said.contains("1 line"), "the seed did not say how many lines it skipped: {said:?}");
    }

}

#[cfg(test)]
mod retained_device_work {
    #[test]
    fn a_devices_retained_work_survives_other_devices_recent_entries() {
        let root = crate::storage::scratch::root().join(format!("retained-device-work-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let earlier = serde_json::json!({"device":"quiet","level":"write","outcome":"done","action":"kept work","ts":crate::events::clock::now_iso8601()});
        let later = serde_json::json!({"device":"busy","level":"read","outcome":"done","action":"read","ts":crate::events::clock::now_iso8601()});
        let mut text = format!("{earlier}\n");
        for _ in 0..4_096 { text.push_str(&format!("{later}\n")); }
        std::fs::write(super::record_path(&root), text).unwrap();
        let worked = super::last_work_of_each(&root);
        let acted = super::last_of_each(&root);
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(worked.get("quiet"), Some(&earlier), "retained work disappeared behind other devices' entries");
        assert_eq!(acted.get("quiet"), Some(&earlier), "retained last action disappeared");
        assert_eq!(acted.get("busy"), Some(&later));
    }
}

#[cfg(test)]
mod retention_tests {
    #[test]
    fn the_manual_says_how_long_the_device_record_keeps_an_entry() {
        let days = super::KEPT_FOR_SECS / (24 * 60 * 60);
        let manual = include_str!("../../docs/manual.md");
        let described = manual.split("\n\n").find(|paragraph| paragraph.contains("`device_record.jsonl`"))
            .expect("the manual no longer describes the device record");
        assert!(
            described.replace('\n', " ").contains(&format!("{days} days")),
            "the device record drops every entry older than {days} days when the next one is appended, and the manual's description of it does not say so:\n{described}"
        );
    }
}

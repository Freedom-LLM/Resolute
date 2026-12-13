use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub const DISK_FREE_FLOOR_KEY: &str = "daemon.disk_free_floor_mb";
pub const DISK_FREE_FLOOR_MB: u64 = 2048;
const MB: u64 = 1024 * 1024;

pub fn floor_mb(config: Option<&crate::config::Config>) -> u64 {
    config
        .and_then(|config| config.get(DISK_FREE_FLOOR_KEY))
        .and_then(|entry| entry.node.as_integer())
        .map_or(DISK_FREE_FLOOR_MB, |mb| mb.max(0) as u64)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Crossing {
    WentLow(String),
    CameBack(String),
}

#[derive(Default)]
pub struct Watch {
    low: Mutex<Option<String>>,
}

impl Watch {
    pub fn look(&self, root: &Path, free: Option<u64>, floor_mb: u64) -> Option<Crossing> {
        let free = free?;
        let mut low = self.low.lock().unwrap_or_else(|e| e.into_inner());
        let under = floor_mb > 0 && free < floor_mb.saturating_mul(MB);
        match (under, low.is_some()) {
            (true, false) => {
                let said = format!(
                    "The disk holding {} has {} MB free, under the {floor_mb} MB that `{DISK_FREE_FLOOR_KEY}` sets. Sessions, logs and backups written there fail once it fills: free space on that disk, or point `data_root` at a larger one.",
                    root.display(),
                    free / MB
                );
                *low = Some(said.clone());
                Some(Crossing::WentLow(said))
            }
            (false, true) => {
                *low = None;
                Some(Crossing::CameBack(format!(
                    "The disk holding {} has {} MB free again, over the {floor_mb} MB that `{DISK_FREE_FLOOR_KEY}` sets.",
                    root.display(),
                    free / MB
                )))
            }
            _ => None,
        }
    }

    pub fn low_now(&self) -> Option<String> {
        self.low.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

pub fn tell(crossing: &Crossing, log: &super::log::DaemonLog, clients: &dyn Fn(&str), pages: &dyn Fn(String)) {
    let said = match crossing {
        Crossing::WentLow(said) => {
            log.error(said);
            said
        }
        Crossing::CameBack(said) => {
            log.write(said);
            said
        }
    };
    clients(said);
    pages(said.clone());
}

struct Unwritten {
    lines: AtomicU64,
    last: Mutex<Option<(std::path::PathBuf, String)>>,
    dropped_at: AtomicU64,
    written_again_at: AtomicU64,
    noted: AtomicBool,
}

fn unwritten() -> &'static Unwritten {
    static HELD: Unwritten = Unwritten { lines: AtomicU64::new(0), last: Mutex::new(None), dropped_at: AtomicU64::new(0), written_again_at: AtomicU64::new(0), noted: AtomicBool::new(false) };
    &HELD
}

const A_RECOVERED_NOTICE_LASTS: u64 = 86_400;

fn seconds_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

fn ago(then: u64, now: u64) -> String {
    match now.saturating_sub(then) {
        0..=59 => "less than a minute ago".to_string(),
        seconds @ 60..=119 => format!("{} minute ago", seconds / 60),
        seconds @ 120..=3_599 => format!("{} minutes ago", seconds / 60),
        seconds @ 3_600..=7_199 => format!("{} hour ago", seconds / 3_600),
        seconds @ 7_200..=86_399 => format!("{} hours ago", seconds / 3_600),
        seconds @ 86_400..=172_799 => format!("{} day ago", seconds / 86_400),
        seconds => format!("{} days ago", seconds / 86_400),
    }
}

fn dropped_at_in(note: &str) -> u64 {
    note.lines().nth(2).and_then(|at| at.trim().parse().ok()).unwrap_or(0)
}

fn write_the_note(path: &Path, lines: u64, why: &str, at: u64) -> bool {
    crate::storage::atomic::write_replace(
        &unwritten_lines_note(path),
        format!("{lines}\n{}\n{at}\n", why.replace(['\n', '\r'], " ")).as_bytes(),
        crate::storage::perms::Policy::new(crate::storage::perms::DATA_DEFAULT),
        crate::storage::perms::Class::Data,
    )
    .is_ok()
}

fn forget_the_unwritten_lines() {
    unwritten().lines.store(0, Ordering::SeqCst);
    unwritten().dropped_at.store(0, Ordering::SeqCst);
    unwritten().written_again_at.store(0, Ordering::SeqCst);
    unwritten().noted.store(false, Ordering::SeqCst);
    *unwritten().last.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub fn a_log_line_was_written(path: &Path) {
    if unwritten().lines.load(Ordering::SeqCst) == 0 || unwritten().written_again_at.load(Ordering::SeqCst) != 0 {
        return;
    }
    let now = seconds_now();
    if unwritten().written_again_at.compare_exchange(0, now, Ordering::SeqCst, Ordering::SeqCst).is_err() {
        return;
    }
    let why = unwritten().last.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|(_, why)| why.clone()).unwrap_or_default();
    if write_the_note(path, unwritten().lines.load(Ordering::SeqCst), &why, unwritten().dropped_at.load(Ordering::SeqCst)) {
        unwritten().noted.store(true, Ordering::SeqCst);
    }
}

fn unwritten_lines_note(log: &Path) -> std::path::PathBuf {
    let mut name = log.file_name().unwrap_or_default().to_os_string();
    name.push(".unwritten");
    log.with_file_name(name)
}

const MOST_NOTE_BYTES: u64 = 4096;

fn the_note_beside(log: &Path) -> Option<String> {
    use std::io::Read;
    let mut held = String::new();
    crate::storage::atomic::open_regular_file(&unwritten_lines_note(log), true).ok()?.take(MOST_NOTE_BYTES + 1).read_to_string(&mut held).ok()?;
    (held.len() as u64 <= MOST_NOTE_BYTES).then_some(held)
}

fn lines_counted_in(note: &str) -> (u64, String) {
    let mut lines = note.lines();
    let count = lines.next().and_then(|count| count.trim().parse().ok()).unwrap_or(0);
    (count, lines.next().unwrap_or_default().to_string())
}

pub fn a_log_line_was_not_written(path: &Path, why: &std::io::Error) {
    let now = seconds_now();
    unwritten().lines.fetch_add(1, Ordering::SeqCst);
    unwritten().dropped_at.store(now, Ordering::SeqCst);
    unwritten().written_again_at.store(0, Ordering::SeqCst);
    if let Ok(mut last) = unwritten().last.try_lock() {
        *last = Some((path.to_path_buf(), why.to_string()));
    }
    let earlier = the_note_beside(path).map_or(0, |held| lines_counted_in(&held).0);
    if write_the_note(path, earlier.saturating_add(1), &why.to_string(), now) {
        unwritten().noted.store(true, Ordering::SeqCst);
    }
}

pub fn carry_unwritten_lines_from_before(log: &Path) -> Option<String> {
    let note = unwritten_lines_note(log);
    let (lines, why) = lines_counted_in(&the_note_beside(log)?);
    if lines == 0 {
        return None;
    }
    unwritten().lines.fetch_add(lines, Ordering::SeqCst);
    unwritten().noted.store(true, Ordering::SeqCst);
    let held = the_note_beside(log).map_or(0, |held| dropped_at_in(&held));
    if held != 0 && unwritten().dropped_at.load(Ordering::SeqCst) == 0 {
        unwritten().dropped_at.store(held, Ordering::SeqCst);
    }
    let mut last = unwritten().last.lock().unwrap_or_else(|e| e.into_inner());
    if last.is_none() {
        *last = Some((log.to_path_buf(), why.clone()));
    }
    Some(format!(
        "{lines} daemon log line{} could not be written to {} before this start ({why}), so the log is missing {}. The count is kept in {} until it is removed; the operator removes it once the disk has room and the log is writable.",
        if lines == 1 { "" } else { "s" },
        log.display(),
        if lines == 1 { "it" } else { "them" },
        note.display()
    ))
}

pub fn log_lines_not_written() -> Option<String> {
    let lines = unwritten().lines.load(Ordering::SeqCst);
    if lines == 0 {
        return None;
    }
    let last = unwritten().last.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let now = seconds_now();
    let dropped = unwritten().dropped_at.load(Ordering::SeqCst);
    let written_again = unwritten().written_again_at.load(Ordering::SeqCst);
    if let Some((path, _)) = &last {
        let note = unwritten_lines_note(path);
        if unwritten().noted.load(Ordering::SeqCst) && std::fs::symlink_metadata(&note).is_err_and(|why| why.kind() == std::io::ErrorKind::NotFound) {
            forget_the_unwritten_lines();
            return None;
        }
        if written_again != 0 && now.saturating_sub(written_again) >= A_RECOVERED_NOTICE_LASTS && std::fs::remove_file(&note).is_ok() {
            forget_the_unwritten_lines();
            return None;
        }
    }
    let when = if dropped == 0 { String::new() } else { format!(", the last {}", ago(dropped, now)) };
    Some(match last {
        Some((path, why)) if written_again != 0 => format!(
            "{lines} daemon log line{} could not be written to {} ({why}{when}), so the log is missing {}. The log has been written normally again since {}, so nothing is being lost now. This notice clears itself a day after that, or at once when {} is removed.",
            if lines == 1 { "" } else { "s" },
            path.display(),
            if lines == 1 { "it" } else { "them" },
            ago(written_again, now),
            unwritten_lines_note(&path).display()
        ),
        Some((path, why)) => format!(
            "{lines} daemon log line{} could not be written to {} ({why}{when}), so the log is missing {}. Free space on that disk or give this account write access to the file, then remove {} to clear this notice.",
            if lines == 1 { "" } else { "s" },
            path.display(),
            if lines == 1 { "it" } else { "them" },
            unwritten_lines_note(&path).display()
        ),
        None => format!("{lines} daemon log line{} could not be written, so the log is missing {}.", if lines == 1 { "" } else { "s" }, if lines == 1 { "it" } else { "them" }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = crate::storage::scratch::root().join(format!("daemon-space-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_notice_of_dropped_log_lines_says_when_and_clears_after_the_log_is_written_again() {
        if let Some(probe) = std::env::var_os("RESOLUTE_DROPPED_LINES_PROBE") {
            let log = std::path::PathBuf::from(probe);
            let note = unwritten_lines_note(&log);
            for _ in 0..2 { a_log_line_was_not_written(&log, &std::io::Error::other("planted: the disk is full")); }
            println!("during=[{}]", log_lines_not_written().unwrap_or_default());
            a_log_line_was_written(&log);
            println!("after=[{}]", log_lines_not_written().unwrap_or_default());
            println!("noted=[{}]", std::fs::read_to_string(&note).unwrap_or_default().lines().next().unwrap_or_default());
            unwritten().written_again_at.store(seconds_now() - A_RECOVERED_NOTICE_LASTS - 1, Ordering::SeqCst);
            println!("a_day_later=[{}] note_kept=[{}]", log_lines_not_written().unwrap_or_default(), note.exists());
            a_log_line_was_not_written(&log, &std::io::Error::other("planted: the disk is full"));
            std::fs::remove_file(&note).unwrap();
            println!("removed=[{}]", log_lines_not_written().unwrap_or_default());
            return;
        }
        let dir = scratch("dropped-lines-recover");
        let log = dir.join("daemon.log");
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "daemon::space::tests::a_notice_of_dropped_log_lines_says_when_and_clears_after_the_log_is_written_again", "--nocapture"])
            .env("RESOLUTE_DROPPED_LINES_PROBE", &log)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stdout).into_owned();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let field = |name: &str| said.split(&format!("{name}=[")).nth(1).and_then(|rest| rest.split(']').next()).unwrap_or_default().to_string();
        assert!(field("during").contains("2 daemon log lines") && field("during").contains("less than a minute ago") && field("during").contains("Free space"), "the control failed: a notice while lines are being dropped did not say so and when: {said}");
        assert!(field("after").contains("written normally again") && field("after").contains("nothing is being lost now"), "a notice after the log was written again still reads as a live failure: {said}");
        assert_eq!(field("noted"), "2", "the note beside the log does not hold the count the page is told: {said}");
        assert!(field("a_day_later").is_empty() && field("note_kept") == "false", "a day after the log recovered, the notice and its note were kept: {said}");
        assert!(field("removed").is_empty(), "removing the note did not clear the notice in the running daemon: {said}");
    }

    #[test]
    fn the_unwritten_lines_note_is_read_only_up_to_its_cap() {
        let dir = scratch("unwritten-note-cap");
        let log = dir.join("daemon.log");
        std::fs::write(unwritten_lines_note(&log), "2\nno space left\n").unwrap();
        let small = the_note_beside(&log);
        std::fs::write(unwritten_lines_note(&log), format!("3\n{}\n", "x".repeat(MOST_NOTE_BYTES as usize))).unwrap();
        let large = the_note_beside(&log);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(small.as_deref().map(lines_counted_in), Some((2, "no space left".to_string())), "the control failed: a small note was not read");
        assert_eq!(large, None, "a note past its cap was read whole");
    }

    #[test]
    fn daemon_log_lines_not_written_are_still_said_after_a_restart() {
        if let Some(probe) = std::env::var_os("RESOLUTE_UNWRITTEN_LINES_PROBE") {
            let log = std::path::PathBuf::from(probe);
            println!("carried=[{}]", carry_unwritten_lines_from_before(&log).unwrap_or_default());
            if std::env::var_os("RESOLUTE_UNWRITTEN_LINES_FAIL").is_some() {
                a_log_line_was_not_written(&log, &std::io::Error::other("planted: no space left on the disk"));
                a_log_line_was_not_written(&log, &std::io::Error::other("planted: no space left on the disk"));
            }
            println!("status=[{}]", log_lines_not_written().unwrap_or_default());
            return;
        }
        let dir = scratch("unwritten-lines-restart");
        let log = dir.join("daemon.log");
        let start = |failing: bool| {
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command.args(["--exact", "daemon::space::tests::daemon_log_lines_not_written_are_still_said_after_a_restart", "--nocapture"]).env("RESOLUTE_UNWRITTEN_LINES_PROBE", &log).env_remove("RESOLUTE_UNWRITTEN_LINES_FAIL");
            if failing {
                command.env("RESOLUTE_UNWRITTEN_LINES_FAIL", "1");
            }
            let output = command.output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            let said = String::from_utf8_lossy(&output.stdout).into_owned();
            let field = |name: &str| said.split(&format!("{name}=[")).nth(1).and_then(|rest| rest.split(']').next()).map(str::to_string);
            (field("carried"), field("status"))
        };
        let fresh = start(false);
        let failed = start(true);
        let restarted = start(false);
        let note = unwritten_lines_note(&log);
        std::fs::remove_file(&note).unwrap();
        let cleared = start(false);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(fresh, (Some(String::new()), Some(String::new())), "the control failed: a first start with no unwritten line said one");
        assert!(failed.1.as_deref().is_some_and(|said| said.contains("2 daemon log lines") && said.contains(&note.display().to_string())), "the control failed: the run whose lines failed did not say so, or did not say how to clear it: {failed:?}");
        assert!(restarted.0.as_deref().is_some_and(|said| said.contains("2 daemon log lines") && said.contains("before this start") && said.contains("planted: no space left")), "a restart forgot that the daemon log is missing lines: {restarted:?}");
        assert!(restarted.1.as_deref().is_some_and(|said| said.contains("2 daemon log lines")), "after a restart, the daemon status no longer says the log is missing lines: {restarted:?}");
        assert_eq!(cleared, (Some(String::new()), Some(String::new())), "removing the note did not clear the notice");
        let start = crate::storage::atomic::read_regular_text(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/main.rs")).unwrap();
        let opened = start.find("DaemonLog::open_at_level(").expect("the daemon opens its log at start");
        let carried = start.find("daemon::space::carry_unwritten_lines_from_before(log.path())").expect("the daemon does not carry the unwritten-lines count at start");
        assert!(opened < carried, "the daemon carries the unwritten-lines count before its log is open");
    }

    #[test]
    fn a_disk_under_the_floor_is_said_once_until_it_comes_back_and_then_said_again() {
        let watch = Watch::default();
        let root = Path::new("/data");
        let low = watch.look(root, Some(100 * MB), 2048);
        let again = watch.look(root, Some(90 * MB), 2048);
        let unknown = watch.look(root, None, 2048);
        let back = watch.look(root, Some(5000 * MB), 2048);
        let still = watch.look(root, Some(5000 * MB), 2048);
        let low_again = watch.look(root, Some(10 * MB), 2048);
        assert!(matches!(&low, Some(Crossing::WentLow(said)) if said.contains("/data") && said.contains("100 MB free") && said.contains(DISK_FREE_FLOOR_KEY)), "{low:?}");
        assert_eq!(again, None, "a disk still under the floor was said again");
        assert_eq!(unknown, None, "a disk whose free space could not be read was called recovered");
        assert!(matches!(&back, Some(Crossing::CameBack(said)) if said.contains("free again")), "{back:?}");
        assert_eq!(still, None, "a disk still over the floor was said again");
        assert!(matches!(low_again, Some(Crossing::WentLow(_))), "a second crossing was not said");
        assert!(matches!(watch.look(root, Some(0), 0), Some(Crossing::CameBack(_))), "a warning stays up after the floor was turned off");
        assert_eq!(Watch::default().look(root, Some(0), 0), None, "a floor of 0 still watches");
    }

    #[test]
    fn a_crossing_reaches_the_daemon_log_every_attached_client_and_every_page() {
        let dir = scratch("tell");
        let log = super::super::log::DaemonLog::open(&dir.join("daemon.log"), false).unwrap();
        let clients = std::cell::RefCell::new(Vec::new());
        let pages = std::cell::RefCell::new(Vec::new());
        tell(&Crossing::WentLow("the disk is low".into()), &log, &|said| clients.borrow_mut().push(said.to_string()), &|said| pages.borrow_mut().push(said));
        let logged = std::fs::read_to_string(dir.join("daemon.log")).unwrap_or_default();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(logged.contains("[error] the disk is low"), "{logged}");
        assert_eq!(clients.into_inner(), vec!["the disk is low".to_string()]);
        assert_eq!(pages.into_inner(), vec!["the disk is low".to_string()]);
    }

    #[test]
    fn the_daemon_status_says_the_disk_is_under_the_floor_while_it_is() {
        let dir = scratch("status");
        let registry = crate::daemon::registry::Registry::new(dir.clone(), crate::daemon::perm::Broker::new());
        let said = |status: &serde_json::Value| status["warnings"].as_array().into_iter().flatten().filter_map(serde_json::Value::as_str).any(|warning| warning.contains(DISK_FREE_FLOOR_KEY));
        let before = registry.what_the_daemon_is_doing();
        let crossed = registry.look_at_the_disk(Some(MB), 2048);
        let during = registry.what_the_daemon_is_doing();
        registry.look_at_the_disk(Some(4096 * MB), 2048);
        let after = registry.what_the_daemon_is_doing();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(matches!(crossed, Some(Crossing::WentLow(_))), "the control failed: {crossed:?}");
        assert!(!said(&before), "the control failed: {before}");
        assert!(said(&during), "`daemon status` does not say the disk is under the floor: {during}");
        assert!(!said(&after), "`daemon status` still says the disk is low after it came back: {after}");
    }
}

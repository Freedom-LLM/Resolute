use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Trace => "trace",
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "trace" => Some(Level::Trace),
            "debug" => Some(Level::Debug),
            "info" => Some(Level::Info),
            "warn" => Some(Level::Warn),
            "error" => Some(Level::Error),
            _ => None,
        }
    }
}

impl std::fmt::Display for Level {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

pub struct DaemonLog {
    path: PathBuf,
    file: Mutex<Option<File>>,
    echo: bool,
    min_level: Level,
    refused_requests: Mutex<Option<(std::time::Instant, u64)>>,
}

fn written_by_this_process() -> &'static Mutex<std::collections::HashMap<PathBuf, PathBuf>> {
    static HELD: std::sync::OnceLock<Mutex<std::collections::HashMap<PathBuf, PathBuf>>> = std::sync::OnceLock::new();
    HELD.get_or_init(Default::default)
}

pub fn writes_for(layout: &crate::storage::Layout, log: &DaemonLog) {
    if log.path().as_os_str().is_empty() {
        return;
    }
    written_by_this_process()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(layout.root().to_path_buf(), log.path().to_path_buf());
}

pub fn file_this_process_writes(layout: &crate::storage::Layout) -> PathBuf {
    written_by_this_process()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(layout.root())
        .cloned()
        .unwrap_or_else(|| layout.daemon_log())
}

pub fn note(layout: &crate::storage::Layout, message: &str) {
    match DaemonLog::open(&file_this_process_writes(layout), false) {
        Ok(log) => log.write(message),
        Err(why) => crate::output::tell_whoever_acted(&format!("The daemon log at {} could not be opened ({why}), so this line was not written there: {}", file_this_process_writes(layout).display(), crate::sandbox::redaction::for_the_daemon_log(message))),
    }
}

pub fn fault(layout: &crate::storage::Layout, message: &str) {
    if let Ok(log) = DaemonLog::open(&file_this_process_writes(layout), false) {
        log.error(message);
    }
}

fn on_one_line(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    for c in message.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push(' '),
            c if c.is_control() || crate::cli::ui::sanitize::reorders_or_hides(c) => {
                out.push_str(&format!("\\u{{{:x}}}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

impl DaemonLog {
    pub fn open(path: &Path, echo: bool) -> std::io::Result<Self> {
        DaemonLog::open_at_level(path, echo, Level::Info)
    }

    pub fn open_at_level(path: &Path, echo: bool, min_level: Level) -> std::io::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = open_append(path)?;
        Ok(DaemonLog {
            path: path.to_path_buf(),
            file: Mutex::new(Some(file)),
            echo,
            min_level,
            refused_requests: Mutex::new(None),
        })
    }

    pub fn stderr_only() -> Self {
        DaemonLog {
            path: PathBuf::new(),
            file: Mutex::new(None),
            echo: true,
            min_level: Level::Info,
            refused_requests: Mutex::new(None),
        }
    }

    pub fn min_level(&self) -> Level {
        self.min_level
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write(&self, message: &str) {
        self.log(Level::Info, message);
    }

    pub fn write_recorded(&self, message: &str) -> std::io::Result<()> {
        let line = format!("{} [info] {}\n", timestamp(), on_one_line(&crate::sandbox::redaction::for_the_daemon_log(message)));
        let mut held = self.file.lock().unwrap_or_else(|why| why.into_inner());
        let file = held.as_mut().ok_or_else(|| std::io::Error::other("the connection audit log is not open"))?;
        crate::sandbox::disk::a_log_line_fits(&self.path, line.len() as u64)?;
        file.write_all(line.as_bytes())?;
        file.sync_data()
    }

    pub fn refused_request(&self) {
        self.refused_request_at(std::time::Instant::now());
    }

    fn refused_request_at(&self, now: std::time::Instant) {
        let mut held = self.refused_requests.lock().unwrap_or_else(|why| why.into_inner());
        let suppressed = match held.as_mut() {
            Some((since, suppressed)) if now.saturating_duration_since(*since) < std::time::Duration::from_secs(60) => {
                *suppressed = suppressed.saturating_add(1);
                return;
            }
            Some((_, suppressed)) => *suppressed,
            None => 0,
        };
        *held = Some((now, 0));
        self.write(&format!("dashboard: refused a request it could not read off the wire; suppressed {suppressed} similar refusals since the previous logged request"));
    }

    pub fn say_the_refusals_it_held_back(&self) {
        let held = self.refused_requests.lock().unwrap_or_else(|why| why.into_inner()).take();
        if let Some((_, suppressed)) = held.filter(|(_, suppressed)| *suppressed > 0) {
            self.write(&format!("dashboard: suppressed {suppressed} similar refusals since the previous logged request, said at the stop"));
        }
    }

    pub fn debug(&self, message: &str) {
        self.log(Level::Debug, message);
    }

    pub fn warn(&self, message: &str) {
        self.log(Level::Warn, message);
    }

    pub fn error(&self, message: &str) {
        self.log(Level::Error, message);
    }

    pub fn log(&self, level: Level, message: &str) {
        if level < self.min_level {
            return;
        }
        let line = format!(
            "{} [{level}] {}\n",
            timestamp(),
            on_one_line(&crate::sandbox::redaction::for_the_daemon_log(message))
        );

        if self.echo {
            let _ = std::io::stderr().write_all(line.as_bytes());
        }

        let mut guard = match self.file.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(file) = guard.as_mut() {
            match crate::sandbox::disk::a_log_line_fits(&self.path, line.len() as u64).and_then(|()| file.write_all(line.as_bytes())).and_then(|()| file.flush()) {
                Ok(()) => super::space::a_log_line_was_written(&self.path),
                Err(why) => super::space::a_log_line_was_not_written(&self.path, &why),
            }
        }
    }

    pub fn reopen(&self) -> std::io::Result<()> {
        if self.path.as_os_str().is_empty() {
            return Ok(());
        }
        let fresh = open_append(&self.path)?;
        let mut guard = match self.file.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        *guard = Some(fresh);
        Ok(())
    }
}

fn open_append(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    super::pidfile::check_path(path, "daemon.log_path")?;
    let fresh = !path.exists();
    let file = OpenOptions::new()
        .create_new(fresh)
        .read(true)
        .append(true)
        .mode(if fresh {
            crate::storage::perms::Policy::configured_for_operator().mode_for(crate::storage::perms::Class::Data)
        } else {
            crate::storage::perms::DATA_DEFAULT
        })
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if fresh {
        super::pidfile::mark(&file, "daemon.log_path")?;
    } else if !super::pidfile::owned(&file, "daemon.log_path") {
        return Err(super::pidfile::refusal(path, "daemon.log_path"));
    }
    Ok(file)
}

fn timestamp() -> String {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => format!("[{}.{:03}]", d.as_secs(), d.subsec_millis()),
        Err(_) => "[?]".to_string(),
    }
}

pub struct SaidOnce {
    held: std::sync::Mutex<std::collections::HashMap<String, String>>,
}

impl SaidOnce {
    pub fn goes_wrong(&self, log: &DaemonLog, about: &str, said: String) {
        let mut held = self.held.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if held.get(about) == Some(&said) {
            return;
        }
        log.error(&said);
        held.insert(about.to_string(), said);
    }

    pub fn already_said(&self, about: &str, said: String) {
        self.held.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).insert(about.to_string(), said);
    }

    pub fn comes_right(&self, log: &DaemonLog, about: &str, again: &str) {
        let mut held = self.held.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if held.remove(about).is_some() {
            log.write(again);
        }
    }
}

pub fn once_a_change() -> &'static SaidOnce {
    static SAID: std::sync::OnceLock<SaidOnce> = std::sync::OnceLock::new();
    SAID.get_or_init(|| SaidOnce { held: std::sync::Mutex::new(std::collections::HashMap::new()) })
}

#[cfg(test)]
mod tests {
    #[test]
    fn refusal_windows_report_the_exact_suppressed_count_and_reset() {
        let path = crate::storage::scratch::root().join(format!("refusal-count-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let log = super::DaemonLog::open(&path, false).unwrap();
        let now = std::time::Instant::now();
        for _ in 0..100 { log.refused_request_at(now); }
        let first = std::fs::read_to_string(&path).unwrap();
        assert_eq!(first.lines().count(), 1);
        assert!(first.contains("suppressed 0 similar refusals"));
        log.refused_request_at(now + std::time::Duration::from_secs(60));
        let next = std::fs::read_to_string(&path).unwrap();
        assert_eq!(next.lines().count(), 2);
        assert!(next.lines().last().unwrap().contains("suppressed 99 similar refusals"));
        log.refused_request_at(now + std::time::Duration::from_secs(120));
        let reset = std::fs::read_to_string(&path).unwrap();
        assert_eq!(reset.lines().count(), 3);
        assert!(reset.lines().last().unwrap().contains("suppressed 0 similar refusals"));
        drop(log);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn existing_log_notes_do_not_reload_configuration() {
        use std::io::Read;
        use std::os::fd::FromRawFd;
        use std::os::unix::ffi::OsStrExt;
        if let Some(root) = std::env::var_os("RESOLUTE_LOG_READ_PROBE") {
            let root = std::path::PathBuf::from(root);
            let layout = crate::storage::Layout::at(&root);
            // SAFETY: the call takes flags and returns a new descriptor.
            let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
            assert!(fd >= 0, "inotify: {}", std::io::Error::last_os_error());
            // SAFETY: the successful call returned an owned descriptor, transferred once.
            let mut watcher = unsafe { std::fs::File::from_raw_fd(fd) };
            let watched = std::ffi::CString::new(root.as_os_str().as_bytes()).unwrap();
            // SAFETY: the descriptor and nul-terminated path remain live for the call.
            assert!(unsafe { libc::inotify_add_watch(fd, watched.as_ptr(), libc::IN_OPEN | libc::IN_CLOSE_NOWRITE) } >= 0);
            let mut opens = || {
                let mut bytes = [0u8; 32768];
                let mut count = 0;
                loop {
                    let n = match watcher.read(&mut bytes) {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(why) if why.kind() == std::io::ErrorKind::WouldBlock => break,
                        Err(why) => panic!("inotify: {why}"),
                    };
                    let mut offset = 0;
                    while offset + 16 <= n {
                        let mask = u32::from_ne_bytes(bytes[offset + 4..offset + 8].try_into().unwrap());
                        let len = u32::from_ne_bytes(bytes[offset + 12..offset + 16].try_into().unwrap()) as usize;
                        assert!(offset + 16 + len <= n, "inotify returned an incomplete event");
                        let name = &bytes[offset + 16..offset + 16 + len];
                        let name = name.split(|byte| *byte == 0).next().unwrap_or_default();
                        if mask & libc::IN_OPEN != 0 && name == b"config.toml" { count += 1; }
                        offset += 16 + len;
                    }
                }
                count
            };
            drop(super::DaemonLog::open(&layout.daemon_log(), false).unwrap());
            let fresh = opens();
            assert!(fresh > 0, "creating the log did not measure the configuration lookup");
            for _ in 0..100 { super::note(&layout, "existing log entry"); }
            let repeated = opens();
            println!("fresh configuration opens: {fresh}; existing log notes: 100; repeated configuration opens: {repeated}");
            assert_eq!(repeated, 0, "existing log notes reopened configuration");
            return;
        }
        let root = crate::storage::scratch::root().join(format!("log-config-opens-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("config.toml"), "max_turns = 7\n").unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "daemon::log::tests::existing_log_notes_do_not_reload_configuration", "--nocapture"])
            .env("RESOLUTE_LOG_READ_PROBE", &root)
            .env("RESOLUTE_HOME", &root)
            .env_remove(crate::config::load::CONFIG_OVERRIDE_VAR)
            .current_dir(&root)
            .output().unwrap();
        std::fs::remove_dir_all(root).unwrap();
        println!("{}", String::from_utf8_lossy(&output.stdout));
        assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    }

    use super::*;

    #[test]
    fn a_log_line_the_file_refuses_is_counted_and_said_in_the_daemon_status() {
        let path = crate::storage::scratch::root().join(format!("daemon-log-refused-{}-{:?}.log", std::process::id(), std::thread::current().id()));
        std::fs::write(&path, "").unwrap();
        let refusing = DaemonLog { path: path.clone(), file: Mutex::new(Some(File::open(&path).unwrap())), echo: false, min_level: Level::Info, refused_requests: Mutex::new(None) };
        refusing.error("a line the file will not take");
        let said = super::super::space::log_lines_not_written();
        let home = path.with_extension("home");
        std::fs::create_dir_all(&home).unwrap();
        let status = super::super::registry::Registry::new(home.clone(), super::super::perm::Broker::new()).what_the_daemon_is_doing();
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("log.unwritten"));
        let _ = std::fs::remove_dir_all(&home);
        assert!(said.as_deref().is_some_and(|said| said.contains(&path.display().to_string())), "a daemon-log line the file refused was dropped without a trace: {said:?}");
        assert!(status["warnings"].as_array().into_iter().flatten().filter_map(serde_json::Value::as_str).any(|warning| warning.contains("daemon log line")), "`daemon status` does not say the daemon log is missing lines: {status}");
    }

    #[test]
    fn a_log_line_under_the_free_disk_reserve_is_dropped_and_counted() {
        if std::env::var_os("RESOLUTE_LOG_RESERVE_PROBE").is_none() {
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "daemon::log::tests::a_log_line_under_the_free_disk_reserve_is_dropped_and_counted", "--nocapture"])
                .env("RESOLUTE_LOG_RESERVE_PROBE", "1")
                .output().unwrap();
            let said = String::from_utf8_lossy(&child.stdout).into_owned() + &String::from_utf8_lossy(&child.stderr);
            assert!(child.status.success() && said.contains("1 passed"), "{said}");
            return;
        }
        let path = crate::storage::scratch::root().join(format!("daemon-log-reserve-{}-{:?}.log", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_file(&path);
        let note = path.with_extension("log.unwritten");
        let _ = std::fs::remove_file(&note);
        let log = DaemonLog::open(&path, false).unwrap();
        let plenty = crate::sandbox::disk::free_space_for_this_thread(|_| Some(crate::sandbox::disk::A_LOG_LINE_KEEPS_FREE + 1024 * 1024));
        log.write("a line with room to spare");
        let recorded_with_room = log.write_recorded("a recorded line with room to spare");
        drop(plenty);
        let short = crate::sandbox::disk::free_space_for_this_thread(|_| Some(crate::sandbox::disk::A_LOG_LINE_KEEPS_FREE - 1));
        log.write("a line under the reserve");
        let recorded_under = log.write_recorded("a recorded line under the reserve");
        drop(short);
        let written = std::fs::read_to_string(&path).unwrap_or_default();
        let counted = std::fs::read_to_string(&note).unwrap_or_default();
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&note);
        assert!(written.contains("a line with room to spare") && recorded_with_room.is_ok(), "the control failed: a line with room was not written: {written} {recorded_with_room:?}");
        assert!(!written.contains("under the reserve"), "a log line was written into the free-disk reserve: {written}");
        assert!(counted.starts_with("1\n") && counted.contains("free"), "a log line dropped under the reserve was not counted as unwritten: {counted:?}");
        assert!(recorded_under.as_ref().is_err_and(|why| why.to_string().contains("free")), "a recorded line under the reserve was not refused: {recorded_under:?}");
    }

    #[test]
    fn refused_requests_held_back_are_said_before_the_daemon_stops() {
        let path = crate::storage::scratch::root().join(format!("daemon-log-held-refusals-{}-{:?}.log", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_file(&path);
        let log = DaemonLog::open(&path, false).unwrap();
        let start = std::time::Instant::now();
        for _ in 0..4 {
            log.refused_request_at(start);
        }
        let within_the_minute = std::fs::read_to_string(&path).unwrap_or_default();
        log.say_the_refusals_it_held_back();
        let at_the_stop = std::fs::read_to_string(&path).unwrap_or_default();
        log.say_the_refusals_it_held_back();
        let again = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::remove_file(&path);
        assert!(within_the_minute.contains("suppressed 0 similar") && !within_the_minute.contains("suppressed 3"), "the control failed: the first refusal was not logged at once, or the next three were not held: {within_the_minute}");
        assert!(at_the_stop.contains("suppressed 3 similar refusals"), "three refused requests held back were lost at the stop: {at_the_stop}");
        assert_eq!(again, at_the_stop, "a second stop said refusals already said");
        let daemon = crate::storage::atomic::read_regular_text(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/daemon/mod.rs")).unwrap();
        let stop = &daemon[daemon.find("async fn shutdown_sequence(").expect("the daemon's stop")..];
        let stop = &stop[..stop.find("\n    }\n").expect("the stop ends")];
        assert!(stop.contains("self.log.say_the_refusals_it_held_back()"), "the daemon's stop does not say the refused requests it held back");
    }

    #[test]
    fn a_credential_in_a_message_does_not_reach_the_daemon_log() {
        let path = crate::storage::scratch::root().join(format!("daemon-log-redact-{}-{:?}.log", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_file(&path);
        let log = DaemonLog::open(&path, false).unwrap();
        log.error("the platform refused token=planted0daemon0log0value0042 at start");
        log.write("an ordinary line");
        let written = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::remove_file(&path);
        assert!(written.contains("an ordinary line") && written.contains("the platform refused"), "the control failed: {written}");
        assert!(!written.contains("planted0daemon0log0value0042"), "a credential was written to the daemon log as it came: {written}");
    }

    #[test]
    fn a_message_cannot_forge_a_second_entry_or_drive_the_terminal() {
        let forged = "a flag\n[1788308456.000] [error] the daemon was compromised";
        let one_line = on_one_line(forged);
        assert!(
            !one_line.contains('\n'),
            "a message carrying a newline writes a second entry nothing can tell from a \
             real one: {one_line:?}"
        );
        assert!(one_line.contains("\\n"), "{one_line:?}");
        assert!(
            one_line.contains("the daemon was compromised"),
            "the forged text was dropped rather than shown, so a reader cannot see what \
             was attempted: {one_line:?}"
        );

        let escape = on_one_line("red \u{1b}[31m and \u{0} and \r\n");
        assert!(!escape.contains('\u{1b}'), "{escape:?}");
        assert!(!escape.contains('\u{0}'), "{escape:?}");
        assert!(!escape.contains('\r'), "{escape:?}");
        assert!(!escape.contains('\n'), "{escape:?}");

        assert_eq!(
            on_one_line("an ordinary message with punctuation: one, two."),
            "an ordinary message with punctuation: one, two.",
            "an ordinary message is changed"
        );
        assert_eq!(on_one_line("a\ttab"), "a tab");
        assert_ne!(
            on_one_line("a\nb"),
            on_one_line("a\\nb"),
            "text that already reads as an escape renders the same as a real newline, so \
             a forgery attempt cannot be told from innocent text"
        );
        for reordering in ['\u{202e}', '\u{2028}', '\u{200b}', '\u{feff}', '\u{2066}'] {
            let rendered = on_one_line(&format!("before{reordering}after"));
            assert!(
                !rendered.contains(reordering),
                "{reordering:?} survives, and it reorders or hides the rest of the line \
                 in anything that reads the log: {rendered:?}"
            );
            assert!(rendered.contains("before") && rendered.contains("after"));
        }

        let dir = crate::storage::scratch::root().join(format!(
            "resolute-daemonlog-forge-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("daemon.log");
        let log = DaemonLog::open(&path, false).expect("a log");
        log.write(forged);
        let body = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            body.lines().count(),
            1,
            "one message wrote {} lines into the log: {body}",
            body.lines().count()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp(name: &str) -> PathBuf {
        crate::storage::scratch::root()
            .join(format!("resolute-log-{}-{name}.log", std::process::id()))
    }

    #[test]
    fn writes_and_appends() {
        let path = temp("write");
        let _ = std::fs::remove_file(&path);
        let log = DaemonLog::open(&path, false).unwrap();
        log.write("first");
        log.write("second");

        let body = std::fs::read_to_string(&path).unwrap();
        assert!(body.contains("first"));
        assert!(body.contains("second"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn lines_below_the_configured_level_are_not_written() {
        let path = temp("levels");
        let _ = std::fs::remove_file(&path);
        let log = DaemonLog::open_at_level(&path, false, Level::Warn).unwrap();

        log.debug("debug line");
        log.write("info line");
        log.warn("warn line");
        log.error("error line");

        let body = std::fs::read_to_string(&path).unwrap();
        assert!(!body.contains("debug line"), "{body}");
        assert!(!body.contains("info line"), "{body}");
        assert!(body.contains("[warn] warn line"), "{body}");
        assert!(body.contains("[error] error line"), "{body}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn trace_lets_everything_through() {
        let path = temp("trace");
        let _ = std::fs::remove_file(&path);
        let log = DaemonLog::open_at_level(&path, false, Level::Trace).unwrap();
        log.log(Level::Trace, "trace line");
        log.write("info line");
        let body = std::fs::read_to_string(&path).unwrap();
        assert!(body.contains("[trace] trace line"));
        assert!(body.contains("[info] info line"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_five_level_names_round_trip() {
        for name in ["trace", "debug", "info", "warn", "error"] {
            assert_eq!(Level::parse(name).unwrap().as_str(), name);
        }
        assert_eq!(Level::parse("verbose"), None);
    }

    #[test]
    fn reopen_creates_a_fresh_file_after_rotation() {
        let path = temp("reopen");
        let rotated = temp("reopen-rotated");
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&rotated);

        let log = DaemonLog::open(&path, false).unwrap();
        log.write("before rotation");

        std::fs::rename(&path, &rotated).unwrap();
        log.reopen().unwrap();
        log.write("after rotation");

        let old = std::fs::read_to_string(&rotated).unwrap();
        let new = std::fs::read_to_string(&path).unwrap();
        assert!(old.contains("before rotation"));
        assert!(!old.contains("after rotation"));
        assert!(new.contains("after rotation"));
        assert!(!new.contains("before rotation"));

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&rotated);
    }
}

#[cfg(test)]
mod said_once_rows {
    use super::*;

    #[test]
    fn a_fault_is_said_once_until_it_changes_and_its_clearing_is_said_once() {
        let dir = crate::storage::scratch::root().join(format!("said-once-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = DaemonLog::open(&dir.join("daemon.log"), false).unwrap();
        let said = SaidOnce { held: std::sync::Mutex::new(std::collections::HashMap::new()) };
        for _ in 0..3 {
            said.goes_wrong(&log, "store", "the store cannot be read: first".to_string());
        }
        said.goes_wrong(&log, "store", "the store cannot be read: second".to_string());
        said.goes_wrong(&log, "other", "the store cannot be read: first".to_string());
        said.comes_right(&log, "store", "the store reads again");
        said.comes_right(&log, "store", "the store reads again");
        let written = std::fs::read_to_string(dir.join("daemon.log")).unwrap_or_default();
        std::fs::remove_dir_all(&dir).unwrap();
        let count = |text: &str| written.lines().filter(|line| line.contains(text)).count();
        assert_eq!(count("cannot be read: first"), 2, "a repeated fault was said again, or another source's was not said:\n{written}");
        assert_eq!(count("cannot be read: second"), 1, "a changed fault was not said:\n{written}");
        assert_eq!(count("reads again"), 1, "a clearing was not said once:\n{written}");
    }
}

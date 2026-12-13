use serde_json::{Map, Value, json};

use crate::reporting::{self, project::Project, report::ReportCall};

#[derive(Debug)]
pub struct Reported {
    pub result: Map<String, Value>,
    pub accepted: reporting::report::Accepted,
    pub reported_ts: u64,
}

pub fn run(
    project_root: &std::path::Path,
    project: Option<&Project>,
    agent: Option<&str>,
    session_id: &str,
    seq: u64,
    args: &Map<String, Value>,
) -> Result<Reported, String> {
    let metric = args
        .get("metric")
        .and_then(Value::as_str)
        .ok_or("Report: `metric` is required")?;
    let value = args
        .get("value")
        .cloned()
        .ok_or("Report: `value` is required")?;

    let call = ReportCall {
        metric: metric.to_string(),
        value: value.clone(),
    };
    if project.is_none()
        && let Some(fault) = manifest_fault(project_root)
    {
        return Err(fault);
    }
    let accepted = reporting::report::validate(project, agent, &call)
        .map_err(|err| format!("Report: {err}"))?;
    let project = project.ok_or("Report: the project definition vanished mid-call")?;

    let now = now_secs();
    let ts = crate::events::clock::iso8601(now as i64);

    let entry = reporting::history::HistoryEntry {
        metric: accepted.metric.clone(),
        value: accepted.value.clone(),
        reporter: accepted.reporter.clone(),
        project: accepted.project.clone(),
        session: session_id.to_string(),
        seq,
        ts: ts.clone(),
        task_id: None,
    };
    let directory = ReportDirectory::hold(project_root)?;
    let path = reporting::history_file(project_root);
    let _held = directory.lock()?;
    let mut entries = readable_history(&directory, project_root, project)?;
    let appended = append_history_in(&directory, project_root, &entry)?;
    keep_latest(&mut entries, appended);
    let kept_anyway = |why: String| {
        format!(
            "Report: the metric was recorded in {}, and the scoreboard could not be rewritten \
             from it: {why}. Do not report it again - that would record it twice; the scoreboard \
             is rebuilt from that history at the next report.",
            path.display()
        )
    };
    let refreshed = remember_history(&directory, &path, project, &entries)
        .and_then(|()| write_scoreboard(&directory, project_root, project, &entries, now))
        .map_err(&kept_anyway);

    let mut result = Map::new();
    if let Err(said) = refreshed {
        result.insert("warning".into(), json!(said));
    }
    result.insert("metric".into(), json!(accepted.metric));
    result.insert("value".into(), accepted.value.clone());
    result.insert("reported_ts".into(), json!(ts));
    result.insert("reported_seq".into(), json!(seq));
    result.insert("project".into(), json!(accepted.project));
    Ok(Reported {
        result,
        accepted,
        reported_ts: now,
    })
}

fn manifest_fault(project_root: &std::path::Path) -> Option<String> {
    let path = reporting::project_file(project_root);
    let text = match reporting::project::read_manifest(project_root) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            return Some(format!(
                "Report: {} cannot be read: {err}, so this project has no metrics to \
                 report against. The file is there; it is the reading of it that failed.",
                path.display()
            ));
        }
    };
    match reporting::project::load(&text) {
        Err(err) => Some(format!(
            "Report: {} does not read as a project, so this project has no metrics to \
             report against. {err}",
            path.display()
        )),
        Ok(project) => Some(format!(
            "Report: {} defines project `{}`, which this run does not carry, so there \
             is nothing to report against. A project is loaded when a run starts and \
             is not loaded again while it lasts.",
            path.display(),
            project.name
        )),
    }
}

pub fn load_project(project_root: &std::path::Path) -> Option<Project> {
    let text = reporting::project::read_manifest(project_root).ok()?;
    reporting::project::load(&text).ok()
}

pub(crate) struct ReportDirectory {
    project: std::fs::File,
    directory: std::fs::File,
    path: std::path::PathBuf,
}

impl ReportDirectory {
    pub(crate) fn hold(project_root: &std::path::Path) -> Result<Self, String> {
        use std::os::fd::{AsRawFd, FromRawFd};
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let project = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC).open(project_root)
            .map_err(|why| format!("Report: could not hold {}: {why}. Check the project path and its permissions, then try again.", project_root.display()))?;
        let path = project_root.join(".resolute");
        // SAFETY: project holds a directory and the terminated name is a single fixed component.
        let made = unsafe { libc::mkdirat(project.as_raw_fd(), c".resolute".as_ptr(), 0o700) };
        if made < 0 {
            let why = std::io::Error::last_os_error();
            if why.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(format!("Report: could not prepare {}: {why}. Check who owns it and whether this account may write there.", path.display()));
            }
        }
        // SAFETY: project remains held; O_NOFOLLOW and O_DIRECTORY refuse links and non-directories.
        let descriptor = unsafe { libc::openat(project.as_raw_fd(), c".resolute".as_ptr(), libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC) };
        if descriptor < 0 {
            let why = std::io::Error::last_os_error();
            if matches!(why.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) { crate::storage::obstacle::refuse(()); }
            return Err(format!("Report: could not hold {} without following a link: {}. Nothing was recorded. Replace a link with a real project directory, or check who owns it and whether this account may enter it.", path.display(), why));
        }
        // SAFETY: openat returned a fresh valid descriptor owned only by this File.
        let directory = unsafe { std::fs::File::from_raw_fd(descriptor) };
        let mode = directory.metadata().map_err(|why| format!("Report: could not examine {}: {why}. Check who owns it and whether this account may read it.", path.display()))?.permissions().mode() & 0o700;
        directory.set_permissions(std::fs::Permissions::from_mode(mode))
            .map_err(|why| format!("Report: could not tighten {}: {why}. Check who owns it and whether this account may change its permissions.", path.display()))?;
        Ok(Self { project, directory, path })
    }

    pub(crate) fn open_held_entry(&self, name: &std::ffi::CStr, flags: i32, mode: u32) -> std::io::Result<std::fs::File> {
        use std::os::fd::{AsRawFd, FromRawFd};
        let path = self.path.join(name.to_string_lossy().as_ref());
        // SAFETY: the fixed single-component name and held directory remain live; no link is followed.
        let descriptor = unsafe { libc::openat(self.directory.as_raw_fd(), name.as_ptr(), flags | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC, mode as libc::c_uint) };
        if descriptor < 0 {
            let why = std::io::Error::last_os_error();
            return Err(if why.raw_os_error() == Some(libc::ELOOP) {
                crate::storage::obstacle::refuse(std::io::Error::new(std::io::ErrorKind::PermissionDenied, format!("{} is a link. Nothing was recorded. Replace it with a regular file in the project before trying again.", path.display())))
            } else { why });
        }
        // SAFETY: openat returned a fresh valid descriptor owned only by this File.
        let file = unsafe { std::fs::File::from_raw_fd(descriptor) };
        let held = file.metadata()?;
        if !held.is_file() { return Err(crate::storage::atomic::not_a_regular_file(&path)); }
        if std::os::unix::fs::MetadataExt::nlink(&held) > 1 {
            return Err(crate::storage::obstacle::refuse(std::io::Error::new(std::io::ErrorKind::PermissionDenied, format!("{} has another name elsewhere (a hard link), so nothing is written through it. Nothing was recorded. Replace it with a file of its own before trying again.", path.display()))));
        }
        Ok(file)
    }

    pub(crate) fn lock(&self) -> Result<crate::storage::lock::Guard, String> {
        let name = crate::storage::lock::lock_name_of("metrics.jsonl");
        let path = self.path.join(&name);
        let name = std::ffi::CString::new(name).map_err(|why| format!("Report: could not name the history lock: {why}. Nothing was recorded; check the history file name before trying again."))?;
        let fault = |why: std::io::Error| format!("Report: {} could not be locked: {why}, so this report is not recorded. Check who owns it and whether this account may write there; replace any link with a regular lock file and try again.", path.display());
        let file = self.open_held_entry(&name, libc::O_WRONLY | libc::O_APPEND | libc::O_CREAT, crate::storage::perms::DATA_DEFAULT).map_err(&fault)?;
        let held = crate::storage::lock::exclusive_opened(file, &path);
        if !held.was_taken() {
            return Err(the_history_lock_refused(held.refused_kind(), &path));
        }
        Ok(held)
    }

    pub(crate) fn verify_location(&self) -> Result<(), String> {
        use std::os::unix::fs::MetadataExt;
        let root = crate::tools::beneath::descriptor_path(&self.project);
        let fault = |why: std::io::Error| crate::storage::obstacle::refuse(format!("Report: {} changed or cannot be held without following a link: {why}. The repair was refused; nothing was recorded. Restore a real project directory and retry.", self.path.display()));
        let named = crate::tools::beneath::directory_beneath(&root, &root.join(".resolute")).map_err(&fault)?;
        let current = named.metadata().map_err(&fault)?;
        let held = self.directory.metadata().map_err(&fault)?;
        if (current.dev(), current.ino()) != (held.dev(), held.ino()) {
            return Err(crate::storage::obstacle::refuse(format!("Report: {} was replaced while its history was being repaired. Nothing was recorded. Restore the original project directory and retry.", self.path.display())));
        }
        Ok(())
    }

    pub(crate) fn held_path(&self) -> std::path::PathBuf {
        use std::os::fd::AsRawFd;
        std::path::PathBuf::from(format!("/proc/self/fd/{}", self.directory.as_raw_fd()))
    }
}

type HistoryStamp = (u64, u64, u64, i64, i64, i64, i64);

struct HeldHistory {
    stamp: Option<HistoryStamp>,
    names: Vec<String>,
    latest: Vec<reporting::history::HistoryEntry>,
    used: u64,
}

fn held_history() -> std::sync::MutexGuard<'static, (u64, std::collections::HashMap<std::path::PathBuf, HeldHistory>)> {
    static HELD: std::sync::OnceLock<std::sync::Mutex<(u64, std::collections::HashMap<std::path::PathBuf, HeldHistory>)>> = std::sync::OnceLock::new();
    HELD.get_or_init(Default::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn history_stamp(directory: &ReportDirectory, path: &std::path::Path) -> Result<Option<HistoryStamp>, String> {
    use std::os::unix::fs::MetadataExt;
    match directory.open_held_entry(c"metrics.jsonl", libc::O_RDONLY, 0).and_then(|file| file.metadata()) {
        Ok(meta) => Ok(Some((meta.dev(), meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec(), meta.ctime(), meta.ctime_nsec()))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("Report: {} cannot be examined: {error}", path.display())),
    }
}

fn keep_latest(entries: &mut Vec<reporting::history::HistoryEntry>, entry: reporting::history::HistoryEntry) {
    match entries.iter_mut().find(|prior| prior.metric == entry.metric) {
        Some(prior) => *prior = entry,
        None => entries.push(entry),
    }
}

fn remember_history(directory: &ReportDirectory, path: &std::path::Path, project: &Project, entries: &[reporting::history::HistoryEntry]) -> Result<(), String> {
    let stamp = history_stamp(directory, path)?;
    let names: Vec<String> = project.metrics.iter().map(|metric| metric.name.clone()).collect();
    let mut held = held_history();
    held.0 += 1;
    let used = held.0;
    held.1.insert(path.to_path_buf(), HeldHistory { stamp, names, latest: entries.to_vec(), used });
    while held.1.len() > 32 {
        let oldest = held.1.iter().min_by_key(|(_, history)| history.used).map(|(path, _)| path.clone()).unwrap();
        held.1.remove(&oldest);
    }
    Ok(())
}

fn readable_history(directory: &ReportDirectory, project_root: &std::path::Path, project: &Project) -> Result<Vec<reporting::history::HistoryEntry>, String> {
    let path = reporting::history_file(project_root);
    let stamp = history_stamp(directory, &path)?;
    let names: Vec<String> = project.metrics.iter().map(|metric| metric.name.clone()).collect();
    {
        let mut held = held_history();
        held.0 += 1;
        let used = held.0;
        if let Some(history) = held.1.get_mut(&path)
            && history.stamp == stamp && history.names == names {
            history.used = used;
            return Ok(history.latest.clone());
        }
    }
    let mut latest = Vec::new();
    for entry in uncached_history_in(directory, project_root)? {
        if names.contains(&entry.metric) { keep_latest(&mut latest, entry); }
    }
    if history_stamp(directory, &path)? != stamp {
        return Err(format!("Report: {} changed while its history was read. Nothing was appended; try again.", path.display()));
    }
    remember_history(directory, &path, project, &latest)?;
    Ok(latest)
}

fn uncached_history_in(
    directory: &ReportDirectory,
    project_root: &std::path::Path,
) -> Result<Vec<reporting::history::HistoryEntry>, String> {
    let path = reporting::history_file(project_root);
    let bytes = match directory.open_held_entry(c"metrics.jsonl", libc::O_RDONLY, 0)
        .and_then(|mut file| crate::storage::atomic::read_record_bytes(&mut file, &path)) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(err) => {
            return Err(format!(
                "Report: {} cannot be read: {err}, so this report is not recorded. \
                 Nothing rebuilds a file this account cannot open; check who owns it \
                 and whether this account may read it. Manual: MCP.",
                path.display()
            ));
        }
    };
    let text = String::from_utf8(bytes).map_err(|why| format!("Report: history is not UTF-8: {why}. Manual: MCP."))?;
    #[cfg(test)]
    tests::history_read(text.len());
    reporting::history::try_parse(&text).ok_or_else(|| {
        format!(
            "Report: a line of {} does not read as a metric, so this report is not \
             recorded and a scoreboard built now would leave metrics out without \
             saying so. The operator runs `resolute scoreboard` to rebuild that file from the lines it \
             can read and the session logs, and copies the rest to {} line for line, \
             with the credentials this installation knows redacted where its bytes can \
             be read. Bytes that are not text are copied as they stand, so treat that \
             copy as private. Say the report was not recorded and do not retry it.",
            path.display(),
            path.with_extension("jsonl.unread").display()
        )
    })
}

fn the_history_lock_refused(kind: std::io::ErrorKind, path: &std::path::Path) -> String {
    if kind == std::io::ErrorKind::TimedOut {
        return format!("Report: another writer still holds {} ({}), so this report is not recorded. Wait for that command to finish and report again.", path.display(), std::io::Error::from(kind));
    }
    format!("Report: {} could not be locked: {}, so this report is not recorded. Check who owns it and whether this account may write there; replace any link with a regular lock file and try again.", path.display(), std::io::Error::from(kind))
}

fn append_history_in(
    directory: &ReportDirectory,
    project_root: &std::path::Path,
    entry: &reporting::history::HistoryEntry,
) -> Result<reporting::history::HistoryEntry, String> {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    let (redactor, policy) = crate::session::copies::project_text_policy(project_root)?;
    let entry = crate::session::copies::redact_copy_value(&redactor, &serde_json::from_str(&entry.to_line()).map_err(|err| format!("Report serialization failed: {err}"))?).to_string();
    let path = reporting::history_file(project_root);
    let _reserve = crate::sandbox::disk::reserve_write(&directory.held_path().join("metrics.jsonl"), entry.len() as u64 + 2, Some(project_root)).map_err(|why| format!("Report: cannot append {}: {why}", path.display()))?;
    let mut file = directory.open_held_entry(c"metrics.jsonl", libc::O_CREAT | libc::O_APPEND | libc::O_RDWR, policy.mode_for(crate::storage::perms::Class::Data))
        .map_err(|err| format!("Report: could not open metrics.jsonl: {err}"))?;
    file.set_permissions(std::fs::Permissions::from_mode(file.metadata().map_err(|err| format!("Report permissions could not be read: {err}"))?.permissions().mode() & policy.mode_for(crate::storage::perms::Class::Data))).map_err(|err| format!("Report permissions could not be set: {err}"))?;
    let before = file.metadata().map(|meta| meta.len()).ok();
    let unterminated = crate::storage::atomic::ends_mid_line(&file).map_err(|error| format!("Report: the last history byte could not be read: {error}"))?;
    let line = if unterminated {
        format!("\n{}\n", entry)
    } else {
        format!("{}\n", entry)
    };
    crate::storage::atomic::record_file_size(&path, file.metadata().map_err(|why| why.to_string())?.len().saturating_add(line.len() as u64), "appended").map_err(|why| why.to_string())?;
    if let Err(err) = file.write_all(line.as_bytes()) {
        let restored = match before {
            Some(length) => file.set_len(length).is_ok(),
            None => false,
        };
        return Err(if restored {
            format!(
                "Report: could not append to metrics.jsonl: {err}. The file is back \
                 at the length it had before this report."
            )
        } else {
            format!(
                "Report: could not append to metrics.jsonl: {err}. Part of a line \
                 may be on the end of {}; the operator runs `resolute scoreboard` to move what it \
                 cannot read aside and rebuild the rest. Say the report was not recorded and do not retry it.",
                path.display()
            )
        });
    }
    reporting::history::HistoryEntry::parse_line(&entry).ok_or_else(|| "Report: the recorded metric could not be read back".to_string())
}

fn write_scoreboard(
    directory: &ReportDirectory,
    project_root: &std::path::Path,
    project: &Project,
    entries: &[reporting::history::HistoryEntry],
    now: u64,
) -> Result<(), String> {
    let latest = latest_with_timestamps(entries);
    let board = reporting::scoreboard::Scoreboard::project_from(project, &latest, now).credited_from(entries);
    let json = board.to_json(|ts| crate::events::clock::iso8601(ts as i64));
    let (redactor, policy) = crate::session::copies::project_text_policy(project_root)?;
    let json = crate::session::copies::redact_copy_value(&redactor, &json);

    let path = reporting::scoreboard_file(project_root);
    let bytes = format!("{json:#}\n");
    let target = directory.held_path().join("scoreboard.json");
    let _reserve = crate::sandbox::disk::reserve_write(&target, bytes.len() as u64, Some(project_root)).map_err(|why| format!("Report: cannot write {}: {why}", path.display()))?;
    crate::storage::atomic::write_replace(
        &target,
        bytes.as_bytes(),
        policy,
        crate::storage::perms::Class::Data,
    )
    .map_err(|err| format!("Report: could not write {}: {err}", path.display()))?;
    Ok(())
}

#[cfg(test)]
fn append_history(project_root: &std::path::Path, entry: &reporting::history::HistoryEntry) -> Result<reporting::history::HistoryEntry, String> {
    append_history_in(&ReportDirectory::hold(project_root)?, project_root, entry)
}

#[cfg(test)]
fn uncached_history(project_root: &std::path::Path) -> Result<Vec<reporting::history::HistoryEntry>, String> {
    uncached_history_in(&ReportDirectory::hold(project_root)?, project_root)
}

fn latest_with_timestamps(
    entries: &[reporting::history::HistoryEntry],
) -> Vec<(String, Value, u64)> {
    let mut out: Vec<(String, Value, u64)> = Vec::new();
    for entry in entries {
        let ts = crate::events::clock::epoch_from_iso8601(&entry.ts).unwrap_or(0) as u64;
        match out.iter_mut().find(|(name, _, _)| *name == entry.metric) {
            Some(slot) => {
                slot.1 = entry.value.clone();
                slot.2 = ts;
            }
            None => out.push((entry.metric.clone(), entry.value.clone(), ts)),
        }
    }
    out
}

pub fn event_payload(result: &Map<String, Value>, reporter: &str) -> Map<String, Value> {
    let mut payload = Map::new();
    for field in ["metric", "value", "project", "reported_ts", "reported_seq"] {
        if let Some(value) = result.get(field) {
            payload.insert(field.into(), value.clone());
        }
    }
    payload.insert("reporter".into(), json!(reporter));
    payload
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {

    struct ReserveScratch(std::path::PathBuf);
    impl Drop for ReserveScratch {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    fn reserve_fixture_has_space(row: &str) -> bool {
        if crate::sandbox::disk::free_bytes_near(&crate::storage::scratch::root()).unwrap() < 10_500_000_000 {
            crate::enforcement::stood_down(row, Some("the scratch filesystem needs at least 10.5 GB free; the operator must free space before measuring"), "cargo test --lib free_disk_reserve -- --nocapture on a scratch filesystem with at least 10.5 GB free");
            return false;
        }
        true
    }

    fn held_disk_reserve(root: &std::path::Path, row: &str) -> Option<(crate::config::held::HeldForTheSession, crate::sandbox::disk::FreeSpaceForThisThread, crate::sandbox::disk::ReservationScope)> {
        let free = crate::sandbox::disk::free_bytes(root).unwrap();
        if free < 10_500_000_000 {
            crate::enforcement::stood_down(row, Some("the scratch filesystem needs at least 10.5 GB free; the operator must free space before measuring"), "cargo test --lib free_disk_reserve -- --nocapture on a scratch filesystem with at least 10.5 GB free");
            return None;
        }
        let scope = crate::sandbox::disk::reservation_scope(root);
        let space = crate::sandbox::disk::free_space_for_this_thread(|_| Some(3 * 1024 * 1024));
        let config = crate::config::held::hold_for_this_session(root, crate::config::from_str_for_test("[limits]\nfree_disk_reserve_mb=2\nfree_disk_reserve_inodes=0\n"));
        Some((config, space, scope))
    }

    #[test]
    fn report_history_keeps_the_free_disk_reserve() {
        if !reserve_fixture_has_space("report_history_keeps_the_free_disk_reserve") { return; }
        let measured = std::time::Instant::now();
        let dir = with_project("history-disk-reserve");
        let _scratch = ReserveScratch(dir.clone());
        let Some(_held) = held_disk_reserve(&dir, "report_history_keeps_the_free_disk_reserve") else { return; };
        let refused = run_here(&dir, Some("growth"), "session", 1, &args("status", json!("x".repeat(2 * 1024 * 1024))));
        assert!(refused.is_err(), "Report spent the reserve on a two-MiB history entry");
        let why = refused.err().unwrap();
        assert!(why.contains("Disk reserve") && why.contains("operator"), "{why}");
        let path = reporting::history_file(&dir);
        assert!(!path.exists(), "a reserve-refused report history was created");
        let control = run_here(&dir, Some("growth"), "session", 2, &args("status", json!("x".repeat(512 * 1024)))).unwrap();
        assert_eq!(control.accepted.value.as_str().unwrap().len(), 512 * 1024);
        let history = std::fs::read_to_string(&path).unwrap();
        let recorded = reporting::history::HistoryEntry::parse_line(history.lines().last().unwrap()).unwrap();
        assert_eq!(recorded.value.as_str().unwrap().len(), 512 * 1024);
        if let Some(warning) = control.result.get("warning").and_then(Value::as_str) {
            assert!(warning.contains("Disk reserve") && warning.contains("operator"), "{warning}");
        }
        eprintln!("measured Report history two-MiB refusal and accepted/persisted 512-KiB control in {:?}", measured.elapsed());
    }

    #[test]
    fn report_scoreboard_keeps_the_free_disk_reserve() {
        if !reserve_fixture_has_space("report_scoreboard_keeps_the_free_disk_reserve") { return; }
        let measured = std::time::Instant::now();
        let dir = with_project("scoreboard-disk-reserve");
        let _scratch = ReserveScratch(dir.clone());
        let project = load_project(&dir).unwrap();
        let directory = ReportDirectory::hold(&dir).unwrap();
        let path = reporting::scoreboard_file(&dir);
        std::fs::write(&path, "original").unwrap();
        let Some(_held) = held_disk_reserve(&dir, "report_scoreboard_keeps_the_free_disk_reserve") else { return; };
        let now = now_secs();
        let mut entries = vec![reporting::history::HistoryEntry { metric:"status".into(), value:json!("x".repeat(2 * 1024 * 1024)), reporter:"growth".into(), project:project.name.clone(), session:"session".into(), seq:1, ts:crate::events::clock::iso8601(now as i64), task_id:None }];
        let why = write_scoreboard(&directory, &dir, &project, &entries, now).expect_err("a scoreboard spent the reserve");
        assert!(why.contains("Disk reserve") && why.contains("operator"), "{why}");
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        entries[0].value = json!("x".repeat(512 * 1024));
        write_scoreboard(&directory, &dir, &project, &entries, now).unwrap();
        let board: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(board["metrics"]["status"]["value"].as_str().unwrap().len(), 512 * 1024);
        eprintln!("measured scoreboard two-MiB refusal, retained prior bytes and a 512-KiB control in {:?}", measured.elapsed());
    }

    #[test]
    fn only_a_lock_wait_that_ran_out_is_called_another_writer() {
        let path = std::path::Path::new("project/.resolute/history");
        let busy = super::the_history_lock_refused(std::io::ErrorKind::TimedOut, path);
        assert!(busy.contains("another writer still holds") && busy.contains("report again"), "the control failed: a lock wait that ran out is not called busy: {busy}");
        for kind in [std::io::ErrorKind::Unsupported, std::io::ErrorKind::PermissionDenied, std::io::ErrorKind::Other] {
            let said = super::the_history_lock_refused(kind, path);
            assert!(!said.contains("another writer"), "a {kind:?} refusal of the history lock blames another writer, so the operator waits for one that does not exist: {said}");
            assert!(said.contains("could not be locked") && said.contains("Check who owns it"), "a {kind:?} refusal of the history lock does not say what to check: {said}");
        }
    }
    #[test]
    fn the_project_folder_report_makes_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let project = crate::storage::scratch::root().join(format!("report-owner-only-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&project).unwrap();
        super::ReportDirectory::hold(&project).unwrap();
        let mode = std::fs::metadata(project.join(".resolute")).unwrap().permissions().mode() & 0o777;
        std::fs::remove_dir_all(&project).unwrap();
        assert_eq!(mode & 0o077, 0, "the project folder Report made is open to others: {mode:o}");
    }

    #[test]
    fn append_task_history_refuses_a_pipe() {
        crate::storage::atomic::regular_file_tests::check(b"", |fixture| {
            let root = fixture.parent().unwrap().join("history-home");
            std::fs::create_dir_all(&root).unwrap();
            let entry = crate::reporting::history::HistoryEntry { metric: "metric".into(), value: serde_json::json!(1), reporter: "worker".into(), project: "project".into(), session: "s_test".into(), seq: 1, ts: crate::events::clock::now_iso8601(), task_id: None };
            let result = crate::storage::atomic::regular_file_tests::relocated(fixture, &crate::reporting::history_file(&root), || super::append_history(&root, &entry).map(|recorded| assert_eq!(recorded.metric, "metric")));
            std::fs::remove_dir_all(root).unwrap();
            result
        });
    }

    #[test]
    fn a_manifest_that_is_a_fifo_is_a_fault_and_not_a_wait() {
        let root = crate::storage::scratch::root().join(format!("report-manifest-fifo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let manifest = crate::reporting::project_file(&root);
        std::fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        let made = std::ffi::CString::new(manifest.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: mkfifo is given a NUL-terminated path this test owns.
        assert_eq!(unsafe { libc::mkfifo(made.as_ptr(), 0o600) }, 0, "the fixture could not make a fifo");
        let (sender, answer) = std::sync::mpsc::channel();
        let at = root.clone();
        std::thread::spawn(move || { let _ = sender.send((super::manifest_fault(&at), super::load_project(&at).is_none())); });
        let (fault, none) = answer.recv_timeout(std::time::Duration::from_secs(5)).expect("reading a fifo manifest did not return");
        assert!(fault.is_some_and(|said| said.contains("cannot be read")) && none, "a fifo manifest was not refused");
        let _ = std::fs::remove_dir_all(&root);
    }

    use super::*;

    const PROJECT: &str = r#"
[project]
name = "launch"
summary = "Ship the beta"

[[metric]]
name = "signups"
reporter = "growth"
type = "number"
summary = "Beta signups to date"

[[metric]]
name = "status"
reporter = "growth"
type = "text"
summary = "One-line status"
"#;

    std::thread_local! {
        static HISTORY_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    pub(super) fn history_read(bytes: usize) {
        HISTORY_READ.with(|read| read.set(read.get() + bytes));
    }

    #[test]
    fn appending_a_report_does_not_read_the_unchanged_history_again() {
        let dir = with_project("history-append-work");
        run_here(&dir, Some("growth"), "session", 1, &args("signups", json!(10))).unwrap();
        let path = reporting::history_file(&dir);
        let line = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, line.repeat(4096)).unwrap();
        run_here(&dir, Some("growth"), "session", 2, &args("signups", json!(11))).unwrap();
        HISTORY_READ.with(|read| read.set(0));
        run_here(&dir, Some("growth"), "session", 3, &args("signups", json!(12))).unwrap();
        let read = HISTORY_READ.with(|read| read.get());
        eprintln!("4096 historical rows followed by two appends; unchanged history bytes read on the second append: {read}");
        assert!(read <= 1, "an append read the whole history again");
        let board: Value = serde_json::from_str(&std::fs::read_to_string(reporting::scoreboard_file(&dir)).unwrap()).unwrap();
        assert_eq!(board["metrics"]["signups"]["value"], 12);
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 4098);
        std::fs::write(&path, "not a report\n").unwrap();
        assert!(run_here(&dir, Some("growth"), "session", 4, &args("signups", json!(13))).is_err(), "an external replacement was answered from stale cached history");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not a report\n");
        std::fs::write(&path, &line).unwrap();
        run_here(&dir, Some("growth"), "session", 5, &args("status", json!("ready"))).unwrap();
        let board: Value = serde_json::from_str(&std::fs::read_to_string(reporting::scoreboard_file(&dir)).unwrap()).unwrap();
        assert_eq!(board["metrics"]["signups"]["value"], 10);
        assert_eq!(board["metrics"]["status"]["value"], "ready");
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn rig(tag: &str) -> std::path::PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-report-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".resolute")).unwrap();
        dir
    }

    fn with_project(tag: &str) -> std::path::PathBuf {
        let dir = rig(tag);
        std::fs::write(reporting::project_file(&dir), PROJECT).unwrap();
        dir
    }

    fn run_here(
        dir: &std::path::Path,
        agent: Option<&str>,
        session_id: &str,
        seq: u64,
        args: &Map<String, Value>,
    ) -> Result<Reported, String> {
        run(
            dir,
            load_project(dir).as_ref(),
            agent,
            session_id,
            seq,
            args,
        )
    }

    fn args(metric: &str, value: Value) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("metric".into(), json!(metric));
        m.insert("value".into(), value);
        m
    }

    #[test]
    fn a_report_refuses_a_linked_history_lock_without_creating_its_target() {
        let dir = with_project("linked-history-lock");
        let outside = rig("outside-history-lock");
        let target = outside.join("absent");
        let lock = crate::storage::lock::lock_file_of(&reporting::history_file(&dir)).unwrap();
        std::os::unix::fs::symlink(&target, &lock).unwrap();
        let project = load_project(&dir).unwrap();
        let answer = run(&dir, Some(&project), Some("growth"), "session", 1, &args("signups", json!(12)));
        let created = target.exists();
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&outside).unwrap();
        assert!(!created, "Report created the target of its linked lock companion");
        let refusal = answer.expect_err("Report accepted a linked history lock");
        assert!(refusal.contains(&crate::storage::lock::lock_name_of("metrics.jsonl")) && refusal.contains("link"), "{refusal}");
    }

    #[test]
    fn a_report_refuses_a_linked_data_directory_without_changing_its_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = with_project("linked-data-directory");
        let project = load_project(&dir).unwrap();
        let outside = rig("outside-data-directory");
        std::fs::remove_dir_all(outside.join(".resolute")).unwrap();
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_dir_all(dir.join(".resolute")).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join(".resolute")).unwrap();
        let answer = run(&dir, Some(&project), Some("growth"), "session", 1, &args("signups", json!(12)));
        let mode = std::fs::metadata(&outside).unwrap().permissions().mode() & 0o777;
        let files: Vec<_> = std::fs::read_dir(&outside).unwrap().collect();
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&outside).unwrap();
        assert_eq!(mode, 0o755, "Report changed the mode of the linked outside directory");
        assert!(files.is_empty(), "Report wrote into the linked outside directory");
        let refusal = answer.expect_err("Report accepted a linked data directory");
        assert!(refusal.contains(".resolute") && refusal.contains("link"), "{refusal}");
    }

    fn an_outside_file(outside: &std::path::Path, name: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let file = outside.join(name);
        std::fs::write(&file, "").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        file
    }

    fn as_it_was(file: &std::path::Path) -> (String, u32) {
        use std::os::unix::fs::PermissionsExt;
        (std::fs::read_to_string(file).unwrap(), std::fs::metadata(file).unwrap().permissions().mode() & 0o777)
    }

    #[test]
    fn a_report_leaves_an_outside_file_as_it_was_whatever_is_linked_at_each_name_it_writes() {
        for (name, hard) in [("metrics.jsonl", true), (crate::storage::lock::lock_name_of("metrics.jsonl").as_str(), true), ("scoreboard.json", true), ("metrics.jsonl", false), ("scoreboard.json", false)] {
            let dir = with_project(&format!("linked-entry-{name}-{hard}"));
            let project = load_project(&dir).unwrap();
            let outside = rig(&format!("outside-entry-{name}-{hard}"));
            let target = an_outside_file(&outside, "outside.txt");
            let at = dir.join(".resolute").join(name);
            match hard {
                true => std::fs::hard_link(&target, &at).unwrap(),
                false => std::os::unix::fs::symlink(&target, &at).unwrap(),
            }
            let answer = run(&dir, Some(&project), Some("growth"), "session", 1, &args("signups", json!(12)));
            let after = as_it_was(&target);
            std::fs::remove_dir_all(&dir).unwrap();
            std::fs::remove_dir_all(&outside).unwrap();
            assert_eq!(
                after,
                (String::new(), 0o644),
                "a {} link at .resolute/{name} let Report change an outside file (answer: {answer:?})",
                if hard { "hard" } else { "symbolic" }
            );
        }
    }

    #[test]
    fn a_report_refuses_a_data_directory_that_is_a_fifo_or_a_socket_without_waiting() {
        for kind in ["fifo", "socket"] {
            let dir = with_project(&format!("special-data-directory-{kind}"));
            let project = load_project(&dir).unwrap();
            std::fs::remove_dir_all(dir.join(".resolute")).unwrap();
            let _listener = match kind {
                "fifo" => {
                    let name = std::ffi::CString::new(dir.join(".resolute").as_os_str().as_encoded_bytes()).unwrap();
                    // SAFETY: name is a valid nul-terminated path for the duration of the call.
                    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
                    None
                }
                _ => Some(std::os::unix::net::UnixListener::bind(dir.join(".resolute")).unwrap()),
            };
            let (sent, answered) = std::sync::mpsc::channel();
            let (held, there) = (dir.clone(), project.clone());
            std::thread::spawn(move || {
                let _ = sent.send(run(&held, Some(&there), Some("growth"), "session", 1, &args("signups", json!(12))));
            });
            let answer = answered.recv_timeout(std::time::Duration::from_secs(10));
            let still = std::fs::symlink_metadata(dir.join(".resolute")).map(|meta| meta.file_type());
            let _ = std::fs::remove_dir_all(&dir);
            let answer = answer.unwrap_or_else(|_| panic!("Report waited on a .resolute that is a {kind}"));
            assert!(answer.is_err(), "Report recorded into a .resolute that is a {kind}: {answer:?}");
            assert!(still.is_ok_and(|kind| !kind.is_dir()), "the {kind} at .resolute was replaced");
        }
    }

    #[test]
    fn a_data_directory_swapped_for_a_link_while_reports_run_never_reaches_outside() {
        use std::os::unix::fs::PermissionsExt;
        let dir = with_project("racing-data-directory");
        let project = load_project(&dir).unwrap();
        let outside = rig("racing-outside");
        std::fs::remove_dir_all(outside.join(".resolute")).unwrap();
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o755)).unwrap();
        let real = dir.join(".resolute");
        let parked = dir.join("parked");
        let link = dir.join("link");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let racer = {
            let (stop, real, parked, link) = (std::sync::Arc::clone(&stop), real.clone(), parked.clone(), link.clone());
            std::thread::spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                    if std::fs::rename(&real, &parked).is_ok() {
                        let _ = std::fs::rename(&link, &real);
                        std::thread::yield_now();
                        let _ = std::fs::rename(&real, &link);
                        let _ = std::fs::rename(&parked, &real);
                    }
                }
            })
        };
        for seq in 1..=40 {
            let _ = run(&dir, Some(&project), Some("growth"), "session", seq, &args("signups", json!(seq)));
        }
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        racer.join().unwrap();
        let mode = std::fs::metadata(&outside).unwrap().permissions().mode() & 0o777;
        let files: Vec<String> = std::fs::read_dir(&outside).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&outside);
        assert_eq!(mode, 0o755, "a racing swap let Report change the mode of the outside folder");
        assert!(files.is_empty(), "a racing swap let Report write into the outside folder: {files:?}");
    }

    #[test]
    fn a_report_records_a_metric_with_an_ordinary_data_directory() {
        let dir = with_project("ordinary-data-directory");
        let answer = run_here(&dir, Some("growth"), "session", 1, &args("signups", json!(12))).unwrap();
        let lines = std::fs::read_to_string(reporting::history_file(&dir)).unwrap();
        let entries = reporting::history::try_parse(&lines).unwrap();
        assert_eq!(answer.result["value"], json!(12));
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].value, json!(12));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_report_that_cannot_take_the_lock_is_refused_and_writes_nothing() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            crate::enforcement::stood_down(
                "a report refused when it cannot take the lock",
                Some("this process is root, and root reads a file whose mode forbids it"),
                "the suite as an unprivileged user",
            );
            return;
        }
        let dir = with_project("locked");
        run_here(
            &dir,
            Some("growth"),
            "s_1",
            1,
            &args("signups", json!(90751)),
        )
        .unwrap();
        let history = reporting::history_file(&dir);
        let lock = crate::storage::lock::lock_file_of(&history).unwrap();
        assert!(
            lock.exists(),
            "the append never took a lock, so nothing is measured"
        );
        let before = std::fs::read_to_string(&history).unwrap();

        std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o000)).unwrap();
        let refused = run_here(
            &dir,
            Some("growth"),
            "s_1",
            2,
            &args("signups", json!(90752)),
        );
        std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o600)).unwrap();

        let refused = refused.expect_err("a report was written with no lock held");
        assert!(
            refused.contains(&crate::storage::lock::lock_name_of("metrics.jsonl")) && refused.contains("could not be locked"),
            "the refusal does not name the file that could not be opened: {refused}"
        );
        assert!(
            refused.contains("owns it"),
            "the refusal does not say what to look at: {refused}"
        );
        assert_eq!(
            std::fs::read_to_string(&history).unwrap(),
            before,
            "the report was appended and then refused"
        );
    }

    #[test]
    fn a_manifest_that_does_not_parse_is_not_reported_as_absent() {
        let dir = rig("bad-manifest");
        std::fs::write(
            reporting::project_file(&dir),
            "[project]\nname = \"Not A Name\"\n",
        )
        .unwrap();

        let refused = run_here(&dir, Some("growth"), "s_1", 1, &args("signups", json!(1)))
            .expect_err("a manifest that does not parse was accepted");
        assert!(
            !refused.contains("Create .resolute/project.toml"),
            "the manifest is there; telling the model to create it invites a write \
             over the operator's own file: {refused}"
        );
        assert!(
            refused.contains("does not read as a project"),
            "the refusal does not say what is wrong with the manifest: {refused}"
        );
    }

    #[test]
    fn a_manifest_this_run_does_not_carry_is_not_reported_as_absent() {
        let dir = with_project("late-manifest");
        let refused = run(
            &dir,
            None,
            Some("growth"),
            "s_1",
            1,
            &args("signups", json!(1)),
        )
        .expect_err("a project that is not in force was accepted");
        assert!(
            !refused.contains("Create .resolute/project.toml"),
            "the manifest is there and reads; telling the model to create it invites \
             a write over the operator's own file: {refused}"
        );
        assert!(
            refused.contains("this run does not carry"),
            "the refusal does not say why a manifest that reads is not being used: \
             {refused}"
        );
        assert!(
            !refused.contains("added or changed"),
            "a sub-agent carries no project and its manifest was never touched, so \
             saying it changed names a cause that was not observed: {refused}"
        );
    }

    #[test]
    fn a_manifest_that_cannot_be_read_is_not_reported_as_absent() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            crate::enforcement::stood_down(
                "an unreadable manifest not reported as absent",
                Some("this process is root, and root reads a file whose mode forbids it"),
                "the suite as an unprivileged user",
            );
            return;
        }
        let dir = with_project("unreadable-manifest");
        let path = reporting::project_file(&dir);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let refused = run(
            &dir,
            None,
            Some("growth"),
            "s_1",
            1,
            &args("signups", json!(1)),
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

        let refused = refused.expect_err("a manifest that cannot be read was accepted");
        assert!(
            !refused.contains("Create .resolute/project.toml"),
            "the manifest is there; telling the model to create it invites a write \
             over the operator's own file: {refused}"
        );
        assert!(
            refused.contains("cannot be read"),
            "the refusal does not say the file could not be read: {refused}"
        );
    }

    #[test]
    fn a_manifest_that_is_absent_still_says_to_make_one() {
        let dir = rig("no-manifest");
        let refused = run_here(&dir, Some("growth"), "s_1", 1, &args("signups", json!(1)))
            .expect_err("a project with no manifest was accepted");
        assert!(
            refused.contains("Create .resolute/project.toml"),
            "a project that genuinely has no manifest is not told how to get one: \
             {refused}"
        );
    }

    #[test]
    fn a_last_line_with_no_newline_is_not_run_into_by_the_next_report() {
        let dir = with_project("unterminated");
        run_here(
            &dir,
            Some("growth"),
            "s_1",
            1,
            &args("signups", json!(90781)),
        )
        .unwrap();
        let path = reporting::history_file(&dir);
        let sound = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, sound.trim_end()).unwrap();
        assert!(
            reporting::history::try_parse(&std::fs::read_to_string(&path).unwrap()).is_some(),
            "a file with no closing newline already fails to read, so the append \
             below is not what this measures"
        );

        run_here(
            &dir,
            Some("growth"),
            "s_1",
            2,
            &args("signups", json!(90782)),
        )
        .unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        let entries = reporting::history::try_parse(&after).expect(
            "the append ran two reports together into a line that reads as \
                     neither",
        );
        assert_eq!(
            entries.len(),
            2,
            "the second report was written onto the end of the first, so both are \
             gone:\n{after}"
        );
    }

    #[test]
    fn a_torn_history_is_refused_before_anything_is_appended_to_it() {
        let dir = with_project("torn");
        run_here(
            &dir,
            Some("growth"),
            "s_1",
            1,
            &args("signups", json!(90742)),
        )
        .unwrap();
        let path = reporting::history_file(&dir);
        let sound = std::fs::read_to_string(&path).unwrap();
        let torn = format!("{sound}{{\"metric\": \"signups\"\n");
        std::fs::write(&path, &torn).unwrap();

        let refused = run_here(
            &dir,
            Some("growth"),
            "s_1",
            2,
            &args("signups", json!(90743)),
        )
        .expect_err("a history that cannot be read whole was reported into anyway");
        assert!(refused.contains("The operator") && refused.contains("do not retry"), "the model was sent to an operator command: {refused}");
        assert!(
            refused.contains("does not read as a metric"),
            "the refusal does not say what is wrong with the file: {refused}"
        );
        assert!(
            refused.contains("resolute scoreboard"),
            "the refusal does not say how to get the file back: {refused}"
        );
        assert!(
            refused.contains("not recorded"),
            "the refusal does not say the value did not land: {refused}"
        );
        assert!(
            !refused.to_lowercase().contains("edit"),
            "the refusal reaches the model, and it tells the model to hand-edit a \
             file that belongs to the operator: {refused}"
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            torn,
            "the value was appended and then the call was refused, so the caller was \
             told nothing landed while a line had already been written"
        );
        let board = std::fs::read_to_string(reporting::scoreboard_file(&dir)).unwrap();
        assert!(
            board.contains("\"value\": 90742"),
            "the scoreboard was replaced from a history that could not be read whole: \
             {board}"
        );
        assert!(
            !board.contains("90743"),
            "the refused value reached the scoreboard: {board}"
        );
    }

    #[test]
    fn a_report_writes_the_history_line_and_the_scoreboard() {
        let dir = with_project("ok");
        let reported =
            run_here(&dir, Some("growth"), "s_1", 7, &args("signups", json!(42))).unwrap();
        assert_eq!(reported.result["metric"], json!("signups"));
        assert_eq!(reported.result["value"], json!(42));
        assert_eq!(reported.result["project"], json!("launch"));
        assert!(
            reported.result["reported_ts"]
                .as_str()
                .unwrap()
                .contains('T')
        );

        let history = std::fs::read_to_string(reporting::history_file(&dir)).unwrap();
        let entries = reporting::history::parse(&history);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].session, "s_1");
        assert_eq!(entries[0].seq, 7);
        assert_eq!(entries[0].reporter, "growth");

        let board: Value = serde_json::from_str(
            &std::fs::read_to_string(reporting::scoreboard_file(&dir)).unwrap(),
        )
        .unwrap();
        assert_eq!(board["project"], json!("launch"));
        assert_eq!(board["metrics"]["signups"]["value"], json!(42));
        assert_eq!(board["metrics"]["status"]["value"], Value::Null);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn neither_file_exists_until_the_first_report() {
        let dir = with_project("untouched");
        assert!(
            !reporting::scoreboard_file(&dir).exists(),
            "scoreboard.json exists before any metric was reported"
        );
        assert!(
            !reporting::history_file(&dir).exists(),
            "metrics.jsonl exists before any metric was reported"
        );

        run_here(&dir, Some("growth"), "s_1", 1, &args("signups", json!(1))).unwrap();
        assert!(reporting::scoreboard_file(&dir).exists());
        assert!(reporting::history_file(&dir).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_second_report_appends_history_and_replaces_the_board_value() {
        let dir = with_project("second");
        run_here(&dir, Some("growth"), "s_1", 1, &args("signups", json!(1))).unwrap();
        run_here(&dir, Some("growth"), "s_1", 2, &args("signups", json!(9))).unwrap();
        let history = std::fs::read_to_string(reporting::history_file(&dir)).unwrap();
        assert_eq!(reporting::history::parse(&history).len(), 2);
        let board: Value = serde_json::from_str(
            &std::fs::read_to_string(reporting::scoreboard_file(&dir)).unwrap(),
        )
        .unwrap();
        assert_eq!(board["metrics"]["signups"]["value"], json!(9));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_project_toml_says_how_to_make_one() {
        let dir = rig("noproject");
        let err = run_here(&dir, Some("growth"), "s_1", 1, &args("signups", json!(1))).unwrap_err();
        assert!(err.contains("project.toml"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_session_with_no_agent_identity_is_refused_by_name() {
        let dir = with_project("noagent");
        let err = run_here(&dir, None, "s_1", 1, &args("signups", json!(1))).unwrap_err();
        assert!(err.contains("agent identity"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_undeclared_metric_is_refused_and_nothing_is_written() {
        let dir = with_project("unknown");
        let err = run_here(&dir, Some("growth"), "s_1", 1, &args("revenue", json!(1))).unwrap_err();
        assert!(err.contains("not defined in project.toml"), "{err}");
        assert!(
            !reporting::history_file(&dir).exists(),
            "a refused report still wrote history"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_declared_reporter_may_report_a_metric() {
        let dir = with_project("wrongagent");
        let err = run_here(&dir, Some("intern"), "s_1", 1, &args("signups", json!(1))).unwrap_err();
        assert!(err.contains("not the declared reporter"), "{err}");
        assert!(
            err.contains("growth"),
            "the message must name who may: {err}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_value_of_the_wrong_type_is_refused() {
        let dir = with_project("badtype");
        let err = run_here(
            &dir,
            Some("growth"),
            "s_1",
            1,
            &args("signups", json!("lots")),
        )
        .unwrap_err();
        assert!(err.to_lowercase().contains("signups"), "{err}");
        assert!(!reporting::history_file(&dir).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn both_files_are_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = with_project("perms");
        run_here(&dir, Some("growth"), "s_1", 1, &args("signups", json!(1))).unwrap();
        for path in [
            reporting::history_file(&dir),
            reporting::scoreboard_file(&dir),
        ] {
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{}", path.display());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_event_payload_carries_who_reported_what_to_which_project() {
        let dir = with_project("event");
        let reported =
            run_here(&dir, Some("growth"), "s_1", 1, &args("signups", json!(3))).unwrap();
        let payload = event_payload(&reported.result, &reported.accepted.reporter);
        assert_eq!(payload["metric"], json!("signups"));
        assert_eq!(payload["value"], json!(3));
        assert_eq!(payload["reporter"], json!("growth"));
        assert_eq!(payload["project"], json!("launch"));
        assert_eq!(
            payload["reported_ts"], reported.result["reported_ts"],
            "the event does not carry the moment the report was made, so the line \
             it wrote and the event recording it cannot be matched"
        );
        assert_eq!(
            payload["reported_seq"], reported.result["reported_seq"],
            "the event does not carry the sequence the report was made at"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_argument_is_named_rather_than_defaulted() {
        let dir = with_project("missing");
        let mut only_metric = Map::new();
        only_metric.insert("metric".into(), json!("signups"));
        assert!(run_here(&dir, Some("growth"), "s_1", 1, &only_metric).is_err());
        let mut only_value = Map::new();
        only_value.insert("value".into(), json!(1));
        assert!(run_here(&dir, Some("growth"), "s_1", 1, &only_value).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod append_tests {
    use super::*;

    #[test]
    fn concurrent_appends_leave_every_line_whole() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-append-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".resolute")).unwrap();

        let writers: Vec<_> = (0..4)
            .map(|w| {
                let dir = dir.clone();
                std::thread::spawn(move || {
                    for n in 0..250 {
                        let entry = reporting::history::HistoryEntry {
                            metric: format!("metric_{w}"),
                            value: serde_json::json!(n),
                            reporter: "reporter".into(),
                            project: "project".into(),
                            session: format!("session-{w}"),
                            seq: n,
                            ts: "2000-01-01T00:00:00Z".into(),
                            task_id: None,
                        };
                        let held = crate::storage::lock::exclusive(&reporting::history_file(&dir));
                        assert!(held.was_taken(), "the writers are not serialized");
                        append_history(&dir, &entry).unwrap();
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }

        let text = std::fs::read_to_string(reporting::history_file(&dir)).unwrap();
        let parsed = reporting::history::try_parse(&text);
        let _ = std::fs::remove_dir_all(&dir);
        let parsed = parsed.unwrap_or_else(|| {
            panic!(
                "four writers appending at once tore each other's lines, so the file \
                 they share cannot be read back whole"
            )
        });
        assert_eq!(
            parsed.len(),
            1000,
            "lines were lost between four writers appending at once"
        );
    }
}

#[cfg(test)]
mod finite_metric_record_file {
    #[test]
    fn a_metric_record_file_cannot_grow_past_its_read_budget() {
        use std::io::Write;
        let root = crate::storage::scratch::root().join(format!("metric-record-budget-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(root.join(".resolute")).unwrap();
        let entry = crate::reporting::history::HistoryEntry { metric: "metric".into(), value: serde_json::json!(1), reporter: "worker".into(), project: "project".into(), session: "s_test".into(), seq: 1, ts: crate::events::clock::now_iso8601(), task_id: None };
        super::append_history(&root, &entry).unwrap();
        let path = crate::reporting::history_file(&root);
        let most = 64 * 1024 * 1024;
        let _budget = crate::storage::atomic::record_file_test_budget(most as u64);
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(&vec![b' '; most - 1]).unwrap(); file.write_all(b"\n").unwrap(); drop(file);
        let appended = super::append_history(&root, &entry);
        let length = std::fs::metadata(&path).unwrap().len();
        std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(most as u64 + 1).unwrap();
        let directory = super::ReportDirectory::hold(&root).unwrap();
        let read = crate::reporting::history::rebuild_held_from_events(&directory, &root, "project", &[]);
        let cold = super::uncached_history(&root);
        std::fs::remove_dir_all(root).unwrap();
        assert!(appended.as_ref().is_err_and(|why| why.contains("byte limit")), "metric history kept growing: {appended:?}");
        assert_eq!(length, most as u64);
        assert!(read.as_ref().is_err_and(|why| why.to_string().contains("byte limit")), "an oversized metric history was loaded");
        assert!(cold.as_ref().is_err_and(|why| why.contains("byte limit")), "the cold report path loaded an oversized history");
    }
}

#[cfg(test)]
mod report_history_open_boundary_tests {

    fn record(root: &std::path::Path, fifo: bool) -> std::thread::JoinHandle<()> {
        use std::os::unix::ffi::OsStrExt;
        std::fs::create_dir_all(root.join(".resolute")).unwrap();
        let path = crate::reporting::history_file(root);
        if !fifo {
            let outside = root.join("outside");
            std::fs::write(&outside, "").unwrap();
            std::os::unix::fs::symlink(outside, path).unwrap();
            return std::thread::spawn(|| {});
        }
        let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: the path is a nul-terminated name in this test's private scratch directory.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        std::thread::spawn(move || {
            use std::os::unix::fs::OpenOptionsExt;
            std::thread::sleep(std::time::Duration::from_millis(100));
            let _ = std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK).open(path).unwrap();
        })
    }

    #[test]
    fn a_link_is_refused_before_reading_project_history() { check(false); }

    #[test]
    fn a_pipe_is_refused_before_reading_project_history() { check(true); }

    fn check(fifo: bool) {
        {
            let root = crate::storage::scratch::root().join(crate::session::live::new_id());
            let writer = record(&root, fifo);
            let refused = super::uncached_history(&root).is_err();
            writer.join().unwrap();
            std::fs::remove_dir_all(root).unwrap();
            assert!(refused, "project history accepted a link or pipe: fifo={fifo}");
        }
    }
}

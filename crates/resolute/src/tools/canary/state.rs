use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::storage::Layout;
use crate::storage::atomic;
use crate::storage::perms::{Class, Policy};

use super::{AlertSpec, CompletionSpec};

pub const ACTIVE: &str = "active";
pub const COMPLETE: &str = "complete";
pub const KILLED: &str = "killed";

pub const ROLLING_WINDOW: usize = 10;

pub const TAIL_LINES: usize = 10;

pub const MAX_SCAN_BYTES: u64 = 64 * 1024 * 1024;

pub const MAX_DIR_ENTRIES: u64 = 200_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cursor {
    pub offset: u64,
    pub lines: u64,
    pub matches: u64,
    pub captured: Option<i64>,
    pub size: u64,
    pub last_check_unix: u64,
    pub last_output_unix: u64,
    pub rates: Vec<f64>,
    pub cpu_ticks: u64,
    pub streak: BTreeMap<String, u32>,
    pub fired: BTreeMap<String, u64>,
    pub unchanged: u32,
    pub absent: u32,
    pub progress: Option<f64>,
    pub progress_unchanged: u32,
}

impl Cursor {
    fn to_value(&self) -> Value {
        json!({
            "offset": self.offset,
            "lines": self.lines,
            "matches": self.matches,
            "captured": self.captured,
            "size": self.size,
            "last_check_unix": self.last_check_unix,
            "last_output_unix": self.last_output_unix,
            "rates": self.rates,
            "cpu_ticks": self.cpu_ticks,
            "streak": self.streak.iter().map(|(k, v)| (k.clone(), json!(v))).collect::<Map<_, _>>(),
            "fired": self.fired.iter().map(|(k, v)| (k.clone(), json!(v))).collect::<Map<_, _>>(),
            "unchanged": self.unchanged,
            "absent": self.absent,
            "progress": self.progress,
            "progress_unchanged": self.progress_unchanged,
        })
    }

    fn from_value(value: &Value) -> Cursor {
        let u64_at = |key: &str| value.get(key).and_then(Value::as_u64).unwrap_or(0);
        let u32_at = |key: &str| u64_at(key) as u32;
        let counters = |key: &str| -> BTreeMap<String, u32> {
            value
                .get(key)
                .and_then(Value::as_object)
                .map(|map| {
                    map.iter()
                        .filter_map(|(k, v)| Some((k.clone(), v.as_u64()? as u32)))
                        .collect()
                })
                .unwrap_or_default()
        };
        Cursor {
            offset: u64_at("offset"),
            lines: u64_at("lines"),
            matches: u64_at("matches"),
            captured: value.get("captured").and_then(Value::as_i64),
            size: u64_at("size"),
            last_check_unix: u64_at("last_check_unix"),
            last_output_unix: u64_at("last_output_unix"),
            rates: value
                .get("rates")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_f64).collect())
                .unwrap_or_default(),
            cpu_ticks: u64_at("cpu_ticks"),
            streak: counters("streak"),
            fired: value
                .get("fired")
                .and_then(Value::as_object)
                .map(|map| {
                    map.iter()
                        .filter_map(|(k, v)| Some((k.clone(), v.as_u64()?)))
                        .collect()
                })
                .unwrap_or_default(),
            unchanged: u32_at("unchanged"),
            absent: u32_at("absent"),
            progress: value.get("progress").and_then(Value::as_f64),
            progress_unchanged: u32_at("progress_unchanged"),
        }
    }

    pub fn push_rate(&mut self, rate: f64) {
        self.rates.push(rate);
        if self.rates.len() > ROLLING_WINDOW {
            let excess = self.rates.len() - ROLLING_WINDOW;
            self.rates.drain(..excess);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Canary {
    pub id: String,
    pub name: String,
    pub agent: Option<String>,
    pub session: String,
    pub project: Option<String>,
    pub target_type: String,
    pub target: String,
    pub granted_target: Option<String>,
    pub interval_sec: u32,
    pub metrics: Vec<String>,
    pub extract_pattern: Option<String>,
    pub alerts: Vec<AlertSpec>,
    pub completion: Vec<CompletionSpec>,
    pub report_to: String,
    pub status: String,
    pub created_at: String,
    pub created_unix: u64,
    pub last_check: Option<String>,
    pub checks: u64,
    pub reports: u64,
    pub cursor: Cursor,
    pub final_metrics: Map<String, Value>,
    pub completed_by: Option<String>,
    pub killed_by: Option<String>,
    pub reason: Option<String>,
    pub pending: Vec<Value>,
}

impl Canary {
    pub fn continuous_read_grant(&self) -> Option<crate::sandbox::grants::CanaryGrant> {
        match self.target_type.as_str() {
            "file" | "directory" => self.granted_target.as_ref().map(|granted| {
                crate::sandbox::grants::CanaryGrant {
                    canary: self.id.clone(),
                    targets: vec![granted.clone()],
                }
            }),
            _ => None,
        }
    }

    pub fn active(&self) -> bool {
        self.status == ACTIVE
    }

    pub fn age_secs(&self, now_unix: u64) -> u64 {
        now_unix.saturating_sub(self.created_unix)
    }

    pub fn row(&self, now_unix: u64) -> Value {
        json!({
            "name": self.name,
            "target": self.target,
            "status": self.status,
            "age_sec": self.age_secs(now_unix),
            "last_check": self.last_check.clone().map_or(Value::Null, Value::from),
        })
    }

    pub fn to_value(&self) -> Value {
        json!({
            "canary_id": self.id,
            "name": self.name,
            "agent": self.agent.clone().map_or(Value::Null, Value::from),
            "session": self.session,
            "target_type": self.target_type,
            "target": self.target,
            "granted_target": self.granted_target.clone().map_or(Value::Null, Value::from),
            "project": self.project.clone().map_or(Value::Null, Value::from),
            "interval_sec": self.interval_sec,
            "metrics": self.metrics,
            "extract_pattern": self.extract_pattern.clone().map_or(Value::Null, Value::from),
            "alert_conditions": self.alerts.iter().map(condition_text).collect::<Vec<_>>(),
            "completion_criteria": self
                .completion
                .iter()
                .map(|c| condition_text_of(&c.0))
                .collect::<Vec<_>>(),
            "report_to": self.report_to,
            "status": self.status,
            "created_at": self.created_at,
            "created_unix": self.created_unix,
            "last_check": self.last_check.clone().map_or(Value::Null, Value::from),
            "checks": self.checks,
            "reports": self.reports,
            "cursor": self.cursor.to_value(),
            "final_metrics": Value::Object(self.final_metrics.clone()),
            "completed_by": self.completed_by.clone().map_or(Value::Null, Value::from),
            "killed_by": self.killed_by.clone().map_or(Value::Null, Value::from),
            "reason": self.reason.clone().map_or(Value::Null, Value::from),
            "pending": self.pending,
        })
    }

    pub fn from_value(value: &Value) -> Result<Canary, String> {
        let text = |key: &str| -> Result<String, String> {
            value
                .get(key)
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| format!("state.json is missing `{key}`"))
        };
        let optional = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
        let strings = |key: &str| -> Vec<String> {
            value
                .get(key)
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()
        };

        let alerts = strings("alert_conditions")
            .iter()
            .map(|raw| AlertSpec::parse(raw))
            .collect::<Result<Vec<_>, _>>()?;
        let completion = strings("completion_criteria")
            .iter()
            .map(|raw| CompletionSpec::parse(raw))
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Canary {
            id: text("canary_id")?,
            name: text("name")?,
            agent: optional("agent"),
            session: text("session")?,
            project: optional("project"),
            target_type: text("target_type")?,
            target: text("target")?,
            granted_target: optional("granted_target"),
            interval_sec: value
                .get("interval_sec")
                .and_then(Value::as_u64)
                .ok_or("state.json is missing `interval_sec`")? as u32,
            metrics: strings("metrics"),
            extract_pattern: optional("extract_pattern"),
            alerts,
            completion,
            report_to: optional("report_to")
                .unwrap_or_else(|| super::REPORT_TO_DEFAULT.to_string()),
            status: text("status")?,
            created_at: text("created_at")?,
            created_unix: value
                .get("created_unix")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            last_check: optional("last_check"),
            checks: value.get("checks").and_then(Value::as_u64).unwrap_or(0),
            reports: value.get("reports").and_then(Value::as_u64).unwrap_or(0),
            cursor: value
                .get("cursor")
                .map(Cursor::from_value)
                .unwrap_or_default(),
            final_metrics: value
                .get("final_metrics")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
            completed_by: optional("completed_by"),
            killed_by: optional("killed_by"),
            reason: optional("reason"),
            pending: value
                .get("pending")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        })
    }
}

fn condition_text(spec: &AlertSpec) -> String {
    let condition = condition_text_of(&spec.0);
    if spec.0.then == "tell_ai" { condition } else { format!("{condition} => {}", spec.0.then) }
}

fn condition_text_of(condition: &super::Condition) -> String {
    if let Some(pattern) = &condition.pattern {
        return format!("{}={pattern}", condition.name);
    }
    match condition.number {
        Some(number) if number.fract() == 0.0 && number.abs() < 1e15 => {
            format!("{}={}", condition.name, number as i64)
        }
        Some(number) => format!("{}={number}", condition.name),
        None => condition.name.clone(),
    }
}

pub fn dir(layout: &Layout, id: &str) -> PathBuf {
    super::canary_dir(layout, id)
}

pub fn state_path(layout: &Layout, id: &str) -> PathBuf {
    super::state_file(layout, id)
}

pub fn reports_path(layout: &Layout, id: &str) -> PathBuf {
    super::reports_file(layout, id)
}

fn canary_lock_refusal(path: &Path, kind: std::io::ErrorKind) -> String {
    let remedy = match kind {
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => "The operator waits for the owning operation to release the lock, then retries. If contention persists unexpectedly, report it to the Resolute maintainer; never remove a live lock.",
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotFound => "The operator restores the daemon account's access to this canary store and its parent directory, then retries. Do not disable the canary guard.",
        _ => "The operator checks the named store's access, free disk space and inode reserve using the diagnostic. If the cause is unclear, report it to the Resolute maintainer before retrying. Do not disable the canary guard.",
    };
    format!("Canary store guard could not be acquired at {}: {}. {remedy}", path.display(), std::io::Error::from(kind))
}

fn create_owner_only_folders(path: &Path) -> std::io::Result<()> {
    std::os::unix::fs::DirBuilderExt::mode(std::fs::DirBuilder::new().recursive(true), 0o700).create(path)
}

pub fn lock_canary_creation(layout: &Layout) -> Result<crate::storage::lock::Guard, String> {
    create_owner_only_folders(&layout.canaries()).map_err(|err| canary_lock_refusal(&layout.canaries(), err.kind()))?;
    let guard = crate::storage::lock::exclusive(&layout.canaries().join(".creating"));
    if !guard.was_taken() {
        let creating = layout.canaries().join(".creating");
        return Err(canary_lock_refusal(&crate::storage::lock::lock_file_of(&creating).unwrap_or(creating), guard.refused_kind()));
    }
    Ok(guard)
}

pub fn lock_canary_state(layout: &Layout, id: &str) -> Result<crate::storage::lock::Guard, String> {
    let path = layout.canaries().join(format!(".{id}-state"));
    let guard = crate::storage::lock::exclusive(&path);
    if !guard.was_taken() {
        return Err(canary_lock_refusal(&crate::storage::lock::lock_file_of(&path).unwrap_or(path), guard.refused_kind()));
    }
    Ok(guard)
}

pub fn save(layout: &Layout, policy: Policy, canary: &Canary) -> std::io::Result<()> {
    let path = state_path(layout, &canary.id);
    if let Some(parent) = path.parent() {
        create_owner_only_folders(parent)?;
    }
    let body = serde_json::to_vec_pretty(&canary.to_value())?;
    atomic::write_replace(&path, &body, policy, Class::Data)
}

pub fn load(layout: &Layout, id: &str) -> Result<Canary, String> {
    let path = state_path(layout, id);
    let text = crate::storage::atomic::read_regular_text(&path)
        .map_err(|err| format!("{} could not be read: {err}. It is in Resolute's own data directory, so the operator checks it; say so and do not retry.", path.display()))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|err| format!("{} is not JSON: {err}", path.display()))?;
    Canary::from_value(&value)
}

pub fn could_not_be_listed(layout: &Layout) -> Option<String> {
    crate::storage::listing::read_dir(&layout.canaries())
        .could_not_look()
        .map(|why| crate::storage::listing::could_not_look_notice("The canaries on this machine", why))
}

#[cfg(test)]
std::thread_local! { pub(crate) static STORE_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

pub fn all(layout: &Layout) -> Vec<Canary> {
    #[cfg(test)]
    STORE_SCANS.with(|count| count.set(count.get() + 1));
    let listing = crate::storage::listing::read_dir(&layout.canaries());
    let mut found: Vec<Canary> = listing
        .read_entries()
        .iter()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| load(layout, &e.file_name().to_string_lossy()).ok())
        .collect();
    found.sort_by(|a, b| b.created_unix.cmp(&a.created_unix).then(a.id.cmp(&b.id)));
    found
}

pub fn unreadable(layout: &Layout) -> Vec<String> {
    let listing = crate::storage::listing::read_dir(&layout.canaries());
    let mut out: Vec<String> = listing
        .read_entries()
        .iter()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| load(layout, &e.file_name().to_string_lossy()).err())
        .collect();
    out.extend(could_not_be_listed(layout));
    out
}

pub fn for_agent(layout: &Layout, agent: Option<&str>) -> Vec<Canary> {
    all(layout)
        .into_iter()
        .filter(|c| c.agent.as_deref() == agent)
        .collect()
}

#[cfg(test)]
pub fn find_by_name(layout: &Layout, agent: Option<&str>, name: &str) -> Option<Canary> {
    let mine = for_agent(layout, agent);
    mine.iter()
        .find(|c| c.id == name)
            .or_else(|| mine.iter().find(|c| c.name == name && c.active()))
        .or_else(|| mine.iter().find(|c| c.name == name))
        .cloned()
}

pub fn report_policy(layout: &Layout, canary: &Canary) -> Result<(crate::sandbox::redaction::Redactor, Policy), String> {
    match crate::session::copies::session_text_policy(layout, &canary.session) {
        Ok(policy) => Ok(policy),
        Err(why) if !layout.session_meta(&canary.session).exists() => match canary.project.as_deref().map(std::path::Path::new).filter(|project| project.is_absolute() && project.is_dir()) {
            Some(project) => {
                let paths = crate::config::load::Paths {
                    system_dir: std::path::PathBuf::from(crate::config::load::SYSTEM_DIR),
                    user_dir: layout.root().to_path_buf(),
                    project_dir: crate::config::load::nearest_project(project, layout.root()).join(crate::config::load::PROJECT_DIR),
                };
                let config = crate::config::load(&paths).map_err(|err| format!("The canary report configuration could not be read: {err}"))?;
                let policy = Policy::from_config(config.get("file_permissions").and_then(|entry| entry.node.as_str()))?;
                Ok((crate::projects::credentials::seed(crate::session::live::seeded_redactor(&config), paths.project_dir.parent().unwrap_or(project), Some(layout.root()))?, policy))
            },
            None => Err(why),
        },
        Err(why) => Err(why),
    }
}

pub fn append_report(
    layout: &Layout,
    policy: Policy,
    id: &str,
    report: &Value,
) -> std::io::Result<()> {
    let path = reports_path(layout, id);
    if let Some(parent) = path.parent() {
        create_owner_only_folders(parent)?;
    }
    let (redactor, _) = load(layout, id).map_err(std::io::Error::other).and_then(|canary| report_policy(layout, &canary).map_err(std::io::Error::other))?;
    let report = crate::session::copies::redact_copy_value(&redactor, report);
    let lock = crate::storage::lock::exclusive(&path);
    if !lock.was_taken() {
        return Err(std::io::Error::other(format!(
            "The canary report at {} is held by another writer and could not be locked, so \
             this report was not recorded. Report again; if it keeps happening, something \
             else is holding that file open.",
            path.display()
        )));
    }
    let held = match crate::storage::atomic::read_regular_text(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(err),
    };
    let body = format!("{}{}\n", crate::session::copies::json_lines(&redactor, &held), report);
    atomic::write_replace(&path, body.as_bytes(), policy, Class::Data)
}

pub fn clear_reports(layout: &Layout, policy: Policy, id: &str) -> std::io::Result<u64> {
    let path = reports_path(layout, id);
    let guard = crate::storage::lock::exclusive(&path);
    if !guard.was_taken() { return Err(std::io::Error::new(guard.refused_kind(), "the canary reports could not be locked for clearing")); }
    let count = match atomic::read_lines(&path) {
        Ok(result) => result.lines.iter().filter(|l| !l.trim().is_empty()).count() as u64,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err),
    };
    atomic::write_replace(&path, b"", policy, Class::Data)?;
    Ok(count)
}

pub fn remove(layout: &Layout, id: &str) -> std::io::Result<()> {
    let _held = lock_canary_state(layout, id).map_err(std::io::Error::other)?;
    let path = dir(layout, id);
    if path.exists() {
        std::fs::remove_dir_all(&path)?;
    }
    Ok(())
}

pub fn orphaned(layout: &Layout, canary: &Canary) -> bool {
    orphaned_because(layout, canary).is_some()
}

pub fn orphaned_because(layout: &Layout, canary: &Canary) -> Option<String> {
    match &canary.agent {
        Some(agent) => creator_gone(layout, agent)
            .map(|gone| format!("created by agent `{agent}`, which was {gone}")),
        None if canary.active() && canary.target_type == "job" => job_session_over(layout, &canary.session)
            .map(|over| format!("watches a job of session {}, which {over}", canary.session)),
        None if canary.active() => None,
        None => (!session_exists(layout, &canary.session))
            .then(|| format!("created by session {}, which is gone", canary.session)),
    }
}

fn creator_gone(layout: &Layout, agent: &str) -> Option<&'static str> {
    match crate::agents::index::state_of(layout, agent) {
        Ok(crate::agents::lifecycle::State::Terminated) => return Some("terminated"),
        Ok(_) => {}
        Err(_) => return None,
    }
    let listing = crate::agents::identity::listing(layout);
    if !listing.whole || listing.unread.iter().any(|held| held.name == agent) {
        return None;
    }
    let its_directory_is_gone = match crate::agents::identity::install_dir(layout, agent).map(std::fs::symlink_metadata) {
        None => true,
        Some(Err(err)) => err.kind() == std::io::ErrorKind::NotFound,
        Some(Ok(_)) => false,
    };
    if !its_directory_is_gone {
        return None;
    }
    (!crate::agents::builtin::exists(layout, agent)).then_some("deleted")
}

fn job_session_over(layout: &Layout, session: &str) -> Option<&'static str> {
    match crate::session::Meta::read(layout, session) {
        Some(meta) if meta.state.is_terminal() => Some("has ended"),
        Some(_) => None,
        None => (!session_exists(layout, session)).then_some("is gone"),
    }
}

fn session_exists(layout: &Layout, session: &str) -> bool {
    let path: &Path = &layout.session(session);
    path.exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> PathBuf {
        let path = crate::storage::scratch::root().join(format!(
            "resolute-canary-state-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("temp root");
        path
    }

    #[test]
    #[ignore = "run by canary_folders_made_under_a_group_umask_stay_owner_only in its own process, because the umask is process wide"]
    fn canary_folders_made_under_a_group_umask() {
        let Some(root) = std::env::var_os("CANARY_UMASK_ROOT").map(PathBuf::from) else { return };
        let layout = Layout::at(&root);
        // SAFETY: umask only replaces this process's file creation mask; this test runs alone in its own process.
        unsafe { libc::umask(0o002) };
        std::fs::create_dir_all(root.join("control")).unwrap();
        drop(lock_canary_creation(&layout).unwrap());
        create_owner_only_folders(state_path(&layout, "c_umask").parent().unwrap()).unwrap();
    }

    #[test]
    fn canary_folders_made_under_a_group_umask_stay_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp();
        let ran = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tools::canary::state::tests::canary_folders_made_under_a_group_umask", "--ignored", "--nocapture"])
            .env("CANARY_UMASK_ROOT", &root)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&ran.stdout), String::from_utf8_lossy(&ran.stderr));
        let alone = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tools::canary::state::tests::canary_folders_made_under_a_group_umask", "--ignored", "--nocapture"])
            .env_remove("CANARY_UMASK_ROOT")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let said_alone = format!("{}{}", String::from_utf8_lossy(&alone.stdout), String::from_utf8_lossy(&alone.stderr));
        let layout = Layout::at(&root);
        let mode = |path: PathBuf| std::fs::metadata(&path).map(|metadata| (path, metadata.permissions().mode() & 0o777));
        let control = mode(root.join("control"));
        let made: Vec<_> = [layout.tools(), layout.canaries(), layout.canaries().join("c_umask")].into_iter().map(mode).collect();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(ran.status.success() && said.contains("1 passed"), "the umask child did not run: {said}");
        assert!(alone.status.success() && said_alone.contains("1 passed"), "the umask child run without its parent's folder did not stand down, so an --ignored run would stop on it: {said_alone}");
        assert!(control.as_ref().is_ok_and(|(_, mode)| mode & 0o020 != 0), "the control failed: the child's group umask did not reach a plain folder: {control:?}");
        assert!(made.iter().all(|made| made.as_ref().is_ok_and(|(_, mode)| mode & 0o077 == 0)), "a canary folder made under a group umask can be written by others, so the managed tools check refuses it later: {made:?}");
    }

    pub(super) fn report_session(layout: &Layout, session: &str) {
        std::fs::create_dir_all(layout.session(session)).unwrap();
        let meta = serde_json::json!({"session_id":session, "state":"created", "project_path":layout.root(), "model_id":"test/model", "last_seq":0,"log_version":1});
        std::fs::write(layout.session_meta(session), meta.to_string()).unwrap();
    }

    pub(super) fn canary() -> Canary {
        Canary {
            id: "c_3f2a".into(),
            name: "build_watch".into(),
            agent: Some("builder".into()),
            session: "s_9f2c".into(),
            project: None,
            target_type: "file".into(),
            target: "/tmp/build.log".into(),
            granted_target: Some("/tmp/build.log".into()),
            interval_sec: 5,
            metrics: vec!["size_bytes".into(), "pattern_count".into()],
            extract_pattern: Some(r"Document \d+ complete".into()),
            alerts: vec![AlertSpec::parse("rate_below=5").unwrap()],
            completion: vec![CompletionSpec::parse("items_reached=1000").unwrap()],
            report_to: "session".into(),
            status: ACTIVE.into(),
            created_at: crate::events::clock::iso8601(0),
            created_unix: 1_784_000_000,
            last_check: None,
            checks: 0,
            reports: 0,
            cursor: Cursor::default(),
            final_metrics: Map::new(),
            completed_by: None,
            killed_by: None,
            reason: None,
            pending: Vec::new(),
        }
    }

    #[test]
    fn an_active_job_canary_of_a_session_that_ended_or_is_gone_is_an_orphan() {
        let root = temp();
        let layout = Layout::at(&root);
        let meta = |session: &str, state: crate::session::State| crate::session::Meta {
            session_id: session.to_string(),
            state,
            project_path: root.display().to_string(),
            model_id: "test/model".to_string(),
            parent_session: None,
            last_seq: 0,
            log_version: crate::session::SESSION_LOG_VERSION,
            min_reader: crate::session::SESSION_LOG_VERSION,
        }
        .write(&layout, Policy::default())
        .expect("a session meta");
        meta("s_live", crate::session::State::Detached);
        meta("s_over", crate::session::State::Killed);
        let job_of = |session: &str| Canary { agent: None, session: session.into(), target_type: "job".into(), target: "0f".repeat(32), ..canary() };
        let live = orphaned_because(&layout, &job_of("s_live"));
        let over = orphaned_because(&layout, &job_of("s_over"));
        let gone = orphaned_because(&layout, &job_of("s_never_here"));
        let file = orphaned_because(&layout, &Canary { agent: None, session: "s_over".into(), ..canary() });
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(live, None, "the control failed: a job canary of a session that can still be resumed was called an orphan");
        assert_eq!(file, None, "the control failed: an active canary on a file was called an orphan");
        assert!(over.as_deref().is_some_and(|why| why.contains("s_over") && why.contains("ended")), "an active job canary of an ended session is not an orphan: {over:?}");
        assert!(gone.as_deref().is_some_and(|why| why.contains("s_never_here") && why.contains("gone")), "an active job canary of a session that is gone is not an orphan: {gone:?}");
    }

    #[test]
    fn clearing_reports_waits_for_the_appenders_lock() {
        let root = temp();
        let layout = Layout::at(&root);
        report_session(&layout, "s_9f2c");
        let mut bypassed = Vec::new();
        for iteration in 0..32 {
            save(&layout, Policy::default(), &canary()).unwrap();
            append_report(&layout, Policy::default(), "c_3f2a", &json!({"seq": 0})).unwrap();
            let path = reports_path(&layout, "c_3f2a");
            let held = crate::storage::lock::exclusive(&path);
            assert!(held.was_taken());
            let (begun_tx, begun_rx) = std::sync::mpsc::channel();
            let (done_tx, done_rx) = std::sync::mpsc::channel();
            let clearer = std::thread::spawn({
                let layout = layout.clone();
                move || {
                    begun_tx.send(()).unwrap();
                    let count = clear_reports(&layout, Policy::default(), "c_3f2a").unwrap();
                    done_tx.send(count).unwrap();
                }
            });
            begun_rx.recv().unwrap();
            if done_rx.recv_timeout(std::time::Duration::from_millis(40)).is_ok() {
                bypassed.push(iteration);
            }
            atomic::write_replace(&path, b"{\"seq\":0}\n{\"seq\":1}\n", Policy::default(), Class::Data).unwrap();
            drop(held);
            clearer.join().unwrap();
            if !bypassed.contains(&iteration) {
                assert_eq!(done_rx.recv().unwrap(), 2);
                assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
            }
        }
        std::fs::remove_dir_all(root).unwrap();
        eprintln!("32 report-clear/held-append overlaps; lock bypasses: {}", bypassed.len());
        assert!(bypassed.is_empty(), "clear skipped the append lock in {bypassed:?}");
    }

    #[test]
    fn a_canary_survives_a_round_trip_through_disk() {
        let root = temp();
        let layout = Layout::at(&root);
        let mut original = canary();
        original.cursor.offset = 4096;
        original.cursor.matches = 17;
        original.cursor.rates = vec![1.0, 2.0, 3.0];
        original.cursor.streak.insert("rate_below".into(), 2);

        save(&layout, Policy::default(), &original).expect("save");
        let read = load(&layout, &original.id).expect("load");
        assert_eq!(read, original);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_declared_conditions_read_back_as_they_were_written() {
        let root = temp();
        let layout = Layout::at(&root);
        let original = canary();
        save(&layout, Policy::default(), &original).expect("save");

        let raw: Value =
            serde_json::from_str(&std::fs::read_to_string(state_path(&layout, "c_3f2a")).unwrap())
                .unwrap();
        assert_eq!(raw["alert_conditions"], json!(["rate_below=5"]));
        assert_eq!(raw["completion_criteria"], json!(["items_reached=1000"]));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn canary_data_is_written_at_0600() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp();
        let layout = Layout::at(&root);
        report_session(&layout, "s_9f2c");
        save(&layout, Policy::default(), &canary()).expect("save");
        append_report(&layout, Policy::default(), "c_3f2a", &json!({"seq": 1})).expect("report");

        for path in [
            state_path(&layout, "c_3f2a"),
            reports_path(&layout, "c_3f2a"),
        ] {
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{}", path.display());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn clearing_reports_says_how_many_it_discarded() {
        let root = temp();
        let layout = Layout::at(&root);
        report_session(&layout, "s_9f2c");
        save(&layout, Policy::default(), &canary()).expect("save");
        for n in 0..3 {
            append_report(&layout, Policy::default(), "c_3f2a", &json!({"seq": n})).unwrap();
        }
        assert_eq!(
            clear_reports(&layout, Policy::default(), "c_3f2a").unwrap(),
            3
        );
        assert_eq!(
            clear_reports(&layout, Policy::default(), "c_3f2a").unwrap(),
            0
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_canary_with_no_agent_is_orphaned_only_when_it_is_finished_and_its_session_is_gone() {
        let root = temp();
        let layout = Layout::at(&root);
        let mut c = canary();
        c.agent = None;
        assert!(!orphaned(&layout, &c), "active, and its session is gone");

        c.status = COMPLETE.into();
        assert!(orphaned(&layout, &c), "finished, and its session is gone");

        std::fs::create_dir_all(layout.session("s_9f2c")).unwrap();
        assert!(!orphaned(&layout, &c), "finished, but its session is there");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_corrupt_record_does_not_take_the_listing_down_with_it() {
        let root = temp();
        let layout = Layout::at(&root);
        save(&layout, Policy::default(), &canary()).expect("save");
        let bad = layout.canaries().join("c_dead");
        std::fs::create_dir_all(&bad).unwrap();
        std::fs::write(bad.join("state.json"), b"{ not json").unwrap();

        let listed = all(&layout);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "c_3f2a");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_rolling_window_stays_bounded() {
        let mut cursor = Cursor::default();
        for n in 0..(ROLLING_WINDOW * 3) {
            cursor.push_rate(n as f64);
        }
        assert_eq!(cursor.rates.len(), ROLLING_WINDOW);
        assert_eq!(
            cursor.rates.last().copied(),
            Some((ROLLING_WINDOW * 3 - 1) as f64),
            "the newest observation is kept"
        );
    }

    #[test]
    fn a_reused_name_resolves_to_the_active_canary() {
        let root = temp();
        let layout = Layout::at(&root);
        let mut old = canary();
        old.id = "c_old".into();
        old.status = COMPLETE.into();
        old.created_unix -= 100;
        save(&layout, Policy::default(), &old).unwrap();
        save(&layout, Policy::default(), &canary()).unwrap();

        let found = find_by_name(&layout, Some("builder"), "build_watch").expect("found");
        assert_eq!(found.id, "c_3f2a");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_path_target_carries_a_grant_and_a_pid_does_not() {
        let mut canary = sample_canary("file", "/srv/work/build.log");
        let grant = canary
            .continuous_read_grant()
            .expect("a file target has a grant");
        assert_eq!(grant.canary, canary.id);
        assert!(grant.covers("/srv/work/build.log"));
        assert!(!grant.covers("/etc/shadow"));
        assert_eq!(grant.duration(), crate::sandbox::grants::Duration::Once);

        canary.target_type = "process".into();
        canary.target = "4242".into();
        assert!(canary.continuous_read_grant().is_none());
        canary.target_type = "http".into();
        canary.target = "https://example.invalid/health".into();
        assert!(canary.continuous_read_grant().is_none());
    }

    #[test]
    fn a_directory_grant_admits_what_is_inside_it() {
        let canary = sample_canary("directory", "/srv/work/**");
        let grant = canary
            .continuous_read_grant()
            .expect("a directory target has a grant");
        assert!(grant.covers("/srv/work/nested/output.log"));
        assert!(!grant.covers("/srv/other/output.log"));
    }

    fn sample_canary(target_type: &str, target: &str) -> Canary {
        Canary {
            id: "c_1234".into(),
            name: "build".into(),
            agent: None,
            session: "s_1".into(),
            project: None,
            target_type: target_type.into(),
            target: target.into(),
            granted_target: Some(target.into()),
            interval_sec: 30,
            metrics: Vec::new(),
            extract_pattern: None,
            alerts: Vec::new(),
            completion: Vec::new(),
            report_to: "session".into(),
            status: "active".into(),
            created_at: crate::events::clock::iso8601(0),
            created_unix: 0,
            last_check: None,
            checks: 0,
            reports: 0,
            cursor: Cursor::default(),
            final_metrics: Map::new(),
            completed_by: None,
            killed_by: None,
            reason: None,
            pending: Vec::new(),
        }
    }
}

#[cfg(test)]
mod regular_file_gate {
    use super::*;
    use crate::storage::atomic::regular_file_tests::{check, relocated};

    #[test]
    fn canary_state_refuses_a_fifo() {
        check(br#"{"canary_id":"example","name":"example","session":"example","target_type":"file","target":"example","status":"active","interval_sec":1,"created_at":"now"}"#, |path| {
            let layout = Layout::at(path.parent().unwrap());
            relocated(path, &state_path(&layout, "example"), || load(&layout, "example").map(|canary| assert_eq!(canary.name, "example")))
        });
    }

    #[test]
    fn appending_a_canary_report_refuses_a_fifo() {
        check(b"{}\n", |path| {
            let layout = Layout::at(path.parent().unwrap());
            let mut canary = super::tests::canary();
            canary.id = "example".into();
            canary.session = "s_gate".into();
            save(&layout, Policy::default(), &canary).unwrap();
            super::tests::report_session(&layout, "s_gate");
            relocated(path, &reports_path(&layout, "example"), || append_report(&layout, Policy::default(), "example", &json!({"status":"measured"})).map_err(|why| why.to_string()))
        });
    }

}

#[cfg(test)]
mod refusal_repair_gate {
    use super::*;

    #[test]
    fn does_a_canary_lock_failure_name_its_path_and_real_fixer() {
        let held = crate::storage::lock::lock_file_of(Path::new("canary-store/.probe")).unwrap();
        let at = held.as_path();
        let named = at.display().to_string();
        let busy = canary_lock_refusal(at, std::io::ErrorKind::TimedOut);
        assert!(busy.contains(&named) && busy.contains("owning operation") && !busy.contains("delete"), "{busy}");
        let access = canary_lock_refusal(at, std::io::ErrorKind::PermissionDenied);
        assert!(access.contains("operator") && access.contains("access") && access.contains(&named), "{access}");
        let unknown = canary_lock_refusal(at, std::io::ErrorKind::Other);
        assert!(unknown.contains("maintainer"), "{unknown}");
        let dir = crate::storage::scratch::root().join(format!("canary-lock-repair-{}-{:?}", std::process::id(), std::thread::current().id()));
        let layout = Layout::at(dir.clone());
        std::fs::create_dir_all(layout.canaries()).unwrap();
        assert!(lock_canary_creation(&layout).is_ok());
        let lock = crate::storage::lock::lock_file_of(&layout.canaries().join(".creating")).unwrap();
        std::fs::remove_file(&lock).unwrap();
        std::fs::create_dir(&lock).unwrap();
        let failed = lock_canary_creation(&layout).err().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(failed.contains(&lock.display().to_string()) && failed.contains("operator"), "{failed}");
    }

}

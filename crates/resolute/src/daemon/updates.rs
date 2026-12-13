use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub const CHECK_EVERY_SECS: i64 = 86_400;

const RETRY_A_FAILED_CHECK_AFTER_SECS: i64 = 60 * 60;
pub const MODES: &[&str] = &["off", "automatic", "prompted"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Off,
    Automatic,
    Prompted,
}

pub fn update_mode(config: Option<&crate::config::Config>) -> Option<Mode> {
    match config?.get("update.mode")?.node.as_str()? {
        "off" => Some(Mode::Off),
        "automatic" => Some(Mode::Automatic),
        "prompted" => Some(Mode::Prompted),
        _ => None,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Known {
    pub checked_at: i64,
    pub latest: Option<String>,
    pub told: Option<String>,
    pub started: Option<String>,
    pub started_at: i64,
    pub outcome: Option<String>,
    pub failed_version: Option<String>,
    pub pending: bool,
    pub installed: bool,
    pub outcome_at: i64,
    pub check_failed: Option<String>,
    pub check_failures: u64,
    pub next_check_at: i64,
}

impl Known {
    fn from_update_file(value: &serde_json::Value) -> Known {
        let text = |key: &str| value.get(key).and_then(serde_json::Value::as_str).map(str::to_string);
        let number = |key: &str| value.get(key).and_then(serde_json::Value::as_i64).unwrap_or(0);
        Known {
            checked_at: number("checked_at"),
            latest: text("latest"),
            told: text("told"),
            started: text("started"),
            started_at: number("started_at"),
            outcome: text("outcome"),
            failed_version: text("failed_version"),
            pending: value.get("pending").and_then(serde_json::Value::as_bool).unwrap_or(false),
            installed: value.get("installed").and_then(serde_json::Value::as_bool).unwrap_or(false),
            outcome_at: number("outcome_at"),
            check_failed: text("check_failed"),
            check_failures: value.get("check_failures").and_then(serde_json::Value::as_u64).unwrap_or_else(|| u64::from(text("check_failed").is_some())),
            next_check_at: number("next_check_at"),
        }
    }

    fn as_json(&self) -> serde_json::Value {
        serde_json::json!({
            "checked_at": self.checked_at,
            "latest": self.latest,
            "told": self.told,
            "started": self.started,
            "started_at": self.started_at,
            "outcome": self.outcome,
            "failed_version": self.failed_version,
            "pending": self.pending,
            "installed": self.installed,
            "outcome_at": self.outcome_at,
            "check_failed": self.check_failed,
            "check_failures": self.check_failures,
            "next_check_at": self.next_check_at,
        })
    }
}

pub fn known_file(home: &Path) -> PathBuf {
    home.join("update.json")
}

fn checked_releases(home: &Path) -> Result<Known, String> {
    let path = known_file(home);
    let bytes = match crate::storage::atomic::read_regular(&path) {
        Ok(bytes) => bytes,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Ok(Known::default()),
        Err(why) => return Err(format!("The release-check record at {} could not be read: {why}. The operator must repair the record's permissions and retry `resolute update check`.", path.display())),
    };
    let value = serde_json::from_slice::<serde_json::Value>(&bytes).map_err(|why| format!("The release-check record at {} is not valid JSON: {why}. The operator must back up and repair or move aside that file before retrying `resolute update check`.", path.display()))?;
    if !value.is_object() {
        return Err(format!("The release-check record at {} is not a JSON object. The operator must back up and repair or move aside that file before retrying `resolute update check`.", path.display()));
    }
    let mut held = Known::from_update_file(&value);
    if value.get("next_check_at").is_none() && held.checked_at > 0 {
        held.next_check_at = held.checked_at.saturating_add(CHECK_EVERY_SECS);
        if held.check_failed.is_some() { held.checked_at = held.next_check_at.saturating_sub(RETRY_A_FAILED_CHECK_AFTER_SECS); }
    }
    Ok(held)
}

pub fn known_releases(home: &Path) -> Known {
    checked_releases(home).unwrap_or_default()
}

fn keep(home: &Path, known: &Known) -> Result<(), String> {
    let redactor = crate::sandbox::redaction::from_the_files(&crate::config::load::Paths::for_the_daemon(home));
    let document = crate::session::copies::redact_copy_value(&redactor, &known.as_json());
    let body = serde_json::to_vec_pretty(&document).map_err(|why| why.to_string())?;
    crate::storage::atomic::write_replace(&known_file(home), &body, crate::storage::perms::Policy::configured_for_operator(), crate::storage::perms::Class::Data)
        .map_err(|why| format!("{} could not be written: {why}", known_file(home).display()))
}

fn edit<T>(home: &Path, change: impl FnOnce(&mut Known) -> Result<T, String>) -> Result<T, String> {
    let path = known_file(home);
    let guard = crate::storage::lock::exclusive(&path);
    if !guard.was_taken() {
        return Err(format!("{} could not be locked for writing: {}", path.display(), std::io::Error::from(guard.refused_kind())));
    }
    let mut held = checked_releases(home)?;
    let result = change(&mut held)?;
    keep(home, &held)?;
    Ok(result)
}

pub fn record_outcome(home: &Path, installed: bool, said: &str) -> Result<(), String> {
    record_outcome_concerning(home, installed, None, said)
}

pub fn record_failure_of(home: &Path, version: &str, said: &str) -> Result<(), String> {
    record_outcome_concerning(home, false, Some(version), said)
}

pub fn record_install_begun(home: &Path, version: &str, said: &str) -> Result<(), String> {
    edit(home, |held| {
        set_outcome(held, false, Some(version), said);
        held.pending = true;
        Ok(())
    })
}

fn record_outcome_concerning(home: &Path, installed: bool, failed_version: Option<&str>, said: &str) -> Result<(), String> {
    edit(home, |held| {
        set_outcome(held, installed, failed_version, said);
        Ok(())
    })
}

pub const AN_INSTALL_CONFIRMS_WITHIN_SECS: i64 = 15 * 60;

fn set_outcome(held: &mut Known, installed: bool, failed_version: Option<&str>, said: &str) {
    held.outcome = Some(said.trim().to_string());
    held.failed_version = failed_version.map(str::to_string);
    held.pending = false;
    held.installed = installed;
    held.outcome_at = epoch_at_this_moment();
}

fn epoch_at_this_moment() -> i64 {
    crate::events::clock::epoch_from_iso8601(&crate::events::clock::now_iso8601()).unwrap_or(0)
}

pub fn newer_release_known(known: &Known) -> Option<String> {
    let latest = known.latest.as_ref()?;
    (crate::update::release::is_newer(latest, crate::cli::version_cmd::version()) == Some(true)).then(|| latest.clone())
}

fn failure_message(outcome: &str) -> String {
    format!("Automatic update failed: {outcome} The operator should inspect `resolute daemon status` and update.log, repair the reported failure, then retry `resolute update --yes`. The manual explains update repair under \"When a signed release cannot be installed\".")
}

fn failure_notice(held: &Known) -> Option<String> {
    failure_notice_while(held, crate::cli::version_cmd::version())
}

fn failure_notice_while(held: &Known, running: &str) -> Option<String> {
    failure_notice_at(held, running, epoch_at_this_moment())
}

fn failure_notice_at(held: &Known, running: &str, now: i64) -> Option<String> {
    if held.installed || held.outcome_at == 0 { return None; }
    let concerns = held.failed_version.as_deref().or(held.latest.as_deref());
    if concerns.is_some_and(|version| crate::update::release::is_newer(version, running) == Some(false)) { return None; }
    let said = held.outcome.as_deref().filter(|said| !said.is_empty())?;
    if !held.pending {
        return Some(failure_message(said));
    }
    (now.saturating_sub(held.outcome_at) >= AN_INSTALL_CONFIRMS_WITHIN_SECS).then(|| failure_message(&format!(
        "{said} It was still not confirmed {} minutes after it began, so the install did not finish.",
        AN_INSTALL_CONFIRMS_WITHIN_SECS / 60
    )))
}

fn failure_key(held: &Known) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(held.outcome.as_deref().unwrap_or_default().as_bytes());
    format!("failed:{}:{}", held.outcome_at, digest.iter().map(|byte| format!("{byte:02x}")).collect::<String>())
}

fn tell_failure_once(home: &Path, tell: &dyn Fn(&super::protocol::ServerMessage), log: &super::log::DaemonLog) {
    let held = known_releases(home);
    if failure_notice(&held).is_none() || held.told.as_deref() == Some(failure_key(&held).as_str()) { return; }
    let made = edit(home, |held| {
        let Some(message) = failure_notice(held) else { return Ok(None); };
        let key = failure_key(held);
        if held.told.as_deref() == Some(key.as_str()) { return Ok(None); }
        held.told = Some(key);
        Ok(Some(message))
    });
    match made {
        Ok(Some(message)) => tell(&super::protocol::ServerMessage::Notice { message }),
        Ok(None) => {}
        Err(why) => {
            log.error(&format!("update: the failure notice could not be recorded: {why}"));
            if let Some(message) = failure_notice(&held) { tell(&super::protocol::ServerMessage::Notice { message }); }
        }
    }
}

pub fn update_status(home: &Path, config: Option<&crate::config::Config>) -> serde_json::Value {
    let held = checked_releases(home).unwrap_or_else(|why| Known { check_failed: Some(why), ..Known::default() });
    let redactor = crate::sandbox::redaction::from_the_files(&crate::config::load::Paths::for_the_daemon(home));
    let status = serde_json::json!({
        "mode": update_mode(config).map(|mode| match mode { Mode::Off => "off", Mode::Automatic => "automatic", Mode::Prompted => "prompted" }),
        "current": crate::cli::version_cmd::version(),
        "available": newer_release_known(&held),
        "checked_at": (held.checked_at > 0).then_some(held.checked_at),
        "notice": (update_mode(config) == Some(Mode::Automatic)).then(|| failure_notice(&held)).flatten(),
        "outcome": held.outcome,
        "installed": held.installed,
        "pending": held.pending,
        "outcome_at": (held.outcome_at > 0).then_some(held.outcome_at),
        "check_failed": held.check_failed,
        "check_failures": held.check_failures,
        "next_check_at": (held.next_check_at > 0).then_some(held.next_check_at),
    });
    crate::session::copies::redact_copy_value(&redactor, &status)
}

pub fn launch_updater(home: &Path, layout: &crate::storage::Layout) -> Result<(), String> {
    launch_updater_and_reap(home, layout).map(|_| ())
}

fn launch_updater_and_reap(home: &Path, layout: &crate::storage::Layout) -> Result<u32, String> {
    let exe = std::env::current_exe().map_err(|why| format!("which file the daemon runs from cannot be read: {why}"))?;
    let exe = PathBuf::from(exe.to_string_lossy().trim_end_matches(" (deleted)"));
    let log = crate::storage::logrotate::open_auxiliary(&home.join("update.log"), crate::storage::logrotate::LogLifecycle::of_the_operator(home), crate::storage::perms::Policy::configured_for_operator())
        .map_err(|why| format!("{} could not be opened: {why}", home.join("update.log").display()))?;
    let err = log.try_clone().map_err(|why| why.to_string())?;
    let under_a_unit = crate::setup::systemd::managing_unit(layout);
    let mut command = crate::update::service::detached_command(home, layout, &exe, "update");
    let launched = crate::events::clock::epoch_from_iso8601(&crate::events::clock::now_iso8601()).unwrap_or(0);
    let mut child = command
        .args(["update", "--yes"])
        .stdin(std::process::Stdio::null())
        .stdout(log)
        .stderr(err)
        .spawn()
        .map_err(|why| format!("the updater did not start: {why}"))?;
    let pid = child.id();
    let home = home.to_path_buf();
    std::thread::Builder::new()
        .name("updater-wait".into())
        .spawn(move || {
            let ended = child.wait();
            let said = match (&under_a_unit, &ended) {
                (Some(_), Ok(status)) if status.success() => return,
                (Some(unit), Ok(status)) => format!("The updater unit {unit}-update could not be started ({status}), so nothing was installed. Its output is in {}.", home.join("update.log").display()),
                (None, Ok(_)) if known_releases(&home).outcome_at >= launched => return,
                (None, Ok(status)) => format!("The updater exited ({status}) without recording what it did, so nothing is known to be installed. Its output is in {}.", home.join("update.log").display()),
                (_, Err(why)) => format!("The updater could not be waited on ({why}), so what it did is not known. Its output is in {}.", home.join("update.log").display()),
            };
            let _ = record_outcome(&home, false, &said);
        })
        .map_err(|why| format!("the updater started, and the thread that waits for it did not ({why})"))?;
    Ok(pid)
}

pub fn install_now(home: &Path, layout: &crate::storage::Layout, epoch: i64) -> Result<String, String> {
    let config = crate::config::load_for_the_daemon(home).map_err(|why| format!("The update disk-free floor could not be read ({why}). The operator should repair the daemon configuration and retry."))?;
    let executable = std::env::current_exe().map_err(|why| format!("The running update executable cannot be found ({why}). The operator should restore a named installation and retry."))?;
    let executable = PathBuf::from(executable.to_string_lossy().trim_end_matches(" (deleted)"));
    crate::update::space::require_update_room(&executable, crate::update::release::LARGEST_RELEASE_BYTES as u64, crate::update::space::floor_bytes(&config), Some(layout.root()))?;
    let (version, before) = edit(home, |held| {
        let Some(version) = newer_release_known(held) else {
            return Err("No newer release is known. The daemon checks once a day; `resolute update check` asks now.".into());
        };
        let (working, unread) = super::restart::turns(layout);
        if !working.is_empty() || !unread.is_empty() {
            return Err(format!(
                "A restart now would cut off a turn in progress ({}), so the update waits. Install it when they have finished.",
                working.iter().chain(unread.iter()).cloned().collect::<Vec<_>>().join(", ")
            ));
        }
        let before = held.clone();
        held.started = Some(version.clone());
        held.started_at = epoch;
        held.outcome = None;
        held.failed_version = None;
        held.pending = false;
        held.outcome_at = 0;
        Ok((version, before))
    })?;
    if let Err(why) = launch_updater(home, layout) {
        let _ = edit(home, |held| {
            held.started = before.started;
            held.started_at = before.started_at;
            held.outcome = before.outcome;
            held.failed_version = before.failed_version;
            held.pending = before.pending;
            held.outcome_at = before.outcome_at;
            Ok(())
        });
        return Err(why);
    }
    Ok(version)
}

fn release_check_is_due(held: &Known, epoch: i64) -> bool {
    held.checked_at == 0 || epoch < held.checked_at || if held.next_check_at > 0 { epoch >= held.next_check_at } else { a_check_is_due(held.checked_at, epoch) }
}

pub fn check_and_record(
    home: &Path,
    source: &mut dyn crate::update::release::Source,
    location: Option<&str>,
    current: &str,
    epoch: i64,
    ask_now: bool,
) -> crate::update::CheckResult {
    use crate::update::CheckResult;
    let Some(location) = location else { return CheckResult::NoLocation; };
    let check_path = home.join("release-check");
    let checking = crate::storage::lock::exclusive(&check_path);
    if !checking.was_taken() { return CheckResult::Unanswered { why: "Another release check holds the check record, or this account cannot lock it. The operator should wait for that check to finish, repair the home directory's permissions if needed, and retry `resolute update check`.".into() }; }
    let held = match checked_releases(home) { Ok(held) => held, Err(why) => return CheckResult::Unanswered { why } };
    if !ask_now && !release_check_is_due(&held, epoch) {
        return match held.check_failed {
            Some(why) => CheckResult::Unanswered { why },
            None => match newer_release_known(&held) {
                Some(latest) => CheckResult::Available { latest, current: current.to_string() },
                None => CheckResult::UpToDate { current: current.to_string() },
            },
        };
    }
    let latest = crate::update::release::latest(source, location);
    let result = match &latest {
        Ok(latest) if crate::update::release::is_newer(latest, current) == Some(true) => CheckResult::Available { latest: latest.clone(), current: current.to_string() },
        Ok(_) => CheckResult::UpToDate { current: current.to_string() },
        Err(why) => CheckResult::Unanswered { why: why.clone() },
    };
    if let Err(why) = edit(home, |now| {
        now.checked_at = epoch;
        match latest {
            Ok(latest) => {
                now.latest = Some(latest);
                now.check_failed = None;
                now.check_failures = 0;
                now.next_check_at = epoch.saturating_add(CHECK_EVERY_SECS);
            }
            Err(why) => {
                now.check_failed = Some(format!("The check for a newer release did not finish: {why}. The operator should retry `resolute update check` after repairing the reported problem. Automatic checks retry within the hour."));
                now.check_failures = now.check_failures.saturating_add(1);
                now.next_check_at = epoch.saturating_add(RETRY_A_FAILED_CHECK_AFTER_SECS);
            }
        }
        Ok(())
    }) {
        return CheckResult::Unanswered { why: format!("{} Its result could not be saved: {why}. The operator must repair the release-check record's ownership and permissions and retry; the daemon and page have not received this result.", result.message()) };
    }
    result
}

pub type SourceMaker = fn() -> Box<dyn crate::update::release::Source + Send>;

fn https_source() -> Box<dyn crate::update::release::Source + Send> {
    Box::new(crate::update::release::Https)
}

pub struct Asking {
    pub location: Option<String>,
    pub source: SourceMaker,
}

impl Asking {
    pub fn this_build() -> Asking {
        Asking { location: crate::update::release::compiled_location(), source: https_source }
    }
}

#[cfg(test)]
std::thread_local! {
    static NO_ROOM_FOR_THE_CHECK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[allow(clippy::too_many_arguments)]
pub fn check_and_act(
    home: &Path,
    layout: &crate::storage::Layout,
    config: Option<&crate::config::Config>,
    epoch: i64,
    checking: &Arc<AtomicBool>,
    asking: &Asking,
    tell: &dyn Fn(&super::protocol::ServerMessage),
    log: &super::log::DaemonLog,
) {
    let Some(mode) = update_mode(config).filter(|mode| *mode != Mode::Off) else {
        return;
    };
    if mode == Mode::Automatic { tell_failure_once(home, tell, log); }
    let Some(location) = asking.location.clone() else {
        return;
    };
    let make = asking.source;
    let held = known_releases(home);
    if release_check_is_due(&held, epoch) && !checking.swap(true, Ordering::SeqCst) {
        let (checked_home, still_checking) = (home.to_path_buf(), checking.clone());
        let builder = std::thread::Builder::new().name("update-check".into());
        #[cfg(test)]
        let builder = match NO_ROOM_FOR_THE_CHECK.with(std::cell::Cell::get) {
            true => builder.stack_size(usize::MAX / 2),
            false => builder,
        };
        let started = builder.spawn(move || {
            let result = check_and_record(&checked_home, make().as_mut(), Some(&location), crate::cli::version_cmd::version(), epoch, false);
            if let crate::update::CheckResult::Unanswered { .. } = result {
                super::log::fault(&crate::storage::Layout::at(&checked_home), &result.message());
            }
            still_checking.store(false, Ordering::SeqCst);
        });
        if let Err(why) = started {
            checking.store(false, Ordering::SeqCst);
            let said = format!("The check for a newer release did not start: no thread could run it ({why}). Automatic checks retry within the hour.");
            log.error(&format!("update: {said}"));
            if let Err(unrecorded) = edit(home, |now| {
                now.checked_at = epoch;
                now.check_failed = Some(said.clone());
                now.check_failures = now.check_failures.saturating_add(1);
                now.next_check_at = epoch.saturating_add(RETRY_A_FAILED_CHECK_AFTER_SECS);
                Ok(())
            }) {
                log.error(&format!("update: the check that did not start could not be recorded either: {unrecorded}"));
            }
        }
        return;
    }
    let Some(version) = newer_release_known(&held) else {
        return;
    };
    match mode {
        Mode::Off => {}
        Mode::Prompted => {
            match edit(home, |now| {
                if now.latest.as_deref() != Some(version.as_str()) || now.told.as_deref() == Some(version.as_str()) { return Ok(false); }
                now.told = Some(version.clone());
                Ok(true)
            }) {
                Ok(true) => {
                    tell(&super::protocol::ServerMessage::UpdateAvailable { version: version.clone(), current: crate::cli::version_cmd::version().to_string() });
                    log.write(&format!("update: version {version} is available; every page is asked whether to install it"));
                }
                Ok(false) => {}
                Err(why) => log.error(&format!("update: {why}")),
            }
        }
        Mode::Automatic => {
            let tried_today = held.started.as_deref() == Some(version.as_str()) && !a_check_is_due(held.started_at, epoch);
            if tried_today {
                return;
            }
            match install_now(home, layout, epoch) {
                Ok(version) => log.write(&format!("update: installing version {version}; the daemon restarts on it")),
                Err(why) if why.contains("turn in progress") => {}
                Err(why) => {
                    log.error(&format!("update: version {version} was not installed: {why}"));
                    match record_failure_of(home, &version, &format!("Version {version} was not installed: {why}")) {
                        Ok(()) => tell_failure_once(home, tell, log),
                        Err(unkept) => {
                            log.error(&format!("update: what happened to version {version} could not be kept: {unkept}"));
                            let said = format!("Version {version} was not installed: {why}. Its outcome could not be saved ({unkept}); repair the data folder's access and free space before retrying.");
                            let redactor = crate::sandbox::redaction::from_the_files(&crate::config::load::Paths::for_the_daemon(home));
                            let clean = crate::session::copies::redact_copy_value(&redactor, &serde_json::json!(said));
                            tell(&super::protocol::ServerMessage::Notice { message: failure_message(clean.as_str().unwrap_or("The update outcome could not be saved.")) });
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn newer_than_this() -> String {
        format!("{}.0.0", crate::update::Version::current().major + 1)
    }

    pub(super) fn home(tag: &str) -> PathBuf {
        let dir = crate::storage::scratch::root().join(format!("daemon-updates-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn an_automatic_update_launch_failure_reaches_the_owner() {
        let home = home("automatic-launch-notice");
        let layout = crate::storage::Layout::at(&home);
        let epoch = 1000000;
        edit(&home, |held| { held.checked_at = epoch; held.latest = Some(newer_than_this()); Ok(()) }).unwrap();
        std::fs::create_dir(home.join("update.log")).unwrap();
        let config = crate::config::from_str_for_test("[update]\nmode='automatic'\n");
        let log = super::super::log::DaemonLog::open(&home.join("daemon.log"), false).unwrap();
        let told = std::sync::Mutex::new(Vec::<String>::new());
        let asking = Asking { location: Some("https://example.test/releases".into()), source: https_source };
        check_and_act(&home, &layout, Some(&config), epoch, &Arc::new(AtomicBool::new(false)), &asking, &|message| { if let super::super::protocol::ServerMessage::Notice { message } = message { told.lock().unwrap().push(message.clone()); } }, &log);
        let outcome = known_releases(&home).outcome.unwrap();
        let messages = told.into_inner().unwrap();
        std::fs::remove_dir_all(home).unwrap();
        assert_eq!(messages.len(), 1, "the automatic update failure never reached the page notice surface");
        assert!(messages[0].contains(&newer_than_this()) && messages[0].contains("update.log") && messages[0].contains("resolute update"), "{}", messages[0]);
        assert!(outcome.contains("not installed"));
    }

    #[test]
    fn an_automatic_update_rollback_is_told_once_before_the_retry_day() {
        let home = home("automatic-rollback-notice");
        let layout = crate::storage::Layout::at(&home);
        let epoch = 1000000;
        edit(&home, |held| { held.checked_at = epoch; held.latest = Some(newer_than_this()); held.started = held.latest.clone(); held.started_at = epoch; Ok(()) }).unwrap();
        record_outcome(&home, false, "The release failed its first start; the previous binary was put back.").unwrap();
        let config = crate::config::from_str_for_test("[update]\nmode='automatic'\n");
        let log = super::super::log::DaemonLog::open(&home.join("daemon.log"), false).unwrap();
        let told = std::sync::Mutex::new(Vec::<String>::new());
        let asking = Asking { location: Some("https://example.test/releases".into()), source: https_source };
        for tick in [epoch, epoch + 10] {
            check_and_act(&home, &layout, Some(&config), tick, &Arc::new(AtomicBool::new(false)), &asking, &|message| { if let super::super::protocol::ServerMessage::Notice { message } = message { told.lock().unwrap().push(message.clone()); } }, &log);
        }
        let messages = told.into_inner().unwrap();
        std::fs::remove_dir_all(home).unwrap();
        assert_eq!(messages.len(), 1, "the rolled-back automatic update did not produce exactly one owner notice");
        assert!(messages[0].contains("previous binary") && messages[0].contains("resolute daemon status") && messages[0].contains("resolute update"), "{}", messages[0]);
    }

    #[test]
    fn a_failed_update_is_not_reported_once_this_build_is_that_release_or_newer() {
        let running = crate::update::Version::current();
        let newer = crate::update::Version { major: running.major + 1, minor: 0, patch: 0 }.to_string();
        let config = crate::config::from_str_for_test("[update]\nmode='automatic'\n");
        let mut wrong = Vec::new();
        for (latest, still_newer) in [(newer.clone(), true), (crate::cli::version_cmd::version().to_string(), false), ("0.0.1".to_string(), false)] {
            let home = home("failed-update-reached");
            edit(&home, |held| { held.checked_at = 1000000; held.latest = Some(latest.clone()); held.started = held.latest.clone(); held.started_at = 1000000; Ok(()) }).unwrap();
            record_outcome(&home, false, &format!("The update to {latest} failed and the previous binary was put back.")).unwrap();
            let status = update_status(&home, Some(&config));
            std::fs::remove_dir_all(home).unwrap();
            if status["notice"].is_string() != still_newer {
                wrong.push(format!("a failed update to {latest} while {} runs: notice {}", crate::cli::version_cmd::version(), status["notice"]));
            }
        }
        assert!(wrong.is_empty(), "the stored failure must be told while its release is still ahead of this build, and never after the operator reached that release some other way:\n{}", wrong.join("\n"));
    }

    #[test]
    fn a_reached_failure_stays_quiet_after_a_later_check_finds_a_newer_release() {
        let running = crate::update::Version::current();
        let later = crate::update::Version { major: running.major + 1, minor: 0, patch: 0 }.to_string();
        let config = crate::config::from_str_for_test("[update]\nmode='automatic'\n");
        let mut wrong = Vec::new();
        for (failed, still_ahead) in [(later.clone(), true), (crate::cli::version_cmd::version().to_string(), false)] {
            let home = home("reached-failure-later-release");
            let record = serde_json::json!({"checked_at": 1000000, "latest": later, "told": null, "started": failed, "started_at": 1000000, "outcome": format!("The update to {failed} failed and the previous binary was put back."), "installed": false, "outcome_at": 1000000, "failed_version": failed, "check_failed": null, "check_failures": 0, "next_check_at": 1086400});
            std::fs::write(known_file(&home), record.to_string()).unwrap();
            let status = update_status(&home, Some(&config));
            let log = super::super::log::DaemonLog::open(&home.join("daemon.log"), false).unwrap();
            let told = std::sync::Mutex::new(Vec::<String>::new());
            tell_failure_once(&home, &|message| { if let super::super::protocol::ServerMessage::Notice { message } = message { told.lock().unwrap().push(message.clone()); } }, &log);
            let told = told.into_inner().unwrap();
            std::fs::remove_dir_all(home).unwrap();
            if status["notice"].is_string() != still_ahead || told.len() != usize::from(still_ahead) {
                wrong.push(format!("the update to {failed} failed, {} runs, latest is {later}: page notice {}, told {} time(s)", crate::cli::version_cmd::version(), status["notice"], told.len()));
            }
        }
        assert!(wrong.is_empty(), "a failure is told while the release it concerns is ahead of this build, and never again once this build has reached it, whatever newer release a later check finds:\n{}", wrong.join("\n"));
    }

    #[test]
    fn a_failure_is_judged_by_the_version_it_concerns_and_kept_when_that_cannot_be_read() {
        let release = crate::update::Version::current().to_string();
        let later = crate::update::Version { major: crate::update::Version::current().major + 1, minor: 0, patch: 0 }.to_string();
        let pre_release = format!("{release}-pre");
        let held = |failed_version: Option<&str>, latest: Option<&str>| Known { outcome: Some("The update failed and the previous binary was put back.".into()), outcome_at: 1000000, failed_version: failed_version.map(str::to_string), latest: latest.map(str::to_string), ..Known::default() };
        let mut wrong = Vec::new();
        for (row, record, running, told) in [
            ("its own pre-release, with the release running", held(Some(&pre_release), None), release.as_str(), false),
            ("a release ahead of the one running", held(Some(&later), Some(&later)), release.as_str(), true),
            ("a failed version that is not a version", held(Some("not-a-version"), Some(&release)), release.as_str(), true),
            ("a record without its failed version, naming an unreadable latest", held(None, Some("not-a-version")), release.as_str(), true),
            ("a record without its failed version, its latest reached", held(None, Some(&release)), release.as_str(), false),
            ("a record without its failed version, its latest still ahead", held(None, Some(&later)), release.as_str(), true),
        ] {
            if failure_notice_while(&record, running).is_some() != told {
                wrong.push(format!("{row} ({:?} failed, latest {:?}, {running} running): told {}", record.failed_version, record.latest, !told));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn an_install_in_progress_is_not_told_as_a_failure_until_its_window_has_passed() {
        let running = crate::update::Version::current();
        let later = crate::update::Version { major: running.major + 1, minor: 0, patch: 0 }.to_string();
        let begun = 1000000;
        let held = |pending: bool, failed: &str| Known { outcome: Some(format!("Installing {failed}; not yet confirmed.")), outcome_at: begun, failed_version: Some(failed.to_string()), latest: Some(later.clone()), pending, ..Known::default() };
        let mut wrong = Vec::new();
        for (row, record, now, told) in [
            ("an install that has just begun", held(true, &later), begun + 10, false),
            ("an install one second short of its window", held(true, &later), begun + AN_INSTALL_CONFIRMS_WITHIN_SECS - 1, false),
            ("an install still unconfirmed when its window ends", held(true, &later), begun + AN_INSTALL_CONFIRMS_WITHIN_SECS, true),
            ("the same words in a record from a build that kept no pending flag", held(false, &later), begun + 10, true),
            ("an unconfirmed install of a release this build has reached", held(true, crate::cli::version_cmd::version()), begun + AN_INSTALL_CONFIRMS_WITHIN_SECS, false),
        ] {
            let said = failure_notice_at(&record, crate::cli::version_cmd::version(), now);
            if said.is_some() != told {
                wrong.push(format!("{row}: told {said:?}"));
            }
        }
        let stale = failure_notice_at(&held(true, &later), crate::cli::version_cmd::version(), begun + AN_INSTALL_CONFIRMS_WITHIN_SECS).unwrap_or_default();
        if !stale.contains(&later) || !stale.contains("not confirmed") {
            wrong.push(format!("an install never confirmed does not say which release and that it was not confirmed: {stale}"));
        }
        let home = home("install-in-progress");
        record_install_begun(&home, &later, &format!("Installing {later}; not yet confirmed.")).unwrap();
        let kept = known_releases(&home);
        let config = crate::config::from_str_for_test("[update]\nmode='automatic'\n");
        let status = update_status(&home, Some(&config));
        let log = super::super::log::DaemonLog::open(&home.join("daemon.log"), false).unwrap();
        let told = std::sync::Mutex::new(Vec::<String>::new());
        tell_failure_once(&home, &|message| { if let super::super::protocol::ServerMessage::Notice { message } = message { told.lock().unwrap().push(message.clone()); } }, &log);
        let told = told.into_inner().unwrap();
        record_failure_of(&home, &later, "The update failed and the previous binary was put back.").unwrap();
        let settled = known_releases(&home);
        std::fs::remove_dir_all(home).unwrap();
        if !kept.pending || status["notice"].is_string() || !told.is_empty() {
            wrong.push(format!("an install begun now: kept pending {}, page notice {}, frame notices {told:?}", kept.pending, status["notice"]));
        }
        if settled.pending {
            wrong.push("the outcome that settles an install left it pending".into());
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn a_page_is_told_an_install_is_still_confirming_and_then_that_it_settled() {
        let later = crate::update::Version { major: crate::update::Version::current().major + 1, minor: 0, patch: 0 }.to_string();
        let home = home("page-told-confirming");
        let config = crate::config::from_str_for_test("[update]\nmode='prompted'\n");
        record_install_begun(&home, &later, &format!("Installing {later}; not yet confirmed.")).unwrap();
        let confirming = update_status(&home, Some(&config));
        record_failure_of(&home, &later, "The update failed and the previous binary was put back.").unwrap();
        let settled = update_status(&home, Some(&config));
        std::fs::remove_dir_all(home).unwrap();
        assert_eq!(confirming["pending"], true, "a page polling for the outcome of its Install cannot tell an install still confirming from its result: {confirming}");
        assert_eq!(settled["pending"], false, "the outcome that settled the install is still reported as confirming: {settled}");
    }

    #[test]
    fn an_automatic_update_failure_is_available_to_a_reconnecting_page() {
        let home = home("automatic-reconnect-notice");
        record_outcome(&home, false, "The new release did not start; the previous binary was put back.").unwrap();
        let config = crate::config::from_str_for_test("[update]\nmode='automatic'\n");
        let status = update_status(&home, Some(&config));
        std::fs::remove_dir_all(home).unwrap();
        assert!(status["notice"].as_str().is_some_and(|said| said.contains("previous binary") && said.contains("resolute update")), "a reconnecting operator has no stored automatic-update notice: {status}");
    }

    #[test]
    fn an_automatic_update_failure_is_pushed_even_when_its_record_cannot_be_saved() {
        use std::os::unix::fs::PermissionsExt;
        let home = home("automatic-unrecorded-notice");
        let layout = crate::storage::Layout::at(&home);
        let epoch = 1000000;
        edit(&home, |held| { held.checked_at = epoch; held.latest = Some(newer_than_this()); Ok(()) }).unwrap();
        let config = crate::config::from_str_for_test("[update]\nmode='automatic'\n");
        let log = super::super::log::DaemonLog::open(&home.join("daemon.log"), false).unwrap();
        let told = std::sync::Mutex::new(Vec::<String>::new());
        let asking = Asking { location: Some("https://example.test/releases".into()), source: https_source };
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o500)).unwrap();
        check_and_act(&home, &layout, Some(&config), epoch, &Arc::new(AtomicBool::new(false)), &asking, &|message| { if let super::super::protocol::ServerMessage::Notice { message } = message { told.lock().unwrap().push(message.clone()); } }, &log);
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
        let messages = told.into_inner().unwrap();
        std::fs::remove_dir_all(home).unwrap();
        assert_eq!(messages.len(), 1, "failure to save the update outcome also lost its live page notice");
        assert!(messages[0].contains(&newer_than_this()) && messages[0].contains("could not be saved") && messages[0].contains("resolute update"), "{}", messages[0]);
    }

    #[test]
    fn a_low_disk_automatic_update_does_not_write_its_start_record() {
        use std::os::unix::fs::MetadataExt;
        let home = home("automatic-low-disk");
        let layout = crate::storage::Layout::at(&home);
        edit(&home, |held| { held.latest = Some(newer_than_this()); Ok(()) }).unwrap();
        std::fs::create_dir(home.join("update.log")).unwrap();
        let before = std::fs::metadata(known_file(&home)).unwrap().ino();
        crate::update::space::FREE_BYTES.with(|free| free.set(Some(0)));
        let result = install_now(&home, &layout, 1000000);
        crate::update::space::FREE_BYTES.with(|free| free.set(None));
        let after = std::fs::metadata(known_file(&home)).unwrap().ino();
        std::fs::remove_dir_all(home).unwrap();
        assert!(result.as_ref().is_err_and(|said| said.contains("free space") && said.contains("bytes")), "the automatic updater wrote before checking space: {result:?}");
        assert_eq!(before, after, "the low-disk refusal replaced its start record");
    }

    struct OutcomeDuringFetch { home: PathBuf, said: String }

    impl crate::update::release::Source for OutcomeDuringFetch {
        fn read_text(&mut self, _: &str) -> Result<String, String> {
            let (home, said) = (self.home.clone(), self.said.clone());
            std::thread::spawn(move || record_outcome(&home, true, &said)).join().unwrap().unwrap();
            Ok(newer_than_this())
        }
        fn read_bytes(&mut self, _: &str) -> Result<Vec<u8>, String> { unreachable!() }
    }

    static FETCH: std::sync::Mutex<Option<OutcomeDuringFetch>> = std::sync::Mutex::new(None);

    fn outcome_during_fetch() -> Box<dyn crate::update::release::Source + Send> {
        Box::new(FETCH.lock().unwrap().take().unwrap())
    }

    struct Unreachable;

    impl crate::update::release::Source for Unreachable {
        fn read_text(&mut self, _: &str) -> Result<String, String> { Err("the release server could not be reached".into()) }
        fn read_bytes(&mut self, _: &str) -> Result<Vec<u8>, String> { Err("the release server could not be reached".into()) }
    }

    fn unreachable() -> Box<dyn crate::update::release::Source + Send> {
        Box::new(Unreachable)
    }

    #[test]
    fn a_release_error_is_redacted_before_the_outcome_is_written() {
        struct EchoedSecret;
        impl crate::update::release::Source for EchoedSecret {
            fn read_text(&mut self, _: &str) -> Result<String, String> { Ok("opaque0release0probe0042".into()) }
            fn read_bytes(&mut self, _: &str) -> Result<Vec<u8>, String> { unreachable!() }
        }
        let home = home("secret-outcome");
        std::fs::write(home.join("config.toml"), "[model]\napi_key = \"opaque0release0probe0042\"\n").unwrap();
        let why = crate::update::release::latest(&mut EchoedSecret, "https://fixture.invalid").unwrap_err();
        assert!(why.contains("opaque0release0probe0042"), "the fixture did not carry the secret to the outcome writer");
        record_outcome(&home, false, &why).unwrap();
        let stored = std::fs::read_to_string(known_file(&home)).unwrap();
        std::fs::remove_dir_all(&home).unwrap();
        assert!(!stored.contains("opaque0release0probe0042"), "release error reached update.json in the clear: {stored}");
    }

    #[test]
    fn a_check_that_could_not_start_is_recorded_as_failed() {
        let home = home("check-not-started");
        let layout = crate::storage::Layout::at(&home);
        let config = crate::config::from_str_for_test("[update]\nmode = \"prompted\"\n");
        let log = super::super::log::DaemonLog::open(&home.join("daemon.log"), false).unwrap();
        let asking = Asking { location: Some("https://fixture.invalid".into()), source: unreachable };
        let checking = Arc::new(AtomicBool::new(false));
        let epoch = 10 * CHECK_EVERY_SECS;
        super::NO_ROOM_FOR_THE_CHECK.with(|flag| flag.set(true));
        check_and_act(&home, &layout, Some(&config), epoch, &checking, &asking, &|_| {}, &log);
        super::NO_ROOM_FOR_THE_CHECK.with(|flag| flag.set(false));
        let status = update_status(&home, None);
        let held = known_releases(&home);
        std::fs::remove_dir_all(&home).unwrap();
        assert!(!checking.load(Ordering::SeqCst), "the control failed: a check that never started is still marked as running");
        assert!(
            status["check_failed"].as_str().is_some_and(|said| said.contains("did not start")) && held.check_failures == 1,
            "a release check whose thread could not start left no record, so doctor keeps the last success: {status}"
        );
    }

    #[test]
    fn a_check_that_failed_is_not_recorded_as_a_check_that_found_nothing() {
        let home = home("failed-check");
        let layout = crate::storage::Layout::at(&home);
        let config = crate::config::from_str_for_test("[update]\nmode = \"prompted\"\n");
        let log = super::super::log::DaemonLog::open(&home.join("daemon.log"), false).unwrap();
        let asking = Asking { location: Some("https://fixture.invalid".into()), source: unreachable };
        let checking = Arc::new(AtomicBool::new(false));
        let epoch = 10 * CHECK_EVERY_SECS;
        check_and_act(&home, &layout, Some(&config), epoch, &checking, &asking, &|_| {}, &log);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while checking.load(Ordering::SeqCst) && std::time::Instant::now() < until { std::thread::yield_now(); }
        let held = known_releases(&home);
        assert!(held.checked_at > 0, "the control: the failed check wrote nothing");
        assert!(
            held.checked_at == epoch && held.next_check_at <= epoch + 60 * 60 && held.check_failures == 1,
            "a check that could not reach the release server was recorded as a day's check, so the next one waits a day: checked_at {} at {epoch}",
            held.checked_at
        );
        let status = update_status(&home, None);
        assert!(
            status["check_failed"].as_str().is_some_and(|said| said.contains("did not finish") && said.contains("could not be reached")),
            "a check that could not reach the release location reads as an up-to-date check: {status}"
        );
    }

    #[test]
    fn a_release_check_preserves_the_updaters_concurrent_outcome() {
        let home = home("concurrent-outcome");
        let layout = crate::storage::Layout::at(&home);
        let config = crate::config::from_str_for_test("[update]\nmode = \"prompted\"\n");
        let log = super::super::log::DaemonLog::open(&home.join("daemon.log"), false).unwrap();
        let asking = Asking { location: Some("https://fixture.invalid".into()), source: outcome_during_fetch };
        let checking = Arc::new(AtomicBool::new(false));
        let mut lost = Vec::new();
        for iteration in 0..32 {
            let said = format!("installed during check {iteration}");
            *FETCH.lock().unwrap() = Some(OutcomeDuringFetch { home: home.clone(), said: said.clone() });
            let epoch = (iteration + 1) * CHECK_EVERY_SECS;
            check_and_act(&home, &layout, Some(&config), epoch, &checking, &asking, &|_| {}, &log);
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while checking.load(Ordering::SeqCst) && std::time::Instant::now() < until { std::thread::yield_now(); }
            assert!(!checking.load(Ordering::SeqCst), "the release check did not finish");
            let held = known_releases(&home);
            assert_eq!(held.checked_at, epoch, "the check did not write its result");
            assert_eq!(held.latest.as_deref(), Some(newer_than_this().as_str()));
            if held.outcome.as_deref() != Some(&said) || !held.installed || held.outcome_at == 0 { lost.push(iteration); }
        }
        std::fs::remove_dir_all(home).unwrap();
        eprintln!("32 controlled release-check/updater overlaps; lost outcomes: {}", lost.len());
        assert!(lost.is_empty(), "release checks erased completed updater outcomes in iterations {lost:?}");
    }

    #[test]
    fn only_the_three_modes_are_read_and_an_unanswered_one_is_none() {
        let config = |text: &str| crate::config::from_str_for_test(text);
        assert_eq!(update_mode(Some(&config("[update]\nmode = \"automatic\"\n"))), Some(Mode::Automatic));
        assert_eq!(update_mode(Some(&config("[update]\nmode = \"prompted\"\n"))), Some(Mode::Prompted));
        assert_eq!(update_mode(Some(&config("[update]\nmode = \"off\"\n"))), Some(Mode::Off));
        assert_eq!(update_mode(Some(&config(""))), None);
        assert_eq!(update_mode(None), None);
    }

    #[test]
    fn a_known_release_counts_only_when_it_is_newer_than_this_one() {
        let mut held = Known { latest: Some(newer_than_this()), ..Known::default() };
        assert_eq!(newer_release_known(&held).as_deref(), Some(newer_than_this().as_str()));
        held.latest = Some(crate::cli::version_cmd::version().into());
        assert_eq!(newer_release_known(&held), None);
        held.latest = None;
        assert_eq!(newer_release_known(&held), None);
    }

    #[test]
    fn what_is_known_survives_a_restart_and_a_damaged_file_reads_as_nothing_known() {
        let home = home("known");
        let held = Known { checked_at: 7, latest: Some("1.2.3".into()), told: Some("1.2.3".into()), outcome: Some("installed".into()), installed: true, outcome_at: 9, ..Known::default() };
        keep(&home, &held).unwrap();
        assert_eq!(known_releases(&home), held);
        std::fs::write(known_file(&home), b"{not json").unwrap();
        assert_eq!(known_releases(&home), Known::default());
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn the_update_log_is_cut_at_the_size_the_operator_set() {
        let cut_at = |tag: &str, daemon_log: &str| {
            let home = home(tag);
            std::fs::write(home.join("config.toml"), daemon_log).unwrap();
            std::fs::write(home.join("update.log"), vec![b'x'; 3 * 512 * 1024]).unwrap();
            let _ = launch_updater(&home, &crate::storage::Layout::at(home.clone()));
            let cut = home.join("update.log.1").exists();
            std::fs::remove_dir_all(home).unwrap();
            cut
        };
        assert!(!cut_at("log-default", ""), "the control failed: a 1.5 MB update log was cut under the 10 MB default");
        assert!(cut_at("log-one", "[daemon_log]\nmax_size_mb = 1\n"), "daemon_log.max_size_mb = 1 was set and a 1.5 MB update.log was not cut");
    }

    #[test]
    fn an_updater_that_exits_without_saying_what_it_did_is_shown_in_the_update_status() {
        let home = home("exits-unsaid");
        let layout = crate::storage::Layout::at(home.clone());
        launch_updater(&home, &layout).expect("the control failed: the updater did not start");
        let gives_up_at = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let shown = loop {
            let status = update_status(&home, None);
            if status["outcome"].is_string() || std::time::Instant::now() >= gives_up_at {
                break status;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        std::fs::remove_dir_all(home).unwrap();
        assert!(shown["outcome"].as_str().is_some_and(|said| said.contains("update.log")), "an updater that exited without recording anything left the update status saying nothing: {shown}");
        assert_eq!(shown["installed"], false, "an updater that said nothing is shown as having installed: {shown}");
    }

    #[test]
    fn an_updater_that_has_exited_is_not_left_a_zombie_under_the_daemon() {
        let home = home("reaped");
        let layout = crate::storage::Layout::at(home.clone());
        let pid = launch_updater_and_reap(&home, &layout).expect("the control failed: the updater did not start");
        let gives_up_at = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let unreaped = |pid: u32| {
            std::fs::read_to_string(format!("/proc/{pid}/stat")).ok().and_then(|stat| {
                let fields: Vec<String> = stat.rsplit_once(')')?.1.split_whitespace().map(str::to_string).collect();
                Some(fields.first()? == "Z" && fields.get(1)?.parse::<u32>().ok()? == std::process::id())
            }).unwrap_or(false)
        };
        let gone = loop {
            let exists = std::path::Path::new(&format!("/proc/{pid}")).exists();
            let outcome = update_status(&home, None)["outcome"].is_string();
            if (outcome && !unreaped(pid)) || !exists || std::time::Instant::now() >= gives_up_at {
                break !unreaped(pid);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        std::fs::remove_dir_all(home).unwrap();
        assert!(gone, "the updater {pid} exited and is still a zombie under the daemon: nothing waited on it");
    }

    #[test]
    fn install_now_refuses_when_nothing_newer_is_known() {
        let home = home("nothing");
        let layout = crate::storage::Layout::at(home.clone());
        let refused = install_now(&home, &layout, 100).unwrap_err();
        assert!(refused.contains("No newer release is known"), "{refused}");
        std::fs::remove_dir_all(home).unwrap();
    }
}

fn a_check_is_due(previous: i64, epoch: i64) -> bool { epoch < previous || epoch.saturating_sub(previous) >= CHECK_EVERY_SECS }
#[cfg(test)]
mod durable_values {
 use super::*;
 #[test]
 fn a_clock_step_back_does_not_postpone_release_checks_or_install_retries() {
  let home = tests::home("release-clock");
  keep(&home, &Known { checked_at: 100_000, started_at: 100_000, ..Known::default() }).unwrap();
  let reopened = known_releases(&home);
  assert!(a_check_is_due(reopened.checked_at, 90_000), "the last check from before a clock rollback suppressed release checks");
  assert!(a_check_is_due(reopened.started_at, 90_000), "the old install attempt suppressed a retry");
  std::fs::remove_dir_all(home).unwrap();
 }
}

#[cfg(test)]
mod regular_file_gate {
    use super::*;
    use crate::storage::atomic::regular_file_tests::{check, relocated};

    #[test]
    fn release_check_state_refuses_a_fifo() {
        check(b"{}", |path| {
            let home = path.parent().unwrap();
            relocated(path, &known_file(home), || checked_releases(home).map(|_| ()))
        });
    }

}

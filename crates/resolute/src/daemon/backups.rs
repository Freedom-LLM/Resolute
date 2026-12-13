use std::path::Path;
use serde_json::{Value, json};
use crate::backup::{BackupPlan, BackupResult};

pub fn backup_plan_from_config(config: &crate::config::Config) -> Result<BackupPlan, String> {
    let text = |key: &str| config.get(key).and_then(|e| e.node.as_str()).map(str::to_string);
    let integer = |key: &str| config.get(key).and_then(|e| e.node.as_integer());
    let enabled = config.get("backup.enabled").and_then(|e| e.node.as_bool()).unwrap_or(false);
    let days = config.get("backup.days").and_then(|e| e.node.as_array()).unwrap_or(&[]).iter().map(|n| n.as_str().map(str::to_string).ok_or_else(|| "Backup days must be strings.".to_string())).collect::<Result<Vec<_>, _>>()?;
    let plan = BackupPlan { enabled, time: text("backup.time").unwrap_or_else(|| "03:00".into()), days, keep: usize::try_from(integer("backup.keep").unwrap_or(7)).map_err(|_| "Backup keep must be positive.".to_string())?, folder: text("backup.folder").map(|p| crate::config::load::expand_home(&p)).unwrap_or_default(), max_size: integer("backup.max_size").filter(|n| *n != 0).map(|n| u64::try_from(n).map_err(|_| "Backup size cap must be positive.".to_string())).transpose()? };
    crate::backup::validate_backup_plan(&plan)?;
    Ok(plan)
}
pub const NO_BACKUP_FOLDER: &str = "No backup folder is set: `backup.folder` in your config.toml is empty. Set it to an absolute folder outside the data root, then run `resolute backup enable` with the user password; the dashboard's Backups page sets both.";
pub fn the_backup_folder_in_use(plan: &BackupPlan) -> Result<&Path, String> {
    if plan.folder.as_os_str().is_empty() {
        return Err(NO_BACKUP_FOLDER.to_string());
    }
    match std::fs::metadata(&plan.folder) {
        Ok(found) if found.is_dir() => Ok(&plan.folder),
        Ok(_) => Err(format!("The backup folder {} is not a folder. Set `backup.folder` in your config.toml to a folder and run `resolute backup enable`.", plan.folder.display())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Err(format!("The backup folder {} does not exist. Create it, or mount the drive it is on, or set `backup.folder` in your config.toml to one that exists and run `resolute backup enable`.", plan.folder.display())),
        Err(err) => Err(format!("The backup folder {} cannot be read ({err}). Give this account access to it and the folders above it, then try again.", plan.folder.display())),
    }
}
pub fn backup_drive_free(folder: &Path) -> Result<u64, String> {
    use std::os::unix::ffi::OsStrExt;
    if folder.as_os_str().is_empty() {
        return Err(NO_BACKUP_FOLDER.to_string());
    }
    let path = std::ffi::CString::new(folder.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: path is a live NUL-terminated string and stat points to writable storage.
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(format!("The backup folder {} cannot be used ({}). Create it, or mount the drive it is on, or set `backup.folder` in your config.toml to one that exists and run `resolute backup enable`.", folder.display(), std::io::Error::last_os_error()));
    }
    // SAFETY: statvfs returned success and initialized stat.
    let stat = unsafe { stat.assume_init() };
    Ok(stat.f_bavail.saturating_mul(stat.f_frsize))
}
fn backup_keep_notice(home: &Path, result: &BackupResult, epoch: i64) -> Result<(), String> {
    let previous = match crate::storage::atomic::read_regular(home.join("backup-status.json")) {
        Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) { Ok(previous) => previous, Err(_) => Value::Null },
        Err(_) => Value::Null,
    };
    let last_copy = match &result.snapshot {
        Some(snapshot) => json!({"snapshot": snapshot, "at": epoch}),
        None if previous["last_copy"].is_object() => previous["last_copy"].clone(),
        None => match (previous["snapshot"].as_str(), previous["at"].as_i64()) {
            (Some(snapshot), Some(at)) => json!({"snapshot": snapshot, "at": at}),
            _ => Value::Null,
        },
    };
    let body = json!({"at": epoch, "snapshot": result.snapshot, "new_bytes": result.new_bytes, "notice": result.notice, "last_copy": last_copy});
    crate::storage::atomic::write_replace(&home.join("backup-status.json"), body.to_string().as_bytes(), crate::storage::perms::Policy::configured_for_operator(), crate::storage::perms::Class::Data).map_err(|e| e.to_string())
}
pub fn run_operator_backup(home: &Path, plan: &BackupPlan, epoch: i64, free: u64) -> Result<BackupResult, String> {
    let another_was_running = crate::backup::backup_in_progress(&plan.folder).is_some_and(|(_, running)| running);
    let mut result = match crate::backup::create_backup_snapshot(home, plan, epoch, free) {
        Ok(result) => result,
        Err(why) if another_was_running => return Err(why),
        Err(why) => {
            let failed = BackupResult { snapshot: None, new_bytes: 0, notice: Some(format!("Backup failed: {why}")) };
            return Err(match backup_keep_notice(home, &failed, epoch) {
                Ok(()) => why,
                Err(unrecorded) => format!("{why}; the failure could not be recorded either ({unrecorded}), so the page still shows the previous backup"),
            });
        }
    };
    if let Err(why) = backup_keep_notice(home, &result, epoch) {
        let outcome = if result.snapshot.is_some() { "The backup was made" } else { "The backup was skipped" };
        let saved = format!("{outcome}, and its status could not be recorded ({why}), so the page may show the previous one.");
        result.notice = Some(match result.notice.take() {
            Some(earlier) => format!("{earlier} {saved}"),
            None => saved,
        });
    }
    Ok(result)
}
pub fn operator_backup_status(home: &Path, config: Option<&crate::config::Config>) -> Result<Value, String> {
    let epoch = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|error| error.to_string())?.as_secs();
    operator_backup_status_at(home, config, i64::try_from(epoch).map_err(|error| error.to_string())?)
}

fn operator_backup_status_at(home: &Path, config: Option<&crate::config::Config>, epoch: i64) -> Result<Value, String> {
    let mut status = match crate::storage::atomic::read_regular(home.join("backup-status.json")) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes).map_err(|e| e.to_string())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(e.to_string()),
    };
    let enabled = config.and_then(|c| c.get("backup.enabled")).and_then(|e| e.node.as_bool()).unwrap_or(false);
    status["enabled"] = json!(enabled);
    status["space_used"] = Value::Null;
    status["snapshots"] = Value::Null;
    status["inventory_known"] = json!(false);
    if !status["last_copy"].is_object() {
        status["last_copy"] = match (status["snapshot"].as_str(), status["at"].as_i64()) {
            (Some(snapshot), Some(at)) => json!({"snapshot": snapshot, "at": at}),
            _ => Value::Null,
        };
    }
    status["overdue"] = json!(false);
    status["due_at"] = Value::Null;
    if let Some(config) = config {
        match backup_plan_from_config(config) {
            Ok(plan) if plan.folder.is_dir() => {
                status["space_used"] = json!(crate::backup::backup_space_used(&plan.folder)?);
                status["snapshots"] = json!(crate::backup::list_backup_snapshots(&plan.folder)?);
                status["inventory_known"] = json!(true);
                status["inventory_notice"] = Value::Null;

                let mut progress = crate::backup::backup_in_progress(&plan.folder);
                let mut copying = progress.is_some_and(|(_, running)| running);
                let mut history_checked = true;
                if !copying {
                    match crate::backup::latest_backup_copy(home, &plan.folder) {
                        Ok(copy) => status["last_copy"] = copy.map(|(snapshot, at)| json!({"snapshot": snapshot, "at": at})).unwrap_or(Value::Null),
                        Err(why) => {
                            progress = crate::backup::backup_in_progress(&plan.folder);
                            copying = progress.is_some_and(|(_, running)| running);
                            if !copying {
                                history_checked = false;
                                let old = status["notice"].as_str().unwrap_or_default();
                                status["notice"] = json!([old.to_string(), format!("Backup history could not be verified ({why}), so its age is unknown.")].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" "));
                            }
                        }
                    }
                }
                if let Some(slot) = crate::backup::most_recent_backup_slot(&plan, epoch) {
                    status["due_at"] = json!(slot);
                    status["overdue"] = if !history_checked || (copying && status["last_copy"].is_null()) { Value::Null } else if status["last_copy"].is_null() { json!(true) } else { status["last_copy"]["at"].as_i64().map(|at| json!(at < slot)).unwrap_or(Value::Null) };
                    if status["overdue"] == true {
                        let old = status["notice"].as_str().unwrap_or_default();
                        status["notice"] = json!([old, "Overdue: no successful copy is recorded for the latest scheduled slot."].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" "));
                    }
                }
                match progress {
                    Some((started, true)) => status["running_since"] = json!(started),
                    Some((started, false)) => status["unfinished_since"] = json!(started),
                    None => {}
                }
            }
            Ok(plan) => {
                unknown_inventory(&mut status, "The backup folder cannot be checked. The operator can reconnect it or choose a reachable backup folder.");
                if let Some(slot) = crate::backup::most_recent_backup_slot(&plan, epoch) {
                    status["due_at"] = json!(slot);
                    status["overdue"] = Value::Null;
                    let old = status["notice"].as_str().unwrap_or_default();
                    status["notice"] = json!([old, "The backup folder cannot be checked, so the latest copy and its age are unknown."].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" "));
                }
            }
            Err(why) if enabled => return Err(why),
            Err(why) => unknown_inventory(&mut status, &format!("Backup inventory unknown: {why}. The operator can correct backup settings.")),
        }
    }
    if status["inventory_known"] == false && status["inventory_notice"].is_null() { unknown_inventory(&mut status, "Backup inventory unknown. The operator can configure or reconnect the backup folder."); }
    Ok(status)
}
pub fn configure_operator_backup(home: &Path, plan: &BackupPlan, password: &str, from: &str) -> Result<(), String> {
    keep_operator_backup(home, prepare_operator_backup(home, plan, password, from)?)
}

pub struct PreparedBackup {
    settings: Vec<(&'static str, crate::config::edit::Setting)>,
}

pub fn keep_operator_backup(home: &Path, prepared: PreparedBackup) -> Result<(), String> {
    crate::config::edit::set_many(&crate::storage::Layout::at(home).config(), prepared.settings).map_err(|e| e.to_string())
}

pub fn prepare_operator_backup(home: &Path, plan: &BackupPlan, password: &str, from: &str) -> Result<PreparedBackup, String> {
    crate::backup::validate_backup_plan(plan)?;
    crate::daemon::credentials::check_sign_in_password(home, password, from)?;
    crate::storage::atomic::refuse_linked_configuration(&crate::storage::Layout::at(home).config()).map_err(|error| error.to_string())?;
    if plan.enabled { crate::backup::initialize_backup_folder(home, &plan.folder, password, from)?; }
    use crate::config::edit::Setting;
    let keep = i64::try_from(plan.keep).map_err(|_| "Backup keep is too large.".to_string())?;
    let folder = plan.folder.to_str().ok_or_else(|| "The configured backup folder must be UTF-8.".to_string())?.to_string();
    let max_size = i64::try_from(plan.max_size.unwrap_or(0)).map_err(|_| "Backup size cap is too large.".to_string())?;
    Ok(PreparedBackup {
        settings: vec![
            ("backup.enabled", Setting::Bool(plan.enabled)),
            ("backup.time", Setting::Str(plan.time.clone())),
            ("backup.days", Setting::StrArray(plan.days.clone())),
            ("backup.keep", Setting::Int(keep)),
            ("backup.folder", Setting::Str(folder)),
            ("backup.max_size", Setting::Int(max_size)),
        ],
    })
}
pub fn sweep_operator_backup(home: &Path, config: Option<&crate::config::Config>, epoch: i64, last_minute: &mut Option<i64>, tell: &dyn Fn(&Value)) -> Result<Option<String>, String> {
    let Some(config) = config else { return Ok(None); };
    if config.get("backup.enabled").and_then(|e| e.node.as_bool()) != Some(true) { return Ok(None); }
    let plan = backup_plan_from_config(config)?;
    let Some(slot) = crate::backup::backup_schedule_slot(&plan, epoch) else { return Ok(None); };
    let today = epoch.div_euclid(86400);
    if last_minute.is_some_and(|minute| minute.div_euclid(1440) == today) { return Ok(None); }
    let previous = crate::storage::atomic::read_regular(home.join("backup-status.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|status| status["at"].as_i64());
    let saved = crate::backup::latest_backup_time(home, &plan.folder).ok().flatten();
    if previous.into_iter().chain(saved).any(|at| at.div_euclid(86400) == today && at >= slot) { *last_minute = Some(epoch.div_euclid(60)); return Ok(None); }
    *last_minute = Some(epoch.div_euclid(60));
    let made = backup_drive_free(&plan.folder).and_then(|free| {
        let mut result = crate::backup::create_backup_snapshot(home, &plan, epoch, free)?;
        if epoch.div_euclid(60) > slot.div_euclid(60) {
            let outcome = if result.snapshot.is_some() { "was saved" } else { "was attempted and skipped" };
            let caught = format!("The scheduled backup minute was missed; today's {} UTC backup {outcome} during catch-up.", plan.time);
            result.notice = Some(match result.notice.take() { Some(earlier) => format!("{earlier} {caught}"), None => caught });
        }
        if let Err(why) = backup_keep_notice(home, &result, epoch) {
            let notice = format!("The backup finished, and its status could not be recorded ({why}), so the page may show the previous one.");
            result.notice = Some(match result.notice.take() { Some(earlier) => format!("{earlier} {notice}"), None => notice });
        }
        Ok(result)
    });
    if let Err(why) = &made {
        let failed = BackupResult { snapshot: None, new_bytes: 0, notice: Some(format!("Backup failed: {why}")) };
        if let Err(unrecorded) = backup_keep_notice(home, &failed, epoch) {
            return Err(format!("{why}; the failure could not be recorded either ({unrecorded}), so the page still shows the previous backup"));
        }
    }
    tell(&operator_backup_status(home, Some(config))?);
    made.map(|result| result.notice)
}

fn days_handled() -> &'static std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, i64>> {
    static HANDLED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, i64>>> = std::sync::OnceLock::new();
    HANDLED.get_or_init(Default::default)
}

pub fn begin_operator_backup_tick(home: &Path, config: Option<&crate::config::Config>, epoch: i64, running: &std::sync::Arc<std::sync::atomic::AtomicBool>, pages: Option<std::sync::Arc<super::browser::Access>>, log: std::sync::Arc<super::log::DaemonLog>) -> Result<(), String> {
    let Some(config) = config else { return Ok(()); };
    if config.get("backup.enabled").and_then(|e| e.node.as_bool()) != Some(true) { return Ok(()); }
    let plan = backup_plan_from_config(config)?;
    if crate::backup::backup_schedule_slot(&plan, epoch).is_none() || running.swap(true, std::sync::atomic::Ordering::SeqCst) { return Ok(()); }
    let (home, config, flag) = (home.to_path_buf(), config.clone(), running.clone());
    let spawn = std::thread::Builder::new().name("data-backup".into()).spawn(move || {
        let tell = |status: &Value| {
            if let Some(pages) = &pages { pages.tell_every_page(&super::protocol::ServerMessage::BackupNotice { status: status.clone() }); }
        };
        let mut last_minute = days_handled().lock().unwrap_or_else(|held| held.into_inner()).get(&home).copied();
        let swept = sweep_operator_backup(&home, Some(&config), epoch, &mut last_minute, &tell);
        if let Some(minute) = last_minute {
            days_handled().lock().unwrap_or_else(|held| held.into_inner()).insert(home.clone(), minute);
        }
        match swept {
            Err(why) => log.error(&format!("backup: {why}")),
            Ok(Some(notice)) => log.write(&format!("backup: {notice}")),
            Ok(None) => {}
        }
        flag.store(false, std::sync::atomic::Ordering::SeqCst);
    });
    if let Err(why) = spawn { running.store(false, std::sync::atomic::Ordering::SeqCst); return Err(format!("The backup worker could not start: {why}")); }
    Ok(())
}

#[cfg(test)]
mod a_plan_the_configuration_takes {
    #[test]
    fn a_failed_attempt_does_not_hide_an_older_copy_or_its_missed_schedule() {
        let root = crate::storage::scratch::root().join(format!("backup-copy-age-{}", crate::session::live::new_id()));
        let home = root.join("home");
        let folder = root.join("copies");
        std::fs::create_dir_all(&home).unwrap();
        let config = |enabled, days: &str| crate::config::from_str_for_test(&format!("[backup]\nenabled = {enabled}\ntime = \"00:00\"\ndays = {days}\nfolder = \"{}\"\n", folder.display()));
        let scheduled = config(true, "[\"every\"]");
        std::fs::write(home.join("config.toml"), "workspace = \"/work\"\n").unwrap();
        let password = "a long backup password";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        crate::backup::initialize_backup_folder(&home, &folder, password, "operator").unwrap();
        let epoch = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        let old = epoch - 8 * 86400;
        let plan = super::backup_plan_from_config(&scheduled).unwrap();
        let made = super::run_operator_backup(&home, &plan, old, u64::MAX).unwrap().snapshot.unwrap();
        super::backup_keep_notice(&home, &crate::backup::BackupResult { snapshot: None, new_bytes: 0, notice: Some("Backup failed: storage unavailable.".into()) }, epoch).unwrap();
        let lock_path = folder.join(crate::storage::lock::lock_name_of(""));
        std::fs::write(&lock_path, epoch.to_string()).unwrap();
        let held = std::fs::OpenOptions::new().read(true).write(true).open(&lock_path).unwrap();
        held.lock().unwrap();
        let running = super::operator_backup_status_at(&home, Some(&scheduled), epoch);
        held.unlock().unwrap();
        let stale = super::operator_backup_status_at(&home, Some(&scheduled), epoch).unwrap();
        let stopped = super::operator_backup_status_at(&home, Some(&config(false, "[\"every\"]")), epoch).unwrap();
        let unscheduled = super::operator_backup_status_at(&home, Some(&config(true, "[]")), epoch).unwrap();
        let fresh = super::run_operator_backup(&home, &plan, epoch, u64::MAX).unwrap().snapshot.unwrap();
        let current = super::operator_backup_status_at(&home, Some(&scheduled), epoch).unwrap();
        use std::os::unix::fs::PermissionsExt;
        let key = home.join(crate::backup::BACKUP_MACHINE_KEY);
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644)).unwrap();
        let unread_history = super::operator_backup_status_at(&home, Some(&scheduled), epoch);
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        let running = running.expect("the status stops reporting while a backup holds its folder lock");
        assert_eq!(running["running_since"], epoch);
        assert_eq!(running["last_copy"]["snapshot"], made);
        assert_eq!(stale["last_copy"]["snapshot"], made, "the last attempt hid the last successful copy: {stale}");
        assert_eq!(stale["last_copy"]["at"], old, "the last attempt became the last copy's time: {stale}");
        assert_eq!(stale["overdue"], true, "a scheduled slot with no later copy was not said overdue: {stale}");
        assert!(stale["notice"].as_str().unwrap().contains("Backup failed") && stale["notice"].as_str().unwrap().contains("Overdue"));
        assert_eq!(stopped["overdue"], false);
        assert_eq!(unscheduled["overdue"], false);
        assert_eq!(current["overdue"], false);
        assert_eq!(current["last_copy"]["snapshot"], fresh);
        let unread_history = unread_history.expect("an unreadable copy history prevents the operator from reading or correcting backup settings");
        assert!(unread_history["overdue"].is_null(), "unreadable history was called current or overdue: {unread_history}");
        assert!(unread_history["notice"].as_str().unwrap().contains("history"));
    }

    #[test]
    fn a_backup_time_the_configuration_loads_is_refused_by_the_plan() {
        let home = crate::storage::scratch::root().join(format!("backup-plan-loads-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("config.toml"), "[backup]\nenabled = true\ntime = \"25:99\"\ndays = [\"every\"]\nfolder = \"/nowhere/backups\"\n").unwrap();
        let loaded = crate::config::load_for_the_daemon(&home);
        std::fs::remove_dir_all(&home).unwrap();
        let config = loaded.expect("the configuration with a backup time out of range did not load");
        let refused = super::backup_plan_from_config(&config).expect_err("the plan took a backup time out of range");
        assert!(refused.contains("HH:MM"), "{refused}");
    }
}

#[cfg(test)]
mod linked_configuration_rows {
    #[test]
    fn link_refusal_precedes_backup_initialization() {
        let root = crate::storage::scratch::root().join(format!("backup-{}", std::process::id()));
        let home = root.join("home");
        let folder = root.join("backup");
        std::fs::create_dir_all(&home).unwrap();
        let password = "a long backup password";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        let before = std::fs::read_dir(&home).unwrap().map(|e| e.unwrap().file_name()).filter(|name| name.to_string_lossy().starts_with("backup-")).collect::<std::collections::BTreeSet<_>>();
        let target = root.join("missing-target");
        std::os::unix::fs::symlink(&target, home.join("config.toml")).unwrap();
        let plan = crate::backup::BackupPlan { enabled: true, time: "03:00".into(), days: vec![], keep: 7, folder: folder.clone(), max_size: None };
        let result = super::configure_operator_backup(&home, &plan, password, "a linked config row");
        let created = folder.exists();
        let after = std::fs::read_dir(&home).unwrap().map(|e| e.unwrap().file_name()).filter(|name| name.to_string_lossy().starts_with("backup-")).collect::<std::collections::BTreeSet<_>>();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(result.unwrap_err().contains("operator must edit its target directly"));
        assert!(!created, "a refused config write initialized the backup folder");
        assert_eq!(before, after, "a refused config write registered backup state");
    }
}

#[cfg(test)]
mod regular_file_gate {
    use super::*;
    use crate::storage::atomic::regular_file_tests::{check, relocated};

    #[test]
    fn backup_status_refuses_a_fifo() {
        check(b"{}", |path| {
            let home = path.parent().unwrap();
            relocated(path, &home.join("backup-status.json"), || operator_backup_status_at(home, None, 0).map(|status| assert_eq!(status["enabled"], false)))
        });
    }

}

#[cfg(test)]
mod inventory_coverage_tests {
    #[test]
    fn a_missing_backup_folder_is_unknown_and_a_checked_empty_folder_is_zero() {
        let root = crate::storage::scratch::root().join(format!("backup-inventory-{}",crate::session::live::new_id()));
        let folder = root.join("copies");
        std::fs::create_dir_all(&root).unwrap();
        let config = crate::config::from_str_for_test(&format!("[backup]\nenabled = false\nfolder = \"{}\"\n",folder.display()));
        let missing = super::operator_backup_status_at(&root,Some(&config),0).unwrap();
        std::fs::create_dir(&folder).unwrap();
        let incomplete = super::operator_backup_status_at(&root,Some(&config),0);
        std::fs::create_dir(folder.join("chunks")).unwrap();
        std::fs::create_dir(folder.join("snapshots")).unwrap();
        let empty = super::operator_backup_status_at(&root,Some(&config),0).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(missing["space_used"].is_null());
        assert!(missing["snapshots"].is_null());
        assert_eq!(missing["inventory_known"], false);
        assert!(incomplete.is_err(), "an incomplete backup layout was reported as a measured empty inventory: {incomplete:?}");
        assert_eq!(empty["inventory_known"], true);
        assert_eq!(empty["space_used"],0);
        assert_eq!(empty["snapshots"],serde_json::json!([]));
    }

    #[test]
    fn an_unread_inventory_preserves_known_history_and_names_the_missing_part() {
        let mut status = serde_json::json!({"snapshot":"kept","space_used":9,"snapshots":["kept"]});
        super::unknown_inventory(&mut status, "The operator can reconnect the backup folder.");
        assert!(status["space_used"].is_null());
        assert!(status["snapshots"].is_null());
        assert_eq!(status["snapshot"], "kept");
        assert_eq!(status["inventory_known"], false);
        assert!(status["notice"].as_str().unwrap().contains("reconnect"));
    }
}

fn unknown_inventory(status: &mut Value, why: &str) {
    status["space_used"] = Value::Null;
    status["snapshots"] = Value::Null;
    status["inventory_known"] = Value::Bool(false);
    status["inventory_notice"] = Value::from(why);
    let kept = status["notice"].as_str().filter(|kept| !kept.is_empty() && !kept.contains(why)).map(str::to_string);
    status["notice"] = Value::from(kept.map_or_else(|| why.to_string(), |kept| format!("{kept} {why}")));
}

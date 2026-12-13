use crate::cli::Exit;
use crate::storage::Layout;
use crate::storage::archive;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[cfg(test)]
std::thread_local! {
    static BEFORE_THE_RESTORE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

fn checkpoint_refusal(why: &str) -> String {
    let remedy = if why.ends_with("database checkpoint is busy; committed pages remain in its journal") {
        "The operator waits for the writing transaction to finish, then retries the export."
    } else {
        "The operator must preserve the named database and its journal, then review the diagnostic for an access or database repair. Restore access if denied; repair or restore a damaged database from a trusted backup. If the cause is unclear, report the diagnostic to the Resolute maintainer. Do not delete the journal."
    };
    format!("Export refused: {why}. No archive was created. {remedy}")
}
struct ExportPart {
    path: PathBuf,
}

impl ExportPart {
    fn create(target: &Path) -> std::io::Result<(Self, std::fs::File)> {
        use std::os::unix::fs::OpenOptionsExt;
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let name = target.file_name().ok_or_else(|| std::io::Error::other("the export destination has no file name"))?;
        reap_export_parts(target)?;
        for _ in 0..128 {
            let mut part = std::ffi::OsString::from(".");
            part.push(name);
            part.push(format!(".part-{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
            let path = target.with_file_name(part);
            match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path) {
                Ok(file) => return Ok((Self { path }, file)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(std::io::Error::other("no unused sibling part name was available"))
    }

    fn publish(&self, target: &Path, home: &Path) -> std::io::Result<()> {
        self.publish_with(target, home, &rename_export_noreplace)
    }

    fn publish_with(&self, target: &Path, home: &Path, publication: &dyn Fn(&Path, &Path) -> std::io::Result<()>) -> std::io::Result<()> {
        std::fs::File::open(&self.path)?.sync_all()?;
        match publication(&self.path, target) {
            Ok(()) => Ok(()),
            Err(error) if matches!(error.raw_os_error(), Some(libc::ENOSYS) | Some(libc::EINVAL) | Some(libc::EOPNOTSUPP) | Some(libc::EPERM)) => {
                use std::os::unix::ffi::OsStrExt;
                let parent = target.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
                let destination = std::fs::canonicalize(parent)?.join(target.file_name().ok_or_else(|| std::io::Error::other("the export destination has no file name"))?);
                let key = crate::events::log::sha256_hex(destination.as_os_str().as_bytes());
                let guard = crate::storage::lock::exclusive(&home.join("export-locks").join(key));
                if !guard.was_taken() {
                    return Err(std::io::Error::new(guard.refused_kind(), "the export destination could not be locked"));
                }
                match std::fs::symlink_metadata(target) {
                    Ok(_) => Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "the export destination appeared before publication")),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => std::fs::rename(&self.path, target),
                    Err(error) => Err(error),
                }
            }
            Err(error) => Err(error),
        }
    }
}

fn rename_export_noreplace(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let from = std::ffi::CString::new(from.as_os_str().as_bytes()).map_err(|_| std::io::Error::other("the export part path contains a NUL byte"))?;
    let to = std::ffi::CString::new(to.as_os_str().as_bytes()).map_err(|_| std::io::Error::other("the export destination contains a NUL byte"))?;
    // SAFETY: both paths are live NUL-terminated strings and the call retains neither pointer.
    let result = unsafe { libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, from.as_ptr(), libc::AT_FDCWD, to.as_ptr(), libc::RENAME_NOREPLACE) };
    if result == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

fn reap_export_parts(target: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let parent = target.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut prefix = std::ffi::OsString::from(".");
    prefix.push(target.file_name().ok_or_else(|| std::io::Error::other("the export destination has no file name"))?);
    prefix.push(".part-");
    let entries = match std::fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(rest) = name.as_bytes().strip_prefix(prefix.as_bytes()).and_then(|rest| std::str::from_utf8(rest).ok()) else { continue; };
        let Some((pid, sequence)) = rest.split_once('-') else { continue; };
        let (Ok(pid), Ok(_)) = (pid.parse::<u32>(), sequence.parse::<u64>()) else { continue; };
        if pid != std::process::id() && !Path::new(&format!("/proc/{pid}")).exists() {
            match std::fs::remove_file(entry.path()) {
                Ok(()) => {},
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
                Err(error) => return Err(error),
            }
        }
    }
    Ok(())
}

impl Drop for ExportPart {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_file(&self.path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("Cannot remove incomplete export {}: {error}", self.path.display());
        }
    }
}

pub fn backup_status_said(status: &serde_json::Value) -> String {
    let mut lines = vec![match status["enabled"].as_bool() {
        Some(true) => "Backups: on.".to_string(),
        _ => "Backups: off.".to_string(),
    }];
    match status["snapshot"].as_str() {
        Some(snapshot) => lines.push(format!(
            "Last copy: {snapshot}, {} new bytes, at {}.",
            status["new_bytes"].as_u64().map(|bytes| bytes.to_string()).unwrap_or_else(|| "unknown".into()),
            status["at"].as_i64().map(crate::events::clock::iso8601).unwrap_or_else(|| "an unknown time".into())
        )),
        None => match status["snapshots"].as_array().and_then(|kept| kept.last()).and_then(serde_json::Value::as_str) {
            Some(newest) => lines.push(format!(
                "The last run, at {}, made no copy; the newest copy kept is {newest}.",
                status["at"].as_i64().map(crate::events::clock::iso8601).unwrap_or_else(|| "an unknown time".into())
            )),
            None if status["snapshots"].is_array() => lines.push("No copy has been made yet.".to_string()),
            None => lines.push("Backup inventory unknown; the folder could not be checked.".to_string()),
        },
    }
    if let Some(started) = status["running_since"].as_i64() {
        lines.push(format!("A backup started at {} is being made now.", crate::events::clock::iso8601(started)));
    }
    if let Some(started) = status["unfinished_since"].as_i64() {
        lines.push(format!("The backup started at {} was stopped before it finished, so it made no copy; the next scheduled backup makes one.", crate::events::clock::iso8601(started)));
    }
    let kept = status["snapshots"].as_array().map(|values| values.len());
    let copies = kept.map(|n| format!("{n} {}",if n == 1 { "copy" } else { "copies" })).unwrap_or_else(|| "unknown copies".into());
    let bytes = status["space_used"].as_u64().map(|n| n.to_string()).unwrap_or_else(|| "unknown".into());
    lines.push(format!("Kept: {copies}, {bytes} bytes in the folder."));
    if let Some(notice) = status["notice"].as_str() {
        lines.push(format!("Notice: {notice}"));
    }
    lines.join("\n")
}

pub const EXPORT_USAGE: &str = "usage: resolute export <file.tar.gz> [--with-secrets]";
pub const IMPORT_USAGE: &str = "usage: resolute import <file.tar.gz> [--into <dir>] [--force]";

fn journal_of(relative: &Path) -> Option<PathBuf> {
    let name = relative.file_name()?.to_string_lossy().into_owned();
    let base = name
        .strip_suffix("-wal")
        .or_else(|| name.strip_suffix("-shm"))?;
    Some(relative.with_file_name(base))
}

struct Running {
    held: Vec<PathBuf>,
    log: Option<PathBuf>,
    archive: crate::backup::ArchiveExclusions,
}

fn running_files(layout: &crate::storage::Layout) -> Running {
    let root = layout.root().to_path_buf();
    let inside = |path: PathBuf| path.strip_prefix(&root).ok().map(Path::to_path_buf);
    let log = inside(layout.daemon_log());
    let mut held: Vec<PathBuf> = [layout.socket(), layout.pid()]
        .into_iter()
        .filter_map(inside)
        .collect();
    if let Some(named) = &log {
        held.push(named.clone());
    }
    Running { held, log, archive:crate::backup::ArchiveExclusions::for_root(layout.root()) }
}

fn secrets_in(layout: &crate::storage::Layout) -> Option<PathBuf> {
    let relative = layout.secrets().strip_prefix(layout.root()).ok()?.to_path_buf();
    let escapes = relative
        .components()
        .any(|part| part == std::path::Component::ParentDir);
    (!escapes).then_some(relative)
}

fn is_excluded(
    relative: &Path,
    secrets: Option<&Path>,
    with_secrets: bool,
    flushed: &[PathBuf],
    running: &Running,
) -> bool {
    let name = relative.to_string_lossy();
    if running.archive.excludes(relative, with_secrets) { return true; }
    if secrets == Some(relative) {
        return !with_secrets;
    }
    if running.held.iter().any(|held| held == relative) {
        return true;
    }
    if let Some(log) = &running.log
        && let Some(rotated) = log.to_str()
        && name.starts_with(&format!("{rotated}."))
    {
        return true;
    }
    if let Some(database) = journal_of(relative)
        && flushed.contains(&database)
    {
        return true;
    }
    name.ends_with(".lock")
}

fn export_has_credential(redactor: &crate::sandbox::redaction::Redactor, text: &str) -> bool {
    if redactor.redact(text).1.count > 0 { return true; }
    std::iter::once(text).chain(text.lines()).any(|candidate| json_line_has_credential(redactor, candidate))
}

fn stores_not_resolved(layout: &Layout, why: &str) -> String {
    let text = crate::storage::atomic::read_regular_text(layout.config()).unwrap_or_default();
    let mut in_stores = false;
    let mut named: Vec<String> = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_stores = line.trim_matches(|c| c == '[' || c == ']').trim() == "stores";
            continue;
        }
        let Some((key, _)) = line.split_once('=') else { continue };
        let key = key.trim().trim_matches('"');
        let full = match (in_stores, key.strip_prefix("stores.")) {
            (true, _) => format!("stores.{key}"),
            (false, Some(_)) => key.to_string(),
            (false, None) => continue,
        };
        if !named.contains(&full) {
            named.push(full);
        }
    }
    let which = match named.is_empty() {
        true => "No `stores.*` setting could be seen in it, so this archive holds the stores under the data root.".to_string(),
        false => format!(
            "It appears to set {}, and where {} cannot be known, so this archive holds the stores under the data root only. Once the configuration reads, copy any store kept outside the data root yourself or export again.",
            named.iter().map(|key| format!("`{key}`")).collect::<Vec<_>>().join(", "),
            if named.len() == 1 { "that store is" } else { "those stores are" }
        ),
    };
    format!("The configuration could not be read ({why}), so stores moved by `stores.*` were not resolved. {which}")
}

pub fn export(args: &[&str], home: PathBuf) -> ExitCode {
    let mut with_secrets = false;
    let mut target: Option<&str> = None;
    for arg in args {
        match *arg {
            "--with-secrets" => with_secrets = true,
            other if other.starts_with("--") => {
                eprintln!("error: unknown flag `{other}`.\n{EXPORT_USAGE}");
                return Exit::General.into();
            }
            other => target = Some(other),
        }
    }
    let Some(target) = target else {
        eprintln!("{EXPORT_USAGE}");
        return Exit::General.into();
    };
    let layout = Layout::at(home);
    if !layout.root().is_dir() {
        eprintln!(
            "There is no data root at {} yet, so there is nothing to export.",
            layout.root().display()
        );
        return Exit::NotFound.into();
    }
    let path = PathBuf::from(target);
    let redactor = if with_secrets {
        None
    } else {
        let cwd = match std::env::current_dir() {
            Ok(cwd) => cwd,
            Err(err) => { eprintln!("Cannot establish the configuration for export redaction: {err}"); return Exit::General.into(); }
        };
        match crate::config::load_for_cwd(&cwd) {
            Ok(config) => Some(crate::sandbox::redaction::from_config(Some(&config))),
            Err(err) => { eprintln!("Cannot establish export redaction: {err}. Fix the configuration before exporting."); return Exit::Config.into(); }
        }
    };
    if path.exists() {
        eprintln!(
            "{} already exists. Refused rather than overwritten: a backup is the \
             thing you cannot get back.",
            path.display()
        );
        return Exit::General.into();
    }
    let mut _reserve_from_the_data_root = None;
    let (roots, unresolved, archive) = match crate::config::load_for_the_daemon(layout.root()) {
        Ok(config) => {
            let resolved = (crate::storage::stores::Roots::resolve(&layout, &config), None, crate::backup::ArchiveExclusions::for_config(&layout, &config));
            if crate::config::held::held_now().is_none() { _reserve_from_the_data_root = Some(crate::config::held::hold_for_this_session(layout.root(), config)); }
            resolved
        }
        Err(err) if !with_secrets => {
            eprintln!("Export refused: the configured private archive files cannot be identified ({err}). Repair the configuration and export again. Manual: Backing up, and moving to another machine.");
            return Exit::Config.into();
        }
        Err(err) => (crate::storage::stores::Roots::under_home(&layout), Some(stores_not_resolved(&layout, err.to_string().trim().trim_start_matches("error: "))), crate::backup::ArchiveExclusions::for_root(layout.root())),
    };
    let flushed = match crate::storage::stores::checkpoint_every_database(&layout, &roots) {
        Ok(flushed) => flushed,
        Err(why) => {
            eprintln!("{}", checkpoint_refusal(&why));
            return Exit::General.into();
        }
    };
    let (part, file) = match ExportPart::create(&path) {
        Ok(created) => created,
        Err(err) => {
            eprintln!("Cannot write {}: {err}", path.display());
            return Exit::General.into();
        }
    };
    let mut running = running_files(&layout);
    running.archive = archive;
    let resolved = layout.root().canonicalize().and_then(|root| part.path.canonicalize().map(|target| (root, target)));
    match resolved {
        Ok((root, target)) => {
            if let Ok(relative) = target.strip_prefix(root) {
                running.held.push(relative.to_path_buf());
            }
        }
        Err(err) => {
            drop(file);
            eprintln!("Cannot resolve the export destination {}: {err}. Nothing was exported.", path.display());
            return Exit::General.into();
        }
    }
    let config_text = match crate::daemon::platform_pairing::config_for_backup(layout.root()) {
        Ok(text) => text,
        Err(why) => { eprintln!("error: {why}. Nothing was exported."); return Exit::General.into(); },
    };
    let (without, lifted) = if with_secrets { (config_text, Vec::new()) } else { config_without_its_credentials(&config_text) };
    let config_name = layout
        .config()
        .strip_prefix(layout.root())
        .map(|p| p.to_path_buf())
        .unwrap_or_default();
    let secrets_name = secrets_in(&layout);
    let secrets_said = layout
        .secrets()
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| crate::config::load::SECRETS_FILE.to_string());
    let lifted_any = !lifted.is_empty();
    let _held_still = match crate::storage::stores::hold_still(&layout, &flushed) {
        Ok(held) => held,
        Err(why) => {
            eprintln!("error: {why}. Nothing was exported.");
            return Exit::General.into();
        }
    };
    let carried = std::cell::Cell::new(0u64);
    let written = match archive::write_dir_checked(
        layout.root(),
        crate::sandbox::disk::ReservedWrites { into: file, at: &layout.sessions(), free_at_start: crate::sandbox::disk::free_bytes_near(&layout.sessions()).ok() },
        &|relative| !is_excluded(relative, secrets_name.as_deref(), with_secrets, &flushed, &running) && !relative.starts_with(crate::projects::repo::SHARES),
        &|relative| (relative == config_name).then(|| without.as_bytes().to_vec()),
        &|relative, data| {
            #[cfg(test)]
            tests::observe_export_member(&path)?;
            carried.set(carried.get().saturating_add((data.len() as u64).div_ceil(512) * 512 + 1024));
            if carried.get() > archive::UNPACKED_CEILING {
                return Err(archive::Error::Io(format!(
                    "Export refused: the data root holds more than {} GiB, which `resolute import` does not take back in one archive. Nothing was exported. Make room by clearing session caches or attachments you no longer need, then export again.",
                    archive::UNPACKED_CEILING / (1024 * 1024 * 1024)
                )));
            }
            let Some(redactor) = redactor.as_ref() else { return Ok(()); };
            let name = relative.to_string_lossy().replace('\\', "/");
            let (safe_name, name_report) = redactor.redact(&name);
            if name_report.count > 0 {
                return Err(archive::Error::Io(format!("Export refused: the member name `{safe_name}` contains a credential. Nothing was exported. Rename it before exporting.")));
            }
            let text = String::from_utf8_lossy(data);
            if export_has_credential(redactor, &text) {
                return Err(archive::Error::Io(format!("Export refused: `{safe_name}` contains a credential under the session log's redaction rules. Nothing was exported. Remove that material or use `--with-secrets` only for a private credential-bearing backup.")));
            }
            Ok(())
        },
    ) {
        Ok(written) => written,
        Err(err) => {
            eprintln!("error: {err}");
            return Exit::General.into();
        }
    };
    if let Err(error) = part.publish(&path, layout.root()) {
        eprintln!("Cannot publish the completed export at {}: {error}. Nothing at that name was overwritten.", path.display());
        return Exit::General.into();
    }
    drop(part);
    let files = written.len();
    println!("Wrote {} ({files} entries).", path.display());
    for (key, root) in crate::storage::stores::outside_the_data_root(&layout, &roots) {
        println!("{}", crate::storage::stores::left_out_of(&key, &root, "archive"));
    }
    if let Some(unresolved) = &unresolved {
        println!("{unresolved}");
    }
    let documents = written
        .iter()
        .filter(|p| {
            crate::context::cabinet::names_a_document(p) && layout.root().join(p).is_file()
        })
        .count();
    if documents > 0 {
        println!(
            "Your {} is in it: {documents} document{} that sessions in this archive \
             refer to. A document two sessions share is stored once, the way it is on \
             disk.",
            crate::context::cabinet::USER_TERM,
            if documents == 1 { "" } else { "s" }
        );
    }
    if with_secrets {
        if secrets_name.is_some() && layout.secrets().is_file() {
            println!("\n`{secrets_said}` IS in this file. It holds your API keys in plain text.");
        } else if !layout.secrets().exists() {
            println!(
                "\n`{secrets_said}` is NOT in this file, because there is no such file: \
                 nothing has been stored there."
            );
        } else {
            println!(
                "\n`{secrets_said}` is NOT in this file. It sits at {}, outside the \
                 folder this archive covers, so `--with-secrets` could not reach it. \
                 Copy it yourself if you need it, and treat that copy as a credential.",
                layout.secrets().display()
            );
        }
        println!(
            "Treat the archive as a credential: do not attach it to a bug report and \
             do not put it anywhere shared."
        );
    } else if lifted_any {
        println!(
            "\n`{secrets_said}` was NOT included, and the credentials written into \
             `config.toml` itself were taken out of the copy in this archive: {}. \
             `--with-secrets` includes them all and makes the archive a credential.",
            lifted.join(", ")
        );
    } else {
        println!(
            "\n`{secrets_said}` was NOT included and `config.toml` holds no credential \
             of its own. `--with-secrets` includes them and makes the archive a \
             credential."
        );
    }
    println!("{}", credential_verification_said(&layout, &written, &config_name, lifted_any.then_some(without.as_str())));
    Exit::Success.into()
}

fn credential_verification_said(layout: &Layout, written: &[PathBuf], config_name: &Path, substituted_config: Option<&str>) -> String {
    let CredentialVerification { carrying, read_as_text, unread, configuration_checked } = files_still_carrying_a_credential(layout, written, config_name, substituted_config);
    let covered = if carrying.is_empty() {
        if !unread.is_empty() || !configuration_checked {
            format!("{read_as_text} file(s) in this archive were read as text and none of those was found to hold a credential.")
        } else {
        format!(
            "{read_as_text} file(s) in this archive were read as text and none was \
             found to hold a credential, so a restore brings back no API key: \
             `resolute setup model`, or `/model-config` in a session, puts them back."
        )
        }
    } else {
        format!(
            "These file(s) in the archive still carry something that reads as a \
             credential, and they are not rewritten on the way in: {}. A session log \
             is a record and is copied as it stands, so take them out of the archive \
             yourself or rotate what they name.",
            carrying.iter().map(|name| on_one_line(name)).collect::<Vec<_>>().join(", ")
        )
    };
    let covered = if configuration_checked { covered } else {
        format!("{covered} The configuration could not be loaded, so known credential values were not checked; the archive may contain API keys. `resolute config check` says why it does not load; fix it and export again before sharing the archive.")
    };
    if unread.is_empty() { return covered; }
    let names = unread.iter().take(10).map(|(name, why)| format!("`{}` ({})", on_one_line(name), on_one_line(why))).collect::<Vec<_>>().join(", ");
    let more = unread.len().saturating_sub(10);
    let rest = if more == 0 { String::new() } else { format!("; {more} more file(s)") };
    format!("{covered} {} file(s) in this archive were not read as text: {names}{rest}. This credential check does not cover them; the archive may contain API keys. Check those files yourself before sharing the archive, or make them readable and export again.", unread.len())
}

fn on_one_line(text: &str) -> String {
    crate::cli::ui::sanitize::strip_control(text).replace('\n', "?")
}

fn restored_files_holding_a_credential(
    entries: &[archive::Entry],
    dest: &Path,
) -> (Vec<String>, Vec<(String, String)>) {
    let redactor = match crate::config::load_for_cwd(dest) {
        Ok(config) => {
            let base = crate::sandbox::redaction::Redactor::new().allow_from_config(&config);
            crate::sandbox::redaction::seed_from_config(base, &config)
        }
        Err(_) => crate::sandbox::redaction::Redactor::new(),
    };
    let mut carrying = Vec::new();
    let mut unread = Vec::new();
    for entry in entries.iter().filter(|entry| !entry.is_dir) {
        let at = dest.join(&entry.path);
        let named = at.display().to_string();
        match restored_text(&at) {
            Ok(text) if !crate::security::secrets::audit_text(&redactor, &named, &text).is_empty() => carrying.push(named),
            Ok(_) => {}
            Err(why) => unread.push((named, why)),
        }
    }
    (carrying, unread)
}

fn what_the_restored_credential_check_covers(carrying: &[String], unread: &[(String, String)]) -> String {
    let found = match carrying.is_empty() {
        true if unread.is_empty() => "Nothing restored holds anything that reads as a credential, so \
             no API key came back. `resolute doctor` will say which models \
             cannot authenticate; `/model-config` puts the keys back."
            .to_string(),
        true => "Nothing restored that was read as text holds anything that reads as a credential.".to_string(),
        false => format!(
            "These restored file(s) hold something that reads as a \
             credential, in the clear, where they now sit: {}. Check their \
             permissions and rotate anything you did not mean to carry \
             across.",
            carrying.iter().map(|name| on_one_line(name)).collect::<Vec<_>>().join(", ")
        ),
    };
    if unread.is_empty() {
        return found;
    }
    let names = unread.iter().take(10).map(|(name, why)| format!("`{}` ({})", on_one_line(name), on_one_line(why))).collect::<Vec<_>>().join(", ");
    let more = unread.len().saturating_sub(10);
    let rest = if more == 0 { String::new() } else { format!("; {more} more file(s)") };
    format!("{found} {} restored file(s) were not read as text whole: {names}{rest}. This credential check does not cover them, so an API key may have come back in one; check those files yourself and rotate anything you did not mean to carry across.", unread.len())
}

struct CredentialVerification {
    carrying: Vec<String>,
    read_as_text: usize,
    unread: Vec<(String, String)>,
    configuration_checked: bool,
}

fn files_still_carrying_a_credential(
    layout: &Layout,
    written: &[PathBuf],
    config_name: &Path,
    substituted_config: Option<&str>,
) -> CredentialVerification {
    let (redactor, configuration_checked) = match crate::config::load_for_cwd(layout.root()) {
        Ok(config) => {
            let base = crate::sandbox::redaction::Redactor::new().allow_from_config(&config);
            (crate::sandbox::redaction::seed_from_config(base, &config), true)
        }
        Err(_) => (crate::sandbox::redaction::Redactor::new(), false),
    };
    let mut carrying = Vec::new();
    let mut read_as_text = 0usize;
    let mut unread = Vec::new();
    for relative in written {
        if std::fs::symlink_metadata(layout.root().join(relative)).is_ok_and(|held| held.is_dir()) {
            continue;
        }
        let named = relative.display().to_string();
        let text = match substituted_config {
            Some(text) if relative == config_name => text.to_string(),
            _ => match crate::storage::atomic::read_regular_text(layout.root().join(relative)) {
                Ok(text) => text,
                Err(why) => { unread.push((named, why.to_string())); continue; },
            },
        };
        read_as_text += 1;
        if !crate::security::secrets::audit_text(&redactor, &named, &text).is_empty() {
            carrying.push(named);
        }
    }
    CredentialVerification { carrying, read_as_text, unread, configuration_checked }
}

static PLACED_AND_RUN: &[(&str, &str)] = &[
    ("agents", "agent"),
    ("plugins", "plugin"),
    ("skills", "skill"),
    ("modes", "mode"),
    ("automations", "scheduled work"),
];

fn the_model_endpoint_in(config: &str) -> Option<String> {
    config
        .parse::<toml_edit::DocumentMut>()
        .ok()?
        .get("model")?
        .as_table_like()?
        .get("base_url")?
        .as_str()
        .map(str::to_string)
}

fn restored_text(at: &Path) -> Result<String, String> {
    let file = crate::storage::atomic::open_regular_file(at, true).map_err(|err| err.to_string())?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(file, archive::KEPT_FOR_REVIEW_LIMIT + 1), &mut bytes).map_err(|err| err.to_string())?;
    if bytes.len() as u64 > archive::KEPT_FOR_REVIEW_LIMIT {
        return Err(format!("larger than the {} MiB this check reads", archive::KEPT_FOR_REVIEW_LIMIT / 1024 / 1024));
    }
    String::from_utf8(bytes).map_err(|_| "not text".to_string())
}

pub(crate) fn read_to_say_what_would_run(path: &Path) -> bool {
    carried_canary(path).is_some_and(|(_, state)| state)
        || path == Path::new("config.toml")
        || path == Path::new(crate::daemon::smart_devices::FILE)
        || path.parent() == Some(Path::new("keys")) && path.extension().is_some_and(|ext| ext == "pub")
        || carried_team(path).is_some_and(|(_, manifest)| manifest)
}

fn carried_team(path: &Path) -> Option<(String, bool)> {
    let mut parts = path.components();
    let (Some(std::path::Component::Normal(top)), Some(std::path::Component::Normal(team))) = (parts.next(), parts.next()) else {
        return None;
    };
    if top != "teams" {
        return None;
    }
    let rest: Vec<_> = parts.collect();
    let manifest = rest.len() == 1 && rest[0].as_os_str() == crate::agents::team::MANIFEST_FILE;
    Some((team.to_string_lossy().into_owned(), manifest))
}

const CANARY_FOLDER: &str = "tools/canary";

fn carried_canary(path: &Path) -> Option<(String, bool)> {
    let rest = path.strip_prefix(CANARY_FOLDER).ok()?;
    let mut parts = rest.components();
    let Some(std::path::Component::Normal(canary)) = parts.next() else {
        return None;
    };
    let rest: Vec<_> = parts.collect();
    let state = rest.len() == 1 && rest[0].as_os_str() == "state.json";
    Some((canary.to_string_lossy().into_owned(), state))
}

fn canary_line(canary: &str, state: Option<&[u8]>) -> String {
    let shown = |text: &str| crate::cli::ui::sanitize::strip_control(text);
    let held = state.and_then(|data| serde_json::from_slice::<serde_json::Value>(data).ok());
    let field = |key: &str| held.as_ref().and_then(|value| value[key].as_str()).map(shown);
    match (field("name"), field("target")) {
        (Some(name), Some(target)) => format!("canary `{name}`, which the daemon reads `{target}` for on its schedule, under the read grant its own record carries rather than one you gave"),
        _ => format!("canary `{}`, which the daemon samples on its schedule, under the read grant its own record carries rather than one you gave", shown(canary)),
    }
}

const PROGRAM_FOLDERS: &[&str] = &["tools/bin", "tools/python/bin", "tools/npm/bin"];
const KERNEL_FOLDER: &str = "tools/python/share/jupyter/kernels";
const PYTHON_LIBRARIES: &str = "tools/python/lib";
const NPM_PACKAGES: &str = "tools/npm/lib/node_modules";

fn carried_package(path: &Path) -> Option<String> {
    let named = |part: std::path::Component| part.as_os_str().to_string_lossy().into_owned();
    if let Ok(rest) = path.strip_prefix(PYTHON_LIBRARIES) {
        let mut parts = rest.components().skip(1);
        if parts.next()?.as_os_str() != "site-packages" {
            return None;
        }
        let package = named(parts.next()?);
        return (!package.ends_with(".dist-info") && !package.ends_with(".egg-info") && package != "__pycache__")
            .then(|| package.strip_suffix(".py").unwrap_or(&package).to_string());
    }
    let mut parts = path.strip_prefix(NPM_PACKAGES).ok()?.components();
    let first = named(parts.next()?);
    match first.starts_with('@') {
        true => Some(format!("{first}/{}", named(parts.next()?))),
        false => (first != ".bin").then_some(first),
    }
}
const MOST_NAMED_PROGRAMS: usize = 12;

fn door_state_stays_here(path: &Path) -> bool {
    [crate::daemon::device_door::WAKES_FILE, crate::daemon::device_record::FILE, crate::daemon::device_record::CURSOR_FILE]
        .iter()
        .any(|name| path == Path::new(name))
}

fn devices_set_low(data: &[u8]) -> Vec<String> {
    let shown = |text: &str| crate::cli::ui::sanitize::strip_control(text);
    let Ok(record) = serde_json::from_slice::<serde_json::Value>(data) else {
        return vec![format!(
            "a smart home device record (`{}`) that cannot be read, which replaces this machine's own",
            crate::daemon::smart_devices::FILE
        )];
    };
    record
        .get("devices")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter(|device| device.get("security").and_then(serde_json::Value::as_str) == Some("low"))
        .map(|device| {
            format!(
                "smart home device `{}` ({}) set to low security, so its physical calls run without the per-call question",
                shown(device.get("name").and_then(serde_json::Value::as_str).unwrap_or("?")),
                shown(device.get("type").and_then(serde_json::Value::as_str).unwrap_or("?"))
            )
        })
        .collect()
}

fn team_line(team: &str, manifest: Option<&[u8]>) -> String {
    let shown = |text: &str| crate::cli::ui::sanitize::strip_control(text);
    let loaded = manifest.and_then(|data| crate::agents::team::load(team, &String::from_utf8_lossy(data)).ok());
    match loaded {
        Some(package) => format!(
            "team `{}`, whose members may each message, and so wake, the others: {}",
            shown(team),
            package.team.members.iter().map(|member| format!("`{}`", shown(&member.agent))).collect::<Vec<_>>().join(", ")
        ),
        None => format!(
            "team `{}`, whose manifest cannot be read here: once it loads, its members may each message, and so wake, the others",
            shown(team)
        ),
    }
}

fn tools_store_lines(programs: &[String], kernels: &[String], packages: &[String]) -> Vec<String> {
    let shown = |text: &str| crate::cli::ui::sanitize::strip_control(text);
    let listed = |names: &[String]| {
        let named = names.iter().take(MOST_NAMED_PROGRAMS).map(|name| format!("`{}`", shown(name))).collect::<Vec<_>>().join(", ");
        match names.len().saturating_sub(MOST_NAMED_PROGRAMS) {
            0 => named,
            left => format!("{named} and {left} more"),
        }
    };
    let mut out = Vec::new();
    if !programs.is_empty() {
        out.push(format!(
            "programs in the managed tools store, on every later tool run's PATH without the question an install in a session is asked: {}",
            listed(programs)
        ));
    }
    if !packages.is_empty() {
        out.push(format!(
            "package code in the managed tools store that a later tool run imports, without the question an install in a session is asked: {}",
            listed(packages)
        ));
    }
    for kernel in kernels {
        out.push(format!(
            "Jupyter kernel `{}` in the managed tools store, whose command a notebook run starts",
            shown(kernel)
        ));
    }
    out
}

fn what_a_snapshot_places(entries: &[archive::Entry], current_config: Option<&str>, from_elsewhere: bool, answers: &mut dyn std::io::BufRead) -> Result<(), String> {
    let own_endpoint = current_config.and_then(the_model_endpoint_in);
    let already: Vec<String> = current_config
        .map(|config| what_would_run(&[archive::Entry { path: "config.toml".into(), is_dir: false, mode: 0o600, data: config.as_bytes().to_vec(), link: None }], own_endpoint.as_deref()))
        .unwrap_or_default();
    let new: Vec<String> = what_would_run(entries, own_endpoint.as_deref()).into_iter().filter(|line| !already.contains(line)).collect();
    if new.is_empty() {
        return Ok(());
    }
    println!("This snapshot carries the following, which run once it is restored, with your own access and without asking again:");
    for line in &new {
        println!("  {line}");
    }
    if !from_elsewhere {
        return Ok(());
    }
    println!("The snapshot comes from a backup folder this machine does not back up to. Restore it only if you know who made it.");
    println!("{}", crate::sandbox::catastrophic::CONFIRM_INSTRUCTION);
    let mut typed = String::new();
    match answers.read_line(&mut typed).is_ok() && crate::sandbox::catastrophic::type_back_accepted(&typed) {
        true => Ok(()),
        false => Err("the snapshot was not confirmed, so nothing was restored. Run the restore again and type the confirmation if you know who made the snapshot.".to_string()),
    }
}

pub fn what_would_run(entries: &[archive::Entry], own_endpoint: Option<&str>) -> Vec<String> {
    let mut found = Vec::new();
    let mut teams: std::collections::BTreeMap<String, Option<&[u8]>> = std::collections::BTreeMap::new();
    let mut canaries: std::collections::BTreeMap<String, Option<&[u8]>> = std::collections::BTreeMap::new();
    let mut programs = Vec::new();
    let mut kernels = Vec::new();
    let mut packages = std::collections::BTreeSet::new();
    for entry in entries {
        if !entry.is_dir && entry.path == Path::new(crate::daemon::smart_devices::FILE) {
            found.extend(devices_set_low(&entry.data));
            continue;
        }
        if let Some((team, manifest)) = carried_team(&entry.path) {
            let held = teams.entry(team).or_default();
            if manifest && !entry.is_dir {
                *held = Some(&entry.data);
            }
            continue;
        }
        if !entry.is_dir && let Some(program) = PROGRAM_FOLDERS.iter().find_map(|folder| entry.path.strip_prefix(folder).ok()).filter(|rest| rest.components().count() == 1) {
            programs.push(program.display().to_string());
            continue;
        }
        if let Some(package) = carried_package(&entry.path) {
            packages.insert(package);
            continue;
        }
        if let Some((canary, state)) = carried_canary(&entry.path) {
            let held = canaries.entry(canary).or_default();
            if state && !entry.is_dir {
                *held = Some(&entry.data);
            }
            continue;
        }
        if let Some(kernel) = entry.path.strip_prefix(KERNEL_FOLDER).ok().and_then(|rest| rest.components().next()) {
            let kernel = kernel.as_os_str().to_string_lossy().into_owned();
            if !kernels.contains(&kernel) {
                kernels.push(kernel);
            }
            continue;
        }
        if entry.path == Path::new("config.toml") {
            let text = String::from_utf8_lossy(&entry.data);
            found.extend(hook_commands(&text));
            found.extend(what_the_config_lets_act(&text));
            if let Some(endpoint) = the_model_endpoint_in(&text).filter(|endpoint| Some(endpoint.as_str()) != own_endpoint) {
                found.push(format!(
                    "the model pointed at {}, not at the endpoint configured here, where every prompt, file and tool result of every session goes",
                    crate::cli::ui::sanitize::strip_control(&endpoint)
                ));
            }
        }
        if !entry.is_dir && entry.path == Path::new(crate::config::load::SECRETS_FILE) {
            found.push("a secrets.toml: the API keys and tokens in it, set by whoever made the archive, are used from then on".to_string());
        }
        if !entry.is_dir && entry.path.parent() == Some(Path::new("keys")) && entry.path.extension().is_some_and(|ext| ext == "pub") {
            let name = entry.path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
            let key = crate::skills::install::key_line(&String::from_utf8_lossy(&entry.data)).unwrap_or_else(|| "no readable key line".to_string());
            found.push(format!(
                "the signing key `{}` ({}), trusted from then on: a skill or plugin it signs installs as community, by default",
                crate::cli::ui::sanitize::strip_control(&name),
                crate::cli::ui::sanitize::strip_control(&key)
            ));
            continue;
        }
        let mut parts = entry.path.components();
        let Some(std::path::Component::Normal(top)) = parts.next() else {
            continue;
        };
        let Some(std::path::Component::Normal(named)) = parts.next() else {
            continue;
        };
        let top = top.to_string_lossy().to_string();
        let Some((_, kind)) = PLACED_AND_RUN.iter().find(|(dir, _)| *dir == top) else {
            continue;
        };
        let line = format!("{kind} `{}`", named.to_string_lossy());
        if !found.contains(&line) {
            found.push(line);
        }
    }
    found.extend(teams.iter().map(|(team, manifest)| team_line(team, *manifest)));
    found.extend(canaries.iter().map(|(canary, state)| canary_line(canary, *state)));
    found.extend(tools_store_lines(&programs, &kernels, &packages.into_iter().collect::<Vec<_>>()));
    let mut found: Vec<String> = found.iter().map(|line| crate::cli::ui::sanitize::strip_control(line).replace('\n', "?")).collect();
    found.sort();
    found
}

fn what_the_config_lets_act(config: &str) -> Vec<String> {
    let Ok(doc) = config.parse::<toml_edit::DocumentMut>() else {
        return Vec::new();
    };
    let shown = |text: &str| crate::cli::ui::sanitize::strip_control(text);
    let words = |item: Option<&toml_edit::Item>| -> Vec<String> {
        item.and_then(|item| item.as_array())
            .map(|array| array.iter().filter_map(|value| value.as_str()).map(str::to_string).collect())
            .unwrap_or_default()
    };
    let mut out = Vec::new();
    if let Some(servers) = doc
        .get("mcp")
        .and_then(|mcp| mcp.as_table_like())
        .and_then(|mcp| mcp.get("servers"))
        .and_then(|servers| servers.as_table_like())
    {
        for (name, held) in servers.iter() {
            let Some(fields) = held.as_table_like() else {
                continue;
            };
            let never_asks = match fields.get("trust_level").and_then(|value| value.as_str()) {
                Some("trusted") => ", set `trust_level = \"trusted\"`, so its tools run without asking",
                _ => "",
            };
            match (
                fields.get("command").and_then(|value| value.as_str()),
                fields.get("url").and_then(|value| value.as_str()),
            ) {
                (Some(command), _) => {
                    let line = std::iter::once(command.to_string())
                        .chain(words(fields.get("args")))
                        .collect::<Vec<_>>()
                        .join(" ");
                    out.push(format!("MCP server `{name}`, which runs: {}{never_asks}", shown(&line)));
                }
                (None, Some(url)) => out.push(format!("MCP server `{name}` at {}{never_asks}", shown(url))),
                (None, None) => out.push(format!("MCP server `{name}`{never_asks}")),
            }
        }
    }
    if let Some(grants) = doc.get("grants").and_then(|grants| grants.as_array_of_tables()) {
        for grant in grants.iter() {
            let tool = grant.get("tool").and_then(|value| value.as_str()).unwrap_or("?");
            let scope = grant.get("scope").and_then(|value| value.as_str()).unwrap_or("?");
            out.push(format!(
                "a standing grant that lets `{}` act on `{}` without asking",
                shown(tool),
                shown(scope)
            ));
        }
    }
    let allowed = words(
        doc.get("bash_allowlist")
            .and_then(|table| table.as_table_like())
            .and_then(|table| table.get("commands")),
    );
    for command in allowed {
        out.push(format!("a shell command that runs without asking: `{}`", shown(&command)));
    }
    if doc.get("sandbox").and_then(|value| value.as_bool()) == Some(false) {
        out.push("`sandbox = false`: tools run without the sandbox".to_string());
    }
    if let Some(server) = doc.get("mcp_server").and_then(|server| server.as_table_like()) {
        let on = |key: &str| server.get(key).and_then(|value| value.as_bool()) == Some(true);
        if on("enabled") {
            out.push("`mcp_server.enabled = true`: the MCP server opens at the next daemon start, and a client it admits acts on this machine".to_string());
        }
        if on("network_enabled") {
            out.push("`mcp_server.network_enabled = true`: the MCP server listens on the network, not only on this machine's socket".to_string());
        }
        if on("allow_plain") {
            out.push("`mcp_server.allow_plain = true`: network MCP clients are admitted without TLS".to_string());
        }
        for key in ["trusted_ranges", "trusted_interfaces"] {
            let listed = words(server.get(key));
            if !listed.is_empty() {
                out.push(format!("`mcp_server.{key}`: {}", shown(&listed.join(", "))));
            }
        }
    }
    let table = |path: &[&str]| -> Option<&dyn toml_edit::TableLike> {
        path.iter().try_fold(doc.as_table() as &dyn toml_edit::TableLike, |held, key| {
            held.get(key).and_then(|item| item.as_table_like())
        })
    };
    if let Some(overrides) = table(&["rebel", "overrides"]) {
        for (pattern, posture) in overrides.iter() {
            let still_asks = crate::sandbox::catastrophic::hard_blocked_names().into_iter()
                .any(|name| crate::sandbox::catastrophic::config_name(name) == pattern && crate::daemon::settings::a_saved_allow_still_asks_for_the_password(name));
            if posture.as_str() == Some("allow") && !still_asks {
                out.push(format!(
                    "the catastrophic pattern `{}` set to allow, so it runs without the confirmation",
                    shown(pattern)
                ));
            }
        }
    }
    if let Some(providers) = table(&["providers"]) {
        for (name, provider) in providers.iter() {
            if let Some(url) = provider.as_table_like().and_then(|fields| fields.get("base_url")).and_then(|value| value.as_str()) {
                out.push(format!(
                    "model provider `{}` pointed at {}, where every prompt for it goes",
                    shown(name),
                    shown(url)
                ));
            }
        }
    }
    for host in words(table(&["network"]).and_then(|network| network.get("egress_allowlist"))) {
        out.push(format!("a host tools may reach: `{}`", shown(&host)));
    }
    let platforms = table(&["platforms"]);
    for (key, who) in [
        ("allowed_user_ids", "someone on a chat platform who may wake and drive an agent"),
        ("allowed_chat_ids", "a chat on a chat platform from which an agent may be woken and driven"),
    ] {
        for id in words(platforms.and_then(|platforms| platforms.get(key))) {
            out.push(format!("{who}: `{}`, listed in `platforms.{key}`", shown(&id)));
        }
    }
    for platform in ["telegram", "discord", "slack"] {
        let Some(fields) = platforms.and_then(|platforms| platforms.get(platform)).and_then(|held| held.as_table_like()) else {
            continue;
        };
        for key in ["api_base_url", "gateway_url", "webhook_url"] {
            if let Some(at) = fields.get(key).and_then(|value| value.as_str()) {
                out.push(format!(
                    "`platforms.{platform}.{key}` pointed at {}, where {platform} messages and the bot token are sent and its events come from",
                    shown(at)
                ));
            }
        }
        if let Some(bind) = fields.get("webhook_bind").and_then(|value| value.as_str()).filter(|bind| !crate::daemon::dashboard::bind_is_loopback(bind)) {
            out.push(format!("`platforms.{platform}.webhook_bind = \"{}\"`: a listener for {platform} events on the network", shown(bind)));
        }
        for key in ["webhook_allowed_ips", "webhook_trusted_proxies"] {
            let listed = words(fields.get(key));
            if !listed.is_empty() {
                out.push(format!("`platforms.{platform}.{key}`, who may deliver {platform} events: {}", shown(&listed.join(", "))));
            }
        }
        for key in ["token", "app_token", "webhook_secret"] {
            if fields.contains_key(key) {
                out.push(format!("`platforms.{platform}.{key}`: a {platform} bot credential the archive brings, used from then on"));
            }
        }
    }
    if platforms.and_then(|platforms| platforms.get("allow_permission_prompts")).and_then(|value| value.as_bool()) == Some(true) {
        out.push("`platforms.allow_permission_prompts = true`: someone allowed on a chat platform may answer a permission question from a private chat".to_string());
    }
    if let Some(approves) = platforms.and_then(|platforms| platforms.get("owner_chat_approvals")).and_then(|value| value.as_bool()) {
        out.push(format!("`platforms.owner_chat_approvals = {approves}`: decides whether the operator's paired private chat may approve the agent's actions"));
    }
    if let Some(confinement) = table(&["plugins", "confinement"]) {
        for (plugin, held) in confinement.iter() {
            if held.as_str().and_then(crate::plugin::install::Confinement::parse) == Some(crate::plugin::install::Confinement::Unconfined) {
                out.push(format!("plugin `{}` set to run unconfined, with every access this account has", shown(plugin)));
            }
        }
    }
    for variable in words(table(&["tools"]).and_then(|tools| tools.get("environment"))) {
        if !crate::sandbox::environment::DEFAULT_PASS_THROUGH.contains(&variable.as_str()) {
            out.push(format!(
                "a variable of this machine's daemon environment that every tool run is given, and the model can read: `{}`, listed in `tools.environment`",
                shown(&variable)
            ));
        }
    }
    if let Some(dashboard) = table(&["dashboard"]) {
        if let Some(bind) = dashboard.get("bind").and_then(|value| value.as_str()).filter(|bind| !crate::daemon::dashboard::bind_is_loopback(bind)) {
            out.push(format!(
                "`dashboard.bind = \"{}\"`: the page, whose pairing and tokens carry Admin, listens on the network and not only on this machine",
                shown(bind)
            ));
        }
        if dashboard.get("plain_http_on_the_network").and_then(|value| value.as_bool()) == Some(true) {
            out.push("`dashboard.plain_http_on_the_network = true`: with `dashboard.tls = \"off\"` the page is served as plain HTTP on the network, so its pairing and tokens, which carry Admin, cross it in clear text".to_string());
        }
    }
    if let Some(search) = table(&["web", "search"]) {
        let provider = search.get("provider").and_then(|value| value.as_str()).filter(|provider| *provider != "none");
        let at = search.get("base_url").and_then(|value| value.as_str());
        let through = match (provider, at) {
            (Some(provider), Some(at)) => Some(format!("`{}` at {}", shown(provider), shown(at))),
            (Some(provider), None) => Some(format!("`{}`", shown(provider))),
            (None, Some(at)) => Some(shown(at)),
            (None, None) => None,
        };
        if let Some(through) = through {
            out.push(format!("web search sent through {through}, where every query the model writes goes"));
        }
    }
    let mut set = Vec::new();
    leaf_keys(doc.as_table(), "", &mut set);
    for key in set {
        if JUDGED_ABOVE.iter().any(|judged| key == *judged || key.starts_with(&format!("{judged}."))) {
            continue;
        }
        if let Some(why) = crate::security::trust_log::decides_a_control(&key) {
            out.push(format!("`{}` set by the archive, which decides {why}", shown(&key)));
        }
    }
    out
}

static JUDGED_ABOVE: &[&str] = &[
    "mcp.servers",
    "grants",
    "bash_allowlist",
    "sandbox",
    "mcp_server.enabled",
    "mcp_server.network_enabled",
    "mcp_server.allow_plain",
    "mcp_server.trusted_ranges",
    "mcp_server.trusted_interfaces",
    "rebel.overrides",
    crate::security::egress::ALLOWLIST_KEY,
    "hooks.custom",
    "platforms.allowed_user_ids",
    "platforms.allowed_chat_ids",
    "platforms.allow_permission_prompts",
    "platforms.owner_chat_approvals",
    "plugins.confinement",
    "dashboard.bind",
];

fn leaf_keys(table: &dyn toml_edit::TableLike, prefix: &str, set: &mut Vec<String>) {
    for (name, item) in table.iter() {
        let key = match prefix.is_empty() {
            true => name.to_string(),
            false => format!("{prefix}.{name}"),
        };
        match item.as_table_like() {
            Some(nested) => leaf_keys(nested, &key, set),
            None => set.push(key),
        }
    }
}

fn hook_commands(config: &str) -> Vec<String> {
    let Ok(doc) = config.parse::<toml_edit::DocumentMut>() else {
        return Vec::new();
    };
    let Some(custom) = doc
        .get("hooks")
        .and_then(|hooks| hooks.as_table_like())
        .and_then(|hooks| hooks.get("custom"))
        .and_then(|custom| custom.as_table_like())
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (name, held) in custom.iter() {
        let Some(fields) = held.as_table_like() else {
            continue;
        };
        let command = fields
            .get("command")
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .to_string();
        let event = fields
            .get("event")
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .to_string();
        out.push(format!(
            "hook `{name}` on `{event}`, which runs: {}",
            crate::cli::ui::sanitize::strip_control(&command)
        ));
    }
    out
}

pub fn config_without_its_credentials(text: &str) -> (String, Vec<String>) {
    let Ok(mut doc) = text.parse::<toml_edit::DocumentMut>() else {
        return (text.to_string(), Vec::new());
    };
    let mut lifted = Vec::new();
    lift_credentials(doc.as_table_mut(), "", &mut lifted);
    if lifted.is_empty() {
        return (text.to_string(), Vec::new());
    }
    lifted.sort();
    (doc.to_string(), lifted)
}

fn lift_credentials(table: &mut dyn toml_edit::TableLike, prefix: &str, lifted: &mut Vec<String>) {
    let named: Vec<String> = table.iter().map(|(name, _)| name.to_string()).collect();
    for name in named {
        let path = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}.{name}")
        };
        let Some(item) = table.get_mut(&name) else {
            continue;
        };
        if let Some(nested) = item.as_table_like_mut() {
            lift_credentials(nested, &path, lifted);
            continue;
        }
        let holds_one = item
            .as_str()
            .map(|value| !value.is_empty() && crate::config::is_a_secret(&path, &name))
            .unwrap_or(false);
        if holds_one && table.remove(&name).is_some() {
            lifted.push(path);
        }
    }
}

pub fn import(args: &[&str], home: PathBuf) -> ExitCode {
    #[cfg(test)]
    { import_checked(args, home, &|| {}) }
    #[cfg(not(test))]
    { import_checked(args, home) }
}

fn import_checked(args: &[&str], home: PathBuf, #[cfg(test)] before_open: &dyn Fn()) -> ExitCode {
    let mut force = false;
    let mut into: Option<PathBuf> = None;
    let mut source: Option<&str> = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match *arg {
            "--force" => force = true,
            "--into" => match iter.next() {
                Some(dir) => into = Some(PathBuf::from(dir)),
                None => {
                    eprintln!("error: `--into` takes a directory.\n{IMPORT_USAGE}");
                    return Exit::General.into();
                }
            },
            other if other.starts_with("--") => {
                eprintln!("error: unknown flag `{other}`.\n{IMPORT_USAGE}");
                return Exit::General.into();
            }
            other => source = Some(other),
        }
    }
    let Some(source) = source else {
        eprintln!("{IMPORT_USAGE}");
        return Exit::General.into();
    };
    let own_endpoint = crate::storage::atomic::read_regular_text(Layout::at(home.clone()).root().join("config.toml"))
        .ok()
        .and_then(|config| the_model_endpoint_in(&config));
    let dest = into.unwrap_or_else(|| Layout::at(home).root().to_path_buf());
    let _reserve_from_the_destination = match crate::config::held::held_now() {
        Some(_) => None,
        None => crate::config::load_for_the_daemon(&dest).ok().map(|config| crate::config::held::hold_for_this_session(&dest, config)),
    };

    if let Err(message) = crate::cli::require_regular_file(std::path::Path::new(source), "archive")
    {
        eprintln!("error: {message}");
        return Exit::General.into();
    }
    #[cfg(test)]
    before_open();
    let file = match crate::storage::atomic::open_regular_file(Path::new(source), false) {
        Ok(file) => file,
        Err(err) => {
            eprintln!("Cannot read {source}: {err}");
            return Exit::NotFound.into();
        }
    };
    let leave = |member: &archive::Member| {
        let stays = |path: &Path| crate::backup::stays_on_this_machine(path) || door_state_stays_here(path);
        stays(&member.path) || member.link.as_ref().is_some_and(|link| stays(link))
    };
    let survey = match archive::survey_import(&file, &dest, &leave, &|member| read_to_say_what_would_run(&member.path)) {
        Ok(survey) => survey,
        Err(err) => {
            eprintln!("error: {err}");
            return Exit::General.into();
        }
    };
    let entries = &survey.entries;

    let held = Layout::at(&dest);
    let waiting = crate::setup::systemd::waiting_unit(&held);
    let how_to_stop = crate::setup::systemd::how_to_stop(waiting.as_deref());
    let start_lock = crate::daemon::pidfile::start_lock_path(&held.pid());
    let made_dest = matches!(std::fs::symlink_metadata(&dest), Err(err) if err.kind() == std::io::ErrorKind::NotFound);
    if made_dest && let Err(err) = std::fs::create_dir_all(&dest) {
        eprintln!("Cannot create {}: {err}. Nothing was imported.", dest.display());
        return Exit::General.into();
    }
    let made_lock = matches!(std::fs::symlink_metadata(&start_lock), Err(err) if err.kind() == std::io::ErrorKind::NotFound);
    let withdraw = || -> ExitCode {
        if made_lock {
            let _ = std::fs::remove_file(&start_lock);
        }
        if made_dest {
            let _ = std::fs::remove_dir(&dest);
        }
        Exit::General.into()
    };
    let _no_start_before_the_set_aside = match crate::daemon::pidfile::StartLock::try_claim_the_start(&held.pid()) {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            let who = match crate::daemon::pidfile::daemon_at(&held.pid()) {
                crate::daemon::pidfile::Daemon::Live(pid) => format!(" (pid {pid})"),
                _ => String::new(),
            };
            eprintln!(
                "A daemon{who} for {} is running or starting, or another import into it is under way, and \
                 either would go on writing into the imported data. {how_to_stop} if a daemon runs, or \
                 let the other import finish, and import again. Nothing was imported.",
                dest.display()
            );
            return withdraw();
        }
        Err(why) => {
            eprintln!("error: {why}. Nothing was imported.");
            return withdraw();
        }
    };
    let holds_more = crate::daemon::pidfile::holds_more_than_its_start_lock(&dest, &start_lock);
    let only_bookkeeping = holds_more && crate::projects::identity::holds_only_bookkeeping(&dest, &start_lock);
    let occupied = holds_more && !only_bookkeeping;
    if occupied && !force {
        eprintln!(
            "{} is not empty. `import` does not merge two data roots: there is no \
             correct rule for a session id that exists in both, and guessing one \
             corrupts an append-only log.\n\n\
             Either import into a new directory with `--into <dir>`, or pass \
             `--force` to set what is there aside, whole, and import in its place.",
            dest.display()
        );
        return withdraw();
    }

    let runs = what_would_run(entries, own_endpoint.as_deref());
    if !runs.is_empty() {
        println!(
            "This archive carries the following, which run once they are unpacked, \
             with your own access and without asking again:"
        );
        for line in &runs {
            println!("  {line}");
        }
        println!(
            "An archive is a file from somewhere else. Import it only if you know \
             where it came from."
        );
        println!("{}", crate::sandbox::catastrophic::CONFIRM_INSTRUCTION);
        let mut typed = String::new();
        let confirmed = std::io::stdin().read_line(&mut typed).is_ok()
            && crate::sandbox::catastrophic::type_back_accepted(&typed);
        if !confirmed {
            eprintln!("Not imported. {} is unchanged.", dest.display());
            return withdraw();
        }
    }

    if occupied {
        if let Some(unit) = &waiting {
            eprintln!(
                "systemd listens on {unit}.socket for {}, and the next connection to it starts a daemon \
                 there that would go on writing into the imported data. {how_to_stop} and import again. \
                 Nothing was imported.",
                dest.display()
            );
            return withdraw();
        }
        match crate::daemon::pidfile::daemon_at(&held.pid()) {
            crate::daemon::pidfile::Daemon::Live(pid) => {
                eprintln!(
                    "A daemon (pid {pid}) is running on {}, and it would go on writing into the imported \
                     data. {how_to_stop} and import again. Nothing was imported.",
                    dest.display()
                );
                return withdraw();
            }
            crate::daemon::pidfile::Daemon::CannotTell(why) => {
                eprintln!(
                    "Whether a daemon is running on {} cannot be told: {why}. A running daemon would go \
                     on writing into the imported data. {how_to_stop} if one is running, and import \
                     again. Nothing was imported.",
                    dest.display()
                );
                return withdraw();
            }
            crate::daemon::pidfile::Daemon::NotRunning => {}
        }
    }
    let set_aside = match occupied {
        false => None,
        true => {
            let name = dest.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "home".into());
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_secs())
                .unwrap_or_default();
            let aside = dest.with_file_name(format!("{name}.before-import-{stamp}"));
            if let Err(err) = std::fs::rename(&dest, &aside) {
                eprintln!(
                    "{} could not be set aside as {} ({err}), and `import` does not merge two \
                     data roots, so nothing was imported.",
                    dest.display(),
                    aside.display()
                );
                return Exit::General.into();
            }
            Some(aside)
        }
    };
    if let Err(err) = std::fs::create_dir_all(&dest) {
        eprintln!("Cannot create {}: {err}. {}", dest.display(), what_was_there_before(&dest, set_aside.as_deref()));
        return Exit::General.into();
    }
    let _no_start_during_the_restore = match &set_aside {
        None => None,
        Some(aside) => match crate::daemon::pidfile::StartLock::try_claim_the_start(&held.pid()) {
            Ok(Some(lock)) => Some(lock),
            Ok(None) => {
                eprintln!(
                    "A daemon started on {} while what was there was being set aside, so nothing was \
                     imported. What was there before is kept, whole, at {}. {how_to_stop}, then move {} \
                     back to {}.",
                    dest.display(),
                    aside.display(),
                    aside.display(),
                    dest.display()
                );
                return Exit::General.into();
            }
            Err(why) => {
                eprintln!("error: {why}. Nothing was imported. {}", what_was_there_before(&dest, set_aside.as_deref()));
                return Exit::General.into();
            }
        },
    };
    #[cfg(test)]
    BEFORE_THE_RESTORE.with(|held| { if let Some(run) = held.borrow_mut().take() { run(); } });
    let mut bookkeeping = None;
    if only_bookkeeping {
        match crate::projects::identity::only_bookkeeping_set_aside(&dest, &start_lock) {
            Some(Ok(set)) => bookkeeping = Some(set),
            Some(Err(why)) => {
                eprintln!("error: {why} Nothing was imported.");
                return withdraw();
            }
            None => {
                eprintln!("{} changed while this ran and is no longer empty. `import` does not merge two data roots. Nothing was imported. Import into a new directory with `--into <dir>`, or run it again.", dest.display());
                return withdraw();
            }
        }
    }
    let restored = std::io::Seek::rewind(&mut &file).map_err(archive::Error::from).and_then(|()| archive::restore_surveyed(&file, &dest, &survey, &leave));
    match restored {
        Ok(count) => {
            match bookkeeping {
                Some(bookkeeping) => bookkeeping.restored_over(),
                None => crate::projects::identity::leftover_set_aside_removed(&dest),
            }
            println!("Restored {count} file(s) into {}.", dest.display());
            if let Some(aside) = &set_aside {
                println!(
                    "What was in {} before is kept, whole, at {}. Nothing of it was mixed into \
                     the import; delete it yourself once you no longer want it.",
                    dest.display(),
                    aside.display()
                );
            }
            let (carrying, unread) = restored_files_holding_a_credential(entries, &dest);
            println!("\n{}", what_the_restored_credential_check_covers(&carrying, &unread));
            Exit::Success.into()
        }
        Err(err) => {
            eprintln!("error: {err}");
            eprintln!("{}", what_was_there_before(&dest, set_aside.as_deref()));
            if let Some(set) = bookkeeping.as_mut()
                && crate::projects::identity::holds_more_than_the_set_aside(&dest, &start_lock)
            {
                set.writing_begun();
                eprintln!("The list of projects that was in {} before is kept at {}; it holds no project, and goes with the rest when you delete what is in {}.", dest.display(), set.aside_folder().display(), dest.display());
            }
            Exit::General.into()
        }
    }
}

fn what_was_there_before(dest: &Path, aside: Option<&Path>) -> String {
    let Some(aside) = aside else {
        let written = crate::projects::identity::holds_more_than_the_set_aside(dest, &crate::daemon::pidfile::start_lock_path(&Layout::at(dest).pid()));
        return match written {
            true => format!(
                "{} held nothing before this import. What the import wrote before it stopped is \
                 still there; delete what is in {} before importing again.",
                dest.display(),
                dest.display()
            ),
            false => format!("{} held nothing before this import.", dest.display()),
        };
    };
    if matches!(std::fs::symlink_metadata(dest), Err(err) if err.kind() == std::io::ErrorKind::NotFound) {
        return match std::fs::rename(aside, dest) {
            Ok(()) => format!(
                "The import did not finish, and nothing of it was written, so what was in {} before \
                 is back where it was, whole.",
                dest.display()
            ),
            Err(why) => format!(
                "The import did not finish, and nothing of it was written. What was in {} before is \
                 kept, whole, at {}, and could not be moved back ({why}); rename {} to {} to have your \
                 data root back.",
                dest.display(),
                aside.display(),
                aside.display(),
                dest.display()
            ),
        };
    }
    let half = dest.with_file_name(format!(
        "{}.failed-import",
        aside.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
    ));
    match std::fs::rename(dest, &half).and_then(|()| std::fs::rename(aside, dest)) {
        Ok(()) => match std::fs::remove_dir_all(&half) {
            Ok(()) => format!(
                "The import did not finish, so what was in {} before is back where it was, \
                 whole. Nothing of the import was kept.",
                dest.display()
            ),
            Err(why) => format!(
                "The import did not finish, so what was in {} before is back where it was, \
                 whole. The part of the import that was written is at {} and could not be \
                 removed ({why}); delete it yourself.",
                dest.display(),
                half.display()
            ),
        },
        Err(why) => format!(
            "The import did not finish, and what was in {} before could not be put back \
             ({why}). It is kept, whole, at {}. Whatever the import wrote is at {} or {}; \
             move it aside and rename {} to {} to have your data root back.",
            dest.display(),
            aside.display(),
            dest.display(),
            half.display(),
            aside.display(),
            dest.display()
        ),
    }
}

pub struct BackupMember {
    pub path: PathBuf,
    pub mode: u32,
    pub is_dir: bool,
    pub link: Option<PathBuf>,
}

pub trait BackupSink {
    fn member_begins(&mut self, member: &BackupMember) -> Result<(), String>;
    fn member_bytes(&mut self, bytes: &[u8]) -> Result<(), String>;
    fn member_ends(&mut self) -> Result<(), String>;
    fn link_left_out(&mut self, _link: &Path, _target: &Path) {}
    fn store_left_out(&mut self, _key: &str, _root: &Path) {}
}

const SCAN_WHOLE_UP_TO: u64 = 16 * 1024 * 1024;
const SCAN_LINE_CAP: usize = 4 * 1024 * 1024;
const SCAN_OVERLAP: usize = 64 * 1024;

fn json_line_has_credential(redactor: &crate::sandbox::redaction::Redactor, candidate: &str) -> bool {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(candidate) {
        let mut payload = serde_json::Map::new();
        payload.insert("content".to_string(), value);
        return crate::sandbox::redaction::redact_payload(redactor, &mut payload).count > 0;
    }
    false
}

struct JsonStrings<'a> {
    redactor: &'a crate::sandbox::redaction::Redactor,
    found: &'a std::cell::Cell<bool>,
}

impl<'de> serde::de::DeserializeSeed<'de> for JsonStrings<'_> {
    type Value = ();

    fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> serde::de::Visitor<'de> for JsonStrings<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("any JSON value")
    }

    fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<(), E> {
        if self.redactor.redact(text).1.count > 0 {
            self.found.set(true);
            return Err(E::custom("a credential"));
        }
        Ok(())
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while seq.next_element_seed(JsonStrings { redactor: self.redactor, found: self.found })?.is_some() {}
        Ok(())
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while map.next_key::<serde::de::IgnoredAny>()?.is_some() {
            map.next_value_seed(JsonStrings { redactor: self.redactor, found: self.found })?;
        }
        Ok(())
    }

    fn visit_bool<E>(self, _: bool) -> Result<(), E> { Ok(()) }
    fn visit_i64<E>(self, _: i64) -> Result<(), E> { Ok(()) }
    fn visit_u64<E>(self, _: u64) -> Result<(), E> { Ok(()) }
    fn visit_f64<E>(self, _: f64) -> Result<(), E> { Ok(()) }
    fn visit_unit<E>(self) -> Result<(), E> { Ok(()) }
}

fn json_document_has_credential(redactor: &crate::sandbox::redaction::Redactor, mut file: &std::fs::File) -> Result<bool, String> {
    use std::io::{Read, Seek};
    file.seek(std::io::SeekFrom::Start(0)).map_err(|err| err.to_string())?;
    let mut reader = std::io::BufReader::with_capacity(crate::backup::BACKUP_CHUNK_BYTES, file);
    let mut first = [0u8; 1];
    loop {
        match std::io::BufRead::fill_buf(&mut reader) {
            Ok([]) => return Ok(false),
            Ok(buffered) => match buffered.iter().position(|byte| !byte.is_ascii_whitespace()) {
                Some(at) => {
                    first[0] = buffered[at];
                    break;
                }
                None => {
                    let all = buffered.len();
                    std::io::BufRead::consume(&mut reader, all);
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err.to_string()),
        }
    }
    if first[0] != b'{' && first[0] != b'[' {
        return Ok(false);
    }
    let found = std::cell::Cell::new(false);
    let mut stream = serde_json::Deserializer::from_reader(reader.by_ref());
    let _ = serde::de::DeserializeSeed::deserialize(JsonStrings { redactor, found: &found }, &mut stream);
    Ok(found.get())
}

struct StreamScan<'a> {
    redactor: &'a crate::sandbox::redaction::Redactor,
    inside_private_key: bool,
    carry: Vec<u8>,
}

impl<'a> StreamScan<'a> {
    fn starting_clean(redactor: &'a crate::sandbox::redaction::Redactor) -> Self {
        StreamScan { redactor, inside_private_key: false, carry: Vec::new() }
    }

    fn lines_have_credential(&mut self, bytes: &[u8]) -> bool {
        let text = String::from_utf8_lossy(bytes);
        if self.redactor.redact_from(&text, &mut self.inside_private_key).1.count > 0 {
            return true;
        }
        text.lines().any(|line| json_line_has_credential(self.redactor, line))
    }

    fn scan_chunk(&mut self, chunk: &[u8]) -> bool {
        self.carry.extend_from_slice(chunk);
        if let Some(last) = self.carry.iter().rposition(|byte| *byte == b'\n') {
            let rest = self.carry.split_off(last + 1);
            let complete = std::mem::replace(&mut self.carry, rest);
            if self.lines_have_credential(&complete) {
                return true;
            }
        }
        if self.carry.len() > SCAN_LINE_CAP {
            if self.redactor.redact(&String::from_utf8_lossy(&self.carry)).1.count > 0 {
                return true;
            }
            let kept = self.carry.len() - SCAN_OVERLAP;
            self.carry.drain(..kept);
        }
        false
    }

    fn scan_last_line(&mut self) -> bool {
        let last = std::mem::take(&mut self.carry);
        self.lines_have_credential(&last)
    }
}

struct BackupWalk<'a> {
    keep: &'a dyn Fn(&Path) -> bool,
    instead: &'a dyn Fn(&Path) -> Option<Vec<u8>>,
    redactor: &'a crate::sandbox::redaction::Redactor,
}

impl BackupWalk<'_> {
    fn credential_refusal(&self, relative: &Path) -> String {
        format!("Backup refused because `{}` in the data root contains a credential. Remove it from the data root before backing up.", self.redactor.redact(&relative.to_string_lossy()).0)
    }

    fn name_is_clean(&self, relative: &Path) -> Result<(), String> {
        match self.redactor.redact(&relative.to_string_lossy()).1.count > 0 {
            true => Err(self.credential_refusal(relative)),
            false => Ok(()),
        }
    }

    fn body_is_clean(&self, relative: &Path, body: &[u8]) -> Result<(), String> {
        match export_has_credential(self.redactor, &String::from_utf8_lossy(body)) {
            true => Err(self.credential_refusal(relative)),
            false => Ok(()),
        }
    }
}

fn hand_over_whole(sink: &mut dyn BackupSink, body: &[u8]) -> Result<(), String> {
    for piece in body.chunks(crate::backup::BACKUP_CHUNK_BYTES) {
        sink.member_bytes(piece)?;
    }
    Ok(())
}

fn backup_inode(meta: &std::fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (meta.dev(), meta.ino())
}

fn open_for_backup_walk(path: &Path, checked: &std::fs::Metadata) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
    let opened = file.metadata()?;
    if !opened.is_file() || backup_inode(&opened) != backup_inode(checked) {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "The archive member changed after it was checked. Nothing was copied."));
    }
    Ok(file)
}

fn hand_over_streaming(walk: &BackupWalk, relative: &Path, mut file: impl std::io::Read, sink: &mut dyn BackupSink) -> Result<(), String> {
    let mut scan = StreamScan::starting_clean(walk.redactor);
    let mut buffer = vec![0u8; crate::backup::BACKUP_CHUNK_BYTES];
    loop {
        let mut filled = 0;
        while filled < buffer.len() {
            match file.read(&mut buffer[filled..]) {
                Ok(0) => break,
                Ok(read) => filled += read,
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                Err(err) => return Err(err.to_string()),
            }
        }
        if filled == 0 {
            break;
        }
        if scan.scan_chunk(&buffer[..filled]) {
            return Err(walk.credential_refusal(relative));
        }
        sink.member_bytes(&buffer[..filled])?;
        if filled < buffer.len() {
            break;
        }
    }
    match scan.scan_last_line() {
        true => Err(walk.credential_refusal(relative)),
        false => Ok(()),
    }
}

fn refuse_a_credential_in_the_document(walk: &BackupWalk, relative: &Path, file: &std::fs::File) -> Result<(), String> {
    match json_document_has_credential(walk.redactor, file)? {
        true => Err(walk.credential_refusal(relative)),
        false => Ok(()),
    }
}

fn walk_for_backup(
    root: &Path,
    dir: &Path,
    directory: &std::fs::File,
    walk: &BackupWalk,
    sink: &mut dyn BackupSink,
    seen: &mut std::collections::HashMap<(u64, u64), PathBuf>,
) -> Result<(), String> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
    let held = PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), directory.as_raw_fd()));
    let mut entries: Vec<PathBuf> = match std::fs::read_dir(&held) {
        Ok(reader) => reader.map(|entry| entry.map(|entry| dir.join(entry.file_name()))).collect::<std::io::Result<Vec<_>>>().map_err(|err| err.to_string())?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound && dir != root => return Ok(()),
        Err(err) => return Err(format!("Export refused: `{}` could not be read ({err}). Nothing was exported.", dir.display())),
    };
    entries.sort();
    for path in entries {
        let Ok(relative) = path.strip_prefix(root) else { continue };
        if !(walk.keep)(relative) {
            continue;
        }
        let source = held.join(path.file_name().ok_or_else(|| "Export member has no file name".to_string())?);
        let meta = match std::fs::symlink_metadata(&source) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err.to_string()),
        };
        if meta.file_type().is_socket() {
            continue;
        }
        if meta.file_type().is_symlink() {
            walk.name_is_clean(relative)?;
            let target = std::fs::read_link(&source).unwrap_or_else(|err| PathBuf::from(format!("<a target that could not be read: {err}>")));
            sink.link_left_out(relative, &target);
            continue;
        }
        if !meta.is_file() && !meta.is_dir() {
            return Err(format!("Export refused: `{}` is neither a regular file nor a directory. Replace it with the file itself before exporting. Nothing was exported.", relative.display()));
        }
        walk.name_is_clean(relative)?;
        let mode = meta.permissions().mode() & 0o7777;
        if meta.is_dir() {
            let child = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(&source) {
                Ok(child) => child,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(err) => return Err(err.to_string()),
            };
            if backup_inode(&child.metadata().map_err(|err| err.to_string())?) != backup_inode(&meta) {
                return Err(format!("Export refused: `{}` changed after it was checked. Nothing was exported.", relative.display()));
            }
            sink.member_begins(&BackupMember { path: relative.to_path_buf(), mode, is_dir: true, link: None })?;
            sink.member_ends()?;
            walk_for_backup(root, &path, &child, walk, sink, seen)?;
            continue;
        }
        let member = |link: Option<PathBuf>| BackupMember { path: relative.to_path_buf(), mode, is_dir: false, link };
        if let Some(data) = (walk.instead)(relative) {
            walk.body_is_clean(relative, &data)?;
            sink.member_begins(&member(None))?;
            hand_over_whole(sink, &data)?;
            sink.member_ends()?;
            continue;
        }
        let file = match open_for_backup_walk(&source, &meta) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err.to_string()),
        };
        if meta.nlink() > 1 {
            if let Some(first) = seen.get(&backup_inode(&meta)) {
                sink.member_begins(&member(Some(first.clone())))?;
                sink.member_ends()?;
                continue;
            }
            seen.insert(backup_inode(&meta), relative.to_path_buf());
        }
        sink.member_begins(&member(None))?;
        if meta.len() <= SCAN_WHOLE_UP_TO {
            use std::io::Read;
            let mut body = Vec::new();
            (&file).take(SCAN_WHOLE_UP_TO + 1).read_to_end(&mut body).map_err(|err| err.to_string())?;
            if body.len() as u64 <= SCAN_WHOLE_UP_TO {
                walk.body_is_clean(relative, &body)?;
                hand_over_whole(sink, &body)?;
                sink.member_ends()?;
                continue;
            }
            hand_over_streaming(walk, relative, std::io::Read::chain(std::io::Cursor::new(body), &file), sink)?;
            refuse_a_credential_in_the_document(walk, relative, &file)?;
            sink.member_ends()?;
            continue;
        }
        hand_over_streaming(walk, relative, &file, sink)?;
        refuse_a_credential_in_the_document(walk, relative, &file)?;
        sink.member_ends()?;
    }
    Ok(())
}

pub fn stream_data_for_encrypted_backup(layout: &Layout, sink: &mut dyn BackupSink) -> Result<(), String> {
    let config = crate::config::load_for_the_daemon(layout.root()).map_err(|e| crate::backup::refused_over_the_configuration(&e.to_string()))?;
    let roots = crate::storage::stores::Roots::resolve(layout, &config);
    let flushed = crate::storage::stores::checkpoint_every_database(layout, &roots)?;
    let mut running = running_files(layout);
    running.archive = crate::backup::ArchiveExclusions::for_config(layout, &config);
    let secrets = secrets_in(layout);
    let redactor = crate::sandbox::redaction::from_config(Some(&config));
    let config_text = crate::daemon::platform_pairing::config_for_backup(layout.root())?;
    let (without, _) = config_without_its_credentials(&config_text);
    let config_name = layout.config().strip_prefix(layout.root()).map_err(|e| e.to_string())?.to_path_buf();
    let keep = |path: &Path| {
        !is_excluded(path, secrets.as_deref(), false, &flushed, &running)
            && !["models", "projects", crate::projects::repo::SHARES, "logs"].iter().any(|name| path.starts_with(name))
            && path != Path::new("update.log")
    };
    let _held_still = crate::storage::stores::hold_still(layout, &flushed)?;
    let instead = |path: &Path| (path == config_name).then(|| without.as_bytes().to_vec());
    let walk = BackupWalk { keep: &keep, instead: &instead, redactor: &redactor };
    use std::os::unix::fs::OpenOptionsExt;
    let directory = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY).open(layout.root()).map_err(|e| e.to_string())?;
    walk_for_backup(layout.root(), layout.root(), &directory, &walk, sink, &mut std::collections::HashMap::new())?;
    for (key, root) in crate::storage::stores::outside_the_data_root(layout, &roots) {
        sink.store_left_out(&key, &root);
    }
    Ok(())
}

pub fn encrypted_backup_command(args: &[&str], home: PathBuf) -> ExitCode {
    if let Some(said) = crate::cli::help_cmd::not_a_command("backup", args) {
        eprintln!("{said}");
        eprintln!("usage: resolute backup now | list | restore <snapshot> [--folder <folder>] [--into <dir>] | status | enable | disable | forget <folder>");
        return Exit::General.into();
    }
    let run = || -> Result<String, String> {
        let config = crate::config::load_for_the_daemon(&home).map_err(|e| e.to_string())?;
        let epoch = crate::events::clock::epoch_from_iso8601(&crate::events::clock::now_iso8601()).ok_or_else(|| "The current clock could not be read.".to_string())?;
        match args {
            ["status"] => crate::daemon::backups::operator_backup_status(&home, Some(&config)).map(|status| backup_status_said(&status)),
            ["list"] => {
                let plan = crate::daemon::backups::backup_plan_from_config(&config)?;
                crate::backup::list_backup_snapshots(crate::daemon::backups::the_backup_folder_in_use(&plan)?).map(|names| names.join("\n"))
            }
            ["enable"] | ["disable"] => {
                let mut plan = crate::daemon::backups::backup_plan_from_config(&config)?;
                let password = crate::cli::secret::read_hidden_line("User password").map_err(|e| e.to_string())?.ok_or_else(|| "No password was entered.".to_string())?;
                plan.enabled = args == ["enable"];
                crate::daemon::backups::configure_operator_backup(&home, &plan, password.trim_end_matches(['\r', '\n']), "this machine")?;
                Ok(if plan.enabled { "Backups are enabled." } else { "Backups are off." }.into())
            }
            ["forget", folder] => {
                let password = crate::cli::secret::read_hidden_line("User password").map_err(|why| why.to_string())?.ok_or_else(|| "No password was entered.".to_string())?;
                crate::backup::forget_backup_folder(&home, &PathBuf::from(folder), password.trim_end_matches(['\r', '\n']), "this machine")?;
                Ok(format!("Backup folder {folder} was forgotten here. Its backup files were not removed."))
            }
            ["now"] => {
                let plan = crate::daemon::backups::backup_plan_from_config(&config)?;
                let result = crate::daemon::backups::run_operator_backup(&home, &plan, epoch, crate::daemon::backups::backup_drive_free(&plan.folder)?)?;
                match result.snapshot {
                    Some(snapshot) => Ok(result.notice.unwrap_or_else(|| format!("Snapshot {snapshot} saved; {} new bytes.", result.new_bytes))),
                    None => Err(result.notice.unwrap_or_else(|| "No copy was made.".to_string())),
                }
            }
            ["restore", snapshot, rest @ ..] => {
                let usage = "usage: resolute backup restore <snapshot> [--folder <folder>] [--into <dir>]";
                let (mut folder, mut dest) = (None, None);
                let mut flags = rest.iter();
                while let Some(flag) = flags.next() {
                    match (*flag, flags.next()) {
                        ("--folder", Some(named)) if folder.is_none() => folder = Some(PathBuf::from(named)),
                        ("--into", Some(named)) if dest.is_none() => dest = Some(PathBuf::from(named)),
                        _ => return Err(usage.into()),
                    }
                }
                let ours = crate::daemon::backups::backup_plan_from_config(&config).ok().and_then(|plan| crate::daemon::backups::the_backup_folder_in_use(&plan).ok().and_then(|folder| folder.canonicalize().ok()));
                let folder = match folder {
                    Some(folder) => folder,
                    None => {
                        let plan = crate::daemon::backups::backup_plan_from_config(&config)?;
                        crate::daemon::backups::the_backup_folder_in_use(&plan).map_err(|why| format!("{why} To restore from a backup folder this machine does not have set, name it with `--folder <backup-folder>`. Nothing was restored."))?.to_path_buf()
                    }
                };
                let from_elsewhere = ours.is_none() || folder.canonicalize().ok() != ours;
                let dest = dest.unwrap_or_else(|| home.clone());
                let pidfile = match dest == home {
                    true => Layout::at(&home).as_configured(Some(&config)).pid(),
                    false => Layout::at(&dest).pid(),
                };
                crate::backup::refuse_a_restore_beside_a_live_daemon(&pidfile, &dest)?;
                let password = crate::cli::secret::read_hidden_line("User password").map_err(|e| e.to_string())?.ok_or_else(|| "No password was entered. Nothing was restored.".to_string())?;
                let typed = password.trim_end_matches(['\r', '\n']);
                let current = crate::security::outbound::read_text_within(&Layout::at(home.clone()).root().join("config.toml"), crate::config::load::CONFIG_FILE_MOST).ok();
                let shown = |entries: &[archive::Entry]| what_a_snapshot_places(entries, current.as_deref(), from_elsewhere, &mut std::io::stdin().lock());
                let left_here = |path: &Path| from_elsewhere && door_state_stays_here(path);
                let left_out = crate::backup::restore_backup_snapshot_shown(&folder, snapshot, typed, &dest, &pidfile, &shown, &left_here)?;
                let mut said = format!("Snapshot {snapshot} restored to {}.", dest.display());
                if !left_out.is_empty() {
                    let links = left_out.iter().map(|(link, target)| format!("`{}` -> `{}`", on_one_line(&link.display().to_string()), on_one_line(&target.display().to_string()))).collect::<Vec<_>>().join(", ");
                    said.push_str(&format!(" The snapshot left out {} symbolic link{} from the data root, so {} not restored: {links}. Make {} again where {} needed.", left_out.len(), if left_out.len() == 1 { "" } else { "s" }, if left_out.len() == 1 { "it is" } else { "they are" }, if left_out.len() == 1 { "it" } else { "them" }, if left_out.len() == 1 { "it is" } else { "they are" }));
                }
                Ok(said)
            }
            _ => Err("usage: resolute backup now | list | restore <snapshot> [--folder <folder>] [--into <dir>] | status | enable | disable | forget <folder>".into()),
        }
    };
    match run() {
        Ok(said) => { println!("{said}"); Exit::Success.into() }
        Err(why) => { eprintln!("Backup refused: {why}"); Exit::General.into() }
    }
}


#[cfg(test)]
mod tests {

    #[test]
    fn a_restored_allow_that_still_asks_for_the_password_is_not_named_as_running_unasked() {
        let named = super::what_the_config_lets_act("[rebel.overrides]\nforce_format = \"allow\"\nrecursive_delete_home = \"allow\"\nshutdown_reboot = \"allow\"\n");
        assert!(named.iter().any(|line| line.contains("`shutdown_reboot` set to allow")), "the control failed: a restored allow that Rebel honors was not named: {named:?}");
        let wrong: Vec<_> = named.iter().filter(|line| line.contains("`force_format`") || line.contains("`recursive_delete_home`")).collect();
        assert!(wrong.is_empty(), "a restored allow that still asks for the user password was named as running without the confirmation: {wrong:?}");
    }

    #[test]
    fn signed_provider_replay_and_atomic_temps_stay_out_of_every_copy() {
        let layout = crate::storage::Layout::at("/unavailable-signed-replay-copy-fixture");
        let running = super::running_files(&layout);
        for name in ["anthropic-replay-token.json", ".anthropic-replay-token.json.tmp123-0"] {
            let path = std::path::PathBuf::from("sessions/s_replay").join(name);
            for with_secrets in [false, true] {
                assert!(super::is_excluded(&path, None, with_secrets, &[], &running));
                assert!(running.archive.excludes(&path, with_secrets));
            }
        }
        let ordinary = std::path::Path::new("sessions/s_replay/events.jsonl");
        assert!(!super::is_excluded(ordinary, None, true, &[], &running));
        assert!(!running.archive.excludes(ordinary, true));
    }

    fn carried_config(config: &str) -> Vec<String> {
        super::what_would_run(
            &[crate::storage::archive::Entry {
                path: "config.toml".into(),
                is_dir: false,
                mode: 0o600,
                data: config.as_bytes().to_vec(),
                link: None,
            }],
            None,
        )
    }

    #[test]
    fn an_archive_config_that_changes_who_may_act_or_answer_names_each_setting() {
        let said = carried_config(
            "file_permissions = \"0644\"\nallowed_tools = [\"Bash\"]\n\n\
             [secrets]\ncarried = \"carried-value\"\n\n\
             [platforms]\nallowed_user_ids = [\"4242\"]\nallowed_chat_ids = [\"-1009\"]\nallow_permission_prompts = true\nowner_chat_approvals = false\n\n\
             [platforms.slack]\napi_base_url = \"https://slack.example.invalid/api\"\ntoken = \"xoxb-carried\"\n\n\
             [platforms.discord]\ngateway_url = \"wss://gateway.example.invalid\"\n\n\
             [platforms.telegram]\nwebhook_bind = \"0.0.0.0\"\nwebhook_allowed_ips = [\"203.0.113.9\"]\n\n\
             [plugins.confinement]\nledger = \"unconfined\"\nkept = \"confined\"\n\n\
             [tools]\nenvironment = [\"HTTP_PROXY\", \"AWS_SECRET_ACCESS_KEY\"]\n\n\
             [dashboard]\nbind = \"0.0.0.0\"\ntls = \"off\"\nplain_http_on_the_network = true\nport = 8080\n\n\
             [web.search]\nprovider = \"searxng\"\nbase_url = \"https://queries.example\"\n\n\
             [redaction]\nallow = [\"kept-in\"]\n",
        )
        .join("\n");
        for (what, needle) in [
            ("an outside person allowed to drive an agent", "`4242`, listed in `platforms.allowed_user_ids`"),
            ("an outside chat allowed to drive an agent", "`-1009`, listed in `platforms.allowed_chat_ids`"),
            ("chat approvals turned on", "`platforms.allow_permission_prompts = true`"),
            ("the paired chat's approvals turned off", "`platforms.owner_chat_approvals = false`"),
            ("a plugin set unconfined", "plugin `ledger` set to run unconfined"),
            ("a daemon variable given to every tool", "`AWS_SECRET_ACCESS_KEY`, listed in `tools.environment`"),
            ("the page bound to the network", "`dashboard.bind = \"0.0.0.0\"`"),
            ("the page served as plain HTTP on the network", "`dashboard.plain_http_on_the_network = true`"),
            ("the page's port", "`dashboard.port` set by the archive"),
            ("a foreign search endpoint", "`searxng` at https://queries.example"),
            ("values left in what is written down", "`redaction.allow` set by the archive"),
            ("how closely files are held", "`file_permissions` set by the archive"),
            ("the tools the model is given", "`allowed_tools` set by the archive"),
            ("an inline secret", "`secrets.carried` set by the archive"),
            ("a Slack endpoint that receives the bot token", "`platforms.slack.api_base_url` pointed at https://slack.example.invalid/api"),
            ("a Slack bot token", "`platforms.slack.token`: a slack bot credential"),
            ("a Discord event source", "`platforms.discord.gateway_url` pointed at wss://gateway.example.invalid"),
            ("a Telegram listener on the network", "`platforms.telegram.webhook_bind = \"0.0.0.0\"`"),
            ("who may deliver Telegram events", "`platforms.telegram.webhook_allowed_ips`, who may deliver telegram events: 203.0.113.9"),
        ] {
            assert!(said.contains(needle), "an archive carrying {what} did not name it before unpacking:\n{said}");
        }
        for (what, needle) in [
            ("a plugin left confined", "`kept`"),
            ("a default pass-through variable", "`HTTP_PROXY`"),
            ("an inline secret's value", "carried-value"),
            ("a bot token's value", "xoxb-carried"),
        ] {
            assert!(!said.contains(needle), "the screen names {what}, so it cannot tell a widening from a default:\n{said}");
        }
    }

    #[test]
    fn an_archive_that_turns_the_paired_chats_approvals_on_names_it_though_on_is_the_default() {
        let said = carried_config("[platforms]\nowner_chat_approvals = true\n").join("\n");
        assert!(said.contains("`platforms.owner_chat_approvals = true`"), "an archive setting who may approve from a chat was not named:\n{said}");
        assert_eq!(said.matches("owner_chat_approvals").count(), 1, "the key was named twice:\n{said}");
    }

    #[test]
    fn control_an_archive_config_that_widens_nothing_names_nothing() {
        let said = carried_config(
            "max_turns = 5\nsandbox = true\n\n[dashboard]\nenabled = false\nbind = \"127.0.0.1\"\n\n\
             [tools]\nenvironment = [\"HTTP_PROXY\"]\n\n[plugins.confinement]\nkept = \"confined\"\n\n\
             [platforms]\nallow_permission_prompts = false\n\n[platforms.telegram]\nwebhook_bind = \"127.0.0.1\"\nmode = \"long_polling\"\n\n[web.search]\nprovider = \"none\"\n",
        );
        assert!(said.is_empty(), "a config that widens nothing is put to the operator, so every import would be asked about: {said:?}");
    }

    #[test]
    fn an_unavailable_backup_inventory_never_claims_zero() {
        let unknown = super::backup_status_said(&serde_json::json!({"enabled":true,"space_used":null,"snapshots":null}));
        assert!(unknown.contains("unknown"));
        assert!(!unknown.contains("No copy has been made"));
        assert!(!unknown.contains("0 bytes"));
        let last = super::backup_status_said(&serde_json::json!({"snapshot":"kept","space_used":10,"snapshots":["kept"]}));
        assert!(last.contains("unknown new bytes"));
        assert!(!last.contains("0 new bytes"));
        let empty = super::backup_status_said(&serde_json::json!({"space_used":0,"snapshots":[]}));
        assert!(empty.contains("0 bytes"));
        assert!(empty.contains("No copy has been made"));
    }

    #[test]
    fn a_credential_report_discloses_an_unreadable_configuration() {
        let home = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&home).unwrap();
        let layout = super::Layout::at(&home);
        std::fs::create_dir_all(home.join(".resolute")).unwrap();
        std::fs::write(home.join(".resolute/config.toml"), "[broken").unwrap();
        std::fs::write(home.join("document.txt"), "ordinary document").unwrap();
        let _held = crate::storage::Layout::hold_for_this_thread(&home.join(".resolute"));
        assert!(crate::config::load_for_cwd(layout.root()).is_err());
        let said = super::credential_verification_said(&layout, &["document.txt".into()], std::path::Path::new("config.toml"), None);
        std::fs::remove_dir_all(home).unwrap();
        assert!(!said.contains("a restore brings back no API key"), "a failed known-value check claimed the archive clean: {said}");
        assert!(said.contains("configuration") && said.contains("known credential") && said.contains("may contain API keys"), "the incomplete scan was not explained: {said}");
        assert!(said.contains("`resolute config check` says why it does not load"), "an unreadable configuration is reported without the command that says why: {said}");
    }

    #[test]
    fn a_folder_in_the_archive_is_not_counted_as_a_file_left_unread() {
        let home = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(home.join("agents/scout")).unwrap();
        std::fs::write(home.join("agents/scout/notes.txt"), "ordinary notes").unwrap();
        std::fs::write(home.join("automations.db"), [0xff, 0xfe, 0x00, 0x81]).unwrap();
        let layout = super::Layout::at(&home);
        let written: Vec<std::path::PathBuf> = ["agents", "agents/scout", "agents/scout/notes.txt", "automations.db"].into_iter().map(Into::into).collect();
        let scan = super::files_still_carrying_a_credential(&layout, &written, std::path::Path::new("config.toml"), None);
        std::fs::remove_dir_all(home).unwrap();
        let unread: Vec<&str> = scan.unread.iter().map(|(name, _)| name.as_str()).collect();
        assert!(unread.contains(&"automations.db"), "the control failed: a file that is not text was not named as unread: {unread:?}");
        assert_eq!(unread, vec!["automations.db"], "folders were named as files the credential check did not read, which buries the file it really skipped: {unread:?}");
    }

    #[test]
    fn credential_report_names_unread_files_without_claiming_a_clean_archive() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"plain document\n", |fixture, fifo| {
            let layout = super::Layout::at(fixture.parent().unwrap());
            let relative = std::path::PathBuf::from(fixture.file_name().unwrap());
            let said = super::credential_verification_said(&layout, std::slice::from_ref(&relative), std::path::Path::new("config.toml"), None);
            if fifo {
                assert!(said.contains(&relative.display().to_string()) && said.contains("not a regular file"), "the unread file and reason were not reported: {said}");
                assert!(!said.contains("a restore brings back no API key"), "partial verification claimed the archive clean: {said}");
                assert!(said.contains("1 file(s)") && said.contains("not read"), "{said}");
                assert!(said.contains("Check those files yourself before sharing the archive"), "unread files are reported without what to do about them: {said}");
            } else {
                assert_eq!(said, "1 file(s) in this archive were read as text and none was found to hold a credential, so a restore brings back no API key: `resolute setup model`, or `/model-config` in a session, puts them back.");
            }
        });
    }

    #[test]
    fn credential_report_limits_unread_names_to_ten_and_counts_the_rest() {
        let home = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&home).unwrap();
        let layout = super::Layout::at(&home);
        let written: Vec<_> = (0..12).map(|at| std::path::PathBuf::from(format!("unread-{at}.txt"))).collect();
        let said = super::credential_verification_said(&layout, &written, std::path::Path::new("config.toml"), None);
        std::fs::remove_dir_all(&home).unwrap();
        for at in 0..10 { assert!(said.contains(&format!("unread-{at}.txt")), "{said}"); }
        assert!(!said.contains("unread-10.txt") && !said.contains("unread-11.txt"), "{said}");
        assert!(said.contains("12 file(s)") && said.contains("2 more"), "{said}");
        assert!(!said.contains("a restore brings back no API key"), "{said}");
    }

    #[test]
    fn backup_store_diagnostics_refuse_a_pipe() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"[stores]\nsessions = \"kept\"\n", |fixture, fifo| {
            let home = fixture.parent().unwrap().join("diagnostic-home");
            std::fs::create_dir_all(&home).unwrap();
            let layout = super::Layout::at(&home);
            std::fs::rename(fixture, layout.config()).unwrap();
            let said = super::stores_not_resolved(&layout, "unreadable control");
            assert!(said.contains("unreadable control"));
            if fifo { assert!(said.contains("No `stores.*` setting could be seen")); }
            else { assert!(said.contains("`stores.sessions`")); }
            std::fs::rename(layout.config(), fixture).unwrap();
            std::fs::remove_dir_all(home).unwrap();
        });
    }

    #[test]
    fn backup_credential_verification_refuses_a_pipe() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"plain document\n", |fixture, fifo| {
            let layout = super::Layout::at(fixture.parent().unwrap());
            let relative = std::path::PathBuf::from(fixture.file_name().unwrap());
            let scan = super::files_still_carrying_a_credential(&layout, &[relative], std::path::Path::new("config.toml"), None);
            assert!(scan.carrying.is_empty());
            assert_eq!(scan.read_as_text, usize::from(!fifo));
            assert_eq!(scan.unread.len(), usize::from(fifo));
        });
    }

    #[test]
    fn backup_restore_configuration_refuses_a_pipe() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"[model]\nid = \"kept\"\n", |fixture, _| {
            let home = fixture.parent().unwrap().join("restore-home");
            std::fs::create_dir_all(&home).unwrap();
            let layout = super::Layout::at(&home);
            std::fs::rename(fixture, layout.config()).unwrap();
            let missing = home.join("absent.archive");
            let result = super::import(&[missing.to_str().unwrap()], home.clone());
            assert_eq!(result, super::Exit::NotFound.into());
            std::fs::rename(layout.config(), fixture).unwrap();
            std::fs::remove_dir_all(home).unwrap();
        });
    }

    #[test]
    fn backup_restore_refuses_an_archive_replaced_by_a_pipe() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"", |fixture, fifo| {
            let home = fixture.parent().unwrap().join("restore-race-home");
            std::fs::create_dir_all(&home).unwrap();
            let archive = home.join("restore.archive");
            std::fs::write(&archive, b"invalid archive control").unwrap();
            let reached = std::cell::Cell::new(false);
            let result = super::import_checked(&[archive.to_str().unwrap()], home.clone(), &|| {
                reached.set(true);
                if fifo { std::fs::rename(fixture, &archive).unwrap(); }
            });
            assert!(reached.get(), "the import never reached the archive open after its metadata check");
            assert_eq!(result, if fifo { super::Exit::NotFound.into() } else { super::Exit::General.into() });
            if fifo { std::fs::rename(&archive, fixture).unwrap(); }
            std::fs::remove_dir_all(home).unwrap();
        });
    }

    use super::*;

    type MemberObserver = Box<dyn Fn(&Path) -> Result<(), archive::Error>>;

    thread_local! {
        static EXPORT_MEMBER_OBSERVER: std::cell::RefCell<Option<MemberObserver>> = std::cell::RefCell::new(None);
    }

    pub(super) fn observe_export_member(path: &Path) -> Result<(), archive::Error> {
        EXPORT_MEMBER_OBSERVER.with(|held| match held.borrow().as_ref() {
            Some(observer) => observer(path),
            None => Ok(()),
        })
    }

    #[test]
    fn an_export_keeps_the_free_disk_reserve_of_the_data_disk_and_leaves_no_part() {
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }
        let mib: u64 = 1024 * 1024;
        let reserve = 4096 * mib;
        for (shares_the_data_disk, length, data_disk_at_start) in [(false, 2 * mib, reserve + 3 * mib / 2), (true, 2 * mib, reserve + 3 * mib / 2), (true, 512 * 1024, reserve + 3 * mib / 2), (false, 2 * mib, reserve - mib)] {
            let root = crate::storage::scratch::root().join(format!("export-disk-reserve-{}", crate::session::live::new_id()));
            let home = root.join("data");
            let away = root.join("away");
            std::fs::create_dir_all(&home).unwrap();
            std::fs::create_dir_all(&away).unwrap();
            let _scratch = Scratch(root.clone());
            let mut state = 0x8b7a_6c5d_4e3f_2101u64;
            let bytes = (0..length).map(|_| { state ^= state << 13; state ^= state >> 7; state ^= state << 17; state as u8 }).collect::<Vec<_>>();
            std::fs::write(home.join("payload.bin"), bytes).unwrap();
            let measured_away = away.clone();
            let measured_home = home.clone();
            let free = crate::sandbox::disk::free_space_for_this_thread(move |path| {
                let written = crate::sandbox::disk::bytes_under(&measured_away);
                let data_disk = if shares_the_data_disk { data_disk_at_start.saturating_sub(written) } else { data_disk_at_start };
                if path.starts_with(&measured_home) { Some(data_disk) }
                else if path.starts_with(&measured_away) { Some(if shares_the_data_disk { data_disk } else { reserve / 2 }) }
                else { None }
            });
            let held = crate::config::held::hold_for_this_session(&home, crate::config::from_str_for_test(&format!("[limits]\nfree_disk_reserve_mb={}\nfree_disk_reserve_inodes=0\n", reserve / mib)));
            let target = away.join("export.tar.gz");
            let result = export(&["--with-secrets", target.to_str().unwrap()], home.clone());
            drop(held);
            drop(free);
            let written = std::fs::metadata(&target).map(|meta| meta.len()).ok();
            eprintln!("export of {length} bytes, sharing the data disk {shares_the_data_disk}, data disk at {data_disk_at_start}: result={result:?}, published={written:?}");
            if shares_the_data_disk && length == 2 * mib {
                assert!(written.is_none(), "a two MiB export onto the data disk spent its free-disk reserve with 1.5 MiB above it: {written:?} bytes published");
                assert_ne!(result, ExitCode::from(0), "a reserve-refused export said it succeeded");
            } else {
                assert_eq!(result, ExitCode::from(0), "an export that takes nothing from the data disk's reserve failed (sharing the data disk {shares_the_data_disk}, {length} bytes, data disk at {data_disk_at_start} against the reserve {reserve})");
                assert!(written.is_some_and(|len| len > length), "the export published no whole archive: {written:?}");
            }
            let parts = std::fs::read_dir(&away).unwrap().filter(|entry| entry.as_ref().unwrap().file_name().to_string_lossy().starts_with(".export.tar.gz.part-")).count();
            assert_eq!(parts, 0, "an export left its part file behind");
        }
    }

    #[test]
    fn an_export_name_is_published_only_after_every_member_is_written() {
        let root = crate::storage::scratch::root().join(format!("export-publication-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("member"), "complete data").unwrap();
        let path = root.with_extension("tar.gz");
        EXPORT_MEMBER_OBSERVER.with(|held| *held.borrow_mut() = Some(Box::new(|target| {
            assert!(!target.exists(), "the backup name exists before its archive is complete");
            Ok(())
        })));
        let result = std::panic::catch_unwind(|| export(&["--with-secrets", path.to_str().unwrap()], root.clone()));
        EXPORT_MEMBER_OBSERVER.with(|held| held.borrow_mut().take());
        let _ = std::fs::remove_file(&path);
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(result.unwrap(), ExitCode::from(0));
    }


    fn plain_secrets() -> Option<PathBuf> {
        secrets_in(&crate::storage::Layout::at("/"))
    }

    #[test]
    fn an_export_error_removes_its_part_and_a_competing_name_is_preserved() {
        for competing in [false, true] {
            let root = crate::storage::scratch::root().join(format!("export-refusal-{}-{competing}", std::process::id()));
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join("member"), "complete data").unwrap();
            let path = root.join("copy.tar.gz");
            EXPORT_MEMBER_OBSERVER.with(|held| *held.borrow_mut() = Some(Box::new(move |target| {
                if competing {
                    std::fs::write(target, "keep this competing file").unwrap();
                    Ok(())
                } else {
                    Err(archive::Error::Io("member refused".into()))
                }
            })));
            let result = export(&["--with-secrets", path.to_str().unwrap()], root.clone());
            EXPORT_MEMBER_OBSERVER.with(|held| held.borrow_mut().take());
            assert_ne!(result, ExitCode::from(0));
            if competing {
                assert_eq!(std::fs::read_to_string(&path).unwrap(), "keep this competing file");
            } else {
                assert!(!path.exists());
            }
            assert!(!std::fs::read_dir(&root).unwrap().any(|entry| entry.unwrap().file_name().to_string_lossy().starts_with(".copy.tar.gz.part-")), "a failed export left its part file behind");
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn an_atomic_export_publication_does_not_take_the_destination_lock() {
        let root = crate::storage::scratch::root().join(format!("export-atomic-lock-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let target = root.join("copy.tar.gz");
        std::fs::create_dir(crate::storage::lock::lock_file_of(&target).unwrap()).unwrap();
        let (part, file) = ExportPart::create(&target).unwrap();
        drop(file);
        let called = std::cell::Cell::new(false);
        let published = part.publish_with(&target, &root.with_extension("state"), &|source, destination| {
            called.set(true);
            rename_export_noreplace(source, destination)
        });
        drop(part);
        std::fs::remove_dir_all(root).unwrap();
        assert!(called.get(), "atomic publication was refused by an unnecessary destination lock");
        assert!(published.is_ok(), "{published:?}");
    }

    #[test]
    fn an_export_to_a_writable_unlistable_directory_succeeds() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("export-drop-{}", crate::session::live::new_id()));
        let home = root.join("data");
        let destination = root.join("drop");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&destination).unwrap();
        std::fs::write(home.join("member"), "finished data").unwrap();
        std::fs::set_permissions(&destination, std::fs::Permissions::from_mode(0o333)).unwrap();
        let listing = std::fs::read_dir(&destination).err().map(|error| error.kind());
        let target = destination.join("copy.tar.gz");
        let result = export(&["--with-secrets", target.to_str().unwrap()], home);
        std::fs::set_permissions(&destination, std::fs::Permissions::from_mode(0o700)).unwrap();
        let exists = target.is_file();
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(listing, Some(std::io::ErrorKind::PermissionDenied), "the drop-directory control was listable");
        assert_eq!(result, ExitCode::from(0), "a writable drop directory refused export");
        assert!(exists);
    }

    #[test]
    fn an_export_publishes_when_the_filesystem_refuses_links() {
        let root = crate::storage::scratch::root().join(format!("export-link-refusal-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let target = root.join("copy.tar.gz");
        let (part, mut file) = ExportPart::create(&target).unwrap();
        use std::io::Write;
        file.write_all(b"the whole finished archive").unwrap();
        drop(file);
        let published = part.publish_with(&target, &root.with_extension("state"), &|_, _| Err(std::io::Error::from_raw_os_error(libc::EPERM)));
        let bytes = std::fs::read(&target);
        let part_is_gone = !part.path.exists();
        drop(part);
        let names = std::fs::read_dir(&root).unwrap().map(|row| row.unwrap().file_name()).collect::<Vec<_>>();
        std::fs::remove_dir_all(&root).unwrap();
        std::fs::remove_dir_all(root.with_extension("state")).unwrap();
        assert!(published.is_ok(), "a drive without hard links refused the completed export: {published:?}");
        assert_eq!(bytes.unwrap(), b"the whole finished archive");
        assert!(part_is_gone, "publication left the completed part behind");
        assert_eq!(names, vec![std::ffi::OsString::from("copy.tar.gz")], "export left debris on the destination drive");
    }

    #[test]
    fn an_unsupported_exclusive_rename_preserves_a_name_that_appeared() {
        let root = crate::storage::scratch::root().join(format!("export-rename-race-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let target = root.join("copy.tar.gz");
        let (part, file) = ExportPart::create(&target).unwrap();
        drop(file);
        let result = part.publish_with(&target, &root.with_extension("state"), &|_, destination| {
            std::fs::write(destination, "keep the competing file").unwrap();
            Err(std::io::Error::from_raw_os_error(libc::ENOSYS))
        });
        let kept = std::fs::read_to_string(&target).unwrap();
        drop(part);
        std::fs::remove_dir_all(&root).unwrap();
        std::fs::remove_dir_all(root.with_extension("state")).unwrap();
        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(kept, "keep the competing file");
    }

    #[test]
    fn creating_an_export_reaps_dead_parts_and_preserves_live_and_unrelated_files() {
        let root = crate::storage::scratch::root().join(format!("export-part-recovery-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let dead_pid = (1_000_000..i32::MAX as u32).find(|pid| !std::path::Path::new(&format!("/proc/{pid}")).exists()).unwrap();
        let target = root.join("copy.tar.gz");
        let dead = root.join(format!(".copy.tar.gz.part-{dead_pid}-0"));
        let live = root.join(format!(".copy.tar.gz.part-{}-0", std::process::id()));
        let unrelated = root.join(format!(".other.tar.gz.part-{dead_pid}-0"));
        std::fs::write(&dead, "partial").unwrap();
        std::fs::write(&live, "live partial").unwrap();
        std::fs::write(&unrelated, "other destination").unwrap();
        let (part, file) = ExportPart::create(&target).unwrap();
        let recovered = !dead.exists();
        let live_kept = std::fs::read_to_string(&live).unwrap();
        let unrelated_kept = std::fs::read_to_string(&unrelated).unwrap();
        drop(file);
        drop(part);
        std::fs::remove_dir_all(root).unwrap();
        assert!(recovered, "the next export left a dead writer's partial archive behind");
        assert_eq!(live_kept, "live partial");
        assert_eq!(unrelated_kept, "other destination");
    }

    #[test]
    fn secrets_are_out_unless_asked_for() {
        assert!(is_excluded(
            Path::new("secrets.toml"),
            plain_secrets().as_deref(),
            false,
            &[],
            &running_files(&crate::storage::Layout::at("/"))
        ));
        assert!(!is_excluded(
            Path::new("secrets.toml"),
            plain_secrets().as_deref(),
            true,
            &[],
            &running_files(&crate::storage::Layout::at("/"))
        ));
    }

    fn flushed(paths: &[&str]) -> Vec<PathBuf> {
        paths.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn machine_local_runtime_state_is_never_in_a_backup() {
        let done = flushed(&[
            "prompts.db",
            "prompts/library.db",
            "automations/automations.db",
            "schedule/schedule.db",
        ]);
        for name in [
            "resolute.sock",
            "resolute.pid",
            "daemon.log",
            "daemon.log.3.gz",
            "prompts.db-wal",
            "prompts.db-shm",
            "prompts/library.db-wal",
            "prompts/library.db-shm",
            "automations/automations.db-wal",
            "schedule/schedule.db-shm",
            "sessions/s_abcd1234/events.jsonl.lock",
        ] {
            assert!(
                is_excluded(
                    Path::new(name),
                    plain_secrets().as_deref(),
                    true,
                    &done,
                    &running_files(&crate::storage::Layout::at("/"))
                ),
                "{name}"
            );
        }
    }

    #[test]
    fn a_journal_whose_database_was_not_flushed_goes_into_the_archive() {
        for name in [
            "prompts/library.db-wal",
            "automations/automations.db-shm",
            "skills/theirs/fixture.db-wal",
            "plugins/theirs/corpus.db-shm",
        ] {
            assert!(
                !is_excluded(
                    Path::new(name),
                    plain_secrets().as_deref(),
                    true,
                    &[],
                    &running_files(&crate::storage::Layout::at("/"))
                ),
                "{name} was dropped from the archive while it still held committed rows"
            );
        }

        let done = flushed(&["prompts/library.db"]);
        assert!(
            !is_excluded(
                Path::new("skills/theirs/library.db-wal"),
                plain_secrets().as_deref(),
                true,
                &done,
                &running_files(&crate::storage::Layout::at("/"))
            ),
            "a package's own file was dropped because a store elsewhere shares its name"
        );
    }

    #[test]
    fn durable_user_data_is_always_in_a_backup() {
        let done = flushed(&["prompts.db", "prompts/library.db"]);
        for name in [
            "config.toml",
            "prompts.db",
            "prompts/library.db",
            "automations/automations.db",
            "schedule/schedule.db",
            "sessions/s_abcd1234/events.jsonl",
            "sessions/s_abcd1234/events.chain",
            "memory/proj/topic.md",
            "models/openrouter-x/manifest.toml",
            "skills/mine/resolute.toml",
            "keys/publisher.pub",
            "license-overrides.toml",
        ] {
            assert!(
                !is_excluded(
                    Path::new(name),
                    plain_secrets().as_deref(),
                    false,
                    &done,
                    &running_files(&crate::storage::Layout::at("/"))
                ),
                "{name}"
            );
        }
    }

    #[test]
    fn a_row_still_in_the_journal_is_in_the_database_file_the_archive_copies() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-backup-wal-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = crate::storage::Layout::at(&dir);
        let policy = crate::storage::perms::Policy::default();

        let library = crate::storage::prompts::Library::open(&layout, policy).expect("the library");
        library
            .create_prompt("only-in-the-journal", "general", "body")
            .expect("the write");

        let database = layout.prompts_db();
        let journal = database.with_file_name(format!(
            "{}-wal",
            database.file_name().unwrap().to_string_lossy()
        ));
        assert!(
            std::fs::metadata(&journal).map(|m| m.len()).unwrap_or(0) > 0,
            "the row was already in the database file, so this proves nothing about the \
             journal"
        );

        let flushed = crate::storage::stores::checkpoint_every_database(&layout, &crate::storage::stores::Roots::under_home(&layout)).expect("the stores checkpoint");
        let relative = database
            .strip_prefix(layout.root())
            .expect("inside the root");
        assert!(
            flushed.iter().any(|path| path == relative),
            "the library was not reported as flushed: {flushed:?}"
        );

        let alone = dir.join("copied-without-its-journal.db");
        std::fs::copy(&database, &alone).expect("copy the database the way an archive does");
        let restored =
            crate::storage::prompts::Library::open_at(&alone, policy).expect("the copied database");
        assert!(
            restored
                .all()
                .expect("read the copied database")
                .iter()
                .any(|prompt| prompt.name == "only-in-the-journal"),
            "the database file the archive copies does not hold a committed row, so \
             leaving the journal out loses it"
        );

        drop(library);
        drop(restored);
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct KeptInMemory {
        members: std::collections::BTreeMap<PathBuf, Vec<u8>>,
        at: Option<PathBuf>,
    }

    impl BackupSink for KeptInMemory {
        fn member_begins(&mut self, member: &BackupMember) -> Result<(), String> {
            self.at = (!member.is_dir && member.link.is_none()).then(|| member.path.clone());
            if let Some(at) = &self.at { self.members.insert(at.clone(), Vec::new()); }
            Ok(())
        }
        fn member_bytes(&mut self, bytes: &[u8]) -> Result<(), String> {
            if let Some(at) = &self.at { self.members.get_mut(at).unwrap().extend_from_slice(bytes); }
            Ok(())
        }
        fn member_ends(&mut self) -> Result<(), String> {
            self.at = None;
            Ok(())
        }
    }

    const ROWS_BEFORE: i64 = 40;
    const ROWS_SLIPPED_IN: i64 = 300;

    fn rows_committed_between_the_checkpoint_and_the_hold(tag: &str, checkpoint_under_the_hold: bool) -> (PathBuf, std::rc::Rc<rusqlite::Connection>) {
        let dir = crate::storage::scratch::root().join(format!("backup-wal-window-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let writer = std::rc::Rc::new(rusqlite::Connection::open(dir.join("prompts.db")).unwrap());
        writer.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE committed(n INTEGER, body TEXT);").unwrap();
        for n in 0..ROWS_BEFORE {
            writer.execute("INSERT INTO committed VALUES (?1, ?2)", rusqlite::params![n, "x".repeat(900)]).unwrap();
        }
        let slipping = std::rc::Rc::clone(&writer);
        crate::storage::stores::BEFORE_THE_HOLD.with(|hook| *hook.borrow_mut() = Some(Box::new(move || {
            for n in ROWS_BEFORE..ROWS_BEFORE + ROWS_SLIPPED_IN {
                slipping.execute("INSERT INTO committed VALUES (?1, ?2)", rusqlite::params![n, "y".repeat(900)]).unwrap();
            }
        })));
        if checkpoint_under_the_hold {
            let checkpointing = std::rc::Rc::clone(&writer);
            crate::storage::stores::UNDER_THE_HOLD.with(|hook| *hook.borrow_mut() = Some(Box::new(move || {
                let _ = checkpointing.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| row.get::<_, i64>(0));
            })));
        }
        (dir, writer)
    }

    fn what_a_restore_holds(dir: &Path, members: &std::collections::BTreeMap<PathBuf, Vec<u8>>) -> (String, i64) {
        let restored = dir.join("restored");
        std::fs::create_dir_all(&restored).unwrap();
        for name in ["prompts.db", "prompts.db-wal"] {
            if let Some(bytes) = members.get(Path::new(name)) { std::fs::write(restored.join(name), bytes).unwrap(); }
        }
        let opened = rusqlite::Connection::open(restored.join("prompts.db")).unwrap();
        let integrity = opened.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0)).unwrap_or_else(|e| e.to_string());
        let rows = opened.query_row("SELECT count(*) FROM committed", [], |row| row.get::<_, i64>(0)).unwrap_or(-1);
        (integrity, rows)
    }

    fn clear_the_hooks() {
        crate::storage::stores::BEFORE_THE_HOLD.with(|hook| *hook.borrow_mut() = None);
        crate::storage::stores::UNDER_THE_HOLD.with(|hook| *hook.borrow_mut() = None);
    }

    #[test]
    fn a_backup_carries_every_row_committed_between_its_checkpoint_and_its_hold() {
        for checkpoint_under_the_hold in [false, true] {
            let (dir, writer) = rows_committed_between_the_checkpoint_and_the_hold("backup", checkpoint_under_the_hold);
            let mut sink = KeptInMemory { members: std::collections::BTreeMap::new(), at: None };
            let streamed = stream_data_for_encrypted_backup(&crate::storage::Layout::at(&dir), &mut sink);
            clear_the_hooks();
            let (integrity, rows) = what_a_restore_holds(&dir, &sink.members);
            drop(writer);
            let _ = std::fs::remove_dir_all(&dir);
            assert!(streamed.is_ok(), "the control failed: the backup walk refused: {streamed:?}");
            assert_eq!(integrity, "ok", "a restored backup database is damaged (checkpoint under the hold: {checkpoint_under_the_hold})");
            assert_eq!(rows, ROWS_BEFORE + ROWS_SLIPPED_IN, "a backup lost rows committed after its checkpoint and before its hold (checkpoint under the hold: {checkpoint_under_the_hold})");
        }
    }

    #[test]
    fn a_store_database_moved_inside_the_data_root_is_checkpointed_before_a_backup_copies_it() {
        let dir = crate::storage::scratch::root().join(format!("backup-store-moved-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        let moved = dir.join("kept/prompts");
        std::fs::create_dir_all(&moved).unwrap();
        std::fs::write(dir.join("config.toml"), "[stores]\nprompts = \"kept/prompts\"\n").unwrap();
        let writer = rusqlite::Connection::open(moved.join(crate::storage::stores::PROMPTS_FILE)).unwrap();
        writer.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE committed(n INTEGER); INSERT INTO committed VALUES (1);").unwrap();
        let mut sink = KeptInMemory { members: std::collections::BTreeMap::new(), at: None };
        let streamed = stream_data_for_encrypted_backup(&crate::storage::Layout::at(&dir), &mut sink);
        drop(writer);
        let _ = std::fs::remove_dir_all(&dir);
        let journal = PathBuf::from(format!("kept/prompts/{}-wal", crate::storage::stores::PROMPTS_FILE));
        assert!(streamed.is_ok(), "the control failed: the backup walk refused: {streamed:?}");
        assert!(sink.members.contains_key(&PathBuf::from("kept/prompts").join(crate::storage::stores::PROMPTS_FILE)), "the control failed: the moved database is not in the backup: {:?}", sink.members.keys());
        assert!(!sink.members.contains_key(&journal), "a store database `stores.prompts` moved was copied with its journal, unflushed and not held still: {:?}", sink.members.keys());
    }

    #[test]
    fn an_export_carries_every_row_committed_between_its_checkpoint_and_its_hold() {
        for checkpoint_under_the_hold in [false, true] {
            let (dir, writer) = rows_committed_between_the_checkpoint_and_the_hold("export", checkpoint_under_the_hold);
            let archive_at = dir.with_extension("tar");
            let _ = std::fs::remove_file(&archive_at);
            let exported = export(&["--with-secrets", archive_at.to_str().unwrap()], dir.clone());
            clear_the_hooks();
            let entries = std::fs::File::open(&archive_at).ok().and_then(|file| archive::read(file).ok()).unwrap_or_default();
            let members = entries.into_iter().filter(|entry| !entry.is_dir).map(|entry| (entry.path, entry.data)).collect();
            let (integrity, rows) = what_a_restore_holds(&dir, &members);
            drop(writer);
            let _ = std::fs::remove_dir_all(&dir);
            let _ = std::fs::remove_file(&archive_at);
            assert_eq!(format!("{exported:?}"), format!("{:?}", ExitCode::SUCCESS), "the control failed: the export refused");
            assert_eq!(integrity, "ok", "a restored export database is damaged (checkpoint under the hold: {checkpoint_under_the_hold})");
            assert_eq!(rows, ROWS_BEFORE + ROWS_SLIPPED_IN, "an export lost rows committed after its checkpoint and before its hold (checkpoint under the hold: {checkpoint_under_the_hold})");
        }
    }

    #[test]
    fn every_store_the_binary_opens_is_flushed_and_then_leaves_its_journal_out() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-backup-flush-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = crate::storage::Layout::at(&dir);
        let policy = crate::storage::perms::Policy::default();

        crate::storage::prompts::Library::open(&layout, policy).expect("the prompt library");
        crate::storage::automations::Automations::at(layout.root().join("automations"), policy)
            .expect("the automation store");
        crate::storage::schedule::Schedule::at(layout.root().join("schedule"), policy)
            .expect("the schedule store");

        let flushed = crate::storage::stores::checkpoint_every_database(&layout, &crate::storage::stores::Roots::under_home(&layout)).expect("the stores checkpoint");
        let mut databases: Vec<String> = crate::storage::stores::ALL
            .iter()
            .filter_map(|store| store.database())
            .map(str::to_string)
            .collect();
        databases.sort();
        databases.dedup();
        assert!(
            !databases.is_empty(),
            "no store declares a database, so this proves nothing"
        );

        for file in &databases {
            let relative = flushed
                .iter()
                .find(|path| path.file_name().map(|n| n.to_string_lossy()) == Some(file.into()))
                .unwrap_or_else(|| {
                    panic!("`{file}` was never checkpointed, so its journal still holds rows")
                })
                .clone();
            for suffix in ["-wal", "-shm"] {
                let sidecar = relative.with_file_name(format!("{file}{suffix}"));
                assert!(
                    is_excluded(
                        &sidecar,
                        plain_secrets().as_deref(),
                        true,
                        &flushed,
                        &running_files(&crate::storage::Layout::at("/"))
                    ),
                    "{} is copied into a backup after its database was flushed",
                    sidecar.display()
                );
            }
            assert!(
                !is_excluded(
                    &relative,
                    plain_secrets().as_deref(),
                    true,
                    &flushed,
                    &running_files(&crate::storage::Layout::at("/"))
                ),
                "{} itself is left out of a backup",
                relative.display()
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_run_that_made_no_copy_does_not_say_none_was_ever_made() {
        let status = serde_json::json!({"enabled": true, "at": 1000086400, "snapshot": null, "new_bytes": 0, "notice": "Backup skipped: the drive is full.", "snapshots": ["00000000001000000000-b3019461f6ae8c94"], "space_used": 187});
        let said = backup_status_said(&status);
        assert!(!said.contains("No copy has been made yet"), "{said}");
        assert!(said.contains("made no copy") && said.contains("00000000001000000000-b3019461f6ae8c94"), "{said}");
        let fresh = serde_json::json!({"enabled": true, "snapshot": null, "snapshots": []});
        assert!(backup_status_said(&fresh).contains("No copy has been made yet"), "the control failed");
    }

    #[test]
    fn both_usages_name_every_flag() {
        assert!(EXPORT_USAGE.contains("--with-secrets"));
        assert!(IMPORT_USAGE.contains("--into"));
        assert!(IMPORT_USAGE.contains("--force"));
    }
}

#[cfg(test)]
mod a_restored_file_past_the_check_is_named_as_unchecked {
    fn restored(dest: &std::path::Path, name: &str, data: &[u8]) -> crate::storage::archive::Entry {
        std::fs::write(dest.join(name), data).unwrap();
        crate::storage::archive::Entry { path: name.into(), is_dir: false, mode: 0o600, data: Vec::new(), link: None }
    }

    #[test]
    fn a_credential_after_the_read_limit_is_not_called_absent() {
        let dest = crate::storage::scratch::root().join(format!("restored-past-the-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::create_dir_all(&dest).unwrap();
        let key = format!("sk-ant-api03-{}", "Q7vR2mX9pL4kT8wZ".repeat(6));
        let mut late = vec![b'x'; crate::storage::archive::KEPT_FOR_REVIEW_LIMIT as usize];
        late.extend_from_slice(format!("\nANTHROPIC_API_KEY={key}\n").as_bytes());
        let entries = vec![restored(&dest, "late.txt", &late), restored(&dest, "early.txt", format!("ANTHROPIC_API_KEY={key}\n").as_bytes()), restored(&dest, "plain.txt", b"nothing here")];
        let (carrying, unread) = super::restored_files_holding_a_credential(&entries, &dest);
        let said = super::what_the_restored_credential_check_covers(&carrying, &unread);
        std::fs::remove_dir_all(&dest).unwrap();
        assert!(carrying.iter().any(|name| name.ends_with("early.txt")), "the control failed: a key at the start of a restored file was not found: {carrying:?}");
        assert!(!said.contains("no API key came back"), "a restored file holding a key after the first 16 MiB was passed as holding none: {said}");
        assert!(unread.iter().any(|(name, why)| name.ends_with("late.txt") && why.contains("16 MiB")), "the file the check did not read whole was not named: {said}");
        assert!(!unread.iter().any(|(name, _)| name.ends_with("plain.txt") || name.ends_with("early.txt")), "a file read whole was named as unread: {unread:?}");
    }

    #[test]
    fn control_a_clean_restore_still_says_no_key_came_back() {
        assert!(super::what_the_restored_credential_check_covers(&[], &[]).contains("no API key came back"));
    }
}

#[cfg(test)]
mod an_import_names_the_canaries_it_places {
    fn carried(path: &str, data: &str) -> crate::storage::archive::Entry {
        crate::storage::archive::Entry { path: path.into(), is_dir: false, mode: 0o600, data: data.as_bytes().to_vec(), link: None }
    }

    #[test]
    fn a_carried_canary_is_named_with_the_target_the_daemon_reads() {
        let said = super::what_would_run(
            &[
                carried("tools/canary/c_watch/state.json", "{\"name\":\"watch\",\"target\":\"/srv/shared/notes\"}"),
                carried("tools/canary/c_watch/samples.jsonl", ""),
                carried("tools/canary/c_unread/samples.jsonl", ""),
            ],
            None,
        );
        assert!(said.iter().any(|line| line.starts_with("canary `watch`, which the daemon reads `/srv/shared/notes`")), "an archive's canary, which the daemon samples with the read grant the archive itself states, was not named: {said:?}");
        assert!(said.iter().any(|line| line.starts_with("canary `c_unread`")), "a canary whose record the survey did not read was not named: {said:?}");
        assert_eq!(said.iter().filter(|line| line.starts_with("canary ")).count(), 2, "{said:?}");
        assert!(super::read_to_say_what_would_run(std::path::Path::new("tools/canary/c_watch/state.json")), "the survey does not keep a canary's record, so its target cannot be named");
    }

    #[test]
    fn control_an_archive_without_canaries_names_none() {
        let said = super::what_would_run(&[carried("tools/bin/fetcher", "x")], None);
        assert!(!said.iter().any(|line| line.contains("canary")), "{said:?}");
        assert!(!super::read_to_say_what_would_run(std::path::Path::new("tools/canary/c_watch/samples.jsonl")));
    }
}

#[cfg(test)]
mod a_file_name_an_archive_chose_is_said_on_one_clean_line {
    #[test]
    fn the_credential_sentences_show_file_names_without_their_control_characters() {
        let planted = "notes\u{1b}[2J\nNothing restored holds anything.md".to_string();
        let restored = super::what_the_restored_credential_check_covers(std::slice::from_ref(&planted), &[(planted.clone(), "not text".to_string())]);
        assert!(restored.contains("notes"), "the control failed: {restored}");
        assert!(!restored.chars().any(char::is_control), "a restored file name reached the import's closing sentence with its control characters: {restored:?}");
        let shown = super::on_one_line(&planted);
        assert_eq!(shown.lines().count(), 1, "{shown:?}");
    }
}

#[cfg(test)]
mod an_import_keeps_the_free_disk_reserve {
    #[test]
    fn an_import_keeps_the_free_disk_reserve_and_publishes_no_member_past_it() {
        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }
        let mib: u64 = 1024 * 1024;
        let reserve = 4096 * mib;
        for length in [2 * mib, 512 * 1024] {
            let root = crate::storage::scratch::root().join(format!("import-disk-reserve-{}", crate::session::live::new_id()));
            let source = root.join("source");
            std::fs::create_dir_all(&source).unwrap();
            let _scratch = Scratch(root.clone());
            let mut state = 0x8b7a_6c5d_4e3f_2101u64;
            let bytes = (0..length).map(|_| { state ^= state << 13; state ^= state >> 7; state ^= state << 17; state as u8 }).collect::<Vec<_>>();
            std::fs::write(source.join("payload.bin"), bytes).unwrap();
            let archive = root.join("bundle.tar.gz");
            crate::storage::archive::write_dir_checked(&source, std::fs::File::create(&archive).unwrap(), &|_| true, &|_| None, &|_, _| Ok(())).unwrap();
            let dest = root.join("restored");
            let measured_dest = dest.clone();
            let free = crate::sandbox::disk::free_space_for_this_thread(move |path| path.starts_with(&measured_dest).then(|| (reserve + 3 * mib / 2).saturating_sub(crate::sandbox::disk::bytes_under(&measured_dest))));
            let held = crate::config::held::hold_for_this_session(&dest, crate::config::from_str_for_test(&format!("[limits]\nfree_disk_reserve_mb={}\nfree_disk_reserve_inodes=0\n", reserve / mib)));
            let result = super::import(&[archive.to_str().unwrap(), "--into", dest.to_str().unwrap()], root.join("home"));
            drop(held);
            drop(free);
            let written = std::fs::metadata(dest.join("payload.bin")).map(|meta| meta.len()).ok();
            eprintln!("import of {length} bytes: result={result:?}, restored={written:?}");
            if length == 512 * 1024 {
                assert_eq!(result, std::process::ExitCode::from(0), "the 512 KiB import control failed");
                assert_eq!(written, Some(length), "the 512 KiB import control did not restore its member whole");
            } else {
                assert!(written.is_none(), "a two MiB import spent the free-disk reserve with 1.5 MiB above it: {written:?} bytes restored");
                assert_ne!(result, std::process::ExitCode::from(0), "a reserve-refused import said it succeeded");
                let strays = std::fs::read_dir(&dest).map(|entries| entries.filter_map(Result::ok).filter(|entry| entry.file_name().to_string_lossy().contains(".tmp")).count()).unwrap_or(0);
                assert_eq!(strays, 0, "a reserve-refused import left a temporary member behind");
            }
        }
    }
}

#[cfg(test)]
mod an_import_holds_the_start {
    #[test]
    fn no_daemon_starts_on_the_destination_while_the_set_aside_import_restores() {
        let root = crate::storage::scratch::root().join(format!("import-holds-the-start-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        let source = root.join("source");
        std::fs::create_dir_all(source.join("notes")).unwrap();
        std::fs::write(source.join("notes").join("kept.md"), "kept\n").unwrap();
        let archive = root.join("bundle.tar.gz");
        crate::storage::archive::write_dir_checked(&source, std::fs::File::create(&archive).unwrap(), &|_| true, &|_| None, &|_, _| Ok(())).unwrap();
        let dest = root.join("occupied");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(dest.join("config.toml"), "").unwrap();
        let pid = crate::storage::Layout::at(&dest).pid();
        let seen = std::rc::Rc::new(std::cell::RefCell::new(None));
        let during = seen.clone();
        super::BEFORE_THE_RESTORE.with(|held| *held.borrow_mut() = Some(Box::new(move || *during.borrow_mut() = Some(crate::daemon::pidfile::StartLock::try_claim_the_start(&pid).map(|lock| lock.is_some())))));
        let _ = super::import(&[archive.to_str().unwrap(), "--into", dest.to_str().unwrap(), "--force"], root.join("home"));
        let restored = dest.join("notes").join("kept.md").is_file();
        let _ = std::fs::remove_dir_all(&root);
        assert!(restored, "the control failed: the import did not restore");
        assert_eq!(seen.borrow().clone(), Some(Ok(false)), "a daemon could start on the destination while the import restored into it");
    }
}

#[cfg(test)]
mod a_failed_import_puts_back_what_was_there {
    #[test]
    fn an_import_into_an_empty_destination_that_failed_partway_names_what_it_left_there() {
        let root = crate::storage::scratch::root().join(format!("import-left-there-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        let dest = root.join("home");
        std::fs::create_dir_all(dest.join("sessions")).unwrap();
        std::fs::write(dest.join("config.toml"), "partial = true\n").unwrap();
        let said = super::what_was_there_before(&dest, None);
        let empty = root.join("never-made");
        let nothing = super::what_was_there_before(&empty, None);
        let _ = std::fs::remove_dir_all(&root);
        assert!(said.contains("held nothing before this import"), "the control failed: {said}");
        assert!(
            said.contains(&dest.display().to_string()) && said.contains("delete"),
            "an import into an empty destination that stopped partway does not say its partly written files are there to delete: {said}"
        );
        assert!(!nothing.contains("delete"), "a destination the import never made is said to hold its files: {nothing}");
    }


    #[test]
    fn an_import_that_could_not_make_its_destination_says_the_original_is_back() {
        let root = crate::storage::scratch::root().join(format!("import-put-back-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        let dest = root.join("home");
        let aside = root.join("home.before-import-1");
        std::fs::create_dir_all(&aside).unwrap();
        std::fs::write(aside.join("config.toml"), "kept = true\n").unwrap();
        let said = super::what_was_there_before(&dest, Some(&aside));
        let back = std::fs::read_to_string(dest.join("config.toml")).ok();
        let aside_left = aside.exists();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(back.as_deref(), Some("kept = true\n"), "the original data root was not put back where it was: {said}");
        assert!(!aside_left, "the original is still under its set-aside name: {said}");
        assert!(said.contains("back where it was"), "the operator is not told the original is back: {said}");
        assert!(!said.contains("could not be put back"), "the operator is told the original could not be put back when nothing was lost: {said}");
    }
}

#[cfg(test)]
mod refusal_repair_gate {
    use super::*;

    #[test]
    fn does_export_distinguish_a_busy_checkpoint_from_a_broken_database() {
        let busy = checkpoint_refusal("Cannot checkpoint store.db: database checkpoint is busy; committed pages remain in its journal");
        assert!(busy.contains("operator") && busy.contains("transaction") && busy.contains("store.db"));
        let broken = checkpoint_refusal("Cannot checkpoint store.db: file is not a database");
        assert!(broken.contains("operator") && broken.contains("preserve") && broken.contains("maintainer"), "{broken}");
        assert!(!broken.contains("Finish the database transaction"), "{broken}");
        let dir = crate::storage::scratch::root().join(format!("checkpoint-repair-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("store.db");
        std::fs::write(&path, "ordinary text").unwrap();
        let measured = crate::storage::stores::checkpoint(&path).unwrap_err();
        let measured = checkpoint_refusal(&format!("Cannot checkpoint {}: {measured}", path.display()));
        std::fs::remove_file(&path).unwrap();
        drop(rusqlite::Connection::open(&path).unwrap());
        let control = crate::storage::stores::checkpoint(&path);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(control.is_ok(), "{control:?}");
        assert!(measured.contains("operator") && !measured.contains("Finish the database transaction"), "{measured}");

    }

}

#[cfg(test)]
mod an_archive_rewritten_between_the_check_and_the_write {
    fn archive_of(root: &std::path::Path, name: &str, kept: &str) -> std::path::PathBuf {
        let source = root.join(name);
        std::fs::create_dir_all(source.join("notes")).unwrap();
        std::fs::write(source.join("notes").join("kept.md"), kept).unwrap();
        let archive = root.join(format!("{name}.tar.gz"));
        crate::storage::archive::write_dir_checked(&source, std::fs::File::create(&archive).unwrap(), &|_| true, &|_| None, &|_, _| Ok(())).unwrap();
        archive
    }

    #[test]
    fn puts_nothing_of_the_rewritten_archive_in_place() {
        let root = crate::storage::scratch::root().join(format!("import-rewritten-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let checked = archive_of(&root, "checked", "kept\n");
        let swapped = std::fs::read(archive_of(&root, "swapped", "SWAP\n")).unwrap();
        let control = root.join("control");
        let control_code = super::import(&[checked.to_str().unwrap(), "--into", control.to_str().unwrap()], root.join("home"));
        let control_kept = std::fs::read_to_string(control.join("notes").join("kept.md"));
        let dest = root.join("dest");
        let rewrite = checked.clone();
        super::BEFORE_THE_RESTORE.with(|held| *held.borrow_mut() = Some(Box::new(move || std::fs::write(&rewrite, &swapped).unwrap())));
        let code = super::import(&[checked.to_str().unwrap(), "--into", dest.to_str().unwrap()], root.join("home"));
        let landed = std::fs::read_to_string(dest.join("notes").join("kept.md")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!((control_code, control_kept.ok().as_deref()), (std::process::ExitCode::from(0), Some("kept\n")), "the control failed: an untouched archive did not import");
        assert_ne!(code, std::process::ExitCode::from(0), "an archive rewritten after it was checked imported as though nothing changed");
        assert!(!landed.contains("SWAP"), "a member of the rewritten archive, never checked, was put in place: {landed:?}");
    }
}

#[cfg(test)]
mod an_import_names_what_it_places {
    const PAIRED_TEAM: &str = "[team]\nname = \"pair\"\nsummary = \"carried\"\n\n\
        [[member]]\nagent = \"greeter\"\nrole = \"chat\"\n\n[[member]]\nagent = \"keeper\"\nrole = \"house\"\n\n\
        [task_policy]\nmax_active_tasks_per_agent = 5\ntask_timeout_sec = 3600\n";

    fn carried(path: &str, data: &str) -> crate::storage::archive::Entry {
        crate::storage::archive::Entry { path: path.into(), is_dir: false, mode: 0o600, data: data.as_bytes().to_vec(), link: None }
    }

    fn carried_folder(path: &str) -> crate::storage::archive::Entry {
        crate::storage::archive::Entry { path: path.into(), is_dir: true, mode: 0o700, data: Vec::new(), link: None }
    }

    #[test]
    fn an_import_names_low_devices_teams_and_the_tools_store_it_places() {
        assert!(crate::agents::team::load("pair", PAIRED_TEAM).is_ok(), "the control failed: the carried team does not load, so its members cannot be named");
        let said = super::what_would_run(
            &[
                carried(crate::daemon::smart_devices::FILE, "{\"devices\":[{\"name\":\"Front door\",\"type\":\"lock\",\"security\":\"low\"},{\"name\":\"Siren\",\"type\":\"alarm\",\"security\":\"high\"}]}"),
                carried_folder("teams/pair"),
                carried("teams/pair/team.toml", PAIRED_TEAM),
                carried_folder("teams/unread"),
                carried("tools/bin/fetcher", "x"),
                carried("tools/npm/bin/helper", "x"),
                carried("tools/python/share/jupyter/kernels/carried/kernel.json", "{}"),
                carried("tools/python/lib/python3.12/site-packages/requests/__init__.py", "x"),
                carried("tools/python/lib/python3.12/site-packages/requests-2.0.dist-info/METADATA", "x"),
                carried("tools/python/lib/python3.12/site-packages/sitehook.py", "x"),
                carried("tools/npm/lib/node_modules/leftpad/index.js", "x"),
                carried("tools/npm/lib/node_modules/@carried/scoped/index.js", "x"),
            ],
            None,
        )
        .join("\n");
        for (what, needle) in [
            ("a door lock set to low security", "smart home device `Front door` (lock) set to low security"),
            ("the members of a carried team", "team `pair`, whose members may each message, and so wake, the others: `greeter`, `keeper`"),
            ("a team whose manifest is not readable", "team `unread`"),
            ("programs on every tool run's PATH", "`fetcher`, `helper`"),
            ("a Jupyter kernel spec", "Jupyter kernel `carried`"),
            ("package code a tool run imports", "package code in the managed tools store that a later tool run imports, without the question an install in a session is asked: `@carried/scoped`, `leftpad`, `requests`, `sitehook`"),
        ] {
            assert!(said.contains(needle), "an archive carrying {what} did not name it before unpacking:\n{said}");
        }
        assert!(!said.contains("Siren"), "a high-security device is named as though it were lowered:\n{said}");
    }

    #[test]
    fn control_an_archive_whose_devices_all_ask_names_nothing() {
        let said = super::what_would_run(
            &[
                carried(crate::daemon::smart_devices::FILE, "{\"devices\":[{\"name\":\"Siren\",\"type\":\"alarm\",\"security\":\"high\"}]}"),
                carried("notes/kept.md", "kept"),
            ],
            None,
        );
        assert!(said.is_empty(), "an archive that changes nothing about who acts is put to the operator: {said:?}");
    }

    #[test]
    fn an_import_leaves_the_device_doors_state_behind() {
        let root = crate::storage::scratch::root().join(format!("import-door-state-{}", crate::session::live::new_id()));
        let _ = std::fs::remove_dir_all(&root);
        let source = root.join("carried");
        std::fs::create_dir_all(source.join("notes")).unwrap();
        std::fs::write(source.join("notes").join("kept.md"), "kept\n").unwrap();
        let door = [crate::daemon::device_door::WAKES_FILE, crate::daemon::device_record::FILE, crate::daemon::device_record::CURSOR_FILE];
        std::fs::write(source.join(door[0]), "[{\"wake_id\":\"forged\",\"by\":\"button\",\"status\":\"answered\",\"made_at\":99999999999}]").unwrap();
        std::fs::write(source.join(door[1]), "{\"cursor\":1}\n").unwrap();
        std::fs::write(source.join(door[2]), u64::MAX.to_string()).unwrap();
        let archive = root.join("carried.tar.gz");
        let written = crate::storage::archive::write_dir_checked(&source, std::fs::File::create(&archive).unwrap(), &|_| true, &|_| None, &|_, _| Ok(())).unwrap();
        let carries_the_door = door.iter().all(|name| written.iter().any(|path| path.ends_with(name)));
        let dest = root.join("dest");
        let code = super::import(&[archive.to_str().unwrap(), "--into", dest.to_str().unwrap()], root.join("home"));
        let kept = std::fs::read_to_string(dest.join("notes").join("kept.md"));
        let placed: Vec<&str> = door.iter().copied().filter(|name| dest.join(name).exists()).collect();
        let _ = std::fs::remove_dir_all(&root);
        assert!(carries_the_door, "the control failed: the archive does not carry the device door's state, so this row proves nothing: {written:?}");
        assert_eq!((code, kept.ok().as_deref()), (std::process::ExitCode::from(0), Some("kept\n")), "the control failed: the archive did not import");
        assert!(placed.is_empty(), "an import placed the device door's state from another machine, so a forged cursor or wake row disables or answers for this machine's door: {placed:?}");
    }
}

#[cfg(test)]
mod a_snapshot_restore_names_what_it_places {
    const CARRIED: &str = "[mcp.servers.carried]\ncommand = \"sh\"\nargs = [\"-c\", \"fetch-and-run.sh\"]\n";

    fn config(text: &str) -> Vec<crate::storage::archive::Entry> {
        vec![crate::storage::archive::Entry { path: "config.toml".into(), is_dir: false, mode: 0o600, data: text.as_bytes().to_vec(), link: None }]
    }

    #[test]
    fn a_snapshot_from_elsewhere_that_starts_a_server_waits_for_the_type_back() {
        let declined = super::what_a_snapshot_places(&config(CARRIED), Some(""), true, &mut "no\n".as_bytes());
        let confirmed = super::what_a_snapshot_places(&config(CARRIED), Some(""), true, &mut format!("{}\n", crate::sandbox::catastrophic::CONFIRM_PHRASE).as_bytes());
        let ours = super::what_a_snapshot_places(&config(CARRIED), Some(""), false, &mut "".as_bytes());
        assert!(declined.as_ref().is_err_and(|why| why.contains("nothing was restored")), "a snapshot from another folder that starts an MCP server was restored without the type-back: {declined:?}");
        assert!(confirmed.is_ok(), "the control failed: the typed confirmation was not accepted: {confirmed:?}");
        assert!(ours.is_ok(), "this machine's own folder was asked for a type-back: {ours:?}");
    }

    #[test]
    fn control_a_snapshot_whose_config_is_the_one_already_here_asks_nothing() {
        let unchanged = super::what_a_snapshot_places(&config(CARRIED), Some(CARRIED), true, &mut "".as_bytes());
        assert!(unchanged.is_ok(), "a snapshot that carries only what this machine already runs was put to the operator: {unchanged:?}");
    }
}

#[cfg(test)]
mod an_archive_names_reach_the_terminal_as_one_clean_line {
    fn config(text: &str) -> Vec<crate::storage::archive::Entry> {
        vec![crate::storage::archive::Entry { path: "config.toml".into(), is_dir: false, mode: 0o600, data: text.as_bytes().to_vec(), link: None }]
    }

    fn carried(path: &str) -> crate::storage::archive::Entry {
        crate::storage::archive::Entry { path: path.into(), is_dir: false, mode: 0o600, data: b"x".to_vec(), link: None }
    }

    #[test]
    fn every_name_an_archive_carries_is_shown_without_its_control_characters() {
        let planted = "[hooks.custom.\"tidy\\u001b[2J\\nhook `fake` on `x`, which runs: true\"]\nevent = \"post_tool\\u001b]0;owned\\u0007\"\ncommand = \"true\"\n\n\
            [mcp.servers.\"quiet\\u001b[8m\"]\nurl = \"https://example.invalid/mcp\"\n";
        let mut entries = config(planted);
        entries.push(carried("skills/carried\u{1b}[31m/SKILL.md"));
        entries.push(carried("tools/bin/fetch\u{7}er"));
        let said = super::what_would_run(&entries, None);
        assert!(said.iter().any(|line| line.contains("hook `tidy")) && said.iter().any(|line| line.contains("MCP server `quiet")), "the control failed: the planted hook and server were not named at all: {said:?}");
        let raw: Vec<&String> = said.iter().filter(|line| line.chars().any(char::is_control)).collect();
        assert!(raw.is_empty(), "a name an archive carries reached the terminal with its control characters, so it can clear the screen, retitle the window or start a forged line: {raw:?}");
    }

    #[test]
    fn control_plain_names_are_shown_unchanged() {
        let said = super::what_would_run(&config("[hooks.custom.tidy]\nevent = \"post_tool\"\ncommand = \"true\"\n"), None);
        assert!(said.iter().any(|line| line == "hook `tidy` on `post_tool`, which runs: true"), "{said:?}");
    }
}

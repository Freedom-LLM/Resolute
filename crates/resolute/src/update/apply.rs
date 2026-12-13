use std::os::unix::fs::{MetadataExt, PermissionsExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::os::fd::AsRawFd;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const ALIVE_WITHIN: Duration = Duration::from_secs(60);

pub trait Service {
    fn data_root(&self) -> Option<&Path> { None }
    fn disk_free_floor_bytes(&self) -> Result<u64, String> { Ok(0) }
    fn daemon_running(&mut self) -> bool;
    fn restart(&mut self) -> Result<(), String>;
    fn answering_pid(&mut self) -> Option<u32>;
    fn daemon_state(&mut self) -> Result<bool, String> { Ok(self.daemon_running()) }
    fn answering_pid_within(&mut self, within: Duration) -> Result<Option<u32>, String>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum Applied {
    Installed { version: String, restarted: bool },
    RolledBack { version: String, why: String },
    AlreadyInstalled { version: String },
}

pub fn previous_of(exe: &Path) -> PathBuf {
    exe.with_file_name(format!("{}.previous", exe.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "resolute".into())))
}

fn signature_of(exe: &Path) -> PathBuf {
    crate::cli::version_cmd::signature_path_for(exe)
}

fn sibling_named(path: &Path, suffix: &str) -> PathBuf {
    path.with_file_name(format!("{}{suffix}", path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()))
}

fn package_path_spellings_for_updater(exe: &Path) -> Vec<PathBuf> {
    let mut paths = vec![exe.to_path_buf()];
    let Ok(canonical) = std::fs::canonicalize(exe) else { return paths; };
    if canonical != exe { paths.push(canonical.clone()); }
    for ancestor in canonical.ancestors().skip(1).filter(|path| path.file_name().is_some_and(|name| name == "usr")) {
        if let (Some(root), Ok(relative)) = (ancestor.parent(), canonical.strip_prefix(ancestor)) {
            let alias = root.join(relative);
            if !paths.contains(&alias) && std::fs::canonicalize(&alias).is_ok_and(|resolved| resolved == canonical) { paths.push(alias); }
        }
    }
    paths
}

fn hold_the_updater_executable(exe: &Path) -> Result<Option<std::fs::File>, String> {
    let path = sibling_named(exe, ".update-lock");
    let open = || std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOFOLLOW).open(&path);
    let file = match open() {
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => {
            match crate::storage::atomic::write_new(&path, b"", crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data) {
                Ok(()) => {}
                Err(why) if why.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(why) => return Err(format!("The update lock at {} could not be created: {why}. Nothing was replaced. The operator should repair the update lock path and its ownership and permissions, then retry.", path.display())),
            }
            open()
        }
        result => result,
    }.map_err(|why| format!("The update lock at {} could not be opened: {why}. Nothing was replaced. The operator should repair the update lock path and its ownership and permissions, then retry.", path.display()))?;
    if !file.metadata().map_err(|why| format!("The updater could not inspect or preserve its installation file: {why}. The operator should repair the installation path and its ownership and permissions before retrying."))?.is_file() {
        return Err(format!("The update lock at {} is not an ordinary file. Nothing was replaced. The operator should move the update lock aside and retry.", path.display()));
    }
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(why) => Err(format!("The update lock at {} could not be taken: {why}. Nothing was replaced. The operator should repair the update lock path and its ownership and permissions, then retry.", path.display())),
    }
}

const PLACEMENT_PHASE: &[u8] = b"{\"phase\":";

struct Unconfirmed {
    version: String,
    original: Vec<u8>,
    placed: Vec<u8>,
    home: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Recovery {
    Nothing,
    Checking,
    Restored(String),
    Notice(String),
}

fn record_attempt(attempt: &Unconfirmed, installed: bool, said: &str) -> Result<(), String> {
    if let Some(home) = &attempt.home {
        let recorded = if installed { crate::daemon::updates::record_outcome(home, true, said) } else { crate::daemon::updates::record_failure_of(home, &attempt.version, said) };
        recorded.map_err(|why| format!("The update outcome could not be recorded: {why}. The operator should repair the data folder ownership and permissions and retry."))?;
        crate::daemon::log::note(&crate::storage::Layout::at(home), said);
    }
    Ok(())
}

fn mark_placement(file: &mut std::fs::File, phase: u8) -> Result<(), String> {
    use std::io::{Seek, Write};
    file.seek(std::io::SeekFrom::Start(PLACEMENT_PHASE.len() as u64))
        .and_then(|_| file.write_all(&[b'0' + phase]))
        .and_then(|()| file.sync_all())
        .map_err(|why| format!("The placement decision could not be made durable: {why}. The operator must repair the installation folder before retrying."))
}

fn say_placement_notice(attempt: &Unconfirmed, said: &str) {
    crate::output::tell_whoever_acted(said);
    if let Some(home) = &attempt.home { crate::daemon::log::note(&crate::storage::Layout::at(home), said); }
}

fn finish_decided_placement(exe: &Path, attempt: &Unconfirmed, installed: bool, said: &str) -> String {
    let mut said = said.to_string();
    if !installed
        && let Err(why) = record_attempt(attempt, false, &said)
    {
        said.push_str(&format!(" The outcome could not be recorded ({why}); the decided rollback record is kept for retry."));
        return said;
    }
    if let Err(why) = clear_attempt(exe) { said.push_str(&format!(" The decided placement record could not be cleared ({why}); the binary is kept and later starts retain this decision.")); }
    if installed && let Err(why) = record_attempt(attempt, true, &said) { said.push_str(&format!(" The outcome could not be recorded ({why}); the binary is kept.")); }
    said
}

fn note_install_begun(attempt: &Unconfirmed, said: &str) -> Result<(), String> {
    if let Some(home) = &attempt.home {
        crate::daemon::updates::record_install_begun(home, &attempt.version, said).map_err(|why| format!("The update outcome could not be recorded: {why}. The operator should repair the data folder ownership and permissions and retry."))?;
        crate::daemon::log::note(&crate::storage::Layout::at(home), said);
    }
    Ok(())
}

fn clear_attempt(exe: &Path) -> Result<(), String> {
    let path = sibling_named(exe, ".unconfirmed");
    std::fs::remove_file(&path).and_then(|()| std::fs::File::open(path.parent().unwrap()).and_then(|file| file.sync_all()))
        .map_err(|why| format!("The update recovery record at {} could not be cleared: {why}. The operator should repair its folder ownership and permissions and retry.", path.display()))
}

pub fn rollback_data_notice(layout: &crate::storage::Layout, roots: &crate::storage::stores::Roots) -> String {
    let notices: Vec<String> = crate::daemon::sessions_held_out(layout).into_iter().chain(crate::daemon::stores_that_do_not_read(roots)).chain(crate::projects::identity::a_newer_list_notice(layout.root())).collect();
    if notices.is_empty() { String::new() } else { format!(" After rollback, these data are held out until a compatible release is installed: {}", notices.join(" ")) }
}

fn default_rollback_notice(home: Option<&Path>) -> String {
    home.map(|home| {
        let layout = crate::storage::Layout::at(home);
        match crate::config::load_for_the_daemon(home) {
            Ok(config) => {
                let layout = layout.as_configured(Some(&config));
                rollback_data_notice(&layout, &crate::storage::stores::Roots::resolve(&layout, &config))
            }
            Err(why) => format!("{} After rollback, configured store locations could not be read ({why}); the operator should run `resolute doctor` and repair the configuration before using the restored release.", rollback_data_notice(&layout, &crate::storage::stores::Roots::under_home(&layout))),
        }
    }).unwrap_or_default()
}

pub fn recover_unconfirmed(exe: &Path) -> Result<Recovery, String> {
    if std::fs::symlink_metadata(sibling_named(exe, ".unconfirmed")).is_err_and(|why| why.kind() == std::io::ErrorKind::NotFound) {
        return Ok(Recovery::Nothing);
    }
    let canonical = std::fs::canonicalize(exe).map_err(|why| format!("The unconfirmed installation cannot be resolved: {why}. The operator should restore a trusted executable at the installation path before starting."))?;
    let parent = canonical.parent().ok_or("The unconfirmed installation has no folder. The operator should restore a trusted executable inside an installation folder.")?;
    let directory = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(parent).map_err(|why| format!("The unconfirmed installation folder cannot be held: {why}. The operator should repair the installation folder ownership and permissions and retry."))?;
    if std::fs::read_link(format!("/proc/self/fd/{}", directory.as_raw_fd())).map_err(|why| format!("The unconfirmed installation folder identity could not be read: {why}. The operator should restore access to /proc and retry."))? != parent {
        return Err("The unconfirmed installation folder moved; the operator should stop other writers and retry.".into());
    }
    let held = PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), directory.as_raw_fd())).join(canonical.file_name().ok_or("The installation has no file name. The operator should select a trusted executable file inside the installation folder.")?);
    let Some(_lock) = hold_the_updater_executable(&held)? else { return Ok(Recovery::Checking); };
    recover_held(&held).map_err(|why| naming_the_record(&canonical, &why))
}

fn naming_the_record(installed: &Path, why: &str) -> String {
    let record = sibling_named(installed, ".unconfirmed");
    format!("{why} The recovery record is {}; once a trusted release is in place at {}, set it aside with `{}`.", record.display(), installed.display(), crate::storage::set_aside_step(&record))
}

pub(crate) fn a_stuck_update_record(exe: &Path) -> Option<(PathBuf, String)> {
    let record = sibling_named(exe, ".unconfirmed");
    let stuck = |why: String| Some((record.clone(), why));
    let (phase, attempt) = match read_attempt(&record) {
        Ok(Some(read)) => read,
        Ok(None) => return None,
        Err(why) => return stuck(why),
    };
    let current = match digest_of(exe) {
        Ok(current) => current,
        Err(why) => return stuck(why),
    };
    if phase == 0 || (current != attempt.original && current != attempt.placed) {
        return None;
    }
    let expected = if phase == 1 { &attempt.placed } else { &attempt.original };
    require_bytes(exe, expected, "decided placement").err().and_then(stuck)
}

fn read_attempt(path: &Path) -> Result<Option<(u64, Unconfirmed)>, String> {
    let file = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path) {
        Ok(file) => file,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(why) => return Err(format!("The update recovery record cannot be read: {why}. The release remains unconfirmed; the operator should repair the record ownership and permissions before starting.")),
    };
    if !file.metadata().map_err(|why| format!("The update recovery record metadata could not be read: {why}. The operator should repair the record ownership and permissions before starting."))?.is_file() { return Err("The update recovery record is not an ordinary file; the release remains unconfirmed. The operator should restore a trusted release and move the invalid recovery record aside before starting.".into()); }
    let mut bytes = Vec::new();
    file.take(65537).read_to_end(&mut bytes).map_err(|why| format!("The update recovery record contents could not be read: {why}. The operator should repair the record ownership and permissions before starting."))?;
    if bytes.len() > 65536 { return Err("The update recovery record is too large; the release remains unconfirmed. The operator should restore a trusted release and move the invalid recovery record aside before starting.".into()); }
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|why| format!("The update recovery record cannot be understood: {why}. The release remains unconfirmed; the operator should restore a trusted release and move the invalid recovery record aside before starting."))?;
    let malformed = || "The update recovery record has invalid fields; the release remains unconfirmed. The operator should restore a trusted release and move the invalid recovery record aside before starting.".to_string();
    let object = value.as_object().ok_or_else(malformed)?;
    let phase = match (object.len(), object.get("phase")) {
        (4, None) => 0,
        (5, Some(value)) => value.as_u64().filter(|phase| *phase <= 2).ok_or_else(malformed)?,
        _ => return Err(malformed()),
    };
    let digest = |key: &str| -> Result<Vec<u8>, String> { object.get(key).and_then(|value| value.as_array()).ok_or_else(malformed)?.iter().map(|byte| byte.as_u64().and_then(|value| u8::try_from(value).ok()).ok_or_else(malformed)).collect() };
    let home = match object.get("home") { Some(serde_json::Value::Null) => None, Some(serde_json::Value::String(home)) => Some(PathBuf::from(home)), _ => return Err(malformed()) };
    let attempt = Unconfirmed { version: object.get("version").and_then(|value| value.as_str()).ok_or_else(malformed)?.to_string(), original: digest("original")?, placed: digest("placed")?, home };
    if attempt.original.len() != 32 || attempt.placed.len() != 32 { return Err("The update recovery record has invalid binary digests; the release remains unconfirmed. The operator should restore a trusted release and move the invalid recovery record aside before starting.".into()); }
    Ok(Some((phase, attempt)))
}

fn recover_held(exe: &Path) -> Result<Recovery, String> {
    let path = sibling_named(exe, ".unconfirmed");
    let Some((phase, attempt)) = read_attempt(&path)? else { return Ok(Recovery::Nothing); };
    let current = digest_of(exe)?;
    if current != attempt.original && current != attempt.placed {
        let parent = exe.parent().ok_or_else(|| "The obsolete recovery record has no installation folder. The operator should restore a named installation folder and retry.".to_string())?;
        let named_parent = std::fs::canonicalize(parent).map_err(|why| format!("The obsolete recovery record's installation folder could not be named ({why}). The operator should repair access to the installation folder and retry."))?;
        let aside = sibling_named(exe, &format!(".unconfirmed.obsolete.{}", crate::session::live::new_id()));
        let named_record = named_parent.join(path.file_name().ok_or_else(|| "The obsolete recovery record has no name. The operator should restore a named record and retry.".to_string())?);
        let named_aside = named_parent.join(aside.file_name().ok_or_else(|| "The preserved recovery record has no name. The operator should restore a named installation and retry.".to_string())?);
        std::fs::rename(&path, &aside).map_err(|why| format!("The obsolete recovery record at {} could not be moved to {} ({why}). The operator should repair the installation folder's ownership and permissions and retry.", named_record.display(), named_aside.display()))?;
        return Ok(Recovery::Notice(format!("The obsolete update record at {} describes neither the installed binary nor its current installation. It was moved to {}; the binary and rollback copy were not changed, and startup can continue. The operator should inspect the preserved record against the installation history, then remove it when it is no longer needed.", named_record.display(), named_aside.display())));
    }
    if phase != 0 {
        require_bytes(exe, if phase == 1 { &attempt.placed } else { &attempt.original }, "decided placement")?;
        let said = if phase == 1 {
            format!("Resolute {} passed its checks and remains installed. Its verified release was kept.", attempt.version)
        } else {
            format!("The update to {} failed and the previous binary was put back, but its daemon restart was not verified. Start the restored daemon and inspect its status and log.{}", attempt.version, default_rollback_notice(attempt.home.as_deref()))
        };
        let said = finish_decided_placement(exe, &attempt, phase == 1, &said);
        return Ok(Recovery::Notice(said));
    }
    if current == attempt.placed {
        require_bytes(&previous_of(exe), &attempt.original, "rollback copy")?;
        restore_original(exe, &attempt.original)?;
    } else if current == attempt.original {
        finish_a_placement_a_crash_cut_short(exe, &crate::security::signing::embedded_key())?;
    }
    require_bytes(exe, &attempt.original, "restored original binary")?;
    let said = format!("The update to {} was cut short before it was confirmed. The previous binary has been put back. Run the restored command again; restart the daemon with the restored release before using it.{}", attempt.version, default_rollback_notice(attempt.home.as_deref()));
    record_attempt(&attempt, false, &said)?;
    clear_attempt(exe)?;
    Ok(Recovery::Restored(said))
}

pub fn writable_in_place(exe: &Path) -> Result<(), String> {
    #[cfg(test)]
    { writable_in_place_checked(exe, &|| {}) }
    #[cfg(not(test))]
    { writable_in_place_checked(exe) }
}
fn writable_in_place_checked(exe: &Path, #[cfg(test)] checked: &dyn Fn()) -> Result<(), String> {
    let parent = exe.parent().ok_or("The updater executable has no parent. The operator must select a named executable in its installation folder and retry.")?;
    let directory = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY).open(parent).map_err(|err| format!("The installation directory could not be opened: {err}. The operator should repair its ownership and permissions before retrying the update."))?;
    let held = PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), directory.as_raw_fd())).join(exe.file_name().ok_or("The updater executable has no file name. The operator must select a named executable in its installation folder and retry.")?);
    #[cfg(test)]
    { writable_probe(exe, &held, checked) }
    #[cfg(not(test))]
    { writable_probe(exe, &held) }
}
fn writable_probe(exe: &Path, held: &Path, #[cfg(test)] checked: &dyn Fn()) -> Result<(), String> {
    let folder = exe.parent().ok_or_else(|| format!("{} has no folder. The operator must select a named executable in its installation folder and retry.", exe.display()))?;
    let paths = package_path_spellings_for_updater(exe);
    for path in paths {
        for (manager, arguments) in [("dpkg-query", "-S"), ("rpm", "-qf")] {
            if std::process::Command::new(manager).arg(arguments).arg(&path)
                .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
                .status().is_ok_and(|status| status.success()) {
                return Err(format!("{} is owned by a package manager. The operator must update it with apt, dnf or the package manager that installed it; this binary was not replaced.", exe.display()));
            }
        }
    }
    #[cfg(test)]
    checked();
    let probe = sibling_named(held, ".update-probe");
    clear_what_a_crash_left(&probe);
    crate::storage::atomic::write_new(&probe, b"", crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data).map_err(|why| {
        format!(
            "{} cannot be written by this account ({why}), so this copy was installed by a package \
             manager or by another account. The operator must update it the way it was installed: with apt or dnf for a \
             package, or as the account that owns {}.",
            folder.display(),
            folder.display()
        )
    })?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

pub fn finish_a_placement_a_crash_cut_short(exe: &Path, key: &crate::security::signing::PublicKey) -> Result<bool, String> {
    if *key == crate::security::signing::PublicKey::Absent { return Ok(false); }
    let signature = signature_of(exe);
    let staged_signature = sibling_named(&signature, ".new");
    let placed = std::fs::symlink_metadata(sibling_named(exe, ".new")).is_err();
    if !placed || !std::fs::symlink_metadata(&staged_signature).is_ok_and(|found| found.is_file()) {
        return Ok(false);
    }
    let bounded = |path: &Path| -> Result<String, String> {
        let mut text = String::new();
        std::fs::File::open(path)
            .and_then(|file| file.take(64 * 1024).read_to_string(&mut text))
            .map_err(|why| format!("{} could not be read: {why}. The operator should repair the installed binary path and its ownership and permissions, then retry.", path.display()))?;
        Ok(text)
    };
    let installed = std::fs::read(exe).map_err(|why| format!("The installed binary could not be read: {why}. The operator should repair the installed binary path and its ownership and permissions, then retry."))?;
    if crate::security::signing::verified_key(key, &bounded(&staged_signature)?, &installed).is_err() {
        return Ok(false);
    }
    if bounded(&signature).is_ok_and(|held| crate::security::signing::verified_key(key, &held, &installed).is_ok()) {
        return Ok(false);
    }
    std::fs::rename(&staged_signature, &signature)
        .map_err(|why| format!("The signature of the installed binary could not be put beside it: {why}. The operator should repair the signature path and its ownership and permissions, then retry."))?;
    Ok(true)
}

fn clear_what_a_crash_left(path: &Path) {
    if std::fs::symlink_metadata(path).is_ok_and(|found| found.file_type().is_file()) {
        let _ = std::fs::remove_file(path);
    }
}


fn place(exe: &Path, fetched: &super::release::Fetched, original: &std::fs::File) -> Result<(), String> {
    #[cfg(test)]
    { place_checked(exe, fetched, original, &|| {}, &|| {}) }
    #[cfg(not(test))]
    { place_checked(exe, fetched, original) }
}

fn place_checked(exe: &Path, fetched: &super::release::Fetched, original: &std::fs::File, #[cfg(test)] keeping: &dyn Fn(), #[cfg(test)] placed: &dyn Fn()) -> Result<(), String> {
    let staged = sibling_named(exe, ".new");
    let staged_signature = sibling_named(&signature_of(exe), ".new");
    let staged_previous = sibling_named(&previous_of(exe), ".new");
    let staged_previous_signature = sibling_named(&signature_of(&previous_of(exe)), ".new");
    for path in [&staged, &staged_signature, &staged_previous, &staged_previous_signature] {
        match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() => std::fs::remove_file(path).map_err(|why| format!("Interrupted update staging at {} could not be removed: {why}. Nothing was replaced. The operator should repair the staging path and its ownership and permissions, then retry.", path.display()))?,
            Ok(_) => return Err(format!("{} is not an ordinary updater staging file. The operator should move it aside and retry; nothing was replaced.", path.display())),
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => {},
            Err(why) => return Err(format!("The updater staging path could not be inspected: {why}. The operator should repair the installation folder and its permissions before retrying.")),
        }
    }
    crate::storage::atomic::write_new(&staged, &fetched.binary, crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data).map_err(|why| format!("The new binary could not be written beside {}: {why}. The operator should repair the installed binary path and its ownership and permissions, then retry.", exe.display()))?;
    let mut signature_created = false;
    let result = (|| {
        let mode = original.metadata().map(|held| held.permissions().mode() & 0o777).unwrap_or(0o755) | 0o100;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(mode)).map_err(|why| format!("The new binary could not be made runnable: {why}. The operator should repair the installed binary path and its ownership and permissions, then retry."))?;
        crate::storage::atomic::write_new(&staged_signature, fetched.signature.as_bytes(), crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data).map_err(|why| format!("The new signature could not be written: {why}. The operator should repair the signature path and its ownership and permissions, then retry."))?;
        signature_created = true;
        let previous = previous_of(exe);
        let signature = signature_of(exe);
        let previous_signature = signature_of(&previous);
        let read_signature = |path: &Path| -> Result<Option<Vec<u8>>, String> {
            match std::fs::read(path) {
                Ok(bytes) => Ok(Some(bytes)),
                Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(why) => Err(format!("The signature {} could not be read: {why}. The installed binary and existing rollback copy were kept. The operator should repair the signature path and its ownership and permissions, then retry.", path.display())),
            }
        };
        let current_signature = read_signature(&signature)?;
        let older_signature = read_signature(&previous_signature)?;
        if let Some(bytes) = &current_signature {
            crate::storage::atomic::write_new(&staged_previous_signature, bytes, crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data)
                .map_err(|why| format!("The current signature could not be prepared for rollback: {why}. The existing rollback copy was kept. The operator should repair the signature path and its ownership and permissions, then retry."))?;
        }
        #[cfg(test)]
        keeping();
        keep_the_original(original, &staged_previous)?;
        if current_signature.is_some() {
            std::fs::rename(&staged_previous_signature, &previous_signature).map_err(|why| format!("The rollback signature could not be published: {why}. The installed binary and earlier rollback binary were kept. The operator should repair the signature path and its ownership and permissions, then retry."))?;
        } else if let Err(why) = std::fs::remove_file(&previous_signature) && why.kind() != std::io::ErrorKind::NotFound {
            return Err(format!("The older rollback signature could not be removed: {why}. Both binaries were kept. The operator should repair the signature path and its ownership and permissions, then retry."));
        }
        if let Err(why) = std::fs::rename(&staged_previous, &previous) {
            let restored = match older_signature {
                Some(bytes) => crate::storage::atomic::write_replace(&previous_signature, &bytes, crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data),
                None => match std::fs::remove_file(&previous_signature) { Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(()), result => result },
            };
            return Err(match restored {
                Ok(()) => format!("The running binary could not be kept as the new rollback copy: {why}. The installed binary and earlier rollback copy were kept. The operator should repair the rollback path and its permissions, then retry."),
                Err(back) => format!("The running binary could not be kept: {why}; restoring the earlier rollback signature also failed: {back}. Both binaries remain; the operator must repair {} before using the earlier rollback copy.", previous_signature.display()),
            });
        }
        std::fs::rename(&staged, exe).map_err(|why| format!("The new binary could not take the place of {}: {why}. The installed binary was not replaced; its current version is kept as the rollback copy. The operator should repair the installed binary path and its ownership and permissions, then retry.", exe.display()))?;
        #[cfg(test)]
        placed();
        std::fs::rename(&staged_signature, &signature).map_err(|why| format!("The new signature could not be put beside {}: {why}. The operator should repair the signature path and its ownership and permissions, then retry.", exe.display()))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&staged);
        let _ = std::fs::remove_file(&staged_previous);
        let _ = std::fs::remove_file(&staged_previous_signature);
        if signature_created { let _ = std::fs::remove_file(&staged_signature); }
    }
    result
}

fn keep_the_original(original: &std::fs::File, previous: &Path) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    let source = std::ffi::CString::new(format!("/proc/{}/fd/{}", std::process::id(), original.as_raw_fd())).map_err(|why| format!("The updater could not inspect or preserve its installation file: {why}. The operator should repair the installation path and its ownership and permissions before retrying."))?;
    let destination = std::ffi::CString::new(previous.as_os_str().as_bytes()).map_err(|why| format!("The updater could not inspect or preserve its installation file: {why}. The operator should repair the installation path and its ownership and permissions before retrying."))?;
    // SAFETY: both terminated paths remain live and the source descriptor is held throughout linkat.
    if unsafe { libc::linkat(libc::AT_FDCWD, source.as_ptr(), libc::AT_FDCWD, destination.as_ptr(), libc::AT_SYMLINK_FOLLOW) } == 0 { return Ok(()); }
    let error = std::io::Error::last_os_error();
    if !matches!(error.raw_os_error(), Some(libc::ENOENT | libc::EXDEV)) { return Err(format!("The running binary could not be kept: {error}. Nothing was replaced. The operator should repair the rollback binary path and its ownership and permissions, then retry.")); }
    let mut old = original.try_clone().map_err(|why| format!("The updater could not inspect or preserve its installation file: {why}. The operator should repair the installation path and its ownership and permissions before retrying."))?;
    std::io::Seek::rewind(&mut old).map_err(|why| format!("The updater could not inspect or preserve its installation file: {why}. The operator should repair the installation path and its ownership and permissions before retrying."))?;
    let mode = original.metadata().map_err(|why| format!("The updater could not inspect or preserve its installation file: {why}. The operator should repair the installation path and its ownership and permissions before retrying."))?.permissions().mode();
    let mut saved = std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).custom_flags(libc::O_NOFOLLOW).open(previous).map_err(|why| format!("The running binary could not be kept: {why}. Nothing was replaced. The operator should repair the rollback binary path and its ownership and permissions, then retry."))?;
    std::io::copy(&mut old, &mut saved).and_then(|_| saved.sync_all()).map_err(|why| format!("The running binary could not be kept: {why}. Nothing was replaced. The operator should repair the rollback binary path and its ownership and permissions, then retry."))
}

fn digest_of(path: &Path) -> Result<Vec<u8>, String> {
    let mut file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)
        .map_err(|why| format!("The update bytes at {} could not be opened: {why}. The operator should repair this file's ownership and permissions before retrying.", path.display()))?;
    let digest = digest_file(&mut file, path)?;
    let file_metadata = file.metadata().map_err(|why| format!("The held update file could not be inspected: {why}. The operator should inspect the installation file's permissions and retry."))?;
    let placed = std::fs::symlink_metadata(path).map_err(|why| format!("The update path at {} could not be read back: {why}. The operator should repair the installation path and retry.", path.display()))?;
    if !placed.is_file() || placed.dev() != file_metadata.dev() || placed.ino() != file_metadata.ino() { return Err(format!("{} was replaced while its update bytes were checked. The operator must stop other writers and retry.", path.display())); }
    Ok(digest)
}

fn digest_file(file: &mut std::fs::File, path: &Path) -> Result<Vec<u8>, String> {
    use sha2::Digest;
    std::io::Seek::rewind(file).map_err(|why| format!("The held update file at {} could not be read from its beginning: {why}. The operator should inspect the file's permissions and retry.", path.display()))?;
    let metadata = file.metadata().map_err(|why| format!("The update file at {} could not be inspected: {why}. The operator should repair its permissions and retry.", path.display()))?;
    if !metadata.is_file() { return Err(format!("{} is not an ordinary update file. The operator must move it aside and restore the installed or rollback binary before retrying.", path.display())); }
    let mut digest = sha2::Sha256::new();
    let mut bytes = [0u8; 64 * 1024];
    let mut remaining = metadata.len();
    while remaining > 0 {
        let limit = remaining.min(bytes.len() as u64) as usize;
        let count = file.read(&mut bytes[..limit]).map_err(|why| format!("The update bytes at {} could not be read: {why}. The operator should repair this file's permissions and retry.", path.display()))?;
        if count == 0 { return Err(format!("{} changed while its update bytes were checked. The operator must stop other writers and retry.", path.display())); }
        digest.update(&bytes[..count]);
        remaining -= count as u64;
    }
    let after = file.metadata().map_err(|why| format!("The update file at {} could not be inspected after reading: {why}. The operator should repair its permissions and retry.", path.display()))?;
    if after.len() != metadata.len() { return Err(format!("{} changed size while its update bytes were checked. The operator must stop other writers and retry.", path.display())); }
    Ok(digest.finalize().to_vec())
}

fn require_bytes(path: &Path, expected: &[u8], purpose: &str) -> Result<(), String> {
    if digest_of(path)? != expected {
        return Err(format!("The {purpose} at {} changed after it was checked. The operator must stop other writers and restore a trusted copy; this update is not complete.", path.display()));
    }
    Ok(())
}

fn restore_original(exe: &Path, original: &[u8]) -> Result<(), String> {
    require_bytes(&previous_of(exe), original, "rollback copy")?;
    put_the_previous_back(exe)?;
    require_bytes(exe, original, "restored original binary")
}

fn require_previous_consumed(exe: &Path) -> Result<(), String> {
    let previous = previous_of(exe);
    match std::fs::symlink_metadata(&previous) {
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(()),
        _ => Err(format!("The previous binary path {} still exists or cannot be checked after rollback. The operator must inspect both binary paths before retrying.", previous.display())),
    }
}

pub fn put_the_previous_back(exe: &Path) -> Result<(), String> {
    #[cfg(test)]
    { put_the_previous_back_checked(exe, &|| {}) }
    #[cfg(not(test))]
    { put_the_previous_back_checked(exe) }
}

fn put_the_previous_back_checked(exe: &Path, #[cfg(test)] between: &dyn Fn()) -> Result<(), String> {
    let previous = previous_of(exe);
    if !previous.exists() {
        return Err(format!("There is no {} to go back to. The operator should install a trusted release or restore the original binary from a backup.", previous.display()));
    }
    let expected = digest_of(&previous)?;
    let signature = signature_of(exe);
    match std::fs::read(&signature) {
        Ok(_) => {}
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => {}
        Err(why) => return Err(format!("The current signature cannot be read before rollback: {why}. The previous binary was kept; the operator should repair the signature path and retry.")),
    }
    let staged_signature = sibling_named(&signature, ".new");
    clear_what_a_crash_left(&staged_signature);
    let previous_signature = signature_of(&previous);
    let staged = if previous_signature.exists() {
        let bytes = std::fs::read(&previous_signature).map_err(|why| format!("The updater could not inspect or preserve its installation file: {why}. The operator should repair the installation path and its ownership and permissions before retrying."))?;
        crate::storage::atomic::write_new(&staged_signature, &bytes, crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data)
            .map_err(|why| format!("The previous signature could not be prepared: {why}. The previous binary was kept for retry. The operator should repair the signature path and its ownership and permissions, then retry."))?;
        true
    } else {
        false
    };
    if let Err(why) = std::fs::rename(&previous, exe) {
        if staged { let _ = std::fs::remove_file(&staged_signature); }
        return Err(format!("{} could not be put back: {why}. The current binary and its signature were kept and the previous binary was kept for retry. The operator must repair the binary path and its permissions before retrying.", previous.display()));
    }
    #[cfg(test)]
    between();
    if staged {
        std::fs::rename(&staged_signature, &signature).map_err(|why| format!("The previous binary was put back, but its signature could not be put beside it: {why}. It is staged at {}, and the next update or daemon start puts it in place. The operator should repair the signature path and its ownership and permissions, then retry.", staged_signature.display()))?;
    } else if let Err(why) = std::fs::remove_file(&signature)
        && why.kind() != std::io::ErrorKind::NotFound
    {
        return Err(format!("The previous binary was put back, but the signature of the release it replaced could not be removed: {why}. The operator should repair the signature path and its ownership and permissions, then retry."));
    }
    require_bytes(exe, &expected, "restored previous binary")?;
    require_previous_consumed(exe)?;
    if let Err(why) = std::fs::remove_file(&previous_signature) && why.kind() != std::io::ErrorKind::NotFound {
        return Err(format!("The previous binary was restored, but its old signature at {} could not be removed: {why}. The operator must repair that path before retrying.", previous_signature.display()));
    }
    Ok(())
}

pub fn spawn_once_written(command: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    let mut tries = 0;
    loop {
        match command.spawn() {
            Err(why) if why.raw_os_error() == Some(libc::ETXTBSY) && tries < 40 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            other => return other,
        }
    }
}

pub fn runs_from(pid: u32, exe: &Path) -> bool {
    let (Ok(running), Ok(installed)) = (std::fs::metadata(format!("/proc/{pid}/exe")), std::fs::metadata(exe)) else {
        return false;
    };
    running.dev() == installed.dev() && running.ino() == installed.ino()
}

fn answers_its_version(exe: &Path, version: &str, within: Duration) -> Result<(), String> {
    let deadline = Instant::now() + within;
    let mut command = std::process::Command::new(exe);
    command.arg("version").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).process_group(0);
    let mut child = spawn_once_written(&mut command).map_err(|why| format!("the new binary did not start: {why}. The operator should check the installation folder, executable permissions and available resources before retrying; if the problem persists, the Resolute maintainer must repair the release binary."))?;
    let mut output = child.stdout.take().ok_or_else(|| "the version output was not opened. The operator should check the installation folder, executable permissions and available resources before retrying; if the problem persists, the Resolute maintainer must repair the release binary.".to_string())?;
    let fd = output.as_raw_fd();
    // SAFETY: fd is owned by the live stdout handle and fcntl only changes its descriptor flags.
    let nonblocking = unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) };
    let checked = (|| {
        if nonblocking < 0 { return Err("the version output could not be read within its deadline. The operator should check the installation folder, executable permissions and available resources before retrying; if the problem persists, the Resolute maintainer must repair the release binary.".into()); }
        let mut said = Vec::new();
        let mut ended = false;
        loop {
            let mut bytes = [0u8; 1024];
            loop {
                match output.read(&mut bytes) {
                    Ok(0) => { ended = true; break; }
                    Ok(count) => {
                        said.extend_from_slice(&bytes[..count]);
                        if said.len() > 4096 { return Err("the new binary wrote too much version output. The Resolute maintainer must publish a runnable binary that reports the offered version before the operator retries.".into()); }
                    }
                    Err(why) if why.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(why) => return Err(format!("the version output could not be read: {why}. The operator should check the installation folder, executable permissions and available resources before retrying; if the problem persists, the Resolute maintainer must repair the release binary.")),
                }
            }
            if let Some(status) = child.try_wait().map_err(|why| format!("The updater could not read the new binary's exit status: {why}. The Resolute maintainer must repair version-process tracking; the operator can inspect the daemon log before retrying."))?
                && ended
            {
                let said = String::from_utf8_lossy(&said);
                return if status.success() && said.trim() == format!("resolute {}", version.trim_start_matches('v')) {
                    Ok(())
                } else {
                    Err(format!("the new binary did not say it is {version} (it said \"{}\"). The Resolute maintainer must publish a runnable binary that reports the offered version before the operator retries.", super::release::as_printed(&said)))
                };
            }
            if Instant::now() >= deadline { return Err(format!("the new binary did not answer within {} s. The Resolute maintainer must publish a runnable binary that reports the offered version before the operator retries.", within.as_secs())); }
            std::thread::sleep(Duration::from_millis(10));
        }
    })();
    if checked.is_err() {
        // SAFETY: the child was started in its own process group, whose ID is its PID.
        unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL); }
        let _ = child.kill();
        let _ = child.wait();
    }
    checked
}

fn daemon_answers_from(exe: &Path, service: &mut dyn Service, within: Duration) -> Result<(), String> {
    let deadline = Instant::now() + within;
    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
        if let Some(pid) = service.answering_pid_within(remaining.min(Duration::from_millis(250)))?
            && Instant::now() < deadline && runs_from(pid, exe)
        {
            return Ok(());
        }
        if let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
            std::thread::sleep(remaining.min(Duration::from_millis(25)));
        }
    }
    Err(format!("the daemon was not running the new binary and answering within {} ms. The operator should inspect `resolute daemon status` and the daemon log, repair the startup failure and retry", within.as_millis()))
}

fn daemon_comes_alive(exe: &Path, service: &mut dyn Service, within: Duration) -> Result<(), String> {
    service.restart()?;
    daemon_answers_from(exe, service, within)
}

pub fn install_release(exe: &Path, fetched: &super::release::Fetched, service: &mut dyn Service, within: Duration) -> Result<Applied, String> {
    install_release_with_key(exe, fetched, service, within, &crate::security::signing::embedded_key())
}

fn install_release_with_key(exe: &Path, fetched: &super::release::Fetched, service: &mut dyn Service, within: Duration, key: &crate::security::signing::PublicKey) -> Result<Applied, String> {
    #[cfg(test)]
    { install_release_with_key_checked(exe, fetched, service, within, key, &|_| {}, &|_| {}) }
    #[cfg(not(test))]
    { install_release_with_key_checked(exe, fetched, service, within, key) }
}

fn install_release_with_key_checked(exe: &Path, fetched: &super::release::Fetched, service: &mut dyn Service, within: Duration, key: &crate::security::signing::PublicKey, #[cfg(test)] finishing: &dyn Fn(&Path), #[cfg(test)] placed: &dyn Fn(&Path)) -> Result<Applied, String> {
    super::space::require_update_room(exe, fetched.binary.len() as u64, service.disk_free_floor_bytes()?, service.data_root())?;
    let canonical = std::fs::canonicalize(exe).map_err(|why| format!("The installed binary could not be resolved: {why}. The operator should repair the installed binary path and its ownership and permissions, then retry."))?;
    let original_file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&canonical).map_err(|why| format!("The installed binary could not be opened: {why}. The operator should repair the installed binary path and its ownership and permissions, then retry."))?;
    let original = original_file.metadata().map_err(|why| format!("The installed binary could not be read: {why}. The operator should repair the installed binary path and its ownership and permissions, then retry."))?;
    if !original.is_file() { return Err("The installed binary is not an ordinary file. Nothing was replaced. The operator should restore an ordinary trusted executable at the installed binary path before retrying.".into()); }
    let parent = canonical.parent().ok_or_else(|| "The installed binary has no parent folder. The operator must select a named executable in its installation folder and retry.".to_string())?;
    let directory = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(parent)
        .map_err(|why| format!("The installation folder could not be held: {why}. Nothing was replaced. The operator should repair the installation folder and its ownership and permissions, then retry."))?;
    let resolved = std::fs::read_link(format!("/proc/self/fd/{}", directory.as_raw_fd())).map_err(|why| format!("The updater could not inspect or preserve its installation file: {why}. The operator should repair the installation path and its ownership and permissions before retrying."))?;
    if resolved != parent { return Err("The installation folder changed while it was opened. Nothing was replaced. The operator must stop other writers to the installation folder and retry.".into()); }
    let held = PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), directory.as_raw_fd())).join(canonical.file_name().ok_or_else(|| "The installed binary has no file name. The operator must select a named executable in its installation folder and retry.".to_string())?);
    #[cfg(test)]
    writable_probe(&canonical, &held, &|| {})?;
    #[cfg(not(test))]
    writable_probe(&canonical, &held)?;
    let _update_lock = hold_the_updater_executable(&held)?.ok_or_else(|| "Another update is already in progress. The operator should retry when it finishes; nothing was replaced.".to_string())?;
    match recover_held(&held).map_err(|why| naming_the_record(&canonical, &why))? {
        Recovery::Restored(said) => return Err(said),
        Recovery::Notice(said) => crate::output::tell_whoever_acted(&said.to_string()),
        _ => {}
    }
    let now = std::fs::symlink_metadata(&held).map_err(|why| format!("The installed binary could not be read: {why}. The operator should repair the installed binary path and its ownership and permissions, then retry."))?;
    if !now.is_file() || now.dev() != original.dev() || now.ino() != original.ino() {
        return Err("The installed binary changed after it was checked. Nothing was replaced. The operator must stop other writers to the installation folder and retry.".into());
    }
    let exe = held.as_path();
    finish_a_placement_a_crash_cut_short(exe, key)?;
    let original_digest = digest_file(&mut original_file.try_clone().map_err(|why| format!("The checked original binary could not be held for read-back: {why}. The operator should inspect the account's file-descriptor limits and retry."))?, &canonical)?;
    let installed_digest = { use sha2::Digest; sha2::Sha256::digest(&fetched.binary).to_vec() };
    if original_digest == installed_digest {
        return Ok(Applied::AlreadyInstalled { version: fetched.version.clone() });
    }
    let was_running = service.daemon_state()?;

    let attempt = Unconfirmed { version: fetched.version.clone(), original: original_digest.clone(), placed: installed_digest.clone(), home: service.data_root().map(Path::to_path_buf) };
    let body = serde_json::to_vec(&serde_json::json!({"version": attempt.version, "original": attempt.original, "placed": attempt.placed, "home": attempt.home})).map_err(|why| format!("The update recovery record could not be encoded: {why}. Nothing was replaced. The Resolute maintainer must repair the recovery record encoding before the operator retries."))?;
    let mut bytes = PLACEMENT_PHASE.to_vec();
    bytes.extend_from_slice(b"0,");
    bytes.extend_from_slice(&body[1..]);
    crate::storage::atomic::write_new(&sibling_named(exe, ".unconfirmed"), &bytes, crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data).map_err(|why| format!("The update recovery record could not be written: {why}. Nothing was replaced. The operator should repair the installation folder ownership and permissions and retry."))?;
    let held_for_its_decision = (|| -> Result<std::fs::File, String> {
        let placement = std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(sibling_named(exe, ".unconfirmed")).map_err(|why| format!("The placement record could not be held for its decision: {why}. Nothing was replaced. The operator should repair the placement record ownership and permissions and retry."))?;
        if !placement.metadata().map_err(|why| format!("The placement record metadata could not be read: {why}. Nothing was replaced. The operator should repair the record ownership and permissions and retry."))?.is_file() { return Err("The placement record is not an ordinary file. Nothing was replaced. The operator should restore a trusted release and move the invalid placement record aside before retrying.".into()); }
        note_install_begun(&attempt, &format!("Installing {}; not yet confirmed.", fetched.version)).map_err(|why| format!("{why} Nothing was replaced, and the operator can retry the update once that is repaired."))?;
        Ok(placement)
    })();
    let mut placement = match held_for_its_decision {
        Ok(placement) => placement,
        Err(why) => return Err(match clear_attempt(exe) { Ok(()) => why, Err(left) => format!("{why} The operator must also repair this, or the next start reads the update as cut short: {left}") }),
    };
    if let Err(why) = place(exe, fetched, &original_file) {
        if std::fs::metadata(exe).is_ok_and(|now| now.dev() != original.dev() || now.ino() != original.ino()) {
            restore_original(exe, &original_digest).map_err(|restore| format!("{why}; restoring the previous binary failed: {restore}. The operator should repair the installed binary path and its ownership and permissions, then retry."))?;
        }
        let noted = record_attempt(&attempt, false, &why);
        clear_attempt(exe)?;
        return Err(match noted { Ok(()) => why, Err(unnoted) => format!("{why} The outcome was not noted either, which the operator can repair as this says: {unnoted}") });
    }
    #[cfg(test)]
    placed(exe);
    let answered = require_bytes(exe, &installed_digest, "installed release").and_then(|()| answers_its_version(exe, &fetched.version, within));
    let restarting = was_running && answered.is_ok();
    let checked = answered.and_then(|()| if restarting { daemon_comes_alive(exe, service, within) } else { Ok(()) })
        .and_then(|()| require_bytes(exe, &installed_digest, "installed release"))
        .and_then(|()| require_bytes(&previous_of(exe), &original_digest, "rollback copy"));
    match checked {
        Ok(()) => {
            #[cfg(test)]
            finishing(exe);
            mark_placement(&mut placement, 1)?;
            let success = format!("Resolute {} is installed and its checks passed.", fetched.version);
            let said = finish_decided_placement(exe, &attempt, true, &success);
            if said != success { say_placement_notice(&attempt, &said); }
            Ok(Applied::Installed { version: fetched.version.clone(), restarted: was_running })
        },
        Err(why) => {
            restore_original(exe, &original_digest)?;
            if was_running {
                let resumed = if restarting { daemon_comes_alive(exe, service, within) } else { daemon_answers_from(exe, service, within) };
                if let Err(again) = resumed {
                    let state = match service.daemon_state() { Ok(true) => "still running", Ok(false) => "not running", Err(_) => "in a state this account cannot read" };
                    mark_placement(&mut placement, 2)?;
                    let said = format!("{why}; the previous binary was put back, but its restart was not verified: {again}; the daemon is {state}. The operator must inspect `resolute daemon status` and the daemon log and repair the startup failure before retrying.{}", default_rollback_notice(attempt.home.as_deref()));
                    let said = finish_decided_placement(exe, &attempt, false, &said);
                    return Err(said);
                }
            }
            require_bytes(exe, &original_digest, "restored original binary")?;
            require_previous_consumed(exe)?;
            let why = format!("{why}{}", default_rollback_notice(attempt.home.as_deref()));
            record_attempt(&attempt, false, &format!("Resolute {} did not come alive ({why}); the previous binary was put back.", fetched.version))?;
            clear_attempt(exe)?;
            Ok(Applied::RolledBack { version: fetched.version.clone(), why })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(tag: &str) -> PathBuf {
        let dir = crate::storage::scratch::root().join(format!("update-apply-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn script(path: &Path, body: &str) {
        std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }


    #[test]
    fn an_update_refused_before_it_replaced_anything_leaves_no_record_that_holds_the_next_start() {
        let root = folder("refused-before-placing");
        let home = root.join("home");
        std::fs::create_dir_all(home.join("update.json")).unwrap();
        let exe = root.join("resolute");
        script(&exe, "echo resolute 0.2.0");
        struct Offline { home: PathBuf }
        impl Service for Offline {
            fn data_root(&self) -> Option<&Path> { Some(&self.home) }
            fn daemon_running(&mut self) -> bool { false }
            fn restart(&mut self) -> Result<(), String> { panic!("no daemon to restart") }
            fn answering_pid(&mut self) -> Option<u32> { None }
            fn answering_pid_within(&mut self, _: Duration) -> Result<Option<u32>, String> { Ok(None) }
        }
        let result = install_release_with_key_checked(&exe, &release("0.3.0", "echo resolute 0.3.0"), &mut Offline { home: home.clone() }, Duration::from_secs(1), &crate::security::signing::PublicKey::Absent, &|_| {}, &|_| {});
        let record_left = sibling_named(&exe, ".unconfirmed").exists();
        let recovered = recover_unconfirmed(&exe);
        let bytes = std::fs::read_to_string(&exe).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(result.as_ref().is_err_and(|why| why.contains("could not be recorded")), "the control failed: the outcome record did not stop the update before it placed anything: {result:?}");
        assert_eq!(bytes, "#!/bin/sh\necho resolute 0.2.0\n", "an update stopped before placing changed the binary");
        assert!(!record_left && matches!(recovered, Ok(Recovery::Nothing)), "an update stopped before it replaced anything left a record that holds the next start: {recovered:?}");
    }

    #[test]
    fn an_update_killed_in_the_liveness_check_remains_unconfirmed() {
        use std::os::unix::process::ExitStatusExt;
        let root = folder("liveness-interruption");
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        crate::daemon::updates::record_outcome(&home, true, "settled release").unwrap();
        let done = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "update::apply::tests::interrupt_the_liveness_check", "--ignored", "--nocapture"])
            .env("UPDATE_RECOVERY_ROOT", &root).output().unwrap();
        assert_eq!(done.status.signal(), Some(libc::SIGKILL), "the fixture did not die inside the check: {}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
        let known = crate::daemon::updates::known_releases(&home);
        assert!(known.outcome.as_deref().is_some_and(|said| said.contains("0.3.0") && said.contains("not yet confirmed")) && !known.installed, "a killed placement kept the settled outcome: {known:?}");
        let exe = root.join("resolute");
        let recovered = recover_unconfirmed(&exe).unwrap();
        assert!(matches!(recovered, Recovery::Restored(ref said) if said.contains("0.3.0") && said.contains("put back")), "the next run did not recover: {recovered:?}");
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "#!/bin/sh\necho resolute 0.2.0\n");
        assert!(!sibling_named(&exe, ".unconfirmed").exists());
        assert!(!crate::daemon::updates::known_releases(&home).installed);
        assert_eq!(recover_unconfirmed(&exe).unwrap(), Recovery::Nothing);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[ignore = "invoked by an isolated process that kills itself in the check"]
    fn interrupt_the_liveness_check() {
        struct Interrupted { home: PathBuf }
        impl Service for Interrupted {
            fn data_root(&self) -> Option<&Path> { Some(&self.home) }
            fn daemon_running(&mut self) -> bool { true }
            fn restart(&mut self) -> Result<(), String> {
                // SAFETY: This signals only the isolated test process executing this hook.
                unsafe { libc::raise(libc::SIGKILL); }
                unreachable!()
            }
            fn answering_pid(&mut self) -> Option<u32> { None }
            fn answering_pid_within(&mut self, _: Duration) -> Result<Option<u32>, String> { Ok(None) }
        }
        let root = PathBuf::from(std::env::var_os("UPDATE_RECOVERY_ROOT").unwrap());
        let exe = root.join("resolute");
        script(&exe, "echo resolute 0.2.0");
        let mut service = Interrupted { home: root.join("home") };
        let _ = install_release_with_key(&exe, &release("0.3.0", "echo resolute 0.3.0"), &mut service, Duration::from_secs(1), &crate::security::signing::PublicKey::Absent);
        panic!("the liveness check never reached its kill hook");
    }
    #[test]
    fn a_rollback_names_data_the_restored_release_cannot_read() {
        let root = folder("rollback-data-notice");
        let home = root.join("home");
        let layout = crate::storage::Layout::at(&home);
        let prompts = root.join("relocated-prompts");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(layout.config(), format!("[stores]\nprompts = {:?}\n", prompts.to_str().unwrap())).unwrap();
        std::fs::create_dir_all(&prompts).unwrap();
        let database = prompts.join(crate::storage::stores::PROMPTS_FILE);
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection.execute_batch("CREATE TABLE schema_version(version INTEGER); INSERT INTO schema_version VALUES (2147483647);").unwrap();
        drop(connection);
        let exe = root.join("resolute");
        script(&exe, "echo resolute 0.2.0");
        struct Offline { home: PathBuf }
        impl Service for Offline {
            fn data_root(&self) -> Option<&Path> { Some(&self.home) }
            fn daemon_running(&mut self) -> bool { false }
            fn restart(&mut self) -> Result<(), String> { panic!("no daemon to restart") }
            fn answering_pid(&mut self) -> Option<u32> { None }
            fn answering_pid_within(&mut self, _: Duration) -> Result<Option<u32>, String> { Ok(None) }
        }
        let result = install_release_with_key(&exe, &release("0.3.0", "echo resolute 0.1.0"), &mut Offline { home }, Duration::from_secs(1), &crate::security::signing::PublicKey::Absent).unwrap();
        let said = format!("{result:?}");
        std::fs::remove_dir_all(&root).unwrap();
        assert!(said.contains("held out") && said.contains(&database.display().to_string()) && said.contains("compatible release"), "the rollback hid the data it cannot read: {said}");
    }
    #[test]
    fn recovery_never_overwrites_a_live_check_or_a_changed_binary() {
        let root = folder("recovery-controls");
        let exe = root.join("resolute");
        script(&exe, "echo resolute 0.3.0");
        let placed = digest_of(&exe).unwrap();
        script(&previous_of(&exe), "echo resolute 0.2.0");
        let original = digest_of(&previous_of(&exe)).unwrap();
        let pending = sibling_named(&exe, ".unconfirmed");
        let journal = serde_json::json!({"version":"0.3.0", "original":original, "placed":placed, "home":null});
        std::fs::write(&pending, serde_json::to_vec(&journal).unwrap()).unwrap();
        let lock = hold_the_updater_executable(&exe).unwrap().unwrap();
        assert_eq!(recover_unconfirmed(&exe).unwrap(), Recovery::Checking);
        assert_eq!(digest_of(&exe).unwrap(), placed);
        lock.unlock().unwrap();
        drop(lock);
        script(&exe, "echo unrelated");
        let changed = std::fs::read(&exe).unwrap();
        assert!(matches!(recover_unconfirmed(&exe).unwrap(), Recovery::Notice(ref said) if said.contains("obsolete") && said.contains("inspect")));
        assert_eq!(std::fs::read(&exe).unwrap(), changed);
        assert!(!pending.exists() && previous_of(&exe).exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn recovery_keeps_its_record_when_the_rollback_copy_is_unreachable() {
        let root = folder("recovery-missing-copy");
        let exe = root.join("resolute");
        script(&exe, "echo resolute 0.3.0");
        let placed = digest_of(&exe).unwrap();
        let pending = sibling_named(&exe, ".unconfirmed");
        let journal = serde_json::json!({"version":"0.3.0", "original":vec![0_u8; 32], "placed":placed, "home":null});
        std::fs::write(&pending, serde_json::to_vec(&journal).unwrap()).unwrap();
        assert!(recover_unconfirmed(&exe).is_err());
        assert!(pending.exists());
        assert_eq!(digest_of(&exe).unwrap(), placed);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_failed_restart_after_rollback_does_not_leave_a_placement_intent() {
        let root = folder("rollback-restart-record");
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let exe = root.join("resolute");
        script(&exe, "echo resolute 0.2.0");
        struct FailedRestart { home: PathBuf, attempts: usize }
        impl Service for FailedRestart {
            fn data_root(&self) -> Option<&Path> { Some(&self.home) }
            fn daemon_running(&mut self) -> bool { false }
            fn daemon_state(&mut self) -> Result<bool, String> { Ok(true) }
            fn restart(&mut self) -> Result<(), String> { self.attempts += 1; Err("the daemon restart did not answer".into()) }
            fn answering_pid(&mut self) -> Option<u32> { None }
            fn answering_pid_within(&mut self, _: Duration) -> Result<Option<u32>, String> { Ok(None) }
        }
        let mut service = FailedRestart { home: home.clone(), attempts: 0 };
        let result = install_release_with_key(&exe, &release("0.3.0", "echo resolute 0.3.0"), &mut service, Duration::from_secs(1), &crate::security::signing::PublicKey::Absent).unwrap_err();
        let pending = sibling_named(&exe, ".unconfirmed").exists();
        let outcome = crate::daemon::updates::known_releases(&home);
        let recovery = recover_unconfirmed(&exe).unwrap();
        let original = std::fs::read_to_string(&exe).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(service.attempts, 2, "both daemon restarts must have been attempted");
        assert!(result.contains("restart was not verified"));
        assert!(!pending && outcome.outcome.as_deref().is_some_and(|said| said.contains("restart was not verified")) && !outcome.installed, "the rollback kept an obsolete intent or hid its failed restart: pending={pending}, outcome={outcome:?}");
        assert_eq!(recovery, Recovery::Nothing, "the next start was refused as if an update had been interrupted");
        assert!(original.contains("0.2.0"));
    }

    fn a_verified_release_survives_record_failure(status: bool) {
        let root = folder(if status { "verified-status-failure" } else { "verified-cleanup-failure" });
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let exe = root.join("resolute");
        script(&exe, "echo resolute 0.2.0");
        if !status {
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o555)).unwrap();
            let probe = std::fs::File::create(root.join("probe"));
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
            if probe.is_ok() {
                std::fs::remove_dir_all(&root).unwrap();
                crate::enforcement::stood_down("a verified update's unwritable cleanup folder", Some("this account can write a directory even at mode 0555"), "a run as an ordinary account");
                return;
            }
        }
        struct Offline { home: PathBuf }
        impl Service for Offline {
            fn data_root(&self) -> Option<&Path> { Some(&self.home) }
            fn daemon_running(&mut self) -> bool { false }
            fn restart(&mut self) -> Result<(), String> { panic!("no daemon to restart") }
            fn answering_pid(&mut self) -> Option<u32> { None }
            fn answering_pid_within(&mut self, _: Duration) -> Result<Option<u32>, String> { Ok(None) }
        }
        let fetched = release("0.3.0", "echo resolute 0.3.0");
        let result = install_release_with_key_checked(&exe, &fetched, &mut Offline { home: home.clone() }, Duration::from_secs(1), &crate::security::signing::PublicKey::Absent, &|_| {
            if status {
                std::fs::remove_file(home.join("update.json")).unwrap();
                std::fs::create_dir(home.join("update.json")).unwrap();
            } else {
                std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o555)).unwrap();
            }
        }, &|_| {});
        let still_readonly = if status { None } else { Some(recover_unconfirmed(&exe)) };
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        if status { std::fs::remove_dir(home.join("update.json")).unwrap(); }
        let recovered = recover_unconfirmed(&exe);
        let bytes = std::fs::read(&exe).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(matches!(result, Ok(Applied::Installed { .. })), "a verified release was refused for an outcome or cleanup failure: {result:?}");
        assert!(!matches!(recovered, Ok(Recovery::Restored(_))), "the next run rolled back a verified release: {recovered:?}");
        assert_eq!(bytes, fetched.binary, "the verified release was undone");
        assert!(still_readonly.as_ref().is_none_or(|result| result.as_ref().is_ok_and(|notice| !matches!(notice, Recovery::Restored(_)))), "a decided record blocked the next start while its folder stayed unwritable: {still_readonly:?}");
    }

    #[test]
    fn a_verified_release_is_kept_when_the_outcome_cannot_be_written() { a_verified_release_survives_record_failure(true); }

    #[test]
    fn a_verified_release_is_kept_when_the_intent_cannot_be_cleared() { a_verified_release_survives_record_failure(false); }

    struct NoDaemon;

    impl Service for NoDaemon {
        fn daemon_running(&mut self) -> bool {
            false
        }
        fn restart(&mut self) -> Result<(), String> {
            panic!("no daemon was running, so none is restarted")
        }
        fn answering_pid(&mut self) -> Option<u32> { None }
        fn answering_pid_within(&mut self, _: Duration) -> Result<Option<u32>, String> { Ok(None) }
    }

    #[test]
    fn a_restart_refused_by_a_new_turn_says_the_daemon_kept_running() {
        struct Working { attempts: usize }
        impl Service for Working {
            fn daemon_running(&mut self) -> bool { true }
            fn restart(&mut self) -> Result<(), String> {
                self.attempts += 1;
                Err("Update restart waits: a turn is in progress. Retry after the sessions finish.".into())
            }
            fn answering_pid(&mut self) -> Option<u32> { None }
            fn answering_pid_within(&mut self, _: Duration) -> Result<Option<u32>, String> { Ok(None) }
        }
        let root = folder("restart-refused");
        let exe = root.join("resolute");
        script(&exe, "echo resolute 0.1.0");
        let mut service = Working { attempts: 0 };
        let result = install_release(&exe, &release("0.2.0", "echo resolute 0.2.0"), &mut service, Duration::from_secs(3));
        assert_eq!(service.attempts, 2);
        let said = format!("{result:?}");
        assert!(!said.contains("did not start again"), "{said}");
        assert!(said.contains("still running"), "{said}");
        assert!(std::fs::read_to_string(&exe).unwrap().contains("0.1.0"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_low_disk_update_refuses_before_writing_its_placement() {
        let root = folder("low-disk-placement");
        let exe = root.join("resolute");
        script(&exe, "echo resolute 0.1.0");
        let before = std::fs::read(&exe).unwrap();
        crate::update::space::FREE_BYTES.with(|free| free.set(Some(0)));
        let result = install_release(&exe, &release("0.2.0", "echo resolute 0.2.0"), &mut NoDaemon, Duration::from_secs(3));
        crate::update::space::FREE_BYTES.with(|free| free.set(None));
        let unchanged = std::fs::read(&exe).unwrap() == before;
        let files = std::fs::read_dir(&root).unwrap().count();
        std::fs::remove_dir_all(root).unwrap();
        assert!(result.as_ref().is_err_and(|said| said.contains("bytes") && said.contains("free space")), "the low-disk update was not refused before placement: {result:?}");
        assert!(unchanged && files == 1, "a refused low-disk update wrote installation files");
    }

    fn release(version: &str, body: &str) -> super::super::release::Fetched {
        super::super::release::Fetched { version: version.into(), artifact: format!("resolute-v{version}-x86_64-linux-musl"), binary: format!("#!/bin/sh\n{body}\n").into_bytes(), signature: "signature".into() }
    }

    #[test]
    fn a_failed_update_keeps_the_existing_rollback_copy() {
        let root = folder("previous-copy");
        let exe = root.join("resolute");
        let previous = previous_of(&exe);
        script(&exe, "echo resolute 0.2.0");
        script(&previous, "echo resolute 0.1.0");
        let blocked = sibling_named(&signature_of(&exe), ".new");
        std::fs::create_dir(&blocked).unwrap();
        assert!(install_release(&exe, &release("0.3.0", "echo resolute 0.3.0"), &mut NoDaemon, Duration::from_secs(5)).is_err());
        assert!(std::fs::read_to_string(&exe).unwrap().contains("0.2.0"));
        assert!(std::fs::read_to_string(&previous).unwrap().contains("0.1.0"));
        std::fs::remove_dir(blocked).unwrap();
        let original = std::fs::File::open(&exe).unwrap();
        let failed = place_checked(&exe, &release("0.3.0", "echo resolute 0.3.0"), &original, &|| {
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o500)).unwrap();
        }, &|| {});
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(failed.is_err(), "the original-copy permission fault did not fire");
        assert_eq!(std::fs::read_to_string(&previous).ok(), Some("#!/bin/sh\necho resolute 0.1.0\n".into()), "the failed preparation deleted the earlier rollback copy");
        for path in [sibling_named(&exe, ".new"), sibling_named(&signature_of(&exe), ".new"), sibling_named(&previous, ".new")] { let _ = std::fs::remove_file(path); }
        let previous_signature = signature_of(&previous);
        std::fs::write(&previous_signature, "older signature").unwrap();
        std::fs::create_dir(signature_of(&exe)).unwrap();
        let failed = place(&exe, &release("0.3.0", "echo resolute 0.3.0"), &original);
        assert!(failed.is_err(), "the signature-read fault did not fire");
        assert!(std::fs::read_to_string(&previous).unwrap().contains("0.1.0"), "signature preparation replaced the earlier rollback binary");
        assert_eq!(std::fs::read_to_string(&previous_signature).unwrap(), "older signature", "signature preparation removed the earlier rollback signature");
        std::fs::remove_dir(signature_of(&exe)).unwrap();
        answers_its_version(&exe, "0.2.0", Duration::from_secs(5)).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_failed_signature_rollback_keeps_the_previous_binary_for_retry() {
        let root = folder("rollback-retry");
        let exe = root.join("resolute");
        let previous = previous_of(&exe);
        script(&exe, "echo resolute 0.2.0");
        script(&previous, "echo resolute 0.1.0");
        std::fs::write(signature_of(&previous), "previous signature").unwrap();
        std::fs::create_dir(signature_of(&exe)).unwrap();
        assert!(put_the_previous_back(&exe).is_err());
        assert!(previous.exists(), "a failed rollback consumed the only previous binary");
        assert!(std::fs::read_to_string(&exe).unwrap().contains("0.2.0"));
        std::fs::remove_dir(signature_of(&exe)).unwrap();
        put_the_previous_back(&exe).unwrap();
        assert!(std::fs::read_to_string(&exe).unwrap().contains("0.1.0"));
        assert_eq!(std::fs::read_to_string(signature_of(&exe)).unwrap(), "previous signature");
        answers_its_version(&exe, "0.1.0", Duration::from_secs(5)).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_interrupted_updater_can_retry_its_staged_files() {
        for kind in 0..4 {
            let root = folder(match kind { 0 => "binary-retry", 1 => "signature-retry", 2 => "previous-retry", _ => "previous-signature-retry" });
            let exe = root.join("resolute");
            script(&exe, "echo resolute 0.1.0");
            let stale = match kind { 0 => sibling_named(&exe, ".new"), 1 => sibling_named(&signature_of(&exe), ".new"), 2 => sibling_named(&previous_of(&exe), ".new"), _ => sibling_named(&signature_of(&previous_of(&exe)), ".new") };
            std::fs::write(&stale, "interrupted staging").unwrap();
            let result = install_release(&exe, &release("0.2.0", "echo resolute 0.2.0"), &mut NoDaemon, Duration::from_secs(5));
            assert!(matches!(result, Ok(Applied::Installed { .. })), "retry failed: {result:?}");
            assert!(!stale.exists(), "an interrupted staging record remained after installation");
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn the_updaters_writability_probe_keeps_the_chosen_parent() {
        let root = folder("held-probe");
        let chosen = root.join("chosen");
        let moved = root.join("moved");
        let outside = root.join("outside");
        std::fs::create_dir_all(&chosen).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let exe = chosen.join("resolute");
        script(&exe, "echo resolute 0.1.0");
        std::fs::write(outside.join("resolute.update-probe"), "outside bytes").unwrap();
        let result = writable_in_place_checked(&exe, &|| {
            std::fs::rename(&chosen, &moved).unwrap();
            std::os::unix::fs::symlink(&outside, &chosen).unwrap();
        });
        let protected = std::fs::read_to_string(outside.join("resolute.update-probe")).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(result.is_ok(), "the probe followed the replacement parent: {result:?}");
        assert_eq!(protected, "outside bytes");
    }

    #[test]
    fn a_changed_placed_binary_is_refused_before_any_byte_executes() {
        let dir = folder("changed-placement");
        let exe = dir.join("resolute");
        let marker = dir.join("executed");
        script(&exe, "echo resolute 0.1.0");
        let original = std::fs::read(&exe).unwrap();
        let fetched = release("0.2.0", "echo resolute 0.2.0");
        let result = install_release_with_key_checked(&exe, &fetched, &mut NoDaemon, Duration::from_secs(5), &crate::security::signing::PublicKey::Absent, &|_| {}, &|placed| {
            script(placed, &format!("touch '{}'\necho resolute 0.2.0", marker.display()));
        }).unwrap();
        assert!(!marker.exists(), "a placed binary with different bytes executed before its digest was checked");
        assert!(matches!(result, Applied::RolledBack { .. }), "{result:?}");
        assert_eq!(std::fs::read(&exe).unwrap(), original);
        let clean = install_release(&exe, &fetched, &mut NoDaemon, Duration::from_secs(5)).unwrap();
        assert!(matches!(clean, Applied::Installed { .. }), "{clean:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_binary_that_answers_its_version_stays_and_the_old_one_is_kept() {
        let dir = folder("answers");
        let exe = dir.join("resolute");
        script(&exe, "echo resolute 0.1.0");
        let applied = install_release(&exe, &release("0.2.0", "echo resolute 0.2.0"), &mut NoDaemon, Duration::from_secs(5)).unwrap();
        assert_eq!(applied, Applied::Installed { version: "0.2.0".into(), restarted: false });
        assert!(std::fs::read_to_string(&exe).unwrap().contains("0.2.0"));
        assert!(std::fs::read_to_string(previous_of(&exe)).unwrap().contains("0.1.0"));
        assert_eq!(std::fs::read_to_string(signature_of(&exe)).unwrap(), "signature");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_second_install_of_the_release_already_in_place_keeps_the_rollback_copy() {
        let dir = folder("twice");
        let exe = dir.join("resolute");
        script(&exe, "echo resolute 0.1.0");
        let first = install_release(&exe, &release("0.2.0", "echo resolute 0.2.0"), &mut NoDaemon, Duration::from_secs(5)).unwrap();
        assert_eq!(first, Applied::Installed { version: "0.2.0".into(), restarted: false }, "the control failed");
        let second = install_release(&exe, &release("0.2.0", "echo resolute 0.2.0"), &mut NoDaemon, Duration::from_secs(5)).unwrap();
        assert_eq!(second, Applied::AlreadyInstalled { version: "0.2.0".into() }, "a second updater that started before the first finished installed the same release again");
        assert!(
            std::fs::read_to_string(previous_of(&exe)).unwrap().contains("0.1.0"),
            "the second install replaced the real rollback copy with the release it installed"
        );
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
        install_release(&exe, &release("0.3.0", "echo resolute 0.3.0"), &mut NoDaemon, Duration::from_secs(5)).unwrap();
        assert_eq!(
            std::fs::metadata(&exe).unwrap().permissions().mode() & 0o777,
            0o700,
            "an update widened an operator's 0700 binary to the updater's own mode"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_update_a_crash_left_half_placed_does_not_refuse_every_later_one() {
        let dir = folder("leftovers");
        let exe = dir.join("resolute");
        script(&exe, "echo resolute 0.1.0");
        std::fs::write(sibling_named(&exe, ".new"), "a crash left this").unwrap();
        std::fs::write(sibling_named(&signature_of(&exe), ".new"), "and this").unwrap();
        std::fs::write(sibling_named(&exe, ".update-probe"), "").unwrap();
        let applied = install_release(&exe, &release("0.2.0", "echo resolute 0.2.0"), &mut NoDaemon, Duration::from_secs(5));
        let installed = std::fs::read_to_string(&exe).unwrap();
        let signature = std::fs::read_to_string(signature_of(&exe)).unwrap_or_default();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(applied, Ok(Applied::Installed { version: "0.2.0".into(), restarted: false }), "files a crash left from an earlier update refused this one");
        assert!(installed.contains("0.2.0") && signature == "signature", "the update did not take the binary's and the signature's places: {installed} / {signature}");
    }

    #[test]
    fn an_update_stopped_between_the_binary_and_its_signature_ends_with_a_matching_pair_on_the_next_update() {
        let key = crate::security::signing::PublicKey::Embedded(include_str!("../../tests/fixtures/signing/test.pub.b64").trim().into());
        let signed = include_str!("../../tests/fixtures/signing/signed.minisig");
        let new = super::super::release::Fetched {
            version: "0.2.0".into(),
            artifact: "resolute-v0.2.0-x86_64-linux-musl".into(),
            binary: include_bytes!("../../tests/fixtures/signing/signed.bin").to_vec(),
            signature: signed.into(),
        };
        let stop_between = |exe: &Path| {
            script(exe, "echo resolute 0.1.0");
            std::fs::write(signature_of(exe), "the signature of the binary this one replaced").unwrap();
            let original = std::fs::File::open(exe).unwrap();
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = place_checked(exe, &new, &original, &|| {}, &|| panic!("stopped between the binary and its signature"));
            }))
            .is_err()
        };
        let dir = folder("stopped-between");

        let again = dir.join("again");
        std::fs::create_dir(&again).unwrap();
        let exe = again.join("resolute");
        let stopped = stop_between(&exe);
        let left = std::fs::read_to_string(signature_of(&exe)).unwrap_or_default();
        let rerun = install_release_with_key(&exe, &new, &mut NoDaemon, Duration::from_secs(5), &key);
        let beside = std::fs::read_to_string(signature_of(&exe)).unwrap_or_default();

        let newer = dir.join("newer");
        std::fs::create_dir(&newer).unwrap();
        let next = newer.join("resolute");
        let stopped_too = stop_between(&next);
        let updated = install_release_with_key(&next, &release("0.3.0", "echo resolute 0.3.0"), &mut NoDaemon, Duration::from_secs(5), &key);
        let rollback = std::fs::read(previous_of(&next)).unwrap_or_default();
        let rollback_signature = std::fs::read_to_string(signature_of(&previous_of(&next))).unwrap_or_default();
        std::fs::remove_dir_all(dir).unwrap();

        assert!(stopped && stopped_too, "the update was not stopped between the binary and its signature");
        assert_eq!(left, "the signature of the binary this one replaced", "the control failed: the stop did not leave the new binary beside the old signature");
        assert_eq!(rerun, Ok(Applied::AlreadyInstalled { version: "0.2.0".into() }));
        assert_eq!(beside, signed, "the update run again after the stop left the new binary beside the old signature");
        assert_eq!(updated, Ok(Applied::Installed { version: "0.3.0".into(), restarted: false }));
        assert_eq!(rollback, new.binary, "the control failed: the rollback copy is not the binary the stop left installed");
        assert_eq!(rollback_signature, signed, "the next update kept the binary the stop left installed as the rollback copy with the old signature");
    }

    #[test]
    fn a_signature_a_crash_left_staged_beside_its_placed_binary_is_put_in_place() {
        let key = crate::security::signing::PublicKey::Embedded(include_str!("../../tests/fixtures/signing/test.pub.b64").trim().into());
        let signed = include_str!("../../tests/fixtures/signing/signed.minisig");
        let dir = folder("cut-short");
        let exe = dir.join("resolute");
        std::fs::write(&exe, include_bytes!("../../tests/fixtures/signing/signed.bin")).unwrap();
        std::fs::write(signature_of(&exe), "the signature of the binary this one replaced").unwrap();
        std::fs::write(sibling_named(&signature_of(&exe), ".new"), signed).unwrap();
        let finished = finish_a_placement_a_crash_cut_short(&exe, &key);
        let beside = std::fs::read_to_string(signature_of(&exe)).unwrap_or_default();
        let staged_left = sibling_named(&signature_of(&exe), ".new").exists();

        let other = dir.join("other");
        std::fs::create_dir(&other).unwrap();
        let unsigned = other.join("resolute");
        std::fs::write(&unsigned, b"a binary the staged signature does not sign").unwrap();
        std::fs::write(signature_of(&unsigned), "kept").unwrap();
        std::fs::write(sibling_named(&signature_of(&unsigned), ".new"), signed).unwrap();
        let refused = finish_a_placement_a_crash_cut_short(&unsigned, &key);
        let kept = std::fs::read_to_string(signature_of(&unsigned)).unwrap_or_default();

        let staging = dir.join("staging");
        std::fs::create_dir(&staging).unwrap();
        let unplaced = staging.join("resolute");
        std::fs::write(&unplaced, include_bytes!("../../tests/fixtures/signing/signed.bin")).unwrap();
        std::fs::write(sibling_named(&unplaced, ".new"), b"the binary was not placed yet").unwrap();
        std::fs::write(sibling_named(&signature_of(&unplaced), ".new"), signed).unwrap();
        let before_placing = finish_a_placement_a_crash_cut_short(&unplaced, &key);
        std::fs::remove_dir_all(dir).unwrap();

        assert_eq!(finished, Ok(true), "the placement a crash cut short was not finished");
        assert_eq!(beside, signed, "the placed binary still has the signature of the one it replaced");
        assert!(!staged_left, "the staged signature was left behind");
        assert_eq!(refused, Ok(false), "a staged signature that does not sign the installed binary was put beside it");
        assert_eq!(kept, "kept");
        assert_eq!(before_placing, Ok(false), "a signature was published before its binary was placed");
    }

    #[test]
    fn a_rollback_stopped_between_the_binary_and_its_signature_is_not_called_installed_by_the_next_update() {
        let key = crate::security::signing::PublicKey::Embedded(include_str!("../../tests/fixtures/signing/test.pub.b64").trim().into());
        let signed = include_str!("../../tests/fixtures/signing/signed.minisig");
        let earlier = include_bytes!("../../tests/fixtures/signing/signed.bin");
        let failed = release("0.2.0", "exit 3");
        let dir = folder("rollback-stopped");
        let exe = dir.join("resolute");
        std::fs::write(&exe, &failed.binary).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(signature_of(&exe), "the signature of the release that failed its checks").unwrap();
        std::fs::write(previous_of(&exe), earlier).unwrap();
        std::fs::set_permissions(previous_of(&exe), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(signature_of(&previous_of(&exe)), signed).unwrap();
        let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = put_the_previous_back_checked(&exe, &|| panic!("stopped between the binary and its signature"));
        }))
        .is_err();
        let again = install_release_with_key(&exe, &failed, &mut NoDaemon, Duration::from_secs(5), &key);
        let installed = std::fs::read(&exe).unwrap_or_default();
        let beside = std::fs::read_to_string(signature_of(&exe)).unwrap_or_default();
        std::fs::remove_dir_all(dir).unwrap();

        assert!(stopped, "the rollback was not stopped between the binary and its signature");
        assert!(!matches!(again, Ok(Applied::AlreadyInstalled { .. })), "the release that failed its checks is called installed after a rollback stopped between the binary and its signature: {again:?}");
        assert!(matches!(again, Ok(Applied::RolledBack { .. })), "the next update of the release that failed did not check it again and roll it back: {again:?}");
        assert_eq!(installed, earlier.to_vec(), "the earlier binary is not installed after the next update rolled back again");
        assert_eq!(beside, signed, "the earlier binary is not beside its own signature after the next update");
    }

    #[test]
    fn a_binary_that_does_not_answer_is_rolled_back() {
        let dir = folder("silent");
        let exe = dir.join("resolute");
        script(&exe, "echo resolute 0.1.0");
        std::fs::write(signature_of(&exe), "old signature").unwrap();
        let applied = install_release(&exe, &release("0.2.0", "exit 3"), &mut NoDaemon, Duration::from_secs(5)).unwrap();
        assert!(matches!(applied, Applied::RolledBack { .. }), "{applied:?}");
        assert!(std::fs::read_to_string(&exe).unwrap().contains("0.1.0"));
        assert_eq!(std::fs::read_to_string(signature_of(&exe)).unwrap(), "old signature");
        assert!(!previous_of(&exe).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_binary_that_says_another_version_is_rolled_back() {
        let dir = folder("other-version");
        let exe = dir.join("resolute");
        script(&exe, "echo resolute 0.1.0");
        let applied = install_release(&exe, &release("0.2.0", "echo resolute 0.2.0-RC1"), &mut NoDaemon, Duration::from_secs(5)).unwrap();
        assert!(matches!(&applied, Applied::RolledBack { why, .. } if why.contains("did not say it is 0.2.0")), "{applied:?}");
        assert!(std::fs::read_to_string(&exe).unwrap().contains("0.1.0"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_binary_that_hangs_is_rolled_back_at_the_deadline() {
        let dir = folder("hangs");
        let exe = dir.join("resolute");
        script(&exe, "echo resolute 0.1.0");
        let started = Instant::now();
        let applied = install_release(&exe, &release("0.2.0", "exec sleep 30"), &mut NoDaemon, Duration::from_secs(1)).unwrap();
        assert!(matches!(applied, Applied::RolledBack { ref why, .. } if why.contains("within 1 s")), "{applied:?}");
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(std::fs::read_to_string(&exe).unwrap().contains("0.1.0"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_folder_this_account_cannot_write_is_refused_before_anything_moves() {
        let dir = folder("readonly");
        let exe = dir.join("resolute");
        script(&exe, "echo resolute 0.1.0");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let refused = install_release(&exe, &release("0.2.0", "echo resolute 0.2.0"), &mut NoDaemon, Duration::from_secs(5));
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(refused.unwrap_err().contains("package manager"));
        assert!(std::fs::read_to_string(&exe).unwrap().contains("0.1.0"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn recovered_once_the_lock_is_free(exe: &Path) -> Result<Recovery, String> {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            match recover_unconfirmed(exe) {
                Ok(Recovery::Checking) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
                answer => return answer,
            }
        }
    }

    #[test]
    fn each_malformed_update_record_is_refused_with_its_repair_and_replaces_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let root = folder("malformed-records");
        let exe = root.join("resolute");
        script(&exe, "echo resolute 0.2.0");
        let installed = std::fs::read(&exe).unwrap();
        let pending = sibling_named(&exe, ".unconfirmed");
        let digest = serde_json::json!(vec![1_u8; 32]);
        let short = serde_json::json!(vec![1_u8; 31]);
        let unreadable_by_its_owner = unsafe { libc::geteuid() } != 0;
        let cases: Vec<(&str, Vec<u8>, &[&str])> = vec![
            ("not json", b"this is not a record".to_vec(), &["The update recovery record cannot be understood", "The release remains unconfirmed", "restore a trusted release and move the invalid recovery record aside before starting"]),
            ("too large", vec![b' '; 65537], &["The update recovery record is too large", "the release remains unconfirmed", "restore a trusted release and move the invalid recovery record aside before starting"]),
            ("invalid fields", serde_json::to_vec(&serde_json::json!({"version": "0.3.0"})).unwrap(), &["The update recovery record has invalid fields", "the release remains unconfirmed", "restore a trusted release and move the invalid recovery record aside before starting"]),
            ("short digests", serde_json::to_vec(&serde_json::json!({"version": "0.3.0", "original": short, "placed": digest, "home": null})).unwrap(), &["The update recovery record has invalid binary digests", "the release remains unconfirmed", "restore a trusted release and move the invalid recovery record aside before starting"]),
            ("unreadable", b"{}".to_vec(), &["cannot be read", "The release remains unconfirmed", "repair the record ownership and permissions before starting"]),
        ];
        for (case, body, words) in cases {
            if case == "unreadable" && !unreadable_by_its_owner {
                continue;
            }
            std::fs::write(&pending, &body).unwrap();
            if case == "unreadable" {
                std::fs::set_permissions(&pending, std::fs::Permissions::from_mode(0o000)).unwrap();
            }
            let said = recovered_once_the_lock_is_free(&exe);
            let _ = std::fs::set_permissions(&pending, std::fs::Permissions::from_mode(0o600));
            let said = said.expect_err(case);
            for word in words {
                assert!(said.contains(word), "{case}: the refusal does not say `{word}`: {said}");
            }
            assert_eq!(std::fs::read(&exe).unwrap(), installed, "{case}: the installed binary was replaced");
            assert!(pending.exists(), "{case}: the record was dropped");
            std::fs::remove_file(&pending).unwrap();
        }
        std::fs::create_dir(&pending).unwrap();
        let said = recovered_once_the_lock_is_free(&exe).expect_err("a directory in place of the record");
        assert!(said.contains("The update recovery record is not an ordinary file") && said.contains("the release remains unconfirmed") && said.contains("move the invalid recovery record aside before starting"), "{said}");
        assert_eq!(std::fs::read(&exe).unwrap(), installed);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_decided_rollback_says_what_it_could_not_record_and_keeps_its_record() {
        let root = folder("decided-rollback-arms");
        let exe = root.join("resolute");
        script(&exe, "echo resolute 0.2.0");
        let original = digest_of(&exe).unwrap();
        let pending = sibling_named(&exe, ".unconfirmed");
        let not_a_folder = root.join("home-is-a-file");
        std::fs::write(&not_a_folder, "a file where the data root should be").unwrap();
        let decided = |home: &Path| serde_json::json!({"version": "0.3.0", "original": original, "placed": vec![2_u8; 32], "home": home, "phase": 2});
        std::fs::write(&pending, serde_json::to_vec(&decided(&not_a_folder)).unwrap()).unwrap();
        let unrecorded = recovered_once_the_lock_is_free(&exe).unwrap();
        let kept = pending.exists();
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("config.toml"), "this = [is not toml").unwrap();
        std::fs::write(&pending, serde_json::to_vec(&decided(&home)).unwrap()).unwrap();
        let unconfigured = recovered_once_the_lock_is_free(&exe).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        let Recovery::Notice(unrecorded) = unrecorded else { panic!("a decided rollback was not reported: {unrecorded:?}") };
        assert!(unrecorded.contains("The outcome could not be recorded") && unrecorded.contains("the decided rollback record is kept for retry"), "{unrecorded}");
        assert!(kept, "the decided rollback record was dropped although its outcome was not recorded");
        let Recovery::Notice(unconfigured) = unconfigured else { panic!("a decided rollback was not reported: {unconfigured:?}") };
        assert!(unconfigured.contains("After rollback, configured store locations could not be read") && unconfigured.contains("run `resolute doctor` and repair the configuration before using the restored release"), "{unconfigured}");
    }
}

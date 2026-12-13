use std::collections::BTreeSet;
use std::num::NonZeroU32;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use base64::Engine;
use serde_json::{Value, json};
use ring::{aead, digest, hmac, pbkdf2, rand::{SecureRandom, SystemRandom}};

const BACKUP_SET_LOCK: &str = ".lock";
const CHUNKS_THIS_RUN_WROTE: &str = ".chunks-this-run-wrote";

pub const BACKUP_CHUNK_BYTES: usize = 1024 * 1024;
const MOST_SEALED_CHUNK_BYTES: u64 = BACKUP_CHUNK_BYTES as u64 + 1024;
const MOST_MASTER_KEY_BYTES: u64 = 116;
const MOST_SNAPSHOT_BYTES: u64 = 1024 * 1024 * 1024;
pub const BACKUP_FREE_FLOOR: u64 = 1_000_000_000;
pub const BACKUP_MACHINE_KEY: &str = "backup-master.key";
pub const BACKUP_FOLDER_REGISTRY: &str = "backup-folders.json";
pub fn stays_on_this_machine(relative: &Path) -> bool {
    [crate::events::chain::KEY_FILE, BACKUP_MACHINE_KEY, BACKUP_FOLDER_REGISTRY, "backup-status.json", crate::daemon::credentials::FILE, crate::daemon::devices::FILE, crate::daemon::platform_pairing::FILE, crate::security::host_key_trust::STORE, crate::daemon::device_door::KEYS_FILE, crate::daemon::dashboard_tls::KEY_FILE, crate::daemon::page_identity::KEY_FILE, crate::mcp::tokens::STORE_FILE, crate::mcp::admission::FILE, crate::mcp::shapes::FILE]
        .iter()
        .any(|name| relative == Path::new(name))
        || *relative == *Path::new(&format!("{}{}", crate::daemon::platform_pairing::FILE, crate::daemon::platform_pairing::DAMAGED))
        || crate::daemon::credentials::kept_on_this_machine_only(relative)
        || (relative.starts_with("skills") && relative.file_name().is_some_and(|name| name == crate::contribution::approval::FILE))
        || relative.starts_with(crate::projects::identity::BOOKKEEPING_ASIDE)
        || relative.starts_with("classified")
        || (relative.starts_with("sessions") && relative.components().count() == 3 && relative.file_name().is_some_and(|name| name == crate::session::live::FENCE_KEY_FILE))
        || (relative.starts_with("sessions") && relative.components().count() == 3 && relative.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with(crate::session::provider_replay::PREFIX) || name.starts_with(crate::session::provider_replay::TEMP_PREFIX)))
}
#[derive(Default)]
pub(crate) struct ArchiveExclusions {
    root: PathBuf,
    identities: Vec<PathBuf>,
    identity_inodes: Vec<(u64, u64)>,
}

impl ArchiveExclusions {
    pub(crate) fn for_root(root: &Path) -> Self {
        Self { root:root.to_path_buf(), ..Self::default() }
    }

    pub(crate) fn for_config(layout: &crate::storage::Layout, config: &crate::config::Config) -> Self {
        let mut policy = Self { root:layout.root().to_path_buf(), ..Self::default() };
        if let Some(path) = config.get("mcp_server.identity_file").and_then(|entry| entry.node.as_str()).filter(|path| !path.is_empty()) {
            let path = PathBuf::from(path);
            if !path.is_absolute() { policy.identities.push(layout.root().join(&path)); }
            policy.identities.push(path);
        }
        policy.identity_inodes = policy.identities.iter().filter_map(|path| std::fs::metadata(path).ok().map(|metadata| Self::inode(&metadata))).collect();
        policy
    }

    fn inode(metadata: &std::fs::Metadata) -> (u64, u64) {
        use std::os::unix::fs::MetadataExt;
        (metadata.dev(), metadata.ino())
    }

    pub(crate) fn excludes(&self, relative: &Path, with_secrets: bool) -> bool {
        if stays_on_this_machine(relative) { return true; }
        let path = self.root.join(relative);
        if std::fs::metadata(self.root.join(crate::events::chain::KEY_FILE)).is_ok_and(|key| std::fs::symlink_metadata(&path).is_ok_and(|file| Self::inode(&key) == Self::inode(&file))) { return true; }
        if with_secrets || self.identities.is_empty() { return false; }
        if self.identities.contains(&path) { return true; }
        let Ok(metadata) = std::fs::symlink_metadata(path) else { return false; };
        let inode = Self::inode(&metadata);
        self.identity_inodes.contains(&inode) || self.identities.iter().any(|path| std::fs::metadata(path).is_ok_and(|metadata| Self::inode(&metadata) == inode))
    }
}

#[derive(Clone, Debug)]
pub struct BackupPlan {
    pub enabled: bool,
    pub time: String,
    pub days: Vec<String>,
    pub keep: usize,
    pub folder: PathBuf,
    pub max_size: Option<u64>,
}
#[derive(Debug, PartialEq, Eq)]
pub struct BackupResult {
    pub snapshot: Option<String>,
    pub new_bytes: u64,
    pub notice: Option<String>,
}
fn backup_random<const N: usize>() -> Result<[u8; N], String> {
    let mut bytes = [0; N];
    SystemRandom::new().fill(&mut bytes).map_err(|_| "No random bytes were available for backup encryption.".to_string())?;
    Ok(bytes)
}
fn backup_hex(bytes: &[u8]) -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() }
fn backup_seal(key: &[u8], aad: &str, bytes: &[u8]) -> Result<Vec<u8>, String> {
    let nonce = backup_random::<12>()?;
    let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, key).map_err(|_| "Invalid backup key".to_string())?);
    let mut body = bytes.to_vec();
    key.seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::from(aad.as_bytes()), &mut body).map_err(|_| "Backup encryption failed".to_string())?;
    Ok([nonce.as_slice(), &body].concat())
}
fn backup_open(key: &[u8], aad: &str, bytes: &[u8]) -> Result<Vec<u8>, String> {
    let refusal = || format!("Backup member `{aad}` is damaged or the password is wrong. Nothing was restored.");
    let nonce: [u8; 12] = bytes.get(..12).ok_or_else(refusal)?.try_into().map_err(|_| refusal())?;
    let mut body = bytes.get(12..).ok_or_else(refusal)?.to_vec();
    let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, key).map_err(|_| refusal())?);
    key.open_in_place(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::from(aad.as_bytes()), &mut body).map(|b| b.to_vec()).map_err(|_| refusal())
}
fn backup_write_private(path: &Path, body: &[u8]) -> Result<(), String> {
    crate::storage::atomic::write_replace(path, body, crate::storage::perms::Policy::new(0o600), crate::storage::perms::Class::Data).map_err(|e| format!("{}: {e}", crate::storage::atomic::where_the_operator_finds(path).display()))
}
struct BackupFolderLock(std::fs::File);
impl Drop for BackupFolderLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}
struct MakingASnapshot<'a>(&'a std::fs::File);
impl Drop for MakingASnapshot<'_> {
    fn drop(&mut self) {
        let _ = self.0.set_len(0);
    }
}
impl BackupFolderLock {
    fn making_a_snapshot(&self, started: i64) -> Result<MakingASnapshot<'_>, String> {
        use std::os::unix::fs::FileExt;
        self.0.set_len(0).and_then(|()| self.0.write_all_at(started.to_string().as_bytes(), 0)).map_err(|e| e.to_string())?;
        Ok(MakingASnapshot(&self.0))
    }
}
pub fn backup_in_progress(folder: &Path) -> Option<(i64, bool)> {
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(folder.join(BACKUP_SET_LOCK)).ok()?;
    let mut started = String::new();
    std::io::Read::read_to_string(&mut std::io::Read::take(&file, 32), &mut started).ok()?;
    let started = started.trim().parse::<i64>().ok()?;
    let running = match file.try_lock_shared() {
        Ok(()) => { let _ = file.unlock(); false }
        Err(_) => true,
    };
    Some((started, running))
}
fn backup_folder_refused(folder: &Path, err: &std::io::Error) -> String {
    let shown = std::fs::read_link(folder).unwrap_or_else(|_| folder.to_path_buf());
    let repair = match err.kind() {
        std::io::ErrorKind::ReadOnlyFilesystem => "The drive it is on is mounted read-only; on Linux an NTFS drive that was not safely removed from Windows mounts that way. Reconnect it in Windows and eject it safely, or choose another folder.",
        std::io::ErrorKind::PermissionDenied => "The account that runs Resolute cannot write there; a drive a desktop session mounted belongs to that session's user. Give this account write access to the folder, or choose another folder.",
        std::io::ErrorKind::StorageFull => "The drive it is on is full. Free space on it, or choose another folder.",
        std::io::ErrorKind::NotFound => "It is not there. Create it, or mount the drive it is on.",
        _ => "Check that the drive it is on is mounted and writable, or choose another folder.",
    };
    format!("The backup folder {} cannot be used ({err}). {repair}", shown.display())
}
fn backup_folder_lock(folder: &Path) -> Result<BackupFolderLock, String> {
    let file = crate::storage::atomic::open_regular_for_write(std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).mode(0o600), 0, &folder.join(BACKUP_SET_LOCK)).map_err(|err| backup_folder_refused(folder, &err))?;
    file.try_lock().map_err(|_| "Another backup operation is using this folder. Try again when it finishes.".to_string())?;
    Ok(BackupFolderLock(file))
}
fn backup_machine_master(home: &Path) -> Result<Vec<u8>, String> {
    #[cfg(test)]
    { backup_machine_master_checked(home, &|_| {}) }
    #[cfg(not(test))]
    { backup_machine_master_checked(home) }
}
fn backup_machine_master_checked(home: &Path, #[cfg(test)] checked: &dyn Fn(&Path)) -> Result<Vec<u8>, String> {
    let path = home.join(BACKUP_MACHINE_KEY);
    let mut file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&path).map_err(|e| format!("{}: {e}. The operator turns backups on with the user password (`resolute backup enable`, or Settings > Backups) before making snapshots.", path.display()))?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.permissions().mode() & 0o777 != 0o600 { return Err(format!("The machine backup key {} must be a regular file at mode 600. The operator runs `chmod 600 {}` (or, if it is not a regular file, moves it aside and runs `resolute backup enable` with the user password, which restores it from the backup folder's sealed copy).", path.display(), path.display())); }
    #[cfg(test)]
    checked(&path);
    let mut key = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut key).map_err(|e| e.to_string())?;
    if key.len() != 32 { return Err(format!("The machine backup key {} is damaged. The operator moves it aside and runs `resolute backup enable` with the user password; it is restored from the backup folder's sealed copy, and no snapshot is lost.", path.display())); }
    Ok(key)
}
fn backup_password_key(password: &str, salt: &[u8], rounds: u32) -> [u8; 32] {
    let mut key = [0; 32];
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, NonZeroU32::new(rounds).unwrap(), salt, password.as_bytes(), &mut key);
    key
}
fn backup_wrapper_binding_key(master: &[u8]) -> hmac::Key {
    let key = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, master), b"backup master wrapper binding v1");
    hmac::Key::new(hmac::HMAC_SHA256, key.as_ref())
}
fn backup_check_wrapped_binding(wrapped: &[u8], master: &[u8]) -> Result<(), String> {
    if wrapped.len() != 116 || hmac::verify(&backup_wrapper_binding_key(master), wrapped.get(..84).unwrap_or_default(), wrapped.get(84..).unwrap_or_default()).is_err() {
        return Err("Backup file master.key is damaged or belongs to another master key. Choose the registered backup drive before making a snapshot or changing the password. Nothing was backed up or restored.".into());
    }
    Ok(())
}
fn backup_wrapped_master(master: &[u8], password: &str) -> Result<Vec<u8>, String> {
    let salt = backup_random::<16>()?;
    let rounds = crate::daemon::credentials::ITERATIONS.max(600_000);
    let sealed = backup_seal(&backup_password_key(password, &salt, rounds), "master.key", master)?;
    let body = [b"RBK1".as_slice(), &rounds.to_be_bytes(), salt.as_slice(), &sealed].concat();
    let tag = hmac::sign(&backup_wrapper_binding_key(master), &body);
    Ok([body.as_slice(), tag.as_ref()].concat())
}
fn backup_directory(path: &Path) -> Result<std::fs::File, String> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(path).map_err(|err| err.to_string())
}
fn backup_selected_directory(path: &Path) -> Result<std::fs::File, String> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY).open(path).map_err(|err| backup_folder_refused(path, &err))
}
fn backup_held_path(directory: &std::fs::File) -> PathBuf {
    use std::os::fd::AsRawFd;
    PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), directory.as_raw_fd()))
}
fn backup_area(folder: &Path, name: &str) -> Result<std::fs::File, String> {
    backup_directory(&folder.join(name))
}
fn backup_read_private(path: &Path, most: u64) -> Result<Vec<u8>, String> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::io::Read;
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).map_err(|err| err.to_string())?;
    if !file.metadata().map_err(|err| err.to_string())?.is_file() { return Err("A backup member is not a regular file.".into()); }
    let mut bytes = Vec::new();
    file.take(most.saturating_add(1)).read_to_end(&mut bytes).map_err(|err| err.to_string())?;
    if bytes.len() as u64 > most { return Err(format!("A backup member is larger than the {most} bytes a member of its kind can be.")); }
    Ok(bytes)
}

fn backup_unwrap_master(folder: &Path, password: &str) -> Result<Vec<u8>, String> {
    let wrapped = backup_read_private(&folder.join("master.key"), MOST_MASTER_KEY_BYTES).map_err(|e| format!("master.key: {e}. Nothing was restored."))?;
    let invalid = || "master.key has an invalid format or password-hash count. Nothing was restored.".to_string();
    if wrapped.len() != 116 || wrapped.get(..4) != Some(b"RBK1") { return Err(invalid()); }
    let rounds = u32::from_be_bytes(wrapped.get(4..8).ok_or_else(invalid)?.try_into().map_err(|_| invalid())?);
    if !(600_000..=20_000_000).contains(&rounds) { return Err(invalid()); }
    let salt = wrapped.get(8..24).ok_or_else(invalid)?;
    let key = backup_open(&backup_password_key(password, salt, rounds), "master.key", wrapped.get(24..84).ok_or_else(invalid)?)?;
    if key.len() != 32 { return Err("master.key is damaged. Nothing was restored.".into()); }
    backup_check_wrapped_binding(&wrapped, &key)?;
    Ok(key)
}
fn backup_registered_folders(home: &Path) -> Result<Vec<PathBuf>, String> {
    let path = home.join(BACKUP_FOLDER_REGISTRY);
    match crate::storage::atomic::read_regular(&path) {
        Ok(bytes) => serde_json::from_slice::<Vec<String>>(&bytes).map(|paths| paths.into_iter().map(PathBuf::from).collect()).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.to_string()),
    }
}
fn backup_location_before_creation(folder: &Path) -> Result<PathBuf, String> {
    let mut ancestor = folder.to_path_buf();
    let mut resolved = loop {
        match ancestor.canonicalize() {
            Ok(resolved) => break resolved,
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => {
                ancestor = ancestor.parent().ok_or_else(|| "The backup folder has no existing ancestor. Choose an absolute folder whose parent exists.".to_string())?.to_path_buf();
            }
            Err(why) if why.raw_os_error() == Some(libc::ENOTDIR) => return Err(format!("The backup folder {} cannot be checked: {}", folder.display(), crate::storage::obstacle::with_its_repair(&ancestor, why))),
            Err(why) => return Err(format!("The backup folder {} cannot be checked ({why}). Correct access to its parents before enabling backups.", folder.display())),
        }
    };
    let suffix = folder.strip_prefix(&ancestor).map_err(|why| format!("The backup folder could not be resolved ({why}). Choose an absolute folder whose parent exists."))?;
    for part in suffix.components() {
        match part {
            Component::Normal(name) => resolved.push(name),
            Component::CurDir => {},
            Component::ParentDir => { resolved.pop(); },
            _ => return Err("The backup folder cannot be resolved below its existing parent. Choose an absolute folder.".into()),
        }
    }
    Ok(resolved)
}

pub fn initialize_backup_folder(home: &Path, folder: &Path, password: &str, from: &str) -> Result<(), String> {
    #[cfg(test)]
    { initialize_backup_folder_checked(home, folder, password, from, &|| {}) }
    #[cfg(not(test))]
    { initialize_backup_folder_checked(home, folder, password, from) }
}
fn initialize_backup_folder_checked(home: &Path, folder: &Path, password: &str, from: &str, #[cfg(test)] checked: &dyn Fn()) -> Result<(), String> {
    crate::daemon::credentials::check_sign_in_password(home, password, from)?;
    let key_guard = crate::storage::lock::exclusive(&home.join(BACKUP_MACHINE_KEY));
    if !key_guard.was_taken() { return Err("The machine backup key is busy or cannot be locked. Try again when the other key operation finishes.".into()); }
    crate::daemon::credentials::recheck_password_with_key_held(home, password, from)?;
    if !folder.is_absolute() { return Err("The backup folder must be a full path, such as /media/you/backups. The operator gives it again.".into()); }
    let root = home.canonicalize().map_err(|e| e.to_string())?;
    let located = backup_location_before_creation(folder)?;
    if located.starts_with(&root) || root.starts_with(&located) { return Err("Choose a backup folder outside the Resolute data root and its parents.".into()); }
    std::fs::create_dir_all(folder).map_err(|err| crate::storage::obstacle::with_its_repair(folder, err).to_string())?;
    let directory = backup_selected_directory(folder)?;
    let registered = std::fs::read_link(backup_held_path(&directory)).map_err(|err| err.to_string())?;
    let folder = registered.clone();
    if folder.starts_with(&root) || root.starts_with(&folder) { return Err("Choose a backup folder outside the Resolute data root and its parents.".into()); }
    let folder = backup_held_path(&directory);
    #[cfg(test)]
    checked();
    let _lock = backup_folder_lock(&folder)?;
    let machine_key_held = home.join(BACKUP_MACHINE_KEY).exists();
    let master = if machine_key_held { backup_machine_master(home)? } else if folder.join("master.key").exists() {
        backup_unwrap_master(&folder, password)?
    } else {
        backup_random::<32>()?.to_vec()
    };
    if folder.join("master.key").exists() {
        if backup_unwrap_master(&folder, password)? != master { return Err("This backup folder belongs to another installation. Choose a new folder or restore it first.".into()); }
    } else {
        if std::fs::read_dir(&folder).map_err(|e| e.to_string())?.any(|entry| entry.is_ok_and(|e| e.file_name() != BACKUP_SET_LOCK)) { return Err("Choose an empty folder for a new backup set.".into()); }
        backup_write_private(&folder.join("master.key"), &backup_wrapped_master(&master, password)?)?;
    }
    if !machine_key_held {
        backup_write_private(&home.join(BACKUP_MACHINE_KEY), &master)?;
    }
    for name in ["chunks", "snapshots"] { std::fs::create_dir_all(folder.join(name)).map_err(|err| crate::storage::obstacle::with_its_repair(&registered.join(name), err).to_string())?; }
    let mut folders = backup_registered_folders(home)?;
    if !folders.contains(&registered) { folders.push(registered); }
    backup_write_private(&home.join(BACKUP_FOLDER_REGISTRY), &serde_json::to_vec(&folders).map_err(|e| e.to_string())?)
}
#[derive(Debug)]
pub(crate) struct RewrapFailure {
    pub(crate) fully_restored: bool,
    why: String,
}
impl From<String> for RewrapFailure {
    fn from(why: String) -> Self { Self { fully_restored: true, why } }
}
impl std::fmt::Display for RewrapFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.fully_restored { write!(formatter, "{}", self.why) }
        else { write!(formatter, "Backup password change is partial: {}. Keep both passwords and repair these backup folders before retrying.", self.why) }
    }
}

pub(crate) const PASSWORD_CHANGE_FILE: &str = "backup-password-change";
const MOST_PASSWORD_CHANGE_BYTES: u64 = 16 * 1024 * 1024;

struct PasswordFolderChange {
    folder: PathBuf,
    before: Vec<u8>,
    after: Vec<u8>,
}

struct BackupPasswordChange {
    version: u32,
    before_verifier: Option<Vec<u8>>,
    after_verifier: Vec<u8>,
    folders: Vec<PasswordFolderChange>,
}

impl BackupPasswordChange {
    fn to_json(&self) -> Value {
        let encode = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
        json!({
            "version": self.version,
            "before_verifier": self.before_verifier.as_ref().map(|bytes| encode(bytes)),
            "after_verifier": encode(&self.after_verifier),
            "folders": self.folders.iter().map(|folder| json!({"folder": folder.folder, "before": encode(&folder.before), "after": encode(&folder.after)})).collect::<Vec<_>>(),
        })
    }

    fn from_json(value: Value) -> Result<Self, String> {
        let invalid = || "The pending backup password change has invalid fields.".to_string();
        let decode = |value: &Value| -> Result<Vec<u8>, String> {
            base64::engine::general_purpose::STANDARD.decode(value.as_str().ok_or_else(invalid)?).map_err(|_| invalid())
        };
        let before_verifier = match value.get("before_verifier") {
            Some(Value::Null) => None,
            Some(value) => Some(decode(value)?),
            None => return Err(invalid()),
        };
        let folders = value.get("folders").and_then(Value::as_array).ok_or_else(invalid)?.iter().map(|row| {
            Ok(PasswordFolderChange {
                folder: PathBuf::from(row.get("folder").and_then(Value::as_str).ok_or_else(invalid)?),
                before: decode(&row["before"])?,
                after: decode(&row["after"])?,
            })
        }).collect::<Result<Vec<_>, String>>()?;
        Ok(Self {
            version: value.get("version").and_then(Value::as_u64).and_then(|version| u32::try_from(version).ok()).ok_or_else(invalid)?,
            before_verifier,
            after_verifier: decode(&value["after_verifier"])?,
            folders,
        })
    }
}

pub(crate) fn password_change_pending(home: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(home.join(PASSWORD_CHANGE_FILE)) {
        Ok(_) => Ok(true),
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(why) => Err(format!("The pending backup password change could not be inspected: {why}")),
    }
}

pub(crate) fn prepare_backup_password_change(home: &Path, password: &str, before: Option<&[u8]>, after: &[u8]) -> Result<(), String> {
    if password_change_pending(home)? { return Err("Finish the pending backup password change before starting another.".into()); }
    let folders = backup_registered_folders(home)?;
    if folders.is_empty() { return Ok(()); }
    let master = backup_machine_master(home)?;
    let mut locks = Vec::new();
    let mut directories = Vec::new();
    let mut changes = Vec::new();
    for folder in folders {
        let directory = backup_directory(&folder)?;
        let held = backup_held_path(&directory);
        locks.push(backup_folder_lock(&held)?);
        let original = backup_read_private(&held.join("master.key"), MOST_MASTER_KEY_BYTES)?;
        backup_check_wrapped_binding(&original, &master)?;
        changes.push(PasswordFolderChange { folder, before: original, after: backup_wrapped_master(&master, password)? });
        directories.push(directory);
    }
    let change = BackupPasswordChange { version: 1, before_verifier: before.map(|bytes| bytes.to_vec()), after_verifier: after.to_vec(), folders: changes };
    let body = serde_json::to_vec(&change.to_json()).map_err(|why| why.to_string())?;
    if body.len() as u64 + 28 > MOST_PASSWORD_CHANGE_BYTES { return Err("The backup password change exceeds its intent byte limit. No password was changed.".into()); }
    backup_write_private(&home.join(PASSWORD_CHANGE_FILE), &backup_seal(&master, PASSWORD_CHANGE_FILE, &body)?)
}

fn read_backup_password_change(home: &Path) -> Result<(Vec<u8>, BackupPasswordChange), String> {
    let master = backup_machine_master(home)?;
    let sealed = backup_read_private(&home.join(PASSWORD_CHANGE_FILE), MOST_PASSWORD_CHANGE_BYTES)?;
    let body = backup_open(&master, PASSWORD_CHANGE_FILE, &sealed).map_err(|_| "The pending backup password change is damaged or belongs to another machine key. Nothing was rewrapped.".to_string())?;
    let value = serde_json::from_slice(&body).map_err(|why| format!("The pending backup password change is unreadable: {why}"))?;
    let change = BackupPasswordChange::from_json(value)?;
    if change.version != 1 { return Err("The pending backup password change has an unsupported format.".to_string()); }
    Ok((master, change))
}

fn password_change_uses_new(home: &Path, change: &BackupPasswordChange) -> Result<bool, String> {
    let verifier = match crate::storage::atomic::read_regular(crate::daemon::credentials::password_path(home)) {
        Ok(bytes) => Some(bytes),
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => None,
        Err(why) => return Err(format!("The password verifier could not be checked before recovery: {why}")),
    };
    let use_new = if verifier.as_ref() == Some(&change.after_verifier) {
        true
    } else if verifier == change.before_verifier {
        false
    } else {
        return Err("The password verifier matches neither state in the pending backup password change. Nothing was rewrapped.".to_string());
    };
    Ok(use_new)
}

pub(crate) fn password_change_folders(home: &Path) -> Result<Vec<PathBuf>, String> {
    if !password_change_pending(home)? { return Ok(Vec::new()); }
    let (_, change) = read_backup_password_change(home)?;
    Ok(change.folders.into_iter().map(|folder| folder.folder).collect())
}

pub(crate) fn recover_backup_password_change(home: &Path) -> Result<(), String> {
    if !password_change_pending(home)? { return Ok(()); }
    let (master, mut change) = read_backup_password_change(home)?;
    let use_new = password_change_uses_new(home, &change)?;
    let mut pending = Vec::new();
    let mut notices = Vec::new();
    for folder in std::mem::take(&mut change.folders) {
        let recover = || -> Result<(), String> {
            if !folder.folder.is_absolute() { return Err("The recorded path is not absolute.".into()); }
            let directory = backup_directory(&folder.folder)?;
            let held = backup_held_path(&directory);
            let _lock = backup_folder_lock(&held)?;
            let current = backup_read_private(&held.join("master.key"), MOST_MASTER_KEY_BYTES)?;
            backup_check_wrapped_binding(&folder.before, &master)?;
            backup_check_wrapped_binding(&folder.after, &master)?;
            if current != folder.before && current != folder.after { return Err("The key changed outside its pending password change.".into()); }
            let desired = if use_new { &folder.after } else { &folder.before };
            if current != *desired { backup_write_private(&held.join("master.key"), desired)?; }
            Ok(())
        };
        if let Err(why) = recover() {
            notices.push(format!("Backup folder {} still needs its password rewrap: {why}. Reconnect it and check the password again; if it will never return, use `resolute backup forget <folder>` with the user password.", folder.folder.display()));
            pending.push(folder);
        }
    }
    change.folders = pending;
    if change.folders.is_empty() {
        std::fs::remove_file(home.join(PASSWORD_CHANGE_FILE)).map_err(|why| why.to_string())?;
    } else {
        write_backup_password_intent(home, &master, &change)?;
    }
    if notices.is_empty() { Ok(()) } else { Err(notices.join(" ")) }
}

fn write_backup_password_intent(home: &Path, master: &[u8], change: &BackupPasswordChange) -> Result<(), String> {
    let body = serde_json::to_vec(&change.to_json()).map_err(|why| why.to_string())?;
    if body.len() as u64 + 28 > MOST_PASSWORD_CHANGE_BYTES { return Err("The backup password intent exceeds its byte limit.".into()); }
    backup_write_private(&home.join(PASSWORD_CHANGE_FILE), &backup_seal(master, PASSWORD_CHANGE_FILE, &body)?)
}

pub fn forget_backup_folder(home: &Path, folder: &Path, password: &str, from: &str) -> Result<(), String> {
    crate::daemon::credentials::check_sign_in_password(home, password, from)?;
    let guard = crate::storage::lock::exclusive(&home.join(BACKUP_MACHINE_KEY));
    if !guard.was_taken() { return Err("The machine backup key is busy. Retry when its other operation finishes.".into()); }
    crate::daemon::credentials::recheck_password_with_key_held(home, password, from)?;
    let typed = std::path::absolute(folder).map_err(|why| why.to_string())?;
    let mut folders = backup_registered_folders(home)?;
    let change = if password_change_pending(home)? { Some(read_backup_password_change(home)?) } else { None };
    let mut known: Vec<PathBuf> = folders.clone();
    for pending in change.iter().flat_map(|(_, change)| change.folders.iter().map(|entry| &entry.folder)) {
        if !known.contains(pending) { known.push(pending.clone()); }
    }
    let resolved = std::fs::canonicalize(&typed).ok();
    let Some(folder) = known.iter().find(|held| held.as_path() == folder || **held == typed).or_else(|| known.iter().find(|held| resolved.is_some() && std::fs::canonicalize(held).ok() == resolved)).cloned() else {
        let listed = if known.is_empty() { "none".to_string() } else { known.iter().map(|held| held.display().to_string()).collect::<Vec<_>>().join(", ") };
        return Err(format!("Backup folder {} is not registered or pending here. Registered or pending: {listed}. Nothing was forgotten.", typed.display()));
    };
    folders.retain(|held| held != &folder);
    let body = serde_json::to_vec(&folders).map_err(|why| why.to_string())?;
    backup_write_private(&home.join(BACKUP_FOLDER_REGISTRY), &body)?;
    if let Some((master, mut change)) = change {
        change.folders.retain(|held| held.folder != folder);
        if change.folders.is_empty() { std::fs::remove_file(home.join(PASSWORD_CHANGE_FILE)).map_err(|why| why.to_string())?; }
        else { write_backup_password_intent(home, &master, &change)?; }
    }
    Ok(())
}

pub(crate) fn finish_backup_password_change(home: &Path) -> Result<(), String> {
    if !password_change_pending(home)? { return Ok(()); }
    #[cfg(test)]
    let result = apply_backup_password_change(home, &|_| {});
    #[cfg(not(test))]
    let result = apply_backup_password_change(home);
    result.map_err(|why| why.to_string())
}

fn apply_backup_password_change(home: &Path, #[cfg(test)] writing: &dyn Fn(usize)) -> Result<(), RewrapFailure> {
    let (master, change) = read_backup_password_change(home)?;
    let use_new = password_change_uses_new(home, &change)?;
    let mut locks = Vec::new();
    let mut directories = Vec::new();
    let mut changes = Vec::new();
    for folder in change.folders {
        if !folder.folder.is_absolute() { return Err(format!("The backup folder record names {}, which is not a full path. The operator runs `resolute backup forget {}` and enables the folder again.", folder.folder.display(), crate::daemon::credentials::as_a_shell_word(&folder.folder.display().to_string())).into()); }
        let directory = backup_directory(&folder.folder).map_err(|why| format!("Reconnect backup folder {} before finishing the password change: {why}", folder.folder.display()))?;
        let held = backup_held_path(&directory);
        locks.push(backup_folder_lock(&held)?);
        let current = backup_read_private(&held.join("master.key"), MOST_MASTER_KEY_BYTES)?;
        backup_check_wrapped_binding(&folder.before, &master)?;
        backup_check_wrapped_binding(&folder.after, &master)?;
        if current != folder.before && current != folder.after { return Err(format!("Backup folder {} changed outside its pending password change. Nothing was rewrapped.", folder.folder.display()).into()); }
        let desired = if use_new { folder.after } else { folder.before };
        changes.push((held.join("master.key"), current, desired));
        directories.push(directory);
    }
    #[cfg(test)]
    write_backup_password_changes(&changes, writing)?;
    #[cfg(not(test))]
    write_backup_password_changes(&changes)?;
    std::fs::remove_file(home.join(PASSWORD_CHANGE_FILE)).map_err(|why| RewrapFailure { fully_restored: false, why: format!("The completed backup password intent could not be removed: {why}") })
}

pub(crate) fn rewrap_backup_password(home: &Path, password: &str) -> Result<(), RewrapFailure> {
    #[cfg(test)]
    { rewrap_backup_password_checked(home, password, &|_| {}) }
    #[cfg(not(test))]
    { rewrap_backup_password_checked(home, password) }
}

pub(crate) fn rewrap_backup_password_checked(home: &Path, password: &str, #[cfg(test)] writing: &dyn Fn(usize)) -> Result<(), RewrapFailure> {
    if password_change_pending(home)? {
        #[cfg(test)]
        { return apply_backup_password_change(home, writing); }
        #[cfg(not(test))]
        { return apply_backup_password_change(home); }
    }
    let folders = backup_registered_folders(home)?;
    if folders.is_empty() { return Ok(()); }
    let master = backup_machine_master(home)?;
    let mut changes = Vec::new();
    let mut locks = Vec::new();
    let mut directories = Vec::new();
    for folder in folders {
        let directory = backup_directory(&folder)?;
        let folder = backup_held_path(&directory);
        directories.push(directory);
        locks.push(backup_folder_lock(&folder)?);
        let original = backup_read_private(&folder.join("master.key"), MOST_MASTER_KEY_BYTES).map_err(|e| format!("Cannot rewrap backup folder {}: {e}", folder.display()))?;
        backup_check_wrapped_binding(&original, &master)?;
        changes.push((folder.join("master.key"), original, backup_wrapped_master(&master, password)?));
    }
    #[cfg(test)]
    { write_backup_password_changes(&changes, writing) }
    #[cfg(not(test))]
    { write_backup_password_changes(&changes) }
}

fn write_backup_password_changes(changes: &[(PathBuf, Vec<u8>, Vec<u8>)], #[cfg(test)] writing: &dyn Fn(usize)) -> Result<(), RewrapFailure> {
    for (index, (path, original, body)) in changes.iter().enumerate() {
        #[cfg(test)]
        writing(index);
        if original == body { continue; }
        if let Err(why) = backup_write_private(path, body) {
            let mut errors = vec![why];
            let mut fully_restored = true;
            for (old_path, old_body, _) in changes.iter().take(index + 1) {
                if backup_read_private(old_path, old_body.len() as u64).is_ok_and(|current| current == *old_body) { continue; }
                if let Err(why) = backup_write_private(old_path, old_body) {
                    fully_restored = false;
                    errors.push(format!("{} could not be restored: {why}", old_path.display()));
                }
            }
            return Err(RewrapFailure { fully_restored, why: errors.join("; ") });
        }
    }
    Ok(())
}

fn backup_chunk_name(master: &[u8], data: &[u8]) -> String {
    let naming = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, master), b"backup chunk names v1");
    let hash = digest::digest(&digest::SHA256, data);
    backup_hex(hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, naming.as_ref()), hash.as_ref()).as_ref())
}
fn backup_safe_name(name: &str) -> bool { !name.is_empty() && name.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-') }
pub fn list_backup_snapshots(folder: &Path) -> Result<Vec<String>, String> {
    backup_snapshots_and_strangers(folder).map(|(names, _)| names)
}
fn backup_snapshots_and_strangers(folder: &Path) -> Result<(Vec<String>, Vec<String>), String> {
    let directory = backup_area(folder, "snapshots")?;
    let mut names = Vec::new();
    let mut strangers = Vec::new();
    for entry in std::fs::read_dir(backup_held_path(&directory)).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = match entry.file_name().into_string() {
            Ok(name) => name,
            Err(name) => { strangers.push(name.to_string_lossy().into_owned()); continue; }
        };
        if name.starts_with('.') {
            continue;
        }
        if !backup_safe_name(&name) || !entry.file_type().map_err(|e| e.to_string())?.is_file() { strangers.push(name); continue; }
        names.push(name);
    }
    names.sort();
    strangers.sort();
    Ok((names, strangers))
}
const SET_ASIDE_AS_UNREADABLE: &str = ".unreadable";
fn backup_set_aside_snapshots(folder: &Path) -> Result<Vec<PathBuf>, String> {
    let directory = backup_area(folder, "snapshots")?;
    let held = backup_held_path(&directory);
    let mut set_aside = Vec::new();
    for entry in std::fs::read_dir(&held).map_err(|e| e.to_string())? {
        let name = entry.map_err(|e| e.to_string())?.file_name();
        if name.to_str().is_some_and(|name| name.starts_with('.') && name.ends_with(SET_ASIDE_AS_UNREADABLE)) { set_aside.push(folder.join("snapshots").join(name)); }
    }
    set_aside.sort();
    Ok(set_aside)
}
fn backup_read_manifest(folder: &Path, snapshot: &str, master: &[u8]) -> Result<Value, String> {
    if !backup_safe_name(snapshot) { return Err("Invalid backup snapshot name. Nothing was restored.".into()); }
    let directory = backup_area(folder, "snapshots")?;
    let bytes = backup_read_private(&backup_held_path(&directory).join(snapshot), MOST_SNAPSHOT_BYTES).map_err(|e| format!("Snapshot `{snapshot}`: {e}. Nothing was restored."))?;
    let body = backup_open(master, snapshot, &bytes)?;
    serde_json::from_slice(&body).map_err(|e| format!("Snapshot `{snapshot}` is invalid: {e}. Nothing was restored."))
}
fn backup_manifest_chunks(manifest: &Value) -> Result<BTreeSet<String>, String> {
    let mut names = BTreeSet::new();
    for entry in manifest["entries"].as_array().ok_or_else(|| "Invalid backup entries".to_string())? {
        for name in entry["chunks"].as_array().ok_or_else(|| "Invalid backup chunks".to_string())? {
            let name = name.as_str().filter(|name| name.len() == 64 && backup_safe_name(name)).ok_or_else(|| "Invalid backup chunk name".to_string())?;
            names.insert(name.to_string());
        }
    }
    Ok(names)
}
pub fn backup_space_used(folder: &Path) -> Result<u64, String> {
    let mut size = 0u64;
    for dir in [folder.to_path_buf(), folder.join("chunks"), folder.join("snapshots")] {
        let folder = crate::storage::listing::HeldFolder::opened_at(&dir).map_err(|e| e.to_string())?;
        for entry in folder.names_inside().map_err(|e| e.to_string())? {
            let described = folder.described(&entry.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            if described.is_file { size = size.saturating_add(described.size); }
        }
    }
    Ok(size)
}
fn backup_prune_snapshots(folder: &Path, master: &[u8], keep: usize, cap: Option<u64>) -> Result<Vec<String>, String> {
    let directory = backup_area(folder, "snapshots")?;
    for entry in std::fs::read_dir(backup_held_path(&directory)).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if entry.file_name().to_str().is_some_and(|name| name.starts_with('.') && name.contains(".tmp")) {
            std::fs::remove_file(entry.path()).map_err(|e| format!("a snapshot a stopped backup left half-written, {}, could not be removed: {e}", entry.path().display()))?;
        }
    }
    let (listed, strangers) = backup_snapshots_and_strangers(folder)?;
    let mut said = Vec::new();
    if !strangers.is_empty() {
        said.push(format!("{} in {} {} not a snapshot and {} left where {} {}.", strangers.iter().map(|name| format!("`{name}`")).collect::<Vec<_>>().join(", "), folder.join("snapshots").display(), if strangers.len() == 1 { "is" } else { "are" }, if strangers.len() == 1 { "was" } else { "were" }, if strangers.len() == 1 { "it" } else { "they" }, if strangers.len() == 1 { "is" } else { "are" }));
    }
    let mut snapshots = Vec::new();
    for name in listed {
        match backup_read_manifest(folder, &name, master).and_then(|manifest| backup_manifest_chunks(&manifest)) {
            Ok(_) => snapshots.push(name),
            Err(why) => {
                let aside = format!(".{name}{SET_ASIDE_AS_UNREADABLE}");
                std::fs::rename(backup_held_path(&directory).join(&name), backup_held_path(&directory).join(&aside)).map_err(|e| format!("snapshot {name} cannot be read ({why}) and could not be set aside: {e}"))?;
                said.push(format!("Snapshot {name} cannot be read ({}) and was set aside as {}; it is no longer counted.", why.strip_suffix(NOTHING_RESTORED).unwrap_or(&why), folder.join("snapshots").join(&aside).display()));
            }
        }
    }
    let set_aside = backup_set_aside_snapshots(folder)?;
    let chunks_can_go = set_aside.is_empty();
    while snapshots.len() > keep || chunks_can_go && snapshots.len() > 1 && cap.is_some_and(|cap| backup_space_used(folder).is_ok_and(|used| used > cap)) {
        std::fs::remove_file(backup_held_path(&directory).join(snapshots.remove(0))).map_err(|e| e.to_string())?;
        if chunks_can_go { backup_remove_orphan_chunks(folder, master, &snapshots)?; }
    }
    if chunks_can_go {
        backup_remove_orphan_chunks(folder, master, &snapshots)?;
    } else {
        said.push(format!("No chunk was removed and the size cap was not applied, because which chunks belong to {} cannot be told; delete {} once you no longer want {} and the next backup frees them.", set_aside.iter().map(|path| path.display().to_string()).collect::<Vec<_>>().join(", "), if set_aside.len() == 1 { "it" } else { "them" }, if set_aside.len() == 1 { "it" } else { "them" }));
    }
    Ok(said)
}
fn backup_note_a_fresh_chunk(journal: &Path, name: &str) -> Result<(), String> {
    let mut file = crate::storage::atomic::open_regular_for_append(std::fs::OpenOptions::new().create(true).append(true).mode(0o600), libc::O_NOFOLLOW, journal).map_err(|e| format!("{}: {e}", journal.display()))?;
    std::io::Write::write_all(&mut file, format!("{name}\n").as_bytes()).and_then(|()| file.sync_data()).map_err(|e| format!("{}: {e}", journal.display()))
}
fn backup_take_back_a_cut_run(folder: &Path, master: &[u8], shown: &Path) -> Result<Option<String>, String> {
    let journal = folder.join(CHUNKS_THIS_RUN_WROTE);
    match std::fs::symlink_metadata(&journal) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("{}: {err}", shown.join(CHUNKS_THIS_RUN_WROTE).display())),
        Ok(_) => {}
    }
    let listed = backup_read_private(&journal, MOST_SNAPSHOT_BYTES).map_err(|e| format!("{}: {e}", shown.join(CHUNKS_THIS_RUN_WROTE).display()))?;
    let mut referenced = BTreeSet::new();
    for snapshot in list_backup_snapshots(folder)? {
        if let Ok(chunks) = backup_read_manifest(folder, &snapshot, master).and_then(|manifest| backup_manifest_chunks(&manifest)) {
            referenced.extend(chunks);
        }
    }
    let directory = backup_area(folder, "chunks")?;
    let mut taken_back = 0usize;
    for name in String::from_utf8_lossy(&listed).lines().filter(|name| backup_safe_name(name) && !referenced.contains(*name)) {
        match std::fs::remove_file(backup_held_path(&directory).join(name)) {
            Ok(()) => taken_back += 1,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(format!("a chunk a stopped backup left, {}, could not be removed: {err}", shown.join("chunks").join(name).display())),
        }
    }
    std::fs::remove_file(&journal).map_err(|e| format!("{}: {e}", shown.join(CHUNKS_THIS_RUN_WROTE).display()))?;
    Ok((taken_back > 0).then(|| format!(
        "A backup that was stopped before it finished had left {taken_back} chunk{} in {} that no snapshot uses; {} taken back.",
        if taken_back == 1 { "" } else { "s" },
        shown.join("chunks").display(),
        if taken_back == 1 { "it was" } else { "they were" }
    )))
}
fn backup_remove_orphan_chunks(folder: &Path, master: &[u8], snapshots: &[String]) -> Result<(), String> {
    let mut referenced = BTreeSet::new();
    for snapshot in snapshots { referenced.extend(backup_manifest_chunks(&backup_read_manifest(folder, snapshot, master)?)?); }
    let directory = backup_area(folder, "chunks")?;
    for entry in std::fs::read_dir(backup_held_path(&directory)).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !referenced.contains(&entry.file_name().to_string_lossy().to_string()) { std::fs::remove_file(entry.path()).map_err(|e| e.to_string())?; }
    }
    Ok(())
}
pub fn create_backup_snapshot(home: &Path, plan: &BackupPlan, epoch: i64, free: u64) -> Result<BackupResult, String> {
    #[cfg(test)]
    { create_backup_snapshot_checked(home, plan, epoch, free, &|| {}) }
    #[cfg(not(test))]
    { create_backup_snapshot_checked(home, plan, epoch, free) }
}
pub(crate) fn refused_over_the_configuration(why: &str) -> String {
    format!("Backup refused: the configuration cannot be read ({}). It decides which files a backup keeps out as private and which values it redacts, as well as the free-disk reserve (limits.free_disk_reserve_mb), so no snapshot was written rather than one that could hold what the operator kept out. The operator runs `resolute config check`, repairs what it names, and backs up again; a scheduled backup runs again by itself at its next time once the configuration loads.", why.trim())
}
fn create_backup_snapshot_checked(home: &Path, plan: &BackupPlan, epoch: i64, free: u64, #[cfg(test)] checked: &dyn Fn()) -> Result<BackupResult, String> {
    validate_backup_plan(plan)?;
    let _reserve_from_the_data_root = match crate::config::held::held_now() {
        Some(_) => None,
        None => Some(crate::config::held::hold_for_this_session(home, crate::config::load_for_the_daemon(home).map_err(|why| refused_over_the_configuration(&why.to_string()))?)),
    };
    if !plan.folder.is_absolute() { return Err("Choose an absolute backup folder before making a snapshot.".into()); }

    let root = home.canonicalize().map_err(|e| e.to_string())?;
    let directory = backup_selected_directory(&plan.folder)?;
    let folder = std::fs::read_link(backup_held_path(&directory)).map_err(|err| err.to_string())?;
    if folder.starts_with(&root) || root.starts_with(&folder) { return Err("Choose a backup folder outside the Resolute data root and its parents.".into()); }
    if !backup_registered_folders(home)?.contains(&folder) { return Err("This backup folder is not registered here. Enable it with the user password before making snapshots.".into()); }
    let folder = backup_held_path(&directory);
    let lock = backup_folder_lock(&folder)?;
    let _making = lock.making_a_snapshot(epoch)?;
    let chunks_directory = backup_area(&folder, "chunks")?;
    let snapshots_directory = backup_area(&folder, "snapshots")?;
    let chunks_path = backup_held_path(&chunks_directory);
    let snapshots_path = backup_held_path(&snapshots_directory);
    let master = backup_machine_master(home)?;
    let data_disk = crate::storage::Layout::at(home).sessions();
    let data_disk_free = crate::sandbox::disk::free_bytes_near(&data_disk).ok();
    let shares_the_data_disk = data_disk_free.is_some() && crate::sandbox::disk::free_bytes_near(&plan.folder).ok() == data_disk_free;
    let data_disk_free_at_start = data_disk_free.filter(|_| !shares_the_data_disk);
    let below_the_reserve = match shares_the_data_disk {
        true => "the data root's disk, which this backup writes to, is below its free-disk reserve",
        false => "the data root's disk is below its free-disk reserve and has lost space since this backup began",
    };
    let taken_back = backup_take_back_a_cut_run(&folder, &master, &plan.folder).unwrap_or_else(|why| Some(format!("The chunks a stopped backup left could not be taken back ({why}); the next backup tries again.")));
    let made = (|| -> Result<BackupResult, String> {
        let snapshots = list_backup_snapshots(&folder)?;
        let last_new = snapshots.last().and_then(|name| backup_read_manifest(&folder, name, &master).ok()).and_then(|manifest| manifest["new_bytes"].as_u64()).unwrap_or(0);
        if free < BACKUP_FREE_FLOOR.max(last_new.saturating_mul(2)) {
            return Ok(BackupResult { snapshot: None, new_bytes: 0, notice: Some("Backup skipped: the backup drive has too little free space. Free space on that drive before trying again.".into()) });
        }

        let wrapped = backup_read_private(&folder.join("master.key"), MOST_MASTER_KEY_BYTES).map_err(|e| format!("master.key: {e}. No snapshot was written."))?;
        backup_check_wrapped_binding(&wrapped, &master)?;
        #[cfg(test)]
        checked();
        let mut sink = SnapshotSink { home, data_disk: &data_disk, data_disk_free_at_start, below_the_reserve, master: &master, chunks_path: &chunks_path, journal: folder.join(CHUNKS_THIS_RUN_WROTE), max_size: plan.max_size, free, members: Vec::new(), required: std::collections::BTreeMap::new(), fresh: Vec::new(), new_bytes: 0, minimum: 0, any_data: false, current: None, skipped: None, links_left_out: Vec::new(), stores_left_out: Vec::new() };
        if let Err(why) = crate::cli::backup_cmd::stream_data_for_encrypted_backup(&crate::storage::Layout::at(home), &mut sink) {
            sink.take_back_what_this_run_wrote();
            return match sink.skipped.take() {
                Some(notice) => Ok(BackupResult { snapshot: None, new_bytes: 0, notice: Some(notice) }),
                None => Err(why),
            };
        }
        let finished = (|| {
            if !sink.any_data {
                return Err("Backup refused: nothing in the data root was found to back up, so no snapshot was written and none was pruned. Check the data root.".to_string());
            }
            let new_bytes = sink.new_bytes;
            let previous_order = snapshots.last().and_then(|name| name.split_once('-')).and_then(|(order, _)| order.parse::<u64>().ok());
            let order = previous_order.map(|order| order.checked_add(1).ok_or_else(|| "The backup snapshot sequence is exhausted. No snapshot was written.".to_string())).transpose()?.unwrap_or(0).max(epoch.max(0) as u64);
            let snapshot = format!("{order:020}-{}", backup_hex(&backup_random::<8>()?));
            let links_left_out: Vec<Value> = sink.links_left_out.iter().map(|(link, target)| json!({"path": base64::engine::general_purpose::STANDARD.encode(link.as_os_str().as_bytes()), "target": base64::engine::general_purpose::STANDARD.encode(target.as_os_str().as_bytes())})).collect();
            let manifest = json!({"version": 1, "at": epoch, "new_bytes": new_bytes, "entries": sink.members, "links_left_out": links_left_out});
            let sealed = backup_seal(&master, &snapshot, &serde_json::to_vec(&manifest).map_err(|e| e.to_string())?)?;
            let minimum = sink.minimum.saturating_add(sealed.len() as u64).saturating_add(std::fs::metadata(folder.join("master.key")).map_err(|e| e.to_string())?.len());
            if plan.max_size.is_some_and(|cap| minimum > cap) || free < new_bytes.saturating_add(sealed.len() as u64).saturating_add(BACKUP_FREE_FLOOR) {
                return Ok(BackupResult { snapshot: None, new_bytes: 0, notice: Some(SKIPPED_FOR_SPACE.into()) });
            }
            let _reserve = crate::sandbox::disk::reserve_write_while_losing_space(&data_disk, sealed.len() as u64, Some(home), data_disk_free_at_start).map_err(|why| format!("Backup stopped before its snapshot was written: {below_the_reserve}. {why}"))?;
            backup_write_private(&snapshots_path.join(&snapshot), &sealed)?;
            let _ = std::fs::remove_file(folder.join(CHUNKS_THIS_RUN_WROTE));
            Ok(BackupResult { snapshot: Some(snapshot), new_bytes, notice: None })
        })();
        let mut result = match finished {
            Ok(result) if result.snapshot.is_some() => result,
            other => {
                sink.take_back_what_this_run_wrote();
                return other;
            }
        };
        if let Some(snapshot) = &result.snapshot {
            result.notice = match backup_prune_snapshots(&folder, &master, plan.keep, plan.max_size) {
                Ok(said) if said.is_empty() => None,
                Ok(said) => Some(format!("The backup was saved as {snapshot}, and older snapshots were pruned. {}", said.join(" "))),
                Err(why) => Some(format!("The backup was saved as {snapshot}, and older snapshots could not be pruned: {why}")),
            };
            if !sink.links_left_out.is_empty() {
                let links = sink.links_left_out.iter().map(|(link, target)| format!("`{}` -> `{}`", link.display(), target.display())).collect::<Vec<_>>().join(", ");
                let said = format!("{} symbolic link{} in the data root {} not followed and {} not in the snapshot: {links}.", sink.links_left_out.len(), if sink.links_left_out.len() == 1 { "" } else { "s" }, if sink.links_left_out.len() == 1 { "was" } else { "were" }, if sink.links_left_out.len() == 1 { "is" } else { "are" });
                result.notice = Some(match result.notice.take() {
                    Some(notice) => format!("{notice} {said}"),
                    None => format!("The backup was saved as {snapshot}. {said}"),
                });
            }
            if !sink.stores_left_out.is_empty() {
                let said = sink.stores_left_out.join(" ");
                result.notice = Some(match result.notice.take() {
                    Some(notice) => format!("{notice} {said}"),
                    None => format!("The backup was saved as {snapshot}. {said}"),
                });
            }
        }
        Ok(result)
    })();
    match taken_back {
        None => made,
        Some(said) => made
            .map(|mut result| {
                result.notice = Some(match result.notice.take() {
                    Some(notice) => format!("{notice} {said}"),
                    None => said.clone(),
                });
                result
            })
            .map_err(|why| format!("{why} {said}")),
    }
}
const SKIPPED_FOR_SPACE: &str = "Backup skipped: this snapshot exceeds the size cap or available free space. Increase the cap or free space on the backup drive.";
struct SnapshotSink<'a> {
    home: &'a Path,
    data_disk: &'a Path,
    data_disk_free_at_start: Option<u64>,
    below_the_reserve: &'static str,
    master: &'a [u8],
    chunks_path: &'a Path,
    journal: PathBuf,
    max_size: Option<u64>,
    free: u64,
    members: Vec<Value>,
    required: std::collections::BTreeMap<String, u64>,
    fresh: Vec<PathBuf>,
    new_bytes: u64,
    minimum: u64,
    any_data: bool,
    current: Option<(crate::cli::backup_cmd::BackupMember, Vec<String>, u64)>,
    skipped: Option<String>,
    links_left_out: Vec<(PathBuf, PathBuf)>,
    stores_left_out: Vec<String>,
}
impl SnapshotSink<'_> {
    fn take_back_what_this_run_wrote(&mut self) {
        for path in self.fresh.drain(..) { let _ = std::fs::remove_file(path); }
        let _ = std::fs::remove_file(&self.journal);
    }
    fn would_overrun(&self, new_bytes: u64, minimum: u64) -> bool {
        self.free < new_bytes.saturating_add(BACKUP_FREE_FLOOR) || self.max_size.is_some_and(|cap| minimum > cap)
    }
}
impl crate::cli::backup_cmd::BackupSink for SnapshotSink<'_> {
    fn member_begins(&mut self, member: &crate::cli::backup_cmd::BackupMember) -> Result<(), String> {
        let member = crate::cli::backup_cmd::BackupMember { path: member.path.clone(), mode: member.mode, is_dir: member.is_dir, link: member.link.clone() };
        self.current = Some((member, Vec::new(), 0));
        Ok(())
    }
    fn member_bytes(&mut self, data: &[u8]) -> Result<(), String> {
        self.any_data = true;
        let name = backup_chunk_name(self.master, data);
        if !self.required.contains_key(&name) {
            let path = self.chunks_path.join(&name);
            let existed = path.exists();
            let intact = existed && {
                let bytes = backup_read_private(&path, MOST_SEALED_CHUNK_BYTES).map_err(|e| format!("Chunk `{name}` could not be read while making the backup: {e}"))?;
                backup_open(self.master, &name, &bytes).is_ok_and(|plain| plain == data)
            };
            let size = if intact {
                let size = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
                if self.would_overrun(self.new_bytes, self.minimum.saturating_add(size)) { self.skipped = Some(SKIPPED_FOR_SPACE.into()); return Err(SKIPPED_FOR_SPACE.into()); }
                size
            } else {
                let sealed = backup_seal(self.master, &name, data)?;
                let size = sealed.len() as u64;
                let new_bytes = self.new_bytes.saturating_add(size);
                if self.would_overrun(new_bytes, self.minimum.saturating_add(size)) { self.skipped = Some(SKIPPED_FOR_SPACE.into()); return Err(SKIPPED_FOR_SPACE.into()); }
                let _reserve = crate::sandbox::disk::reserve_write_while_losing_space(self.data_disk, size.saturating_add(name.len() as u64 + 1), Some(self.home), self.data_disk_free_at_start).map_err(|why| format!("Backup stopped before chunk `{name}`: {}. {why}", self.below_the_reserve))?;
                if !existed { backup_note_a_fresh_chunk(&self.journal, &name)?; }
                backup_write_private(&path, &sealed)?;
                if !existed { self.fresh.push(path); }
                self.new_bytes = new_bytes;
                size
            };
            self.minimum = self.minimum.saturating_add(size);
            self.required.insert(name.clone(), size);
        }
        let current = self.current.as_mut().ok_or_else(|| "A chunk arrived before its member.".to_string())?;
        current.2 += data.len() as u64;
        current.1.push(name);
        Ok(())
    }
    fn member_ends(&mut self) -> Result<(), String> {
        let (member, chunks, size) = self.current.take().ok_or_else(|| "A member ended that never began.".to_string())?;
        self.members.push(json!({"path": base64::engine::general_purpose::STANDARD.encode(member.path.as_os_str().as_bytes()), "mode": member.mode, "size": size, "directory": member.is_dir, "link": member.link.map(|link| base64::engine::general_purpose::STANDARD.encode(link.as_os_str().as_bytes())), "chunks": chunks}));
        Ok(())
    }
    fn store_left_out(&mut self, key: &str, root: &Path) {
        self.stores_left_out.push(crate::storage::stores::left_out_of(key, root, "snapshot"));
    }
    fn link_left_out(&mut self, link: &Path, target: &Path) {
        self.links_left_out.push((link.to_path_buf(), target.to_path_buf()));
    }
}
fn backup_decode_path(value: &Value) -> Result<PathBuf, String> {
    let text = value.as_str().ok_or_else(|| "Invalid backup path".to_string())?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(text).map_err(|e| e.to_string())?;
    let path = PathBuf::from(std::ffi::OsString::from_vec(bytes));
    if path.as_os_str().is_empty() || path.components().any(|c| !matches!(c, Component::Normal(_))) { return Err("Unsafe path in backup manifest. Nothing was restored.".into()); }
    Ok(path)
}
const NOTHING_RESTORED: &str = " Nothing was restored.";
pub fn refuse_a_restore_beside_a_live_daemon(pidfile: &Path, dest: &Path) -> Result<(), String> {
    refuse_a_restore_beside_a_daemon(pidfile, dest, crate::setup::systemd::waiting_unit(&crate::storage::Layout::at(dest)).as_deref())
}
fn refuse_a_restore_beside_a_daemon(pidfile: &Path, dest: &Path, waiting: Option<&str>) -> Result<(), String> {
    let how_to_stop = crate::setup::systemd::how_to_stop(waiting);
    if let Some(unit) = waiting {
        return Err(format!("systemd listens on {unit}.socket for {}, and the next connection to it starts a daemon there that would hold files a restore replaces. {how_to_stop} and restore again.{NOTHING_RESTORED}", dest.display()));
    }
    match crate::daemon::pidfile::daemon_at(pidfile) {
        crate::daemon::pidfile::Daemon::Live(pid) => Err(format!("A daemon (pid {pid}) is running on {}, and it holds files a restore would replace. {how_to_stop} and restore again.{NOTHING_RESTORED}", dest.display())),
        crate::daemon::pidfile::Daemon::CannotTell(why) => Err(format!("Whether a daemon is running on {} cannot be told: {why}. A restore must not replace files a running daemon holds; stop any daemon on it and restore again.{NOTHING_RESTORED}", dest.display())),
        crate::daemon::pidfile::Daemon::NotRunning => Ok(()),
    }
}
fn backup_links_left_out(manifest: &Value) -> Vec<(PathBuf, PathBuf)> {
    let decoded = |value: &Value| value.as_str().and_then(|text| base64::engine::general_purpose::STANDARD.decode(text).ok()).map(|bytes| PathBuf::from(std::ffi::OsString::from_vec(bytes)));
    manifest["links_left_out"].as_array().map(|links| links.iter().filter_map(|link| Some((decoded(&link["path"])?, decoded(&link["target"])?))).collect()).unwrap_or_default()
}
pub type ShownBeforeRestore<'a> = &'a dyn Fn(&[crate::storage::archive::Entry]) -> Result<(), String>;

pub fn restore_backup_snapshot_shown(folder: &Path, snapshot: &str, password: &str, dest: &Path, pidfile: &Path, shown: ShownBeforeRestore, also_left: &dyn Fn(&Path) -> bool) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    #[cfg(test)]
    { restore_backup_snapshot_deciding(folder, snapshot, password, dest, pidfile, RestoreDecision { shown, also_left }, RestoreHooks { restored: &|| {}, before_writes: &|| {} }) }
    #[cfg(not(test))]
    { restore_backup_snapshot_deciding(folder, snapshot, password, dest, pidfile, RestoreDecision { shown, also_left }) }
}
struct RestoreDecision<'a> {
    shown: ShownBeforeRestore<'a>,
    also_left: &'a dyn Fn(&Path) -> bool,
}
#[cfg(test)]
struct RestoreHooks<'a> {
    restored: &'a dyn Fn(),
    before_writes: &'a dyn Fn(),
}
fn restore_backup_snapshot_deciding(folder: &Path, snapshot: &str, password: &str, dest: &Path, pidfile: &Path, decision: RestoreDecision, #[cfg(test)] hooks: RestoreHooks) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    let waiting = crate::setup::systemd::waiting_unit(&crate::storage::Layout::at(dest));
    refuse_a_restore_beside_a_daemon(pidfile, dest, waiting.as_deref())?;
    let start_lock = crate::daemon::pidfile::start_lock_path(pidfile);
    let made: Vec<PathBuf> = start_lock.parent().map(|parent| parent.ancestors().take_while(|dir| !dir.as_os_str().is_empty() && matches!(std::fs::symlink_metadata(dir), Err(err) if err.kind() == std::io::ErrorKind::NotFound)).map(Path::to_path_buf).collect()).unwrap_or_default();
    let made_lock = matches!(std::fs::symlink_metadata(&start_lock), Err(err) if err.kind() == std::io::ErrorKind::NotFound);
    let withdraw = |why: String| -> String {
        if made_lock {
            let _ = std::fs::remove_file(&start_lock);
        }
        for dir in &made {
            let _ = std::fs::remove_dir(dir);
        }
        why
    };
    if let Some(parent) = start_lock.parent() {
        std::fs::create_dir_all(parent).map_err(|err| withdraw(format!("{} could not be made ({err}).{NOTHING_RESTORED}", parent.display())))?;
    }
    let _no_start_during_the_restore = match crate::daemon::pidfile::StartLock::try_claim_the_start(pidfile) {
        Ok(Some(lock)) => lock,
        Ok(None) => return Err(withdraw(format!("A daemon for {} is running or starting, or another restore into it is under way, and either would hold files a restore replaces. {} if a daemon runs, or let the other restore finish, and restore again.{NOTHING_RESTORED}", dest.display(), crate::setup::systemd::how_to_stop(waiting.as_deref())))),
        Err(why) => return Err(withdraw(format!("{why}.{NOTHING_RESTORED}"))),
    };
    #[cfg(test)]
    { restore_backup_snapshot_held(folder, snapshot, password, dest, &start_lock, decision, hooks).map_err(withdraw) }
    #[cfg(not(test))]
    { restore_backup_snapshot_held(folder, snapshot, password, dest, &start_lock, decision).map_err(withdraw) }
}
fn restore_backup_snapshot_held(folder: &Path, snapshot: &str, password: &str, dest: &Path, start_lock: &Path, decision: RestoreDecision, #[cfg(test)] hooks: RestoreHooks) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    let RestoreDecision { shown, also_left } = decision;
    #[cfg(test)]
    let RestoreHooks { restored, before_writes } = hooks;
    let folder_as_given = folder;
    let directory = backup_selected_directory(folder)?;
    let folder = backup_held_path(&directory);
    let _lock = backup_folder_lock(&folder)?;
    let master = backup_unwrap_master(&folder, password)?;
    let manifest = backup_read_manifest(&folder, snapshot, &master)?;
    if manifest["version"] != 1 { return Err(format!("Snapshot `{snapshot}` has an unsupported format. Nothing was restored.")); }
    backup_manifest_chunks(&manifest)?;
    let chunks_directory = backup_area(&folder, "chunks")?;
    let chunks_path = backup_held_path(&chunks_directory);
    let members: Vec<&Value> = manifest["entries"].as_array().ok_or_else(|| "Invalid backup entries".to_string())?.iter().filter(|member| !backup_described_member(member).is_ok_and(|described| {
        let stays = |path: &Path| stays_on_this_machine(path) || also_left(path);
        stays(&described.path) || described.link.as_ref().is_some_and(|link| stays(link))
    })).collect();
    let _reserve_from_the_destination = match crate::config::held::held_now() {
        Some(_) => None,
        None => crate::config::load_for_the_daemon(dest).ok().map(|config| crate::config::held::hold_for_this_session(dest, config)),
    };
    let mut validator = crate::storage::archive::RestoreValidator::new(dest, false);
    let mut digest = crate::storage::archive::RecordDigest::new();
    let mut surveyed = Vec::with_capacity(members.len());
    for member in &members {
        let described = backup_described_member(member)?;
        validator.check(&described.path, described.link.as_deref(), described.is_dir).map_err(|e| e.to_string())?;
        let kept = !described.is_dir && crate::cli::backup_cmd::read_to_say_what_would_run(&described.path);
        if kept && described.size > crate::storage::archive::KEPT_FOR_REVIEW_LIMIT {
            return Err(format!("`{}` in snapshot `{snapshot}` is {} bytes, more than the {} bytes a restore reads to say what it would run. Nothing was restored.", described.path.display(), described.size, crate::storage::archive::KEPT_FOR_REVIEW_LIMIT));
        }
        digest.begin_member(&described.path, described.size);
        let mut seen = 0u64;
        let mut held = Vec::new();
        backup_member_chunks(&master, &chunks_path, member, &mut |plain| { seen += plain.len() as u64; digest.data(plain); if kept { held.extend_from_slice(plain); } Ok(()) })?;
        if seen != described.size { return Err(format!("Snapshot `{snapshot}` has an invalid size. Nothing was restored.")); }
        digest.end_member(described.is_dir, described.mode, described.link.as_deref());
        surveyed.push(crate::storage::archive::Entry { path: described.path, is_dir: described.is_dir, mode: described.mode, data: held, link: described.link });
    }
    shown(&surveyed)?;
    drop(surveyed);
    let source = crate::storage::archive::RestoreSource::Backup { snapshot: snapshot.to_string(), folder: std::path::absolute(folder_as_given).ok() };
    let record = digest.finish(&source);
    let mut bookkeeping = None;
    if crate::daemon::pidfile::holds_more_than_its_start_lock(dest, start_lock)
        && !crate::storage::archive::the_marker_records_this_backup_restore(&dest.join(crate::storage::archive::INCOMPLETE_RESTORE), &record)
    {
        bookkeeping = Some(match crate::projects::identity::only_bookkeeping_set_aside(dest, start_lock) {
            Some(Ok(set)) => set,
            Some(Err(why)) => return Err(why),
            None => return Err("Restore needs an empty destination or a partial restore of this same snapshot. Nothing was restored.".to_string()),
        });
    }
    #[cfg(test)]
    before_writes();
    #[cfg(test)]
    let mut run = crate::storage::archive::StreamingRestore::begin(dest, &record, &source, true, &|| {}).map_err(|e| e.to_string())?;
    #[cfg(not(test))]
    let mut run = crate::storage::archive::StreamingRestore::begin(dest, &record, &source, true).map_err(|e| e.to_string())?;
    if let Some(set) = bookkeeping.as_mut() {
        set.writing_begun();
    }
    let kept = |why: String| match &bookkeeping {
        Some(set) => format!("{why} The list of projects that was in {} before is kept at {}; restoring the same snapshot again finishes the restore and deletes it.", dest.display(), set.aside_folder().display()),
        None => why,
    };
    for member in &members {
        let described = backup_described_member(member).map_err(&kept)?;
        run.member(&described.path, described.link.as_deref(), described.mode, described.is_dir, &mut |file| {
            backup_member_chunks(&master, &chunks_path, member, &mut |plain| std::io::Write::write_all(file, plain).map_err(|e| e.to_string())).map_err(|why| std::io::Error::other(why.strip_suffix(NOTHING_RESTORED).unwrap_or(&why).to_string()))
        }).map_err(|e| kept(e.to_string()))?;
    }
    run.finish().map_err(|e| kept(e.to_string()))?;
    match bookkeeping {
        Some(set) => set.restored_over(),
        None => crate::projects::identity::leftover_set_aside_removed(dest),
    }
    #[cfg(test)]
    restored();
    Ok(backup_links_left_out(&manifest))
}
struct BackupDescribedMember {
    path: PathBuf,
    link: Option<PathBuf>,
    mode: u32,
    is_dir: bool,
    size: u64,
}
fn backup_described_member(member: &Value) -> Result<BackupDescribedMember, String> {
    let path = backup_decode_path(&member["path"])?;
    let link = if member["link"].is_null() { None } else { Some(backup_decode_path(&member["link"])?) };
    member["chunks"].as_array().ok_or_else(|| "Invalid backup chunks".to_string())?;
    let size = member["size"].as_u64().ok_or_else(|| "A snapshot member has an invalid size. Nothing was restored.".to_string())?;
    let mode = member["mode"].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|mode| mode & !0o7777 == 0).map(|mode| mode & 0o770).ok_or_else(|| "Invalid backup mode. Nothing was restored.".to_string())?;
    let is_dir = member["directory"].as_bool().ok_or_else(|| "Invalid backup directory flag".to_string())?;
    Ok(BackupDescribedMember { path, link, mode, is_dir, size })
}
fn backup_member_chunks(master: &[u8], chunks_path: &Path, member: &Value, each: &mut dyn FnMut(&[u8]) -> Result<(), String>) -> Result<(), String> {
    for chunk in member["chunks"].as_array().ok_or_else(|| "Invalid backup chunks".to_string())? {
        let name = chunk.as_str().ok_or_else(|| "Invalid backup chunk".to_string())?;
        let bytes = backup_read_private(&chunks_path.join(name), MOST_SEALED_CHUNK_BYTES).map_err(|e| format!("Chunk `{name}`: {e}. Nothing was restored."))?;
        let plain = backup_open(master, name, &bytes)?;
        if backup_chunk_name(master, &plain) != name { return Err(format!("Chunk `{name}` has the wrong content. Nothing was restored.")); }
        each(&plain)?;
    }
    Ok(())
}
pub fn validate_backup_plan(plan: &BackupPlan) -> Result<(), String> {
    if plan.keep == 0 || (!plan.folder.is_absolute() && (plan.enabled || !plan.folder.as_os_str().is_empty())) || plan.max_size == Some(0) { return Err("Backups need an absolute folder, keep of at least 1, and a positive size cap or no cap.".into()); }
    let Some((hour, minute)) = plan.time.split_once(':') else { return Err("Backup time requires HH:MM in UTC.".into()); };
    if hour.len() != 2 || minute.len() != 2 || !hour.bytes().all(|b| b.is_ascii_digit()) || !minute.bytes().all(|b| b.is_ascii_digit()) || hour.parse::<u8>().ok().is_none_or(|h| h > 23) || minute.parse::<u8>().ok().is_none_or(|m| m > 59) { return Err("Backup time requires HH:MM in UTC.".into()); }
    if plan.days.iter().any(|day| !["every", "mon", "tue", "wed", "thu", "fri", "sat", "sun"].contains(&day.as_str())) || plan.days.contains(&"every".to_string()) && plan.days.len() != 1 { return Err("Backup days require [\"every\"], selected mon through sun, or [] for no scheduled backups.".into()); }
    Ok(())
}
pub(crate) fn latest_backup_time(home: &Path, folder: &Path) -> Result<Option<i64>, String> {
    latest_backup_copy(home, folder).map(|copy| copy.and_then(|(snapshot, at)| at.or_else(|| snapshot.split_once('-').and_then(|(order, _)| order.parse().ok()))))
}

pub(crate) fn latest_backup_copy(home: &Path, folder: &Path) -> Result<Option<(String, Option<i64>)>, String> {
    let directory = backup_selected_directory(folder)?;
    let folder = backup_held_path(&directory);
    let _lock = backup_folder_lock(&folder)?;
    let Some(snapshot) = list_backup_snapshots(&folder)?.pop() else { return Ok(None); };
    let master = backup_machine_master(home)?;
    let record = backup_read_manifest(&folder, &snapshot, &master)?;
    Ok(Some((snapshot, record["at"].as_i64())))
}

pub(crate) fn most_recent_backup_slot(plan: &BackupPlan, epoch: i64) -> Option<i64> {
    let day = epoch.div_euclid(86400);
    (0..=7).filter_map(|back| {
        let end = day.checked_sub(back)?.checked_add(1)?.checked_mul(86400)?.checked_sub(1)?;
        backup_schedule_slot(plan, end)
    }).find(|slot| *slot <= epoch)
}

pub(crate) fn backup_schedule_slot(plan: &BackupPlan, epoch: i64) -> Option<i64> {
    if !plan.enabled || validate_backup_plan(plan).is_err() { return None; }
    let (hour, minute) = plan.time.split_once(':')?;
    let minute = hour.parse::<i64>().ok()? * 60 + minute.parse::<i64>().ok()?;
    let slot = epoch.div_euclid(86400).checked_mul(86400)?.checked_add(minute * 60)?;
    (epoch >= slot && backup_schedule_due(plan, slot)).then_some(slot)
}

pub fn backup_schedule_due(plan: &BackupPlan, epoch: i64) -> bool {
    if !plan.enabled || validate_backup_plan(plan).is_err() { return false; }
    let minute = epoch.rem_euclid(86400) / 60;
    let time = format!("{:02}:{:02}", minute / 60, minute % 60);
    let day = ["thu", "fri", "sat", "sun", "mon", "tue", "wed"][epoch.div_euclid(86400).rem_euclid(7) as usize];
    time == plan.time && (plan.days == ["every"] || plan.days.iter().any(|selected| selected == day))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_snapshot_manifest_keeps_saved_ssh_host_keys_on_this_machine() {
        let scratch = crate::storage::scratch::root();
        if crate::enforcement::free_bytes(&scratch) < crate::enforcement::SCRATCH_FLOOR + 65536 {
            crate::enforcement::stood_down("saved SSH host keys in a real encrypted snapshot", Some("the scratch filesystem has fewer than 10.5 GiB free; the operator must free space before measuring"), "cargo test --lib a_snapshot_manifest_keeps_saved_ssh_host_keys_on_this_machine -- --nocapture after the operator frees scratch space");
            return;
        }
        let root = scratch.join(format!("snapshot-host-key-exclusion-{}", crate::session::live::new_id()));
        let home = root.join("home");
        let folder = root.join("copies");
        std::fs::create_dir_all(&home).unwrap();
        let password = "correct horse battery";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        let store = crate::security::host_key_trust::STORE;
        std::fs::write(home.join(store), b"approved-peer ssh-ed25519 fixture-public-key\n").unwrap();
        std::fs::write(home.join("kept.txt"), b"snapshot-control").unwrap();
        initialize_backup_folder(&home, &folder, password, "this machine").unwrap();
        let plan = BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 2, folder: folder.clone(), max_size: None };
        let snapshot = create_backup_snapshot(&home, &plan, 1, u64::MAX).unwrap().snapshot.expect("a real encrypted snapshot");
        let master = backup_unwrap_master(&folder, password).unwrap();
        let manifest = backup_read_manifest(&folder, &snapshot, &master).unwrap();
        let paths: Vec<_> = manifest["entries"].as_array().unwrap().iter().map(|entry| {
            base64::engine::general_purpose::STANDARD.decode(entry["path"].as_str().unwrap()).unwrap()
        }).collect();
        let source_unchanged = std::fs::read(home.join(store)).unwrap() == b"approved-peer ssh-ed25519 fixture-public-key\n";
        std::fs::remove_dir_all(&root).unwrap();
        assert!(paths.iter().any(|path| path == b"kept.txt"), "the positive control is missing from the actual encrypted snapshot manifest");
        assert!(source_unchanged, "snapshotting changed the machine's saved SSH host keys");
        assert!(!paths.iter().any(|path| path == store.as_bytes()), "saved SSH host keys entered the actual encrypted snapshot manifest");
        eprintln!("measured actual encrypted snapshot manifest: ordinary file included, saved SSH host keys excluded, source trust store unchanged");
    }

    #[test]
    fn append_chunk_journal_refuses_a_pipe() {
        crate::storage::atomic::regular_file_tests::check(b"kept\n", |path| {
            super::backup_note_a_fresh_chunk(path, "next").map(|()| {
                assert_eq!(std::fs::read(path).unwrap(), b"kept\nnext\n");
            })
        });
    }

    #[test]
    fn write_paths_refuse_pipes_at_the_backup_set_lock() {
        crate::storage::atomic::regular_file_tests::check(b"", |path| {
            let folder = path.with_file_name("backups");
            let lock = folder.join(super::BACKUP_SET_LOCK);
            crate::storage::atomic::regular_file_tests::relocated(path, &lock, || super::backup_folder_lock(&folder).map(drop))
        });
    }


    #[test]
    fn the_last_scheduled_slot_is_past_even_before_this_weeks_time() {
        let mut plan = super::BackupPlan { enabled: true, time: "03:00".into(), days: vec!["mon".into()], keep: 7, folder: crate::storage::scratch::root().join("copies"), max_size: None };
        let monday = 4 * 86400;
        assert_eq!(super::most_recent_backup_slot(&plan, monday + 2 * 3600), Some(monday - 7 * 86400 + 3 * 3600));
        assert_eq!(super::most_recent_backup_slot(&plan, monday + 3 * 3600), Some(monday + 3 * 3600));
        plan.days = vec!["every".into()];
        assert_eq!(super::most_recent_backup_slot(&plan, monday + 2 * 3600), Some(monday - 86400 + 3 * 3600));
        plan.days.clear();
        assert_eq!(super::most_recent_backup_slot(&plan, monday), None);
        plan.days = vec!["every".into()];
        plan.enabled = false;
        assert_eq!(super::most_recent_backup_slot(&plan, monday), None);
    }

    #[test]
    fn backup_keys_keep_their_mode_under_a_loose_data_policy() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("backup-key-mode-{}-{:?}", std::process::id(), std::thread::current().id()));
        let path = root.join(super::BACKUP_MACHINE_KEY);
        let cfg = crate::config::from_str_for_test("file_permissions = \"0640\"\n");
        crate::cli::display_redaction::with_configuration(cfg, || super::backup_write_private(&path, &[1; 32]).unwrap());
        let mode = std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(mode, 0o600, "backup keys must never follow the loose data policy");
    }


    #[test]
    fn an_inside_backup_folder_is_refused_without_creating_its_parents() {
        let root = crate::storage::scratch::root().join(format!("backup-location-{}-{:?}", std::process::id(), std::thread::current().id()));
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let password = "correct horse battery";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        let alias = root.join("alias");
        std::os::unix::fs::symlink(&home, &alias).unwrap();
        let direct = initialize_backup_folder(&home, &home.join("bad-direct/leaf"), password, "this machine");
        let linked = initialize_backup_folder(&home, &alias.join("bad-linked/leaf"), password, "this machine");
        let created = [home.join("bad-direct").exists(), home.join("bad-linked").exists()];
        let external = initialize_backup_folder(&home, &root.join("copies/leaf"), password, "this machine");
        let initialized = root.join("copies/leaf/master.key").is_file();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(direct.is_err() && linked.is_err(), "an inside-root backup location was accepted");
        assert_eq!(created, [false, false], "refusing a backup location created parents inside the data root");
        assert!(external.is_ok() && initialized, "a valid new sibling backup folder was refused: {external:?}");
    }

    #[test]
    fn a_temp_file_a_stopped_writer_left_among_the_snapshots_does_not_stop_the_list() {
        let folder = crate::storage::scratch::root().join(format!("backup-leftover-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("snapshots")).unwrap();
        std::fs::write(folder.join("snapshots").join("0a1b-2c3d"), b"sealed").unwrap();
        std::fs::write(folder.join("snapshots").join(".0a1b-2c3e.tmp.4242"), b"half").unwrap();
        let listed = list_backup_snapshots(&folder);
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(listed, Ok(vec!["0a1b-2c3d".to_string()]), "a temp file left by a stopped writer stopped every later backup, list and status");
    }

    #[test]
    fn a_pruning_removes_the_half_written_snapshot_a_stopped_writer_left() {
        let folder = crate::storage::scratch::root().join(format!("backup-leftover-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("snapshots")).unwrap();
        std::fs::create_dir_all(folder.join("chunks")).unwrap();
        let left = folder.join("snapshots").join(".00000000001000000000-0a1b2c3d4e5f6071.tmp4242-17-0");
        std::fs::write(&left, b"half a sealed manifest").unwrap();
        let pruned = super::backup_prune_snapshots(&folder, b"master", 3, None);
        let still_there = left.exists();
        let used = super::backup_space_used(&folder);
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(pruned.is_ok(), "the control failed: the prune refused: {pruned:?}");
        assert!(!still_there, "a half-written snapshot a stopped writer left stays in snapshots/ for ever");
        assert_eq!(used, Ok(0), "the half-written snapshot still counts toward the space the backups use");
    }

    use super::*;

    fn restore_backup_snapshot(folder: &Path, snapshot: &str, password: &str, dest: &Path) -> Result<Vec<(PathBuf, PathBuf)>, String> {
        restore_backup_snapshot_shown(folder, snapshot, password, dest, &crate::storage::Layout::at(dest).pid(), &|_| Ok(()), &|_| false)
    }

    fn restore_backup_snapshot_checked(folder: &Path, snapshot: &str, password: &str, dest: &Path, pidfile: &Path, restored: &dyn Fn()) -> Result<Vec<(PathBuf, PathBuf)>, String> {
        restore_backup_snapshot_with_checks(folder, snapshot, password, dest, pidfile, restored, &|| {})
    }

    fn restore_backup_snapshot_with_checks(folder: &Path, snapshot: &str, password: &str, dest: &Path, pidfile: &Path, restored: &dyn Fn(), before_writes: &dyn Fn()) -> Result<Vec<(PathBuf, PathBuf)>, String> {
        restore_backup_snapshot_deciding(folder, snapshot, password, dest, pidfile, RestoreDecision { shown: &|_| Ok(()), also_left: &|_| false }, RestoreHooks { restored, before_writes })
    }

    #[test]
    fn a_backup_member_past_its_kinds_bound_or_not_a_regular_file_is_refused_not_read_whole() {
        let root = crate::storage::scratch::root().join(format!("backup-bound-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let member = root.join("chunk");
        std::fs::write(&member, vec![7u8; 100]).unwrap();
        assert_eq!(backup_read_private(&member, 100).unwrap().len(), 100, "the control failed: a member at its bound is read");
        let refused = backup_read_private(&member, 99).unwrap_err();
        assert!(refused.contains("larger than the 99 bytes"), "{refused}");
        let pipe = root.join("pipe");
        let named = std::ffi::CString::new(pipe.to_string_lossy().as_bytes()).unwrap();
        // SAFETY: a valid C string and a literal mode; the call only creates a filesystem node and reports failure through its return value.
        assert_eq!(unsafe { libc::mkfifo(named.as_ptr(), 0o600) }, 0);
        let (done, heard) = std::sync::mpsc::channel();
        std::thread::spawn(move || { let _ = done.send(backup_read_private(&pipe, 100)); });
        let answer = heard.recv_timeout(std::time::Duration::from_secs(10)).expect("a pipe stood in a backup member's place and the read waited on it");
        assert!(answer.is_err(), "a pipe was read as a backup member");
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn a_folder_refused_as_not_empty_leaves_no_machine_key_behind() {
        let root = crate::storage::scratch::root().join(format!("backup-wrong-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let wrong = root.join("wrong");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&wrong).unwrap();
        std::fs::write(wrong.join("holiday.jpg"), b"not a backup").unwrap();
        let password = "correct horse battery";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        let refused = initialize_backup_folder(&home, &wrong, password, "this machine");
        let left = home.join(BACKUP_MACHINE_KEY).exists();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(refused.is_err(), "the control failed: a folder holding other files was taken for a new backup set");
        assert!(!left, "a refused folder left a new machine key behind, so the real backup set can no longer be resumed");
    }

    #[test]
    fn a_backup_folder_can_retry_its_failed_registration() {
        let root = crate::storage::scratch::root().join(format!("backup-enable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let folder = root.join("backup");
        std::fs::create_dir_all(&home).unwrap();
        let password = "correct horse battery";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        std::fs::create_dir(home.join(BACKUP_FOLDER_REGISTRY)).unwrap();
        assert!(initialize_backup_folder(&home, &folder, password, "this machine").is_err());
        assert!(folder.join("master.key").is_file());
        assert!(folder.join("chunks").is_dir() && folder.join("snapshots").is_dir());
        std::fs::remove_dir(home.join(BACKUP_FOLDER_REGISTRY)).unwrap();
        initialize_backup_folder(&home, &folder, password, "this machine").unwrap();
        assert_eq!(backup_registered_folders(&home).unwrap(), vec![folder]);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn interrupted_password_change(detached: bool) {
        let began = std::time::Instant::now();
        let root = crate::storage::scratch::root().join(format!("backup-password-interruption-{}-{detached}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(root.join("home")).unwrap();
        let home = root.join("home");
        let first = root.join("first");
        let second = root.join("second");
        let old = "original horse battery";
        let new = "different horse battery";
        crate::daemon::credentials::set_the_password(&home, old).unwrap();
        std::fs::write(home.join("kept.txt"), "original bytes").unwrap();
        let mut snapshots = Vec::new();
        for folder in [&first, &second] {
            initialize_backup_folder(&home, folder, old, "this machine").unwrap();
            let plan = BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 3, folder: folder.clone(), max_size: None };
            snapshots.push(create_backup_snapshot(&home, &plan, 1, u64::MAX).unwrap().snapshot.unwrap());
        }
        let stopped = std::panic::catch_unwind(|| {
            crate::daemon::credentials::set_the_password_checked(&home, new, &|index| {
                if index == 1 { panic!("interrupted key write"); }
            })
        });
        assert!(stopped.is_err(), "the writing hook did not stop the change");
        assert!(backup_unwrap_master(&first, new).is_ok());
        assert!(backup_unwrap_master(&second, old).is_ok());
        assert!(crate::daemon::credentials::check_sign_in_password(&home, "incorrect horse battery", "this machine").is_err());
        assert!(backup_unwrap_master(&second, old).is_ok());
        let intent = home.join(PASSWORD_CHANGE_FILE);
        let sealed = std::fs::read(&intent).unwrap();
        assert_eq!(std::fs::metadata(&intent).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(!sealed.windows(new.len()).any(|bytes| bytes == new.as_bytes()));
        let plan = BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 3, folder: first.clone(), max_size: None };
        let pending_snapshot = create_backup_snapshot(&home, &plan, 2, u64::MAX).unwrap().snapshot.unwrap();
        if detached {
            let aside = root.join("disconnected");
            std::fs::rename(&second, &aside).unwrap();
            let checked = crate::daemon::credentials::check_sign_in_password(&home, new, "this machine");
            assert!(checked.is_ok(), "a verified password was refused for an unreachable backup folder: {checked:?}");
            assert!(intent.exists());
            assert_eq!(password_change_folders(&home).unwrap(), vec![second.clone()]);
            assert!(backup_unwrap_master(&first, new).is_ok());
            let layout = crate::storage::Layout::at(&home);
            let notice = std::fs::read_to_string(layout.daemon_log()).unwrap();
            assert!(notice.contains(&second.display().to_string()) && notice.contains("accepted"), "{notice}");
            let health = crate::cli::doctor::backup_password_recovery(&home);
            assert_eq!(health.status, crate::cli::doctor::Status::Yellow);
            assert!(health.current.contains(&second.display().to_string()), "{}", health.current);
            std::fs::rename(&aside, &second).unwrap();
        }
        crate::daemon::credentials::check_sign_in_password(&home, new, "this machine").unwrap();
        for (index, (folder, snapshot)) in [&first, &second].into_iter().zip(snapshots).enumerate() {
            let dest = root.join(format!("restored-{index}"));
            let restored = restore_backup_snapshot(folder, &snapshot, new, &dest);
            assert!(restored.is_ok(), "an accepted password could not restore backup folder {index}: {restored:?}");
            assert_eq!(std::fs::read_to_string(dest.join("kept.txt")).unwrap(), "original bytes");
            assert!(backup_unwrap_master(folder, old).is_err());
        }
        assert!(!intent.exists());
        crate::daemon::credentials::check_sign_in_password(&home, new, "this machine").unwrap();
        let dest = root.join("restored-pending");
        restore_backup_snapshot(&first, &pending_snapshot, new, &dest).unwrap();
        assert!(!dest.join(PASSWORD_CHANGE_FILE).exists(), "a machine-only recovery intent was restored from a snapshot");
        eprintln!("interrupted password change, detached={detached}, recovered both actual snapshots in {:?}", began.elapsed());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_password_check_finishes_a_rewrap_a_stopped_writer_left() {
        interrupted_password_change(false);
    }

    #[test]
    fn a_missing_backup_drive_keeps_a_password_change_pending() {
        interrupted_password_change(true);
    }

    fn prepared_password_intent(tag: &str) -> (PathBuf, PathBuf, Vec<PathBuf>, Vec<u8>) {
        let root = crate::storage::scratch::root().join(format!("backup-password-control-{tag}-{}", std::process::id()));
        let home = root.join("home");
        let other = root.join("other");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let old = "original horse battery";
        let new = "different horse battery";
        crate::daemon::credentials::set_the_password(&home, old).unwrap();
        crate::daemon::credentials::set_the_password(&other, new).unwrap();
        let folders = vec![root.join("first"), root.join("second")];
        for folder in &folders { initialize_backup_folder(&home, folder, old, "this machine").unwrap(); }
        let before = std::fs::read(crate::daemon::credentials::password_path(&home)).unwrap();
        let after = std::fs::read(crate::daemon::credentials::password_path(&other)).unwrap();
        prepare_backup_password_change(&home, new, Some(&before), &after).unwrap();
        (root, home, folders, after)
    }

    #[test]
    fn a_pending_folder_can_be_forgotten_without_blocking_the_other_folders() {
        let (root, home, folders, after) = prepared_password_intent("forgotten-pending");
        std::fs::write(crate::daemon::credentials::password_path(&home), after).unwrap();
        std::fs::rename(&folders[0], root.join("detached")).unwrap();
        assert!(forget_backup_folder(&home, &folders[0], "incorrect horse battery", "this machine").is_err());
        crate::daemon::credentials::check_sign_in_password(&home, "different horse battery", "this machine").unwrap();
        assert!(backup_unwrap_master(&folders[1], "different horse battery").is_ok());
        assert_eq!(password_change_folders(&home).unwrap(), vec![folders[0].clone()]);
        forget_backup_folder(&home, &folders[0], "different horse battery", "this machine").unwrap();
        assert_eq!(backup_registered_folders(&home).unwrap(), vec![folders[1].clone()]);
        assert!(!home.join(PASSWORD_CHANGE_FILE).exists());
        crate::daemon::credentials::set_the_password(&home, "another horse battery password").unwrap();
        assert!(backup_unwrap_master(&folders[1], "another horse battery password").is_ok());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_pending_record_holding_a_relative_folder_is_forgotten_as_its_refusal_says() {
        let (root, home, folders, after) = prepared_password_intent("relative-record");
        std::fs::write(crate::daemon::credentials::password_path(&home), after).unwrap();
        let relative = PathBuf::from(format!("backup-relative-record-{}", std::process::id()));
        let (master, mut change) = read_backup_password_change(&home).unwrap();
        change.folders[0].folder = relative.clone();
        write_backup_password_intent(&home, &master, &change).unwrap();
        let refused = finish_backup_password_change(&home).unwrap_err();
        let forgot = forget_backup_folder(&home, &relative, "different horse battery", "this machine");
        let control = forget_backup_folder(&home, &folders[1], "different horse battery", "this machine");
        let pending = home.join(PASSWORD_CHANGE_FILE).exists();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(refused.contains(&format!("resolute backup forget {}", relative.display())), "{refused}");
        assert!(forgot.is_ok(), "the remedy the refusal names did not forget the relative record: {forgot:?}");
        assert!(control.is_ok(), "the control failed: a folder recorded in full was not forgotten by its full path: {control:?}");
        assert!(!pending, "a forget of every pending folder left the password change pending");
    }

    fn two_registered_folders(tag: &str) -> (PathBuf, PathBuf, Vec<PathBuf>) {
        let root = crate::storage::scratch::root().join(format!("backup-forget-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        crate::daemon::credentials::set_the_password(&home, "original horse battery").unwrap();
        let folders = vec![root.join("first"), root.join("second")];
        for folder in &folders { initialize_backup_folder(&home, folder, "original horse battery", "this machine").unwrap(); }
        (root, home, folders)
    }

    #[test]
    fn a_registered_folder_is_forgotten_through_a_link_or_a_parent_step() {
        let (root, home, folders) = two_registered_folders("spelling");
        let link = root.join("linked");
        std::os::unix::fs::symlink(&folders[1], &link).unwrap();
        let linked = forget_backup_folder(&home, &link, "original horse battery", "this machine");
        let stepped = forget_backup_folder(&home, &folders[0].join("..").join("first"), "original horse battery", "this machine");
        let left = backup_registered_folders(&home).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(linked.is_ok() && stepped.is_ok(), "a registered folder typed through a link or a parent step was not found: {linked:?} {stepped:?}");
        assert!(left.is_empty(), "a forget that reported success left the folder registered: {left:?}");
    }

    #[test]
    fn a_refusal_to_forget_lists_the_registered_folders() {
        let (root, home, folders) = two_registered_folders("unknown");
        let unknown = forget_backup_folder(&home, &root.join("never-registered"), "original horse battery", "this machine").unwrap_err();
        let left = backup_registered_folders(&home).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(left, folders, "the control failed: a refused forget changed the registry");
        assert!(folders.iter().all(|folder| unknown.contains(&folder.display().to_string())), "a refusal to forget did not list the registered folders: {unknown}");
    }

    #[test]
    fn an_intent_before_the_verifier_keeps_the_old_password_and_cancels_the_change() {
        let (root, home, folders, _) = prepared_password_intent("before-verifier");
        let before = std::fs::read(crate::daemon::credentials::password_path(&home)).unwrap();
        initialize_backup_folder(&home, &folders[0], "original horse battery", "this machine").unwrap();
        crate::daemon::credentials::check_sign_in_password(&home, "original horse battery", "this machine").unwrap();
        assert!(!home.join(PASSWORD_CHANGE_FILE).exists());
        assert_eq!(std::fs::read(crate::daemon::credentials::password_path(&home)).unwrap(), before);
        for folder in &folders { assert!(backup_unwrap_master(folder, "original horse battery").is_ok()); }
        crate::daemon::credentials::set_the_password(&home, "different horse battery").unwrap();
        assert!(!home.join(PASSWORD_CHANGE_FILE).exists());
        for folder in &folders {
            assert!(backup_unwrap_master(folder, "different horse battery").is_ok());
            assert!(backup_unwrap_master(folder, "original horse battery").is_err());
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_damaged_or_oversized_intent_changes_no_backup_key_and_is_kept() {
        let (root, home, folders, _) = prepared_password_intent("damaged-intent");
        let path = home.join(PASSWORD_CHANGE_FILE);
        let sealed = std::fs::read(&path).unwrap();
        std::fs::write(&path, vec![0u8; MOST_PASSWORD_CHANGE_BYTES as usize + 1]).unwrap();
        crate::daemon::credentials::check_sign_in_password(&home, "original horse battery", "this machine").unwrap();
        let why = std::fs::read_to_string(crate::storage::Layout::at(&home).daemon_log()).unwrap();
        assert!(why.contains("larger than"), "{why}");
        let mut damaged = sealed.clone();
        damaged[0] ^= 1;
        std::fs::write(&path, &damaged).unwrap();
        crate::daemon::credentials::check_sign_in_password(&home, "original horse battery", "this machine").unwrap();
        let why = std::fs::read_to_string(crate::storage::Layout::at(&home).daemon_log()).unwrap();
        assert!(why.contains("accepted") && why.contains("damaged"), "{why}");
        assert_eq!(std::fs::read(&path).unwrap(), damaged);
        for folder in &folders { assert!(backup_unwrap_master(folder, "original horse battery").is_ok()); }
        std::fs::write(&path, sealed).unwrap();
        crate::daemon::credentials::check_sign_in_password(&home, "original horse battery", "this machine").unwrap();
        assert!(!path.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_failed_password_rewrap_reports_its_unrestored_folders() {
        let root = crate::storage::scratch::root().join(format!("password-rollback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let first = root.join("first");
        let second = root.join("second");
        std::fs::create_dir_all(&home).unwrap();
        let password = "correct horse battery";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        initialize_backup_folder(&home, &first, password, "this machine").unwrap();
        initialize_backup_folder(&home, &second, password, "this machine").unwrap();
        let failed = rewrap_backup_password_checked(&home, "different horse battery", &|index| {
            if index == 1 {
                for path in [&first, &second] { std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o500)).unwrap(); }
            }
        });
        for path in [&first, &second] { std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap(); }
        let why = failed.expect_err("the planted unwritable backup folders were not exercised");
        assert!(!why.fully_restored, "the first backup still uses the new password but rollback claimed complete");
        assert!(why.to_string().contains("Keep both passwords"));
        let message = crate::daemon::credentials::rewrap_failure_message(&why, Ok(()));
        assert!(!message.contains("password was not changed"), "{message}");
        assert!(message.contains("Keep both passwords"), "{message}");
        assert!(backup_unwrap_master(&first, "different horse battery").is_ok());
        assert!(backup_unwrap_master(&second, password).is_ok());
        rewrap_backup_password(&home, password).unwrap();
        assert!(backup_unwrap_master(&first, password).is_ok());
        std::fs::remove_dir_all(root).unwrap();
    }


    #[test]
    fn a_partial_backup_restore_can_retry_its_own_snapshot() {
        let root = crate::storage::scratch::root().join(format!("backup-retry-{}", std::process::id()));
        let home = root.join("home"); let folder = root.join("backups"); let dest = root.join("restored");
        std::fs::create_dir_all(home.join("z-blocked")).unwrap();
        let password = "correct horse battery";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        initialize_backup_folder(&home, &folder, password, "this machine").unwrap();
        std::fs::write(home.join("kept.txt"), "original bytes").unwrap();
        std::fs::write(home.join("z-blocked/late.txt"), "late bytes").unwrap();
        let plan = BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 3, folder: folder.clone(), max_size: None };
        let snapshot = create_backup_snapshot(&home, &plan, 1_800_000_000, u64::MAX).unwrap().snapshot.unwrap();
        let failed = restore_backup_snapshot_with_checks(&folder, &snapshot, password, &dest, &crate::storage::Layout::at(&dest).pid(), &|| {}, &|| {
            std::fs::create_dir_all(dest.join("z-blocked")).unwrap();
            std::fs::set_permissions(dest.join("z-blocked"), std::fs::Permissions::from_mode(0o500)).unwrap();
        });
        std::fs::set_permissions(dest.join("z-blocked"), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(failed.as_ref().is_err_and(|why| why.contains("partial")), "late write fault did not fire: {failed:?}");
        assert_eq!(std::fs::read_to_string(dest.join("kept.txt")).unwrap(), "original bytes");
        assert!(dest.join(crate::storage::archive::INCOMPLETE_RESTORE).exists());
        std::fs::write(home.join("kept.txt"), "different bytes").unwrap();
        let other = create_backup_snapshot(&home, &plan, 1_800_000_060, u64::MAX).unwrap().snapshot.unwrap();
        assert!(restore_backup_snapshot(&folder, &other, password, &dest).is_err(), "a different snapshot must not overwrite partial data");
        restore_backup_snapshot(&folder, &snapshot, password, &dest).expect("same snapshot must finish after the fault is removed");
        assert_eq!(std::fs::read_to_string(dest.join("z-blocked/late.txt")).unwrap(), "late bytes");
        assert!(!dest.join(crate::storage::archive::INCOMPLETE_RESTORE).exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    fn interrupted_after_one_member(dest: &Path, restore: &dyn Fn() -> Result<(), String>) -> (String, String) {
        let failed = restore();
        std::fs::set_permissions(dest.join("z-blocked"), std::fs::Permissions::from_mode(0o700)).unwrap();
        let why = failed.expect_err("the restore was not interrupted after its first member");
        let marker = dest.join(crate::storage::archive::INCOMPLETE_RESTORE);
        assert!(marker.is_file(), "an interrupted restore left no marker: {why}");
        assert!(why.contains(&format!("`{}` records", marker.display())), "the interruption names a marker path that is gone after the run: {why}");
        (why, crate::storage::archive::how_to_finish_the_restore_recorded_at(&marker))
    }

    fn blocked_before_its_late_member(dest: &Path) {
        std::fs::create_dir_all(dest.join("z-blocked")).unwrap();
        std::fs::set_permissions(dest.join("z-blocked"), std::fs::Permissions::from_mode(0o500)).unwrap();
    }

    fn the_folder_the_shell_reads_from(said: &str) -> PathBuf {
        let command = said.split('`').find(|quoted| quoted.starts_with("resolute backup restore ")).unwrap_or_else(|| panic!("the remedy names no backup restore: {said}"));
        let words = std::process::Command::new("sh").arg("-c").arg(format!("set -- {command}; printf '%s\\0' \"$@\"")).output().unwrap().stdout;
        let words: Vec<&[u8]> = words.split(|byte| *byte == 0).collect();
        let at = words.iter().position(|word| *word == &b"--folder"[..]).unwrap_or_else(|| panic!("the remedy names no --folder: {said}"));
        PathBuf::from(std::ffi::OsStr::from_bytes(words[at + 1]))
    }

    #[test]
    fn an_interrupted_backup_restore_is_told_to_restore_the_same_snapshot_from_the_same_folder_again() {
        let (root, folder, snapshot, dest) = a_snapshot_in_a_folder_with_a_blocked_member("restore-names-its-source", "the backup's folder");
        let password = "correct horse battery";
        let (why, said) = interrupted_after_one_member(&dest, &|| restore_backup_snapshot_with_checks(&folder, &snapshot, password, &dest, &crate::storage::Layout::at(&dest).pid(), &|| {}, &|| blocked_before_its_late_member(&dest)).map(drop));
        let finishing = format!("resolute backup restore {snapshot}");
        assert!(said.contains(&finishing) && !said.contains("resolute import"), "the data root's marker tells a backup restore to finish with another command: {said}");
        assert!(why.contains(&finishing) && !why.contains("--force"), "the interrupted backup restore names a command that does not finish it: {why}");
        assert_eq!(the_folder_the_shell_reads_from(&said), folder, "the data root's marker does not name the folder the restore came from: {said}");
        assert_eq!(the_folder_the_shell_reads_from(&why), folder, "the interrupted backup restore does not name the folder it came from: {why}");
        restore_backup_snapshot(&the_folder_the_shell_reads_from(&said), &snapshot, password, &dest).expect("running the named backup restore again did not finish it");
        let finished = !dest.join(crate::storage::archive::INCOMPLETE_RESTORE).exists() && dest.join("z-blocked/late.txt").is_file();
        std::fs::remove_dir_all(root).unwrap();
        assert!(finished, "the backup restore the marker named left the restore unfinished");
    }

    #[test]
    fn a_backup_restore_finished_from_the_same_folder_by_another_path_takes_up_where_it_stopped() {
        let (root, folder, snapshot, dest) = a_snapshot_in_a_folder_with_a_blocked_member("restore-from-another-path", "backups");
        let password = "correct horse battery";
        interrupted_after_one_member(&dest, &|| restore_backup_snapshot_with_checks(&folder, &snapshot, password, &dest, &crate::storage::Layout::at(&dest).pid(), &|| {}, &|| blocked_before_its_late_member(&dest)).map(drop));
        let mounted_elsewhere = root.join("the same backups");
        std::os::unix::fs::symlink(&folder, &mounted_elsewhere).unwrap();
        let finished = restore_backup_snapshot(&mounted_elsewhere, &snapshot, password, &dest);
        let marker_gone = !dest.join(crate::storage::archive::INCOMPLETE_RESTORE).exists() && dest.join("z-blocked/late.txt").is_file();
        std::fs::remove_dir_all(root).unwrap();
        assert!(finished.is_ok() && marker_gone, "a restore of the same snapshot from the same folder reached by another path was refused: {finished:?}");
    }

    #[test]
    fn a_marker_names_only_a_folder_it_wrote_itself() {
        let root = crate::storage::scratch::root().join(format!("marker-folder-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let marker = root.join(crate::storage::archive::INCOMPLETE_RESTORE);
        let read_back = |source: &str| {
            std::fs::write(&marker, format!("Restore incomplete.\nSource: backup restore 0011-ab{source}\nArchive contents: 00\n")).unwrap();
            crate::storage::archive::how_to_finish_the_restore_recorded_at(&marker)
        };
        let written = read_back(r" --folder '/media/a b/it'\''s'");
        let tampered = read_back(r" --folder '/media/usb'; rm -rf ~ ''");
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(the_folder_the_shell_reads_from(&written), PathBuf::from("/media/a b/it's"), "a folder the marker recorded is not named back as one word: {written}");
        assert!(tampered.contains("`resolute backup restore 0011-ab` again") && !tampered.contains("rm -rf"), "a marker's Source line that is not a quoted folder reached the remedy: {tampered}");
    }

    #[test]
    fn an_interrupted_import_is_still_told_to_import_the_same_archive_with_force() {
        let root = crate::storage::scratch::root().join(format!("import-names-its-source-{}", crate::session::live::new_id()));
        let dest = root.join("restored");
        let entries = ["kept.txt", "z-blocked/late.txt"].map(|path| crate::storage::archive::Entry { path: PathBuf::from(path), is_dir: false, mode: 0o600, data: path.as_bytes().to_vec(), link: None });
        let (why, said) = interrupted_after_one_member(&dest, &|| { blocked_before_its_late_member(&dest); crate::storage::archive::restore(&entries, &dest).map(drop).map_err(|why| why.to_string()) });
        std::fs::remove_dir_all(root).unwrap();
        assert!(said.contains("resolute import <the same archive> --force") && !said.contains("backup restore"), "the marker of an interrupted import does not name import: {said}");
        assert!(why.contains("--force"), "the interrupted import does not name --force: {why}");
    }

    fn a_snapshot_with_a_blocked_folder(name: &str) -> (PathBuf, PathBuf, String, PathBuf) {
        a_snapshot_in_a_folder_with_a_blocked_member(name, "backups")
    }

    fn a_snapshot_in_a_folder_with_a_blocked_member(name: &str, folder: &str) -> (PathBuf, PathBuf, String, PathBuf) {
        let root = crate::storage::scratch::root().join(format!("{name}-{}", crate::session::live::new_id()));
        let home = root.join("home"); let folder = root.join(folder); let dest = root.join("restored");
        std::fs::create_dir_all(home.join("z-blocked")).unwrap();
        let password = "correct horse battery";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        initialize_backup_folder(&home, &folder, password, "this machine").unwrap();
        std::fs::write(home.join("kept.txt"), "original bytes").unwrap();
        std::fs::write(home.join("z-blocked/late.txt"), "late bytes").unwrap();
        let plan = BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 3, folder: folder.clone(), max_size: None };
        let snapshot = create_backup_snapshot(&home, &plan, 1_800_000_000, u64::MAX).unwrap().snapshot.unwrap();
        (root, folder, snapshot, dest)
    }

    fn a_destination_that_only_listed_its_projects(dest: &Path) {
        std::fs::create_dir_all(dest).unwrap();
        crate::projects::identity::notes_from_giving_ids(dest).unwrap();
        assert!(dest.join("projects.json").exists(), "the control failed: the destination holds no list of projects, so the set-aside is not measured");
    }

    #[test]
    fn a_restore_that_fails_after_it_began_writing_keeps_the_set_aside_list_and_the_retry_starts_from_the_snapshot() {
        let (root, folder, snapshot, dest) = a_snapshot_with_a_blocked_folder("backup-bookkeeping-late-failure");
        a_destination_that_only_listed_its_projects(&dest);
        let failed = restore_backup_snapshot_with_checks(&folder, &snapshot, "correct horse battery", &dest, &crate::storage::Layout::at(&dest).pid(), &|| {}, &|| {
            std::fs::create_dir_all(dest.join("z-blocked")).unwrap();
            std::fs::set_permissions(dest.join("z-blocked"), std::fs::Permissions::from_mode(0o500)).unwrap();
        });
        std::fs::set_permissions(dest.join("z-blocked"), std::fs::Permissions::from_mode(0o700)).unwrap();
        let aside = dest.join(crate::projects::identity::BOOKKEEPING_ASIDE);
        let why = failed.expect_err("the late write fault did not fire");
        assert!(why.contains("partial") && why.contains(&aside.display().to_string()), "the failure does not say the set-aside list is kept, and where: {why}");
        assert!(!dest.join("projects.json").exists() && !dest.join("projects.ids").exists(), "a restore that began writing put the empty list back, so the retry would keep it");
        assert!(aside.join("projects.json").exists(), "the set-aside list is not kept where the error says");
        restore_backup_snapshot(&folder, &snapshot, "correct horse battery", &dest).expect("the same snapshot must finish after the fault is removed");
        let restored = (dest.join("projects.json").exists(), dest.join("projects.ids").exists(), aside.exists(), std::fs::read_to_string(dest.join("z-blocked/late.txt")).ok());
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(restored, (false, false, false, Some("late bytes".to_string())), "the finished retry left the empty list or its set-aside folder in the restored data root");
    }

    #[test]
    fn a_restore_takes_the_coordinator_claim_journal_as_bookkeeping() {
        let (root, folder, snapshot, dest) = a_snapshot_with_a_blocked_folder("backup-coordinator-bookkeeping");
        a_destination_that_only_listed_its_projects(&dest);
        let start_lock = crate::daemon::pidfile::start_lock_path(&crate::storage::Layout::at(&dest).pid());
        let journal = dest.join("coordinator-project-claims.json");
        for file in [&journal, &crate::storage::lock::lock_file_of(&journal).unwrap()] {
            if file.exists() { std::fs::remove_file(file).unwrap(); }
        }
        assert!(crate::projects::identity::holds_only_bookkeeping(&dest, &start_lock), "the list-only control was not bookkeeping");
        let bytes = br#"{"version":1,"owners":{}}"#;
        std::fs::write(&journal, bytes).unwrap();
        let lock = crate::storage::lock::exclusive(&journal);
        assert!(lock.was_taken(), "the journal lock control failed");
        drop(lock);
        let restored = restore_backup_snapshot(&folder, &snapshot, "correct horse battery", &dest);
        assert!(restored.is_ok(), "coordinator bookkeeping blocked restore: {restored:?}");
        assert!(!journal.exists(), "restore retained the destination's old coordinator ownership journal");
        assert!(!dest.join(crate::projects::identity::BOOKKEEPING_ASIDE).exists());
        assert_eq!(std::fs::read_to_string(dest.join("kept.txt")).unwrap(), "original bytes");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_coordinator_claim_journal_is_set_aside_and_its_lock_is_not_written_data() {
        let dest = crate::storage::scratch::root().join(format!("backup-coordinator-lock-{}", crate::session::live::new_id()));
        a_destination_that_only_listed_its_projects(&dest);
        let start_lock = crate::daemon::pidfile::start_lock_path(&crate::storage::Layout::at(&dest).pid());
        let journal = dest.join("coordinator-project-claims.json");
        let bytes = br#"{"version":1,"owners":{}}"#;
        std::fs::write(&journal, bytes).unwrap();
        let lock = crate::storage::lock::exclusive(&journal);
        assert!(lock.was_taken());
        drop(lock);
        let set = crate::projects::identity::only_bookkeeping_set_aside(&dest, &start_lock).expect("coordinator journal was not bookkeeping").unwrap();
        assert!(!journal.exists(), "coordinator journal was not set aside with the list");
        assert_eq!(std::fs::read(set.aside_folder().join("coordinator-project-claims.json")).unwrap(), bytes);
        assert!(!crate::projects::identity::holds_more_than_the_set_aside(&dest, &start_lock), "coordinator journal lock counted as written data");
        std::fs::write(dest.join("written"), "payload").unwrap();
        assert!(crate::projects::identity::holds_more_than_the_set_aside(&dest, &start_lock), "the written-data control was not observed");
        drop(set);
        assert_eq!(std::fs::read(&journal).unwrap(), bytes, "withdrawing restore did not restore the journal");
        assert!(dest.join("projects.json").exists());
        std::fs::remove_dir_all(dest).unwrap();
    }

    #[test]
    fn a_root_whose_list_is_set_aside_holds_nothing_written_beyond_it_until_something_is() {
        let dest = crate::storage::scratch::root().join(format!("backup-bookkeeping-nothing-written-{}", crate::session::live::new_id()));
        a_destination_that_only_listed_its_projects(&dest);
        let start_lock = crate::daemon::pidfile::start_lock_path(&crate::storage::Layout::at(&dest).pid());
        let set = crate::projects::identity::only_bookkeeping_set_aside(&dest, &start_lock).expect("the control failed: a root holding only its list was not taken as bookkeeping").expect("the list could not be set aside");
        let before = crate::projects::identity::holds_more_than_the_set_aside(&dest, &start_lock);
        std::fs::write(dest.join("kept.txt"), "a file the import wrote").unwrap();
        let after = crate::projects::identity::holds_more_than_the_set_aside(&dest, &start_lock);
        drop(set);
        std::fs::remove_dir_all(&dest).unwrap();
        assert!(!before, "a root holding only its set-aside list and that list's own lock file is said to hold something an import wrote");
        assert!(after, "the control failed: a file written beside the set-aside list is not seen");
    }

    #[test]
    fn the_folder_a_restore_sets_a_list_aside_in_stays_on_this_machine() {
        let aside = Path::new(crate::projects::identity::BOOKKEEPING_ASIDE);
        assert!(stays_on_this_machine(&aside.join("projects.json")) && stays_on_this_machine(aside), "a restore's set-aside folder would be carried into a backup or an archive");
        assert!(!stays_on_this_machine(Path::new("projects.json")), "the control failed: the list of projects itself is kept out of a backup");
    }

    #[test]
    fn a_classifier_cache_stays_on_this_machine() {
        let layout = crate::storage::Layout::at("/data-root");
        let cache = layout.classifier_cache("/srv/work/beta");
        let relative = cache.strip_prefix("/data-root").unwrap();
        assert!(!stays_on_this_machine(Path::new("config.toml")), "the control failed: the configuration itself is kept out of a backup");
        assert!(stays_on_this_machine(relative), "{} holds verdicts this machine's model gave, and an archive carries them to a machine that replays them unasked", relative.display());
    }

    #[test]
    fn a_restore_withdrawn_before_it_writes_puts_the_list_of_projects_back() {
        let (root, folder, snapshot, dest) = a_snapshot_with_a_blocked_folder("backup-bookkeeping-withdrawn");
        a_destination_that_only_listed_its_projects(&dest);
        let failed = restore_backup_snapshot_with_checks(&folder, &snapshot, "correct horse battery", &dest, &crate::storage::Layout::at(&dest).pid(), &|| {}, &|| {
            std::fs::create_dir_all(dest.join(crate::storage::archive::INCOMPLETE_RESTORE).join("held")).unwrap();
        });
        let back = (dest.join("projects.json").exists(), dest.join(crate::projects::identity::BOOKKEEPING_ASIDE).exists(), dest.join("kept.txt").exists());
        std::fs::remove_dir_all(&root).unwrap();
        let why = failed.expect_err("the marker could not be written, yet the restore went on");
        assert!(!why.contains("is kept at"), "a restore that wrote nothing says its list is kept aside: {why}");
        assert_eq!(back, (true, false, false), "a restore withdrawn before its first write did not put the list of projects back, or wrote");
    }

    #[test]
    fn a_backup_keeps_the_free_disk_reserve_of_the_data_disk_and_not_of_another_drive() {
        if crate::sandbox::disk::free_bytes(&crate::storage::scratch::root()).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR {
            crate::enforcement::stood_down("a_backup_keeps_the_free_disk_reserve_of_the_data_disk_and_not_of_another_drive", Some("the scratch filesystem has fewer than 11.5 GiB free; the operator must free space before measuring"), "crates/resolute/ops/verify-sandbox-in-container.sh on a filesystem with at least 11.5 GiB free");
            return;
        }
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }
        let mib: u64 = 1024 * 1024;
        let reserve = 4096 * mib;
        let destination_free = 2048 * mib;
        for (shares_the_data_disk, length, data_disk_at_start) in [(false, 2 * mib, reserve + 3 * mib / 2), (true, 2 * mib, reserve + 3 * mib / 2), (true, 512 * 1024, reserve + 3 * mib / 2), (false, 2 * mib, reserve - mib), (true, 512 * 1024, reserve - mib)] {
            let (root, folder, _, _) = a_data_root_with_a_snapshot("backup-injected-reserve");
            let _scratch = Scratch(root.clone());
            let home = root.join("home");
            let mut state = 0x8b7a_6c5d_4e3f_2101u64;
            let bytes = (0..length).map(|_| { state ^= state << 13; state ^= state >> 7; state ^= state << 17; state as u8 }).collect::<Vec<_>>();
            std::fs::write(home.join("bulk.bin"), bytes).unwrap();
            let chunks = || std::fs::read_dir(folder.join("chunks")).unwrap().map(|entry| entry.unwrap().file_name()).collect::<BTreeSet<_>>();
            let chunks_before = chunks();
            let snapshots_before = list_backup_snapshots(&folder).unwrap();
            let (measured_home, measured_folder, written_before) = (home.clone(), folder.clone(), crate::sandbox::disk::bytes_under(&folder));
            let free = crate::sandbox::disk::free_space_for_this_thread(move |path| {
                let written = crate::sandbox::disk::bytes_under(&measured_folder).saturating_sub(written_before);
                let data_disk = match shares_the_data_disk {
                    true => data_disk_at_start.saturating_sub(written),
                    false => data_disk_at_start,
                };
                if path.starts_with(&measured_home) { Some(data_disk) }
                else if path.starts_with(&measured_folder) { Some(if shares_the_data_disk { data_disk } else { destination_free }) }
                else { None }
            });
            let held = crate::config::held::hold_for_this_session(&home, crate::config::from_str_for_test(&format!("[limits]\nfree_disk_reserve_mb={}\nfree_disk_reserve_inodes=0\n", reserve / mib)));
            let result = create_backup_snapshot(&home, &the_plan_for(&folder), 1_800_000_100 + length as i64, if shares_the_data_disk { u64::MAX } else { destination_free });
            drop(held);
            drop(free);
            eprintln!("backup of {length} bytes, sharing the data disk {shares_the_data_disk}: reserve={reserve}, data disk free at start={data_disk_at_start}, result={:?}", result.as_ref().map(|made| made.snapshot.is_some()));
            if shares_the_data_disk && (length == 2 * mib || data_disk_at_start < reserve) {
                let why = match result {
                    Err(why) => why,
                    Ok(made) => panic!("a {length}-byte backup on the data disk spent its free-disk reserve, the disk at {data_disk_at_start} bytes free against {reserve} reserved: snapshot {:?}", made.snapshot),
                };
                assert!(why.contains("Disk reserve") && why.contains("limits.free_disk_reserve_mb") && why.contains("operator"), "the refusal does not name the reserve and who can change it: {why}");
                assert!(why.contains(&home.display().to_string()) && !why.contains("/proc/"), "the refusal does not name the data root whose disk it keeps room on: {why}");
                assert!(why.contains("before chunk"), "the backup was refused only at its manifest, after its chunks had already taken the reserve: {why}");
                assert!(why.contains("below its free-disk reserve"), "the refusal does not say the data disk is below its reserve: {why}");
                assert_eq!(list_backup_snapshots(&folder).unwrap(), snapshots_before, "a reserve-refused backup published a snapshot");
                assert_eq!(chunks(), chunks_before, "chunks a reserve-refused backup wrote were left on the drive");
            } else {
                let saved = result.as_ref().is_ok_and(|made| made.snapshot.is_some());
                assert!(saved, "a backup that takes nothing from the data disk's reserve was not saved (sharing the data disk {shares_the_data_disk}, {length} bytes, data disk at {data_disk_at_start} against the reserve {reserve}, destination free {destination_free} when not shared): {result:?}");
                assert_eq!(list_backup_snapshots(&folder).unwrap().len(), snapshots_before.len() + 1);
            }
            assert!(!folder.join(CHUNKS_THIS_RUN_WROTE).exists(), "the run journal outlived the backup");
        }
    }

    #[test]
    #[ignore = "measures the real scratch filesystem; run alone on a quiet host or in the container"]
    fn a_backup_keeps_the_free_disk_reserve_and_takes_back_what_it_wrote() {
        if crate::sandbox::disk::free_bytes(&crate::storage::scratch::root()).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR {
            crate::enforcement::stood_down("a_backup_keeps_the_free_disk_reserve_and_takes_back_what_it_wrote", Some("the scratch filesystem has fewer than 11.5 GiB free; the operator must free space before measuring"), "crates/resolute/ops/verify-sandbox-in-container.sh on a filesystem with at least 11.5 GiB free");
            return;
        }
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }
        let measured = std::time::Instant::now();
        let mib = 1024 * 1024;
        let (root, folder, _, _) = a_data_root_with_a_snapshot("backup-disk-reserve");
        let _scratch = Scratch(root.clone());
        let home = root.join("home");
        let chunks = || std::fs::read_dir(folder.join("chunks")).unwrap().map(|entry| entry.unwrap().file_name()).collect::<BTreeSet<_>>();
        let chunks_before = chunks();
        let snapshots_before = list_backup_snapshots(&folder).unwrap();
        for length in [2 * mib, 512 * 1024] {
            let mut state = 0x8b7a_6c5d_4e3f_2101u64;
            let bytes = (0..length).map(|_| { state ^= state << 13; state ^= state >> 7; state ^= state << 17; state as u8 }).collect::<Vec<_>>();
            std::fs::write(home.join("bulk.bin"), bytes).unwrap();
            let free = crate::sandbox::disk::free_bytes(&root).unwrap();
            if free < crate::sandbox::disk::TEST_WRITE_FLOOR {
                crate::enforcement::stood_down("a_backup_keeps_the_free_disk_reserve_and_takes_back_what_it_wrote", Some("the scratch filesystem has fewer than 11.5 GiB free"), "cargo test --lib free_disk_reserve -- --nocapture --test-threads=1 on a scratch filesystem with at least 11.5 GiB free");
                return;
            }
            let reserve_mb = free / mib as u64 - 1;
            let reserve = reserve_mb * mib as u64;
            let held = crate::config::held::hold_for_this_session(&home, crate::config::from_str_for_test(&format!("[limits]\nfree_disk_reserve_mb={reserve_mb}\nfree_disk_reserve_inodes=0\n")));
            let result = create_backup_snapshot(&home, &the_plan_for(&folder), 1_800_000_100 + length as i64, u64::MAX);
            let after = crate::sandbox::disk::free_bytes(&root).unwrap();
            eprintln!("backup of {length} bytes: initial free={free}, reserve={reserve}, headroom={}, free after={after}, result={:?}", free - reserve, result.as_ref().map(|made| made.snapshot.is_some()));
            drop(held);
            if length == 512 * 1024 {
                assert!(result.as_ref().is_ok_and(|made| made.snapshot.is_some()), "the 512 KiB backup control did not save a snapshot: {result:?}");
                assert_eq!(list_backup_snapshots(&folder).unwrap().len(), snapshots_before.len() + 1);
            } else {
                let why = match result {
                    Err(why) => why,
                    Ok(made) => panic!("a two MiB backup spent the free-disk reserve: {free} bytes free before, {after} after, {reserve} reserved, snapshot {:?}", made.snapshot),
                };
                assert!(why.contains("Disk reserve") && why.contains("limits.free_disk_reserve_mb") && why.contains("operator"), "the refusal does not name the reserve and who can change it: {why}");
                assert!(why.contains(&home.display().to_string()) && !why.contains("/proc/"), "the refusal does not name the data root whose disk it keeps room on: {why}");
                assert!(why.contains("before chunk"), "the backup was refused only at its manifest, after its chunks had already taken the reserve: {why}");
                assert_eq!(list_backup_snapshots(&folder).unwrap(), snapshots_before, "a reserve-refused backup published a snapshot");
                assert_eq!(chunks(), chunks_before, "chunks a reserve-refused backup wrote were left on the drive");
            }
            assert!(!folder.join(CHUNKS_THIS_RUN_WROTE).exists(), "the run journal outlived the backup");
        }
        eprintln!("measured a two MiB backup refused at the reserve with nothing left behind, and a 512 KiB control saved, in {:?}", measured.elapsed());
    }

    #[test]
    fn a_restore_keeps_the_free_disk_reserve_and_publishes_no_member_past_it() {
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }
        let mib: u64 = 1024 * 1024;
        let reserve = 4096 * mib;
        for length in [2 * mib, 512 * 1024] {
            let root = crate::storage::scratch::root().join(format!("restore-disk-reserve-{}", crate::session::live::new_id()));
            let home = root.join("home");
            let folder = root.join("backups");
            std::fs::create_dir_all(&home).unwrap();
            let _scratch = Scratch(root.clone());
            let password = "correct horse battery";
            crate::daemon::credentials::set_the_password(&home, password).unwrap();
            initialize_backup_folder(&home, &folder, password, "this machine").unwrap();
            let mut state = 0x8b7a_6c5d_4e3f_2101u64;
            let bytes = (0..length).map(|_| { state ^= state << 13; state ^= state >> 7; state ^= state << 17; state as u8 }).collect::<Vec<_>>();
            std::fs::write(home.join("bulk.bin"), bytes).unwrap();
            let snapshot = create_backup_snapshot(&home, &the_plan_for(&folder), 1_800_000_000, u64::MAX).unwrap().snapshot.unwrap();
            let dest = root.join("restored");
            let measured_dest = dest.clone();
            let free = crate::sandbox::disk::free_space_for_this_thread(move |path| path.starts_with(&measured_dest).then(|| (reserve + 3 * mib / 2).saturating_sub(crate::sandbox::disk::bytes_under(&measured_dest))));
            let held = crate::config::held::hold_for_this_session(&dest, crate::config::from_str_for_test(&format!("[limits]\nfree_disk_reserve_mb={}\nfree_disk_reserve_inodes=0\n", reserve / mib)));
            let result = restore_backup_snapshot(&folder, &snapshot, password, &dest);
            drop(held);
            drop(free);
            let written = std::fs::metadata(dest.join("bulk.bin")).map(|meta| meta.len()).ok();
            eprintln!("restore of {length} bytes: result={:?}, restored={written:?}", result.as_ref().map(|_| ()));
            if length == 512 * 1024 {
                assert!(result.is_ok(), "the 512 KiB restore control failed: {result:?}");
                assert_eq!(written, Some(length), "the 512 KiB restore control did not restore its member whole");
            } else {
                let why = match result {
                    Err(why) => why,
                    Ok(_) => panic!("a two MiB restore spent the free-disk reserve with 1.5 MiB above it: {written:?} bytes restored"),
                };
                assert!(why.contains("Disk reserve") && why.contains("limits.free_disk_reserve_mb") && why.contains("operator"), "the refusal does not name the reserve and who can change it: {why}");
                assert!(why.contains(&format!("Disk reserve at {}", dest.display())), "the refusal does not name the disk it restores onto: {why}");
                assert!(written.is_none(), "a reserve-refused restore published the member it was refused for");
            }
        }
    }

    #[test]
    fn a_backup_whose_configuration_cannot_be_read_is_refused_whether_or_not_one_is_held() {
        for held in [false, true] {
            let (root, folder, _, _) = a_data_root_with_a_snapshot("backup-unread-configuration");
            let home = root.join("home");
            let snapshots_before = list_backup_snapshots(&folder).unwrap();
            std::fs::write(crate::storage::Layout::at(&home).config(), "[limits\n").unwrap();
            let control = crate::config::load_for_the_daemon(&home).is_err();
            let holding = held.then(|| crate::config::held::hold_for_this_session(&home, crate::config::from_str_for_test("")));
            let result = create_backup_snapshot(&home, &the_plan_for(&folder), 1_800_000_200, u64::MAX).map(|made| made.snapshot);
            drop(holding);
            let snapshots_after = list_backup_snapshots(&folder).unwrap();
            std::fs::remove_dir_all(&root).unwrap();
            assert!(control, "the control failed: the damaged configuration still loads, so this measures nothing");
            let why = result.expect_err("a backup ran on a configuration that cannot say which files are private");
            assert!(why.contains("configuration cannot be read") && why.contains("private") && why.contains("redact") && why.contains("resolute config check"), "a backup refused over its configuration (a configuration held: {held}) does not say what the configuration decides and how to repair it: {why}");
            assert_eq!(snapshots_after, snapshots_before, "a backup refused over its configuration published a snapshot");
        }
    }

    fn a_data_root_with_a_snapshot(name: &str) -> (PathBuf, PathBuf, String, PathBuf) {
        let root = crate::storage::scratch::root().join(format!("{name}-{}", crate::session::live::new_id()));
        let home = root.join("home"); let folder = root.join("backups");
        std::fs::create_dir_all(&home).unwrap();
        let password = "correct horse battery";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        initialize_backup_folder(&home, &folder, password, "this machine").unwrap();
        std::fs::write(home.join("kept.txt"), "original bytes").unwrap();
        let plan = BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 3, folder: folder.clone(), max_size: None };
        let snapshot = create_backup_snapshot(&home, &plan, 1_800_000_000, u64::MAX).unwrap().snapshot.unwrap();
        (root.clone(), folder, snapshot, root.join("restored"))
    }

    #[test]
    fn no_daemon_starts_on_the_data_root_while_a_backup_restores_into_it() {
        let (root, folder, snapshot, dest) = a_data_root_with_a_snapshot("backup-restore-holds-the-start");
        std::fs::create_dir_all(&dest).unwrap();
        let pid = crate::storage::Layout::at(&dest).pid();
        let during = std::cell::RefCell::new(None);
        let restored = restore_backup_snapshot_with_checks(&folder, &snapshot, "correct horse battery", &dest, &pid, &|| {}, &|| {
            *during.borrow_mut() = Some(crate::daemon::pidfile::StartLock::try_claim_the_start(&pid).map(|lock| lock.is_some()));
        });
        let kept = std::fs::read_to_string(dest.join("kept.txt"));
        std::fs::remove_dir_all(root).unwrap();
        assert!(restored.is_ok() && kept.as_deref().is_ok_and(|kept| kept == "original bytes"), "the control failed: the restore did not finish: {restored:?}");
        assert_eq!(during.into_inner(), Some(Ok(false)), "a daemon could start on the data root while a backup restored into it");
    }

    #[test]
    fn a_restore_while_a_daemon_is_starting_on_the_data_root_is_refused_and_writes_nothing() {
        let (root, folder, snapshot, dest) = a_data_root_with_a_snapshot("backup-restore-beside-a-start");
        std::fs::create_dir_all(&dest).unwrap();
        let starting = crate::daemon::pidfile::StartLock::try_claim_the_start(&crate::storage::Layout::at(&dest).pid()).unwrap();
        let refused = restore_backup_snapshot(&folder, &snapshot, "correct horse battery", &dest);
        let written = dest.join("kept.txt").exists();
        drop(starting);
        let pid = crate::storage::Layout::at(&dest).pid();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while crate::daemon::pidfile::StartLock::try_claim_the_start(&pid).unwrap().is_none() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let after = restore_backup_snapshot(&folder, &snapshot, "correct horse battery", &dest);
        std::fs::remove_dir_all(root).unwrap();
        assert!(
            refused.as_ref().is_err_and(|why| why.contains("running or starting") && why.contains("Nothing was restored")) && !written,
            "a restore went ahead while a daemon was starting on the data root: {refused:?}, wrote kept.txt: {written}"
        );
        assert!(after.is_ok(), "the control failed: the restore did not finish once the start was over: {after:?}");
    }

    #[test]
    fn a_data_root_holding_only_a_stopped_daemons_start_lock_is_restored_into() {
        let (root, folder, snapshot, dest) = a_data_root_with_a_snapshot("backup-restore-past-a-start-lock");
        std::fs::create_dir_all(&dest).unwrap();
        let pid = crate::storage::Layout::at(&dest).pid();
        drop(crate::daemon::pidfile::StartLock::try_claim_the_start(&pid).unwrap());
        let left = crate::daemon::pidfile::start_lock_path(&pid).is_file();
        let restored = restore_backup_snapshot(&folder, &snapshot, "correct horse battery", &dest);
        let occupied = root.join("occupied");
        std::fs::create_dir_all(&occupied).unwrap();
        std::fs::write(occupied.join("notes.md"), "someone's notes").unwrap();
        let other = restore_backup_snapshot(&folder, &snapshot, "correct horse battery", &occupied);
        std::fs::remove_dir_all(root).unwrap();
        assert!(left, "the control failed: the stopped daemon left no start lock");
        assert!(other.as_ref().is_err_and(|why| why.contains("empty destination")), "the control failed: a data root holding other files was restored into: {other:?}");
        assert!(restored.is_ok(), "a data root whose only entry is the start lock a stopped daemon left was refused as not empty: {restored:?}");
    }

    #[test]
    fn a_restore_beside_a_waiting_systemd_socket_names_the_socket_to_stop() {
        let root = crate::storage::scratch::root().join(format!("backup-restore-waiting-socket-{}", crate::session::live::new_id()));
        let dest = root.join("restored");
        let pid = crate::storage::Layout::at(&dest).pid();
        let refused = refuse_a_restore_beside_a_daemon(&pid, &dest, Some("resolute"));
        let alone = refuse_a_restore_beside_a_daemon(&pid, &dest, None);
        assert!(alone.is_ok(), "the control failed: a data root with no daemon and no waiting socket was refused: {alone:?}");
        assert!(
            refused.as_ref().is_err_and(|why| why.contains("systemctl --user stop resolute.socket resolute.service") && why.contains("Nothing was restored")),
            "a restore beside a systemd socket that starts a daemon on the next connection was not refused with the socket's stop line: {refused:?}"
        );
    }

    fn a_run_cut_after_writing(home: &Path, folder: &Path, data: &[u8]) -> PathBuf {
        use crate::cli::backup_cmd::BackupSink;
        let master = backup_machine_master(home).unwrap();
        let directory = backup_selected_directory(folder).unwrap();
        let held = backup_held_path(&directory);
        let chunks_directory = backup_area(&held, "chunks").unwrap();
        let chunks_path = backup_held_path(&chunks_directory);
        let mut sink = SnapshotSink { home, data_disk: home, data_disk_free_at_start: None, below_the_reserve: "the data root's disk is below its free-disk reserve", master: &master, chunks_path: &chunks_path, journal: held.join(CHUNKS_THIS_RUN_WROTE), max_size: None, free: u64::MAX, members: Vec::new(), required: std::collections::BTreeMap::new(), fresh: Vec::new(), new_bytes: 0, minimum: 0, any_data: false, current: None, skipped: None, links_left_out: Vec::new(), stores_left_out: Vec::new() };
        sink.member_begins(&crate::cli::backup_cmd::BackupMember { path: PathBuf::from("late.txt"), mode: 0o600, is_dir: false, link: None }).unwrap();
        sink.member_bytes(data).unwrap();
        folder.join("chunks").join(backup_chunk_name(&master, data))
    }

    fn the_plan_for(folder: &Path) -> BackupPlan {
        BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 3, folder: folder.to_path_buf(), max_size: None }
    }

    #[test]
    fn the_chunks_a_cut_backup_left_are_taken_back_by_the_next_run_even_when_it_is_skipped() {
        let (root, folder, _, _) = a_data_root_with_a_snapshot("backup-cut-run-skipped");
        let home = root.join("home");
        let left = a_run_cut_after_writing(&home, &folder, b"bytes only the stopped run saw");
        let was_left = left.is_file();
        let next = create_backup_snapshot(&home, &the_plan_for(&folder), 1_800_000_100, 0);
        let still_there = left.is_file();
        std::fs::remove_dir_all(root).unwrap();
        assert!(was_left, "the control failed: the stopped run wrote no chunk");
        assert!(!still_there, "a chunk a stopped backup wrote is still on the backup drive after the next run: {next:?}");
        assert!(
            next.as_ref().is_ok_and(|result| result.notice.as_deref().is_some_and(|notice| notice.contains("taken back") && notice.contains("1 chunk"))),
            "the next run does not say it took back what the stopped backup left: {next:?}"
        );
    }

    #[test]
    fn the_chunks_a_cut_backup_left_are_named_in_the_notice_of_the_next_saved_run() {
        let (root, folder, _, _) = a_data_root_with_a_snapshot("backup-cut-run-saved");
        let home = root.join("home");
        let left = a_run_cut_after_writing(&home, &folder, b"bytes only the stopped run saw");
        let next = create_backup_snapshot(&home, &the_plan_for(&folder), 1_800_000_100, u64::MAX);
        let still_there = left.is_file();
        let journal_left = folder.join(CHUNKS_THIS_RUN_WROTE).exists();
        std::fs::remove_dir_all(root).unwrap();
        assert!(next.as_ref().is_ok_and(|result| result.snapshot.is_some()), "the control failed: the next run saved nothing: {next:?}");
        assert!(!still_there && !journal_left, "the stopped run's chunk or its list is still on the drive: {still_there} {journal_left}");
        assert!(
            next.as_ref().is_ok_and(|result| result.notice.as_deref().is_some_and(|notice| notice.contains("taken back"))),
            "the chunks a stopped backup left were removed without a word: {next:?}"
        );
    }

    #[test]
    fn control_a_listed_chunk_a_snapshot_uses_is_kept_and_a_clean_run_says_nothing_of_a_stopped_one() {
        let (root, folder, snapshot, dest) = a_data_root_with_a_snapshot("backup-cut-run-kept");
        let home = root.join("home");
        std::fs::create_dir_all(&dest).unwrap();
        let used: Vec<String> = std::fs::read_dir(folder.join("chunks")).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        let clean = create_backup_snapshot(&home, &the_plan_for(&folder), 1_800_000_050, u64::MAX);
        let clean_left_a_list = folder.join(CHUNKS_THIS_RUN_WROTE).exists();
        std::fs::write(folder.join(CHUNKS_THIS_RUN_WROTE), format!("{}\n", used.join("\n"))).unwrap();
        let next = create_backup_snapshot(&home, &the_plan_for(&folder), 1_800_000_100, u64::MAX);
        let restored = restore_backup_snapshot(&folder, &snapshot, "correct horse battery", &dest);
        let kept = std::fs::read_to_string(dest.join("kept.txt"));
        std::fs::remove_dir_all(root).unwrap();
        assert!(!used.is_empty(), "the control failed: the snapshot used no chunk");
        assert!(clean.as_ref().is_ok_and(|result| result.snapshot.is_some() && result.notice.as_deref().is_none_or(|notice| !notice.contains("taken back"))), "a clean run spoke of a stopped one: {clean:?}");
        assert!(!clean_left_a_list, "a run that finished left its list of fresh chunks behind");
        assert!(next.as_ref().is_ok_and(|result| result.notice.as_deref().is_none_or(|notice| !notice.contains("taken back"))), "chunks a snapshot uses were counted as taken back: {next:?}");
        assert!(restored.is_ok() && kept.as_deref().is_ok_and(|kept| kept == "original bytes"), "a chunk a snapshot uses was taken back: {restored:?} {kept:?}");
    }

    #[test]
    fn a_backup_folder_this_account_cannot_write_is_named_with_its_repair() {
        let root = crate::storage::scratch::root().join(format!("backup-folder-unwritable-{}", crate::session::live::new_id()));
        let home = root.join("home");
        let folder = root.join("drive");
        std::fs::create_dir_all(&home).unwrap();
        let password = "correct horse battery";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        initialize_backup_folder(&home, &folder, password, "this machine").unwrap();
        std::fs::write(home.join("kept.txt"), "bytes").unwrap();
        std::fs::remove_file(folder.join(BACKUP_SET_LOCK)).unwrap();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
        let plan = BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 3, folder: folder.clone(), max_size: None };
        let refused = create_backup_snapshot(&home, &plan, 1_800_000_000, u64::MAX).map(|made| made.snapshot);
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(
            refused.as_ref().is_err_and(|why| why.contains(&folder.display().to_string()) && why.contains("write access")),
            "a backup folder this account cannot write fails with no folder and no repair: {refused:?}"
        );
    }

    #[test]
    fn a_read_only_backup_drive_says_how_it_came_to_be_read_only() {
        let said = backup_folder_refused(Path::new("/media/drive/resolute"), &std::io::Error::from(std::io::ErrorKind::ReadOnlyFilesystem));
        assert!(said.contains("/media/drive/resolute") && said.contains("read-only") && said.contains("eject it safely"), "{said}");
    }

    #[test]
    fn a_backup_folder_path_held_by_a_file_is_named_with_what_to_do() {
        let root = crate::storage::scratch::root().join(format!("backup-folder-in-the-way-{}", crate::session::live::new_id()));
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let password = "correct horse battery";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        std::fs::write(root.join("drive"), "x").unwrap();
        let refused = initialize_backup_folder(&home, &root.join("drive").join("resolute"), password, "this machine");
        std::fs::remove_dir_all(&root).unwrap();
        assert!(
            refused.as_ref().is_err_and(|why| why.contains("drive") && why.contains("move it aside")),
            "enabling backups into a path a file blocks says only the operating system's words: {refused:?}"
        );
    }

    #[test]
    fn a_restore_resumed_into_a_data_root_a_live_daemon_holds_is_refused() {
        let root = crate::storage::scratch::root().join(format!("backup-live-daemon-{}", crate::session::live::new_id()));
        let home = root.join("home"); let folder = root.join("backups"); let dest = root.join("restored");
        std::fs::create_dir_all(home.join("z-blocked")).unwrap();
        let password = "correct horse battery";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        initialize_backup_folder(&home, &folder, password, "this machine").unwrap();
        std::fs::write(home.join("kept.txt"), "original bytes").unwrap();
        std::fs::write(home.join("z-blocked/late.txt"), "late bytes").unwrap();
        let plan = BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 3, folder: folder.clone(), max_size: None };
        let snapshot = create_backup_snapshot(&home, &plan, 1_800_000_000, u64::MAX).unwrap().snapshot.unwrap();
        let failed = restore_backup_snapshot_with_checks(&folder, &snapshot, password, &dest, &crate::storage::Layout::at(&dest).pid(), &|| {}, &|| {
            std::fs::create_dir_all(dest.join("z-blocked")).unwrap();
            std::fs::set_permissions(dest.join("z-blocked"), std::fs::Permissions::from_mode(0o500)).unwrap();
        });
        std::fs::set_permissions(dest.join("z-blocked"), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(crate::storage::Layout::at(&dest).pid(), std::process::id().to_string()).unwrap();
        let resumed = restore_backup_snapshot(&folder, &snapshot, password, &dest);
        let late_restored = dest.join("z-blocked/late.txt").exists();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(failed.as_ref().is_err_and(|why| why.contains("partial")), "the control failed: the first restore did not stop part way: {failed:?}");
        let why = resumed.expect_err("a restore resumed into a data root whose pidfile names a live daemon");
        assert!(why.contains("running") && why.contains(&std::process::id().to_string()), "the refusal does not say a daemon is running: {why}");
        assert!(!late_restored, "the refused restore still wrote into the live daemon's data root");
    }

    #[test]
    fn a_chunk_that_fails_after_the_writes_began_is_reported_as_partial_not_as_nothing_restored() {
        let root = crate::storage::scratch::root().join(format!("backup-late-chunk-{}", std::process::id()));
        let home = root.join("home"); let folder = root.join("backups"); let dest = root.join("restored");
        std::fs::create_dir_all(&home).unwrap();
        let password = "correct horse battery";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        initialize_backup_folder(&home, &folder, password, "this machine").unwrap();
        std::fs::write(home.join("only.txt"), "bytes in a chunk that goes bad after the checks").unwrap();
        let plan = BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 3, folder: folder.clone(), max_size: None };
        let snapshot = create_backup_snapshot(&home, &plan, 1_800_000_000, u64::MAX).unwrap().snapshot.unwrap();
        let failed = restore_backup_snapshot_with_checks(&folder, &snapshot, password, &dest, &crate::storage::Layout::at(&dest).pid(), &|| {}, &|| {
            for chunk in std::fs::read_dir(folder.join("chunks")).unwrap().flatten() {
                let mut bytes = std::fs::read(chunk.path()).unwrap();
                let last = bytes.len() - 1;
                bytes[last] ^= 0xff;
                std::fs::write(chunk.path(), bytes).unwrap();
            }
        });
        let _ = std::fs::remove_dir_all(&root);
        let why = failed.expect_err("a chunk damaged after the checks was restored");
        assert!(why.contains("partial"), "the failure is not reported as partial: {why}");
        assert!(!why.contains("Nothing was restored"), "a restore that had begun writing says nothing was restored: {why}");
    }

    #[test]
    fn initializing_a_checked_backup_folder_keeps_that_folder() {
        let root = crate::storage::scratch::root().join(format!("backup-held-initialization-{}", crate::session::live::new_id()));
        let home = root.join("home");
        let folder = root.join("backups");
        let moved = root.join("chosen");
        let outside = root.join("outside");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let password = "correct horse battery";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        let initialized = initialize_backup_folder_checked(&home, &folder, password, "this machine", &|| {
            std::fs::rename(&folder, &moved).unwrap();
            std::os::unix::fs::symlink(&outside, &folder).unwrap();
        });
        let escaped = outside.join("master.key").exists();
        let kept = moved.join("master.key").exists();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(initialized.is_ok(), "{initialized:?}");
        assert!(!escaped, "initialization wrote through a replacement folder link");
        assert!(kept);
    }

    #[test]
    fn a_backup_being_made_shows_in_the_status_and_a_stopped_one_is_said() {
        let root = crate::storage::scratch::root().join(format!("backup-in-progress-{}", crate::session::live::new_id()));
        let home = root.join("home");
        let folder = root.join("backups");
        std::fs::create_dir_all(&home).unwrap();
        let password = "correct horse battery";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        initialize_backup_folder(&home, &folder, password, "this machine").unwrap();
        std::fs::write(home.join("kept.txt"), "chosen bytes").unwrap();
        std::fs::write(home.join("config.toml"), format!("[backup]\nenabled = true\ntime = \"03:15\"\ndays = [\"every\"]\nkeep = 2\nfolder = \"{}\"\n", folder.display())).unwrap();
        let config = crate::config::load_for_the_daemon(&home).unwrap();
        let plan = BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 2, folder: folder.clone(), max_size: None };
        let during = std::cell::RefCell::new(None);
        let made = create_backup_snapshot_checked(&home, &plan, 1_800_000_000, u64::MAX, &|| {
            *during.borrow_mut() = Some(crate::daemon::backups::operator_backup_status(&home, Some(&config)).unwrap());
        });
        let after = crate::daemon::backups::operator_backup_status(&home, Some(&config)).unwrap();
        std::fs::write(folder.join(".lock"), "1800000600").unwrap();
        let stopped = crate::daemon::backups::operator_backup_status(&home, Some(&config)).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(made.is_ok_and(|made| made.snapshot.is_some()), "the control failed: no snapshot was made");
        let during = during.into_inner().expect("the run never reached its streaming step");
        assert_eq!(during["running_since"].as_i64(), Some(1_800_000_000), "a backup being made does not show in the status: {during}");
        assert!(crate::cli::backup_cmd::backup_status_said(&during).contains("is being made now"), "{during}");
        assert!(after.get("running_since").is_none() && after.get("unfinished_since").is_none(), "a finished backup still shows as being made: {after}");
        assert_eq!(stopped["unfinished_since"].as_i64(), Some(1_800_000_600), "a backup a stop cut is not said: {stopped}");
        assert!(crate::cli::backup_cmd::backup_status_said(&stopped).contains("was stopped before it finished"), "{stopped}");
    }

    #[test]
    fn a_snapshot_keeps_the_registered_folder_and_its_chunk_directory() {
        for child in [false, true] {
            let root = crate::storage::scratch::root().join(format!("backup-held-folder-{}", crate::session::live::new_id()));
            let home = root.join("home");
            let folder = root.join("backups");
            let moved = root.join("chosen");
            let outside = root.join("outside");
            std::fs::create_dir_all(&home).unwrap();
            let password = "correct horse battery";
            crate::daemon::credentials::set_the_password(&home, password).unwrap();
            initialize_backup_folder(&home, &folder, password, "this machine").unwrap();
            std::fs::write(home.join("kept.txt"), "chosen bytes").unwrap();
            let plan = BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 2, folder: folder.clone(), max_size: None };
            let made = create_backup_snapshot_checked(&home, &plan, 1_800_000_000, u64::MAX, &|| {
                if child {
                    std::fs::create_dir_all(&outside).unwrap();
                    std::fs::write(outside.join("kept"), "outside bytes").unwrap();
                    std::fs::rename(folder.join("chunks"), &moved).unwrap();
                    std::os::unix::fs::symlink(&outside, folder.join("chunks")).unwrap();
                } else {
                    std::fs::rename(&folder, &moved).unwrap();
                    crate::storage::tree::copy_tree(&moved, &outside).unwrap();
                    std::os::unix::fs::symlink(&outside, &folder).unwrap();
                }
            });
            let escaped = if child { std::fs::read_dir(&outside).unwrap().count() != 1 || !outside.join("kept").exists() } else { std::fs::read_dir(outside.join("snapshots")).unwrap().next().is_some() };
            let kept = if child { std::fs::read_dir(&moved).unwrap().next().is_some() } else { std::fs::read_dir(moved.join("snapshots")).unwrap().next().is_some() };
            std::fs::remove_dir_all(&root).unwrap();
            assert!(made.is_ok(), "{made:?}");
            assert!(!escaped, "a snapshot wrote or pruned through a replacement backup link");
            assert!(kept, "the chosen backup directory received no snapshot data");
        }
    }

    #[test]
    fn a_home_workspace_a_live_socket_and_a_setgid_folder_still_make_a_backup_that_restores() {
        let root = crate::storage::scratch::root().join(format!("backup-ordinary-home-{}", crate::session::live::new_id()));
        let home = root.join("home");
        let folder = root.join("backups");
        let dest = root.join("restored");
        std::fs::create_dir_all(home.join("shared")).unwrap();
        std::fs::set_permissions(home.join("shared"), std::fs::Permissions::from_mode(0o2775)).unwrap();
        std::fs::write(home.join("shared/kept.txt"), "chosen bytes").unwrap();
        std::fs::write(home.join("config.toml"), format!("[operator]\nworkspace = \"{}\"\n", root.display())).unwrap();
        let _listening = std::os::unix::net::UnixListener::bind(home.join("mcp.sock")).unwrap();
        let password = "correct horse battery";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        initialize_backup_folder(&home, &folder, password, "this machine").unwrap();
        let plan = BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 2, folder: folder.clone(), max_size: None };
        let made = create_backup_snapshot(&home, &plan, 1_800_000_000, u64::MAX);
        let restored = made.as_ref().ok().and_then(|made| made.snapshot.clone()).map(|snapshot| restore_backup_snapshot(&folder, &snapshot, password, &dest));
        let kept = std::fs::read_to_string(dest.join("shared/kept.txt")).ok();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(made.is_ok(), "a backup of an ordinary home was refused: {made:?}");
        assert!(matches!(restored, Some(Ok(_))), "the snapshot that was saved does not restore: {restored:?}");
        assert_eq!(kept.as_deref(), Some("chosen bytes"), "the backup of a home under the workspace carried none of its files");
    }

    #[test]
    fn a_link_a_plugin_runtime_left_in_its_private_root_is_skipped_and_named() {
        let root = crate::storage::scratch::root().join(format!("backup-plugin-link-{}", crate::session::live::new_id()));
        let home = root.join("home");
        let folder = root.join("backups");
        let dest = root.join("restored");
        let venv = home.join("plugins/p/.private-root/venv/bin");
        std::fs::create_dir_all(&venv).unwrap();
        std::fs::write(home.join("kept.txt"), "chosen bytes").unwrap();
        std::os::unix::fs::symlink("/usr/bin/python3", venv.join("python")).unwrap();
        let password = "correct horse battery";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        initialize_backup_folder(&home, &folder, password, "this machine").unwrap();
        let plan = BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 2, folder: folder.clone(), max_size: None };
        let made = create_backup_snapshot(&home, &plan, 1_800_000_000, u64::MAX);
        let restored = made.as_ref().ok().and_then(|made| made.snapshot.clone()).map(|snapshot| restore_backup_snapshot(&folder, &snapshot, password, &dest));
        let kept = std::fs::read_to_string(dest.join("kept.txt")).ok();
        let link_restored = std::fs::symlink_metadata(dest.join("plugins/p/.private-root/venv/bin/python")).is_ok();
        std::fs::remove_dir_all(&root).unwrap();
        let made = made.expect("a symbolic link a plugin's runtime left stopped the backup");
        let notice = made.notice.clone().unwrap_or_default();
        assert!(made.snapshot.is_some(), "no snapshot was saved: {notice}");
        assert!(notice.contains("plugins/p/.private-root/venv/bin/python") && notice.contains("/usr/bin/python3"), "the notice does not name the skipped link and its target: {notice:?}");
        assert!(matches!(restored, Some(Ok(_))), "the snapshot that was saved does not restore: {restored:?}");
        assert_eq!(kept.as_deref(), Some("chosen bytes"), "the snapshot does not hold the data root's file");
        assert!(!link_restored, "the link was carried into the snapshot");
    }

    #[test]
    fn a_store_kept_outside_the_data_root_is_named_by_the_backup_that_leaves_it_out() {
        let root = crate::storage::scratch::root().join(format!("backup-store-outside-{}", crate::session::live::new_id()));
        let home = root.join("home");
        let folder = root.join("backups");
        let notes = root.join("notes-elsewhere");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::write(notes.join("one.md"), "a note kept outside").unwrap();
        std::fs::write(home.join("config.toml"), format!("[stores]\nnotes = \"{}\"\n", notes.display())).unwrap();
        let password = "correct horse battery";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        initialize_backup_folder(&home, &folder, password, "this machine").unwrap();
        let plan = BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 2, folder: folder.clone(), max_size: None };
        let made = create_backup_snapshot(&home, &plan, 1_800_000_000, u64::MAX);
        std::fs::remove_dir_all(&root).unwrap();
        let made = made.expect("the control failed: the backup was refused");
        let notice = made.notice.clone().unwrap_or_default();
        assert!(made.snapshot.is_some(), "the control failed: no snapshot was saved: {notice}");
        assert!(notice.contains("`stores.notes`") && notice.contains(&notes.display().to_string()), "a backup left out the notes kept outside the data root and did not say so: {notice:?}");
    }

    #[test]
    fn a_damaged_newest_snapshot_does_not_stop_the_next_backup() {
        let root = crate::storage::scratch::root().join(format!("backup-damaged-newest-{}", crate::session::live::new_id()));
        let home = root.join("home");
        let folder = root.join("backups");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("kept.txt"), "chosen bytes").unwrap();
        let password = "correct horse battery";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        initialize_backup_folder(&home, &folder, password, "this machine").unwrap();
        let plan = BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 3, folder: folder.clone(), max_size: None };
        let first = create_backup_snapshot(&home, &plan, 1_800_000_000, u64::MAX).unwrap().snapshot.unwrap();
        std::fs::write(folder.join("snapshots").join(&first), b"damaged by the drive").unwrap();
        std::fs::write(home.join("kept.txt"), "changed bytes").unwrap();
        let next = create_backup_snapshot(&home, &plan, 1_800_086_400, u64::MAX);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(next.as_ref().is_ok_and(|made| made.snapshot.is_some()), "one damaged snapshot stopped every later backup: {next:?}");
    }

    #[test]
    fn a_stray_file_and_an_unreadable_snapshot_do_not_stop_the_pruning() {
        let root = crate::storage::scratch::root().join(format!("backup-stray-and-unreadable-{}", crate::session::live::new_id()));
        let home = root.join("home");
        let folder = root.join("backups");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("kept.txt"), "first bytes").unwrap();
        let password = "correct horse battery";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        initialize_backup_folder(&home, &folder, password, "this machine").unwrap();
        let plan = BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 3, folder: folder.clone(), max_size: None };
        let first = create_backup_snapshot(&home, &plan, 1_800_000_000, u64::MAX).unwrap().snapshot.unwrap();
        std::fs::write(home.join("kept.txt"), "second bytes").unwrap();
        let second = create_backup_snapshot(&home, &plan, 1_800_086_400, u64::MAX).unwrap().snapshot.unwrap();
        std::fs::write(folder.join("snapshots").join("desktop.ini"), b"[.ShellClassInfo]\r\n").unwrap();
        std::fs::write(folder.join("snapshots").join(&second), b"damaged by the drive").unwrap();
        std::fs::write(home.join("kept.txt"), "third bytes").unwrap();
        let third = create_backup_snapshot(&home, &BackupPlan { keep: 1, ..plan }, 1_800_172_800, u64::MAX);
        let listed = list_backup_snapshots(&folder);
        let first_still_there = folder.join("snapshots").join(&first).exists();
        std::fs::remove_dir_all(&root).unwrap();
        let made = third.expect("a stray file and an unreadable snapshot stopped the backup");
        let notice = made.notice.clone().unwrap_or_default();
        assert!(notice.contains("desktop.ini"), "the notice does not name the stray file: {notice:?}");
        assert!(notice.contains(&second) && notice.contains("set aside"), "the notice does not name the unreadable snapshot it set aside: {notice:?}");
        assert!(!first_still_there, "pruning stopped: the snapshot past the limit is still there");
        assert_eq!(listed, Ok(vec![made.snapshot.clone().unwrap()]), "the listing does not hold exactly the snapshot that was kept");
    }

    #[test]
    fn an_unreadable_snapshot_alone_is_set_aside_and_the_pruning_goes_on() {
        let root = crate::storage::scratch::root().join(format!("backup-unreadable-alone-{}", crate::session::live::new_id()));
        let home = root.join("home");
        let folder = root.join("backups");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("kept.txt"), "first bytes").unwrap();
        let password = "correct horse battery";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        initialize_backup_folder(&home, &folder, password, "this machine").unwrap();
        let plan = BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 3, folder: folder.clone(), max_size: None };
        create_backup_snapshot(&home, &plan, 1_800_000_000, u64::MAX).unwrap().snapshot.unwrap();
        std::fs::write(home.join("kept.txt"), "second bytes").unwrap();
        let second = create_backup_snapshot(&home, &plan, 1_800_086_400, u64::MAX).unwrap().snapshot.unwrap();
        std::fs::write(folder.join("snapshots").join(&second), b"damaged by the drive").unwrap();
        std::fs::write(home.join("kept.txt"), "third bytes").unwrap();
        let third = create_backup_snapshot(&home, &BackupPlan { keep: 1, ..plan }, 1_800_172_800, u64::MAX);
        let listed = list_backup_snapshots(&folder);
        std::fs::remove_dir_all(&root).unwrap();
        let made = third.expect("an unreadable snapshot stopped the backup");
        let notice = made.notice.clone().unwrap_or_default();
        assert!(notice.contains(&second) && notice.contains("set aside"), "the notice does not name the unreadable snapshot it set aside: {notice:?}");
        assert_eq!(listed, Ok(vec![made.snapshot.clone().unwrap()]), "the unreadable snapshot is still counted among the snapshots");
    }

    #[test]
    fn encrypted_restore_does_not_change_permissions_through_a_replaced_destination() {
        let root = crate::storage::scratch::root().join(format!("backup-held-mode-{}", crate::session::live::new_id()));
        let home = root.join("home");
        let folder = root.join("backups");
        let dest = root.join("restored");
        let moved = root.join("chosen");
        let outside = root.join("outside");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let password = "correct horse battery";
        crate::daemon::credentials::set_the_password(&home, password).unwrap();
        initialize_backup_folder(&home, &folder, password, "this machine").unwrap();
        std::fs::write(home.join("kept.txt"), "chosen bytes").unwrap();
        std::fs::set_permissions(home.join("kept.txt"), std::fs::Permissions::from_mode(0o660)).unwrap();
        std::fs::write(outside.join("kept.txt"), "outside bytes").unwrap();
        std::fs::set_permissions(outside.join("kept.txt"), std::fs::Permissions::from_mode(0o644)).unwrap();
        let plan = BackupPlan { enabled: true, time: "03:15".into(), days: vec!["every".into()], keep: 2, folder: folder.clone(), max_size: None };
        let made = create_backup_snapshot(&home, &plan, 1_800_000_000, u64::MAX).unwrap();
        let restored = restore_backup_snapshot_checked(&folder, &made.snapshot.unwrap(), password, &dest, &crate::storage::Layout::at(&dest).pid(), &|| {
            std::fs::rename(&dest, &moved).unwrap();
            crate::storage::tree::copy_tree(&moved, &outside).unwrap();
            std::fs::set_permissions(outside.join("kept.txt"), std::fs::Permissions::from_mode(0o644)).unwrap();
            std::os::unix::fs::symlink(&outside, &dest).unwrap();
        });
        let outside_mode = std::fs::metadata(outside.join("kept.txt")).unwrap().permissions().mode() & 0o777;
        let chosen_mode = std::fs::metadata(moved.join("kept.txt")).unwrap().permissions().mode() & 0o777;
        std::fs::remove_dir_all(&root).unwrap();
        assert!(restored.is_ok(), "{restored:?}");
        assert_eq!(outside_mode, 0o644, "the restore changed an outside file's permissions");
        assert_eq!(chosen_mode, 0o660);
    }

    #[test]
    fn a_checked_machine_key_is_read_from_the_file_that_was_checked() {
        let home = crate::storage::scratch::root().join(format!("backup-key-hold-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&home).unwrap();
        let chosen = [7u8; 32];
        let outside = home.join("outside-key");
        std::fs::write(&outside, [9u8; 32]).unwrap();
        let key = home.join(BACKUP_MACHINE_KEY);
        std::fs::write(&key, chosen).unwrap();
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
        let read = backup_machine_master_checked(&home, &|path| {
            std::fs::rename(path, home.join("held-key")).unwrap();
            std::os::unix::fs::symlink(&outside, path).unwrap();
        }).unwrap();
        assert_eq!(read, chosen);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_folder_lock_is_released_when_dropped_even_while_a_child_still_holds_a_copy() {
        use std::os::unix::process::CommandExt;
        let folder = crate::storage::scratch::root().join(format!("backup-lock-release-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let held = backup_folder_lock(&folder).unwrap();
        let (mut started, forked) = std::io::pipe().unwrap();
        let child = std::thread::spawn(move || {
            use std::os::fd::AsRawFd;
            let mut command = std::process::Command::new("true");
            let told = forked.as_raw_fd();
            unsafe {
                command.pre_exec(move || {
                    libc::write(told, b"!".as_ptr().cast(), 1);
                    std::thread::sleep(std::time::Duration::from_millis(1500));
                    Ok(())
                });
            }
            let status = command.status().unwrap();
            drop(forked);
            status
        });
        std::io::Read::read_exact(&mut started, &mut [0u8; 1]).unwrap();
        drop(held);
        let again = backup_folder_lock(&folder);
        child.join().unwrap();
        assert!(again.is_ok(), "a dropped backup lock was still held through a child's copy: {:?}", again.err());
        drop(again);
        std::fs::remove_dir_all(folder).unwrap();
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn registered_backup_folders_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"[]", |path| {
            crate::storage::atomic::regular_file_tests::relocated(path, &path.parent().unwrap().join(BACKUP_FOLDER_REGISTRY), || {
                assert!(backup_registered_folders(path.parent().unwrap())?.is_empty());
                Ok(())
            })
        });
    }

    #[test]
    fn password_recovery_verifiers_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"verified", |path| {
            let home = path.parent().unwrap().join("data");
            let change = BackupPasswordChange { version: 1, before_verifier: None, after_verifier: b"verified".to_vec(), folders: Vec::new() };
            crate::storage::atomic::regular_file_tests::relocated(path, &crate::daemon::credentials::password_path(&home), || {
                assert!(password_change_uses_new(&home, &change)?);
                Ok(())
            })
        });
    }
}

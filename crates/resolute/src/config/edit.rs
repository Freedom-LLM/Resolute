use std::io::Write;
use std::path::Path;

use toml_edit::{DocumentMut, Item, Table, value};

#[cfg(unix)]
pub(crate) const SECRET_MODE: u32 = 0o600;

#[derive(Debug)]
pub struct EditError {
    message: String,
    caller_can_fix: bool,
}

impl EditError {
    pub fn caller_can_fix(&self) -> bool { self.caller_can_fix }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for EditError {}

type Result<T> = std::result::Result<T, EditError>;

fn fail(message: impl Into<String>) -> EditError {
    EditError {
        message: message.into(),
        caller_can_fix: false,
    }
}

static TEMP_NONCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(crate) fn write_lock(path: &Path) -> Result<crate::storage::lock::Guard> {
    crate::storage::atomic::refuse_linked_configuration(path).map_err(|error| fail(error.to_string()))?;
    let guard = crate::storage::lock::exclusive(path);
    if guard.was_taken() {
        return Ok(guard);
    }
    Err(fail(format!(
        "cannot take a write lock beside {} ({}), so this change is not safe to \
         make: another writer could overwrite it or leave the file unparseable. Make \
         the directory writable by your account and run this again.",
        path.display(),
        std::io::Error::from(guard.refused_kind())
    )))
}

fn temp_beside(path: &Path) -> Result<std::path::PathBuf> {
    let name = path
        .file_name()
        .ok_or_else(|| fail(format!("{} is not a file that can be written", path.display())))?
        .to_string_lossy()
        .into_owned();
    let nonce = TEMP_NONCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok(path.with_file_name(format!(
        "{name}.tmp.{}.{nonce}",
        std::process::id()
    )))
}

#[derive(Debug, Clone, PartialEq)]
pub enum Setting {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    StrArray(Vec<String>),
}

impl Setting {
    fn into_item(self) -> Item {
        match self {
            Setting::Str(s) => value(s),
            Setting::Int(i) => value(i),
            Setting::Float(number) => value(number),
            Setting::Bool(b) => value(b),
            Setting::StrArray(items) => {
                let mut array = toml_edit::Array::new();
                for item in items {
                    array.push(item);
                }
                value(array)
            }
        }
    }
}

fn there(path: &Path) -> Result<bool> {
    path.try_exists().map_err(|e| {
        fail(format!(
            "whether {} is there could not be checked ({e}), so nothing was changed",
            path.display()
        ))
    })
}

fn declaration_readable(config_file: &Path) -> Result<()> {
    crate::config::load::declared_secrets_file(config_file)
        .map(|_| ())
        .map_err(|why| {
            fail(format!(
                "{why}, so which file holds credentials is not known and no credential was \
                 written or removed"
            ))
        })
}

fn open(path: &Path) -> Result<DocumentMut> {
    let text = match crate::storage::atomic::read_regular_text(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && std::fs::symlink_metadata(path).is_err() => {
            return Ok(DocumentMut::new());
        }
        Err(e) => return Err(fail(format!("{} is not readable: {e}", path.display()))),
    };
    text.parse::<DocumentMut>().map_err(|e| {
        fail(format!(
            "{} is not valid TOML, so it cannot be edited safely: {e}",
            path.display()
        ))
    })
}

#[cfg(unix)]
fn a_fresh_file_holding(_doc: &DocumentMut) -> u32 {
    SECRET_MODE
}

#[cfg(unix)]
fn held_mode(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .ok()
        .map(|held| held.permissions().mode() & 0o7777)
}

#[cfg(unix)]
pub fn narrower_of(asked: Option<u32>, held: Option<u32>) -> Option<u32> {
    match (asked, held) {
        (Some(asked), Some(held)) => Some(asked & held),
        (Some(asked), None) => Some(asked),
        (None, Some(held)) => Some(held),
        (None, None) => None,
    }
}

fn open_a_fresh_temp(temp: &Path, mode: u32) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(temp)
}

fn remove_temps_dead_writers_left(path: &Path) {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return;
    };
    let prefix = format!("{name}.tmp.");
    let Ok(listing) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in listing.flatten() {
        let held = entry.file_name();
        let Some(writer) = held
            .to_str()
            .and_then(|held| held.strip_prefix(&prefix))
            .and_then(|rest| rest.split_once('.'))
            .and_then(|(pid, _)| pid.parse::<u32>().ok())
        else {
            continue;
        };
        if writer != std::process::id() && !Path::new(&format!("/proc/{writer}")).exists() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn commit(path: &Path, doc: &DocumentMut, mode: Option<u32>) -> Result<()> {
    crate::storage::atomic::refuse_linked_configuration(path).map_err(|error| fail(error.to_string()))?;
    if let Some(parent) = path.parent()
        && !parent.exists()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| fail(format!("cannot create {}: {e}", parent.display())))?;
    }

    remove_temps_dead_writers_left(path);
    let temp = temp_beside(path)?;
    let mode = narrower_of(mode, held_mode(path)).unwrap_or_else(|| a_fresh_file_holding(doc)) & SECRET_MODE;
    let mut file = match open_a_fresh_temp(&temp, mode) {
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = std::fs::remove_file(&temp);
            open_a_fresh_temp(&temp, mode)
        }
        opened => opened,
    }
    .map_err(|e| {
        fail(format!(
            "cannot write {}: {e}. A file of that name is left by an interrupted save and holds \
             nothing this save needs; remove it and save again.",
            temp.display()
        ))
    })?;
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(mode))
            .map_err(|e| fail(format!("cannot set permissions on {}: {e}", temp.display())))?;
    }

    let written = file
        .write_all(rendered_below_a_comment_only_file(path, doc).as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&temp);
        return Err(fail(format!("cannot write {}: {e}", temp.display())));
    }

    if let Err(e) = crate::storage::atomic::refuse_linked_configuration(path) {
        let _ = std::fs::remove_file(&temp);
        return Err(fail(e.to_string()));
    }
    if let Err(e) = std::fs::rename(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(fail(format!("cannot replace {}: {e}", path.display())));
    }
    if let Some(dir) = path.parent().and_then(|parent| std::fs::File::open(parent).ok()) {
        dir.sync_all()
            .map_err(|e| fail(format!("{} was replaced but its folder could not be synced to disk: {e}", path.display())))?;
    }
    Ok(())
}

fn rendered_below_a_comment_only_file(path: &Path, doc: &DocumentMut) -> String {
    let comments = doc.trailing().as_str().unwrap_or_default();
    let held_only_comments = || {
        crate::storage::atomic::read_regular_text(path)
            .ok()
            .and_then(|text| text.parse::<DocumentMut>().ok())
            .is_some_and(|held| held.is_empty())
    };
    if doc.is_empty() || comments.trim().is_empty() || !held_only_comments() {
        return doc.to_string();
    }
    let mut settings = doc.clone();
    settings.set_trailing("");
    let mut text = comments.trim_end().to_string();
    text.push_str("\n\n");
    text.push_str(settings.to_string().trim_start());
    text
}

fn descend<'a>(doc: &'a mut DocumentMut, segments: &[&str]) -> Result<&'a mut Table> {
    let mut table = doc.as_table_mut();
    for segment in segments {
        if table.get(segment).is_none() {
            let mut fresh = Table::new();
            fresh.set_implicit(true);
            table.insert(segment, Item::Table(fresh));
        }
        table = table
            .get_mut(segment)
            .and_then(Item::as_table_mut)
            .ok_or_else(|| {
                fail(format!(
                    "`{segment}` is already set to something that is not a table; \
                     edit the file by hand to fix it."
                ))
            })?;
    }
    Ok(table)
}

pub(crate) fn open_relative(directory: &std::fs::File, name: &std::ffi::CStr, flags: i32, mode: u32) -> std::io::Result<std::fs::File> {
    use std::os::fd::{AsRawFd, FromRawFd};
    // SAFETY: the directory and name remain valid for openat; an owned descriptor is returned.
    let fd = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), flags | libc::O_CLOEXEC | libc::O_NOFOLLOW, mode as libc::mode_t) };
    if fd < 0 { return Err(std::io::Error::last_os_error()); }
    // SAFETY: openat returned a new descriptor, transferred exactly once to File.
    Ok(unsafe { std::fs::File::from_raw_fd(fd) })
}

pub fn edit_project(directory: &std::fs::File, dotted: &str, setting: Option<Setting>) -> Result<()> {
    #[cfg(test)]
    { edit_project_checked(directory, dotted, setting, &|| {}) }
    #[cfg(not(test))]
    { edit_project_checked(directory, dotted, setting) }
}

fn edit_project_checked(directory: &std::fs::File, dotted: &str, setting: Option<Setting>, #[cfg(test)] before_replace: &dyn Fn()) -> Result<()> {
    crate::storage::atomic::refuse_linked_configuration_at(directory).map_err(|err| fail(err.to_string()))?;
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::PermissionsExt;
    let lock = open_relative(directory, c"config.toml.lock", libc::O_CREAT | libc::O_RDWR | libc::O_NONBLOCK, 0o600)
        .map_err(|err| fail(format!("the project configuration lock could not be opened: {err}")))?;
    if !lock.metadata().map_err(|err| fail(err.to_string()))?.is_file() {
        return Err(fail("the project configuration lock is not a regular file"));
    }
    let until = std::time::Instant::now() + crate::storage::lock::LOCK_WAIT;
    loop {
        // SAFETY: the lock descriptor is held until the read and replacement finish.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 { break; }
        let err = std::io::Error::last_os_error();
        if !matches!(err.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted) || std::time::Instant::now() >= until {
            return Err(fail(format!("the project configuration lock could not be taken: {err}")));
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let mut text = String::new();
    let mut mode = None;
    match open_relative(directory, c"config.toml", libc::O_RDONLY | libc::O_NONBLOCK, 0) {
        Ok(file) => {
            let metadata = file.metadata().map_err(|err| fail(err.to_string()))?;
            if !metadata.is_file() { return Err(fail("the project configuration is not a regular file")); }
            mode = Some(metadata.permissions().mode() & 0o777);
            file.take(crate::config::load::CONFIG_FILE_MOST + 1).read_to_string(&mut text).map_err(|err| fail(format!("the project configuration could not be read: {err}")))?;
            if text.len() as u64 > crate::config::load::CONFIG_FILE_MOST {
                return Err(fail("the project configuration exceeds the 4 MiB byte limit; preserve the file and reduce it below that limit before retrying. Manual: Projects."));
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(fail(format!("the project configuration could not be opened without following a link: {err}"))),
    }
    let mut doc = text.parse::<DocumentMut>().map_err(|err| fail(format!("the project configuration is not valid TOML: {err}")))?;
    let segments: Vec<&str> = dotted.split('.').collect();
    if segments.iter().any(|part| part.trim().is_empty()) { return Err(fail("a setting has an empty name")); }
    let (leaf, parents) = segments.split_last().ok_or_else(|| fail("a setting has an empty name"))?;
    match setting {
        Some(setting) => { descend(&mut doc, parents)?.insert(leaf, setting.into_item()); }
        None => {
            let mut table = doc.as_table_mut();
            for part in parents {
                match table.get_mut(part).and_then(Item::as_table_mut) {
                    Some(next) => table = next,
                    None => return Ok(()),
                }
            }
            table.remove(leaf);
            drop_empty_tables(&mut doc, &segments);
        }
    }
    let nonce = TEMP_NONCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temp = std::ffi::CString::new(format!("config.toml.tmp.{}.{nonce}", std::process::id())).map_err(|err| fail(err.to_string()))?;
    let mode = mode.unwrap_or_else(|| a_fresh_file_holding(&doc)) & SECRET_MODE;
    let mut file = open_relative(directory, &temp, libc::O_CREAT | libc::O_EXCL | libc::O_WRONLY, mode)
        .map_err(|err| fail(format!("the project configuration could not be staged: {err}")))?;
    let written = file.set_permissions(std::fs::Permissions::from_mode(mode))
        .and_then(|()| file.write_all(doc.to_string().as_bytes()))
        .and_then(|()| file.sync_all());
    let replaced = written.and_then(|()| {
        #[cfg(test)]
        before_replace();
        crate::storage::atomic::refuse_linked_configuration_at(directory)?;
        // SAFETY: both names are terminated and refer to the held directory descriptor.
        if unsafe { libc::renameat(directory.as_raw_fd(), temp.as_ptr(), directory.as_raw_fd(), c"config.toml".as_ptr()) } == 0 { Ok(()) }
        else { Err(std::io::Error::last_os_error()) }
    });
    if let Err(err) = replaced {
        // SAFETY: the temporary name and held directory remain valid for unlinkat.
        unsafe { libc::unlinkat(directory.as_raw_fd(), temp.as_ptr(), 0); }
        return Err(fail(format!("the project configuration could not be replaced: {err}")));
    }
    directory.sync_all().map_err(|err| fail(format!("the project configuration was saved but its directory could not be synced: {err}")))
}

fn put(table: &mut Table, leaf: &str, item: Item) {
    if let Some(Item::Value(held)) = table.get_mut(leaf)
        && let Item::Value(mut fresh) = item.clone()
    {
        *fresh.decor_mut() = held.decor().clone();
        *held = fresh;
        return;
    }
    table.insert(leaf, item);
}

pub fn rendered_alone(dotted: &str, setting: Setting) -> Result<String> {
    let mut doc = DocumentMut::new();
    let segments: Vec<&str> = dotted.split('.').collect();
    let (leaf, parents) = segments
        .split_last()
        .ok_or_else(|| fail("an empty key cannot be set"))?;
    put(descend(&mut doc, parents)?, leaf, setting.into_item());
    Ok(doc.to_string())
}

#[cfg(test)]
thread_local! { static MODEL_SYSTEM: std::cell::RefCell<Option<std::path::PathBuf>> = const { std::cell::RefCell::new(None) }; }

#[cfg(test)]
pub(crate) fn with_model_system<T>(path: &Path, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<std::path::PathBuf>);
    impl Drop for Restore { fn drop(&mut self) { MODEL_SYSTEM.with(|held| *held.borrow_mut() = self.0.take()); } }
    let _restore = Restore(MODEL_SYSTEM.with(|held| held.borrow_mut().replace(path.to_path_buf())));
    run()
}

fn inherited_model(path: &Path) -> Result<DocumentMut> {
    let system = crate::config::load::Paths::for_the_daemon(path.parent().unwrap_or(Path::new("")))
        .config(crate::config::value::Layer::System).expect("system configuration path");
    #[cfg(test)]
    let system = MODEL_SYSTEM.with(|held| held.borrow().clone()).unwrap_or(system);
    if path == system { return Ok(DocumentMut::new()); }
    open(&system).map_err(|why| EditError { message: format!("The operator repairs the system configuration {} before editing the default model: {why}. Nothing was saved.", system.display()), caller_can_fix: true })
}

fn model_is_incomplete(path: &Path, doc: &DocumentMut) -> Result<bool> {
    let inherited = inherited_model(path)?;
    let field = |key: &str| doc.get("model").and_then(|model| model.get(key))
        .or_else(|| inherited.get("model").and_then(|model| model.get(key)));
    let connected = field("backend").is_some() || field("base_url").is_some();
    Ok(connected && field("id").and_then(Item::as_str).is_none_or(|id| id.trim().is_empty()))
}

pub fn detach_incomplete_model(path: &Path) -> Result<()> {
    let _guard = write_lock(path)?;
    let mut doc = open(path)?;
    if !model_is_incomplete(path, &doc)? { return Ok(()); }
    let Some(model) = doc.get_mut("model").and_then(Item::as_table_mut) else { return Ok(()); };
    for key in ["backend", "base_url", "api_key"] { model.remove(key); }
    commit(path, &doc, None)
}

fn complete_model(path: &Path, doc: &DocumentMut) -> Result<()> {
    if model_is_incomplete(path, doc)? {
        return Err(EditError { message: "The default model connection needs a model id. The operator sets model.id first, or uses resolute setup model; nothing was saved.".into(), caller_can_fix: true });
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn remember_folder_grant(path: &Path, grant: &crate::sandbox::grants::Grant) -> Result<()> {
    remember_folder_grant_with_project(path, grant, None)
}

pub(crate) fn remember_folder_grant_in(path: &Path, grant: &crate::sandbox::grants::Grant, project: &Path) -> Result<()> {
    remember_folder_grant_with_project(path, grant, Some(project))
}

fn remember_folder_grant_with_project(path: &Path, grant: &crate::sandbox::grants::Grant, project: Option<&Path>) -> Result<()> {
    if !crate::sandbox::grants::is_folder_scope(&grant.scope.as_str()) {
        return Err(fail("Only a named folder can be remembered here. The operator must choose a folder read or write permission."));
    }
    if let Some(why) = grant.filesystem_refusal_in(project) { return Err(fail(why)); }
    let Some((root, filesystem, inode)) = grant.root_identity.as_ref() else {
        return Err(fail("The operator must choose an existing folder before saving an always permission."));
    };
    if grant.scope.glob != format!("{}/**", root.display()) {
        return Err(fail("Only a named folder can be remembered here. The operator must choose a folder read or write permission."));
    }
    let current = std::fs::symlink_metadata(root).map_err(|why| fail(format!("Folder `{}` cannot be checked: {why}. The operator must repair its path and permissions before approving it.", root.display())))?;
    if !current.is_dir() || !grant.folder_identity_is_current() {
        return Err(fail(format!("Folder `{}` changed while its permission was being answered. The operator must approve its current directory again.", root.display())));
    }
    let _guard = write_lock(path)?;
    let mut doc = open(path)?;
    if !doc.contains_key("grants") { doc.insert("grants", Item::ArrayOfTables(toml_edit::ArrayOfTables::new())); }
    let entries = doc.get_mut("grants").and_then(Item::as_array_of_tables_mut)
        .ok_or_else(|| fail(format!("The grants in {} are not [[grants]] tables. The operator must repair that configuration before saving a folder permission.", path.display())))?;
    let scope = grant.scope.as_str();
    let index = entries.iter().position(|entry| entry.get("tool").and_then(Item::as_str) == Some(grant.tool.as_str()) && entry.get("scope").and_then(Item::as_str) == Some(scope.as_str()));
    let index = match index {
        Some(index) => index,
        None => {
            let mut entry = Table::new();
            entry.insert("tool", value(grant.tool.clone()));
            entry.insert("scope", value(scope));
            entries.push(entry);
            entries.len() - 1
        }
    };
    let entry = entries.get_mut(index).unwrap();
    entry.insert("folder_root", value(root.display().to_string()));
    entry.remove("folder_device");
    entry.insert("folder_filesystem", value(filesystem.clone()));
    entry.insert("folder_inode", value(inode.to_string()));
    commit(path, &doc, None)
}

pub fn set(path: &Path, dotted: &str, setting: Setting) -> Result<()> {
    let _guard = write_lock(path)?;
    let mut doc = open(path)?;
    let was_incomplete = (dotted == "model" || dotted.starts_with("model.")) && model_is_incomplete(path, &doc)?;
    let segments: Vec<&str> = dotted.split('.').collect();
    if segments.iter().any(|segment| segment.trim().is_empty()) {
        return Err(fail(format!("`{dotted}` has an empty part, so it names no setting")));
    }
    let (leaf, parents) = segments
        .split_last()
        .ok_or_else(|| fail("an empty key cannot be set"))?;
    let table = descend(&mut doc, parents)?;
    put(table, leaf, setting.into_item());
    if (dotted == "model" || dotted.starts_with("model.")) && !was_incomplete { complete_model(path, &doc)?; }
    commit(path, &doc, None)
}

pub fn reconcile_strings(path: &Path, dotted: &str, remove: &[String], add: Option<&str>) -> Result<bool> {
    let _guard = write_lock(path)?;
    let mut doc = open(path)?;
    let segments: Vec<&str> = dotted.split('.').collect();
    let (leaf, parents) = segments.split_last().ok_or_else(|| fail("an empty key cannot be set"))?;
    let table = descend(&mut doc, parents)?;
    let old = match table.get(leaf) {
        Some(item) => item.as_array().ok_or_else(|| fail("the allowed conversations must be a list"))?.clone(),
        None => toml_edit::Array::new(),
    };
    let added = add.is_some_and(|entry| !old.iter().any(|value| value.as_str() == Some(entry)));
    let mut entries = toml_edit::Array::new();
    for entry in old.iter() {
        let text = entry.as_str().ok_or_else(|| fail("allowed conversations must contain strings"))?;
        if !remove.iter().any(|item| item == text) { entries.push(text); }
    }
    if let Some(entry) = add && !entries.iter().any(|value| value.as_str() == Some(entry)) { entries.push(entry); }
    put(table, leaf, value(entries));
    commit(path, &doc, None)?;
    Ok(added)
}

pub fn set_many(path: &Path, settings: Vec<(&str, Setting)>) -> Result<()> {
    let _guard = write_lock(path)?;
    let mut doc = open(path)?;
    let edits_model = settings.iter().any(|(key, _)| *key == "model" || key.starts_with("model."));
    let was_incomplete = edits_model && model_is_incomplete(path, &doc)?;
    for (dotted, setting) in settings {
        let segments: Vec<&str> = dotted.split('.').collect();
        if segments.iter().any(|segment| segment.trim().is_empty()) {
            return Err(fail(format!("`{dotted}` has an empty part, so it names no setting")));
        }
        let (leaf, parents) = segments
            .split_last()
            .ok_or_else(|| fail("an empty key cannot be set"))?;
        let table = descend(&mut doc, parents)?;
        put(table, leaf, setting.into_item());
    }
    if edits_model && !was_incomplete { complete_model(path, &doc)?; }
    commit(path, &doc, None)
}

pub fn set_in_array_entry(
    path: &Path,
    array: &str,
    id: &str,
    key: &str,
    setting: Setting,
) -> Result<()> {
    let _guard = write_lock(path)?;
    let mut doc = open(path)?;
    let entries = doc
        .get_mut(array)
        .and_then(Item::as_array_of_tables_mut)
        .ok_or_else(|| fail(format!("no `[[{array}]]` entries are configured.")))?;
    let entry = entries
        .iter_mut()
        .find(|table| {
            table
                .get("id")
                .and_then(Item::as_str)
                .is_some_and(|found| found == id)
        })
        .ok_or_else(|| fail(format!("no `[[{array}]]` entry has id `{id}`.")))?;
    entry.insert(key, setting.into_item());
    commit(path, &doc, None)
}

pub fn the_file_holds_the_key(path: &Path, dotted: &str) -> Result<bool> {
    if !there(path)? {
        return Ok(false);
    }
    let doc = open(path)?;
    let segments: Vec<&str> = dotted.split('.').collect();
    let Some((leaf, parents)) = segments.split_last() else { return Ok(false) };
    let mut table = doc.as_table();
    for segment in parents {
        match table.get(segment).and_then(Item::as_table) {
            Some(next) => table = next,
            None => return Ok(false),
        }
    }
    Ok(table.contains_key(leaf))
}

pub fn unset(path: &Path, dotted: &str) -> Result<()> {
    if !there(path)? {
        return Ok(());
    }
    let _guard = write_lock(path)?;
    let mut doc = open(path)?;
    let was_incomplete = (dotted == "model" || dotted.starts_with("model.")) && model_is_incomplete(path, &doc)?;
    let segments: Vec<&str> = dotted.split('.').collect();
    if segments.iter().any(|segment| segment.trim().is_empty()) {
        return Err(fail(format!("`{dotted}` has an empty part, so it names no setting")));
    }
    let (leaf, parents) = segments
        .split_last()
        .ok_or_else(|| fail("an empty key cannot be unset"))?;
    let mut table = doc.as_table_mut();
    for segment in parents {
        match table.get_mut(segment).and_then(Item::as_table_mut) {
            Some(next) => table = next,
            None => return Ok(()),
        }
    }
    table.remove(leaf);
    drop_empty_tables(&mut doc, &segments);
    if (dotted == "model" || dotted.starts_with("model.")) && !was_incomplete { complete_model(path, &doc)?; }
    commit(path, &doc, None)
}

fn is_an_empty_table(doc: &DocumentMut, parents: &[&str], leaf: &str) -> bool {
    let mut table = doc.as_table();
    for segment in parents {
        match table.get(segment).and_then(Item::as_table) {
            Some(next) => table = next,
            None => return false,
        }
    }
    table
        .get(leaf)
        .and_then(Item::as_table)
        .is_some_and(toml_edit::Table::is_empty)
}

fn remove_under(doc: &mut DocumentMut, parents: &[&str], leaf: &str) -> bool {
    let mut table = doc.as_table_mut();
    for segment in parents {
        match table.get_mut(segment).and_then(Item::as_table_mut) {
            Some(next) => table = next,
            None => return false,
        }
    }
    table.remove(leaf).is_some()
}

fn drop_empty_tables(doc: &mut DocumentMut, segments: &[&str]) {
    for cut in (1..segments.len()).rev() {
        let leaf = segments[cut - 1];
        let parents = &segments[..cut - 1];
        if !is_an_empty_table(doc, parents, leaf) {
            break;
        }
        let _ = remove_under(doc, parents, leaf);
    }
}

pub fn drop_array_entries(path: &Path, array: &str, named: &dyn Fn(&str) -> bool) -> Result<usize> {
    drop_entries_and_setting(path, array, named, None)
}

pub(crate) fn drop_entries_and_unset(path: &Path, array: &str, named: &dyn Fn(&str) -> bool, table: &[&str]) -> Result<usize> {
    drop_entries_and_setting(path, array, named, Some(table))
}

fn drop_entries_and_setting(path: &Path, array: &str, named: &dyn Fn(&str) -> bool, table: Option<&[&str]>) -> Result<usize> {
    if !there(path)? {
        return match table {
            Some(segments) => Err(fail(format!("{} holds no `{}`, so nothing was removed from it", path.display(), segments.join(".")))),
            None => Ok(0),
        };
    }
    let _guard = write_lock(path)?;
    let mut doc = open(path)?;
    let dropped = if let Some(entries) = doc.get_mut(array).and_then(Item::as_array_of_tables_mut) {
        let before = entries.len();
        entries.retain(|table| !table.get("tool").and_then(Item::as_str).is_some_and(named));
        let dropped = before - entries.len();
        if entries.is_empty() { doc.remove(array); }
        dropped
    } else { 0 };
    let mut removed = false;
    if let Some(segments) = table {
        if segments.iter().any(|part| part.trim().is_empty()) { return Err(fail("a setting has an empty name")); }
        let (leaf, parents) = segments.split_last().ok_or_else(|| fail("an empty key cannot be unset"))?;
        removed = remove_under(&mut doc, parents, leaf);
        if !removed { return Err(fail(format!("{} holds no `{}`, so nothing was removed from it", path.display(), segments.join(".")))); }
        drop_empty_tables(&mut doc, segments);
    }
    if dropped != 0 || removed { commit(path, &doc, None)?; }
    Ok(dropped)
}

pub fn set_secret(
    config_file: &Path,
    secrets_file: &Path,
    config_key: &str,
    secret_key: &str,
    value: &str,
 ) -> Result<()> {
    #[cfg(test)]
    { set_secret_checked(config_file, secrets_file, config_key, secret_key, value, &|| {}) }
    #[cfg(not(test))]
    { set_secret_checked(config_file, secrets_file, config_key, secret_key, value) }
}

fn original_credential_bytes(path: &Path) -> Result<Option<Vec<u8>>> {
    match crate::storage::atomic::read_regular(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(why) => Err(fail(format!("Nothing was saved. {} could not be read before saving credentials: {why}. Make it a regular file this account can read, or move it aside so a new one is made, then save again.", path.display()))),
    }
}

fn set_secret_checked(config_file: &Path, secrets_file: &Path, config_key: &str, secret_key: &str, value: &str, #[cfg(test)] written: &dyn Fn()) -> Result<()> {
    declaration_readable(config_file)?;
    let _config_guard = write_lock(config_file)?;
    let _secret_guard = write_lock(secrets_file)?;
    let original_config = original_credential_bytes(config_file)?;
    let original_secrets = original_credential_bytes(secrets_file)?;
    let mut config = open(config_file)?;
    let config_segments: Vec<&str> = config_key.split('.').collect();
    if config_segments.iter().any(|segment| segment.trim().is_empty()) { return Err(fail("a credential setting has an empty name")); }
    let (leaf, parents) = config_segments.split_last().ok_or_else(|| fail("an empty credential setting cannot be set"))?;
    descend(&mut config, parents)?.insert(leaf, Setting::Str(format!("secrets:{secret_key}")).into_item());
    let mut secrets = open(secrets_file)?;
    let segments: Vec<&str> = secret_key.split('.').collect();
    if segments.iter().any(|segment| segment.trim().is_empty()) { return Err(fail("a secret setting has an empty name")); }
    let (leaf, parents) = segments.split_last().ok_or_else(|| fail("an empty secret key cannot be set"))?;
    descend(&mut secrets, parents)?.insert(leaf, toml_edit::value(value));
    #[cfg(unix)]
    commit(secrets_file, &secrets, Some(SECRET_MODE))?;
    #[cfg(not(unix))]
    commit(secrets_file, &secrets, None)?;
    #[cfg(test)]
    written();
    if let Err(why) = commit(config_file, &config, None) {
        let mut failures = Vec::new();
        for (path, original) in [(config_file, &original_config), (secrets_file, &original_secrets)] {
            match crate::storage::atomic::read_regular(path) {
                Ok(bytes) if original.as_ref() == Some(&bytes) => continue,
                Err(why) if why.kind() == std::io::ErrorKind::NotFound && original.is_none() => continue,
                Err(why) if why.kind() != std::io::ErrorKind::NotFound => {
                    failures.push(format!("{} could not be checked for rollback: {why}. It was left as it is, and may hold the new value or the old one; open it and set the value you want by hand, or save the credential again once it can be read", path.display()));
                    continue;
                }
                _ => {}
            }
            let restored = match original {
                Some(bytes) => crate::storage::atomic::write_replace(path, bytes, crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data),
                None => std::fs::remove_file(path),
            };
            if let Err(err) = restored { failures.push(format!("{}: {err}", path.display())); }
        }
        return if failures.is_empty() { Err(fail(format!("{why}. The previous credential and configuration were restored; retry after repairing the configuration path."))) }
            else { Err(fail(format!("{why}. Credential rollback is incomplete: {}. Keep both credentials and repair these files before retrying.", failures.join("; ")))) };
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credential_snapshots_refuse_a_pipe() {
        crate::storage::atomic::regular_file_tests::check(b"[provider]\napi_key = \"old\"\n", |path| {
            let config = path.with_extension("toml");
            std::fs::write(&config, "[model]\nid = \"kept\"\n").unwrap();
            let result = set_secret(&config, path, "model.api_key", "provider.api_key", "new").map_err(|why| why.to_string());
            if result.is_ok() {
                assert!(std::fs::read_to_string(&config).unwrap().contains("secrets:provider.api_key"));
                assert!(std::fs::read_to_string(path).unwrap().contains("new"));
            }
            result
        });
    }

    #[test]
    fn a_credential_file_that_cannot_be_read_says_nothing_was_saved_and_how_to_fix_it() {
        let base = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&base).unwrap();
        let config = base.join("config.toml");
        let secrets = base.join("secrets.toml");
        std::fs::write(&config, "[model]\nid = \"kept\"\n").unwrap();
        std::fs::create_dir(&secrets).unwrap();
        let refused = set_secret(&config, &secrets, "model.api_key", "provider.api_key", "new").map_err(|why| why.to_string());
        let kept = std::fs::read_to_string(&config).unwrap();
        std::fs::remove_dir_all(&base).unwrap();
        let refused = refused.unwrap_err();
        assert_eq!(kept, "[model]\nid = \"kept\"\n", "the control failed: the configuration was written though its credential file could not be read");
        assert!(refused.starts_with("Nothing was saved.") && refused.contains("move it aside") && refused.contains("save again"), "a credential file that cannot be read does not say nothing was saved and what to do: {refused}");
    }

    #[test]
    fn configuration_snapshots_refuse_a_pipe_replaced_during_the_lock_wait() {
        crate::storage::atomic::regular_file_tests::check(b"[model]\nid = \"kept\"\n", |path| {
            let config = path.with_extension("toml");
            let secrets = path.with_extension("secrets");
            std::fs::write(&config, "[model]\nid = \"kept\"\n").unwrap();
            std::fs::write(&secrets, "[provider]\napi_key = \"old\"\n").unwrap();
            let held = crate::storage::lock::exclusive(&secrets);
            assert!(held.was_taken());
            let worker_config = config.clone();
            let worker_secrets = secrets.clone();
            let worker = std::thread::spawn(move || set_secret(&worker_config, &worker_secrets, "model.api_key", "provider.api_key", "new").map_err(|why| why.to_string()));
            let until = std::time::Instant::now() + std::time::Duration::from_secs(40);
            while crate::storage::lock::waiters_seen_on(&secrets) == 0 && std::time::Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert_eq!(crate::storage::lock::waiters_seen_on(&secrets), 1);
            crate::storage::atomic::regular_file_tests::relocated(path, &config, || {
                drop(held);
                worker.join().unwrap()
            })
        });
    }

    #[test]
    fn credential_rollback_comparison_refuses_a_pipe() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"[provider]\napi_key = \"staged\"\n", |path, fifo| {
            let config = path.with_extension("toml");
            let secrets = path.with_extension("secrets");
            std::fs::write(&config, "[model]\nid = \"kept\"\n").unwrap();
            let original = "[provider]\napi_key = \"old\"\n";
            std::fs::write(&secrets, original).unwrap();
            let result = set_secret_checked(&config, &secrets, "model.api_key", "provider.api_key", "new", &|| {
                std::fs::remove_file(&config).unwrap();
                std::fs::create_dir(&config).unwrap();
                std::fs::rename(path, &secrets).unwrap();
            });
            let why = result.unwrap_err().to_string();
            if fifo {
                use std::os::unix::fs::FileTypeExt;
                assert!(std::fs::symlink_metadata(&secrets).unwrap().file_type().is_fifo());
                assert!(why.contains("not a regular file") && why.contains(&secrets.display().to_string()), "{why}");
                assert!(why.contains("may hold the new value or the old one") && why.contains("save the credential again"), "a file whose rollback could not be checked is not said to be left as it is with a way to set it: {why}");
            } else {
                assert_eq!(std::fs::read_to_string(&secrets).unwrap(), original);
            }
            std::fs::rename(&secrets, path).unwrap();
            std::fs::remove_dir(&config).unwrap();
        });
    }

    #[test]
    fn a_failed_credential_reference_keeps_the_previous_secret() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Dir::new("secret-retry");
        let config_dir = dir.join("config");
        std::fs::create_dir(&config_dir).unwrap();
        let config = config_dir.join("config.toml");
        let secrets = dir.join("secrets.toml");
        std::fs::write(&config, "[model]\napi_key = \"secrets:openai.api_key\"\n").unwrap();
        let original = "[openai]\napi_key = \"old credential\"\n";
        std::fs::write(&secrets, original).unwrap();
        let failed = set_secret_checked(&config, &secrets, "model.api_key", "openai.api_key", "new credential", &|| {
            std::fs::set_permissions(&config_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        });
        std::fs::set_permissions(&config_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(failed.is_err());
        assert_eq!(std::fs::read_to_string(&secrets).unwrap(), original, "the old model now reads the uncommitted credential");
        set_secret(&config, &secrets, "model.api_key", "openai.api_key", "new credential").unwrap();
        assert!(std::fs::read_to_string(secrets).unwrap().contains("new credential"));
    }


    #[test]
    fn a_setting_written_into_the_reference_file_goes_below_its_header() {
        let dir = Dir::new("reference-header");
        let path = dir.join("config.toml");
        let reference = crate::setup::silent::reference_config();
        std::fs::write(&path, &reference).unwrap();
        set(&path, "update.mode", Setting::Str("automatic".into())).unwrap();
        set(&path, "model.id", Setting::Str("a".into())).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        let first = reference.lines().next().unwrap();
        assert!(written.starts_with(first), "the file no longer opens with its header:\n{written}");
        assert!(written.starts_with(&reference), "the reference text was moved or changed:\n{}", &written[..written.len().min(400)]);
        assert!(written.contains("[update]\nmode = \"automatic\"") && written.contains("id = \"a\""), "the settings were not written:\n{written}");
        assert!(written.parse::<DocumentMut>().is_ok());
    }

    fn a_pid_nobody_holds() -> u32 {
        let pid = 4_194_303;
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists(), "the control failed: pid {pid} is alive here");
        pid
    }

    #[test]
    fn a_temp_a_dead_writer_left_beside_the_file_is_removed_by_the_next_save() {
        let dir = Dir::new("dead-writer-temp");
        let path = dir.join("config.toml");
        std::fs::write(&path, "[model]\nid = \"a\"\n").unwrap();
        let left = dir.join(&format!("config.toml.tmp.{}.0", a_pid_nobody_holds()));
        std::fs::write(&left, "api_key = \"what the interrupted save held\"\n").unwrap();
        set(&path, "model.id", Setting::Str("b".into())).expect("a save beside a dead writer's temp was refused");
        assert!(!left.exists(), "the temp a dead writer left, holding the file's contents, is still beside it");
        assert!(std::fs::read_to_string(&path).unwrap().contains("\"b\""));
    }

    #[test]
    fn a_temp_left_under_this_processes_pid_by_an_earlier_one_does_not_refuse_the_save() {
        let dir = Dir::new("reused-pid-temp");
        let path = dir.join("config.toml");
        std::fs::write(&path, "[model]\nid = \"a\"\n").unwrap();
        let next = TEMP_NONCE.load(std::sync::atomic::Ordering::Relaxed);
        for nonce in next..next + 512 {
            std::fs::write(dir.join(&format!("config.toml.tmp.{}.{nonce}", std::process::id())), "left\n").unwrap();
        }
        set(&path, "model.id", Setting::Str("b".into()))
            .expect("a save was refused by a temp an earlier process with this pid left");
        assert!(std::fs::read_to_string(&path).unwrap().contains("\"b\""));
    }

    struct Dir(std::path::PathBuf);

    impl Dir {
        fn new(name: &str) -> Dir {
            let root = crate::storage::scratch::root().join(format!(
                "resolute-edit-{}-{}-{:?}",
                name,
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            Dir(root)
        }
        fn join(&self, name: &str) -> std::path::PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn several_keys_are_written_together_and_the_rest_of_the_file_is_kept() {
        let dir = Dir::new("set-many");
        let file = dir.join("config.toml");
        std::fs::write(&file, "# kept\n[display]\ntheme = \"dark\"\n").unwrap();
        set_many(&file, vec![("backup.enabled", Setting::Bool(true)), ("backup.keep", Setting::Int(3)), ("backup.days", Setting::StrArray(vec!["mon".into()]))]).unwrap();
        let held = read(&file);
        for wanted in ["# kept", "theme = \"dark\"", "enabled = true", "keep = 3", "days = [\"mon\"]"] {
            assert!(held.contains(wanted), "{wanted} is missing from:\n{held}");
        }
        assert!(set_many(&file, vec![("", Setting::Bool(true))]).is_err(), "an empty key was written");
        assert_eq!(read(&file), held, "a refused write changed the file");
    }

    fn a_home_with_a_stored_credential(dir: &Dir, config: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let config_file = dir.join("config.toml");
        let secrets_file = dir.join("secrets.toml");
        std::fs::write(&config_file, config).unwrap();
        std::fs::write(
            &secrets_file,
            "[model]\napi_key = \"tk-stored-8821\"\n",
        )
        .unwrap();
        (config_file, secrets_file)
    }

    #[test]
    fn a_file_whose_presence_cannot_be_checked_is_not_edited_as_absent() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Dir::new("presence");
        let sealed = dir.join("sealed");
        std::fs::create_dir_all(&sealed).unwrap();
        let config = sealed.join("config.toml");
        std::fs::write(&config, "a = 1\n").unwrap();
        assert!(unset(&dir.join("absent.toml"), "a").is_ok(), "the control failed");
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o600)).unwrap();
        let readable_anyway = config.try_exists().is_ok();
        let unset_sealed = unset(&config, "a");
        let dropped_sealed = drop_array_entries(&config, "grants", &|_| true);
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o700)).unwrap();

        let link = dir.join("link.toml");
        std::os::unix::fs::symlink(dir.join("nowhere.toml"), &link).unwrap();
        let through_a_dangling_link = set(&link, "a", Setting::Int(2));
        let still_a_link = std::fs::symlink_metadata(&link).is_ok_and(|meta| meta.file_type().is_symlink());
        if readable_anyway {
            crate::enforcement::stood_down(
                "a directory this account may not search",
                Some("this account opened a mode-000 path, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        assert!(unset_sealed.is_err(), "an unset over a file it could not check was reported done");
        assert!(dropped_sealed.is_err(), "a drop over a file it could not check was reported done");
        assert!(
            through_a_dangling_link.is_err() && still_a_link,
            "a dangling link was written over as a fresh file: {through_a_dangling_link:?}"
        );
    }

    #[test]
    fn a_credential_is_not_written_while_the_file_that_names_its_store_cannot_be_read() {
        let dir = Dir::new("undeclared");
        let (config_file, secrets_file) = a_home_with_a_stored_credential(&dir, "[secrets\nnot TOML\n");
        let before = std::fs::read(&secrets_file).unwrap();
        let written = set_secret(&config_file, &secrets_file, "model.api_key", "model.api_key", "tk-new-1");
        assert!(
            written.as_ref().is_err_and(|err| err.message().contains("config.toml")),
            "a credential was written while the declaration of its store could not be read: {written:?}"
        );
        assert_eq!(std::fs::read(&secrets_file).unwrap(), before, "the store was changed");

        let (config_file, secrets_file) = a_home_with_a_stored_credential(&dir, "");
        set_secret(&config_file, &secrets_file, "model.api_key", "model.api_key", "tk-new-1")
            .expect("the control failed");
    }

    #[test]
    fn a_missing_file_is_created_with_the_key() {
        let dir = Dir::new("create");
        let path = dir.join("config.toml");
        set(&path, "web.search.provider", Setting::Str("tavily".into())).unwrap();
        let text = read(&path);
        assert!(text.contains("[web.search]"), "{text}");
        assert!(text.contains("provider = \"tavily\""), "{text}");
    }

    #[test]
    fn the_comments_on_the_key_being_set_survive_its_new_value() {
        let dir = Dir::new("own-comments");
        let path = dir.join("config.toml");
        std::fs::write(&path, "# shared box: keep this low\nmax_turns = 20   # agreed with ops\n").unwrap();
        set(&path, "max_turns", Setting::Int(50)).unwrap();
        let text = read(&path);
        assert!(text.contains("max_turns = 50"), "the control failed: the value was not written: {text}");
        assert!(
            text.contains("# shared box: keep this low") && text.contains("# agreed with ops"),
            "setting a key deleted the comments the operator wrote on it:\n{text}"
        );
    }

    #[test]
    fn comments_and_unrelated_keys_survive_a_write() {
        let dir = Dir::new("comments");
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "# a note, do not delete\ndefault_mode = \"deep-reasoning\"\n\n[web]\ntimeout_secs = 45\n",
        )
        .unwrap();

        set(&path, "web.search.provider", Setting::Str("exa".into())).unwrap();

        let text = read(&path);
        assert!(
            text.contains("# a note, do not delete"),
            "comment lost:\n{text}"
        );
        assert!(text.contains("default_mode = \"deep-reasoning\""), "{text}");
        assert!(text.contains("timeout_secs = 45"), "{text}");
        assert!(text.contains("provider = \"exa\""), "{text}");
    }

    #[test]
    fn setting_an_existing_key_replaces_rather_than_duplicates() {
        let dir = Dir::new("replace");
        let path = dir.join("config.toml");
        set(&path, "web.search.provider", Setting::Str("exa".into())).unwrap();
        set(&path, "web.search.provider", Setting::Str("tavily".into())).unwrap();
        let text = read(&path);
        assert_eq!(text.matches("provider").count(), 1, "{text}");
        assert!(text.contains("tavily"), "{text}");
    }

    #[test]
    fn every_setting_type_round_trips_through_the_loader() {
        let dir = Dir::new("types");
        let path = dir.join("config.toml");
        set(&path, "web.timeout_secs", Setting::Int(90)).unwrap();
        set(&path, "plan_approval", Setting::Bool(true)).unwrap();
        set(
            &path,
            "network.egress_allowlist",
            Setting::StrArray(vec!["api.tavily.com:443".into()]),
        )
        .unwrap();

        let text = read(&path);
        let cfg = crate::config::from_str_for_test(&text);
        assert_eq!(
            cfg.get("web.timeout_secs").unwrap().node.as_integer(),
            Some(90)
        );
        assert_eq!(cfg.get("plan_approval").unwrap().node.as_bool(), Some(true));
        assert_eq!(
            cfg.get("network.egress_allowlist")
                .unwrap()
                .node
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn a_secret_goes_to_the_secrets_file_and_leaves_a_reference() {
        let dir = Dir::new("secret");
        let config = dir.join("config.toml");
        let secrets = dir.join("secrets.toml");

        set_secret(
            &config,
            &secrets,
            "web.search.api_key",
            "web.api_key",
            "tvly-live-key",
        )
        .unwrap();

        let config_text = read(&config);
        assert!(
            config_text.contains("secrets:web.api_key"),
            "config should hold a reference:\n{config_text}"
        );
        assert!(
            !config_text.contains("tvly-live-key"),
            "the key itself must never enter config.toml:\n{config_text}"
        );
        assert!(read(&secrets).contains("tvly-live-key"));
    }

    #[cfg(unix)]
    #[test]
    fn the_secrets_file_is_not_readable_by_anyone_else() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Dir::new("mode");
        let config = dir.join("config.toml");
        let secrets = dir.join("secrets.toml");
        set_secret(&config, &secrets, "a.api_key", "a.api_key", "v").unwrap();
        let mode = std::fs::metadata(&secrets).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "secrets.toml mode was {mode:o}");
    }

    #[test]
    fn an_unparseable_file_is_refused_rather_than_overwritten() {
        let dir = Dir::new("broken");
        let path = dir.join("config.toml");
        std::fs::write(&path, "this is [not valid toml\n").unwrap();
        let err = set(&path, "a.b", Setting::Str("c".into())).unwrap_err();
        assert!(err.message().contains("not valid TOML"), "{err}");
        assert_eq!(
            read(&path),
            "this is [not valid toml\n",
            "the file was rewritten"
        );
    }

    #[test]
    fn unset_removes_a_key_and_tolerates_a_missing_one() {
        let dir = Dir::new("unset");
        let path = dir.join("config.toml");
        set(&path, "web.search.api_key", Setting::Str("x".into())).unwrap();
        unset(&path, "web.search.api_key").unwrap();
        assert!(!read(&path).contains("api_key"));
        unset(&path, "web.search.api_key").unwrap();
        unset(&path, "nothing.here").unwrap();
    }

    #[test]
    fn unsetting_the_last_key_under_a_table_takes_the_table_with_it() {
        let dir = Dir::new("empty");
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "[plugins.confinement]\none = \"unconfined\"\ntwo = \"confined\"\n",
        )
        .unwrap();

        unset(&path, "plugins.confinement.one").unwrap();
        let body = std::fs::read_to_string(&path).unwrap();
        assert!(
            body.contains("[plugins.confinement]") && body.contains("two"),
            "a table that still holds something was taken away: {body}"
        );

        unset(&path, "plugins.confinement.two").unwrap();
        let body = std::fs::read_to_string(&path).unwrap();
        assert!(
            !body.contains("plugins"),
            "a table left holding nothing stays in the operator's configuration: {body}"
        );
    }

    #[test]
    fn entries_named_by_a_predicate_are_dropped_and_their_neighbors_are_not() {
        let dir = Dir::new("drop");
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "[[grants]]\ntool = \"mcp__one__a\"\nscope = \"*\"\n\n\
             [[grants]]\ntool = \"Bash\"\nscope = \"*\"\n",
        )
        .unwrap();

        let dropped =
            drop_array_entries(&path, "grants", &|tool| tool.starts_with("mcp__one__")).unwrap();
        assert_eq!(dropped, 1);
        let body = std::fs::read_to_string(&path).unwrap();
        assert!(!body.contains("mcp__one__a"), "{body}");
        assert!(body.contains("Bash"), "a neighbor went with it: {body}");

        let dropped = drop_array_entries(&path, "grants", &|tool| tool == "Bash").unwrap();
        assert_eq!(dropped, 1);
        let body = std::fs::read_to_string(&path).unwrap();
        assert!(
            !body.contains("grants"),
            "an array left holding nothing stays: {body}"
        );
    }

    #[test]
    fn an_array_entry_is_edited_by_id_and_its_neighbors_are_untouched() {
        let dir = Dir::new("array");
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "# my rules\n\
             [[mcp_relay]]\n\
             id = \"one\"\n\
             source = \"a\"\n\
             target = \"b\"\n\n\
             [[mcp_relay]]\n\
             id = \"two\"\n\
             source = \"c\"\n\
             target = \"d\"\n",
        )
        .unwrap();

        set_in_array_entry(&path, "mcp_relay", "two", "enabled", Setting::Bool(true)).unwrap();
        let text = read(&path);
        assert!(text.contains("# my rules"), "the comment was lost");
        let two = text.split("id = \"two\"").nth(1).unwrap();
        assert!(two.contains("enabled = true"), "{text}");
        let one = text
            .split("id = \"one\"")
            .nth(1)
            .unwrap()
            .split("[[mcp_relay]]")
            .next()
            .unwrap();
        assert!(
            !one.contains("enabled"),
            "the wrong entry was edited: {text}"
        );

        set_in_array_entry(&path, "mcp_relay", "two", "enabled", Setting::Bool(false)).unwrap();
        assert!(read(&path).contains("enabled = false"));
    }

    #[test]
    fn enabling_a_rule_that_is_not_there_is_an_error_not_a_new_rule() {
        let dir = Dir::new("array-missing");
        let path = dir.join("config.toml");
        std::fs::write(&path, "[[mcp_relay]]\nid = \"one\"\n").unwrap();
        let err = set_in_array_entry(&path, "mcp_relay", "ghost", "enabled", Setting::Bool(true))
            .unwrap_err();
        assert!(err.message().contains("ghost"), "{err}");
        assert!(!read(&path).contains("enabled"));

        let empty = dir.join("empty.toml");
        std::fs::write(&empty, "a = 1\n").unwrap();
        assert!(
            set_in_array_entry(&empty, "mcp_relay", "one", "enabled", Setting::Bool(true)).is_err()
        );
    }

    #[test]
    fn no_temp_file_is_left_behind() {
        let dir = Dir::new("temp");
        let path = dir.join("config.toml");
        set(&path, "a", Setting::Str("b".into())).unwrap();
        let leftovers: Vec<_> = std::fs::read_dir(&dir.0)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temp file left behind");
    }

    #[test]
    fn concurrent_writers_each_land_and_the_file_still_parses() {
        let dir = Dir::new("concurrent");
        let path = dir.join("config.toml");
        std::fs::write(&path, "[model]\nid = \"held\"\n").unwrap();
        let keys = [
            "daemon.log_level",
            "daemon.log_path",
            "display.follow_the_latest",
            "display.color",
            "limits.turn",
            "limits.session",
        ];
        std::thread::scope(|scope| {
            for key in keys {
                let path = path.clone();
                scope.spawn(move || {
                    set(&path, key, Setting::Str(key.into())).unwrap();
                });
            }
        });
        let text = read(&path);
        text.parse::<DocumentMut>().unwrap_or_else(|e| {
            panic!(
                "six writers left the file unparseable, and every command that reads it \
                 refuses until it is repaired by hand: {e}\n{text}"
            )
        });
        for key in keys {
            assert!(
                text.contains(&format!("\"{key}\"")),
                "`{key}` was written and then overwritten by a writer that had read the \
                 file before it landed: {text}"
            );
        }
        assert!(
            text.contains("held"),
            "a setting nobody touched was lost: {text}"
        );
    }

    #[test]
    fn the_secrets_hold_outlives_the_reference_written_beside_it() {
        let source = include_str!("edit.rs");
        let body = source
            .split("fn set_secret_checked(")
            .nth(1)
            .expect("the secret writer");
        let held = body.find("write_lock(secrets_file)").expect("the secrets hold");
        let reference = body.find("commit(config_file").expect("the reference written beside it");
        assert!(held < reference, "the hold is taken after the reference is written");
        let mut depth = 0i32;
        let mut lowest = 0i32;
        for ch in body[held..reference].chars() {
            match ch {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            lowest = lowest.min(depth);
        }
        assert_eq!(
            lowest, 0,
            "the hold on the secrets file is released before the reference to that \
             secret is written, so a stop between the two leaves a credential on disk \
             that nothing points at"
        );
    }

    #[test]
    fn two_writers_never_share_one_temporary_file() {
        let path = Path::new("/somewhere/config.toml");
        let first = temp_beside(path).unwrap();
        let second = temp_beside(path).unwrap();
        assert_ne!(
            first, second,
            "both writers open the same temporary file, so one truncates what the other \
             is writing and the rename installs the mixture"
        );
        assert_eq!(first.parent(), path.parent());
    }
}

#[cfg(test)]
mod symlink_refusal_gate {
    #[test]
    fn both_configuration_writers_preserve_the_operators_link() {
        let root = crate::storage::scratch::root().join(format!("config-link-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let target = root.join("target.toml");
        let path = root.join("config.toml");
        std::fs::write(&target, "[model]\nbackend = \"openai\"\nid = \"old\"\n").unwrap();
        let mut refused = Vec::new();
        for setup in [false, true] {
            let _ = std::fs::remove_file(&path);
            std::os::unix::fs::symlink(&target, &path).unwrap();
            let error = if setup {
                crate::setup::write_link_gate(&crate::storage::Layout::at(&root)).err().map(|e| e.to_string())
            } else {
                super::set(&path, "model.id", super::Setting::Str("new".into())).err().map(|e| e.to_string())
            };
            refused.push((setup, error, std::fs::symlink_metadata(&path).unwrap().file_type().is_symlink()));
            assert!(std::fs::read_to_string(&target).unwrap().contains("old"));
        }
        std::fs::remove_dir_all(root).unwrap();
        for (setup, error, link) in refused {
            assert!(link && error.as_ref().is_some_and(|error| error.contains("operator") && error.contains("symbolic link")), "setup={setup}, link={link}, error={error:?}");
        }
    }
}

#[cfg(test)]
mod linked_configuration_rows {
    #[test]
    fn project_link_placed_before_rename_is_preserved() {
        let root = crate::storage::scratch::root().join(format!("project-rename-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let directory = std::fs::File::open(&root).unwrap();
        let config = root.join("config.toml");
        std::fs::write(&config, "model = \"before\"\n").unwrap();
        let target = root.join("missing-target");
        let result = super::edit_project_checked(&directory, "model", Some(super::Setting::Str("after".into())), &|| {
            std::fs::remove_file(&config).unwrap();
            std::os::unix::fs::symlink(&target, &config).unwrap();
        });
        let link = std::fs::read_link(&config);
        let leftovers = std::fs::read_dir(&root).unwrap().filter_map(Result::ok).any(|entry| entry.file_name().to_string_lossy().contains(".tmp."));
        std::fs::remove_dir_all(&root).unwrap();
        assert!(result.expect_err("rename replaced a newly placed project link").to_string().contains("operator must edit its target directly"));
        assert_eq!(link.unwrap(), target);
        assert!(!leftovers, "refused project edit left staged configuration behind");
    }

    #[test]
    fn project_link_refusal_uses_the_held_directory() {
        let root = crate::storage::scratch::root().join(format!("project-{}", std::process::id()));
        let original = root.join("original");
        let moved = root.join("moved");
        std::fs::create_dir_all(&original).unwrap();
        let directory = std::fs::File::open(&original).unwrap();
        std::fs::rename(&original, &moved).unwrap();
        std::fs::create_dir(&original).unwrap();
        std::fs::write(original.join("config.toml"), "operator = true\n").unwrap();
        let target = root.join("missing-target");
        std::os::unix::fs::symlink(&target, moved.join("config.toml")).unwrap();
        let result = super::edit_project(&directory, "model", Some(super::Setting::Str("changed".into())));
        let link = std::fs::read_link(moved.join("config.toml"));
        let decoy = std::fs::read_to_string(original.join("config.toml")).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        let why = result.expect_err("project configuration link was replaced").to_string();
        assert!(why.contains("operator must edit its target directly"), "{why}");
        assert_eq!(link.unwrap(), target);
        assert_eq!(decoy, "operator = true\n");
    }
}

#[cfg(test)]
mod project_configuration_read_budget_tests {
    #[test]
    fn oversized_project_configuration_is_preserved_without_editing() {
        let root = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("config.toml");
        let body = format!("# {}\n", "x".repeat(crate::config::load::CONFIG_FILE_MOST as usize));
        std::fs::write(&path, &body).unwrap();
        let directory = std::fs::File::open(&root).unwrap();
        let result = super::edit_project(&directory, "max_turns", Some(super::Setting::Int(3)));
        let preserved = std::fs::read_to_string(path).unwrap() == body;
        std::fs::remove_dir_all(root).unwrap();
        assert!(result.is_err() && preserved, "an oversized project configuration was read and replaced");
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn editable_configuration_refuses_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"value = 1\n", |path| {
            assert!(open(path).map_err(|why| why.to_string())?.contains_key("value"));
            Ok(())
        });
    }

    #[test]
    fn comment_only_detection_finishes_on_a_fifo() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"# retained\n", |path, fifo| {
            let doc: DocumentMut = "value = 1\n# retained\n".parse().unwrap();
            let rendered = rendered_below_a_comment_only_file(path, &doc);
            assert!(rendered.contains("value = 1"));
            if !fifo { assert!(rendered.contains("# retained")); }
        });
    }
}

#[cfg(test)]
mod complete_model_tests {
    use super::*;

    #[test]
    fn model_connection_edits_require_an_id_and_keep_the_previous_file_on_refusal() {
        let root = crate::storage::scratch::root().join(format!("model-complete-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&root).unwrap();
        with_model_system(&root.join("missing-system.toml"), || {
            let path = root.join("config.toml");
            for key in ["model.backend", "model.base_url"] {
                let _ = std::fs::remove_file(&path);
                assert!(set(&path, key, Setting::Str("connection".into())).is_err());
                assert!(!path.exists());
            }
            set_many(&path, vec![("model.backend", Setting::Str("ollama".into())), ("model.id", Setting::Str("served".into()))]).unwrap();
            let before = std::fs::read_to_string(&path).unwrap();
            assert!(unset(&path, "model.id").is_err());
            assert!(set(&path, "model.id", Setting::Str(" ".into())).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
            set(&path, "model.base_url", Setting::Str("http://localhost:11434/v1".into())).unwrap();
            unset(&path, "model").unwrap();
            std::fs::remove_dir_all(root).unwrap();
        });
    }
    #[test]
    fn incomplete_defaults_can_be_detached_but_complete_defaults_cannot_lose_their_id() {
        let root = crate::storage::scratch::root().join(format!("model-detach-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&root).unwrap();
        with_model_system(&root.join("missing-system.toml"), || {
            let path = root.join("config.toml");
            for (first, second) in [("model.backend", "model.base_url"), ("model.base_url", "model.backend")] {
                std::fs::write(&path, "[model]\nbackend = \"ollama\"\nbase_url = \"http://localhost/v1\"\n").unwrap();
                unset(&path, first).unwrap();
                unset(&path, second).unwrap();
            }
            set_many(&path, vec![("model.backend", Setting::Str("ollama".into())), ("model.id", Setting::Str("served".into()))]).unwrap();
            let before = std::fs::read_to_string(&path).unwrap();
            assert!(unset(&path, "model.id").unwrap_err().caller_can_fix());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
            std::fs::remove_dir_all(root).unwrap();
        });
    }

}

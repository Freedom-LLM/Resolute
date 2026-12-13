use std::path::{Path, PathBuf};

pub const FILE: &str = "plugins.lock";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pin {
    pub name: String,
    pub version: String,
    pub source: String,
    pub sha256: String,
    pub key: String,
    pub files: Vec<FilePin>,
    pub found_at_upgrade: Option<Vec<FilePin>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilePin {
    pub path: String,
    pub sha256: String,
}

pub fn path_under(root: &Path) -> PathBuf {
    root.join(FILE)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unreadable;

impl std::fmt::Display for Unreadable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{FILE} is there and cannot be read, so what a plugin came from cannot \
             be told from what it did not"
        )
    }
}

pub fn read(path: &Path) -> Result<Vec<Pin>, Unreadable> {
    match read_each_entry(path)? {
        (pins, faults) if faults.is_empty() => Ok(pins),
        _ => Err(Unreadable),
    }
}

pub fn read_each_entry(path: &Path) -> Result<EntriesRead, Unreadable> {
    parse_each_entry(&the_record_as_written(path)?)
}

fn the_record_as_written(path: &Path) -> Result<String, Unreadable> {
    match crate::storage::atomic::read_regular_text(path) {
        Ok(body) => Ok(body),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(_) => Err(Unreadable),
    }
}

fn with_found_at_upgrade_in_place(body: &str, recorded: &Pin) -> Option<String> {
    let mut document = body.parse::<toml_edit::DocumentMut>().ok()?;
    let entries = document.get_mut("plugin")?.as_array_of_tables_mut()?;
    let table = entries.iter_mut().find(|table| {
        table.get("name").and_then(|item| item.as_str()) == Some(recorded.name.as_str())
            && table.get("version").and_then(|item| item.as_str()) == Some(recorded.version.as_str())
    })?;
    table.insert("found_at_upgrade", toml_edit::value(file_pin_values(recorded.found_at_upgrade.as_deref().unwrap_or_default())));
    Some(document.to_string())
}

pub fn parse(body: &str) -> Result<Vec<Pin>, Unreadable> {
    match parse_each_entry(body)? {
        (pins, faults) if faults.is_empty() => Ok(pins),
        _ => Err(Unreadable),
    }
}

pub type EntriesRead = (Vec<Pin>, Vec<(String, String)>);

fn parse_each_entry(body: &str) -> Result<EntriesRead, Unreadable> {
    if body.trim().is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let Ok(document) = body.parse::<toml_edit::DocumentMut>() else {
        return Err(Unreadable);
    };
    let Some(entries) = document
        .get("plugin")
        .and_then(|item| item.as_array_of_tables())
    else {
        return Err(Unreadable);
    };
    let mut pins = Vec::new();
    let mut faults = Vec::new();
    for table in entries {
        let field = |key: &str| {
            table
                .get(key)
                .and_then(|item| item.as_str())
                .unwrap_or_default()
                .to_string()
        };
        let name = field("name");
        if name.is_empty() {
            return Err(Unreadable);
        }
        let Ok(files) = table.get("files").map(parse_file_pins).transpose() else {
            faults.push((name, "its `files` list holds an item that is not a path and a digest".to_string()));
            continue;
        };
        let files = files.unwrap_or_default();
        let Ok(found_at_upgrade) = table.get("found_at_upgrade").map(parse_file_pins).transpose() else {
            faults.push((name, "its `found_at_upgrade` list holds an item that is not a path and a digest".to_string()));
            continue;
        };
        let pin = Pin {
            name,
            version: field("version"),
            source: field("source"),
            sha256: field("sha256"),
            key: field("key"),
            files,
            found_at_upgrade,
        };
        if pin.version.is_empty() {
            faults.push((pin.name, "it names no version".to_string()));
            continue;
        }
        pins.push(pin);
    }
    Ok((pins, faults))
}

fn parse_file_pins(item: &toml_edit::Item) -> Result<Vec<FilePin>, Unreadable> {
    item.as_array().ok_or(Unreadable)?.iter().map(|entry| {
        let table = entry.as_inline_table()?;
        let at = |key: &str| table.get(key)?.as_str().map(str::to_string);
        Some(FilePin { path: at("path")?, sha256: at("sha256")? })
    }).collect::<Option<Vec<FilePin>>>().ok_or(Unreadable)
}

fn file_pin_values(files: &[FilePin]) -> toml_edit::Array {
    let mut held = toml_edit::Array::new();
    for file in files {
        let mut one = toml_edit::InlineTable::new();
        one.insert("path", file.path.clone().into());
        one.insert("sha256", file.sha256.clone().into());
        held.push(toml_edit::Value::InlineTable(one));
    }
    held
}

pub fn render(pins: &[Pin]) -> String {
    let mut document = toml_edit::DocumentMut::new();
    let mut tables = toml_edit::ArrayOfTables::new();
    for pin in pins {
        let mut table = toml_edit::Table::new();
        table["name"] = toml_edit::value(pin.name.clone());
        table["version"] = toml_edit::value(pin.version.clone());
        table["source"] = toml_edit::value(pin.source.clone());
        table["sha256"] = toml_edit::value(pin.sha256.clone());
        table["key"] = toml_edit::value(pin.key.clone());
        if !pin.files.is_empty() {
            table["files"] = toml_edit::value(file_pin_values(&pin.files));
        }
        if let Some(found) = &pin.found_at_upgrade {
            table["found_at_upgrade"] = toml_edit::value(file_pin_values(found));
        }
        tables.push(table);
    }
    document["plugin"] = toml_edit::Item::ArrayOfTables(tables);
    document.to_string()
}

pub fn with(pins: &[Pin], recorded: Pin) -> Vec<Pin> {
    let mut out: Vec<Pin> = pins
        .iter()
        .filter(|pin| !(pin.name == recorded.name && pin.version == recorded.version))
        .cloned()
        .collect();
    out.push(recorded);
    out.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    out
}

pub fn pinned<'a>(pins: &'a [Pin], name: &str, version: &str) -> Option<&'a Pin> {
    pins.iter()
        .find(|pin| pin.name == name && pin.version == version)
}

pub fn key_accepted_for<'a>(pins: &'a [Pin], name: &str) -> Option<&'a str> {
    pins.iter()
        .find(|pin| pin.name == name && !pin.key.is_empty())
        .map(|pin| pin.key.as_str())
}

pub fn held_to_key(pins: &[Pin], name: &str, key: &str) -> Vec<Pin> {
    pins.iter()
        .map(|pin| {
            if pin.name == name {
                Pin {
                    key: key.to_string(),
                    ..pin.clone()
                }
            } else {
                pin.clone()
            }
        })
        .collect()
}

pub fn write_every_pin(
    path: &Path,
    pins: &[Pin],
    _policy: crate::storage::perms::Policy,
) -> std::io::Result<()> {
    crate::storage::atomic::write_replace(
        path,
        render(pins).as_bytes(),
        crate::storage::perms::Policy::default(),
        crate::storage::perms::Class::Data,
    )
}

pub fn forget(
    path: &Path,
    name: &str,
    policy: crate::storage::perms::Policy,
) -> std::io::Result<()> {
    let held = crate::storage::lock::exclusive(path);
    if !held.was_taken() {
        return Err(std::io::Error::other(format!(
            "another install is holding {FILE}"
        )));
    }
    let pins = read(path).map_err(|unreadable| {
        std::io::Error::other(format!("{unreadable}, so nothing was forgotten in it"))
    })?;
    let kept: Vec<Pin> = pins.into_iter().filter(|pin| pin.name != name).collect();
    write_every_pin(path, &kept, policy)
}

pub fn file_digests(dir: &Path) -> std::io::Result<Vec<FilePin>> {
    let mut files = Vec::new();
    collect(dir, dir, &crate::storage::listing::HeldFolder::opened_at(dir)?, 0, &mut files)?;
    files.sort();
    let mut out = Vec::new();
    for (relative, bytes) in files {
        out.push(FilePin {
            path: relative.to_string_lossy().to_string(),
            sha256: crate::events::log::sha256_hex(&bytes),
        });
    }
    Ok(out)
}

fn changed_recorded_file(dir: &Path, files: &[FilePin]) -> Option<String> {
    files.iter().find_map(|file| {
        let now = crate::storage::atomic::read_regular(dir.join(&file.path))
            .map(|bytes| crate::events::log::sha256_hex(&bytes));
        match now {
            Ok(digest) if digest == file.sha256 => None,
            Ok(_) => Some(file.path.clone()),
            Err(_) => Some(file.path.clone()),
        }
    })
}

#[derive(Debug, PartialEq)]
pub enum NotAsInstalled {
    File(String),
    Unreadable(String),
}

pub fn what_is_not_as_installed(dir: &Path, files: &[FilePin]) -> Option<NotAsInstalled> {
    if let Some(changed) = changed_recorded_file(dir, files) { return Some(NotAsInstalled::File(changed)); }
    match file_digests(dir) {
        Ok(current) => current.into_iter().find(|file| !files.contains(file)).map(|file| NotAsInstalled::File(file.path)),
        Err(why) => Some(NotAsInstalled::Unreadable(format!("the complete installed file set ({why})"))),
    }
}


pub(crate) fn record_files_found_at_upgrade(
    layout: &crate::storage::Layout,
    dir: &Path,
    pin: &Pin,
    unconfined: bool,
    policy: crate::storage::perms::Policy,
) -> Result<Pin, String> {
    if pin.found_at_upgrade.is_some() { return Ok(pin.clone()); }
    let path = path_under(layout.root());
    let held = crate::storage::lock::exclusive(&path);
    if !held.was_taken() {
        return Err(format!("`{}` was not loaded: its upgrade file record could not be held. Retry discovery after the install using {} finishes.", pin.name, path.display()));
    }
    let body = the_record_as_written(&path).map_err(|why| format!("{why}; upgrade files were not recorded and `{}` was not loaded.", pin.name))?;
    let (pins, faults) = parse_each_entry(&body).map_err(|why| format!("{why}; upgrade files were not recorded and `{}` was not loaded.", pin.name))?;
    if let Some((_, why)) = faults.iter().find(|(faulted, _)| *faulted == pin.name) {
        return Err(format!("`{}` was not loaded: its record in {} is damaged ({why}), so upgrade files were not recorded.", pin.name, path.display()));
    }
    if pinned(&pins, &pin.name, &pin.version) != Some(pin) {
        return Err(format!("`{}` was not loaded: its install record changed during upgrade discovery. Start a new session to discover that installation.", pin.name));
    }
    if changed_recorded_file(dir, &pin.files).is_some() { return Ok(pin.clone()); }
    let current = file_digests(dir).map_err(|why| format!("`{}` was not loaded: its complete file set could not be read ({why}). The operator must make its files readable before retrying.", pin.name))?;
    let found: Vec<FilePin> = current.into_iter().filter(|file| !pin.files.iter().any(|installed| installed.path == file.path)).collect();
    if (!unconfined && !found.is_empty()) || found.iter().any(|file| file.path == crate::storage::PLUGIN_PRIVATE_ROOT) {
        return Ok(pin.clone());
    }
    let recorded = Pin { found_at_upgrade: Some(found.clone()), ..pin.clone() };
    let written = match with_found_at_upgrade_in_place(&body, &recorded) {
        Some(updated) => crate::storage::atomic::write_replace(&path, updated.as_bytes(), crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data),
        None if faults.is_empty() => write_every_pin(&path, &with(&pins, recorded.clone()), policy),
        None => {
            return Err(format!(
                "`{}` was not loaded: its upgrade files could not be recorded in place in {}, and rewriting that file whole would drop the damaged entries it holds for {}. Repair or remove those entries, or restore {} from a backup.",
                pin.name,
                path.display(),
                faults.iter().map(|(faulted, _)| format!("`{faulted}`")).collect::<Vec<_>>().join(", "),
                path.display()
            ));
        }
    };
    if let Err(why) = written {
        if !found.is_empty() {
            return Err(format!("`{}` was not loaded: files found at upgrade could not be recorded in {} ({why}). The operator must repair that record's permissions before retrying.", pin.name, path.display()));
        }
        static WARNED: std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeSet<(PathBuf,String)>>> = std::sync::OnceLock::new();
        let key=(layout.root().to_path_buf(),render(std::slice::from_ref(pin)));
        let first=WARNED.get_or_init(Default::default).lock().unwrap_or_else(|poisoned|poisoned.into_inner()).insert(key);
        if first {
            let notice=format!("Plugin `{}` loaded: no additional files were found at upgrade, but its empty file record could not be written to {} ({why}). The operator must repair the record's write access; later discoveries will check the files again.",pin.name,path.display());
            crate::output::tell_whoever_acted(&notice.to_string());
            crate::daemon::log::note(layout,&notice);
        }
        return Ok(recorded);
    }
    if !found.is_empty() {
        let names = found.iter().map(|file| format!("`{}`", file.path)).collect::<Vec<_>>().join(", ");
        let notice = format!("Plugin `{}`: files found at upgrade: {names}. Their current digests were recorded separately from the installed files, not as publisher-verified contents. Later additions or changes still require installing it again.", pin.name);
        crate::output::tell_whoever_acted(&notice.to_string());
        crate::daemon::log::note(layout, &notice);
    }
    Ok(recorded)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Placed {
    Link(String),
    Unlisted(String),
    RuntimeNode { path: String, kind: &'static str },
}

pub fn a_link_placed_after_the_install(dir: &Path) -> Option<Placed> {
    fn walk(root: &Path, dir: &Path, folder: &crate::storage::listing::HeldFolder) -> Option<Placed> {
        let named = |path: &Path| path.strip_prefix(root).unwrap_or(path).display().to_string();
        let names = match folder.names_listed() {
            Ok(names) => names,
            Err(err) => return Some(Placed::Unlisted(format!("{} ({err})", named(dir)))),
        };
        for name in names {
            let name = match name {
                Ok(name) => name,
                Err(err) => return Some(Placed::Unlisted(format!("{} ({err})", named(dir)))),
            };
            let path = dir.join(&name);
            let kind = match folder.kind_of_entry(&name) {
                Ok(kind) => kind,
                Err(err) => return Some(Placed::Unlisted(format!("{} ({err})", named(&path)))),
            };
            if dir == root && name == crate::storage::PLUGIN_PRIVATE_ROOT && kind.is_dir() {
                continue;
            }
            if kind.is_symlink() {
                return Some(Placed::Link(named(&path)));
            }
            if !kind.is_dir() && !kind.is_file() {
                return Some(Placed::RuntimeNode { path: named(&path), kind: runtime_node_kind(kind) });
            }
            if kind.is_dir() {
                let inside = match folder.opened_inside(&name) {
                    Ok(inside) => inside,
                    Err(err) => return Some(Placed::Unlisted(format!("{} ({err})", named(&path)))),
                };
                if let Some(found) = walk(root, &path, &inside) {
                    return Some(found);
                }
            }
        }
        None
    }
    match crate::storage::listing::HeldFolder::opened_at(dir) {
        Ok(folder) => walk(dir, dir, &folder),
        Err(err) => Some(Placed::Unlisted(format!("{} ({err})", dir.display()))),
    }
}

pub fn tree_digest(dir: &Path) -> std::io::Result<String> {
    let mut files = Vec::new();
    collect(dir, dir, &crate::storage::listing::HeldFolder::opened_at(dir)?, 0, &mut files)?;
    files.sort();
    let mut body: Vec<u8> = Vec::new();
    for (relative, bytes) in &files {
        let name = relative.to_string_lossy();
        body.extend_from_slice(&(name.len() as u64).to_be_bytes());
        body.extend_from_slice(name.as_bytes());
        body.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
        body.extend_from_slice(bytes);
    }
    Ok(crate::events::log::sha256_hex(&body))
}

pub(crate) const FOLDERS_DEEP_A_PLUGIN_IS_READ: usize = 32;

pub(crate) const FILES_OF_A_PLUGIN_READ: usize = 10_000;

fn collect(root: &Path, dir: &Path, folder: &crate::storage::listing::HeldFolder, depth: usize, out: &mut Vec<(PathBuf, Vec<u8>)>) -> std::io::Result<()> {
    if depth > FOLDERS_DEEP_A_PLUGIN_IS_READ {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("{} lies more than {FOLDERS_DEEP_A_PLUGIN_IS_READ} folders deep in the plugin code folder, deeper than the install record reads; the plugin's author must keep its files within {FOLDERS_DEEP_A_PLUGIN_IS_READ} folders", dir.display())));
    }
    for name in folder.names_listed()? {
        let name = name?;
        let path = dir.join(&name);
        let kind = folder.kind_of_entry(&name)?;
        if kind.is_symlink() || (dir == root && kind.is_dir() && name == crate::storage::PLUGIN_PRIVATE_ROOT) {
            continue;
        }
        if kind.is_dir() {
            collect(root, &path, &folder.opened_inside(&name)?, depth + 1, out)?;
        } else if kind.is_file() {
            if out.len() >= FILES_OF_A_PLUGIN_READ {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("the plugin code folder {} holds more than {FILES_OF_A_PLUGIN_READ} files, more than the install record reads; the plugin's author must ship fewer files", root.display())));
            }
            let relative = path.strip_prefix(root).unwrap_or(&path);
            if relative.to_str().is_none() {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("{} (a file name that is not UTF-8, shown with replacement characters): the install record cannot hold it", relative.display())));
            }
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut folder.file_inside(&name)?, &mut bytes)?;
            out.push((relative.to_path_buf(), bytes));
        } else {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("{} is a {} in the plugin code folder; a plugin keeps runtime files in .private-root", path.display(), runtime_node_kind(kind))));
        }
    }
    Ok(())
}

fn runtime_node_kind(kind: std::fs::FileType) -> &'static str {
    use std::os::unix::fs::FileTypeExt;
    if kind.is_socket() { "socket" }
    else if kind.is_fifo() { "FIFO" }
    else if kind.is_block_device() { "block device" }
    else if kind.is_char_device() { "character device" }
    else { "non-regular node" }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_plugin_tree_deeper_than_the_record_reads_is_refused_and_says_so() {
        let root = crate::storage::scratch::root().join(format!("plugin-depth-{}", crate::session::live::new_id()));
        let mut shallow = root.join("shallow");
        for _ in 0..super::FOLDERS_DEEP_A_PLUGIN_IS_READ { shallow.push("n"); }
        std::fs::create_dir_all(&shallow).unwrap();
        std::fs::write(shallow.join("kept.py"), "kept").unwrap();
        let mut deep = root.join("deep");
        for _ in 0..=super::FOLDERS_DEEP_A_PLUGIN_IS_READ { deep.push("n"); }
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("hidden.py"), "hidden").unwrap();
        let read = super::tree_digest(&root.join("shallow"));
        let refused = super::tree_digest(&root.join("deep"));
        std::fs::remove_dir_all(&root).unwrap();
        assert!(read.is_ok(), "the control failed: a tree exactly as deep as the record reads was refused: {read:?}");
        let said = refused.map_err(|why| why.to_string());
        assert!(said.as_ref().is_err_and(|why| why.contains("folders deep") && why.contains("author")), "a plugin tree deeper than the record reads was hashed or refused without saying why: {said:?}");
    }

    #[test]
    fn a_plugin_with_exactly_as_many_files_as_the_record_reads_is_not_refused_for_an_entry_it_skips() {
        if crate::sandbox::disk::free_bytes_near(&crate::storage::scratch::root()).unwrap() < 10_500_000_000 {
            crate::enforcement::stood_down("plugin file-count rows", Some("scratch has less than 10.5 GB free"), "these rows after the operator frees scratch space");
            return;
        }
        let root = crate::storage::scratch::root().join(format!("plugin-count-{}", crate::session::live::new_id()));
        let full = root.join("full");
        std::fs::create_dir_all(full.join(crate::storage::PLUGIN_PRIVATE_ROOT)).unwrap();
        for at in 0..super::FILES_OF_A_PLUGIN_READ { std::fs::write(full.join(format!("f{at:05}.py")), "kept").unwrap(); }
        for at in 0..50 { std::os::unix::fs::symlink("f00000.py", full.join(format!("link{at:02}.py"))).unwrap(); }
        let read = super::tree_digest(&full);
        std::fs::write(full.join("zz-one-more.py"), "kept").unwrap();
        let refused = super::tree_digest(&full).map_err(|why| why.to_string());
        std::fs::remove_dir_all(&root).unwrap();
        assert!(read.is_ok(), "a plugin holding exactly {} files was refused because of the links or the private root it never reads: {read:?}", super::FILES_OF_A_PLUGIN_READ);
        assert!(refused.as_ref().is_err_and(|why| why.contains("more than") && why.contains("author")), "the control failed: one file over the limit was read or refused without saying why: {refused:?}");
    }

    #[test]
    fn a_folder_swapped_for_a_link_after_it_is_typed_is_not_entered() {
        let root = crate::storage::scratch::root().join(format!("plugin-swap-{}", crate::session::live::new_id()));
        let plugin = root.join("plugin");
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir_all(plugin.join("lib")).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(plugin.join("lib").join("code.py"), "kept").unwrap();
        std::fs::write(elsewhere.join("planted.py"), "planted").unwrap();
        let clean_before = super::a_link_placed_after_the_install(&plugin);
        let swap = |plugin: &std::path::Path, elsewhere: &std::path::Path| {
            let (lib, elsewhere) = (plugin.join("lib"), elsewhere.to_path_buf());
            move || {
                std::fs::rename(&lib, lib.with_file_name("lib-moved")).unwrap();
                std::os::unix::fs::symlink(&elsewhere, &lib).unwrap();
            }
        };
        let walked = crate::storage::listing::with_a_change_after_typing(&plugin.join("lib"), swap(&plugin, &elsewhere), || super::a_link_placed_after_the_install(&plugin));
        std::fs::remove_file(plugin.join("lib")).unwrap();
        std::fs::rename(plugin.join("lib-moved"), plugin.join("lib")).unwrap();
        let digested = crate::storage::listing::with_a_change_after_typing(&plugin.join("lib"), swap(&plugin, &elsewhere), || super::tree_digest(&plugin));
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(clean_before, None, "the control failed: the plugin folder was not clean before the swap");
        assert!(matches!(walked, Some(super::Placed::Unlisted(_))), "the integrity walk entered a folder swapped for a link after it was typed and reported: {walked:?}");
        assert!(digested.is_err(), "the digest read files through a folder swapped for a link after it was typed: {digested:?}");
    }

    #[test]
    fn a_link_named_past_path_max_is_found_by_the_integrity_walk() {
        use std::os::fd::AsRawFd;
        let (root, deep, name) = crate::storage::listing::a_folder_past_path_max("plugin-link");
        let link = std::ffi::OsString::from("l".repeat(200));
        let held = std::fs::File::open(&deep).unwrap();
        std::os::unix::fs::symlink(&name, std::path::Path::new(&format!("/proc/self/fd/{}", held.as_raw_fd())).join(&link)).unwrap();
        let by_its_whole_path = std::fs::symlink_metadata(deep.join(&link)).map(|_| ()).map_err(|err| err.raw_os_error());
        let placed = super::a_link_placed_after_the_install(&deep);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(by_its_whole_path, Err(Some(libc::ENAMETOOLONG)), "the control failed: the link's whole path is readable from the root, so the row does not reach past PATH_MAX");
        assert_eq!(placed, Some(super::Placed::Link(link.to_string_lossy().into_owned())), "a link placed in a plugin folder under a name past PATH_MAX was not found by the integrity walk");
    }

    #[test]
    fn a_file_set_that_cannot_be_read_is_told_apart_by_its_kind_and_not_its_words() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::storage::scratch::root().join(format!("plugin-unreadable-set-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(dir.join("locked")).unwrap();
        std::fs::set_permissions(dir.join("locked"), std::fs::Permissions::from_mode(0o000)).unwrap();
        let found = super::what_is_not_as_installed(&dir, &[]);
        std::fs::set_permissions(dir.join("locked"), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(matches!(found, Some(super::NotAsInstalled::Unreadable(_))), "a file set that could not be read was not told apart from a changed file: {found:?}");
    }

    #[test]
    fn trust_ledger_keeps_its_mode_under_a_loose_data_policy() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("trust-mode-{}-{:?}", std::process::id(), std::thread::current().id()));
        let path = root.join(super::FILE);
        let policy = crate::storage::perms::Policy::from_config(Some("0640")).unwrap();
        super::write_every_pin(&path, &[pin("example", "1.0.0", "fixture")], policy).unwrap();
        let created = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        super::forget(&path, "example", policy).unwrap();
        let removed = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!([created, removed], [0o600; 2], "a trust ledger must never be writable by the data group");
    }

    use super::*;

    #[test]
    fn a_file_record_the_lock_cannot_read_is_a_lock_that_cannot_be_read() {
        let whole = "[[plugin]]\nname = \"ledger\"\nversion = \"1.0.0\"\nsource = \"/opt/p\"\nsha256 = \"aa\"\nkey = \"\"\n";
        let kept = format!("{whole}files = [{{ path = \"run.sh\", sha256 = \"bb\" }}]\n");
        assert_eq!(
            parse(&kept).map(|pins| pins[0].files.len()),
            Ok(1),
            "the control: a whole file record reads"
        );
        let half = format!("{whole}files = [{{ path = \"run.sh\" }}, {{ path = \"lib.sh\", sha256 = \"cc\" }}]\n");
        assert_eq!(
            parse(&half),
            Err(Unreadable),
            "a file record with no digest was dropped and the lock read as whole"
        );
        let text = format!("{whole}files = \"run.sh\"\n");
        assert_eq!(parse(&text), Err(Unreadable), "a files value that is not a list read as no files");
    }

    #[test]
    fn a_link_the_plugin_made_in_its_private_root_is_its_own_and_one_beside_its_code_is_not() {
        let dir = crate::storage::scratch::root().join(format!(
            "plugin-lock-private-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let private = dir.join(crate::storage::PLUGIN_PRIVATE_ROOT).join("venv").join("bin");
        std::fs::create_dir_all(&private).unwrap();
        std::fs::write(dir.join("server.py"), "code").unwrap();
        std::os::unix::fs::symlink("/usr/bin/python3", private.join("python")).unwrap();
        std::fs::write(private.join("state"), "data").unwrap();
        let in_private = a_link_placed_after_the_install(&dir);
        let digests = file_digests(&dir).unwrap();
        let before = tree_digest(&dir).unwrap();
        std::fs::write(private.join("state"), "changed data").unwrap();
        let after = tree_digest(&dir).unwrap();
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        std::os::unix::fs::symlink("/usr/bin/python3", dir.join("lib").join("python")).unwrap();
        let beside_code = a_link_placed_after_the_install(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(in_private, None, "a link the plugin made in its own private root read as tampering");
        assert_eq!(
            digests.iter().map(|pin| pin.path.as_str()).collect::<Vec<_>>(),
            vec!["server.py"],
            "the plugin's private data was recorded as part of what was installed"
        );
        assert_eq!(before, after, "the plugin's private data changed the installed tree's digest");
        assert!(
            matches!(&beside_code, Some(Placed::Link(at)) if at.contains("lib")),
            "the control: a link placed beside the code passed: {beside_code:?}"
        );
    }

    #[test]
    fn a_directory_the_link_check_cannot_list_is_not_passed_as_clean() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::storage::scratch::root().join(format!(
            "plugin-lock-unlisted-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let hidden = dir.join("lib").join("inner");
        std::fs::create_dir_all(&hidden).unwrap();
        assert_eq!(a_link_placed_after_the_install(&dir), None, "the control: a plain tree is clean");
        std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o000)).unwrap();
        let listable_anyway = std::fs::read_dir(&hidden).is_ok();
        let found = a_link_placed_after_the_install(&dir);
        std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        if listable_anyway {
            crate::enforcement::stood_down(
                "a plugin directory this account cannot list",
                Some("this account lists a mode-000 directory, as root does"),
                "this test as an account other than root",
            );
            return;
        }
        assert!(
            matches!(&found, Some(Placed::Unlisted(at)) if at.contains("inner")),
            "a directory nobody could look inside passed the check for links placed after the install: {found:?}"
        );
    }

    #[test]
    fn forgetting_in_a_lock_that_cannot_be_read_says_so_and_changes_nothing() {
        let dir = crate::storage::scratch::root().join(format!("plugin-lock-forget-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        let pin = |name: &str| Pin {
            name: name.into(),
            version: "1.0.0".into(),
            source: "/srv/one".into(),
            sha256: "abc".into(),
            key: String::new(),
            found_at_upgrade: Some(Vec::new()),
            files: Vec::new(),
        };
        std::fs::write(&path, render(&[pin("kept"), pin("gone")])).unwrap();
        forget(&path, "gone", crate::storage::perms::Policy::default()).expect("the control failed: a readable lock could not be changed");
        assert_eq!(read(&path).unwrap(), vec![pin("kept")], "the control failed");

        std::fs::write(&path, "[[plugin]]\nname = ").unwrap();
        let refused = forget(&path, "kept", crate::storage::perms::Policy::default())
            .expect_err("a lock that cannot be read answered as though the plugin was forgotten");
        let held = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(refused.to_string().contains("cannot be read") && refused.to_string().contains("nothing was forgotten"), "{refused}");
        assert_eq!(held, "[[plugin]]\nname = ", "the unreadable lock was rewritten");
    }

    fn pin(name: &str, version: &str, source: &str) -> Pin {
        Pin {
            files: Vec::new(),
            name: name.to_string(),
            version: version.to_string(),
            source: source.to_string(),
            sha256: "abc".to_string(),
            key: String::new(),
            found_at_upgrade: Some(Vec::new()),
        }
    }

    #[test]
    fn a_version_is_pinned_once_and_a_new_version_does_not_replace_the_old_one() {
        let mut pins = with(&[], pin("ledger", "1.0.0", "/srv/one"));
        pins = with(&pins, pin("ledger", "2.0.0", "/srv/two"));
        assert_eq!(pins.len(), 2, "a new version replaced the old pin");

        pins = with(&pins, pin("ledger", "1.0.0", "/srv/moved"));
        assert_eq!(pins.len(), 2, "re-pinning one version added a second row");
        assert_eq!(
            pinned(&pins, "ledger", "1.0.0").map(|p| p.source.as_str()),
            Some("/srv/moved")
        );
        assert_eq!(
            pinned(&pins, "ledger", "2.0.0").map(|p| p.source.as_str()),
            Some("/srv/two")
        );
        assert!(pinned(&pins, "ledger", "3.0.0").is_none());
    }

    #[test]
    fn what_is_written_is_what_is_read_back() {
        let pins = with(
            &with(&[], pin("b", "1.0.0", "/srv/b")),
            pin("a", "2.0.0", "https://example.test/a.tar.gz"),
        );
        let round_tripped = parse(&render(&pins)).expect("what was written does not read back");
        assert_eq!(round_tripped, pins);
        assert_eq!(
            round_tripped[0].name, "a",
            "the rows are not in a settled order"
        );
    }

    #[test]
    fn a_lockfile_that_is_not_readable_is_said_to_be_rather_than_read_as_empty() {
        for broken in [
            "this is not toml {{{",
            "[[plugin]]\nversion = \"1.0.0\"\n",
            "[[plugin]]\nname = \"ledger\"\n",
            "[something-else]\nkey = 1\n",
        ] {
            assert_eq!(
                parse(broken),
                Err(Unreadable),
                "{broken:?} was read as an empty record rather than an unreadable one"
            );
        }
        assert_eq!(parse(""), Ok(Vec::new()));
        assert_eq!(parse("   \n"), Ok(Vec::new()));
        assert_eq!(
            read(Path::new("/definitely/not/here/plugins.lock")),
            Ok(Vec::new()),
            "a record that was never written is not an unreadable one"
        );
    }

    #[test]
    fn the_digest_reads_the_names_as_well_as_the_contents() {
        let root = crate::storage::scratch::root().join(format!(
            "resolute-lockdigest-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let one = root.join("one");
        let two = root.join("two");
        for dir in [&one, &two] {
            std::fs::create_dir_all(dir.join("inner")).unwrap();
        }
        std::fs::write(one.join("inner/a.py"), b"print(1)").unwrap();
        std::fs::write(two.join("inner/b.py"), b"print(1)").unwrap();
        assert_ne!(
            tree_digest(&one).unwrap(),
            tree_digest(&two).unwrap(),
            "two trees differing only in a file name digest the same"
        );

        std::fs::write(two.join("inner/b.py"), b"").unwrap();
        std::fs::write(two.join("inner/a.py"), b"print(1)").unwrap();
        let renamed = tree_digest(&two).unwrap();
        std::fs::remove_file(two.join("inner/b.py")).unwrap();
        assert_ne!(
            renamed,
            tree_digest(&two).unwrap(),
            "an empty file makes no difference to the digest"
        );
        assert_eq!(tree_digest(&one).unwrap(), tree_digest(&two).unwrap());
    }

    #[test]
    fn legacy_upgrade_eligibility_survives_writing_another_install() {
        let mut old=pin("old","1.0.0","local");
        old.found_at_upgrade=None;
        let newer=pin("new","1.0.0","local");
        let read=parse(&render(&with(&[old.clone()],newer.clone()))).unwrap();
        assert_eq!(pinned(&read,"old","1.0.0"),Some(&old));
        assert_eq!(pinned(&read,"new","1.0.0"),Some(&newer));
        assert_eq!(pinned(&read,"new","1.0.0").unwrap().found_at_upgrade,Some(Vec::new()));
        old.found_at_upgrade=Some(vec![FilePin {path:"state.json".into(),sha256:"baseline".into()}]);
        assert_eq!(parse(&render(&[old.clone()])).unwrap(),vec![old]);
    }

    #[test]
    fn a_malformed_upgrade_file_record_is_not_ignored() {
        let body="[[plugin]]\nname=\"old\"\nversion=\"1.0.0\"\nfound_at_upgrade=[{path=\"state.json\"}]\n";
        assert_eq!(parse(body),Err(Unreadable));
    }
}

#[cfg(test)]
mod upgrade_write_refusal_gates {
    use super::*;

    #[test]
    fn an_empty_upgrade_record_write_failure_loads_and_warns_once() {
        const CHILD: &str = "RESOLUTE_UPGRADE_WRITE_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let output=std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact","plugin::lock::upgrade_write_refusal_gates::an_empty_upgrade_record_write_failure_loads_and_warns_once","--nocapture"])
                .env(CHILD,"1").output().unwrap();
            let stderr=String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(),"child: {}\n{stderr}",String::from_utf8_lossy(&output.stdout));
            assert_eq!(stderr.matches("no additional files").count(),1,"empty record warning must occur once: {stderr}");
            return;
        }
        let root=crate::storage::scratch::root().join(format!("upgrade-write-refusal-{}",std::process::id()));
        let layout=crate::storage::Layout::at(root.join("home"));
        crate::storage::tree::ensure(&layout).unwrap();
        let dir=root.join("plugin");std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("server"),b"installed bytes").unwrap();
        let pin=Pin {name:"fixture".into(),version:"1.0.0".into(),source:"local".into(),sha256:tree_digest(&dir).unwrap(),key:String::new(),files:file_digests(&dir).unwrap(),found_at_upgrade:None};
        let path=path_under(layout.root());write_every_pin(&path,std::slice::from_ref(&pin),Default::default()).unwrap();
        let guard=crate::storage::lock::exclusive(&path);assert!(guard.was_taken());drop(guard);
        let mut before=libc::rlimit {rlim_cur:0,rlim_max:0};
        // SAFETY: before is a live rlimit the call writes into, and this runs alone in its own child process.
        assert_eq!(unsafe {libc::getrlimit(libc::RLIMIT_FSIZE,&mut before)},0);
        let limit=libc::rlimit {rlim_cur:0,rlim_max:before.rlim_max};
        // SAFETY: ignoring SIGXFSZ changes only this child process, which runs this one test alone.
        unsafe {libc::signal(libc::SIGXFSZ,libc::SIG_IGN);}
        // SAFETY: limit and before are initialized rlimit values, and the limit binds only this child process.
        assert_eq!(unsafe {libc::setrlimit(libc::RLIMIT_FSIZE,&limit)},0);
        let first=record_files_found_at_upgrade(&layout,&dir,&pin,true,Default::default());
        let second=record_files_found_at_upgrade(&layout,&dir,&pin,true,Default::default());
        // SAFETY: limit and before are initialized rlimit values, and the limit binds only this child process.
        assert_eq!(unsafe {libc::setrlimit(libc::RLIMIT_FSIZE,&before)},0);
        let first=first.expect("empty upgrade discovery must load despite an actual EFBIG write failure");
        assert_eq!(first.found_at_upgrade,Some(Vec::new()));
        assert_eq!(second.unwrap(),first);
        assert_eq!(read(&path).unwrap(),vec![pin.clone()],"the unwritable record changed");
        std::fs::write(dir.join("state"),b"unrecorded bytes").unwrap();
        // SAFETY: limit and before are initialized rlimit values, and the limit binds only this child process.
        assert_eq!(unsafe {libc::setrlimit(libc::RLIMIT_FSIZE,&limit)},0);
        let added=record_files_found_at_upgrade(&layout,&dir,&pin,true,Default::default());
        // SAFETY: limit and before are initialized rlimit values, and the limit binds only this child process.
        assert_eq!(unsafe {libc::setrlimit(libc::RLIMIT_FSIZE,&before)},0);
        let refused=added.unwrap_err();
        assert!(refused.contains("could not be recorded") && refused.contains("File too large"),"{refused}");
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn plugin_lock_reads_finish_on_a_fifo() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"", |path, fifo| {
            assert_eq!(read(path).is_err(), fifo);
        });
    }
    #[test]
    fn recorded_plugin_files_finish_on_a_fifo() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"content", |path, fifo| {
            let pin = FilePin { path: path.file_name().unwrap().to_str().unwrap().to_string(), sha256: crate::events::log::sha256_hex(b"content") };
            assert_eq!(changed_recorded_file(path.parent().unwrap(), &[pin]).is_some(), fifo);
        });
    }

}

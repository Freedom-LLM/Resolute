use serde_json::{Value, json};
use std::io::Read;
use std::path::{Path, PathBuf};

const ID_BYTES: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProjectId(String);

impl ProjectId {
    fn fresh() -> Result<ProjectId, String> {
        let mut bytes = [0u8; ID_BYTES];
        std::fs::File::open("/dev/urandom").and_then(|mut source| source.read_exact(&mut bytes)).map_err(|err| {
            format!("/dev/urandom cannot be read, so the project was given no id and nothing was changed: {err}. The operator restores /dev/urandom, then acts again.")
        })?;
        Ok(ProjectId(bytes.iter().map(|byte| format!("{byte:02x}")).collect()))
    }

    pub fn id_named(raw: &str) -> Result<ProjectId, String> {
        match raw.len() == ID_BYTES * 2 && raw.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)) {
            true => Ok(ProjectId(raw.to_string())),
            false => Err(format!("`{raw}` is not a project id: an id is {} lowercase hexadecimal characters, as `resolute project list --json` prints it.", ID_BYTES * 2)),
        }
    }

    pub fn id_text(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ProjectId {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(&self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Project,
    Closed,
    Removed,
}

impl Status {
    fn id_status_word(self) -> &'static str {
        match self {
            Status::Project => "project",
            Status::Closed => "closed",
            Status::Removed => "removed",
        }
    }

    fn status_read(said: &str) -> Result<Status, String> {
        match said {
            "project" => Ok(Status::Project),
            "closed" => Ok(Status::Closed),
            "removed" => Ok(Status::Removed),
            other => Err(format!("a project in it has the status `{other}`, which is none of project, closed or removed")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Standing {
    Its,
    NotIt,
    NeedsTheOperator,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    id: ProjectId,
    folder: String,
    status: Status,
    sealed_with_id: bool,
    board_head: Option<String>,
    folder_id: Option<String>,
    device: Option<u64>,
}

impl Entry {
    fn fresh(id: ProjectId, folder: String, status: Status) -> Entry {
        let mut entry = Entry { id, folder, status, sealed_with_id: true, board_head: None, folder_id: None, device: None };
        entry.identity_recorded_from_the_folder();
        entry
    }

    fn from_before_ids(id: ProjectId, folder: String, status: Status) -> Entry {
        let board_head = board_head_of(Path::new(&folder));
        let mut entry = Entry { id, folder, status, sealed_with_id: false, board_head, folder_id: None, device: None };
        entry.identity_recorded_from_the_folder();
        entry
    }

    fn identity_recorded_from_the_folder(&mut self) {
        if let Some(now) = folder_now(Path::new(&self.folder)) {
            self.identity_recorded(&now);
        }
    }

    fn identity_recorded(&mut self, now: &FolderNow) {
        self.folder_id = Some(now.identity_text());
        self.device = Some(now.device);
    }

    fn device_and_inode_for_older_releases(&self) -> Option<String> {
        let held = self.folder_id.as_deref()?;
        match held.split(':').collect::<Vec<_>>().as_slice() {
            [dev, ino] => Some(format!("{dev}:{ino}")),
            [_, ino, _] => self.device.map(|device| format!("{device}:{ino}")),
            _ => None,
        }
    }

    fn folder_standing(&self) -> Standing {
        let folder = Path::new(&self.folder);
        if std::fs::symlink_metadata(folder).is_err() {
            return Standing::Its;
        }
        let Some(now) = folder_now(folder) else { return Standing::NotIt };
        let board = self.board_head.as_ref().map(|head| board_head_of(folder).as_deref() == Some(head.as_str()));
        let same = self.folder_id.as_deref().map(|recorded| compared_with(recorded, &now));
        match (same, board) {
            (Some(SameFolder::Fully), _) => Standing::Its,
            (Some(SameFolder::ByInodeOnly), Some(false)) => Standing::NeedsTheOperator,
            (Some(SameFolder::ByInodeOnly), Some(true)) => Standing::Its,
            (Some(SameFolder::ByInodeOnly), None) if self.folder_id.as_deref().is_some_and(|held| held.ends_with(":-")) && first_board_line(folder).is_none() => Standing::Its,
            (Some(SameFolder::ByInodeOnly), None) => Standing::NeedsTheOperator,
            (Some(SameFolder::No), Some(true)) => Standing::NeedsTheOperator,
            (Some(SameFolder::No), _) => Standing::NotIt,
            (None, Some(false)) => Standing::NotIt,
            (None, _) => Standing::NeedsTheOperator,
        }
    }

    fn still_its_folder(&self) -> bool {
        self.folder_standing() == Standing::Its
    }

    fn needs_the_operator(&self) -> bool {
        self.folder_standing() == Standing::NeedsTheOperator
    }
}

struct FolderNow {
    filesystem: String,
    device: u64,
    inode: u64,
    born: Option<String>,
}

impl FolderNow {
    fn identity_text(&self) -> String {
        format!("{}:{}:{}", self.filesystem, self.inode, self.born.as_deref().unwrap_or("-"))
    }
}

fn folder_now(folder: &Path) -> Option<FolderNow> {
    use std::os::unix::fs::MetadataExt;
    let found = std::fs::symlink_metadata(folder).ok().filter(|found| found.is_dir())?;
    let born = crate::storage::birth::of_path(folder, false).map(|born| format!("{}.{:09}", born.as_secs(), born.subsec_nanos()));
    #[cfg(test)]
    let born = born.filter(|_| !NO_BIRTH_TIME.with(std::cell::Cell::get));
    Some(FolderNow { filesystem: crate::storage::filesystem::of_path(folder, found.dev()), device: found.dev(), inode: found.ino(), born })
}

#[cfg(test)]
thread_local! {
    static NO_BIRTH_TIME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn folder_identity(folder: &Path) -> Option<String> {
    folder_now(folder).map(|now| now.identity_text())
}

fn a_device_and_inode(said: &str) -> bool {
    said.split_once(':').is_some_and(|(dev, ino)| dev.parse::<u64>().is_ok() && ino.parse::<u64>().is_ok())
}

fn a_folder_identity(said: &str) -> bool {
    let parts: Vec<&str> = said.split(':').collect();
    let number = |part: &str| part.parse::<u64>().is_ok();
    let born = |part: &str| part == "-" || part.split_once('.').is_some_and(|(secs, nanos)| number(secs) && nanos.len() == 9 && number(nanos));
    let filesystem = |part: &str| match part.split_at_checked(1) {
        Some(("f", rest)) => rest.len() == 16 && rest.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
        Some(("d", rest)) => number(rest),
        _ => false,
    };
    match parts.as_slice() {
        [filesystem_part, ino, born_part] => filesystem(filesystem_part) && number(ino) && born(born_part),
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SameFolder {
    Fully,
    ByInodeOnly,
    No,
}

fn compared_with(recorded: &str, now: &FolderNow) -> SameFolder {
    let recorded: Vec<&str> = recorded.split(':').collect();
    match recorded.as_slice() {
        [dev, ino] => match dev.parse::<u64>().ok() == Some(now.device) && ino.parse::<u64>().ok() == Some(now.inode) {
            true => SameFolder::ByInodeOnly,
            false => SameFolder::No,
        },
        [filesystem, ino, born] if *filesystem == now.filesystem && ino.parse::<u64>().ok() == Some(now.inode) => match (*born, now.born.as_deref()) {
            (recorded_born, Some(now_born)) if recorded_born != "-" => match recorded_born == now_born {
                true => SameFolder::Fully,
                false => SameFolder::No,
            },
            _ => SameFolder::ByInodeOnly,
        },
        _ => SameFolder::No,
    }
}

fn head_of(line: &str) -> String {
    crate::events::log::sha256_hex(line.as_bytes())
}

pub(crate) fn board_head_of(folder: &Path) -> Option<String> {
    first_board_line(folder).map(|line| head_of(&line))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct IdList {
    projects: Vec<Entry>,
    retired: Vec<String>,
    notes: Vec<String>,
    notes_read: Vec<String>,
    shares_to_move: bool,
    shape_absent: bool,
    folders_recorded: bool,
}

impl IdList {
    fn id_list_read(value: &Value) -> Result<IdList, String> {
        let projects = value.get("projects").and_then(Value::as_array).ok_or("it holds no `projects` list")?;
        let mut list = IdList { projects: Vec::with_capacity(projects.len()), ..IdList::default() };
        match value.get("shape") {
            None => list.shape_absent = true,
            Some(said) if said.as_u64() == Some(SHAPE) => {}
            Some(said) => return Err(format!("its `shape` is {said}, which this release does not read: a newer release wrote it. The operator installs that release again, or restores the list from a backup")),
        }
        if let Some(retired) = value.get("retired") {
            list.retired = retired
                .as_array()
                .and_then(|paths| paths.iter().map(|path| path.as_str().map(str::to_string)).collect::<Option<Vec<_>>>())
                .ok_or("its `retired` is not a list of folders")?;
        }
        for held in projects {
            let id = held.get("id").and_then(Value::as_str).ok_or("a project in it has no `id`")?;
            let folder = held.get("folder").and_then(Value::as_str).ok_or("a project in it has no `folder`")?;
            let status = Status::status_read(held.get("status").and_then(Value::as_str).ok_or("a project in it has no `status`")?)?;
            let sealed_with_id = match held.get("sealed") {
                None => false,
                Some(said) if said.as_str() == Some("with_id") => true,
                Some(said) => return Err(format!("a project in it is sealed {said}, which is not \"with_id\"")),
            };
            let board_head = match held.get("board_head") {
                None => None,
                Some(said) => Some(said.as_str().filter(|head| head.len() == 64 && head.bytes().all(|byte| byte.is_ascii_hexdigit())).ok_or("a project in it has a `board_head` that is not a SHA-256")?.to_string()),
            };
            let legacy = match held.get("folder_id") {
                None => None,
                Some(said) => Some(said.as_str().filter(|id| a_device_and_inode(id)).ok_or("a project in it has a `folder_id` that is not a device and an inode")?.to_string()),
            };
            let identity = match held.get("folder_identity") {
                None => None,
                Some(said) => Some(said.as_str().filter(|id| a_folder_identity(id)).ok_or("a project in it has a `folder_identity` that is not a folder's identity (its filesystem, inode and birth time)")?.to_string()),
            };
            let device = legacy.as_deref().and_then(|said| said.split_once(':')).and_then(|(device, _)| device.parse::<u64>().ok());
            let folder_id = identity.or(legacy);
            list.projects.push(Entry { id: ProjectId::id_named(id)?, folder: folder.to_string(), status, sealed_with_id, board_head, folder_id, device });
        }
        for (field, into) in [("notes", &mut list.notes), ("notes_read", &mut list.notes_read)] {
            if let Some(notes) = value.get(field) {
                *into = notes
                    .as_array()
                    .and_then(|notes| notes.iter().map(|note| note.as_str().map(str::to_string)).collect::<Option<Vec<_>>>())
                    .ok_or_else(|| format!("its `{field}` is not a list of sentences"))?;
            }
        }
        list.shares_to_move = match value.get("shares_to_move") {
            None => false,
            Some(said) => said.as_bool().ok_or("its `shares_to_move` is not true or false")?,
        };
        list.folders_recorded = match value.get(FOLDERS_RECORDED) {
            None => false,
            Some(said) => said.as_bool().ok_or("its `folders_recorded` is not true or false")?,
        };
        Ok(list)
    }

    fn id_list_json(&self) -> Value {
        let projects: Vec<Value> = self
            .projects
            .iter()
            .map(|entry| {
                let mut said = json!({"id": entry.id.id_text(), "folder": entry.folder, "status": entry.status.id_status_word()});
                if entry.sealed_with_id {
                    said["sealed"] = json!("with_id");
                }
                if let Some(head) = &entry.board_head {
                    said["board_head"] = json!(head);
                }
                if let Some(id) = entry.folder_id.as_ref().filter(|id| id.matches(':').count() == 2) {
                    said["folder_identity"] = json!(id);
                }
                if let Some(id) = entry.device_and_inode_for_older_releases() {
                    said["folder_id"] = json!(id);
                }
                said
            })
            .collect();
        let mut said = json!({"shape": SHAPE, "projects": projects});
        if !self.retired.is_empty() {
            said["retired"] = json!(self.retired);
        }
        if !self.notes.is_empty() {
            said["notes"] = json!(self.notes);
        }
        if !self.notes_read.is_empty() {
            said["notes_read"] = json!(self.notes_read);
        }
        if self.shares_to_move {
            said["shares_to_move"] = json!(true);
        }
        if self.folders_recorded {
            said[FOLDERS_RECORDED] = json!(true);
        }
        said
    }

    fn list_noted(&mut self, note: String) {
        if !self.notes.contains(&note) && !self.notes_read.contains(&note) {
            self.notes.push(note);
        }
    }

    fn held_at_folder(&self, folder: &str) -> Option<&Entry> {
        self.projects.iter().find(|entry| entry.folder == folder && entry.still_its_folder())
    }
}

enum Held {
    Nothing,
    Folders(Vec<String>),
    Ids(IdList),
}

fn list_path(data_root: &Path) -> PathBuf {
    data_root.join(super::KNOWN_FILE)
}

fn not_readable(path: &Path, why: impl std::fmt::Display) -> String {
    format!(
        "{} does not read as Resolute's list of projects ({why}), so it was left as it is and no project's id was read. The operator repairs it, or restores it from a backup; moving it aside makes Resolute refuse until it is back.",
        path.display()
    )
}

pub const IDS_GIVEN_FILE: &str = "projects.ids";

pub const SHAPE_MARK_FILE: &str = "projects.shape";

const SHAPE: u64 = 1;

const FOLDERS_RECORDED: &str = "folders_recorded";

fn rewritten_by_an_older_release(data_root: &Path, list: &IdList) -> bool {
    list.shape_absent && std::fs::symlink_metadata(data_root.join(SHAPE_MARK_FILE)).is_ok()
}

#[cfg(test)]
thread_local! {
    static THE_MARKS_CANNOT_BE_WRITTEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
struct MarksCannotBeWrittenHere(());

#[cfg(test)]
fn the_marks_cannot_be_written_here() -> MarksCannotBeWrittenHere {
    THE_MARKS_CANNOT_BE_WRITTEN.with(|cannot| cannot.set(true));
    MarksCannotBeWrittenHere(())
}

#[cfg(test)]
impl Drop for MarksCannotBeWrittenHere {
    fn drop(&mut self) {
        THE_MARKS_CANNOT_BE_WRITTEN.with(|cannot| cannot.set(false));
    }
}

fn a_mark_written(mark: &Path, contents: &[u8]) -> std::io::Result<()> {
    #[cfg(test)]
    if THE_MARKS_CANNOT_BE_WRITTEN.with(std::cell::Cell::get) {
        return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
    }
    crate::storage::atomic::write_new(mark, contents, crate::storage::perms::Policy::configured_for_operator(), crate::storage::perms::Class::Data)
}

fn shape_marked(data_root: &Path) -> Result<(), String> {
    let mark = data_root.join(SHAPE_MARK_FILE);
    match a_mark_written(&mark, SHAPE.to_string().as_bytes()) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(err) => Err(format!(
            "{} could not be written: {err}. Until it is, a list an older release rewrites is not noticed, and the seals it drops are not worked out again. The operator restores write access to Resolute's data folder.",
            mark.display()
        )),
    }
}

fn ids_were_given(data_root: &Path) -> Option<String> {
    let marker = data_root.join(IDS_GIVEN_FILE);
    if std::fs::symlink_metadata(&marker).is_ok() {
        let mut first = [0u8; 64];
        return Some(match std::fs::File::open(&marker).and_then(|mut file| file.read(&mut first)) {
            Ok(read) => format!("{} says so, written {}", marker.display(), String::from_utf8_lossy(&first[..read]).trim()),
            Err(err) => format!("{} is there, though it cannot be read: {err}; the operator restores its owner and permissions", marker.display()),
        });
    }
    let by_id = std::fs::read_dir(data_root.join(super::repo::SHARES)).into_iter().flatten().flatten().find(|found| {
        found.file_name().to_str().is_some_and(|name| name.len() == ID_BYTES * 2 && ProjectId::id_named(name).is_ok())
    });
    by_id.map(|found| format!("the share at {} is held by an id", found.path().display()))
}

fn a_lost_list(data_root: &Path, given: &str) -> String {
    format!(
        "The list of projects at {} is missing, and Resolute gave projects their ids before ({given}), so it is not rebuilt: rebuilding would give every project a new id and bring removed projects back. Nothing was changed. The operator restores it from a backup (`resolute backup restore`), or puts back the copy that was moved aside, then acts again.",
        list_path(data_root).display()
    )
}

fn held(data_root: &Path) -> Result<Held, String> {
    let path = list_path(data_root);
    let text = match crate::storage::atomic::read_regular_text(&path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Held::Nothing),
        Err(err) => return Err(format!("{} cannot be read: {err}. The operator restores read access to it (its owner or permissions), then acts again.", path.display())),
        Ok(text) => text,
    };
    match serde_json::from_str::<Value>(&text).map_err(|err| not_readable(&path, err))? {
        Value::Array(_) => serde_json::from_str::<Vec<String>>(&text).map(Held::Folders).map_err(|err| not_readable(&path, err)),
        held @ Value::Object(_) => IdList::id_list_read(&held).map(Held::Ids).map_err(|why| not_readable(&path, why)),
        _ => Err(not_readable(&path, "it is neither a list nor a table")),
    }
}

pub(crate) fn held_form(folder: &Path) -> Result<String, String> {
    if let Ok(found) = std::fs::canonicalize(folder) {
        return Ok(found.display().to_string());
    }
    if !folder.is_absolute() {
        return Err(format!("`{}` is not an absolute path, so it names no project. The operator gives the full path, such as /home/you/work.", folder.display()));
    }
    let mut plain = PathBuf::new();
    for part in folder.components() {
        match part {
            std::path::Component::RootDir | std::path::Component::Prefix(_) => plain.push(part.as_os_str()),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !plain.pop() || plain.as_os_str().is_empty() {
                    return Err(format!("`{}` climbs above the root with `..`, so it names no folder. The operator gives the folder's full path.", folder.display()));
                }
            }
            std::path::Component::Normal(name) => plain.push(name),
        }
    }
    let mut rest = Vec::new();
    let mut existing = plain.as_path();
    loop {
        if let Ok(found) = std::fs::canonicalize(existing) {
            let mut whole = found;
            for name in rest.iter().rev() {
                whole.push(name);
            }
            return Ok(whole.display().to_string());
        }
        match (existing.file_name(), existing.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name.to_os_string());
                existing = parent;
            }
            _ => return Ok(plain.display().to_string()),
        }
    }
}

pub(crate) fn listed_folders(data_root: &Path) -> Result<Vec<PathBuf>, String> {
    Ok(match held(data_root)? {
        Held::Nothing => match ids_were_given(data_root) {
            Some(given) => return Err(a_lost_list(data_root, &given)),
            None => Vec::new(),
        },
        Held::Folders(folders) => folders.into_iter().map(PathBuf::from).collect(),
        Held::Ids(list) => list.projects.into_iter().filter(|entry| entry.status != Status::Removed && entry.still_its_folder()).map(|entry| PathBuf::from(entry.folder)).collect(),
    })
}

fn set_aside_files_left(data_root: &Path) -> bool {
    [super::CLOSED_FILE, super::REMOVED_FILE].iter().any(|file| std::fs::symlink_metadata(data_root.join(file)).is_ok())
}

fn shares_by_path_left(data_root: &Path, list: &IdList) -> bool {
    list.projects.iter().any(|entry| std::fs::symlink_metadata(super::repo::held_by_path(data_root, Path::new(&entry.folder))).is_ok())
}

fn marked_as_given(data_root: &Path) -> Result<(), String> {
    let marker = data_root.join(IDS_GIVEN_FILE);
    if std::fs::symlink_metadata(&marker).is_ok() {
        return Ok(());
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|since| since.as_secs()).unwrap_or_default();
    match a_mark_written(&marker, crate::events::clock::iso8601(i64::try_from(now).unwrap_or_default()).as_bytes()) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(err) => Err(format!(
            "{} could not be written: {err}. Until it is, a lost list of projects could be rebuilt with new ids. The operator restores write access to Resolute's data folder.",
            marker.display()
        )),
    }
}

fn the_id_list(data_root: &Path) -> Result<IdList, String> {
    if matches!(held(data_root), Ok(Held::Ids(_))) {
        let _ = marked_as_given(data_root);
    }
    match held(data_root)? {
        Held::Ids(list) if list.folders_recorded && !list.shares_to_move && !list.shape_absent && !needs_a_folder_identity_recorded(data_root, &list) && !set_aside_files_left(data_root) && !shares_by_path_left(data_root, &list) => Ok(list),
        Held::Nothing | Held::Folders(_) | Held::Ids(_) => changed(data_root, |list| Ok(list.clone())),
    }
}

pub(crate) fn settled_before_stamping(data_root: &Path) {
    let mut first = [0u8; 64];
    let old_shape = std::fs::File::open(list_path(data_root)).and_then(|mut file| file.read(&mut first)).is_ok_and(|read| first[..read].iter().find(|byte| !byte.is_ascii_whitespace()) == Some(&b'['));
    if old_shape || set_aside_files_left(data_root) {
        let _ = the_id_list(data_root);
    }
}

pub(crate) fn notes_from_giving_ids(data_root: &Path) -> Result<Vec<String>, String> {
    let list = the_id_list(data_root)?;
    let mut said = list.notes.clone();
    if let Err(why) = marked_as_given(data_root).and_then(|()| shape_marked(data_root)) {
        said.push(why);
    }
    said.extend(shares_said(data_root, &list));
    Ok(said)
}

pub(crate) fn notes_already_read(data_root: &Path) -> Result<Vec<String>, String> {
    Ok(the_id_list(data_root)?.notes_read)
}

pub(crate) fn notes_acknowledged(data_root: &Path) -> Result<(), String> {
    changed(data_root, |list| {
        let read = std::mem::take(&mut list.notes);
        list.notes_read.extend(read);
        Ok(())
    })
}

pub fn id_of(data_root: &Path, folder: &Path) -> Result<Option<ProjectId>, String> {
    let at = held_form(folder)?;
    Ok(the_id_list(data_root)?.held_at_folder(&at).map(|entry| entry.id.clone()))
}

pub(crate) fn id_held_at(data_root: &Path, canonical: &str) -> Result<Option<ProjectId>, String> {
    Ok(the_id_list(data_root)?.held_at_folder(canonical).map(|entry| entry.id.clone()))
}

pub(crate) fn project_held_at(data_root: &Path, folder: &Path) -> Result<Option<(ProjectId, Status)>, String> {
    let at = held_form(folder)?;
    Ok(the_id_list(data_root)?.held_at_folder(&at).map(|entry| (entry.id.clone(), entry.status)))
}

#[cfg_attr(not(test), expect(dead_code))]
pub(crate) fn a_retired_path(data_root: &Path, folder: &Path) -> Result<bool, String> {
    let at = held_form(folder)?;
    let list = the_id_list(data_root)?;
    Ok(list.retired.contains(&at) && list.held_at_folder(&at).is_none())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Moved {
    pub project_id: ProjectId,
    pub from: PathBuf,
    pub to: PathBuf,
}

pub(crate) fn sessions_on_disk_open_beneath(data_root: &Path, root: &Path) -> Vec<String> {
    let layout = crate::storage::Layout::at(data_root);
    let canonical = std::fs::canonicalize(root).ok();
    let beneath = |path: &Path| path.starts_with(root) || canonical.as_deref().is_some_and(|canonical| path.starts_with(canonical)) || std::fs::canonicalize(path).is_ok_and(|path| path.starts_with(root));
    let mut open: Vec<String> = crate::cli::sessions_cmd::session_ids(&layout)
        .into_iter()
        .filter(|id| crate::session::Meta::read(&layout, id).is_some_and(|meta| !meta.state.is_terminal() && beneath(Path::new(&meta.project_path))))
        .collect();
    open.sort();
    open
}

#[cfg(test)]
type RepointHook = Box<dyn Fn() -> Result<(), String>>;

#[cfg(test)]
thread_local! {
    static BEFORE_THE_REPOINT: std::cell::RefCell<Option<RepointHook>> = const { std::cell::RefCell::new(None) };
}

pub(crate) fn moved(data_root: &Path, old: &Path, new: &Path, open_beneath: super::lifecycle::OpenBeneath) -> Result<Moved, String> {
    let nothing = "Nothing was moved.";
    for (given, which) in [(old, "old"), (new, "new")] {
        if !given.is_absolute() {
            return Err(format!("`{}` is not an absolute path, so it does not name the {which} folder. {nothing} The operator gives the full path, such as /home/you/work.", given.display()));
        }
    }
    match std::fs::symlink_metadata(new) {
        Ok(found) if found.file_type().is_symlink() => return Err(format!("{} is a symbolic link, and a project moves only to a real folder. {nothing} The operator gives the folder the link points at.", new.display())),
        Ok(found) if found.is_dir() => {}
        Ok(_) => return Err(format!("{} is not a folder. {nothing} The operator gives the folder the project now lives in.", new.display())),
        Err(err) => return Err(format!("{} cannot be read: {err}. {nothing} The operator moves the folder there first, or checks its permissions, then moves the project again.", new.display())),
    }
    let to = std::fs::canonicalize(new).map_err(|err| format!("{} cannot be resolved: {err}. {nothing}", new.display()))?;
    if to != new {
        return Err(format!("{} passes through a symbolic link or `..`; its real place is {}. {nothing} The operator gives the real place, {}.", new.display(), to.display(), to.display()));
    }
    super::not_the_data_root(&to, data_root).map_err(|why| format!("{why} {nothing}"))?;
    if let Some(why) = crate::sandbox::protected::protected_place(&to) {
        return Err(format!("{why} A project is not moved there. {nothing}"));
    }
    if super::lifecycle::the_operators_homes()?.iter().any(|home| home.starts_with(&to)) {
        return Err(format!("{} is or holds a home folder, so a project is not moved there. {nothing} The operator chooses the folder the work lives in.", to.display()));
    }
    let from = held_form(old).map_err(|why| format!("{why} {nothing}"))?;
    let list = the_id_list(data_root)?;
    let there = std::fs::symlink_metadata(&from).is_ok();
    let named: Vec<&Entry> = list.projects.iter().filter(|entry| entry.folder == from).collect();
    let Some(entry) = named.iter().find(|entry| !(there && entry.still_its_folder())).or(named.first()).map(|entry| (*entry).clone()) else {
        return Err(format!("{} is not a project Resolute lists, so there is nothing to move. {nothing} `resolute project list` shows the projects and their folders.", old.display()));
    };
    let from = PathBuf::from(&entry.folder);
    if from == to {
        return Err(format!("{} is already where the project is. {nothing}", to.display()));
    }
    if entry.needs_the_operator() {
        return Err(format!("{} {nothing}", a_hold_said_for(&entry.id, &from, &from, &the_hold_now(data_root, &entry.id))));
    }
    if std::fs::symlink_metadata(&from).is_ok() && entry.still_its_folder() {
        return Err(format!("{} is still the project's folder, whatever its board says (it is the very folder Resolute recorded, or its board is there), so there is nothing to move. {nothing} The operator moves the folder first, then moves the project.", from.display()));
    }
    if list.held_at_folder(&to.display().to_string()).is_some() {
        return Err(format!("{} is a project already, so another project is not moved onto it. {nothing}", to.display()));
    }
    let seal = super::Seal::of_data_root(data_root)?;
    let first = first_board_line(&to).ok_or_else(|| {
        format!("{} holds no board, so Resolute cannot tell it is the project that was at {}. {nothing} If it is new work, the operator makes it a project with New project.", to.display(), from.display())
    })?;
    let its_own = entry.board_head.as_deref() == Some(head_of(&first).as_str()) || (entry.sealed_with_id && seal.opens_for(&entry.id, &first));
    if !its_own {
        return Err(format!("The board in {} is not the board of the project that was at {}, so the folder is not that project. {nothing} The operator checks which folder the project was moved to.", to.display(), from.display()));
    }
    let _old_held = super::lifecycle::moving(data_root, &from, "moved", open_beneath, super::lifecycle::ENTRIES_DRAIN_WITHIN).map_err(|why| format!("{why} {nothing}"))?;
    let _new_held = super::lifecycle::moving(data_root, &to, "moved", open_beneath, super::lifecycle::ENTRIES_DRAIN_WITHIN).map_err(|why| format!("{why} {nothing}"))?;
    for root in [&from, &to] {
        let open = sessions_open_around(&list, root, &sessions_open_on_disk(data_root));
        if !open.is_empty() {
            return Err(format!(
                "{} has {} session(s) recorded as open in it or in a folder that holds it ({}), so the project was not moved: a session there could keep writing to the old place. {nothing} The operator ends them from the session's menu or with `resolute kill <session>`, then moves the project again.",
                root.display(),
                open.len(),
                open.join(", ")
            ));
        }
    }
    changed(data_root, |list| {
        let Some(held) = list.projects.iter_mut().find(|held| held.id == entry.id) else {
            return Err(format!("The project that was at {} is no longer listed, so it was not moved. {nothing}", from.display()));
        };
        if held.folder != from.display().to_string() {
            return Err(format!("The project that was at {} was moved to {} while this ran. {nothing} The operator checks `resolute project list`, then acts again.", from.display(), held.folder));
        }
        if held.status != entry.status || held.needs_the_operator() {
            let now = if held.needs_the_operator() { "held for the operator" } else { held.status.id_status_word() };
            return Err(format!("The project that was at {} was {now} while this ran, so it was not moved. {nothing} The operator checks `resolute project list`, then acts again.", from.display()));
        }
        if list.projects.iter().any(|other| other.id != entry.id && other.folder == to.display().to_string() && other.still_its_folder()) {
            return Err(format!("{} became a project while this ran, so another project is not moved onto it. {nothing}", to.display()));
        }
        let Some(held) = list.projects.iter_mut().find(|held| held.id == entry.id) else {
            return Err(format!("The project that was at {} is no longer listed, so it was not moved. {nothing}", from.display()));
        };
        held.folder = to.display().to_string();
        if let Some(now) = folder_now(&to) {
            held.identity_recorded(&now);
        }
        if held.board_head.is_none() {
            held.board_head = Some(head_of(&first));
        }
        list.retired.retain(|retired| *retired != to.display().to_string());
        if !list.retired.contains(&from.display().to_string()) {
            list.retired.push(from.display().to_string());
        }
        #[cfg(test)]
        BEFORE_THE_REPOINT.with(|hook| hook.borrow().as_ref().map_or(Ok(()), |hook| hook()))?;
        Ok(())
    })?;
    Ok(Moved { project_id: entry.id, from, to })
}

pub(crate) fn not_its_folder_any_more(data_root: &Path) -> Result<Vec<(ProjectId, PathBuf)>, String> {
    Ok(the_id_list(data_root)?
        .projects
        .into_iter()
        .filter(|entry| entry.status != Status::Removed && entry.folder_standing() == Standing::NotIt)
        .map(|entry| (entry.id, PathBuf::from(entry.folder)))
        .collect())
}

pub(crate) struct NeedsTheOperator {
    pub(crate) id: ProjectId,
    pub(crate) folder: PathBuf,
    pub(crate) token: Option<String>,
    pub(crate) seen: Vec<PathBuf>,
    pub(crate) unrecorded: bool,
}

pub(crate) fn needing_the_operator(data_root: &Path) -> Result<Vec<NeedsTheOperator>, String> {
    let list = the_id_list(data_root)?;
    let held: Vec<&Entry> = list.projects.iter().filter(|entry| entry.status != Status::Removed && entry.needs_the_operator()).collect();
    if held.is_empty() {
        return Ok(Vec::new());
    }
    let sessions = super::sessions_ran_in(data_root).0;
    let mut known: std::collections::BTreeSet<PathBuf> = sessions.into_iter().map(|(_, folder, _)| folder).collect();
    known.extend(list.projects.iter().map(|entry| PathBuf::from(&entry.folder)));
    Ok(held
        .into_iter()
        .map(|entry| {
            let folder = PathBuf::from(&entry.folder);
            let seen = known.iter().filter(|other| entry.board_head.is_some() && board_head_of(other) == entry.board_head && !same_directory(other, &folder)).fold(Vec::<PathBuf>::new(), |mut seen, other| {
                if !seen.iter().any(|held| same_directory(held, other)) {
                    seen.push(other.clone());
                }
                seen
            });
            NeedsTheOperator { id: entry.id.clone(), token: folder_identity(&folder), folder, seen, unrecorded: entry.folder_id.is_none() }
        })
        .collect())
}

pub(crate) fn the_way_out_without_losing_anything(recorded: &Path, unrecorded: bool) -> String {
    let way_out = match unrecorded {
        false => format!("The operator moves whatever folder is now at {} aside, then moves the original folder back to {}; that ends the hold at once and loses nothing.", recorded.display(), recorded.display()),
        true => format!("Resolute recorded no folder for this project, so moving folders does not end the hold, and the folder at {} may be its only copy: the operator ends the hold with Accept on the Projects page or `resolute project accept` (the command `resolute project list` prints), once they know that folder is the project.", recorded.display()),
    };
    format!("{way_out} `resolute project remove --id` refuses a held project, because it would delete the project's share and leave its memory and history unreached.")
}

pub(crate) fn a_hold_said(needs: &NeedsTheOperator) -> String {
    let seen = match needs.seen.is_empty() {
        true => String::new(),
        false => format!(" Resolute has seen {} hold the same first board line: {}.", if needs.seen.len() == 1 { "a folder" } else { "folders" }, needs.seen.iter().map(|folder| folder.display().to_string()).collect::<Vec<_>>().join(", ")),
    };
    let accept = match &needs.token {
        Some(token) => format!(
            "The operator accepts the folder with Accept on the Projects page, or with `resolute project accept {} --folder {} --identity {token}` from their own terminal; either asks for the user password (only when they know this folder is the project). ",
            needs.id.id_text(),
            crate::daemon::credentials::as_a_shell_word(&needs.folder.display().to_string())
        ),
        None => String::new(),
    };
    let what_is_known = match needs.unrecorded {
        true => "but Resolute holds no record of which folder it is (it was listed by a release that did not record folders)",
        false => "and the folder there now holds that project's board but is not the folder Resolute recorded for it",
    };
    format!(
        "{} is listed as a project (id {}), {what_is_known} (identity {}). Resolute does not decide which folder is the project, so none acts as it: it has no memory, history, permissions, share or status, and neither New project nor a move works at any path, until the operator decides.{seen} {accept}{}",
        needs.folder.display(),
        needs.id.id_text(),
        needs.token.as_deref().unwrap_or("unreadable"),
        the_way_out_without_losing_anything(&needs.folder, needs.unrecorded)
    )
}

#[derive(Default)]
pub(crate) struct HoldNow {
    unrecorded: bool,
    seen: Vec<PathBuf>,
}

pub(crate) fn the_hold_now(data_root: &Path, id: &ProjectId) -> HoldNow {
    match needing_the_operator(data_root) {
        Ok(held) => held.into_iter().find(|held| &held.id == id).map(|held| HoldNow { unrecorded: held.unrecorded, seen: held.seen }).unwrap_or_default(),
        Err(_) => HoldNow { unrecorded: the_id_list_as_read(data_root).projects.iter().any(|entry| &entry.id == id && entry.folder_id.is_none()), seen: Vec::new() },
    }
}

pub(crate) fn a_hold_said_for(id: &ProjectId, recorded: &Path, folder: &Path, held: &HoldNow) -> String {
    let others: Vec<String> = held.seen.iter().filter(|other| !same_directory(other, folder) && !same_directory(other, recorded)).map(|other| other.display().to_string()).collect();
    let seen = match others.len() {
        0 => String::new(),
        1 => format!(" Resolute has also seen a folder hold the same first board line: {}.", others[0]),
        _ => format!(" Resolute has also seen folders hold the same first board line: {}.", others.join(", ")),
    };
    let unrecorded = held.unrecorded;
    let said = match (same_directory(recorded, folder), unrecorded) {
        (true, false) => format!(
            "{} is where project {} is listed, but the folder there now is not the one Resolute recorded for it, though its board matches. Resolute does not decide which folder is the project, so none acts as it and nothing was read or written.",
            folder.display(),
            id.id_text(),
        ),
        (true, true) => format!(
            "{} is where project {} is listed, but Resolute holds no record of which folder the project is in (it was listed by a release that did not record folders). Resolute does not decide which folder is the project, so none acts as it and nothing was read or written.",
            folder.display(),
            id.id_text(),
        ),
        (false, unrecorded) => format!(
            "{} holds the same first board line as project {}, which is listed at {}. {}, so Resolute holds that project for the operator and does not say which folder is it. Nothing was read or written.",
            folder.display(),
            id.id_text(),
            recorded.display(),
            match unrecorded {
                true => "Resolute holds no record of which folder is the project (it was listed by a release that did not record folders)".to_string(),
                false => format!("The folder at {} is not the one Resolute recorded", recorded.display()),
            },
        ),
    };
    format!("{said}{seen} {}", the_way_out_without_losing_anything(recorded, unrecorded))
}

pub(crate) fn a_folder_not_its_own_said(id: &ProjectId, folder: &Path) -> String {
    format!(
        "{} is listed as a project (id {}), but the folder there now is not the one Resolute recorded for it, so it is not shown as that project. The operator moves the original folder back to {}, or drops the entry with `resolute project remove --id {}`.",
        folder.display(),
        id.id_text(),
        folder.display(),
        id.id_text()
    )
}

pub(crate) fn droppable_by_id(data_root: &Path, id: &ProjectId) -> Result<PathBuf, String> {
    let entry = the_id_list(data_root)?
        .projects
        .into_iter()
        .find(|entry| &entry.id == id && entry.status != Status::Removed)
        .ok_or_else(|| format!("Resolute lists no project with the id {}. Nothing was changed. `resolute project list` names the id of each entry whose folder is not its own.", id.id_text()))?;
    if let Some(held) = needing_the_operator(data_root)?.into_iter().find(|held| &held.id == id) {
        return Err(format!("The project with the id {} is held for the operator, and removing it by its id would delete its share and leave its memory and history unreached. Nothing was removed. {}", id.id_text(), the_way_out_without_losing_anything(&held.folder, held.unrecorded)));
    }
    if entry.still_its_folder() {
        return Err(format!("{} is still this project's own folder, so it is removed by its path: `resolute project remove {}`. Nothing was changed.", entry.folder, crate::daemon::credentials::as_a_shell_word(&entry.folder)));
    }
    Ok(PathBuf::from(entry.folder))
}

#[cfg(test)]
thread_local! {
    static BEFORE_THE_LISTING: std::cell::RefCell<Option<Box<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    static BEFORE_THE_REMOVAL: std::cell::RefCell<Option<Box<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
}

pub(crate) fn status_put_back(data_root: &Path, id: &ProjectId, was: Status, why: &str) -> String {
    let put_back = changed(data_root, |list| {
        if let Some(entry) = list.projects.iter_mut().find(|entry| &entry.id == id && entry.status == Status::Removed) {
            entry.status = was;
        }
        Ok(())
    });
    match put_back {
        Ok(()) => why.to_string(),
        Err(again) => format!("{why} Putting it back as {} also failed ({again}), so it stays recorded as removed: the operator makes it a project again with New project on the Projects page, as admin.", was.id_status_word()),
    }
}

pub(crate) fn dropped_by_id(data_root: &Path, id: &ProjectId, password: &str) -> Result<(PathBuf, bool), String> {
    let folder = droppable_by_id(data_root, id)?;
    if password.is_empty() {
        return Err("Removing a project by its id needs the user password, and none was given. Nothing was removed. The operator types it where the act asks for it: on their own terminal for `resolute project remove --id`.".to_string());
    }
    crate::daemon::credentials::check_sign_in_password(data_root, password, "removing a project by its id")
        .map_err(|why| format!("The project was not removed: the user password entered for it was refused. {why} Nothing was removed."))?;
    let share = super::repo::share_of_the_id_held_for_removal(data_root, id, &folder).map_err(|why| why.replace("nothing was deleted", "nothing was removed").replace("Nothing was deleted", "Nothing was removed"))?;
    #[cfg(test)]
    BEFORE_THE_REMOVAL.with(|hook| hook.borrow().as_ref().map(|hook| hook()));
    let folder = changed(data_root, |list| {
        let Some(entry) = list.projects.iter_mut().find(|entry| &entry.id == id && entry.status != Status::Removed) else {
            return Err(format!("Resolute lists no project with the id {}. Nothing was changed. `resolute project list` names the id of each entry whose folder is not its own.", id.id_text()));
        };
        if entry.needs_the_operator() {
            return Err(format!("The project with the id {} is held for the operator, so it was not removed. {}", id.id_text(), the_way_out_without_losing_anything(Path::new(&entry.folder), entry.folder_id.is_none())));
        }
        if entry.still_its_folder() {
            return Err(format!("{} is still this project's own folder, so it is removed by its path: `resolute project remove {}`. Nothing was changed.", entry.folder, crate::daemon::credentials::as_a_shell_word(&entry.folder)));
        }
        let was = entry.status;
        entry.status = Status::Removed;
        Ok((PathBuf::from(&entry.folder), was))
    })?;
    let (folder, was) = folder;
    if let Err(why) = super::coordinator::forget_id(data_root, id) {
        return Err(status_put_back(data_root, id, was, &format!("{why} The project was not removed.")));
    }
    match &share {
        None => Ok((folder, false)),
        Some(held) => held.deleted().map(|()| (folder.clone(), held.one_is_held())).map_err(|why| {
            format!("The project with the id {} is removed from Resolute, but its share at {} could not be deleted: {why}. The operator deletes that folder.", id.id_text(), held.at().display())
        }),
    }
}

pub(crate) fn the_terminal_accepts_the_held_folder(data_root: &Path, id: &ProjectId, token: &str, folder: &Path, password: &str, open_beneath: super::lifecycle::OpenBeneath, drain: std::time::Duration) -> Result<Accepted, String> {
    let held = held_form(folder).map(PathBuf::from).unwrap_or_else(|_| folder.to_path_buf());
    let _accepting = super::lifecycle::moving(data_root, &held, "accepted", &|_| Vec::new(), drain)?;
    accepted_as_the_project(data_root, id, token, folder, password, open_beneath)
}

pub(crate) const REMOVE_BY_ID_RUN_BY_A_TOOL: &str = "`resolute project remove --id` runs only from the operator's own terminal, and this process is in a session's tool tree, so nothing was asked and nothing was changed. The operator runs `resolute project remove --id` in their own terminal.";

pub(crate) const ACCEPT_RUN_BY_A_TOOL: &str = "`resolute project accept` runs only from the operator's own terminal, and this process is in a session's tool tree, so nothing was asked and nothing was changed. The operator runs `resolute project accept` in their own terminal, or uses Accept on the Projects page.";

pub(crate) const BOOKKEEPING_ASIDE: &str = ".projects-set-aside-for-a-restore";

pub(crate) struct BookkeepingAside {
    _lock: crate::storage::lock::Guard,
    aside: PathBuf,
    moved: Vec<(PathBuf, PathBuf)>,
    writing: bool,
}

impl BookkeepingAside {
    pub(crate) fn writing_begun(&mut self) {
        self.writing = true;
    }

    pub(crate) fn aside_folder(&self) -> &Path {
        &self.aside
    }

    pub(crate) fn restored_over(self) {
        let _ = std::fs::remove_dir_all(&self.aside);
    }
}

impl Drop for BookkeepingAside {
    fn drop(&mut self) {
        if self.writing {
            return;
        }
        for (held, aside) in &self.moved {
            if std::fs::symlink_metadata(held).is_err() {
                let _ = std::fs::rename(aside, held);
            }
        }
        let _ = std::fs::remove_dir(&self.aside);
    }
}

pub(crate) fn leftover_set_aside_removed(data_root: &Path) {
    let _ = std::fs::remove_dir_all(data_root.join(BOOKKEEPING_ASIDE));
}

pub(crate) fn holds_more_than_the_set_aside(data_root: &Path, start_lock: &Path) -> bool {
    let aside = data_root.join(BOOKKEEPING_ASIDE);
    let locks = [crate::storage::lock::lock_file_of(&list_path(data_root)), crate::storage::lock::lock_file_of(&data_root.join(crate::memory::project::JOURNAL)), crate::storage::lock::lock_file_of(&data_root.join(super::coordinator::CLAIMS_FILE))];
    std::fs::read_dir(data_root).is_ok_and(|entries| entries.flatten().any(|entry| entry.path() != start_lock && entry.path() != aside && !locks.contains(&Some(entry.path()))))
}

pub(crate) fn holds_only_bookkeeping(data_root: &Path, start_lock: &Path) -> bool {
    let list = list_path(data_root);
    let Some(lock) = crate::storage::lock::lock_file_of(&list) else { return false };
    let journal = data_root.join(crate::memory::project::JOURNAL);
    let Some(journal_lock) = crate::storage::lock::lock_file_of(&journal) else { return false };
    let claims = data_root.join(super::coordinator::CLAIMS_FILE);
    let Some(claims_lock) = crate::storage::lock::lock_file_of(&claims) else { return false };
    let allowed = [claims, claims_lock, start_lock.to_path_buf(), list, lock, data_root.join(IDS_GIVEN_FILE), data_root.join(SHAPE_MARK_FILE), journal, journal_lock, data_root.join(BOOKKEEPING_ASIDE)];
    if !std::fs::read_dir(data_root).is_ok_and(|entries| entries.flatten().all(|entry| allowed.contains(&entry.path()))) {
        return false;
    }
    match held(data_root) {
        Ok(Held::Nothing) => true,
        Ok(Held::Ids(held)) => held.projects.is_empty() && held.retired.is_empty() && !held.shares_to_move,
        _ => false,
    }
}

pub(crate) fn only_bookkeeping_set_aside(data_root: &Path, start_lock: &Path) -> Option<Result<BookkeepingAside, String>> {
    if !holds_only_bookkeeping(data_root, start_lock) {
        return None;
    }
    let list = list_path(data_root);
    let lock = crate::storage::lock::exclusive(&list);
    if !lock.was_taken() || !holds_only_bookkeeping(data_root, start_lock) {
        return None;
    }
    let ids = data_root.join(IDS_GIVEN_FILE);
    let aside = data_root.join(BOOKKEEPING_ASIDE);
    let cannot = |err: std::io::Error| format!("The list of projects in {} could not be set aside inside it: {err}. Nothing was changed. The operator fixes the permissions of {} and runs this again.", data_root.display(), data_root.display());
    if let Err(err) = std::fs::create_dir(&aside).or_else(|err| if err.kind() == std::io::ErrorKind::AlreadyExists && aside.is_dir() { Ok(()) } else { Err(err) }) {
        return Some(Err(cannot(err)));
    }
    let mut set = BookkeepingAside { _lock: lock, aside, moved: Vec::new(), writing: false };
    for held in [list, ids, data_root.join(SHAPE_MARK_FILE), data_root.join(crate::memory::project::JOURNAL), data_root.join(super::coordinator::CLAIMS_FILE)] {
        if std::fs::symlink_metadata(&held).is_err() {
            continue;
        }
        let Some(name) = held.file_name() else { continue };
        let to = set.aside.join(name);
        if let Err(err) = std::fs::rename(&held, &to) {
            return Some(Err(cannot(err)));
        }
        set.moved.push((held, to));
    }
    Some(Ok(set))
}

pub(crate) fn sessions_open_on_disk(data_root: &Path) -> impl Fn(&Path) -> Vec<String> + '_ {
    move |root| {
        let mut open = sessions_on_disk_open_beneath(data_root, root);
        open.extend(sessions_on_disk_open_in_a_folder_holding(data_root, root));
        open
    }
}

pub(crate) fn a_folder_holding(folder: &Path, session_folder: &Path) -> bool {
    let canonical = std::fs::canonicalize(folder).ok();
    let session_canonical = std::fs::canonicalize(session_folder).ok();
    [Some(folder), canonical.as_deref()].into_iter().flatten().any(|folder| folder.starts_with(session_folder) || session_canonical.as_deref().is_some_and(|session_folder| folder.starts_with(session_folder)))
}

pub(crate) fn a_folder_at_or_around(folder: &Path, session_folder: &Path) -> bool {
    let canonical = std::fs::canonicalize(folder).ok();
    let beneath = session_folder.starts_with(folder) || canonical.as_deref().is_some_and(|canonical| session_folder.starts_with(canonical)) || std::fs::canonicalize(session_folder).is_ok_and(|session_folder| session_folder.starts_with(folder));
    beneath || a_folder_holding(folder, session_folder)
}

fn sessions_on_disk_open_in_a_folder_holding(data_root: &Path, folder: &Path) -> Vec<String> {
    let layout = crate::storage::Layout::at(data_root);
    crate::cli::sessions_cmd::session_ids(&layout)
        .into_iter()
        .filter(|id| crate::session::Meta::read(&layout, id).is_some_and(|meta| !meta.state.is_terminal() && !meta.project_path.is_empty() && a_folder_holding(folder, Path::new(&meta.project_path))))
        .collect()
}

fn sessions_open_around(list: &IdList, folder: &Path, open_beneath: super::lifecycle::OpenBeneath) -> Vec<String> {
    let mut open = open_beneath(folder);
    for entry in list.projects.iter().filter(|entry| entry.status != Status::Removed) {
        let other = Path::new(&entry.folder);
        if other != folder && folder.starts_with(other) {
            open.extend(open_beneath(other));
        }
    }
    open.sort();
    open.dedup();
    open
}

#[derive(Debug)]
pub(crate) struct Accepted {
    pub(crate) id: ProjectId,
    pub(crate) folder: PathBuf,
}

fn acceptance_checked(data_root: &Path, id: &ProjectId, token: &str, folder: &Path, open_beneath: super::lifecycle::OpenBeneath) -> Result<(Entry, PathBuf), String> {
    let nothing = "Nothing was changed.";
    if !folder.is_absolute() {
        return Err(format!("`{}` is not an absolute path, so it does not name the folder. {nothing} The operator gives the full path, as the Projects page and `resolute project list` show it.", folder.display()));
    }
    let named = PathBuf::from(held_form(folder).map_err(|why| format!("{why} {nothing}"))?);
    if folder_now(&named).is_none() {
        return Err(format!("{} is not a folder, so it cannot be accepted as a project. {nothing} The operator gives the folder the project is in.", named.display()));
    }
    let list = the_id_list(data_root)?;
    if let Some(removed) = list.projects.iter().find(|entry| &entry.id == id && entry.status == Status::Removed) {
        return Err(format!(
            "The project with the id {} was removed from Resolute, so there is nothing to accept: {} is kept as history only. {nothing} The operator makes the folder a project again with New project on the Projects page, as admin (signed in to the page with the user password).",
            id.id_text(),
            removed.folder
        ));
    }
    let Some(entry) = list.projects.iter().find(|entry| &entry.id == id && entry.status != Status::Removed) else {
        return Err(format!("Resolute lists no project with the id {}. {nothing} The operator reloads the Projects page (or runs `resolute project list`), which names each project it holds for the operator, with its id.", id.id_text()));
    };
    if entry.folder_standing() == Standing::NotIt {
        return Err(format!("{} {nothing}", a_folder_not_its_own_said(id, Path::new(&entry.folder))));
    }
    if !entry.needs_the_operator() {
        return Err(format!("The project with the id {} is not held for the operator, so there is nothing to accept. {nothing} The operator reloads the Projects page (or runs `resolute project list`), which names each project that is.", id.id_text()));
    }
    if named != Path::new(&entry.folder) {
        return Err(format!(
            "{} is not the folder Resolute recorded for this project, {}. Accepting another folder is a move of the project, and {} {nothing}",
            named.display(),
            entry.folder,
            super::MOVING_A_PROJECT_IS_NOT_AVAILABLE_YET
        ));
    }
    if folder_identity(&named).as_deref() != Some(token) {
        return Err(format!("The folder at {} is not the one shown with the identity `{token}`: it was replaced since. {nothing} The operator reloads the Projects page (or runs `resolute project list` again), then accepts the folder it shows.", named.display()));
    }
    the_board_is_its_own(&list, entry, &named, &super::Seal::of_data_root(data_root)?)?;
    no_session_open_around(&list, &named, open_beneath)?;
    Ok((entry.clone(), named))
}

fn no_session_open_around(list: &IdList, folder: &Path, open_beneath: super::lifecycle::OpenBeneath) -> Result<(), String> {
    let open = sessions_open_around(list, folder, open_beneath);
    if open.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{} has {} session(s) open in it or in a folder that holds it ({}), and a session there could be what put this folder here. Nothing was changed. The operator ends them first, from the session's menu or with `resolute kill <session>`, then accepts the folder.",
        folder.display(),
        open.len(),
        open.join(", ")
    ))
}

fn the_board_is_its_own(list: &IdList, entry: &Entry, folder: &Path, seal: &super::Seal) -> Result<(), String> {
    let Some(first) = first_board_line(folder) else {
        return Ok(());
    };
    let head = head_of(&first);
    let others = || list.projects.iter().filter(|other| other.id != entry.id && other.status != Status::Removed);
    let Some(other) = others().find(|other| other.board_head.as_deref() == Some(head.as_str())).or_else(|| others().find(|other| seal.opens_for(&other.id, &first))) else {
        return Ok(());
    };
    let once_moved_aside = match first_board_line(Path::new(&other.folder)).is_some_and(|held| held == first) {
        true => "then makes the moved folder a project of its own with Make it a new project on the Projects page, which sets the copied board aside and takes nothing from that project".to_string(),
        false => format!("and the moved folder then reads as the project at {} moved there, because that folder's board no longer begins with this line; moving a project is not available yet, so the operator moves it back to {} to make it that project again", other.folder, other.folder),
    };
    Err(format!(
        "The board in {} begins with the first line of another project, the one at {} (id {}), so this folder is not accepted as the project with the id {}. Nothing was changed. The operator moves this folder aside, which ends the hold, {once_moved_aside}.",
        folder.display(),
        other.folder,
        other.id.id_text(),
        entry.id.id_text()
    ))
}

pub(crate) fn acceptance_allowed(data_root: &Path, id: &ProjectId, token: &str, folder: &Path, open_beneath: super::lifecycle::OpenBeneath) -> Result<(), String> {
    acceptance_checked(data_root, id, token, folder, open_beneath).map(|_| ())
}

pub(crate) fn accepted_as_the_project(data_root: &Path, id: &ProjectId, token: &str, folder: &Path, password: &str, open_beneath: super::lifecycle::OpenBeneath) -> Result<Accepted, String> {
    accepted_as_the_project_from(data_root, id, token, folder, password, open_beneath, "accepting a folder as a project")
}

pub(crate) fn accepted_as_the_project_from(data_root: &Path, id: &ProjectId, token: &str, folder: &Path, password: &str, open_beneath: super::lifecycle::OpenBeneath, from: &str) -> Result<Accepted, String> {
    let (_, named) = acceptance_checked(data_root, id, token, folder, open_beneath)?;
    if password.is_empty() {
        return Err("Accepting a folder as a project needs the user password, and none was given. Nothing was changed. The operator types it where the act asks for it: in Accept on the Projects page, or on their own terminal for `resolute project accept`.".to_string());
    }
    crate::daemon::credentials::check_sign_in_password(data_root, password, from)
        .map_err(|why| format!("The folder was not accepted: the user password entered for it was refused. {why} Nothing was changed."))?;
    let seal = super::Seal::of_data_root(data_root)?;
    changed(data_root, |list| {
        no_session_open_around(list, &named, open_beneath)?;
        if let Some(entry) = list.projects.iter().find(|entry| &entry.id == id && entry.status != Status::Removed) {
            the_board_is_its_own(list, entry, &named, &seal)?;
        }
        let Some(entry) = list.projects.iter_mut().find(|entry| &entry.id == id && entry.status != Status::Removed) else {
            return Err(format!("The project with the id {} is no longer listed, so nothing was accepted. Nothing was changed. The operator reloads the Projects page (or runs `resolute project list`), then acts again.", id.id_text()));
        };
        if !entry.needs_the_operator() || Path::new(&entry.folder) != named {
            return Err(format!("The project with the id {} is no longer held at {}, so nothing was accepted. Nothing was changed. The operator reloads the Projects page (or runs `resolute project list`), then acts again.", id.id_text(), named.display()));
        }
        if folder_identity(&named).as_deref() != Some(token) {
            return Err(format!("The folder at {} was replaced while this ran, so it was not accepted. Nothing was changed. The operator reloads the Projects page (or runs `resolute project list` again), then accepts the folder it shows.", named.display()));
        }
        let Some(now) = folder_now(&named) else {
            return Err(format!("The folder at {} cannot be read now, so it was not accepted. Nothing was changed. The operator checks that the folder is there and readable by the account Resolute runs as, then accepts it again.", named.display()));
        };
        entry.identity_recorded(&now);
        entry.board_head = board_head_of(&named).or_else(|| entry.board_head.clone());
        Ok(())
    })?;
    Ok(Accepted { id: id.clone(), folder: named })
}

pub fn folder_of(data_root: &Path, id: &ProjectId) -> Result<Option<PathBuf>, String> {
    Ok(the_id_list(data_root)?.projects.into_iter().find(|entry| &entry.id == id).map(|entry| PathBuf::from(entry.folder)))
}

pub(crate) fn status_of(data_root: &Path, id: &ProjectId) -> Result<Option<Status>, String> {
    Ok(the_id_list(data_root)?.projects.into_iter().find(|entry| &entry.id == id).map(|entry| entry.status))
}

pub(crate) fn folders_with(data_root: &Path, status: Status) -> Result<Vec<PathBuf>, String> {
    Ok(the_id_list(data_root)?.projects.into_iter().filter(|entry| entry.status == status && entry.still_its_folder()).map(|entry| PathBuf::from(entry.folder)).collect())
}

pub(crate) fn the_listed_project_holding(data_root: &Path, root: &Path) -> Result<Option<(PathBuf, Status)>, String> {
    Ok(the_id_list(data_root)?
        .projects
        .into_iter()
        .filter(|entry| entry.status != Status::Removed && entry.still_its_folder())
        .map(|entry| (PathBuf::from(entry.folder), entry.status))
        .filter(|(folder, _)| root.starts_with(folder) || std::fs::canonicalize(folder).is_ok_and(|folder| root.starts_with(folder)))
        .max_by_key(|(folder, _)| folder.components().count()))
}

pub(crate) fn listed_as(data_root: &Path, root: &Path) -> Result<ProjectId, String> {
    listed_as_with(data_root, root, true)
}

pub(crate) fn listed_as_without_reactivating(data_root: &Path, root: &Path) -> Result<ProjectId, String> {
    listed_as_with(data_root, root, false)
}

pub(crate) const REACTIVATING_A_REMOVED_PROJECT_NEEDS_ADMIN: &str = "was removed from Resolute, and making it a project again brings back its id and its private memory, which takes admin on this page. Nothing was made. The operator signs in to the Projects page with the user password, or uses the page on this machine's loopback address, and makes it a project again there.";

fn listed_as_with(data_root: &Path, root: &Path, may_reactivate: bool) -> Result<ProjectId, String> {
    let at = held_form(root)?;
    let held_now = the_id_list_as_read(data_root)
        .projects
        .iter()
        .find(|entry| entry.folder == at && entry.status != Status::Removed && entry.needs_the_operator())
        .map(|entry| the_hold_now(data_root, &entry.id))
        .unwrap_or_default();
    #[cfg(test)]
    BEFORE_THE_LISTING.with(|hook| hook.borrow().as_ref().map(|hook| hook()));
    changed(data_root, |list| {
        if let Some(entry) = list.projects.iter_mut().find(|entry| entry.folder == at && entry.still_its_folder()) {
            if let Some(refused) = new_project_refused(Path::new(&at), entry.status, may_reactivate) {
                return Err(refused);
            }
            entry.status = Status::Project;
            return Ok(entry.id.clone());
        }
        if let Some(entry) = list.projects.iter().find(|entry| entry.folder == at && entry.status != Status::Removed && entry.needs_the_operator()) {
            return Err(format!("{} Nothing was changed.", a_hold_said_for(&entry.id, Path::new(&entry.folder), Path::new(&at), &held_now)));
        }
        let id = a_fresh_id(list)?;
        list.projects.push(Entry::fresh(id.clone(), at, Status::Project));
        Ok(id)
    })
}

pub(crate) fn stands(data_root: &Path, root: &Path, status: Status) -> Result<Status, String> {
    let at = held_form(root)?;
    let may_move_from: &[Status] = match status {
        Status::Closed => &[Status::Project],
        Status::Project => &[Status::Closed],
        Status::Removed => &[Status::Project, Status::Closed],
    };
    changed(data_root, |list| {
        match list.projects.iter_mut().find(|entry| entry.folder == at && entry.still_its_folder()) {
            Some(entry) if entry.status == status => Ok(status),
            Some(entry) if may_move_from.contains(&entry.status) => {
                let was = entry.status;
                entry.status = status;
                Ok(was)
            }
            Some(entry) => {
                Err(format!(
                    "{at} was {} while this ran, so it was not {}. Nothing was changed. The operator reloads the Projects page (or runs `resolute project list`) to see where it stands now, then acts again.",
                    entry.status.id_status_word(),
                    status.id_status_word()
                ))
            }
            None if status == Status::Project => Err(format!("{at} stopped being this project's own folder while this ran, so it was not reopened. Nothing was changed. The operator reloads the Projects page (or runs `resolute project list`) to see where it stands now, then acts again.")),
            None => Err(format!(
                "{at} is not a project Resolute lists, so it was not {}. Nothing was changed. The operator makes it one with New project on the Projects page.",
                status.id_status_word()
            )),
        }
    })
}

pub(crate) fn new_project_refused(at: &Path, status: Status, may_reactivate: bool) -> Option<String> {
    match status {
        Status::Closed => Some(format!("{} is a closed project, and New project does not open it again. Nothing was changed. The operator reopens it with Reopen under Closed projects on the Projects page, or with `resolute project reopen {}`.", at.display(), crate::daemon::credentials::as_a_shell_word(&at.display().to_string()))),
        Status::Removed if !may_reactivate => Some(format!("{} {REACTIVATING_A_REMOVED_PROJECT_NEEDS_ADMIN}", at.display())),
        Status::Removed | Status::Project => None,
    }
}

fn a_fresh_id(list: &IdList) -> Result<ProjectId, String> {
    loop {
        let id = ProjectId::fresh()?;
        if !list.projects.iter().any(|entry| entry.id == id) {
            return Ok(id);
        }
    }
}

fn changed<T>(data_root: &Path, change: impl FnOnce(&mut IdList) -> Result<T, String>) -> Result<T, String> {
    let path = list_path(data_root);
    let read_first = matches!(held(data_root), Ok(Held::Folders(_) | Held::Nothing)).then(|| super::sessions_ran_in(data_root));
    let lock = crate::storage::lock::exclusive(&path);
    if !lock.was_taken() {
        return Err(super::not_locked(&path));
    }
    let mut list = match held(data_root)? {
        Held::Nothing | Held::Folders(_) if !sessions_readable(data_root) => {
            let sessions = crate::storage::Layout::at(data_root).sessions();
            return Err(format!(
                "{} cannot be read, so the projects sessions ran in cannot be given their ids. Nothing was written, so no project is lost. The operator restores read access to it (its owner or permissions), then acts again.",
                sessions.display()
            ));
        }
        Held::Nothing => {
            if let Some(given) = ids_were_given(data_root) {
                return Err(a_lost_list(data_root, &given));
            }
            let list = IdList { folders_recorded: true, ..given_ids(Vec::new(), read_first.unwrap_or_else(|| super::sessions_ran_in(data_root)), super::Seal::if_kept(data_root).as_ref()) };
            written(&path, &list)?;
            list
        }
        Held::Folders(folders) => {
            let list = IdList { folders_recorded: true, ..given_ids(folders, read_first.unwrap_or_else(|| super::sessions_ran_in(data_root)), super::Seal::if_kept(data_root).as_ref()) };
            written(&path, &list)?;
            list
        }
        Held::Ids(list) => list,
    };
    if list.shape_absent {
        if rewritten_by_an_older_release(data_root, &list) {
            let seal = super::Seal::if_kept(data_root);
            for entry in &mut list.projects {
                let first = first_board_line(Path::new(&entry.folder));
                entry.sealed_with_id = first.as_ref().is_none_or(|first| seal.as_ref().is_some_and(|seal| seal.opens_for(&entry.id, first)));
                if entry.board_head.is_none() && first.is_some() && entry.sealed_with_id {
                    entry.board_head = first.map(|line| head_of(&line));
                    if entry.folder_id.is_none() {
                        entry.identity_recorded_from_the_folder();
                    }
                }
            }
            list.list_noted(format!(
                "{} was rewritten by an older release, which keeps only each project's id, folder and status. Which boards are sealed with their project's id was worked out again from each board's first line, and each board's first line and folder are recorded again; nothing was lost.",
                path.display()
            ));
        }
        list.shape_absent = false;
        written(&path, &list)?;
    }
    if set_aside_carried(data_root, &mut list)? {
        written(&path, &list)?;
        for file in [super::CLOSED_FILE, super::REMOVED_FILE] {
            match std::fs::remove_file(data_root.join(file)) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(format!("{} was carried into {} but could not be removed: {err}. The operator removes it, then acts again.", data_root.join(file).display(), path.display())),
            }
        }
    }
    if !list.folders_recorded {
        folders_recorded_once(data_root, &mut list);
        written(&path, &list)?;
    }
    let mut headed = false;
    let seal = super::Seal::if_kept(data_root);
    for entry in list.projects.iter_mut().filter(|entry| entry.board_head.is_none()) {
        let folder = Path::new(&entry.folder);
        let its_folder = folder_now(folder).zip(entry.folder_id.as_deref()).is_some_and(|(now, held)| compared_with(held, &now) != SameFolder::No);
        if its_folder && let Some(first) = first_board_line(folder).filter(|first| seal.as_ref().is_some_and(|seal| seal.opens_for(&entry.id, first))) {
            entry.board_head = Some(head_of(&first));
            headed = true;
        }
    }
    for entry in list.projects.iter_mut().filter(|entry| !entry.sealed_with_id && entry.board_head.is_none()) {
        let the_recorded_folder = folder_now(Path::new(&entry.folder)).zip(entry.folder_id.as_deref()).is_some_and(|(now, held)| compared_with(held, &now) == SameFolder::Fully);
        if the_recorded_folder {
            entry.board_head = board_head_of(Path::new(&entry.folder));
            headed |= entry.board_head.is_some();
        }
    }
    headed |= folder_identities_recorded(data_root, &mut list);
    if headed {
        written(&path, &list)?;
    }
    if list.shares_to_move || shares_by_path_left(data_root, &list) {
        let before = list.clone();
        list.shares_to_move = shares_moved(data_root, &list)?;
        if list != before {
            written(&path, &list)?;
        }
    }
    let owners = list.projects.iter().map(|entry| (entry.id.clone(), PathBuf::from(&entry.folder), entry.still_its_folder())).collect::<Vec<_>>();
    if let Err(why) = crate::memory::project::capture_held(&crate::storage::Layout::at(data_root), &owners) {
        crate::output::tell_whoever_acted(&why);
    }
    if let Err(why) = super::coordinator::capture_held(data_root, &owners) {
        crate::output::tell_whoever_acted(&why);
    }
    let before = list.clone();
    let out = change(&mut list)?;
    if list != before {
        written(&path, &list)?;
    }
    Ok(out)
}

fn folders_recorded_once(data_root: &Path, list: &mut IdList) {
    let (sessions, unread) = super::sessions_ran_in(data_root);
    let mut held_for_an_unread_log = Vec::new();
    let seal = super::Seal::if_kept(data_root);
    let others: Vec<(ProjectId, String)> = list.projects.iter().map(|entry| (entry.id.clone(), entry.folder.clone())).collect();
    for entry in list.projects.iter_mut().filter(|entry| entry.folder_id.is_none()) {
        let folder = Path::new(&entry.folder);
        let Some(now) = folder_now(folder) else { continue };
        let first = first_board_line(folder);
        if !the_board_may_be_recorded(entry, first.as_deref(), seal.as_ref(), &others, &sessions) {
            tried_and_not_recorded(data_root, entry, &now, &sessions, &unread, others.iter().map(|(_, folder)| folder.clone()).collect());
            continue;
        }
        if now.born.is_some() && born_after_the_first_session(&now, &sessions, &entry.folder) {
            tried_and_not_recorded(data_root, entry, &now, &sessions, &unread, others.iter().map(|(_, folder)| folder.clone()).collect());
            continue;
        }
        if now.born.is_some() && first.is_some() && !unread.is_empty() {
            tried_and_not_recorded(data_root, entry, &now, &sessions, &unread, others.iter().map(|(_, folder)| folder.clone()).collect());
            held_for_an_unread_log.push(entry.folder.clone());
            continue;
        }
        entry.identity_recorded(&now);
        entry.board_head = first.map(|line| head_of(&line));
    }
    if !held_for_an_unread_log.is_empty() {
        list.list_noted(format!(
            "When this release first read the list of projects, {} session log(s) could not be read ({}), so whether a session ran in {} before its folder was made is not known, and that folder was not taken as its project: it is held for the operator. The operator accepts it with `resolute project accept` or Accept on the Projects page once they know it is the project; restoring read access to those logs (their owner or permissions) lets Resolute take it by itself only where a readable session record shows the folder is older than the first session in it.",
            unread.len(),
            unread.join(", "),
            held_for_an_unread_log.join(", ")
        ));
    }
    list.folders_recorded = true;
}

pub(crate) fn same_directory(one: &Path, other: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let the_directory = |folder: &Path| std::fs::metadata(folder).ok().filter(|found| found.is_dir()).map(|found| (found.dev(), found.ino()));
    one == other || the_directory(one).is_some_and(|held| the_directory(other) == Some(held))
}

fn the_board_may_be_recorded(entry: &Entry, first: Option<&str>, seal: Option<&super::Seal>, listed: &[(ProjectId, String)], sessions: &[(String, PathBuf, String)]) -> bool {
    let Some(first) = first else { return true };
    let Some(seal) = seal else { return false };
    if seal.opens_for(&entry.id, first) {
        return true;
    }
    let another_folder = |folder: &Path| !same_directory(folder, Path::new(&entry.folder));
    let elsewhere = listed.iter().filter(|(id, _)| *id != entry.id).map(|(_, folder)| PathBuf::from(folder));
    let ran_in = sessions.iter().map(|(_, folder, _)| folder.clone());
    seal.opens_before_ids(first) && !elsewhere.chain(ran_in).filter(|folder| another_folder(folder)).any(|folder| first_board_line(&folder).as_deref() == Some(first))
}

fn born_after_the_first_session(now: &FolderNow, sessions: &[(String, PathBuf, String)], folder: &str) -> bool {
    let born = now.born.as_deref().and_then(|born| born.split_once('.')).and_then(|(secs, _)| secs.parse::<i64>().ok());
    matches!((born, first_session_seconds(sessions, folder)), (Some(born), Some(first)) if born > first)
}

fn first_session_seconds(sessions: &[(String, PathBuf, String)], folder: &str) -> Option<i64> {
    sessions.iter().filter(|(_, ran_in, _)| same_directory(ran_in, Path::new(folder))).filter_map(|(_, _, started)| crate::events::clock::epoch_from_iso8601(started)).min()
}

fn born_before_the_first_session(now: &FolderNow, sessions: &[(String, PathBuf, String)], folder: &str) -> bool {
    let born = now.born.as_deref().and_then(|born| born.split_once('.')).and_then(|(secs, _)| secs.parse::<i64>().ok());
    matches!((born, first_session_seconds(sessions, folder)), (Some(born), Some(first)) if born <= first)
}

#[derive(Clone, PartialEq, Eq)]
struct TriedUnrecorded {
    folder: String,
    board: Option<String>,
    sessions: Vec<(String, Option<std::time::SystemTime>)>,
    started: std::collections::BTreeSet<String>,
    unread: Vec<String>,
    listed: Vec<String>,
}

fn folders_listed(list: &IdList) -> Vec<String> {
    list.projects.iter().map(|entry| entry.folder.clone()).collect()
}

fn tried_unrecorded() -> &'static std::sync::Mutex<std::collections::HashMap<(PathBuf, String), TriedUnrecorded>> {
    static TRIED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<(PathBuf, String), TriedUnrecorded>>> = std::sync::OnceLock::new();
    TRIED.get_or_init(Default::default)
}

fn sessions_and_their_log_times(data_root: &Path) -> Vec<(String, Option<std::time::SystemTime>)> {
    let layout = crate::storage::Layout::at(data_root);
    let mut seen: Vec<(String, Option<std::time::SystemTime>)> = crate::cli::sessions_cmd::session_ids(&layout)
        .into_iter()
        .map(|id| {
            let written = std::fs::metadata(layout.session_events(&id)).and_then(|found| found.modified()).ok();
            (id, written)
        })
        .collect();
    seen.sort();
    seen
}

fn the_sessions_key(sessions: &[(String, Option<std::time::SystemTime>)], started: &std::collections::BTreeSet<String>) -> Vec<(String, Option<std::time::SystemTime>)> {
    sessions.iter().map(|(id, written)| (id.clone(), if started.contains(id) { None } else { *written })).collect()
}

fn tried_now(data_root: &Path, entry: &Entry, now: &FolderNow, ran: &[(String, PathBuf, String)], unread: &[String], listed: Vec<String>) -> TriedUnrecorded {
    let started: std::collections::BTreeSet<String> = ran.iter().map(|(id, _, _)| id.clone()).collect();
    TriedUnrecorded {
        folder: now.identity_text(),
        board: first_board_line(Path::new(&entry.folder)),
        sessions: the_sessions_key(&sessions_and_their_log_times(data_root), &started),
        started,
        unread: unread.iter().map(|said| said.split_once(" (").map_or(said.as_str(), |(id, _)| id).to_string()).collect(),
        listed,
    }
}

fn tried_and_not_recorded(data_root: &Path, entry: &Entry, now: &FolderNow, ran: &[(String, PathBuf, String)], unread: &[String], listed: Vec<String>) {
    let tried = tried_now(data_root, entry, now, ran, unread, listed);
    tried_unrecorded().lock().unwrap_or_else(|e| e.into_inner()).insert((data_root.to_path_buf(), entry.id.id_text().to_string()), tried);
}

fn tried_and_unchanged(data_root: &Path, entry: &Entry, now: &FolderNow, listed: Vec<String>, sessions_now: &[(String, Option<std::time::SystemTime>)]) -> bool {
    let Some(tried) = tried_unrecorded().lock().unwrap_or_else(|e| e.into_inner()).get(&(data_root.to_path_buf(), entry.id.id_text().to_string())).cloned() else {
        return false;
    };
    let layout = crate::storage::Layout::at(data_root);
    tried.folder == now.identity_text()
        && tried.board == first_board_line(Path::new(&entry.folder))
        && tried.sessions == the_sessions_key(sessions_now, &tried.started)
        && tried.listed == listed
        && tried.unread.iter().all(|id| crate::cli::sessions_cmd::try_read_events(&layout, id).is_err())
}

fn needs_a_folder_identity_recorded(data_root: &Path, list: &IdList) -> bool {
    let mut seal = None;
    let mut sessions_now = None;
    list.projects.iter().any(|entry| match entry.folder_id.as_deref() {
        None => folder_now(Path::new(&entry.folder)).is_some_and(|now| {
            !list.folders_recorded || (now.born.is_some() && !tried_and_unchanged(data_root, entry, &now, folders_listed(list), sessions_now.get_or_insert_with(|| sessions_and_their_log_times(data_root))))
        }),
        Some(held) if entry.board_head.is_none() && first_board_line(Path::new(&entry.folder)).is_some() => {
            let folder = Path::new(&entry.folder);
            folder_now(folder).is_some_and(|now| compared_with(held, &now) != SameFolder::No)
                && first_board_line(folder).is_some_and(|first| seal.get_or_insert_with(|| super::Seal::if_kept(data_root)).as_ref().is_some_and(|seal| seal.opens_for(&entry.id, &first)))
        }
        Some(held) if held.matches(':').count() == 1 || held.ends_with(":-") => {
            let folder = Path::new(&entry.folder);
            let board = entry.board_head.as_ref().map(|head| board_head_of(folder).as_deref() == Some(head.as_str()));
            board == Some(true) && folder_now(folder).is_some_and(|now| now.born.is_some() && compared_with(held, &now) == SameFolder::ByInodeOnly)
        }
        Some(_) => false,
    })
}

fn folder_identities_recorded(data_root: &Path, list: &mut IdList) -> bool {
    let mut sessions = None;
    let mut recorded = false;
    let seal = super::Seal::if_kept(data_root);
    let listed: Vec<(ProjectId, String)> = list.projects.iter().map(|entry| (entry.id.clone(), entry.folder.clone())).collect();
    for entry in &mut list.projects {
        let folder = Path::new(&entry.folder);
        let Some(now) = folder_now(folder) else { continue };
        let board = entry.board_head.as_ref().map(|head| board_head_of(folder).as_deref() == Some(head.as_str()));
        match entry.folder_id.as_deref() {
            None => {
                let (ran, unread) = sessions.get_or_insert_with(|| super::sessions_ran_in(data_root)).clone();
                let board_may = board == Some(true) || the_board_may_be_recorded(entry, first_board_line(folder).as_deref(), seal.as_ref(), &listed, &ran);
                if board != Some(false) && board_may && born_before_the_first_session(&now, &ran, &entry.folder) {
                    entry.identity_recorded(&now);
                    recorded = true;
                } else if now.born.is_some() {
                    tried_and_not_recorded(data_root, entry, &now, &ran, &unread, listed.iter().map(|(_, folder)| folder.clone()).collect());
                }
            }
            Some(held) if board == Some(true) && now.born.is_some() && compared_with(held, &now) == SameFolder::ByInodeOnly => {
                entry.identity_recorded(&now);
                recorded = true;
            }
            Some(_) => {}
        }
    }
    recorded
}

fn sessions_readable(data_root: &Path) -> bool {
    match std::fs::read_dir(crate::storage::Layout::at(data_root).sessions()) {
        Ok(_) => true,
        Err(err) => err.kind() == std::io::ErrorKind::NotFound,
    }
}

fn written(path: &Path, list: &IdList) -> Result<(), String> {
    crate::storage::atomic::write_replace(path, list.id_list_json().to_string().as_bytes(), crate::storage::perms::Policy::configured_for_operator(), crate::storage::perms::Class::Data)
        .map_err(|err| super::not_written(path, err))?;
    if let Some(data_root) = path.parent()
        && let Err(why) = marked_as_given(data_root).and_then(|()| shape_marked(data_root)) {
        crate::output::tell_whoever_acted(&why);
    }
    Ok(())
}

fn set_aside_carried(data_root: &Path, list: &mut IdList) -> Result<bool, String> {
    let mut carried = false;
    for (file, status) in [(super::CLOSED_FILE, Status::Closed), (super::REMOVED_FILE, Status::Removed)] {
        if std::fs::symlink_metadata(data_root.join(file)).is_err() {
            continue;
        }
        carried = true;
        for folder in super::folders_set_aside(data_root, file)? {
            let Ok(at) = held_form(&folder) else { continue };
            match list.projects.iter_mut().find(|entry| entry.folder == at) {
                Some(entry) if entry.status != Status::Removed => entry.status = status,
                Some(_) => {}
                None if super::holds_a_board(Path::new(&at)) => {
                    let id = a_fresh_id(list)?;
                    list.projects.push(Entry::from_before_ids(id, at, status));
                }
                None => {}
            }
        }
    }
    Ok(carried)
}

pub(crate) fn first_board_line(folder: &Path) -> Option<String> {
    use std::os::unix::fs::OpenOptionsExt;
    let records = folder.join(crate::reporting::PROJECT_SUBDIR);
    if !std::fs::symlink_metadata(&records).is_ok_and(|found| found.is_dir()) {
        return None;
    }
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(records.join(super::LOG_FILE)).ok()?;
    if !file.metadata().is_ok_and(|found| found.is_file()) {
        return None;
    }
    let mut first = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(std::io::Read::take(file, MOST_FIRST_LINE_BYTES)), &mut first).ok()?;
    let first = first.strip_suffix('\n')?.to_string();
    (!first.trim().is_empty()).then_some(first)
}

const MOST_FIRST_LINE_BYTES: u64 = 1024 * 1024;

fn a_new_entry(list: &mut IdList, folder: String) {
    let id = loop {
        match ProjectId::fresh() {
            Ok(id) if !list.projects.iter().any(|entry| entry.id == id) => break Some(id),
            Ok(_) => continue,
            Err(_) => break None,
        }
    };
    match id {
        Some(id) => list.projects.push(Entry::from_before_ids(id, folder, Status::Project)),
        None => list.list_noted(format!("{folder} was not given an id: /dev/urandom could not be read. The operator restores it, then makes the project again with New project.")),
    }
}

struct Candidate {
    folder: String,
    made: bool,
    started: String,
    first: Option<String>,
}

fn the_writer_of(first: &str, seal: Option<&super::Seal>) -> Option<String> {
    if !seal.is_some_and(|seal| seal.opens_before_ids(first)) {
        return None;
    }
    serde_json::from_str::<Value>(first).ok()?.get("by")?.get("session_id")?.as_str().map(str::to_string)
}

fn the_original<'a>(rivals: &[&'a Candidate], first: &str, started_by: &[(String, String)], seal: Option<&super::Seal>) -> Option<&'a str> {
    if let Some(writer) = the_writer_of(first, seal)
        && let Some((_, folder)) = started_by.iter().find(|(session, _)| *session == writer)
        && let Some(original) = rivals.iter().find(|rival| rival.folder == *folder)
    {
        return Some(original.folder.as_str());
    }
    let made: Vec<&&Candidate> = rivals.iter().filter(|rival| rival.made).collect();
    if made.len() == 1 {
        return Some(made[0].folder.as_str());
    }
    if made.len() > 1 {
        return None;
    }
    let earliest = rivals.iter().map(|rival| rival.started.as_str()).min().unwrap_or_default();
    let at_earliest: Vec<&&Candidate> = rivals.iter().filter(|rival| rival.started == earliest).collect();
    (!earliest.is_empty() && at_earliest.len() == 1).then(|| at_earliest[0].folder.as_str())
}

fn given_ids(listed: Vec<String>, (ran_in, unread): (Vec<(String, PathBuf, String)>, Vec<String>), seal: Option<&super::Seal>) -> IdList {
    let mut list = IdList { shares_to_move: true, ..IdList::default() };
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut started_by: Vec<(String, String)> = Vec::new();
    let made = listed.into_iter().map(|folder| (PathBuf::from(folder), true, None));
    let found = ran_in.into_iter().filter(|(_, folder, _)| super::holds_a_board(folder)).map(|(session, folder, started)| (folder, false, Some((session, started))));
    for (given, made, session) in made.chain(found) {
        let Ok(folder) = held_form(&given) else {
            if made {
                list.list_noted(format!("{} was not given an id: it is not an absolute path. The operator makes the project again with New project if it is one.", given.display()));
            }
            continue;
        };
        if let Some((session, _)) = &session {
            started_by.push((session.clone(), folder.clone()));
        }
        let started = session.map(|(_, started)| started).unwrap_or_default();
        if let Some(held) = candidates.iter_mut().find(|held| held.folder == folder) {
            if folder != given.display().to_string() {
                list.list_noted(format!("{} and {} name one folder, so they were given one id; {} is how it is held now.", given.display(), folder, folder));
            }
            if !started.is_empty() && (held.started.is_empty() || started < held.started) {
                held.started = started;
            }
            continue;
        }
        if folder != given.display().to_string() && made {
            list.list_noted(format!("{} and {} name one folder, so they were given one id; {} is how it is held now.", given.display(), folder, folder));
        }
        let first = first_board_line(Path::new(&folder));
        candidates.push(Candidate { folder, made, started, first });
    }
    for candidate in &candidates {
        let Some(first) = &candidate.first else {
            a_new_entry(&mut list, candidate.folder.clone());
            continue;
        };
        let rivals: Vec<&Candidate> = candidates.iter().filter(|other| other.first.as_ref() == Some(first)).collect();
        if rivals.len() == 1 {
            a_new_entry(&mut list, candidate.folder.clone());
            continue;
        }
        match the_original(&rivals, first, &started_by, seal) {
            Some(original) if original == candidate.folder => a_new_entry(&mut list, candidate.folder.clone()),
            Some(original) => list.list_noted(format!(
                "{} holds a copy of the board of the project at {original}, which Resolute's own records name as where it began, so it was given no id and is not a project. The operator makes it a new project of its own on the Projects page if it should be one.",
                candidate.folder
            )),
            None => {
                let mut named: Vec<&str> = rivals.iter().map(|rival| rival.folder.as_str()).collect();
                named.sort_unstable();
                list.list_noted(format!(
                    "{} hold the same board, and Resolute holds nothing that says which is the original, so none of them was given an id. The operator makes the right one a project with New project; the others are then copies.",
                    named.join(" and ")
                ));
            }
        }
    }
    if !unread.is_empty() {
        list.list_noted(format!(
            "{} session(s) could not be read while projects were given ids ({}), so a project known only through them is not listed. The operator repairs or removes those sessions, then makes such a project with New project.",
            unread.len(),
            unread.join(", ")
        ));
    }
    list
}

fn shares_moved(data_root: &Path, list: &IdList) -> Result<bool, String> {
    let mut pending = false;
    for entry in &list.projects {
        let was = super::repo::held_by_path(data_root, Path::new(&entry.folder));
        let now = super::repo::held_for(data_root, &entry.id);
        let found = |path: &Path| std::fs::symlink_metadata(path).is_ok();
        if !found(&was) && !found(&super::repo::the_lock_of(&was)) {
            continue;
        }
        if found(&now) {
            pending = true;
            continue;
        }
        let Some(_held) = super::repo::a_share_lock_taken(&was) else {
            pending = true;
            continue;
        };
        std::fs::rename(&was, &now).map_err(|err| {
            format!(
                "The share Resolute held for {} at {} could not be moved to {}: {err}. Nothing else was changed; the operator restores write access to Resolute's data folder, then acts again.",
                entry.folder,
                was.display(),
                now.display()
            )
        })?;
        let _ = std::fs::remove_dir(super::repo::the_lock_of(&was));
    }
    Ok(pending)
}

fn shares_said(data_root: &Path, list: &IdList) -> Vec<String> {
    let mut said = Vec::new();
    for entry in &list.projects {
        let was = super::repo::held_by_path(data_root, Path::new(&entry.folder));
        let now = super::repo::held_for(data_root, &entry.id);
        if std::fs::symlink_metadata(&was).is_err() {
            continue;
        }
        if std::fs::symlink_metadata(&now).is_ok() {
            said.push(format!(
                "The project at {} has two shares, {} (held by its path, from before ids) and {} (held by its id), so neither was changed. The operator decides which to keep and removes the other folder; the next start then finishes.",
                entry.folder,
                was.display(),
                now.display()
            ));
        } else if super::repo::a_share_is_running(&was) {
            said.push(format!("A share of the project at {} is running, so its share stays at {} until it ends; it moves to {} at the next start after that.", entry.folder, was.display(), now.display()));
        }
    }
    said
}

#[cfg_attr(not(test), expect(dead_code))]
pub(crate) fn every_project_held(data_root: &Path) -> Result<Vec<(ProjectId, PathBuf, Status)>, String> {
    Ok(the_id_list(data_root)?.projects.into_iter().map(|entry| (entry.id, PathBuf::from(entry.folder), entry.status)).collect())
}

pub(crate) fn memory_owners(data_root: &Path) -> Result<Vec<(ProjectId, PathBuf, bool)>, String> {
    Ok(the_id_list(data_root)?.projects.iter().map(|entry| (entry.id.clone(), PathBuf::from(&entry.folder), entry.still_its_folder())).collect())
}

#[cfg_attr(not(test), expect(dead_code))]
pub(crate) fn id_recorded_for(data_root: &Path, folder: &Path) -> Result<Option<ProjectId>, String> {
    let at = held_form(folder)?;
    let list = the_id_list(data_root)?;
    let mut named = list.projects.iter().filter(|entry| entry.folder == at);
    let first = named.clone().find(|entry| !entry.sealed_with_id).or_else(|| named.next());
    Ok(first.map(|entry| entry.id.clone()))
}

pub(crate) fn seal_for(data_root: &Path, root: &Path) -> Result<Option<(ProjectId, bool)>, String> {
    let at = held_form(root)?;
    Ok(the_id_list(data_root)?.held_at_folder(&at).map(|entry| (entry.id.clone(), !entry.sealed_with_id)))
}

pub(crate) fn board_begun(data_root: &Path, root: &Path, first: &str) -> Result<(), String> {
    let at = held_form(root)?;
    let head = head_of(first);
    changed(data_root, |list| {
        if let Some(entry) = list.projects.iter_mut().find(|entry| entry.folder == at && entry.board_head.is_none() && entry.still_its_folder()) {
            entry.board_head = Some(head);
        }
        Ok(())
    })
}

fn the_id_list_as_read(data_root: &Path) -> IdList {
    match held(data_root) {
        Ok(Held::Ids(list)) => list,
        Ok(Held::Folders(folders)) => IdList {
            projects: folders
                .iter()
                .filter_map(|folder| held_form(Path::new(folder)).ok())
                .map(|folder| Entry::from_before_ids(ProjectId("0".repeat(ID_BYTES * 2)), folder, Status::Project))
                .collect(),
            ..IdList::default()
        },
        Ok(Held::Nothing) | Err(_) => IdList::default(),
    }
}

pub(crate) fn nearest_held(data_root: &Path, cwd: &Path, passed_over: Option<&Path>) -> Option<PathBuf> {
    let list = the_id_list_as_read(data_root);
    let start = PathBuf::from(held_form(cwd).ok()?);
    let passed_over = passed_over.and_then(|home| held_form(home).ok()).map(PathBuf::from);
    for dir in start.ancestors().filter(|dir| passed_over.as_deref() != Some(*dir)) {
        let at = dir.display().to_string();
        if list.held_at_folder(&at).is_some_and(|entry| entry.status != Status::Removed) {
            return Some(dir.to_path_buf());
        }
        if list.projects.iter().any(|entry| entry.folder == at && entry.status != Status::Removed && entry.needs_the_operator()) {
            return None;
        }
    }
    None
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FolderIs {
    Project(ProjectId),
    Moved { id: ProjectId, was: PathBuf },
    CopyOf { id: ProjectId, original: PathBuf },
    NeedsTheOperator { id: ProjectId, recorded: PathBuf },
    Neither,
}

pub(crate) fn what_folder_is(data_root: &Path, folder: &Path, seal: &super::Seal) -> Result<FolderIs, String> {
    let folder = held_form(folder)?;
    let list = the_id_list(data_root)?;
    if let Some(entry) = list.held_at_folder(&folder) {
        return Ok(FolderIs::Project(entry.id.clone()));
    }
    if let Some(entry) = list.projects.iter().find(|entry| entry.folder == folder && entry.status != Status::Removed && entry.needs_the_operator()) {
        return Ok(FolderIs::NeedsTheOperator { id: entry.id.clone(), recorded: PathBuf::from(&entry.folder) });
    }
    let Some(first) = first_board_line(Path::new(&folder)) else {
        return Ok(FolderIs::Neither);
    };
    let head = head_of(&first);
    let owner = list
        .projects
        .iter()
        .find(|entry| entry.board_head.as_deref() == Some(head.as_str()))
        .or_else(|| list.projects.iter().filter(|entry| entry.sealed_with_id).find(|entry| seal.opens_for(&entry.id, &first)));
    let Some(owner) = owner else {
        return Ok(FolderIs::Neither);
    };
    if owner.needs_the_operator() {
        return Ok(FolderIs::NeedsTheOperator { id: owner.id.clone(), recorded: PathBuf::from(&owner.folder) });
    }
    let original = PathBuf::from(&owner.folder);
    Ok(match first_board_line(&original).is_some_and(|held| held == first) {
        true => FolderIs::CopyOf { id: owner.id.clone(), original },
        false => FolderIs::Moved { id: owner.id.clone(), was: original },
    })
}

pub(crate) fn copy_of(data_root: &Path, folder: &Path) -> Result<Option<ProjectId>, String> {
    Ok(match what_folder_is(data_root, folder, &super::Seal::of_data_root(data_root)?)? {
        FolderIs::CopyOf { id, .. } => Some(id),
        FolderIs::Project(_) | FolderIs::Moved { .. } | FolderIs::NeedsTheOperator { .. } | FolderIs::Neither => None,
    })
}

pub(crate) const A_COPY_KEEPS_ITS_SECRETS: &str = "The new project keeps the copy's own configuration as it was: project.toml (with its new name), config.toml, secrets.toml, context.md and skills/. Its secrets.toml is the original's, so any key in it is shared with the original project until the operator changes it.";

#[cfg_attr(not(test), allow(dead_code))]
const SET_ASIDE_FROM_A_COPY: &[&str] = &[super::LOG_FILE, crate::reporting::scoreboard::SCOREBOARD_FILE, crate::reporting::history::HISTORY_FILE, "handoff.md"];

pub(crate) fn made_new_from_copy(data_root: &Path, folder: &Path, name: &str) -> Result<ProjectId, String> {
    let seal = super::Seal::of_data_root(data_root)?;
    let folder = super::project_folder(&folder.display().to_string())?;
    super::not_the_data_root(&folder, data_root)?;
    if let Some(why) = crate::sandbox::protected::protected_place_in_a_project(&folder) {
        return Err(format!("{why} A project is not made there. Nothing was changed."));
    }
    let original = match what_folder_is(data_root, &folder, &seal)? {
        FolderIs::CopyOf { original, .. } => original,
        FolderIs::Project(_) => return Err(format!("{} is a project already, so it is not made a new one. Nothing was changed.", folder.display())),
        FolderIs::NeedsTheOperator { id, recorded } => return Err(format!("{} Nothing was changed.", a_hold_said_for(&id, &recorded, &folder, &the_hold_now(data_root, &id)))),
        FolderIs::Moved { was, .. } => return Err(format!(
            "{} holds the board of the project that was at {}, which is no longer there, so it is that project moved, not a copy. Nothing was changed. The operator moves the folder back to {}.",
            folder.display(), was.display(), was.display()
        )),
        FolderIs::Neither => return Err(format!("{} holds no board of a project Resolute lists, so it is not a copy. Nothing was changed. The operator makes it a project with New project on the Projects page.", folder.display())),
    };
    let name = name.trim();
    if name.is_empty() || name.chars().count() > super::TITLE_LIMIT || name.chars().any(char::is_control) {
        return Err(format!("A new project made from a copy needs a name of its own: 1 to {} characters, no control characters. Nothing was changed.", super::TITLE_LIMIT));
    }
    if super::a_project_slug(name) == super::the_project_name(&original) {
        return Err(format!("`{name}` is the name of the original project at {}, so the copy would be shown as it. Nothing was changed. The operator chooses another name.", original.display()));
    }
    let records = folder.join(crate::reporting::PROJECT_SUBDIR);
    if !std::fs::symlink_metadata(&records).is_ok_and(|found| found.is_dir()) {
        return Err(format!("{} is not a plain folder, so nothing in it is set aside. Nothing was changed. The operator replaces it with a folder of its own, then acts again.", records.display()));
    }
    let at = folder.display().to_string();
    let mut set_aside_into: Option<PathBuf> = None;
    let id = changed(data_root, |list| {
        if list.held_at_folder(&at).is_some() {
            return Err(format!("{} became a project while this ran, so it is not made a new one. Nothing was changed.", folder.display()));
        }
        let id = a_fresh_id(list)?;
        let record = (1..)
            .map(|n| records.join(if n == 1 { "copied-board".to_string() } else { format!("copied-board-{n}") }))
            .find(|at| std::fs::symlink_metadata(at).is_err())
            .ok_or("no free name for the record folder")?;
        std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700).create(&record).map_err(|err| format!("{} could not be made: {err}. Nothing was changed. The operator frees space or fixes the folder's permissions, then acts again.", record.display()))?;
        set_aside_into = Some(record.clone());
        for file in SET_ASIDE_FROM_A_COPY {
            let from = records.join(file);
            if std::fs::symlink_metadata(&from).is_err() {
                continue;
            }
            std::fs::rename(&from, record.join(file)).map_err(|err| {
                format!("{} could not be set aside into {}: {err}. What was set aside so far is there; the copy is not a project. The operator fixes the folder's permissions, then acts again.", from.display(), record.display())
            })?;
        }
        list.projects.push(Entry::fresh(id.clone(), at.clone(), Status::Project));
        Ok(id)
    })
    .map_err(|why| match &set_aside_into {
        Some(record) if !why.contains("What was set aside so far is there") => format!(
            "{why} The copied board was set aside into {}; the operator moves its files back into {} to retry, or makes the folder a project with New project on the Projects page.",
            record.display(), records.display()
        ),
        _ => why,
    })?;
    super::named_in_its_definition(&folder, name).map_err(|why| format!("The copy is a new project now, with a fresh board, but its name was not written: {why} The operator renames it in {}.", crate::reporting::project_file(&folder).display()))?;
    super::the_board_born(data_root, &folder).map_err(|why| format!("The copy is a new project now, with a fresh board, but the board's first line was not written, so until its first card it is known by its folder alone: {why}. The operator restores write access to the project's `.resolute/` folder; the first card added writes the first line."))?;
    Ok(id)
}

pub(crate) fn a_newer_list_notice(data_root: &Path) -> Option<String> {
    matches!(held(data_root), Ok(Held::Ids(_))).then(|| {
        format!(
            "{} holds the list of projects in a newer shape (each with its id). A release from before ids does not list the projects made on the Projects page until a compatible release is installed again. A release that already gives ids lists them, but rewrites the list without what this one adds (which boards are sealed with their project's id, each board's first line and folder); this release works those out again when it is back, and says so. Nothing in the list is lost. Closes and removes made in the older release are kept when this release is back; a project reopened there is closed again here, and `resolute project reopen` reopens it.",
            list_path(data_root).display()
        )
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_id_is_looked_up_by_the_checked_path_and_not_resolved_again() {
        let root = crate::storage::scratch::root().join(format!("id-held-at-{}", crate::session::live::new_id()));
        let (data, project, link) = (root.join("data"), root.join("project"), root.join("link"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        super::listed_as(&data, &project).unwrap();
        std::os::unix::fs::symlink(&project, &link).unwrap();
        let canonical = std::fs::canonicalize(&project).unwrap().display().to_string();
        let resolved_again = super::id_of(&data, &link).map(|id| id.is_some());
        let held = super::id_held_at(&data, &canonical).map(|id| id.is_some());
        let through_the_link = super::id_held_at(&data, &link.display().to_string()).map(|id| id.is_some());
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!((resolved_again, held), (Ok(true), Ok(true)), "the control failed: the listed project is not found by its path");
        assert_eq!(through_the_link, Ok(false), "a path that is now a link was resolved again and taken for the project it points at");
    }

    use super::*;

    fn written_for(folder: &Path) -> String {
        folder.display().to_string()
    }

    fn a_home(tag: &str) -> (PathBuf, PathBuf) {
        let base = crate::storage::scratch::root().join(format!("project-identity-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let data = base.join("home");
        std::fs::create_dir_all(&data).unwrap();
        (base, data)
    }

    fn a_folder_with_a_board(at: &Path) -> PathBuf {
        std::fs::create_dir_all(at.join(crate::reporting::PROJECT_SUBDIR)).unwrap();
        std::fs::write(crate::reporting::project_file(at), "[project]\nname = \"p\"\n").unwrap();
        std::fs::canonicalize(at).unwrap()
    }

    #[test]
    fn a_board_copied_into_a_new_folder_at_a_renamed_projects_path_does_not_take_the_project() {
        let (base, data) = a_home("renamed-then-copied");
        let first = a_board_line_in(&base.join("p"), "{\"seq\":1}");
        let id = listed_as(&data, &first).expect("listed");
        board_begun(&data, &first, "{\"seq\":1}").expect("begun");
        let control = id_of(&data, &first);
        let renamed = base.join("q");
        std::fs::rename(&first, &renamed).unwrap();
        let renamed = std::fs::canonicalize(&renamed).unwrap();
        a_session_started_in(&data, "s_in_the_real_one", &renamed, 1_000);
        let copy = a_board_line_in(&first, "{\"seq\":1}");
        let taken = id_of(&data, &copy);
        let held = needing_the_operator(&data).map(|held| held.into_iter().map(|held| (held.id, held.folder, held.seen)).collect::<Vec<_>>());
        let seal = super::super::Seal::of_data_root(&data).unwrap();
        let real = what_folder_is(&data, &renamed, &seal);
        let at_the_path = what_folder_is(&data, &copy, &seal);
        let new_project_at_the_path = listed_as(&data, &copy);
        let moved_onto_the_real_one = moved(&data, &copy, &renamed, &none_open);
        let stranded = not_its_folder_any_more(&data);
        let session_start_in_the_real_one = super::super::a_move_suggested(&data, &renamed);
        let session_start_at_the_path = super::super::a_move_suggested(&data, &copy);
        std::fs::remove_dir_all(&copy).unwrap();
        std::fs::rename(&renamed, &first).unwrap();
        let moved_back = id_of(&data, &first);
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(control, Ok(Some(id.clone())), "the control failed: the project is not its own folder");
        assert_eq!(taken, Ok(None), "a new folder made at a renamed project's old path, holding a copy of its board, was taken for the project, which still lives at its new path");
        assert_eq!(held, Ok(vec![(id.clone(), copy.clone(), vec![renamed.clone()])]), "the project was not held for the operator, naming the folder at its path and the folder a session ran in that holds the same first line");
        let recorded = FolderIs::NeedsTheOperator { id: id.clone(), recorded: copy.clone() };
        assert_eq!(real, Ok(recorded.clone()), "the real project's folder was called a copy, or was not named as holding the held project's first line");
        assert_eq!(at_the_path, Ok(recorded), "the folder at the held path is not said to be held");
        assert!(new_project_at_the_path.as_ref().is_err_and(|why| why.contains("does not decide which folder is the project") && why.contains("aside, then moves the original folder back")), "New project at a held path was not refused with a way forward: {new_project_at_the_path:?}");
        assert!(moved_onto_the_real_one.as_ref().is_err_and(|why| why.contains("does not decide which folder is the project")), "a held project was moved: {moved_onto_the_real_one:?}");
        assert!(session_start_in_the_real_one.as_ref().is_some_and(|said| said.contains("holds the same first board line") && !said.contains("copy")), "a session started in the real project was told it is a copy, or was told nothing: {session_start_in_the_real_one:?}");
        assert!(session_start_at_the_path.as_ref().is_some_and(|said| said.contains("does not decide which folder is the project")), "a session started at the held path was told nothing: {session_start_at_the_path:?}");
        assert_eq!(stranded, Ok(Vec::new()), "a held project was listed as a folder that is no longer its own, which has another remedy");
        assert_eq!(moved_back, Ok(Some(id)), "moving the original back did not end the hold");
    }

    fn an_older_list(data: &Path, entries: &[(&ProjectId, &Path)], with_shape: bool) {
        let projects: Vec<serde_json::Value> = entries.iter().map(|(id, folder)| serde_json::json!({"id": id.id_text(), "folder": folder.display().to_string(), "status": "project"})).collect();
        let mut list = serde_json::json!({"projects": projects});
        if with_shape {
            list["shape"] = serde_json::json!(SHAPE);
            std::fs::write(data.join(SHAPE_MARK_FILE), SHAPE.to_string()).unwrap();
        }
        std::fs::write(data.join(super::super::KNOWN_FILE), list.to_string()).unwrap();
    }

    fn with_no_birth_time<T>(run: impl FnOnce() -> T) -> T {
        NO_BIRTH_TIME.with(|held| held.set(true));
        let out = run();
        NO_BIRTH_TIME.with(|held| held.set(false));
        out
    }

    #[test]
    fn a_list_from_before_folders_were_recorded_on_a_filesystem_with_no_birth_time_is_recorded_once_with_its_board() {
        for with_shape in [false, true] {
            let (base, data) = a_home(&format!("migrate-no-birth-{with_shape}"));
            let folder = a_board_line_in(&base.join("p"), &a_sealed_first_line(&data, None));
            let head = board_head_of(&folder);
            let id = ProjectId::fresh().unwrap();
            an_older_list(&data, &[(&id, &folder)], with_shape);
            let (taken, held, entry, again) = with_no_birth_time(|| {
                let taken = id_of(&data, &folder);
                let held = needing_the_operator(&data).map(|held| held.len());
                let list = the_id_list(&data).unwrap();
                (taken, held, list.projects[0].clone(), needs_a_folder_identity_recorded(&data, &list) || !list.folders_recorded)
            });
            let _ = std::fs::remove_dir_all(&base);
            assert_eq!(taken, Ok(Some(id)), "a project listed before folders were recorded, on a filesystem with no birth time, was not taken as its own folder (list with shape {with_shape})");
            assert_eq!(held, Ok(0), "it was held for the operator (list with shape {with_shape})");
            assert!(entry.board_head.is_some() && entry.board_head == head, "its board's first line was not recorded with its folder: {entry:?}");
            assert!(entry.folder_id.as_deref().is_some_and(|held| held.ends_with(":-")), "its folder was not recorded: {entry:?}");
            assert!(!again, "the list was not marked, so the migration would run again");
        }
    }

    fn a_goal_added(data: &Path, folder: &Path) -> Result<(), String> {
        let asked = super::super::action_from_args("add", serde_json::json!({"title": "A goal"}).as_object().unwrap()).unwrap();
        super::super::append_record(folder, &super::super::Seal::of_data_root(data).unwrap(), &super::super::Who::person("operator"), asked, 1_000).map(|_| ())
    }

    #[test]
    fn a_card_less_project_recorded_at_the_migration_or_from_a_folder_list_stays_the_project_when_its_board_begins() {
        for from_a_folder_list in [false, true] {
            let (base, data) = a_home(&format!("card-less-then-a-goal-{from_a_folder_list}"));
            std::fs::create_dir_all(base.join("p")).unwrap();
            let folder = std::fs::canonicalize(base.join("p")).unwrap();
            let id = ProjectId::fresh().unwrap();
            match from_a_folder_list {
                true => std::fs::write(data.join(super::super::KNOWN_FILE), serde_json::json!([folder.display().to_string()]).to_string()).unwrap(),
                false => an_older_list(&data, &[(&id, &folder)], true),
            }
            let (before, added, after, held, head) = with_no_birth_time(|| {
                let before = id_of(&data, &folder);
                let added = a_goal_added(&data, &folder);
                let after = id_of(&data, &folder);
                let held = needing_the_operator(&data).map(|held| held.len());
                let head = the_id_list(&data).map(|list| list.projects.iter().find(|entry| Path::new(&entry.folder) == folder).and_then(|entry| entry.board_head.clone()));
                (before, added, after, held, head)
            });
            let _ = std::fs::remove_dir_all(&base);
            assert!(before.as_ref().is_ok_and(Option::is_some), "the control failed: the card-less folder was not taken before its board began (from a folder list {from_a_folder_list}): {before:?}");
            assert!(added.is_ok(), "the first goal was refused (from a folder list {from_a_folder_list}): {added:?}");
            assert_eq!((after, held), (before, Ok(0)), "a card-less project was held the moment its board got a first line (from a folder list {from_a_folder_list})");
            assert!(head.as_ref().is_ok_and(Option::is_some), "its board's first line was not recorded (from a folder list {from_a_folder_list}): {head:?}");
        }
    }

    #[test]
    fn at_the_migration_a_session_log_that_cannot_be_read_is_not_taken_for_no_session_and_is_named() {
        use std::os::unix::fs::PermissionsExt;
        let (base, data) = a_home("migrate-unread-log");
        let folder = a_board_line_in(&base.join("p"), &a_sealed_first_line(&data, None));
        let birth_kept = folder_now(&folder).is_some_and(|now| now.born.is_some());
        a_session_started_in(&data, "s_cannot_be_read", &folder, 1_000);
        let events = crate::storage::Layout::at(&data).session_events("s_cannot_be_read");
        std::fs::set_permissions(&events, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = std::fs::read(&events).is_err();
        let id = ProjectId::fresh().unwrap();
        an_older_list(&data, &[(&id, &folder)], true);
        let taken = id_of(&data, &folder);
        let notes = notes_from_giving_ids(&data);
        std::fs::set_permissions(&events, std::fs::Permissions::from_mode(0o600)).unwrap();
        let _ = std::fs::remove_dir_all(&base);
        assert!(birth_kept && unreadable, "the control failed: no birth time here ({birth_kept}) or the log was still readable ({unreadable}), so the row measures nothing");
        assert_eq!(taken, Ok(None), "a folder was recorded at the migration although a session log that could not be read may hold an earlier session in it");
        assert!(notes.as_ref().is_ok_and(|notes| notes.iter().any(|note| note.contains("s_cannot_be_read"))), "the session log that could not be read is not named: {notes:?}");
    }

    #[test]
    fn a_session_started_where_a_project_with_no_recorded_folder_is_held_is_not_told_resolute_recorded_one() {
        let (base, data) = a_home("notice-unrecorded");
        let folder = a_board_line_in(&base.join("p"), &a_sealed_first_line(&data, Some("s_other")));
        a_session_started_in(&data, "s_long_ago", &folder, 1_000);
        let id = ProjectId::fresh().unwrap();
        an_older_list(&data, &[(&id, &folder)], true);
        let said = needing_the_operator(&data).map(|held| held.iter().map(a_hold_said).collect::<Vec<_>>());
        let at_start = super::super::a_move_suggested(&data, &folder).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&base);
        assert!(said.as_ref().is_ok_and(|said| said.len() == 1 && said[0].contains("holds no record of which folder it is (it was listed by a release that did not record folders)") && !said[0].contains("could not be recorded")), "the list's hold sentence says more than Resolute knows: {said:?}");
        assert!(at_start.contains("holds no record of which folder") && !at_start.contains("is not the one Resolute recorded"), "a session start says Resolute recorded a folder it never recorded: {at_start}");
    }

    #[test]
    fn a_session_log_naming_the_projects_own_folder_by_another_spelling_is_not_another_folder_holding_its_first_line() {
        let (base, data) = a_home("migrate-own-spelling");
        let folder = a_board_line_in(&base.join("p"), &a_sealed_first_line(&data, None));
        std::os::unix::fs::symlink(&folder, base.join("by-a-link")).unwrap();
        a_session_started_in(&data, "s_through_the_link", &base.join("by-a-link"), 1_000);
        let elsewhere = a_board_line_in(&base.join("q"), &a_sealed_first_line(&data, Some("s_q")));
        let id = ProjectId::fresh().unwrap();
        an_older_list(&data, &[(&id, &folder)], true);
        let taken = with_no_birth_time(|| (id_of(&data, &folder), needing_the_operator(&data).map(|held| held.len())));
        let other_board = (first_board_line(&elsewhere), first_board_line(&folder));
        let _ = std::fs::remove_dir_all(&base);
        assert!(other_board.0.is_some() && other_board.0 != other_board.1, "the control failed: no other, different board was written: {other_board:?}");
        assert_eq!(taken, (Ok(Some(id)), Ok(0)), "a session log naming the project's own folder through a link was counted as another folder holding its first line, so the project was held");
    }

    #[test]
    fn a_folder_made_again_after_a_session_ran_in_it_through_a_link_is_held_and_the_link_is_not_named_as_another_folder() {
        let (base, data) = a_home("migrate-link-remade");
        let line = a_sealed_first_line(&data, None);
        let folder = a_board_line_in(&base.join("p"), &line);
        std::os::unix::fs::symlink(&folder, base.join("by-a-link")).unwrap();
        a_session_started_in(&data, "s_through_the_link", &base.join("by-a-link"), 1_000);
        std::fs::remove_dir_all(&folder).unwrap();
        let folder = a_board_line_in(&folder, &line);
        let birth = folder_now(&folder).is_some_and(|now| now.born.is_some());
        let id = ProjectId::fresh().unwrap();
        let entry = serde_json::json!({"id": id.id_text(), "folder": written_for(&folder), "status": "project", "sealed": "with_id", "board_head": head_of(&line)});
        std::fs::write(data.join(super::super::KNOWN_FILE), serde_json::json!({"shape": SHAPE, "projects": [entry]}).to_string()).unwrap();
        std::fs::write(data.join(SHAPE_MARK_FILE), SHAPE.to_string()).unwrap();
        let taken = id_of(&data, &folder);
        let with_its_head = the_id_list(&data).map(|list| list.projects[0].board_head.is_some());
        let held = needing_the_operator(&data).map(|held| held.into_iter().map(|held| (held.id, held.seen)).collect::<Vec<_>>());
        let said = a_hold_said_for(&id, &folder, &folder, &the_hold_now(&data, &id));
        let _ = std::fs::remove_dir_all(&base);
        assert!(birth, "the control failed: this filesystem keeps no birth time, so the row is not measured");
        assert_eq!(with_its_head, Ok(true), "the control failed: the entry holds no first board line, so no folder can be seen holding it and the seen list is not measured");
        assert_eq!(taken, Ok(None), "a folder made again after a session ran in it through a link was taken for the project at the migration");
        assert_eq!(held, Ok(vec![(id, Vec::new())]), "the held project's own folder, reached through a link, was named as another folder holding its first line");
        assert!(!said.contains("by-a-link") && !said.contains("has also seen"), "the hold names the project's own folder through a link as another folder: {said}");
    }

    #[test]
    fn after_the_migration_a_folder_made_again_with_its_inode_and_another_board_is_held() {
        let (base, data) = a_home("migrate-then-reuse");
        let folder = a_board_line_in(&base.join("p"), &a_sealed_first_line(&data, None));
        let id = ProjectId::fresh().unwrap();
        an_older_list(&data, &[(&id, &folder)], false);
        let (before, after, held) = with_no_birth_time(|| {
            let before = id_of(&data, &folder);
            std::fs::remove_dir_all(&folder).unwrap();
            a_board_line_in(&folder, &a_sealed_first_line(&data, Some("s_another")));
            let reused = folder_identity(&folder).unwrap();
            changed(&data, |list| {
                list.projects[0].folder_id = Some(reused);
                Ok(())
            })
            .unwrap();
            (before, id_of(&data, &folder), needing_the_operator(&data).map(|held| held.len()))
        });
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(before, Ok(Some(id)), "the control failed: the migration did not take the project's own folder");
        assert_eq!((after, held), (Ok(None), Ok(1)), "a folder made again at the path with the old inode and another board was taken for the project");
    }

    #[test]
    fn a_folder_absent_at_the_migration_whose_copy_appears_later_is_held_and_reads_do_not_keep_rewriting_the_list() {
        for with_shape in [false, true] {
            a_folder_absent_at_the_migration_whose_copy_appears_later_is_held(with_shape);
        }
    }

    fn a_folder_absent_at_the_migration_whose_copy_appears_later_is_held(with_shape: bool) {
        let (base, data) = a_home(&format!("migrate-absent-{with_shape}"));
        let line = a_sealed_first_line(&data, None);
        let folder = base.join("p");
        let id = ProjectId::fresh().unwrap();
        an_older_list(&data, &[(&id, &folder)], with_shape);
        let (marked, later, held, routed) = with_no_birth_time(|| {
            let marked = the_id_list(&data).map(|list| list.folders_recorded);
            a_board_line_in(&folder, &line);
            let folder = std::fs::canonicalize(&folder).unwrap();
            let list = the_id_list(&data).unwrap();
            (marked, id_of(&data, &folder), needing_the_operator(&data).map(|held| held.len()), needs_a_folder_identity_recorded(&data, &list))
        });
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!((later, held), (Ok(None), Ok(1)), "a copy of the board that appeared after the migration was taken for the project (list with shape {with_shape})");
        assert!(!routed, "a held entry with no recorded folder still sends every read through a rewrite of the list (list with shape {with_shape})");
        assert_eq!(marked, Ok(true), "the control failed: the migration did not run with the folder absent (list with shape {with_shape})");
    }

    #[test]
    fn at_the_migration_a_folder_with_a_birth_time_is_recorded_unless_it_was_born_after_a_session_ran_in_it() {
        let (base, data) = a_home("migrate-birth");
        let kept = a_board_line_in(&base.join("kept"), &a_sealed_first_line(&data, None));
        let replaced = a_board_line_in(&base.join("replaced"), &a_sealed_first_line(&data, Some("s_other")));
        let birth_kept = folder_now(&kept).is_some_and(|now| now.born.is_some());
        a_session_started_in(&data, "s_long_ago", &replaced, 1_000);
        let (kept_id, replaced_id) = (ProjectId::fresh().unwrap(), ProjectId::fresh().unwrap());
        an_older_list(&data, &[(&kept_id, &kept), (&replaced_id, &replaced)], false);
        let taken = id_of(&data, &kept);
        let not_taken = id_of(&data, &replaced);
        let said = needing_the_operator(&data).map(|held| held.iter().map(a_hold_said).collect::<Vec<_>>());
        let _ = std::fs::remove_dir_all(&base);
        assert!(birth_kept, "the control failed: this filesystem keeps no birth time, so the rows with one are not measured");
        assert_eq!(taken, Ok(Some(kept_id)), "a folder with a birth time and no session recorded in it was held at the migration");
        assert_eq!(not_taken, Ok(None), "a folder born after a session ran in it was taken at the migration");
        assert!(said.as_ref().is_ok_and(|said| said.len() == 1 && said[0].contains("holds no record of which folder it is") && !said[0].contains("is not the folder Resolute recorded")), "the hold of a project whose folder was never recorded says Resolute recorded one: {said:?}");
    }

    #[test]
    fn a_project_held_at_the_migration_for_a_folder_born_after_its_first_session_sends_no_later_read_through_the_write_path() {
        let (base, data) = a_home("migrate-held-settles");
        let replaced = a_board_line_in(&base.join("replaced"), &a_sealed_first_line(&data, Some("s_other")));
        let birth = folder_now(&replaced).is_some_and(|now| now.born.is_some());
        a_session_started_in(&data, "s_long_ago", &replaced, 1_000);
        let id = ProjectId::fresh().unwrap();
        an_older_list(&data, &[(&id, &replaced)], false);
        let first = the_id_list(&data).map(|list| list.folders_recorded);
        let list_file = list_path(&data);
        let written = std::fs::metadata(&list_file).and_then(|found| found.modified()).ok();
        let writer = crate::storage::lock::exclusive(&list_file);
        let writer_held = writer.was_taken();
        crate::storage::lock::LOCK_WAIT_IN_THIS_TEST.with(|wait| wait.set(Some(std::time::Duration::from_millis(20))));
        let second = the_id_list(&data).map(|list| needs_a_folder_identity_recorded(&data, &list));
        let rewritten = std::fs::metadata(&list_file).and_then(|found| found.modified()).ok() != written;
        let log = crate::storage::Layout::at(&data).session_events("s_long_ago");
        let mut appended = std::fs::read_to_string(&log).unwrap();
        let payload = serde_json::json!({"project_path": replaced.display().to_string()}).as_object().unwrap().clone();
        appended.push_str(&format!("{}\n", crate::events::Event::new(2, crate::events::clock::iso8601(1_001), "s_long_ago", "session_start", payload).to_json()));
        std::fs::write(&log, appended).unwrap();
        let after_a_session_wrote = the_id_list(&data).map(|list| needs_a_folder_identity_recorded(&data, &list));
        a_session_started_in(&data, "s_later", &base.join("elsewhere"), 2_000);
        let after_a_new_session = the_id_list(&data).map(|_| ());
        crate::storage::lock::LOCK_WAIT_IN_THIS_TEST.with(|wait| wait.set(None));
        drop(writer);
        let third = the_id_list(&data).map(|list| needs_a_folder_identity_recorded(&data, &list));
        let held = (id_of(&data, &replaced), needing_the_operator(&data).map(|held| held.len()));
        let _ = std::fs::remove_dir_all(&base);
        assert!(birth, "the control failed: this filesystem keeps no birth time, so the row is not measured");
        assert_eq!(first, Ok(true), "the control failed: the migration did not run");
        assert!(writer_held, "the control failed: the list's lock could not be held, so the write path is not measured");
        assert_eq!(second, Ok(false), "a read after the migration of a held project with no recorded folder took the write path (the lock and a scan of every session log)");
        assert!(!rewritten, "a read after the migration rewrote the list of projects");
        assert_eq!(after_a_session_wrote, Ok(false), "a session already read writing to its log sent the next read through the write path again");
        assert!(after_a_new_session.is_err(), "the control failed: with a new session recorded, the read did not try the recording again, so the lock does not measure the write path");
        assert_eq!(third, Ok(false), "after the retry the held project still sends every read through the write path");
        assert_eq!(held, (Ok(None), Ok(1)), "the project born after its first session is not held");
    }

    #[test]
    fn a_project_sealed_with_its_id_whose_folder_matches_by_inode_alone_is_held_when_its_first_line_is_not_its_own() {
        let (base, data) = a_home("inode-alone-board");
        let (good, bad) = with_no_birth_time(|| {
            let good = a_folder_with_a_board(&base.join("good"));
            let good_id = listed_as(&data, &good).expect("listed");
            let record = super::super::Record::from_json(&serde_json::json!({"seq": 1, "ts": crate::events::clock::now_iso8601(), "by": {"kind": "person", "name": "operator"}, "action": "note", "text": "begun"})).unwrap();
            let own = super::super::Seal::of_data_root(&data).unwrap().bound_to(&good).unwrap().sealed_line(&record);
            std::fs::write(super::super::log_file(&good), format!("{own}\n")).unwrap();
            let bad = a_folder_with_a_board(&base.join("bad"));
            let bad_id = listed_as(&data, &bad).expect("listed");
            std::fs::write(super::super::log_file(&bad), format!("{}\n", a_sealed_first_line(&data, None))).unwrap();
            let heads = the_id_list(&data).map(|list| list.projects.iter().map(|entry| (entry.id.clone(), entry.board_head.is_some())).collect::<Vec<_>>());
            ((id_of(&data, &good), good_id.clone(), heads.clone()), (id_of(&data, &bad), bad_id))
        });
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(good.0, Ok(Some(good.1.clone())), "the control failed: a folder holding a first line sealed with its own id was not taken");
        assert!(good.2.as_ref().is_ok_and(|heads| heads.contains(&(good.1.clone(), true))), "the first line sealed with the project's id was not recorded: {:?}", good.2);
        assert_eq!(bad.0, Ok(None), "a folder matching by inode alone, holding a first line not sealed with its project's id, was taken for the project");
    }

    #[test]
    fn a_session_started_where_a_held_project_is_or_was_seen_is_told_every_other_folder_seen_with_its_first_line() {
        let (base, data) = a_home("notice-names-the-seen");
        let first = a_board_line_in(&base.join("p"), "{\"seq\":1}");
        listed_as(&data, &first).expect("listed");
        board_begun(&data, &first, "{\"seq\":1}").expect("begun");
        std::fs::rename(&first, base.join("q")).unwrap();
        let q = std::fs::canonicalize(base.join("q")).unwrap();
        a_session_started_in(&data, "s_in_q", &q, 1_000);
        let r = a_board_line_in(&base.join("r"), "{\"seq\":1}");
        a_session_started_in(&data, "s_in_r", &r, 2_000);
        let copy = a_board_line_in(&first, "{\"seq\":1}");
        let seen = needing_the_operator(&data).map(|held| held.into_iter().flat_map(|held| held.seen).collect::<Vec<_>>());
        let at_the_path = super::super::a_move_suggested(&data, &copy).unwrap_or_default();
        let in_q = super::super::a_move_suggested(&data, &q).unwrap_or_default();
        let new_project_at_the_path = listed_as(&data, &copy).err().unwrap_or_default();
        let _ = std::fs::remove_dir_all(&base);
        let named = |said: &str, folder: &Path| said.contains(&folder.display().to_string());
        assert_eq!(seen, Ok(vec![q.clone(), r.clone()]), "the control failed: the held project is not seen in the two folders sessions ran in");
        assert!(named(&at_the_path, &q) && named(&at_the_path, &r), "a session started at the held path is told only the recorded path, not the folders seen with its first line: {at_the_path}");
        assert!(named(&in_q, &r) && named(&in_q, &copy), "a session started in a folder seen with the first line is not told the other folder seen: {in_q}");
        assert!(named(&new_project_at_the_path, &q) && named(&new_project_at_the_path, &r), "New project at the held path does not name the folders seen with its first line: {new_project_at_the_path}");
    }

    fn the_release_before_reads_a_folder_id(said: &str) -> bool {
        said.split_once(':').is_some_and(|(dev, ino)| dev.parse::<u64>().is_ok() && ino.parse::<u64>().is_ok())
    }

    #[test]
    fn a_list_this_release_writes_is_read_by_the_release_before_and_a_list_that_release_rewrites_is_not_trusted_blindly() {
        use std::os::unix::fs::MetadataExt;
        let (base, data) = a_home("rollback-readable");
        let first = a_board_line_in(&base.join("p"), "{\"seq\":1}");
        let id = listed_as(&data, &first).expect("listed");
        board_begun(&data, &first, "{\"seq\":1}").expect("begun");
        let path = data.join(super::super::KNOWN_FILE);
        let written: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let entry = written["projects"][0].clone();
        let found = std::fs::metadata(&first).unwrap();
        let rolled_back = |keep: bool| {
            let mut older = written.clone();
            older.as_object_mut().unwrap().remove("shape");
            for entry in older["projects"].as_array_mut().unwrap() {
                let object = entry.as_object_mut().unwrap();
                object.remove("folder_identity");
                if !keep {
                    object.remove("folder_id");
                }
            }
            std::fs::write(&path, older.to_string()).unwrap();
            let seen = id_of(&data, &first);
            let held = needing_the_operator(&data).map(|held| held.len());
            let rewritten = notes_from_giving_ids(&data);
            (seen, held, rewritten.is_ok(), the_id_list(&data).map(|list| list.projects[0].folder_id.clone().unwrap_or_default().matches(':').count()))
        };
        let with_the_old_field = rolled_back(true);
        std::fs::write(&path, written.to_string()).unwrap();
        let without_any_field = rolled_back(false);
        let _ = std::fs::remove_dir_all(&base);
        assert!(entry["folder_id"].as_str().is_some_and(the_release_before_reads_a_folder_id), "the release before cannot read the folder_id this release writes: {entry}");
        assert_eq!(entry["folder_id"], format!("{}:{}", found.dev(), found.ino()), "the folder_id older releases read is not the folder's device and inode: {entry}");
        assert!(entry["folder_identity"].as_str().is_some_and(a_folder_identity), "the identity this release reads first is not written beside it: {entry}");
        assert_eq!(with_the_old_field, (Ok(Some(id.clone())), Ok(0), true, Ok(2)), "a list the release before rewrote (shape and identity dropped, device and inode kept) was not read as the same project, or was not upgraded again");
        assert_eq!(without_any_field.0, Ok(None), "a list with no recorded folder at all, in no shape, re-trusted the folder at the path");
        assert_eq!(without_any_field.1, Ok(1), "a folder trusted blindly after a rollback is not held for the operator");
    }

    #[test]
    fn a_legacy_entry_known_by_its_inode_alone_with_no_board_to_check_is_held_once_and_no_board_is_taken_for_it() {
        let (base, data) = a_home("legacy-no-board");
        let there = a_board_line_in(&base.join("p"), "{\"seq\":1}");
        let id = listed_as(&data, &there).expect("listed");
        let now = folder_now(&there).unwrap();
        changed(&data, |list| {
            list.projects.iter_mut().for_each(|entry| {
                entry.folder_id = Some(format!("{}:{}", now.device, now.inode));
                entry.board_head = None;
                entry.sealed_with_id = false;
            });
            Ok(())
        })
        .unwrap();
        let held = (id_of(&data, &there), needing_the_operator(&data).map(|held| held.len()));
        notes_from_giving_ids(&data).unwrap();
        let head_taken = the_id_list(&data).map(|list| list.projects[0].board_head.is_some());
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(held, (Ok(None), Ok(1)), "a folder matching a legacy entry by its inode alone, with no board to compare, was taken for the project (id {id})");
        assert_eq!(head_taken, Ok(false), "the board of the folder at the path was taken as the project's board on an entry whose folder is not known to be it");
    }

    #[test]
    fn the_account_home_is_passed_over_however_home_spells_it() {
        let (base, data) = a_home("home-spelled");
        let home = a_folder_with_a_board(&base.join("account"));
        listed_as(&data, &home).expect("the home folder is listed");
        let below = home.join("work");
        std::fs::create_dir_all(&below).unwrap();
        let linked = base.join("linked-account");
        std::os::unix::fs::symlink(&home, &linked).unwrap();
        let unspelled = nearest_held(&data, &below, None);
        let plain = nearest_held(&data, &below, Some(&home));
        let through_a_link = nearest_held(&data, &below, Some(&linked));
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(unspelled.as_deref(), Some(home.as_path()), "the control failed: a folder below the listed home folder did not find it, so passing over is not measured");
        assert_eq!(plain, None, "the control failed: the home folder, spelled as it is, was not passed over");
        assert_eq!(through_a_link, None, "the home folder was not passed over when HOME names it through a link, so a session below it took the home folder as its project");
    }

    #[test]
    fn a_held_project_is_not_removed_by_its_id_and_a_session_below_it_runs_in_no_project() {
        let (base, data) = a_home("held-guards");
        let outer = a_folder_with_a_board(&base.join("outer"));
        listed_as(&data, &outer).expect("the outer project is listed");
        let inner = a_board_line_in(&outer.join("inner"), "{\"seq\":1}");
        let id = listed_as(&data, &inner).expect("listed");
        board_begun(&data, &inner, "{\"seq\":1}").expect("begun");
        let below = inner.join("sub");
        std::fs::create_dir_all(&below).unwrap();
        let before = (nearest_held(&data, &below, None), nearest_held(&data, &outer.join("elsewhere"), None));
        std::fs::rename(&inner, base.join("moved-away")).unwrap();
        a_board_line_in(&inner, "{\"seq\":1}");
        std::fs::create_dir_all(inner.join("sub")).unwrap();
        let after = (nearest_held(&data, &inner.join("sub"), None), nearest_held(&data, &outer.join("elsewhere"), None));
        let share = data.join("shares").join(id.id_text());
        std::fs::create_dir_all(share.join("objects")).unwrap();
        std::fs::write(share.join("objects").join("held"), "a copy of the project's files").unwrap();
        let dropped = dropped_by_id(&data, &id, "");
        let still_held = needing_the_operator(&data).map(|held| held.len());
        let share_kept = share.join("objects").join("held").exists();
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(before, (Some(inner.clone()), Some(outer.clone())), "the control failed: the nested project and the outer one are not found before the hold");
        assert_eq!(after, (None, Some(outer)), "a session below a held project walked up to the project that holds it, or the outer project lost its own folders");
        assert!(dropped.as_ref().is_err_and(|why| why.contains("held for the operator") && why.contains("aside, then moves the original folder back")), "a held project was removed by its id: {dropped:?}");
        assert!(share_kept && still_held == Ok(1), "a refused removal deleted the share or ended the hold: {share_kept} {still_held:?}");
    }

    const THE_PASSWORD: &str = "correct horse battery";

    #[test]
    fn a_hold_with_no_recorded_folder_names_accept_as_its_way_out_and_a_recorded_one_moving_the_original_back() {
        let (base, data, folder, id, _) = a_held_project("way-out-recorded");
        let recorded = needing_the_operator(&data).map(|held| held.iter().map(a_hold_said).collect::<Vec<_>>());
        let recorded_by_id = droppable_by_id(&data, &id);
        let recorded_for = a_hold_said_for(&id, &folder, &folder, &the_hold_now(&data, &id));
        let _ = std::fs::remove_dir_all(&base);
        let (base, data) = a_home("way-out-unrecorded");
        let replaced = a_board_line_in(&base.join("replaced"), &a_sealed_first_line(&data, Some("s_other")));
        let birth = folder_now(&replaced).is_some_and(|now| now.born.is_some());
        a_session_started_in(&data, "s_long_ago", &replaced, 1_000);
        let unrecorded_id = ProjectId::fresh().unwrap();
        an_older_list(&data, &[(&unrecorded_id, &replaced)], false);
        let unrecorded = needing_the_operator(&data).map(|held| held.iter().map(|held| (held.unrecorded, a_hold_said(held))).collect::<Vec<_>>());
        let unrecorded_by_id = droppable_by_id(&data, &unrecorded_id);
        let unrecorded_for = a_hold_said_for(&unrecorded_id, &replaced, &replaced, &the_hold_now(&data, &unrecorded_id));
        let _ = std::fs::remove_dir_all(&base);
        let moves_back = |said: &str| said.contains("moves the original folder back") && !said.contains("recorded no folder");
        let accepts = |said: &str| said.contains("Resolute recorded no folder for this project, so moving folders does not end the hold") && said.contains("Accept on the Projects page") && said.contains("resolute project accept") && !said.contains("moves the original folder back");
        assert!(birth, "the control failed: this filesystem keeps no birth time, so no project is held with no recorded folder");
        assert!(recorded.as_ref().is_ok_and(|said| said.len() == 1 && moves_back(&said[0])), "a hold of a recorded folder does not name moving the original back: {recorded:?}");
        assert!(recorded_by_id.as_ref().is_err_and(|why| moves_back(why)) && moves_back(&recorded_for), "a refusal of a recorded hold does not name moving the original back: {recorded_by_id:?} {recorded_for}");
        assert!(unrecorded.as_ref().is_ok_and(|said| said.len() == 1 && said[0].0 && accepts(&said[0].1)), "a hold with no recorded folder tells the operator to move an original back that Resolute never recorded: {unrecorded:?}");
        assert!(unrecorded_by_id.as_ref().is_err_and(|why| accepts(why)) && accepts(&unrecorded_for), "a refusal of a hold with no recorded folder names moving folders: {unrecorded_by_id:?} {unrecorded_for}");
    }

    fn a_held_project(tag: &str) -> (PathBuf, PathBuf, PathBuf, ProjectId, String) {
        let (base, data) = a_home(tag);
        crate::daemon::credentials::set_the_password(&data, THE_PASSWORD).unwrap();
        let first = a_board_line_in(&base.join("p"), "{\"seq\":1}");
        let id = listed_as(&data, &first).expect("listed");
        board_begun(&data, &first, "{\"seq\":1}").expect("begun");
        let renamed = base.join("q");
        std::fs::rename(&first, &renamed).unwrap();
        a_board_line_in(&first, "{\"seq\":1}");
        let token = needing_the_operator(&data).unwrap().remove(0).token.expect("a token");
        (base, data, first, id, token)
    }

    #[test]
    fn a_pages_wrong_passwords_for_an_accept_hold_that_page_and_not_this_machine() {
        let (base, data, folder, id, token) = a_held_project("accept-place");
        let page = "the paired device accepting";
        for _ in 0..crate::daemon::credentials::SIGN_IN_TRIES_PER_SOURCE {
            assert!(accepted_as_the_project_from(&data, &id, &token, &folder, "incorrect horse battery", &none_open, page).is_err());
        }
        let held = crate::daemon::credentials::sign_in_seconds_left_for(&data, page);
        let machine = crate::daemon::credentials::check_sign_in_password(&data, THE_PASSWORD, "this machine");
        let _ = std::fs::remove_dir_all(&base);
        assert!(held.as_ref().is_ok_and(|seconds| *seconds > 0), "the control failed: three wrong Accepts from a page did not hold that page: {held:?}");
        assert!(machine.is_ok(), "a page's wrong Accepts held this machine's terminal: {machine:?}");
    }

    #[test]
    fn accepting_a_held_folder_needs_its_token_the_password_and_no_session_near_it_and_then_it_is_the_project() {
        let (base, data, folder, id, token) = a_held_project("accept");
        let control = id_of(&data, &folder);
        let wrong_password = accepted_as_the_project(&data, &id, &token, &folder, "incorrect horse battery", &none_open);
        let no_password = accepted_as_the_project(&data, &id, &token, &folder, "", &none_open);
        let stale = accepted_as_the_project(&data, &id, "f0000000000000000:1:-", &folder, THE_PASSWORD, &none_open);
        let after_refusals = id_of(&data, &folder);
        a_session_recorded_open_in(&data, "s_open_here", &folder);
        let open = |root: &Path| sessions_on_disk_open_beneath(&data, root);
        let with_a_session = accepted_as_the_project(&data, &id, &token, &folder, THE_PASSWORD, &open);
        std::fs::remove_dir_all(crate::storage::Layout::at(&data).sessions()).unwrap();
        let other = base.join("q");
        let another_folder = accepted_as_the_project(&data, &id, &token, &other, THE_PASSWORD, &none_open);
        let unheld = accepted_as_the_project(&data, &ProjectId::fresh().unwrap(), &token, &folder, THE_PASSWORD, &none_open);
        let accepted = accepted_as_the_project(&data, &id, &token, &folder, THE_PASSWORD, &open);
        let after = (id_of(&data, &folder), needing_the_operator(&data).map(|held| held.len()), the_id_list(&data).map(|list| list.projects[0].folder_id.clone()));
        let again = accepted_as_the_project(&data, &id, &token, &folder, THE_PASSWORD, &open);
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(control, Ok(None), "the control failed: the folder at the path was not held before the act");
        assert!(wrong_password.as_ref().is_err_and(|why| why.contains("password entered for it was refused")), "{wrong_password:?}");
        assert!(no_password.as_ref().is_err_and(|why| why.contains("needs the user password")), "{no_password:?}");
        assert!(stale.as_ref().is_err_and(|why| why.contains("was replaced")), "a token the folder does not have was accepted: {stale:?}");
        assert_eq!(after_refusals, Ok(None), "a refused act recorded the folder as the project");
        assert!(with_a_session.as_ref().is_err_and(|why| why.contains("session(s) open")), "the folder was accepted while a session was open in it: {with_a_session:?}");
        assert!(another_folder.as_ref().is_err_and(|why| why.contains("Accepting another folder is a move") && why.contains("not available")), "a folder other than the recorded one was accepted: {another_folder:?}");
        assert!(unheld.as_ref().is_err_and(|why| why.contains("lists no project with the id")), "{unheld:?}");
        assert!(accepted.is_ok(), "the right token, password and no session did not accept the folder: {accepted:?}");
        assert_eq!(after, (Ok(Some(id)), Ok(0), Ok(Some(token))), "the accepted folder is not the project, or is still held");
        assert!(again.as_ref().is_err_and(|why| why.contains("not held for the operator")), "an accepted folder can be accepted again: {again:?}");
    }

    #[test]
    fn a_session_open_in_an_unlisted_or_held_folder_that_holds_the_held_one_stops_the_acceptance() {
        let (base, data) = a_home("accept-unlisted-enclosing");
        let unlisted = base.join("not-a-project");
        let outer = a_board_line_in(&unlisted.join("outer"), "{\"seq\":5}");
        let unlisted = std::fs::canonicalize(&unlisted).unwrap();
        let outer_id = listed_as(&data, &outer).expect("the outer project is listed");
        board_begun(&data, &outer, "{\"seq\":5}").expect("begun");
        let inner = a_board_line_in(&outer.join("inner"), "{\"seq\":1}");
        let id = listed_as(&data, &inner).expect("listed");
        board_begun(&data, &inner, "{\"seq\":1}").expect("begun");
        std::fs::rename(&outer, base.join("outer-moved-away")).unwrap();
        a_board_line_in(&outer, "{\"seq\":5}");
        a_board_line_in(&inner, "{\"seq\":1}");
        let held = needing_the_operator(&data).unwrap();
        let outer_held = held.iter().any(|held| held.id == outer_id);
        let token = held.into_iter().find(|held| held.id == id).and_then(|held| held.token).expect("the inner project is held, with a token");
        let open = sessions_open_on_disk(&data);
        a_session_recorded_open_in(&data, "s_beside_it", &base.join("outer-moved-away"));
        let quiet = acceptance_allowed(&data, &id, &token, &inner, &open);
        a_session_recorded_open_in(&data, "s_in_the_held_outer_project", &outer.join("notes"));
        let in_a_held_project = acceptance_allowed(&data, &id, &token, &inner, &open);
        std::fs::remove_dir_all(crate::storage::Layout::at(&data).sessions()).unwrap();
        a_session_recorded_open_in(&data, "s_in_the_unlisted_folder", &unlisted);
        let in_an_unlisted_folder = acceptance_allowed(&data, &id, &token, &inner, &open);
        let unlisted_is_no_project = id_of(&data, &unlisted);
        let _ = std::fs::remove_dir_all(&base);
        assert!(outer_held, "the control failed: the enclosing project is not held, so the held case is not measured");
        assert_eq!(unlisted_is_no_project, Ok(None), "the control failed: the unlisted folder is a project");
        assert!(quiet.is_ok(), "the control failed: the acceptance was refused with a session open only beside the folder: {quiet:?}");
        assert!(in_a_held_project.as_ref().is_err_and(|why| why.contains("s_in_the_held_outer_project")), "a session open in a held project that holds the folder did not stop the acceptance: {in_a_held_project:?}");
        assert!(in_an_unlisted_folder.as_ref().is_err_and(|why| why.contains("s_in_the_unlisted_folder")), "a session open in an unlisted folder that holds the held one did not stop the acceptance: {in_an_unlisted_folder:?}");
    }

    #[test]
    fn a_session_open_in_an_unlisted_folder_that_holds_a_project_stops_its_move() {
        let (base, data) = a_home("move-unlisted-enclosing");
        let parent = base.join("not-a-project");
        std::fs::create_dir_all(&parent).unwrap();
        let parent = std::fs::canonicalize(&parent).unwrap();
        let old = a_made_project_with_a_record(&parent, &data, "before");
        let id = id_of(&data, &old).unwrap().expect("an id");
        std::fs::rename(&old, parent.join("after")).unwrap();
        let new = std::fs::canonicalize(parent.join("after")).unwrap();
        a_session_recorded_open_in(&data, "s_in_the_parent", &parent);
        let refused = moved(&data, &old, &new, &none_open);
        let after_refusal = folder_of(&data, &id);
        std::fs::remove_dir_all(crate::storage::Layout::at(&data).sessions()).unwrap();
        a_session_recorded_open_in(&data, "s_elsewhere", &base.join("elsewhere"));
        let control = moved(&data, &old, &new, &none_open).map(|done| done.to);
        let _ = std::fs::remove_dir_all(&base);
        assert!(refused.as_ref().is_err_and(|why| why.contains("s_in_the_parent")), "a session open in an unlisted folder that holds the project did not stop its move: {refused:?}");
        assert_eq!(after_refusal, Ok(Some(old.clone())), "a refused move moved the project");
        assert_eq!(control, Ok(new), "the control failed: with a session open only elsewhere the project did not move");
    }

    #[test]
    fn a_session_open_in_a_project_that_holds_the_folder_stops_the_acceptance_and_the_move() {
        let (base, data) = a_home("accept-enclosing");
        crate::daemon::credentials::set_the_password(&data, THE_PASSWORD).unwrap();
        let outer = a_folder_with_a_board(&base.join("outer"));
        listed_as(&data, &outer).expect("the outer project is listed");
        let inner = a_board_line_in(&outer.join("inner"), "{\"seq\":1}");
        let id = listed_as(&data, &inner).expect("listed");
        board_begun(&data, &inner, "{\"seq\":1}").expect("begun");
        std::fs::rename(&inner, base.join("moved-away")).unwrap();
        a_board_line_in(&inner, "{\"seq\":1}");
        let token = needing_the_operator(&data).unwrap().remove(0).token.expect("a token");
        let open = |root: &Path| sessions_on_disk_open_beneath(&data, root);
        let quiet = acceptance_allowed(&data, &id, &token, &inner, &open);
        a_session_recorded_open_in(&data, "s_in_the_outer_project", &outer);
        let enclosing = acceptance_allowed(&data, &id, &token, &inner, &open);
        let _ = std::fs::remove_dir_all(&base);
        assert!(quiet.is_ok(), "the control failed: the acceptance was refused with no session open anywhere: {quiet:?}");
        assert!(enclosing.as_ref().is_err_and(|why| why.contains("session(s) open") && why.contains("s_in_the_outer_project")), "a session open in a project that holds the folder did not stop the acceptance: {enclosing:?}");
    }

    #[test]
    fn a_session_that_opens_near_the_folder_while_the_password_is_checked_stops_the_acceptance() {
        let (base, data, folder, id, token) = a_held_project("accept-late-session");
        let asked = std::cell::Cell::new(0);
        let opens_after_the_first_look = |_: &Path| {
            asked.set(asked.get() + 1);
            if asked.get() == 1 { Vec::new() } else { vec!["s_started_meanwhile".to_string()] }
        };
        let late = accepted_as_the_project(&data, &id, &token, &folder, THE_PASSWORD, &opens_after_the_first_look);
        let after = id_of(&data, &folder);
        let accepted = accepted_as_the_project(&data, &id, &token, &folder, THE_PASSWORD, &none_open);
        let _ = std::fs::remove_dir_all(&base);
        assert!(late.as_ref().is_err_and(|why| why.contains("s_started_meanwhile")), "a session that opened after the first look was not seen at the write: {late:?}");
        assert!(asked.get() >= 2, "the control failed: the sessions were looked at {} time(s), so a session opening later is not measured", asked.get());
        assert_eq!(after, Ok(None), "a refused act recorded the folder as the project");
        assert!(accepted.is_ok(), "the control failed: with no session the folder was not accepted: {accepted:?}");
    }

    #[test]
    fn the_act_an_accept_refusal_names_for_a_folder_holding_another_projects_board_works_once_it_is_moved_aside() {
        let (base, data) = a_home("accept-names-what-works");
        crate::daemon::credentials::set_the_password(&data, THE_PASSWORD).unwrap();
        let first = a_board_line_in(&base.join("p"), "{\"seq\":1}");
        let id = listed_as(&data, &first).expect("listed");
        board_begun(&data, &first, "{\"seq\":1}").expect("begun");
        let other_head = "{\"seq\":7}";
        let other = a_board_line_in(&base.join("other"), other_head);
        listed_as(&data, &other).expect("the other project is listed");
        board_begun(&data, &other, other_head).expect("begun");
        let now = folder_now(&first).unwrap();
        let legacy = format!("{}:{}", now.device, now.inode);
        changed(&data, |list| {
            let entry = list.projects.iter_mut().find(|entry| entry.id == id).expect("the project is listed");
            entry.folder_id = Some(legacy.clone());
            entry.board_head = Some(head_of("{\"seq\":1}"));
            Ok(())
        })
        .unwrap();
        let token_of = || needing_the_operator(&data).unwrap().into_iter().find(|held| held.id == id).and_then(|held| held.token).expect("the project is held");
        a_board_line_in(&first, other_head);
        let while_the_other_holds_it = accepted_as_the_project(&data, &id, &token_of(), &first, THE_PASSWORD, &none_open);
        a_board_line_in(&other, "{\"seq\":8}");
        let once_the_other_moved_on = accepted_as_the_project(&data, &id, &token_of(), &first, THE_PASSWORD, &none_open);
        a_board_line_in(&other, other_head);
        let copy = base.join("moved-aside");
        std::fs::rename(&first, &copy).unwrap();
        let copy = copy.canonicalize().unwrap();
        let by_new_project = super::super::create_project(&data, &base, None, Some(copy.to_str().unwrap()), super::super::Template::Plain).map(drop);
        let by_the_named_act = made_new_from_copy(&data, &copy, "Moved aside");
        let _ = std::fs::remove_dir_all(&base);
        assert!(while_the_other_holds_it.as_ref().is_err_and(|why| why.contains("moves this folder aside") && why.contains("Make it a new project") && !why.contains("with New project")), "the refusal does not name the act that works on the moved folder: {while_the_other_holds_it:?}");
        assert!(by_new_project.is_err(), "the control failed: New project took the moved-aside folder, so the old text was not wrong: {by_new_project:?}");
        assert!(by_the_named_act.is_ok(), "Make it a new project, which the refusal names, did not take the moved-aside folder: {by_the_named_act:?}");
        assert!(once_the_other_moved_on.as_ref().is_err_and(|why| why.contains("moved there") && why.contains("moves it back to") && !why.contains("Make it a new project")), "a folder that will read as the other project moved there was sent to Make it a new project: {once_the_other_moved_on:?}");
    }

    #[test]
    fn accepting_a_folder_whose_board_is_another_projects_is_refused_and_one_whose_own_board_was_rewritten_is_not() {
        let (base, data) = a_home("accept-another-board");
        crate::daemon::credentials::set_the_password(&data, THE_PASSWORD).unwrap();
        let first = a_board_line_in(&base.join("p"), "{\"seq\":1}");
        let id = listed_as(&data, &first).expect("listed");
        board_begun(&data, &first, "{\"seq\":1}").expect("begun");
        let other = a_folder_with_a_board(&base.join("other"));
        let other_id = listed_as(&data, &other).expect("the other project is listed");
        let record = super::super::Record::from_json(&serde_json::json!({"seq": 1, "ts": crate::events::clock::now_iso8601(), "by": {"kind": "person", "name": "operator"}, "action": "note", "text": "begun"})).unwrap();
        let sealed_for_the_other = super::super::Seal::of_data_root(&data).unwrap().bound_to(&other).unwrap().sealed_line(&record);
        std::fs::write(super::super::log_file(&other), format!("{sealed_for_the_other}\n")).unwrap();
        let unsealed_head_of_the_other = "{\"seq\":7}";
        let third = a_board_line_in(&base.join("third"), unsealed_head_of_the_other);
        let third_id = listed_as(&data, &third).expect("the third project is listed");
        board_begun(&data, &third, unsealed_head_of_the_other).expect("begun");
        let now = folder_now(&first).unwrap();
        let legacy = format!("{}:{}", now.device, now.inode);
        changed(&data, |list| {
            let entry = list.projects.iter_mut().find(|entry| entry.id == id).expect("the project is listed");
            entry.folder_id = Some(legacy.clone());
            entry.board_head = Some(head_of("{\"seq\":1}"));
            Ok(())
        })
        .unwrap();
        let token_of = || needing_the_operator(&data).unwrap().into_iter().find(|held| held.id == id).and_then(|held| held.token).expect("the project is held");
        a_board_line_in(&first, unsealed_head_of_the_other);
        let another_projects_line = accepted_as_the_project(&data, &id, &token_of(), &first, THE_PASSWORD, &none_open);
        a_board_line_in(&first, &sealed_for_the_other);
        let sealed_for_another = accepted_as_the_project(&data, &id, &token_of(), &first, THE_PASSWORD, &none_open);
        let still = (id_of(&data, &first), the_id_list(&data).map(|list| list.projects.iter().find(|entry| entry.id == id).and_then(|entry| entry.board_head.clone())));
        a_board_line_in(&first, "{\"seq\":9}");
        let rewritten = accepted_as_the_project(&data, &id, &token_of(), &first, THE_PASSWORD, &none_open);
        let after = id_of(&data, &first);
        let _ = std::fs::remove_dir_all(&base);
        assert!(another_projects_line.as_ref().is_err_and(|why| why.contains("first line of another project") && why.contains(third_id.id_text()) && why.contains("moves this folder aside")), "a folder holding another listed project's first line was accepted, or the refusal names no way out that works: {another_projects_line:?}");
        assert!(sealed_for_another.as_ref().is_err_and(|why| why.contains(other_id.id_text())), "a folder whose first line is sealed for another listed project was accepted: {sealed_for_another:?}");
        assert_eq!(still, (Ok(None), Ok(Some(head_of("{\"seq\":1}")))), "a refused act recorded the folder or a board for the project");
        assert!(rewritten.is_ok(), "a held project whose own board was rewritten, on a record of its device and inode alone, cannot be accepted, and nothing else ends the hold: {rewritten:?}");
        assert_eq!(after, Ok(Some(id)), "the accepted folder is not the project");
    }

    #[test]
    fn the_accept_command_a_hold_prints_quotes_a_folder_with_a_space_in_it() {
        let needs = NeedsTheOperator { id: ProjectId::fresh().unwrap(), token: Some("f1:2:-".into()), folder: PathBuf::from("/home/u/the work"), seen: Vec::new(), unrecorded: false };
        let plain = NeedsTheOperator { id: needs.id.clone(), token: needs.token.clone(), folder: PathBuf::from("/home/u/work"), seen: Vec::new(), unrecorded: false };
        let said = a_hold_said(&needs);
        assert!(said.contains("--folder '/home/u/the work' --identity f1:2:-"), "the printed command splits a folder with a space in it: {said}");
        assert!(a_hold_said(&plain).contains("--folder /home/u/work --identity"), "control: a plain folder is quoted or missing: {}", a_hold_said(&plain));
    }

    #[test]
    fn a_folder_known_by_its_inode_alone_whose_board_differs_is_held_and_one_whose_board_matches_is_upgraded() {
        let (base, data) = a_home("inode-only");
        let first = a_board_line_in(&base.join("p"), "{\"seq\":1}");
        let id = listed_as(&data, &first).expect("listed");
        board_begun(&data, &first, "{\"seq\":1}").expect("begun");
        let now = folder_now(&first).unwrap();
        let legacy = format!("{}:{}", now.device, now.inode);
        let set = |head: String| {
            changed(&data, |list| {
                list.projects.iter_mut().for_each(|entry| {
                    entry.folder_id = Some(legacy.clone());
                    entry.board_head = Some(head.clone());
                });
                Ok(())
            })
            .unwrap()
        };
        set(head_of("{\"seq\":9}"));
        let differs = (id_of(&data, &first), needing_the_operator(&data).map(|held| held.len()));
        set(head_of("{\"seq\":1}"));
        let matches = id_of(&data, &first);
        notes_from_giving_ids(&data).unwrap();
        let upgraded = the_id_list(&data).unwrap().projects[0].folder_id.clone().unwrap_or_default();
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(differs, (Ok(None), Ok(1)), "a folder that matches a legacy entry by device and inode alone, with a different board, was taken for the project");
        assert_eq!(matches, Ok(Some(id)), "the control failed: a legacy entry whose board and inode both match was not taken");
        assert_eq!(upgraded.split(':').count(), 3, "a legacy device and inode was not upgraded to the filesystem, inode and birth form where board and inode both match: {upgraded}");
    }

    #[test]
    fn a_folder_is_the_same_across_a_new_device_number_and_not_across_another_filesystem_or_birth() {
        let now = FolderNow { filesystem: "f939252856de20f2d".into(), device: 64513, inode: 7, born: Some("5.000000001".into()) };
        let seen = [
            compared_with("f939252856de20f2d:7:5.000000001", &now),
            compared_with("f1111111111111111:7:5.000000001", &now),
            compared_with("f939252856de20f2d:7:5.000000002", &now),
            compared_with("f939252856de20f2d:8:5.000000001", &now),
            compared_with("f939252856de20f2d:7:-", &now),
            compared_with("64513:7", &now),
            compared_with("64512:7", &now),
        ];
        assert_eq!(seen, [SameFolder::Fully, SameFolder::No, SameFolder::No, SameFolder::No, SameFolder::ByInodeOnly, SameFolder::ByInodeOnly, SameFolder::No]);
        assert!(["f939252856de20f2d:7:5.000000001", "d64512:7:-"].iter().all(|said| a_folder_identity(said)) && !["f93:7:5.000000001", "x1:7:-", "1:2:3", "64512:7"].iter().any(|said| a_folder_identity(said)));
        assert!(a_device_and_inode("64512:7") && !a_device_and_inode("f939252856de20f2d:7:5.000000001") && !a_device_and_inode("64512"));
    }

    #[test]
    fn a_folder_appearing_later_for_an_entry_with_no_recorded_folder_is_recorded_only_if_it_is_older_than_the_first_session() {
        let (base, data) = a_home("no-folder-recorded");
        let there = base.join("p");
        let line = "{\"seq\":1}";
        let id = ProjectId::fresh().unwrap();
        let entry = serde_json::json!({"id": id.id_text(), "folder": written_for(&there), "status": "project", "sealed": "with_id", "board_head": head_of(line)});
        std::fs::write(data.join(super::super::KNOWN_FILE), serde_json::json!({"shape": SHAPE, "projects": [entry]}).to_string()).unwrap();
        notes_from_giving_ids(&data).unwrap();
        let absent = id_of(&data, &there);
        let there = a_board_line_in(&there, line);
        let held = (id_of(&data, &there), needing_the_operator(&data).map(|held| held.len()), the_id_list(&data).map(|list| list.projects[0].folder_id.clone()));
        a_session_started_in(&data, "s_one", &there, 1_000);
        let before = (id_of(&data, &there), the_id_list(&data).map(|list| list.projects[0].folder_id.is_none()));
        let later = crate::events::clock::epoch_from_iso8601(&crate::events::clock::now_iso8601()).unwrap() + 100_000;
        std::fs::remove_dir_all(crate::storage::Layout::at(&data).session("s_one")).unwrap();
        a_session_started_in(&data, "s_two", &there, later);
        let after = (id_of(&data, &there), the_id_list(&data).map(|list| list.projects[0].folder_id.is_some()));
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(absent, Ok(Some(id.clone())), "the control failed: an entry whose folder is not there was not listed");
        assert_eq!(held, (Ok(None), Ok(1), Ok(None)), "a copy of the board that appeared where an entry's folder was absent, with no session older than it, was taken and its identity recorded as the project's");
        assert_eq!(before, (Ok(None), Ok(true)), "a session newer than the folder's birth was needed and was not there, yet the folder was recorded");
        assert_eq!(after, (Ok(Some(id)), Ok(true)), "the control failed: a folder older than the first session that ran in it was not recorded as the project's");
    }

    #[test]
    fn a_listed_project_has_one_id_that_names_its_folder_and_no_other() {
        let (base, data) = a_home("one-id");
        let first = a_folder_with_a_board(&base.join("first"));
        let other = a_folder_with_a_board(&base.join("other"));
        let id = listed_as(&data, &first).expect("listed");
        let again = listed_as(&data, &first).expect("listed again");
        let named = id_of(&data, &first);
        let found = folder_of(&data, &id);
        let unknown = id_of(&data, &other);
        let shown = std::fs::read_to_string(data.join(super::super::KNOWN_FILE)).unwrap();
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(id, again, "listing a project again gave it a second id");
        assert_eq!(named, Ok(Some(id.clone())));
        assert_eq!(found, Ok(Some(first)));
        assert_eq!(unknown, Ok(None), "a folder Resolute never listed was given an id");
        assert_eq!(ProjectId::id_named(id.id_text()), Ok(id.clone()));
        assert!(ProjectId::id_named("../shares").is_err() && ProjectId::id_named(&id.id_text().to_uppercase()).is_err(), "an id that is not lowercase hexadecimal was read");
        assert!(shown.contains(id.id_text()), "the id is not kept in the data root's list: {shown}");
    }

    #[test]
    fn a_folder_holding_a_forged_id_is_not_that_project() {
        let (base, data) = a_home("forged");
        let first = a_folder_with_a_board(&base.join("first"));
        let forger = a_folder_with_a_board(&base.join("forger"));
        let id = listed_as(&data, &first).expect("listed");
        std::fs::write(forger.join(crate::reporting::PROJECT_SUBDIR).join("project-id"), id.id_text()).unwrap();
        std::fs::write(crate::reporting::project_file(&forger), format!("[project]\nname = \"p\"\nid = \"{id}\"\n")).unwrap();
        let taken = id_of(&data, &forger);
        let kept = id_of(&data, &first);
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(taken, Ok(None), "an id written inside a folder made it that project");
        assert_eq!(kept, Ok(Some(id)), "the control failed: the listed project lost its id");
    }

    #[test]
    fn an_old_list_gives_every_project_an_id_once_and_its_share_follows_the_id() {
        let (base, data) = a_home("old-list");
        let listed = a_folder_with_a_board(&base.join("listed"));
        let removed = a_folder_with_a_board(&base.join("removed"));
        let plain = base.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        std::fs::write(data.join(super::super::KNOWN_FILE), serde_json::json!([written_for(&listed)]).to_string()).unwrap();
        std::fs::write(data.join(super::super::REMOVED_FILE), serde_json::json!([written_for(&removed), written_for(&plain)]).to_string()).unwrap();
        let old_share = super::super::repo::held_by_path(&data, &listed);
        std::fs::create_dir_all(old_share.join("objects")).unwrap();
        let shown_before = super::super::the_projects_listed(&data);
        let id = id_of(&data, &listed).expect("read").expect("an id");
        let removed_id = id_of(&data, &removed).expect("read");
        let plain_id = id_of(&data, &plain).expect("read");
        let again = id_of(&data, &listed).expect("read again");
        let moved = super::super::repo::held_for(&data, &id).join("objects").is_dir() && !old_share.exists();
        let shown_after = super::super::the_projects_listed(&data);
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(shown_before, Ok(vec![listed.clone()]), "the control failed: the old list was not read");
        assert_eq!(again, Some(id), "a second read gave the project a different id");
        assert!(removed_id.is_some(), "a removed project lost its place: it was given no id");
        assert_eq!(plain_id, None, "a folder holding no board was given an id");
        assert!(moved, "the share held under the folder's path did not move to the project's id");
        assert_eq!(shown_after, Ok(vec![listed]), "giving ids changed which projects are listed");
    }

    #[test]
    fn a_crash_before_the_shares_moved_moves_them_on_the_next_read() {
        let (base, data) = a_home("crash");
        let listed = a_folder_with_a_board(&base.join("listed"));
        let id = ProjectId::fresh().unwrap();
        let list = IdList { projects: vec![Entry::from_before_ids(id.clone(), written_for(&listed), Status::Project)], shares_to_move: true, ..IdList::default() };
        std::fs::write(data.join(super::super::KNOWN_FILE), list.id_list_json().to_string()).unwrap();
        let old_share = super::super::repo::held_by_path(&data, &listed);
        std::fs::create_dir_all(old_share.join("objects")).unwrap();
        let read = id_of(&data, &listed);
        let moved = super::super::repo::held_for(&data, &id).join("objects").is_dir() && !old_share.exists();
        let shown = std::fs::read_to_string(data.join(super::super::KNOWN_FILE)).unwrap();
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(read, Ok(Some(id)));
        assert!(moved, "a share left behind by a crash was not moved");
        assert!(!shown.contains("shares_to_move"), "the list still says its shares are to move: {shown}");
    }

    #[test]
    fn closed_and_removed_lists_by_path_are_carried_onto_the_ids_at_any_load() {
        let (base, data) = a_home("carried");
        let closed = a_folder_with_a_board(&base.join("closed"));
        let removed = a_folder_with_a_board(&base.join("removed"));
        let open = a_folder_with_a_board(&base.join("open"));
        let closed_id = listed_as(&data, &closed).expect("listed");
        let open_id = listed_as(&data, &open).expect("listed");
        std::fs::write(data.join(super::super::CLOSED_FILE), serde_json::json!([written_for(&closed)]).to_string()).unwrap();
        std::fs::write(data.join(super::super::REMOVED_FILE), serde_json::json!([written_for(&removed)]).to_string()).unwrap();
        let shut = super::super::closed_projects(&data);
        let gone = super::super::removed_projects(&data);
        let files_left = [super::super::CLOSED_FILE, super::super::REMOVED_FILE].iter().filter(|file| data.join(file).exists()).count();
        let ids = (id_of(&data, &closed), id_of(&data, &open), id_of(&data, &removed));
        let shown = super::super::the_projects_listed(&data);
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(shut, Ok(vec![closed.clone()]), "a closed project's status was not carried");
        assert_eq!(gone, Ok(vec![removed.clone()]), "a removed project's status was not carried");
        assert_eq!(files_left, 0, "a list by path was left beside the ids, so it would be carried again over a later reopen");
        assert_eq!(ids.0, Ok(Some(closed_id)), "carrying a status changed the project's id");
        assert_eq!(ids.1, Ok(Some(open_id)), "the control failed: an open project lost its id");
        assert!(ids.2.as_ref().is_ok_and(Option::is_some), "a removed project was given no id: {:?}", ids.2);
        assert_eq!(shown, Ok(vec![closed, open]), "carrying the statuses changed which projects are listed");
    }

    #[test]
    fn ids_are_not_given_while_the_sessions_cannot_be_read_so_no_project_is_lost() {
        use std::os::unix::fs::PermissionsExt;
        let (base, data) = a_home("sessions-unreadable");
        let folder = a_board_line_in(&base.join("worked-in"), "{\"seq\":1}");
        a_session_started_in(&data, "s_worked", &folder, 1_000);
        let sessions = crate::storage::Layout::at(&data).sessions();
        std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o000)).unwrap();
        let control = std::fs::read_dir(&sessions).is_err();
        let refused = notes_from_giving_ids(&data);
        let written = std::fs::symlink_metadata(data.join(super::super::KNOWN_FILE)).is_ok();
        std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o700)).unwrap();
        let later = id_of(&data, &folder);
        let _ = std::fs::remove_dir_all(&base);
        assert!(control, "the control failed: the sessions folder is still readable, so this measures nothing");
        assert!(refused.as_ref().is_err_and(|why| why.contains("cannot be read") && why.contains("The operator")), "ids were given while the sessions could not be read: {refused:?}");
        assert!(!written, "a list was written while the sessions could not be read, so the projects they ran in would never be given ids");
        assert!(later.as_ref().is_ok_and(Option::is_some), "once the sessions read again, the project they ran in was not given its id: {later:?}");
    }

    fn replaced_at_its_path(base: &Path, folder: &Path) -> PathBuf {
        std::fs::rename(folder, base.join("the-old-folder")).unwrap();
        a_folder_with_a_board(folder)
    }

    #[test]
    fn a_new_project_where_a_removed_one_stood_is_a_project() {
        let (base, data) = a_home("removed-then-remade");
        let first = a_folder_with_a_board(&base.join("p"));
        listed_as(&data, &first).expect("listed");
        stands(&data, &first, Status::Removed).expect("removed");
        let control = super::super::is_a_project(&data, &first);
        let made = replaced_at_its_path(&base, &first);
        let given = listed_as(&data, &made);
        let now = super::super::is_a_project(&data, &made);
        let removed = super::super::removed_projects(&data).map(|gone| gone.contains(&made));
        let _ = std::fs::remove_dir_all(&base);
        assert!(!control, "the control failed: the removed project is still a project, so the folder made after it measures nothing");
        assert!(given.is_ok(), "New project on the new folder was refused: {given:?}");
        assert!(now, "a folder made a project where a removed one stood is refused as removed: the removed status stayed with the path");
        assert_eq!(removed, Ok(false), "the new folder is listed as removed");
    }

    #[test]
    fn a_new_project_where_a_closed_one_stood_is_not_closed() {
        let (base, data) = a_home("closed-then-remade");
        let first = a_folder_with_a_board(&base.join("p"));
        listed_as(&data, &first).expect("listed");
        stands(&data, &first, Status::Closed).expect("closed");
        let control = super::super::closed_projects(&data).map(|shut| shut.contains(&first));
        let made = replaced_at_its_path(&base, &first);
        let replaced = super::super::closed_projects(&data).map(|shut| shut.contains(&made));
        listed_as(&data, &made).expect("made a project");
        let after = super::super::closed_projects(&data).map(|shut| shut.contains(&made));
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(control, Ok(true), "the control failed: the closed project is not listed as closed");
        assert_eq!(replaced, Ok(false), "a folder made where a closed project stood is shown as closed");
        assert_eq!(after, Ok(false), "a new project where a closed one stood is shown as closed");
    }

    #[test]
    fn a_card_less_project_whose_folder_is_replaced_is_listed_once_and_only_as_itself() {
        let (base, data) = a_home("card-less-replaced");
        let first = a_folder_with_a_board(&base.join("p"));
        let old = listed_as(&data, &first).expect("listed");
        let control = listed_folders(&data);
        let made = replaced_at_its_path(&base, &first);
        let replaced = listed_folders(&data);
        let new = listed_as(&data, &made).expect("made a project");
        let once = listed_folders(&data).map(|listed| listed.iter().filter(|folder| **folder == made).count());
        std::fs::write(super::super::log_file(&made), "").unwrap();
        board_begun(&data, &made, "{\"first\":\"line\"}").expect("begun");
        let heads: Vec<(ProjectId, bool)> = the_id_list(&data).unwrap().projects.iter().map(|entry| (entry.id.clone(), entry.board_head.is_some())).collect();
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(control, Ok(vec![first.clone()]), "the control failed: the project is not listed");
        assert_eq!(replaced, Ok(Vec::new()), "a folder made where a card-less project stood is listed as that project");
        assert_ne!(new, old, "the new folder took the old project's id");
        assert_eq!(once, Ok(1), "the new project is listed more than once, or not at all");
        assert!(heads.contains(&(new.clone(), true)) && heads.contains(&(old.clone(), false)), "the new board's first line was recorded on the project that stood there before: {heads:?}");
    }

    #[test]
    fn the_status_is_the_ids_so_a_folder_made_where_a_closed_one_was_is_not_closed() {
        let (base, data) = a_home("status-follows-id");
        let first = a_folder_with_a_board(&base.join("first"));
        let id = listed_as(&data, &first).expect("listed");
        stands(&data, &first, Status::Closed).expect("closed");
        let path = data.join(super::super::KNOWN_FILE);
        let text = std::fs::read_to_string(&path).unwrap();
        let elsewhere = a_folder_with_a_board(&base.join("elsewhere"));
        let mut moved: serde_json::Value = serde_json::from_str(&text.replace(&written_for(&first), &written_for(&elsewhere))).unwrap();
        for entry in moved["projects"].as_array_mut().unwrap() {
            entry["folder_identity"] = serde_json::json!(folder_identity(&elsewhere).unwrap());
            entry.as_object_mut().unwrap().remove("folder_id");
        }
        std::fs::write(&path, moved.to_string()).unwrap();
        let after = super::super::closed_projects(&data);
        let replacement = a_folder_with_a_board(&first);
        let fresh = listed_as(&data, &replacement).expect("given");
        let replacement_closed = super::super::closed_projects(&data).map(|shut| shut.contains(&replacement));
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(after, Ok(vec![elsewhere]), "the closed status stayed with the path, not the project's id");
        assert_ne!(fresh, id, "a folder made at the old path took the project's id");
        assert_eq!(replacement_closed, Ok(false), "a folder made at the old path took the closed status");
    }

    #[test]
    fn a_missing_folder_is_found_however_its_path_is_spelled() {
        let (base, data) = a_home("spellings");
        let parent = base.join("work");
        let folder = a_folder_with_a_board(&parent.join("gone"));
        let id = listed_as(&data, &folder).expect("listed");
        std::fs::remove_dir_all(&folder).unwrap();
        std::os::unix::fs::symlink(&parent, base.join("link")).unwrap();
        let held = folder.display().to_string();
        let spellings = [format!("{held}/"), parent.join("./gone").display().to_string(), parent.join("other/../gone").display().to_string(), base.join("link/gone").display().to_string()];
        let found: Vec<Result<Option<ProjectId>, String>> = spellings.iter().map(|spelled| id_of(&data, Path::new(spelled))).collect();
        let other = id_of(&data, &parent.join("not-this-one"));
        let above_the_root = id_of(&data, Path::new("/../gone"));
        let _ = std::fs::remove_dir_all(&base);
        for (spelled, found) in spellings.iter().zip(&found) {
            assert_eq!(found, &Ok(Some(id.clone())), "the missing folder spelled {spelled} was not found");
        }
        assert_eq!(other, Ok(None), "the control failed: a different missing folder answered the project's id");
        assert!(above_the_root.is_err(), "a path climbing above the root was read as a folder: {above_the_root:?}");
    }

    #[test]
    fn the_migration_gives_one_folder_one_id_however_it_was_written_and_says_what_it_merged() {
        let (base, data) = a_home("merged");
        let folder = a_folder_with_a_board(&base.join("work"));
        std::os::unix::fs::symlink(&folder, base.join("link")).unwrap();
        let spelled = [written_for(&folder), base.join("link").display().to_string(), format!("{}/", written_for(&folder))];
        std::fs::write(data.join(super::super::KNOWN_FILE), serde_json::json!(spelled).to_string()).unwrap();
        let id = id_of(&data, &folder).expect("read").expect("an id");
        let held = std::fs::read_to_string(data.join(super::super::KNOWN_FILE)).unwrap();
        let notes = notes_from_giving_ids(&data).unwrap();
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(held.matches("\"id\"").count(), 1, "one folder written two ways was given two ids: {held}");
        assert!(held.contains(id.id_text()));
        assert!(notes.iter().any(|note| note.contains("name one folder") && note.contains("link")), "the merge was not said: {notes:?}");
    }

    #[test]
    fn the_migration_gives_session_made_projects_a_status_and_copies_no_id_and_says_why() {
        let (base, data) = a_home("statuses");
        let made = a_folder_with_a_board(&base.join("made"));
        std::fs::write(super::super::log_file(&made), "{\"seq\":1}\n").unwrap();
        let by_session = a_folder_with_a_board(&base.join("by-session"));
        let copy = base.join("copy");
        std::fs::create_dir_all(copy.join(crate::reporting::PROJECT_SUBDIR)).unwrap();
        std::fs::copy(super::super::log_file(&made), super::super::log_file(&copy)).unwrap();
        let copy = std::fs::canonicalize(&copy).unwrap();
        let unreadable = "s_unreadable";
        let layout = crate::storage::Layout::at(&data);
        std::fs::create_dir_all(layout.session_events(unreadable)).unwrap();
        for (id, folder) in [("s_by_session", &by_session), ("s_copy", &copy)] {
            let events = layout.session_events(id);
            std::fs::create_dir_all(events.parent().unwrap()).unwrap();
            let payload = serde_json::json!({"project_path": folder.display().to_string()}).as_object().unwrap().clone();
            std::fs::write(&events, format!("{}\n", crate::events::Event::new(1, crate::events::clock::iso8601(0), id, "session_start", payload).to_json())).unwrap();
        }
        std::fs::write(data.join(super::super::KNOWN_FILE), serde_json::json!([written_for(&made)]).to_string()).unwrap();
        let statuses = (project_held_at(&data, &made), project_held_at(&data, &by_session), project_held_at(&data, &copy));
        let notes = notes_from_giving_ids(&data).unwrap();
        let shared = super::super::repo::share_project(&data, &copy, super::super::repo::History::LeftHome).map(|_| ());
        let _ = std::fs::remove_dir_all(&base);
        assert!(matches!(statuses.0, Ok(Some((_, Status::Project)))), "a project made on the page has no project status: {:?}", statuses.0);
        assert!(matches!(statuses.1, Ok(Some((_, Status::Project)))), "a project made by a session and a board lost its status: {:?}", statuses.1);
        assert_eq!(statuses.2, Ok(None), "a copy of another project's board was given an id");
        assert!(notes.iter().any(|note| note.contains("holds a copy of the board")), "the copy left out was not said: {notes:?}");
        assert!(notes.iter().any(|note| note.contains("could not be read while projects were given ids") && note.contains(unreadable)), "the unread session was not said: {notes:?}");
        assert!(shared.as_ref().is_err_and(|why| why.contains("not a project Resolute lists")), "a folder with no id was shared: {shared:?}");
    }

    #[test]
    fn a_share_that_cannot_move_keeps_the_flag_and_says_so() {
        let (base, data) = a_home("share-busy");
        let both = a_folder_with_a_board(&base.join("both"));
        let busy = a_folder_with_a_board(&base.join("busy"));
        std::fs::write(data.join(super::super::KNOWN_FILE), serde_json::json!([written_for(&both), written_for(&busy)]).to_string()).unwrap();
        let both_old = super::super::repo::held_by_path(&data, &both);
        let busy_old = super::super::repo::held_by_path(&data, &busy);
        for share in [&both_old, &busy_old] {
            std::fs::create_dir_all(share.join("objects")).unwrap();
        }
        let running = super::super::repo::a_share_lock_taken(&busy_old).expect("the running share's lock");
        let list = std::fs::read_to_string(data.join(super::super::KNOWN_FILE)).unwrap();
        let both_id = {
            std::fs::write(data.join(super::super::KNOWN_FILE), &list).unwrap();
            let id = ProjectId::fresh().unwrap();
            let busy_id = ProjectId::fresh().unwrap();
            let held = IdList { projects: vec![Entry::from_before_ids(id.clone(), written_for(&both), Status::Project), Entry::from_before_ids(busy_id, written_for(&busy), Status::Project)], shares_to_move: true, ..IdList::default() };
            std::fs::write(data.join(super::super::KNOWN_FILE), held.id_list_json().to_string()).unwrap();
            std::fs::create_dir_all(super::super::repo::held_for(&data, &id).join("objects")).unwrap();
            id
        };
        let busy_id = id_of(&data, &busy).unwrap().expect("an id");
        let notes = notes_from_giving_ids(&data).unwrap();
        let flagged = std::fs::read_to_string(data.join(super::super::KNOWN_FILE)).unwrap().contains("shares_to_move");
        let still = both_old.is_dir() && super::super::repo::held_for(&data, &both_id).is_dir() && busy_old.is_dir();
        drop(running);
        let after = id_of(&data, &busy);
        let busy_moved = super::super::repo::held_for(&data, &busy_id).join("objects").is_dir() && !busy_old.exists();
        let said_after = notes_from_giving_ids(&data).unwrap();
        let no_lock_made = !super::super::repo::the_lock_of(&both_old).exists();
        let _ = std::fs::remove_dir_all(&base);
        assert!(notes.iter().any(|note| note.contains("has two shares") && note.contains(&both_old.display().to_string())), "two shares for one project were not said: {notes:?}");
        assert!(notes.iter().any(|note| note.contains("is running, so its share stays")), "a busy share was not said: {notes:?}");
        assert!(!said_after.iter().any(|note| note.contains("is running, so its share stays")), "a busy share's note was still said after it moved: {said_after:?}");
        assert!(said_after.iter().any(|note| note.contains("has two shares")), "the control failed: the two shares, still there, stopped being said");
        assert!(no_lock_made, "asking whether a share runs made a lock folder for it");
        assert!(flagged, "the flag was cleared with shares left to move");
        assert!(still, "a share was moved over another, or under a running share");
        assert_eq!(after, Ok(Some(busy_id)));
        assert!(busy_moved, "the share that was busy did not move once it ended");
    }

    fn a_session_started_in(data: &Path, id: &str, folder: &Path, at: i64) {
        let layout = crate::storage::Layout::at(data);
        let events = layout.session_events(id);
        std::fs::create_dir_all(events.parent().unwrap()).unwrap();
        let payload = serde_json::json!({"project_path": folder.display().to_string()}).as_object().unwrap().clone();
        std::fs::write(&events, format!("{}\n", crate::events::Event::new(1, crate::events::clock::iso8601(at), id, "session_start", payload).to_json())).unwrap();
    }

    fn a_board_line_in(folder: &Path, line: &str) -> PathBuf {
        std::fs::create_dir_all(folder.join(crate::reporting::PROJECT_SUBDIR)).unwrap();
        std::fs::write(super::super::log_file(folder), format!("{line}\n")).unwrap();
        std::fs::canonicalize(folder).unwrap()
    }

    #[test]
    fn the_original_of_a_copied_board_is_the_folder_a_session_started_in_first_whatever_the_order() {
        let (base, data) = a_home("original-first");
        let original = a_board_line_in(&base.join("original"), "{\"seq\":1}");
        let forged = a_board_line_in(&base.join("forged"), "{\"seq\":1}");
        let tied_one = a_board_line_in(&base.join("tied-one"), "{\"seq\":2}");
        let tied_two = a_board_line_in(&base.join("tied-two"), "{\"seq\":2}");
        a_session_started_in(&data, "s_a_forger_sorts_first", &forged, 2_000);
        a_session_started_in(&data, "s_b_original", &original, 1_000);
        a_session_started_in(&data, "s_c_tie", &tied_one, 3_000);
        a_session_started_in(&data, "s_d_tie", &tied_two, 3_000);
        std::fs::write(data.join(super::super::KNOWN_FILE), "[]").unwrap();
        let ids = (id_of(&data, &original), id_of(&data, &forged), id_of(&data, &tied_one), id_of(&data, &tied_two));
        let notes = notes_from_giving_ids(&data).unwrap();
        let _ = std::fs::remove_dir_all(&base);
        assert!(ids.0.as_ref().is_ok_and(Option::is_some), "the original lost its id to a copy whose session sorts first: {:?}", ids.0);
        assert_eq!(ids.1, Ok(None), "a folder holding a forged first line took an id");
        assert_eq!((ids.2, ids.3), (Ok(None), Ok(None)), "a tie gave the id to one of two folders Resolute cannot tell apart");
        assert!(notes.iter().any(|note| note.contains("holds a copy of the board of the project at") && note.contains(&forged.display().to_string())), "the copy left out was not said: {notes:?}");
        assert!(notes.iter().any(|note| note.contains("Resolute holds nothing that says which is the original")), "the tie was not said: {notes:?}");
    }

    fn a_sealed_first_line(data: &Path, session: Option<&str>) -> String {
        let mut by = serde_json::json!({"kind": "agent", "name": "agent"});
        if let Some(session) = session {
            by["session_id"] = serde_json::json!(session);
        }
        let record = super::super::Record::from_json(&serde_json::json!({"seq": 1, "ts": crate::events::clock::now_iso8601(), "by": by, "action": "note", "text": "begun"})).expect("a record");
        super::super::Seal::of_data_root(data).expect("the data root's seal").sealed_line(&record)
    }

    #[test]
    fn a_first_line_whose_seal_does_not_open_names_no_writer() {
        let (base, data) = a_home("writer-forged");
        let genuine = a_sealed_first_line(&data, Some("s_ran_in_the_copy"));
        let mut forged: serde_json::Value = serde_json::from_str(&genuine).unwrap();
        forged["sig"] = serde_json::json!("0".repeat(64));
        let forged = forged.to_string();
        let page_made = a_board_line_in(&base.join("page-made"), &forged);
        let copy = a_board_line_in(&base.join("copy"), &forged);
        a_session_started_in(&data, "s_ran_in_the_copy", &copy, 2_000);
        std::fs::write(data.join(super::super::KNOWN_FILE), serde_json::json!([written_for(&page_made)]).to_string()).unwrap();
        let ids = (id_of(&data, &page_made), id_of(&data, &copy));
        let _ = std::fs::remove_dir_all(&base);
        assert!(ids.0.as_ref().is_ok_and(Option::is_some), "a first line whose seal does not open named its writer, and the folder that writer ran in took the page-made project's id: {:?}", ids.0);
        assert_eq!(ids.1, Ok(None), "the folder named by a forged first line took an id");
    }

    fn copied_back(folder: &Path, aside: &Path) {
        std::fs::rename(folder, aside).unwrap();
        std::fs::create_dir_all(folder.join(crate::reporting::PROJECT_SUBDIR)).unwrap();
        for entry in std::fs::read_dir(aside.join(crate::reporting::PROJECT_SUBDIR)).unwrap().flatten() {
            if entry.file_type().unwrap().is_file() {
                std::fs::copy(entry.path(), folder.join(crate::reporting::PROJECT_SUBDIR).join(entry.file_name())).unwrap();
            }
        }
    }

    #[test]
    fn a_card_less_project_copied_back_is_held_for_the_operator_and_so_is_one_on_another_disk_but_a_new_device_number_is_not_a_change() {
        let (base, data) = a_home("born");
        let work = base.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let (made, _) = super::super::create_project(&data, &base, None, Some(work.to_str().unwrap()), super::super::Template::Plain).expect("New project");
        let id = id_of(&data, &made).expect("read").expect("an id");
        let seal = super::super::Seal::of_data_root(&data).unwrap();
        let read = super::super::read_log(&made, &seal).expect("the board reads");
        let state = super::super::State::from_records(&read.records);
        let empty = (state.cards.is_empty(), state.notes.is_empty(), read.unreadable.is_empty(), read.records.len());
        let birth_kept = folder_now(&made).is_some_and(|now| now.born.is_some());
        let list = data.join(super::super::KNOWN_FILE);
        let held: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&list).unwrap()).unwrap();
        let mut other_disk = held.clone();
        for entry in other_disk["projects"].as_array_mut().unwrap() {
            let said = entry["folder_identity"].as_str().unwrap().to_string();
            let (_, rest) = said.split_once(':').unwrap();
            entry["folder_identity"] = serde_json::json!(format!("f1111111111111111:{rest}"));
        }
        std::fs::write(&list, other_disk.to_string()).unwrap();
        let after_other_disk = (id_of(&data, &made), needing_the_operator(&data).map(|held| held.len()));
        std::fs::write(&list, held.to_string()).unwrap();
        copied_back(&made, &base.join("the-original-folder"));
        let after_copy = (id_of(&data, &made), needing_the_operator(&data).map(|held| held.iter().map(|held| held.id.clone()).collect::<Vec<_>>()));
        std::fs::remove_dir_all(&made).unwrap();
        std::fs::rename(base.join("the-original-folder"), &made).unwrap();
        let moved_back = id_of(&data, &made);
        std::fs::rename(&made, base.join("the-copy")).unwrap();
        std::fs::create_dir_all(&made).unwrap();
        let a_bare_folder = (id_of(&data, &made), needing_the_operator(&data).map(|held| held.len()));
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(empty, (true, true, true, 1), "the line written when the project was made shows on its board as a card or a note, does not read, or is not the one line");
        assert!(birth_kept, "the control failed: this filesystem keeps no birth time, so a copy put back at the path cannot be told from the original");
        assert_eq!(a_bare_folder, (Ok(None), Ok(0)), "the control failed: a bare folder made at the project's path was taken for it or held it, so the rows above measure nothing");
        assert_eq!(after_copy, (Ok(None), Ok(vec![id.clone()])), "a card-less project copied back to its own path kept its id silently, or was not held for the operator");
        assert_eq!(after_other_disk, (Ok(None), Ok(1)), "a project on another filesystem kept its id silently, or was not held for the operator");
        assert_eq!(moved_back, Ok(Some(id)), "moving the original folder back did not end the hold");
    }

    #[test]
    fn a_list_in_a_shape_this_release_does_not_read_is_refused_and_one_without_a_shape_is_read() {
        let (base, data) = a_home("shape-read");
        let folder = a_folder_with_a_board(&base.join("work"));
        let id = ProjectId::fresh().unwrap();
        let entry = serde_json::json!({"id": id.id_text(), "folder": written_for(&folder), "status": "project", "folder_identity": folder_identity(&folder).unwrap()});
        std::fs::write(data.join(super::super::KNOWN_FILE), serde_json::json!({"projects": [entry]}).to_string()).unwrap();
        let beta = id_of(&data, &folder);
        let notes = notes_from_giving_ids(&data);
        let written: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(data.join(super::super::KNOWN_FILE)).unwrap()).unwrap();
        std::fs::write(data.join(super::super::KNOWN_FILE), serde_json::json!({"shape": SHAPE + 1, "projects": [entry]}).to_string()).unwrap();
        let newer = id_of(&data, &folder);
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(beta, Ok(Some(id)), "the control failed: a list written before shapes is not read");
        assert!(notes.as_ref().is_ok_and(|notes| !notes.iter().any(|note| note.contains("rewritten by an older release"))), "a list written before shapes, with no mark beside it, was called rewritten by an older release: {notes:?}");
        assert_eq!(written["shape"], serde_json::json!(SHAPE), "the list this release writes does not say its shape: {written}");
        assert!(newer.as_ref().is_err_and(|why| why.contains("shape") && why.contains("newer release") && why.contains("The operator")), "a list in a shape this release does not read was read: {newer:?}");
    }

    #[test]
    fn a_list_an_older_release_rewrote_gets_its_seals_back_and_says_so() {
        let (base, data) = a_home("shape-rollback");
        let folder = a_folder_with_a_board(&base.join("work"));
        let id = listed_as(&data, &folder).expect("listed");
        let seal = super::super::Seal::of_data_root(&data).unwrap().bound_to(&folder).unwrap();
        let record = super::super::Record::from_json(&serde_json::json!({"seq": 1, "ts": crate::events::clock::now_iso8601(), "by": {"kind": "person", "name": "operator"}, "action": "note", "text": "begun"})).unwrap();
        std::fs::write(super::super::log_file(&folder), format!("{}\n", seal.sealed_line(&record))).unwrap();
        let control = seal_for(&data, &folder);
        let list = data.join(super::super::KNOWN_FILE);
        let held: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&list).unwrap()).unwrap();
        let older: Vec<serde_json::Value> = held["projects"].as_array().unwrap().iter().map(|entry| serde_json::json!({"id": entry["id"], "folder": entry["folder"], "status": entry["status"]})).collect();
        std::fs::write(&list, serde_json::json!({"projects": older}).to_string()).unwrap();
        let after = seal_for(&data, &folder);
        let notes = notes_from_giving_ids(&data);
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(control, Ok(Some((id.clone(), false))), "the control failed: the project's board is not sealed with its id");
        assert_eq!(after, Ok(Some((id, false))), "after an older release rewrote the list, the project's board reads as sealed before ids, so a line copied from any board made before ids verifies in it");
        assert!(notes.as_ref().is_ok_and(|notes| notes.iter().any(|note| note.contains("rewritten by an older release"))), "the rewrite was not said: {notes:?}");
    }

    #[test]
    fn the_session_that_wrote_a_boards_first_line_names_its_original_even_against_an_older_page_made_forger() {
        let (base, data) = a_home("writer-decides");
        let line = |session: Option<&str>| a_sealed_first_line(&data, session);
        let original = a_board_line_in(&base.join("original"), &line(Some("s_wrote_it")));
        let forger = a_board_line_in(&base.join("forger"), &line(Some("s_wrote_it")));
        let plain = a_board_line_in(&base.join("plain"), &line(None));
        let plain_copy = a_board_line_in(&base.join("plain-copy"), &line(None));
        a_session_started_in(&data, "s_forger_older", &forger, 1_000);
        a_session_started_in(&data, "s_wrote_it", &original, 2_000);
        a_session_started_in(&data, "s_plain_copy", &plain_copy, 500);
        std::fs::write(data.join(super::super::KNOWN_FILE), serde_json::json!([written_for(&forger), written_for(&plain)]).to_string()).unwrap();
        let ids = (id_of(&data, &original), id_of(&data, &forger), id_of(&data, &plain), id_of(&data, &plain_copy));
        let _ = std::fs::remove_dir_all(&base);
        assert!(ids.0.as_ref().is_ok_and(Option::is_some), "the folder the first line's own session ran in lost its id: {:?}", ids.0);
        assert_eq!(ids.1, Ok(None), "an older, page-made folder holding a copied first line took the id");
        assert!(ids.2.as_ref().is_ok_and(Option::is_some), "the control failed: a line no session wrote does not fall back to the page-made folder: {:?}", ids.2);
        assert_eq!(ids.3, Ok(None), "the control failed: the session-found copy of an operator-written board was given an id");
    }

    #[test]
    fn a_migration_note_is_said_until_it_is_read_and_then_kept_only_in_the_record() {
        let (base, data) = a_home("notes-read");
        let folder = a_folder_with_a_board(&base.join("work"));
        std::os::unix::fs::symlink(&folder, base.join("link")).unwrap();
        std::fs::write(data.join(super::super::KNOWN_FILE), serde_json::json!([written_for(&folder), base.join("link").display().to_string()]).to_string()).unwrap();
        let before = notes_from_giving_ids(&data).unwrap();
        notes_acknowledged(&data).unwrap();
        let after = notes_from_giving_ids(&data).unwrap();
        let kept = notes_already_read(&data).unwrap();
        let _ = std::fs::remove_dir_all(&base);
        assert!(before.iter().any(|note| note.contains("name one folder")), "the control failed: the merge was not said: {before:?}");
        assert!(after.is_empty(), "a note the operator read is said again: {after:?}");
        assert_eq!(kept, before, "a note the operator read was not kept in the record");
    }

    #[test]
    fn closing_or_removing_a_folder_resolute_holds_no_id_for_gives_it_none() {
        let (base, data) = a_home("no-mint");
        let folder = a_folder_with_a_board(&base.join("work"));
        let closed = stands(&data, &folder, Status::Closed);
        let removed = stands(&data, &folder, Status::Removed);
        let id = id_of(&data, &folder);
        let _ = std::fs::remove_dir_all(&base);
        assert!(closed.as_ref().is_err_and(|why| why.contains("not a project Resolute lists") && why.contains("The operator")), "{closed:?}");
        assert!(removed.is_err(), "{removed:?}");
        assert_eq!(id, Ok(None), "closing or removing gave a folder an id outside New project and the migration");
    }

    #[test]
    fn asking_whether_a_share_runs_makes_no_lock_folder() {
        let (base, data) = a_home("no-lock-made");
        let folder = a_folder_with_a_board(&base.join("work"));
        let id = ProjectId::fresh().unwrap();
        let list = IdList { projects: vec![Entry::from_before_ids(id, written_for(&folder), Status::Project)], ..IdList::default() };
        let old_share = super::super::repo::held_by_path(&data, &folder);
        std::fs::create_dir_all(old_share.join("objects")).unwrap();
        let said = shares_said(&data, &list);
        let lock_made = super::super::repo::the_lock_of(&old_share).exists();
        let _ = std::fs::remove_dir_all(&base);
        assert!(said.is_empty(), "a share no one runs was said to be running: {said:?}");
        assert!(!lock_made, "asking whether a share runs made a lock folder for it");
    }

    #[test]
    fn a_home_that_never_made_a_project_on_the_page_gives_its_session_made_projects_ids() {
        let (base, data) = a_home("no-list");
        let made_by_a_session = a_board_line_in(&base.join("session-made"), "{\"seq\":1}");
        a_session_started_in(&data, "s_only", &made_by_a_session, 1_000);
        let before = data.join(super::super::KNOWN_FILE).exists();
        let held = project_held_at(&data, &made_by_a_session);
        let written = data.join(super::super::KNOWN_FILE).exists();
        let (empty_base, empty) = a_home("no-list-fresh");
        let fresh = id_of(&empty, &empty_base.join("anything"));
        let fresh_written = std::fs::read_to_string(empty.join(super::super::KNOWN_FILE)).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&base);
        let _ = std::fs::remove_dir_all(&empty_base);
        assert!(!before, "the control failed: the home already had a list of projects");
        assert!(matches!(held, Ok(Some((_, Status::Project)))), "a session-made project in a home with no list was given no id: {held:?}");
        assert!(written, "the list was not written once the ids were given");
        assert_eq!(fresh, Ok(None));
        assert!(fresh_written.contains("\"projects\":[]"), "a fresh home did not write its empty list once: {fresh_written}");
    }

    #[test]
    fn a_lost_list_is_refused_and_never_rebuilt_as_if_ids_had_never_been_given() {
        let (base, data) = a_home("lost-list");
        let kept = a_board_line_in(&base.join("kept"), "{\"seq\":1}");
        let removed = a_board_line_in(&base.join("removed"), "{\"seq\":2}");
        a_session_started_in(&data, "s_kept", &kept, 1_000);
        a_session_started_in(&data, "s_removed", &removed, 2_000);
        let id = id_of(&data, &kept).unwrap().expect("an id");
        stands(&data, &removed, Status::Removed).unwrap();
        let share = super::super::repo::held_for(&data, &id);
        std::fs::create_dir_all(share.join("objects")).unwrap();
        let marked = data.join(IDS_GIVEN_FILE).is_file();
        std::fs::remove_file(data.join(super::super::KNOWN_FILE)).unwrap();
        let read = id_of(&data, &kept);
        let listed = super::super::the_projects_listed(&data);
        let rebuilt = data.join(super::super::KNOWN_FILE).exists();
        let removed_back = super::super::is_a_project(&data, &removed);
        let share_kept = share.join("objects").is_dir();
        std::fs::remove_file(data.join(IDS_GIVEN_FILE)).unwrap();
        let by_share = id_of(&data, &kept);
        let _ = std::fs::remove_dir_all(&base);
        assert!(marked, "the first write of the list left no record that ids were given");
        assert!(read.as_ref().is_err_and(|why| why.contains("is missing") && why.contains("backup") && why.contains("The operator")), "a lost list was not refused: {read:?}");
        assert!(listed.as_ref().is_err_and(|why| why.contains("is missing")), "the Projects page was shown an empty list instead of the refusal: {listed:?}");
        assert!(!rebuilt, "a lost list was rebuilt");
        assert!(!removed_back, "a removed project came back when the list was lost");
        assert!(share_kept, "the share was touched");
        assert!(by_share.as_ref().is_err_and(|why| why.contains("held by an id")), "with the record gone too, a share held by id did not stop the rebuild: {by_share:?}");
    }

    #[test]
    fn an_unreadable_record_that_ids_were_given_still_stops_a_rebuild() {
        let (base, data) = a_home("marker-unreadable");
        let kept = a_board_line_in(&base.join("kept"), "{\"seq\":1}");
        a_session_started_in(&data, "s_kept", &kept, 1_000);
        id_of(&data, &kept).unwrap().expect("an id");
        std::fs::remove_file(data.join(IDS_GIVEN_FILE)).unwrap();
        std::fs::create_dir(data.join(IDS_GIVEN_FILE)).unwrap();
        std::fs::remove_file(data.join(super::super::KNOWN_FILE)).unwrap();
        let read = id_of(&data, &kept);
        let rebuilt = data.join(super::super::KNOWN_FILE).exists();
        let _ = std::fs::remove_dir_all(&base);
        assert!(read.as_ref().is_err_and(|why| why.contains("is missing") && why.contains("cannot be read")), "an unreadable record that ids were given let a lost list be rebuilt: {read:?}");
        assert!(!rebuilt, "a lost list was rebuilt");
    }

    #[test]
    fn an_id_list_found_without_its_record_is_marked_on_its_first_read() {
        let (base, data) = a_home("marker-on-read");
        let kept = a_board_line_in(&base.join("kept"), "{\"seq\":1}");
        let id = ProjectId::fresh().unwrap();
        std::fs::write(data.join(super::super::KNOWN_FILE), serde_json::json!({"projects": [{"id": id.id_text(), "folder": written_for(&kept), "status": "project", "folder_identity": folder_identity(&kept).unwrap()}]}).to_string()).unwrap();
        let before = data.join(IDS_GIVEN_FILE).exists();
        let read = id_of(&data, &kept);
        let after = data.join(IDS_GIVEN_FILE).is_file();
        std::fs::remove_file(data.join(super::super::KNOWN_FILE)).unwrap();
        let lost = id_of(&data, &kept);
        let _ = std::fs::remove_dir_all(&base);
        assert!(!before, "the control failed: the record was there before the read");
        assert_eq!(read, Ok(Some(id)));
        assert!(after, "an id list read without its record was not marked");
        assert!(lost.as_ref().is_err_and(|why| why.contains("is missing")), "the list, lost after a read, was rebuilt: {lost:?}");
    }

    #[test]
    fn a_rollback_says_the_list_is_in_a_newer_shape() {
        let (base, data) = a_home("rollback");
        let folder = a_folder_with_a_board(&base.join("work"));
        std::fs::write(data.join(super::super::KNOWN_FILE), serde_json::json!([written_for(&folder)]).to_string()).unwrap();
        let old_shape = a_newer_list_notice(&data);
        listed_as(&data, &folder).unwrap();
        let layout = crate::storage::Layout::at(&data);
        let said = crate::update::apply::rollback_data_notice(&layout, &crate::storage::stores::Roots::under_home(&layout));
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(old_shape, None, "the control failed: an old-shape list was called newer");
        assert!(said.contains("newer shape") && said.contains("compatible release"), "a rollback does not say the list of projects is newer: {said}");
    }

    fn a_made_project_with_a_record(base: &Path, data: &Path, name: &str) -> PathBuf {
        let work = base.join(name);
        std::fs::create_dir_all(&work).unwrap();
        let (root, _) = super::super::create_project(data, base, None, Some(work.to_str().unwrap()), super::super::Template::Plain).expect("made");
        let seal = super::super::Seal::of_data_root(data).unwrap();
        let asked = super::super::action_from_args("add", serde_json::json!({"title": "A goal"}).as_object().unwrap()).unwrap();
        super::super::append_record(&root, &seal, &super::super::Who::person("operator"), asked, 1_000).expect("recorded");
        root
    }

    fn copied(from: &Path, to: &Path) {
        std::fs::create_dir_all(to.join(crate::reporting::PROJECT_SUBDIR)).unwrap();
        for entry in std::fs::read_dir(from.join(crate::reporting::PROJECT_SUBDIR)).unwrap().flatten() {
            if entry.file_type().unwrap().is_file() {
                std::fs::copy(entry.path(), to.join(crate::reporting::PROJECT_SUBDIR).join(entry.file_name())).unwrap();
            }
        }
    }

    #[test]
    fn a_copied_board_neither_verifies_nor_makes_a_project() {
        let (base, data) = a_home("copied-board");
        let original = a_made_project_with_a_record(&base, &data, "original");
        let copy = base.join("copy");
        copied(&original, &copy);
        let copy = std::fs::canonicalize(&copy).unwrap();
        let seal = super::super::Seal::of_data_root(&data).unwrap();
        let control = super::super::read_log(&original, &seal).map(|read| read.records.len());
        let id_of_original = id_of(&data, &original).unwrap().expect("an id");
        let a_project = super::super::is_a_project(&data, &copy);
        let read = super::super::read_log(&copy, &seal).map(|read| read.records.len());
        let made = super::super::create_project(&data, &base, None, Some(copy.to_str().unwrap()), super::super::Template::Plain).map(|_| ());
        let seen = what_folder_is(&data, &copy, &seal);
        let named_by_its_original = copy_of(&data, &copy);
        listed_as(&data, &copy).expect("forced onto the list");
        let forced = super::super::read_log(&copy, &seal).map(|read| (read.records.len(), read.unreadable.len()));
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(control, Ok(2), "the control failed: the original's own board did not verify (its birth line and its one card)");
        assert!(!a_project, "a folder holding a copied board was taken for a project");
        assert!(read.as_ref().is_err_and(|why| why.contains("is a copy of the project at") && why.contains("takes nothing from the original")), "a copied board was read as a project's: {read:?}");
        assert!(made.as_ref().is_err_and(|why| why.contains("is a copy of the project at")), "New project adopted a copy of another project: {made:?}");
        assert_eq!(named_by_its_original, Ok(Some(id_of_original.clone())), "the page is not told whose copy it is");
        assert_eq!(seen, Ok(FolderIs::CopyOf { id: id_of_original, original: original.clone() }), "the copy was not said plainly to be one");
        assert_eq!(forced, Ok((0, 2)), "a board copied from another project verified under a different project's id");
    }

    #[test]
    fn a_moved_board_is_only_suggested_as_a_move_and_nothing_is_changed() {
        let (base, data) = a_home("moved-board");
        let original = a_made_project_with_a_record(&base, &data, "before");
        let id = id_of(&data, &original).unwrap().expect("an id");
        let moved = base.join("after");
        std::fs::rename(&original, &moved).unwrap();
        let moved = std::fs::canonicalize(&moved).unwrap();
        let list = data.join(super::super::KNOWN_FILE);
        let before = std::fs::read(&list).unwrap();
        let seal = super::super::Seal::of_data_root(&data).unwrap();
        let seen = what_folder_is(&data, &moved, &seal);
        let suggested = super::super::a_move_suggested(&data, &moved.join(crate::reporting::PROJECT_SUBDIR));
        let a_project = super::super::is_a_project(&data, &moved);
        let read = super::super::read_log(&moved, &seal).map(|_| ());
        let made = super::super::create_project(&data, &base, None, Some(moved.to_str().unwrap()), super::super::Template::Plain).map(|_| ());
        let after = std::fs::read(&list).unwrap();
        let still = folder_of(&data, &id);
        let _ = std::fs::remove_dir_all(&base);
        assert!(matches!(seen, Ok(FolderIs::Moved { id: ref held, .. }) if *held == id), "the moved board was not recognized as that project's: {seen:?}");
        assert!(suggested.as_deref().is_some_and(|said| said.contains("moving the folder back to") && said.contains("never does that by itself")), "the move was not suggested: {suggested:?}");
        assert!(!a_project, "a moved board made its folder a project without the move act");
        assert!(read.as_ref().is_err_and(|why| why.contains("moves the folder back to")), "a moved board was read before the move act: {read:?}");
        assert!(made.as_ref().is_err_and(|why| why.contains("moves the folder back to")), "New project took a moved project in fresh: {made:?}");
        assert_eq!(after, before, "looking at a moved board changed Resolute's list of projects");
        assert_eq!(still, Ok(Some(original)), "the project was re-pointed without the move act");
    }

    #[test]
    fn a_migration_finds_every_held_project_and_the_id_recorded_for_a_folder_gone_from_disk() {
        let (base, data) = a_home("recorded");
        let gone = a_made_project_with_a_record(&base, &data, "gone");
        let closed = a_made_project_with_a_record(&base, &data, "closed");
        let id = id_of(&data, &gone).unwrap().expect("an id");
        stands(&data, &closed, Status::Closed).unwrap();
        std::fs::remove_dir_all(&gone).unwrap();
        let live = id_of(&data, &gone);
        let recorded = id_recorded_for(&data, &gone);
        let held = every_project_held(&data).unwrap();
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(live, Ok(Some(id.clone())), "a folder gone from disk is still the project's record, since no other folder has taken its place");
        assert_eq!(recorded, Ok(Some(id)), "the id recorded for a folder gone from disk was not found for the migration");
        assert!(held.iter().any(|(_, folder, status)| *folder == gone && *status == Status::Project), "a project whose folder is gone is not listed for the migration: {held:?}");
        assert!(held.iter().any(|(_, folder, status)| *folder == closed && *status == Status::Closed), "a closed project is not listed for the migration: {held:?}");
    }

    #[test]
    fn a_folder_made_at_a_moved_projects_old_path_inherits_nothing() {
        let (base, data) = a_home("old-path");
        let original = a_made_project_with_a_record(&base, &data, "place");
        let id = id_of(&data, &original).unwrap().expect("an id");
        std::fs::rename(&original, base.join("elsewhere")).unwrap();
        std::fs::create_dir_all(original.join(crate::reporting::PROJECT_SUBDIR)).unwrap();
        std::fs::write(crate::reporting::project_file(&original), "[project]\nname = \"place\"\n").unwrap();
        let taken = id_of(&data, &original);
        let a_project = super::super::is_a_project(&data, &original);
        let nearest = nearest_held(&data, &original.join(crate::reporting::PROJECT_SUBDIR), None);
        let fresh = listed_as(&data, &original).expect("listed as new");
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(taken, Ok(None), "a folder made at a moved project's old path was given that project's id");
        assert!(!a_project, "a folder made at a moved project's old path is that project");
        assert_eq!(nearest, None, "a session in a folder at the old path found the moved project");
        assert_ne!(fresh, id, "making the new folder a project handed it the moved project's id");
    }

    #[test]
    fn with_the_operators_home_unknown_a_project_is_made_in_a_plain_folder_and_not_at_a_credential_folder() {
        let (base, data) = a_home("protected-root-unknown-home");
        let keys = base.join("keys").join(".ssh");
        let plain = base.join("plain");
        std::fs::create_dir_all(&keys).unwrap();
        std::fs::create_dir_all(&plain).unwrap();
        let (keys, plain) = (std::fs::canonicalize(&keys).unwrap(), std::fs::canonicalize(&plain).unwrap());
        let unknown = crate::sandbox::protected::the_operators_home_is_unknown_here();
        let grant_refused = crate::sandbox::protected::protected_place(&plain).is_some();
        let created = super::super::create_project(&data, &base, None, Some(&plain.display().to_string()), super::super::Template::Plain).map(|_| ());
        let created_there = super::super::create_project(&data, &base, None, Some(&keys.display().to_string()), super::super::Template::Plain).map(|_| ());
        let copied_there = made_new_from_copy(&data, &keys, "Keys").map(|_| ());
        drop(unknown);
        let _ = std::fs::remove_dir_all(&base);
        assert!(grant_refused, "the control failed: with the home unknown a grant of a plain folder was not refused, so the home is not unknown here");
        assert_eq!(created, Ok(()), "with the operator's home unknown no project can be made, even in a plain folder");
        assert!(created_there.as_ref().is_err_and(|why| why.contains("protected credential")), "with the operator's home unknown a project was made at a .ssh folder: {created_there:?}");
        assert!(copied_there.as_ref().is_err_and(|why| why.contains("protected credential")), "with the operator's home unknown a .ssh folder was made a new project from a copy: {copied_there:?}");
    }

    #[test]
    fn a_project_is_not_made_at_a_protected_place_by_create_or_copy_as_it_is_not_moved_there() {
        let (base, data) = a_home("protected-root");
        let keys = base.join("keys").join(".ssh");
        let plain = base.join("plain");
        std::fs::create_dir_all(&keys).unwrap();
        std::fs::create_dir_all(&plain).unwrap();
        let (keys, plain) = (std::fs::canonicalize(&keys).unwrap(), std::fs::canonicalize(&plain).unwrap());
        let old = a_made_project_with_a_record(&base, &data, "kept");
        let moved_there = moved(&data, &old, &keys, &none_open).map(|_| ());
        let created_there = super::super::create_project(&data, &base, None, Some(&keys.display().to_string()), super::super::Template::Plain).map(|_| ());
        let named_inside = super::super::create_project(&data, &keys, Some("work"), None, super::super::Template::Plain).map(|_| ());
        let copied_there = made_new_from_copy(&data, &keys, "Keys").map(|_| ());
        let left_inside = std::fs::read_dir(&keys).map(|entries| entries.count()).unwrap_or_default();
        let control = super::super::create_project(&data, &base, None, Some(&plain.display().to_string()), super::super::Template::Plain).map(|_| ());
        let _ = std::fs::remove_dir_all(&base);
        let protected = |said: &Result<(), String>| said.as_ref().is_err_and(|why| why.contains("protected credential"));
        assert!(protected(&moved_there), "the control failed: a project was moved into a .ssh folder, or for another reason: {moved_there:?}");
        assert!(protected(&created_there), "a project was made at a .ssh folder given by its path: {created_there:?}");
        assert!(protected(&named_inside), "a project was made by name inside a .ssh folder: {named_inside:?}");
        assert!(protected(&copied_there), "a .ssh folder was made a new project from a copy: {copied_there:?}");
        assert!(created_there.as_ref().is_err_and(|why| why.contains("A project is not made there. Nothing was made.")), "the refusal does not say nothing was made: {created_there:?}");
        assert_eq!(left_inside, 0, "a refused project left something in the protected folder");
        assert_eq!(control, Ok(()), "the control failed: a plain folder was not made a project");
    }

    #[test]
    fn a_copy_made_a_new_project_sets_its_records_aside_keeps_its_configuration_and_takes_nothing() {
        let (base, data) = a_home("new-from-copy");
        let original = a_made_project_with_a_record(&base, &data, "original");
        let records = original.join(crate::reporting::PROJECT_SUBDIR);
        for (file, body) in [("scoreboard.json", "{}"), ("metrics.jsonl", "{}\n"), ("handoff.md", "next"), ("config.toml", "max_turns = 3\n"), ("secrets.toml", "token = \"kept\"\n")] {
            std::fs::write(records.join(file), body).unwrap();
        }
        let original_id = id_of(&data, &original).unwrap().expect("an id");
        let copy = base.join("copy");
        copied(&original, &copy);
        let copy = std::fs::canonicalize(&copy).unwrap();
        let named_as_original = made_new_from_copy(&data, &copy, &super::super::the_project_name(&original));
        let made = made_new_from_copy(&data, &copy, "Fresh start");
        let again = made_new_from_copy(&data, &copy, "Another");
        let seal = super::super::Seal::of_data_root(&data).unwrap();
        let fresh = super::super::read_log(&copy, &seal).map(|read| (read.records.len(), read.unreadable.len()));
        let held = copy.join(crate::reporting::PROJECT_SUBDIR);
        let set_aside: Vec<bool> = SET_ASIDE_FROM_A_COPY.iter().map(|file| held.join("copied-board").join(file).is_file() && (*file == super::super::LOG_FILE || !held.join(file).exists())).collect();
        let kept = ["config.toml", "secrets.toml", "context.md", crate::reporting::project::MANIFEST_FILE].iter().all(|file| held.join(file).is_file());
        let name = super::super::the_project_name(&copy);
        let original_read = super::super::read_log(&original, &seal).map(|read| read.records.len());
        let original_kept = SET_ASIDE_FROM_A_COPY.iter().all(|file| records.join(file).is_file());
        let _ = std::fs::remove_dir_all(&base);
        assert!(named_as_original.as_ref().is_err_and(|why| why.contains("another name")), "the copy was made a project under the original's name: {named_as_original:?}");
        let made = made.expect("the copy was not made a new project");
        assert_ne!(made, original_id, "the copy took the original's id");
        assert!(again.as_ref().is_err_and(|why| why.contains("is a project already")), "{again:?}");
        assert_eq!(fresh, Ok((1, 0)), "the new project's board is not fresh: it should hold only its own birth line");
        assert_eq!(set_aside, vec![true; SET_ASIDE_FROM_A_COPY.len()], "the copy's board, scoreboard, metrics and handoff were not all moved into one record folder");
        assert!(kept, "the copy's configuration was not kept");
        assert_eq!(name, "fresh-start", "the new project still reads as the original's name");
        assert_eq!(original_read, Ok(2), "the original's board changed");
        assert!(original_kept, "something was taken from the original");
        assert!(A_COPY_KEEPS_ITS_SECRETS.contains("secrets.toml") && A_COPY_KEEPS_ITS_SECRETS.contains("the original"), "the page is not told the copy keeps the original's secrets");
    }

    #[test]
    fn a_mark_that_fails_during_an_act_is_told_to_whoever_acted_and_not_only_printed() {
        let (base, data) = a_home("mark-told");
        let original = a_made_project_with_a_record(&base, &data, "original");
        let copy = base.join("copy");
        copied(&original, &copy);
        let copy = std::fs::canonicalize(&copy).unwrap();
        std::fs::remove_file(data.join(IDS_GIVEN_FILE)).unwrap();
        let cannot_here = the_marks_cannot_be_written_here();
        let (made, told) = crate::output::with_what_the_act_told(|| made_new_from_copy(&data, &copy, "Fresh start"));
        drop(cannot_here);
        let marker = data.join(IDS_GIVEN_FILE).display().to_string();
        let _ = std::fs::remove_dir_all(&base);
        assert!(made.is_ok(), "the control failed: the copy was not made: {made:?}");
        assert!(told.iter().any(|said| said.contains(&marker) && said.contains("could not be written")), "a mark that failed during the act was not told to whoever acted: {told:?}");
    }

    #[test]
    fn a_mark_that_fails_after_the_list_is_written_is_a_notice_and_the_copy_is_still_a_listed_project() {
        let (base, data) = a_home("mark-after-write");
        let original = a_made_project_with_a_record(&base, &data, "original");
        let copy = base.join("copy");
        copied(&original, &copy);
        let copy = std::fs::canonicalize(&copy).unwrap();
        std::fs::remove_file(data.join(IDS_GIVEN_FILE)).unwrap();
        let cannot_here = the_marks_cannot_be_written_here();
        let made = made_new_from_copy(&data, &copy, "Fresh start");
        let listed = id_of(&data, &copy);
        let told = notes_from_giving_ids(&data);
        let marked_while_it_failed = data.join(IDS_GIVEN_FILE).exists();
        drop(cannot_here);
        let told_after = notes_from_giving_ids(&data);
        let marked_after = data.join(IDS_GIVEN_FILE).is_file();
        let marker = data.join(IDS_GIVEN_FILE).display().to_string();
        let _ = std::fs::remove_dir_all(&base);
        assert!(!marked_while_it_failed, "the control failed: the record that ids were given was written, so a failed mark is not measured");
        let made = made.unwrap_or_else(|why| panic!("the list was written and the copy listed, but a failed mark after it was reported as a failure: {why}"));
        assert_eq!(listed, Ok(Some(made)), "the copy is not listed as the project the reply named");
        assert!(told.as_ref().is_ok_and(|notes| notes.iter().any(|note| note.contains(&marker) && note.contains("could not be written") && note.contains("The operator"))), "the failed mark was not told to the operator as a notice: {told:?}");
        assert!(told_after.as_ref().is_ok_and(|notes| !notes.iter().any(|note| note.contains(&marker))) && marked_after, "once the data folder took writes again, the mark was not written or its notice stayed: {told_after:?}");
    }

    fn none_open(_: &Path) -> Vec<String> {
        Vec::new()
    }

    fn a_session_recorded_open_in(data: &Path, id: &str, folder: &Path) {
        let layout = crate::storage::Layout::at(data);
        let meta = layout.session_meta(id);
        std::fs::create_dir_all(meta.parent().unwrap()).unwrap();
        let state = crate::session::state::State::Running.as_str();
        std::fs::write(&meta, serde_json::json!({"session_id": id, "state": state, "project_path": folder.display().to_string(), "model_id": "m", "last_seq": 0, "log_version": 1}).to_string()).unwrap();
    }

    #[test]
    fn moving_a_closed_project_keeps_it_closed_and_its_old_path_inherits_nothing() {
        let (base, data) = a_home("move-closed");
        let old = a_made_project_with_a_record(&base, &data, "before");
        let id = id_of(&data, &old).unwrap().expect("an id");
        stands(&data, &old, Status::Closed).unwrap();
        std::fs::rename(&old, base.join("after")).unwrap();
        let new = std::fs::canonicalize(base.join("after")).unwrap();
        let moved = moved(&data, &old, &new, &none_open);
        let seal = super::super::Seal::of_data_root(&data).unwrap();
        let read = super::super::read_log(&new, &seal).map(|read| read.records.len());
        let closed = super::super::closed_projects(&data);
        std::fs::create_dir_all(old.join(crate::reporting::PROJECT_SUBDIR)).unwrap();
        let at_old = (id_of(&data, &old), super::super::is_a_project(&data, &old), a_retired_path(&data, &old), nearest_held(&data, &old, None));
        let fresh = listed_as(&data, &old).unwrap();
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(moved, Ok(Moved { project_id: id.clone(), from: old.clone(), to: new.clone() }), "the move was refused");
        assert_eq!(read, Ok(2), "the moved project's board does not verify at its new place");
        assert_eq!(closed, Ok(vec![new]), "a closed project was not closed after it moved");
        assert_eq!(at_old, (Ok(None), false, Ok(true), None), "a folder made at the moved project's old path inherited it");
        assert_ne!(fresh, id, "a project made at the old path took the moved project's id");
    }

    #[test]
    fn moving_a_removed_project_keeps_it_removed() {
        let (base, data) = a_home("move-removed");
        let old = a_made_project_with_a_record(&base, &data, "before");
        stands(&data, &old, Status::Removed).unwrap();
        std::fs::rename(&old, base.join("after")).unwrap();
        let new = std::fs::canonicalize(base.join("after")).unwrap();
        let moved = moved(&data, &old, &new, &none_open).map(|done| done.to);
        let removed = super::super::removed_projects(&data);
        let a_project = super::super::is_a_project(&data, &new);
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(moved, Ok(new.clone()), "a removed project's folder could not be moved");
        assert_eq!(removed, Ok(vec![new]), "a removed project came back by being moved");
        assert!(!a_project, "a removed project became a project again by being moved");
    }

    #[test]
    fn a_project_made_at_the_old_path_first_neither_stops_nor_takes_the_move() {
        let (base, data) = a_home("move-after-new");
        let old = a_made_project_with_a_record(&base, &data, "before");
        let id = id_of(&data, &old).unwrap().expect("an id");
        std::fs::rename(&old, base.join("after")).unwrap();
        let new = std::fs::canonicalize(base.join("after")).unwrap();
        let replacement = a_made_project_with_a_record(&base, &data, "before");
        let replacement_id = id_of(&data, &replacement).unwrap().expect("an id");
        let moved = moved(&data, &old, &new, &none_open).map(|done| done.project_id);
        let at_new = id_of(&data, &new);
        let at_old = id_of(&data, &replacement);
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(moved, Ok(id.clone()), "the move took the project made at the old path, or was refused");
        assert_eq!(at_new, Ok(Some(id)));
        assert_eq!(at_old, Ok(Some(replacement_id)), "the project made at the old path lost its id to the move");
    }

    #[test]
    fn a_project_with_no_card_moved_by_hand_leaves_nothing_at_its_old_path() {
        let (base, data) = a_home("no-card-moved");
        let work = base.join("before");
        std::fs::create_dir_all(&work).unwrap();
        let (old, _) = super::super::create_project(&data, &base, None, Some(work.to_str().unwrap()), super::super::Template::Plain).expect("made");
        let id = id_of(&data, &old).unwrap().expect("an id");
        std::fs::remove_file(super::super::log_file(&old)).unwrap();
        changed(&data, |list| {
            list.projects.iter_mut().for_each(|entry| entry.board_head = None);
            Ok(())
        })
        .unwrap();
        let headless = first_board_line(&old).is_none();
        std::fs::rename(&old, base.join("after")).unwrap();
        std::fs::create_dir_all(&old).unwrap();
        let taken = id_of(&data, &old);
        let a_project = super::super::is_a_project(&data, &old);
        let _ = std::fs::remove_dir_all(&base);
        assert!(headless, "the control failed: the project already had a board, so its first line decides, not its folder");
        assert_eq!(taken, Ok(None), "a folder made at the old path of a project with no card took its id {id}");
        assert!(!a_project, "a folder made at the old path of a project with no card is that project");
    }

    #[test]
    fn a_rewritten_board_neither_takes_a_project_from_its_folder_nor_lets_it_be_moved_onto_a_forgery() {
        let (base, data) = a_home("forged-move");
        let real = a_made_project_with_a_record(&base, &data, "real");
        let id = id_of(&data, &real).unwrap().expect("an id");
        let lure = base.join("lure");
        copied(&real, &lure);
        let lure = std::fs::canonicalize(&lure).unwrap();
        std::fs::write(super::super::log_file(&real), "{\"forged\":true}\n").unwrap();
        let still = id_of(&data, &real);
        let refused = moved(&data, &real, &lure, &none_open);
        std::fs::remove_file(super::super::log_file(&real)).unwrap();
        let board_gone = super::super::is_a_project(&data, &real);
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(still, Ok(Some(id)), "rewriting the board took the project away from its own folder");
        assert!(refused.as_ref().is_err_and(|why| why.contains("is still the project's folder") && why.contains("whatever its board says")), "a project still in its folder was moved onto a folder holding a copy of its board: {refused:?}");
        assert!(board_gone, "a project whose board was deleted is no longer a project in its own folder");
    }

    #[test]
    fn a_crash_between_the_checks_and_the_repoint_leaves_the_project_where_it_was() {
        let (base, data) = a_home("move-crash");
        let old = a_made_project_with_a_record(&base, &data, "before");
        let id = id_of(&data, &old).unwrap().expect("an id");
        std::fs::rename(&old, base.join("after")).unwrap();
        let new = std::fs::canonicalize(base.join("after")).unwrap();
        let list = data.join(super::super::KNOWN_FILE);
        let before = std::fs::read(&list).unwrap();
        BEFORE_THE_REPOINT.with(|hook| *hook.borrow_mut() = Some(Box::new(|| Err("the power failed".to_string()))));
        let cut = moved(&data, &old, &new, &none_open);
        BEFORE_THE_REPOINT.with(|hook| *hook.borrow_mut() = None);
        let after_cut = std::fs::read(&list).unwrap();
        let where_after_cut = folder_of(&data, &id);
        let again = moved(&data, &old, &new, &none_open).map(|done| done.to);
        let where_after = folder_of(&data, &id);
        let _ = std::fs::remove_dir_all(&base);
        assert!(cut.is_err(), "the planted crash did not stop the move");
        assert_eq!(after_cut, before, "a move cut short before its one write changed the list");
        assert_eq!(where_after_cut, Ok(Some(old)), "a move cut short left the project half moved");
        assert_eq!(again, Ok(new.clone()), "the move acted again after a cut was refused");
        assert_eq!(where_after, Ok(Some(new)));
    }

    #[test]
    fn a_move_is_refused_with_nothing_changed_for_every_check_the_design_names() {
        let (base, data) = a_home("move-checks");
        let old = a_made_project_with_a_record(&base, &data, "before");
        let other = a_made_project_with_a_record(&base, &data, "other");
        let list = data.join(super::super::KNOWN_FILE);
        let still_there = moved(&data, &old, &other, &none_open);
        std::fs::rename(&old, base.join("after")).unwrap();
        let new = std::fs::canonicalize(base.join("after")).unwrap();
        std::os::unix::fs::symlink(&new, base.join("link")).unwrap();
        let empty = base.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let someone_else = base.join("someone-else");
        copied(&other, &someone_else);
        let before = std::fs::read(&list).unwrap();
        let refused: Vec<(&str, Result<Moved, String>)> = vec![
            ("relative", moved(&data, Path::new("before"), &new, &none_open)),
            ("a link", moved(&data, &old, &base.join("link"), &none_open)),
            ("dot dot", moved(&data, &old, &base.join("empty/../after"), &none_open)),
            ("no board", moved(&data, &old, &empty, &none_open)),
            ("another project's board", moved(&data, &old, &someone_else, &none_open)),
            ("already a project", moved(&data, &old, &other, &none_open)),
            ("the data root", moved(&data, &old, &data, &none_open)),
            ("not a project", moved(&data, &empty, &new, &none_open)),
            ("open in the daemon", moved(&data, &old, &new, &|root: &Path| if root == new { vec!["s_daemon".to_string()] } else { Vec::new() })),
        ];
        a_session_recorded_open_in(&data, "s_on_disk", &old);
        let on_disk = moved(&data, &old, &new, &none_open);
        let after = std::fs::read(&list).unwrap();
        std::fs::remove_dir_all(crate::storage::Layout::at(&data).sessions()).unwrap();
        let control = moved(&data, &old, &PathBuf::from(format!("{}/", new.display())), &none_open).map(|done| done.to);
        let _ = std::fs::remove_dir_all(&base);
        assert!(still_there.as_ref().is_err_and(|why| why.contains("is still the project's folder")), "a project still in place was moved: {still_there:?}");
        for (what, said) in &refused {
            assert!(said.as_ref().is_err_and(|why| why.contains("Nothing was moved")), "a move to {what} was not refused with nothing changed: {said:?}");
        }
        assert!(on_disk.as_ref().is_err_and(|why| why.contains("s_on_disk") && why.contains("resolute kill")), "a session recorded open on disk did not stop the move: {on_disk:?}");
        assert_eq!(after, before, "a refused move changed the list");
        assert_eq!(control, Ok(new), "the control failed: with every check passing the project did not move");
    }

    #[test]
    fn removing_by_id_takes_the_user_password_and_with_none_or_a_wrong_one_removes_nothing() {
        let (base, data) = a_home("removal-by-id-password");
        let folder = a_made_project_with_a_record(&base, &data, "project");
        let id = id_of(&data, &folder).unwrap().expect("a held id");
        std::fs::rename(&folder, base.join("the-original")).unwrap();
        std::fs::create_dir(&folder).unwrap();
        crate::daemon::credentials::set_the_password(&data, THE_PASSWORD).unwrap();
        let share = data.join("shares").join(id.id_text());
        std::fs::create_dir_all(share.join("objects")).unwrap();
        std::fs::write(share.join("objects").join("held"), "a copy of the project's files").unwrap();
        let droppable = droppable_by_id(&data, &id);
        let with_none = dropped_by_id(&data, &id, "");
        let with_a_wrong_one = dropped_by_id(&data, &id, "not the user password");
        let kept = (droppable_by_id(&data, &id).is_ok(), share.join("objects").join("held").exists());
        let with_it = dropped_by_id(&data, &id, THE_PASSWORD);
        let after = droppable_by_id(&data, &id);
        let _ = std::fs::remove_dir_all(&base);
        assert!(droppable.is_ok(), "control: the entry whose folder is not its own cannot be removed by its id at all: {droppable:?}");
        assert!(with_none.as_ref().is_err_and(|why| why.contains("needs the user password") && why.contains("Nothing was removed") && why.contains("own terminal")), "a project was removed by its id with no user password: {with_none:?}");
        assert!(with_a_wrong_one.as_ref().is_err_and(|why| why.contains("password entered for it was refused") && why.contains("Nothing was removed")), "a project was removed by its id with a wrong user password: {with_a_wrong_one:?}");
        assert_eq!(kept, (true, true), "a refused removal by id dropped the entry or deleted its share");
        assert!(with_it.as_ref().is_ok_and(|(_, share_deleted)| *share_deleted), "control: the user password did not remove the project by its id: {with_it:?}");
        assert!(after.is_err_and(|why| why.contains("lists no project")), "the entry is still listed after its removal by id");
    }

    #[test]
    fn a_new_project_over_a_close_landing_while_it_ran_is_refused_inside_the_lock() {
        let (base, data) = a_home("new-project-closed-meanwhile");
        let folder = a_folder_with_a_board(&base.join("project"));
        let id = listed_as(&data, &folder).expect("listed");
        stands(&data, &folder, Status::Removed).unwrap();
        let (flipped_data, flipped_id) = (data.clone(), id.clone());
        BEFORE_THE_LISTING.with(|hook| *hook.borrow_mut() = Some(Box::new(move || {
            changed(&flipped_data, |list| {
                list.projects.iter_mut().filter(|entry| entry.id == flipped_id).for_each(|entry| entry.status = Status::Closed);
                Ok(())
            })
            .unwrap();
        })));
        let refused = listed_as(&data, &folder);
        BEFORE_THE_LISTING.with(|hook| *hook.borrow_mut() = None);
        let after = project_held_at(&data, &folder).map(|held| held.map(|(_, status)| status));
        let _ = std::fs::remove_dir_all(&base);
        assert!(refused.as_ref().is_err_and(|why| why.contains("is a closed project, and New project does not open it again")), "New project went ahead over a close that landed while it ran: {refused:?}");
        assert_eq!(after, Ok(Some(Status::Closed)), "the refused New project changed the closed project");
    }

    #[test]
    fn a_removal_by_id_of_an_entry_removed_while_it_ran_is_refused() {
        let (base, data) = a_home("removal-by-id-removed-meanwhile");
        let folder = a_made_project_with_a_record(&base, &data, "project");
        let id = id_of(&data, &folder).unwrap().expect("a held id");
        std::fs::rename(&folder, base.join("the-original")).unwrap();
        std::fs::create_dir(&folder).unwrap();
        crate::daemon::credentials::set_the_password(&data, THE_PASSWORD).unwrap();
        let (flipped_data, flipped_id) = (data.clone(), id.clone());
        BEFORE_THE_REMOVAL.with(|hook| *hook.borrow_mut() = Some(Box::new(move || {
            changed(&flipped_data, |list| {
                list.projects.iter_mut().filter(|entry| entry.id == flipped_id).for_each(|entry| entry.status = Status::Removed);
                Ok(())
            })
            .unwrap();
        })));
        let refused = dropped_by_id(&data, &id, THE_PASSWORD);
        BEFORE_THE_REMOVAL.with(|hook| *hook.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&base);
        assert!(refused.as_ref().is_err_and(|why| why.contains("lists no project with the id")), "a removal by id went ahead over a remove that landed while it ran: {refused:?}");
    }

    #[test]
    fn a_removal_by_id_refused_in_the_lock_leaves_the_coordinator_recorded() {
        let (base, data) = a_home("removal-by-id-decided-first");
        let folder = a_made_project_with_a_record(&base, &data, "project");
        let id = id_of(&data, &folder).unwrap().expect("a held id");
        super::super::set_coordinator(&data, &folder, "s_current").unwrap();
        let original = base.join("the-original");
        std::fs::rename(&folder, &original).unwrap();
        std::fs::create_dir(&folder).unwrap();
        crate::daemon::credentials::set_the_password(&data, THE_PASSWORD).unwrap();
        let file = data.join(super::super::COORDINATORS_FILE);
        let recorded_before = std::fs::read_to_string(&file).unwrap_or_default().contains("s_current");
        let (from, to) = (original.clone(), folder.clone());
        BEFORE_THE_REMOVAL.with(|hook| *hook.borrow_mut() = Some(Box::new(move || copied(&from, &to))));
        let refused = dropped_by_id(&data, &id, THE_PASSWORD);
        BEFORE_THE_REMOVAL.with(|hook| *hook.borrow_mut() = None);
        let recorded_after = std::fs::read_to_string(&file).unwrap_or_default().contains("s_current");
        std::fs::remove_dir_all(&folder).unwrap();
        std::fs::create_dir(&folder).unwrap();
        let control = dropped_by_id(&data, &id, THE_PASSWORD);
        let cleared = !std::fs::read_to_string(&file).unwrap_or_default().contains("s_current");
        let _ = std::fs::remove_dir_all(&base);
        assert!(recorded_before, "the control failed: no coordinator was recorded for the project");
        assert!(refused.as_ref().is_err_and(|why| why.contains("held for the operator")), "the folder made held while the removal ran did not stop it: {refused:?}");
        assert!(recorded_after, "a removal by id that was refused in the list's lock had already cleared the coordinator");
        assert!(control.is_ok() && cleared, "control: with nothing changing meanwhile the removal by id did not remove the project and clear its coordinator: {control:?}");
    }

    #[test]
    fn refusing_removal_by_id_preserves_the_live_coordinator_bytes() {
        let (base, data) = a_home("coordinator-refused-removal");
        let folder = a_made_project_with_a_record(&base, &data, "project");
        let id = id_of(&data, &folder).unwrap().expect("a held id");
        super::super::set_coordinator(&data, &folder, "s_current").unwrap();
        let recorded = super::super::the_coordinator_recorded(&data, &folder).unwrap();
        let file = data.join(super::super::COORDINATORS_FILE);
        let before = std::fs::read(&file).unwrap();
        let refused = dropped_by_id(&data, &id, "");
        let after = std::fs::read(&file).unwrap();
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(recorded.as_deref(), Some("s_current"), "the control recorded no coordinator");
        assert!(refused.as_ref().is_err_and(|why| why.contains("still this project's own folder") && why.contains("Nothing was changed")), "{refused:?}");
        assert_eq!(after, before, "a refused removal cleared the live coordinator");
    }

    #[test]
    fn an_unreadable_list_is_left_as_it_is_and_says_who_fixes_it() {
        let (base, data) = a_home("unreadable");
        let folder = a_folder_with_a_board(&base.join("folder"));
        std::fs::write(data.join(super::super::KNOWN_FILE), "{\"projects\": 3}").unwrap();
        let read = id_of(&data, &folder);
        let given = listed_as(&data, &folder);
        let kept = std::fs::read_to_string(data.join(super::super::KNOWN_FILE)).unwrap();
        let _ = std::fs::remove_dir_all(&base);
        assert!(read.as_ref().is_err_and(|why| why.contains("The operator")), "{read:?}");
        assert!(given.is_err(), "an id was given over an unreadable list");
        assert_eq!(kept, "{\"projects\": 3}", "an unreadable list was written over");
    }
}

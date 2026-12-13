use std::path::{Path, PathBuf};

use super::confine::{self, Refusal};

pub const EXTENSION: &str = "md";
pub const UNTITLED: &str = "untitled";
pub const EXCERPT_WINDOW: usize = 60;

#[derive(Debug)]
pub enum Error {
    Io(String),
    Refused { refusal: Refusal, message: String },
    NotFound { folder: String, title: String },
    FolderNotEmpty { folder: String, notes: usize, others: usize },
    Exists { folder: String, title: String },
    StoredAs { folder: String, typed: String, held: String },
    ChangedSince { folder: String, title: String },
    ChangedBeforeDelete { folder: String, title: String },
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(err) => write!(f, "notes: {err}"),
            Error::Refused { message, .. } => f.write_str(message),
            Error::NotFound { folder, title } => {
                write!(f, "No note called `{title}` in {}.", place(folder))
            }
            Error::FolderNotEmpty { folder, notes, others } => write!(
                f,
                "The folder `{folder}` still holds {}. Move or delete {} first.",
                match (notes, others) {
                    (0, n) => format!("{n} file(s) or folder(s) that are not notes"),
                    (n, 0) => format!("{n} note(s)"),
                    (n, m) => format!("{n} note(s) and {m} other file(s) or folder(s)"),
                },
                if notes + others == 1 { "it" } else { "them" }
            ),
            Error::Exists { folder, title } => write!(
                f,
                "A note called `{title}` already exists in {}.",
                place(folder)
            ),
            Error::StoredAs { folder, typed, held } => write!(
                f,
                "`{typed}` is stored as `{held}`, because a file name cannot hold every character \
                 a title can, and a note called `{held}` already exists in {}. Choose another title.",
                place(folder)
            ),
            Error::ChangedSince { folder, title } => write!(
                f,
                "`{title}` in {} changed after it was opened here, so saving would \
                 replace what was saved in between. Nothing was saved. Open it again to \
                 see the other change, then make yours.",
                place(folder)
            ),
            Error::ChangedBeforeDelete { folder, title } => write!(
                f,
                "`{title}` in {} changed after it was opened here, so deleting it would \
                 throw away what was saved in between without you seeing it. Nothing was \
                 deleted. Open it again to see the other change.",
                place(folder)
            ),
        }
    }
}

impl std::error::Error for Error {}

fn place(folder: &str) -> String {
    if folder.is_empty() {
        "the notes directory".to_string()
    } else {
        format!("`{folder}`")
    }
}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Error {
        Error::Io(err.to_string())
    }
}

fn refused(refusal: Refusal, subject: &str) -> Error {
    Error::Refused {
        refusal,
        message: refusal.message(subject),
    }
}

pub fn file_name_for(title: &str) -> String {
    let cleaned = confine::sanitize_segment(title);
    let stem = if cleaned.is_empty() {
        UNTITLED.to_string()
    } else {
        cleaned
    };
    format!("{stem}.{EXTENSION}")
}

pub fn title_from_file_name(name: &str) -> String {
    name.strip_suffix(&format!(".{EXTENSION}"))
        .unwrap_or(name)
        .to_string()
}

pub fn folder_segments(raw: &str) -> Vec<String> {
    raw.split(['/', '\\'])
        .map(confine::sanitize_segment)
        .filter(|part| !part.is_empty())
        .collect()
}

pub fn folder_path(raw: &str) -> String {
    folder_segments(raw).join("/")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub title: String,
    pub folder: String,
    pub path: PathBuf,
    pub modified: i64,
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub note: Note,
    pub excerpt: String,
}

fn could_not_read(path: &Path, err: std::io::Error) -> Error {
    Error::Io(format!("{} could not be read ({err})", path.display()))
}

fn everything_else_under(dir: &std::path::Path) -> Result<usize, Error> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(could_not_read(dir, err)),
    };
    let mut count = 0;
    for entry in entries {
        let path = entry.map_err(|err| could_not_read(dir, err))?.path();
        let is_dir = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta.is_dir(),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(could_not_read(&path, err)),
        };
        if is_dir || named_with_a_dot(&path) || path.extension().is_none_or(|extension| extension != "md") {
            count += 1;
        }
    }
    Ok(count)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Recent,
    Name,
    Folder,
}

pub struct Notes {
    root: PathBuf,
    directory: std::fs::File,
    policy: super::perms::Policy,
}

impl Notes {
    pub fn at(root: impl Into<PathBuf>) -> Result<Notes, Error> {
        Notes::at_under(root, super::perms::Policy::configured_for_operator())
    }

    pub fn at_under(root: impl Into<PathBuf>, policy: super::perms::Policy) -> Result<Notes, Error> {
        let root = root.into();
        let disk_root = std::path::absolute(&root).map_err(|error| Error::Io(format!("The notes path cannot be resolved: {error}. The operator must restore the working directory and retry.")))?;
        let _reserve = crate::sandbox::disk::reserve_write(&disk_root, 0, None)?;
        std::fs::create_dir_all(&root)?;
        super::tree::tighten_dir(&root)?;
        let directory = open_directory(&root)?;
        Ok(Notes { root, directory, policy })
    }

    fn held_root(&self) -> PathBuf {
        held_directory(&self.directory)
    }

    fn hold_path(&self, path: &Path, make: bool) -> Result<HeldPath, Error> {
        let relative = path.strip_prefix(&self.root).map_err(|_| refused(Refusal::Escapes, "note path"))?;
        let mut directory = self.directory.try_clone()?;
        let mut logical = self.root.clone();
        let mut parts = relative.components().peekable();
        while let Some(part) = parts.next() {
            let std::path::Component::Normal(name) = part else {
                return Err(refused(Refusal::Traversal, "note path"));
            };
            let child = held_directory(&directory).join(name);
            if parts.peek().is_none() {
                return Ok(HeldPath { directory, path: child });
            }
            if make {
                let parent = held_directory(&directory);
                let _reserve = crate::sandbox::disk::reserve_write(&parent, 0, None)
                    .map_err(|error| logical_error(error.into(), &parent, &logical))?;
                match std::fs::create_dir(&child) {
                    Ok(()) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(err) => return Err(err.into()),
                }
            }
            directory = open_directory(&child)?;
            logical.push(name);
            super::tree::tighten_dir(&held_directory(&directory))?;
        }
        Err(refused(Refusal::Empty, "note path"))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn resolve(&self, folder: &str, title: &str) -> Result<PathBuf, Error> {
        let mut relative = self.located(folder);
        if !relative.is_empty() {
            relative.push('/');
        }
        let exact = format!("{title}.{EXTENSION}");
        let on_disk = confine::check_segment(&exact).is_ok()
            && std::fs::symlink_metadata(self.held_root().join(&relative).join(&exact))
                .is_ok_and(|meta| meta.is_file());
        relative.push_str(&if on_disk { exact } else { file_name_for(title) });
        confine::resolve(&self.held_root(), &relative).map_err(|r| refused(r, "note title"))?;
        Ok(self.root.join(relative))
    }

    fn located(&self, folder: &str) -> String {
        let mut at = self.held_root();
        let mut parts: Vec<String> = Vec::new();
        for raw in folder.split(['/', '\\']) {
            let on_disk = confine::check_segment(raw).is_ok()
                && std::fs::symlink_metadata(at.join(raw)).is_ok_and(|meta| meta.is_dir());
            let part = if on_disk { raw.to_string() } else { confine::sanitize_segment(raw) };
            if part.is_empty() {
                continue;
            }
            at.push(&part);
            parts.push(part);
        }
        parts.join("/")
    }

    pub fn folder_dir(&self, folder: &str) -> Result<PathBuf, Error> {
        let relative = self.located(folder);
        if relative.is_empty() {
            return Ok(self.root.clone());
        }
        confine::resolve(&self.held_root(), &relative).map_err(|r| refused(r, "folder name"))?;
        Ok(self.root.join(relative))
    }

    pub fn create_folder(&self, folder: &str) -> Result<String, Error> {
        let named = folder_path(folder);
        if named.is_empty() {
            return Err(refused(Refusal::Empty, "folder name"));
        }
        let dir = self.folder_dir(&named)?;
        let held = self.hold_path(&dir.join("entry"), true)?;
        super::tree::tighten_dir(&held_directory(&held.directory))?;
        Ok(named)
    }

    pub fn delete_folder(&self, folder: &str) -> Result<(), Error> {
        let named = self.located(folder);
        if named.is_empty() {
            return Err(refused(Refusal::Empty, "folder name"));
        }
        let dir = self.folder_dir(&named)?;
        let _held = self.hold();
        let holds = self
            .list_with_mode(Sort::Name, false)?
            .into_iter()
            .filter(|note| note.folder == named || note.folder.starts_with(&format!("{named}/")))
            .count();
        let held = self.hold_path(&dir, false)?;
        let directory = open_directory(&held.path)?;
        let others = everything_else_under(&held_directory(&directory))?;
        if holds > 0 || others > 0 {
            return Err(Error::FolderNotEmpty {
                folder: named,
                notes: holds,
                others,
            });
        }
        std::fs::remove_dir(&held.path)?;
        Ok(())
    }

    pub fn folders(&self) -> Result<Vec<String>, Error> {
        let mut out = Vec::new();
        let root = self.held_root();
        walk_dirs(&root, &root, &mut out).map_err(|error| logical_error(error, &root, &self.root))?;
        out.sort();
        Ok(out)
    }

    pub fn list(&self, sort: Sort) -> Result<Vec<Note>, Error> {
        self.list_with_mode(sort, true)
    }

    fn list_with_mode(&self, sort: Sort, partial: bool) -> Result<Vec<Note>, Error> {
        let mut out = Vec::new();
        let root = self.held_root();
        let mut unread = Vec::new();
        walk_notes(&root, &root, &mut out, &mut unread, partial).map_err(|error| logical_error(error, &root, &self.root))?;
        for error in unread { crate::output::tell_whoever_acted(&format!("warning: {}; the notes list contains only entries that could be read.", logical_error(error, &root, &self.root))); }
        for note in &mut out {
            if let Ok(relative) = note.path.strip_prefix(&root) {
                note.path = self.root.join(relative);
            }
        }
        match sort {
            Sort::Recent => out.sort_by(|a, b| {
                b.modified
                    .cmp(&a.modified)
                    .then_with(|| a.title.cmp(&b.title))
            }),
            Sort::Name => {
                out.sort_by(|a, b| a.title.cmp(&b.title).then_with(|| a.folder.cmp(&b.folder)))
            }
            Sort::Folder => {
                out.sort_by(|a, b| a.folder.cmp(&b.folder).then_with(|| a.title.cmp(&b.title)))
            }
        }
        Ok(out)
    }

    pub fn read(&self, folder: &str, title: &str) -> Result<String, Error> {
        let path = self.resolve(folder, title)?;
        let held = self.hold_path(&path, false)?;
        read_note(&held.path).map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => Error::NotFound {
                folder: folder_path(folder),
                title: title.to_string(),
            },
            _ => could_not_read(&path, err),
        })
    }

    pub fn save(
        &self,
        folder: &str,
        title: &str,
        body: &str,
        opened_at: &str,
    ) -> Result<Note, Error> {
        let path = self.resolve(folder, title)?;
        let held = self.hold_path(&path, false)?;
        let _held = self.hold();
        let now = read_note(&held.path)?;
        if version_of(&now) != opened_at {
            return Err(Error::ChangedSince {
                folder: folder_path(folder),
                title: title.to_string(),
            });
        }
        self.write_note_held(&path, &held, body)
    }

    fn hold(&self) -> std::sync::MutexGuard<'static, ()> {
        static ONE_WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());
        ONE_WRITER.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[cfg(test)]
    fn write_note(&self, path: &Path, body: &str) -> Result<Note, Error> {
        let held = self.hold_path(path, true)?;
        self.write_note_held(path, &held, body)
    }

    fn write_note_held(&self, path: &Path, held: &HeldPath, body: &str) -> Result<Note, Error> {
        let parent = held_directory(&held.directory);
        let _reserve = crate::sandbox::disk::reserve_write(&parent, body.len() as u64, None)
            .map_err(|error| logical_error(error.into(), &parent, path.parent().unwrap_or(&self.root)))?;
        super::atomic::write_replace(
            &held.path,
            body.as_bytes(),
            self.policy,
            super::perms::Class::Data,
        )?;
        self.describe(path, &held.path)
    }

    pub fn create(&self, folder: &str, title: &str, body: &str) -> Result<Note, Error> {
        let path = self.resolve(folder, title)?;
        let held = self.hold_path(&path, true)?;
        let _held = self.hold();
        if held.path.try_exists().map_err(|err| could_not_read(&path, err))? {
            let held_as = title_from_file_name(&path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
            if held_as != title {
                return Err(Error::StoredAs {
                    folder: folder_path(folder),
                    typed: title.to_string(),
                    held: held_as,
                });
            }
            return Err(Error::Exists {
                folder: folder_path(folder),
                title: held_as,
            });
        }
        self.write_note_held(&path, &held, body)
    }

    pub fn relocate(
        &self,
        from_folder: &str,
        from_title: &str,
        to_folder: &str,
        to_title: &str,
    ) -> Result<Note, Error> {
        let source = self.resolve(from_folder, from_title)?;
        let target = self.resolve(to_folder, to_title)?;
        let from = self.hold_path(&source, false)?;
        let to = self.hold_path(&target, true)?;
        let _held = self.hold();
        if source == target {
            return self.describe(&source, &from.path);
        }
        if to.path.try_exists().map_err(|err| could_not_read(&target, err))? {
            return Err(Error::Exists {
                folder: folder_path(to_folder),
                title: to_title.to_string(),
            });
        }
        if !from.path.try_exists().map_err(|err| could_not_read(&source, err))? {
            return Err(Error::NotFound {
                folder: folder_path(from_folder),
                title: from_title.to_string(),
            });
        }
        std::fs::rename(&from.path, &to.path)?;
        self.describe(&target, &to.path)
    }

    pub fn delete_note(&self, folder: &str, title: &str, seen: Option<&str>) -> Result<(), Error> {
        let path = self.resolve(folder, title)?;
        let held = self.hold_path(&path, false)?;
        let _held = self.hold();
        if let Some(seen) = seen
            && version_of(&read_note(&held.path)?) != seen
        {
            return Err(Error::ChangedBeforeDelete {
                folder: folder_path(folder),
                title: title.to_string(),
            });
        }
        std::fs::remove_file(&held.path).map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => Error::NotFound {
                folder: folder_path(folder),
                title: title.to_string(),
            },
            _ => Error::Io(err.to_string()),
        })
    }

    pub fn search(&self, needle: &str) -> Result<Vec<Hit>, Error> {
        let trimmed = needle.trim().to_lowercase();
        let notes = self.list(Sort::Recent)?;
        if trimmed.is_empty() {
            return Ok(notes
                .into_iter()
                .map(|note| Hit {
                    excerpt: String::new(),
                    note,
                })
                .collect());
        }
        let mut hits = Vec::new();
        for note in notes {
            let folded = |text: &str| {
                use unicode_normalization::UnicodeNormalization;
                text.nfc().collect::<String>().to_lowercase()
            };
            let wanted = folded(&trimmed);
            let in_title = folded(&note.title).contains(&wanted);
            let in_folder = folded(&note.folder).contains(&wanted);
            let body = match self.read(&note.folder, &note.title) {
                Ok(body) => body,
                Err(err) => {
                    hits.push(Hit {
                        excerpt: format!("{} - its text was not searched", err),
                        note,
                    });
                    continue;
                }
            };
            let at = find_ignoring_case(&body, &trimmed).or_else(|| {
                use unicode_normalization::UnicodeNormalization;
                let decomposed: String = trimmed.nfd().collect();
                let composed: String = trimmed.nfc().collect();
                find_ignoring_case(&body, &decomposed).or_else(|| find_ignoring_case(&body, &composed))
            });
            if !in_title && !in_folder && at.is_none() {
                continue;
            }
            let excerpt = match at {
                Some((at, len)) => window(&body, at, len),
                None => window(&body, 0, 0),
            };
            hits.push(Hit { note, excerpt });
        }
        Ok(hits)
    }

    pub fn counts_by_folder(&self) -> Result<Vec<(String, usize)>, Error> {
        let mut counts: std::collections::BTreeMap<String, usize> =
            std::collections::BTreeMap::new();
        for folder in self.folders()? {
            counts.entry(folder).or_insert(0);
        }
        counts.entry(String::new()).or_insert(0);
        for note in self.list(Sort::Name)? {
            *counts.entry(note.folder).or_insert(0) += 1;
        }
        Ok(counts.into_iter().collect())
    }

    fn describe(&self, path: &Path, held: &Path) -> Result<Note, Error> {
        let meta = open_note(held)?.metadata()?;
        let relative = path.strip_prefix(&self.root).unwrap_or(path);
        let folder = relative
            .parent()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        Ok(Note {
            title: title_from_file_name(
                &relative
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default(),
            ),
            folder,
            path: path.to_path_buf(),
            modified: modified_secs(&meta),
            bytes: meta.len(),
        })
    }
}

struct HeldPath {
    directory: std::fs::File,
    path: PathBuf,
}

fn held_directory(directory: &std::fs::File) -> PathBuf {
    use std::os::fd::AsRawFd;
    PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), directory.as_raw_fd()))
}

fn open_directory(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(path)
}

fn open_note(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new().read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "A note must be a regular file."));
    }
    Ok(file)
}

fn read_note(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut body = String::new();
    open_note(path)?.read_to_string(&mut body)?;
    Ok(body)
}

fn find_ignoring_case(body: &str, lowered_needle: &str) -> Option<(usize, usize)> {
    let mut lowered = String::with_capacity(body.len());
    let mut origin = Vec::with_capacity(body.len() + 1);
    for (at, c) in body.char_indices() {
        for low in c.to_lowercase() {
            for _ in 0..low.len_utf8() {
                origin.push(at);
            }
            lowered.push(low);
        }
    }
    origin.push(body.len());
    let found = lowered.find(lowered_needle)?;
    let start = origin[found];
    let end = origin
        .get(found + lowered_needle.len())
        .copied()
        .unwrap_or(body.len())
        .max(start);
    Some((start, end - start))
}

fn window(body: &str, at: usize, len: usize) -> String {
    if body.is_empty() {
        return String::new();
    }
    let start = floor_boundary(body, at.saturating_sub(EXCERPT_WINDOW));
    let end = ceil_boundary(body, (at + len + EXCERPT_WINDOW).min(body.len()));
    let mut out = String::new();
    if start > 0 {
        out.push_str("...");
    }
    out.push_str(body[start..end].trim());
    if end < body.len() {
        out.push_str("...");
    }
    out.replace('\n', " ")
}

fn floor_boundary(text: &str, mut at: usize) -> usize {
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

fn ceil_boundary(text: &str, mut at: usize) -> usize {
    while at < text.len() && !text.is_char_boundary(at) {
        at += 1;
    }
    at
}

fn modified_secs(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn logical_error(error: Error, held: &Path, logical: &Path) -> Error {
    match error {
        Error::Io(text) => Error::Io(text.replace(held.to_string_lossy().as_ref(), logical.to_string_lossy().as_ref())),
        error => error,
    }
}

fn walk_dirs(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<(), Error> {
    for entry in std::fs::read_dir(dir).map_err(|err| could_not_read(dir, err))? {
        let path = entry.map_err(|err| could_not_read(dir, err))?.path();
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(could_not_read(&path, err)),
        };
        if meta.file_type().is_symlink() || !meta.is_dir() || named_with_a_dot(&path) {
            continue;
        }
        if let Ok(relative) = path.strip_prefix(root) {
            out.push(relative.to_string_lossy().replace('\\', "/"));
        }
        let directory = open_directory(&path).map_err(|err| could_not_read(&path, err))?;
        let held = held_directory(&directory);
        let mut children = Vec::new();
        walk_dirs(&held, &held, &mut children).map_err(|error| logical_error(error, &held, &path))?;
        if let Ok(relative) = path.strip_prefix(root) {
            out.extend(children.into_iter().map(|child| format!("{}/{child}", relative.to_string_lossy())));
        }
    }
    Ok(())
}

fn named_with_a_dot(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name.to_string_lossy().starts_with('.'))
}

pub fn version_of(body: &str) -> String {
    crate::events::log::sha256_hex(body.as_bytes())
}

fn walk_notes(root: &Path, dir: &Path, out: &mut Vec<Note>, unread: &mut Vec<Error>, partial: bool) -> Result<(), Error> {
    for entry in std::fs::read_dir(dir).map_err(|err| could_not_read(dir, err))? {
        let path = match entry {
            Ok(entry) => entry.path(),
            Err(why) if partial => { unread.push(could_not_read(dir, why)); continue; }
            Err(why) => return Err(could_not_read(dir, why)),
        };
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) if partial => { unread.push(could_not_read(&path, err)); continue; }
            Err(err) => return Err(could_not_read(&path, err)),
        };
        if meta.file_type().is_symlink() || named_with_a_dot(&path) {
            continue;
        }
        if meta.is_dir() {
            let directory = match open_directory(&path) {
                Ok(directory) => directory,
                Err(why) if partial => { unread.push(could_not_read(&path, why)); continue; }
                Err(why) => return Err(could_not_read(&path, why)),
            };
            let held = held_directory(&directory);
            let mut children = Vec::new();
            let mut skipped = Vec::new();
            let walked = walk_notes(&held, &held, &mut children, &mut skipped, partial);
            unread.extend(skipped.into_iter().map(|error| logical_error(error, &held, &path)));
            if let Err(error) = walked {
                let error = logical_error(error, &held, &path);
                if partial { unread.push(error); } else { return Err(error); }
            }
            for mut note in children {
                if let Ok(relative) = note.path.strip_prefix(&held) {
                    note.path = path.join(relative);
                    note.folder = note.path.strip_prefix(root).unwrap_or(&note.path).parent().map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                }
                out.push(note);
            }
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some(EXTENSION) {
            continue;
        }
        let Ok(relative) = path.strip_prefix(root) else {
            continue;
        };
        let folder = relative
            .parent()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        out.push(Note {
            title: title_from_file_name(
                &relative
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default(),
            ),
            folder,
            path: path.clone(),
            modified: modified_secs(&meta),
            bytes: meta.len(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_writes_keep_the_free_disk_reserve() {
        let started = std::time::Instant::now();
        let scratch = crate::storage::scratch::root();
        let here = std::env::current_dir().unwrap();
        if [&scratch, &here].into_iter().any(|path| crate::sandbox::disk::free_bytes_near(path).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR) {
            crate::enforcement::stood_down("note reserve writes", Some("the scratch disk has less than the test write floor free"), "this filtered library test after the operator frees scratch space");
            return;
        }
        let relative = std::path::PathBuf::from(format!(".notes-relative-{}", crate::session::live::new_id()));
        let relative_write = (|| {
            let store = Notes::at(&relative)?;
            store.create("", "Plan", "relative control").map(|_| ())
        })();
        if relative.exists() { std::fs::remove_dir_all(&relative).unwrap(); }
        assert!(relative_write.is_ok(), "the control failed: a relative store path could not write: {relative_write:?}");
        let (store, root) = notes("disk-reserve");
        let _config = crate::config::held::hold_for_this_session(&root, crate::config::from_str_for_test("[limits]\nfree_disk_reserve_mb=64\nfree_disk_reserve_inodes=0\n"));
        let roomy = crate::sandbox::disk::free_space_for_this_thread(|_| Some(1024 * 1024 * 1024));
        store.create_folder("plans").expect("the control failed: a folder with room was not created");
        store.create("", "plan", "before").expect("the control failed: a note with room to spare was not created");
        store.save("", "plan", "retained", &version_of("before")).expect("the control failed: a note with room to spare was not saved");
        drop(roomy);
        let measured = root.join("plans").canonicalize().unwrap();
        let separate = crate::sandbox::disk::free_space_for_this_thread(move |path| {
            Some(if path.canonicalize().ok().as_ref() == Some(&measured) { 64 * 1024 * 1024 + 1 } else { 1024 * 1024 * 1024 })
        });
        let child = store.create("plans", "next", "new body");
        let child_written = root.join("plans/next.md").exists();
        drop(separate);
        let tight = crate::sandbox::disk::free_space_for_this_thread(|_| Some(64 * 1024 * 1024 + 1));
        let create = store.create("", "next", "new body");
        let save = store.save("", "plan", "replacement", &version_of("retained"));
        let body = store.read("", "plan").unwrap();
        let added = store.read("", "next").is_ok();
        drop(tight);
        let tight = crate::sandbox::disk::free_space_for_this_thread(|_| Some(64 * 1024 * 1024 - 1));
        let folder = store.create_folder("new-folder");
        let nested = store.create("nested/folder", "next", "new body");
        let opened = Notes::at(root.join("fresh")).err().map(|err| err.to_string());
        let made_folder = root.join("new-folder").exists() || root.join("nested").exists() || root.join("fresh").exists();
        drop(tight);
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
        let said = opened.expect("opening a note store spent the reserve on a new root");
        assert!(said.contains("free_disk_reserve_mb"), "the note-store refusal names no reserve: {said}");
        let said = folder.expect_err("a note folder spent the free-disk reserve").to_string();
        assert!(said.contains("free_disk_reserve_mb") && !said.contains("/proc/"), "the folder refusal does not give a usable reserve location: {said}");
        assert!(!made_folder, "a refused note write created folders");
        assert!(!child_written, "a note write spent the reserve of its held parent");
        for result in [create, save, nested, child] {
            let said = result.expect_err("a note write spent the free-disk reserve").to_string();
            assert!(said.contains("free_disk_reserve_mb") && said.contains("operator") && !said.contains("/proc/"), "the refusal does not name the reserve and a usable remedy: {said}");
        }
        assert_eq!(body, "retained");
        assert!(!added, "a refused create left a note");
        println!("measured note create and save with roomy controls and an injected reserve boundary in {:?}", started.elapsed());
    }


    #[test]
    fn a_checked_note_destination_does_not_follow_a_replaced_parent() {
        let (store, root) = notes("held-parent");
        store.create_folder("plans").unwrap();
        let path = store.resolve("plans", "next").unwrap();
        let outside = root.with_extension("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::rename(root.join("plans"), root.join("held")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("plans")).unwrap();
        let result = store.write_note(&path, "inside");
        assert!(!outside.join("next.md").exists(), "{result:?}");
        assert!(result.is_err());
        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(outside).unwrap();
    }

    #[test]
    fn an_open_note_store_keeps_the_root_it_chose() {
        let (store, root) = notes("held-root");
        store.create("", "plan", "chosen").unwrap();
        let outside = root.with_extension("outside");
        let held = root.with_extension("held");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("plan.md"), "outside").unwrap();
        std::fs::rename(&root, &held).unwrap();
        std::os::unix::fs::symlink(&outside, &root).unwrap();
        assert_eq!(store.read("", "plan").unwrap(), "chosen");
        store.save("", "plan", "saved", &version_of("chosen")).unwrap();
        assert_eq!(std::fs::read_to_string(held.join("plan.md")).unwrap(), "saved");
        assert_eq!(std::fs::read_to_string(outside.join("plan.md")).unwrap(), "outside");
        store.delete_note("", "plan", None).unwrap();
        assert!(!held.join("plan.md").exists());
        assert!(outside.join("plan.md").exists());
        std::fs::remove_file(root).unwrap();
        std::fs::remove_dir_all(held).unwrap();
        std::fs::remove_dir_all(outside).unwrap();
    }

    fn notes(tag: &str) -> (Notes, PathBuf) {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-notes-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        (Notes::at(&dir).unwrap(), dir)
    }

    #[test]
    fn a_note_is_opened_saved_and_deleted_under_the_name_it_is_listed_by() {
        let (store, dir) = notes("listed-names");
        std::fs::create_dir_all(dir.join("Team: spring")).unwrap();
        for (relative, body) in [("Plan: draft.md", "colon"), ("50%AB off.md", "percent"), ("a--b.md", "dashes"), ("Team: spring/x.md", "inside")] {
            std::fs::write(dir.join(relative), body).unwrap();
        }
        let listed = store.list(Sort::Name).unwrap();
        assert_eq!(listed.len(), 4, "{listed:?}");
        let mut opened = Vec::new();
        for note in &listed {
            let read = store.read(&note.folder, &note.title).map_err(|err| err.to_string());
            let saved = read.as_ref().map_err(String::clone).and_then(|body| {
                store.save(&note.folder, &note.title, "rewritten", &version_of(body)).map_err(|err| err.to_string())
            });
            let reread = store.read(&note.folder, &note.title).ok();
            let deleted = store.delete_note(&note.folder, &note.title, None).map_err(|err| err.to_string());
            opened.push((note.folder.clone(), note.title.clone(), read, saved.map(|_| ()), reread, deleted));
        }
        let left: Vec<String> = walk_names(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        for (folder, title, read, saved, reread, deleted) in &opened {
            assert!(read.is_ok(), "`{folder}/{title}` is listed and does not open: {read:?}");
            assert!(saved.is_ok(), "`{folder}/{title}` does not save: {saved:?}");
            assert_eq!(reread.as_deref(), Some("rewritten"), "`{folder}/{title}` saved somewhere else");
            assert!(deleted.is_ok(), "`{folder}/{title}` does not delete: {deleted:?}");
        }
        assert!(left.is_empty(), "files were left or made beside the ones listed: {left:?}");
    }

    fn walk_names(dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if entry.path().is_dir() {
                out.extend(walk_names(&entry.path()));
            } else {
                out.push(entry.path().display().to_string());
            }
        }
        out
    }

    #[test]
    fn a_typed_title_with_percent_signs_is_not_read_as_single_bytes() {
        let (store, dir) = notes("percent-titles");
        store.create("", "lambda %CE%BB", "b").unwrap();
        store.create("", "Sale 50%AB", "b").unwrap();
        let titles: Vec<String> = store.list(Sort::Name).unwrap().into_iter().map(|note| note.title).collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(titles.iter().all(|title| !title.contains('\u{ab}') && !title.contains('\u{ce}')), "a percent escape was read as a Latin-1 byte: {titles:?}");
        assert!(titles.contains(&"lambda λ".to_string()), "{titles:?}");
    }

    #[test]
    fn a_note_or_folder_that_cannot_be_examined_is_said_rather_than_left_out() {
        use std::os::unix::fs::PermissionsExt;
        let (store, dir) = notes("unexaminable");
        store.create("", "plain", "the needle is here").unwrap();
        store.create("Work", "inside", "work notes").unwrap();
        store.create("Sealed", "kept", "kept notes").unwrap();
        assert_eq!(store.list(Sort::Name).unwrap().len(), 3, "the control failed");
        assert_eq!(store.search("needle").unwrap().len(), 1, "the control failed");

        let plain = dir.join("plain.md");
        std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable_anyway = std::fs::read(&plain).is_ok();
        let searched = store.search("needle").map_err(|e| e.to_string());
        std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o600)).unwrap();

        let work = dir.join("Work");
        std::fs::set_permissions(&work, std::fs::Permissions::from_mode(0o400)).unwrap();
        let listed = store.list(Sort::Name).map(|all| all.len()).map_err(|e| e.to_string());
        let counted = store.delete_folder("Work").map_err(|e| e.to_string());
        let foldered = store.folders().map_err(|e| e.to_string());
        std::fs::set_permissions(&work, std::fs::Permissions::from_mode(0o700)).unwrap();

        let sealed = dir.join("Sealed");
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o400)).unwrap();
        let created = store.create("Sealed", "kept", "over it").map(|_| ()).map_err(|e| e.to_string());
        let moved = store.relocate("", "plain", "Sealed", "kept").map(|_| ()).map_err(|e| e.to_string());
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o700)).unwrap();
        let kept = std::fs::read_to_string(sealed.join("kept.md")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        if readable_anyway {
            crate::enforcement::stood_down(
                "a note this account may not read",
                Some("this account read a mode-000 file, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        let named = |said: Option<&String>, path: &Path| {
            said.is_some_and(|e| e.contains("could not be read") && e.contains(&path.display().to_string()))
        };
        let said_in_the_hits = searched.as_ref().ok().and_then(|hits| {
            hits.iter().find(|hit| hit.note.path == plain).map(|hit| hit.excerpt.clone())
        });
        assert!(named(said_in_the_hits.as_ref(), &plain), "a note that could not be read was searched as empty: {searched:?}");
        assert_eq!(listed.unwrap(), 2, "readable notes were hidden by a folder that could not be examined");
        assert!(named(foldered.as_ref().err(), &work.join("inside.md")), "a folder that could not be examined was left out of the folders: {foldered:?}");
        assert!(named(counted.as_ref().err(), &work.join("inside.md")), "a folder whose notes could not be examined was counted: {counted:?}");
        assert!(created.is_err() && moved.is_err() && kept == "kept notes", "a note whose presence could not be checked was written over: {created:?} {moved:?} {kept:?}");
    }

    #[test]
    fn the_title_becomes_the_filename() {
        assert_eq!(file_name_for("Weekly standup"), "Weekly standup.md");
        assert_eq!(file_name_for("Q3: plan/rollout"), "Q3- plan-rollout.md");
        assert_eq!(file_name_for("   "), "untitled.md");
        assert_eq!(file_name_for(""), "untitled.md");
    }

    #[test]
    fn a_title_is_not_slugified_beyond_the_illegal_characters() {
        assert_eq!(
            file_name_for("Notes on The Federalist No. 51"),
            "Notes on The Federalist No. 51.md"
        );
    }

    #[test]
    fn a_save_from_an_editor_that_opened_an_older_note_is_refused() {
        let (store, dir) = notes("stale-save");
        store.create("", "Shared", "first").unwrap();
        let opened_by_one = version_of(&store.read("", "Shared").unwrap());
        let opened_by_two = version_of(&store.read("", "Shared").unwrap());

        store.save("", "Shared", "first\none", &opened_by_one).unwrap();
        let refused = store.save("", "Shared", "first\ntwo", &opened_by_two);
        assert!(
            matches!(refused, Err(Error::ChangedSince { .. })),
            "a second editor saved over the first editor's change: {refused:?}"
        );
        assert_eq!(store.read("", "Shared").unwrap(), "first\none");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_editors_appending_to_one_note_lose_nothing() {
        let (store, dir) = notes("two-editors");
        store.create("", "Log", "").unwrap();
        let store = std::sync::Arc::new(store);
        let each = 150;
        let editors: Vec<_> = (0..2)
            .map(|editor| {
                let store = std::sync::Arc::clone(&store);
                std::thread::spawn(move || {
                    for line in 0..each {
                        loop {
                            let held = store.read("", "Log").unwrap();
                            let next = format!("{held}{editor}-{line}\n");
                            match store.save("", "Log", &next, &version_of(&held)) {
                                Ok(_) => break,
                                Err(Error::ChangedSince { .. }) => continue,
                                Err(other) => panic!("{other}"),
                            }
                        }
                    }
                })
            })
            .collect();
        for editor in editors {
            editor.join().unwrap();
        }
        assert_eq!(
            store.read("", "Log").unwrap().lines().count(),
            2 * each,
            "two editors saving one note lost each other's writes"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_note_round_trips_verbatim() {
        let (store, dir) = notes("roundtrip");
        let body = "# Heading\n\nBody with  double  spaces and a trailing newline.\n";
        store.create("", "Kept", body).unwrap();
        assert_eq!(store.read("", "Kept").unwrap(), body);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wikilink_round_trips_to_disk_untouched() {
        let (store, dir) = notes("wikilink");
        let body = "See [[Weekly standup]] and ![[diagram.png]].\n";
        store.create("Linked", "Linked", body).unwrap();
        let on_disk = std::fs::read_to_string(dir.join("Linked").join("Linked.md")).unwrap();
        assert_eq!(on_disk, body, "double-bracket link syntax was rewritten");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_empty_folder_persists_because_folders_are_state_not_derived() {
        let (store, dir) = notes("empty-folder");
        store.create_folder("Archive").unwrap();
        assert_eq!(store.folders().unwrap(), vec!["Archive".to_string()]);
        assert!(store.list(Sort::Name).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_name_cannot_create_a_hidden_directory() {
        let (store, dir) = notes("hidden");
        let named = store.create_folder(".ssh").unwrap();
        assert_eq!(named, "ssh");
        assert!(dir.join("ssh").is_dir());
        assert!(!dir.join(".ssh").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_traversing_title_writes_inside_the_root() {
        let (store, dir) = notes("traversal");
        let note = store.create("", "../../etc/passwd", "x").unwrap();
        assert!(note.path.starts_with(&dir), "{}", note.path.display());
        assert_eq!(note.path, dir.join("etc-passwd.md"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_traversing_folder_writes_inside_the_root() {
        let (store, dir) = notes("traversal-folder");
        let note = store.create("../../etc", "shadow", "x").unwrap();
        assert!(note.path.starts_with(&dir));
        assert_eq!(note.path, dir.join("etc").join("shadow.md"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_absolute_title_does_not_become_an_absolute_path() {
        let (store, dir) = notes("absolute");
        let note = store.create("", "/etc/passwd", "x").unwrap();
        assert!(note.path.starts_with(&dir), "{}", note.path.display());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_symlinked_folder_is_refused_rather_than_followed() {
        let (store, dir) = notes("symlink");
        std::fs::create_dir_all(dir.join("real")).unwrap();
        std::os::unix::fs::symlink(dir.join("real"), dir.join("link")).unwrap();
        let err = store
            .create("link", "note", "x")
            .expect_err("a symlinked folder was followed");
        assert!(matches!(
            err,
            Error::Refused {
                refusal: Refusal::Symlink,
                ..
            }
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_symlink_is_not_listed_as_a_note() {
        let (store, dir) = notes("symlink-listing");
        std::fs::write(dir.join("real.md"), "x").unwrap();
        std::os::unix::fs::symlink("/etc/hosts", dir.join("outside.md")).unwrap();
        let titles: Vec<String> = store
            .list(Sort::Name)
            .unwrap()
            .into_iter()
            .map(|n| n.title)
            .collect();
        assert_eq!(titles, vec!["real".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_reaches_title_folder_and_body() {
        let (store, dir) = notes("search");
        store
            .create("Work", "Standup", "We discussed the rollout.")
            .unwrap();
        store.create("Home", "Groceries", "milk, bread").unwrap();

        assert_eq!(store.search("standup").unwrap().len(), 1);
        assert_eq!(store.search("work").unwrap().len(), 1);
        assert_eq!(store.search("rollout").unwrap().len(), 1);
        assert_eq!(store.search("").unwrap().len(), 2);
        assert_eq!(store.search("nothing at all").unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_excerpt_windows_to_the_match_rather_than_the_first_line() {
        let (store, dir) = notes("excerpt");
        let filler = "a".repeat(400);
        store
            .create("", "Long", &format!("{filler} needle {filler}"))
            .unwrap();
        let hits = store.search("needle").unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].excerpt.contains("needle"), "{}", hits[0].excerpt);
        assert!(hits[0].excerpt.starts_with("..."));
        assert!(hits[0].excerpt.ends_with("..."));
        assert!(hits[0].excerpt.len() < 200, "{}", hits[0].excerpt.len());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_excerpt_never_splits_a_multibyte_character() {
        let (store, dir) = notes("utf8");
        let filler = "é".repeat(200);
        store
            .create("", "Accented", &format!("{filler}needle{filler}"))
            .unwrap();
        let hits = store.search("needle").unwrap();
        assert!(hits[0].excerpt.contains("needle"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn moving_a_note_between_folders_keeps_its_body() {
        let (store, dir) = notes("relocate");
        store.create("", "Draft", "the body").unwrap();
        let moved = store.relocate("", "Draft", "Archive", "Draft").unwrap();
        assert_eq!(moved.folder, "Archive");
        assert_eq!(store.read("Archive", "Draft").unwrap(), "the body");
        assert!(store.read("", "Draft").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_move_onto_an_existing_note_is_refused_rather_than_overwriting() {
        let (store, dir) = notes("clobber");
        store.create("", "One", "first").unwrap();
        store.create("Archive", "One", "second").unwrap();
        assert!(store.relocate("", "One", "Archive", "One").is_err());
        assert_eq!(store.read("Archive", "One").unwrap(), "second");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_a_folder_that_still_holds_notes_is_refused() {
        let (store, dir) = notes("nonempty");
        store.create("Work", "Standup", "x").unwrap();
        assert!(matches!(
            store.delete_folder("Work"),
            Err(Error::FolderNotEmpty { .. })
        ));
        store.delete_note("Work", "Standup", None).unwrap();
        assert!(store.delete_folder("Work").is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_title_that_collides_once_stored_names_the_note_that_is_there() {
        let (store, dir) = notes("stored-as");
        store.create("", "Q- plan", "first").unwrap();
        let said = store.create("", "Q? plan", "second").unwrap_err().to_string();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(said.contains("`Q- plan`") && said.contains("`Q? plan` is stored as"), "{said}");
    }

    #[test]
    fn a_delete_from_a_page_that_saw_an_older_version_is_refused() {
        let (store, dir) = notes("stale-delete");
        store.create("", "Plan", "first").unwrap();
        let seen = version_of("first");
        let saved = store.save("", "Plan", "second, from another tab", &seen);
        let refused = store.delete_note("", "Plan", Some(&seen));
        let kept = store.read("", "Plan");
        let current = version_of("second, from another tab");
        let deleted = store.delete_note("", "Plan", Some(&current));
        let _ = std::fs::remove_dir_all(&dir);
        saved.unwrap();
        assert!(matches!(refused, Err(Error::ChangedBeforeDelete { .. })), "{refused:?}");
        assert_eq!(kept.unwrap(), "second, from another tab", "the other tab's text was thrown away");
        deleted.expect("the control: a delete of the version on disk goes through");
    }

    #[test]
    fn a_dot_named_note_or_folder_is_not_listed_as_a_note_it_cannot_open() {
        let (store, dir) = notes("dotted");
        store.create("", "Draft", "the real draft").unwrap();
        std::fs::write(dir.join(".draft.md"), "a hidden draft").unwrap();
        std::fs::create_dir_all(dir.join(".obsidian")).unwrap();
        std::fs::write(dir.join(".obsidian").join("workspace.md"), "editor state").unwrap();
        let listed: Vec<String> = store.list(Sort::Name).unwrap().into_iter().map(|n| n.title).collect();
        let folders = store.folders().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(listed, vec!["Draft".to_string()], "a dot-named file was listed as a note that opens another file");
        assert!(folders.is_empty(), "a dot-named folder was listed: {folders:?}");
    }

    #[test]
    fn a_folder_holding_only_a_hidden_note_is_not_deleted_with_it() {
        let (store, dir) = notes("dotted-folder");
        store.create_folder("Work").unwrap();
        std::fs::write(dir.join("Work").join(".scratch.md"), "kept").unwrap();
        let refused = store.delete_folder("Work");
        let kept = dir.join("Work").join(".scratch.md").exists();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            matches!(&refused, Err(Error::FolderNotEmpty { notes: 0, others: 1, .. })),
            "{refused:?}"
        );
        assert!(kept, "the folder delete took a file the list does not show");
        let said = refused.unwrap_err().to_string();
        assert!(!said.contains("note(s)"), "the refusal calls a file that is not a note a note: {said}");
    }

    #[test]
    fn one_unreadable_file_does_not_switch_off_body_search_for_the_rest() {
        let (store, dir) = notes("search-bad-file");
        store.create("", "Plan", "the launch date is friday").unwrap();
        std::fs::write(dir.join("Broken.md"), [0xff, 0xfe, 0x00, 0x41]).unwrap();
        let found = store.search("friday");
        let _ = std::fs::remove_dir_all(&dir);
        let found = found.expect("one unreadable file failed the whole search");
        let plan = found.iter().find(|hit| hit.note.title == "Plan").expect("the readable note's match was lost");
        assert!(plan.excerpt.contains("friday"), "{:?}", plan.excerpt);
        let broken = found.iter().find(|hit| hit.note.title == "Broken").expect("the unreadable note was left out");
        assert!(broken.excerpt.contains("could not be read"), "{:?}", broken.excerpt);
    }

    #[test]
    fn a_note_written_in_the_other_unicode_form_is_found() {
        let (store, dir) = notes("search-nfd");
        store.create("", "Menu", "the cafe\u{301} opens at nine").unwrap();
        let found = store.search("caf\u{e9}").unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(found.len(), 1, "a body stored decomposed was not found by the composed spelling");
        assert!(found[0].excerpt.contains("opens"), "{:?}", found[0].excerpt);
    }

    #[test]
    fn the_excerpt_holds_the_match_after_a_character_that_lowercases_longer() {
        let (store, dir) = notes("search-wide-lower");
        let body = format!("{} needle here", "\u{0130}".repeat(200));
        store.create("", "Wide", &body).unwrap();
        let found = store.search("needle");
        let _ = std::fs::remove_dir_all(&dir);
        let found = found.unwrap();
        assert!(found[0].excerpt.contains("needle"), "the excerpt missed the match: {:?}", found[0].excerpt);
    }

    #[test]
    fn every_folder_carries_a_count_including_the_empty_ones() {
        let (store, dir) = notes("counts");
        store.create_folder("Archive").unwrap();
        store.create("Work", "a", "x").unwrap();
        store.create("Work", "b", "x").unwrap();
        store.create("", "loose", "x").unwrap();
        let counts = store.counts_by_folder().unwrap();
        assert!(counts.contains(&("Archive".to_string(), 0)));
        assert!(counts.contains(&("Work".to_string(), 2)));
        assert!(counts.contains(&(String::new(), 1)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_store_writes_the_note_and_nothing_beside_it() {
        let (store, dir) = notes("bare-directory");
        store.create("", "Standalone", "x").unwrap();
        let entries: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(
            entries,
            vec!["Standalone.md".to_string()],
            "the store wrote something besides the note itself"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_directory_of_markdown_already_on_disk_is_read_without_being_rewritten() {
        let (store, dir) = notes("adopt");
        std::fs::create_dir_all(dir.join("Daily")).unwrap();
        std::fs::write(dir.join("Daily").join("Standup notes.md"), "[[yesterday]]").unwrap();
        let listed = store.list(Sort::Name).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].folder, "Daily");
        assert_eq!(listed[0].title, "Standup notes");
        assert_eq!(
            std::fs::read_to_string(dir.join("Daily").join("Standup notes.md")).unwrap(),
            "[[yesterday]]"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sorting_by_name_folder_and_recency_all_return_every_note() {
        let (store, dir) = notes("sorts");
        store.create("B", "second", "x").unwrap();
        store.create("A", "first", "x").unwrap();
        for sort in [Sort::Recent, Sort::Name, Sort::Folder] {
            assert_eq!(store.list(sort).unwrap().len(), 2, "{sort:?}");
        }
        assert_eq!(store.list(Sort::Name).unwrap()[0].title, "first");
        assert_eq!(store.list(Sort::Folder).unwrap()[0].folder, "A");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn creating_a_note_that_already_exists_is_refused() {
        let (store, dir) = notes("exists");
        store.create("", "One", "first").unwrap();
        assert!(matches!(
            store.create("", "One", "second"),
            Err(Error::Exists { .. })
        ));
        assert_eq!(store.read("", "One").unwrap(), "first");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_note_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let (store, dir) = notes("perms");
        let note = store.create("Work", "Standup", "x").unwrap();
        let mode = std::fs::metadata(&note.path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let folder = std::fs::metadata(dir.join("Work"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(folder & 0o077, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

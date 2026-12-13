use std::path::{Component, Path, PathBuf};

pub(crate) mod git_registry;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathError {
    Empty,
    Escape { given: String, resolved: String },
    NoHome { given: String },
    UnresolvedLink { given: String },
}

impl std::fmt::Display for PathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PathError::Empty => write!(
                f,
                "the path is empty. Name a path inside the project, or use `.` when the whole project is intended."
            ),
            PathError::Escape { given, resolved } => write!(
                f,
                "path '{given}' resolves to '{resolved}', which is outside the project."
            ),
            PathError::UnresolvedLink { given } => write!(f, "path '{given}' contains a link whose destination could not be resolved."),
            PathError::NoHome { given } => {
                write!(
                    f,
                    "path '{given}' starts with ~ but no home directory is known."
                )
            }
        }
    }
}

fn resolve_existing(path: &Path) -> PathBuf {
    let mut tail: Vec<&std::ffi::OsStr> = Vec::new();
    let mut cursor = path;
    loop {
        if let Ok(real) = cursor.canonicalize() {
            let mut out = real;
            for part in tail.iter().rev() {
                out.push(part);
            }
            return out;
        }
        match (cursor.file_name(), cursor.parent()) {
            (Some(name), Some(parent)) => {
                tail.push(name);
                cursor = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

pub(crate) fn resolve_as_the_kernel_walks(path: &Path) -> Result<PathBuf, PathError> {
    resolve_link_walk(path, &mut 0)
}

fn resolve_link_walk(path: &Path, followed: &mut usize) -> Result<PathBuf, PathError> {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => { out.pop(); }
            Component::Normal(name) => {
                out.push(name);
                if std::fs::symlink_metadata(&out).is_ok_and(|meta| meta.file_type().is_symlink()) {
                    *followed += 1;
                    if *followed > 40 {
                        return Err(PathError::UnresolvedLink { given: path.display().to_string() });
                    }
                    let target = std::fs::read_link(&out).map_err(|_| PathError::UnresolvedLink { given: out.display().to_string() })?;
                    let target = if target.is_absolute() {
                        target
                    } else {
                        out.parent().unwrap_or(Path::new("/")).join(target)
                    };
                    out = resolve_link_walk(&target, followed)?;
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    Ok(out)
}

fn is_inside(path: &Path, root: &Path) -> bool {
    path == root || path.starts_with(root)
}

pub fn walk_may_follow(walk_root: &Path, project_root: &Path) -> Vec<PathBuf> {
    [walk_root, project_root]
        .iter()
        .filter_map(|root| root.canonicalize().ok())
        .collect()
}

#[derive(Default)]
pub struct DirectoriesEntered(std::collections::HashSet<(u64, u64)>);

impl DirectoriesEntered {
    pub fn starting_at(root: &Path) -> DirectoriesEntered {
        let mut entered = DirectoriesEntered::default();
        entered.first_time(root);
        entered
    }

    pub fn first_time(&mut self, dir: &Path) -> bool {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(dir).map_or(true, |meta| self.0.insert((meta.dev(), meta.ino())))
    }

    pub fn a_link_to_one_already_entered(&mut self, entry: &std::fs::DirEntry) -> bool {
        !self.first_time(&entry.path()) && entry.file_type().is_ok_and(|kind| kind.is_symlink())
    }
}

pub fn directories_before_links(entries: &mut [std::fs::DirEntry]) {
    entries.sort_by_key(|entry| (entry.file_type().is_ok_and(|kind| kind.is_symlink()), entry.file_name()));
}

pub fn a_link_leading_out(entry: &std::fs::DirEntry, may_follow: &[PathBuf]) -> bool {
    entry.file_type().is_ok_and(|kind| kind.is_symlink())
        && entry
            .path()
            .canonicalize()
            .is_ok_and(|real| !may_follow.iter().any(|root| is_inside(&real, root)))
}

pub fn normalize(
    raw: &str,
    project_root: &Path,
    home: Option<&Path>,
) -> Result<PathBuf, PathError> {
    if raw.trim().is_empty() {
        return Err(PathError::Empty);
    }
    let expanded = if raw == "~" || raw.starts_with("~/") {
        let Some(home) = home else {
            return Err(PathError::NoHome {
                given: raw.to_string(),
            });
        };
        if raw == "~" {
            home.to_path_buf()
        } else {
            home.join(&raw[2..])
        }
    } else {
        PathBuf::from(raw)
    };

    let absolute = if expanded.is_absolute() {
        expanded
    } else {
        project_root.join(expanded)
    };

    let resolved = resolve_as_the_kernel_walks(&absolute)?;
    let root = resolve_existing(project_root);

    if !is_inside(&resolved, &root) {
        return Err(PathError::Escape {
            given: raw.to_string(),
            resolved: resolved.display().to_string(),
        });
    }
    Ok(resolved)
}

pub fn resolve(raw: &str, project_root: &Path, home: Option<&Path>) -> Result<PathBuf, PathError> {
    match normalize(raw, project_root, home) {
        Ok(path) => Ok(path),
        Err(PathError::Escape { resolved, .. }) => Ok(PathBuf::from(resolved)),
        Err(other) => Err(other),
    }
}

pub fn has_shared_file_name(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.nlink() > 1)
}

pub fn shared_file_reaches_unknown_name(path: &Path, project: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(before) = std::fs::metadata(path) else { return true; };
    if !before.is_file() || before.nlink() <= 1 { return false; }
    let mut pending = vec![project.to_path_buf()];
    let mut visited = 0usize;
    let mut found = 0u64;
    while let Some(directory) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(directory) else { return true; };
        for entry in entries {
            visited += 1;
            if visited > 100_000 { return true; }
            let Ok(entry) = entry else { return true; };
            let Ok(metadata) = std::fs::symlink_metadata(entry.path()) else { return true; };
            if metadata.is_dir() { pending.push(entry.path()); }
            if metadata.is_file() && metadata.dev() == before.dev() && metadata.ino() == before.ino() { found += 1; }
            if found == before.nlink() { pending.clear(); break; }
        }
    }
    std::fs::metadata(path).map_or(true, |after| after.dev() != before.dev() || after.ino() != before.ino() || after.nlink() != before.nlink() || found != after.nlink())
}

pub enum ProjectRepository {
    Own,
    Enclosing(PathBuf),
    Unresolved { marker: PathBuf, enclosing: Option<PathBuf> },
    Outside,
}

const GITFILE_CEILING: u64 = 4096;

fn looks_like_a_git_folder(folder: &Path) -> bool {
    folder.join("HEAD").is_file() && (folder.join("objects").is_dir() || folder.join("commondir").is_file())
}

fn leads_to_a_repository(directory: &Path, marker: &Path) -> bool {
    match std::fs::metadata(marker) {
        Ok(found) if found.is_dir() => marker.join("HEAD").is_file() && marker.join("objects").is_dir(),
        Ok(found) if found.is_file() => crate::storage::atomic::open_regular_file(marker, true)
            .ok()
            .and_then(|file| {
                let mut first = Vec::new();
                std::io::Read::read_to_end(&mut std::io::Read::take(file, GITFILE_CEILING), &mut first).ok()?;
                String::from_utf8(first).ok()
            })
            .and_then(|text| text.lines().next().and_then(|first| first.strip_prefix("gitdir:")).map(|named| named.trim().to_owned()))
            .is_some_and(|named| !named.is_empty() && looks_like_a_git_folder(&directory.join(named))),
        _ => false,
    }
}

pub fn where_the_repository_is(project: &Path) -> ProjectRepository {
    let mut unresolved: Option<PathBuf> = None;
    for directory in project.ancestors() {
        let marker = directory.join(".git");
        if std::fs::symlink_metadata(&marker).is_err() {
            continue;
        }
        if !leads_to_a_repository(directory, &marker) {
            unresolved.get_or_insert(marker);
            continue;
        }
        return match unresolved {
            Some(marker) => ProjectRepository::Unresolved { marker, enclosing: Some(directory.to_path_buf()) },
            None if directory == project => ProjectRepository::Own,
            None => ProjectRepository::Enclosing(directory.to_path_buf()),
        };
    }
    match unresolved {
        Some(marker) => ProjectRepository::Unresolved { marker, enclosing: None },
        None => ProjectRepository::Outside,
    }
}

pub fn the_enclosing_repository(cwd: &Path) -> Vec<crate::sandbox::spawn::Mount> {
    use crate::sandbox::spawn::{Access, Mount};
    let Ok(cwd) = cwd.canonicalize() else { return Vec::new() };
    let root = match where_the_repository_is(&cwd) {
        ProjectRepository::Enclosing(root) | ProjectRepository::Unresolved { enclosing: Some(root), .. } => root,
        ProjectRepository::Own | ProjectRepository::Outside | ProjectRepository::Unresolved { enclosing: None, .. } => return Vec::new(),
    };
    let marker = root.join(".git");
    if !the_operator_or_root_owns(&marker) { return Vec::new(); }
    let a_pointer_file = !marker.is_dir();
    let git_dir = match marker.is_dir() {
        true => marker,
        false => match std::fs::read_to_string(&marker)
            .ok()
            .and_then(|text| text.trim().strip_prefix("gitdir:").map(|named| root.join(named.trim())))
        {
            Some(pointed) => pointed,
            None => return Vec::new(),
        },
    };
    let Ok(git_dir) = git_dir.canonicalize() else { return Vec::new(); };
    if !looks_like_a_git_folder(&git_dir) || a_pointer_file && !it_points_back_at(&git_dir, &root) { return Vec::new(); }
    let mut mounts = vec![
        Mount { approved_roots: Vec::new(), source: root, access: Access::ReadOnly },
        Mount { approved_roots: Vec::new(), source: git_dir.clone(), access: Access::ReadOnly },
    ];
    let its_worktrees_parent = git_dir
        .parent()
        .filter(|worktrees| worktrees.file_name().is_some_and(|name| name == "worktrees"))
        .and_then(Path::parent);
    if let Some(common) = std::fs::read_to_string(git_dir.join("commondir"))
        .ok()
        .and_then(|named| git_dir.join(named.trim()).canonicalize().ok())
        .filter(|common| its_worktrees_parent == Some(common.as_path()))
    {
        mounts.push(Mount { approved_roots: Vec::new(), source: common, access: Access::ReadOnly });
    }
    mounts.retain(|mount| !crate::sandbox::spawn::would_show_resolute_home(&mount.source) && crate::sandbox::protected::protected_place(&mount.source).is_none());
    mounts
}

pub fn git_project_write_refusal(args: &serde_json::Map<String, serde_json::Value>, cwd: &Path) -> Option<String> {
    let command = args.get("command").and_then(serde_json::Value::as_str)?;
    let extra_args: Vec<String> = args.get("args").and_then(serde_json::Value::as_array).into_iter().flatten().filter_map(serde_json::Value::as_str).map(str::to_string).collect();
    let writes = matches!(command, "add" | "commit" | "checkout" | "merge" | "stash") || crate::tools::inspect::writes_under_a_reading_command(command, &extra_args).is_some();
    if !writes { return None; }
    if extra_args.iter().any(|arg| arg == "--output" || arg.starts_with("--output=")) {
        return Some(format!("Refused: `git {command}` writes an output file the Git tool does not place. Write it with Bash to a path inside the project; whether the operator is asked depends on this session's permissions."));
    }
    let project = match cwd.canonicalize() {
        Ok(project) => project,
        Err(error) => return Some(format!("Refused: the Git project boundary could not be resolved: {error}. Restore an accessible project directory, then try again.")),
    };
    match where_the_repository_is(&project) {
        ProjectRepository::Own | ProjectRepository::Outside => {}
        ProjectRepository::Enclosing(repository) => {
            return Some(format!("Refused: `git {command}` can change the repository at `{}`, outside the project `{}`. Open a session at the repository root to change it.", repository.display(), project.display()));
        }
        ProjectRepository::Unresolved { marker, .. } => {
            return Some(format!("Refused: `git {command}` cannot tell which repository it would change, because `{}` does not lead to a repository this account can read, and Git would look past it to a repository above the project `{}`. Remove or repair that `.git` entry, or open a session at the repository root to change it.", marker.display(), project.display()));
        }
    }
    let extra = args.get("args").and_then(serde_json::Value::as_array);
    let mut after_separator = false;
    for arg in extra.into_iter().flatten().filter_map(serde_json::Value::as_str) {
        if arg == "--" { after_separator = true; continue; }
        if (after_separator || arg.starts_with('/') || arg.contains("../")) && !arg.starts_with('-')
            && let Err(error) = normalize(arg, &project, None) {
                return Some(format!("Refused: `git {command}` names a path whose destination could not be confirmed inside the project: {error}. Use an existing project path, resolve its links, or open a session at the intended directory."));
            }
    }
    None
}


fn git_pointer(path: &Path) -> Option<String> {
    let path = path.canonicalize().ok()?;
    let file = crate::storage::atomic::open_regular_file(&path, true).ok()?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(file, GITFILE_CEILING), &mut bytes).ok()?;
    String::from_utf8(bytes).ok()?.lines().next().map(str::to_owned)
}

const GIT_CONFIG_CEILING: u64 = 64 * 1024;

fn git_config_text(path: &Path) -> Option<String> {
    let path = path.canonicalize().ok()?;
    let file = crate::storage::atomic::open_regular_file(&path, true).ok()?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(file, GIT_CONFIG_CEILING), &mut bytes).ok()?;
    String::from_utf8(bytes).ok()
}

fn the_operator_or_root_owns(marker: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid takes no arguments and returns the effective user id.
    let operator = unsafe { libc::geteuid() };
    std::fs::symlink_metadata(marker).is_ok_and(|found| found.uid() == operator || found.uid() == 0)
}

fn it_points_back_at(git_dir: &Path, root: &Path) -> bool {
    let Ok(marker) = root.join(".git").canonicalize() else { return false };
    let named_back = git_pointer(&git_dir.join("gitdir")).and_then(|named| git_dir.join(named.trim()).canonicalize().ok());
    named_back.as_deref() == Some(marker.as_path()) || the_core_worktree(git_dir).as_deref() == Some(root)
}

fn the_core_worktree(git_dir: &Path) -> Option<PathBuf> {
    let text = git_config_text(&git_dir.join("config"))?;
    let mut in_core = false;
    let mut worktree = None;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_core = line.trim_start_matches('[').trim_end_matches(']').trim().eq_ignore_ascii_case("core");
            continue;
        }
        if let Some((key, value)) = line.split_once('=') && in_core && key.trim().eq_ignore_ascii_case("worktree") {
            worktree = Some(value.trim().trim_matches('"').to_string());
        }
    }
    git_dir.join(worktree?).canonicalize().ok()
}

const CONFIG_PATH_KEYS: &[&str] = &["include.path", "core.hookspath", "core.attributesfile", "core.excludesfile"];

const CONFIG_PROGRAM_KEYS: &[&str] = &[
    "core.fsmonitor", "core.sshcommand", "core.editor", "core.pager", "core.askpass", "sequence.editor", "diff.external",
    "gpg.program", "credential.helper", "interactive.difffilter", "uploadpack.packobjectshook", "sendemail.smtpserver", "core.gitproxy",
];

const CONFIG_PROGRAM_SUFFIXES: &[&str] = &[".clean", ".smudge", ".process", ".textconv", ".command", ".driver", ".helper", ".program", ".cmd", ".tool", ".uploadpack", ".receivepack", ".update"];

pub(crate) fn a_config_value_names_a_place(key: &str) -> Option<bool> {
    let sectioned = key.matches('.').count() >= 2;
    if CONFIG_PATH_KEYS.contains(&key) || sectioned && key.ends_with(".path") { return Some(true); }
    (CONFIG_PROGRAM_KEYS.contains(&key) || key.starts_with("alias.") || key.starts_with("pager.") || sectioned && CONFIG_PROGRAM_SUFFIXES.iter().any(|suffix| key.ends_with(suffix))).then_some(false)
}

pub(crate) fn a_config_value_redirects_where_git_connects(key: &str) -> bool {
    matches!(key, "http.proxy" | "lfs.url" | "lfs.pushurl")
        || key.starts_with("http.") && [".proxy", ".curloptresolve", ".sslverify", ".sslcainfo", ".sslcapath"].iter().any(|setting| key.ends_with(setting))
        || key.starts_with("remote.") && [".proxy", ".lfsurl", ".lfspushurl", ".vcs"].iter().any(|setting| key.ends_with(setting))
        || key.starts_with("url.") && (key.ends_with(".insteadof") || key.ends_with(".pushinsteadof"))
}

pub(crate) fn a_config_value_says_where_fetch_and_push_go(key: &str) -> bool {
    let named = |prefix: &str, suffixes: &[&str]| key.strip_prefix(prefix).is_some_and(|rest| suffixes.iter().any(|suffix| rest.strip_suffix(suffix).is_some_and(|name| !name.is_empty())));
    key == "remote.pushdefault" || named("remote.", &[".url", ".pushurl"]) || named("submodule.", &[".url"]) || named("branch.", &[".remote", ".pushremote"])
}

fn configured_program_path(value: &str) -> Option<String> {
    let text = value.trim().strip_prefix('!').unwrap_or(value.trim()).trim_start();
    let mut word = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if escaped { word.push(ch); escaped = false; continue; }
        if ch == '\\' && quote != Some('\'') {
            if quote == Some('"') && chars.peek().is_some_and(|next| !matches!(*next, '$' | '`' | '"') && *next != '\\') { word.push(ch); }
            else { escaped = true; }
            continue;
        }
        if quote == Some(ch) { quote = None; continue; }
        if quote.is_none() && (ch == '\'' || ch == '"') { quote = Some(ch); continue; }
        if quote.is_none() && ch.is_whitespace() { break; }
        if quote != Some('\'') && matches!(ch, '$' | '`') || quote.is_none() && matches!(ch, ';' | '|' | '&' | '(' | ')' | '<' | '>') { return None; }
        word.push(ch);
    }
    if quote.is_some() || escaped { return None; }
    word.contains('/').then_some(word)
}

#[cfg(test)]
pub(crate) fn configured_place_keys_for_test() -> Vec<(String, bool)> {
    CONFIG_PATH_KEYS.iter().map(|key| (key.to_string(), true))
        .chain(std::iter::once(("fixture.subject.path".to_string(), true)))
        .chain(CONFIG_PROGRAM_KEYS.iter().map(|key| (key.to_string(), false)))
        .chain(["alias.fixture", "pager.fixture"].into_iter().map(|key| (key.to_string(), false)))
        .chain(CONFIG_PROGRAM_SUFFIXES.iter().map(|suffix| (format!("fixture.subject{suffix}"), false))).collect()
}

type Stamp = Option<(u64, u64, u64, i64, i64, i64, i64)>;

fn stamp_of(path: &Path) -> Stamp {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|found| (found.dev(), found.ino(), found.len(), found.mtime(), found.mtime_nsec(), found.ctime(), found.ctime_nsec()))
}

#[derive(Clone)]
struct ConfigRead {
    stamps: Vec<(PathBuf, Stamp)>,
    places: Vec<PathBuf>,
    read_as_data: Vec<PathBuf>,
    used: std::time::Instant,
}

const CONFIG_READS_KEPT: usize = 64;

const A_COARSE_CLOCK_SECONDS: i64 = 2;

fn too_fresh_to_keep(stamp: Stamp, started: std::time::SystemTime) -> bool {
    let Some((_, _, _, modified, _, changed, _)) = stamp else { return false };
    let Some(edge) = started.duration_since(std::time::UNIX_EPOCH).ok().and_then(|since| i64::try_from(since.as_secs()).ok()) else { return true };
    let edge = edge - A_COARSE_CLOCK_SECONDS;
    modified >= edge || changed >= edge
}

static CONFIG_READS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<(PathBuf, PathBuf), ConfigRead>>> = std::sync::LazyLock::new(Default::default);

#[cfg(test)]
thread_local! {
    static CONFIG_READS_RUN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg_attr(test, derive(Debug))]
pub(crate) enum ConfigUnread {
    NotStarted(std::io::ErrorKind, String),
    TimedOut,
    TooLarge,
    Refused(Option<i32>, String),
    Skipped(String),
    UnsafeRoute(String),
}

impl ConfigUnread {
    pub(crate) fn cause_and_fix(&self) -> String {
        let said = |line: &String| if line.is_empty() { String::new() } else { format!(" git said: {line}.") };
        match self {
            ConfigUnread::NotStarted(std::io::ErrorKind::NotFound, why) => format!("git could not be started at /usr/bin/git ({why}). The operator installs git there."),
            ConfigUnread::NotStarted(std::io::ErrorKind::PermissionDenied, why) => format!("git at /usr/bin/git could not be run ({why}). The operator makes it executable by the account Resolute runs as."),
            ConfigUnread::NotStarted(std::io::ErrorKind::WouldBlock | std::io::ErrorKind::OutOfMemory | std::io::ErrorKind::ResourceBusy, why) => format!("git could not be started ({why}): the machine had no process or memory to spare for it. Retrying when it is quieter works; if it keeps failing, the operator raises this account's process limit."),
            ConfigUnread::NotStarted(_, why) => format!("git could not be started ({why}). If that names the sandbox, the operator runs resolute doctor to see why the sandbox cannot start here; otherwise retrying works."),
            ConfigUnread::TimedOut => "Reading it took longer than 5 seconds. Retrying when the machine is quieter works.".to_string(),
            ConfigUnread::TooLarge => ".git/config and the files it includes print more than 16 MiB. The operator shrinks them.".to_string(),
            ConfigUnread::Refused(code, line) => format!("git stopped with exit {}.{} If it names a permission, the operator makes .git/config and its includes readable by the account Resolute runs as. If it names a bad config line, the operator repairs that line.", code.map_or_else(|| "by a signal".to_string(), |code| code.to_string()), said(line)),
            ConfigUnread::UnsafeRoute(why) => format!("Git configuration could not be protected: {why}. The operator must repair the named setting or directory access, shorten an over-limit route, or explicitly approve the intended call before retrying."),
            ConfigUnread::Skipped(line) => format!("git read no setting from .git/config, although the file is not empty.{} If the repository's format is newer than /usr/bin/git understands (core.repositoryformatversion above 1, or an extensions setting it does not know), the operator updates /usr/bin/git. If the file holds only comments, the operator adds a setting to it or empties it.", said(line)),
        }
    }
}

fn what_git_said(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    let line = lines.iter().find(|line| line.starts_with("fatal:") || line.starts_with("error:")).or(lines.first()).copied().unwrap_or_default();
    line.chars().filter(|value| !value.is_control()).take(200).collect::<String>().trim_end_matches('.').to_string()
}

fn places_the_repository_config_names(git_dir: &Path, work_tree: &Path) -> Result<Vec<PathBuf>, ConfigUnread> {
    places_the_repository_config_names_with_writable_roots(git_dir, work_tree, None)
}

fn places_the_repository_config_names_with_writable_roots(git_dir: &Path, work_tree: &Path, writable_roots: Option<&[PathBuf]>) -> Result<Vec<PathBuf>, ConfigUnread> {
    let key = (git_dir.to_path_buf(), work_tree.to_path_buf());
    let kept = CONFIG_READS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&key).cloned();
    if let Some(kept) = kept
        && kept.stamps.iter().all(|(path, stamp)| stamp_of(path) == *stamp) {
        if let Some(held) = CONFIG_READS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_mut(&key) { held.used = std::time::Instant::now(); }
        return where_they_lead_with_writable_roots(&kept.places, &kept.read_as_data, work_tree, writable_roots);
    }
    let started = std::time::SystemTime::now();
    let (places, read_from, read_as_data) = read_the_places_the_repository_config_names(git_dir, work_tree)?;
    let common = git_pointer(&git_dir.join("commondir")).map(|common| git_dir.join(common.trim()));
    let stamps: Vec<(PathBuf, Stamp)> = ["config", "config.worktree", "HEAD", "commondir"].iter().map(|name| git_dir.join(name))
        .chain(common.into_iter().flat_map(|common| [common.join("config"), common.join("config.worktree")]))
        .chain(read_from)
        .map(|path| { let stamp = stamp_of(&path); (path, stamp) }).collect();
    let changed_while_read = stamps.iter().any(|(_, stamp)| too_fresh_to_keep(*stamp, started));
    if !changed_while_read {
        let mut kept = CONFIG_READS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if kept.len() >= CONFIG_READS_KEPT && !kept.contains_key(&key)
            && let Some(oldest) = kept.iter().min_by_key(|(_, read)| read.used).map(|(oldest, _)| oldest.clone()) {
            kept.remove(&oldest);
        }
        kept.insert(key, ConfigRead { stamps, places: places.clone(), read_as_data: read_as_data.clone(), used: std::time::Instant::now() });
    }
    where_they_lead_with_writable_roots(&places, &read_as_data, work_tree, writable_roots)
}

fn configuration_link_routes(path: &Path, popped: &mut Vec<PathBuf>) -> Result<Vec<(PathBuf, PathBuf)>, ConfigUnread> {
    let refuse = |why: &str| ConfigUnread::UnsafeRoute(format!("{}: {why}", path.display()));
    if !path.is_absolute() || path.components().count() > 64 { return Err(refuse("the configuration path exceeds the bounded absolute component walk")); }
    let mut pending: std::collections::VecDeque<_> = path.components().map(|part| part.as_os_str().to_os_string()).collect();
    let mut walked = PathBuf::new();
    let mut routes = Vec::new();
    let mut followed = 0;
    let mut work = 0;
    while let Some(part) = pending.pop_front() {
        work += 1;
        if work > 4096 { return Err(refuse("the configuration link graph exceeds the bounded walk")); }
        match Path::new(&part).components().next() {
            Some(Component::CurDir) | None => {}
            Some(Component::ParentDir) => { popped.push(walked.clone()); walked.pop(); }
            Some(Component::Normal(name)) => {
                walked.push(name);
                if walked.components().count() > 64 { return Err(refuse("the configuration link graph exceeds the component limit")); }
                match std::fs::symlink_metadata(&walked) {
                    Ok(entry) if entry.file_type().is_symlink() => {
                        followed += 1;
                        if followed > 40 { return Err(refuse("the configuration link graph exceeds the link limit")); }
                        routes.push((walked.clone(), walked.join(pending.iter().collect::<PathBuf>())));
                        let target = std::fs::read_link(&walked).map_err(|_| refuse("a configuration link could not be read"))?;
                        if target.components().count() > 64 { return Err(refuse("a configuration link exceeds the component limit")); }
                        walked.pop();
                        for part in target.components().map(|part| part.as_os_str().to_os_string()).collect::<Vec<_>>().into_iter().rev() { pending.push_front(part); }
                    }
                    Err(why) if why.kind() != std::io::ErrorKind::NotFound && why.raw_os_error() != Some(libc::ENOTDIR) => return Err(refuse("a configuration component could not be inspected")),
                    _ => {}
                }
            }
            Some(part) => walked.push(part.as_os_str()),
        }
    }
    Ok(routes)
}

pub(crate) const CONFIGURED_VENV_NOTICE: &[u8] = b"Git configuration names a virtual environment interpreter, so the whole virtual environment is read-only for this call, including pyvenv.cfg and installed files under that root. Confined pip, uv and venv rebuilds need a call the operator explicitly approves.\n";

pub(crate) fn configured_virtual_environment_at(root: &Path) -> Result<bool, ConfigUnread> {
    match std::fs::symlink_metadata(root.join("pyvenv.cfg")) {
        Ok(metadata) if metadata.is_file() => Ok(true),
        Ok(_) => Err(ConfigUnread::UnsafeRoute(format!("virtual environment marker {} is not a direct regular file; the operator must restore a regular pyvenv.cfg or explicitly approve the intended call", root.join("pyvenv.cfg").display()))),
        Err(why) if why.kind() == std::io::ErrorKind::NotFound || why.raw_os_error() == Some(libc::ENOTDIR) => Ok(false),
        Err(why) => Err(ConfigUnread::UnsafeRoute(format!("virtual environment marker {} could not be inspected: {why}; the operator must restore directory access", root.join("pyvenv.cfg").display()))),
    }
}

pub(crate) const CONFIGURED_RUNTIME_PREFIX_NOTICE: &[u8] = b"Git configuration names an interpreter inside a conda or Python runtime prefix, so the whole prefix is read-only for this call, including conda-meta, lib and installed packages under that root. Confined conda, pip and uv changes to that runtime need a call the operator explicitly approves.\n";

fn a_runtime_marker(marker: &Path) -> Result<bool, ConfigUnread> {
    match std::fs::symlink_metadata(marker) {
        Ok(metadata) if metadata.is_dir() => Ok(true),
        Ok(_) => Err(ConfigUnread::UnsafeRoute(format!("runtime prefix marker {} is not a direct directory; the operator must restore a real directory there or explicitly approve the intended call", marker.display()))),
        Err(why) if why.kind() == std::io::ErrorKind::NotFound || why.raw_os_error() == Some(libc::ENOTDIR) => Ok(false),
        Err(why) => Err(ConfigUnread::UnsafeRoute(format!("runtime prefix marker {} could not be inspected: {why}; the operator must restore directory access", marker.display()))),
    }
}

fn a_python_library_name(name: &str) -> bool {
    name.strip_prefix("python").is_some_and(|version| {
        let mut parts = version.split('.');
        let major = parts.next().unwrap_or_default();
        let minor = parts.next();
        !major.is_empty() && major.chars().all(|digit| digit.is_ascii_digit()) && minor.is_none_or(|minor| !minor.is_empty() && minor.chars().all(|digit| digit.is_ascii_digit())) && parts.next().is_none()
    })
}

fn runtime_prefix_markers(root: &Path) -> Result<Vec<PathBuf>, ConfigUnread> {
    let mut markers = Vec::new();
    if a_runtime_marker(&root.join("conda-meta"))? { markers.push(root.join("conda-meta")); }
    if !a_runtime_marker(&root.join("lib"))? { return Ok(markers); }
    let listed = std::fs::read_dir(root.join("lib")).map_err(|why| ConfigUnread::UnsafeRoute(format!("runtime library folder {} could not be listed: {why}; the operator must restore directory access", root.join("lib").display())))?;
    for entry in listed.take(4096) {
        let entry = entry.map_err(|why| ConfigUnread::UnsafeRoute(format!("runtime library folder {} could not be listed: {why}; the operator must restore directory access", root.join("lib").display())))?;
        if entry.file_name().to_str().is_some_and(a_python_library_name) && a_runtime_marker(&entry.path())? { markers.push(entry.path()); }
    }
    Ok(markers)
}

pub(crate) fn configured_runtime_prefix_at(root: &Path) -> Result<bool, ConfigUnread> {
    Ok(!runtime_prefix_markers(root)?.is_empty())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RuntimeRoot { VirtualEnvironment, Prefix }

fn the_runtime_root_of(bin: &Path, launched_names: &[&std::ffi::OsStr]) -> Result<Option<(PathBuf, RuntimeRoot)>, ConfigUnread> {
    if bin.file_name().is_none_or(|name| name != "bin") { return Ok(None); }
    let Some(root) = bin.parent() else { return Ok(None) };
    if configured_virtual_environment_at(root)? { return Ok(Some((root.to_path_buf(), RuntimeRoot::VirtualEnvironment))); }
    let an_interpreter = launched_names.iter().any(|name| name.to_str().is_some_and(crate::sandbox::classifier::names_a_non_shell_interpreter));
    if an_interpreter && configured_runtime_prefix_at(root)? { return Ok(Some((root.to_path_buf(), RuntimeRoot::Prefix))); }
    Ok(None)
}

fn where_they_lead_with_writable_roots(places: &[PathBuf], read_as_data: &[PathBuf], work_tree: &Path, writable_roots: Option<&[PathBuf]>) -> Result<Vec<PathBuf>, ConfigUnread> {
    let read_as_data: std::collections::HashSet<&PathBuf> = read_as_data.iter().collect();
    let mut selected = Vec::new();
    let mut popped = Vec::new();
    for place in places {
        let walked = resolve_as_the_kernel_walks(place).map_err(|why| ConfigUnread::UnsafeRoute(why.to_string()))?;
        let launched = !read_as_data.contains(place);
        let launched_names: Vec<&std::ffi::OsStr> = [place.file_name(), walked.file_name()].into_iter().flatten().collect();
        let runtime = match place.parent() {
            Some(bin) if launched => the_runtime_root_of(bin, &launched_names)?,
            _ => None,
        };
        let virtual_environment = match runtime {
            Some((root, kind)) => Some((resolve_as_the_kernel_walks(&root).map_err(|why| ConfigUnread::UnsafeRoute(why.to_string()))?, kind)),
            None => None,
        };
        let mut sources = vec![walked.clone()];
        let mut the_whole_root = true;
        if let Some((root, kind)) = &virtual_environment {
            let grants: Vec<PathBuf> = writable_roots.map_or_else(|| vec![work_tree.to_path_buf()], <[PathBuf]>::to_vec);
            let inside: Vec<&PathBuf> = grants.iter().filter(|writable| writable.starts_with(root)).collect();
            let freezes_root = writable_roots.map_or_else(|| work_tree == root, |roots| roots.iter().any(|writable| writable == root || writable.starts_with(root)));
            match kind {
                RuntimeRoot::VirtualEnvironment if freezes_root => return Err(ConfigUnread::UnsafeRoute("protecting this configured virtual environment would make an entire writable grant read-only; the operator must explicitly approve pip, uv or venv rebuilds for this call".to_string())),
                RuntimeRoot::Prefix if !inside.is_empty() => {
                    the_whole_root = false;
                    let mut markers = runtime_prefix_markers(root)?;
                    markers.push(root.join("bin"));
                    for writable in &inside {
                        if let Some(marker) = markers.iter().find(|marker| writable.starts_with(marker)) {
                            return Err(ConfigUnread::UnsafeRoute(format!("the writable grant {} lies inside {}, part of the runtime a Git setting launches its interpreter from, so protecting that runtime would make the whole grant read-only; the operator works on a project outside the runtime or explicitly approves the intended call", writable.display(), marker.display())));
                        }
                    }
                    sources.extend(markers);
                }
                _ => sources.push(root.clone()),
            }
        }
        let runtime_root = virtual_environment.map(|(root, _)| root);
        let virtual_environment = runtime_root.clone().filter(|_| the_whole_root);
        let missing = std::fs::symlink_metadata(&walked).is_err_and(|why| why.kind() == std::io::ErrorKind::NotFound);
        for (entry, route) in configuration_link_routes(place, &mut popped)? {
            if entry.starts_with(work_tree) || writable_roots.is_some_and(|roots| roots.iter().any(|root| entry.starts_with(root))) {
                let writable = writable_roots.map_or_else(|| entry.starts_with(work_tree), |roots| roots.iter().any(|root| entry.starts_with(root)));
                if !missing && writable {
                    let target_writable = writable_roots.map_or_else(|| walked.starts_with(work_tree), |roots| roots.iter().any(|root| walked.starts_with(root) || root.starts_with(&walked)));
                    let parent = entry.parent().ok_or_else(|| ConfigUnread::UnsafeRoute("a configured redirect has no parent".to_string()))?;
                    let runtime_boundary = if launched && the_whole_root { the_runtime_root_of(parent, &launched_names)?.map(|(root, _)| root) } else { None };
                    let boundary = runtime_boundary.as_deref().unwrap_or(parent);
                    let freezes_root = writable_roots.map_or_else(|| work_tree == boundary, |roots| roots.iter().any(|root| root == boundary || root.starts_with(boundary)));
                    if target_writable && !runtime_root.as_ref().is_some_and(|root| walked.starts_with(root)) { return Err(ConfigUnread::UnsafeRoute(format!("{} is reached through the link {}, and the program it leads to is inside the project, where a sandboxed run could change what Git later runs; the operator points the setting that names it at a program installed outside the project (for example `npx prettier` rather than `node_modules/.bin/prettier`), or removes that setting (`git config --show-origin --list` shows which one, and `git config --unset <key>` removes it)", place.display(), entry.display()))); }
                    if freezes_root { return Err(ConfigUnread::UnsafeRoute(format!("{} reaches an existing configured target through writable redirect {}", place.display(), entry.display()))); }
                    sources.push(boundary.to_path_buf());
                }
                if missing {
                    sources.push(place.clone());
                    sources.push(route);
                }
            }
        }
        if let Some(root) = &virtual_environment { sources.retain(|source| source == root || !source.starts_with(root)); }
        let mut seen = std::collections::BTreeSet::new();
        sources.retain(|source| seen.insert(source.clone()));
        for source in sources {
            if source.starts_with(work_tree) { selected.push(source); continue; }
            let Some(roots) = writable_roots else { continue; };
            for root in roots {
                if source.starts_with(root) { selected.push(source.clone()); }
                else if root.starts_with(&source) { selected.push(root.clone()); }
            }
        }
    }
    let default_roots = [work_tree.to_path_buf()];
    let roots = writable_roots.unwrap_or(&default_roots);
    let intrinsic = git_automation_folders_for_repository(work_tree, the_repository_with_writable_roots(work_tree, writable_roots));
    for directory in popped {
        let writable = roots.iter().any(|root| directory.starts_with(root));
        let pinned = roots.contains(&directory)
            || selected.iter().chain(&intrinsic).any(|source| source.starts_with(&directory) || directory.starts_with(source));
        if writable && !pinned {
            return Err(ConfigUnread::UnsafeRoute(format!("The configured route pops writable directory {}, which is outside the pinned protection chain. The operator must name a route without that writable parent step or explicitly approve the intended call.", directory.display())));
        }
    }
    Ok(selected)
}

fn the_repository_config_listed(git_dir: &Path, work_tree: &Path) -> std::process::Command {
    let mut command = std::process::Command::new("/usr/bin/git");
    command.env_clear().env("PATH", "/usr/bin:/bin").env("HOME", std::env::var_os("HOME").unwrap_or_else(|| "/nonexistent".into())).env("LC_ALL", "C")
        .env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(["-c", "safe.directory=*"]).arg(format!("--git-dir={}", git_dir.display()))
        .args(["config", "-z", "--list", "--includes", "--show-origin"])
        .current_dir(work_tree);
    command
}

pub(crate) fn submodule_urls_the_work_tree_names(work_tree: &Path) -> Option<Vec<String>> {
    match std::fs::symlink_metadata(work_tree.join(".gitmodules")) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(Vec::new()),
        Ok(found) if found.file_type().is_file() => {}
        _ => return None,
    }
    let listed = || {
        let mut command = std::process::Command::new("/usr/bin/git");
        command.env_clear().env("PATH", "/usr/bin:/bin").env("HOME", "/nonexistent").env("LC_ALL", "C")
            .env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args(["-c", "safe.directory=*", "config", "-z", "--file", ".gitmodules", "--list"])
            .current_dir(work_tree);
        command
    };
    let output = crate::sandbox::run::RepositoryMetadataRead::selected(work_tree)
        .and_then(|metadata| crate::sandbox::run::bounded_repository_config_read(listed(), metadata))
        .or_else(|_| crate::sandbox::run::bounded_repository_config_inventory_compatible(listed())).ok()?;
    if output.timed_out || output.stdout.len() >= crate::sandbox::run::OUTPUT_KEPT_BYTES || output.exit_code != Some(0) { return None; }
    Some(String::from_utf8_lossy(&output.stdout).split('\0').filter_map(|entry| {
        let (key, value) = entry.split_once('\n')?;
        let key = key.to_ascii_lowercase();
        (key.starts_with("submodule.") && key.ends_with(".url")).then(|| format!("{key}={}", value.trim()))
    }).collect())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConfiguredCommandApproval {
    pub(crate) key: String,
    pub(crate) cause: String,
    pub(crate) remedy: String,
    shadowed: Vec<PathBuf>,
}

impl std::fmt::Display for ConfiguredCommandApproval {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "{} {}", self.cause, self.remedy)
    }
}

impl std::error::Error for ConfiguredCommandApproval {}

impl ConfiguredCommandApproval {
    pub(crate) fn a_write_to(&self, place: &Path) -> bool {
        self.shadowed.iter().any(|shadowed| place == shadowed || place.starts_with(shadowed))
    }
}

enum PythonImport { Module(String), Code }

fn a_plain_python_import_from_its_cwd(value: &str) -> Option<PythonImport> {
    let text = value.trim();
    let text = text.strip_prefix('!').unwrap_or(text).trim_start();
    let plain = |word: &str| !word.chars().any(|letter| matches!(letter, '\'' | '"' | '\\' | '$' | '`' | ';' | '|' | '&' | '(' | ')' | '<' | '>' | '*' | '?' | '[' | '{' | '~' | '='));
    let mut words = text.split_whitespace().take_while(|word| *word != "#");
    let first = words.next()?;
    let first = first.strip_prefix('"').and_then(|word| word.strip_suffix('"')).or_else(|| first.strip_prefix('\'').and_then(|word| word.strip_suffix('\''))).unwrap_or(first);
    let program = Some(first).filter(|word| plain(word))?.rsplit('/').next()?;
    if !program.starts_with("python") || !crate::sandbox::classifier::names_a_non_shell_interpreter(program) { return None; }
    while let Some(word) = words.next() {
        let cluster = word.strip_prefix('-').filter(|rest| !rest.is_empty() && !rest.starts_with('-') && plain(&word.replace('=', "")))?;
        for (at, flag) in cluster.char_indices() {
            match flag {
                'I' | 'P' => return None,
                'm' => {
                    let module = match &cluster[at + 1..] { "" => words.next().filter(|word| plain(word))?, rest => rest };
                    let top = module.split('.').next().filter(|top| !top.is_empty() && top.chars().all(|letter| letter.is_ascii_alphanumeric() || letter == '_'))?;
                    return Some(PythonImport::Module(top.to_string()));
                }
                'c' => return Some(PythonImport::Code),
                'W' | 'X' => { if cluster[at + 1..].is_empty() { words.next().filter(|word| plain(&word.replace('=', "")))?; } break; }
                'b' | 'B' | 'd' | 'E' | 'i' | 'O' | 'q' | 's' | 'S' | 'u' | 'v' | 'x' => {}
                _ => return None,
            }
        }
    }
    None
}

pub(crate) fn a_configured_python_import_the_work_tree_supplies(cwd: &Path) -> Option<ConfiguredCommandApproval> {
    let (git_dir, work_tree) = the_repository_of(cwd)?;
    if !work_tree.starts_with(cwd) { return None; }
    let (settings, _) = settings_that_run_code_or_name_a_place(&git_dir, &work_tree).ok()?;
    settings.iter().find_map(|setting| {
        let (key, value) = setting.split_once('=')?;
        if a_config_value_names_a_place(key) != Some(false) || key.starts_with("alias.") && !value.trim_start().starts_with('!') { return None; }
        let program = value.trim().trim_start_matches('!').split_whitespace().next().unwrap_or_default().to_string();
        let (cause, shadowed) = match a_plain_python_import_from_its_cwd(value)? {
            PythonImport::Module(module) => (
                format!("Git setting `{key}` runs `{program} -m {module}` from the top of the work tree, where Python imports first, so a `{module}.py` or `{module}/` this call writes there would run as the operator the next time Git runs that setting."),
                vec![work_tree.join(format!("{module}.py")), work_tree.join(&module)],
            ),
            PythonImport::Code => (
                format!("Git setting `{key}` runs `{program} -c` from the top of the work tree, where Python imports first, so a module this call writes there would run as the operator the next time Git runs that setting."),
                vec![work_tree.clone()],
            ),
        };
        Some(ConfiguredCommandApproval {
            key: key.to_string(),
            cause,
            remedy: format!("Approve this call only if it should be able to write there. The operator can end this question by adding `-P` (Python 3.11 or later) or `-I` after the interpreter in `{key}` (`git config --show-origin {key}` shows where it is set)."),
            shadowed,
        })
    })
}

fn where_git_finds_an_include(value: &str, named_in: &Path) -> Option<PathBuf> {
    if value.is_empty() { return None; }
    if let Some(rest) = value.strip_prefix("~/") { return std::env::var_os("HOME").map(|home| PathBuf::from(home).join(rest)); }
    let named = Path::new(value);
    Some(if named.is_absolute() { named.to_path_buf() } else { named_in.parent()?.join(named) })
}

pub(crate) type SettingsAndTheirFiles = (std::collections::BTreeSet<String>, std::collections::BTreeSet<PathBuf>);

pub(crate) fn settings_that_run_code_or_name_a_place(git_dir: &Path, work_tree: &Path) -> Result<SettingsAndTheirFiles, ConfigUnread> {
    let not_started = |error: std::io::Error| ConfigUnread::NotStarted(error.kind(), error.to_string());
    let output = crate::sandbox::run::RepositoryMetadataRead::selected(git_dir).map_err(&not_started)
        .and_then(|metadata| crate::sandbox::run::bounded_repository_config_read(the_repository_config_listed(git_dir, work_tree), metadata).map_err(&not_started))
        .or_else(|_| crate::sandbox::run::bounded_repository_config_inventory_compatible(the_repository_config_listed(git_dir, work_tree)).map_err(not_started))?;
    if output.timed_out { return Err(ConfigUnread::TimedOut); }
    if output.stdout.len() >= crate::sandbox::run::OUTPUT_KEPT_BYTES { return Err(ConfigUnread::TooLarge); }
    if output.exit_code != Some(0) { return Err(ConfigUnread::Refused(output.exit_code, what_git_said(&output.stderr))); }
    let text = String::from_utf8_lossy(&output.stdout);
    let fields: Vec<&str> = text.split('\0').collect();
    let mut files: std::collections::BTreeSet<PathBuf> = fields.chunks(2).filter_map(|pair| pair.first()?.strip_prefix("file:").map(|origin| work_tree.join(origin))).collect();
    files.extend(fields.chunks(2).filter_map(|pair| {
        let origin = work_tree.join(pair.first()?.strip_prefix("file:")?);
        let (key, value) = pair.get(1)?.split_once('\n')?;
        let key = key.to_ascii_lowercase();
        (key.starts_with("include") && key.ends_with(".path")).then(|| where_git_finds_an_include(value.trim(), &origin))?
    }));
    let settings = fields.chunks(2).filter_map(|pair| {
        let (key, value) = pair.get(1)?.split_once('\n')?;
        let key = key.to_ascii_lowercase();
        (a_config_value_names_a_place(&key).is_some() || a_config_value_redirects_where_git_connects(&key) || a_config_value_says_where_fetch_and_push_go(&key)).then(|| format!("{key}={}", value.trim()))
    }).collect();
    Ok((settings, files))
}

type ConfigInventory = (Vec<PathBuf>, Vec<PathBuf>, Vec<PathBuf>);

fn read_the_places_the_repository_config_names(git_dir: &Path, work_tree: &Path) -> Result<ConfigInventory, ConfigUnread> {
    #[cfg(test)]
    CONFIG_READS_RUN.with(|run| run.set(run.get() + 1));
    let command = || the_repository_config_listed(git_dir, work_tree);
    let not_started = |error: std::io::Error| ConfigUnread::NotStarted(error.kind(), error.to_string());
    let scoped = crate::sandbox::run::RepositoryMetadataRead::selected(git_dir).map_err(&not_started)
        .and_then(|metadata| crate::sandbox::run::bounded_repository_config_read(command(), metadata).map_err(&not_started))
        .and_then(|output| repository_config_inventory_from_output(output, git_dir, work_tree));
    match scoped {
        Ok(inventory) => Ok(inventory),
        Err(error @ (ConfigUnread::TimedOut | ConfigUnread::TooLarge)) => Err(error),
        Err(_) => {
            let output = crate::sandbox::run::bounded_repository_config_inventory_compatible(command()).map_err(not_started)?;
            repository_config_inventory_from_output(output, git_dir, work_tree)
        }
    }
}

fn repository_config_inventory_from_output(output: crate::sandbox::run::Completed, git_dir: &Path, work_tree: &Path) -> Result<ConfigInventory, ConfigUnread> {
    if output.timed_out { return Err(ConfigUnread::TimedOut); }
    if output.stdout.len() >= crate::sandbox::run::OUTPUT_KEPT_BYTES { return Err(ConfigUnread::TooLarge); }
    if output.exit_code != Some(0) { return Err(ConfigUnread::Refused(output.exit_code, what_git_said(&output.stderr))); }
    let text = String::from_utf8_lossy(&output.stdout);
    let fields: Vec<&str> = text.split('\0').collect();
    let a_file_was_read = fields.chunks(2).any(|pair| pair.first().is_some_and(|origin| origin.starts_with("file:")));
    let the_config_holds_something = match std::fs::metadata(git_dir.join("config")) {
        Ok(found) => found.len() > 0,
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    };
    if !a_file_was_read && the_config_holds_something { return Err(ConfigUnread::Skipped(what_git_said(&output.stderr))); }
    let mut read_from = Vec::new();
    let mut seen_read_from = std::collections::HashSet::new();
    let named_places: Vec<_> = fields.chunks(2).filter_map(|pair| {
        let origin = pair.first()?.strip_prefix("file:")?;
        let (key, value) = pair.get(1)?.split_once('\n')?;
        let value = value.trim();
        let origin_file = work_tree.join(origin);
        if seen_read_from.insert(origin_file.clone()) { read_from.push(origin_file); }
        let lower_key = key.to_ascii_lowercase();
        let names_an_include = lower_key.starts_with("include") && lower_key.ends_with(".path");
        let names_a_path = a_config_value_names_a_place(&lower_key)?;
        let expands_as_git_path = CONFIG_PATH_KEYS.contains(&lower_key.as_str()) || lower_key.starts_with("includeif.") && lower_key.ends_with(".path");
        let named = if names_a_path { value.to_string() } else { configured_program_path(value)? };
        let origin = work_tree.join(origin);
        let base = match key.to_ascii_lowercase().starts_with("include") { true => origin.parent().unwrap_or(work_tree), false => work_tree };
        let launched = !(matches!(lower_key.as_str(), "include.path" | "core.attributesfile" | "core.excludesfile") || lower_key.starts_with("includeif.") && lower_key.ends_with(".path"));
        Some((named, base.to_path_buf(), names_an_include, expands_as_git_path, launched))
    }).collect();
    let mut places = Vec::new();
    let mut read_as_data = Vec::new();
    let mut launched_places = std::collections::HashSet::new();
    let mut seen_places = std::collections::HashSet::new();
    let mut seen_data = std::collections::HashSet::new();
    for (named, base, names_an_include, expands_as_git_path, launched) in named_places {
        let named = if expands_as_git_path { named.strip_prefix(":(optional)").unwrap_or(&named) } else { &named };
        if expands_as_git_path && named.starts_with('~') && named != "~" && !named.starts_with("~/") { return Err(ConfigUnread::UnsafeRoute(format!("typed Git path {named} uses an unsupported user home; the operator must use an absolute path or the current account home before retrying"))); }
        let absolute = if expands_as_git_path && let Some(tail) = named.strip_prefix("~/").or_else(|| (named == "~").then_some("")) {
            let home = std::env::var_os("HOME").filter(|home| Path::new(home).is_absolute()).ok_or_else(|| ConfigUnread::UnsafeRoute("HOME is unset, empty or relative; the operator must set the real absolute HOME before reading a home-relative Git path".to_string()))?;
            PathBuf::from(home).join(tail)
        } else if expands_as_git_path && let Some(tail) = named.strip_prefix("%(prefix)/") {
            Path::new("/usr").join(tail)
        } else if Path::new(named).is_absolute() { PathBuf::from(named) } else { base.join(named) };
        if names_an_include && seen_read_from.insert(absolute.clone()) { read_from.push(absolute.clone()); }
        if launched { launched_places.insert(absolute.clone()); } else if seen_data.insert(absolute.clone()) { read_as_data.push(absolute.clone()); }
        if seen_places.insert(absolute.clone()) { places.push(absolute); }
    }
    read_as_data.retain(|place| !launched_places.contains(place));
    Ok((places, read_from, read_as_data))
}

pub(crate) fn git_marker_in(folder: &Path) -> std::io::Result<Option<PathBuf>> {
    let marker = folder.join(".git");
    let result = match std::fs::symlink_metadata(&marker) {
        Ok(metadata) if metadata.file_type().is_symlink() => match marker.canonicalize() {
            Err(error) if matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => Ok(None),
            Err(error) => Err(error),
            Ok(_) => Ok(Some(marker.clone())),
        },
        Ok(_) => Ok(Some(marker.clone())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    };
    result.map_err(|error: std::io::Error| std::io::Error::new(error.kind(), format!("Git marker protection could not inspect {}: {error}. The operator must stop repository writers and restore a stable regular marker or directory and fix its access permissions before retrying, or explicitly approve the intended call.", marker.display())))
}

fn foreign_marker_outside_writable_roots(marker: &Path, writable_roots: &[PathBuf]) -> bool {
    std::fs::symlink_metadata(marker).is_ok() && !the_operator_or_root_owns(marker)
        && !writable_roots.iter().any(|root| marker.starts_with(root))
}

#[cfg(test)]
pub(crate) fn git_marker(cwd: &Path) -> std::io::Result<Option<PathBuf>> {
    git_marker_with_writable_roots(cwd, &[cwd.to_path_buf()])
}

pub(crate) fn git_marker_with_writable_roots(cwd: &Path, writable_roots: &[PathBuf]) -> std::io::Result<Option<PathBuf>> {
    for ancestor in cwd.ancestors() {
        let marker = ancestor.join(".git");
        if foreign_marker_outside_writable_roots(&marker, writable_roots) { return Ok(None); }
        if let Some(marker) = git_marker_in(ancestor)? { return Ok(Some(marker)); }
    }
    Ok(None)
}

fn the_repository_of(cwd: &Path) -> Option<(PathBuf, PathBuf)> {
    the_repository_with_writable_roots(cwd, None)
}

fn the_repository_with_writable_roots(cwd: &Path, writable_roots: Option<&[PathBuf]>) -> Option<(PathBuf, PathBuf)> {
    for ancestor in cwd.ancestors() {
        let marker = ancestor.join(".git");
        if writable_roots.is_some_and(|roots| foreign_marker_outside_writable_roots(&marker, roots)) { return None; }
        if marker.is_dir() { return Some((marker, ancestor.to_path_buf())); }
        if marker.is_file() {
            let named = git_pointer(&marker)?;
            return Some((ancestor.join(named.trim().strip_prefix("gitdir:")?.trim()), ancestor.to_path_buf()));
        }
    }
    None
}

fn places_this_repository_config_names(cwd: &Path) -> Result<Vec<PathBuf>, ConfigUnread> {
    places_the_selected_repository_config_names(the_repository_of(cwd))
}

fn places_the_selected_repository_config_names(repository: Option<(PathBuf, PathBuf)>) -> Result<Vec<PathBuf>, ConfigUnread> {
    places_the_selected_repository_config_names_with_writable_roots(repository, None)
}

fn places_the_selected_repository_config_names_with_writable_roots(repository: Option<(PathBuf, PathBuf)>, writable_roots: Option<&[PathBuf]>) -> Result<Vec<PathBuf>, ConfigUnread> {
    match repository.and_then(|(git_dir, work_tree)| Some((git_dir.canonicalize().ok()?, work_tree.canonicalize().ok()?))) {
        Some((git_dir, work_tree)) if git_dir.join("HEAD").is_file() => match writable_roots {
            Some(roots) => places_the_repository_config_names_with_writable_roots(&git_dir, &work_tree, Some(roots)),
            None => places_the_repository_config_names(&git_dir, &work_tree),
        },
        _ => Ok(Vec::new()),
    }
}

pub(crate) fn git_automation_roots_when_read(cwd: &Path) -> Result<Vec<PathBuf>, ConfigUnread> {
    git_automation_roots_for_repository(cwd, the_repository_of(cwd))
}

pub(crate) struct GitAutomationInventory {
    pub(crate) roots: Vec<PathBuf>,
    pub(crate) alias_targets: Vec<PathBuf>,
}

impl GitAutomationInventory {
    pub(crate) fn fixed(roots: Vec<PathBuf>) -> Self {
        let alias_targets = roots.clone();
        Self { roots, alias_targets }
    }
}

#[cfg(test)]
pub(crate) fn git_automation_roots_with_writable_roots_when_read(cwd: &Path, writable_roots: &[PathBuf]) -> Result<Vec<PathBuf>, ConfigUnread> {
    git_automation_inventory_with_writable_roots_when_read(cwd, writable_roots).map(|inventory| inventory.roots)
}

pub(crate) fn git_automation_inventory_with_writable_roots_when_read(cwd: &Path, writable_roots: &[PathBuf]) -> Result<GitAutomationInventory, ConfigUnread> {
    let selected = the_repository_with_writable_roots(cwd, Some(writable_roots));
    if selected.is_some() { return git_automation_inventory_for_repository(cwd, selected, Some(writable_roots)); }
    let inventory = git_automation_inventory_for_repository(cwd, the_repository_of(cwd), Some(writable_roots))?;
    let clip = |sources: Vec<PathBuf>| sources.into_iter().flat_map(|source| writable_roots.iter().filter_map(move |root| {
        if source.starts_with(root) { Some(source.clone()) } else if root.starts_with(&source) { Some(root.clone()) } else { None }
    })).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    Ok(GitAutomationInventory { roots:clip(inventory.roots), alias_targets:clip(inventory.alias_targets) })
}

fn git_automation_roots_for_repository(cwd: &Path, repository: Option<(PathBuf, PathBuf)>) -> Result<Vec<PathBuf>, ConfigUnread> {
    git_automation_roots_for_repository_with_writable_roots(cwd, repository, None)
}

fn git_automation_roots_for_repository_with_writable_roots(cwd: &Path, repository: Option<(PathBuf, PathBuf)>, writable_roots: Option<&[PathBuf]>) -> Result<Vec<PathBuf>, ConfigUnread> {
    git_automation_inventory_for_repository(cwd, repository, writable_roots).map(|inventory| inventory.roots)
}

fn git_automation_inventory_for_repository(cwd: &Path, repository: Option<(PathBuf, PathBuf)>, writable_roots: Option<&[PathBuf]>) -> Result<GitAutomationInventory, ConfigUnread> {
    let named = match writable_roots {
        Some(roots) => places_the_selected_repository_config_names_with_writable_roots(repository.clone(), Some(roots))?,
        None => places_the_selected_repository_config_names(repository.clone())?,
    };
    let mut inventory = intrinsic_git_automation_inventory(cwd, repository.clone());
    for source in work_tree_automation_roots(repository).into_iter().chain(named) {
        inventory.alias_targets.push(source.clone());
        inventory.roots.push(source);
    }
    Ok(inventory)
}

pub(crate) fn git_automation_roots(cwd: &Path) -> Vec<PathBuf> {
    git_automation_roots_when_read(cwd).unwrap_or_else(|_| git_automation_folders(cwd))
}

fn work_tree_automation_roots(repository: Option<(PathBuf, PathBuf)>) -> Vec<PathBuf> {
    repository.and_then(|(_, root)| root.canonicalize().ok()).into_iter().flat_map(|root| {
        WORK_TREE_FILES_GIT_TOOLS_ACT_ON.iter().filter_map(|name| root.join(name).canonicalize().ok())
            .filter(|source| source.starts_with(&root)).collect::<Vec<_>>()
    }).collect()
}

const GIT_AUTOMATION_NAMES: &[(&str, bool)] = &[
    ("config", false),
    ("config.worktree", false),
    ("hooks", false),
    ("info", false),
    ("commondir", false),
    ("gitdir", false),
    ("modules", false),
    ("worktrees", false),
    ("remotes", false),
    ("branches", false),
    ("shallow", true),
    ("rebase-merge", true),
    ("rebase-apply", true),
    ("sequencer", true),
    ("packed-refs", false),
    ("refs/replace", false),
    ("objects/info/commit-graph", true),
    ("objects/info/commit-graphs", true),
];

fn git_automation_names() -> impl Iterator<Item = &'static str> {
    GIT_AUTOMATION_NAMES.iter().map(|(name, _)| *name)
}

pub(crate) fn git_operation_state_name(path: &Path) -> bool {
    GIT_AUTOMATION_NAMES.iter().any(|(name, operation_state)| *operation_state && path.ends_with(name))
}

pub(crate) fn git_automation_folders(cwd: &Path) -> Vec<PathBuf> {
    git_automation_folders_for_repository(cwd, the_repository_of(cwd))
}

pub(crate) fn intrinsic_git_automation_with_writable_roots(cwd: &Path, writable_roots: &[PathBuf]) -> GitAutomationInventory {
    let selected = the_repository_with_writable_roots(cwd, Some(writable_roots));
    if selected.is_some() { return intrinsic_git_automation_inventory(cwd, selected); }
    let inventory = intrinsic_git_automation_inventory(cwd, the_repository_of(cwd));
    let clip = |sources: Vec<PathBuf>| sources.into_iter().flat_map(|source| writable_roots.iter().filter_map(move |root| {
        if source.starts_with(root) { Some(source.clone()) } else if root.starts_with(&source) { Some(root.clone()) } else { None }
    })).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    GitAutomationInventory { roots: clip(inventory.roots), alias_targets: clip(inventory.alias_targets) }
}

fn git_automation_folders_for_repository(cwd: &Path, repository: Option<(PathBuf, PathBuf)>) -> Vec<PathBuf> {
    intrinsic_git_automation_inventory(cwd, repository).roots
}

fn intrinsic_git_automation_inventory(cwd: &Path, repository: Option<(PathBuf, PathBuf)>) -> GitAutomationInventory {
    let roots: Vec<PathBuf> = repository.map(|(git_dir, _)| git_dir).into_iter().collect();
    let mut directories = Vec::new();
    for root in roots {
        if let Ok(root) = root.canonicalize() {
            if let Some(common) = git_pointer(&root.join("commondir"))
                && let Ok(common) = root.join(common.trim()).canonicalize() { directories.push(common); }
            directories.push(root);
        }
    }
    directories.sort(); directories.dedup();
    let entries: Vec<(PathBuf, bool)> = directories.into_iter().filter(|root| root.starts_with(cwd) || root.join("HEAD").is_file() && root.join("objects").is_dir()).flat_map(|root| {
        let moved_aside = crate::storage::listing::HeldFolder::opened_and_listed(&root).map(|(folder, names)| names.into_iter().flatten()
            .filter(|name| name.as_encoded_bytes().starts_with(git_registry::QUARANTINE.as_bytes()))
            .filter(|name| folder.kind_of_entry(name).is_ok_and(|kind| kind.is_dir() && !kind.is_symlink()))
            .take(QUARANTINE_FOLDERS_LOOKED_AT)
            .filter_map(|name| root.join(&name).canonicalize().ok()).filter(|moved| moved.parent() == Some(root.as_path())).collect::<Vec<_>>()).unwrap_or_default();
        GIT_AUTOMATION_NAMES.iter().filter_map(|(name, _)| root.join(name).canonicalize().ok().map(|path| {
            let alias = !matches!(*name, "shallow" | "objects/info/commit-graph" | "objects/info/commit-graphs");
            (path, alias)
        })).chain(moved_aside.into_iter().map(|path| (path, true))).collect::<Vec<_>>()
    }).collect();
    let roots = entries.iter().map(|(path, _)| path.clone()).collect();
    let alias_targets = entries.into_iter().filter_map(|(path, alias)| alias.then_some(path)).collect();
    GitAutomationInventory { roots, alias_targets }
}

const QUARANTINE_FOLDERS_LOOKED_AT: usize = 4096;

const WORK_TREE_FILES_GIT_TOOLS_ACT_ON: [&str; 2] = [".lfsconfig", ".pre-commit-config.yaml"];

pub(crate) fn git_automation_place(path: &Path, cwd: &Path) -> bool {
    let absolute = if path.is_absolute() { path.to_path_buf() } else { cwd.join(path) };
    let lexical = absolute.components().collect::<Vec<_>>();
    if lexical.iter().enumerate().any(|(index, part)| {
        if !part.as_os_str().to_str().is_some_and(|name| crate::projects::tree_check::spells(name, ".git")) { return false; }
        let tail = &lexical[index + 1..];
        let tail: PathBuf = tail.iter().map(|part| part.as_os_str()).collect();
        tail.as_os_str().is_empty() || tail.components().next().is_some_and(|first| first.as_os_str().as_encoded_bytes().starts_with(git_registry::QUARANTINE.as_bytes())) || git_automation_names().any(|name| {
            let protected = Path::new(name);
            tail.starts_with(protected) || protected.file_name().is_some_and(|name| name == "commit-graph")
                && protected.parent().and_then(|parent| tail.strip_prefix(parent).ok()).and_then(|rest| rest.components().next())
                    .is_some_and(|part| part.as_os_str().as_encoded_bytes().starts_with(protected.file_name().unwrap().as_encoded_bytes()))
        })
    }) { return true; }
    let source = resolve_as_the_kernel_walks(&absolute).unwrap_or_else(|_| absolute.clone());
    if has_shared_file_name(&source) { return true; }
    if [&absolute, &source].iter().any(|place| place.file_name().and_then(|name| name.to_str()).is_some_and(|name| WORK_TREE_FILES_GIT_TOOLS_ACT_ON.iter().any(|file| crate::projects::tree_check::spells(name, file)))) { return true; }
    let Ok(config_named) = places_this_repository_config_names(cwd) else { return true; };
    if git_automation_folders(cwd).iter().chain(config_named.iter()).any(|target| source.starts_with(target) || target.starts_with(&source)) { return true; }
    cwd.ancestors().any(|root| git_automation_names().any(|name| {
        let target = resolve_as_the_kernel_walks(&root.join(".git").join(name)).unwrap_or_else(|_| root.join(".git").join(name));
        source.starts_with(&target) || target.starts_with(&source)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_planted_commit_graph_is_git_automation() {
        let root = crate::storage::scratch::root().join(format!("commit-graph-place-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".git/objects/info/commit-graphs")).unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(root.join(".git/objects/info/commit-graph"), "").unwrap();
        let root = root.canonicalize().unwrap();
        let seen: Vec<_> = [".git/objects/info/commit-graph", ".git/objects/info/commit-graphs/graph-0.graph", ".git/objects/info/packs", ".git/objects/ab/cdef", "objects/info/commit-graph"].iter().map(|path| git_automation_place(Path::new(path), &root)).collect();
        let roots = git_automation_roots(&root);
        let mounted = roots.contains(&root.join(".git/objects/info/commit-graph")) && roots.contains(&root.join(".git/objects/info/commit-graphs"));
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!((seen, mounted), (vec![true, true, false, false, false], true), "a write to the commit-graph, which can hide a commit from git log, was not taken as Git automation");
    }

    #[test]
    fn a_planted_rebase_or_sequencer_todo_is_git_automation() {
        let root = crate::storage::scratch::root().join(format!("todo-place-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".git/objects")).unwrap();
        std::fs::create_dir_all(root.join(".git/rebase-merge")).unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let root = root.canonicalize().unwrap();
        let seen: Vec<_> = [".git/rebase-merge/git-rebase-todo", ".git/rebase-apply/next", ".git/sequencer/todo", "rebase-merge/git-rebase-todo", "docs/sequencer/todo", ".git/description"].iter().map(|path| git_automation_place(Path::new(path), &root)).collect();
        let mounted = git_automation_roots(&root).contains(&root.join(".git/rebase-merge"));
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!((seen, mounted), (vec![true, true, true, false, false, false], true), "a write to a rebase or sequencer todo, whose exec lines the operator's git runs on --continue, was not taken as Git automation");
    }

    #[test]
    fn only_real_moved_aside_folders_of_the_git_folder_are_bound_read_only() {
        let root = crate::storage::scratch::root().join(format!("quarantine-roots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".git/objects")).unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let root = root.canonicalize().unwrap();
        let real = root.join(".git").join(format!("{}1-1", git_registry::QUARANTINE));
        std::fs::create_dir(&real).unwrap();
        for (name, target) in [("up", ".."), ("here", "."), ("outside", "/tmp")] {
            std::os::unix::fs::symlink(target, root.join(".git").join(format!("{}{name}", git_registry::QUARANTINE))).unwrap();
        }
        let roots = git_automation_roots(&root);
        let written = git_automation_place(&root.join(".git").join(format!("{}2-2/x", git_registry::QUARANTINE)), &root);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(roots.contains(&real) && written, "the control failed: a real moved-aside folder was not protected: {roots:?}");
        assert!(!roots.iter().any(|bound| *bound == root || *bound == root.join(".git") || bound.starts_with("/tmp") && !bound.starts_with(&root)), "a link named like a moved-aside folder made a wider place read-only: {roots:?}");
    }

    #[test]
    fn a_planted_shallow_file_is_git_automation() {
        let root = crate::storage::scratch::root().join(format!("shallow-place-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".git/objects")).unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let root = root.canonicalize().unwrap();
        let seen: Vec<_> = [".git/shallow", "sub/../.git/shallow", "shallow", "src/shallow", ".git/objects/pack"].iter().map(|path| git_automation_place(Path::new(path), &root)).collect();
        std::fs::write(root.join(".git/shallow"), "").unwrap();
        let mounted = git_automation_roots(&root).contains(&root.join(".git/shallow"));
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!((seen, mounted), (vec![true, true, false, false, false], true), "a write to .git/shallow, which cuts the history git shows, was not taken as Git automation");
    }

    #[test]
    fn a_file_git_lfs_or_pre_commit_acts_on_in_the_work_tree_is_git_automation() {
        let root = crate::storage::scratch::root().join(format!("work-tree-tool-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::os::unix::fs::symlink(".lfsconfig", root.join("pointer")).unwrap();
        let root = root.canonicalize().unwrap();
        let place = |path: &str| git_automation_place(Path::new(path), &root);
        let missed: Vec<_> = [".lfsconfig", ".pre-commit-config.yaml", "sub/.lfsconfig", ".LFSConfig", "pointer"].into_iter().filter(|path| !place(path)).collect();
        let ordinary: Vec<_> = ["lfsconfig", ".lfsconfig.bak", "pre-commit-config.yaml", "sub/notes.md", "src/main.rs"].into_iter().filter(|path| place(path)).collect();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(ordinary.is_empty(), "the control failed: an ordinary project file was taken as Git automation: {ordinary:?}");
        assert!(missed.is_empty(), "a write to a work-tree file Git LFS or pre-commit acts on, which can send the operator's push to a planted server or run a planted hook at their commit, was not taken as Git automation: {missed:?}");
    }

    #[test]
    fn an_ancestor_git_file_naming_a_folder_that_is_no_repository_is_not_mounted() {
        let root = crate::storage::scratch::root().join(format!("enclosing-gitfile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let secret = root.join("secrets");
        std::fs::create_dir_all(&secret).unwrap();
        std::fs::write(secret.join("id_rsa"), "private").unwrap();
        let planted = root.join("planted");
        std::fs::create_dir_all(planted.join("proj")).unwrap();
        std::fs::write(planted.join(".git"), format!("gitdir: {}\n", secret.display())).unwrap();
        let real = root.join("real");
        std::fs::create_dir_all(real.join("proj")).unwrap();
        let made = std::process::Command::new("/usr/bin/git").args(["init", "--quiet"]).current_dir(&real).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").status().unwrap();
        assert!(made.success(), "the fixture repository was not made");
        let other = root.join("other");
        std::fs::create_dir_all(&other).unwrap();
        let made = std::process::Command::new("/usr/bin/git").args(["init", "--quiet"]).current_dir(&other).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").status().unwrap();
        assert!(made.success(), "the second fixture repository was not made");
        let borrowing = root.join("borrowing");
        std::fs::create_dir_all(borrowing.join("proj")).unwrap();
        std::fs::write(borrowing.join(".git"), format!("gitdir: {}\n", other.join(".git").display())).unwrap();
        let absorbed = root.join("absorbed");
        std::fs::create_dir_all(absorbed.join("proj")).unwrap();
        let module = other.join(".git").join("modules").join("absorbed");
        std::fs::create_dir_all(module.join("objects")).unwrap();
        std::fs::write(module.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(module.join("config"), format!("[core]\n\tbare = false\n\tworktree = {}\n", absorbed.display())).unwrap();
        std::fs::write(absorbed.join(".git"), format!("gitdir: {}\n", module.display())).unwrap();
        let secret = secret.canonicalize().unwrap();
        let real = real.canonicalize().unwrap();
        let other_git = other.join(".git").canonicalize().unwrap();
        let module = module.canonicalize().unwrap();
        let planted_mounts: Vec<PathBuf> = the_enclosing_repository(&planted.join("proj")).into_iter().map(|mount| mount.source).collect();
        let real_mounts: Vec<PathBuf> = the_enclosing_repository(&real.join("proj")).into_iter().map(|mount| mount.source).collect();
        let borrowed_mounts: Vec<PathBuf> = the_enclosing_repository(&borrowing.join("proj")).into_iter().map(|mount| mount.source).collect();
        let absorbed_mounts: Vec<PathBuf> = the_enclosing_repository(&absorbed.join("proj")).into_iter().map(|mount| mount.source).collect();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(!planted_mounts.iter().any(|source| source.starts_with(&secret)), "an ancestor .git file put a folder that is no repository into the Git tool's mounts: {planted_mounts:?}");
        assert!(!borrowed_mounts.iter().any(|source| source.starts_with(&other_git)), "an ancestor .git file put another repository, which does not point back at it, into the Git tool's mounts: {borrowed_mounts:?}");
        assert!(absorbed_mounts.contains(&module), "the control failed: an absorbed submodule whose core.worktree points back at its work tree was not mounted: {absorbed_mounts:?}");
        assert!(real_mounts.contains(&real) && real_mounts.contains(&real.join(".git")), "the control failed: a real enclosing repository was not mounted: {real_mounts:?}");
    }

    #[test]
    fn existing_work_tree_automation_files_are_mount_roots() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("work-tree automation mount roots", Some(&reason), "crates/resolute/ops/verify-sandbox-in-container.sh after the operator frees scratch space");
            return;
        }
        let project = Project::new("work-tree-mounts");
        let root = project.root();
        fs::create_dir_all(root.join(".git/objects")).unwrap();
        fs::create_dir_all(root.join(".git/refs/heads")).unwrap();
        fs::write(root.join(".git/HEAD"), "ref: refs/heads/branch\n").unwrap();
        fs::write(root.join(".git/config"), "[core]\n\tbare = false\n").unwrap();
        let ordinary = root.join("notes");
        fs::write(&ordinary, "ordinary").unwrap();
        for name in WORK_TREE_FILES_GIT_TOOLS_ACT_ON { fs::write(root.join(name), "fixture").unwrap(); }
        let roots = git_automation_roots_when_read(&root).unwrap();
        let nested = git_automation_roots_when_read(&root.join("src")).unwrap();
        assert!(roots.contains(&root.join(".git/config")), "existing metadata control was not inventoried");
        assert!(!roots.contains(&ordinary), "ordinary work-tree file became an automation mount");
        let missing: Vec<_> = WORK_TREE_FILES_GIT_TOOLS_ACT_ON.into_iter().filter(|name| !roots.contains(&root.join(name)) || !nested.contains(&root.join(name))).collect();
        let outside = Project::new("outside-work-tree-mounts");
        let target = outside.root().join("payload");
        fs::write(&target, "outside").unwrap();
        for name in WORK_TREE_FILES_GIT_TOOLS_ACT_ON {
            fs::remove_file(root.join(name)).unwrap();
            std::os::unix::fs::symlink(&target, root.join(name)).unwrap();
        }
        let linked = git_automation_roots_when_read(&root).unwrap();
        assert!(!linked.contains(&target), "an outside-pointing work-tree file added a mount");
        assert!(linked.contains(&root.join(".git/config")), "outside links suppressed the metadata control");
        eprintln!("measured existing metadata, ordinary-file and outside-link controls at root and nested cwd");
        assert!(missing.is_empty(), "existing work-tree automation files missing read-only mount roots: {missing:?}");
    }

    #[test]
    fn a_project_file_the_repository_config_runs_is_git_automation() {
        let root = crate::storage::scratch::root().join(format!("config-named-places-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("/usr/bin/git").args(args).current_dir(&root).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
            assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
        };
        git(&["init", "--quiet"]);
        for (key, value) in [("core.hooksPath", ".githooks"), ("include.path", "../.gitconfig"), ("filter.fixture.clean", "./scripts/clean.sh %f"), ("core.fsmonitor", "tools/monitor.sh"), ("alias.go", "!./bin/go.sh --fast"), ("difftool.fixture.path", "bin/difftool"), ("core.gitProxy", "./tools/proxy.sh"), ("remote.origin.uploadpack", "./tools/up.sh"), ("remote.origin.receivepack", "./tools/recv.sh"), ("submodule.lib.update", "!./tools/sub.sh"), ("submodule.other.update", "checkout")] {
            git(&["config", "--local", key, value]);
        }
        std::fs::write(root.join(".gitconfig"), "[diff \"fixture\"]\n\ttextconv = ./conv.sh\n").unwrap();
        std::fs::create_dir_all(root.join("scripts")).unwrap();
        std::fs::write(root.join("scripts/clean.sh"), "#!/bin/sh\n").unwrap();
        let root = root.canonicalize().unwrap();
        let named = [".gitconfig", ".githooks/pre-commit", "scripts/clean.sh", "tools/monitor.sh", "bin/go.sh", "bin/difftool", "conv.sh", "tools/proxy.sh", "tools/up.sh", "tools/recv.sh", "tools/sub.sh"];
        let missed: Vec<_> = named.iter().filter(|path| !git_automation_place(Path::new(path), &root)).collect();
        let ordinary: Vec<_> = ["src/main.rs", "README.md", "scripts/other.sh", "checkout", "tools/other.sh"].into_iter().filter(|path| git_automation_place(Path::new(path), &root)).collect();
        let roots = git_automation_roots(&root);
        let mounted = [root.join(".gitconfig"), root.join("scripts/clean.sh")].iter().all(|path| roots.contains(path));
        std::fs::remove_dir_all(&root).unwrap();
        assert!(missed.is_empty() && ordinary.is_empty() && mounted, "named places missed {missed:?}; ordinary files taken as automation {ordinary:?}; existing named files among the read-only roots {mounted}");
    }

    #[test]
    fn a_repository_config_that_cannot_be_read_asks_every_write_in_the_project() {
        let root = crate::storage::scratch::root().join(format!("config-unreadable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("/usr/bin/git").args(args).current_dir(&root).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
            assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
        };
        git(&["init", "--quiet"]);
        git(&["config", "--local", "core.hooksPath", "tools/hooks"]);
        let root = root.canonicalize().unwrap();
        let elsewhere = root.join("no-repository");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let readable = (git_automation_place(Path::new("tools/hooks/pre-commit"), &root), git_automation_place(Path::new("src/main.rs"), &root));
        let config = root.join(".git/config");
        let mut broken = std::fs::read_to_string(&config).unwrap();
        broken.push_str("[core\n");
        std::fs::write(&config, broken).unwrap();
        let unreadable = (git_automation_place(Path::new("tools/hooks/pre-commit"), &root), git_automation_place(Path::new("src/main.rs"), &root));
        std::fs::remove_dir_all(root.join(".git")).unwrap();
        let no_repository = git_automation_place(Path::new("src/main.rs"), &elsewhere);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(readable, (true, false), "the control failed: a readable config's hooks path was not taken as Git automation, or an ordinary file was");
        assert_eq!(unreadable, (true, true), "a write in a repository whose config could not be read was not asked, so a place the config names went unprotected");
        assert!(!no_repository, "an ordinary write outside any repository was asked");
    }

    #[test]
    fn a_config_file_stamped_within_a_coarse_clocks_last_seconds_is_not_kept() {
        let now = std::time::SystemTime::now();
        let second = i64::try_from(now.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()).unwrap();
        let stamped = |modified: i64, changed: i64| Some((0, 0, 0, modified, 0, changed, 0));
        assert!(!too_fresh_to_keep(stamped(second - 10, second - 10), now), "the control failed: a config last changed 10 seconds ago was not kept");
        assert!(!too_fresh_to_keep(None, now), "the control failed: an absent include target was taken as freshly changed");
        assert!(too_fresh_to_keep(stamped(second, second), now), "a config stamped in the current whole second, as a coarse-clock filesystem stamps a rewrite of the same length, was kept");
        assert!(too_fresh_to_keep(stamped(second - 1, second - 10), now), "a config modified one whole second ago was kept");
        assert!(too_fresh_to_keep(stamped(second - 10, second - 2), now), "a config whose inode changed two whole seconds ago was kept");
    }

    #[test]
    fn a_repository_config_is_read_once_until_a_file_it_came_from_changes() {
        let root = crate::storage::scratch::root().join(format!("config-read-once-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("first")).unwrap();
        std::fs::create_dir_all(root.join("second")).unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("/usr/bin/git").args(args).current_dir(&root).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
            assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
        };
        git(&["init", "--quiet"]);
        git(&["config", "--local", "core.hooksPath", "tools/hooks"]);
        git(&["config", "--local", "core.attributesFile", "linked/attributes"]);
        git(&["config", "--local", "include.path", "../extra.gitconfig"]);
        std::os::unix::fs::symlink("first", root.join("linked")).unwrap();
        let root = root.canonicalize().unwrap();
        let settle = || std::thread::sleep(std::time::Duration::from_secs(A_COARSE_CLOCK_SECONDS.unsigned_abs() + 1));
        let runs = || CONFIG_READS_RUN.with(std::cell::Cell::get);
        let place = |path: &str| git_automation_place(Path::new(path), &root);
        settle();
        let before = runs();
        let repeated = (0..3).map(|_| place("tools/hooks/pre-commit")).collect::<Vec<_>>();
        let read_for_three = runs() - before;
        std::fs::remove_file(root.join("linked")).unwrap();
        std::os::unix::fs::symlink("second", root.join("linked")).unwrap();
        let relinked = (place("second/attributes"), place("first/attributes"));
        std::fs::write(root.join("extra.gitconfig"), "[core]\n\tfsmonitor = ./tools/monitor.sh\n").unwrap();
        settle();
        let included = place("tools/monitor.sh");
        git(&["config", "--local", "core.hooksPath", "other/hooks"]);
        settle();
        let changed = (place("other/hooks/pre-commit"), place("tools/hooks/pre-commit"));
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(repeated, vec![true, true, true], "the control failed: the config's hooks path was not taken as Git automation");
        assert_eq!(read_for_three, 1, "three checks in an unchanged repository ran the repository config read {read_for_three} times");
        assert_eq!(relinked, (true, false), "a link the config names was followed as it was when the config was read, not as it is now");
        assert!(included, "a file the config includes was created and the read kept before it was used");
        assert_eq!(changed, (true, false), "a change to the repository config was not seen");
    }

    #[test]
    fn a_git_that_could_not_be_started_is_told_with_the_fix_for_why() {
        let told = |kind: std::io::ErrorKind| ConfigUnread::NotStarted(kind, std::io::Error::from(kind).to_string()).cause_and_fix();
        let mut failed = Vec::new();
        for (kind, fix, not) in [
            (std::io::ErrorKind::NotFound, "installs git there", "retry"),
            (std::io::ErrorKind::PermissionDenied, "makes it executable", "installs git"),
            (std::io::ErrorKind::WouldBlock, "raises this account's process limit", "installs git"),
            (std::io::ErrorKind::OutOfMemory, "Retrying when it is quieter works", "installs git"),
            (std::io::ErrorKind::Other, "resolute doctor", "installs git"),
        ] {
            let said = told(kind);
            if !said.contains(fix) || said.contains(not) { failed.push(format!("{kind:?}: {said}")); }
        }
        assert!(failed.is_empty(), "a git that could not be started was told a fix that does not match why: {failed:#?}");
    }

    #[test]
    fn a_full_config_read_cache_lets_go_of_its_oldest_read_and_keeps_the_rest() {
        let root = crate::storage::scratch::root().join(format!("config-read-full-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let made = std::process::Command::new("/usr/bin/git").args(["init", "--quiet"]).current_dir(&root).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").status().unwrap();
        assert!(made.success(), "the fixture repository was not made");
        let root = root.canonicalize().unwrap();
        let filler = |at: usize| (PathBuf::from(format!("/nonexistent/filler-{}-{at}", std::process::id())), PathBuf::from("/nonexistent"));
        let another_rows_read = (PathBuf::from(format!("/nonexistent/another-row-{}", std::process::id())), PathBuf::from("/nonexistent"));
        let filled = {
            let mut kept = CONFIG_READS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            kept.insert(another_rows_read.clone(), ConfigRead { stamps: Vec::new(), places: Vec::new(), read_as_data: Vec::new(), used: std::time::Instant::now() });
            let long_ago = std::time::Instant::now();
            for at in 0..CONFIG_READS_KEPT { kept.insert(filler(at), ConfigRead { stamps: Vec::new(), places: Vec::new(), read_as_data: Vec::new(), used: long_ago }); }
            kept.len()
        };
        std::thread::sleep(std::time::Duration::from_secs(A_COARSE_CLOCK_SECONDS.unsigned_abs() + 1));
        let runs = || CONFIG_READS_RUN.with(std::cell::Cell::get);
        let before = runs();
        let asked = git_automation_place(Path::new("src/main.rs"), &root);
        let after_one = runs() - before;
        let again = git_automation_place(Path::new("src/main.rs"), &root);
        let after_two = runs() - before;
        let (fillers_left, held) = {
            let kept = CONFIG_READS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            ((0..CONFIG_READS_KEPT).filter(|at| kept.contains_key(&filler(*at))).count(), kept.len())
        };
        {
            let mut kept = CONFIG_READS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            for at in 0..CONFIG_READS_KEPT { kept.remove(&filler(at)); }
            kept.remove(&another_rows_read);
        }
        std::fs::remove_dir_all(&root).unwrap();
        assert!(!asked && !again && after_one == 1, "the control failed: an ordinary project file was taken as Git automation, or the repository config was not read once ({after_one})");
        assert_eq!(after_two, 1, "a read kept in a full cache was not used for the next check");
        assert!(fillers_left >= CONFIG_READS_KEPT / 2, "a full cache dropped {} of its {CONFIG_READS_KEPT} kept reads to keep one more, so every repository's config is read again", CONFIG_READS_KEPT - fillers_left);
        assert!(held <= filled, "a full cache grew from {filled} to {held} entries when a read was added, so it is not bounded");
    }

    #[test]
    fn granted_existing_external_hook_paths_follow_each_cached_call_scope() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("granted existing external configuration targets", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let fixture = Project::new("external-config-grants");
        let work_tree = fixture.root().join("project");
        let outer = fixture.root().join("external-tools");
        let hooks = outer.join("hooks");
        let hook = hooks.join("pre-commit");
        fs::create_dir(&work_tree).unwrap();
        fs::create_dir_all(&hooks).unwrap();
        fs::write(&hook, "existing hook control").unwrap();
        let git = |args: &[&str]| {
            let done = std::process::Command::new("/usr/bin/git").args(args).current_dir(&work_tree).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
            assert!(done.status.success(), "{args:?}: {}", String::from_utf8_lossy(&done.stderr));
        };
        git(&["init", "-q"]);
        git(&["config", "core.hooksPath", hooks.to_str().unwrap()]);
        std::thread::sleep(std::time::Duration::from_secs(A_COARSE_CLOCK_SECONDS.unsigned_abs() + 1));
        let before = CONFIG_READS_RUN.with(std::cell::Cell::get);
        let first = git_automation_roots_with_writable_roots_when_read(&work_tree, std::slice::from_ref(&work_tree)).unwrap();
        let granted: Vec<_> = [outer, hooks.clone(), hook.clone()].into_iter().map(|grant| {
            let roots = git_automation_roots_with_writable_roots_when_read(&work_tree, &[work_tree.clone(), grant.clone()]).unwrap();
            (grant, roots)
        }).collect();
        let last = git_automation_roots_with_writable_roots_when_read(&work_tree, std::slice::from_ref(&work_tree)).unwrap();
        let reads = CONFIG_READS_RUN.with(std::cell::Cell::get) - before;
        assert!(!first.iter().chain(&last).any(|source| source.starts_with(&hooks) || hooks.starts_with(source)), "ungranted external hook directory became visible");
        for (grant, roots) in granted {
            let expected = if grant.starts_with(&hooks) { &grant } else { &hooks };
            assert!(roots.contains(expected), "explicit external grant lost its hook protection: {grant:?}: {roots:?}");
            assert!(!roots.iter().any(|source| !source.starts_with(&work_tree) && !source.starts_with(&grant)), "external hook inventory widened its grant: {grant:?}: {roots:?}");
        }
        assert_eq!(reads, 1, "raw cached config was not reused across differing grant scopes");
    }

    use std::fs;

    #[test]
    fn git_automation_resolves_links_and_worktree_metadata() {
        if crate::sandbox::disk::free_bytes_near(&crate::storage::scratch::root()).unwrap() < 10_500_000_000 {
            crate::enforcement::stood_down("Git metadata resolution rows", Some("scratch has less than 10.5 GB free"), "these rows after the operator frees scratch space");
            return;
        }
        let project = Project::new("git-automation");
        let metadata = project.dir.join("metadata");
        std::fs::create_dir_all(metadata.join("hooks")).unwrap();
        std::fs::create_dir_all(metadata.join("info")).unwrap();
        std::fs::write(metadata.join("config"), "original").unwrap();
        let marker = project.dir.join(".git");
        std::os::unix::fs::symlink(&metadata, &marker).unwrap();
        assert!(git_automation_roots(&project.dir).contains(&metadata.join("config")));
        std::fs::remove_file(&marker).unwrap();
        std::fs::write(&marker, "gitdir: metadata\n").unwrap();
        assert!(git_automation_roots(&project.dir).contains(&metadata.join("hooks")));
        let git_file = project.dir.join("git-file");
        std::fs::rename(&marker, &git_file).unwrap();
        std::os::unix::fs::symlink(&git_file, &marker).unwrap();
        assert!(git_automation_roots(&project.dir).contains(&metadata.join("config")));
        std::fs::remove_file(&marker).unwrap();
        let local = project.dir.join("local-metadata");
        std::fs::create_dir(&local).unwrap();
        std::fs::write(local.join("commondir"), "../metadata\n").unwrap();
        std::fs::write(&marker, "gitdir: local-metadata\n").unwrap();
        assert!(git_automation_roots(&project.dir).contains(&metadata.join("info")));
        assert!(git_automation_place(&metadata.join("config"), &project.dir));
        assert!(!git_automation_place(&project.dir.join("notes.txt"), &project.dir));
    }

    #[test]
    fn packed_refs_resolution_covers_every_metadata_route() {
        if crate::sandbox::disk::free_bytes_near(&crate::storage::scratch::root()).unwrap() < 10_500_000_000 {
            crate::enforcement::stood_down("Packed refs resolution", Some("scratch has less than 10.5 GB free"), "these rows after the operator frees scratch space");
            return;
        }
        let project = Project::new("packed-refs");
        let marker = project.dir.join(".git");
        fs::create_dir(&marker).unwrap();
        let packed = marker.join("packed-refs");
        fs::write(&packed, "fixture").unwrap();
        assert!(git_automation_roots(&project.dir).contains(&packed), "ordinary metadata root missed packed refs");
        assert!(git_automation_place(&packed, &project.dir));
        assert!(!git_automation_place(&marker.join("description"), &project.dir));
        let repository = Project::new("packed-common");
        let common = repository.dir.join("metadata");
        fs::rename(&marker, &common).unwrap();
        fs::create_dir(common.join("objects")).unwrap();
        fs::write(common.join("HEAD"), "ref: refs/heads/branch\n").unwrap();
        let local = project.dir.join("local");
        fs::create_dir(&local).unwrap();
        fs::write(local.join("commondir"), format!("{}\n", common.display())).unwrap();
        fs::write(&marker, "gitdir: local\n").unwrap();
        assert!(git_automation_roots(&project.dir).contains(&common.join("packed-refs")), "common metadata root missed packed refs");
        assert!(git_automation_place(&common.join("packed-refs"), &project.dir));
        assert!(!git_automation_place(&common.join("description"), &project.dir));
        let outside = Project::new("outside-packed-refs");
        assert!(git_automation_place(&outside.dir.join(".git/packed-refs"), &project.dir), "lexical outside metadata missed packed refs");
        assert!(!git_automation_place(&outside.dir.join(".git/description"), &project.dir));
        fs::remove_file(&marker).unwrap();
        let alias = project.dir.join("alias");
        std::os::unix::fs::symlink(&marker, &alias).unwrap();
        fs::create_dir(&marker).unwrap();
        assert!(git_automation_place(&alias.join("packed-refs"), &project.dir), "resolved missing metadata missed packed refs");
        assert!(!git_automation_place(&alias.join("description"), &project.dir));
        eprintln!("measured packed refs roots, common metadata, lexical outside and ancestor fallback with ordinary controls");
    }

    fn inventory_probe_output(command: &mut std::process::Command) -> std::process::Output {
        command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        let mut child = super::inventory_gate_processes::Owned::adopt(command.spawn().unwrap());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while child.try_wait().unwrap().is_none() && std::time::Instant::now() < deadline { std::thread::sleep(std::time::Duration::from_millis(10)); }
        assert!(child.try_wait().unwrap().is_some(), "the configuration probe exceeded its process bound");
        child.output().unwrap()
    }

    fn inventory_probe_git(project: &Path, args: &[&str]) -> std::process::Output {
        let output = inventory_probe_output(std::process::Command::new("/usr/bin/git").args(args).current_dir(project)
            .env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env_remove("GIT_DIR").env_remove("GIT_WORK_TREE"));
        assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
        output
    }

    #[test]
    fn repository_config_inventory_survives_an_unavailable_metadata_boundary() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("configuration inventory without a metadata boundary", Some(&reason), "this gate after the operator frees scratch space");
            return;
        }
        let measured = std::time::Instant::now();
        let fixture = Project::new("inventory-without-metadata-boundary");
        let root = fixture.root();
        inventory_probe_git(&root, &["init", "-q"]);
        inventory_probe_git(&root, &["config", "core.hooksPath", "guarded/hooks"]);
        assert!(read_the_places_the_repository_config_names(&root.join(".git"), &root).is_ok(), "the ordinary config read control failed");
        let unavailable = crate::sandbox::run::repository_metadata_unavailable_scoped();
        let result = read_the_places_the_repository_config_names(&root.join(".git"), &root);
        let ordinary_is_automation = git_automation_place(Path::new("src/main.rs"), &root);
        drop(unavailable);
        assert!(read_the_places_the_repository_config_names(&root.join(".git"), &root).is_ok(), "restoring the boundary probe lost the control");
        let (places, _, _) = result.expect("configuration discovery must retain main compatibility without Landlock ABI three");
        assert!(places.contains(&root.join("guarded/hooks")) && !ordinary_is_automation, "an unavailable metadata boundary promoted an ordinary write to Git automation");
        eprintln!("measured available, unavailable and restored metadata-boundary config inventory in {:?}", measured.elapsed());
    }

    #[test]
    fn repository_config_inventory_reads_a_real_linked_worktree_without_extra_grants() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("linked-worktree configuration inventory", Some(&reason), "this gate after the operator frees scratch space");
            return;
        }
        let measured = std::time::Instant::now();
        let fixture = Project::new("inventory-linked-worktree");
        let main = fixture.root().join("main");
        let linked = fixture.root().join("linked");
        fs::create_dir(&main).unwrap();
        inventory_probe_git(&main, &["init", "-q"]);
        fs::write(main.join("tracked"), "tracked control").unwrap();
        inventory_probe_git(&main, &["add", "tracked"]);
        inventory_probe_git(&main, &["-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid", "commit", "-qm", "initial"]);
        inventory_probe_git(&main, &["config", "core.hooksPath", "guarded/hooks"]);
        inventory_probe_git(&main, &["worktree", "add", "-q", "--detach", linked.to_str().unwrap()]);
        assert_eq!(inventory_probe_git(&linked, &["config", "--get", "core.hooksPath"]).stdout, b"guarded/hooks\n");
        let (metadata, worktree) = the_repository_of(&linked).unwrap();
        let result = read_the_places_the_repository_config_names(&metadata.canonicalize().unwrap(), &worktree.canonicalize().unwrap());
        let (places, read_from, _) = result.expect("a linked worktree must read its real common configuration without a grant");
        assert!(places.contains(&linked.join("guarded/hooks")));
        assert!(read_from.contains(&main.join(".git/config")));
        eprintln!("measured real linked-worktree config and common-directory inventory with host Git control in {:?}", measured.elapsed());
    }

    #[test]
    fn repository_config_inventory_reads_an_external_include_without_a_project_grant() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("external include configuration inventory", Some(&reason), "this gate after the operator frees scratch space");
            return;
        }
        let measured = std::time::Instant::now();
        let fixture = Project::new("inventory-external-include");
        let project = fixture.root().join("project");
        let shared = fixture.root().join("shared");
        fs::create_dir(&project).unwrap(); fs::create_dir(&shared).unwrap();
        let include = shared.join("team.gitconfig");
        fs::write(&include, "[core]\nhooksPath = guarded/hooks\n").unwrap();
        inventory_probe_git(&project, &["init", "-q"]);
        inventory_probe_git(&project, &["config", "include.path", include.to_str().unwrap()]);
        assert_eq!(inventory_probe_git(&project, &["config", "--get", "core.hooksPath"]).stdout, b"guarded/hooks\n");
        let (places, read_from, _) = read_the_places_the_repository_config_names(&project.join(".git"), &project).expect("a real external include must retain main's configuration-read compatibility");
        assert!(places.contains(&project.join("guarded/hooks")) && read_from.contains(&include));
        eprintln!("measured external include inventory with real unconfined Git control in {:?}", measured.elapsed());
    }

    #[test]
    fn repository_config_inventory_keeps_a_home_repository_available() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("home-repository configuration inventory", Some(&reason), "this gate after the operator frees scratch space");
            return;
        }
        let fixture = Project::new("inventory-home-repository");
        let home = fixture.root().join("home");
        fs::create_dir_all(home.join(".resolute")).unwrap();
        fs::write(home.join(".resolute/private-control"), "private control").unwrap();
        let output = inventory_probe_output(std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tools::paths::tests::repository_config_inventory_home_child", "--ignored", "--nocapture"])
            .env("HOME", &home).env("RESOLUTE_HOME", home.join(".resolute")).env("INVENTORY_HOME_FIXTURE", &home));
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
        assert!(output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"), "home repository child failed: {}", String::from_utf8_lossy(&output.stdout));
    }

    #[test]
    #[ignore = "invoked with its own home and data directory"]
    fn repository_config_inventory_home_child() {
        let measured = std::time::Instant::now();
        let home = PathBuf::from(std::env::var_os("INVENTORY_HOME_FIXTURE").unwrap());
        assert!(crate::sandbox::spawn::checked_session_project(&home).is_err(), "the fixture did not activate the protected home boundary");
        inventory_probe_git(&home, &["init", "-q"]);
        inventory_probe_git(&home, &["config", "core.hooksPath", "guarded/hooks"]);
        assert_eq!(inventory_probe_git(&home, &["config", "--get", "core.hooksPath"]).stdout, b"guarded/hooks\n");
        let (places, _, _) = read_the_places_the_repository_config_names(&home.join(".git"), &home).expect("the internal config-only read must remain available for a home repository");
        assert!(places.contains(&home.join("guarded/hooks")));
        assert_eq!(fs::read(home.join(".resolute/private-control")).unwrap(), b"private control");
        let included = home.join(".gitconfig-work");
        fs::write(&included, "[core]\nhooksPath = guarded/home-hooks\n").unwrap();
        inventory_probe_git(&home, &["config", "include.path", "~/.gitconfig-work"]);
        let (places, read_from, _) = read_the_places_the_repository_config_names(&home.join(".git"), &home).expect("the config reader must resolve explicit home-relative includes against the real HOME");
        assert!(read_from.contains(&included) && places.contains(&home.join("guarded/home-hooks")), "the config reader expanded the include path without reading its settings: {places:?}: {read_from:?}");
        eprintln!("measured home repository compatibility and explicit home-relative include consumption while the ordinary project-home guard remains active in {:?}", measured.elapsed());
    }

    #[test]
    fn configured_executable_first_words_preserve_static_shell_quoting() {
        for (text, expected) in [
            ("'guarded tools/runner' --flag", "guarded tools/runner"),
            ("! 'guarded tools/runner' --flag", "guarded tools/runner"),
            (r#""guarded tools/runner" --flag"#, "guarded tools/runner"),
            (r#"guarded\ tools/runner --flag"#, "guarded tools/runner"),
            (r#""guarded\q/runner" --flag"#, r#"guarded\q/runner"#),
        ] { assert_eq!(configured_program_path(text).as_deref(), Some(expected), "{text}"); }
        for text in ["editor --wait", "$EDITOR/runner", "`program`/runner", "'unclosed/runner"] { assert!(configured_program_path(text).is_none(), "{text}"); }
    }

    #[test]
    fn every_selected_configuration_place_keeps_missing_static_targets() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("all configured missing-place families", Some(&reason), "this filtered library gate after the operator frees space");
            return;
        }
        let fixture = Project::new("missing-config-places");
        let root = fixture.root();
        let init = std::process::Command::new("/usr/bin/git").args(["init", "-q"]).current_dir(&root).output().unwrap();
        assert!(init.status.success());
        fs::create_dir(root.join("guarded tools")).unwrap();
        for (key, path_value) in configured_place_keys_for_test() {
            fs::write(root.join(".git/config"), "[core]\nrepositoryformatversion = 0\n").unwrap();
            let target = root.join("guarded tools/missing");
            let value = if path_value { target.display().to_string() } else { format!("'{}' --flag", target.display()) };
            let configured = std::process::Command::new("/usr/bin/git").args(["config", "--local", &key, &value]).current_dir(&root).output().unwrap();
            assert!(configured.status.success(), "{key}: {}", String::from_utf8_lossy(&configured.stderr));
            assert!(!target.exists());
            for _ in 0..2 {
                let roots = git_automation_roots_when_read(&root).unwrap();
                assert!(roots.contains(&target), "missing target discarded for {key}");
                assert!(roots.contains(&root.join(".git/config")), "existing configuration control disappeared for {key}");
            }
        }
    }

    #[test]
    fn granted_missing_external_hook_paths_follow_each_cached_call_scope() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("granted missing external configuration targets", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let measured = std::time::Instant::now();
        let fixture = Project::new("external-missing-config-grants");
        let work_tree = fixture.root().join("project");
        let outer = fixture.root().join("external-tools");
        let guarded = outer.join("guarded");
        let hooks = guarded.join("missing-hooks");
        fs::create_dir(&work_tree).unwrap();
        fs::create_dir_all(&guarded).unwrap();
        let git = |args: &[&str]| {
            let done = std::process::Command::new("/usr/bin/git").args(args).current_dir(&work_tree).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
            assert!(done.status.success(), "{args:?}: {}", String::from_utf8_lossy(&done.stderr));
        };
        git(&["init", "-q"]);
        git(&["config", "core.hooksPath", hooks.to_str().unwrap()]);
        std::thread::sleep(std::time::Duration::from_secs(A_COARSE_CLOCK_SECONDS.unsigned_abs() + 1));
        let before = CONFIG_READS_RUN.with(std::cell::Cell::get);
        let first = git_automation_roots_with_writable_roots_when_read(&work_tree, std::slice::from_ref(&work_tree)).unwrap();
        let granted: Vec<_> = [outer, guarded].into_iter().map(|grant| {
            let roots = git_automation_roots_with_writable_roots_when_read(&work_tree, &[work_tree.clone(), grant.clone()]).unwrap();
            (grant, roots)
        }).collect();
        let last = git_automation_roots_with_writable_roots_when_read(&work_tree, std::slice::from_ref(&work_tree)).unwrap();
        let reads = CONFIG_READS_RUN.with(std::cell::Cell::get) - before;
        assert!(!hooks.exists() && first.contains(&work_tree.join(".git/config")), "absent and existing controls failed");
        assert!(!first.iter().chain(&last).any(|source| source.starts_with(&hooks) || hooks.starts_with(source)), "ungranted missing external hooks became visible");
        for (grant, roots) in granted {
            assert!(roots.contains(&hooks), "explicit grant lost its absent hook protection: {grant:?}: {roots:?}");
            assert!(!roots.iter().any(|source| !source.starts_with(&work_tree) && !source.starts_with(&grant)), "missing hook inventory widened its grant: {grant:?}: {roots:?}");
        }
        assert_eq!(reads, 1, "raw cached config was not reused across missing-target grant scopes");
        eprintln!("measured missing external hook inventory with cached no-grant and two granted controls in {:?}", measured.elapsed());
    }

    #[test]
    fn missing_configuration_inventory_retains_writable_link_routes_at_their_origin() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("missing configuration link inventory", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let measured = std::time::Instant::now();
        let fixture = Project::new("missing-config-link-routes");
        let root = fixture.root();
        inventory_probe_git(&root, &["init", "-q"]);
        for include in [false, true] {
            let guarded = root.join(if include { "include-guarded" } else { "hooks-guarded" });
            fs::create_dir(&guarded).unwrap();
            let link = root.join(if include { "include-link" } else { "hooks-link" });
            std::os::unix::fs::symlink(&guarded, &link).unwrap();
            let value = if include { "../include-link/missing" } else { "hooks-link/missing" };
            let raw = if include { root.join(".git").join(value) } else { root.join(value) };
            inventory_probe_git(&root, &["config", if include { "include.path" } else { "core.hooksPath" }, value]);
            let roots = git_automation_roots_when_read(&root).unwrap();
            assert!(roots.contains(&guarded.join("missing")), "resolved missing-target control disappeared");
            assert!(roots.contains(&raw), "a writable raw link route disappeared or lost its configuration origin: {raw:?}: {roots:?}");
        }
        eprintln!("measured hook and origin-relative include missing link routes with resolved-target controls in {:?}", measured.elapsed());
    }

    #[test]
    fn configured_virtual_environment_freezes_its_runtime_inputs() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("configured virtual environment inventory", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let fixture = Project::new("configured-virtual-environment");
        let project = fixture.root().join("project");
        let environment = project.join(".venv");
        let outside = fixture.root().join("system-python");
        fs::create_dir_all(environment.join("bin")).unwrap();
        fs::write(&outside, "interpreter").unwrap();
        fs::write(environment.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
        let link = environment.join("bin/python");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let selected = where_they_lead_with_writable_roots(std::slice::from_ref(&link), &[], &project, Some(std::slice::from_ref(&project))).unwrap();
        assert_eq!(selected, vec![environment.clone()], "runtime inputs outside bin remained writable");
        assert!(!selected.contains(&project));
        fs::remove_file(&link).unwrap();
        fs::write(&link, "copied interpreter").unwrap();
        assert_eq!(where_they_lead_with_writable_roots(std::slice::from_ref(&link), &[], &project, Some(std::slice::from_ref(&project))).unwrap(), vec![environment.clone()], "a copied interpreter lost its runtime root");
        fs::remove_file(&link).unwrap();
        fs::write(environment.join("bin/python-core"), "local interpreter").unwrap();
        std::os::unix::fs::symlink("python-core", &link).unwrap();
        assert_eq!(where_they_lead_with_writable_roots(std::slice::from_ref(&link), &[], &project, Some(std::slice::from_ref(&project))).unwrap(), vec![environment.clone()], "an internal interpreter link lost its readonly runtime root");
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        fs::remove_file(environment.join("pyvenv.cfg")).unwrap();
        assert_eq!(where_they_lead_with_writable_roots(std::slice::from_ref(&link), &[], &project, Some(std::slice::from_ref(&project))).unwrap(), vec![environment.join("bin")], "ordinary bin redirect control changed");
        std::os::unix::fs::symlink(&outside, environment.join("pyvenv.cfg")).unwrap();
        assert!(matches!(where_they_lead_with_writable_roots(std::slice::from_ref(&link), &[], &project, Some(std::slice::from_ref(&project))), Err(ConfigUnread::UnsafeRoute(_))), "a redirecting virtual environment marker was accepted");
        eprintln!("measured whole virtual environment selection for external links, copied interpreters and internal links, direct-marker refusal, project output and ordinary bin controls");
    }

    #[test]
    fn a_configured_interpreter_in_a_conda_or_python_prefix_freezes_the_whole_prefix() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("configured runtime prefix inventory", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let fixture = Project::new("configured-runtime-prefix");
        let project = fixture.root().join("project");
        fs::create_dir(&project).unwrap();
        let project = project.canonicalize().unwrap();
        let grant = std::slice::from_ref(&project);
        let prefix = project.join("env");
        let reset = || { let _ = fs::remove_dir_all(&prefix); fs::create_dir_all(prefix.join("bin")).unwrap(); };
        let interpreter = prefix.join("bin/python");
        let selected = |place: &Path| where_they_lead_with_writable_roots(&[place.to_path_buf()], &[], &project, Some(grant));
        let mut wrong = Vec::new();
        reset();
        fs::write(&interpreter, "interpreter").unwrap();
        if selected(&interpreter).unwrap() != vec![interpreter.clone()] { wrong.push("the control failed: with no marker the interpreter was not protected alone".to_string()); }
        fs::create_dir(prefix.join("conda-meta")).unwrap();
        if selected(&interpreter).unwrap() != vec![prefix.clone()] { wrong.push(format!("a conda-meta prefix left lib, .pth and os.py writable: {:?}", selected(&interpreter))); }
        reset();
        fs::write(&interpreter, "interpreter").unwrap();
        fs::create_dir_all(prefix.join("lib/python3.11/site-packages")).unwrap();
        if selected(&interpreter).unwrap() != vec![prefix.clone()] { wrong.push(format!("a lib/python3.11 prefix left its library writable: {:?}", selected(&interpreter))); }
        reset();
        fs::create_dir(prefix.join("conda-meta")).unwrap();
        fs::write(prefix.join("bin/python3.11"), "interpreter").unwrap();
        std::os::unix::fs::symlink("python3.11", &interpreter).unwrap();
        if selected(&interpreter).unwrap() != vec![prefix.clone()] { wrong.push(format!("bin/python linked to bin/python3.11 inside a conda prefix lost the prefix: {:?}", selected(&interpreter))); }
        fs::create_dir_all(prefix.join("lib/python3.11/site-packages")).unwrap();
        let inside_the_library = [prefix.join("lib/python3.11/site-packages")];
        if !matches!(where_they_lead_with_writable_roots(std::slice::from_ref(&interpreter), &[], &project, Some(&inside_the_library)), Err(ConfigUnread::UnsafeRoute(why)) if why.contains("lies inside") && why.contains("operator")) { wrong.push("a write grant inside the prefix's own library was silently frozen or silently left writable".to_string()); }
        let around_the_library = [prefix.join("lib")];
        let held = where_they_lead_with_writable_roots(std::slice::from_ref(&interpreter), &[], &project, Some(&around_the_library)).unwrap();
        if !held.contains(&prefix.join("lib/python3.11")) || held.contains(&prefix.join("lib")) || held.contains(&prefix) { wrong.push(format!("a grant holding the prefix's library did not protect that library alone: {held:?}")); }
        let wide = [fixture.root().canonicalize().unwrap()];
        if where_they_lead_with_writable_roots(std::slice::from_ref(&interpreter), &[], &project, Some(&wide)).unwrap() != vec![prefix.clone()] { wrong.push("a wider write grant around the project did not select the prefix".to_string()); }
        reset();
        fs::create_dir(prefix.join("conda-meta")).unwrap();
        let script = prefix.join("bin/message");
        fs::write(&script, "#!/bin/sh").unwrap();
        if selected(&script).unwrap() != vec![script.clone()] { wrong.push(format!("a program that is not an interpreter froze the whole prefix: {:?}", selected(&script))); }
        fs::write(&interpreter, "interpreter").unwrap();
        if where_they_lead_with_writable_roots(std::slice::from_ref(&interpreter), std::slice::from_ref(&interpreter), &project, Some(grant)).unwrap() != vec![interpreter.clone()] { wrong.push("an interpreter named as data froze the whole prefix".to_string()); }
        reset();
        fs::write(&interpreter, "interpreter").unwrap();
        fs::create_dir_all(fixture.root().join("elsewhere-meta")).unwrap();
        std::os::unix::fs::symlink(fixture.root().join("elsewhere-meta"), prefix.join("conda-meta")).unwrap();
        if !matches!(selected(&interpreter), Err(ConfigUnread::UnsafeRoute(why)) if why.contains("conda-meta") && why.contains("operator")) { wrong.push("a linked conda-meta marker was accepted".to_string()); }
        reset();
        fs::write(&interpreter, "interpreter").unwrap();
        fs::write(prefix.join("lib"), "not a folder").unwrap();
        if !matches!(selected(&interpreter), Err(ConfigUnread::UnsafeRoute(why)) if why.contains("lib") && why.contains("operator")) { wrong.push("a lib marker that is not a directory was accepted".to_string()); }
        reset();
        fs::write(&interpreter, "interpreter").unwrap();
        fs::create_dir_all(prefix.join("lib/node_modules")).unwrap();
        if selected(&interpreter).unwrap() != vec![interpreter.clone()] { wrong.push("a lib folder with no python library proved a runtime prefix".to_string()); }
        for helper in ["python-helpers", "python_bindings", "python", "pythonista", "python3.x", "python3.11.2"] {
            fs::create_dir_all(prefix.join("lib").join(helper)).unwrap();
            if selected(&interpreter).unwrap() != vec![interpreter.clone()] { wrong.push(format!("lib/{helper} proved a runtime prefix")); }
            fs::remove_dir_all(prefix.join("lib").join(helper)).unwrap();
        }
        assert!(wrong.is_empty(), "configured runtime prefixes misjudged: {wrong:#?}");
        eprintln!("measured conda-meta, lib/python and internally linked interpreter prefixes, narrow and wide grants, non-interpreter, data-role, linked-marker, non-directory and no-python-library controls");
    }

    #[test]
    fn a_project_inside_a_runtime_prefix_protects_only_the_runtime_parts_it_holds() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("project inside a runtime prefix", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let fixture = Project::new("project-inside-runtime-prefix");
        let root = fixture.root().canonicalize().unwrap();
        let make = |files: &[&str], folders: &[&str]| {
            for folder in folders { fs::create_dir_all(root.join(folder)).unwrap(); }
            for file in files { fs::create_dir_all(root.join(file).parent().unwrap()).unwrap(); fs::write(root.join(file), "interpreter").unwrap(); }
        };
        make(&["usr/bin/python3", "usr/local/bin/python3", "miniconda3/bin/python", "proj/bin/python", "proj/tools/bin/python", "condaproj/bin/python"],
            &["usr/lib/python3.12", "usr/local/lib/python3.12", "usr/local/src/proj", "miniconda3/conda-meta", "miniconda3/lib/python3.12", "miniconda3/work/proj", "proj/lib/python", "proj/tools/lib/python-helpers", "condaproj/conda-meta", "condaproj/lib/python3.12/site-packages", "condaproj/src"]);
        let lead = |place: &str, grant: &str| { let grant = root.join(grant); where_they_lead_with_writable_roots(&[root.join(place)], &[], &grant, Some(std::slice::from_ref(&grant))) };
        let mut wrong = Vec::new();
        for (place, grant, expected) in [
            ("usr/bin/python3", "usr/local/src/proj", vec![]),
            ("usr/local/bin/python3", "usr/local/src/proj", vec![]),
            ("miniconda3/bin/python", "miniconda3/work/proj", vec![]),
            ("proj/bin/python", "proj", vec![root.join("proj/bin/python")]),
            ("proj/tools/bin/python", "proj", vec![root.join("proj/tools/bin/python")]),
        ] {
            match lead(place, grant) {
                Ok(selected) if selected == expected => {}
                other => wrong.push(format!("{place} with the grant {grant}: wanted {expected:?}, found {other:?}")),
            }
        }
        match lead("condaproj/bin/python", "condaproj") {
            Ok(selected) => {
                for part in ["condaproj/bin", "condaproj/conda-meta", "condaproj/lib/python3.12"] { if !selected.contains(&root.join(part)) { wrong.push(format!("a project that is itself a conda prefix left {part} writable: {selected:?}")); } }
                if selected.iter().any(|source| source == &root.join("condaproj") || source.starts_with(root.join("condaproj/src"))) { wrong.push(format!("a project that is itself a conda prefix froze its own sources: {selected:?}")); }
            }
            Err(why) => wrong.push(format!("a project that is itself a conda prefix was refused: {why:?}")),
        }
        assert!(wrong.is_empty(), "projects inside runtime prefixes misjudged: {wrong:#?}");
        eprintln!("measured /usr-like, /usr/local and conda-base prefixes around a project, bin/python with lib/python, a python-helpers library and a project that is itself a conda prefix");
    }

    #[test]
    fn a_runtime_prefix_named_by_a_real_git_setting_stays_frozen_when_read_from_the_cache() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("configured runtime prefix through Git", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let fixture = Project::new("configured-runtime-prefix-git");
        let project = fixture.root().join("project");
        fs::create_dir(&project).unwrap();
        let project = project.canonicalize().unwrap();
        let prefix = project.join("env");
        fs::create_dir_all(prefix.join("bin")).unwrap();
        fs::create_dir_all(prefix.join("conda-meta")).unwrap();
        fs::create_dir_all(prefix.join("lib/python3.12")).unwrap();
        fs::write(prefix.join("bin/python3.12"), "interpreter").unwrap();
        std::os::unix::fs::symlink("python3.12", prefix.join("bin/python")).unwrap();
        inventory_probe_git(&project, &["init", "-q"]);
        inventory_probe_git(&project, &["config", "filter.notebook.clean", "env/bin/python -m notebook_cleaner"]);
        let git_dir = project.join(".git");
        let grant = std::slice::from_ref(&project);
        let first = places_the_repository_config_names_with_writable_roots(&git_dir, &project, Some(grant)).unwrap();
        let again = places_the_repository_config_names_with_writable_roots(&git_dir, &project, Some(grant)).unwrap();
        assert!(first.contains(&prefix), "a Git filter running the prefix's interpreter left lib/python3.12 writable: {first:?}");
        assert_eq!(first, again, "the cached configuration read returned a different protected set");
        assert!(!first.contains(&project), "the whole project was made read-only: {first:?}");
        inventory_probe_git(&project, &["config", "--unset", "filter.notebook.clean"]);
        inventory_probe_git(&project, &["config", "commit.template", "env/bin/python"]);
        let data = places_the_repository_config_names_with_writable_roots(&git_dir, &project, Some(grant)).unwrap();
        assert!(!data.contains(&prefix), "commit.template naming the interpreter as data froze the prefix: {data:?}");
        eprintln!("measured a real filter setting through the configuration read and its cached return, with a commit.template data control");
    }

    #[test]
    fn a_quoted_literal_interpreter_path_is_read_like_the_same_path_unquoted() {
        let read = |value: &str| match a_plain_python_import_from_its_cwd(value) {
            Some(PythonImport::Module(top)) => Some(top),
            Some(PythonImport::Code) => Some("code".to_string()),
            None => None,
        };
        let mut wrong = Vec::new();
        for value in ["\"/usr/bin/python3\" -m nbstripout", "'/usr/bin/python3' -m nbstripout", "!\"/usr/bin/python3\" -m nbstripout", "\"python3\" -m nbstripout", "\".venv/bin/python\" -u -m nbstripout"] {
            let unquoted = value.replace(['"', '\''], "");
            let (found, plain) = (read(value), read(&unquoted));
            if found.as_deref() != Some("nbstripout") || found != plain { wrong.push(format!("{value}: {found:?} beside {unquoted}: {plain:?}")); }
        }
        for value in ["\"$PYTHON\" -m nbstripout", "\"/usr/bin/python3 -m nbstripout", "/usr/bin/python3\" -m nbstripout", "\"/usr/bin/python3' -m nbstripout", "\"`which python3`\" -m nbstripout", "\"/usr/bin/python3\" -I\t-m nbstripout", "\"\" -m nbstripout", "\"/usr/bin/pythonish\" -m x"] {
            let found = read(value);
            if found.is_some() { wrong.push(format!("an expanded, unbalanced, isolated or non-Python quoted program was read: {value}: {found:?}")); }
        }
        assert!(wrong.is_empty(), "quoted interpreter paths misread: {wrong:#?}");
    }

    #[test]
    fn a_plain_python_module_or_code_run_from_the_work_tree_is_read_and_isolated_or_other_shapes_are_not() {
        let mut wrong = Vec::new();
        let mut measured = 0;
        for program in ["python", "python3", "python3.12", "/usr/bin/python3", ".venv/bin/python", "env/bin/python3.11"] {
            for (flags, module) in [("-m nbstripout", Some("nbstripout")), ("-mnbstripout", Some("nbstripout")), ("-um nbstripout", Some("nbstripout")), ("-u -B -m pkg.sub --keep", Some("pkg")), ("-X dev -m tool", Some("tool")), ("-Xfrozen_modules=off -m tool", Some("tool")), ("-W ignore -m tool x", Some("tool"))] {
                for front in ["", "!"] {
                    let value = format!("{front}{program} {flags}");
                    let found = a_plain_python_import_from_its_cwd(&value);
                    if !matches!(&found, Some(PythonImport::Module(top)) if Some(top.as_str()) == module) { wrong.push(format!("module not read: {value}")); }
                    measured += 1;
                }
            }
            for code in ["-c 'import nbstripout; nbstripout.main()'", "-c \"import json\"", "-B -c pass"] {
                let value = format!("{program} {code}");
                if !matches!(a_plain_python_import_from_its_cwd(&value), Some(PythonImport::Code)) { wrong.push(format!("code not read: {value}")); }
                measured += 1;
            }
            for quiet in ["-P -m nbstripout", "-I\t-m nbstripout", "-IP -m x", "-Im nbstripout", "-sPm x", "-I\t-c pass", "script.py", "tools/clean.py --flag", "-V", "--version", "-m $MODULE", "-m 'quoted'", "-m pkg-name", "-m", "-q"] {
                let value = format!("{program} {quiet}");
                if a_plain_python_import_from_its_cwd(&value).is_some() { wrong.push(format!("an isolated, script or unreadable shape was read as a work-tree import: {value}")); }
                measured += 1;
            }
        }
        for other in ["nbstripout", "jupyter nbconvert --clear-output --stdin --stdout", "node -e x", "perl -e x", "pythonish -m x", "python$V -m x", "PYTHONSAFEPATH=1 python -m x", "cat | python -m x", "bash -c 'python -m x'", "sh -c python", "commit -m message", "# python -m x"] {
            if a_plain_python_import_from_its_cwd(other).is_some() { wrong.push(format!("a program that is not a plain Python import was read as one: {other}")); }
            measured += 1;
        }
        eprintln!("measured {measured} configured command shapes");
        assert!(measured > 200 && wrong.is_empty(), "configured Python import shapes misread: {wrong:#?}");
    }

    #[test]
    fn a_git_setting_that_imports_from_the_work_tree_names_its_key_cause_and_remedy() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1_048_576) {
            crate::enforcement::stood_down("configured Python import reader", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let fixture = Project::new("configured-python-import");
        let project = fixture.root().join("project");
        fs::create_dir_all(project.join("sub")).unwrap();
        let project = project.canonicalize().unwrap();
        inventory_probe_git(&project, &["init", "-q"]);
        assert!(a_configured_python_import_the_work_tree_supplies(&project).is_none(), "the control failed: a repository with no such setting asked");
        let mut wrong = Vec::new();
        for (key, value, asks) in [
            ("filter.notebook.clean", "python -m nbstripout", true),
            ("diff.notebook.textconv", "python3 -m nbstripout -t", true),
            ("alias.strip", "!python -m nbstripout", true),
            ("core.fsmonitor", "python -c 'import watcher'", true),
            ("filter.notebook.clean", "python -P -m nbstripout", false),
            ("filter.notebook.clean", "python -I\t-m nbstripout", false),
            ("filter.notebook.clean", "nbstripout", false),
            ("alias.amend", "commit -m fixup", false),
            ("commit.template", "python -m nbstripout", false),
        ] {
            inventory_probe_git(&project, &["config", key, value]);
            let found = a_configured_python_import_the_work_tree_supplies(&project);
            let from_a_subfolder = a_configured_python_import_the_work_tree_supplies(&project.join("sub"));
            inventory_probe_git(&project, &["config", "--unset", key]);
            match (&found, asks) {
                (Some(found), true) => {
                    let said = found.to_string();
                    if found.key != key || !said.contains(&format!("`{key}`")) || !said.contains("as the operator") || !said.contains("`-P`") || !said.contains("`-I`") || !said.contains("Approve this call") { wrong.push(format!("{key}={value}: the question does not name the key, the cause and the remedy: {said}")); }
                    if value.contains("-m") && !(found.a_write_to(&project.join("nbstripout.py")) && found.a_write_to(&project.join("nbstripout/__init__.py")) && !found.a_write_to(&project.join("notes.txt"))) { wrong.push(format!("{key}={value}: the shadowing module paths are wrong")); }
                    if value.contains("-c") && !found.a_write_to(&project.join("anything.py")) { wrong.push(format!("{key}={value}: -c does not cover the work tree")); }
                }
                (None, false) => {}
                _ => wrong.push(format!("{key}={value}: should ask {asks}, found {found:?}")),
            }
            if from_a_subfolder.is_some() { wrong.push(format!("{key}={value}: a call confined to a subfolder, which cannot write the top of the work tree, was asked")); }
        }
        assert!(wrong.is_empty(), "configured Python imports misjudged: {wrong:#?}");
        eprintln!("measured filter, textconv, shell alias and fsmonitor imports against -P/-I/console-script, git alias, data and subfolder controls through real Git settings");
    }

    #[test]
    fn typed_git_user_tildes_refuse_without_reinterpreting_literal_values() {
        let project = Path::new("/fixture/project");
        for key in ["core.hookspath", "include.path", "includeif.fixture.path"] {
            let output = format!("file:/fixture/project/.git/config\0{key}\n~operator/hooks\0");
            let complete = crate::sandbox::run::Completed { stdout: output.into_bytes(), stderr: Vec::new(), exit_code: Some(0), signal: None, timed_out: false, turn_ran_out: false, breach: None, throttled_us: 0 };
            assert!(matches!(repository_config_inventory_from_output(complete, &project.join(".git"), project), Err(ConfigUnread::UnsafeRoute(_))), "a typed user-relative Git path was protected as a project literal: {key}");
        }
        let output = b"file:/fixture/project/.git/config\0submodule.fixture.path\n~operator/hooks\0".to_vec();
        let complete = crate::sandbox::run::Completed { stdout: output, stderr: Vec::new(), exit_code: Some(0), signal: None, timed_out: false, turn_ran_out: false, breach: None, throttled_us: 0 };
        assert_eq!(repository_config_inventory_from_output(complete, &project.join(".git"), project).unwrap().0, vec![project.join("~operator/hooks")]);
        eprintln!("measured typed user tilde refusals and raw submodule literal control");
    }

    #[test]
    fn a_git_program_linked_to_a_target_inside_the_project_is_refused_with_a_way_out() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1_048_576) {
            crate::enforcement::stood_down("a Git program reached through a project link", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let fixture = Project::new("node-modules-bin-filter");
        let project = fixture.root();
        fs::create_dir_all(project.join("node_modules/prettier/bin")).unwrap();
        fs::create_dir_all(project.join("node_modules/.bin")).unwrap();
        fs::write(project.join("node_modules/prettier/bin/prettier.cjs"), "formatter").unwrap();
        let link = project.join("node_modules/.bin/prettier");
        std::os::unix::fs::symlink("../prettier/bin/prettier.cjs", &link).unwrap();
        let refused = where_they_lead_with_writable_roots(std::slice::from_ref(&link), &[], &project, Some(std::slice::from_ref(&project)));
        let outside = fixture.root().parent().unwrap().join(format!("resolute-paths-outside-formatter-{}", std::process::id()));
        fs::write(&outside, "formatter").unwrap();
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let control = where_they_lead_with_writable_roots(std::slice::from_ref(&link), &[], &project, Some(std::slice::from_ref(&project)));
        let _ = fs::remove_file(&outside);
        let Err(ConfigUnread::UnsafeRoute(why)) = refused else { panic!("a Git program whose link leads inside the writable project was not refused: {refused:?}") };
        let message = ConfigUnread::UnsafeRoute(why).cause_and_fix();
        assert!(message.contains("inside the project") && message.contains("outside the project") && message.contains("`npx prettier`") && message.contains("`git config --unset <key>`"), "the refusal does not say why or how to recover: {message}");
        assert!(control.is_ok(), "the control failed: a link to a program outside the project was refused: {control:?}");
    }

    #[test]
    fn configuration_refusals_lead_with_their_actual_cause() {
        for cause in ["HOME is unset", "a configuration component could not be inspected", "the configuration link graph exceeds the bounded walk"] {
            let message = ConfigUnread::UnsafeRoute(cause.to_string()).cause_and_fix();
            assert!(message.starts_with(&format!("Git configuration could not be protected: {cause}.")), "the real cause did not lead the refusal: {message}");
            assert!(!message.contains("venv"), "an unrelated refusal acquired a venv claim");
            assert!(message.contains("operator") && message.contains("approv"));
        }
        eprintln!("measured HOME, access and walk-limit refusal wording independently of venv protection");
    }

    #[test]
    fn configured_venv_interpreter_keeps_its_link_directory_readonly() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("configured interpreter redirect inventory", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let fixture = Project::new("configured-interpreter-redirect");
        let project = fixture.root().join("project");
        let outside = fixture.root().join("system-python");
        fs::create_dir_all(project.join(".venv/bin")).unwrap();
        fs::write(&outside, "interpreter").unwrap();
        let link = project.join(".venv/bin/python");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let roots = where_they_lead_with_writable_roots(std::slice::from_ref(&link), &[], &project, Some(std::slice::from_ref(&project))).expect("an external venv interpreter must keep working");
        assert_eq!(roots, vec![project.join(".venv/bin")]);
        assert!(!roots.contains(&project));
        assert!(matches!(where_they_lead_with_writable_roots(std::slice::from_ref(&link), &[], &project, Some(&[project.clone(), outside.clone()])), Err(ConfigUnread::UnsafeRoute(_))), "a writable interpreter target was accepted");
        fs::remove_file(&link).unwrap();
        fs::write(project.join("controlled"), "controlled").unwrap();
        std::os::unix::fs::symlink(project.join("controlled"), &link).unwrap();
        assert!(matches!(where_they_lead_with_writable_roots(std::slice::from_ref(&link), &[], &project, Some(std::slice::from_ref(&project))), Err(ConfigUnread::UnsafeRoute(_))), "retargeting into the writable project escaped detection");
        eprintln!("measured external venv interpreter, writable-target and retargeted-link controls");
    }

    #[test]
    fn a_data_setting_inside_a_virtual_environment_protects_only_its_own_file() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("virtual environment data setting inventory", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let fixture = Project::new("virtual-environment-data-setting");
        let project = fixture.root().join("project");
        fs::create_dir(&project).unwrap();
        let project = project.canonicalize().unwrap();
        let environment = project.join(".venv");
        fs::create_dir_all(environment.join("bin/hooks")).unwrap();
        fs::write(environment.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
        let attributes = environment.join("bin/attributes");
        fs::write(&attributes, "*.txt text\n").unwrap();
        let included = environment.join("bin/team.gitconfig");
        fs::write(&included, "[fixture]\n\tsetting = data\n").unwrap();
        inventory_probe_git(&project, &["init", "-q"]);
        let git_dir = project.join(".git");
        let grant = std::slice::from_ref(&project);
        let selected_with = |key: &str, value: &Path| {
            inventory_probe_git(&project, &["config", key, value.to_str().unwrap()]);
            let selected = places_the_repository_config_names_with_writable_roots(&git_dir, &project, Some(grant)).unwrap();
            inventory_probe_git(&project, &["config", "--unset", key]);
            selected
        };
        for (key, value) in [("core.attributesFile", &attributes), ("core.excludesFile", &attributes), ("include.path", &included)] {
            let selected = selected_with(key, value);
            assert!(!selected.contains(&environment), "{key} names a data file in the environment's bin, and the whole virtual environment became read-only: {selected:?}");
            assert!(selected.contains(value), "{key} no longer protects the file it names: {selected:?}");
        }
        assert!(selected_with("core.fsmonitor", &environment.join("bin/attributes")).contains(&environment), "a program in the environment's bin no longer protects the whole virtual environment");
        assert!(selected_with("mergetool.fixture.path", &environment.join("bin/attributes")).contains(&environment), "a merge tool program in the environment's bin no longer protects the whole virtual environment");
        assert!(selected_with("core.hooksPath", &environment.join("bin/hooks")).contains(&environment), "a hooks directory in the environment's bin no longer protects the whole virtual environment");
        eprintln!("measured attributes, excludes and include data settings against fsmonitor and hooksPath controls in one virtual environment");
    }

    #[test]
    fn repeated_configuration_paths_keep_distinct_inventory_and_linear_membership() {
        let project = Path::new("/fixture/project");
        let parse = |stdout| {
            let complete = crate::sandbox::run::Completed { stdout, stderr: Vec::new(), exit_code: Some(0), signal: None, timed_out: false, turn_ran_out: false, breach: None, throttled_us: 0 };
            repository_config_inventory_from_output(complete, &project.join(".git"), project).unwrap()
        };
        let mut repeated = Vec::new();
        for _ in 0..150_000 {
            repeated.extend_from_slice(b"file:.git/config\0core.hookspath\nshared\0file:.git/config\0core.excludesfile\nshared\0");
        }
        assert!(repeated.len() < crate::sandbox::run::OUTPUT_KEPT_BYTES);
        let measured = std::time::Instant::now();
        let (places, read_from, data) = parse(repeated);
        assert_eq!(places.len(), 1, "repeated settings inflated the cached inventory");
        assert_eq!(places, vec![project.join("shared")]);
        assert_eq!(read_from, vec![project.join(".git/config")]);
        assert!(data.is_empty(), "a launched path remained classified as data");
        let repeated_elapsed = measured.elapsed();
        assert!(repeated_elapsed < std::time::Duration::from_secs(10));
        let mut distinct = Vec::new();
        for index in 0..15_000 {
            distinct.extend_from_slice(format!("file:.git/config-{index}\0core.hookspath\nhooks/{index}\0file:.git/config-{index}\0core.excludesfile\ndata/{index}\0").as_bytes());
        }
        assert!(distinct.len() < crate::sandbox::run::OUTPUT_KEPT_BYTES);
        let measured = std::time::Instant::now();
        let (places, read_from, data) = parse(distinct);
        assert_eq!(places.len(), 30_000);
        assert_eq!(&places[..2], &[project.join("hooks/0"), project.join("data/0")]);
        assert_eq!(read_from.len(), 15_000);
        assert_eq!(read_from.first(), Some(&project.join(".git/config-0")));
        assert_eq!(read_from.last(), Some(&project.join(".git/config-14999")));
        assert_eq!(data.len(), 15_000);
        assert!(places.contains(&project.join("hooks/14999")));
        assert!(data.contains(&project.join("data/14999")));
        assert!(measured.elapsed() < std::time::Duration::from_secs(3), "distinct path membership exceeded its linear-work budget: {:?}", measured.elapsed());
        eprintln!("measured 300000 repeated settings in {repeated_elapsed:?} and 30000 distinct settings with launched/data overlap and disjoint controls in {:?}", measured.elapsed());
    }

    #[test]
    fn configured_git_path_expansions_do_not_create_literal_project_paths() {
        let project = Path::new("/fixture/project");
        let origin = project.join(".git/config");
        let mut output = Vec::new();
        for (key, value) in [("include.path", "~/.gitconfig-work"), ("core.hookspath", "~/.githooks"), ("core.hookspath", "%(prefix)/share/hooks"), ("core.hookspath", ":(optional)guarded/hooks"), ("filter.fixture.clean", "'%(prefix)/runner'"), ("filter.fixture.smudge", "'~/runner'"), ("filter.fixture.process", "':(optional)bin/runner'"), ("submodule.fixture.path", "~/literal")] {
            output.extend_from_slice(format!("file:{}\0{key}\n{value}\0", origin.display()).as_bytes());
        }
        let complete = crate::sandbox::run::Completed { stdout: output, stderr: Vec::new(), exit_code: Some(0), signal: None, timed_out: false, turn_ran_out: false, breach: None, throttled_us: 0 };
        let (places, read_from, _) = repository_config_inventory_from_output(complete, &project.join(".git"), project).unwrap();
        let home = PathBuf::from(std::env::var_os("HOME").expect("the test account needs a real home"));
        assert!(places.contains(&home.join(".gitconfig-work")), "tilde include became a literal project path: {places:?}");
        assert!(places.contains(&home.join(".githooks")));
        assert!(places.contains(&project.join("guarded/hooks")));
        assert!(!places.iter().take(4).any(|place| place.to_string_lossy().contains("%(prefix)") || place.to_string_lossy().contains(":(optional)") || place.to_string_lossy().contains("/~/")));
        assert!(read_from.contains(&home.join(".gitconfig-work")));
        for literal in ["%(prefix)/runner", "~/runner", ":(optional)bin/runner"] { assert!(places.contains(&project.join(literal)), "a literal quoted executable path was expanded as a Git path: {literal}: {places:?}"); }
        assert!(places.contains(&project.join("~/literal")), "a raw submodule path was expanded as a typed Git path: {places:?}");
        eprintln!("measured home include, home hooks, installation prefix, optional relative path, literal executable and raw submodule-path controls");
    }

    #[test]
    fn existing_configuration_redirects_are_refused_only_in_writable_routes() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("existing configuration redirect inventory", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let measured = std::time::Instant::now();
        let fixture = Project::new("existing-config-redirects");
        let base = fixture.root();
        let project = base.join("project");
        let external = base.join("external");
        fs::create_dir_all(project.join("guarded/hooks")).unwrap();
        fs::create_dir_all(external.join("guarded/hooks")).unwrap();
        fs::write(project.join("guarded/runner"), "fixture").unwrap();
        std::os::unix::fs::symlink("guarded", project.join("redirect")).unwrap();
        std::os::unix::fs::symlink("guarded", external.join("redirect")).unwrap();
        std::os::unix::fs::symlink(project.join("redirect"), external.join("outer")).unwrap();
        std::os::unix::fs::symlink("guarded/runner", project.join("runner-link")).unwrap();
        for target in [project.join("redirect/hooks"), project.join("redirect/runner"), project.join("runner-link"), project.join(".git/../redirect/hooks"), external.join("outer/hooks")] {
            fs::create_dir_all(project.join(".git")).unwrap();
            let refused = where_they_lead_with_writable_roots(std::slice::from_ref(&target), &[], &project, Some(std::slice::from_ref(&project)));
            assert!(matches!(refused, Err(ConfigUnread::UnsafeRoute(_))), "writable existing redirect was accepted: {target:?}: {refused:?}");
        }
        let outside = external.join("redirect/hooks");
        assert!(where_they_lead_with_writable_roots(std::slice::from_ref(&outside), &[], &project, Some(std::slice::from_ref(&project))).unwrap().is_empty());
        assert!(matches!(where_they_lead_with_writable_roots(std::slice::from_ref(&outside), &[], &project, Some(&[project.clone(), external.clone()])), Err(ConfigUnread::UnsafeRoute(_))));
        let narrow = project.join("narrow");
        fs::create_dir(&narrow).unwrap();
        assert!(where_they_lead_with_writable_roots(&[project.join("redirect/hooks")], &[], &project, Some(std::slice::from_ref(&narrow))).is_ok(), "a redirect outside the narrower writable scope was refused");
        let direct = project.join("guarded/hooks");
        assert_eq!(where_they_lead_with_writable_roots(std::slice::from_ref(&direct), &[], &project, Some(std::slice::from_ref(&project))).unwrap(), vec![direct]);
        eprintln!("measured existing configuration redirect refusal, external grant scope, narrower writable scope and direct-path control in {:?}", measured.elapsed());
    }

    #[test]
    fn existing_configuration_redirects_refuse_hooks_includes_and_programs_from_cached_inventory() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("existing configured redirect public inventory", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let measured = std::time::Instant::now();
        let fixture = Project::new("existing-config-inventory");
        let root = fixture.root();
        inventory_probe_git(&root, &["init", "-q"]);
        fs::create_dir_all(root.join("guarded/hooks")).unwrap();
        fs::write(root.join("guarded/settings"), "[fixture]\nvalue = safe\n").unwrap();
        fs::write(root.join("guarded/runner"), "fixture").unwrap();
        std::os::unix::fs::symlink("guarded", root.join("redirect")).unwrap();
        for (key, value) in [("core.hooksPath", "redirect/hooks"), ("include.path", "../redirect/settings"), ("core.fsmonitor", "'redirect/runner' --flag")] {
            fs::write(root.join(".git/config"), "[core]\nrepositoryformatversion = 0\n").unwrap();
            inventory_probe_git(&root, &["config", "--local", key, value]);
            std::thread::sleep(std::time::Duration::from_secs(A_COARSE_CLOCK_SECONDS.unsigned_abs() + 1));
            let before = CONFIG_READS_RUN.with(std::cell::Cell::get);
            for _ in 0..2 {
                let refused = git_automation_inventory_with_writable_roots_when_read(&root, std::slice::from_ref(&root));
                assert!(matches!(refused, Err(ConfigUnread::UnsafeRoute(_))), "existing configured redirect reached the mount inventory for {key}");
            }
            assert_eq!(CONFIG_READS_RUN.with(std::cell::Cell::get) - before, 1, "raw configuration was not reused for {key}");
        }
        fs::write(root.join(".git/config"), "[core]\nrepositoryformatversion = 0\nhooksPath = guarded/hooks\n").unwrap();
        let direct = git_automation_inventory_with_writable_roots_when_read(&root, std::slice::from_ref(&root)).unwrap();
        assert!(direct.roots.contains(&root.join("guarded/hooks")), "direct-path public-inventory control disappeared");
        eprintln!("measured three configured redirect families, six refused public-inventory calls, three raw-cache reuses and a direct-path control in {:?}", measured.elapsed());
    }

    #[test]
    fn config_worktree_inventory_and_direct_writes_keep_the_metadata_boundary() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("worktree configuration inventory", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let fixture = Project::new("worktree-config-inventory");
        let root = fixture.root();
        inventory_probe_git(&root, &["init", "-q"]);
        let target = root.join(".git/config.worktree");
        assert!(!target.exists());
        assert!(git_automation_place(Path::new(".git/config.worktree"), &root), "an absent worktree metadata configuration was not recognized");
        fs::write(&target, "[core]\nfsmonitor = false\n").unwrap();
        fs::write(root.join("config.worktree"), "ordinary").unwrap();
        let roots = git_automation_roots_when_read(&root).unwrap();
        assert!(roots.contains(&target) && roots.contains(&root.join(".git/config")), "existing worktree configuration or its ordinary config control lost its mount root");
        std::os::unix::fs::symlink(".git", root.join("metadata-link")).unwrap();
        for path in [target.clone(), root.join(".git/../.git/config.worktree"), root.join("metadata-link/config.worktree")] { assert!(git_automation_place(&path, &root), "metadata spelling was missed: {path:?}"); }
        assert!(!git_automation_place(Path::new("config.worktree"), &root), "ordinary worktree basename was mistaken for metadata");
        assert!(!roots.contains(&root.join("config.worktree")));
        eprintln!("measured existing and absent metadata configuration recognition, inventory and ordinary basename controls");
    }

    #[test]
    fn config_worktree_host_git_consumes_only_the_enabled_worktree_value() {
        use std::os::unix::fs::PermissionsExt;
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("host Git worktree configuration witness", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let fixture = Project::new("worktree-config-consumer");
        let root = fixture.root();
        let primary = root.join("primary");
        let linked = root.join("linked");
        fs::create_dir(&primary).unwrap();
        let witness = root.join("witness");
        let git = |cwd: &Path, args: &[&str]| {
            let output = inventory_probe_output(std::process::Command::new("/usr/bin/git").args(args).current_dir(cwd)
                .env_clear().env("PATH", "/usr/bin:/bin").env("HOME", "/nonexistent").env("LC_ALL", "C")
                .env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").env("CONFIG_WITNESS", &witness).env("TMPDIR", &root));
            assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
            output
        };
        git(&primary, &["init", "-q"]);
        git(&primary, &["-c", "user.name=fixture", "-c", "user.email=fixture@invalid", "commit", "-q", "--allow-empty", "-m", "fixture"]);
        let first = root.join("primary-monitor");
        let second = root.join("linked-monitor");
        for (path, value) in [(&first, "primary"), (&second, "linked")] {
            fs::write(path, format!("#!/bin/sh\nprintf '%s' '{value}' > \"$CONFIG_WITNESS\"\nprintf 'token\\000'\n")).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        git(&primary, &["config", "core.fsmonitor", "false"]);
        git(&primary, &["config", "extensions.worktreeConfig", "true"]);
        git(&primary, &["config", "--worktree", "core.fsmonitor", first.to_str().unwrap()]);
        git(&primary, &["status", "--porcelain"]);
        assert_eq!(fs::read(&witness).unwrap(), b"primary", "enabled worktree configuration did not supply the hook");
        fs::remove_file(&witness).unwrap();
        git(&primary, &["config", "extensions.worktreeConfig", "false"]);
        git(&primary, &["status", "--porcelain"]);
        assert!(!witness.exists(), "disabled extension still consumed worktree-only configuration");
        git(&primary, &["config", "extensions.worktreeConfig", "true"]);
        git(&primary, &["worktree", "add", "-q", "-b", "fixture-linked", linked.to_str().unwrap()]);
        git(&linked, &["config", "--worktree", "core.fsmonitor", second.to_str().unwrap()]);
        let _ = fs::remove_file(&witness);
        git(&linked, &["status", "--porcelain"]);
        assert_eq!(fs::read(&witness).unwrap(), b"linked", "linked worktree did not select its own configuration");
        let own = String::from_utf8(git(&linked, &["rev-parse", "--absolute-git-dir"]).stdout).unwrap();
        let own = PathBuf::from(own.trim());
        assert!(own.join("config.worktree").is_file());
        let inventory = git_automation_inventory_with_writable_roots_when_read(&linked, &[linked.clone(), primary.clone()]).unwrap();
        assert!(inventory.roots.iter().any(|held| *held == own.join("config.worktree") || held.is_dir() && own.join("config.worktree").starts_with(held)), "linked metadata lost both direct and ancestor readonly coverage");
        assert_eq!(String::from_utf8(git(&primary, &["config", "--get", "core.fsmonitor"]).stdout).unwrap().trim(), first.to_str().unwrap());
        fs::remove_file(&witness).unwrap();
        git(&primary, &["status", "--porcelain"]);
        assert_eq!(fs::read(&witness).unwrap(), b"primary", "linked override changed the primary worktree value");
        eprintln!("measured host Git enabled/disabled witnesses, distinct linked and primary values, and linked metadata ancestor coverage");
    }

    struct Project {
        dir: PathBuf,
    }

    impl Project {
        fn new(tag: &str) -> Project {
            let dir = crate::storage::scratch::root()
                .join(format!("resolute-paths-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("src")).expect("project tree");
            fs::write(dir.join("src/main.rs"), "fn main() {}").expect("a file");
            Project { dir }
        }

        fn root(&self) -> PathBuf {
            self.dir.canonicalize().expect("canonical root")
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn a_hooks_folder_linked_to_a_folder_named_like_git_state_keeps_its_alias_check() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("hooks alias target inventory", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let fixture = Project::new("hooks-named-like-state");
        let project = fixture.root().join("project");
        fs::create_dir(&project).unwrap();
        inventory_probe_git(&project, &["init", "-q"]);
        let git_dir = project.join(".git");
        for state in ["sequencer", "modules", "worktrees", "rebase-merge"] {
            let shared = fixture.root().join(format!("shared-{state}")).join(state);
            fs::create_dir_all(&shared).unwrap();
            let _ = fs::remove_dir_all(git_dir.join("hooks"));
            let _ = fs::remove_file(git_dir.join("hooks"));
            std::os::unix::fs::symlink(&shared, git_dir.join("hooks")).unwrap();
            let inventory = git_automation_inventory_for_repository(&project, the_repository_of(&project), None).unwrap();
            assert!(inventory.roots.contains(&shared), "the linked hooks folder {state} left the protected roots: {:?}", inventory.roots);
            assert!(inventory.alias_targets.contains(&shared), "a hooks folder linked to a folder named {state} lost its hard-link alias check: {:?}", inventory.alias_targets);
        }
        fs::remove_file(git_dir.join("hooks")).unwrap();
        fs::create_dir(git_dir.join("hooks")).unwrap();
        for state in ["sequencer", "modules", "worktrees", "rebase-merge"] { fs::create_dir(git_dir.join(state)).unwrap(); }
        for relative in ["shallow", "objects/info/commit-graph"] {
            let path = git_dir.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"").unwrap();
        }
        fs::create_dir_all(git_dir.join("objects/info/commit-graphs")).unwrap();
        let inventory = git_automation_inventory_for_repository(&project, the_repository_of(&project), None).unwrap();
        let git_dir = git_dir.canonicalize().unwrap();
        assert!(inventory.alias_targets.contains(&git_dir.join("hooks")), "the ordinary hooks folder lost its alias check");
        for relative in ["shallow", "objects/info/commit-graph", "objects/info/commit-graphs"] {
            assert!(inventory.roots.contains(&git_dir.join(relative)), "pure metadata {relative} left the protected roots");
            assert!(!inventory.alias_targets.contains(&git_dir.join(relative)), "pure metadata {relative} entered the program alias census");
        }
        for state in ["sequencer", "modules", "worktrees", "rebase-merge"] {
            assert!(inventory.roots.contains(&git_dir.join(state)), "the repository's own {state} left the protected roots");
            assert!(inventory.alias_targets.contains(&git_dir.join(state)), "the repository's own {state} lost its program-origin alias check");
        }
        eprintln!("measured original linked-hook controls, program-bearing own-state alias protection and pure metadata census exclusions");
    }

    #[test]
    fn a_relative_path_resolves_against_the_project_root() {
        let p = Project::new("relative");
        let got = normalize("src/main.rs", &p.root(), None).expect("inside the project");
        assert_eq!(got, p.root().join("src/main.rs"));
    }

    #[test]
    fn a_dot_slash_path_is_the_same_as_a_bare_one() {
        let p = Project::new("dotslash");
        assert_eq!(
            normalize("./src/main.rs", &p.root(), None).unwrap(),
            normalize("src/main.rs", &p.root(), None).unwrap()
        );
    }

    #[test]
    fn a_path_that_does_not_exist_yet_still_normalizes() {
        let p = Project::new("newfile");
        let got = normalize("src/new_module.rs", &p.root(), None).expect("a file to be created");
        assert_eq!(got, p.root().join("src/new_module.rs"));
    }

    #[test]
    fn dot_dot_cannot_climb_out_of_the_project() {
        let p = Project::new("climb");
        let err = normalize("../../etc/passwd", &p.root(), None).expect_err("blocked");
        assert!(matches!(err, PathError::Escape { .. }), "{err:?}");
    }

    #[test]
    fn dot_dot_inside_the_project_is_fine() {
        let p = Project::new("inside");
        let got = normalize("src/../src/main.rs", &p.root(), None).expect("still inside");
        assert_eq!(got, p.root().join("src/main.rs"));
    }

    #[test]
    fn a_symlink_pointing_out_of_the_project_is_blocked() {
        let p = Project::new("symlink");
        let outside = crate::storage::scratch::root()
            .join(format!("resolute-outside-{}", std::process::id()));
        fs::create_dir_all(&outside).expect("outside dir");
        fs::write(outside.join("secret"), "x").expect("outside file");
        let link = p.root().join("escape");
        let _ = fs::remove_file(&link);
        std::os::unix::fs::symlink(&outside, &link).expect("symlink");

        let err = normalize("escape/secret", &p.root(), None).expect_err("blocked");
        match err {
            PathError::Escape { resolved, .. } => {
                assert!(
                    !resolved.starts_with(p.root().to_str().unwrap()),
                    "{resolved}"
                );
            }
            other => panic!("{other:?}"),
        }
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn a_parent_step_after_a_link_is_taken_from_where_the_link_leads() {
        let p = Project::new("linkparent");
        let outside = crate::storage::scratch::root()
            .join(format!("resolute-linkparent-{}", std::process::id()));
        fs::create_dir_all(outside.join("inner")).expect("outside dir");
        let link = p.root().join("away");
        let _ = fs::remove_file(&link);
        std::os::unix::fs::symlink(outside.join("inner"), &link).expect("symlink");

        let err = normalize("away/../written.txt", &p.root(), None).expect_err("blocked");
        match err {
            PathError::Escape { resolved, .. } => assert_eq!(
                PathBuf::from(resolved),
                outside.canonicalize().unwrap().join("written.txt")
            ),
            other => panic!("{other:?}"),
        }
        let inside = normalize("src/../new/../src/main.rs", &p.root(), None).expect("inside");
        assert_eq!(inside, p.root().join("src/main.rs"));
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn a_symlink_inside_the_project_resolves_to_its_target() {
        let p = Project::new("innerlink");
        let link = p.root().join("alias.rs");
        let _ = fs::remove_file(&link);
        std::os::unix::fs::symlink(p.root().join("src/main.rs"), &link).expect("symlink");

        let via_link = normalize("alias.rs", &p.root(), None).expect("inside");
        let direct = normalize("src/main.rs", &p.root(), None).expect("inside");
        assert_eq!(via_link, direct);
    }

    #[test]
    fn a_tilde_expands_to_the_session_users_home() {
        let p = Project::new("tilde");
        let home = p.root().join("home");
        fs::create_dir_all(&home).expect("home");
        let got = normalize("~/notes.md", &p.root(), Some(&home)).expect("inside the project");
        assert_eq!(got, home.canonicalize().unwrap().join("notes.md"));
    }

    #[test]
    fn a_tilde_with_no_home_is_refused_rather_than_guessed() {
        let p = Project::new("nohome");
        let err = normalize("~/notes.md", &p.root(), None).expect_err("refused");
        assert!(matches!(err, PathError::NoHome { .. }), "{err:?}");
    }

    #[test]
    fn an_absolute_path_outside_the_project_is_blocked() {
        let p = Project::new("absolute");
        let err = normalize("/etc/passwd", &p.root(), None).expect_err("blocked");
        assert!(matches!(err, PathError::Escape { .. }), "{err:?}");
    }

    #[test]
    fn the_refusal_names_both_the_path_asked_for_and_the_one_it_reached() {
        let p = Project::new("message");
        let err = normalize("../../etc/passwd", &p.root(), None).unwrap_err();
        let message = err.to_string();
        assert!(message.contains("../../etc/passwd"), "{message}");
        assert!(message.contains("outside the project"), "{message}");
    }

    #[test]
    fn the_daemon_proxied_tools_may_reach_their_own_directories() {
        let p = Project::new("proxied");
        let home =
            crate::storage::scratch::root().join(format!("resolute-home-{}", std::process::id()));
        fs::create_dir_all(home.join(".resolute/memory")).expect("home tree");

        assert!(normalize("~/.resolute/memory/MEMORY.md", &p.root(), Some(&home)).is_err());
        let got = resolve("~/.resolute/memory/MEMORY.md", &p.root(), Some(&home))
            .expect("the proxied path resolves");
        assert!(
            got.ends_with(".resolute/memory/MEMORY.md"),
            "{}",
            got.display()
        );

        let _ = fs::remove_dir_all(&home);
    }
}

#[cfg(test)]
mod enclosing_repository_tests {
    use crate::sandbox::spawn::Access;

    #[test]
    fn a_common_directory_written_into_the_repository_metadata_is_not_made_writable() {
        let root = crate::storage::scratch::root().join(format!("enclosing-common-{}", crate::session::live::new_id()));
        let repo = root.join("repo");
        let project = repo.join("sub");
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir_all(&project).unwrap();
        a_repository_in(&repo);
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(repo.join(".git").join("commondir"), format!("{}\n", elsewhere.display())).unwrap();
        let mounts = super::the_enclosing_repository(&project);
        let worktree = root.join("main");
        let checkout = root.join("checkout");
        a_repository_in(&worktree);
        std::fs::create_dir_all(worktree.join(".git").join("worktrees").join("wt")).unwrap();
        std::fs::create_dir_all(checkout.join("sub")).unwrap();
        std::fs::write(worktree.join(".git").join("worktrees").join("wt").join("commondir"), "../..\n").unwrap();
        std::fs::write(worktree.join(".git").join("worktrees").join("wt").join("HEAD"), "ref: refs/heads/wt\n").unwrap();
        std::fs::write(worktree.join(".git").join("worktrees").join("wt").join("gitdir"), format!("{}\n", checkout.join(".git").display())).unwrap();
        std::fs::write(checkout.join(".git"), format!("gitdir: {}\n", worktree.join(".git").join("worktrees").join("wt").display())).unwrap();
        let linked = super::the_enclosing_repository(&checkout.join("sub"));
        let elsewhere = elsewhere.canonicalize().unwrap();
        let common = worktree.join(".git").canonicalize().unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(linked.iter().any(|mount| mount.access == Access::ReadOnly && mount.source == common), "the control failed: a linked worktree lost read access to its repository's common directory: {linked:?}");
        assert!(
            !mounts.iter().any(|mount| mount.source == elsewhere),
            "a common directory named in repository metadata a session can write was lent to its commands: {mounts:?}"
        );
    }

    fn add() -> serde_json::Map<String, serde_json::Value> {
        serde_json::json!({"command": "add", "args": ["."]}).as_object().unwrap().clone()
    }

    #[test]
    fn a_nested_project_is_lent_its_repository_read_only() {
        let root = crate::storage::scratch::root().join(format!("enclosing-read-only-{}", crate::session::live::new_id()));
        let project = root.join("sub");
        std::fs::create_dir_all(&project).unwrap();
        a_repository_in(&root);
        let mounts = super::the_enclosing_repository(&project);
        let refusal = super::git_project_write_refusal(&add(), &project);
        let git_dir = root.join(".git").canonicalize().unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(mounts.iter().any(|mount| mount.source == git_dir && mount.access == Access::ReadOnly), "the control failed: a nested project was not lent its repository's metadata to read: {mounts:?}");
        assert!(refusal.is_some(), "the control failed: a write from a nested project was not refused");
        assert!(mounts.iter().all(|mount| mount.access == Access::ReadOnly), "every write from a nested project is refused, yet its repository was lent read-write: {mounts:?}");
    }

    fn a_repository_in(directory: &std::path::Path) {
        std::fs::create_dir_all(directory.join(".git").join("objects")).unwrap();
        std::fs::write(directory.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();
    }

    #[test]
    fn an_empty_git_directory_in_a_nested_project_is_not_its_own_repository() {
        let root = crate::storage::scratch::root().join(format!("enclosing-empty-marker-{}", crate::session::live::new_id()));
        let project = root.join("sub");
        std::fs::create_dir_all(project.join(".git")).unwrap();
        a_repository_in(&root);
        let refusal = super::git_project_write_refusal(&add(), &project);
        let mounts = super::the_enclosing_repository(&project);
        let unresolved = matches!(super::where_the_repository_is(&project.canonicalize().unwrap()), super::ProjectRepository::Unresolved { .. });
        a_repository_in(&project);
        let own = super::git_project_write_refusal(&add(), &project);
        let own_root = matches!(super::where_the_repository_is(&project.canonicalize().unwrap()), super::ProjectRepository::Own);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(own.is_none() && own_root, "the control failed: a real repository nested in another was not its own root: {own:?}");
        assert!(unresolved, "an empty `.git` directory, which Git walks past, was taken as the project's own repository");
        let refusal = refusal.expect("an empty `.git` directory let a write reach the repository above the project");
        assert!(refusal.contains(".git") && refusal.contains("open a session at"), "{refusal}");
        assert!(mounts.iter().all(|mount| mount.access == Access::ReadOnly), "an empty `.git` directory made the parent repository writable: {mounts:?}");
    }

    #[test]
    fn a_dangling_git_link_in_a_nested_project_refuses_writes_and_lends_nothing_writable() {
        let root = crate::storage::scratch::root().join(format!("enclosing-dangling-{}", crate::session::live::new_id()));
        let project = root.join("sub");
        std::fs::create_dir_all(&project).unwrap();
        a_repository_in(&root);
        std::os::unix::fs::symlink(root.join("gone"), project.join(".git")).unwrap();
        let mounts = super::the_enclosing_repository(&project);
        let refusal = super::git_project_write_refusal(&add(), &project);
        std::fs::remove_file(project.join(".git")).unwrap();
        a_repository_in(&project);
        let own = super::git_project_write_refusal(&add(), &project);
        let own_mounts = super::the_enclosing_repository(&project);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(own.is_none(), "the control failed: a project at its own repository root was refused a write: {own:?}");
        assert!(own_mounts.is_empty(), "the control failed: a project at its own repository root was lent its parent: {own_mounts:?}");
        assert!(mounts.iter().all(|mount| mount.access == Access::ReadOnly), "a dangling `.git` link made the parent repository writable: {mounts:?}");
        let refusal = refusal.expect("a dangling `.git` link made the project its own repository root, so a write reached the parent repository");
        assert!(refusal.contains(".git") && refusal.contains("open a session at"), "{refusal}");
    }
}

#[cfg(test)]
#[path = "../../tests/common/processes.rs"]
mod inventory_gate_processes;

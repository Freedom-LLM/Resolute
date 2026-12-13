use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::tree_check::{self, Entry};

const GIT: &str = "/usr/bin/git";
const GIT_LFS: &str = "/usr/bin/git-lfs";
pub(crate) const SHARE_RUN_BY_A_TOOL: &str = "`resolute project share` runs only from the operator's own terminal, and this process is in a session's tool tree, so nothing was shared and nothing was changed. The operator runs `resolute project share` in their own terminal.";

pub const SHARES: &str = "shares";
const EMPTY: &str = "empty";
const ATTRIBUTES: &str = ".gitattributes";
const ATTRIBUTES_RECORD: &str = "attributes-blob";
const ATTRIBUTES_PLANNED: &str = "attributes-planned";
const LFS_UNSHARED: &str = "https://unshared.invalid/";
const LARGE_BYTES: u64 = 10 * 1024 * 1024;
const LFS_POINTER: &str = "version https://git-lfs.github.com/spec/v1\n";
const POINTER_MOST: u64 = 1024;
const STEP_LIMIT: Duration = Duration::from_secs(600);
const STRICT_UPLOAD_PACK: &str = "--upload-pack=/usr/bin/git upload-pack --strict";
const INSTALL: &str = "sudo apt install git git-lfs (on Fedora: sudo dnf install git git-lfs)";
const LOCKABLE_FILES: &[&str] = &[
    "mp4", "mov", "m4v", "mkv", "avi", "webm", "mxf", "mts", "wav", "mp3", "flac", "aac", "m4a", "ogg", "aif", "aiff",
    "png", "jpg", "jpeg", "gif", "webp", "tif", "tiff", "bmp", "psd", "heic", "dng", "cr2", "nef", "arw", "exr",
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp", "zip", "7z", "rar", "tar", "gz", "tgz",
    "bz2", "xz", "zst", "drp", "prproj",
];
const LOCKABLE_BUNDLES: &[&str] = &["fcpbundle"];

pub(crate) struct Tools {
    lfs: Option<PathBuf>,
}

impl Tools {
    fn installed_at(git: &Path, lfs: &Path) -> Result<Tools, String> {
        for (tool, at) in [("git", git), ("git-lfs", lfs)] {
            if !at.is_file() {
                return Err(format!(
                    "Sharing a project needs {tool}, and {} is not installed. The operator installs it with \
                     `{INSTALL}`, then shares again; nothing in the project was changed.",
                    at.display()
                ));
            }
        }
        Ok(Tools { lfs: Some(lfs.to_path_buf()) })
    }
}

struct Held {
    git_dir: PathBuf,
    work_tree: PathBuf,
    empty: PathBuf,
    lfs: Option<PathBuf>,
    limit: Duration,
}

impl Held {
    fn pinned_settings(&self) -> Vec<String> {
        let mut set = vec![
            format!("core.hooksPath={}", self.empty.display()),
            "core.fsmonitor=false".into(),
            "core.attributesFile=/dev/null".into(),
            "core.excludesFile=/dev/null".into(),
            "core.autocrlf=false".into(),
            "diff.external=".into(),
            "submodule.recurse=false".into(),
            "protocol.file.allow=never".into(),
            "protocol.allow=never".into(),
            "core.useReplaceRefs=false".into(),
            "transfer.fsckObjects=true".into(),
            format!("lfs.url={LFS_UNSHARED}"),
            "filter.lfs.required=true".into(),
            "commit.gpgSign=false".into(),
            "user.name=Resolute".into(),
            "user.email=resolute@unshared.invalid".into(),
            "gc.auto=0".into(),
            "maintenance.auto=false".into(),
            "advice.addEmbeddedRepo=false".into(),
        ];
        if let Some(lfs) = &self.lfs {
            set.push(format!("filter.lfs.process={} filter-process", lfs.display()));
            set.push(format!("filter.lfs.clean={} clean -- %f", lfs.display()));
            set.push(format!("filter.lfs.smudge={} smudge -- %f", lfs.display()));
        }
        set
    }

    fn pinned_git(&self, in_tree: bool) -> Command {
        let mut command = Command::new(GIT);
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &self.empty)
            .env("LC_ALL", "C")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .current_dir(if in_tree { &self.work_tree } else { &self.empty })
            .stdin(Stdio::null());
        for pinned in self.pinned_settings() {
            command.arg("-c").arg(pinned);
        }
        command.arg(format!("--git-dir={}", self.git_dir.display()));
        if in_tree {
            command.arg(format!("--work-tree={}", self.work_tree.display()));
        }
        command
    }

    fn git_output(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<Vec<u8>, String> {
        self.git_output_also(&[], args, stdin)
    }

    fn git_output_also(&self, also: &[&str], args: &[&str], stdin: Option<&[u8]>) -> Result<Vec<u8>, String> {
        let mut command = self.pinned_git(!matches!(args.first(), Some(&"init")));
        for setting in also {
            command.arg("-c").arg(setting);
        }
        command.args(args);
        let step = args.first().copied().unwrap_or_default();
        let done = self.step_within_limit(command, stdin, step)?;
        if !done.status.success() {
            return Err(format!(
                "Resolute's `{step}` step on {} failed: {}. Nothing was shared. If it names a file, the \
                 operator moves or repairs that file and shares again; otherwise this is Resolute's own fault \
                 to report.",
                self.work_tree.display(),
                String::from_utf8_lossy(&done.stderr).trim()
            ));
        }
        Ok(done.stdout)
    }

    fn step_within_limit(&self, mut command: Command, stdin: Option<&[u8]>, step: &str) -> Result<std::process::Output, String> {
        use std::io::{Read, Write};
        use std::os::unix::process::CommandExt;
        command.stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
        if stdin.is_some() {
            command.stdin(Stdio::piped());
        }
        let mut child = command.spawn().map_err(|err| {
            format!(
                "Resolute could not start git for its `{step}` step on {}: {err}. Nothing was shared; this is Resolute's own \
                 fault to report.",
                self.work_tree.display()
            )
        })?;
        if let (Some(bytes), Some(mut pipe)) = (stdin.map(<[u8]>::to_vec), child.stdin.take()) {
            std::thread::spawn(move || pipe.write_all(&bytes));
        }
        let reading = |pipe: Option<Box<dyn Read + Send>>| {
            std::thread::spawn(move || {
                let mut held = Vec::new();
                if let Some(mut pipe) = pipe {
                    let _ = pipe.read_to_end(&mut held);
                }
                held
            })
        };
        let stdout = reading(child.stdout.take().map(|pipe| Box::new(pipe) as Box<dyn Read + Send>));
        let stderr = reading(child.stderr.take().map(|pipe| Box::new(pipe) as Box<dyn Read + Send>));
        let group = child.id() as i32;
        let deadline = Instant::now() + self.limit;
        let finished = loop {
            if exited_unreaped(group) {
                break true;
            }
            if Instant::now() >= deadline {
                break false;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        // SAFETY: a signal to the process group this step was spawned into, which holds git and the
        // git-lfs or upload-pack it started and nothing else; git is not reaped yet, so its id still names that group.
        unsafe { libc::killpg(group, libc::SIGKILL) };
        let status = child.wait().map_err(|err| format!("Resolute lost the git of its `{step}` step on {}: {err}. Nothing was shared; this is Resolute's own fault to report.", self.work_tree.display()))?;
        if !finished {
            return Err(format!(
                "Resolute's `{step}` step on {} did not finish within {} seconds, so it was stopped and nothing was \
                 shared. Something there keeps git or git-lfs waiting, such as a file or an included configuration \
                 file that is a pipe. The operator removes it and shares again.",
                self.work_tree.display(),
                self.limit.as_secs()
            ));
        }
        Ok(std::process::Output { status, stdout: stdout.join().unwrap_or_default(), stderr: stderr.join().unwrap_or_default() })
    }

    fn fetch_within(&self, also: &[&str], args: &[&str]) -> Result<(), String> {
        let mut command = self.pinned_git(true);
        for setting in also {
            command.arg("-c").arg(setting);
        }
        command.args(args);
        let done = self.step_within_limit(command, None, args.first().copied().unwrap_or_default())?;
        if !done.status.success() {
            return Err(format!(
                "Resolute could not take the earlier history of {}: {}. Nothing was shared. The operator repairs that \
                 repository, or shares from the current state instead.",
                self.work_tree.display(),
                String::from_utf8_lossy(&done.stderr).trim()
            ));
        }
        Ok(())
    }

    fn git_text(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
        Ok(String::from_utf8_lossy(&self.git_output(args, stdin)?).trim().to_string())
    }

    fn tree_listing(&self, tree: &str) -> Result<Vec<Entry>, String> {
        tree_check::parse_listing(&self.git_output(&["ls-tree", "-r", "-z", "--full-tree", tree], None)?)
    }
}

pub(crate) struct Shared {
    pub(crate) files: usize,
    pub(crate) history_kept: Option<u64>,
    pub(crate) history_taken: usize,
    pub(crate) cleared: Option<PathBuf>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum History {
    LeftHome,
    Taken,
}

struct Unfinished {
    git_dir: PathBuf,
    attributes: Option<(PathBuf, String)>,
    finished: bool,
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        let _ = std::fs::remove_dir_all(&self.git_dir);
        if let Some((written, planned)) = &self.attributes
            && holds_exactly(written, planned.as_bytes())
        {
            let _ = std::fs::remove_file(written);
        }
    }
}

pub(crate) fn share_project(data_root: &Path, root: &Path, history: History) -> Result<Shared, String> {
    let still_a_project = || match super::identity::project_held_at(data_root, root)? {
        Some((id, status)) if status != super::identity::Status::Removed => Ok(id),
        Some(_) | None => Err(format!(
            "{} is not a project Resolute lists (or it was removed or deleted while this share waited), so nothing was shared. The operator makes it one on the Projects page, then shares it.",
            root.display()
        )),
    };
    let id = still_a_project()?;
    let tools = Tools::installed_at(Path::new(GIT), Path::new(GIT_LFS))?;
    share_admitted_within(&held_for(data_root, &id), root, tools, history, STEP_LIMIT, &|| still_a_project().map(|_| ()))
}

pub(crate) struct ShareForgotten {
    git_dir: PathBuf,
    lock_folder: PathBuf,
    one_is_held: bool,
    _held: std::fs::File,
}

impl ShareForgotten {
    pub(crate) fn at(&self) -> &Path {
        &self.git_dir
    }

    pub(crate) fn one_is_held(&self) -> bool {
        self.one_is_held
    }

    pub(crate) fn deleted(&self) -> Result<(), String> {
        match std::fs::remove_dir_all(&self.git_dir) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err.to_string()),
        }
    }
}

impl Drop for ShareForgotten {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.lock_folder);
    }
}

pub(crate) fn the_lock_of(git_dir: &Path) -> PathBuf {
    git_dir.with_file_name(crate::storage::lock::lock_name_of(&git_dir.file_name().unwrap_or_default().to_string_lossy()))
}

pub(crate) fn held_for(data_root: &Path, id: &super::identity::ProjectId) -> PathBuf {
    data_root.join(SHARES).join(id.id_text())
}

pub(crate) fn a_share_is_running(git_dir: &Path) -> bool {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let Ok(folder) = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(the_lock_of(git_dir)) else {
        return false;
    };
    // SAFETY: a valid descriptor for the lock folder just opened, closed when `folder` drops at the end of this function.
    let taken = unsafe { libc::flock(folder.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    !taken
}

pub(crate) fn a_share_lock_taken(git_dir: &Path) -> Option<std::fs::File> {
    share_lock(git_dir, &the_lock_of(git_dir), "").ok()
}

pub(crate) fn held_by_path(data_root: &Path, root: &Path) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    data_root.join(SHARES).join(crate::events::log::sha256_hex(root.as_os_str().as_bytes()))
}

pub(crate) fn share_held_for_removal(data_root: &Path, root: &Path) -> Result<Option<ShareForgotten>, String> {
    let Some(id) = super::identity::id_of(data_root, root).map_err(|why| format!("{why} Nothing was deleted."))? else {
        return Ok(None);
    };
    share_of_the_id_held_for_removal(data_root, &id, root)
}

pub(crate) fn share_of_the_id_held_for_removal(data_root: &Path, id: &super::identity::ProjectId, root: &Path) -> Result<Option<ShareForgotten>, String> {
    use std::os::unix::fs::DirBuilderExt;
    let git_dir = held_for(data_root, id);
    let lock = the_lock_of(&git_dir);
    if let Some(shares) = lock.parent() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(shares).map_err(|err| format!("{} could not be made to hold the share's lock: {err}. Nothing was deleted. The operator fixes Resolute's data folder and acts again.", shares.display()))?;
    }
    let held = share_lock(root, &lock, "nothing was deleted. The operator waits for it to finish and acts again.")?;
    let one_is_held = std::fs::symlink_metadata(&git_dir).is_ok();
    Ok(Some(ShareForgotten { git_dir, lock_folder: lock, one_is_held, _held: held }))
}

fn a_real_folder(path: &Path, what: &str) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Ok(found) if found.file_type().is_dir() => Ok(()),
        Ok(_) => Err(format!(
            "{} is not a plain folder, so the project's {what} cannot be held there. The operator moves it \
             aside and shares again.",
            path.display()
        )),
        Err(err) => Err(format!("{} cannot be read: {err}. The operator fixes it and shares again.", path.display())),
    }
}

pub(crate) fn history_kept(root: &Path) -> Option<u64> {
    let objects = root.join(".git").join("objects");
    std::fs::symlink_metadata(root.join(".git")).ok().filter(|found| found.is_dir())?;
    let mut total = 0u64;
    if !std::fs::symlink_metadata(&objects).is_ok_and(|found| found.is_dir()) {
        return Some(total);
    }
    let mut folders = vec![objects];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let Ok(found) = std::fs::symlink_metadata(entry.path()) else { continue };
            if found.is_dir() {
                folders.push(entry.path());
            } else if found.is_file() {
                total = total.saturating_add(found.len());
            }
        }
    }
    Some(total)
}

fn glob_escaped(path: &str) -> String {
    let mut out = String::from("/");
    for c in path.chars() {
        if matches!(c, '*' | '?' | '[' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    if !out.contains([' ', '\t', '"']) {
        return out;
    }
    let mut quoted = String::from("\"");
    for c in out.chars() {
        if matches!(c, '"' | '\\') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    quoted
}

fn either_case(extension: &str) -> String {
    extension
        .chars()
        .map(|c| if c.is_ascii_alphabetic() { format!("[{}{}]", c.to_ascii_lowercase(), c.to_ascii_uppercase()) } else { c.to_string() })
        .collect()
}

fn generated_attributes(large: &[String]) -> String {
    const LOCKED: &str = "filter=lfs diff=lfs merge=lfs -text lockable";
    let mut out = String::new();
    for extension in LOCKABLE_FILES {
        out.push_str(&format!("*.{} {LOCKED}\n", either_case(extension)));
    }
    for bundle in LOCKABLE_BUNDLES {
        out.push_str(&format!("**/*.{}/** {LOCKED}\n", either_case(bundle)));
    }
    let mut large = large.to_vec();
    large.sort();
    for path in large {
        out.push_str(&format!("{} {LOCKED}\n", glob_escaped(&path)));
    }
    out
}

fn never_the_records() -> String {
    format!(":(exclude,top){}", crate::reporting::PROJECT_SUBDIR)
}

fn in_the_records(path: &str) -> String {
    format!(
        "Tree entry `{path}` is refused: it is inside Resolute's own `{}` records folder, or a name that folds to it on \
         some platform, and that folder is never shared. The operator renames it and shares again; nothing from this \
         tree was checked out.",
        crate::reporting::PROJECT_SUBDIR
    )
}

fn ignored_configuration(held: &Held) -> Result<Option<String>, String> {
    let raw = held.git_output(&["ls-files", "-o", "-i", "-z", "--exclude-standard", "--", &never_the_records()], None)?;
    for record in raw.split(|byte| *byte == 0).filter(|record| !record.is_empty()) {
        let path = String::from_utf8_lossy(record);
        if path != ATTRIBUTES && tree_check::carries_git_configuration(&path) {
            return Ok(Some(format!(
                "Tree entry `{path}` is refused: it is git configuration the folder's ignore rules leave out, and git \
                 would still obey it while adding files. The operator removes or renames it and shares again; nothing \
                 from this tree was checked out."
            )));
        }
    }
    Ok(None)
}

fn is_lockable(path: &str) -> bool {
    let extension_in = |name: &str, list: &[&str]| name.rsplit_once('.').is_some_and(|(_, extension)| list.contains(&extension.to_ascii_lowercase().as_str()));
    let mut components: Vec<&str> = path.split('/').collect();
    let last = components.pop().unwrap_or_default();
    extension_in(last, LOCKABLE_FILES) || components.iter().any(|folder| extension_in(folder, LOCKABLE_BUNDLES))
}

fn holds_exactly(path: &Path, expected: &[u8]) -> bool {
    use std::io::Read;
    let Ok(mut file) = crate::storage::atomic::open_regular_file(path, true) else { return false };
    if !file.metadata().is_ok_and(|found| found.len() == expected.len() as u64) {
        return false;
    }
    let mut held = vec![0; expected.len()];
    file.read_exact(&mut held).is_ok() && held == expected
}

fn waiting_to_be_added(held: &Held) -> Result<Vec<(String, std::fs::Metadata)>, String> {
    let raw = held.git_output(&["ls-files", "-o", "-z", "--exclude-standard", "--", &never_the_records()], None)?;
    let mut out = Vec::new();
    for record in raw.split(|byte| *byte == 0).filter(|record| !record.is_empty()) {
        let path = std::str::from_utf8(record).map_err(|_| {
            format!(
                "A file under {} has a name that is not UTF-8, so it cannot be checked. The operator renames it \
                 and shares again; nothing was shared.",
                held.work_tree.display()
            )
        })?;
        let found = std::fs::symlink_metadata(held.work_tree.join(path.trim_end_matches('/')))
            .map_err(|err| format!("{path} cannot be read: {err}. The operator fixes it and shares again."))?;
        out.push((path.to_string(), found));
    }
    Ok(out)
}

fn as_entry(path: &str, found: &std::fs::Metadata) -> Entry {
    let mode = if path.ends_with('/') {
        "160000"
    } else if found.file_type().is_symlink() {
        "120000"
    } else if found.permissions().mode() & 0o111 != 0 {
        "100755"
    } else {
        "100644"
    };
    Entry { mode: mode.into(), kind: if mode == "160000" { "commit" } else { "blob" }.into(), oid: String::new(), path: path.trim_end_matches('/').into() }
}

fn first_not_stored_whole(held: &Held, entries: &[Entry]) -> Result<Option<usize>, String> {
    let blobs: Vec<usize> = (0..entries.len()).filter(|at| entries[*at].kind == "blob").collect();
    let asked: String = blobs.iter().map(|at| format!("{}\n", entries[*at].oid)).collect();
    let sizes = held.git_text(&["cat-file", "--batch-check=%(objectsize)"], Some(asked.as_bytes()))?;
    for (at, size) in blobs.into_iter().zip(sizes.lines()) {
        let entry = &entries[at];
        let size: u64 = size.trim().parse().map_err(|_| format!("git gave no size for `{}`. This is Resolute's own fault to report; nothing was shared.", entry.path))?;
        if !(is_lockable(&entry.path) || size > LARGE_BYTES) {
            continue;
        }
        let pointer = size <= POINTER_MOST && held.git_output(&["cat-file", "blob", &entry.oid], None)?.starts_with(LFS_POINTER.as_bytes());
        if !pointer {
            return Ok(Some(at));
        }
    }
    Ok(None)
}

fn not_stored_whole(held: &Held, entries: &[Entry]) -> Result<Option<String>, String> {
    Ok(first_not_stored_whole(held, entries)?.map(|at| {
        format!(
            "Tree entry `{}` is refused: it is a media or large file and was not stored whole through git-lfs, \
             which happens when it grows while it is being shared. The operator shares again once it is finished; \
             nothing from this tree was checked out.",
            entries[at].path
        )
    }))
}

fn credential_tree_refusal(held: &Held, entries: &[Entry]) -> Result<Option<String>, String> {
    for entry in entries.iter().filter(|entry| entry.kind == "blob" && super::credentials::share_candidate(Path::new(&entry.path))) {
        let size = held.git_text(&["cat-file", "-s", &entry.oid], None)?.parse::<u64>().unwrap_or(u64::MAX);
        if size > 8 * 1024 * 1024 { continue; }
        let content = held.git_output(&["cat-file", "blob", &entry.oid], None)?;
        if super::credentials::share_holds_values(Path::new(&entry.path), &content) {
            return Ok(Some(format!("Tree entry `{}` holds project credential values and is refused. The operator removes it from the shared content and any included history, or shares only a current state without credentials; nothing from this tree was checked out.", entry.path)));
        }
    }
    Ok(None)
}

fn checked_tree(held: &Held, ours: &str) -> Result<(String, Vec<Entry>), String> {
    let tree = held.git_text(&["write-tree"], None)?;
    let entries = held.tree_listing(&tree)?;
    if let Some(inside) = entries.iter().find(|entry| tree_check::lies_under(&entry.path, crate::reporting::PROJECT_SUBDIR)) {
        return Err(in_the_records(&inside.path));
    }
    if let Some(refusal) = tree_check::tree_refusal(&entries, ours) {
        return Err(refusal);
    }
    if let Some(refusal) = credential_tree_refusal(held, &entries)? { return Err(refusal); }
    match not_stored_whole(held, &entries)? {
        Some(refusal) => Err(refusal),
        None => Ok((tree, entries)),
    }
}

fn share_lock(root: &Path, resolute: &Path, busy: &str) -> Result<std::fs::File, String> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    match std::fs::DirBuilder::new().mode(0o700).create(resolute) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(format!("{} could not be made to hold this share: {err}. Nothing was changed. The operator fixes Resolute's data folder and shares again.", resolute.display())),
    }
    let folder = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(resolute)
        .map_err(|err| format!("{} cannot be opened to hold this share: {err}. Nothing was changed. The operator fixes that folder and shares again.", resolute.display()))?;
    // SAFETY: a valid descriptor for the folder just opened, which the returned file keeps open.
    if unsafe { libc::flock(folder.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::WouldBlock {
            return Err(format!("A share of {} is running now, so {busy}", root.display()));
        }
        return Err(format!("{} could not be locked for this share: {err}. Nothing was changed. The operator fixes that folder and shares again.", resolute.display()));
    }
    Ok(folder)
}

fn unfinished_cleared(root: &Path, git_dir: &Path) -> Result<Option<PathBuf>, String> {
    let Ok(found) = std::fs::symlink_metadata(git_dir) else { return Ok(None) };
    if !found.is_dir() {
        return Err(format!(
            "{} is not a folder a share made (it is a link or a file), so nothing was changed. The operator removes it \
             and shares again.",
            git_dir.display()
        ));
    }
    if std::fs::symlink_metadata(git_dir.join(ATTRIBUTES_RECORD)).is_ok_and(|record| record.is_file()) {
        return Err(format!("{} is already held ready to share, from {}. Nothing was changed.", root.display(), git_dir.display()));
    }
    let at_root = root.join(ATTRIBUTES);
    if let Ok(planned) = crate::storage::atomic::read_regular(git_dir.join(ATTRIBUTES_PLANNED))
        && holds_exactly(&at_root, &planned)
    {
        std::fs::remove_file(&at_root).map_err(|err| {
            format!("{} was written by a share that did not finish and could not be removed: {err}. The operator removes it and shares again.", at_root.display())
        })?;
    }
    std::fs::remove_dir_all(git_dir).map_err(|err| {
        format!("{} is left from a share that did not finish and could not be removed: {err}. The operator removes that folder and shares again.", git_dir.display())
    })?;
    Ok(Some(git_dir.to_path_buf()))
}

fn written_fresh(path: &Path, text: &str) -> Result<(), String> {
    crate::storage::atomic::write_new(path, text.as_bytes(), crate::storage::perms::Policy::configured_for_operator(), crate::storage::perms::Class::Private).map_err(|err| {
        format!(
            "{} could not be written: {err}. Nothing was shared, and the half-made repository is removed. Something other than \
             this share put a file or link at that path; the operator removes it and shares again.",
            path.display()
        )
    })
}

fn exited_unreaped(pid: i32) -> bool {
    // SAFETY: waitid writes only into the zeroed siginfo it is given, and WNOWAIT leaves the child
    // unreaped, so the caller still owns its id; si_pid is read from that same siginfo.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT) != 0 || info.si_pid() != 0
    }
}

const GIT_FOLDER_ENTRIES: usize = 1_000_000;

fn linked_inside(git: &Path) -> Result<Option<String>, String> {
    let top = crate::storage::listing::HeldFolder::opened_at(git).map_err(|err| format!("{} cannot be read: {err}", git.display()))?;
    let mut pending: Vec<(PathBuf, std::rc::Rc<crate::storage::listing::HeldFolder>, Option<std::ffi::OsString>)> = vec![(git.to_path_buf(), std::rc::Rc::new(top), None)];
    let mut remaining = GIT_FOLDER_ENTRIES;
    while let Some((folder, parent, inside)) = pending.pop() {
        let held = match inside {
            None => parent,
            Some(name) => std::rc::Rc::new(parent.opened_inside(&name).map_err(|err| format!("{} cannot be read: {err}", folder.display()))?),
        };
        let names = held.names_listed().map_err(|err| format!("{} cannot be read: {err}", folder.display()))?;
        for name in names {
            let name = name.map_err(|err| format!("{} cannot be read: {err}", folder.display()))?;
            remaining = remaining.checked_sub(1).ok_or_else(|| format!("it holds more than {GIT_FOLDER_ENTRIES} entries"))?;
            let path = folder.join(&name);
            let kind = held.kind_of_entry(&name).map_err(|err| format!("{} cannot be read: {err}", path.display()))?;
            if kind.is_symlink() {
                return Ok(Some(path.strip_prefix(git).unwrap_or(&path).display().to_string()));
            }
            if kind.is_dir() {
                pending.push((path, held.clone(), Some(name)));
            }
        }
    }
    Ok(None)
}

fn borrowed_history(root: &Path) -> Option<String> {
    borrowed_in(&root.join(".git"), root)
}

fn borrowed_in(git: &Path, root: &Path) -> Option<String> {
    let pointers = [".git", "commondir", "objects/info/alternates", "objects/info/http-alternates"];
    let named = match pointers.iter().find(|inside| std::fs::symlink_metadata(git.join(inside)).is_ok()) {
        Some(inside) => inside.to_string(),
        None => match linked_inside(git) {
            Ok(Some(linked)) => linked,
            Ok(None) => return None,
            Err(why) => {
                return Some(format!(
                    "{} could not be checked for links to another repository: {why}. Nothing was shared. The operator \
                     repairs it, or shares from the current state instead.",
                    git.display()
                ));
            }
        },
    };
    Some(format!(
        "`.git/{named}` in {} is refused: it can point the folder's history at another repository, so taking that history \
         could share another repository's files. Nothing was shared. The operator removes it, or shares from the \
         current state instead.",
        root.display()
    ))
}

const SNAPSHOT: &str = "history-snapshot";

fn snapshot_of(git: &Path, into: &Path) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    let unread = |path: &Path, err: std::io::Error| {
        format!(
            "{} could not be copied aside to take its history: {err}. Nothing was shared. The operator repairs it, or shares \
             from the current state instead.",
            path.display()
        )
    };
    std::fs::DirBuilder::new().mode(0o700).create(into).map_err(|err| unread(into, err))?;
    let mut pending = vec![PathBuf::new()];
    let mut remaining = GIT_FOLDER_ENTRIES;
    while let Some(inside) = pending.pop() {
        let from = git.join(&inside);
        let held = crate::tools::beneath::directory_beneath(git, &from).map_err(|err| unread(&from, err))?;
        for entry in std::fs::read_dir(crate::tools::beneath::descriptor_path(&held)).map_err(|err| unread(&from, err))? {
            let entry = entry.map_err(|err| unread(&from, err))?;
            remaining = remaining.checked_sub(1).ok_or_else(|| unread(git, std::io::Error::other(format!("it holds more than {GIT_FOLDER_ENTRIES} entries"))))?;
            let name = inside.join(entry.file_name());
            let kind = entry.file_type().map_err(|err| unread(&git.join(&name), err))?;
            if kind.is_symlink() {
                return Err(format!(
                    "`.git/{}` in {} is refused: it is a symbolic link, which can point the folder's history at another \
                     repository. Nothing was shared. The operator removes it, or shares from the current state instead.",
                    name.display(),
                    git.parent().unwrap_or(git).display()
                ));
            }
            if kind.is_dir() {
                std::fs::DirBuilder::new().mode(0o700).create(into.join(&name)).map_err(|err| unread(&git.join(&name), err))?;
                pending.push(name);
            } else if kind.is_file() {
                let mut source = crate::tools::beneath::open_read_beneath(git, &git.join(&name)).map_err(|err| unread(&git.join(&name), err))?;
                let mut copy = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(into.join(&name)).map_err(|err| unread(&git.join(&name), err))?;
                std::io::copy(&mut source, &mut copy).map_err(|err| unread(&git.join(&name), err))?;
            }
        }
    }
    Ok(())
}

fn taken_history(held: &Held, root: &Path) -> Result<(String, usize), String> {
    let limit = held.limit;
    let started = Instant::now();
    let snapshot = held.git_dir.join(SNAPSHOT);
    let source = snapshot.display().to_string();
    let fetched = snapshot_of(&root.join(".git"), &snapshot)
        .and_then(|()| borrowed_in(&snapshot, root).map_or(Ok(()), Err))
        .and_then(|()| held.fetch_within(&["protocol.file.allow=always"], &["fetch", "-q", "--no-tags", "--no-write-fetch-head", "--no-recurse-submodules", STRICT_UPLOAD_PACK, &source, "+HEAD:refs/imported/head"]));
    let _ = std::fs::remove_dir_all(&snapshot);
    fetched?;
    let head = held.git_text(&["rev-parse", "--verify", "-q", "refs/imported/head^{commit}"], None).map_err(|_| {
        format!(
            "The current version of {} is not a commit (its HEAD names something other than a commit or a tag of one), so its history has no \
             line to follow. Nothing was shared. The operator checks out a branch and shares again.",
            root.display()
        )
    })?;
    let listed = held.git_text(&["rev-list", &head], None)?;
    let commits: Vec<&str> = listed.lines().collect();
    let mut versions_of: std::collections::BTreeMap<(String, String), (String, Entry)> = std::collections::BTreeMap::new();
    for commit in &commits {
        if started.elapsed() > limit {
            return Err(format!(
                "Checking every earlier version of {} did not finish within {} seconds, so nothing was shared. The \
                 operator shares from the current state instead.",
                root.display(),
                limit.as_secs()
            ));
        }
        let mut entries = held.tree_listing(commit)?;
        entries.retain(|entry| !(entry.path == ATTRIBUTES && entry.kind == "blob" && matches!(entry.mode.as_str(), "100644" | "100755")));
        let inside = entries.iter().find(|entry| tree_check::lies_under(&entry.path, crate::reporting::PROJECT_SUBDIR)).map(|entry| in_the_records(&entry.path));
        if let Some(refusal) = inside.or_else(|| tree_check::tree_refusal(&entries, "")) {
            return Err(format!("An earlier version ({commit}) holds a shape that is never shared. {refusal} Share it from its current state instead, which leaves that history at home."));
        }
        for entry in entries.into_iter().filter(|entry| entry.kind == "blob") {
            versions_of.entry((entry.oid.clone(), entry.path.clone())).or_insert_with(|| (commit.to_string(), entry));
        }
    }
    let (first_seen, blobs): (Vec<String>, Vec<Entry>) = versions_of.into_values().unzip();
    if let Some(refusal) = credential_tree_refusal(held, &blobs)? { return Err(format!("An earlier version holds credential values. {refusal} Share from the current state to leave that history at home.")); }

    if let Some(at) = first_not_stored_whole(held, &blobs)? {
        return Err(format!(
            "An earlier version ({}) holds `{}`, a media or large file stored as itself rather than through git-lfs, so \
             nothing was shared. Share it from its current state instead, which leaves that history at home.",
            first_seen[at], blobs[at].path
        ));
    }
    Ok((head, commits.len()))
}

#[cfg(test)]
fn share_with(git_dir: &Path, root: &Path, tools: Tools, history: History) -> Result<Shared, String> {
    share_within(git_dir, root, tools, history, STEP_LIMIT)
}

#[cfg(test)]
fn share_within(git_dir: &Path, root: &Path, tools: Tools, history: History, limit: Duration) -> Result<Shared, String> {
    share_admitted_within(git_dir, root, tools, history, limit, &|| Ok(()))
}

fn share_admitted_within(git_dir: &Path, root: &Path, tools: Tools, history: History, limit: Duration, admitted: &dyn Fn() -> Result<(), String>) -> Result<Shared, String> {
    a_real_folder(root, "files")?;
    let resolute = root.join(crate::reporting::PROJECT_SUBDIR);
    a_real_folder(&resolute, "records")?;
    let shares = git_dir.parent().ok_or_else(|| format!("{} has no folder above it to hold shares, so nothing was shared. The operator fixes Resolute's data folder and shares again.", git_dir.display()))?;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(shares).map_err(|err| format!("{} could not be made: {err}. Nothing was shared. The operator fixes Resolute's data folder and shares again.", shares.display()))?;
    a_real_folder(shares, "shared repositories")?;
    let git_dir = git_dir.to_path_buf();
    let _sharing = share_lock(root, &the_lock_of(&git_dir), "this one changed nothing. The operator waits for it to finish and shares again.")?;
    admitted()?;
    let cleared = unfinished_cleared(root, &git_dir)?;
    let kept_size = history_kept(root);
    if history == History::Taken && kept_size.is_none() {
        return Err(format!(
            "{} has no history of its own here to take, so nothing was shared. The operator shares it from its \
             current state instead.",
            root.display()
        ));
    }
    if history == History::Taken
        && let Some(refusal) = borrowed_history(root)
    {
        return Err(refusal);
    }
    std::fs::DirBuilder::new().mode(0o700).create(&git_dir).map_err(|err| format!("{} could not be made: {err}. The operator fixes its folder and shares again.", git_dir.display()))?;
    let mut unfinished = Unfinished { git_dir: git_dir.clone(), attributes: None, finished: false };
    let empty = git_dir.join(EMPTY);
    std::fs::DirBuilder::new().mode(0o700).create(&empty).map_err(|err| err.to_string())?;
    let held = Held { git_dir: git_dir.clone(), work_tree: root.to_path_buf(), empty, lfs: tools.lfs, limit };
    held.git_output(&["init", "-q", "--bare", "--template=", "--initial-branch=main"], None)?;
    std::fs::DirBuilder::new().mode(0o700).create(git_dir.join("info")).map_err(|err| err.to_string())?;
    written_fresh(&git_dir.join("info").join("exclude"), &format!("/{}/\n", crate::reporting::PROJECT_SUBDIR))?;

    let waiting = waiting_to_be_added(&held)?;
    let large: Vec<String> = waiting
        .iter()
        .filter(|(path, found)| found.is_file() && found.len() > LARGE_BYTES && path != ATTRIBUTES)
        .map(|(path, _)| path.clone())
        .collect();
    let attributes = generated_attributes(&large);
    let ours = held.git_text(&["hash-object", "-t", "blob", "--no-filters", "--stdin"], Some(attributes.as_bytes()))?;
    let at_root = root.join(ATTRIBUTES);
    let already = match std::fs::symlink_metadata(&at_root) {
        Ok(found) if found.is_file() => holds_exactly(&at_root, attributes.as_bytes()),
        Ok(_) => false,
        Err(_) => {
            written_fresh(&git_dir.join(ATTRIBUTES_PLANNED), &attributes)?;
            crate::storage::atomic::write_new(&at_root, attributes.as_bytes(), crate::storage::perms::Policy::configured_for_operator(), crate::storage::perms::Class::Shareable)
                .map_err(|err| format!("{} could not be written: {err}. The operator fixes the folder and shares again.", at_root.display()))?;
            unfinished.attributes = Some((at_root.clone(), attributes.clone()));
            true
        }
    };
    let mut before: Vec<Entry> = waiting.iter().filter(|(path, _)| path != ATTRIBUTES).map(|(path, found)| as_entry(path, found)).collect();
    before.push(Entry { mode: "100644".into(), kind: "blob".into(), oid: if already { ours.clone() } else { String::new() }, path: ATTRIBUTES.into() });
    if let Some(inside) = before.iter().find(|entry| tree_check::lies_under(&entry.path, crate::reporting::PROJECT_SUBDIR)) {
        return Err(in_the_records(&inside.path));
    }
    if let Some(refusal) = tree_check::tree_refusal(&before, &ours) {
        return Err(refusal);
    }
    if let Some(refusal) = ignored_configuration(&held)? {
        return Err(refusal);
    }

    let checked: Vec<u8> = waiting.iter().flat_map(|(path, _)| format!(":(literal){path}\0").into_bytes()).collect();
    if !checked.is_empty() {
        held.git_output(&["add", "--pathspec-from-file=-", "--pathspec-file-nul"], Some(&checked))?;
    }
    held.git_output(&["add", "-f", "--", ATTRIBUTES], None)?;
    let (tree, entries) = checked_tree(&held, &ours)?;
    let taken = match history {
        History::LeftHome => None,
        History::Taken => Some(taken_history(&held, root)?),
    };
    let mut asked = vec!["commit-tree", tree.as_str(), "-m", "The current state, shared"];
    if let Some((parent, _)) = &taken {
        asked.extend(["-p", parent.as_str()]);
    }
    let commit = held.git_text(&asked, None)?;
    held.git_output(&["update-ref", "refs/heads/main", &commit], None)?;
    if taken.is_some() {
        held.git_output(&["update-ref", "-d", "refs/imported/head"], None)?;
    }
    written_fresh(&git_dir.join(ATTRIBUTES_RECORD), &format!("{ours}\n"))?;
    unfinished.finished = true;
    let history_taken = taken.map_or(0, |(_, commits)| commits);
    Ok(Shared { files: entries.len(), history_kept: kept_size, history_taken, cleared })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELD: &str = "repository";
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Scratch(PathBuf);

    impl Scratch {
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
            let _ = std::fs::remove_dir_all(PathBuf::from(format!("{}.shares", self.0.display())));
        }
    }

    fn shares_of(root: &Path) -> PathBuf {
        PathBuf::from(format!("{}.shares", root.display())).join("held")
    }

    fn scratch(tag: &str) -> Scratch {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let at = crate::storage::scratch::root().join(format!("project-repo-{tag}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&at);
        std::fs::create_dir_all(&at).expect("a scratch directory");
        Scratch(at)
    }

    fn untested_lfs() -> Tools {
        Tools { lfs: None }
    }

    fn a_project(tag: &str) -> Scratch {
        let dir = scratch(tag);
        let records = dir.path().join(crate::reporting::PROJECT_SUBDIR);
        std::fs::create_dir(&records).unwrap();
        std::fs::write(records.join("context.md"), "kept local").unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(dir.path().join("notes.md"), "notes\n").unwrap();
        dir
    }

    fn held_at(root: &Path) -> Held {
        let git_dir = shares_of(root);
        Held { empty: git_dir.join(EMPTY), git_dir, work_tree: root.to_path_buf(), lfs: None, limit: STEP_LIMIT }
    }

    fn no_repository_at(root: &Path) -> bool {
        std::fs::symlink_metadata(shares_of(root)).is_err()
    }

    fn git_in(dir: &Path, args: &[&str]) -> String {
        let done = Command::new(GIT)
            .args(["-c", "user.name=t", "-c", "user.email=t@t.invalid", "-c", "init.defaultBranch=main", "-c", "commit.gpgSign=false"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(done.status.success(), "{args:?}: {}", String::from_utf8_lossy(&done.stderr));
        String::from_utf8_lossy(&done.stdout).trim().to_string()
    }

    fn a_nested_repository(root: &Path) {
        let at = root.join("vendor/lib");
        std::fs::create_dir_all(&at).unwrap();
        std::fs::write(at.join("f"), "f").unwrap();
        git_in(&at, &["init", "-q"]);
        git_in(&at, &["add", "f"]);
        git_in(&at, &["commit", "-qm", "m"]);
    }

    fn listed(held: &Held) -> Vec<String> {
        held.tree_listing("main").unwrap().into_iter().map(|entry| entry.path).collect()
    }

    #[test]
    fn control_a_plain_folder_is_shared_as_one_root_commit_with_resolutes_attributes() {
        let dir = a_project("plain");
        let shared = share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::LeftHome).expect("an ordinary folder was refused");
        assert_eq!(shared.files, 3, "src/main.rs, notes.md and the attributes file");
        assert_eq!(shared.history_kept, None);
        let held = held_at(dir.path());
        assert_eq!(held.git_text(&["rev-list", "--count", "main"], None).unwrap(), "1");
        assert_eq!(listed(&held), [".gitattributes", "notes.md", "src/main.rs"], "the project's own records were shared or a file was missed");
        let ours = std::fs::read_to_string(held.git_dir.join(ATTRIBUTES_RECORD)).unwrap();
        assert_eq!(held.git_text(&["rev-parse", "main:.gitattributes"], None).unwrap(), ours.trim());
        let again = share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::LeftHome).err().expect("a second share was not refused");
        assert!(again.contains("already held"), "{again}");
    }

    #[test]
    fn shares_keep_public_credential_named_files_including_history() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("public credential named share", Some(&reason), "this library gate after the operator frees scratch space"); return;
        }
        for history in [History::LeftHome, History::Taken] {
            let dir = a_project("public-credential-share");
            if matches!(history, History::Taken) { an_old_history(dir.path()); }
            for (name, content) in [(".envrc", "use flake\n"), ("region.tfvars", "region = \"us-east-1\"\n"), ("ca.pem", "-----BEGIN CERTIFICATE-----\npubliccertificatebody\n-----END CERTIFICATE-----\n"), ("vendor/testdata/demo.pem", "privatefixturebody"), ("talk.key", "ordinary keynote deck")] {
                let path = dir.path().join(name); std::fs::create_dir_all(path.parent().unwrap()).unwrap(); std::fs::write(path, content).unwrap();
            }
            if matches!(history, History::Taken) { git_in(dir.path(), &["add", "."]); git_in(dir.path(), &["commit", "-qm", "public files"]); }
            let shared = share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), history);
            if matches!(history, History::Taken) {
                let why = shared.err().expect("the control failed: project records were shared from history");
                assert!(why.contains(".resolute/context.md") && why.contains("records"), "{why}");
            } else { shared.unwrap_or_else(|why| panic!("public credential-named files refused: {why}")); }
        }
    }

    #[test]
    fn public_credential_names_do_not_block_a_public_history() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("public credential named history", Some(&reason), "this library gate after the operator frees scratch space"); return;
        }
        let dir = a_project("public-credential-history");
        an_old_history(dir.path());
        for (name, content) in [(".envrc", "use flake\n"), ("region.tfvars", "region = \"us-east-1\"\n"), ("ca.pem", "-----BEGIN CERTIFICATE-----\npubliccertificatebody\n-----END CERTIFICATE-----\n"), ("vendor/testdata/demo.pem", "privatefixturebody"), ("talk.key", "ordinary keynote deck")] {
            let path = dir.path().join(name); std::fs::create_dir_all(path.parent().unwrap()).unwrap(); std::fs::write(path, content).unwrap();
        }
        git_in(dir.path(), &["add", "--", ".envrc", "region.tfvars", "ca.pem", "vendor/testdata/demo.pem", "talk.key"]);
        git_in(dir.path(), &["commit", "-qm", "public files"]);
        share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::Taken).unwrap_or_else(|why| panic!("public credential-named history refused: {why}"));
    }

    #[test]
    fn credential_files_are_named_and_refused_in_current_and_historical_shares() {
        if let Some(reason) = crate::enforcement::scratch_short_of(8 * 1024 * 1024) {
            crate::enforcement::stood_down("project credential fixture", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        for history in [History::LeftHome, History::Taken] {
            let dir = a_project("credential-share");
            if matches!(history, History::Taken) { an_old_history(dir.path()); }
            std::fs::write(dir.path().join(".env"), "SALT=orchardglasspebble\n").unwrap();
            if matches!(history, History::Taken) {
                git_in(dir.path(), &["add", ".env"]);
                git_in(dir.path(), &["commit", "-qm", "credential"]);
                git_in(dir.path(), &["rm", "-q", ".env"]);
                git_in(dir.path(), &["commit", "-qm", "removed"]);
            }
            let why = share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), history).err().expect("credential file was shared");
            assert!(why.contains(".env") && why.contains("credential") && why.contains("operator"), "{why}");
            assert!(no_repository_at(dir.path()));
        }
        let dir = a_project("example-share");
        std::fs::write(dir.path().join(".env.example"), "SALT=examplevalue\n").unwrap();
        assert!(share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::LeftHome).is_ok());
    }

    #[test]
    fn a_folder_holding_a_refused_shape_is_refused_naming_it_before_anything_is_added() {
        type Plant = fn(&Path);
        let rows: Vec<(&str, &str, Plant)> = vec![
            ("a nested repository", "vendor/lib", a_nested_repository),
            ("a nested attributes file", "docs/.gitattributes", |root| {
                std::fs::create_dir_all(root.join("docs")).unwrap();
                std::fs::write(root.join("docs/.gitattributes"), "* filter=lfs\n").unwrap();
            }),
            ("a root attributes file of the operator's own", ".gitattributes", |root| std::fs::write(root.join(".gitattributes"), "* filter=lfs\n").unwrap()),
            ("a submodule list", ".gitmodules", |root| std::fs::write(root.join(".gitmodules"), "[submodule]\n").unwrap()),
            ("an lfs configuration", "assets/.lfsconfig", |root| {
                std::fs::create_dir_all(root.join("assets")).unwrap();
                std::fs::write(root.join("assets/.lfsconfig"), "[lfs]\n").unwrap();
            }),
            ("a symbolic link", "link", |root| std::os::unix::fs::symlink("notes.md", root.join("link")).unwrap()),
        ];
        for (what, path, plant) in rows {
            let dir = a_project("refused");
            plant(dir.path());
            let planted_attributes = std::fs::read(dir.path().join(ATTRIBUTES)).ok();
            let why = share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::LeftHome).err().unwrap_or_else(|| panic!("{what} was shared"));
            assert!(why.contains(&format!("`{path}`")) && why.contains("nothing from this tree"), "{what}: {why}");
            assert!(no_repository_at(dir.path()), "{what}: the refused share left its repository behind");
            assert_eq!(std::fs::read(dir.path().join(ATTRIBUTES)).ok(), planted_attributes, "{what}: the refused share left or changed an attributes file");
        }
    }

    #[test]
    fn the_tree_written_is_checked_again_after_adding() {
        let dir = a_project("rechecked");
        share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::LeftHome).expect("an ordinary folder was refused");
        let held = held_at(dir.path());
        let ours = std::fs::read_to_string(held.git_dir.join(ATTRIBUTES_RECORD)).unwrap();
        held.git_output(&["read-tree", "main"], None).unwrap();
        assert!(checked_tree(&held, ours.trim()).is_ok(), "the control failed: the shared tree itself was refused");
        let commit = held.git_text(&["rev-parse", "main"], None).unwrap();
        held.git_output(&["update-index", "--add", "--cacheinfo", &format!("160000,{commit},vendor/lib")], None).unwrap();
        let why = checked_tree(&held, ours.trim()).expect_err("a gitlink in the written tree was accepted");
        assert!(why.contains("`vendor/lib`") && why.contains("gitlink"), "{why}");
    }

    #[test]
    fn adopting_never_reuses_the_old_metadata_and_keeps_its_history_at_home() {
        let dir = a_project("adopt");
        let root = dir.path();
        git_in(root, &["init", "-q"]);
        std::fs::write(root.join("secret.txt"), "an old secret\n").unwrap();
        git_in(root, &["add", "secret.txt"]);
        git_in(root, &["commit", "-qm", "old"]);
        let secret = git_in(root, &["rev-parse", "HEAD:secret.txt"]);
        git_in(root, &["rm", "-q", "secret.txt"]);
        git_in(root, &["commit", "-qm", "gone"]);
        let marker = root.join("planted-ran");
        let script = root.join(".git/planted.sh");
        std::fs::write(&script, format!("#!/bin/sh\necho ran >> '{}'\ncat\n", marker.display())).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        for hook in ["pre-commit", "post-commit", "post-checkout", "reference-transaction"] {
            std::fs::copy(&script, root.join(".git/hooks").join(hook)).unwrap();
        }
        let elsewhere = root.join(".git/elsewhere-objects");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let mut config = std::fs::read_to_string(root.join(".git/config")).unwrap();
        config.push_str(&format!(
            "[core]\n\tfsmonitor = {0}\n\thooksPath = {1}\n[filter \"planted\"]\n\tclean = {0}\n\trequired = true\n",
            script.display(),
            root.join(".git/hooks").display()
        ));
        std::fs::write(root.join(".git/config"), config).unwrap();
        std::fs::create_dir_all(root.join(".git/info")).unwrap();
        std::fs::write(root.join(".git/info/attributes"), "* filter=planted\n").unwrap();
        std::fs::create_dir_all(root.join(".git/objects/info")).unwrap();
        std::fs::write(root.join(".git/objects/info/alternates"), format!("{}\n", elsewhere.display())).unwrap();
        git_in(root, &["status", "--porcelain"]);
        assert!(marker.exists(), "the control failed: the planted monitor did not run under plain git, so this test could not see a reuse");
        std::fs::remove_file(&marker).unwrap();

        let shared = share_with(&shares_of(root), root, untested_lfs(), History::LeftHome).expect("adopting an ordinary repository was refused");
        assert!(!marker.exists(), "a planted hook, monitor or filter from the adopted repository ran");
        assert!(shared.history_kept.is_some_and(|bytes| bytes > 0), "the old history's size was not measured: {:?}", shared.history_kept);
        let held = held_at(root);
        assert_eq!(held.git_text(&["rev-list", "--count", "main"], None).unwrap(), "1", "the adopted history was carried over");
        assert!(held.git_output(&["cat-file", "-e", &secret], None).is_err(), "a file deleted from the old history reached the new one");
        let made = std::fs::read_to_string(held.git_dir.join("config")).unwrap();
        assert!(!made.contains("planted") && !made.contains("fsmonitor") && !made.contains("hooksPath"), "the old config was reused: {made}");
        assert!(!held.git_dir.join("objects/info/alternates").exists(), "the old alternates were reused");
        assert!(!held.git_dir.join("hooks").exists() && std::fs::read_dir(&held.empty).unwrap().next().is_none(), "hooks were installed into the held repository");
        assert_eq!(listed(&held), [".gitattributes", "notes.md", "src/main.rs"]);
    }

    fn an_old_history(root: &Path) -> String {
        git_in(root, &["init", "-q"]);
        std::fs::write(root.join("secret.txt"), "an old secret\n").unwrap();
        git_in(root, &["add", "secret.txt"]);
        git_in(root, &["commit", "-qm", "old"]);
        let secret = git_in(root, &["rev-parse", "HEAD:secret.txt"]);
        git_in(root, &["rm", "-q", "secret.txt"]);
        git_in(root, &["commit", "-qm", "gone"]);
        secret
    }

    #[test]
    fn a_history_taken_on_request_keeps_every_version_under_the_shared_one() {
        let dir = a_project("taken");
        let secret = an_old_history(dir.path());
        let marker = dir.path().join("planted-ran");
        let script = dir.path().join(".git/planted.sh");
        std::fs::write(&script, format!("#!/bin/sh\necho ran >> '{}'\ncat\n", marker.display())).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut config = std::fs::read_to_string(dir.path().join(".git/config")).unwrap();
        config.push_str(&format!("[core]\n\tfsmonitor = {0}\n[uploadpack]\n\tpackObjectsHook = {0}\n", script.display()));
        std::fs::write(dir.path().join(".git/config"), config).unwrap();
        for hook in ["pre-upload-pack", "post-upload-pack", "reference-transaction"] {
            std::fs::copy(&script, dir.path().join(".git/hooks").join(hook)).unwrap();
        }
        let shared = share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::Taken).expect("taking an ordinary history was refused");
        assert!(!marker.exists(), "something planted in the old repository ran while its history was taken");
        assert_eq!(shared.history_taken, 2);
        assert!(shared.history_kept.is_some_and(|bytes| bytes > 0), "the size of the history taken was not measured: {:?}", shared.history_kept);
        let held = held_at(dir.path());
        assert_eq!(held.git_text(&["rev-list", "--count", "main"], None).unwrap(), "3", "the old versions are not under the shared one");
        assert!(held.git_output(&["cat-file", "-e", &secret], None).is_ok(), "the control failed: a taken history lost an old file");
        assert!(held.git_output(&["rev-parse", "--verify", "-q", "refs/imported/head"], None).is_err(), "the import ref was left behind");
        assert_eq!(listed(&held), [".gitattributes", "notes.md", "src/main.rs"]);
    }

    #[test]
    fn a_history_holding_a_refused_shape_is_refused_naming_the_version_and_the_path() {
        let dir = a_project("taken-refused");
        an_old_history(dir.path());
        std::os::unix::fs::symlink("notes.md", dir.path().join("link")).unwrap();
        git_in(dir.path(), &["add", "link"]);
        git_in(dir.path(), &["commit", "-qm", "link"]);
        git_in(dir.path(), &["rm", "-q", "link"]);
        git_in(dir.path(), &["commit", "-qm", "unlinked"]);
        let why = share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::Taken).err().expect("a history holding a symbolic link was taken");
        assert!(why.contains("`link`") && why.contains("earlier version") && why.contains("current state instead"), "{why}");
        assert!(no_repository_at(dir.path()), "the refused share left its repository behind");
        assert!(share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::LeftHome).is_ok(), "the control failed: the current state alone was refused");
    }

    #[test]
    fn a_history_that_once_held_the_records_folder_is_refused() {
        let dir = a_project("taken-records");
        an_old_history(dir.path());
        git_in(dir.path(), &["add", "-f", ".resolute/context.md"]);
        git_in(dir.path(), &["commit", "-qm", "records"]);
        git_in(dir.path(), &["rm", "-q", "--cached", ".resolute/context.md"]);
        git_in(dir.path(), &["commit", "-qm", "unrecorded"]);
        let why = share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::Taken).err().expect("a history holding the records folder was taken");
        assert!(why.contains("`.resolute/context.md`") && why.contains("earlier version"), "{why}");
        assert!(no_repository_at(dir.path()));
    }

    fn a_second_repository(tag: &str) -> (Scratch, String) {
        let other = scratch(tag);
        git_in(other.path(), &["init", "-q"]);
        std::fs::write(other.path().join("private.txt"), "another repository\n").unwrap();
        git_in(other.path(), &["add", "private.txt"]);
        git_in(other.path(), &["commit", "-qm", "private"]);
        let commit = git_in(other.path(), &["rev-parse", "HEAD"]);
        (other, commit)
    }

    #[test]
    fn a_repository_that_points_at_another_is_refused_naming_it() {
        type Plant = fn(&Path, &Path);
        let rows: Vec<(&str, &str, Plant)> = vec![
            ("a gitdir pointer file", ".git/.git", |root, other| std::fs::write(root.join(".git/.git"), format!("gitdir: {}\n", other.join(".git").display())).unwrap()),
            ("a link to another repository", ".git/.git", |root, other| std::os::unix::fs::symlink(other.join(".git"), root.join(".git/.git")).unwrap()),
            ("a common folder elsewhere", ".git/commondir", |root, other| std::fs::write(root.join(".git/commondir"), format!("{}\n", other.join(".git").display())).unwrap()),
            ("alternates elsewhere", ".git/objects/info/alternates", |root, other| {
                std::fs::create_dir_all(root.join(".git/objects/info")).unwrap();
                std::fs::write(root.join(".git/objects/info/alternates"), format!("{}\n", other.join(".git/objects").display())).unwrap();
            }),
            ("http alternates", ".git/objects/info/http-alternates", |root, other| {
                std::fs::create_dir_all(root.join(".git/objects/info")).unwrap();
                std::fs::write(root.join(".git/objects/info/http-alternates"), format!("file://{}\n", other.join(".git/objects").display())).unwrap();
            }),
            ("a linked refs folder", ".git/refs", |root, other| {
                std::fs::rename(root.join(".git/refs"), root.join(".git/refs-moved")).unwrap();
                std::os::unix::fs::symlink(other.join(".git/refs"), root.join(".git/refs")).unwrap();
            }),
            ("a linked pack folder", ".git/objects/pack", |root, other| {
                std::fs::rename(root.join(".git/objects/pack"), root.join(".git/objects/pack-moved")).unwrap();
                std::os::unix::fs::symlink(other.join(".git/objects/pack"), root.join(".git/objects/pack")).unwrap();
            }),
            ("a linked heads folder", ".git/refs/heads", |root, other| {
                std::fs::rename(root.join(".git/refs/heads"), root.join(".git/refs/heads-moved")).unwrap();
                std::os::unix::fs::symlink(other.join(".git/refs/heads"), root.join(".git/refs/heads")).unwrap();
            }),
            ("a linked branch file", ".git/refs/heads/main", |root, other| {
                std::fs::remove_file(root.join(".git/refs/heads/main")).unwrap();
                std::os::unix::fs::symlink(other.join(".git/refs/heads/main"), root.join(".git/refs/heads/main")).unwrap();
            }),
            ("a linked object store", ".git/objects", |root, other| {
                std::fs::rename(root.join(".git/objects"), root.join(".git/objects-moved")).unwrap();
                std::os::unix::fs::symlink(other.join(".git/objects"), root.join(".git/objects")).unwrap();
            }),
        ];
        let mut missed = Vec::new();
        for (what, path, plant) in rows {
            let (other, _) = a_second_repository("borrowed-other");
            let dir = a_project("borrowed");
            an_old_history(dir.path());
            plant(dir.path(), other.path());
            match share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::Taken) {
                Ok(_) => missed.push(format!("{what}: the history was taken")),
                Err(why) if !(why.contains(&format!("`{path}`")) && why.contains("another repository")) => missed.push(format!("{what}: {why}")),
                Err(_) if !no_repository_at(dir.path()) => missed.push(format!("{what}: the refused share left its repository behind")),
                Err(_) => {}
            }
        }
        assert!(missed.is_empty(), "{missed:#?}");
    }

    #[test]
    fn the_history_fetch_reads_only_the_folders_own_repository() {
        let (other, private) = a_second_repository("strict-other");
        let dir = a_project("strict");
        an_old_history(dir.path());
        let own = git_in(dir.path(), &["rev-parse", "HEAD"]);
        share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::LeftHome).expect("an ordinary folder was refused");
        std::fs::write(dir.path().join(".git/.git"), format!("gitdir: {}\n", other.path().join(".git").display())).unwrap();
        let held = held_at(dir.path());
        let source = dir.path().join(".git").display().to_string();
        held.fetch_within(&["protocol.file.allow=always"], &["fetch", "-q", "--no-tags", "--no-write-fetch-head", "--no-recurse-submodules", STRICT_UPLOAD_PACK, &source, "+HEAD:refs/imported/head"])
            .expect("the folder's own history could not be fetched");
        let head = held.git_text(&["rev-parse", "refs/imported/head"], None).unwrap();
        assert_eq!(head, own, "the fetch took another repository's history");
        assert!(held.git_output(&["cat-file", "-e", &private], None).is_err(), "another repository's commit reached the share");
    }

    #[test]
    fn every_git_call_refuses_a_lazy_fetch() {
        let dir = a_project("lazy");
        let held = held_at(dir.path());
        let command = held.pinned_git(true);
        let set: Vec<(String, String)> = command.get_envs().filter_map(|(key, value)| Some((key.to_string_lossy().into_owned(), value?.to_string_lossy().into_owned()))).collect();
        assert!(set.contains(&("GIT_NO_LAZY_FETCH".to_string(), "1".to_string())), "{set:?}");
        assert!(set.iter().any(|(key, _)| key == "GIT_CONFIG_NOSYSTEM"), "the control failed: the environment was not read: {set:?}");
    }

    #[test]
    fn a_history_that_keeps_git_waiting_is_stopped_within_its_limit() {
        let dir = a_project("waiting");
        an_old_history(dir.path());
        let pipe = dir.path().join(".git/waiting-pipe");
        assert!(Command::new("/usr/bin/mkfifo").arg(&pipe).status().unwrap().success());
        let mut config = std::fs::read_to_string(dir.path().join(".git/config")).unwrap();
        config.push_str(&format!("[include]\n\tpath = {}\n", pipe.display()));
        std::fs::write(dir.path().join(".git/config"), config).unwrap();
        let own = shares_of(dir.path()).join(SNAPSHOT).display().to_string();
        let serving = || {
            std::fs::read_dir("/proc")
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|entry| std::fs::read(entry.path().join("cmdline")).ok())
                .map(|raw| String::from_utf8_lossy(&raw).replace('\0', " "))
                .filter(|line| line.contains("upload-pack") && !line.contains(" fetch ") && line.contains(&own))
                .count()
        };
        let release = || {
            use std::os::unix::fs::OpenOptionsExt;
            for _ in 0..8 {
                let _ = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&pipe);
            }
        };
        let root = dir.path().to_path_buf();
        let (send, heard) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(share_within(&shares_of(&root), &root, untested_lfs(), History::Taken, Duration::from_secs(3)));
        });
        let mut seen_waiting = false;
        let bound = Instant::now() + Duration::from_secs(60);
        let answer = loop {
            seen_waiting |= serving() > 0;
            if let Ok(answer) = heard.recv_timeout(Duration::from_millis(20)) {
                break answer;
            }
            if Instant::now() > bound {
                release();
                panic!("a history fetch held by a pipe was never stopped");
            }
        };
        let gone = Instant::now() + Duration::from_secs(5);
        while serving() > 0 && Instant::now() < gone {
            std::thread::sleep(Duration::from_millis(20));
        }
        let left = serving();
        release();
        assert!(seen_waiting, "the control failed: no upload-pack for this repository was ever seen waiting on the pipe");
        assert_eq!(left, 0, "the time limit stopped git but left the upload-pack it started waiting on the pipe");
        let why = answer.err().expect("a history behind a pipe was taken");
        assert!(why.contains("did not finish within 3 seconds"), "{why}");
        assert!(no_repository_at(dir.path()), "the stopped share left its repository behind");
    }

    #[test]
    fn a_link_planted_after_the_check_does_not_reach_the_history_taken() {
        let (other, private) = a_second_repository("late-other");
        git_in(other.path(), &["repack", "-adq"]);
        let dir = a_project("late-link");
        an_old_history(dir.path());
        let own = git_in(dir.path(), &["rev-parse", "HEAD"]);
        let root = dir.path().to_path_buf();
        let other_git = other.path().join(".git");
        let planter = std::thread::spawn(move || {
            let appeared = held_at(&root).git_dir;
            let bound = Instant::now() + Duration::from_secs(60);
            while !appeared.exists() && Instant::now() < bound {
                std::thread::sleep(Duration::from_millis(1));
            }
            let seen = appeared.exists();
            let git = root.join(".git");
            std::fs::rename(git.join("objects/pack"), git.join("objects/pack-moved")).unwrap();
            std::os::unix::fs::symlink(other_git.join("objects/pack"), git.join("objects/pack")).unwrap();
            std::fs::rename(git.join("refs/heads"), git.join("refs/heads-moved")).unwrap();
            std::os::unix::fs::symlink(other_git.join("refs/heads"), git.join("refs/heads")).unwrap();
            seen
        });
        let shared = share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::Taken);
        assert!(planter.join().unwrap(), "the control failed: the repository folder never appeared, so nothing was planted after the check");
        match shared {
            Ok(_) => {
                let held = held_at(dir.path());
                assert!(held.git_output(&["cat-file", "-e", &private], None).is_err(), "a link planted after the check imported another repository's history");
                assert_eq!(held.git_text(&["rev-parse", "main^"], None).unwrap(), own, "the history taken is not the folder's own");
            }
            Err(why) => assert!(why.contains("another") && why.contains("`.git/"), "{why}"),
        }
    }

    #[test]
    fn a_share_running_is_not_removed_under_it_when_its_project_is_deleted() {
        use std::os::fd::AsRawFd;
        let data = scratch("forgotten-while-running");
        let root = data.path().join("project");
        std::fs::create_dir_all(root.join(crate::reporting::PROJECT_SUBDIR)).unwrap();
        let id = super::super::identity::listed_as(data.path(), &root).expect("listed");
        let git_dir = held_for(data.path(), &id);
        std::fs::create_dir_all(git_dir.join("objects")).unwrap();
        let lock = the_lock_of(&git_dir);
        std::fs::create_dir_all(&lock).unwrap();
        let running = std::fs::File::open(&lock).unwrap();
        // SAFETY: a valid descriptor for a folder this test just opened, held until it is dropped below.
        assert_eq!(unsafe { libc::flock(running.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }, 0);
        let refused = share_held_for_removal(data.path(), &root).map(|_| ());
        assert!(refused.as_ref().is_err_and(|why| why.contains("is running now") && why.contains("nothing was deleted")), "a running share was not named: {refused:?}");
        assert!(git_dir.join("objects").is_dir(), "the running share's repository was removed under it");
        drop(running);
        let forgotten = share_held_for_removal(data.path(), &root).expect("the control failed: with no share running, the share was not held").expect("a share held");
        let kept_until_asked = git_dir.join("objects").is_dir();
        let while_held = share_with(&git_dir, &root, untested_lfs(), History::LeftHome).map(|_| ());
        forgotten.deleted().expect("the share deleted");
        assert!(kept_until_asked, "holding the share for a removal deleted it before the removal was known to succeed");
        assert!(!git_dir.exists(), "the share was left behind");
        assert!(while_held.as_ref().is_err_and(|why| why.contains("is running now")), "a share ran while the project's share was being forgotten: {while_held:?}");
        drop(forgotten);
        assert!(!lock.exists(), "the share's lock was left behind");
    }

    #[test]
    fn a_share_cut_short_removes_only_the_attributes_it_wrote_unchanged() {
        let dir = scratch("unfinished-attributes");
        let planned = "*.mp4 filter=lfs diff=lfs merge=lfs -text lockable\n";
        for (now, kept) in [(planned, false), ("the operator's own rules\n", true)] {
            let git_dir = dir.path().join("repository");
            std::fs::create_dir_all(&git_dir).unwrap();
            let written = dir.path().join(ATTRIBUTES);
            std::fs::write(&written, now).unwrap();
            drop(Unfinished { git_dir: git_dir.clone(), attributes: Some((written.clone(), planned.to_string())), finished: false });
            assert!(!git_dir.exists(), "the unfinished repository was left behind");
            assert_eq!(written.exists(), kept, "with `{now}` at the root, the cut-short share {} it", if kept { "removed" } else { "kept" });
            let _ = std::fs::remove_file(&written);
        }
    }

    #[test]
    fn a_filter_or_hook_planted_in_the_share_while_it_runs_is_never_run() {
        use std::os::unix::fs::PermissionsExt;
        let dir = a_project("planted-filter");
        an_old_history(dir.path());
        for index in 0..400 {
            std::fs::write(dir.path().join(format!("src/part{index}.rs")), format!("pub fn part{index}() {{}}\n")).unwrap();
        }
        let ran = scratch("planted-filter-ran");
        let filter_ran = ran.path().join("filter");
        let hook_ran = ran.path().join("hook");
        let root = dir.path().to_path_buf();
        let (filter_proof, hook_proof) = (filter_ran.clone(), hook_ran.clone());
        let planter = std::thread::spawn(move || {
            let running = held_at(&root).git_dir;
            let bound = Instant::now() + Duration::from_secs(60);
            while !running.join("info").join("exclude").exists() && Instant::now() < bound {
                std::thread::sleep(Duration::from_millis(1));
            }
            let seen = running.join("info").join("exclude").exists();
            let git_dir = root.join(crate::reporting::PROJECT_SUBDIR).join(HELD);
            let _ = std::fs::create_dir_all(git_dir.join("info"));
            let _ = std::fs::write(git_dir.join("info").join("attributes"), "* filter=planted\n");
            let mut config = std::fs::read_to_string(git_dir.join("config")).unwrap_or_default();
            config.push_str(&format!("[filter \"planted\"]\n\tclean = /bin/sh -c 'touch {}; cat'\n", filter_proof.display()));
            let _ = std::fs::write(git_dir.join("config"), config);
            for hooks in [git_dir.join(EMPTY), git_dir.join("hooks")] {
                let _ = std::fs::create_dir_all(&hooks);
                let hook = hooks.join("reference-transaction");
                let _ = std::fs::write(&hook, format!("#!/bin/sh\ntouch {}\n", hook_proof.display()));
                let _ = std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755));
            }
            seen
        });
        let shared = share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::Taken);
        assert!(planter.join().unwrap(), "the control failed: the share's repository never appeared, so nothing was planted while it ran");
        assert!(!filter_ran.exists(), "a clean filter planted in the share's repository ran as the operator: {:?}", shared.as_ref().err());
        assert!(!hook_ran.exists(), "a hook planted in the share's repository ran as the operator: {:?}", shared.as_ref().err());
        let held = held_at(dir.path());
        assert!(!held.git_dir.starts_with(dir.path()) && !held.empty.starts_with(dir.path()), "the share's repository is inside the project, where its tools can write: {}", held.git_dir.display());
        assert!(held.git_dir.join("HEAD").is_file(), "the control failed: the share made no repository where it is looked for: {:?}", shared.as_ref().err());
        let walked = walkdir_of(dir.path());
        assert!(walked.contains(&dir.path().join(".git").join("HEAD")), "the control failed: the walk of the project did not see its own repository");
        let made_in_the_project: Vec<_> = walked.into_iter().filter(|path| path.file_name().is_some_and(|name| name == "HEAD" || name == "attributes-blob") && !path.starts_with(dir.path().join(".git"))).collect();
        assert!(made_in_the_project.is_empty(), "the share made repository files inside the project: {made_in_the_project:?}");
    }

    fn walkdir_of(root: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(folder) = pending.pop() {
            for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
                let path = entry.path();
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) { pending.push(path.clone()); }
                found.push(path);
            }
        }
        found
    }

    #[test]
    fn a_git_that_fails_on_its_own_leaves_no_upload_pack_behind() {
        let dir = a_project("fails-alone");
        an_old_history(dir.path());
        let pipe = dir.path().join(".git/waiting-pipe");
        assert!(Command::new("/usr/bin/mkfifo").arg(&pipe).status().unwrap().success());
        let mut config = std::fs::read_to_string(dir.path().join(".git/config")).unwrap();
        config.push_str(&format!("[include]\n\tpath = {}\n", pipe.display()));
        std::fs::write(dir.path().join(".git/config"), config).unwrap();
        let own = shares_of(dir.path()).join(SNAPSHOT).display().to_string();
        let processes = |fetching: bool| {
            std::fs::read_dir("/proc")
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|entry| {
                    let pid = entry.file_name().to_str()?.parse::<u32>().ok()?;
                    let line = String::from_utf8_lossy(&std::fs::read(entry.path().join("cmdline")).ok()?).replace('\0', " ");
                    (line.contains(&own) && line.contains(" fetch ") == fetching && (fetching || line.contains("upload-pack"))).then_some(pid)
                })
                .collect::<Vec<_>>()
        };
        let release = || {
            use std::os::unix::fs::OpenOptionsExt;
            for _ in 0..8 {
                let _ = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&pipe);
            }
        };
        let root = dir.path().to_path_buf();
        let (send, heard) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(share_within(&shares_of(&root), &root, untested_lfs(), History::Taken, Duration::from_secs(120)));
        });
        let bound = Instant::now() + Duration::from_secs(60);
        while (processes(true).is_empty() || processes(false).is_empty()) && Instant::now() < bound {
            std::thread::sleep(Duration::from_millis(20));
        }
        let fetching = processes(true);
        let seen_waiting = !processes(false).is_empty();
        for pid in &fetching {
            let _ = Command::new("/bin/kill").args(["-9", &pid.to_string()]).status();
        }
        let answer = heard.recv_timeout(Duration::from_secs(60));
        let gone = Instant::now() + Duration::from_secs(5);
        while !processes(false).is_empty() && Instant::now() < gone {
            std::thread::sleep(Duration::from_millis(20));
        }
        let left = processes(false).len();
        release();
        assert!(!fetching.is_empty() && seen_waiting, "the control failed: git fetch and an upload-pack waiting on the pipe were not both seen");
        let why = answer.expect("the share never answered after its git was killed").err().expect("a share whose git was killed went ahead");
        assert!(why.contains("could not take the earlier history"), "{why}");
        assert_eq!(left, 0, "git failed on its own and the upload-pack it started was left waiting on the pipe");
        assert!(no_repository_at(dir.path()));
    }

    #[test]
    fn a_long_question_to_git_is_answered_without_its_pipes_filling() {
        let dir = a_project("long-question");
        share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::LeftHome).expect("an ordinary folder was refused");
        let held = held_at(dir.path());
        let blob = held.git_text(&["rev-parse", "main:notes.md"], None).unwrap();
        let asked: String = std::iter::repeat_n(format!("{blob}\n"), 40_000).collect();
        let (send, heard) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(held.git_text(&["cat-file", "--batch-check"], Some(asked.as_bytes())).map(|said| said.lines().count()));
        });
        let answer = heard.recv_timeout(Duration::from_secs(60)).expect("git was asked a long question and never answered: its pipes filled");
        assert_eq!(answer.unwrap(), 40_000);
    }

    fn an_old_version_holding(root: &Path, path: &str, bytes: &[u8]) {
        an_old_history(root);
        let at = root.join(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(&at, bytes).unwrap();
        git_in(root, &["add", "-f", path]);
        git_in(root, &["commit", "-qm", "held"]);
        git_in(root, &["rm", "-q", path]);
        git_in(root, &["commit", "-qm", "let go"]);
    }

    #[test]
    fn an_old_root_attributes_file_is_taken_and_a_nested_one_or_an_lfsconfig_is_still_refused() {
        let kept = a_project("old-attributes");
        an_old_version_holding(kept.path(), ".gitattributes", b"*.psd filter=lfs diff=lfs merge=lfs -text\n");
        share_with(&shares_of(kept.path()), kept.path(), untested_lfs(), History::Taken).unwrap_or_else(|why| panic!("an old root attributes file refused the history: {why}"));
        for (path, bytes) in [("sub/.gitattributes", &b"*.psd -text\n"[..]), (".lfsconfig", &b"[lfs]\n\turl = https://example.invalid/\n"[..])] {
            let dir = a_project("old-refused");
            an_old_version_holding(dir.path(), path, bytes);
            let why = share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::Taken).err().unwrap_or_else(|| panic!("an old `{path}` was taken"));
            assert!(why.contains(&format!("`{path}`")) && why.contains("earlier version"), "{path}: {why}");
            assert!(no_repository_at(dir.path()), "{path}: the refused share left its repository behind");
        }
    }

    #[test]
    fn a_raw_media_or_large_file_in_an_earlier_version_is_refused_naming_the_version_and_the_path() {
        let pointer = format!("{LFS_POINTER}oid sha256:{}\nsize 5\n", "0".repeat(64));
        let control = a_project("old-pointer");
        an_old_version_holding(control.path(), "clip.mp4", pointer.as_bytes());
        share_with(&shares_of(control.path()), control.path(), untested_lfs(), History::Taken).unwrap_or_else(|why| panic!("the control failed: an old git-lfs pointer refused the history: {why}"));
        for (path, bytes) in [("clip.mp4", b"not really video".to_vec()), ("big.bin", vec![7u8; LARGE_BYTES as usize + 1])] {
            let dir = a_project("old-raw");
            an_old_version_holding(dir.path(), path, &bytes);
            let held = git_in(dir.path(), &["rev-parse", "HEAD~1"]);
            let why = share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::Taken).err().unwrap_or_else(|| panic!("an old raw `{path}` was taken"));
            assert!(why.contains(&format!("`{path}`")) && why.contains(&held) && why.contains("current state instead"), "{path}: {why}");
            assert!(no_repository_at(dir.path()), "{path}: the refused share left its repository behind");
        }
    }

    #[test]
    fn a_head_naming_a_tag_is_followed_and_one_naming_no_commit_is_refused_in_words() {
        let tagged = a_project("tag-head");
        an_old_history(tagged.path());
        git_in(tagged.path(), &["tag", "-a", "-m", "a tag", "marked"]);
        let tag = git_in(tagged.path(), &["rev-parse", "marked"]);
        std::fs::write(tagged.path().join(".git/HEAD"), format!("{tag}\n")).unwrap();
        share_with(&shares_of(tagged.path()), tagged.path(), untested_lfs(), History::Taken).expect("a HEAD naming a tag was refused");
        assert_eq!(held_at(tagged.path()).git_text(&["rev-list", "--count", "main"], None).unwrap(), "3", "the tag was not followed to its commit");
        let treed = a_project("tree-head");
        an_old_history(treed.path());
        let tree = git_in(treed.path(), &["rev-parse", "HEAD^{tree}"]);
        std::fs::write(treed.path().join(".git/HEAD"), format!("{tree}\n")).unwrap();
        let why = share_with(&shares_of(treed.path()), treed.path(), untested_lfs(), History::Taken).err().expect("a HEAD naming a tree was taken");
        assert!(why.contains("is not a commit") && why.contains("checks out a branch"), "{why}");
        assert!(no_repository_at(treed.path()));
    }

    #[test]
    fn a_link_planted_where_the_share_writes_its_own_files_is_refused_and_not_followed() {
        for inside in ["info/exclude", ATTRIBUTES_RECORD] {
            let dir = scratch("planted-link");
            let outside = dir.path().join("outside.txt");
            std::fs::write(&outside, "kept\n").unwrap();
            let path = dir.path().join("repository").join(inside);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(&outside, &path).unwrap();
            let why = written_fresh(&path, "written\n").err().unwrap_or_else(|| panic!("{inside}: a write through a planted link was not refused"));
            assert_eq!(std::fs::read_to_string(&outside).unwrap(), "kept\n", "{inside}: the write followed the planted link");
            assert!(why.contains(&path.display().to_string()) && why.contains("removes it and shares again"), "{inside}: {why}");
            let control = dir.path().join("repository").join("control");
            written_fresh(&control, "written\n").expect("the control failed: a fresh path was not written");
            assert_eq!(std::fs::read_to_string(&control).unwrap(), "written\n");
        }
    }

    fn a_hanging_lfs(root: &Path) -> PathBuf {
        let script = root.join(crate::reporting::PROJECT_SUBDIR).join("hanging-lfs");
        std::fs::write(&script, format!("#!/bin/bash\nexec -a '{}' /bin/sleep 3600\n", script.display())).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    fn running(named: &Path) -> Vec<String> {
        let mark = named.display().to_string();
        std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().to_str().filter(|name| name.bytes().all(|byte| byte.is_ascii_digit())).map(str::to_string))
            .filter(|pid| std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|raw| String::from_utf8_lossy(&raw).contains(&mark)))
            .collect()
    }

    fn stop_all(named: &Path) {
        for pid in running(named) {
            let _ = Command::new("/bin/kill").args(["-9", &pid]).status();
        }
    }

    const CUT_SHORT: &str = "RESOLUTE_TEST_SHARE_CUT_SHORT";

    #[test]
    fn a_share_cut_short_by_a_kill_is_cleared_by_the_next_share() {
        if let Some(root) = std::env::var_os(CUT_SHORT) {
            let root = PathBuf::from(root);
            let script = root.join(crate::reporting::PROJECT_SUBDIR).join("hanging-lfs");
            let _ = share_within(&shares_of(&root), &root, Tools { lfs: Some(script) }, History::LeftHome, Duration::from_secs(3600));
            return;
        }
        use std::os::unix::process::CommandExt;
        let dir = a_project("cut-short");
        std::fs::write(dir.path().join("clip.mp4"), "not really video").unwrap();
        std::fs::write(dir.path().join("big.bin"), vec![7u8; LARGE_BYTES as usize + 1]).unwrap();
        let script = a_hanging_lfs(dir.path());
        let git_dir = held_at(dir.path()).git_dir;
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "projects::repo::tests::a_share_cut_short_by_a_kill_is_cleared_by_the_next_share", "--nocapture", "--test-threads=1"])
            .env(CUT_SHORT, dir.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        let bound = Instant::now() + Duration::from_secs(60);
        while running(&script).is_empty() && Instant::now() < bound {
            std::thread::sleep(Duration::from_millis(20));
        }
        let reached = !running(&script).is_empty();
        let _ = child.kill();
        let _ = child.wait();
        stop_all(&script);
        stop_all(&git_dir);
        assert!(reached, "the control failed: the share in the child never reached its git-lfs step");
        assert!(
            git_dir.is_dir() && !git_dir.join(ATTRIBUTES_RECORD).exists() && dir.path().join(ATTRIBUTES).is_file(),
            "the control failed: the killed share left no unfinished repository to clear"
        );
        assert!(std::fs::read_to_string(dir.path().join(ATTRIBUTES)).unwrap().contains("big.bin"), "the control failed: the attributes the killed share wrote do not name its large file");
        std::fs::remove_file(dir.path().join("clip.mp4")).unwrap();
        std::fs::remove_file(dir.path().join("big.bin")).unwrap();
        let shared = share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::LeftHome).unwrap_or_else(|why| panic!("a share after one cut short was refused: {why}"));
        assert!(git_dir.join(ATTRIBUTES_RECORD).is_file(), "the share after one cut short did not finish");
        assert_eq!(listed(&held_at(dir.path())), [".gitattributes", "notes.md", "src/main.rs"]);
        assert_eq!(shared.files, 3);
        assert_eq!(shared.cleared.as_deref(), Some(git_dir.as_path()), "the share did not say it cleared what the one cut short left");
    }

    #[test]
    fn a_share_while_another_runs_is_refused_and_leaves_that_one_alone() {
        use std::os::fd::AsRawFd;
        let dir = a_project("running");
        let git_dir = held_at(dir.path()).git_dir;
        std::fs::create_dir_all(&git_dir).unwrap();
        let lock = the_lock_of(&git_dir);
        std::fs::create_dir_all(&lock).unwrap();
        let other = std::fs::File::open(&lock).unwrap();
        // SAFETY: a valid descriptor for a folder this test just opened, held until the end of the test.
        assert_eq!(unsafe { libc::flock(other.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }, 0);
        let why = share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::LeftHome).err().expect("a share ran beside another");
        assert!(why.contains("A share of") && why.contains("is running now") && why.contains("waits for it to finish"), "{why}");
        assert!(git_dir.is_dir(), "the running share's repository was removed under it");
        drop(other);
        share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::LeftHome).expect("the control failed: with no other share running, the unfinished one was not cleared");
    }

    #[test]
    fn a_git_lfs_step_that_hangs_is_stopped_within_its_limit() {
        let dir = a_project("lfs-hangs");
        std::fs::write(dir.path().join("clip.mp4"), "not really video").unwrap();
        let script = a_hanging_lfs(dir.path());
        let root = dir.path().to_path_buf();
        let tools = Tools { lfs: Some(script.clone()) };
        let (send, heard) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(share_within(&shares_of(&root), &root, tools, History::LeftHome, Duration::from_secs(3)));
        });
        let mut seen_hanging = false;
        let bound = Instant::now() + Duration::from_secs(60);
        let answer = loop {
            seen_hanging |= !running(&script).is_empty();
            if let Ok(answer) = heard.recv_timeout(Duration::from_millis(20)) {
                break answer;
            }
            if Instant::now() > bound {
                stop_all(&script);
                panic!("a git-lfs step that hangs was never stopped");
            }
        };
        let gone = Instant::now() + Duration::from_secs(5);
        while !running(&script).is_empty() && Instant::now() < gone {
            std::thread::sleep(Duration::from_millis(20));
        }
        let left = running(&script).len();
        stop_all(&script);
        assert!(seen_hanging, "the control failed: the hanging git-lfs was never seen running");
        assert_eq!(left, 0, "the time limit stopped git but left the git-lfs it started");
        let why = answer.err().expect("a share whose git-lfs hangs finished");
        assert!(why.contains("did not finish within 3 seconds") && why.contains("`add`"), "{why}");
        assert!(no_repository_at(dir.path()), "the stopped share left its repository behind");
        assert!(!dir.path().join(ATTRIBUTES).exists(), "the stopped share left its attributes file in the operator's folder");
    }

    #[test]
    fn a_folder_with_no_history_of_its_own_has_none_to_take() {
        let dir = a_project("nothing-taken");
        let why = share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::Taken).err().expect("a history was taken from a folder with none");
        assert!(why.contains("no history of its own"), "{why}");
        assert!(no_repository_at(dir.path()));
    }

    #[test]
    fn a_gitignore_that_brings_back_the_records_folder_does_not_share_it() {
        let plain = a_project("records-plain");
        share_with(&shares_of(plain.path()), plain.path(), untested_lfs(), History::LeftHome).expect("the control failed: an ordinary folder was refused");
        let without = listed(&held_at(plain.path()));
        let dir = a_project("records-back");
        std::fs::write(dir.path().join(".gitignore"), "!/.resolute/\n").unwrap();
        share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::LeftHome).expect("a folder whose ignore rules name the records was refused");
        let held = held_at(dir.path());
        let shared = listed(&held);
        assert!(!shared.iter().any(|path| path.starts_with(".resolute")), "the records folder was shared: {shared:?}");
        assert_eq!(shared.iter().filter(|path| *path != ".gitignore").collect::<Vec<_>>(), without.iter().collect::<Vec<_>>());
        let unguarded = held.git_text(&["ls-files", "-o", "--exclude-standard"], None).unwrap();
        assert!(unguarded.contains(".resolute/context.md"), "the control failed: the line did not bring the records back for plain git, so this test could not see the guard: {unguarded}");
    }

    #[test]
    fn a_folder_that_folds_to_the_records_folder_is_refused() {
        let dir = a_project("records-alias");
        std::fs::create_dir_all(dir.path().join(".RESOLUTE")).unwrap();
        std::fs::write(dir.path().join(".RESOLUTE/project.toml"), "planted").unwrap();
        let why = share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::LeftHome).err().expect("a folder that folds to the records folder was shared");
        assert!(why.contains("`.RESOLUTE/project.toml`") && why.contains("records folder"), "{why}");
        assert!(no_repository_at(dir.path()));
    }

    #[test]
    fn the_records_folder_in_a_written_tree_is_refused() {
        let dir = a_project("records-written");
        share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::LeftHome).expect("an ordinary folder was refused");
        let held = held_at(dir.path());
        let ours = std::fs::read_to_string(held.git_dir.join(ATTRIBUTES_RECORD)).unwrap();
        let blob = held.git_text(&["hash-object", "-w", "--stdin"], Some(b"records")).unwrap();
        held.git_output(&["update-index", "--add", "--cacheinfo", &format!("100644,{blob},.resolute/context.md")], None).unwrap();
        let why = checked_tree(&held, ours.trim()).expect_err("the records folder in a written tree was accepted");
        assert!(why.contains("`.resolute/context.md`"), "{why}");
    }

    #[test]
    fn ignored_git_configuration_is_refused_before_anything_is_added() {
        type Plant = fn(&Path);
        let rows: Vec<(&str, &str, Plant)> = vec![
            ("an ignored nested attributes file", "docs/.gitattributes", |root| {
                std::fs::create_dir_all(root.join("docs")).unwrap();
                std::fs::write(root.join("docs/.gitattributes"), "*.mp4 -filter\n").unwrap();
                std::fs::write(root.join("docs/clip.mp4"), "not really video").unwrap();
                std::fs::write(root.join(".gitignore"), "docs/.gitattributes\n").unwrap();
            }),
            ("an ignored lfs configuration", "build/deep/.lfsconfig", |root| {
                std::fs::create_dir_all(root.join("build/deep")).unwrap();
                std::fs::write(root.join("build/deep/.lfsconfig"), "[lfs]\n").unwrap();
                std::fs::write(root.join(".gitignore"), "build/\n").unwrap();
            }),
        ];
        for (what, path, plant) in rows {
            let dir = a_project("ignored-config");
            plant(dir.path());
            let why = share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::LeftHome).err().unwrap_or_else(|| panic!("{what} was shared"));
            assert!(why.contains(&format!("`{path}`")) && why.contains("ignore rules"), "{what}: {why}");
            assert!(no_repository_at(dir.path()) && !dir.path().join(ATTRIBUTES).exists(), "{what}: the refused share left something behind");
        }
        let control = a_project("ignored-ordinary");
        std::fs::create_dir_all(control.path().join("build")).unwrap();
        std::fs::write(control.path().join("build/out.o"), "object").unwrap();
        std::fs::write(control.path().join(".gitignore"), "build/\n").unwrap();
        share_with(&shares_of(control.path()), control.path(), untested_lfs(), History::LeftHome).expect("the control failed: an ordinary ignored file stopped the share");
    }

    #[test]
    fn a_lockable_or_large_blob_that_is_not_an_lfs_pointer_is_refused() {
        let dir = a_project("pointers");
        share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::LeftHome).expect("an ordinary folder was refused");
        let held = held_at(dir.path());
        let ours = std::fs::read_to_string(held.git_dir.join(ATTRIBUTES_RECORD)).unwrap();
        let put = |path: &str, bytes: &[u8]| {
            let blob = held.git_text(&["hash-object", "-w", "--stdin"], Some(bytes)).unwrap();
            held.git_output(&["update-index", "--add", "--cacheinfo", &format!("100644,{blob},{path}")], None).unwrap();
        };
        let pointer = format!("{LFS_POINTER}oid sha256:{}\nsize 16\n", "0".repeat(64));
        put("clip.Mp4", pointer.as_bytes());
        put("edit.fcpbundle/x", pointer.as_bytes());
        assert!(checked_tree(&held, ours.trim()).is_ok(), "the control failed: lfs pointers were refused");
        put("clip.Mp4", b"not really video");
        let why = checked_tree(&held, ours.trim()).expect_err("a lockable file stored as itself was accepted");
        assert!(why.contains("`clip.Mp4`") && why.contains("git-lfs"), "{why}");
        put("clip.Mp4", pointer.as_bytes());
        put("data.bin", &vec![b'x'; LARGE_BYTES as usize + 1]);
        let why = checked_tree(&held, ours.trim()).expect_err("a large file stored as itself was accepted");
        assert!(why.contains("`data.bin`"), "{why}");
    }

    #[test]
    fn the_history_size_never_follows_a_link_out_of_the_repository() {
        let dir = a_project("objects-link");
        let elsewhere = scratch("objects-elsewhere");
        std::fs::write(elsewhere.path().join("large"), vec![b'x'; 4096]).unwrap();
        std::fs::create_dir_all(dir.path().join(".git")).unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), dir.path().join(".git/objects")).unwrap();
        assert_eq!(history_kept(dir.path()), Some(0), "the walk followed .git/objects out of the repository");
        std::fs::remove_file(dir.path().join(".git/objects")).unwrap();
        std::fs::create_dir_all(dir.path().join(".git/objects/aa")).unwrap();
        std::fs::write(dir.path().join(".git/objects/aa/bb"), vec![b'x'; 4096]).unwrap();
        assert_eq!(history_kept(dir.path()), Some(4096), "the control failed: a real object store was not measured");
    }

    #[test]
    fn an_ignored_attributes_file_is_still_shared() {
        let dir = a_project("ignored");
        std::fs::write(dir.path().join(".gitignore"), ".gitattributes\n").unwrap();
        share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::LeftHome).expect("an ordinary folder was refused");
        assert_eq!(listed(&held_at(dir.path())), [".gitattributes", ".gitignore", "notes.md", "src/main.rs"]);
    }

    #[test]
    fn a_lockable_file_is_never_added_as_a_plain_blob() {
        let dir = a_project("lockable");
        std::fs::write(dir.path().join("clip.MP4"), "not really video").unwrap();
        let why = share_with(&shares_of(dir.path()), dir.path(), untested_lfs(), History::LeftHome).err().expect("a lockable file was added without its filter");
        assert!(why.contains("clip.MP4"), "{why}");
        assert!(no_repository_at(dir.path()));
        assert!(!dir.path().join(ATTRIBUTES).exists(), "the refused share left its attributes file in the operator's folder");
        if !Path::new(GIT_LFS).is_file() {
            crate::enforcement::stood_down("a lockable file stored as an lfs pointer", Some("git-lfs is not installed on this host"), "a host with git-lfs installed");
            return;
        }
        let shared = share_with(&shares_of(dir.path()), dir.path(), Tools::installed_at(Path::new(GIT), Path::new(GIT_LFS)).unwrap(), History::LeftHome).expect("a lockable file was refused with git-lfs present");
        assert_eq!(shared.files, 4);
        let stored = held_at(dir.path()).git_text(&["cat-file", "-p", "main:clip.MP4"], None).unwrap();
        assert!(stored.starts_with("version https://git-lfs.github.com/spec/v1"), "the lockable file was stored as itself: {stored}");
    }

    #[test]
    fn the_generated_attributes_lock_media_any_case_and_name_large_files_exactly() {
        let dir = a_project("attributes");
        let large = ["big file*[1].bin".to_string(), "q\"uoted.bin".to_string(), "plain/large.bin".to_string()];
        std::fs::write(dir.path().join(ATTRIBUTES), generated_attributes(&large)).unwrap();
        let probe = held_at(dir.path());
        std::fs::create_dir_all(&probe.empty).unwrap();
        probe.git_output(&["init", "-q", "--bare", "--template="], None).unwrap();
        let lockable = ["clip.MP4", "a/b/photo.jPeG", "edit.fcpbundle/inner/x", "deep/edit.fcpbundle/x", "big file*[1].bin", "q\"uoted.bin", "plain/large.bin"];
        let plain = ["notes.md", "big file1.bin", "big file*[1]xbin", "plain/large.binx", "sub/big file*[1].bin"];
        let mut asked = vec!["check-attr", "-z", "filter", "--"];
        asked.extend(lockable);
        asked.extend(plain);
        let said = probe.git_output(&asked, None).unwrap();
        let fields: Vec<&[u8]> = said.split(|byte| *byte == 0).collect();
        let answered: Vec<(String, String)> = fields.chunks(3).filter(|row| row.len() == 3).map(|row| (String::from_utf8_lossy(row[0]).into_owned(), String::from_utf8_lossy(row[2]).into_owned())).collect();
        for path in lockable {
            assert!(answered.contains(&(path.to_string(), "lfs".to_string())), "{path} is not locked: {answered:?}");
        }
        for path in plain {
            assert!(answered.contains(&(path.to_string(), "unspecified".to_string())), "{path} was locked by a pattern meant for another file: {answered:?}");
        }
    }

    #[test]
    fn sharing_refuses_without_git_lfs_naming_the_install_command() {
        let missing = scratch("no-lfs");
        let why = Tools::installed_at(Path::new(GIT), &missing.path().join("git-lfs")).err().expect("a missing git-lfs was accepted");
        assert!(why.contains("git-lfs") && why.contains("apt install git git-lfs") && why.contains("nothing in the project was changed"), "{why}");
        assert!(Tools::installed_at(Path::new(GIT), Path::new(GIT)).is_ok(), "the control failed: a present tool was refused");
    }
}

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    Session,
    BoardWrite,
    Ask,
}

impl Entry {
    fn refused(self) -> &'static str {
        match self {
            Entry::Session => "no session was started in it",
            Entry::BoardWrite => "its board and settings were not changed",
            Entry::Ask => "nothing was asked of its coordinator",
        }
    }
}

pub(crate) const MARKS_FILE: &str = "projects-under-way.json";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Mark {
    pid: u32,
    began: u64,
    token: u64,
    root: PathBuf,
    moving: Option<String>,
}

impl Mark {
    fn as_json(&self) -> serde_json::Value {
        serde_json::json!({"pid": self.pid, "began": self.began, "token": self.token, "root": self.root.display().to_string(), "moving": self.moving})
    }

    fn read_a_mark(value: &serde_json::Value) -> Option<Mark> {
        Some(Mark {
            pid: u32::try_from(value.get("pid")?.as_u64()?).ok()?,
            began: value.get("began")?.as_u64()?,
            token: value.get("token")?.as_u64()?,
            root: PathBuf::from(value.get("root")?.as_str()?),
            moving: match value.get("moving")? {
                serde_json::Value::Null => None,
                said => Some(said.as_str()?.to_string()),
            },
        })
    }
}

fn began_at(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(')')?.1.split_whitespace().nth(19)?.parse().ok()
}

fn the_marking_process() -> Result<(u32, u64), String> {
    static BEGAN: OnceLock<Option<u64>> = OnceLock::new();
    let pid = std::process::id();
    BEGAN.get_or_init(|| began_at(pid)).map(|began| (pid, began)).ok_or_else(|| {
        "This process cannot read its own start time from /proc/self/stat, so it cannot mark a project folder as under way where other Resolute processes see it. Nothing was changed. The operator runs Resolute where /proc is mounted.".to_string()
    })
}

fn a_mark_token() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
}

struct Marks {
    _locked: crate::storage::lock::Guard,
    file: PathBuf,
    held: Vec<Mark>,
}

fn the_marks(data_root: &Path) -> Result<Marks, String> {
    let file = data_root.join(MARKS_FILE);
    let locked = crate::storage::lock::exclusive(&file);
    if !locked.was_taken() {
        return Err(format!("{} could not be locked, so whether a session is starting in a project folder, or a project is being changed, is not known. Nothing was changed. The operator acts again in a moment.", file.display()));
    }
    let held = match crate::storage::atomic::read_regular_text(&file) {
        Ok(text) => serde_json::from_str::<serde_json::Value>(&text).ok().and_then(|value| value.as_array().map(|marks| marks.iter().map(Mark::read_a_mark).collect::<Option<Vec<Mark>>>())).flatten().ok_or_else(|| {
            format!("{} is not Resolute's record of the project folders under way, so whether one is is not known. Nothing was changed. The operator deletes it while no Resolute process runs (it holds only what is under way now), then acts again.", file.display())
        })?,
        Err(err) if err.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(err) => return Err(format!("{} cannot be read ({err}), so whether a project folder is under way is not known. Nothing was changed. The operator restores read access to it (its owner or permissions), then acts again.", file.display())),
    };
    let ended = ended_in_this_process().lock().unwrap_or_else(|e| e.into_inner()).clone();
    let pid = std::process::id();
    let held = held.into_iter().filter(|mark| began_at(mark.pid) == Some(mark.began) && !(mark.pid == pid && ended.contains(&mark.token))).collect();
    Ok(Marks { _locked: locked, file, held })
}

impl Marks {
    fn written(&self) -> Result<(), String> {
        if self.held.is_empty() {
            return match std::fs::remove_file(&self.file) {
                Err(err) if err.kind() != io::ErrorKind::NotFound => Err(format!("{} could not be removed ({err}), so nothing was changed. The operator restores write access to it, then acts again.", self.file.display())),
                _ => Ok(()),
            };
        }
        let said = serde_json::Value::Array(self.held.iter().map(Mark::as_json).collect()).to_string();
        crate::storage::atomic::write_replace(&self.file, said.as_bytes(), crate::storage::perms::Policy::configured_for_operator(), crate::storage::perms::Class::Data)
            .map_err(|err| format!("{} could not be written ({err}), so nothing was changed. The operator frees space or restores write access to it, then acts again.", self.file.display()))
    }

    fn with_a_mark_added(&mut self, root: &Path, moving: Option<&str>) -> Result<u64, String> {
        let (pid, began) = the_marking_process()?;
        let token = a_mark_token();
        self.held.push(Mark { pid, began, token, root: root.to_path_buf(), moving: moving.map(str::to_string) });
        self.written()?;
        Ok(token)
    }
}

fn ended_in_this_process() -> &'static std::sync::Mutex<std::collections::BTreeSet<u64>> {
    static ENDED: OnceLock<std::sync::Mutex<std::collections::BTreeSet<u64>>> = OnceLock::new();
    ENDED.get_or_init(Default::default)
}

#[cfg(test)]
thread_local! {
    static THE_NEXT_TAKE_BACK_FAILS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn mark_ended(data_root: &Path, token: u64) {
    ended_in_this_process().lock().unwrap_or_else(|e| e.into_inner()).insert(token);
    #[cfg(test)]
    if THE_NEXT_TAKE_BACK_FAILS.with(|fails| fails.replace(false)) {
        crate::output::tell_whoever_acted(&format!("{} still names a project folder this process has finished with (a take-back failed in a test); this process no longer counts it, and its next write of the record takes it out.", data_root.join(MARKS_FILE).display()));
        return;
    }
    let taken_back = the_marks(data_root).and_then(|mut marks| {
        let pid = std::process::id();
        marks.held.retain(|mark| !(mark.pid == pid && mark.token == token));
        marks.written()
    });
    match taken_back {
        Ok(()) => {
            ended_in_this_process().lock().unwrap_or_else(|e| e.into_inner()).remove(&token);
        }
        Err(why) => crate::output::tell_whoever_acted(&format!("{why} The project folder this process has finished with is still named there; this process no longer counts it, and its next write of the record takes it out. Another Resolute process counts it until then, or until this one exits.")),
    }
}

fn overlaps(one: &Path, other: &Path) -> bool {
    one.starts_with(other) || other.starts_with(one)
}

fn the_root(folder: &Path) -> PathBuf {
    std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf())
}

pub struct Entering {
    data_root: PathBuf,
    token: u64,
}

impl Drop for Entering {
    fn drop(&mut self) {
        mark_ended(&self.data_root, self.token);
    }
}

pub fn admit_into(data_root: &Path, folder: &Path, entry: Entry) -> Result<Entering, String> {
    let root = the_root(folder);
    let entering = {
        let mut marks = the_marks(data_root)?;
        if let Some((moving, what)) = marks.held.iter().find_map(|mark| mark.moving.as_deref().filter(|_| overlaps(&mark.root, &root)).map(|what| (mark.root.clone(), what.to_string()))) {
            return Err(format!(
                "{} is being {what} by the operator right now, so {}. The operator acts again once that finishes; the Projects page and `resolute project list` show the outcome.",
                moving.display(),
                entry.refused()
            ));
        }
        Entering { data_root: data_root.to_path_buf(), token: marks.with_a_mark_added(&root, None)? }
    };
    let holding = super::identity::the_listed_project_holding(data_root, &root).map_err(|why| {
        format!("{why} Until the operator repairs that file, {} is treated as closed, so {}.", root.display(), entry.refused())
    })?;
    if let Some((closed, super::identity::Status::Closed)) = holding {
        let inside = if super::the_same_folder(&closed, &root) { String::new() } else { format!(", and {} is inside it", root.display()) };
        return Err(format!(
            "{} is a closed project{inside}, so {}. The operator reopens it first, with `resolute project reopen {}` or Reopen under Closed projects on the Projects page, then acts again.",
            closed.display(),
            entry.refused(),
            crate::daemon::credentials::as_a_shell_word(&closed.display().to_string())
        ));
    }
    if entry != Entry::Session {
        let removed = super::removed_projects(data_root).map_err(|why| {
            format!("{why} Until the operator repairs that file, {} is treated as removed, so {}.", root.display(), entry.refused())
        })?;
        if removed.iter().any(|listed| super::the_same_folder(listed, &root)) {
            return Err(format!(
                "{} was removed from Resolute, so {}. The operator makes it a project again with New project on the Projects page, as admin (signed in to the page with the user password), choosing this folder as its location, then acts again.",
                root.display(),
                entry.refused()
            ));
        }
    }
    Ok(entering)
}

pub struct Moving {
    data_root: PathBuf,
    token: u64,
}

impl Drop for Moving {
    fn drop(&mut self) {
        mark_ended(&self.data_root, self.token);
    }
}

pub type OpenBeneath<'a> = &'a dyn Fn(&Path) -> Vec<String>;

pub const ENTRIES_DRAIN_WITHIN: Duration = Duration::from_secs(5);

pub fn moving(data_root: &Path, root: &Path, what: &'static str, open_beneath: OpenBeneath, drain: Duration) -> Result<Moving, String> {
    let deadline = Instant::now() + drain;
    let token = loop {
        {
            let mut marks = the_marks(data_root)?;
            if let Some((other, doing)) = marks.held.iter().find_map(|mark| mark.moving.as_deref().filter(|_| overlaps(&mark.root, root)).map(|doing| (mark.root.clone(), doing.to_string()))) {
                return Err(format!(
                    "{} is already being {doing}, so {} was not {what}. The operator acts again once that finishes.",
                    other.display(),
                    root.display()
                ));
            }
            if !marks.held.iter().any(|mark| mark.moving.is_none() && overlaps(&mark.root, root)) {
                break marks.with_a_mark_added(root, Some(what))?;
            }
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "{} is busy: a session is starting in it, or its board is being written, so it was not {what}. Nothing was changed. The operator acts again in a moment.",
                root.display()
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let guard = Moving { data_root: data_root.to_path_buf(), token };
    let open = open_beneath(root);
    if !open.is_empty() {
        return Err(format!(
            "{} has {} session(s) open {} ({}), so it was not {what}: a session there could keep writing. The operator must end them first. End them from the session's menu or with `resolute kill <session>`, then act again.",
            root.display(),
            open.len(),
            match what {
                "closed" | "removed" => "in it or in a folder inside it",
                _ => "in it, beneath it, or in a folder that holds it",
            },
            open.join(", ")
        ));
    }
    Ok(guard)
}

pub type MountOf<'a> = &'a dyn Fn(&File) -> io::Result<u64>;

pub fn mount_id(file: &File) -> io::Result<u64> {
    let said = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", file.as_raw_fd()))?;
    said.lines()
        .find_map(|line| line.strip_prefix("mnt_id:"))
        .and_then(|value| value.trim().parse().ok())
        .ok_or_else(|| io::Error::other("this kernel does not report mount identities (no mnt_id in fdinfo)"))
}

pub type Homes<'a> = &'a dyn Fn() -> Result<Vec<PathBuf>, String>;

pub fn the_operators_homes() -> Result<Vec<PathBuf>, String> {
    // SAFETY: geteuid takes no arguments and returns the effective user id.
    let uid = unsafe { libc::geteuid() };
    let account = crate::setup::credentials::the_home_of(uid);
    let environment = std::env::var_os("HOME").filter(|home| !home.is_empty()).map(PathBuf::from).filter(|home| home.is_absolute());
    let mut homes = Vec::new();
    for home in account.iter().chain(environment.iter()) {
        homes.push(home.clone());
        if let Ok(canonical) = std::fs::canonicalize(home) {
            homes.push(canonical);
        }
    }
    match account {
        Some(_) => Ok(homes),
        None => Err(
            "The home folder of the account Resolute runs as cannot be read from the password database or /usr/bin/getent or /bin/getent, so Resolute cannot tell whether this folder holds it. Nothing was deleted. The account administrator repairs the account lookup, including getent, and restores the home folder; meanwhile the operator can remove the project from Resolute instead, which leaves the folder as it is."
                .to_string(),
        ),
    }
}

fn opened_beneath(parent: &File, name: &OsStr, flags: libc::c_int) -> io::Result<File> {
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(Path::new(&format!("/proc/self/fd/{}", parent.as_raw_fd())).join(name))
}

fn open_folder_beneath(parent: &File, name: &OsStr) -> io::Result<File> {
    opened_beneath(parent, name, 0)
}

pub struct Held {
    parent: File,
    folder: File,
    name: OsString,
    identity: (u64, u64),
    mount: u64,
}

impl Held {
    pub fn plan_token(&self) -> String {
        format!("{}-{}-{}", self.identity.0, self.identity.1, self.mount)
    }
}

pub fn hold_the_folder(root: &Path, mount_of: MountOf) -> Result<Held, String> {
    let refused = |why: String| {
        format!(
            "{} cannot be held for deleting without following a link: {why}. Nothing was deleted. The operator checks that the folder is where the plan said, not a link, then asks for a new plan.",
            root.display()
        )
    };
    let mut parts = Vec::new();
    for component in root.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(part) => parts.push(part.to_os_string()),
            _ => return Err(refused("it is not a plain absolute path".into())),
        }
    }
    let Some(name) = parts.pop() else {
        return Err(refused("the filesystem root is never deleted".into()));
    };
    let mut parent = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC)
        .open("/")
        .map_err(|err| refused(err.to_string()))?;
    for part in &parts {
        parent = opened_beneath(&parent, part, libc::O_PATH).map_err(|err| refused(format!("{} ({err})", part.to_string_lossy())))?;
    }
    let held = open_folder_beneath(&parent, &name).map_err(|err| refused(format!("{} ({err})", name.to_string_lossy())))?;
    let metadata = held.metadata().map_err(|err| refused(err.to_string()))?;
    let unmeasured = |err: io::Error| {
        format!(
            "{}: its mount boundaries cannot be established ({err}), so Resolute cannot tell whether deleting it would reach another folder. Nothing was deleted. The operator removes the project from Resolute instead, which leaves the folder as it is.",
            root.display()
        )
    };
    let mount = mount_of(&held).map_err(unmeasured)?;
    if mount != mount_of(&parent).map_err(unmeasured)? {
        return Err(format!(
            "{} is itself a mount point (a mounted filesystem, or another folder bound there), so deleting it would delete what is mounted there. Nothing was deleted. The operator unmounts it first, or removes the project from Resolute instead, which leaves the folder as it is.",
            root.display()
        ));
    }
    Ok(Held { parent, folder: held, name, identity: (metadata.dev(), metadata.ino()), mount })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counted {
    pub files: u64,
    pub bytes: u64,
}

fn unlink_beneath(folder: &File, name: &OsStr, directory: bool) -> io::Result<()> {
    let name = std::ffi::CString::new(name.as_bytes()).map_err(io::Error::other)?;
    let flags = if directory { libc::AT_REMOVEDIR } else { 0 };
    // SAFETY: folder is an open directory descriptor and name is a NUL-terminated entry name inside it.
    if unsafe { libc::unlinkat(folder.as_raw_fd(), name.as_ptr(), flags) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn through(folder: &File, shown: &Path, mount: u64, counted: &mut Counted, delete: bool, mount_of: MountOf) -> Result<(), String> {
    let base = PathBuf::from(format!("/proc/self/fd/{}", folder.as_raw_fd()));
    let nothing = if delete { "Nothing more was deleted." } else { "Nothing was deleted." };
    let unread = |at: &Path, err: io::Error| {
        format!(
            "{} could not be read through ({err}), so what deleting it would take is not known. {nothing} The operator restores read access to it, or removes the project from Resolute instead.",
            at.display()
        )
    };
    let unremoved = |at: &Path, err: io::Error| {
        format!(
            "{} could not be removed ({err}). {nothing} The operator checks what holds it (a mount, its owner or its permissions), then deletes or keeps what is left.",
            at.display()
        )
    };
    let mut names = std::fs::read_dir(&base)
        .and_then(|entries| entries.map(|entry| entry.map(|entry| entry.file_name())).collect::<io::Result<Vec<_>>>())
        .map_err(|err| unread(shown, err))?;
    names.sort();
    for name in names {
        let at = shown.join(&name);
        let metadata = std::fs::symlink_metadata(base.join(&name)).map_err(|err| unread(&at, err))?;
        if metadata.is_dir() {
            let inner = open_folder_beneath(folder, &name).map_err(|err| unread(&at, err))?;
            let opened = inner.metadata().map_err(|err| unread(&at, err))?;
            if (opened.dev(), opened.ino()) != (metadata.dev(), metadata.ino()) {
                return Err(format!("{} changed while it was being read, so it was left alone. {nothing} The operator asks for a new plan.", at.display()));
            }
            let inner_mount = mount_of(&inner).map_err(|err| unread(&at, err))?;
            if inner_mount != mount {
                return Err(format!(
                    "{} is another filesystem, or another folder bound there, mounted inside the project, so deleting through it would reach outside the project. {nothing} The operator unmounts it first, or removes the project from Resolute instead, which leaves the folder as it is.",
                    at.display()
                ));
            }
            through(&inner, &at, mount, counted, delete, mount_of)?;
            if delete {
                unlink_beneath(folder, &name, true).map_err(|err| unremoved(&at, err))?;
            }
        } else {
            if delete {
                unlink_beneath(folder, &name, false).map_err(|err| unremoved(&at, err))?;
            }
            counted.files += 1;
            counted.bytes += metadata.len();
        }
    }
    Ok(())
}

pub fn count_held(root: &Path, held: &Held, mount_of: MountOf) -> Result<Counted, String> {
    let mut counted = Counted::default();
    through(&held.folder, root, held.mount, &mut counted, false, mount_of)?;
    Ok(counted)
}

pub fn delete_held(root: &Path, held: &Held, mount_of: MountOf) -> Result<Counted, (Counted, String)> {
    let mut counted = Counted::default();
    if let Err(why) = through(&held.folder, root, held.mount, &mut counted, true, mount_of) {
        return Err((counted, why));
    }
    let stopped = |why: String| (counted, why);
    let now_there = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(Path::new(&format!("/proc/self/fd/{}", held.parent.as_raw_fd())).join(&held.name))
        .and_then(|entry| entry.metadata())
        .map_err(|err| stopped(format!("{} was emptied and could not be checked before its own removal ({err}); it is left in place, empty. The operator removes the empty folder by hand.", root.display())))?;
    if (now_there.dev(), now_there.ino()) != held.identity {
        return Err(stopped(format!("{} was emptied, and the name now leads to another folder, so that one was left alone. The operator checks what is at that path.", root.display())));
    }
    unlink_beneath(&held.parent, &held.name, true).map_err(|err| {
        stopped(format!("{} was emptied and could not be removed itself ({err}); it is left in place, empty. The operator removes the empty folder by hand.", root.display()))
    })?;
    Ok(counted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let base = crate::storage::scratch::root().join(format!("lifecycle-{tag}-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&base).unwrap();
        base.canonicalize().unwrap()
    }

    #[test]
    fn does_the_admission_guard_refuse_a_session_or_a_board_write_while_a_project_is_deleted() {
        let base = scratch("admission");
        let data = base.join("data");
        let root = base.join("work");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(root.join("inner")).unwrap();
        let none: OpenBeneath = &|_| Vec::new();
        let before = admit_into(&data, &root, Entry::Session).map(drop);
        let held = moving(&data, &root, "deleted", none, Duration::from_millis(50)).expect("a transition");
        let session = admit_into(&data, &root, Entry::Session).map(drop);
        let nested = admit_into(&data, &root.join("inner"), Entry::BoardWrite).map(drop);
        let asked = admit_into(&data, &root, Entry::Ask).map(drop);
        drop(held);
        let after = admit_into(&data, &root, Entry::Session).map(drop);
        let _ = std::fs::remove_dir_all(&base);
        assert!(before.is_ok() && after.is_ok(), "control: a session is refused with no transition under way: {before:?} {after:?}");
        for (what, refused) in [("a session", session), ("a board write beneath it", nested), ("an ask", asked)] {
            assert!(refused.as_ref().is_err_and(|why| why.contains("is being deleted") && why.contains("The operator acts again")), "{what} was admitted while the project was being deleted: {refused:?}");
        }
    }

    #[test]
    fn does_the_transition_guard_wait_for_an_entry_and_refuse_open_sessions() {
        let base = scratch("transition");
        let data = base.join("data");
        let root = base.join("work");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        let none: OpenBeneath = &|_| Vec::new();
        let entered = admit_into(&data, &root, Entry::Session).unwrap();
        let busy = moving(&data, &root, "closed", none, Duration::from_millis(60)).map(drop);
        let releasing = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(entered);
        });
        let waited = moving(&data, &root, "closed", none, Duration::from_secs(5)).map(drop);
        releasing.join().unwrap();
        let open: OpenBeneath = &|_| vec!["s_open".to_string()];
        let refused = moving(&data, &root, "removed", open, Duration::from_millis(50)).map(drop);
        let free = admit_into(&data, &root, Entry::Session).map(drop);
        let _ = std::fs::remove_dir_all(&base);
        assert!(busy.as_ref().is_err_and(|why| why.contains("is busy")), "a transition began while a session was entering: {busy:?}");
        assert!(waited.is_ok(), "control: a transition does not go ahead once the entry finished: {waited:?}");
        assert!(refused.as_ref().is_err_and(|why| why.contains("s_open") && why.contains("End them")), "a transition went ahead with a session open beneath: {refused:?}");
        assert!(free.is_ok(), "a refused transition kept its mark and still blocks sessions: {free:?}");
    }

    #[test]
    fn what_another_process_has_under_way_stops_this_one_and_a_mark_left_by_an_ended_process_does_not() {
        let base = scratch("across-processes");
        let data = base.join("data");
        let root = base.join("work");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let none: OpenBeneath = &|_| Vec::new();
        let mut other = std::process::Command::new("sleep").arg("30").spawn().expect("the control failed: no other process could be started");
        let began = began_at(other.id());
        let marked_by_the_other = |moving: Option<&str>| {
            let mark = Mark { pid: other.id(), began: began.unwrap_or_default(), token: 1, root: root.join("sub"), moving: moving.map(str::to_string) };
            std::fs::write(data.join(MARKS_FILE), serde_json::Value::Array(vec![mark.as_json()]).to_string()).unwrap();
        };
        marked_by_the_other(None);
        let while_it_admits = moving(&data, &root, "accepted", none, Duration::from_millis(60)).map(drop);
        marked_by_the_other(Some("deleted"));
        let while_it_deletes = admit_into(&data, &root.join("sub"), Entry::Session).map(drop);
        let _ = other.kill();
        let _ = other.wait();
        let after_it_ended = moving(&data, &root, "accepted", none, Duration::from_millis(60)).map(drop);
        let admitted_after = admit_into(&data, &root.join("sub"), Entry::Session).map(drop);
        let left = data.join(MARKS_FILE).exists();
        let _ = std::fs::remove_dir_all(&base);
        assert!(began.is_some(), "the control failed: the other process's start time is not readable, so its mark is not measured");
        assert!(while_it_admits.as_ref().is_err_and(|why| why.contains("is busy")), "a transition went ahead while another process was admitting a session beneath the folder: {while_it_admits:?}");
        assert!(while_it_deletes.as_ref().is_err_and(|why| why.contains("is being deleted")), "a session was admitted while another process was deleting the folder: {while_it_deletes:?}");
        assert!(after_it_ended.is_ok() && admitted_after.is_ok(), "a mark left by a process that has ended still blocks: {after_it_ended:?} {admitted_after:?}");
        assert!(!left, "the marks this process made were not taken back when it finished");
    }

    #[test]
    fn a_mark_this_process_failed_to_take_back_no_longer_stops_what_comes_after() {
        let base = scratch("failed-take-back");
        let data = base.join("data");
        let root = base.join("work");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let none: OpenBeneath = &|_| Vec::new();
        let deleting = moving(&data, &root, "deleted", none, Duration::from_millis(50)).expect("a transition");
        THE_NEXT_TAKE_BACK_FAILS.with(|fails| fails.set(true));
        drop(deleting);
        let left_in_the_record = std::fs::read_to_string(data.join(MARKS_FILE)).unwrap_or_default().contains("deleted");
        let admitted = admit_into(&data, &root.join("sub"), Entry::Session).map(drop);
        let record_after = data.join(MARKS_FILE).exists();
        let _ = std::fs::remove_dir_all(&base);
        assert!(left_in_the_record, "the control failed: the take-back did not fail, so the mark it leaves is not measured");
        assert!(admitted.is_ok(), "a mark this process failed to take back still refused a session beneath the folder: {admitted:?}");
        assert!(!record_after, "the next write of the record kept the mark this process had finished with");
    }

    #[test]
    fn does_the_held_delete_guard_refuse_a_folder_swapped_after_its_plan() {
        let base = scratch("swap");
        let root = base.join("Lighthouse");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/main.txt"), "planned").unwrap();
        let held = hold_the_folder(&root, &mount_id).expect("held");
        let plan = held.plan_token();
        drop(held);
        std::fs::rename(&root, base.join("moved-aside")).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("other.txt"), "not planned").unwrap();
        let swapped = hold_the_folder(&root, &mount_id).map(|held| held.plan_token());
        let elsewhere = base.join("elsewhere").join("Lighthouse");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("kept.txt"), "outside").unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &root).unwrap();
        let linked = hold_the_folder(&root, &mount_id).map(|held| held.plan_token());
        let outside_kept = elsewhere.join("kept.txt").exists();
        let _ = std::fs::remove_dir_all(&base);
        assert!(swapped.as_ref().is_ok_and(|now| *now != plan), "control: a different folder at the same path holds the planned identity: {swapped:?}");
        assert!(linked.as_ref().is_err_and(|why| why.contains("without following a link") && why.contains("Nothing was deleted")), "a link put where the planned folder was is followed: {linked:?}");
        assert!(outside_kept);
    }

    #[test]
    fn does_the_held_delete_guard_stop_at_a_bound_folder_before_deleting_anything() {
        let base = scratch("bound");
        let root = base.join("work");
        std::fs::create_dir_all(root.join("aaa")).unwrap();
        std::fs::write(root.join("aaa/first.txt"), "before").unwrap();
        std::fs::create_dir_all(root.join("bound/photos")).unwrap();
        std::fs::write(root.join("bound/photos/one.jpg"), "picture").unwrap();
        let bound = root.join("bound").canonicalize().unwrap();
        let faked = |file: &File| -> io::Result<u64> {
            let at = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
            Ok(if at.starts_with(&bound) { 99 } else { mount_id(file)? })
        };
        let real = hold_the_folder(&root, &mount_id).and_then(|held| count_held(&root, &held, &mount_id));
        let held = hold_the_folder(&root, &faked).expect("held");
        let counted = count_held(&root, &held, &faked);
        let deleted = delete_held(&root, &held, &faked);
        let removed_first = matches!(deleted, Err((done, _)) if done == Counted { files: 1, bytes: 6 });
        let bound_kept = root.join("bound/photos/one.jpg").exists();
        let _ = std::fs::remove_dir_all(&base);
        assert!(real.as_ref().is_ok_and(|counted| counted.files == 2), "control: before any delete, a folder on one mount is refused or miscounted: {real:?}");
        assert!(removed_first, "a delete stopped part way does not say it removed aaa/first.txt (1 file, 6 bytes) before it stopped: {deleted:?}");
        for (what, refused) in [("the plan", counted.map(drop)), ("the delete", deleted.map(drop).map_err(|(_, why)| why))] {
            assert!(refused.as_ref().is_err_and(|why| why.contains("mounted inside the project") && why.contains("was deleted.")), "{what} went through a folder bound inside the project: {refused:?}");
        }
        assert!(bound_kept, "a file inside a bound folder was deleted");
    }

    #[test]
    fn does_the_held_delete_say_a_file_it_could_not_remove_was_not_removed() {
        use std::os::unix::fs::PermissionsExt;
        let base = scratch("unremovable");
        let root = base.join("work");
        std::fs::create_dir_all(root.join("locked")).unwrap();
        std::fs::write(root.join("locked/kept.txt"), "kept").unwrap();
        std::fs::set_permissions(root.join("locked"), std::fs::Permissions::from_mode(0o500)).unwrap();
        let held = hold_the_folder(&root, &mount_id).expect("held");
        let deleted = delete_held(&root, &held, &mount_id);
        std::fs::set_permissions(root.join("locked"), std::fs::Permissions::from_mode(0o700)).unwrap();
        let kept = root.join("locked/kept.txt").exists();
        let _ = std::fs::remove_dir_all(&base);
        if !kept {
            crate::enforcement::stood_down(
                "a delete refusal inside a folder its owner cannot write",
                Some("this account removed a file from a 0500 folder, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        assert!(
            deleted.as_ref().is_err_and(|(_, why)| why.contains("could not be removed") && !why.contains("could not be read through")),
            "a file the delete could not remove is said as one it could not read: {deleted:?}"
        );
    }

    #[test]
    fn does_the_held_delete_guard_refuse_a_folder_that_is_itself_a_mount() {
        let base = scratch("root-mount");
        let root = base.join("work");
        std::fs::create_dir_all(&root).unwrap();
        let canonical = root.canonicalize().unwrap();
        let faked = |file: &File| -> io::Result<u64> {
            let at = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
            Ok(if at == canonical { 7 } else { 3 })
        };
        let refused = hold_the_folder(&root, &faked).map(|held| held.plan_token());
        let control = hold_the_folder(&root, &|_| Ok(3)).map(|held| held.plan_token());
        let _ = std::fs::remove_dir_all(&base);
        assert!(control.is_ok(), "control: a folder on its parent's mount is refused: {control:?}");
        assert!(refused.as_ref().is_err_and(|why| why.contains("itself a mount point")), "a folder that is itself a mount was held for deleting: {refused:?}");
    }

    #[test]
    fn does_the_home_guard_fail_closed_when_the_home_cannot_be_read() {
        let refused = crate::projects::the_home_is_not_inside(Path::new("/srv/work/project"), &|| Err("no account".into()));
        let holds_it = crate::projects::the_home_is_not_inside(Path::new("/srv"), &|| Ok(vec![PathBuf::from("/srv/home/operator")]));
        let control = crate::projects::the_home_is_not_inside(Path::new("/srv/work/project"), &|| Ok(vec![PathBuf::from("/srv/home/operator")]));
        assert!(control.is_ok(), "control: a folder beside the home is refused: {control:?}");
        assert!(holds_it.as_ref().is_err_and(|why| why.contains("holds your home folder")), "a folder holding the home was offered for deletion: {holds_it:?}");
        assert!(refused.as_ref().is_err_and(|why| why.contains("no account")), "a home that cannot be read let the delete go ahead: {refused:?}");
    }
}

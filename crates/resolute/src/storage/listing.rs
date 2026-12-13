use std::path::Path;

pub enum Listing {
    Absent,
    Read(Vec<std::fs::DirEntry>),
    Unreadable(String),
}

impl Listing {
    pub fn read_entries(&self) -> &[std::fs::DirEntry] {
        match self {
            Listing::Read(entries) => entries,
            _ => &[],
        }
    }

    pub fn could_not_look(&self) -> Option<&str> {
        match self {
            Listing::Unreadable(why) => Some(why),
            _ => None,
        }
    }
}

pub(crate) fn entries(dir: &Path) -> std::io::Result<impl Iterator<Item = std::io::Result<std::fs::DirEntry>>> {
    let read = std::fs::read_dir(dir)?;
    #[cfg(not(test))]
    { Ok(read) }
    #[cfg(test)]
    { Ok(FaultableEntries { read, fail: ENTRY_FAILURE.with(|held| held.borrow().as_deref() == Some(dir)), fail_last: ENTRY_FAILURE_AFTER_THE_ENTRIES.with(|held| held.borrow().as_deref() == Some(dir)), ended: false }) }
}

#[cfg(test)]
thread_local! {
    static ENTRY_FAILURE: std::cell::RefCell<Option<std::path::PathBuf>> = const { std::cell::RefCell::new(None) };
    static ENTRY_FAILURE_AFTER_THE_ENTRIES: std::cell::RefCell<Option<std::path::PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
struct FaultableEntries {
    read: std::fs::ReadDir,
    fail: bool,
    fail_last: bool,
    ended: bool,
}

#[cfg(test)]
impl Iterator for FaultableEntries {
    type Item = std::io::Result<std::fs::DirEntry>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.ended { return None; }
        if self.fail {
            self.ended = true;
            return Some(Err(std::io::Error::other("fixture directory entry failure")));
        }
        match self.read.next() {
            None if self.fail_last => {
                self.ended = true;
                Some(Err(std::io::Error::other("fixture directory entry failure after the entries")))
            }
            next => next,
        }
    }
}

#[cfg(test)]
pub(crate) fn with_entry_error_after_the_entries<T>(dir: &Path, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<std::path::PathBuf>);
    impl Drop for Restore {
        fn drop(&mut self) { ENTRY_FAILURE_AFTER_THE_ENTRIES.with(|held| *held.borrow_mut() = self.0.take()); }
    }
    let _restore = Restore(ENTRY_FAILURE_AFTER_THE_ENTRIES.with(|held| held.replace(Some(dir.to_path_buf()))));
    run()
}

#[cfg(test)]
pub(crate) fn with_entry_error<T>(dir: &Path, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<std::path::PathBuf>);
    impl Drop for Restore {
        fn drop(&mut self) { ENTRY_FAILURE.with(|held| *held.borrow_mut() = self.0.take()); }
    }
    let _restore = Restore(ENTRY_FAILURE.with(|held| held.replace(Some(dir.to_path_buf()))));
    run()
}

pub(crate) fn entry_type(entry: &std::fs::DirEntry) -> std::io::Result<std::fs::FileType> {
    #[cfg(test)]
    if TYPE_FAILURE.with(|held| held.borrow().as_deref() == Some(entry.path().as_path())) {
        return Err(std::io::Error::other("fixture entry type failure"));
    }
    entry.file_type()
}

#[cfg(test)]
thread_local! {
    static TYPE_FAILURE: std::cell::RefCell<Option<std::path::PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
type AfterTyping = Option<(std::path::PathBuf, Box<dyn FnOnce()>)>;

#[cfg(test)]
thread_local! {
    static AFTER_TYPING: std::cell::RefCell<AfterTyping> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn a_change_due_after_typing(entry: &Path) {
    AFTER_TYPING.with(|held| {
        let due = held.borrow().as_ref().is_some_and(|(at, _)| at == entry);
        if due && let Some((_, then)) = held.borrow_mut().take() {
            then();
        }
    });
}

#[cfg(test)]
pub(crate) fn with_a_change_after_typing<T>(path: &Path, change: impl FnOnce() + 'static, run: impl FnOnce() -> T) -> T {
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) { AFTER_TYPING.with(|held| *held.borrow_mut() = None); }
    }
    let _restore = Restore;
    AFTER_TYPING.with(|held| *held.borrow_mut() = Some((path.to_path_buf(), Box::new(change))));
    run()
}

#[cfg(test)]
pub(crate) fn with_type_error<T>(path: &Path, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<std::path::PathBuf>);
    impl Drop for Restore {
        fn drop(&mut self) { TYPE_FAILURE.with(|held| *held.borrow_mut() = self.0.take()); }
    }
    let _restore = Restore(TYPE_FAILURE.with(|held| held.replace(Some(path.to_path_buf()))));
    run()
}

pub fn read_dir(dir: &Path) -> Listing {
    let read = match entries(dir) {
        Ok(read) => read,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Listing::Absent,
        Err(err) => return Listing::Unreadable(format!("{}: {err}", dir.display())),
    };
    let mut entries = Vec::new();
    for entry in read {
        match entry {
            Ok(entry) => entries.push(entry),
            Err(err) => return Listing::Unreadable(format!("{}: {err}", dir.display())),
        }
    }
    Listing::Read(entries)
}

pub fn could_not_look_notice(what: &str, why: &str) -> String {
    format!(
        "{what} cannot be read, so this says nothing about whether there is \
         anything there: {why}. Repair whatever that names and ask again."
    )
}

pub(crate) struct HeldFolder {
    held: std::fs::File,
    #[cfg(test)]
    at: std::path::PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EntryStat {
    pub is_dir: bool,
    pub is_file: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub modified_since_the_epoch: u128,
}

impl HeldFolder {
    pub(crate) fn opened_at(dir: &Path) -> std::io::Result<HeldFolder> {
        use std::os::unix::fs::OpenOptionsExt;
        let held = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NONBLOCK).open(dir)?;
        Ok(HeldFolder {
            held,
            #[cfg(test)]
            at: dir.to_path_buf(),
        })
    }

    pub(crate) fn opened_down_from(root: &Path, dir: &Path) -> std::io::Result<HeldFolder> {
        let held = crate::tools::beneath::folder_beneath(root, dir)?;
        Ok(HeldFolder {
            held,
            #[cfg(test)]
            at: dir.to_path_buf(),
        })
    }

    pub(crate) fn opened_at_without_following(dir: &Path) -> std::io::Result<HeldFolder> {
        use std::os::unix::fs::OpenOptionsExt;
        let held = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK).open(dir)?;
        Ok(HeldFolder {
            held,
            #[cfg(test)]
            at: dir.to_path_buf(),
        })
    }

    pub(crate) fn opened_and_listed(dir: &Path) -> std::io::Result<(HeldFolder, Vec<std::io::Result<std::ffi::OsString>>)> {
        let folder = HeldFolder::opened_at(dir)?;
        let names = folder.names_listed()?;
        Ok((folder, names))
    }

    pub(crate) fn entries_listed(&self) -> std::io::Result<impl Iterator<Item = std::io::Result<std::fs::DirEntry>>> {
        use std::os::fd::AsRawFd;
        let read = std::fs::read_dir(format!("/proc/self/fd/{}", self.held.as_raw_fd()))?;
        #[cfg(not(test))]
        { Ok(read) }
        #[cfg(test)]
        { Ok(FaultableEntries { read, fail: ENTRY_FAILURE.with(|held| held.borrow().as_deref() == Some(self.at.as_path())), fail_last: ENTRY_FAILURE_AFTER_THE_ENTRIES.with(|held| held.borrow().as_deref() == Some(self.at.as_path())), ended: false }) }
    }

    pub(crate) fn names_listed(&self) -> std::io::Result<Vec<std::io::Result<std::ffi::OsString>>> {
        #[cfg(test)]
        if ENTRY_FAILURE.with(|held| held.borrow().as_deref() == Some(self.at.as_path())) {
            return Ok(vec![Err(std::io::Error::other("fixture directory entry failure"))]);
        }
        self.names_inside()
    }

    fn opened_beneath(&self, name: &std::ffi::OsStr, flags: libc::c_int) -> std::io::Result<std::fs::File> {
        use std::os::fd::{AsRawFd, FromRawFd};
        use std::os::unix::ffi::OsStrExt;
        let name = std::ffi::CString::new(name.as_bytes()).map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidInput, err))?;
        // SAFETY: a nul-terminated name and a directory descriptor this folder owns;
        // every caller passes O_NOFOLLOW, so a link is never followed out of the folder.
        let opened = unsafe { libc::openat(self.held.as_raw_fd(), name.as_ptr(), flags | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
        if opened < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: openat just returned this descriptor and nothing else owns it.
        Ok(unsafe { std::fs::File::from_raw_fd(opened) })
    }

    pub(crate) fn kind_of_entry(&self, name: &std::ffi::OsStr) -> std::io::Result<std::fs::FileType> {
        #[cfg(test)]
        if TYPE_FAILURE.with(|held| held.borrow().as_deref() == Some(self.at.join(name).as_path())) {
            return Err(std::io::Error::other("fixture entry type failure"));
        }
        let kind = self.opened_beneath(name, libc::O_PATH)?.metadata().map(|found| found.file_type());
        #[cfg(test)]
        a_change_due_after_typing(&self.at.join(name));
        kind
    }

    pub(crate) fn opened_inside(&self, name: &std::ffi::OsStr) -> std::io::Result<HeldFolder> {
        Ok(HeldFolder {
            held: self.opened_beneath(name, libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NONBLOCK)?,
            #[cfg(test)]
            at: self.at.join(name),
        })
    }

    pub(crate) fn file_inside(&self, name: &std::ffi::OsStr) -> std::io::Result<std::fs::File> {
        let file = self.opened_beneath(name, libc::O_RDONLY | libc::O_NONBLOCK)?;
        match file.metadata()?.is_file() {
            true => Ok(file),
            false => Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "it is not a regular file")),
        }
    }

    pub(crate) fn device_and_inode(&self) -> std::io::Result<(u64, u64)> {
        use std::os::unix::fs::MetadataExt;
        self.held.metadata().map(|found| (found.dev(), found.ino()))
    }

    pub(crate) fn flushed_to_disk(&self) -> std::io::Result<()> {
        self.held.sync_all()
    }

    pub(crate) fn names_inside(&self) -> std::io::Result<Vec<std::io::Result<std::ffi::OsString>>> {
        use std::os::fd::AsRawFd;
        Ok(std::fs::read_dir(format!("/proc/self/fd/{}", self.held.as_raw_fd()))?.map(|entry| entry.map(|entry| entry.file_name())).collect())
    }

    pub(crate) fn described(&self, name: &std::ffi::OsStr) -> std::io::Result<EntryStat> {
        use std::os::fd::AsRawFd;
        use std::os::unix::ffi::OsStrExt;
        #[cfg(test)]
        let typed_at = self.at.join(name);
        let name = std::ffi::CString::new(name.as_bytes()).map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidInput, err))?;
        // SAFETY: a nul-terminated name, a directory descriptor this folder owns and a
        // stat zeroed here for fstatat to fill; AT_SYMLINK_NOFOLLOW describes the
        // entry itself rather than what a link points at.
        let (read, seen) = unsafe {
            let mut seen: libc::stat = std::mem::zeroed();
            let read = libc::fstatat(self.held.as_raw_fd(), name.as_ptr(), &mut seen, libc::AT_SYMLINK_NOFOLLOW);
            (read, seen)
        };
        if read != 0 {
            return Err(std::io::Error::last_os_error());
        }
        #[cfg(test)]
        a_change_due_after_typing(&typed_at);
        let kind = seen.st_mode & libc::S_IFMT;
        let seconds = u128::try_from(seen.st_mtime).unwrap_or(0);
        let nanos = u128::try_from(seen.st_mtime_nsec).unwrap_or(0);
        Ok(EntryStat {
            is_dir: kind == libc::S_IFDIR,
            is_file: kind == libc::S_IFREG,
            is_symlink: kind == libc::S_IFLNK,
            size: u64::try_from(seen.st_size).unwrap_or(0),
            modified_since_the_epoch: seconds.saturating_mul(1_000_000_000).saturating_add(nanos),
        })
    }
}

#[cfg(test)]
pub(crate) fn a_folder_past_path_max(tag: &str) -> (std::path::PathBuf, std::path::PathBuf, std::ffi::OsString) {
    use std::os::fd::AsRawFd;
    let root = crate::storage::scratch::root().join(format!("past-path-max-{tag}-{}", crate::session::live::new_id()));
    let mut deep = root.clone();
    while deep.as_os_str().len() < 4000 {
        let room = 4000 - deep.as_os_str().len();
        deep.push("d".repeat(room.saturating_sub(1).clamp(1, 200)));
    }
    std::fs::create_dir_all(&deep).unwrap();
    let name = std::ffi::OsString::from("f".repeat(200));
    let folder = HeldFolder::opened_at(&deep).unwrap();
    std::fs::write(std::path::Path::new(&format!("/proc/self/fd/{}", folder.held.as_raw_fd())).join(&name), b"ten bytes!").unwrap();
    (root, deep, name)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_folder_opened_without_following_refuses_a_link_to_a_folder() {
        let root = crate::storage::scratch::root().join(format!("open-no-follow-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(root.join("real")).unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("link")).unwrap();
        let followed = super::HeldFolder::opened_at(&root.join("link")).is_ok();
        let real = super::HeldFolder::opened_at_without_following(&root.join("real")).is_ok();
        let through_the_link = super::HeldFolder::opened_at_without_following(&root.join("link"));
        let _ = std::fs::remove_dir_all(&root);
        assert!(followed && real, "the control failed: a link to a folder or the folder itself would not open ({followed}, {real})");
        assert!(through_the_link.is_err(), "a folder opened without following went through a link to another folder");
    }

    #[test]
    fn a_name_past_path_max_is_described_through_its_folder() {
        let (root, deep, name) = super::a_folder_past_path_max("listing");
        let whole = deep.join(&name);
        let by_its_whole_path = std::fs::symlink_metadata(&whole).map(|_| ()).map_err(|err| err.raw_os_error());
        let folder = super::HeldFolder::opened_at(&deep);
        let listed = folder.as_ref().ok().and_then(|folder| folder.names_inside().ok()).map(|names| names.into_iter().filter_map(Result::ok).collect::<Vec<_>>());
        let described = folder.as_ref().ok().map(|folder| folder.described(&name).map_err(|err| err.to_string()));
        let _ = std::fs::remove_dir_all(&root);
        assert!(whole.as_os_str().len() > 4096 && by_its_whole_path == Err(Some(libc::ENAMETOOLONG)), "the control failed: the entry's whole path ({} bytes) is readable from the root, so the row does not reach past PATH_MAX: {by_its_whole_path:?}", whole.as_os_str().len());
        assert_eq!(listed, Some(vec![name]), "the folder past PATH_MAX did not list its one entry");
        assert!(described.as_ref().is_some_and(|said| said.as_ref().is_ok_and(|stat| stat.is_file && !stat.is_dir && !stat.is_symlink && stat.size == 10)), "an entry past PATH_MAX was not described through its folder: {described:?}");
    }

    #[test]
    fn a_name_past_path_max_is_typed_through_its_folder() {
        use std::os::fd::AsRawFd;
        let (root, deep, name) = super::a_folder_past_path_max("kind");
        let link = std::ffi::OsString::from("l".repeat(200));
        let folder = super::HeldFolder::opened_at(&deep).unwrap();
        std::os::unix::fs::symlink(&name, std::path::Path::new(&format!("/proc/self/fd/{}", folder.held.as_raw_fd())).join(&link)).unwrap();
        let by_its_whole_path = std::fs::symlink_metadata(deep.join(&link)).map(|_| ()).map_err(|err| err.raw_os_error());
        let typed = |named: &std::ffi::OsStr| folder.kind_of_entry(named).map(|kind| (kind.is_file(), kind.is_symlink())).map_err(|err| err.to_string());
        let (file, linked) = (typed(&name), typed(&link));
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(by_its_whole_path, Err(Some(libc::ENAMETOOLONG)), "the control failed: the link's whole path is readable from the root, so the row does not reach past PATH_MAX");
        assert_eq!(file, Ok((true, false)), "a file past PATH_MAX was not typed as a file through its folder");
        assert_eq!(linked, Ok((false, true)), "a link past PATH_MAX was not typed as the link itself through its folder");
    }

    use super::*;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "listing-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_directory_that_is_not_there_is_absent_and_not_unreadable() {
        let dir = scratch("absent");
        assert!(matches!(read_dir(&dir), Listing::Absent));
        assert!(read_dir(&dir).could_not_look().is_none());
    }

    #[test]
    fn a_directory_that_is_there_is_read() {
        let dir = scratch("there");
        std::fs::create_dir_all(dir.join("one")).unwrap();
        let listing = read_dir(&dir);
        assert_eq!(listing.read_entries().len(), 1);
        assert!(listing.could_not_look().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_directory_nobody_can_list_is_neither_absent_nor_empty() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("shut");
        std::fs::create_dir_all(dir.join("one")).unwrap();
        let mut perms = std::fs::metadata(&dir).unwrap().permissions();
        perms.set_mode(0o300);
        std::fs::set_permissions(&dir, perms).unwrap();

        let listing = read_dir(&dir);
        let why = listing
            .could_not_look()
            .expect("a directory nobody can list read as one with nothing in it");
        assert!(why.contains(&dir.display().to_string()), "{why}");
        assert!(listing.read_entries().is_empty());
        assert!(could_not_look_notice("The keys", why).contains("cannot be read"));

        let mut perms = std::fs::metadata(&dir).unwrap().permissions();
        perms.set_mode(0o700);
        std::fs::set_permissions(&dir, perms).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

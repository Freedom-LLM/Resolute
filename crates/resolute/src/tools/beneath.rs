use std::ffi::CString;
use std::fs::File;
use std::io;
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path};

fn a_link_stands_where_the_file_goes(full: &Path) -> io::Error {
    crate::storage::obstacle::refuse(io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!(
            "{} is a link. A write follows no link, so nothing was written. Remove it, or name what it points at.",
            full.display()
        ),
    ))
}

fn a_link_stands_where_the_read_goes(full: &Path) -> io::Error {
    crate::storage::obstacle::refuse(io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!(
            "{} is a link. A read follows no link, so nothing was read. Replace the link with the file itself.",
            full.display()
        ),
    ))
}

#[derive(Debug)]
pub(crate) struct OnTheWay {
    full: std::path::PathBuf,
    at: std::path::PathBuf,
    was_a_link: bool,
}

impl OnTheWay {
    pub(crate) fn what_stands(&self) -> String {
        let what = if self.was_a_link {
            "has a link on the way to it"
        } else {
            "has something on the way to it that is not a directory"
        };
        format!("{} {what}, at {}", self.full.display(), self.at.display())
    }
}

impl std::fmt::Display for OnTheWay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}. Resolute follows no link and enters no non-directory on the way to a file, so nothing was read or written there.", self.what_stands())
    }
}

impl std::error::Error for OnTheWay {}

fn something_on_the_way_is_not_a_directory(full: &Path, at: &Path, was_a_link: bool) -> io::Error {
    crate::storage::obstacle::refuse(io::Error::new(
        io::ErrorKind::PermissionDenied,
        OnTheWay { full: full.to_path_buf(), at: at.to_path_buf(), was_a_link },
    ))
}

fn cstring(name: &std::ffi::OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a name with a zero byte in it"))
}

fn opened(fd: RawFd) -> io::Result<OwnedFd> {
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a descriptor this function has just been handed by the kernel and
    // that nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn open_root(root: &Path, flags: i32) -> io::Result<OwnedFd> {
    let name = cstring(root.as_os_str())?;
    // SAFETY: a nul-terminated path and flags that only read a directory.
    opened(unsafe {
        libc::open(
            name.as_ptr(),
            flags | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    })
}

fn step_into(dir: &OwnedFd, name: &std::ffi::OsStr, make: bool, flags: i32) -> io::Result<OwnedFd> {
    step_into_making(dir, name, make.then_some(0o777), flags)
}

fn step_into_making(dir: &OwnedFd, name: &std::ffi::OsStr, make: Option<libc::mode_t>, flags: i32) -> io::Result<OwnedFd> {
    use std::os::fd::AsRawFd;
    let step = cstring(name)?;
    if let Some(mode) = make {
        // SAFETY: a nul-terminated name and a directory descriptor this call owns.
        let made = unsafe { libc::mkdirat(dir.as_raw_fd(), step.as_ptr(), mode) };
        if made < 0 {
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::AlreadyExists {
                return Err(err);
            }
        }
    }
    // SAFETY: as above; O_NOFOLLOW refuses a symbolic link at this component.
    opened(unsafe {
        libc::openat(
            dir.as_raw_fd(),
            step.as_ptr(),
            flags | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    })
}

fn walk(root: &Path, full: &Path, make: bool) -> io::Result<(OwnedFd, std::ffi::OsString)> {
    walk_with_flags(root, full, make.then_some(0o777), libc::O_RDONLY)
}

fn walk_with_flags(root: &Path, full: &Path, make: Option<libc::mode_t>, flags: i32) -> io::Result<(OwnedFd, std::ffi::OsString)> {
    let mut here = open_root(root, flags).map_err(|err| on_the_way(err, root, full, None))?;
    let canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let relative = match full.strip_prefix(root) {
        Ok(relative) => relative,
        Err(_) => match full.strip_prefix(&canonical) {
            Ok(relative) => relative,
            Err(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!(
                        "{} is outside {}, so it is not written through it",
                        full.display(),
                        root.display()
                    ),
                ));
            }
        },
    };
    let mut parts: Vec<&std::ffi::OsStr> = Vec::new();
    for part in relative.components() {
        match part {
            Component::Normal(name) => parts.push(name),
            Component::CurDir => {}
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("{} names a place above the project", full.display()),
                ));
            }
        }
    }
    let Some((leaf, dirs)) = parts.split_last() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} names no file", full.display()),
        ));
    };
    let mut walked = root.to_path_buf();
    for dir in dirs {
        walked.push(dir);
        here = step_into_making(&here, dir, make, flags).map_err(|err| {
            let was_a_link = held_entry_is_a_link(&here, dir);
            on_the_way(err, &walked, full, was_a_link)
        })?;
    }
    Ok((here, (*leaf).to_os_string()))
}

fn held_entry_is_a_link(dir: &OwnedFd, name: &std::ffi::OsStr) -> Option<bool> {
    use std::os::fd::AsRawFd;
    let step = cstring(name).ok()?;
    // SAFETY: a nul-terminated name and a directory descriptor this call owns.
    // O_PATH opens the entry itself, whatever kind it is, and O_NOFOLLOW keeps
    // that entry rather than what it points at.
    let held = opened(unsafe {
        libc::openat(
            dir.as_raw_fd(),
            step.as_ptr(),
            libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    })
    .ok()?;
    let mut seen: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: a descriptor this function owns and a stat it has just zeroed.
    let read = unsafe { libc::fstat(held.as_raw_fd(), &mut seen) };
    if read < 0 {
        return None;
    }
    Some(seen.st_mode & libc::S_IFMT == libc::S_IFLNK)
}

fn on_the_way(err: io::Error, at: &Path, full: &Path, was_a_link: Option<bool>) -> io::Error {
    match err.raw_os_error() {
        Some(libc::ELOOP) => something_on_the_way_is_not_a_directory(full, at, true),
        Some(libc::ENOTDIR) => {
            something_on_the_way_is_not_a_directory(full, at, was_a_link.unwrap_or(false))
        }
        _ => err,
    }
}

fn at_the_leaf(err: io::Error, full: &Path) -> io::Error {
    match err.raw_os_error() {
        Some(libc::ELOOP) => a_link_stands_where_the_file_goes(full),
        _ => err,
    }
}

fn create(root: &Path, full: &Path) -> io::Result<File> {
    use std::os::fd::AsRawFd;
    let (dir, leaf) = walk(root, full, true)?;
    let name = cstring(&leaf)?;
    // SAFETY: a nul-terminated name and a directory descriptor this call owns;
    // O_NOFOLLOW refuses a symbolic link standing where the file goes.
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o666 as libc::c_uint,
        )
    };
    if fd < 0 {
        let why = io::Error::last_os_error();
        return Err(match why.raw_os_error() {
            Some(libc::ENXIO) => crate::storage::atomic::not_a_regular_file(full),
            _ => at_the_leaf(why, full),
        });
    }
    let file = File::from(opened(fd)?);
    let held = file.metadata()?;
    if !held.is_file() { return Err(crate::storage::atomic::not_a_regular_file(full)); }
    if std::os::unix::fs::MetadataExt::nlink(&held) > 1 {
        return Err(crate::storage::obstacle::refuse(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} has another name elsewhere (a hard link), so it is not written through. Nothing was changed. Replace it with a file of its own.", full.display()),
        )));
    }
    file.set_len(0)?;
    Ok(file)
}

pub(crate) fn folder_beneath(root: &Path, full: &Path) -> io::Result<File> {
    use std::os::fd::AsRawFd;
    let (directory, leaf) = walk(root, full, false)?;
    let name = cstring(&leaf)?;
    // SAFETY: the directory is held and the terminated leaf name remains live for openat;
    // O_NOFOLLOW refuses a link standing where the folder goes.
    let descriptor = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC) };
    Ok(File::from(opened(descriptor)?))
}

pub(crate) fn directory_beneath(root: &Path, full: &Path) -> io::Result<File> {
    let (directory, _) = walk_with_flags(root, &full.join("directory-entry"), None, libc::O_PATH)?;
    Ok(File::from(directory))
}

pub(crate) fn folder_made_beneath(root: &Path, full: &Path, mode: u32) -> io::Result<File> {
    let (directory, _) = walk_with_flags(root, &full.join("directory-entry"), Some(mode as libc::mode_t), libc::O_RDONLY)?;
    Ok(File::from(directory))
}

pub(crate) fn create_new_in(folder: &File, name: &std::ffi::OsStr, mode: u32, full: &Path) -> io::Result<File> {
    use std::os::fd::AsRawFd;
    let leaf = cstring(name)?;
    // SAFETY: the folder is held and the terminated name is live; O_EXCL|O_NOFOLLOW only ever makes a new file.
    let fd = unsafe { libc::openat(folder.as_raw_fd(), leaf.as_ptr(), libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC, mode as libc::c_uint) };
    let file = File::from(opened(fd)?);
    if !file.metadata()?.is_file() {
        return Err(crate::storage::atomic::not_a_regular_file(full));
    }
    Ok(file)
}

pub(crate) fn remove_from(folder: &File, name: &std::ffi::OsStr) {
    use std::os::fd::AsRawFd;
    let Ok(leaf) = cstring(name) else { return };
    // SAFETY: the folder is held and the terminated name is live; unlinkat follows nothing.
    unsafe {
        libc::unlinkat(folder.as_raw_fd(), leaf.as_ptr(), 0);
    }
}

pub(crate) fn sync_folder(folder: &File) {
    use std::os::fd::AsRawFd;
    // SAFETY: a directory descriptor the caller holds.
    unsafe {
        libc::fsync(folder.as_raw_fd());
    }
}

pub fn read_beneath(root: &Path, full: &Path) -> io::Result<Vec<u8>> {
    read_beneath_within(root, full, u64::MAX)
}

pub fn read_beneath_within(root: &Path, full: &Path, most: u64) -> io::Result<Vec<u8>> {
    let (bytes, cut) = read_beneath_up_to(root, full, most)?;
    if cut {
        return Err(io::Error::new(io::ErrorKind::FileTooLarge, format!("The file is larger than the {} MiB byte limit.", most / 1024 / 1024)));
    }
    Ok(bytes)
}

pub(crate) fn open_read_beneath(root: &Path, full: &Path) -> io::Result<File> {
    use std::os::fd::AsRawFd;
    let (directory, leaf) = walk(root, full, false)?;
    let name = cstring(&leaf)?;
    // SAFETY: the directory is held and the terminated leaf name remains live for openat.
    let descriptor = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC) };
    let file = File::from(opened(descriptor).map_err(|why| match why.raw_os_error() {
        Some(libc::ELOOP) => a_link_stands_where_the_read_goes(full),
        _ => why,
    })?);
    if !file.metadata()?.is_file() { return Err(crate::storage::obstacle::refuse(io::Error::new(io::ErrorKind::PermissionDenied, format!("{} is not a regular file, so nothing was read. Replace it with a regular file.", full.display())))); }
    Ok(file)
}

pub fn read_beneath_up_to(root: &Path, full: &Path, most: u64) -> io::Result<(Vec<u8>, bool)> {
    use std::io::Read;
    let file = open_read_beneath(root, full)?;
    let mut bytes = Vec::new();
    file.take(most.saturating_add(1)).read_to_end(&mut bytes)?;
    let cut = bytes.len() as u64 > most;
    bytes.truncate(usize::try_from(most).unwrap_or(usize::MAX));
    Ok((bytes, cut))
}

pub(crate) fn descriptor_path(directory: &impl std::os::fd::AsRawFd) -> std::path::PathBuf {
    std::path::PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), directory.as_raw_fd()))
}

pub(super) fn stage(root: &Path, target: &Path, kind: &str) -> io::Result<super::StagedOutput> {
    use std::os::fd::AsRawFd;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let (parent, _) = walk(root, target, false)?;
    for _ in 0..100 {
        let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let leaf = std::ffi::OsString::from(format!(".resolute-{kind}-{}-{serial}", std::process::id()));
        let name = cstring(&leaf)?;
        // SAFETY: the parent descriptor is held and name is nul-terminated.
        if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::AlreadyExists { continue; }
            return Err(error);
        }
        let named = target.parent().unwrap_or(root).join(&leaf);
        let directory = step_into(&parent, &leaf, false, libc::O_RDONLY)
            .map_err(|error| on_the_way(error, &named, &named, held_entry_is_a_link(&parent, &leaf)))?;
        return Ok(super::StagedOutput(descriptor_path(&directory), File::from(directory), named, File::from(parent)));
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "temporary work directories are occupied; remove stale scratch data and retry"))
}

pub(crate) fn append_unfollowed(root: &Path, full: &Path, mode: u32) -> io::Result<File> {
    use std::os::fd::AsRawFd;
    let (directory, leaf) = walk(root, full, false)?;
    let name = cstring(&leaf)?;
    // SAFETY: the directory is held and name is nul-terminated; no link is followed.
    let fd = opened(unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), libc::O_WRONLY | libc::O_APPEND | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC, mode as libc::mode_t) })
        .map_err(|error| if error.raw_os_error() == Some(libc::ENXIO) { crate::storage::atomic::not_a_regular_file(full) } else { at_the_leaf(error, full) })?;
    let file = File::from(fd);
    if !file.metadata()?.is_file() { return Err(crate::storage::atomic::not_a_regular_file(full)); }
    Ok(file)
}

pub(super) fn publish_held(from: &File, leaf: &std::ffi::OsStr, root: &Path, target: &Path) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let (directory, destination) = walk(root, target, false)?;
    let source = cstring(leaf)?;
    let destination = cstring(&destination)?;
    // SAFETY: both directories are held and both entry names are nul-terminated.
    if unsafe { libc::renameat(from.as_raw_fd(), source.as_ptr(), directory.as_raw_fd(), destination.as_ptr()) } < 0 {
        return Err(at_the_leaf(io::Error::last_os_error(), target));
    }
    sync(&directory);
    Ok(())
}

pub fn make_parents(root: &Path, full: &Path) -> io::Result<()> {
    walk(root, full, true).map(|_| ())
}

pub fn rename_into(root: &Path, from: &Path, to: &Path) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let (from_dir, from_leaf) = walk(root, from, false)?;
    let (to_dir, to_leaf) = walk(root, to, true)?;
    let from_name = cstring(&from_leaf)?;
    let to_name = cstring(&to_leaf)?;
    // SAFETY: two nul-terminated names and two directory descriptors this call
    // owns. Both were reached without following a link at any component.
    let moved = unsafe {
        libc::renameat(
            from_dir.as_raw_fd(),
            from_name.as_ptr(),
            to_dir.as_raw_fd(),
            to_name.as_ptr(),
        )
    };
    if moved < 0 {
        return Err(at_the_leaf(io::Error::last_os_error(), to));
    }
    Ok(())
}

pub fn write(root: &Path, full: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let _reserve = crate::sandbox::disk::reserve_write(full, bytes.len() as u64, Some(root))?;
    let (dir, leaf) = walk(root, full, true)?;
    let name = cstring(&leaf)?;
    let standing = mode_of_the_entry(&dir, &name);
    match standing.map(|mode| mode & libc::S_IFMT) {
        Some(libc::S_IFLNK) => return Err(a_link_stands_where_the_file_goes(full)),
        Some(kind) if kind != libc::S_IFREG => return create(root, full)?.write_all(bytes),
        _ => {}
    }
    remove_what_dead_writers_left(&dir);
    let (temporary, mut file) = match a_fresh_file_beside(&dir) {
        Ok(fresh) => fresh,
        Err(err) if matches!(err.raw_os_error(), Some(libc::EACCES | libc::EPERM)) => {
            return create(root, full)?.write_all(bytes);
        }
        Err(err) => return Err(err),
    };
    let replaced = file
        .write_all(bytes)
        .and_then(|()| match standing {
            Some(mode) => file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(mode & 0o1777)),
            None => Ok(()),
        })
        .and_then(|()| file.sync_all())
        .and_then(|()| rename_in(&dir, &temporary, &name));
    if let Err(err) = replaced {
        unlink_in(&dir, &temporary);
        return Err(err);
    }
    sync(&dir);
    Ok(())
}

pub fn remove_beneath(root: &Path, full: &Path) -> io::Result<()> {
    let (dir, leaf) = match walk(root, full, false) {
        Ok(found) => found,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    let name = cstring(&leaf)?;
    if mode_of_the_entry(&dir, &name).is_some_and(|mode| mode & libc::S_IFMT == libc::S_IFDIR) {
        return Err(io::Error::from_raw_os_error(libc::EISDIR));
    }
    unlink_in(&dir, &name);
    match mode_of_the_entry(&dir, &name) {
        Some(_) => Err(io::Error::last_os_error()),
        None => Ok(()),
    }
}

const A_WRITE_IN_PROGRESS: &str = ".resolute-write-";

fn mode_of_the_entry(dir: &OwnedFd, name: &CString) -> Option<libc::mode_t> {
    use std::os::fd::AsRawFd;
    // SAFETY: a nul-terminated name, a directory descriptor this call owns and a
    // stat zeroed here for fstatat to fill; AT_SYMLINK_NOFOLLOW describes the
    // entry itself rather than what a link points at.
    let (read, seen) = unsafe {
        let mut seen: libc::stat = std::mem::zeroed();
        let read = libc::fstatat(dir.as_raw_fd(), name.as_ptr(), &mut seen, libc::AT_SYMLINK_NOFOLLOW);
        (read, seen)
    };
    (read == 0).then_some(seen.st_mode)
}

fn a_fresh_file_beside(dir: &OwnedFd) -> io::Result<(CString, File)> {
    use std::os::fd::AsRawFd;
    for attempt in 0..32u32 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let temporary = CString::new(format!("{A_WRITE_IN_PROGRESS}{}-{nanos}-{attempt}", std::process::id()))
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
        // SAFETY: a nul-terminated name and a directory descriptor this call owns;
        // O_EXCL with O_NOFOLLOW makes a new file and never opens one already there.
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                temporary.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o666 as libc::c_uint,
            )
        };
        if fd >= 0 {
            return Ok((temporary, File::from(opened(fd)?)));
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::EEXIST) {
            return Err(err);
        }
    }
    Err(io::Error::other("no unused name for the file being written"))
}

fn rename_in(dir: &OwnedFd, from: &CString, to: &CString) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: two nul-terminated names within one directory descriptor this call owns.
    let moved = unsafe { libc::renameat(dir.as_raw_fd(), from.as_ptr(), dir.as_raw_fd(), to.as_ptr()) };
    if moved < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn unlink_in(dir: &OwnedFd, name: &CString) {
    use std::os::fd::AsRawFd;
    // SAFETY: a nul-terminated name and a directory descriptor this call owns;
    // unlinkat removes the entry itself and follows nothing.
    unsafe {
        libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0);
    }
}

fn sync(dir: &OwnedFd) {
    use std::os::fd::AsRawFd;
    // SAFETY: a directory descriptor this call owns.
    unsafe {
        libc::fsync(dir.as_raw_fd());
    }
}

fn remove_what_dead_writers_left(dir: &OwnedFd) {
    use std::os::fd::AsRawFd;
    let Ok(listing) = std::fs::read_dir(format!("/proc/self/fd/{}", dir.as_raw_fd())) else {
        return;
    };
    for entry in listing.flatten() {
        let name = entry.file_name();
        let Some(writer) = name
            .to_str()
            .and_then(|name| name.strip_prefix(A_WRITE_IN_PROGRESS))
            .and_then(|rest| rest.split_once('-'))
            .and_then(|(pid, _)| pid.parse::<u32>().ok())
        else {
            continue;
        };
        if writer != std::process::id()
            && !Path::new(&format!("/proc/{writer}")).exists()
            && let Ok(name) = cstring(&name)
        {
            unlink_in(dir, &name);
        }
    }
}

#[cfg(test)]
mod placement_tests {
    #[test]
    fn a_file_hard_linked_to_an_outside_file_is_never_written_through() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("beneath-hard-link-{}", crate::session::live::new_id()));
        let project = root.join("project");
        let shut = project.join("shut");
        std::fs::create_dir_all(&shut).unwrap();
        let outside = root.join("outside.txt");
        std::fs::write(&outside, "kept as it was\n").unwrap();
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o644)).unwrap();
        for (name, folder_mode) in [("open.txt", 0o755), ("shut.txt", 0o555)] {
            let at = shut.join(name);
            std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::hard_link(&outside, &at).unwrap();
            std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(folder_mode)).unwrap();
            let written = super::write(&project, &at, b"written by the tool\n");
            std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o755)).unwrap();
            let after = std::fs::read_to_string(&outside).unwrap();
            assert_eq!(after, "kept as it was\n", "a write to {name} (folder {folder_mode:o}) went through its hard link to an outside file: {written:?}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_scoped_append_refuses_a_pipe_without_waiting() {
        crate::storage::atomic::regular_file_tests::check(b"", |path| super::append_unfollowed(path.parent().unwrap(), path, 0o600).map(drop).map_err(|error| error.to_string()));
    }

    #[test]
    fn write_paths_refuse_pipes_at_direct_confined_creates() {
        crate::storage::atomic::regular_file_tests::check(b"", |path| super::create(path.parent().unwrap(), path).map(drop).map_err(|why| why.to_string()));
    }

    #[test]
    fn write_paths_refuse_pipes_at_project_handoffs() {
        crate::storage::atomic::regular_file_tests::check(b"", |path| {
            let project = path.with_file_name("project");
            let handoff = project.join(".resolute/handoff.md");
            crate::storage::atomic::regular_file_tests::relocated(path, &handoff, || super::write(&project, &handoff, b"notes").map_err(|why| why.to_string()))
        });
    }


    use super::*;

    fn a_project(tag: &str) -> std::path::PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-beneath-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("out")).unwrap();
        dir.canonicalize().unwrap()
    }

    fn outside_of(project: &Path, tag: &str) -> std::path::PathBuf {
        let dir = project
            .parent()
            .unwrap()
            .join(format!("resolute-beneath-outside-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_replacement_drops_privilege_bits_and_keeps_ordinary_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let measured = std::time::Instant::now();
        if crate::sandbox::disk::free_bytes_near(&crate::storage::scratch::root()).unwrap() < 10_500_000_000 {
            crate::enforcement::stood_down("replacement privilege bits", Some("scratch needs at least 10.5 GB free; the operator must free space before measuring"), "cargo test --lib tools::beneath::placement_tests::a_replacement_drops_privilege_bits_and_keeps_ordinary_permissions -- --nocapture on a scratch filesystem with at least 10.5 GB free");
            return;
        }
        let project = a_project("privilege-mode");
        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let _scratch = Scratch(project.clone());
        let file = project.join("out/mode");
        for mode in [0o4750, 0o2750, 0o6750] {
            std::fs::write(&file, b"before").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o7777, mode, "the special-mode fixture did not take effect");
            write(&project, &file, b"after").unwrap();
            assert_eq!(std::fs::read(&file).unwrap(), b"after");
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o7777, 0o750, "Write retained privilege bits");
            assert_eq!(names_in(&project.join("out")), vec!["mode".to_string()]);
        }
        eprintln!("measured replacement contents, cleared setuid/setgid and retained ordinary modes in {:?}", measured.elapsed());
    }

    #[test]
    fn a_file_written_over_keeps_its_permissions_and_leaves_nothing_beside_it() {
        use std::os::unix::fs::PermissionsExt;
        let project = a_project("replace");
        let file = project.join("out/kept.txt");
        std::fs::write(&file, b"before").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
        write(&project, &file, b"after").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"after");
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o7777, 0o640);
        assert_eq!(names_in(&project.join("out")), vec!["kept.txt".to_string()], "the write left something beside the file");
        write(&project, &project.join("out/new.txt"), b"new").unwrap();
        assert_eq!(std::fs::read(project.join("out/new.txt")).unwrap(), b"new", "control: a new file was not written");
        let _ = std::fs::remove_dir_all(&project);
    }

    #[test]
    fn a_link_where_the_file_goes_is_still_refused_and_left_alone() {
        let project = a_project("leaflink");
        let elsewhere = outside_of(&project, "leaflink");
        std::fs::write(elsewhere.join("theirs.txt"), b"the operator's own file").unwrap();
        std::os::unix::fs::symlink(elsewhere.join("theirs.txt"), project.join("out/linked.txt")).unwrap();
        let refused = write(&project, &project.join("out/linked.txt"), b"over it").expect_err("a write went through a link");
        assert!(refused.to_string().contains("link"), "{refused}");
        assert_eq!(std::fs::read(elsewhere.join("theirs.txt")).unwrap(), b"the operator's own file");
        assert!(std::fs::symlink_metadata(project.join("out/linked.txt")).unwrap().file_type().is_symlink(), "the link was replaced");
        let _ = std::fs::remove_dir_all(&project);
        let _ = std::fs::remove_dir_all(&elsewhere);
    }

    #[test]
    fn a_confined_read_of_something_that_is_not_a_file_names_no_snapshot() {
        let project = a_project("notafile");
        std::fs::write(project.join("out/kept.txt"), b"kept").unwrap();
        let (control, _) = read_beneath_up_to(&project, &project.join("out/kept.txt"), 64).expect("the control failed: a regular file was refused");
        std::fs::create_dir_all(project.join("out/history.jsonl")).unwrap();
        let refused = read_beneath_up_to(&project, &project.join("out/history.jsonl"), 64).expect_err("a directory was read as a file");
        let _ = std::fs::remove_dir_all(&project);
        assert_eq!(control, b"kept");
        assert!(refused.to_string().contains("not a regular file"), "{refused}");
        assert!(!refused.to_string().contains("snapshot"), "a history or project read is refused as a snapshot member: {refused}");
    }

    #[test]
    fn a_writable_file_in_a_directory_that_is_not_is_still_written() {
        use std::os::unix::fs::PermissionsExt;
        let project = a_project("lockeddir");
        let locked = project.join("out/locked");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::write(locked.join("kept.txt"), b"before").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        let written = write(&project, &locked.join("kept.txt"), b"after");
        let now = std::fs::read(locked.join("kept.txt")).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_dir_all(&project);
        written.expect("a file the operator can write was refused because its directory is read-only");
        assert_eq!(now, b"after");
    }

    #[test]
    fn what_a_dead_writer_left_is_cleared_and_a_live_one_is_not() {
        let project = a_project("leftover");
        let out = project.join("out");
        let dead = format!("{A_WRITE_IN_PROGRESS}{}-1-0", u32::MAX - 7);
        let live = format!("{A_WRITE_IN_PROGRESS}{}-1-0", std::process::id());
        std::fs::write(out.join(&dead), b"half").unwrap();
        std::fs::write(out.join(&live), b"in flight").unwrap();
        write(&project, &out.join("kept.txt"), b"after").unwrap();
        let left = names_in(&out);
        let _ = std::fs::remove_dir_all(&project);
        assert!(!left.contains(&dead), "a dead writer's half-written file was left: {left:?}");
        assert!(left.contains(&live), "a live writer's file was removed: {left:?}");
    }

    #[test]
    fn parents_are_made_inside_the_project_and_not_through_a_link_out_of_it() {
        let project = a_project("parents");
        make_parents(&project, &project.join("deep/inside/file.txt"))
            .expect("the control failed: a directory inside the project was refused");
        assert!(
            project.join("deep/inside").is_dir(),
            "the control made nothing, so the refusal below proves nothing"
        );

        let elsewhere = outside_of(&project, "parents");
        std::os::unix::fs::symlink(&elsewhere, project.join("linked")).unwrap();
        let refused = make_parents(&project, &project.join("linked/made/file.txt"))
            .expect_err("a directory was created through a link out of the project");
        assert!(refused.to_string().contains("link"), "{refused}");
        assert!(
            !elsewhere.join("made").exists(),
            "the directory was created outside the project before the refusal"
        );

        let _ = std::fs::remove_dir_all(&project);
        let _ = std::fs::remove_dir_all(&elsewhere);
    }

    #[test]
    fn a_produced_file_is_placed_inside_the_project_and_not_through_a_link_out_of_it() {
        let project = a_project("rename");
        std::fs::write(project.join("out/produced.pdf"), b"converted").unwrap();
        rename_into(
            &project,
            &project.join("out/produced.pdf"),
            &project.join("out/final.pdf"),
        )
        .expect("the control failed: a move inside the project was refused");
        assert_eq!(
            std::fs::read(project.join("out/final.pdf")).unwrap(),
            b"converted",
            "the control moved nothing"
        );

        let elsewhere = outside_of(&project, "rename");
        std::fs::write(elsewhere.join("final.pdf"), b"the operator's own file").unwrap();
        std::os::unix::fs::symlink(&elsewhere, project.join("linked")).unwrap();
        let refused = rename_into(
            &project,
            &project.join("out/final.pdf"),
            &project.join("linked/final.pdf"),
        )
        .expect_err("a converted file was moved through a link out of the project");
        assert!(refused.to_string().contains("link"), "{refused}");
        assert_eq!(
            std::fs::read(elsewhere.join("final.pdf")).unwrap(),
            b"the operator's own file",
            "the file outside the project was overwritten by the conversion"
        );

        let _ = std::fs::remove_dir_all(&project);
        let _ = std::fs::remove_dir_all(&elsewhere);
    }

    #[test]
    fn a_file_read_beneath_a_limit_is_refused_before_it_is_held_whole() {
        let root = crate::storage::scratch::root().join(format!("beneath-bound-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("member.bin");
        std::fs::write(&path, b"control").unwrap();
        let small = read_beneath_within(&root, &path, 1024 * 1024);
        std::fs::File::create(&path).unwrap().set_len(1024 * 1024 + 1).unwrap();
        let large = read_beneath_within(&root, &path, 1024 * 1024);
        let exact = { std::fs::File::create(&path).unwrap().set_len(1024 * 1024).unwrap(); read_beneath_within(&root, &path, 1024 * 1024) };
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(small.unwrap(), b"control");
        assert!(large.as_ref().is_err_and(|why| why.kind() == io::ErrorKind::FileTooLarge), "a file over the limit was read whole: {:?}", large.map(|bytes| bytes.len()));
        assert_eq!(exact.map(|bytes| bytes.len()).ok(), Some(1024 * 1024), "a file exactly at the limit was refused");
    }
}

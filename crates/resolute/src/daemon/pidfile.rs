use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct PidFile {
    path: PathBuf,
    identity: (u64, u64),
}

pub fn refusal(path: &Path, key: &str) -> std::io::Error {
    use std::os::unix::fs::FileTypeExt;
    let kind = std::fs::symlink_metadata(path).map(|meta| {
        let kind = meta.file_type();
        if kind.is_symlink() { "a symbolic link" } else if kind.is_socket() { "a socket" }
        else if kind.is_dir() { "a directory" } else if kind.is_file() { "a regular file" } else { "a special file" }
    }).unwrap_or("an unreadable path");
    std::io::Error::other(format!(
        "`{key}` names {} which holds {kind}, not an owned Resolute runtime file. Refusing to replace it. Change `{key}` to an unused path, or move the existing file after verifying it is no longer needed.",
        path.display()
    ))
}

pub fn identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::symlink_metadata(path).ok()?;
    Some((metadata.dev(), metadata.ino()))
}

pub fn check_path(path: &Path, key: &str) -> std::io::Result<()> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(why) => return Err(std::io::Error::other(format!("`{key}` at {} cannot be checked: {why}. Change `{key}` or correct the path permissions.", path.display()))),
    };
    if key == "daemon.socket_path" {
        use std::os::unix::fs::FileTypeExt;
        if metadata.file_type().is_socket() {
            return Ok(());
        }
        return Err(refusal(path, key));
    }
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(refusal(path, key));
    }
    let file = open_existing(path)?;
    if owned(&file, key) { Ok(()) } else { Err(refusal(path, key)) }
}

fn open_existing(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)
}

pub fn owned(file: &std::fs::File, key: &str) -> bool {
    use std::os::fd::AsRawFd;
    let mut marker = [0u8; 64];
    // SAFETY: the descriptor is borrowed from a live file and the buffer has the supplied length.
    let length = unsafe { libc::fgetxattr(file.as_raw_fd(), c"user.resolute.runtime".as_ptr(), marker.as_mut_ptr().cast(), marker.len()) };
    if length == key.len() as isize && &marker[..key.len()] == key.as_bytes() {
        return true;
    }
    if key == "daemon.pid_path" {
        use std::os::unix::fs::FileExt;
        let mut bytes = [0u8; 32];
        let Ok(size) = file.read_at(&mut bytes, 0) else { return false; };
        if size == bytes.len() { return false; }
        let Ok(text) = std::str::from_utf8(&bytes[..size]) else { return false; };
        let text = text.strip_suffix('\n').unwrap_or(text);
        return !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) && text.parse::<u32>().is_ok();
    }
    looks_like_a_log(file, key)
}

fn looks_like_a_log(file: &std::fs::File, key: &str) -> bool {
    use std::os::unix::fs::{FileExt, MetadataExt};
    if key != "daemon.log_path" { return false; }
    let Ok(metadata) = file.metadata() else { return false; };
    if !metadata.is_file() || metadata.mode() & 0o022 != 0 {
        return false;
    }
    let mut offset = 0;
    let mut pending = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let Ok(count) = file.read_at(&mut buffer, offset) else { return false; };
        if count == 0 { return pending.is_empty(); }
        offset += count as u64;
        for byte in &buffer[..count] {
            if *byte != b'\n' {
                pending.push(*byte);
                continue;
            }
            let Ok(line) = std::str::from_utf8(&pending) else { return false; };
            let Some((stamp, message)) = line.strip_prefix('[').and_then(|line| line.split_once("] [")) else { return false; };
            let Some((seconds, millis)) = stamp.split_once('.') else { return false; };
            if seconds.len() < 9 || !seconds.bytes().all(|b| b.is_ascii_digit()) || millis.len() != 3 || !millis.bytes().all(|b| b.is_ascii_digit()) {
                return false;
            }
            let Some((level, _)) = message.split_once("] ") else { return false; };
            if !["trace", "debug", "info", "warn", "error"].contains(&level) { return false; }
            pending.clear();
        }
    }
}

pub fn mark(file: &std::fs::File, key: &str) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: the descriptor is borrowed from a live file and the string has the supplied length.
    let result = unsafe { libc::fsetxattr(file.as_raw_fd(), c"user.resolute.runtime".as_ptr(), key.as_ptr().cast(), key.len(), 0) };
    let _ = result;
    Ok(())
}

#[derive(Debug)]
pub enum PidFileError {
    AlreadyRunning {
        pid: u32,
        path: PathBuf,
    },
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl std::fmt::Display for PidFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PidFileError::AlreadyRunning { pid, path } => write!(
                f,
                "A Resolute daemon is already running (pid {pid}, {}). \
                 Resolute runs one daemon per user.",
                path.display()
            ),
            PidFileError::Io { path, source } => {
                write!(
                    f,
                    "Cannot write the PID file at {}: {source}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for PidFileError {}

impl PidFile {
    pub fn acquire(path: &Path) -> Result<Self, PidFileError> {
        check_path(path, "daemon.pid_path").map_err(|source| PidFileError::Io { path: path.to_path_buf(), source })?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| PidFileError::Io {
                path: path.to_path_buf(),
                source: e,
            })?;
        }

        if let Some(pid) = read_live_pid(path) {
            return Err(PidFileError::AlreadyRunning {
                pid,
                path: path.to_path_buf(),
            });
        }

        write_owner_only(path, std::process::id().to_string().as_bytes()).map_err(|e| {
            PidFileError::Io {
                path: path.to_path_buf(),
                source: e,
            }
        })?;

        Ok(PidFile {
            path: path.to_path_buf(),
            identity: identity(path).expect("the acquired PID file exists"),
        })
    }
}

fn write_owner_only(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(test)]
    { use std::io::Write; write_owner_only_checked(path, bytes, &|file, bytes| file.write_all(bytes)) }
    #[cfg(not(test))]
    { write_owner_only_checked(path, bytes) }
}

fn write_owner_only_checked(path: &Path, bytes: &[u8], #[cfg(test)] write: &dyn Fn(&mut std::fs::File, &[u8]) -> std::io::Result<()>) -> std::io::Result<()> {
    #[cfg(not(test))]
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let fresh = !path.exists();
    let mut file = std::fs::OpenOptions::new()
        .create_new(fresh)
        .write(true)
        .read(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata()?;
    let opened = (metadata.dev(), metadata.ino());
    let written = (|| {
        if fresh {
            mark(&file, "daemon.pid_path")?;
        } else if !owned(&file, "daemon.pid_path") {
            return Err(refusal(path, "daemon.pid_path"));
        }
        file.set_len(0)?;
        #[cfg(test)]
        write(&mut file, bytes)?;
        #[cfg(not(test))]
        file.write_all(bytes)?;
        file.sync_data()
    })();
    if fresh
        && let Err(why) = &written
        && identity(path) == Some(opened)
        && let Err(cleanup) = std::fs::remove_file(path)
        && cleanup.kind() != std::io::ErrorKind::NotFound
    {
        return Err(std::io::Error::new(why.kind(), format!("The PID write failed ({why}), and its newly created file at {} could not be removed ({cleanup}). Move that file after checking that no daemon uses it, then run `resolute daemon start` again.", path.display())));
    }
    written
}

impl Drop for PidFile {
    fn drop(&mut self) {
        if identity(&self.path) == Some(self.identity) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[derive(Debug)]
pub struct StartLock {
    _held: std::fs::File,
}

pub fn start_lock_path(pid: &Path) -> PathBuf {
    pid.with_extension("lock")
}

pub fn holds_more_than_its_start_lock(root: &Path, start_lock: &Path) -> bool {
    std::fs::read_dir(root).is_ok_and(|entries| entries.flatten().any(|entry| entry.path() != start_lock))
}

impl StartLock {
    pub fn claim_the_start(pid: &Path) -> Result<StartLock, String> {
        if let Some(held) = StartLock::try_claim_the_start(pid)? {
            return Ok(held);
        }
        let who = match daemon_at(pid) {
            Daemon::Live(held) => format!(" (pid {held})"),
            _ => String::new(),
        };
        Err(format!(
            "A Resolute daemon for this data directory is already running or starting{who}, and \
             Resolute runs one daemon per user. Nothing was started. `resolute daemon status` \
             says how it is."
        ))
    }

    pub fn try_claim_the_start(pid: &Path) -> Result<Option<StartLock>, String> {
        use std::os::unix::fs::OpenOptionsExt;
        use std::os::unix::io::AsRawFd;
        let path = start_lock_path(pid);
        let file = crate::storage::atomic::open_regular_for_write(
            std::fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600),
            libc::O_NOFOLLOW,
            &path,
        )
            .map_err(|err| format!("the start lock at {} could not be opened ({err}), so nothing was started", path.display()))?;
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(Some(StartLock { _held: file }));
        }
        Ok(None)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Daemon {
    Live(u32),
    NotRunning,
    CannotTell(String),
}

pub fn daemon_at(path: &Path) -> Daemon {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Daemon::NotRunning,
        Err(err) => return Daemon::CannotTell(format!("{} could not be read ({err})", path.display())),
    };
    if text.trim().is_empty() {
        return Daemon::NotRunning;
    }
    let Ok(pid) = text.trim().parse::<u32>() else {
        return Daemon::CannotTell(format!("{} does not hold a process id", path.display()));
    };
    if is_alive(pid) {
        return Daemon::Live(pid);
    }
    match std::fs::metadata(format!("/proc/{pid}")) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Daemon::NotRunning,
        Ok(_) if std::fs::read(format!("/proc/{pid}/cmdline")).is_ok() => Daemon::NotRunning,
        Ok(_) => Daemon::CannotTell(format!(
            "process {pid}, named in {}, is there and this account cannot read what it is",
            path.display()
        )),
        Err(err) => Daemon::CannotTell(format!("process {pid} could not be examined ({err})")),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Signaled {
    Sent,
    Gone,
    NotThisHomesDaemon,
}

pub fn not_this_homes_daemon(pid: u32, pid_file: &Path) -> String {
    format!(
        "Process {pid}, named in {}, does not hold this data directory's start lock {}, so it is not this data \
         directory's daemon and it was not signaled. The pidfile is stale: the operator checks `resolute daemon status`, \
         removes {} once no daemon of this data directory runs, and starts the daemon again.",
        pid_file.display(),
        start_lock_path(pid_file).display(),
        pid_file.display()
    )
}

fn holds_the_start_lock(pid: u32, start_lock: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(lock) = std::fs::metadata(start_lock) else { return false };
    let Ok(open) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { return false };
    open.flatten().any(|fd| {
        std::fs::metadata(fd.path()).is_ok_and(|held| held.dev() == lock.dev() && held.ino() == lock.ino())
            && crate::security::outbound::read_text_within(&Path::new(&format!("/proc/{pid}/fdinfo")).join(fd.file_name()), crate::config::load::CONFIG_FILE_MOST)
                .is_ok_and(|info| info.lines().any(|line| line.starts_with("lock:") && line.split_whitespace().any(|field| field == "FLOCK")))
    })
}

pub fn signal_the_daemon(pid_file: &Path, pid: u32, signal: libc::c_int) -> std::io::Result<Signaled> {
    use std::os::fd::{AsRawFd, FromRawFd};
    let start_lock = start_lock_path(pid_file);
    // SAFETY: pidfd_open takes a numeric PID and flags, with no pointers.
    let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0) };
    if raw < 0 {
        let why = std::io::Error::last_os_error();
        return match why.raw_os_error() {
            Some(libc::ESRCH) => Ok(Signaled::Gone),
            Some(libc::ENOSYS) if !holds_the_start_lock(pid, &start_lock) => Ok(Signaled::NotThisHomesDaemon),
            // SAFETY: on a kernel without pidfds the numeric PID was checked against this data directory's start lock just above.
            Some(libc::ENOSYS) => match unsafe { libc::kill(pid as libc::pid_t, signal) } {
                0 => Ok(Signaled::Sent),
                _ => Err(std::io::Error::last_os_error()),
            },
            _ => Err(why),
        };
    }
    // SAFETY: a successful pidfd_open returned a new descriptor owned here.
    let handle = unsafe { std::os::fd::OwnedFd::from_raw_fd(raw as i32) };
    if !holds_the_start_lock(pid, &start_lock) {
        return Ok(Signaled::NotThisHomesDaemon);
    }
    // SAFETY: the descriptor binds the process checked above; null siginfo uses the supplied signal.
    match unsafe { libc::syscall(libc::SYS_pidfd_send_signal, handle.as_raw_fd(), signal, std::ptr::null::<libc::siginfo_t>(), 0) } {
        0 => Ok(Signaled::Sent),
        _ => {
            let why = std::io::Error::last_os_error();
            match why.raw_os_error() {
                Some(libc::ESRCH) => Ok(Signaled::Gone),
                _ => Err(why),
            }
        }
    }
}

pub fn process_is_running(pid: u32) -> bool {
    is_alive(pid)
}

pub fn read_live_pid(path: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(path).ok()?;
    let pid: u32 = text.trim().parse().ok()?;
    is_alive(pid).then_some(pid)
}

fn is_alive(pid: u32) -> bool {
    if pid == std::process::id() {
        return true;
    }
    let running = std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| {
            stat.rsplit_once(") ")
                .and_then(|(_, rest)| rest.chars().next())
        })
        .is_some_and(|state| !matches!(state, 'Z' | 'X'));
    let a_daemon_binary = std::fs::read(format!("/proc/{pid}/cmdline"))
        .ok()
        .and_then(|cmdline| {
            let argv0 = cmdline.split(|byte| *byte == 0).next()?;
            let name = Path::new(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(argv0))
                .file_name()?
                .to_string_lossy()
                .into_owned();
            Some(name.starts_with("resolute"))
        })
        .unwrap_or(false);
    running && a_daemon_binary
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_stale_pidfile_naming_another_resolute_process_is_not_signaled() {
        let dir = crate::storage::scratch::root().join(format!("stale-pidfile-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("resolute.pid");
        let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(super::start_lock_path(&pid_file)).unwrap();
        let resolute_named = |program: &str| {
            use std::os::unix::process::CommandExt;
            let mut command = std::process::Command::new("python3");
            command.arg0("resolute-sleeper").args(["-c", program]);
            command
        };
        let mut stranger = resolute_named("import time; time.sleep(30)").spawn().unwrap();
        let mut holder = resolute_named("import fcntl, time; fcntl.flock(0, fcntl.LOCK_EX); time.sleep(30)").stdin(std::process::Stdio::from(lock)).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(stranger.try_wait().unwrap().is_none() && holder.try_wait().unwrap().is_none(), "the control failed: the Resolute-named processes did not stay running");
        std::fs::write(&pid_file, format!("{}\n", stranger.id())).unwrap();
        let taken_by_its_name = super::daemon_at(&pid_file);
        let to_the_stranger = super::signal_the_daemon(&pid_file, stranger.id(), libc::SIGTERM).map_err(|why| why.to_string());
        std::thread::sleep(std::time::Duration::from_millis(200));
        let stranger_alive = stranger.try_wait().unwrap().is_none();
        let to_the_holder = super::signal_the_daemon(&pid_file, holder.id(), libc::SIGTERM).map_err(|why| why.to_string());
        let holder_ended = holder.wait().unwrap();
        let _ = stranger.kill();
        let _ = stranger.wait();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(taken_by_its_name, super::Daemon::Live(stranger.id()), "the control failed: the stale pidfile's process was not taken for a live daemon by its name");
        assert_eq!(to_the_holder, Ok(super::Signaled::Sent), "the control failed: the process holding the start lock was not signaled");
        assert!(!holder_ended.success(), "the control failed: the signaled holder did not end by the signal");
        assert_eq!(to_the_stranger, Ok(super::Signaled::NotThisHomesDaemon), "a Resolute-named process that does not hold the start lock was signaled as the daemon");
        assert!(stranger_alive, "the stranger named in a stale pidfile was ended");
    }

    #[test]
    fn write_paths_refuse_pipes_at_the_start_lock() {
        crate::storage::atomic::regular_file_tests::check(b"", |path| {
            let pid = path.with_file_name("daemon.pid");
            let lock = super::start_lock_path(&pid);
            crate::storage::atomic::regular_file_tests::relocated(path, &lock, || super::StartLock::try_claim_the_start(&pid).map(|_| ()))
        });
    }


    #[test]
    fn only_the_process_holding_the_start_lock_is_taken_for_the_daemon() {
        let dir = crate::storage::scratch::root().join(format!("start-lock-holder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pid = dir.join("daemon.pid");
        let held = super::StartLock::claim_the_start(&pid).expect("this process takes the start lock");
        let lock = super::start_lock_path(&pid);
        let mut opener = std::process::Command::new("/bin/sh").arg("-c").arg("exec 3<\"$0\"; echo open; exec sleep 5").arg(&lock).stdout(std::process::Stdio::piped()).spawn().unwrap();
        let mut said = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(opener.stdout.take().unwrap()), &mut said).unwrap();
        let opened_only = super::holds_the_start_lock(opener.id(), &lock);
        let holder = super::holds_the_start_lock(std::process::id(), &lock);
        let _ = opener.kill();
        let _ = opener.wait();
        drop(held);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(said.trim(), "open", "the control failed: the second process never opened the lock file");
        assert!(holder, "the control failed: the process holding the start lock was not taken for the daemon");
        assert!(!opened_only, "a process that only has the start-lock file open was taken for this home's daemon, so a reused pid could be signaled");
    }

    #[test]
    fn only_one_start_holds_the_start_lock_until_it_lets_go() {
        let dir = crate::storage::scratch::root().join(format!("start-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pid = dir.join("daemon.pid");
        let first = super::StartLock::claim_the_start(&pid).expect("the first start takes the lock");
        let second = super::StartLock::claim_the_start(&pid);
        drop(first);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let third = loop {
            let claimed = super::StartLock::claim_the_start(&pid);
            if claimed.is_ok() || std::time::Instant::now() >= until {
                break claimed;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        let _ = std::fs::remove_dir_all(&dir);
        let said = second.expect_err("a second start took the lock the first one held");
        assert!(said.contains("already running or starting") && said.contains("Nothing was started"), "{said}");
        assert!(third.is_ok(), "the lock was not let go when the start that held it ended");
    }

    #[test]
    fn a_pidfile_that_cannot_be_read_is_not_reported_as_a_daemon_that_is_down() {
        let dir = crate::storage::scratch::root().join(format!("pidfile-state-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("daemon.pid");
        let absent = daemon_at(&path);
        std::fs::write(&path, "not a number").unwrap();
        let garbled = daemon_at(&path);
        std::fs::write(&path, std::process::id().to_string()).unwrap();
        let live = daemon_at(&path);
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir_all(&path).unwrap();
        let a_directory = daemon_at(&path);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(absent, Daemon::NotRunning);
        assert!(matches!(garbled, Daemon::CannotTell(_)), "{garbled:?}");
        assert_eq!(live, Daemon::Live(std::process::id()));
        assert!(matches!(a_directory, Daemon::CannotTell(_)), "{a_directory:?}");
    }

    use super::*;

    fn temp(name: &str) -> PathBuf {
        crate::storage::scratch::root().join(format!("resolute-pid-{}-{name}", std::process::id()))
    }

    #[test]
    fn a_failed_new_pid_write_does_not_leave_an_unmarked_file_blocking_startup() {
        use std::os::fd::AsRawFd;
        let path = temp("failed-new-write");
        let _ = std::fs::remove_file(&path);
        let failed = write_owner_only_checked(&path, b"123", &|file, _| {
            // SAFETY: the descriptor is borrowed from a live file and the name is a static NUL-terminated string.
            let _ = unsafe { libc::fremovexattr(file.as_raw_fd(), c"user.resolute.runtime".as_ptr()) };
            assert!(!owned(file, "daemon.pid_path"), "the control failed: the empty file still has a runtime mark");
            Err(std::io::Error::other("injected PID write failure"))
        });
        let retry = PidFile::acquire(&path);
        let started = retry.is_ok();
        drop(retry);
        let _ = std::fs::remove_file(&path);
        assert!(failed.is_err(), "the control failed: no write failure was injected");
        assert!(started, "a failed fresh PID write left an unmarked empty file that every later start refuses");
    }

    #[test]
    fn writes_and_removes_on_drop() {
        let path = temp("lifecycle");
        let _ = std::fs::remove_file(&path);

        {
            let _guard = PidFile::acquire(&path).unwrap();
            let body = std::fs::read_to_string(&path).unwrap();
            assert_eq!(body.trim(), std::process::id().to_string());
        }
        assert!(!path.exists(), "the PID file must not outlive the daemon");
    }

    #[test]
    fn a_pid_that_is_some_other_program_or_a_zombie_is_not_a_live_daemon() {
        assert!(is_alive(std::process::id()), "this resolute test binary reads as dead");
        let mut other = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let recycled = other.id();
        assert!(!is_alive(recycled), "a running `sleep` was taken for a daemon");
        let mut zombie = std::process::Command::new("true").spawn().unwrap();
        let zombie_pid = zombie.id();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::fs::read_to_string(format!("/proc/{zombie_pid}/stat"))
            .is_ok_and(|stat| !stat.contains(") Z"))
            && std::time::Instant::now() < until
        {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!is_alive(zombie_pid), "a zombie was taken for a live daemon");
        let _ = other.kill();
        let _ = other.wait();
        let _ = zombie.wait();
    }

    #[test]
    fn a_stale_file_is_taken_over() {
        let path = temp("stale");
        std::fs::write(&path, "0").unwrap();
        mark(&std::fs::File::open(&path).unwrap(), "daemon.pid_path").unwrap();

        let guard = PidFile::acquire(&path);
        assert!(guard.is_ok(), "a stale PID file must not block startup");
        drop(guard);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_live_daemon_blocks_a_second_one() {
        let path = temp("live");
        let running = std::process::id();
        std::fs::write(&path, running.to_string()).unwrap();
        mark(&std::fs::File::open(&path).unwrap(), "daemon.pid_path").unwrap();

        match PidFile::acquire(&path) {
            Err(PidFileError::AlreadyRunning { pid, .. }) => assert_eq!(pid, running),
            other => panic!("expected AlreadyRunning, got {other:?}"),
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn an_operator_file_is_not_treated_as_stale() {
        let path = temp("garbage");
        std::fs::write(&path, "not a pid").unwrap();
        assert!(PidFile::acquire(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not a pid");
        let _ = std::fs::remove_file(&path);
    }
}

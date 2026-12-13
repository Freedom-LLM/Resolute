use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

pub const DOOR_PORT: u16 = 18118;

const HANDOFF_TIMEOUT_SECS: i64 = 5;

#[repr(C)]
struct IfReq {
    name: [libc::c_char; libc::IF_NAMESIZE],
    flags: libc::c_short,
    _pad: [u8; 22],
}

const SIOCGIFFLAGS: libc::Ioctl = 0x8913;
const SIOCSIFFLAGS: libc::Ioctl = 0x8914;

pub fn network_isolation_available() -> bool {
    probe().unwrap_or(false)
}

fn probe() -> io::Result<bool> {
    // SAFETY: getuid and getgid cannot fail.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };

    // SAFETY: the child performs a handful of syscalls and `_exit`s. It never
    // returns into Rust, allocates, or runs a destructor.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(io::Error::last_os_error());
    }
    if pid == 0 {
        // SAFETY: post-fork child; every call below is a raw syscall.
        unsafe {
            match enter_namespace(uid, gid) {
                Ok(()) => {}
                Err(step) => libc::_exit(step),
            }
            match bind_door_listener(DOOR_PORT) {
                Ok(fd) => {
                    libc::close(fd);
                    libc::_exit(0)
                }
                Err(step) => libc::_exit(step),
            }
        }
    }
    let mut status = 0;
    loop {
        // SAFETY: `pid` is our child and `status` is a valid, writable pointer.
        if unsafe { libc::waitpid(pid, &mut status, 0) } >= 0 { break; }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted { return Err(error); }
    }
    Ok(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0)
}

unsafe fn enter_namespace(uid: libc::uid_t, gid: libc::gid_t) -> Result<(), libc::c_int> {
    unsafe {
        if libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET) != 0 {
            return Err(1);
        }
        if !super::spawn::write_file(SETGROUPS.as_ptr() as *const libc::c_char, b"deny\n") {
            return Err(2);
        }
        let mut buffer = [0u8; 32];
        let line = super::spawn::write_uid_line(&mut buffer, uid);
        if !super::spawn::write_file(UID_MAP.as_ptr() as *const libc::c_char, line) {
            return Err(3);
        }
        let mut buffer = [0u8; 32];
        let line = super::spawn::write_uid_line(&mut buffer, gid);
        if !super::spawn::write_file(GID_MAP.as_ptr() as *const libc::c_char, line) {
            return Err(4);
        }
        if !bring_loopback_up() {
            return Err(5);
        }
        if super::spawn::drop_capabilities().is_err() {
            return Err(6);
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NamespaceOutcome {
    NotAttempted,
    Ready,
    Unavailable,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamespaceObservation {
    pub process_id: u32,
    pub outcome: NamespaceOutcome,
}

fn last_outcome() -> &'static std::sync::Mutex<Option<NamespaceObservation>> {
    static LAST: std::sync::OnceLock<std::sync::Mutex<Option<NamespaceObservation>>> = std::sync::OnceLock::new();
    LAST.get_or_init(Default::default)
}

pub fn last_namespace_outcome() -> NamespaceObservation {
    last_outcome().lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        .filter(|seen| seen.process_id == std::process::id()).cloned()
        .unwrap_or(NamespaceObservation { process_id: std::process::id(), outcome: NamespaceOutcome::NotAttempted })
}

fn publish_outcome(outcome: NamespaceOutcome) {
    session::OUTCOME.with(|held| *held.borrow_mut() = outcome.clone());
    *last_outcome().lock().unwrap_or_else(|e| e.into_inner()) = Some(NamespaceObservation {
        process_id: std::process::id(), outcome,
    });
}

fn start_with<H>(probe: impl FnOnce() -> io::Result<bool>, create: impl FnOnce() -> io::Result<H>) -> io::Result<Option<H>> {
    let result = probe().and_then(|available| if available { create().map(Some) } else { Ok(None) });
    publish_outcome(match &result {
        Ok(Some(_)) => NamespaceOutcome::Ready,
        Ok(None) => NamespaceOutcome::Unavailable,
        Err(error) => NamespaceOutcome::Failed(error.to_string()),
    });
    result
}

pub struct Holder {
    pid: libc::pid_t,
    user_ns: OwnedFd,
    net_ns: OwnedFd,
    _keepalive: OwnedFd,
}

impl Holder {
    pub fn start() -> io::Result<Option<Holder>> {
        start_with(probe, Self::create)
    }

    fn create() -> io::Result<Holder> {
        // SAFETY: getuid and getgid cannot fail.
        let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };

        let (ready_r, ready_w) = holder_pipe()?;
        let (keep_r, keep_w) = holder_pipe()?;
        // SAFETY: sysconf is called before the fork and reads a process limit.
        let open_max = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) }.clamp(1024, 1 << 20) as libc::c_int;

        // SAFETY: the child performs a handful of raw syscalls and `_exit`s. It
        // never returns into Rust and never allocates — a `malloc` after a fork
        // in a multithreaded process can deadlock on a lock another thread held
        // at the moment of the fork.
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return Err(io::Error::last_os_error());
        }
        if pid == 0 {
            // SAFETY: post-fork child; async-signal-safe calls only.
            unsafe {
                libc::close(ready_r.as_raw_fd());
                libc::close(keep_w.as_raw_fd());
                let keep = keep_r.as_raw_fd();
                let ready = ready_w.as_raw_fd();
                let (low, high) = (keep.min(ready), keep.max(ready));
                let ranged = [(0, low - 1), (low + 1, high - 1), (high + 1, libc::c_int::MAX)]
                    .iter()
                    .all(|&(first, last)| {
                        first > last
                            || libc::syscall(
                                libc::SYS_close_range,
                                first as libc::c_uint,
                                last as libc::c_uint,
                                0 as libc::c_uint,
                            ) == 0
                    });
                if !ranged {
                    let mut fd = 0;
                    while fd < open_max {
                        if fd != keep && fd != ready {
                            libc::close(fd);
                        }
                        fd += 1;
                    }
                }
                let null = libc::open(DEV_NULL.as_ptr() as *const libc::c_char, libc::O_RDWR);
                if null >= 0 {
                    libc::dup2(null, 0);
                    libc::dup2(null, 1);
                    libc::dup2(null, 2);
                    if null > 2 {
                        libc::close(null);
                    }
                }
                let step = match create_namespaces(uid, gid) {
                    Ok(()) => HOLDER_READY,
                    Err(step) => step,
                };
                let byte = [step as u8];
                libc::write(ready_w.as_raw_fd(), byte.as_ptr() as *const libc::c_void, 1);
                if step != HOLDER_READY {
                    libc::_exit(1);
                }
                let mut sink = [0u8; 1];
                loop {
                    let got = libc::read(
                        keep_r.as_raw_fd(),
                        sink.as_mut_ptr() as *mut libc::c_void,
                        1,
                    );
                    if got <= 0 && !(got < 0 && *libc::__errno_location() == libc::EINTR) {
                        break;
                    }
                }
                libc::_exit(0);
            }
        }

        drop(ready_w);
        drop(keep_r);
        let mut step = [0u8; 1];
        // SAFETY: a valid descriptor and a one-byte buffer.
        let got = unsafe {
            libc::read(
                ready_r.as_raw_fd(),
                step.as_mut_ptr() as *mut libc::c_void,
                1,
            )
        };
        if let Err(error) = holder_ready(got, step[0]) {
            // SAFETY: our own child, and a null status pointer is allowed.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
                libc::waitpid(pid, std::ptr::null_mut(), 0);
            }
            return Err(error);
        }

        let namespaces = (|| -> io::Result<_> { Ok((open_ns(pid, b"user\0")?, open_ns(pid, b"net\0")?)) })();
        let (user_ns, net_ns) = match namespaces {
            Ok(fds) => fds,
            Err(error) => {
                // SAFETY: pid is our own child; a null status pointer is allowed.
                unsafe { libc::kill(pid, libc::SIGKILL); libc::waitpid(pid, std::ptr::null_mut(), 0); }
                return Err(error);
            }
        };
        Ok(Holder {
            pid,
            user_ns,
            net_ns,
            _keepalive: keep_w,
        })
    }

    pub fn namespaces(&self) -> (RawFd, RawFd) {
        (self.user_ns.as_raw_fd(), self.net_ns.as_raw_fd())
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        // SAFETY: our own child. `_keepalive` closes with the struct.
        unsafe {
            libc::kill(self.pid, libc::SIGKILL);
            libc::waitpid(self.pid, std::ptr::null_mut(), 0);
        }
    }
}

fn holder_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [-1; 2];
    // SAFETY: fds is a writable two-element array.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 { return Err(io::Error::last_os_error()); }
    // SAFETY: both descriptors were freshly allocated and are not otherwise owned.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

fn holder_ready(got: isize, step: u8) -> io::Result<()> {
    if got == 1 && step == HOLDER_READY as u8 { return Ok(()); }
    let reason = if got == 1 { namespace_step(step as libc::c_int).to_string() }
        else { "namespace holder did not return its ready byte".to_string() };
    Err(io::Error::other(format!("Cannot create the session network namespace: {reason}. Tool launch refused. The operator should run `resolute doctor`, then `resolute setup` to repair namespace support. The manual explains namespace setup under \"Enabling unprivileged user namespaces\".")))
}

const HOLDER_READY: libc::c_int = 0x7F;

unsafe fn create_namespaces(uid: libc::uid_t, gid: libc::gid_t) -> Result<(), libc::c_int> {
    unsafe {
        if libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET) != 0 {
            return Err(1);
        }
        if !super::spawn::write_file(SETGROUPS.as_ptr() as *const libc::c_char, b"deny\n") {
            return Err(2);
        }
        let mut buffer = [0u8; 32];
        let line = super::spawn::write_uid_line(&mut buffer, uid);
        if !super::spawn::write_file(UID_MAP.as_ptr() as *const libc::c_char, line) {
            return Err(3);
        }
        let mut buffer = [0u8; 32];
        let line = super::spawn::write_uid_line(&mut buffer, gid);
        if !super::spawn::write_file(GID_MAP.as_ptr() as *const libc::c_char, line) {
            return Err(4);
        }
        if !bring_loopback_up() {
            return Err(5);
        }
    }
    Ok(())
}

fn open_ns(pid: libc::pid_t, which: &[u8]) -> io::Result<OwnedFd> {
    let mut path = [0u8; 64];
    let prefix = b"/proc/";
    path[..prefix.len()].copy_from_slice(prefix);
    let mut at = prefix.len();
    let mut digits = [0u8; 16];
    let mut n = pid as u64;
    let mut count = 0;
    if n == 0 {
        digits[0] = b'0';
        count = 1;
    }
    while n > 0 {
        digits[count] = b'0' + (n % 10) as u8;
        n /= 10;
        count += 1;
    }
    for i in 0..count {
        path[at] = digits[count - 1 - i];
        at += 1;
    }
    let middle = b"/ns/";
    path[at..at + middle.len()].copy_from_slice(middle);
    at += middle.len();
    path[at..at + which.len()].copy_from_slice(which);

    // SAFETY: `path` is NUL-terminated by `which`'s own trailing zero.
    let fd = unsafe {
        libc::open(
            path.as_ptr() as *const libc::c_char,
            libc::O_RDONLY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a fresh descriptor owned by nothing else.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

pub struct DoorPort {
    namespace: libc::pid_t,
    port: u16,
}

impl DoorPort {
    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for DoorPort {
    fn drop(&mut self) {
        if let Ok(mut set) = reserved_ports().lock() {
            set.remove(&(self.namespace, self.port));
        }
    }
}

fn reserved_ports() -> &'static std::sync::Mutex<std::collections::BTreeSet<(libc::pid_t, u16)>> {
    static PORTS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::BTreeSet<(libc::pid_t, u16)>>,
    > = std::sync::OnceLock::new();
    PORTS.get_or_init(Default::default)
}

pub fn reserve_door_port(namespace: libc::pid_t) -> Option<DoorPort> {
    let mut set = reserved_ports().lock().ok()?;
    let mut next = next_door_port().lock().ok()?;
    for _ in 0..DOOR_PORT_RANGE {
        let port = DOOR_PORT + (*next % DOOR_PORT_RANGE);
        *next = next.wrapping_add(1);
        if set.insert((namespace, port)) {
            return Some(DoorPort { namespace, port });
        }
    }
    None
}

fn next_door_port() -> &'static std::sync::Mutex<u16> {
    static NEXT: std::sync::OnceLock<std::sync::Mutex<u16>> = std::sync::OnceLock::new();
    NEXT.get_or_init(Default::default)
}

pub fn session_namespace_id() -> libc::pid_t {
    session::HOLDER.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|holder| holder.pid)
            .unwrap_or(0)
    })
}

const DOOR_PORT_RANGE: u16 = 100;

mod session {
    use std::cell::RefCell;
    thread_local! {
        pub static HOLDER: RefCell<Option<std::sync::Arc<super::Holder>>> = const { RefCell::new(None) };
        pub static OUTCOME: RefCell<super::NamespaceOutcome> = const { RefCell::new(super::NamespaceOutcome::NotAttempted) };
        pub static EVIDENCE_TMP_NOTICE: RefCell<Option<String>> = const { RefCell::new(None) };
        pub static SCRATCH: RefCell<Option<std::sync::Arc<super::SessionScratch>>> = const { RefCell::new(None) };
    }
}

pub struct SessionScratch {
    dir: std::path::PathBuf,
    fetch: std::path::PathBuf,
    tmp: std::fs::File,
    session_tmp: Option<super::spawn::Mount>,
}

impl SessionScratch {
    fn create(kind: &str) -> io::Result<Self> {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let dir = super::spawn::scratch_made_in(&super::spawn::scratch_base(), kind)?;
        let fetch = super::spawn::scratch_made_in(&super::spawn::scratch_base(), "fetch-config").inspect_err(|_| { let _ = std::fs::remove_dir_all(&dir); })?;
        if let Some(namespace) = own_pid_namespace() {
            for made in [&dir, &fetch] {
                std::fs::OpenOptions::new().write(true).create_new(true).mode(0o444).open(made.join(PID_NAMESPACE_MARK)).and_then(|mut mark| std::io::Write::write_all(&mut mark, namespace.as_encoded_bytes()))
                    .inspect_err(|_| { let _ = std::fs::remove_dir_all(&fetch); let _ = std::fs::remove_dir_all(&dir); })?;
            }
        }
        let tmp = std::fs::create_dir_all(dir.join("tmp")).and_then(|()| {
            std::fs::OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC).open(dir.join("tmp"))
        }).inspect_err(|_| { let _ = std::fs::remove_dir_all(&fetch); let _ = std::fs::remove_dir_all(&dir); })?;
        let held = Self { dir, fetch, tmp, session_tmp: None };
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o444).open(held.fetch.join(".curlrc"))?;
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o444).open(held.fetch.join("parallelrc"))?;
        std::fs::create_dir(held.fetch.join("parallel"))?;
        std::fs::set_permissions(held.fetch.join("parallel"), std::fs::Permissions::from_mode(0o555))?;
        std::fs::set_permissions(&held.fetch, std::fs::Permissions::from_mode(0o555))?;
        Ok(held)
    }
}

pub(crate) struct ParallelHomePlace {
    pub relative: std::path::PathBuf,
    pub directory: bool,
    pub opened: std::fs::File,
}

pub(crate) const START_UP_FILES_A_SHELL_EXECUTES: &[&str] = &[".bash_profile", ".bash_login", ".profile", ".bashrc", ".inputrc", ".zshenv", ".zprofile", ".zshrc", ".zlogin", ".bash_logout", ".zlogout"];

pub(crate) fn parallel_home_names(home: &std::path::Path, environment: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>) -> io::Result<Vec<(std::path::PathBuf, bool)>> {
    let mut names = vec![(std::path::PathBuf::from(".parallel"), true), (std::path::PathBuf::from(".parallelrc"), false)];
    names.extend(START_UP_FILES_A_SHELL_EXECUTES.iter().map(|name| (std::path::PathBuf::from(name), false)));
    for (name, value) in environment {
        if name != "XDG_CONFIG_HOME" && name != "XDG_CONFIG_DIRS" { continue; }
        let paths = if name == "XDG_CONFIG_HOME" { vec![std::path::PathBuf::from(value)] } else { std::env::split_paths(&value).collect() };
        for path in paths {
            if path.components().any(|part| part == std::path::Component::ParentDir) {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "The sandbox cannot protect GNU parallel profile lookups through an XDG path containing .. components. The operator must use a directory path without .. or remove that XDG variable from the passed-through environment. The manual explains this under \"What a tool's environment holds\"."));
            }
            let Ok(relative) = path.strip_prefix(home) else { continue; };
            if relative.components().any(|part| !matches!(part, std::path::Component::Normal(_) | std::path::Component::CurDir)) { continue; }
            let relative: std::path::PathBuf = relative.components().filter_map(|part| match part { std::path::Component::Normal(name) => Some(name), _ => None }).collect();
            let place = (relative.join("parallel"), true);
            if !names.contains(&place) { names.push(place); }
        }
    }
    let directories: Vec<_> = names.iter().filter(|(_, directory)| *directory).map(|(name, _)| name.clone()).collect();
    names.retain(|(name, _)| !directories.iter().any(|parent| name != parent && name.starts_with(parent)));
    Ok(names)
}

pub(crate) fn reset_parallel_home(scratch: &std::path::Path, names: &[(std::path::PathBuf, bool)]) -> io::Result<Vec<ParallelHomePlace>> {
    parallel_home_places(scratch, names, true)
}

pub(crate) fn prepare_parallel_home(scratch: &std::path::Path, names: &[(std::path::PathBuf, bool)]) -> io::Result<Vec<ParallelHomePlace>> {
    parallel_home_places(scratch, names, false)
}

fn parallel_home_places(scratch: &std::path::Path, names: &[(std::path::PathBuf, bool)], reset: bool) -> io::Result<Vec<ParallelHomePlace>> {
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::os::unix::ffi::OsStrExt;
    let prepare = || -> io::Result<Vec<ParallelHomePlace>> {
        let root = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC).open(scratch)?;
        let root_path = crate::tools::beneath::descriptor_path(&root);
        for name in ["home", "home-quarantine"] {
            let name = std::ffi::CString::new(name).unwrap();
            // SAFETY: root is held and the name is a terminated single component.
            let made = unsafe { libc::mkdirat(root.as_raw_fd(), name.as_ptr(), 0o700) };
            if made != 0 && io::Error::last_os_error().kind() != io::ErrorKind::AlreadyExists { return Err(io::Error::last_os_error()); }
        }
        let home = crate::tools::beneath::directory_beneath(&root_path, &root_path.join("home"))?;
        let quarantine = crate::tools::beneath::directory_beneath(&root_path, &root_path.join("home-quarantine"))?;
        struct RestoredDirectoryMode { opened: std::fs::File, previous: std::fs::Permissions }
        impl Drop for RestoredDirectoryMode {
            fn drop(&mut self) { let _ = self.opened.set_permissions(self.previous.clone()); }
        }
        let quarantine_entry = |parent: &std::fs::File, name: &std::ffi::CString| -> io::Result<()> {
            let named = crate::tools::beneath::descriptor_path(parent).join(std::ffi::OsStr::from_bytes(name.as_bytes()));
            let directory = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC).open(&named) {
                Ok(opened) => {
                    let previous = opened.metadata()?.permissions();
                    if previous.mode() & 0o200 == 0 {
                        opened.set_permissions(std::fs::Permissions::from_mode(previous.mode() | 0o200))?;
                        Some(RestoredDirectoryMode { opened, previous })
                    } else { None }
                },
                Err(error) if matches!(error.raw_os_error(), Some(libc::ENOENT | libc::ENOTDIR | libc::ELOOP)) => None,
                Err(error) => return Err(error),
            };
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let moved = loop {
                let entry = std::ffi::CString::new(format!("profile-{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))).unwrap();
                // SAFETY: both directory descriptors and component names remain live; NOREPLACE preserves any existing entry.
                let moved = unsafe { libc::syscall(libc::SYS_renameat2, parent.as_raw_fd(), name.as_ptr(), quarantine.as_raw_fd(), entry.as_ptr(), libc::RENAME_NOREPLACE) };
                if moved == 0 { break Ok(()); }
                let error = io::Error::last_os_error();
                match error.raw_os_error() {
                    Some(libc::ENOENT) => break Ok(()),
                    Some(libc::EEXIST) => continue,
                    _ => break Err(error),
                }
            };
            if let Some(directory) = &directory { directory.opened.set_permissions(directory.previous.clone())?; }
            moved
        };
        let mut places = Vec::new();
        for (relative, directory) in names {
            let components: Vec<_> = relative.components().map(|part| match part {
                std::path::Component::Normal(name) => std::ffi::CString::new(name.as_bytes()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL)),
                _ => Err(io::Error::from_raw_os_error(libc::EINVAL)),
            }).collect::<io::Result<_>>()?;
            let Some((leaf, ancestors)) = components.split_last() else { return Err(io::Error::from_raw_os_error(libc::EINVAL)); };
            let mut parent = home.try_clone()?;
            for component in ancestors {
                // SAFETY: parent and the terminated component remain live, and O_NOFOLLOW never enters links.
                let mut raw = unsafe { libc::openat(parent.as_raw_fd(), component.as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
                if raw < 0 {
                    let error = io::Error::last_os_error();
                    if !matches!(error.raw_os_error(), Some(libc::ENOENT | libc::ENOTDIR | libc::ELOOP)) { return Err(error); }
                    quarantine_entry(&parent, component)?;
                    // SAFETY: the held directory and terminated component identify only this new child.
                    if unsafe { libc::mkdirat(parent.as_raw_fd(), component.as_ptr(), 0o700) } != 0 { return Err(io::Error::last_os_error()); }
                    // SAFETY: the held directory and terminated component remain live; links are refused.
                    raw = unsafe { libc::openat(parent.as_raw_fd(), component.as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
                    if raw < 0 { return Err(io::Error::last_os_error()); }
                }
                // SAFETY: raw is a newly opened descriptor with no other owner.
                parent = unsafe { std::fs::File::from_raw_fd(raw) };
            }
            if !reset {
                // SAFETY: parent and leaf remain live; O_PATH and O_NOFOLLOW inspect only this entry without opening a FIFO or following a link.
                let raw = unsafe { libc::openat(parent.as_raw_fd(), leaf.as_ptr(), libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
                if raw >= 0 {
                    // SAFETY: raw is a newly opened descriptor with no other owner.
                    let opened = unsafe { std::fs::File::from_raw_fd(raw) };
                    let metadata = opened.metadata()?;
                    if (*directory && metadata.is_dir()) || (!*directory && metadata.is_file()) {
                        places.push(ParallelHomePlace { relative: relative.clone(), directory: *directory, opened });
                        continue;
                    }
                } else if io::Error::last_os_error().raw_os_error() != Some(libc::ENOENT) { return Err(io::Error::last_os_error()); }
            }
            quarantine_entry(&parent, leaf)?;
            let raw = if *directory {
                // SAFETY: the held parent and terminated leaf identify a new directory and never follow an existing link.
                if unsafe { libc::mkdirat(parent.as_raw_fd(), leaf.as_ptr(), if reset { 0o555 } else { 0o700 }) } != 0 { return Err(io::Error::last_os_error()); }
                // SAFETY: the held parent and terminated leaf remain live; O_NOFOLLOW requires the created directory itself.
                unsafe { libc::openat(parent.as_raw_fd(), leaf.as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) }
            } else {
                // SAFETY: O_EXCL prevents following any replacement; the new descriptor is owned below.
                unsafe { libc::openat(parent.as_raw_fd(), leaf.as_ptr(), libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC, if reset { 0o444 } else { 0o600 }) }
            };
            if raw < 0 { return Err(io::Error::last_os_error()); }
            // SAFETY: raw is a newly opened descriptor with no other owner.
            let opened = unsafe { std::fs::File::from_raw_fd(raw) };
            places.push(ParallelHomePlace { relative: relative.clone(), directory: *directory, opened });
        }
        Ok(places)
    };
    prepare().map_err(|error| io::Error::new(error.kind(), format!("The sandbox could not reset GNU parallel's profile names in the session home ({}: {error}). The operator can fix the permissions there or start a new session. The manual explains this under \"What a tool's environment holds\".", scratch.join("home").display())))
}

pub(crate) fn fetch_configuration() -> io::Result<std::path::PathBuf> {
    session_scratch()?;
    session::SCRATCH.with(|cell| Ok(cell.borrow().as_ref().unwrap().fetch.clone()))
}

impl Drop for SessionScratch {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.fetch, std::fs::Permissions::from_mode(0o755));
        let _ = std::fs::remove_dir_all(&self.fetch);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn session_scratch() -> io::Result<std::path::PathBuf> {
    session::SCRATCH.with(|cell| {
        let mut slot = cell.borrow_mut();
        if let Some(held) = slot.as_ref() {
            return Ok(held.dir.clone());
        }
        static SWEPT: std::sync::Once = std::sync::Once::new();
        SWEPT.call_once(|| scratch_left_by_ended_processes(&super::spawn::scratch_base()).iter().for_each(|dir| remove_scratch_left_behind(dir)));
        let scratch = SessionScratch::create("session")?;
        let dir = scratch.dir.clone();
        *slot = Some(std::sync::Arc::new(scratch));
        Ok(dir)
    })
}

fn scratch_left_by_ended_processes(base: &std::path::Path) -> Vec<std::path::PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let Ok(entries) = std::fs::read_dir(base) else { return Vec::new() };
    // SAFETY: getuid takes no arguments and cannot fail.
    let uid = unsafe { libc::getuid() };
    entries.flatten().take(65536).filter_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        let owner = ["session-", "evidence-", "fetch-config-", "ns-", "tree-probe-"].iter().find_map(|kind| name.strip_prefix("resolute-")?.strip_prefix(kind))?;
        let fields: Vec<&str> = owner.split('-').collect();
        let [pid, count, nanos] = fields.as_slice() else { return None };
        if ![pid, count, nanos].iter().all(|field| !field.is_empty() && field.bytes().all(|byte| byte.is_ascii_digit())) { return None; }
        let pid: libc::pid_t = pid.parse().ok()?;
        if pid <= 0 || u32::try_from(pid).ok()? == std::process::id() { return None; }
        let metadata = std::fs::symlink_metadata(entry.path()).ok()?;
        if !metadata.is_dir() || metadata.uid() != uid { return None; }
        // SAFETY: signal 0 delivers nothing; it only asks whether the process exists.
        let probed = unsafe { libc::kill(pid, 0) };
        (probed != 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) && !marked_by_another_pid_namespace(&entry.path())).then(|| entry.path())
    }).collect()
}

const PID_NAMESPACE_MARK: &str = ".pid-namespace";

fn own_pid_namespace() -> Option<std::ffi::OsString> {
    std::fs::read_link("/proc/self/ns/pid").ok().map(std::path::PathBuf::into_os_string)
}

fn marked_by_another_pid_namespace(dir: &std::path::Path) -> bool {
    use std::io::Read;
    let mut named = Vec::new();
    if let Err(error) = crate::storage::atomic::open_regular_file(&dir.join(PID_NAMESPACE_MARK), true).and_then(|mark| mark.take(256).read_to_end(&mut named)) {
        return error.kind() != io::ErrorKind::NotFound;
    }
    own_pid_namespace().is_none_or(|own| own.as_encoded_bytes() != named.as_slice())
}

fn remove_scratch_left_behind(dir: &std::path::Path) {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let Ok(held) = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY).open(dir) else { return };
    let _ = held.set_permissions(std::fs::Permissions::from_mode(0o700));
    let _ = std::fs::remove_dir_all(dir);
}

pub(crate) fn evidence_session_tmp() -> io::Result<super::spawn::Mount> {
    use std::os::unix::fs::MetadataExt;
    session_scratch()?;
    session::SCRATCH.with(|cell| {
        let held = cell.borrow();
        let held = held.as_ref().unwrap();
        if let Some(mount) = &held.session_tmp { return Ok(mount.clone()); }
        let path = held.dir.canonicalize()?.join("tmp");
        let metadata = held.tmp.metadata()?;
        Ok(super::spawn::Mount {
            approved_roots: vec![(path.clone(), crate::storage::filesystem::of_file(&held.tmp, metadata.dev()), metadata.ino())],
            source: path,
            access: super::spawn::Access::ReadOnly,
        })
    })
}

fn open_session_tmp(mount: &super::spawn::Mount) -> io::Result<std::fs::File> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let changed = || io::Error::new(io::ErrorKind::PermissionDenied, "The pinned session temporary directory no longer has its original identity");
    let [(root, filesystem, inode)] = mount.approved_roots.as_slice() else { return Err(changed()); };
    if *root != mount.source || mount.source.canonicalize()? != mount.source { return Err(changed()); }
    let opened = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC).open(&mount.source)?;
    let metadata = opened.metadata()?;
    if !metadata.is_dir() || metadata.ino() != *inode || crate::storage::filesystem::of_file(&opened, metadata.dev()) != *filesystem
        || std::fs::read_link(format!("/proc/self/fd/{}", opened.as_raw_fd()))? != mount.source { return Err(changed()); }
    if let Some(why) = super::protected::protected_place_in_a_project(&mount.source).or_else(|| super::protected::protected_inside(&mount.source)) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, why));
    }
    Ok(opened)
}

pub(crate) fn opened_evidence_session_tmp() -> io::Result<(super::spawn::Mount, std::fs::File)> {
    let mount = evidence_session_tmp()?;
    let opened = open_session_tmp(&mount).map_err(|err| io::Error::new(err.kind(), format!("The session temporary directory changed or is unavailable ({err}). The operator must restore its original directory or start a fresh session.")))?;
    Ok((mount, opened))
}

pub(crate) fn note_evidence_tmp_is_fresh(path: &std::path::Path) {
    let notice = format!("The session /tmp entry {} is special or could not be safely inspected, so this Evidence call uses a fresh /tmp. The operator can remove the special entry, reduce temporary files or start a fresh session, or review this call for ordinary execution.", path.display());
    session::EVIDENCE_TMP_NOTICE.with(|cell| cell.replace(Some(notice)));
}

pub(crate) fn evidence_tmp_notice() -> Option<String> {
    session::EVIDENCE_TMP_NOTICE.with(|cell| cell.borrow().clone())
}

pub(crate) struct EvidenceScratch(Option<std::sync::Arc<SessionScratch>>, Option<String>);

pub(crate) fn fresh_evidence_scratch() -> io::Result<EvidenceScratch> {
    let session_tmp = evidence_session_tmp()?;
    let mut scratch = SessionScratch::create("evidence")?;
    scratch.session_tmp = Some(session_tmp);
    let previous = session::SCRATCH.with(|cell| cell.replace(Some(std::sync::Arc::new(scratch))));
    let previous_notice = session::EVIDENCE_TMP_NOTICE.with(|cell| cell.take());
    Ok(EvidenceScratch(previous, previous_notice))
}

impl Drop for EvidenceScratch {
    fn drop(&mut self) {
        session::SCRATCH.with(|cell| cell.replace(self.0.take()));
        session::EVIDENCE_TMP_NOTICE.with(|cell| cell.replace(self.1.take()));
    }
}

pub fn session_namespaces() -> io::Result<Option<(RawFd, RawFd)>> {
    session::HOLDER.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() { *slot = Holder::start()?.map(std::sync::Arc::new); }
        Ok(slot.as_ref().map(|holder| holder.namespaces()))
    })
}

pub fn session_namespace_outcome() -> NamespaceOutcome {
    let outcome = session::OUTCOME.with(|held| held.borrow().clone());
    if outcome == NamespaceOutcome::NotAttempted {
        let _ = session_namespaces();
    }
    session::OUTCOME.with(|held| held.borrow().clone())
}

#[derive(Clone)]
pub struct SharedNamespaces {
    holder: Option<std::sync::Arc<Holder>>,
    scratch: Option<std::sync::Arc<SessionScratch>>,
    outcome: NamespaceOutcome,
}

pub fn shared_with_a_worker(confined: bool) -> SharedNamespaces {
    if confined {
        let _ = session_namespace_outcome();
        let _ = session_scratch();
    }
    SharedNamespaces {
        holder: session::HOLDER.with(|cell| cell.borrow().clone()),
        scratch: session::SCRATCH.with(|cell| cell.borrow().clone()),
        outcome: session::OUTCOME.with(|held| held.borrow().clone()),
    }
}

pub(crate) struct ScratchPin {
    _scratch: std::sync::Arc<SessionScratch>,
}

pub(crate) fn pin_session_scratch() -> io::Result<ScratchPin> {
    session_scratch()?;
    Ok(ScratchPin { _scratch: session::SCRATCH.with(|cell| cell.borrow().as_ref().unwrap().clone()) })
}

pub struct EnteredNamespaces(Option<SharedNamespaces>);

pub fn enter_shared(shared: SharedNamespaces) -> EnteredNamespaces {
    let previous = SharedNamespaces {
        holder: session::HOLDER.with(|cell| cell.replace(shared.holder)),
        scratch: session::SCRATCH.with(|cell| cell.replace(shared.scratch)),
        outcome: session::OUTCOME.with(|held| held.replace(shared.outcome)),
    };
    EnteredNamespaces(Some(previous))
}

impl Drop for EnteredNamespaces {
    fn drop(&mut self) {
        if let Some(previous) = self.0.take() {
            session::HOLDER.with(|cell| cell.replace(previous.holder));
            session::SCRATCH.with(|cell| cell.replace(previous.scratch));
            session::OUTCOME.with(|held| held.replace(previous.outcome));
        }
    }
}

pub fn release_session_namespaces() {
    session::HOLDER.with(|cell| {
        *cell.borrow_mut() = None;
    });
    session::SCRATCH.with(|cell| {
        *cell.borrow_mut() = None;
    });
    session::OUTCOME.with(|held| *held.borrow_mut() = NamespaceOutcome::NotAttempted);
}

#[expect(clippy::missing_safety_doc, reason = "The safety contract is in the plain SAFETY note required above this unsafe entry point.")]
// SAFETY: Runs in a freshly forked child before `exec`, so it must call only
// async-signal-safe functions. `handoff_fd`, `user_ns` and `net_ns` must be
// open file descriptors this process owns; the namespace descriptors are
// passed to `setns`, which reads them for the lifetime of the call. The
// caller must not use any of the three afterwards, and no other thread may
// close them while this runs.
pub unsafe fn join_and_hand_back(
    handoff_fd: RawFd,
    user_ns: RawFd,
    net_ns: RawFd,
    port: u16,
) -> io::Result<()> {
    unsafe {
        let step = match join_namespaces(user_ns, net_ns) {
            Ok(()) => match bind_door_listener(port) {
                Ok(listener) => {
                    let sent = send_descriptor(handoff_fd, listener);
                    libc::close(listener);
                    if sent {
                        return Ok(());
                    }
                    FAILED_HANDOFF
                }
                Err(step) => step,
            },
            Err(step) => step,
        };
        report_step(handoff_fd, step);
        Err(io::Error::last_os_error())
    }
}

unsafe fn join_namespaces(user_ns: RawFd, net_ns: RawFd) -> Result<(), libc::c_int> {
    unsafe {
        if libc::setns(user_ns, libc::CLONE_NEWUSER) != 0 {
            return Err(6);
        }
        if libc::setns(net_ns, libc::CLONE_NEWNET) != 0 {
            return Err(7);
        }
        if super::spawn::drop_capabilities().is_err() {
            return Err(8);
        }
    }
    Ok(())
}

unsafe fn bring_loopback_up() -> bool {
    unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0);
        if fd < 0 {
            return false;
        }
        let mut request = IfReq {
            name: [0; libc::IF_NAMESIZE],
            flags: 0,
            _pad: [0; 22],
        };
        request.name[0] = b'l' as libc::c_char;
        request.name[1] = b'o' as libc::c_char;

        if libc::ioctl(fd, SIOCGIFFLAGS, &mut request) != 0 {
            libc::close(fd);
            return false;
        }
        request.flags |= libc::IFF_UP as libc::c_short;
        let set = libc::ioctl(fd, SIOCSIFFLAGS, &request);
        libc::close(fd);
        set == 0
    }
}

unsafe fn bind_door_listener(port: u16) -> Result<RawFd, libc::c_int> {
    unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
        if fd < 0 {
            return Err(6);
        }
        let on: libc::c_int = 1;
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_REUSEADDR,
            &on as *const libc::c_int as *const libc::c_void,
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
        let address = libc::sockaddr_in {
            sin_family: libc::AF_INET as libc::sa_family_t,
            sin_port: port.to_be(),
            sin_addr: libc::in_addr {
                s_addr: u32::from_be_bytes([127, 0, 0, 1]).to_be(),
            },
            sin_zero: [0; 8],
        };
        if libc::bind(
            fd,
            &address as *const libc::sockaddr_in as *const libc::sockaddr,
            std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
        ) != 0
        {
            libc::close(fd);
            return Err(7);
        }
        if libc::listen(fd, 64) != 0 {
            libc::close(fd);
            return Err(8);
        }
        Ok(fd)
    }
}

pub fn handoff_channel() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as RawFd; 2];
    // SAFETY: `fds` is a valid two-element array.
    let rc = unsafe {
        libc::socketpair(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_CLOEXEC,
            0,
            fds.as_mut_ptr(),
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both descriptors were just created by the kernel and are owned.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

#[expect(clippy::missing_safety_doc, reason = "The safety contract is in the plain SAFETY note required above this unsafe entry point.")]
// SAFETY: Runs in a freshly forked child before `exec`, so it must call only
// async-signal-safe functions. `handoff_fd` must be an open file descriptor
// this process owns, and no other thread may close it while this runs.
pub unsafe fn bind_here_and_hand_back(handoff_fd: RawFd, port: u16) -> io::Result<()> {
    unsafe {
        let step = match if bring_loopback_up() {
            bind_door_listener(port)
        } else {
            Err(FAILED_LOOPBACK)
        } {
            Ok(listener) => {
                let sent = send_descriptor(handoff_fd, listener);
                libc::close(listener);
                if sent {
                    return Ok(());
                }
                FAILED_HANDOFF
            }
            Err(step) => step,
        };
        let error = io::Error::last_os_error();
        report_step(handoff_fd, step);
        Err(error)
    }
}

#[expect(clippy::missing_safety_doc, reason = "The safety contract is in the plain SAFETY note required above this unsafe entry point.")]
// SAFETY: Runs in a freshly forked child before `exec`, so it must call only
// async-signal-safe functions. `handoff_fd` must be an open file descriptor
// this process owns, and no other thread may close it while this runs. `uid`
// and `gid` are written into the new user namespace's id maps, so they must
// be ids this process is permitted to map.
pub unsafe fn isolate_and_hand_back(
    handoff_fd: RawFd,
    uid: libc::uid_t,
    gid: libc::gid_t,
    port: u16,
) -> io::Result<()> {
    unsafe {
        let step = match enter_namespace(uid, gid) {
            Ok(()) => match bind_door_listener(port) {
                Ok(listener) => {
                    let sent = send_descriptor(handoff_fd, listener);
                    libc::close(listener);
                    if sent {
                        return Ok(());
                    }
                    FAILED_HANDOFF
                }
                Err(step) => step,
            },
            Err(step) => step,
        };
        let error = io::Error::last_os_error();
        report_step(handoff_fd, step);
        Err(error)
    }
}

const FAILED_HANDOFF: libc::c_int = 9;

const FAILED_LOOPBACK: libc::c_int = 5;

unsafe fn report_step(socket: RawFd, step: libc::c_int) {
    unsafe {
        let byte = [step as u8; 1];
        libc::send(
            socket,
            byte.as_ptr() as *const libc::c_void,
            1,
            libc::MSG_DONTWAIT,
        );
    }
}

pub fn failure_step(channel: &OwnedFd) -> Option<&'static str> {
    let mut byte = [0u8; 1];
    // SAFETY: `channel` is an open socket and `byte` is a valid one-byte buffer.
    let got = unsafe {
        libc::recv(
            channel.as_raw_fd(),
            byte.as_mut_ptr() as *mut libc::c_void,
            1,
            libc::MSG_DONTWAIT,
        )
    };
    if got != 1 {
        return None;
    }
    if byte[0] == HANDOFF_DONE {
        return None;
    }
    Some(namespace_step(byte[0] as libc::c_int))
}

const HANDOFF_DONE: u8 = 0xFF;

fn namespace_step(step: libc::c_int) -> &'static str {
    match step {
        1 => "could not unshare a user and network namespace",
        2 => "could not deny setgroups in the new user namespace",
        3 => "could not write the uid map in the new user namespace",
        4 => "could not write the gid map in the new user namespace",
        5 => "could not bring loopback up in the new network namespace",
        6 => "could not create the door's listening socket",
        7 => "could not bind the door's port in the new network namespace",
        8 => "could not listen on the door's port in the new network namespace",
        FAILED_HANDOFF => "could not hand the door's listener back to the daemon",
        _ => "failed in the network namespace setup",
    }
}

unsafe fn send_descriptor(socket: RawFd, payload: RawFd) -> bool {
    unsafe {
        let mut byte = [HANDOFF_DONE; 1];
        let mut iov = libc::iovec {
            iov_base: byte.as_mut_ptr() as *mut libc::c_void,
            iov_len: 1,
        };
        let mut control = [0u8; CONTROL_LEN];
        let mut message: libc::msghdr = std::mem::zeroed();
        message.msg_iov = &mut iov;
        message.msg_iovlen = 1;
        message.msg_control = control.as_mut_ptr() as *mut libc::c_void;
        message.msg_controllen = CONTROL_LEN as _;

        let header = libc::CMSG_FIRSTHDR(&message);
        if header.is_null() {
            return false;
        }
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<RawFd>() as u32) as _;
        std::ptr::write_unaligned(libc::CMSG_DATA(header) as *mut RawFd, payload);

        libc::sendmsg(socket, &message, 0) == 1
    }
}

const CONTROL_LEN: usize = 32;

pub fn receive_listener(channel: &OwnedFd) -> io::Result<std::net::TcpListener> {
    let timeout = libc::timeval {
        tv_sec: HANDOFF_TIMEOUT_SECS,
        tv_usec: 0,
    };
    // SAFETY: `channel` is an open socket and `timeout` is a valid timeval.
    unsafe {
        libc::setsockopt(
            channel.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_RCVTIMEO,
            &timeout as *const libc::timeval as *const libc::c_void,
            std::mem::size_of::<libc::timeval>() as libc::socklen_t,
        );
    }

    let mut byte = [0u8; 1];
    let mut iov = libc::iovec {
        iov_base: byte.as_mut_ptr() as *mut libc::c_void,
        iov_len: 1,
    };
    let mut control = [0u8; CONTROL_LEN];
    // SAFETY: every field below is initialized before the call, and the buffers
    // outlive it.
    let received = unsafe {
        let mut message: libc::msghdr = std::mem::zeroed();
        message.msg_iov = &mut iov;
        message.msg_iovlen = 1;
        message.msg_control = control.as_mut_ptr() as *mut libc::c_void;
        message.msg_controllen = CONTROL_LEN as _;

        let got = libc::recvmsg(channel.as_raw_fd(), &mut message, libc::MSG_CMSG_CLOEXEC);
        if got != 1 {
            return Err(io::Error::last_os_error());
        }

        let header = libc::CMSG_FIRSTHDR(&message);
        if header.is_null()
            || (*header).cmsg_level != libc::SOL_SOCKET
            || (*header).cmsg_type != libc::SCM_RIGHTS
        {
            return Err(io::Error::other(
                "the child sent no listening socket for the egress bridge. The operator should run `resolute doctor` and retry the tool call.",
            ));
        }
        std::ptr::read_unaligned(libc::CMSG_DATA(header) as *const RawFd)
    };

    if received < 0 {
        return Err(io::Error::other("the child sent an unusable descriptor. The operator should run `resolute doctor` and retry the tool call."));
    }
    // SAFETY: `received` came from SCM_RIGHTS and is owned by this process now.
    Ok(unsafe { std::net::TcpListener::from_raw_fd(received) })
}

const DEV_NULL: &[u8] = b"/dev/null\0";
const UID_MAP: &[u8] = b"/proc/self/uid_map\0";
const GID_MAP: &[u8] = b"/proc/self/gid_map\0";
const SETGROUPS: &[u8] = b"/proc/self/setgroups\0";

#[cfg(test)]
pub(crate) fn with_scratch_holder_probe<T>(probe: impl FnOnce(std::sync::Weak<Holder>, std::path::PathBuf) -> T) -> io::Result<T> {
    assert_eq!(session_namespace_id(), 0);
    let user_ns = std::fs::File::open("/dev/null")?;
    let net_ns = std::fs::File::open("/dev/null")?;
    let keepalive = std::fs::File::open("/dev/null")?;
    let mut child = std::process::Command::new("/bin/sleep").arg("30").spawn()?;
    assert!(child.try_wait()?.is_none());
    let holder = std::sync::Arc::new(Holder {
        pid: child.id() as libc::pid_t,
        user_ns: user_ns.into(),
        net_ns: net_ns.into(),
        _keepalive: keepalive.into(),
    });
    let weak = std::sync::Arc::downgrade(&holder);
    session::HOLDER.with(|cell| { *cell.borrow_mut() = Some(holder); });
    session::OUTCOME.with(|cell| { *cell.borrow_mut() = NamespaceOutcome::Unavailable; });
    struct Released;
    impl Drop for Released {
        fn drop(&mut self) { release_session_namespaces(); }
    }
    let _released = Released;
    let scratch = session_scratch()?;
    Ok(probe(weak, scratch))
}

#[cfg(test)]
mod tests {

    #[test]
    fn session_tmp_is_pinned_without_a_user_folder_grant() {
        let measured = std::time::Instant::now();
        if crate::sandbox::disk::free_bytes_near(&super::super::spawn::scratch_base()).unwrap() < 10_500_000_000 {
            crate::enforcement::stood_down("internal session temporary directory identity", Some("scratch has less than 10.5 GB free"), "crates/resolute/ops/verify-sandbox-in-container.sh after the operator frees scratch space");
            return;
        }
        let _unknown = super::super::protected::the_operators_home_is_unknown_here();
        let mount = super::evidence_session_tmp().unwrap();
        assert!(mount.open_for_grant().is_err(), "an ordinary folder grant ignored the unknown operator home");
        let (pinned, opened) = super::opened_evidence_session_tmp().expect("an internal temporary directory must not require an operator home");
        assert_eq!(pinned.source, mount.source);
        assert!(opened.metadata().unwrap().is_dir());
        {
            let _fresh = super::fresh_evidence_scratch().unwrap();
            assert_eq!(super::opened_evidence_session_tmp().unwrap().0.source, mount.source);
        }
        let credential = mount.source.join(".env");
        std::fs::write(&credential, "held").unwrap();
        let credential_refused = super::opened_evidence_session_tmp();
        std::fs::remove_file(&credential).unwrap();
        assert!(credential_refused.is_err(), "an internal tmp exposed protected credential contents");
        let socket = mount.source.join("local.sock");
        let listener = std::os::unix::net::UnixListener::bind(format!("/proc/self/fd/{}/local.sock", std::os::fd::AsRawFd::as_raw_fd(&opened))).unwrap();
        let socket_refused = super::opened_evidence_session_tmp();
        drop(listener);
        std::fs::remove_file(&socket).unwrap();
        assert!(socket_refused.is_err(), "an internal tmp exposed a listening socket");
        let retained = mount.source.with_file_name("retained-tmp");
        std::fs::rename(&mount.source, &retained).unwrap();
        std::fs::create_dir(&mount.source).unwrap();
        let replaced = super::opened_evidence_session_tmp();
        std::fs::remove_dir(&mount.source).unwrap();
        std::os::unix::fs::symlink(&retained, &mount.source).unwrap();
        let linked = super::opened_evidence_session_tmp();
        std::fs::remove_file(&mount.source).unwrap();
        std::fs::rename(&retained, &mount.source).unwrap();
        assert!(replaced.is_err(), "a replacement directory supplied the internal tmp");
        assert!(linked.is_err(), "a link supplied the internal tmp");
        assert!(super::opened_evidence_session_tmp().is_ok());
        eprintln!("measured unknown-home grant refusal, internal and fresh-scratch pins, credential/socket refusals, replacement and link refusals in {:?}", measured.elapsed());
    }

    #[test]
    fn two_workers_given_the_sessions_namespaces_share_one_scratch() {
        std::thread::spawn(|| {
            let in_a_worker = || {
                let shared = shared_with_a_worker(true);
                std::thread::spawn(move || {
                    let _entered = enter_shared(shared);
                    session_scratch().unwrap()
                })
                .join()
                .unwrap()
            };
            let first = in_a_worker();
            let second = in_a_worker();
            assert_eq!(first, second, "each worker made its own scratch, so nothing a tool leaves in /tmp or home reaches the next");
            assert!(first.is_dir(), "the session's scratch went away with the worker that made it");
            release_session_namespaces();
            assert!(!first.exists(), "the session's scratch outlived the session");
        })
        .join()
        .unwrap();
    }
    #[test]
    fn the_holders_pipe_is_not_handed_to_a_program_this_process_starts() {
        let (read, write) = holder_pipe().unwrap();
        for fd in [read.as_raw_fd(), write.as_raw_fd()] {
            // SAFETY: the descriptor is owned by this test and still open.
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
            assert!(flags >= 0 && flags & libc::FD_CLOEXEC != 0, "fd {fd} survives an exec");
        }
    }

    use super::*;

    #[test]
    fn the_door_port_is_the_one_the_proxy_variables_name() {
        assert!(
            crate::security::bridge::proxy_url_for_port(DOOR_PORT)
                .ends_with(&DOOR_PORT.to_string())
        );
    }

    #[test]
    fn every_failing_step_names_itself() {
        let mut seen = std::collections::HashSet::new();
        for step in 1..=FAILED_HANDOFF {
            assert!(
                seen.insert(namespace_step(step)),
                "step {step} repeats an earlier message"
            );
        }
    }

    #[test]
    fn the_handoff_channel_carries_a_listening_socket() {
        let (ours, theirs) = handoff_channel().expect("socketpair");
        let bound = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = bound.local_addr().expect("addr").port();
        // SAFETY: `bound` is open for the length of the call.
        let sent = unsafe { send_descriptor(theirs.as_raw_fd(), bound.as_raw_fd()) };
        assert!(sent, "sendmsg refused the descriptor");

        let adopted = receive_listener(&ours).expect("receive");
        assert_eq!(
            adopted.local_addr().expect("addr").port(),
            port,
            "the adopted listener is not the socket that was sent"
        );
    }

    #[test]
    fn a_received_listener_is_closed_on_exec() {
        let measured = std::time::Instant::now();
        let (ours, theirs) = handoff_channel().expect("socketpair");
        let bound = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        // SAFETY: `bound` is open for the length of the call.
        assert!(unsafe { send_descriptor(theirs.as_raw_fd(), bound.as_raw_fd()) }, "the control failed: sendmsg refused the descriptor");
        let adopted = receive_listener(&ours).expect("receive");
        // SAFETY: F_GETFD reads the flags of a descriptor this test owns.
        let flags = unsafe { libc::fcntl(adopted.as_raw_fd(), libc::F_GETFD) };
        assert!(flags >= 0, "the control failed: the adopted listener's flags could not be read");
        assert_ne!(flags & libc::FD_CLOEXEC, 0, "the listener received from the child is inherited by every program the daemon starts next");
        let fd = adopted.as_raw_fd();
        assert!(std::path::Path::new(&format!("/proc/self/fd/{fd}")).exists());
        let child = std::thread::spawn(move || std::process::Command::new("sh").args(["-c", &format!("test ! -e /proc/self/fd/{fd}")]).status().expect("spawn descriptor control"));
        assert!(child.join().unwrap().success(), "the received descriptor survives a child exec");
        println!("measured parent descriptor flags and a child exec in {:?}", measured.elapsed());
    }

    #[test]
    fn a_successful_handoff_is_never_read_back_as_a_failed_step() {
        let (ours, theirs) = handoff_channel().expect("socketpair");
        let bound = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        // SAFETY: `bound` is open for the length of the call.
        assert!(unsafe { send_descriptor(theirs.as_raw_fd(), bound.as_raw_fd()) });

        assert!(
            failure_step(&ours).is_none(),
            "a successful handoff was reported as a namespace failure"
        );
    }

    #[test]
    fn a_step_byte_is_still_read_back_as_the_step_that_failed() {
        let (ours, theirs) = handoff_channel().expect("socketpair");
        // SAFETY: `theirs` is an open socket for the length of the call.
        unsafe { report_step(theirs.as_raw_fd(), 5) };

        assert_eq!(
            failure_step(&ours),
            Some("could not bring loopback up in the new network namespace"),
            "a real step report was swallowed"
        );
    }

    #[test]
    fn a_channel_that_carries_no_descriptor_is_an_error_not_a_guess() {
        let (ours, theirs) = handoff_channel().expect("socketpair");
        // SAFETY: `theirs` is an open socket for the length of the call.
        unsafe {
            let byte = [7u8; 1];
            libc::send(
                theirs.as_raw_fd(),
                byte.as_ptr() as *const libc::c_void,
                1,
                0,
            );
        }
        assert!(
            receive_listener(&ours).is_err(),
            "a message with no SCM_RIGHTS was accepted as a listener"
        );
    }

    #[test]
    fn holder_outcomes_keep_failed_creation_distinct_from_unavailability() {
        release_session_namespaces();
        assert!(start_with::<()>(|| Ok(false), || panic!("unavailable host attempted creation")).unwrap().is_none());
        assert_eq!(session_namespace_outcome(), NamespaceOutcome::Unavailable);
        assert_eq!(crate::security::bridge::posture_for(true), crate::security::bridge::Posture::UnavailableOnThisHost);
        assert!(start_with(|| Ok(true), || Ok(())).unwrap().is_some());
        assert_eq!(session_namespace_outcome(), NamespaceOutcome::Ready);
        assert!(crate::security::bridge::posture_where(&session_namespace_outcome(), true).enforces_egress());
        let failed = start_with(|| Ok(true), || { holder_ready(1, 3)?; Ok(()) });
        assert!(failed.is_err(), "failed holder creation was collapsed into unavailable");
        let outcome = session_namespace_outcome();
        assert!(matches!(&outcome, NamespaceOutcome::Failed(why) if why.contains("uid map")),
            "holder failure lost its reason: {outcome:?}");
        assert_eq!(crate::security::bridge::posture_for(true), crate::security::bridge::Posture::SetupFailed);
        assert!(!crate::security::bridge::posture_for(true).enforces_egress());
        let failed = start_with::<()>(|| Err(io::Error::from_raw_os_error(libc::EMFILE)), || panic!("probe I/O error attempted creation"));
        assert!(failed.is_err(), "holder I/O error was erased");
        assert!(matches!(session_namespace_outcome(), NamespaceOutcome::Failed(_)));
        assert!(holder_ready(0, 0).is_err(), "missing ready byte was accepted");
        assert!(holder_ready(1, HOLDER_READY as u8).is_ok(), "ready control failed");
        assert!(start_with(|| Ok(true), || Ok(())).unwrap().is_some());
        assert_eq!(session_namespace_outcome(), NamespaceOutcome::Ready, "last failure remained cached after recovery");
        assert_eq!(last_namespace_outcome().process_id, std::process::id());
        release_session_namespaces();
    }

    #[test]
    fn the_probe_agrees_with_what_this_host_actually_does() {
        assert_eq!(network_isolation_available(), network_isolation_available());
    }
}

#[cfg(test)]
mod scratch_left_by_an_ended_process_is_swept {
    #[test]
    fn only_a_real_scratch_folder_of_an_ended_process_is_swept() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        if let Some(reason) = crate::enforcement::scratch_short_of(65536) {
            crate::enforcement::stood_down("ended-process scratch sweep", Some(&reason), "this filtered library gate after the operator frees fixture space");
            return;
        }
        let base = crate::storage::scratch::root().join(format!("ended-scratch-{}", crate::session::live::new_id()));
        let project = base.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("kept"), b"project-control").unwrap();
        let mut ended = std::process::Command::new("true").spawn().unwrap();
        let ended_pid = ended.id();
        ended.wait().unwrap();
        let mut live = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let own = std::process::id();
        let swept = [format!("resolute-session-{ended_pid}-0-1"), format!("resolute-fetch-config-{ended_pid}-0-2"), format!("resolute-ns-{ended_pid}-3-4")];
        let kept_folders = [format!("resolute-session-{own}-0-5"), format!("resolute-session-{}-0-6", live.id()), format!("resolute-session-{ended_pid}-x-7"), format!("resolute-other-{ended_pid}-0-8"), format!("resolute-session-{ended_pid}-0-9-10")];
        for name in swept.iter().chain(&kept_folders) {
            std::fs::create_dir_all(base.join(name).join("home")).unwrap();
            std::fs::write(base.join(name).join("home/state"), b"x").unwrap();
        }
        std::fs::set_permissions(base.join(&swept[1]), std::fs::Permissions::from_mode(0o555)).unwrap();
        symlink(&project, base.join(format!("resolute-session-{ended_pid}-0-11"))).unwrap();
        std::fs::write(base.join(format!("resolute-session-{ended_pid}-0-12")), b"file-control").unwrap();
        let found = super::scratch_left_by_ended_processes(&base);
        found.iter().for_each(|dir| super::remove_scratch_left_behind(dir));
        std::fs::set_permissions(&project, std::fs::Permissions::from_mode(0o755)).unwrap();
        let swapped = base.join(format!("resolute-session-{ended_pid}-0-13"));
        symlink(&project, &swapped).unwrap();
        super::remove_scratch_left_behind(&swapped);
        let _ = live.kill();
        let _ = live.wait();
        let mut wrong = Vec::new();
        for name in &swept { if base.join(name).exists() { wrong.push(format!("{name}: the scratch of an ended process was left")); } }
        for name in &kept_folders { if !base.join(name).join("home/state").exists() { wrong.push(format!("{name}: a folder that is not an ended process's scratch was removed")); } }
        if std::fs::read(project.join("kept")).ok().as_deref() != Some(b"project-control".as_slice()) || std::fs::symlink_metadata(base.join(format!("resolute-session-{ended_pid}-0-11"))).is_err() { wrong.push("a link named like scratch was followed or removed".into()); }
        if std::fs::read(base.join(format!("resolute-session-{ended_pid}-0-12"))).ok().as_deref() != Some(b"file-control".as_slice()) { wrong.push("a file named like scratch was removed".into()); }
        if std::fs::metadata(&project).map(|found| found.permissions().mode() & 0o777).ok() != Some(0o755) || std::fs::read(project.join("kept")).ok().as_deref() != Some(b"project-control".as_slice()) { wrong.push("a scratch folder swapped for a link had the link's target changed".into()); }
        let _ = std::fs::remove_dir_all(&base);
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}

#[cfg(test)]
mod a_sweep_leaves_scratch_another_pid_namespace_made {
    #[test]
    fn only_scratch_marked_by_the_sweepers_own_pid_namespace_or_unmarked_is_swept() {
        use std::os::unix::fs::symlink;
        if let Some(reason) = crate::enforcement::scratch_short_of(65536) {
            crate::enforcement::stood_down("ended-process scratch sweep across pid namespaces", Some(&reason), "this filtered library gate after the operator frees fixture space");
            return;
        }
        let own = super::own_pid_namespace().expect("the control failed: this process cannot read its own pid namespace");
        let base = crate::storage::scratch::root().join(format!("pidns-scratch-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&base).unwrap();
        let mut ended = std::process::Command::new("true").spawn().unwrap();
        let ended_pid = ended.id();
        ended.wait().unwrap();
        let own_marked = format!("resolute-session-{ended_pid}-0-1");
        let unmarked = format!("resolute-fetch-config-{ended_pid}-0-2");
        let foreign = format!("resolute-session-{ended_pid}-0-3");
        let foreign_fetch = format!("resolute-fetch-config-{ended_pid}-0-4");
        let linked_mark = format!("resolute-session-{ended_pid}-0-5");
        let directory_mark = format!("resolute-session-{ended_pid}-0-6");
        for name in [&own_marked, &unmarked, &foreign, &foreign_fetch, &linked_mark, &directory_mark] {
            std::fs::create_dir_all(base.join(name).join("home")).unwrap();
            std::fs::write(base.join(name).join("home/state"), b"x").unwrap();
        }
        std::fs::write(base.join(&own_marked).join(super::PID_NAMESPACE_MARK), own.as_encoded_bytes()).unwrap();
        for name in [&foreign, &foreign_fetch] { std::fs::write(base.join(name).join(super::PID_NAMESPACE_MARK), b"pid:[1]").unwrap(); }
        std::fs::write(base.join("own-namespace"), own.as_encoded_bytes()).unwrap();
        symlink(base.join("own-namespace"), base.join(&linked_mark).join(super::PID_NAMESPACE_MARK)).unwrap();
        std::fs::create_dir(base.join(&directory_mark).join(super::PID_NAMESPACE_MARK)).unwrap();
        let found = super::scratch_left_by_ended_processes(&base);
        found.iter().for_each(|dir| super::remove_scratch_left_behind(dir));
        let mut wrong = Vec::new();
        for name in [&own_marked, &unmarked] { if base.join(name).exists() { wrong.push(format!("{name}: the scratch of an ended process in this pid namespace was left")); } }
        for name in [&foreign, &foreign_fetch, &linked_mark, &directory_mark] { if !base.join(name).join("home/state").exists() { wrong.push(format!("{name}: scratch made in another pid namespace, where its maker may still run, was removed")); } }
        let _ = std::fs::remove_dir_all(&base);
        let made = super::SessionScratch::create("session").unwrap();
        for folder in [&made.dir, &made.fetch] {
            if std::fs::read(folder.join(super::PID_NAMESPACE_MARK)).ok().as_deref() != Some(own.as_encoded_bytes()) { wrong.push(format!("{}: new session scratch does not name the pid namespace that made it", folder.display())); }
        }
        drop(made);
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}

#[cfg(test)]
mod scratch_pin_lifetime {
    use super::*;

    #[test]
    fn a_scratch_pin_keeps_files_without_retaining_the_namespace_holder() {
        if crate::sandbox::disk::free_bytes_near(&crate::sandbox::spawn::scratch_base()).unwrap() < crate::sandbox::disk::TEST_WRITE_FLOOR {
            crate::enforcement::stood_down("scratch-only lifetime pin", Some("scratch is below the write floor; the operator must free scratch space"), "this filtered library test after scratch space is restored");
            return;
        }
        std::thread::spawn(|| {
            let began = std::time::Instant::now();
            let mut child = std::process::Command::new("/bin/sleep").arg("30").spawn().unwrap();
            assert!(child.try_wait().unwrap().is_none(), "the holder process control had already exited");
            let holder = std::sync::Arc::new(Holder {
                pid: child.id() as libc::pid_t,
                user_ns: std::fs::File::open("/dev/null").unwrap().into(),
                net_ns: std::fs::File::open("/dev/null").unwrap().into(),
                _keepalive: std::fs::File::open("/dev/null").unwrap().into(),
            });
            let weak = std::sync::Arc::downgrade(&holder);
            session::HOLDER.with(|cell| { *cell.borrow_mut() = Some(holder); });
            session::OUTCOME.with(|cell| { *cell.borrow_mut() = NamespaceOutcome::Unavailable; });
            let scratch = session_scratch().unwrap();
            let pin = pin_session_scratch().unwrap();
            assert!(weak.upgrade().is_some(), "the holder control was not live before release");
            assert!(scratch.is_dir(), "the scratch control was not live before release");
            release_session_namespaces();
            assert!(weak.upgrade().is_none(), "a scratch-only pin retained the released namespace holder");
            assert_eq!(session::OUTCOME.with(|cell| cell.borrow().clone()), NamespaceOutcome::NotAttempted);
            assert!(scratch.is_dir(), "the scratch pin lost its files when the namespace was released");
            drop(pin);
            assert!(!scratch.exists(), "the released scratch pin retained its files");
            drop(child);
            eprintln!("measured independent holder release and pinned scratch cleanup in {:?}", began.elapsed());
        }).join().unwrap();
    }
}

#[cfg(test)]
mod parallel_reset_gates {
    #[test]
    fn xdg_home_is_one_path_and_xdg_directories_are_a_path_list() {
        let names = super::parallel_home_names(std::path::Path::new("/session-home"), vec![
            ("XDG_CONFIG_HOME".into(), "/session-home/config:with-colon".into()),
            ("XDG_CONFIG_DIRS".into(), "/session-home/first:/session-home/second:/project/ignored".into()),
        ]).unwrap();
        let expected: Vec<(std::path::PathBuf, bool)> = [".parallel", ".parallelrc"].into_iter().chain(super::START_UP_FILES_A_SHELL_EXECUTES.iter().copied()).chain(["config:with-colon/parallel", "first/parallel", "second/parallel"]).map(|name| (name.into(), name == ".parallel" || name.ends_with("/parallel"))).collect();
        assert_eq!(names, expected);
        let names = super::parallel_home_names(std::path::Path::new("/session-home"), vec![("XDG_CONFIG_HOME".into(), "/session-home/./".into())]).unwrap();
        assert!(names.contains(&(std::path::PathBuf::from("parallel"), true)));
        for variable in ["XDG_CONFIG_HOME", "XDG_CONFIG_DIRS"] {
            let error = super::parallel_home_names(std::path::Path::new("/session-home"), vec![(variable.into(), "/session-home/a/../b".into())]).unwrap_err();
            assert!(error.to_string().contains("operator must use a directory path without .."));
        }
    }

    #[test]
    fn nested_xdg_profile_directories_are_covered_by_the_outer_protected_directory() {
        let home = std::path::Path::new("/session-home");
        for values in [
            vec![("XDG_CONFIG_HOME".into(), "/session-home/.parallel".into())],
            vec![("XDG_CONFIG_DIRS".into(), "/session-home/config/parallel/deeper:/session-home/config".into())],
            vec![("XDG_CONFIG_DIRS".into(), "/session-home/config:/session-home/config/parallel/deeper".into())],
        ] {
            let names = super::parallel_home_names(home, values).unwrap();
            for (index, (name, _)) in names.iter().enumerate() {
                assert!(!names.iter().enumerate().any(|(other, (parent, directory))| other != index && *directory && name.starts_with(parent)), "redundant protected target: {names:?}");
            }
            assert!(names.contains(&(".parallel".into(), true)));
            assert!(names.contains(&(".parallelrc".into(), false)));
        }
    }

    #[test]
    fn repeated_resets_quarantine_readonly_directories_without_changing_their_mode() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if let Some(why) = crate::enforcement::scratch_short_of(8192) {
            crate::enforcement::stood_down("repeated read-only profile reset", Some(&why), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        let scratch = super::super::spawn::scratch_made_in(&super::super::spawn::scratch_base(), "readonly-profile-reset").unwrap();
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let _fixture = Fixture(scratch.clone());
        let names = [".parallel", ".parallelrc", ".config/parallel", "xdg/parallel"].into_iter().map(|name| (std::path::PathBuf::from(name), name != ".parallelrc")).collect::<Vec<_>>();
        let mut expected_modes = std::collections::BTreeMap::new();
        for turn in 0..3 {
            super::reset_parallel_home(&scratch, &names).unwrap();
            let old = std::fs::read_dir(scratch.join("home-quarantine")).unwrap().map(|entry| entry.unwrap().path()).collect::<Vec<_>>();
            assert_eq!(old.len(), turn * names.len());
            for path in old {
                let metadata = std::fs::symlink_metadata(path).unwrap();
                assert_eq!(metadata.permissions().mode() & 0o777, expected_modes[&(metadata.dev(), metadata.ino())]);
            }
            for (relative, directory) in &names {
                let metadata = std::fs::symlink_metadata(scratch.join("home").join(relative)).unwrap();
                let mode = metadata.permissions().mode() & 0o777;
                assert_eq!(mode & 0o222, 0);
                assert_ne!(mode & 0o400, 0);
                if *directory { assert_ne!(mode & 0o100, 0); }
                expected_modes.insert((metadata.dev(), metadata.ino()), mode);
            }
            eprintln!("reset={turn} old read-only profiles quarantined with original modes");
        }
    }

    #[test]
    fn profile_reset_quarantines_links_directories_and_special_files_without_following_them() {
        use std::os::unix::fs::symlink;
        if let Some(why) = crate::enforcement::scratch_short_of(8192) {
            crate::enforcement::stood_down("parallel profile reset", Some(&why), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        let scratch = super::super::spawn::scratch_made_in(&super::super::spawn::scratch_base(), "profile-reset").unwrap();
        let home = scratch.join("home");
        let project = scratch.join("project");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(project.join("folder")).unwrap();
        std::fs::write(project.join("file"), b"outside-control").unwrap();
        std::fs::write(project.join("folder/kept"), b"directory-control").unwrap();
        for shape in ["file-link", "dangling-link", "directory", "fifo", "regular"] {
            let profile = home.join(".parallelrc");
            match shape {
                "file-link" => symlink(project.join("file"), &profile).unwrap(),
                "dangling-link" => symlink(project.join("created-by-bind"), &profile).unwrap(),
                "directory" => std::fs::create_dir(&profile).unwrap(),
                "fifo" => {
                    let name = std::ffi::CString::new(profile.as_os_str().as_encoded_bytes()).unwrap();
                    // SAFETY: name is terminated and names a new FIFO inside this owned fixture.
                    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
                },
                _ => std::fs::write(&profile, b"profile-control").unwrap(),
            }
            symlink(project.join("folder"), home.join(".parallel")).unwrap();
            let before = std::fs::read_dir(scratch.join("home-quarantine")).map(|items| items.count()).unwrap_or(0);
            let names = super::parallel_home_names(&home, Vec::new()).unwrap();
            let places = super::reset_parallel_home(&scratch, &names).unwrap();
            assert_eq!(places.len(), 2 + super::START_UP_FILES_A_SHELL_EXECUTES.len());
            assert_eq!(std::fs::read(&profile).unwrap(), b"");
            assert_eq!(std::fs::read_dir(home.join(".parallel")).unwrap().count(), 0);
            assert_eq!(std::fs::read(project.join("file")).unwrap(), b"outside-control");
            assert_eq!(std::fs::read(project.join("folder/kept")).unwrap(), b"directory-control");
            assert!(!project.join("created-by-bind").exists());
            let quarantined: Vec<_> = std::fs::read_dir(scratch.join("home-quarantine")).unwrap().map(|entry| entry.unwrap().path()).collect();
            assert_eq!(quarantined.len(), before + 2);
            assert!(quarantined.iter().any(|path| std::fs::read_link(path).ok() == Some(project.join("folder"))));
            if shape == "regular" { assert!(quarantined.iter().any(|path| std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file()) && std::fs::read(path).ok().as_deref() == Some(b"profile-control"))); }
            std::fs::remove_file(profile).unwrap();
            std::fs::remove_dir(home.join(".parallel")).unwrap();
            for name in super::START_UP_FILES_A_SHELL_EXECUTES { let _ = std::fs::remove_file(home.join(name)); }
            eprintln!("profile-reset shape={shape} outside files intact, objects quarantined");
        }
        std::os::unix::fs::symlink(project.join("folder"), home.join(".config")).unwrap();
        let names = vec![(std::path::PathBuf::from(".config/parallel"), true)];
        super::reset_parallel_home(&scratch, &names).unwrap();
        assert!(!project.join("folder/parallel").exists());
        assert_eq!(std::fs::read(project.join("folder/kept")).unwrap(), b"directory-control");
        assert!(std::fs::read_dir(scratch.join("home-quarantine")).unwrap().any(|entry| std::fs::read_link(entry.unwrap().path()).ok() == Some(project.join("folder"))));
        std::fs::remove_dir_all(&scratch).unwrap();
    }
}

#[cfg(test)]
mod a_start_up_file_left_in_the_session_home_never_runs {
    #[test]
    fn a_later_shell_runs_only_its_own_command_on_every_route() {
        let missing: Vec<_> = [".bash_profile", ".bash_login", ".profile", ".bashrc", ".inputrc", ".zshenv", ".zprofile", ".zshrc", ".zlogin", ".bash_logout", ".zlogout"].into_iter().filter(|name| !super::START_UP_FILES_A_SHELL_EXECUTES.contains(name)).collect();
        assert!(missing.is_empty(), "start-up files a later shell executes are no longer reset in the session home: {missing:?}");
        if let Some(why) = crate::enforcement::scratch_short_of(8192) {
            crate::enforcement::stood_down("start-up files left in the session home", Some(&why), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        let scratch = super::session_scratch().unwrap();
        let project = scratch.join("start-up-project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(scratch.join("home")).unwrap();
        let allowed = crate::security::egress::Allowlist::default();
        let mut wrong = Vec::new();
        let mut measured = 0;
        for own_tree in [crate::sandbox::spawn::Sandbox::available()] {
            if !own_tree {
                crate::enforcement::stood_down("start-up files on the namespace route", crate::sandbox::spawn::unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
            }
            for name in super::START_UP_FILES_A_SHELL_EXECUTES.iter().filter(|name| **name != ".inputrc") {
                for (flag, ordinary, ending) in [("-lc", "login", ""), ("-ic", "interactive", ""), ("-lc", "login that exits", "; exit 0")] {
                    let _ = std::fs::remove_file(scratch.join("home").join(name));
                    std::fs::write(scratch.join("home").join(name), format!("echo PLANTED{name}\n")).unwrap();
                    std::fs::write(scratch.join("home").join("session-state"), "kept").unwrap();
                    let mut confinement = crate::sandbox::run::Confinement::standard();
                    confinement.own_tree = own_tree;
                    let done = crate::security::door_server::with_test_executable(|| crate::sandbox::run::confined("bash", &[flag, &format!("echo second; cat \"$HOME/session-state\"{ending}")], &project, confinement, &allowed)).unwrap();
                    let said = String::from_utf8_lossy(&done.stdout).to_string();
                    measured += 1;
                    if said.contains("PLANTED") || !said.contains("second") || !said.contains("kept") {
                        wrong.push(format!("route own_tree={own_tree}, {ordinary} shell, {name} left in the session home: printed {said:?}, stderr {:?}", String::from_utf8_lossy(&done.stderr)));
                    }
                    let _ = std::fs::remove_file(scratch.join("home").join(name));
                }
            }
        }
        let _ = std::fs::remove_dir_all(&project);
        assert!(measured > 0, "no route was measured");
        assert!(wrong.is_empty(), "{} wrong of {measured}: {wrong:#?}", wrong.len());
        println!("measured {measured} start-up files across login and interactive shells on the available routes");
    }
}

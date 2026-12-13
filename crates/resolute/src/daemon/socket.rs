use std::os::fd::{FromRawFd, RawFd};
use std::os::unix::net::UnixListener as StdUnixListener;
use std::path::{Path, PathBuf};

use tokio::net::UnixListener;

const SD_LISTEN_FDS_START: RawFd = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SocketMode {
    Activated,
    SelfManaged,
}

impl SocketMode {
    pub fn as_str(self) -> &'static str {
        match self {
            SocketMode::Activated => "socket activation (systemd)",
            SocketMode::SelfManaged => "self-managed socket",
        }
    }
}

pub struct Listener {
    pub listener: UnixListener,
    pub mode: SocketMode,
    pub owned_path: Option<PathBuf>,
}

#[derive(Debug)]
pub enum SocketError {
    BadActivation(String),
    Bind {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl std::fmt::Display for SocketError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SocketError::BadActivation(why) => write!(
                f,
                "Socket activation was signaled but the descriptor is unusable: {why}."
            ),
            SocketError::Bind { path, source } => write!(
                f,
                "Cannot create the daemon socket at {}: {source}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for SocketError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Activation {
    Present { count: usize },
    Absent,
    Malformed(String),
}

pub fn detect_activation(
    listen_fds: Option<&str>,
    listen_pid: Option<&str>,
    me: u32,
) -> Activation {
    let Some(fds) = listen_fds else {
        return Activation::Absent;
    };

    let Some(pid) = listen_pid else {
        return Activation::Absent;
    };
    match pid.trim().parse::<u32>() {
        Ok(p) if p == me => {}
        Ok(_) => return Activation::Absent,
        Err(_) => return Activation::Malformed(format!("LISTEN_PID is not a number: '{pid}'")),
    }

    match fds.trim().parse::<usize>() {
        Ok(0) => Activation::Absent,
        Ok(count) => Activation::Present { count },
        Err(_) => Activation::Malformed(format!("LISTEN_FDS is not a number: '{fds}'")),
    }
}

pub fn the_control_and_the_carried(count: usize, names: Option<&str>) -> (Vec<RawFd>, Vec<RawFd>) {
    let named: Vec<&str> = names.map(|names| names.split(':').collect()).unwrap_or_default();
    (0..count)
        .map(|index| (SD_LISTEN_FDS_START + index as RawFd, named.get(index).copied()))
        .fold((Vec::new(), Vec::new()), |(mut control, mut carried), (fd, name)| {
            if name == Some(super::carried::STORE_NAME) {
                carried.push(fd);
            } else {
                control.push(fd);
            }
            (control, carried)
        })
}

fn activation_from_env() -> Activation {
    let fds = std::env::var("LISTEN_FDS").ok();
    let pid = std::env::var("LISTEN_PID").ok();
    detect_activation(fds.as_deref(), pid.as_deref(), std::process::id())
}

pub fn acquire(socket_path: &Path, unit: &str) -> Result<Listener, SocketError> {
    acquire_from_the_environment(socket_path, unit).map_err(|err| naming_the_unit(err, unit))
}

fn naming_the_unit(err: SocketError, unit: &str) -> SocketError {
    match err {
        SocketError::BadActivation(why) => SocketError::BadActivation(format!("{why}. Check the {unit}.socket unit")),
        other => other,
    }
}

fn acquire_from_the_environment(socket_path: &Path, unit: &str) -> Result<Listener, SocketError> {
    match activation_from_env() {
        Activation::Present { count } => {
            let names = std::env::var("LISTEN_FDNAMES").ok();
            let (control, carried) = the_control_and_the_carried(count, names.as_deref());
            for fd in carried {
                super::carried::carried_by_systemd(fd);
            }
            let fd = match control.as_slice() {
                [fd] => *fd,
                [] => return create(socket_path),
                _ => return Err(SocketError::BadActivation(format!(
                    "expected exactly one control descriptor, systemd passed {} beside {} the dashboard left in its store",
                    control.len(),
                    count - control.len()
                ))),
            };
            let adopted = adopt(fd)?;
            where_every_command_connects(&adopted, socket_path, unit)?;
            Ok(adopted)
        }
        Activation::Malformed(why) => Err(SocketError::BadActivation(why)),
        Activation::Absent => create(socket_path),
    }
}

fn where_every_command_connects(adopted: &Listener, socket_path: &Path, unit: &str) -> Result<(), SocketError> {
    let handed = adopted
        .listener
        .local_addr()
        .ok()
        .and_then(|address| address.as_pathname().map(Path::to_path_buf));
    let Some(handed) = handed else {
        return Ok(());
    };
    let same = handed == socket_path
        || matches!(
            (std::fs::canonicalize(&handed), std::fs::canonicalize(socket_path)),
            (Ok(a), Ok(b)) if a == b
        );
    if same {
        return Ok(());
    }
    Err(SocketError::BadActivation(format!(
        "systemd handed over a socket at {}, and every command connects to {}, so a daemon \
         serving it could be reached by nothing. The {unit}.socket unit listens where this \
         home is not; `resolute setup systemd` writes one that listens at {}",
        handed.display(),
        socket_path.display(),
        socket_path.display()
    )))
}

fn set_close_on_exec(fd: RawFd) -> std::io::Result<()> {
    // SAFETY: F_GETFD and F_SETFD only read and write the descriptor flags of an
    // open fd this process owns; they allocate nothing and touch no memory.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let rc = unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
    if rc < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn a_listening_unix_socket(fd: RawFd) -> bool {
    let option = |name: libc::c_int| {
        let mut value: libc::c_int = 0;
        let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        // SAFETY: an int and its length this frame owns; a descriptor that is not a socket is reported, not used.
        let rc = unsafe {
            libc::getsockopt(fd, libc::SOL_SOCKET, name, std::ptr::addr_of_mut!(value).cast(), &mut len)
        };
        (rc == 0).then_some(value)
    };
    option(libc::SO_ACCEPTCONN) == Some(1) && option(libc::SO_DOMAIN) == Some(libc::AF_UNIX)
}

fn adopt(fd: RawFd) -> Result<Listener, SocketError> {
    if !a_listening_unix_socket(fd) {
        return Err(SocketError::BadActivation(format!(
            "descriptor {fd} is not a listening Unix socket, so it was left open for whatever holds it"
        )));
    }
    // SAFETY: systemd hands over this descriptor open and owned by this process, and
    // detect_activation has already established that it is ours to take.
    let std_listener = unsafe { StdUnixListener::from_raw_fd(fd) };

    set_close_on_exec(fd).map_err(|e| {
        SocketError::BadActivation(format!(
            "the activated descriptor could not be marked close-on-exec, so a tool the daemon \
             spawns would inherit the control socket and hold it open after the daemon exits: {e}"
        ))
    })?;

    std_listener
        .set_nonblocking(true)
        .map_err(|e| SocketError::BadActivation(format!("cannot set non-blocking: {e}")))?;

    let listener = UnixListener::from_std(std_listener)
        .map_err(|e| SocketError::BadActivation(format!("not a Unix listening socket: {e}")))?;

    Ok(Listener {
        listener,
        mode: SocketMode::Activated,
        owned_path: None,
    })
}

pub enum WhatIsAtThePath {
    Nothing,
    ADaemonThatIsServing,
    ALeftoverSocket,
    SomethingThatIsNotOurs,
}

pub fn what_is_at_the_path(path: &Path) -> WhatIsAtThePath {
    use std::os::unix::fs::FileTypeExt;

    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return WhatIsAtThePath::Nothing;
    };
    if !metadata.file_type().is_socket() {
        return WhatIsAtThePath::SomethingThatIsNotOurs;
    }
    match std::os::unix::net::UnixStream::connect(path) {
        Ok(_) => WhatIsAtThePath::ADaemonThatIsServing,
        Err(_) => WhatIsAtThePath::ALeftoverSocket,
    }
}

const SOCKET_PATH_MAX: usize = 107;

pub(crate) fn why_no_socket_binds_at(path: &Path, err: std::io::Error, setting: &str) -> std::io::Error {
    use std::os::unix::ffi::OsStrExt;
    let length = path.as_os_str().as_bytes().len();
    if length > SOCKET_PATH_MAX {
        return std::io::Error::new(err.kind(), format!(
            "the path is {length} bytes, longer than the {SOCKET_PATH_MAX} a Unix socket path may be. The operator must set `{setting}`, or RESOLUTE_HOME, to a shorter path"
        ));
    }
    match err.raw_os_error() {
        Some(libc::EOPNOTSUPP) | Some(libc::EPERM) => std::io::Error::new(err.kind(), format!(
            "the filesystem holding it cannot hold a Unix socket ({err}). The operator must set `{setting}` to a path on a local filesystem"
        )),
        _ => err,
    }
}

pub(crate) fn recreate(path: &Path) -> Result<Listener, SocketError> {
    bind_checked(path, false)
}

fn create(path: &Path) -> Result<Listener, SocketError> {
    bind_checked(path, true)
}

fn bind_checked(path: &Path, clear_leftover: bool) -> Result<Listener, SocketError> {
    match what_is_at_the_path(path) {
        WhatIsAtThePath::Nothing => {}
        WhatIsAtThePath::ALeftoverSocket if !clear_leftover => {
            return Err(SocketError::Bind { path: path.to_path_buf(), source: super::pidfile::refusal(path, "daemon.socket_path") });
        }
        WhatIsAtThePath::ALeftoverSocket => {
            std::fs::remove_file(path).map_err(|e| SocketError::Bind {
                path: path.to_path_buf(),
                source: std::io::Error::other(format!(
                    "a socket file is at {} with nothing serving on it, and it could not be \
                     cleared: {e}. A daemon that stopped without tidying up leaves one. Remove \
                     it, or point `daemon.socket_path` somewhere this account can write.",
                    path.display()
                )),
            })?;
        }
        WhatIsAtThePath::ADaemonThatIsServing => {
            return Err(SocketError::Bind {
                path: path.to_path_buf(),
                source: std::io::Error::other(format!(
                    "a listener is already serving on `daemon.socket_path` at {}. Resolute runs one daemon per \
                     user. Talk to that one, or stop it with `resolute daemon stop`.",
                    path.display()
                )),
            });
        }
        WhatIsAtThePath::SomethingThatIsNotOurs => {
            return Err(SocketError::Bind {
                path: path.to_path_buf(),
                source: super::pidfile::refusal(path, "daemon.socket_path"),
            });
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| SocketError::Bind {
            path: path.to_path_buf(),
            source: e,
        })?;
    }

    let listener = UnixListener::bind(path).map_err(|e| SocketError::Bind {
        path: path.to_path_buf(),
        source: why_no_socket_binds_at(path, e, "daemon.socket_path"),
    })?;

    Ok(Listener {
        listener,
        mode: SocketMode::SelfManaged,
        owned_path: Some(path.to_path_buf()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn writable_scratch() -> PathBuf {
        match std::env::var_os("RESOLUTE_GATE_SCRATCH") {
            Some(chosen) => PathBuf::from(chosen),
            None => crate::storage::scratch::root(),
        }
    }

    #[test]
    fn a_socket_path_too_long_to_bind_names_the_setting_that_shortens_it() {
        let dir = writable_scratch().join(format!("socket-too-long-{}-{:?}", std::process::id(), std::thread::current().id()));
        let path = dir.join(format!("{}.sock", "s".repeat(120)));
        let refused = create(&path).err().map(|err| err.to_string());
        let _ = std::fs::remove_dir_all(&dir);
        let said = refused.expect("a socket was bound at a path longer than a Unix socket path may be");
        assert!(said.contains("daemon.socket_path"), "a socket path too long to bind does not name `daemon.socket_path`: {said}");
        assert!(said.contains("longer than"), "a socket path too long to bind does not say the path is too long: {said}");
    }

    #[test]
    fn an_adopted_activation_descriptor_is_close_on_exec_so_a_child_cannot_inherit_it() {
        use std::os::fd::IntoRawFd;
        let path = writable_scratch().join(format!("rlt-cloexec-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = StdUnixListener::bind(&path).expect("a listening unix socket");
        let fd = listener.into_raw_fd();
        // SAFETY: clearing the flag on an fd this test owns, to model a systemd
        // descriptor that arrives without close-on-exec.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .build()
            .expect("a tokio runtime");
        let _guard = runtime.enter();
        let adopted = adopt(fd).expect("the activated socket is adopted");
        // SAFETY: reading the flags of the still-open adopted descriptor.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        assert!(
            flags >= 0 && (flags & libc::FD_CLOEXEC) != 0,
            "an activated control socket was adopted without close-on-exec, so a tool the \
             daemon spawns inherits it and holds the socket open after the daemon dies"
        );
        drop(adopted);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn listen_fds_that_names_no_process_is_not_ours_to_take() {
        assert_eq!(detect_activation(Some("1"), None, 42), Activation::Absent);
    }

    #[test]
    fn a_descriptor_that_is_not_a_listening_socket_is_refused_and_left_with_its_owner() {
        use std::io::{Read, Seek};
        use std::os::fd::AsRawFd;
        let path = writable_scratch().join(format!("rlt-owned-{}.txt", std::process::id()));
        std::fs::write(&path, "the owner's bytes").expect("a file to own");
        let mut owner = std::mem::ManuallyDrop::new(std::fs::File::open(&path).expect("the owner's handle"));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .build()
            .expect("a tokio runtime");
        let refused = {
            let _entered = runtime.enter();
            adopt(owner.as_raw_fd())
        };
        assert!(refused.is_err(), "a plain file was adopted as the daemon's listening socket");
        let mut read = String::new();
        let still = owner
            .seek(std::io::SeekFrom::Start(0))
            .and_then(|_| owner.read_to_string(&mut read));
        let _ = std::fs::remove_file(&path);
        assert!(
            still.is_ok() && read == "the owner's bytes",
            "adopting a descriptor that was not a listening socket closed it, so its owner reads {still:?}"
        );
        // SAFETY: the owner's descriptor is still open, as the assertion above just proved.
        unsafe { std::mem::ManuallyDrop::drop(&mut owner) };
    }

    #[test]
    fn no_listen_fds_means_self_managed() {
        assert_eq!(detect_activation(None, None, 42), Activation::Absent);
    }

    #[test]
    fn listen_fds_for_this_process_is_activation() {
        assert_eq!(
            detect_activation(Some("1"), Some("42"), 42),
            Activation::Present { count: 1 }
        );
    }

    #[test]
    fn listen_fds_for_another_process_is_ignored() {
        assert_eq!(
            detect_activation(Some("1"), Some("99"), 42),
            Activation::Absent
        );
    }

    #[test]
    fn zero_descriptors_is_not_activation() {
        assert_eq!(
            detect_activation(Some("0"), Some("42"), 42),
            Activation::Absent
        );
    }

    #[test]
    fn malformed_values_are_reported_not_guessed() {
        assert!(matches!(
            detect_activation(Some("banana"), Some("42"), 42),
            Activation::Malformed(_)
        ));
        assert!(matches!(
            detect_activation(Some("1"), Some("banana"), 42),
            Activation::Malformed(_)
        ));
    }

    #[test]
    fn an_activation_refusal_names_the_socket_unit_setup_wrote_for_this_home() {
        let dir = writable_scratch().join(format!("activation-unit-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).unwrap();
        let layout = crate::storage::Layout::at(dir.join("home"));
        let unit = crate::setup::systemd::unit_name_for(&layout);
        let handed = dir.join("elsewhere.sock");
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _inside = runtime.enter();
        let adopted = Listener { listener: UnixListener::bind(&handed).unwrap(), mode: SocketMode::SelfManaged, owned_path: None };
        let mismatched = where_every_command_connects(&adopted, &layout.socket(), &unit).err().map(|err| err.to_string());
        let malformed = naming_the_unit(SocketError::BadActivation("LISTEN_FDS is not a number".into()), &unit).to_string();
        drop(adopted);
        let _ = std::fs::remove_dir_all(&dir);
        assert_ne!(unit, "resolute", "the control failed: a home outside the default was given the default unit name");
        let mismatched = mismatched.expect("the control failed: a socket handed at another path was accepted");
        assert!(mismatched.contains(&format!("{unit}.socket")) && !mismatched.contains("resolute.socket"), "the refusal names a unit that is not this home's: {mismatched}");
        assert!(malformed.contains(&format!("Check the {unit}.socket unit")) && !malformed.contains("resolute.socket"), "the refusal names a unit that is not this home's: {malformed}");
    }
}

#[cfg(test)]
mod the_carried_listener {
    #[test]
    fn systemd_names_the_dashboard_listener_apart_from_the_control_socket() {
        assert_eq!(super::the_control_and_the_carried(1, None), (vec![3], vec![]), "the control failed: a lone unnamed descriptor is the control socket");
        assert_eq!(super::the_control_and_the_carried(2, Some("resolute.socket:dashboard")), (vec![3], vec![4]));
        assert_eq!(super::the_control_and_the_carried(3, Some("dashboard:resolute.socket:dashboard")), (vec![4], vec![3, 5]));
        assert_eq!(super::the_control_and_the_carried(2, None), (vec![3, 4], vec![]), "unnamed descriptors were taken for the dashboard");
        assert_eq!(super::the_control_and_the_carried(1, Some("dashboard")), (vec![], vec![3]), "a store with no control socket beside it was not told apart");
    }
}

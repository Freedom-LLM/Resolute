use std::net::{IpAddr, SocketAddr, TcpListener};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

pub const HANDED_VAR: &str = "RESOLUTE_DASHBOARD_LISTENERS";

pub const STORE_NAME: &str = "dashboard";

pub const LISTENING_FILE: &str = "dashboard-listening";

pub const RESTARTING_FILE: &str = "dashboard-restart";

pub const A_RESTART_IS_STALE_AFTER: Duration = Duration::from_secs(3600);

static HELD: Mutex<Vec<TcpListener>> = Mutex::new(Vec::new());

#[cfg(not(test))]
static CARRIED: Mutex<Vec<TcpListener>> = Mutex::new(Vec::new());

#[cfg(not(test))]
fn with_carried<T>(work: impl FnOnce(&mut Vec<TcpListener>) -> T) -> T {
    work(&mut locked(&CARRIED))
}

#[cfg(test)]
thread_local! {
    static CARRIED_IN_THIS_TEST: std::cell::RefCell<Vec<TcpListener>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
fn with_carried<T>(work: impl FnOnce(&mut Vec<TcpListener>) -> T) -> T {
    CARRIED_IN_THIS_TEST.with(|held| work(&mut held.borrow_mut()))
}

#[cfg(test)]
pub(crate) fn carry_for_a_test(listener: TcpListener) {
    with_carried(|carried| carried.push(listener));
}

static NOTIFY: Mutex<Option<std::ffi::OsString>> = Mutex::new(None);

static PENDING: Mutex<Vec<TcpListener>> = Mutex::new(Vec::new());

fn locked<T>(held: &'static Mutex<T>) -> std::sync::MutexGuard<'static, T> {
    held.lock().unwrap_or_else(|why| why.into_inner())
}

fn socket_option(fd: RawFd, level: libc::c_int, name: libc::c_int) -> Option<libc::c_int> {
    let mut value: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: an int and its length this frame owns; a descriptor that is not a socket is reported, not used.
    let rc = unsafe { libc::getsockopt(fd, level, name, std::ptr::addr_of_mut!(value).cast(), &mut len) };
    (rc == 0).then_some(value)
}

pub fn a_listening_tcp_socket(fd: RawFd) -> bool {
    socket_option(fd, libc::SOL_SOCKET, libc::SO_ACCEPTCONN) == Some(1)
        && socket_option(fd, libc::SOL_SOCKET, libc::SO_TYPE) == Some(libc::SOCK_STREAM)
        && matches!(socket_option(fd, libc::SOL_SOCKET, libc::SO_DOMAIN), Some(libc::AF_INET | libc::AF_INET6))
}

fn close_on_exec(fd: RawFd, close: bool) -> std::io::Result<()> {
    // SAFETY: F_GETFD and F_SETFD only read and write the descriptor flags of an open fd; they touch no memory.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let wanted = if close { flags | libc::FD_CLOEXEC } else { flags & !libc::FD_CLOEXEC };
    // SAFETY: as above.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, wanted) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn adopt(fd: RawFd) -> Option<TcpListener> {
    if !a_listening_tcp_socket(fd) || close_on_exec(fd, true).is_err() {
        return None;
    }
    // SAFETY: the descriptor was handed to this process as a dashboard listener and was just checked to be a
    // listening TCP socket; nothing else in this process owns it.
    Some(unsafe { TcpListener::from_raw_fd(fd) })
}

pub fn take_what_was_handed() {
    let handed = std::env::var(HANDED_VAR).ok();
    let notify = std::env::var_os("NOTIFY_SOCKET");
    // SAFETY: called first thing in main, before any thread exists, so nothing reads the environment concurrently.
    unsafe {
        std::env::remove_var(HANDED_VAR);
        std::env::remove_var("NOTIFY_SOCKET");
    }
    *locked(&NOTIFY) = notify;
    let Some(handed) = handed else { return };
    if !a_restart_asked_for(std::env::args().skip(1)) {
        return;
    }
    let adopted: Vec<TcpListener> = handed
        .split(',')
        .filter_map(|word| word.trim().parse::<RawFd>().ok())
        .filter(|fd| *fd > 2)
        .filter_map(adopt)
        .collect();
    locked(&PENDING).extend(adopted);
}

pub fn keep_what_the_daemon_handed(daemon: Option<u32>) {
    let handed: Vec<TcpListener> = locked(&PENDING).drain(..).collect();
    if handed_by_the_daemon(std::os::unix::process::parent_id(), daemon) {
        with_carried(|carried| carried.extend(handed));
    }
}

pub fn a_restart_asked_for(args: impl Iterator<Item = String>) -> bool {
    let args: Vec<String> = args.collect();
    args.windows(2).any(|pair| pair[0] == "daemon" && pair[1] == "restart")
}

pub fn handed_by_the_daemon(parent: u32, daemon: Option<u32>) -> bool {
    daemon.is_some_and(|daemon| daemon == parent && parent > 1)
}

pub fn carried_by_systemd(fd: RawFd) {
    match adopt(fd) {
        Some(listener) => with_carried(|carried| carried.push(listener)),
        // SAFETY: systemd handed this descriptor to this process under the dashboard's name and it is not a listening TCP socket, so nothing here owns it and closing it keeps it out of every tool.
        None => unsafe {
            libc::close(fd);
        },
    }
}

pub fn let_the_handed_go() {
    with_carried(Vec::clear);
}

pub fn carried_addresses() -> Vec<SocketAddr> {
    with_carried(|carried| carried.iter().filter_map(|listener| listener.local_addr().ok()).collect())
}

pub fn take_carried(at: SocketAddr) -> Option<TcpListener> {
    with_carried(|carried| {
        let index = carried.iter().position(|listener| listener.local_addr().is_ok_and(|held| held == at))?;
        Some(carried.swap_remove(index))
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listen {
    Carried(SocketAddr),
    Exactly(u16),
    AsConfigured,
}

pub fn where_to_listen(answers_on: &[IpAddr], asked: Option<u16>, carried: &[SocketAddr], held_before: &[SocketAddr]) -> Listen {
    let on_this_bind = |at: &&SocketAddr| answers_on.contains(&at.ip());
    if let Some(port) = asked {
        return carried
            .iter()
            .filter(on_this_bind)
            .find(|at| port == 0 || at.port() == port)
            .map_or(Listen::AsConfigured, |at| Listen::Carried(*at));
    }
    if let Some(at) = carried.iter().find(on_this_bind) {
        return Listen::Carried(*at);
    }
    held_before
        .iter()
        .find(on_this_bind)
        .or_else(|| held_before.first())
        .map_or(Listen::AsConfigured, |at| Listen::Exactly(at.port()))
}

pub fn not_back_where_it_was(bind: &str, port: u16, why: &std::io::Error) -> String {
    format!(
        "before the restart the dashboard listened on {bind}:{port}, and that port cannot be bound now ({why}). \
         After a restart the dashboard comes back only where its open pages are waiting, so it did not move to \
         another port, where a page left open would ask whatever took this one. The operator frees {bind}:{port} \
         (inspect it with `ss -ltnp`) and runs `resolute daemon restart`, or sets `dashboard.port`."
    )
}

pub fn hold_for_the_restart(listener: &TcpListener) {
    if let Ok(copy) = listener.try_clone() {
        let fd = copy.as_raw_fd();
        locked(&HELD).push(copy);
        let _ = tell_systemd(&format!("FDSTORE=1\nFDNAME={STORE_NAME}\n"), Some(fd));
    }
}

pub const SYSTEMD_ANSWERS_WITHIN: Duration = Duration::from_secs(5);

pub fn systemd_has_heard_everything() -> bool {
    let mut ends = [0 as RawFd; 2];
    // SAFETY: pipe2 fills the two descriptors of an array this frame owns.
    if unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return false;
    }
    // SAFETY: both descriptors were just made by pipe2 and nothing else owns them.
    let (read, write) = unsafe { (std::os::fd::OwnedFd::from_raw_fd(ends[0]), std::os::fd::OwnedFd::from_raw_fd(ends[1])) };
    if tell_systemd("BARRIER=1\n", Some(write.as_raw_fd())).is_err() {
        return false;
    }
    drop(write);
    let mut waiting = libc::pollfd { fd: read.as_raw_fd(), events: 0, revents: 0 };
    let deadline = std::time::Instant::now() + SYSTEMD_ANSWERS_WITHIN;
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return false;
        }
        // SAFETY: one pollfd this frame owns, for a descriptor it holds open.
        let ready = unsafe { libc::poll(&mut waiting, 1, left.as_millis().min(i32::MAX as u128) as libc::c_int) };
        if ready > 0 {
            return waiting.revents & libc::POLLHUP != 0;
        }
        if ready < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return false;
        }
    }
}

pub fn hold_only(listeners: &[&TcpListener]) {
    locked(&HELD).clear();
    if tell_systemd(&format!("FDSTOREREMOVE=1\nFDNAME={STORE_NAME}\n"), None).is_ok() && notify_path().is_some() {
        systemd_has_heard_everything();
    }
    for listener in listeners {
        hold_for_the_restart(listener);
    }
}

pub fn holds_every_loopback(port: u16) -> bool {
    let held: Vec<SocketAddr> = locked(&HELD).iter().filter_map(|listener| listener.local_addr().ok()).filter(|at| at.port() == port).collect();
    let covers = |v6: bool| held.iter().any(|at| at.is_ipv6() == v6 && (at.ip().is_loopback() || at.ip().is_unspecified()));
    covers(false) && covers(true)
}

pub fn let_go_of_the_carried_port(port: u16) {
    locked(&HELD).retain(|listener| !listener.local_addr().is_ok_and(|at| at.port() == port));
}

pub struct Handed {
    _held_until_the_child_starts: Vec<TcpListener>,
}

pub fn hand_to(command: &mut std::process::Command) -> Handed {
    use std::os::unix::process::CommandExt;
    let copies: Vec<TcpListener> = locked(&HELD).iter().filter_map(|listener| listener.try_clone().ok()).collect();
    if copies.is_empty() {
        command.env_remove(HANDED_VAR);
        return Handed { _held_until_the_child_starts: copies };
    }
    let fds: Vec<RawFd> = copies.iter().map(AsRawFd::as_raw_fd).collect();
    command.env(HANDED_VAR, fds.iter().map(RawFd::to_string).collect::<Vec<_>>().join(","));
    // SAFETY: fcntl is async-signal-safe; between fork and exec it clears close-on-exec on descriptors this
    // process keeps open until the spawn returns, in the child only.
    unsafe {
        command.pre_exec(move || {
            for fd in &fds {
                close_on_exec(*fd, false)?;
            }
            Ok(())
        });
    }
    Handed { _held_until_the_child_starts: copies }
}

pub fn remember_where(root: &Path, listening: &[SocketAddr]) -> std::io::Result<()> {
    let text: String = listening.iter().map(|at| format!("{} {}\n", at.ip(), at.port())).collect();
    crate::storage::atomic::write_replace(
        &root.join(LISTENING_FILE),
        text.as_bytes(),
        crate::storage::perms::Policy::default(),
        crate::storage::perms::Class::Private,
    )
}

fn opened_without_following(path: &Path, write: bool) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().read(true).write(write).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)
}

pub fn a_restart_begins(root: &Path) -> std::io::Result<()> {
    match std::fs::rename(root.join(LISTENING_FILE), root.join(RESTARTING_FILE)) {
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(why) => Err(why),
        Ok(()) => opened_without_following(&root.join(RESTARTING_FILE), true).and_then(|record| record.set_modified(std::time::SystemTime::now())).inspect_err(|_| a_restart_did_not_happen(root)),
    }
}

pub fn a_restart_of(running: Option<u32>, root: &Path) -> std::io::Result<()> {
    match running {
        Some(_) => a_restart_begins(root),
        None => Ok(()),
    }
}

pub fn a_restart_did_not_happen(root: &Path) {
    if !root.join(LISTENING_FILE).exists() {
        let _ = std::fs::rename(root.join(RESTARTING_FILE), root.join(LISTENING_FILE));
    }
}

pub fn no_dashboard_listens_yet(root: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(root.join(LISTENING_FILE)) {
        Err(why) if why.kind() != std::io::ErrorKind::NotFound => Err(why),
        _ => Ok(()),
    }
}

pub fn the_restart_came_back(root: &Path) {
    let _ = std::fs::remove_file(root.join(RESTARTING_FILE));
}

fn parse_held(text: &str) -> Vec<SocketAddr> {
    text.lines()
        .filter_map(|line| {
            let (ip, port) = line.trim().split_once(' ')?;
            Some(SocketAddr::new(ip.parse().ok()?, port.parse().ok()?))
        })
        .collect()
}

pub fn held_before_a_restart(root: &Path) -> Vec<SocketAddr> {
    use std::io::Read;
    let path: PathBuf = root.join(RESTARTING_FILE);
    let Ok(file) = opened_without_following(&path, false) else { return Vec::new() };
    let fresh = file.metadata().ok().filter(std::fs::Metadata::is_file).and_then(|found| found.modified().ok()).and_then(|at| at.elapsed().ok()).is_some_and(|age| age < A_RESTART_IS_STALE_AFTER);
    if !fresh {
        let _ = std::fs::remove_file(&path);
        return Vec::new();
    }
    let mut text = String::new();
    match file.take(4096).read_to_string(&mut text) {
        Ok(_) => parse_held(&text),
        Err(_) => Vec::new(),
    }
}

fn tell_systemd(state: &str, fd: Option<RawFd>) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let Some(path) = notify_path() else { return Ok(()) };
    let bytes = path.as_bytes();
    // SAFETY: an all-zero sockaddr_un is valid before its family and path are filled.
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.is_empty() || bytes.len() >= address.sun_path.len() {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
    }
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (slot, byte) in address.sun_path.iter_mut().zip(bytes) {
        *slot = *byte as libc::c_char;
    }
    if bytes[0] == b'@' {
        address.sun_path[0] = 0;
    }
    let length = (std::mem::size_of::<libc::sa_family_t>() + bytes.len()) as libc::socklen_t;
    // SAFETY: socket creates a new descriptor and borrows no memory.
    let socket = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
    if socket < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: socket is a fresh descriptor and this is its only owner.
    let _owned = unsafe { std::os::fd::OwnedFd::from_raw_fd(socket) };
    let mut iov = libc::iovec { iov_base: state.as_ptr() as *mut libc::c_void, iov_len: state.len() };
    // SAFETY: CMSG_SPACE only computes a length from its argument.
    let space = unsafe { libc::CMSG_SPACE(std::mem::size_of::<RawFd>() as u32) } as usize;
    let mut control = vec![0u8; space];
    // SAFETY: an all-zero msghdr is valid before its fields are filled.
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_name = std::ptr::addr_of_mut!(address).cast();
    message.msg_namelen = length;
    message.msg_iov = &mut iov;
    message.msg_iovlen = 1;
    if let Some(fd) = fd {
        message.msg_control = control.as_mut_ptr().cast();
        message.msg_controllen = space as _;
        // SAFETY: msg_control points at a buffer of CMSG_SPACE bytes for one descriptor, so the first header
        // and its data fit inside it.
        unsafe {
            let header = libc::CMSG_FIRSTHDR(&message);
            (*header).cmsg_level = libc::SOL_SOCKET;
            (*header).cmsg_type = libc::SCM_RIGHTS;
            (*header).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<RawFd>() as u32) as _;
            std::ptr::write_unaligned(libc::CMSG_DATA(header).cast::<RawFd>(), fd);
        }
    }
    // SAFETY: every pointer in message names memory this frame owns for the duration of the call.
    if unsafe { libc::sendmsg(socket, &message, libc::MSG_NOSIGNAL) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(test))]
fn notify_path() -> Option<std::ffi::OsString> {
    locked(&NOTIFY).clone()
}

#[cfg(test)]
thread_local! {
    static NOTIFY_IN_THIS_TEST: std::cell::RefCell<Option<std::ffi::OsString>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn notify_path() -> Option<std::ffi::OsString> {
    NOTIFY_IN_THIS_TEST.with(|held| held.borrow().clone())
}

#[cfg(test)]
pub(crate) fn notify_at_for_a_test(path: Option<std::ffi::OsString>) {
    NOTIFY_IN_THIS_TEST.with(|held| *held.borrow_mut() = path);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> SocketAddr {
        text.parse().unwrap()
    }

    #[test]
    fn a_restart_listens_where_it_listened_and_never_walks() {
        let loopback = ["127.0.0.1".parse().unwrap()];
        assert_eq!(where_to_listen(&loopback, None, &[at("127.0.0.1:1777")], &[]), Listen::Carried(at("127.0.0.1:1777")), "a carried listener was not taken back");
        assert_eq!(where_to_listen(&loopback, None, &[], &[at("127.0.0.1:1777")]), Listen::Exactly(1777), "a restart that could not carry its listener walked the range instead of holding its port");
        assert_eq!(where_to_listen(&loopback, None, &[], &[at("10.0.0.5:1779")]), Listen::Exactly(1779), "a restart that moved its bind did not keep its port, so the page cannot be told where it went");
        assert_eq!(where_to_listen(&loopback, Some(1790), &[at("127.0.0.1:1777")], &[at("127.0.0.1:1777")]), Listen::AsConfigured, "a saved dashboard.port did not move the dashboard");
        assert_eq!(where_to_listen(&loopback, Some(1777), &[at("127.0.0.1:1777")], &[]), Listen::Carried(at("127.0.0.1:1777")), "a saved port the listener already holds was bound again instead of carried");
        assert_eq!(where_to_listen(&loopback, None, &[at("10.0.0.5:1777")], &[]), Listen::AsConfigured, "a listener on another address was taken for this bind");
        assert_eq!(where_to_listen(&loopback, None, &[], &[]), Listen::AsConfigured, "the control failed: a first start did not search as configured");
    }

    #[test]
    fn a_restart_record_lasts_until_the_restart_comes_back_and_a_stale_one_is_ignored() {
        let root = crate::storage::scratch::root().join(format!("carried-record-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        remember_where(&root, &[at("127.0.0.1:1781"), at("10.0.0.5:1781")]).unwrap();
        assert!(held_before_a_restart(&root).is_empty(), "a start that follows no restart was held to the last port");
        a_restart_begins(&root).unwrap();
        assert_eq!(held_before_a_restart(&root), vec![at("127.0.0.1:1781"), at("10.0.0.5:1781")]);
        assert_eq!(held_before_a_restart(&root), vec![at("127.0.0.1:1781"), at("10.0.0.5:1781")], "reading the record used it up before any bind on it succeeded");
        the_restart_came_back(&root);
        assert!(held_before_a_restart(&root).is_empty(), "a restart record outlived the restart that came back on it");
        remember_where(&root, &[at("127.0.0.1:1781")]).unwrap();
        a_restart_begins(&root).unwrap();
        a_restart_did_not_happen(&root);
        assert!(held_before_a_restart(&root).is_empty(), "a restart that did not happen left a record that holds a plain start");
        a_restart_begins(&root).unwrap();
        assert_eq!(held_before_a_restart(&root), vec![at("127.0.0.1:1781")], "a restart that did not happen lost the port for the next restart");
        the_restart_came_back(&root);
        remember_where(&root, &[at("127.0.0.1:1781")]).unwrap();
        let long_ago = std::time::SystemTime::now() - A_RESTART_IS_STALE_AFTER - Duration::from_secs(5);
        std::fs::File::options().write(true).open(root.join(LISTENING_FILE)).unwrap().set_modified(long_ago).unwrap();
        a_restart_begins(&root).unwrap();
        assert_eq!(held_before_a_restart(&root), vec![at("127.0.0.1:1781")], "a restart of a daemon that had listened for longer than the staleness bound was not held to its port");
        the_restart_came_back(&root);
        remember_where(&root, &[at("127.0.0.1:1781")]).unwrap();
        a_restart_begins(&root).unwrap();
        let old = std::time::SystemTime::now() - A_RESTART_IS_STALE_AFTER - Duration::from_secs(5);
        std::fs::File::options().write(true).open(root.join(RESTARTING_FILE)).unwrap().set_modified(old).unwrap();
        assert!(held_before_a_restart(&root).is_empty(), "a stale restart record held a fresh start to an old port");
        assert!(!root.join(RESTARTING_FILE).exists(), "a stale restart record was left to hold a later start");
        std::os::unix::fs::symlink(root.join("elsewhere"), root.join(RESTARTING_FILE)).unwrap();
        std::fs::write(root.join("elsewhere"), "127.0.0.1 1781\n").unwrap();
        assert!(held_before_a_restart(&root).is_empty(), "a restart record reached through a link was followed");
        use std::os::unix::fs::PermissionsExt;
        remember_where(&root, &[at("127.0.0.1:1781")]).unwrap();
        assert_eq!(std::fs::metadata(root.join(LISTENING_FILE)).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn received(systemd: &std::os::unix::net::UnixDatagram) -> (String, Option<RawFd>) {
        let mut buffer = [0u8; 256];
        let mut space = [0u8; 64];
        let mut iov = libc::iovec { iov_base: buffer.as_mut_ptr().cast(), iov_len: buffer.len() };
        // SAFETY: an all-zero msghdr is valid before its fields are filled.
        let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
        message.msg_iov = &mut iov;
        message.msg_iovlen = 1;
        message.msg_control = space.as_mut_ptr().cast();
        message.msg_controllen = space.len() as _;
        // SAFETY: every pointer in message names a buffer this frame owns.
        let read = unsafe { libc::recvmsg(std::os::fd::AsRawFd::as_raw_fd(systemd), &mut message, 0) };
        assert!(read > 0, "systemd heard nothing: {}", std::io::Error::last_os_error());
        // SAFETY: the kernel filled msg_control; CMSG_FIRSTHDR reads only within msg_controllen.
        let passed = unsafe {
            let header = libc::CMSG_FIRSTHDR(&message);
            (!header.is_null() && (*header).cmsg_type == libc::SCM_RIGHTS).then(|| std::ptr::read_unaligned(libc::CMSG_DATA(header).cast::<RawFd>()))
        };
        (String::from_utf8_lossy(&buffer[..read as usize]).to_string(), passed)
    }

    type WhatSystemdHeard = std::thread::JoinHandle<Vec<(String, Option<RawFd>)>>;

    fn a_systemd(tag: &str, answers_after: Option<Duration>) -> (PathBuf, WhatSystemdHeard) {
        let dir = crate::storage::scratch::root().join(format!("carried-notify-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("notify");
        let systemd = std::os::unix::net::UnixDatagram::bind(&path).unwrap();
        systemd.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let worker = std::thread::spawn(move || {
            let mut said = Vec::new();
            for _ in 0..3 {
                let (text, fd) = received(&systemd);
                if text == "BARRIER=1\n" && let Some(fd) = fd {
                    match answers_after {
                        Some(after) => {
                            std::thread::sleep(after);
                            // SAFETY: the barrier descriptor was just received and nothing else owns it.
                            drop(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) });
                        }
                        None => std::thread::sleep(SYSTEMD_ANSWERS_WITHIN + Duration::from_secs(1)),
                    }
                }
                said.push((text, fd));
            }
            said
        });
        (path, worker)
    }

    #[test]
    fn the_listener_goes_into_the_systemd_store_by_name_once_the_old_one_is_gone() {
        let (path, systemd) = a_systemd("store", Some(Duration::from_millis(400)));
        notify_at_for_a_test(Some(path.into_os_string()));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let began = std::time::Instant::now();
        hold_only(&[&listener]);
        let held_for = began.elapsed();
        notify_at_for_a_test(None);
        let said = systemd.join().unwrap();
        assert_eq!(said[0], (format!("FDSTOREREMOVE=1\nFDNAME={STORE_NAME}\n"), None), "an old listener was not taken out of the store first");
        assert_eq!(said[1].0, "BARRIER=1\n", "nothing waited for systemd to let go of the old listener, so a moved bind races its copy");
        assert!(said[1].1.is_some(), "the barrier carried no descriptor for systemd to close");
        assert!(held_for >= Duration::from_millis(400), "the new listener went in before systemd had handled the removal ({held_for:?})");
        assert_eq!(said[2].0, format!("FDSTORE=1\nFDNAME={STORE_NAME}\n"));
        let stored = said[2].1.expect("no descriptor went with FDSTORE");
        assert!(a_listening_tcp_socket(stored), "what went into the store is not a listening TCP socket");
        // SAFETY: the descriptor was just received and nothing else owns it.
        let stored = unsafe { TcpListener::from_raw_fd(stored) };
        assert_eq!(stored.local_addr().unwrap().port(), port, "the store holds another listener than the dashboard's");
        let_go_of_the_carried_port(port);
    }

    #[test]
    fn a_systemd_that_never_answers_the_barrier_holds_the_start_only_for_a_bound() {
        let (path, systemd) = a_systemd("silent", None);
        notify_at_for_a_test(Some(path.into_os_string()));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let began = std::time::Instant::now();
        hold_only(&[&listener]);
        let held_for = began.elapsed();
        notify_at_for_a_test(None);
        assert!(held_for >= SYSTEMD_ANSWERS_WITHIN - Duration::from_millis(100) && held_for < SYSTEMD_ANSWERS_WITHIN + Duration::from_secs(1), "a systemd that never answered held the start for {held_for:?}, not about {SYSTEMD_ANSWERS_WITHIN:?}");
        let said = systemd.join().unwrap();
        assert_eq!(said.len(), 3, "the listener did not go into the store after the bounded wait");
        let_go_of_the_carried_port(listener.local_addr().unwrap().port());
    }

    #[test]
    fn only_a_restart_its_own_daemon_started_takes_handed_listeners() {
        let args = |line: &str| line.split(' ').map(str::to_string).collect::<Vec<_>>().into_iter();
        assert!(a_restart_asked_for(args("daemon restart")), "the control failed: the restart child did not take what its daemon handed it");
        assert!(a_restart_asked_for(args("--config c.toml daemon restart")));
        assert!(!a_restart_asked_for(args("daemon start")), "a plain start took listeners from its environment");
        assert!(!a_restart_asked_for(args("run")), "a command other than a restart took listeners from its environment");
        assert!(handed_by_the_daemon(4242, Some(4242)), "the control failed: the daemon's own restart child was refused what it was handed");
        assert!(!handed_by_the_daemon(4243, Some(4242)), "a restart whose parent is not the running daemon, such as one a tool started, kept listeners from its environment");
        assert!(!handed_by_the_daemon(4242, None), "a restart with no running daemon kept listeners from its environment");
        assert!(!handed_by_the_daemon(1, Some(1)), "a restart reparented to init kept listeners from its environment");
    }

    #[test]
    fn only_a_listening_tcp_socket_is_adopted() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        assert!(a_listening_tcp_socket(listener.as_raw_fd()), "the control failed: a listening TCP socket was not recognized");
        let connected = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        assert!(!a_listening_tcp_socket(connected.as_raw_fd()), "a connected stream was taken for a listener");
        let (unix, _other) = std::os::unix::net::UnixStream::pair().unwrap();
        assert!(!a_listening_tcp_socket(unix.as_raw_fd()), "a Unix socket was taken for a dashboard listener");
        let file = std::fs::File::open("/dev/null").unwrap();
        assert!(!a_listening_tcp_socket(file.as_raw_fd()), "a file was taken for a dashboard listener");
    }
}

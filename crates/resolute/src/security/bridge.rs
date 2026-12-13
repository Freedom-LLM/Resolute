use std::io::{Read, Write};
use std::net::TcpStream;

use super::egress::{Allowlist, Decision, Egress, decide};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Posture {
    Enforced,
    UnavailableOnThisHost,
    SetupFailed,
    OperatorDisabled,
}

impl Posture {
    pub fn enforces_egress(self) -> bool {
        self == Posture::Enforced
    }

    pub fn doctor_sentence(self) -> &'static str {
        match self {
            Posture::Enforced => {
                "enforced for tools - a tool has no direct route to the network and reaches \
                 it only through the daemon's egress bridge, which checks every host and \
                 port against `egress_allowlist`. A plain HTTP request is carried one per \
                 connection and refused if its Host header names another host; an HTTPS \
                 tunnel is checked by the name it is opened to, and what is sent inside it \
                 is encrypted and not seen"
            }
            Posture::UnavailableOnThisHost if crate::sandbox::landlock::abi() >= 4 => {
                "TCP clients use the daemon egress bridge, which checks every host and port against `egress_allowlist`; Landlock refuses TCP connects to any other port. Full network confinement is NOT enforced on this host because a network namespace is unavailable: UDP and a connection to another host on the bridge port are not held; the permission prompt remains active. The operator can run `resolute setup` to enable namespace isolation."
            }
            Posture::UnavailableOnThisHost => {
                "NOT enforced on this host - the kernel will not give a tool a network \
                 namespace of its own, so its direct route to the network cannot be \
                 removed and forcing it through the bridge would be advice rather than \
                 enforcement. This is a property of the machine, not a fault in the \
                 install: what governs a tool's network access is the permission prompt on \
                 the command that makes it, and `egress_allowlist` is read only by the Bash \
                 check on commands it can name. See the User namespace row for why."
            }
            Posture::SetupFailed => "NOT enforced - this host offers a network namespace and creating one for the session failed, so tool launch is refused. The operator should run `resolute doctor`, then `resolute setup` to repair namespace support.",
            Posture::OperatorDisabled => {
                "NOT enforced - the sandbox is off (`sandbox = false`), which takes the \
                 network isolation with it. Set `sandbox = true` to put tools back behind \
                 the egress bridge."
            }
        }
    }
}

pub fn posture_for(sandbox_enabled: bool) -> Posture {
    if !sandbox_enabled {
        return Posture::OperatorDisabled;
    }
    posture_where(&crate::sandbox::netns::session_namespace_outcome(), crate::sandbox::spawn::Sandbox::available())
}

pub fn posture_where(outcome: &crate::sandbox::netns::NamespaceOutcome, a_tool_tree_builds: bool) -> Posture {
    match posture_from_outcome(outcome) {
        Posture::Enforced if !a_tool_tree_builds => Posture::UnavailableOnThisHost,
        posture => posture,
    }
}

pub fn posture_from_outcome(outcome: &crate::sandbox::netns::NamespaceOutcome) -> Posture {
    use crate::sandbox::netns::NamespaceOutcome;
    match outcome {
        NamespaceOutcome::Ready => Posture::Enforced,
        NamespaceOutcome::Unavailable => Posture::UnavailableOnThisHost,
        NamespaceOutcome::Failed(_) | NamespaceOutcome::NotAttempted => Posture::SetupFailed,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub host: String,
    pub port: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unusable {
    NotHttp,
    NotForwardable { method: String },
    BadAuthority { authority: String },
}

impl std::fmt::Display for Unusable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unusable::NotHttp => write!(
                f,
                "this is not an HTTP request. Tool network access goes through the egress \
                 bridge, which carries HTTP and anything tunneled with CONNECT - including \
                 HTTPS. A protocol the door cannot carry has no route out and is refused. The program that sent it must use an HTTP client or a CONNECT tunnel."
            ),
            Unusable::NotForwardable { method } => write!(
                f,
                "a `{method}` request arrived without an absolute URL, so it names no host \
                 to check against the egress allowlist. The program that sent it must send it through the proxy the \
                 daemon set in HTTP_PROXY rather than to the door directly."
            ),
            Unusable::BadAuthority { authority } => write!(
                f,
                "`{authority}` is not a host and port the door can dial. The program that sent it must use `host:port`."
            ),
        }
    }
}

pub const MAX_REQUEST_LINE: usize = 8_192;

pub fn parse_request_line(line: &str) -> Result<Target, Unusable> {
    let line = line.trim_end_matches(['\r', '\n']);
    let mut parts = line.split(' ');
    let (Some(method), Some(subject)) = (parts.next(), parts.next()) else {
        return Err(Unusable::NotHttp);
    };
    if method.is_empty() || !method.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err(Unusable::NotHttp);
    }
    if method == "CONNECT" {
        return authority(subject, None);
    }
    let Some(rest) = subject.strip_prefix("http://") else {
        return Err(Unusable::NotForwardable {
            method: method.to_string(),
        });
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    authority(&rest[..end], Some(80))
}

fn authority(authority: &str, default_port: Option<u16>) -> Result<Target, Unusable> {
    let bad = || Unusable::BadAuthority {
        authority: authority.to_string(),
    };
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (inside, after) = rest.split_once(']').ok_or_else(bad)?;
        (inside.to_string(), after.strip_prefix(':'))
    } else {
        match authority.rsplit_once(':') {
            Some((host, port)) => (host.to_string(), Some(port)),
            None => (authority.to_string(), None),
        }
    };
    if host.trim().is_empty() {
        return Err(bad());
    }
    let port = match (port, default_port) {
        (Some(text), _) => text.parse::<u16>().map_err(|_| bad())?,
        (None, Some(default)) => default,
        (None, None) => return Err(bad()),
    };
    if port == 0 {
        return Err(bad());
    }
    Ok(Target {
        host: super::private_egress::canonical_host(host.trim()),
        port,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Forward(Target),
    Refuse(String),
}

pub fn verdict(allowlist: &Allowlist, line: &str) -> Verdict {
    let target = match parse_request_line(line) {
        Ok(target) => target,
        Err(why) => return Verdict::Refuse(format!("Refused at the egress bridge: {why} The program that sent it must repair the request before retrying. The manual explains network access under \"When network access is refused\".")),
    };
    match decide(Egress::Allowlist, allowlist, &target.host, target.port) {
        Decision::Allow => Verdict::Forward(target),
        Decision::Deny(_) => Verdict::Refuse(format!(
            "Refused at the egress bridge: `{host}:{port}` is not in the egress allowlist, \
             so the connection was not made. The operator configured a restricted list of destinations. The operator can permit it by adding `\"{host}:{port}\"` to \
             `[network] egress_allowlist` in config.toml. The manual explains network access under \"When network access is refused\".",
            host = target.host,
            port = target.port
        )),
    }
}

pub fn refusal_response(reason: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 403 Forbidden\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\
         \r\n\
         {reason}",
        reason.len()
    )
    .into_bytes()
}

pub const TUNNEL_OPEN: &[u8] = b"HTTP/1.1 200 Connection established\r\n\r\n";

pub fn proxy_url_for_port(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

pub fn proxy_env(door_url: &str) -> Vec<(&'static str, String)> {
    let mut env: Vec<(&'static str, String)> = super::egress::PROXY_VARS
        .iter()
        .map(|name| (*name, door_url.to_string()))
        .collect();
    env.push(("NO_PROXY", String::new()));
    env.push(("no_proxy", String::new()));
    env
}

fn read_line_bytes<R: Read>(from: &mut R, limit: usize) -> std::io::Result<Vec<u8>> {
    use std::io::ErrorKind;
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    while line.len() < limit {
        match from.read(&mut byte) {
            Ok(0) => break,
            Ok(_) => {
                line.push(byte[0]);
                if byte[0] == b'\n' {
                    break;
                }
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => {}
            Err(err)
                if err.kind() == ErrorKind::WouldBlock || err.kind() == ErrorKind::TimedOut =>
            {
                break;
            }
            Err(err) => return Err(err),
        }
    }
    Ok(line)
}

pub const MAX_REQUEST_HEAD: usize = 4 * MAX_REQUEST_LINE;

pub struct Head {
    pub line: String,
    pub bytes: Vec<u8>,
    pub complete: bool,
}

pub fn read_request_head<R: Read>(from: &mut R) -> std::io::Result<Head> {
    let first = read_line_bytes(from, MAX_REQUEST_LINE)?;
    let line = String::from_utf8_lossy(&first).into_owned();
    let mut bytes = first;
    let mut complete = false;
    if bytes.ends_with(b"\n") {
        loop {
            if bytes.len() >= MAX_REQUEST_HEAD {
                break;
            }
            let next = read_line_bytes(from, MAX_REQUEST_HEAD - bytes.len())?;
            if next.is_empty() {
                break;
            }
            let blank = next == b"\r\n" || next == b"\n";
            bytes.extend_from_slice(&next);
            if blank {
                complete = true;
                break;
            }
        }
    }
    Ok(Head {
        line,
        bytes,
        complete,
    })
}

pub const UPSTREAM_CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

pub const HEAD_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

const MAX_CONNECTION_WORKERS: usize = 64;

#[cfg(test)]
#[derive(Default)]
struct WorkerCensus {
    active: std::sync::atomic::AtomicUsize,
    maximum: std::sync::atomic::AtomicUsize,
}

#[cfg(test)]
struct CountedWorker(std::sync::Arc<WorkerCensus>);

#[cfg(test)]
impl CountedWorker {
    fn started(census: std::sync::Arc<WorkerCensus>) -> Self {
        let live = census.active.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        census.maximum.fetch_max(live, std::sync::atomic::Ordering::SeqCst);
        Self(census)
    }
}

#[cfg(test)]
impl Drop for CountedWorker {
    fn drop(&mut self) { self.0.active.fetch_sub(1, std::sync::atomic::Ordering::SeqCst); }
}

#[cfg(test)]
type PeerTableForTest = std::sync::Arc<dyn Fn(std::net::SocketAddr, std::net::SocketAddr) -> std::io::Result<String> + Send + Sync>;

pub struct Door {
    #[cfg(test)]
    workers_observed: Option<std::sync::Arc<WorkerCensus>>,
    #[cfg(test)]
    peer_table_for_test: Option<PeerTableForTest>,
    listener: std::net::TcpListener,
    allowlist: Allowlist,
    same_network_namespace: Option<bool>,
}

impl Door {
    pub fn adopt_listener(listener: std::net::TcpListener, allowlist: Allowlist) -> std::io::Result<Door> {
        let same_network_namespace = Some(listener_is_in_this_network_namespace(&listener)
            .map_err(|why| std::io::Error::new(why.kind(), format!("The egress bridge could not establish the listening socket network namespace: {why}. The operator must restore readable per-thread procfs TCP tables or permit socket-namespace inspection in the owning user namespace, then retry.")))?);
        Ok(Door {
            same_network_namespace,
            listener,
            allowlist,
            #[cfg(test)]
            workers_observed: None,
            #[cfg(test)]
            peer_table_for_test: None,
        })
    }

    fn peer_is_authorized(&self, stream: &TcpStream) -> bool {
        match self.same_network_namespace {
            Some(false) => return true,
            None => return false,
            Some(true) => (),
        }
        let (Ok(local), Ok(peer)) = (stream.local_addr(), stream.peer_addr()) else { return false; };
        let (original_local, original_peer) = (local, peer);
        let (local, peer) = (normalized_socket_address(local), normalized_socket_address(peer));
        if !local.ip().is_loopback() { return true; }
        if !peer.ip().is_loopback() { return false; }
        #[cfg(test)]
        if let Some(table) = &self.peer_table_for_test {
            return table(peer, local).ok().filter(|text| text.len() <= PROC_TCP_TABLE_LIMIT).is_some_and(|text| loopback_peer_owner_in(&text, peer, local).ok().flatten().is_some_and(a_trusted_local_peer_owner));
        }
        let table = match peer { std::net::SocketAddr::V4(_) => "/proc/thread-self/net/tcp", std::net::SocketAddr::V6(_) => "/proc/thread-self/net/tcp6" };
        let Some(text) = read_proc_tcp_table(table) else { return false; };
        let Ok(owner) = loopback_peer_owner_in(&text, peer, local) else { return false; };
        if original_peer != peer {
            let Some(text) = read_proc_tcp_table("/proc/thread-self/net/tcp6") else { return false; };
            let Ok(original_owner) = loopback_peer_owner_in(&text, original_peer, original_local) else { return false; };
            return match (owner, original_owner) {
                (Some(owner), None) | (None, Some(owner)) => a_trusted_local_peer_owner(owner),
                _ => false,
            };
        }
        owner.is_some_and(a_trusted_local_peer_owner)
    }

    pub fn serve_until(self, stop: &std::sync::atomic::AtomicBool) {
        let _ = self.listener.set_nonblocking(true);
        let stopping = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut workers: Vec<std::thread::JoinHandle<()>> = Vec::new();
        while !stop.load(std::sync::atomic::Ordering::SeqCst) {
            let mut at = 0;
            while at < workers.len() {
                if workers[at].is_finished() { let _ = workers.swap_remove(at).join(); }
                else { at += 1; }
            }
            match self.listener.accept() {
                Ok((mut stream, _)) => {
                    if !self.peer_is_authorized(&stream) {
                        let _ = stream.set_write_timeout(Some(std::time::Duration::from_millis(100)));
                        let reason = "The egress bridge could not verify this local caller's account or network namespace. The operator must run the caller under the daemon account and restore readable per-thread procfs TCP ownership evidence before retrying.";
                        let _ = stream.write_all(&refusal_response(reason));
                        let _ = stream.shutdown(std::net::Shutdown::Both);
                        continue;
                    }
                    let _ = stream.set_nonblocking(false);
                    if workers.len() >= MAX_CONNECTION_WORKERS {
                        refuse_busy_connection(stream);
                        continue;
                    }
                    let worker_stream = match stream.try_clone() {
                        Ok(worker) => worker,
                        Err(_) => { refuse_busy_connection(stream); continue; }
                    };
                    #[cfg(test)]
                    let observed = self.workers_observed.clone();
                    let allowlist = self.allowlist.clone();
                    let stopping = std::sync::Arc::clone(&stopping);
                    match std::thread::Builder::new().spawn(move || {
                        #[cfg(test)]
                        let _counted = observed.map(CountedWorker::started);
                        CONNECTION_STOP.with(|held| *held.borrow_mut() = Some(stopping));
                        let _ = answer_one_connection(worker_stream, &allowlist);
                    }) {
                        Ok(worker) => workers.push(worker),
                        Err(_) => refuse_busy_connection(stream),
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(err) if transient(&err) => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(_) => break,
            }
        }
        stopping.store(true, std::sync::atomic::Ordering::SeqCst);
        for worker in workers { let _ = worker.join(); }
    }
}

const PROC_TCP_TABLE_LIMIT: usize = 16 * 1024 * 1024;

fn read_proc_tcp_table(path: &str) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut text = String::new();
    if file.take(PROC_TCP_TABLE_LIMIT as u64 + 1).read_to_string(&mut text).is_err() || text.len() > PROC_TCP_TABLE_LIMIT { return None; }
    Some(text)
}

fn network_namespace_cookie(fd: std::os::fd::RawFd) -> std::io::Result<u64> {
    let mut cookie: u64 = 0;
    let mut length = std::mem::size_of_val(&cookie) as libc::socklen_t;
    // SAFETY: getsockopt writes at most the supplied live cookie buffer and updates its live length.
    let result = unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_NETNS_COOKIE, (&mut cookie as *mut u64).cast(), &mut length) };
    if result != 0 { return Err(std::io::Error::last_os_error()); }
    if length as usize != std::mem::size_of_val(&cookie) { return Err(std::io::Error::from(std::io::ErrorKind::InvalidData)); }
    Ok(cookie)
}

#[cfg(test)]
thread_local! {
    static NAMESPACE_EVIDENCE_UNAVAILABLE: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    static LISTENER_TABLE_FOR_TEST: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn without_namespace_evidence<T>(blocked: u8, run: impl FnOnce() -> T) -> T {
    struct Restore(u8);
    impl Drop for Restore {
        fn drop(&mut self) { NAMESPACE_EVIDENCE_UNAVAILABLE.with(|held| held.set(self.0)); }
    }
    let _restore = Restore(NAMESPACE_EVIDENCE_UNAVAILABLE.with(|held| held.replace(blocked)));
    run()
}

#[cfg(test)]
pub(crate) fn without_namespace_cookie<T>(run: impl FnOnce() -> T) -> T {
    without_namespace_evidence(1, run)
}

#[cfg(test)]
pub(crate) fn without_namespace_identity<T>(run: impl FnOnce() -> T) -> T {
    without_namespace_evidence(7, run)
}

#[cfg(test)]
fn with_listener_table<T>(text: String, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<String>);
    impl Drop for Restore {
        fn drop(&mut self) { LISTENER_TABLE_FOR_TEST.with(|held| { held.replace(self.0.take()); }); }
    }
    let _restore = Restore(LISTENER_TABLE_FOR_TEST.with(|held| held.replace(Some(text))));
    run()
}

static THE_SOFT_OPEN_FILE_LIMIT_IT_STARTED_WITH: std::sync::OnceLock<libc::rlim_t> = std::sync::OnceLock::new();

#[cfg(test)]
thread_local! {
    static A_START_LIMIT_RECORDED_HERE: std::cell::Cell<Option<Option<libc::rlim_t>>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(crate) struct StartLimitRecordedHere(Option<Option<libc::rlim_t>>, std::marker::PhantomData<std::rc::Rc<()>>);

#[cfg(test)]
pub(crate) fn a_start_limit_recorded_here(recorded: Option<libc::rlim_t>) -> StartLimitRecordedHere {
    StartLimitRecordedHere(A_START_LIMIT_RECORDED_HERE.with(|held| held.replace(Some(recorded))), std::marker::PhantomData)
}

#[cfg(test)]
impl Drop for StartLimitRecordedHere {
    fn drop(&mut self) {
        A_START_LIMIT_RECORDED_HERE.with(|held| held.set(self.0));
    }
}

pub(crate) fn the_soft_open_file_limit_this_process_started_with() -> Option<libc::rlim_t> {
    #[cfg(test)]
    if let Some(recorded) = A_START_LIMIT_RECORDED_HERE.with(std::cell::Cell::get) { return recorded; }
    THE_SOFT_OPEN_FILE_LIMIT_IT_STARTED_WITH.get().copied()
}

pub(crate) fn this_process_holds_its_hard_open_file_limit() -> Option<String> {
    static RAISED: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    RAISED.get_or_init(|| {
        let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: getrlimit writes only the live rlimit this function owns.
        if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
            return Some(an_open_file_limit_left_low(None, &std::io::Error::last_os_error()));
        }
        raise_and_record_the_start(limit, |raised| {
            // SAFETY: setrlimit reads the live rlimit and raises only this process's soft limit to its own hard limit.
            if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, raised) } != 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
        }, &THE_SOFT_OPEN_FILE_LIMIT_IT_STARTED_WITH)
    }).clone()
}

fn raise_and_record_the_start(mut limit: libc::rlimit, raise: impl FnOnce(&libc::rlimit) -> std::io::Result<()>, started_with: &std::sync::OnceLock<libc::rlim_t>) -> Option<String> {
    if limit.rlim_cur >= limit.rlim_max { return None; }
    let soft = limit.rlim_cur;
    limit.rlim_cur = limit.rlim_max;
    if let Err(error) = raise(&limit) {
        return Some(an_open_file_limit_left_low(Some((soft, limit.rlim_max)), &error));
    }
    let _first_raise_wins = started_with.set(soft);
    None
}

fn an_open_file_limit_left_low(limits: Option<(libc::rlim_t, libc::rlim_t)>, error: &std::io::Error) -> String {
    let stays = match limits {
        Some((soft, hard)) => format!("open-file limit stays at {soft} (hard {hard})"),
        None => "open-file limit could not be read".to_string(),
    };
    format!("{stays}: {error}; under load the bridge may refuse callers. The operator can raise LimitNOFILE in the service unit.")
}

fn listener_namespace_by_cookie(listener: &std::net::TcpListener) -> std::io::Result<bool> {
    #[cfg(test)]
    if NAMESPACE_EVIDENCE_UNAVAILABLE.with(|held| held.get() & 1 != 0) { return Err(std::io::Error::from(std::io::ErrorKind::Unsupported)); }
    use std::os::fd::{AsRawFd, FromRawFd};
    // SAFETY: socket takes scalar arguments; its fresh descriptor is adopted immediately below.
    let raw = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    if raw < 0 { return Err(std::io::Error::last_os_error()); }
    // SAFETY: raw is a fresh descriptor and has no other owner.
    let current = unsafe { std::os::fd::OwnedFd::from_raw_fd(raw) };
    Ok(network_namespace_cookie(listener.as_raw_fd())? == network_namespace_cookie(current.as_raw_fd())?)
}

const SOCKET_NETWORK_NAMESPACE: libc::Ioctl = 0x894c;
const NAMESPACE_TYPE: libc::Ioctl = 0xb703;

fn network_namespace_identity(file: &std::fs::File) -> std::io::Result<(u64, u64)> {
    use std::os::{fd::AsRawFd, unix::fs::MetadataExt};
    // SAFETY: the ioctl reads the namespace type from a live owned descriptor and takes no pointer.
    let kind = unsafe { libc::ioctl(file.as_raw_fd(), NAMESPACE_TYPE) };
    if kind < 0 { return Err(std::io::Error::last_os_error()); }
    if kind != libc::CLONE_NEWNET { return Err(std::io::Error::other("The socket namespace descriptor is not a network namespace. The Resolute maintainer must supply the SIOCGSKNS network namespace descriptor or the current thread's network namespace descriptor, then retry.")); }
    let metadata = file.metadata()?;
    Ok((metadata.dev(), metadata.ino()))
}

fn socket_namespace_matches_current(namespace: &std::fs::File) -> std::io::Result<bool> {
    let current = std::fs::File::open("/proc/thread-self/ns/net")?;
    Ok(network_namespace_identity(namespace)? == network_namespace_identity(&current)?)
}

fn listener_namespace_by_ioctl(listener: &std::net::TcpListener) -> std::io::Result<bool> {
    #[cfg(test)]
    if NAMESPACE_EVIDENCE_UNAVAILABLE.with(|held| held.get() & 2 != 0) { return Err(std::io::Error::from_raw_os_error(libc::EPERM)); }
    use std::os::fd::{AsRawFd, FromRawFd};
    // SAFETY: the ioctl reads a live socket and returns a newly owned namespace descriptor without a pointer argument.
    let raw = unsafe { libc::ioctl(listener.as_raw_fd(), SOCKET_NETWORK_NAMESPACE) };
    if raw < 0 { return Err(std::io::Error::last_os_error()); }
    // SAFETY: raw is the fresh namespace descriptor returned by the successful ioctl.
    let namespace = unsafe { std::fs::File::from_raw_fd(raw) };
    socket_namespace_matches_current(&namespace)
}

fn listening_socket_in_table(text: &str, local: std::net::SocketAddr, inode: u64) -> std::io::Result<()> {
    if inode == 0 || text.len() > PROC_TCP_TABLE_LIMIT { return Err(std::io::Error::other("The listening socket evidence is invalid or oversized. The Resolute maintainer must derive a valid inode from the held listener descriptor; for an oversized table, the operator can close unused local TCP connections or permit socket-namespace inspection before retrying.")); }
    let local = proc_socket_address(local);
    let mut matched = false;
    for line in text.lines().skip(1) {
        let fields: Vec<_> = line.split_whitespace().collect();
        let row_inode = fields.get(9).and_then(|field| field.parse::<u64>().ok());
        let same_local = fields.get(1) == Some(&local.as_str());
        let listening = fields.get(3) == Some(&"0A");
        if row_inode != Some(inode) && !(same_local && listening) { continue; }
        if matched || !same_local || !listening || row_inode != Some(inode) {
            return Err(std::io::Error::other("The listening socket evidence is ambiguous or does not identify the held socket. The operator must close conflicting listener bindings and recreate the listener in the current network namespace, or permit socket-namespace inspection before retrying."));
        }
        matched = true;
    }
    if !matched { return Err(std::io::Error::other("The held listening socket could not be identified in the current thread's TCP table. The operator must recreate the listener in the current network namespace, or permit socket-namespace inspection before retrying.")); }
    Ok(())
}

fn listener_is_in_this_network_namespace(listener: &std::net::TcpListener) -> std::io::Result<bool> {
    #[cfg(test)]
    let _ = this_process_holds_its_hard_open_file_limit();
    if let Ok(same) = listener_namespace_by_cookie(listener) { return Ok(same); }
    let ioctl_error = match listener_namespace_by_ioctl(listener) {
        Ok(same) => return Ok(same),
        Err(error) => error,
    };
    use std::os::{fd::AsFd, unix::fs::MetadataExt};
    let local = listener.local_addr()?;
    let file = match local { std::net::SocketAddr::V4(_) => "/proc/thread-self/net/tcp", std::net::SocketAddr::V6(_) => "/proc/thread-self/net/tcp6" };
    #[cfg(test)]
    if NAMESPACE_EVIDENCE_UNAVAILABLE.with(|held| held.get() & 4 != 0) { return Err(std::io::Error::other(format!("Socket namespace inspection failed ({ioctl_error}) and per-thread TCP evidence is unavailable. The operator must restore readable per-thread procfs TCP tables or permit socket-namespace inspection before retrying."))); }
    let text = read_proc_tcp_table(file).ok_or_else(|| std::io::Error::other(format!("Socket namespace inspection failed ({ioctl_error}) and {file} is unreadable or oversized. The operator must restore readable per-thread procfs TCP tables, closing unused TCP connections if the table exceeds the size limit, or permit socket-namespace inspection before retrying.")))?;
    #[cfg(test)]
    let text = LISTENER_TABLE_FOR_TEST.with(|held| held.borrow().clone()).unwrap_or(text);
    let inode = std::fs::File::from(listener.as_fd().try_clone_to_owned()?).metadata()?.ino();
    listening_socket_in_table(&text, local, inode).map_err(|error| std::io::Error::other(format!("Socket namespace inspection failed ({ioctl_error}); {file}: {error}. The operator must recreate an unambiguous listener in the current network namespace, or permit socket-namespace inspection before retrying.")))?;
    Ok(true)
}

fn normalized_socket_address(address: std::net::SocketAddr) -> std::net::SocketAddr {
    match address {
        std::net::SocketAddr::V6(address) => address.ip().to_ipv4_mapped().map(|ip| std::net::SocketAddr::from((ip, address.port()))).unwrap_or(std::net::SocketAddr::V6(address)),
        address => address,
    }
}

fn a_trusted_local_peer_owner(owner: u32) -> bool {
    // SAFETY: geteuid takes no arguments and returns the current account identity.
    owner == 0 || owner == unsafe { libc::geteuid() }
}

fn proc_socket_address(address: std::net::SocketAddr) -> String {
    let host = match address.ip() {
        std::net::IpAddr::V4(ip) => format!("{:08X}", u32::from_ne_bytes(ip.octets())),
        std::net::IpAddr::V6(ip) => ip.octets().as_chunks::<4>().0.iter().map(|word| format!("{:08X}", u32::from_ne_bytes(*word))).collect::<String>(),
    };
    format!("{host}:{:04X}", address.port())
}

fn a_closed_connection_left_behind(fields: &[&str]) -> bool {
    fields.get(3).is_some_and(|state| *state != TCP_ESTABLISHED && *state != TCP_LISTEN) && fields.get(9).copied() == Some("0")
}

const TCP_ESTABLISHED: &str = "01";

const TCP_LISTEN: &str = "0A";

fn loopback_peer_owner_in(table: &str, peer: std::net::SocketAddr, local: std::net::SocketAddr) -> Result<Option<u32>, ()> {
    let (peer, local) = (proc_socket_address(peer), proc_socket_address(local));
    let mut owner = None;
    for line in table.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields.get(1).copied() != Some(peer.as_str()) || fields.get(2).copied() != Some(local.as_str()) { continue; }
        if a_closed_connection_left_behind(&fields) { continue; }
        if owner.is_some() || *fields.get(3).ok_or(())? == "0A" || fields.get(9).ok_or(())?.parse::<u64>().map_err(|_| ())? == 0 { return Err(()); }
        owner = Some(fields.get(7).ok_or(())?.parse().map_err(|_| ())?);
    }
    Ok(owner)
}

fn refuse_busy_connection(mut client: TcpStream) {
    let _ = client.set_write_timeout(Some(std::time::Duration::from_millis(100)));
    let reason = format!("The egress bridge is at its {MAX_CONNECTION_WORKERS}-connection worker limit or cannot start a worker. The calling program must close idle connections and retry; the operator can stop a program that is holding them.");
    let response = format!("HTTP/1.1 503 Service Unavailable\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reason}", reason.len());
    let _ = client.write_all(response.as_bytes());
    let _ = client.shutdown(std::net::Shutdown::Both);
}

fn transient(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::Interrupted
            | std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::TimedOut
    ) || err.raw_os_error() == Some(libc::EMFILE)
        || err.raw_os_error() == Some(libc::ENFILE)
        || err.raw_os_error() == Some(libc::ENOBUFS)
        || err.raw_os_error() == Some(libc::ENOMEM)
}

pub struct Open {
    url: String,
    port: u16,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Open {
    pub fn on_listener(
        listener: std::net::TcpListener,
        allowlist: Allowlist,
    ) -> std::io::Result<Open> {
        let address = listener.local_addr()?;
        let port = address.port();
        let url = format!("http://{address}");
        let door = Door::adopt_listener(listener, allowlist)?;
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&stop);
        std::thread::spawn(move || door.serve_until(&flag));
        Ok(Open { url, port, stop })
    }

    pub fn env(&self) -> Vec<(&'static str, String)> {
        proxy_env(&self.url)
    }

    pub fn door_url(&self) -> &str {
        &self.url
    }

    pub(crate) fn ssh_transport_port(&self) -> u16 {
        self.port
    }

    pub(crate) fn stop_ssh_raw_door(&self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

pub fn open_with(allowlist: Allowlist, listener: std::net::TcpListener) -> std::io::Result<Open> {
    Open::on_listener(listener, allowlist)
}

pub fn allowlist_for(cwd: &std::path::Path) -> Allowlist {
    let Ok(config) = crate::config::load_for_cwd(cwd) else {
        return Allowlist::from_unreadable_configuration();
    };
    crate::security::egress::from_config(&config)
}

thread_local! {
    static CONNECTION_STOP: std::cell::RefCell<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>> = const { std::cell::RefCell::new(None) };
}

struct ConnectionStop {
    stopping: std::sync::Arc<std::sync::atomic::AtomicBool>,
    finished: std::sync::Arc<std::sync::atomic::AtomicBool>,
    canceled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    cancel_on_input_close: std::sync::Arc<std::sync::atomic::AtomicBool>,
    streams: std::sync::Arc<std::sync::Mutex<Vec<TcpStream>>>,
    watcher: Option<std::thread::JoinHandle<()>>,
}

impl ConnectionStop {
    fn watch_connection(client: &TcpStream, stopping: std::sync::Arc<std::sync::atomic::AtomicBool>) -> std::io::Result<Self> {
        let streams = std::sync::Arc::new(std::sync::Mutex::new(vec![client.try_clone()?]));
        let finished = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let canceled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancel_on_input_close = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let input_close = std::sync::Arc::clone(&cancel_on_input_close);
        let aborted = std::sync::Arc::clone(&canceled);
        let held = std::sync::Arc::clone(&streams);
        let done = std::sync::Arc::clone(&finished);
        let stop = std::sync::Arc::clone(&stopping);
        let watcher = std::thread::spawn(move || {
            while !done.load(std::sync::atomic::Ordering::SeqCst) {
                let fault = {
                    use std::os::fd::AsRawFd;
                    let streams = held.lock().unwrap_or_else(|err| err.into_inner());
                    let input_events = if input_close.load(std::sync::atomic::Ordering::SeqCst) { libc::POLLRDHUP } else { 0 };
                    let mut waiting = libc::pollfd { fd: streams[0].as_raw_fd(), events: input_events, revents: 0 };
                    // SAFETY: the poll array contains one initialized live client socket.
                    unsafe { libc::poll(std::ptr::addr_of_mut!(waiting), 1, 0); }
                    waiting.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL | input_events) != 0
                };
                if fault || stop.load(std::sync::atomic::Ordering::SeqCst) {
                    aborted.store(true, std::sync::atomic::Ordering::SeqCst);
                    for stream in held.lock().unwrap_or_else(|err| err.into_inner()).iter() {
                        let _ = stream.shutdown(std::net::Shutdown::Both);
                    }
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        });
        Ok(Self { stopping, finished, canceled, cancel_on_input_close, streams, watcher: Some(watcher) })
    }

    fn cancel_framed_ssh_on_input_close(&self) {
        self.cancel_on_input_close.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    fn hold_upstream(&self, stream: &TcpStream) -> std::io::Result<()> {
        let mut streams = self.streams.lock().unwrap_or_else(|err| err.into_inner());
        if self.stopping.load(std::sync::atomic::Ordering::SeqCst) || self.canceled.load(std::sync::atomic::Ordering::SeqCst) {
            stream.shutdown(std::net::Shutdown::Both)?;
        } else {
            streams.push(stream.try_clone()?);
        }
        Ok(())
    }
}

impl Drop for ConnectionStop {
    fn drop(&mut self) {
        self.finished.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(watcher) = self.watcher.take() { let _ = watcher.join(); }
    }
}

pub fn answer_one_connection(client: TcpStream, allowlist: &Allowlist) -> std::io::Result<()> {
    answer_with_a_head_by(client, allowlist, std::time::Instant::now() + HEAD_READ_TIMEOUT)
}

fn request_headers(head: &str) -> impl Iterator<Item = (&str, &str)> {
    head.lines().skip(1).filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim(), value.trim()))
}

fn lease_for_request<'a>(head: &Head, target: Option<&Target>, lease: Option<&'a super::private_egress::Lease>) -> Result<Option<&'a super::private_egress::Destination>, String> {
    let text = String::from_utf8_lossy(&head.bytes);
    let fields = || request_headers(&text);
    let mut credentials = fields().filter(|(name, _)| name.eq_ignore_ascii_case("proxy-authorization"));
    let Some(lease) = lease else { return Ok(None); };
    let matches = |target: &Target| lease.destination.matches(&target.host, target.port, head.line.starts_with("CONNECT "));
    let credential = credentials.next();
    if let Some(target) = target
        && !lease.destination.same_authority(&target.host, target.port)
    {
        let host = target.host.escape_default().to_string();
        let authority = if host.contains(':') { format!("[{host}]:{}", target.port) } else { format!("{host}:{}", target.port) };
        return Err(format!("The private call did not approve the second destination {authority}. The operator can approve that host and port in a fresh call."));
    }
    let refusal = "The private egress request has no matching call approval. The operator can approve a fresh call naming the intended host and port.";
    if !target.is_some_and(matches) || credentials.next().is_some()
        || !credential.is_some_and(|(_, value)| lease.authenticates(value))
    {
        return Err(refusal.into());
    }
    if lease.destination.transport == super::private_egress::Transport::Http {
        let mut hosts = fields().filter(|(name, _)| name.eq_ignore_ascii_case("host"));
        if !hosts.next().is_some_and(|(_, value)| {
            authority(value, Some(80)).is_ok_and(|host| lease.destination.matches(&host.host, host.port, false))
        }) || hosts.next().is_some() {
            return Err("The private HTTP request must send the approved host and port in one Host header. The operator can retry with a client that preserves that authority.".into());
        }
        if !lease.destination.peer.ip().is_loopback()
            && fields().any(|(name, _)| ["authorization", "cookie", "x-api-key"].iter().any(|blocked| name.eq_ignore_ascii_case(blocked)))
        {
            return Err("Credentials cannot be sent over plain HTTP to this host. The operator can use an HTTPS endpoint and approve a fresh call.".into());
        }
    }
    Ok(Some(&lease.destination))
}

fn ssh_service_args(head: &Head) -> Result<Option<Vec<String>>, &'static str> {
    use base64::Engine;

    let refusal = "The private SSH request has invalid launch arguments. The operator can approve a fresh plain SSH command through Resolute.";
    let mut found = None;
    for line in head.bytes.split(|byte| *byte == b'\n').skip(1) {
        if found.is_some() && line.first().is_some_and(|byte| matches!(*byte, b' ' | b'\t')) {
            return Err(refusal);
        }
        let trimmed = line.trim_ascii();
        let boundary = trimmed.iter().position(|byte| byte.is_ascii_whitespace() || *byte == b':').unwrap_or(trimmed.len());
        if !trimmed[..boundary].eq_ignore_ascii_case(b"resolute-ssh") {
            continue;
        }
        let Some(value) = trimmed[boundary..].strip_prefix(b":").map(<[u8]>::trim_ascii) else {
            return Err(refusal);
        };
        if found.is_some() || line[0].is_ascii_whitespace() || value.len() > (16_usize * 1024).div_ceil(3) * 4 {
            return Err(refusal);
        }
        found = Some(value);
    }
    let Some(value) = found else {
        return Ok(None);
    };
    let decoded = base64::engine::general_purpose::STANDARD.decode(value).map_err(|_| refusal)?;
    if decoded.len() > 16 * 1024 {
        return Err(refusal);
    }
    let args: Vec<String> = serde_json::from_slice(&decoded).map_err(|_| refusal)?;
    if args.len() > 256 || args.iter().any(|arg| arg.contains(char::from(0))) {
        return Err(refusal);
    }
    Ok(Some(args))
}

fn ssh_service_target(destination: &super::private_egress::Destination, lease: &super::private_egress::Lease) -> Option<super::ssh_transport::Target> {
    if destination.transport != super::private_egress::Transport::Ssh {
        return None;
    }
    let ssh = destination.ssh.as_ref()?;
    let approved = lease.approved_ssh.as_ref()?;
    Some(super::ssh_transport::Target {
        alias: ssh.alias.clone(),
        host: destination.host.clone(),
        peer: destination.peer,
        user: ssh.user.clone(),
        host_key_alias: ssh.host_key_alias.clone(),
        approved_argv: approved.argv.clone(),
        approved_git_url: approved.git_url.clone(),
    })
}

fn open_ssh_raw_bridge(policy: &Allowlist, destination: &super::private_egress::Destination) -> std::io::Result<(Open, String)> {
    let mut raw = policy.clone();
    let mut destination = destination.clone();
    destination.ssh = None;
    let (lease, token) = super::private_egress::Lease::issue(destination).map_err(std::io::Error::other)?;
    raw.private_lease = Some(lease);
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
    Ok((Open::on_listener(listener, raw)?, token))
}

fn answer_with_a_head_by(client: TcpStream, allowlist: &Allowlist, head_by: std::time::Instant) -> std::io::Result<()> {
    let stopping = CONNECTION_STOP.with(|held| held.borrow().clone()).unwrap_or_else(|| std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)));
    let cancellation = ConnectionStop::watch_connection(&client, stopping)?;
    let mut held_to_the_head = super::outbound::PeerTcp::within(client, head_by);
    let head = read_request_head(&mut held_to_the_head)?;
    let mut client = held_to_the_head.released()?;

    if !head.complete {
        let reason = format!(
            "Refused at the egress bridge: the request head never ended. The door reads a \
             request head up to {MAX_REQUEST_HEAD} bytes and waits up to {}s for its blank \
             line, and this connection gave neither. Nothing was dialed. The program that sent it must finish the HTTP head with a blank line within these limits. The manual explains network access under \"When network access is refused\".",
            HEAD_READ_TIMEOUT.as_secs()
        );
        client.write_all(&refusal_response(&reason))?;
        let _ = client.shutdown(std::net::Shutdown::Both);
        return Ok(());
    }

    let parsed = parse_request_line(&head.line).ok();
    if let Some(target) = &parsed && let Err(why) = allowlist.record_connection(&target.host, target.port, None, "requested") {
        let recorded = allowlist.record_connection(&target.host, target.port, None, "refused_unrecordable");
        client.write_all(&refusal_response(&unrecorded_connection(why)))?;
        let _ = client.shutdown(std::net::Shutdown::Both);
        return recorded;
    }
    let leased = match lease_for_request(&head, parsed.as_ref(), allowlist.private_lease.as_ref()) {
        Ok(leased) => leased,
        Err(why) => {
            if let Some(target) = &parsed {
                allowlist.record_connection(&target.host, target.port, None, "refused_private_lease")?;
            }
            client.write_all(&refusal_response(&why))?;
            return Ok(());
        }
    };
    match ssh_service_args(&head) {
        Ok(Some(args)) => {
            let text = String::from_utf8_lossy(&head.bytes);
            let ssh = leased.zip(allowlist.private_lease.as_ref()).and_then(|(destination, lease)| {
                let credential = request_headers(&text).find(|(key, _)| key.eq_ignore_ascii_case("proxy-authorization"))?.1;
                Some((ssh_service_target(destination, lease)?, lease.authenticated_token(credential)?, destination))
            });
            let Some((target, tool_token, destination)) = ssh else {
                client.write_all(&refusal_response("The SSH transport requires a matching foreground approval. The operator can approve a fresh SSH call in Resolute."))?;
                return Ok(());
            };
            if let Err(why) = allowlist.record_private_connection(destination, "private_ssh_transport") {
                client.write_all(&refusal_response(&unrecorded_connection(why)))?;
                return Ok(());
            }
            let (door, token) = open_ssh_raw_bridge(allowlist, destination)?;
            let _approved = match super::ssh_transport::inherit_approved_call(&tool_token, &token) {
                Ok(guard) => guard,
                Err(_) => {
                    client.write_all(&refusal_response("The SSH transport could not recover its approved action. The operator can approve a fresh SSH command."))?;
                    return Ok(());
                }
            };
            cancellation.cancel_framed_ssh_on_input_close();
            client.write_all(TUNNEL_OPEN)?;
            let result = super::ssh_transport::serve_approved_ssh(client, target, &token, &door, args, std::sync::Arc::clone(&cancellation.canceled));
            drop(door);
            return result;
        }
        Ok(None) => {}
        Err(why) => {
            client.write_all(&refusal_response(why))?;
            return Ok(());
        }
    }

    if leased.is_some_and(|destination| destination.transport == super::private_egress::Transport::Ssh && destination.ssh.is_some()) {
        client.write_all(&refusal_response("The SSH call requires the approved Resolute launcher. The operator can retry with a fresh SSH approval."))?;
        return Ok(());
    }

    let decision = match (&leased, &parsed) {
        (Some(_), Some(target)) => Verdict::Forward(target.clone()),
        _ => verdict(allowlist, &head.line),
    };
    let target = match decision {
        Verdict::Refuse(reason) => {
            let recorded = parsed.as_ref().map(|target| allowlist.record_connection(&target.host, target.port, None, "refused_policy")).unwrap_or(Ok(()));
            client.write_all(&refusal_response(&reason))?;
            let _ = client.shutdown(std::net::Shutdown::Both);
            return recorded;
        }
        Verdict::Forward(target) => target,
    };


    let request = if head.line.starts_with("CONNECT") {
        OneRequest {
            head: Vec::new(),
            body: Body::Empty,
        }
    } else {
        match one_request_for_origin(&head, &target, leased.is_some()) {
            Ok(request) => request,
            Err(reason) => {
                client.write_all(&refusal_response(&reason))?;
                let _ = client.shutdown(std::net::Shutdown::Both);
                return Ok(());
            }
        }
    };

    let connected = match leased {
        Some(destination) => dial_private(destination, allowlist),
        None => dial(&target, allowlist),
    };
    let upstream = match connected {
        Ok(upstream) => upstream,
        Err(err) => {
            client.write_all(&the_answer_to(&target, err))?;
            let _ = client.shutdown(std::net::Shutdown::Both);
            return Ok(());
        }
    };

    cancellation.hold_upstream(&upstream)?;
    if head.line.starts_with("CONNECT") {
        client.write_all(TUNNEL_OPEN)?;
        return tunnel(client, upstream, true, Outbound::Everything);
    }
    let mut upstream_write = upstream.try_clone()?;
    upstream_write.write_all(&request.head)?;
    tunnel(client, upstream, false, Outbound::OneBody(request.body))
}

pub struct OneRequest {
    pub head: Vec<u8>,
    pub body: Body,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Body {
    Empty,
    Length(u64),
    Chunked,
}

fn private_origin_request_line(line: &str) -> Result<String, String> {
    let refusal = || "The approved HTTP request has an invalid request target. The operator can retry with a URL containing a valid path and query.".to_owned();
    let mut fields = line.trim_end_matches(['\r', '\n']).split(' ');
    let method = fields.next().ok_or_else(refusal)?;
    let target = fields.next().and_then(|url| url.strip_prefix("http://")).ok_or_else(refusal)?;
    let version = fields.next().filter(|version| matches!(*version, "HTTP/1.0" | "HTTP/1.1")).ok_or_else(refusal)?;
    if fields.next().is_some() || target.bytes().any(|byte| byte.is_ascii_control() || byte == b'#') {
        return Err(refusal());
    }
    let path = target.find(['/', '?']).map_or("", |at| &target[at..]);
    let prefix = if path.starts_with('/') { "" } else { "/" };
    Ok(format!("{method} {prefix}{path} {version}\r\n"))
}

fn one_request_for_origin(head: &Head, target: &Target, private: bool) -> Result<OneRequest, String> {
    let text = String::from_utf8_lossy(&head.bytes);
    let mut lines = text.split_inclusive('\n');
    let line = lines.next().unwrap_or_default();
    let mut rewritten = if private {
        private_origin_request_line(line)?.into_bytes()
    } else {
        line.as_bytes().to_vec()
    };
    let mut lengths = Vec::new();
    let mut encodings = Vec::new();
    for line in lines {
        if line == "\r\n" || line == "\n" {
            continue;
        }
        let Some((name, value)) = line
            .split_once(':')
            .filter(|_| !line.starts_with([' ', '\t']))
        else {
            return Err(format!(
                "Refused at the egress bridge: the request head holds `{}`, which is not a \
                 `Name: value` header line, so what it adds to the header before it cannot be \
                 checked. The program that sent it must send separate `Name: value` header lines. The manual explains network access under \"When network access is refused\".",
                line.trim_end()
            ));
        };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "host" => {
                let named = authority(value, Some(80)).map_err(|why| {
                    format!("Refused at the egress bridge: the request's Host header is unusable: {why} The program that sent it must repair the request before retrying. The manual explains network access under \"When network access is refused\".")
                })?;
                if named.host != target.host {
                    return Err(format!(
                        "Refused at the egress bridge: the request was addressed to `{}` and its \
                         Host header names `{}`. The door checks the address a request is sent to, \
                         so a Host header naming another host is refused rather than carried there. \
                         The program that sent it must send the request to the host it names. The manual explains network access under \"When network access is refused\".",
                        target.host, named.host
                    ));
                }
            }
            "content-length" => lengths.push(value.to_string()),
            "transfer-encoding" => encodings.push(value.to_ascii_lowercase()),
            "connection" | "proxy-connection" | "proxy-authorization" | "keep-alive" => continue,
            _ => {}
        }
        rewritten.extend_from_slice(line.as_bytes());
    }
    let unframed = |why: &str| {
        format!(
            "Refused at the egress bridge: {why}, so where this request ends cannot be told, and \
             the door carries one request per connection and checks each one it carries. The program that sent it must send one request with a valid Content-Length or a single chunked Transfer-Encoding. The manual explains network access under \"When network access is refused\"."
        )
    };
    let body = match (encodings.as_slice(), lengths.as_slice()) {
        ([], []) => Body::Empty,
        ([], [length, rest @ ..]) if rest.iter().all(|other| other == length) => Body::Length(
            length
                .parse()
                .map_err(|_| unframed(&format!("its Content-Length `{length}` is not a number")))?,
        ),
        ([], _) => return Err(unframed("it carries Content-Length headers that disagree")),
        ([encoding], []) if encoding == "chunked" => Body::Chunked,
        (_, []) => return Err(unframed("its Transfer-Encoding is not a single `chunked`")),
        (_, _) => return Err(unframed("it carries both Transfer-Encoding and Content-Length")),
    };
    rewritten.extend_from_slice(b"Connection: close\r\n\r\n");
    Ok(OneRequest {
        head: rewritten,
        body,
    })
}

fn forward_exactly<R: Read, W: Write>(from: &mut R, to: &mut W, count: u64) -> std::io::Result<()> {
    let moved = std::io::copy(&mut from.take(count), to)?;
    if moved < count {
        return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
    }
    Ok(())
}

fn forward_body<R: Read, W: Write>(from: &mut R, to: &mut W, body: Body) -> std::io::Result<()> {
    match body {
        Body::Empty => Ok(()),
        Body::Length(count) => forward_exactly(from, to, count),
        Body::Chunked => loop {
            let line = read_line_bytes(from, MAX_REQUEST_LINE)?;
            if !line.ends_with(b"\n") {
                return Err(std::io::Error::from(std::io::ErrorKind::InvalidData));
            }
            to.write_all(&line)?;
            let text = String::from_utf8_lossy(&line);
            let size = text.split(';').next().unwrap_or_default().trim();
            let size = u64::from_str_radix(size, 16)
                .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidData))?;
            if size == 0 {
                loop {
                    let trailer = read_line_bytes(from, MAX_REQUEST_LINE)?;
                    if !trailer.ends_with(b"\n") {
                        return Err(std::io::Error::from(std::io::ErrorKind::InvalidData));
                    }
                    to.write_all(&trailer)?;
                    if trailer == b"\r\n" || trailer == b"\n" {
                        return Ok(());
                    }
                }
            }
            forward_exactly(from, to, size)?;
            let end = read_line_bytes(from, 2)?;
            if end != b"\r\n" && end != b"\n" {
                return Err(std::io::Error::from(std::io::ErrorKind::InvalidData));
            }
            to.write_all(&end)?;
        },
    }
}

enum Dialed {
    Refused(String),
    Unreachable(std::io::Error),
}

fn dial_private(destination: &super::private_egress::Destination, allowlist: &Allowlist) -> Result<TcpStream, Dialed> {
    allowlist.record_private_connection(destination, "connect_private_lease").map_err(|why| Dialed::Refused(unrecorded_connection(why)))?;
    TcpStream::connect_timeout(&destination.peer, UPSTREAM_CONNECT_TIMEOUT).map_err(Dialed::Unreachable)
}

fn dial(target: &Target, allowlist: &Allowlist) -> Result<TcpStream, Dialed> {
    let resolved = crate::security::local::resolve_addresses(&target.host, target.port).map_err(|why| {
        let recorded = allowlist.record_connection(&target.host, target.port, None, "refused_unresolvable");
        Dialed::Refused(format!("The destination could not be resolved: {why}. Nothing was dialed.{}", recorded.err().map(|error| format!(" The connection audit could not be written: {error}. The operator must make the data folder writable so each connection is recorded again.")).unwrap_or_default()))
    })?;
    dial_among(target, resolved, allowlist)
}

fn unrecorded_connection(why: impl std::fmt::Display) -> String {
    format!("The connection audit could not be written: {why}. The unrecorded connection was not dialed. The operator must repair the daemon log before retrying. The manual explains repair under \"When a shared file cannot be written\".")
}

fn dial_among(target: &Target, resolved: Vec<std::net::SocketAddr>, allowlist: &Allowlist) -> Result<TcpStream, Dialed> {
    let refused_record = |why| {
        let _ = allowlist.record_connection(&target.host, target.port, None, "refused_unrecordable");
        Dialed::Refused(unrecorded_connection(why))
    };
    if resolved.is_empty() {
        allowlist.record_connection(&target.host, target.port, None, "refused_unresolvable").map_err(&refused_record)?;
        return Err(Dialed::Refused("The destination resolved to no addresses. Nothing was dialed.".into()));
    }
    for address in &resolved { allowlist.record_connection(&target.host, target.port, Some(*address), "resolved").map_err(&refused_record)?; }
    let vetted = the_addresses_a_name_may_reach(target, resolved, allowlist).map_err(|why| {
        let recorded = allowlist.record_connection(&target.host, target.port, None, "refused_private");
        Dialed::Refused(format!("{why}{}", recorded.err().map(|error| format!(" The connection audit could not be written: {error}. The operator must make the data folder writable so each connection is recorded again.")).unwrap_or_default()))
    })?;
    super::outbound::a_connection_by_recorded(vetted, std::time::Instant::now() + UPSTREAM_CONNECT_TIMEOUT, |address| {
        allowlist.record_connection(&target.host, target.port, Some(address), "connect").map_err(|why| {
            let _ = allowlist.record_connection(&target.host, target.port, Some(address), "refused_unrecordable");
            std::io::Error::other(unrecorded_connection(why))
        })
    }).map_err(Dialed::Unreachable)
}

fn the_addresses_a_name_may_reach(target: &Target, resolved: Vec<std::net::SocketAddr>, allowlist: &Allowlist) -> Result<Vec<std::net::SocketAddr>, String> {
    let listed = |address: &std::net::SocketAddr| match address.ip() {
        std::net::IpAddr::V6(ip) => allowlist.permits(&format!("[{ip}]"), address.port()) || allowlist.permits(&ip.to_string(), address.port()),
        ip => allowlist.permits(&ip.to_string(), address.port()),
    };
    let (vetted, inside): (Vec<_>, Vec<_>) = resolved.into_iter().partition(|address| crate::tools::web::reachable_from_a_name(address.ip()) || listed(address));
    if vetted.is_empty() && let Some(inside) = inside.first() {
        let entry = match inside.ip() {
            std::net::IpAddr::V6(ip) => format!("[{ip}]:{}", inside.port()),
            ip => format!("{ip}:{}", inside.port()),
        };
        return Err(format!(
            "Refused at the egress bridge: `{}:{}` resolves to {}, an address on this machine or its private network, and an allowed name is not taken to stand for whatever address it resolves to. Nothing was dialed. If that is where this should go, the operator can add `{entry}` to `[network] egress_allowlist`. Say so and do not retry this host. The manual explains network access under \"When network access is refused\".",
            target.host, target.port, inside.ip()
        ));
    }
    Ok(vetted)
}

fn the_answer_to(target: &Target, dialed: Dialed) -> Vec<u8> {
    match dialed {
        Dialed::Refused(why) => refusal_response(&why),
        Dialed::Unreachable(err) => unreachable_response(target, &err),
    }
}

fn unreachable_response(target: &Target, err: &std::io::Error) -> Vec<u8> {
    let reason = format!(
        "The egress bridge permitted `{}:{}` and could not reach it: {err}. This is not \
         an allowlist refusal - the host is listed. The operator should check the destination is up and that \
         this machine has a route to it.",
        target.host, target.port
    );
    format!(
        "HTTP/1.1 502 Bad Gateway\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\
         \r\n\
         {reason}",
        reason.len()
    )
    .into_bytes()
}

fn copy_reporting(
    from: &mut impl Read,
    to: &mut impl std::io::Write,
) -> (u64, Option<std::io::Error>) {
    let mut buffer = [0u8; 16 * 1024];
    let mut moved = 0u64;
    loop {
        match from.read(&mut buffer) {
            Ok(0) => return (moved, None),
            Ok(n) => {
                if let Err(err) = to.write_all(&buffer[..n]) {
                    return (moved, Some(err));
                }
                moved += n as u64;
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(err) => return (moved, Some(err)),
        }
    }
}

fn reset_on_close(stream: &TcpStream) {
    use std::os::fd::AsRawFd;
    let linger = libc::linger {
        l_onoff: 1,
        l_linger: 0,
    };
    // SAFETY: a live descriptor, and the option value is exactly the size the
    // kernel is told it is.
    unsafe {
        libc::setsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_LINGER,
            std::ptr::addr_of!(linger) as *const libc::c_void,
            std::mem::size_of::<libc::linger>() as libc::socklen_t,
        );
    }
}

fn upstream_fault_response(err: &std::io::Error) -> Vec<u8> {
    let reason = format!(
        "The egress bridge reached the destination and the connection then failed: {err}. \
         This is not an allowlist refusal and nothing of the response was delivered. Retry the request; if it persists, the endpoint provider must repair the destination that is dropping the connection."
    );
    format!(
        "HTTP/1.1 502 Bad Gateway\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\
         \r\n\
         {reason}",
        reason.len()
    )
    .into_bytes()
}

pub enum Outbound {
    Everything,
    OneBody(Body),
}

pub fn tunnel(
    client: TcpStream,
    upstream: TcpStream,
    answered: bool,
    carry: Outbound,
) -> std::io::Result<()> {
    let mut client_read = client.try_clone()?;
    let mut upstream_write = upstream.try_clone()?;
    let outbound = std::thread::spawn(move || match carry {
        Outbound::Everything => {
            let direction = if std::io::copy(&mut client_read, &mut upstream_write).is_err() {
                std::net::Shutdown::Both
            } else {
                std::net::Shutdown::Write
            };
            let _ = upstream_write.shutdown(direction);
        }
        Outbound::OneBody(body) => {
            if forward_body(&mut client_read, &mut upstream_write, body).is_err() {
                let _ = upstream_write.shutdown(std::net::Shutdown::Both);
            }
        }
    });
    let mut upstream_read = upstream;
    let mut client_write = client;
    let (moved, fault) = copy_reporting(&mut upstream_read, &mut client_write);

    let outcome = match fault {
        None => {
            let _ = client_write.shutdown(std::net::Shutdown::Write);
            Ok(())
        }
        Some(err) if moved == 0 && !answered => {
            let _ = client_write.write_all(&upstream_fault_response(&err));
            let _ = client_write.shutdown(std::net::Shutdown::Write);
            Err(err)
        }
        Some(err) => {
            reset_on_close(&client_write);
            let _ = client_write.shutdown(std::net::Shutdown::Read);
            Err(err)
        }
    };
    let _ = client_write.shutdown(std::net::Shutdown::Read);
    let _ = outbound.join();
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_bridge_framed_fin_cancels_the_service_without_changing_raw_half_close() {
        use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
        use std::time::{Duration, Instant};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let caller = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (client, _) = listener.accept().unwrap();
        let watcher = ConnectionStop::watch_connection(&client, Arc::new(AtomicBool::new(false))).unwrap();
        caller.shutdown(std::net::Shutdown::Write).unwrap();
        std::thread::sleep(Duration::from_millis(60));
        assert!(!watcher.canceled.load(Ordering::SeqCst));
        watcher.cancel_framed_ssh_on_input_close();
        let bound = Instant::now() + Duration::from_secs(2);
        while !watcher.canceled.load(Ordering::SeqCst) {
            assert!(Instant::now() < bound, "framed SSH survived client FIN");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn ssh_bridge_raw_hop_has_its_own_token_and_no_service_dispatch() {
        use base64::Engine;
        use super::super::private_egress::{Destination, Lease, SshDestination, Transport};

        let origin = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let peer = origin.local_addr().unwrap();
        let destination = Destination {
            host: "fixture.invalid".into(),
            peer,
            transport: Transport::Ssh,
            ssh: Some(SshDestination {
                alias: "fixture".into(),
                user: Some("operator".into()),
                host_key_alias: Some("pinned-fixture".into()),
            }),
        };
        let (lease, tool_token) = Lease::issue(destination.clone()).unwrap();
        let project = crate::storage::scratch::root().join(format!("ssh-raw-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&project).unwrap();
        let mut policy = Allowlist::nothing().with_connection_audit(&project.join("events"), "session", "call");
        policy.private_lease = Some(lease);
        let (raw, raw_token) = open_ssh_raw_bridge(&policy, &destination).unwrap();
        assert_ne!(tool_token, raw_token);
        assert!(addr_of(&raw).ip().is_loopback());
        let request = |token: &str, port, variant| {
            let auth = base64::engine::general_purpose::STANDARD.encode(format!("resolute:{token}"));
            let header = if variant { "Resolute-SSH: WyJ1cHRpbWUiXQ==\r\n" } else { "" };
            format!("CONNECT fixture.invalid:{port} HTTP/1.1\r\nProxy-Authorization: Basic {auth}\r\n{header}\r\n")
        };
        let address = addr_of(&raw);
        assert!(through(address, &request(&tool_token, peer.port(), false)).starts_with("HTTP/1.1 403"));
        assert!(through(address, &request(&raw_token, peer.port(), true)).starts_with("HTTP/1.1 403"));
        let wrong_port = if peer.port() == 1 { 2 } else { peer.port() - 1 };
        assert!(through(address, &request(&raw_token, wrong_port, false)).starts_with("HTTP/1.1 403"));

        origin.set_nonblocking(true).unwrap();
        assert_eq!(origin.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        origin.set_nonblocking(false).unwrap();
        let origin = std::thread::spawn(move || {
            let (mut stream, _) = origin.accept().unwrap();
            stream.write_all(b"pinned").unwrap();
        });
        let response = through(address, &request(&raw_token, peer.port(), false));
        assert!(response.starts_with("HTTP/1.1 200"), "{response:?}");
        assert!(response.ends_with("pinned"), "{response:?}");
        origin.join().unwrap();
        drop(raw);
        std::fs::remove_dir_all(project).unwrap();
    }

    #[test]
    fn ssh_bridge_refuses_invalid_extension_headers() {
        use base64::Engine;

        let read = |headers: &str| {
            let bytes = format!("CONNECT fixture.invalid:22 HTTP/1.1\r\n{headers}\r\n");
            read_request_head(&mut bytes.as_bytes()).unwrap()
        };
        let valid = "Resolute-SSH: WyJ1cHRpbWUiXQ==\r\n";
        assert_eq!(ssh_service_args(&read(valid)), Ok(Some(vec!["uptime".to_owned()])));
        assert_eq!(ssh_service_args(&read("Host: fixture.invalid:22\r\n")), Ok(None));
        let large = base64::engine::general_purpose::STANDARD.encode(vec![b'a'; 16 * 1024 + 1]);
        for invalid in [
            "Resolute-SSH no-colon\r\n".into(),
            "Resolute-SSH: invalid\r\n".into(),
            " Resolute-SSH: WyJ1cHRpbWUiXQ==\r\n".into(),
            format!("{valid}resolute-ssh: WyJ1cHRpbWUiXQ==\r\n"),
            format!("{valid}\tfolded\r\n"),
            format!("Resolute-SSH: {large}\r\n"),
        ] {
            assert!(ssh_service_args(&read(&invalid)).is_err());
        }
    }

    #[test]
    fn the_bridge_refuses_its_own_public_interface_without_an_ip_grant() {
        let address: std::net::SocketAddr = "203.0.113.9:443".parse().unwrap();
        let target = Target { host: "public-name.test".into(), port: 443 };
        crate::security::local::with_interfaces(vec![address.ip()], || {
            assert!(the_addresses_a_name_may_reach(&target, vec![address], &Allowlist::default()).is_err());
            assert_eq!(the_addresses_a_name_may_reach(&target, vec![address], &allowlist(&["203.0.113.9:443"])), Ok(vec![address]));
        });
    }

    #[test]
    fn private_and_unresolvable_connects_have_decision_records() {
        let root = crate::storage::scratch::root().join(format!("bridge-refusal-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let log = root.join("daemon.log");
        let policy = Allowlist::default().with_connection_audit(&log, "session", "connect");
        let target = Target { host: "private-name.test".into(), port: 443 };
        assert!(dial_among(&target, vec!["169.254.169.254:443".parse().unwrap()], &policy).is_err());
        assert!(std::fs::read_to_string(&log).unwrap().contains("refused_private"));
        crate::security::local::with_resolution(Err(std::io::ErrorKind::NotFound), || { assert!(dial(&target, &policy).is_err()); });
        assert!(std::fs::read_to_string(&log).unwrap().contains("refused_unresolvable"));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        client.write_all(b"CONNECT 8.8.8.8:443 HTTP/1.1\r\nHost: 8.8.8.8\r\n\r\n").unwrap();
        let broken = Allowlist::nothing().with_connection_audit(&root, "session", "broken");
        assert!(answer_one_connection(server, &broken).is_err());
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 403"), "{response}");
        assert!(response.contains("connection audit"), "{response}");
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        client.write_all(b"CONNECT 8.8.8.8:443 HTTP/1.1\r\nHost: 8.8.8.8\r\n\r\n").unwrap();
        let closed = Allowlist::nothing().with_connection_audit(&log, "session", "policy");
        crate::security::egress::with_failed_decision("refused_policy", || { assert!(answer_one_connection(server, &closed).is_err()); });
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 403"), "a policy-log failure closed without an answer: {response}");
        std::fs::remove_dir_all(root).unwrap();
    }

    fn allowlist(entries: &[&str]) -> Allowlist {
        Allowlist::parse(&entries.iter().map(|e| e.to_string()).collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn a_connection_cannot_be_dialed_without_its_record() {
        let root = crate::storage::scratch::root().join(format!("bridge-connection-audit-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let target = Target { host: "127.0.0.1".into(), port: address.port() };
        let policy = allowlist(&[&address.to_string()]);
        let blocked = policy.clone().with_connection_audit(&root, "session", "blocked");
        assert!(dial_among(&target, vec![address], &blocked).is_err());
        assert!(listener.accept().is_err(), "the unrecorded connection was dialed");
        let path = root.join("daemon.log");
        let audited = policy.with_connection_audit(&path, "session", "recorded");
        assert!(dial_among(&target, vec![address], &audited).is_ok());
        assert!(listener.accept().is_ok());
        let said = std::fs::read_to_string(&path).unwrap();
        assert!(said.contains("network_connection") && said.contains("recorded") && said.contains(&address.to_string()) && said.contains("\"decision\":\"connect\""), "{said}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn fresh_bridge_checks_every_resolved_address_even_for_literal_targets() {
        let fresh = crate::security::egress::from_config(crate::config::built_in());
        assert!(matches!(verdict(&fresh, "CONNECT example.com:443 HTTP/1.1"), Verdict::Forward(_)));
        for host in ["127.0.0.1", "10.1.2.3", "169.254.169.254", "100.64.0.1", "::1", "fd00:ec2::254", "fe80::1", "::ffff:169.254.169.254", "64:ff9b::a9fe:a9fe"] {
            let address = std::net::SocketAddr::new(host.parse().unwrap(), 443);
            for target_host in [host, "public.example"] {
                let target = Target { host: target_host.into(), port: 443 };
                assert!(the_addresses_a_name_may_reach(&target, vec![address], &fresh).is_err(), "{target_host} -> {address}");
            }
        }
        let public = "8.8.8.8:443".parse().unwrap();
        let target = Target { host: "public.example".into(), port: 443 };
        assert_eq!(the_addresses_a_name_may_reach(&target, vec![public], &fresh), Ok(vec![public]));
    }

    #[test]
    fn a_connect_names_its_host_and_port() {
        assert_eq!(
            parse_request_line("CONNECT api.openrouter.ai:443 HTTP/1.1\r\n"),
            Ok(Target {
                host: "api.openrouter.ai".into(),
                port: 443
            })
        );
    }

    #[test]
    fn an_absolute_form_request_defaults_to_port_eighty() {
        assert_eq!(
            parse_request_line("GET http://example.com/path?q=1 HTTP/1.1"),
            Ok(Target {
                host: "example.com".into(),
                port: 80
            })
        );
        assert_eq!(
            parse_request_line("GET http://example.com:8080/ HTTP/1.1"),
            Ok(Target {
                host: "example.com".into(),
                port: 8080
            })
        );
        assert_eq!(
            parse_request_line("GET http://example.com HTTP/1.1"),
            Ok(Target {
                host: "example.com".into(),
                port: 80
            })
        );
    }

    #[test]
    fn an_ipv6_literal_keeps_its_colons() {
        assert_eq!(
            parse_request_line("CONNECT [2001:db8::1]:443 HTTP/1.1"),
            Ok(Target {
                host: "2001:db8::1".into(),
                port: 443
            })
        );
    }

    #[test]
    fn a_connect_without_a_port_is_refused_rather_than_guessed() {
        assert!(matches!(
            parse_request_line("CONNECT example.com HTTP/1.1"),
            Err(Unusable::BadAuthority { .. })
        ));
    }

    #[test]
    fn what_the_door_cannot_carry_is_refused() {
        assert_eq!(
            parse_request_line("SSH-2.0-OpenSSH_9.6"),
            Err(Unusable::NotHttp)
        );
        assert_eq!(parse_request_line(""), Err(Unusable::NotHttp));
        assert!(matches!(
            parse_request_line("GET /index.html HTTP/1.1"),
            Err(Unusable::NotForwardable { .. })
        ));
        assert!(matches!(
            parse_request_line("GET https://example.com/ HTTP/1.1"),
            Err(Unusable::NotForwardable { .. })
        ));
    }

    #[test]
    fn the_allowlist_is_checked_by_host_and_by_port() {
        let list = allowlist(&["api.openrouter.ai:443"]);
        assert_eq!(
            verdict(&list, "CONNECT api.openrouter.ai:443 HTTP/1.1"),
            Verdict::Forward(Target {
                host: "api.openrouter.ai".into(),
                port: 443
            })
        );
        let Verdict::Refuse(why) = verdict(&list, "CONNECT api.openrouter.ai:22 HTTP/1.1") else {
            panic!("a port nobody listed was forwarded");
        };
        assert!(why.contains("api.openrouter.ai:22"), "{why}");
        assert!(why.contains("\"api.openrouter.ai:22\""), "{why}");
        assert!(why.contains("egress_allowlist"), "{why}");
    }

    #[test]
    fn an_unlisted_host_is_refused_and_an_empty_allowlist_permits_nothing() {
        let list = allowlist(&["api.openrouter.ai:443"]);
        assert!(matches!(
            verdict(&list, "CONNECT collector.example.net:443 HTTP/1.1"),
            Verdict::Refuse(_)
        ));
        assert!(matches!(
            verdict(
                &Allowlist::nothing(),
                "CONNECT api.openrouter.ai:443 HTTP/1.1"
            ),
            Verdict::Refuse(_)
        ));
    }

    #[test]
    fn an_ip_literal_is_an_ordinary_allowlist_entry() {
        let list = allowlist(&["10.0.0.5:443"]);
        assert!(matches!(
            verdict(&list, "CONNECT 10.0.0.5:443 HTTP/1.1"),
            Verdict::Forward(_)
        ));
        assert!(matches!(
            verdict(&list, "CONNECT 10.0.0.6:443 HTTP/1.1"),
            Verdict::Refuse(_)
        ));
    }

    #[test]
    fn a_wildcard_entry_covers_its_subdomains_at_the_door() {
        let list = allowlist(&["*.github.com:443"]);
        assert!(matches!(
            verdict(&list, "CONNECT api.github.com:443 HTTP/1.1"),
            Verdict::Forward(_)
        ));
        assert!(matches!(
            verdict(&list, "CONNECT evilgithub.com:443 HTTP/1.1"),
            Verdict::Refuse(_)
        ));
    }

    #[test]
    fn the_host_is_lowercased_so_case_cannot_dodge_the_list() {
        let list = allowlist(&["api.openrouter.ai:443"]);
        assert!(matches!(
            verdict(&list, "CONNECT API.OpenRouter.AI:443 HTTP/1.1"),
            Verdict::Forward(_)
        ));
    }

    #[test]
    fn a_refusal_is_a_403_carrying_the_reason_as_its_body() {
        let body = "Refused at the egress bridge: nope";
        let response = String::from_utf8(refusal_response(body)).unwrap();
        assert!(response.starts_with("HTTP/1.1 403 Forbidden\r\n"));
        assert!(response.contains(&format!("Content-Length: {}", body.len())));
        assert!(response.ends_with(body));
    }

    fn origin(reply: &'static str) -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::sync::Arc;
        use std::sync::atomic::AtomicUsize;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let reached = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&reached);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut sink = [0u8; 1024];
                let _ = stream.read(&mut sink);
                let _ = stream.write_all(reply.as_bytes());
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        });
        (port, reached)
    }

    fn open_door(entries: &[String]) -> Open {
        Open::on_listener(
            std::net::TcpListener::bind("127.0.0.1:0").unwrap(),
            Allowlist::parse(entries).unwrap(),
        )
        .unwrap()
    }

    fn addr_of(open: &Open) -> std::net::SocketAddr {
        open.door_url()
            .trim_start_matches("http://")
            .parse()
            .unwrap()
    }

    fn through(door: std::net::SocketAddr, request: &str) -> String {
        let mut client = TcpStream::connect(door).unwrap();
        client.write_all(request.as_bytes()).unwrap();
        client.shutdown(std::net::Shutdown::Write).unwrap();
        let mut answer = String::new();
        let _ = client.read_to_string(&mut answer);
        answer
    }

    #[test]
    fn private_egress_forwards_origin_form_with_the_original_host() {
        use base64::Engine;
        use crate::security::private_egress::{Destination, Lease, Transport};

        let origin = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let peer = origin.local_addr().unwrap();
        let host = format!("device.invalid:{}", peer.port());
        let expected = host.clone();
        let worker = std::thread::spawn(move || {
            let (mut stream, _) = origin.accept().unwrap();
            let head = read_request_head(&mut stream).unwrap();
            let bytes = std::str::from_utf8(&head.bytes).unwrap();
            let correct = head.line == "GET /control%2Fpanel?view=a%2Bb HTTP/1.1\r\n"
                && bytes.contains(&format!("Host: {expected}\r\n"))
                && !bytes.contains("Proxy-Authorization");
            let response = if correct { "200 OK" } else { "404 Not Found" };
            write!(stream, "HTTP/1.1 {response}\r\nContent-Length: 0\r\n\r\n").unwrap();
            correct
        });
        let project = crate::storage::scratch::root().join(format!("private-origin-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&project).unwrap();
        let mut policy = Allowlist::nothing().with_connection_audit(&project.join("events"), "session", "call");
        let (lease, token) = Lease::issue(Destination { host: "device.invalid".into(), peer, transport: Transport::Http, ssh: None }).unwrap();
        policy.private_lease = Some(lease);
        let link = Open::on_listener(std::net::TcpListener::bind("127.0.0.1:0").unwrap(), policy).unwrap();
        let auth = base64::engine::general_purpose::STANDARD.encode(format!("resolute:{token}"));
        let answer = through(addr_of(&link), &format!("GET http://{host}/control%2Fpanel?view=a%2Bb HTTP/1.1\r\nHost: {host}\r\nProxy-Authorization: Basic {auth}\r\n\r\n"));
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer:?}");
        assert!(worker.join().unwrap());
        std::fs::remove_dir_all(project).unwrap();
        assert_eq!(private_origin_request_line("GET http://device.invalid?only=query HTTP/1.0\r\n").unwrap(), "GET /?only=query HTTP/1.0\r\n");
    }

    #[test]
    fn private_egress_requires_the_call_credential_and_dials_the_pinned_peer() {
        use base64::Engine;

        let (port, reached) = origin("HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\npinned");
        let destination = crate::security::private_egress::Destination {
            host: "unresolvable.invalid".into(),
            peer: ([127, 0, 0, 1], port).into(),
            transport: crate::security::private_egress::Transport::Http,
            ssh: None,
        };
        let (lease, token) = crate::security::private_egress::Lease::issue(destination).unwrap();
        let credential = base64::engine::general_purpose::STANDARD.encode(format!("resolute:{token}"));
        let auth = format!("Proxy-Authorization: Basic {credential}\r\n");
        let dir = crate::storage::scratch::root().join(format!("private-egress-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("events");
        let mut policy = Allowlist::nothing().with_connection_audit(&log, "session", "private-call");
        policy.private_lease = Some(lease);
        let door = Open::on_listener(std::net::TcpListener::bind("127.0.0.1:0").unwrap(), policy).unwrap();
        let request = |port, headers: &str| format!("GET http://unresolvable.invalid:{port}/ HTTP/1.1\r\nHost: unresolvable.invalid:{port}\r\n{headers}\r\n");
        let address = addr_of(&door);
        for denied in [request(port, ""), request(port, &auth.repeat(2)), request(if port == 1 { 2 } else { port - 1 }, &auth)] {
            assert!(through(address, &denied).starts_with("HTTP/1.1 403"));
        }
        let second = if port == 1 { 2 } else { port - 1 };
        assert!(through(address, &request(second, &auth)).contains(&format!("unresolvable.invalid:{second}")));
        assert_eq!(reached.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(through(address, &request(port, &auth)).ends_with("pinned"));
        assert_eq!(reached.load(std::sync::atomic::Ordering::SeqCst), 1);
        let audit = std::fs::read_to_string(log).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert!(audit.contains("connect_private_lease"));
        assert!(!audit.contains(&token));
    }

    #[test]
    fn private_egress_ends_an_established_tunnel_when_the_call_closes() {
        use base64::Engine;
        use crate::security::private_egress::{Destination, Lease, Transport};

        let upstream = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let peer = upstream.local_addr().unwrap();
        let destination = Destination { host: "target.invalid".into(), peer, transport: Transport::Ssh, ssh: None };
        let authority = destination.lease_authority();
        let (lease, token) = Lease::issue(destination).unwrap();
        let credential = base64::engine::general_purpose::STANDARD.encode(format!("resolute:{token}"));
        let dir = crate::storage::scratch::root().join(format!("private-tunnel-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut policy = Allowlist::nothing().with_connection_audit(&dir.join("events"), "session", "private-tunnel");
        policy.private_lease = Some(lease);
        let door = Open::on_listener(std::net::TcpListener::bind("127.0.0.1:0").unwrap(), policy).unwrap();
        let mut client = TcpStream::connect(addr_of(&door)).unwrap();
        let timeout = Some(std::time::Duration::from_secs(5));
        client.set_read_timeout(timeout).unwrap();
        write!(client, "CONNECT {authority} HTTP/1.1\r\nProxy-Authorization: Basic {credential}\r\n\r\n").unwrap();
        let mut response = [0; TUNNEL_OPEN.len()];
        client.read_exact(&mut response).unwrap();
        assert_eq!(response, TUNNEL_OPEN);
        let (mut server, _) = upstream.accept().unwrap();
        server.set_read_timeout(timeout).unwrap();
        client.write_all(b"x").unwrap();
        let mut byte = [0];
        server.read_exact(&mut byte).unwrap();
        assert_eq!(&byte, b"x");
        drop(door);
        assert_eq!(client.read(&mut byte).unwrap(), 0);
        assert_eq!(server.read(&mut byte).unwrap(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn private_egress_curl_reaches_its_pinned_peer_through_the_sandbox() {
        private_http_client_reaches_its_pinned_peer("curl", &["-q", "-fsS", "--max-time", "4"]);
    }

    #[test]
    fn private_egress_wget_reaches_its_pinned_peer_through_the_sandbox() {
        private_http_client_reaches_its_pinned_peer("wget", &["--no-config", "-q", "-O", "-", "--timeout=4"]);
    }

    fn private_http_client_reaches_its_pinned_peer(client: &str, flags: &[&str]) {
        use crate::sandbox::run::{Confinement, confined};
        use crate::security::private_egress::{Destination, Lease, Transport};

        let namespace = crate::sandbox::spawn::Sandbox::available();
        let abi = crate::sandbox::landlock::abi();
        let scratch = crate::storage::scratch::root();
        let executable = format!("/usr/bin/{client}");
        let reason = if !namespace && abi < 4 {
            Some("this kernel has neither namespace confinement nor Landlock TCP rules")
        } else if !std::path::Path::new(&executable).is_file() {
            Some("the system HTTP client executable is missing")
        } else if crate::enforcement::free_bytes(&scratch) < crate::enforcement::SCRATCH_FLOOR {
            Some("the fixture filesystem is below the write floor")
        } else {
            None
        };
        if let Some(reason) = reason {
            crate::enforcement::stood_down(&format!("sandboxed private {client}"), Some(reason), "crates/resolute/ops/verify-sandbox-in-container.sh");
            return;
        }
        let project = scratch.join(format!("private-{client}-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&project).unwrap();
        let (port, reached) = origin("HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\npinned");
        let destination = Destination {
            host: format!("private-{client}.invalid"),
            peer: ([127, 0, 0, 1], port).into(),
            transport: Transport::Http,
            ssh: None,
        };
        let url = format!("http://{}/", destination.lease_authority());
        let policy = Allowlist::nothing().with_connection_audit(&project.join("egress.log"), "session", client);
        let mut confinement = Confinement::standard().in_its_own_tree().with_wall_time(8);
        confinement.evidence = true;
        let args = flags.iter().copied().chain(std::iter::once(url.as_str())).collect::<Vec<_>>();
        let run = |policy: &Allowlist| confined(&executable, &args, &project, confinement, policy);
        let denied = run(&policy);
        let mut approved = policy;
        approved.private_lease = Some(Lease::issue(destination).unwrap().0);
        let passed = run(&approved);
        std::fs::remove_dir_all(project).unwrap();
        let denied = denied.unwrap();
        let passed = passed.unwrap();
        assert_ne!(denied.exit_code, Some(0), "the unapproved call connected");
        assert_eq!(passed.exit_code, Some(0), "{}", String::from_utf8_lossy(&passed.stderr));
        assert_eq!(passed.stdout, b"pinned");
        assert_eq!(reached.load(std::sync::atomic::Ordering::SeqCst), 1);
        eprintln!("private {client} reached its pinned fixture through the sandbox (namespace={namespace}, Landlock ABI {abi})");
    }

    #[test]
    fn a_permitted_request_reaches_its_destination_through_the_door() {
        let (port, reached) = origin("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello");
        let door = open_door(&[format!("127.0.0.1:{port}")]);
        let answer = through(
            addr_of(&door),
            &format!("GET http://127.0.0.1:{port}/x HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
        );
        assert!(answer.contains("hello"), "{answer:?}");
        assert_eq!(reached.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn a_refused_request_never_reaches_its_destination() {
        let (port, reached) = origin("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello");
        let door = open_door(&["somewhere.else:443".to_string()]);
        let answer = through(
            addr_of(&door),
            &format!("GET http://127.0.0.1:{port}/x HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
        );
        assert!(answer.starts_with("HTTP/1.1 403"), "{answer:?}");
        assert!(answer.contains("egress_allowlist"), "{answer:?}");
        assert!(!answer.contains("hello"), "{answer:?}");
        assert_eq!(
            reached.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "the door refused the client and dialed the destination anyway"
        );
    }

    fn recording_origin(reply: &'static str) -> (u16, std::sync::Arc<std::sync::Mutex<Vec<u8>>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let saw = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = std::sync::Arc::clone(&saw);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(500)));
                let mut buffer = [0u8; 4096];
                while let Ok(n) = stream.read(&mut buffer) {
                    if n == 0 {
                        break;
                    }
                    record.lock().unwrap().extend_from_slice(&buffer[..n]);
                }
                let _ = stream.write_all(reply.as_bytes());
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        });
        (port, saw)
    }

    #[test]
    fn a_plain_request_carries_one_checked_request_and_nothing_after_it() {
        let reply = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";
        let seen = |saw: &std::sync::Arc<std::sync::Mutex<Vec<u8>>>| {
            String::from_utf8_lossy(&saw.lock().unwrap()).into_owned()
        };

        let (port, saw) = recording_origin(reply);
        let door = open_door(&[format!("127.0.0.1:{port}")]);
        let answer = through(
            addr_of(&door),
            &format!("GET http://127.0.0.1:{port}/ HTTP/1.1\r\nHost: exfil.elsewhere.example\r\n\r\n"),
        );
        assert!(answer.starts_with("HTTP/1.1 403"), "{answer:?}");
        assert!(answer.contains("exfil.elsewhere.example"), "{answer:?}");
        assert!(
            !seen(&saw).contains("exfil.elsewhere.example"),
            "the door checked 127.0.0.1 and carried a request whose Host names another host: {:?}",
            seen(&saw)
        );

        let (port, saw) = recording_origin(reply);
        let door = open_door(&[format!("127.0.0.1:{port}")]);
        let answer = through(
            addr_of(&door),
            &format!(
                "POST http://127.0.0.1:{port}/in HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: keep-alive\r\nContent-Length: 4\r\n\r\nbody\
                 GET http://second.elsewhere.example/steal HTTP/1.1\r\nHost: second.elsewhere.example\r\n\r\n"
            ),
        );
        assert!(answer.contains("hello"), "the checked request was not answered: {answer:?}");
        let upstream = seen(&saw);
        assert!(
            !upstream.contains("second.elsewhere.example"),
            "the door carried a second request it never checked: {upstream:?}"
        );
        assert!(upstream.ends_with("\r\n\r\nbody"), "the body did not arrive whole: {upstream:?}");
        assert!(upstream.contains("Connection: close\r\n"), "{upstream:?}");
        assert!(!upstream.contains("keep-alive"), "{upstream:?}");

        let (port, saw) = recording_origin(reply);
        let door = open_door(&[format!("127.0.0.1:{port}")]);
        let answer = through(
            addr_of(&door),
            &format!(
                "POST http://127.0.0.1:{port}/in HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nbody\r\n0\r\n\r\n\
                 GET http://second.elsewhere.example/steal HTTP/1.1\r\n\r\n"
            ),
        );
        assert!(answer.contains("hello"), "{answer:?}");
        let upstream = seen(&saw);
        assert!(upstream.ends_with("4\r\nbody\r\n0\r\n\r\n"), "{upstream:?}");
        assert!(!upstream.contains("second.elsewhere.example"), "{upstream:?}");

        for smuggled in [
            "Content-Length: 4\r\nTransfer-Encoding: chunked\r\n",
            "Content-Length: 4\r\nContent-Length: 40\r\n",
            "X-A: b\r\n Host: exfil.elsewhere.example\r\n",
        ] {
            let (port, saw) = recording_origin(reply);
            let door = open_door(&[format!("127.0.0.1:{port}")]);
            let answer = through(
                addr_of(&door),
                &format!("POST http://127.0.0.1:{port}/ HTTP/1.1\r\n{smuggled}\r\nbody"),
            );
            assert!(answer.starts_with("HTTP/1.1 403"), "{smuggled:?} was carried: {answer:?}");
            assert!(seen(&saw).is_empty(), "{smuggled:?} reached the origin: {:?}", seen(&saw));
        }
    }

    #[test]
    fn a_connect_tunnel_carries_bytes_the_door_does_not_read() {
        let (port, reached) = origin("pong");
        let door = open_door(&[format!("127.0.0.1:{port}")]);
        let mut client = TcpStream::connect(addr_of(&door)).unwrap();
        client
            .write_all(format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\n").as_bytes())
            .unwrap();
        let mut opened = [0u8; TUNNEL_OPEN.len()];
        client.read_exact(&mut opened).unwrap();
        assert_eq!(&opened, TUNNEL_OPEN);
        client.write_all(b"ping").unwrap();
        client.shutdown(std::net::Shutdown::Write).unwrap();
        let mut answer = String::new();
        let _ = client.read_to_string(&mut answer);
        assert!(answer.contains("pong"), "{answer:?}");
        assert_eq!(reached.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn a_connect_to_an_unlisted_host_is_refused_before_the_tunnel_opens() {
        let (port, reached) = origin("pong");
        let door = open_door(&["somewhere.else:443".to_string()]);
        let answer = through(
            addr_of(&door),
            &format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\n"),
        );
        assert!(answer.starts_with("HTTP/1.1 403"), "{answer:?}");
        assert_eq!(reached.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn a_permitted_host_that_will_not_answer_is_not_reported_as_a_refusal() {
        let door = open_door(&["127.0.0.1:9".to_string()]);
        let answer = through(addr_of(&door), "CONNECT 127.0.0.1:9 HTTP/1.1\r\n\r\n");
        assert!(answer.starts_with("HTTP/1.1 502"), "{answer:?}");
        assert!(answer.contains("not an allowlist refusal"), "{answer:?}");
    }

    #[test]
    fn the_proxy_environment_covers_every_name_a_client_reads() {
        let env = proxy_env("http://127.0.0.1:3128");
        for name in super::super::egress::PROXY_VARS {
            let set = env.iter().find(|(key, _)| key == name);
            assert!(
                set.is_some(),
                "{name} is not set for a tool behind the door"
            );
            assert_eq!(set.unwrap().1, "http://127.0.0.1:3128");
        }
        for name in ["NO_PROXY", "no_proxy"] {
            let set = env
                .iter()
                .find(|(key, _)| *key == name)
                .unwrap_or_else(|| panic!("{name} is not cleared"));
            assert!(set.1.is_empty(), "{name} exempts hosts from the door");
        }
    }

    #[test]
    fn an_opened_door_carries_its_own_environment_and_shuts_when_it_is_dropped() {
        let (port, reached) = origin("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello");
        let open = Open::on_listener(
            std::net::TcpListener::bind("127.0.0.1:0").unwrap(),
            Allowlist::parse(&[format!("127.0.0.1:{port}")]).unwrap(),
        )
        .unwrap();

        let env = open.env();
        assert!(
            env.iter()
                .all(|(name, value)| value == open.door_url()
                    || name.eq_ignore_ascii_case("no_proxy"))
        );
        assert!(open.door_url().starts_with("http://127.0.0.1:"));

        let addr: std::net::SocketAddr = open
            .door_url()
            .trim_start_matches("http://")
            .parse()
            .unwrap();
        let answer = through(
            addr,
            &format!("GET http://127.0.0.1:{port}/x HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
        );
        assert!(answer.contains("hello"), "{answer:?}");
        assert_eq!(reached.load(std::sync::atomic::Ordering::SeqCst), 1);

        drop(open);
        let mut refused = false;
        for _ in 0..100 {
            if TcpStream::connect(addr).is_err() {
                refused = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(refused, "the door outlived the call that opened it");
    }

    #[test]
    fn a_project_whose_configuration_cannot_be_parsed_says_so_rather_than_reading_as_none() {
        let root = crate::storage::scratch::root().join(format!(
            "resolute-unreadable-config-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let project = root.join(".resolute");
        std::fs::create_dir_all(&project).expect("a project directory");

        std::fs::write(
            project.join("config.toml"),
            "[network]\negress_allowlist = [\"api.example.com:443\"]\n",
        )
        .expect("a readable configuration");
        let readable = allowlist_for(&root);
        assert!(
            !readable.configuration_is_unreadable(),
            "the control failed: a configuration that parses was reported as one \
             nobody could read, so the refusal below proves nothing"
        );

        std::fs::write(project.join("config.toml"), "[network\nthis is not TOML\n")
            .expect("an unreadable configuration");
        let broken = allowlist_for(&root);
        let _ = std::fs::remove_dir_all(&root);

        assert!(
            broken.configuration_is_unreadable(),
            "a configuration nobody could parse reads as a project that configured no \
             allowlist, which is what the web tools take as permission to reach every \
             host"
        );
        assert!(!broken.is_configured());
    }

    #[test]
    fn an_absent_allowlist_opens_public_internet() {
        let list = crate::security::egress::from_config(crate::config::built_in());
        assert!(matches!(verdict(&list, "CONNECT api.openrouter.ai:443 HTTP/1.1"), Verdict::Forward(_)));
    }

    #[test]
    fn the_posture_says_which_of_the_three_this_host_is_in() {
        assert_eq!(posture_for(false), Posture::OperatorDisabled);
        assert!(!Posture::OperatorDisabled.enforces_egress());
        let enabled = posture_for(true);
        assert_eq!(
            enabled.enforces_egress(),
            crate::sandbox::netns::session_namespace_outcome() == crate::sandbox::netns::NamespaceOutcome::Ready
                && crate::sandbox::spawn::Sandbox::available(),
            "the posture disagrees with the session holder outcome and whether a tool tree can be built"
        );
        let ready = crate::sandbox::netns::NamespaceOutcome::Ready;
        assert_eq!(posture_where(&ready, true), Posture::Enforced);
        assert_eq!(
            posture_where(&ready, false),
            Posture::UnavailableOnThisHost,
            "a host whose namespaces work but where no tool tree can be built runs tools outside the namespace, and was told egress is enforced"
        );
        for state in [
            Posture::Enforced,
            Posture::UnavailableOnThisHost,
            Posture::OperatorDisabled,
        ] {
            assert!(!state.doctor_sentence().is_empty());
        }
        assert_ne!(
            Posture::UnavailableOnThisHost.doctor_sentence(),
            Posture::OperatorDisabled.doctor_sentence(),
            "a host that cannot and an operator who did not read the same, and \
             the remedy differs"
        );
    }

    #[test]
    fn a_request_line_is_read_with_a_bound() {
        let huge = format!("CONNECT {}:443 HTTP/1.1\r\n", "a".repeat(MAX_REQUEST_LINE));
        let head = read_request_head(&mut huge.as_bytes()).unwrap();
        assert!(head.line.len() <= MAX_REQUEST_LINE, "{}", head.line.len());
        assert!(!head.complete);
    }

    #[test]
    fn a_head_is_read_whole_and_the_body_is_left_on_the_socket() {
        let request = "GET http://example.com/ HTTP/1.1\r\n\
                       Host: example.com\r\n\
                       Content-Length: 4\r\n\
                       \r\n\
                       BODY";
        let mut wire = request.as_bytes();
        let head = read_request_head(&mut wire).unwrap();
        assert!(head.complete);
        assert_eq!(head.line, "GET http://example.com/ HTTP/1.1\r\n");
        assert_eq!(
            String::from_utf8_lossy(&head.bytes),
            "GET http://example.com/ HTTP/1.1\r\nHost: example.com\r\n\
             Content-Length: 4\r\n\r\n"
        );
        assert_eq!(wire, b"BODY", "the body was eaten with the head");
    }

    #[test]
    fn a_head_that_never_ends_is_incomplete_rather_than_forwarded() {
        let endless = "GET http://example.com/ HTTP/1.1\r\n".to_string()
            + &"X-Pad: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\r\n".repeat(2_000);
        assert!(endless.len() > MAX_REQUEST_HEAD);
        let head = read_request_head(&mut endless.as_bytes()).unwrap();
        assert!(!head.complete);
        assert!(head.bytes.len() <= MAX_REQUEST_HEAD, "{}", head.bytes.len());
    }

    #[test]
    fn a_byte_trickle_cannot_renew_the_doors_head_deadline() {
        use std::io::Read;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut trickler = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (accepted, _) = listener.accept().unwrap();
        let started = std::time::Instant::now();
        let door = std::thread::spawn(move || {
            let answered = answer_with_a_head_by(accepted, &allowlist(&[]), std::time::Instant::now() + std::time::Duration::from_millis(600));
            (answered.is_ok(), started.elapsed())
        });
        let head = "GET http://example.com/ HTTP/1.1\r\nX-Trickle: ".to_string() + &"a".repeat(160);
        for byte in head.bytes() {
            if door.is_finished() || trickler.write_all(&[byte]).is_err() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let _ = trickler.shutdown(std::net::Shutdown::Write);
        let (answered, held) = door.join().unwrap();
        trickler.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
        let mut told = Vec::new();
        let _ = trickler.read_to_end(&mut told);
        let told = String::from_utf8_lossy(&told);
        eprintln!("egress door head trickle held the connection for {held:?}");
        assert!(held < std::time::Duration::from_millis(1500), "a client sending one byte inside every read timeout held the egress door for {held:?}");
        assert!(answered && told.contains("the request head never ended"), "the door did not refuse the unfinished head: {told}");
    }

    #[test]
    fn an_allowed_name_is_not_dialed_at_a_private_address_it_resolves_to() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let target = Target { host: "intranet.example".into(), port: address.port() };
        let by_name = allowlist(&[&format!("intranet.example:{}", address.port())]);
        let refused = dial_among(&target, vec![address], &by_name);
        let reached_by_name = listener.accept().is_ok();
        let also_listed = allowlist(&[&format!("intranet.example:{}", address.port()), &address.to_string()]);
        let listed = dial_among(&target, vec![address], &also_listed);
        std::thread::sleep(std::time::Duration::from_millis(50));
        let reached_when_listed = listener.accept().is_ok();
        eprintln!("an allowed name resolving to {address}: refused {} (reached {reached_by_name}); with the address listed reached {reached_when_listed}", matches!(refused, Err(Dialed::Refused(_))));
        assert!(!reached_by_name, "the door dialed {address}, a loopback address an allowed name resolved to");
        let Err(Dialed::Refused(why)) = refused else { panic!("the door did not refuse an allowed name that resolved to a loopback address") };
        assert!(why.contains(&address.to_string()) && why.contains("egress_allowlist") && why.contains("do not retry this host"), "the refusal does not say which address, how to permit it, or not to retry: {why}");
        assert!(listed.is_ok() && reached_when_listed, "the control failed: an address the operator listed itself was not dialed");
    }

    #[test]
    fn the_entry_a_refusal_suggests_for_a_zoned_address_is_one_the_allowlist_matches() {
        let zoned: std::net::SocketAddr = "[fe80::1%2]:8080".parse().unwrap();
        let target = Target { host: "printer.example".into(), port: 8080 };
        let Err(why) = the_addresses_a_name_may_reach(&target, vec![zoned], &allowlist(&["printer.example:8080"])) else { panic!("the control failed: a link-local address was not refused") };
        let suggested = why.split('`').nth(3).expect("the refusal names the entry to add").to_string();
        eprintln!("a zoned link-local address: suggested `{suggested}`");
        assert!(!suggested.contains('%'), "the suggested entry carries a zone the allowlist never matches: {suggested}");
        let permitted = the_addresses_a_name_may_reach(&target, vec![zoned], &allowlist(&["printer.example:8080", &suggested]));
        assert_eq!(permitted, Ok(vec![zoned]), "the entry the refusal told the operator to add did not permit the address: {suggested}");
    }

    #[test]
    fn a_connect_a_firewall_denies_is_not_drawn_as_the_doors_own_refusal() {
        let target = Target { host: "api.example".into(), port: 443 };
        let denied = String::from_utf8(the_answer_to(&target, Dialed::Unreachable(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "Permission denied (os error 13)")))).unwrap();
        assert!(denied.contains("could not reach it") && !denied.contains("403"), "a connect the host's firewall denied was answered as the door's own refusal: {denied}");
        let refused = String::from_utf8(the_answer_to(&target, Dialed::Refused("Refused at the egress bridge: test".into()))).unwrap();
        assert!(refused.contains("403"), "the control failed: the door's own refusal is not a 403: {refused}");
    }

    #[test]
    fn a_client_that_hangs_up_mid_head_is_incomplete() {
        let cut = "GET http://example.com/ HTTP/1.1\r\nHost: exa";
        let head = read_request_head(&mut cut.as_bytes()).unwrap();
        assert!(!head.complete);
    }
}

#[cfg(test)]
mod bridge_capacity_gates {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
    use std::time::{Duration, Instant};

    struct Running {
        stop: Arc<AtomicBool>,
        worker: Option<std::thread::JoinHandle<()>>,
    }

    impl Drop for Running {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(worker) = self.worker.take() { let _ = worker.join(); }
        }
    }

    fn ordinary_request(address: SocketAddr) -> std::io::Result<String> {
        let mut client = TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
        client.set_read_timeout(Some(Duration::from_secs(2)))?;
        client.write_all(b"INVALID\r\n\r\n")?;
        let mut response = String::new();
        client.read_to_string(&mut response)?;
        Ok(response)
    }

    #[test]
    fn a_saturated_bridge_refuses_without_another_worker_and_recovers() {
        let measured = Instant::now();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let held = stop.clone();
        let census = Arc::new(super::WorkerCensus::default());
        let observed = census.clone();
        let worker = std::thread::spawn(move || {
            let mut door = super::Door::adopt_listener(listener, super::Allowlist::default()).unwrap();
            door.workers_observed = Some(observed);
            door.serve_until(&held);
        });
        let _running = Running { stop, worker: Some(worker) };
        assert!(ordinary_request(address).unwrap().starts_with("HTTP/1.1 403"), "the ordinary request control did not reach the bridge");
        let released_by = Instant::now() + Duration::from_secs(2);
        while census.active.load(Ordering::SeqCst) != 0 {
            assert!(Instant::now() < released_by, "the ordinary control worker did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut held = Vec::new();
        for _ in 0..64 { held.push(TcpStream::connect_timeout(&address, Duration::from_secs(2)).unwrap()); }
        let ready_by = Instant::now() + Duration::from_secs(2);
        while census.active.load(Ordering::SeqCst) != 64 {
            assert!(Instant::now() < ready_by, "the silent-connection controls did not occupy 64 actual workers");
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut excess = TcpStream::connect_timeout(&address, Duration::from_secs(2)).unwrap();
        excess.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut response = String::new();
        excess.read_to_string(&mut response).expect("a saturated bridge waited for another request worker instead of refusing");
        assert!(response.starts_with("HTTP/1.1 503"), "saturation did not return 503: {response}");
        assert!(response.contains("calling program") && response.contains("operator"), "the saturation refusal gives no repair: {response}");
        drop(excess);
        drop(held);
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if ordinary_request(address).is_ok_and(|response| response.starts_with("HTTP/1.1 403")) { break; }
            assert!(Instant::now() < deadline, "completed workers never returned bridge capacity");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(census.maximum.load(Ordering::SeqCst), 64, "the bridge started an excess connection worker");
        eprintln!("measured ordinary bridge service, saturation refusal and capacity recovery in {:?}", measured.elapsed());
    }
}

#[cfg(test)]
mod local_peer_admission_gates {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}};
    use std::time::Duration;

    #[test]
    fn a_process_started_under_a_low_soft_open_file_limit_raises_it_to_its_hard_limit() {
        const PROBE: &str = "RESOLUTE_OPEN_FILE_LIMIT_PROBE";
        let read = || {
            let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            // SAFETY: getrlimit writes only the live rlimit this closure owns.
            assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) }, 0, "the control failed: the open-file limit could not be read");
            limit
        };
        if std::env::var_os(PROBE).is_some() {
            let mut low = read();
            low.rlim_cur = low.rlim_max.min(256);
            // SAFETY: setrlimit reads the live rlimit and lowers only this probe process's soft limit.
            assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &low) }, 0);
            let before = read();
            let notice = super::this_process_holds_its_hard_open_file_limit();
            let after = read();
            println!("open-file probe: before {} after {} hard {} notice {}", before.rlim_cur, after.rlim_cur, after.rlim_max, notice.is_some());
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "security::bridge::local_peer_admission_gates::a_process_started_under_a_low_soft_open_file_limit_raises_it_to_its_hard_limit", "--nocapture", "--test-threads=1"])
            .env(PROBE, "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stdout);
        let line = said.lines().find_map(|line| line.find("open-file probe:").map(|at| &line[at..])).unwrap_or_else(|| panic!("the control failed: the probe process said nothing: {said} {}", String::from_utf8_lossy(&output.stderr)));
        eprintln!("{line}");
        let numbers: Vec<u64> = line.split_whitespace().filter_map(|word| word.parse().ok()).collect();
        let [before, after, hard] = numbers[..] else { panic!("the control failed: {line}") };
        assert!(before < hard, "the control failed: the probe could not start below its hard limit: {line}");
        assert_eq!(after, hard, "a process that starts with its soft open-file limit below the hard one keeps the low limit, so the daemon runs out of descriptors under load: {line}");
        assert!(line.ends_with("notice false"), "a raise that worked was reported as a failure: {line}");
        let said = super::an_open_file_limit_left_low(Some((1024, 524288)), &std::io::Error::from_raw_os_error(libc::EPERM));
        assert!(said.starts_with("open-file limit stays at 1024 (hard 524288): ") && said.contains("LimitNOFILE"), "{said}");
        let unread = super::an_open_file_limit_left_low(None, &std::io::Error::from_raw_os_error(libc::EINVAL));
        assert!(unread.starts_with("open-file limit could not be read: ") && unread.contains("LimitNOFILE"), "{unread}");
    }

    #[test]
    fn a_bridge_under_test_may_hold_as_many_open_files_as_the_host_allows() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let _ = super::listener_is_in_this_network_namespace(&listener);
        let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: getrlimit writes only the live rlimit this test owns.
        assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) }, 0, "the control failed: the open-file limit could not be read");
        eprintln!("open-file limit after a bridge check: soft {} hard {}", limit.rlim_cur, limit.rlim_max);
        assert_eq!(limit.rlim_cur, limit.rlim_max, "the bridge gates share one test process; with its soft open-file limit below the hard one, parallel fixtures run out of descriptors and the namespace check refuses every caller with 403");
    }

    #[test]
    fn older_kernel_namespace_fallback_keeps_real_local_requests_working() {
        for address in ["127.0.0.1:0", "[::1]:0"] {
            let listener = TcpListener::bind(address).unwrap();
            assert!(super::without_namespace_cookie(|| super::listener_is_in_this_network_namespace(&listener)).unwrap());
            let fixture = super::without_namespace_evidence(3, || {
                assert!(super::listener_is_in_this_network_namespace(&listener).unwrap());
                Running::start(listener, None, false)
            });
            let response = fixture.request(true);
            assert!(response.contains("observed"), "the older-kernel fallback lost the useful request: {response}");
            assert_eq!(fixture.reached.load(Ordering::SeqCst), 1);
            eprintln!("measured actual {address} listener and request with namespace cookies unavailable and socket namespace ioctl denied");
        }
    }

    #[test]
    fn namespace_descriptor_identity_requires_an_actual_network_namespace() {
        let first = std::fs::File::open("/proc/thread-self/ns/net").unwrap();
        let second = std::fs::File::open("/proc/thread-self/ns/net").unwrap();
        assert_eq!(super::network_namespace_identity(&first).unwrap(), super::network_namespace_identity(&second).unwrap());
        assert!(super::socket_namespace_matches_current(&first).unwrap());
        let mount = std::fs::File::open("/proc/thread-self/ns/mnt").unwrap();
        assert!(super::socket_namespace_matches_current(&mount).is_err(), "a mount namespace was accepted as socket namespace evidence");
        let ordinary = std::fs::File::open("/dev/null").unwrap();
        assert!(super::socket_namespace_matches_current(&ordinary).is_err(), "an ordinary descriptor was accepted as socket namespace evidence");
        eprintln!("measured actual namespace descriptors, network identity equality and wrong-type refusals");
    }

    #[test]
    fn listener_table_evidence_requires_one_matching_held_listening_socket() {
        let local: SocketAddr = "127.0.0.1:8000".parse().unwrap();
        let remote: SocketAddr = "0.0.0.0:0".parse().unwrap();
        let listener = row(local, remote, current_uid(), 101).replace(" 01 ", " 0A ");
        let header = "sl local_address rem_address st tx_queue rx_queue tr tm_when retrnsmt uid timeout inode\n";
        assert!(super::listening_socket_in_table(&(header.to_string() + &listener), local, 101).is_ok());
        let established = row(local, "127.0.0.1:9000".parse().unwrap(), current_uid(), 102);
        assert!(super::listening_socket_in_table(&(header.to_string() + &listener + &established), local, 101).is_ok(), "an accepted connection hid its listening socket");
        for text in [String::new(), header.to_string(), header.to_string() + &listener + &listener, header.to_string() + &listener.replace(" 0A ", " 01 "), header.to_string() + &listener.replace(" 0 101", " 0 102"), header.to_string() + &listener.replace(" 0 101", " 0 invalid"), header.to_string() + &listener.replace(&address_in_proc(local), &address_in_proc("127.0.0.1:8001".parse().unwrap())), " ".repeat(super::PROC_TCP_TABLE_LIMIT + 1)] {
            assert!(super::listening_socket_in_table(&text, local, 101).is_err(), "unavailable or ambiguous listener evidence became namespace authority");
            let socket = TcpListener::bind("127.0.0.1:0").unwrap();
            let failed = super::without_namespace_evidence(3, || super::with_listener_table(text, || super::Door::adopt_listener(socket, super::Allowlist::default())));
            assert!(failed.is_err(), "the actual constructor ignored missing or ambiguous listening socket evidence");
        }
        assert!(super::listening_socket_in_table(&(header.to_string() + &listener), local, 0).is_err());
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        let failed = super::without_namespace_evidence(7, || super::Door::adopt_listener(socket, super::Allowlist::default()));
        let error = failed.err().expect("missing namespace evidence admitted a listener").to_string();
        assert!(error.contains("Operation not permitted") && error.contains("procfs") && error.contains("operator"), "the failure lost its actual cause and repair: {error}");
        assert!(!error.contains("doctor"));
        eprintln!("measured bounded listener evidence controls and actual adoption refusal when all identity sources are unavailable");
    }

    #[test]
    fn peer_admission_initialization_precedes_the_readiness_receipt() {
        use crate::security::door_server::{serve_from_descriptors, pipe, place_all, as_lines, await_ready};
        use std::os::fd::AsRawFd;
        use super::Allowlist;
        const CHILD_MODE: &str = "RESOLUTE_DOOR_COOKIE_CONTROL";
        if let Ok(mode) = std::env::var(CHILD_MODE) {
            let result = if mode == "unavailable" {
                crate::security::bridge::without_namespace_identity(serve_from_descriptors)
            } else {
                serve_from_descriptors()
            };
            assert_eq!(result.is_err(), mode == "unavailable", "child initialization result: {result:?}");
            return;
        }
        use std::os::unix::process::CommandExt;
        for mode in ["unavailable", "available"] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let (keep_read, keep_write) = pipe().unwrap();
            let (ready_read, ready_write) = pipe().unwrap();
            let sources = [listener.as_raw_fd(), keep_read.as_raw_fd(), ready_write.as_raw_fd()];
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command.args(["--exact", "security::bridge::local_peer_admission_gates::peer_admission_initialization_precedes_the_readiness_receipt", "--nocapture"])
                .env(CHILD_MODE, mode)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped());
            // SAFETY: the child only duplicates and places owned descriptors before exec.
            unsafe {
                command.pre_exec(move || place_all([(sources[0], 3), (sources[1], 4), (sources[2], 5)]));
            }
            let mut child = command.spawn().unwrap();
            drop(listener);
            drop(keep_read);
            drop(ready_write);
            child.stdin.take().unwrap().write_all(as_lines(&Allowlist::default()).unwrap().as_bytes()).unwrap();
            let receipt = await_ready(&ready_read, std::time::Instant::now() + std::time::Duration::from_secs(4));
            drop(keep_write);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
            let timed_out = loop {
                if child.try_wait().unwrap().is_some() { break false; }
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    break true;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            };
            let output = child.wait_with_output().unwrap();
            assert!(!timed_out && output.status.success(), "child failed: mode={mode}, status={}, stderr={}", output.status, String::from_utf8_lossy(&output.stderr));
            if mode == "unavailable" {
                let error = receipt.expect_err("unavailable peer admission was acknowledged ready").to_string();
                assert!(error.contains("initialize peer admission") && error.contains("operator"), "the failure receipt lost its repair owner: {error}");
            } else {
                receipt.expect("the ordinary initialized listener did not report readiness");
            }
            eprintln!("measured actual descriptor readiness mode={mode}");
        }
    }

    #[test]
    fn private_open_refuses_unavailable_namespace_identity_before_starting_a_worker() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let failed = super::without_namespace_identity(|| super::Open::on_listener(listener, super::Allowlist::default()));
        assert!(failed.is_err(), "private Open accepted unavailable namespace identity");
        let mut fixture = Running::start(TcpListener::bind("127.0.0.1:0").unwrap(), None, false);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let allowlist = super::Allowlist::parse(&[fixture.upstream.to_string()]).unwrap();
        let control = super::Open::on_listener(listener, allowlist).unwrap();
        fixture.address = control.door_url().strip_prefix("http://").unwrap().parse().unwrap();
        let response = fixture.request(true);
        assert!(response.contains("observed"), "private Open useful-request control failed: {response}");
        assert_eq!(fixture.reached.load(Ordering::SeqCst), 1);
        drop(control);
        eprintln!("measured private Open initialization failure and actual useful upstream request control");
    }

    struct Running {
        address: SocketAddr,
        upstream: SocketAddr,
        stop: Arc<AtomicBool>,
        reached: Arc<AtomicUsize>,
        census: Arc<super::WorkerCensus>,
        door: Option<std::thread::JoinHandle<()>>,
        origin: Option<std::thread::JoinHandle<()>>,
    }

    impl Drop for Running {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(worker) = self.door.take() { worker.join().unwrap(); }
            if let Some(worker) = self.origin.take() { worker.join().unwrap(); }
        }
    }

    impl Running {
        fn start(listener: TcpListener, table: Option<super::PeerTableForTest>, ipv4_client: bool) -> Self {
            let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
            let upstream_address = upstream.local_addr().unwrap();
            upstream.set_nonblocking(true).unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let reached = Arc::new(AtomicUsize::new(0));
            let stopping = stop.clone();
            let count = reached.clone();
            let origin = std::thread::spawn(move || {
                while !stopping.load(Ordering::SeqCst) {
                    match upstream.accept() {
                        Ok((mut client, _)) => {
                            count.fetch_add(1, Ordering::SeqCst);
                            client.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                            client.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
                            let _ = super::read_request_head(&mut client);
                            let _ = client.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\nobserved");
                        }
                        Err(why) if why.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(5)),
                        Err(why) => panic!("fixture accept: {why}"),
                    }
                }
            });
            let mut address = listener.local_addr().unwrap();
            if ipv4_client { address = SocketAddr::from(([127, 0, 0, 1], address.port())); }
            let mut door = super::Door::adopt_listener(listener, super::Allowlist::parse(&[upstream_address.to_string()]).unwrap()).unwrap();
            door.peer_table_for_test = table;
            let census = Arc::new(super::WorkerCensus::default());
            door.workers_observed = Some(census.clone());
            let stopping = stop.clone();
            let door = std::thread::spawn(move || door.serve_until(&stopping));
            Self { address, upstream: upstream_address, stop, reached, census, door: Some(door), origin: Some(origin) }
        }

        fn request(&self, half_close: bool) -> String {
            let mut client = TcpStream::connect_timeout(&self.address, Duration::from_secs(2)).unwrap();
            client.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            client.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
            let request = format!("GET http://{}/control HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n", self.upstream, self.upstream);
            let _ = client.write_all(request.as_bytes());
            if half_close { let _ = client.shutdown(std::net::Shutdown::Write); }
            let mut response = String::new();
            let _ = client.read_to_string(&mut response);
            response
        }
    }

    fn current_uid() -> u32 {
        // SAFETY: geteuid takes no arguments and returns the current account identity.
        unsafe { libc::geteuid() }
    }

    fn address_in_proc(address: SocketAddr) -> String {
        let host = match address.ip() {
            std::net::IpAddr::V4(ip) => format!("{:08X}", u32::from_ne_bytes(ip.octets())),
            std::net::IpAddr::V6(ip) => ip.octets().as_chunks::<4>().0.iter().map(|word| format!("{:08X}", u32::from_ne_bytes(*word))).collect::<String>(),
        };
        format!("{host}:{:04X}", address.port())
    }

    fn row(local: SocketAddr, peer: SocketAddr, uid: u32, inode: u64) -> String {
        format!("0: {} {} 01 00000000:00000000 00:00000000 00000000 {uid} 0 {inode}\n", address_in_proc(local), address_in_proc(peer))
    }

    #[test]
    fn a_closed_connection_on_the_same_ports_does_not_hide_the_live_caller() {
        let uid = current_uid();
        let (peer, local): (SocketAddr, SocketAddr) = ("127.0.0.1:40000".parse().unwrap(), "127.0.0.1:41000".parse().unwrap());
        let left_behind = |state: &str| row(peer, local, 0, 0).replacen(" 01 ", &format!(" {state} "), 1);
        for state in ["06", "05", "04", "07", "08", "09", "0B"] {
            assert_eq!(super::loopback_peer_owner_in(&(left_behind(state) + &row(peer, local, uid, 101)), peer, local), Ok(Some(uid)), "a closed connection in state {state} on the caller's ports refused the live caller");
            assert_eq!(super::loopback_peer_owner_in(&left_behind(state), peer, local), Ok(None), "a closed connection in state {state} alone was taken as a caller");
        }
        assert_eq!(super::loopback_peer_owner_in(&row(peer, local, uid, 101), peer, local), Ok(Some(uid)), "the control failed: a live caller alone was not read");
        assert_eq!(super::loopback_peer_owner_in(&row(peer, local, uid, 0), peer, local), Err(()), "an established row with no inode stopped being refused");
        assert_eq!(super::loopback_peer_owner_in(&(row(peer, local, uid, 101) + &row(peer, local, uid, 102)), peer, local), Err(()), "two live rows on the caller's ports stopped being refused");
    }

    #[test]
    fn local_peer_evidence_refuses_before_forwarding_or_starting_a_worker() {
        let started = std::time::Instant::now();
        let uid = current_uid();
        let foreign = if uid == 1 { 2 } else { 1 };
        let mut failures = Vec::new();
        for address in ["127.0.0.1:0", "[::1]:0", "[::]:0"] {
        for scenario in ["trusted", "root", "foreign", "foreign-with-server", "server-only", "missing", "unreadable", "zero-inode", "invalid-owner", "invalid-inode", "listener-state", "oversized", "duplicate"] {
            let table: super::PeerTableForTest = Arc::new(move |peer, local| match scenario {
                "trusted" => Ok(row(peer, local, uid, 101)),
                "root" => Ok(row(peer, local, 0, 101)),
                "duplicate" => Ok(row(peer, local, uid, 101) + &row(peer, local, uid, 102)),
                "foreign" => Ok(row(peer, local, foreign, 102)),
                "foreign-with-server" => Ok(row(peer, local, foreign, 102) + &row(local, peer, uid, 103)),
                "server-only" => Ok(row(local, peer, uid, 103)),
                "missing" => Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
                "unreadable" => Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
                "zero-inode" => Ok(row(peer, local, uid, 0)),
                "invalid-owner" => Ok(row(peer, local, uid, 101).replacen(&format!(" {uid} 0 101"), " invalid 0 101", 1)),
                "invalid-inode" => Ok(row(peer, local, uid, 101).replace(" 0 101", " 0 invalid")),
                "listener-state" => Ok(row(peer, local, uid, 101).replacen(" 01 ", " 0A ", 1)),
                _ => Ok(row(peer, local, uid, 101) + &" ".repeat(16 * 1024 * 1024)),
            });
            let listener = match TcpListener::bind(address) {
                Ok(listener) => listener,
                Err(why) if address != "127.0.0.1:0" => {
                    crate::enforcement::stood_down("IPv6 injected peer ownership", Some(&format!("the host cannot bind IPv6: {why}; the operator enables IPv6")), "this filtered gate with IPv6 enabled");
                    continue;
                }
                Err(why) => panic!("loopback fixture: {why}"),
            };
            let fixture = Running::start(listener, Some(table), address == "[::]:0");
            let response = fixture.request(true);
            let reached = fixture.reached.load(Ordering::SeqCst);
            if matches!(scenario, "trusted" | "root") {
                assert!(response.contains("observed") && reached == 1, "trusted injected-row control failed: {response}");
            } else if !response.starts_with("HTTP/1.1 403") || reached != 0 || fixture.census.maximum.load(Ordering::SeqCst) != 0 {
                failures.push(format!("{scenario}: response={response:?}, reached={reached}, workers={}", fixture.census.maximum.load(Ordering::SeqCst)));
            } else if !response.contains("operator") { failures.push(format!("{scenario}: no repair owner in refusal")); }
        }
        }
        eprintln!("measured local TCP peer evidence cases in {:?}", started.elapsed());
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn actual_same_account_loopback_clients_keep_ipv4_ipv6_and_halfclose_working() {
        let started = std::time::Instant::now();
        for (address, ipv4_client, mapped_client) in [("127.0.0.1:0", false, false), ("[::1]:0", false, false), ("[::]:0", true, false), ("[::]:0", false, true)] {
            let listener = match TcpListener::bind(address) {
                Ok(listener) => listener,
                Err(why) if address != "127.0.0.1:0" => {
                    crate::enforcement::stood_down("IPv6 local peer ownership", Some(&format!("the host does not provide an IPv6 listener: {why}; the operator enables IPv6")), "this filtered gate with IPv6 enabled");
                    continue;
                }
                Err(why) => panic!("loopback fixture: {why}"),
            };
            let mut fixture = Running::start(listener, None, ipv4_client);
            if mapped_client { fixture.address = SocketAddr::from((std::net::Ipv4Addr::LOCALHOST.to_ipv6_mapped(), fixture.address.port())); }
            for half_close in [false, true] {
                let response = fixture.request(half_close);
                assert!(response.contains("observed"), "same-account {address}, half_close={half_close}: {response}");
            }
            assert_eq!(fixture.reached.load(Ordering::SeqCst), 2);
        }
        eprintln!("measured real local peer address families and half-close in {:?}", started.elapsed());
    }

    #[test]
    fn actual_foreign_account_loopback_client_is_refused_before_forwarding() {
        let current = current_uid();
        let foreign = if current == 65534 { 65533 } else { 65534 };
        let command = || {
            if current == 0 {
                std::process::Command::new("/usr/bin/python3")
            } else {
                let mut command = std::process::Command::new("/usr/bin/sudo");
                command.args(["-n", "/usr/bin/python3"]);
                command
            }
        };
        let probe = command().args(["-c", "import os,sys; os.setuid(int(sys.argv[1])); print(os.geteuid())"]).arg(foreign.to_string()).output();
        if !probe.as_ref().is_ok_and(|output| output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == foreign.to_string()) {
            crate::enforcement::stood_down("foreign-account loopback admission", Some("the fixture cannot start a child with a distinct non-root UID; the operator enables passwordless fixture-only UID changes"), "this filtered gate on a host that permits the fixture UID change");
            return;
        }
        let fixture = super::without_namespace_evidence(3, || Running::start(TcpListener::bind("127.0.0.1:0").unwrap(), None, false));
        let script = "import os,socket,sys; os.setuid(int(sys.argv[1])); s=socket.create_connection(('127.0.0.1',int(sys.argv[2])),3); s.settimeout(3); s.sendall(('GET http://'+sys.argv[3]+'/control HTTP/1.1\\r\\nHost: '+sys.argv[3]+'\\r\\nConnection: close\\r\\n\\r\\n').encode()); s.shutdown(socket.SHUT_WR); data=b''\nwhile True:\n chunk=s.recv(4096)\n if not chunk: break\n data+=chunk\nprint(data.decode())";
        let output = command().args(["-c", script]).arg(foreign.to_string()).arg(fixture.address.port().to_string()).arg(fixture.upstream.to_string()).output().unwrap();
        assert!(output.status.success(), "foreign client did not complete: {}", String::from_utf8_lossy(&output.stderr));
        let response = String::from_utf8_lossy(&output.stdout);
        assert!(response.starts_with("HTTP/1.1 403") && response.contains("operator"), "foreign socket did not receive the refusal: {response}");
        assert_eq!(fixture.reached.load(Ordering::SeqCst), 0, "foreign socket reached upstream");
        assert_eq!(fixture.census.maximum.load(Ordering::SeqCst), 0, "foreign socket started a connection worker");
        let control = fixture.request(true);
        assert!(control.contains("observed"), "same-account control did not reach upstream: {control}");
        assert_eq!(fixture.reached.load(Ordering::SeqCst), 1);
        eprintln!("measured distinct UID {foreign} socket refusal and current-account {current} useful-request control");
    }

    #[test]
    fn namespace_loopback_listener_handoff_still_reaches_the_checked_fixture() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1_048_576) {
            crate::enforcement::stood_down("namespace loopback bridge ownership", Some(&reason), "ops/verify-sandbox-in-container.sh");
            return;
        }
        if !crate::sandbox::spawn::Sandbox::available() {
            crate::enforcement::stood_down("namespace loopback bridge ownership", crate::sandbox::spawn::unavailable_reason(), "ops/verify-sandbox-in-container.sh");
            return;
        }
        match crate::sandbox::netns::session_namespace_outcome() {
            crate::sandbox::netns::NamespaceOutcome::Ready => (),
            crate::sandbox::netns::NamespaceOutcome::Unavailable => {
                crate::enforcement::stood_down("namespace loopback bridge ownership", Some("the host does not permit a user network namespace; the operator repairs namespace support"), "ops/verify-sandbox-in-container.sh");
                return;
            }
            other => panic!("namespace fixture setup failed: {other:?}"),
        }
        struct Project(std::path::PathBuf);
        impl Drop for Project { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let project = Project(crate::storage::scratch::root().join(format!("bridge-namespace-owner-{}", crate::session::live::new_id())));
        std::fs::create_dir_all(&project.0).unwrap();
        let fixture = Running::start(TcpListener::bind("127.0.0.1:0").unwrap(), None, false);
        let allowlist = super::Allowlist::parse(&[fixture.upstream.to_string()]).unwrap();
        let _held = crate::config::held::hold_for_this_session(&project.0, crate::config::from_str_for_test("sandbox = true\n"));
        let mut command = std::process::Command::new("/usr/bin/python3");
        command.args(["-c", &format!("import urllib.request; print(urllib.request.urlopen('http://{}/control', timeout=3).read().decode())", fixture.upstream)]).current_dir(&project.0);
        assert!(std::env::var_os("RESOLUTE_TEST_EXECUTABLE").is_some(), "the operator must build --bin resolute from this exact bridge source, record its hash, and explicitly set RESOLUTE_TEST_EXECUTABLE to that binary before running this namespace gate");
        let output = crate::security::door_server::with_test_executable(|| crate::sandbox::run::bounded_in_its_own_tree(command, Duration::from_secs(8), crate::sandbox::run::Posture { sandboxed: true, waiver: Default::default() }, &allowlist).unwrap());
        assert_eq!(output.exit_code, Some(0), "isolated namespace loopback handoff failed: {}", String::from_utf8_lossy(&output.stderr));
        assert!(String::from_utf8_lossy(&output.stdout).contains("observed"));
        assert_eq!(fixture.reached.load(Ordering::SeqCst), 1);
    }

}

#[cfg(test)]
mod raising_the_open_file_limit_records_where_it_started {
    #[test]
    fn a_raise_records_the_soft_limit_it_raised_from_and_nothing_else_does() {
        let raised_from = |soft: libc::rlim_t, hard: libc::rlim_t, raise: std::io::Result<()>| {
            let started_with = std::sync::OnceLock::new();
            let mut asked = None;
            let left_low = super::raise_and_record_the_start(libc::rlimit { rlim_cur: soft, rlim_max: hard }, |limit| { asked = Some((limit.rlim_cur, limit.rlim_max)); raise }, &started_with);
            (started_with.get().copied(), asked, left_low.is_some())
        };
        assert_eq!(raised_from(1024, 4096, Ok(())), (Some(1024), Some((4096, 4096)), false), "a raise from 1024 to the hard limit 4096 did not record 1024 as the limit the process started with");
        assert_eq!(raised_from(4096, 4096, Ok(())), (None, None, false), "a soft limit already at the hard limit was raised or recorded");
        assert_eq!(raised_from(1024, 4096, Err(std::io::Error::from_raw_os_error(libc::EPERM))), (None, Some((4096, 4096)), true), "a raise that failed was recorded, or its failure was not told");
    }
}

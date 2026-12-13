use std::io::{Read, Write};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};

use super::egress::Allowlist;

pub const VERB: &str = "__egress-door";

const LISTENER_FD: RawFd = 3;
const KEEPALIVE_FD: RawFd = 4;
const READY_FD: RawFd = 5;
const COMPLETION_FD: RawFd = 6;

const DOOR_READY: u8 = 0x7E;

const READY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

#[cfg(any(test, debug_assertions))]
thread_local! {
    static EXECUTABLE: std::cell::RefCell<Option<std::path::PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(any(test, debug_assertions))]
#[doc(hidden)]
pub fn with_executable<T>(executable: &std::path::Path, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<std::path::PathBuf>);
    impl Drop for Restore {
        fn drop(&mut self) { EXECUTABLE.with(|held| { held.replace(self.0.take()); }); }
    }
    let _restore = Restore(EXECUTABLE.with(|held| held.replace(Some(executable.to_path_buf()))));
    run()
}

#[cfg(test)]
pub(crate) fn built_test_executable() -> Option<std::path::PathBuf> {
    let current = std::env::current_exe().expect("the operator must make the current test executable available");
    std::env::var_os("RESOLUTE_TEST_EXECUTABLE").map(std::path::PathBuf::from)
        .or_else(|| current.ancestors().skip(1).map(|folder| folder.join("resolute")).find(|path| path.is_file()))
        .filter(|path| path.is_file())
}

#[cfg(test)]
pub(crate) fn with_test_executable<T>(run: impl FnOnce() -> T) -> T {
    let executable = built_test_executable()
        .expect("the background process gate needs the built resolute executable; the operator must build --bin resolute and set RESOLUTE_TEST_EXECUTABLE in a container");
    with_executable(&executable, run)
}

#[cfg(test)]
thread_local! {
    static COMPLETION_PROBE: std::cell::RefCell<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn with_completion_probe<T>(run: impl FnOnce() -> T) -> (T, std::sync::Arc<std::sync::atomic::AtomicBool>) {
    struct Restore(Option<std::sync::Arc<std::sync::atomic::AtomicBool>>);
    impl Drop for Restore {
        fn drop(&mut self) { COMPLETION_PROBE.with(|held| { held.replace(self.0.take()); }); }
    }
    let probe = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let _restore = Restore(COMPLETION_PROBE.with(|held| held.replace(Some(std::sync::Arc::clone(&probe)))));
    (run(), probe)
}

pub fn serve_from_descriptors() -> Result<(), String> {
    match serve() {
        Ok(()) => Ok(()),
        Err(why) => {
            report_failure(&why);
            Err(why)
        }
    }
}

fn serve() -> Result<(), String> {
    let listener = listener_from_descriptor()?;
    let allowlist = read_allowlist()?;
    let door = super::bridge::Door::adopt_listener(listener, allowlist)
        .map_err(|why| format!("The egress door could not initialize peer admission: {why}"))?;

    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    watch_the_job(std::sync::Arc::clone(&stop));
    report_ready();

    door.serve_until(&stop);
    Ok(())
}

fn listener_from_descriptor() -> Result<std::net::TcpListener, String> {
    let mut kind: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: a possibly-invalid descriptor is exactly what this call is for;
    // it reports EBADF rather than doing anything with it.
    let ok = unsafe {
        libc::getsockopt(
            LISTENER_FD,
            libc::SOL_SOCKET,
            libc::SO_ACCEPTCONN,
            std::ptr::addr_of_mut!(kind) as *mut libc::c_void,
            std::ptr::addr_of_mut!(len),
        )
    };
    if ok != 0 || kind == 0 {
        return Err(format!(
            "`resolute {VERB}` is internal plumbing: it serves an egress door on a listening \
             socket the tool runtime hands it as descriptor {LISTENER_FD}, and there is no \
             listening socket there. The operator must start a normal tool call rather than invoke this internal command."
        ));
    }
    // SAFETY: just proved to be a listening socket, and nothing else in this
    // process owns it.
    Ok(unsafe { <std::net::TcpListener as std::os::fd::FromRawFd>::from_raw_fd(LISTENER_FD) })
}

fn read_allowlist() -> Result<Allowlist, String> {
    let mut text = String::new();
    std::io::stdin()
        .read_to_string(&mut text)
        .map_err(|err| format!("the egress door could not read its allowlist: {err}. The operator should run `resolute doctor` and retry the tool call."))?;
    parse_allowlist(&text)
}

fn parse_allowlist(text: &str) -> Result<Allowlist, String> {
    let (audit, text) = match text.strip_prefix("audit=") {
        Some(rest) => {
            let (audit, text) = rest.split_once('\n').ok_or("the egress audit handover has no policy")?;
            (Some(serde_json::from_str(audit).map_err(|why| format!("the egress audit handover cannot be read: {why}"))?), text)
        }
        None => (None, text),
    };
    let (private_lease, text) = match text.strip_prefix("private_lease=") {
        Some(rest) => {
            let (lease, text) = rest.split_once('\n').ok_or("the private egress handover has no policy")?;
            (Some(serde_json::from_str(lease).map_err(|_| "the private egress handover is invalid")?), text)
        }
        None => (None, text),
    };
    let mut allowlist = Allowlist::from_handover(text).map_err(|err| format!("the egress door was handed an allowlist it cannot parse: {err}. The operator must repair [network] egress_allowlist in config.toml. The manual explains the repair under \"When network access is refused\"."))?;
    allowlist.set_connection_audit(audit)?;
    if let Some(lease) = private_lease {
        allowlist.set_private_lease_handover(lease)?;
    }
    Ok(allowlist)
}

fn watch_the_job(stop: std::sync::Arc<std::sync::atomic::AtomicBool>) {
    std::thread::spawn(move || {
        let mut sink = [0u8; 1];
        loop {
            // SAFETY: a read into a one-byte buffer this thread owns.
            let got = unsafe {
                libc::read(
                    KEEPALIVE_FD,
                    sink.as_mut_ptr() as *mut libc::c_void,
                    sink.len(),
                )
            };
            // SAFETY: reading errno after a failed libc call.
            if got <= 0 && !(got < 0 && unsafe { *libc::__errno_location() } == libc::EINTR) {
                break;
            }
        }
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
    });
}

fn report_failure(why: &str) {
    let mut message = Vec::with_capacity(why.len() + 1);
    message.push(0u8);
    message.extend_from_slice(why.as_bytes());
    // SAFETY: a write of a buffer this frame owns to a descriptor the parent set
    // up, and a close of the same. Both are no-ops on a bad descriptor.
    unsafe {
        libc::write(
            READY_FD,
            message.as_ptr() as *const libc::c_void,
            message.len(),
        );
        libc::close(READY_FD);
    }
}

fn report_ready() {
    let byte = [DOOR_READY];
    // SAFETY: a one-byte write to a descriptor the parent set up, and a close of
    // the same. Both are no-ops on a bad descriptor.
    unsafe {
        libc::write(READY_FD, byte.as_ptr() as *const libc::c_void, 1);
        libc::close(READY_FD);
    }
}

struct PendingDoor<L> {
    listener: std::net::TcpListener,
    completion: Option<OwnedFd>,
    lifetime: std::sync::Arc<std::sync::Mutex<L>>,
}

pub(crate) fn start<L: Send + 'static>(
    listener: std::net::TcpListener,
    allowlist: &Allowlist,
    keepalive: OwnedFd,
    serving_lifetime: L,
) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;

    let mut pending = PendingDoor { listener, completion: None, lifetime: std::sync::Arc::new(std::sync::Mutex::new(serving_lifetime)) };
    let (completion_read, completion_write) = pipe()?;
    pending.completion = Some(completion_write);
    let serving_lifetime = std::sync::Arc::clone(&pending.lifetime);
    #[cfg(test)]
    let completion_probe = COMPLETION_PROBE.with(|held| held.borrow().clone());
    let _completion_waiter = std::thread::Builder::new().name("egress-door-completion".into()).spawn(move || {
        let mut completion = std::fs::File::from(completion_read);
        let mut byte = [0u8; 1];
        loop {
            match completion.read(&mut byte) {
                Ok(0) => break,
                Ok(_) => {},
                Err(why) if why.kind() == std::io::ErrorKind::Interrupted => {},
                Err(why) => { eprintln!("The egress door completion could not be verified: {why}. Its port reservation remains held; the operator restarts Resolute before retrying egress work."); std::mem::forget(serving_lifetime); return; },
            }
        }
        #[cfg(test)]
        if let Some(probe) = completion_probe { probe.store(true, std::sync::atomic::Ordering::Release); }
        drop(serving_lifetime);
    })?;
    let (ready_read, ready_write) = pipe()?;

    let listener_fd = pending.listener.as_raw_fd();
    let completion_fd = pending.completion.as_ref().unwrap().as_raw_fd();
    let keepalive_fd = keepalive.as_raw_fd();
    let ready_fd = ready_write.as_raw_fd();

    #[cfg(any(test, debug_assertions))]
    let bound = EXECUTABLE.with(|held| held.borrow().clone());
    #[cfg(not(any(test, debug_assertions)))]
    let bound: Option<std::path::PathBuf> = None;
    let executable = bound.unwrap_or_else(|| "/proc/self/exe".into());
    let mut command = std::process::Command::new(executable);
    command
        .arg(VERB)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    // SAFETY: the closure runs between `fork` and `exec`. Every call in it is
    // async-signal-safe and none of them allocates.
    unsafe {
        command.pre_exec(move || {
            place_all([
                (listener_fd, LISTENER_FD),
                (keepalive_fd, KEEPALIVE_FD),
                (ready_fd, READY_FD),
                (completion_fd, COMPLETION_FD),
            ])?;
            let pid = libc::fork();
            if pid < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if pid > 0 {
                libc::_exit(0);
            }
            Ok(())
        });
    }

    let deadline = std::time::Instant::now() + READY_TIMEOUT;
    let mut child = command.spawn()?;
    drop(pending);
    drop(ready_write);
    while child.try_wait()?.is_none() {
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(readiness_expired());
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    if let Some(stdin) = child.stdin.take() {
        write_allowlist(stdin, as_lines(allowlist)?.as_bytes(), deadline)?;
    }

    await_ready(&ready_read, deadline)
}

fn readiness_expired() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::TimedOut, format!(
        "the egress door process did not report itself serving within {}s. The operator should run `resolute doctor` and retry the tool call.",
        READY_TIMEOUT.as_secs()
    ))
}

fn wait_ready_fd(fd: RawFd, events: libc::c_short, deadline: std::time::Instant) -> std::io::Result<()> {
    loop {
        let remaining = deadline.checked_duration_since(std::time::Instant::now()).ok_or_else(readiness_expired)?;
        let milliseconds = remaining.as_millis().saturating_add(1).min(libc::c_int::MAX as u128) as libc::c_int;
        let mut waiting = libc::pollfd { fd, events, revents: 0 };
        // SAFETY: the poll array contains one initialized descriptor.
        let ready = unsafe { libc::poll(std::ptr::addr_of_mut!(waiting), 1, milliseconds) };
        if ready > 0 {
            return if std::time::Instant::now() < deadline { Ok(()) } else { Err(readiness_expired()) };
        }
        if ready == 0 { return Err(readiness_expired()); }
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::Interrupted { return Err(err); }
    }
}

fn write_allowlist(mut to: impl Write + AsRawFd, mut text: &[u8], deadline: std::time::Instant) -> std::io::Result<()> {
    let fd = to.as_raw_fd();
    // SAFETY: fcntl changes flags on the owned writer descriptor.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    // SAFETY: fcntl changes flags on the owned writer descriptor.
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    while !text.is_empty() {
        if std::time::Instant::now() >= deadline { return Err(readiness_expired()); }
        match to.write(text) {
            Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
            Ok(written) => text = &text[written..],
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {},
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => wait_ready_fd(fd, libc::POLLOUT, deadline)?,
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

pub(crate) fn await_ready(channel: &OwnedFd, deadline: std::time::Instant) -> std::io::Result<()> {
    wait_ready_fd(channel.as_raw_fd(), libc::POLLIN, deadline)?;
    let mut said = [0u8; 512];
    // SAFETY: a read into a buffer this frame owns, bounded by its own length.
    let got = unsafe {
        libc::read(
            channel.as_raw_fd(),
            said.as_mut_ptr() as *mut libc::c_void,
            said.len(),
        )
    };
    if got >= 1 && said[0] == DOOR_READY {
        return Ok(());
    }
    if got > 1 && said[0] == 0 {
        return Err(std::io::Error::other(
            String::from_utf8_lossy(&said[1..got as usize]).into_owned(),
        ));
    }
    Err(std::io::Error::other(if got == 0 {
        "the egress door process exited before it began serving, and said nothing. The operator should run `resolute doctor` and retry the tool call."
    } else {
        "the egress door process did not report itself serving. The operator should run `resolute doctor` and retry the tool call."
    }))
}

pub(crate) fn as_lines(allowlist: &Allowlist) -> std::io::Result<String> {
    let mut out = match allowlist.connection_audit() {
        Some(audit) => format!("audit={}\n", serde_json::to_string(&audit).map_err(std::io::Error::other)?),
        None => String::new(),
    };
    if let Some(lease) = allowlist.private_lease_handover() {
        let encoded = serde_json::to_string(&lease).map_err(std::io::Error::other)?;
        out.push_str("private_lease=");
        out.push_str(&encoded);
        out.push('\n');
    }
    if (allowlist.is_configured() || allowlist.configuration_is_unreadable()) && allowlist.rules.is_empty() { out.push_str("closed\n"); return Ok(out); }
    if !allowlist.is_configured() && !allowlist.configuration_is_unreadable() && allowlist.rules.is_empty() { out.push_str("unconfigured\n"); return Ok(out); }
    for rule in &allowlist.rules {
        out.push_str(&rule.host);
        out.push(':');
        out.push_str(&rule.port.to_string());
        out.push('\n');
    }
    Ok(out)
}

pub(crate) unsafe fn place_all<const N: usize>(moves: [(RawFd, RawFd); N]) -> std::io::Result<()> {
    unsafe {
        let mut parked: [RawFd; N] = [-1; N];
        let mut failed = None;
        for (slot, (from, _)) in parked.iter_mut().zip(moves) {
            *slot = libc::fcntl(from, libc::F_DUPFD_CLOEXEC, 10);
            if *slot < 0 {
                failed = Some(std::io::Error::last_os_error());
                break;
            }
        }
        if failed.is_none() {
            for (held, (_, to)) in parked.iter().zip(moves) {
                if libc::dup2(*held, to) < 0 {
                    failed = Some(std::io::Error::last_os_error());
                    break;
                }
            }
        }
        for held in parked.into_iter().filter(|held| *held >= 0) {
            libc::close(held);
        }
        failed.map_or(Ok(()), Err)
    }
}

pub(crate) fn pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut ends = [-1 as libc::c_int; 2];
    // SAFETY: a two-int array, which is what `pipe2` writes.
    if unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    use std::os::fd::FromRawFd;
    // SAFETY: fresh descriptors owned by nothing else.
    Ok(unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) })
}

pub(crate) unsafe fn keep_across_exec(fd: RawFd) -> std::io::Result<()> {
    // SAFETY: `fcntl` is async-signal-safe and reports a bad descriptor rather
    // than acting on one.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, 0) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn empty_door_input_is_closed_and_an_open_setting_survives_handover() {
        let open = Allowlist::from_handover("unconfigured").unwrap();
        let control = parse_allowlist(&as_lines(&open).unwrap()).unwrap();
        assert!(control.permits_full_egress("api.example.org", 443), "the explicit unconfigured-policy handover closed its control");
        let empty = parse_allowlist("").unwrap();
        assert!(!empty.permits_full_egress("api.example.org", 443), "an empty door handover opened egress");
    }

    use super::*;

    #[test]
    fn every_narrowed_policy_the_daemon_can_build_decides_the_same_after_the_door_handover() {
        use super::super::egress::{decide, Egress};
        let configured = |entries: &[&str]| Allowlist::parse(&entries.iter().map(|entry| entry.to_string()).collect::<Vec<_>>()).unwrap();
        let built = [
            Allowlist::from_handover("unconfigured").unwrap(),
            Allowlist::nothing(),
            Allowlist::from_unreadable_configuration(),
            configured(&["*.example.org:443"]),
            configured(&["api.example.org:443", "example.com:80"]),
            configured(&["example.com:443"]),
        ];
        let hosts = [("api.example.org", 443), ("example.org", 443), ("other.example.org", 443), ("example.com", 80), ("example.com", 443), ("unlisted.example.net", 443)];
        let mut policies: Vec<(String, Allowlist)> = built.iter().enumerate().map(|(at, list)| (format!("{at}"), list.clone())).collect();
        for (a, left) in built.iter().enumerate() {
            for (b, right) in built.iter().enumerate() {
                let once = left.intersect_destinations(right);
                for (c, third) in built.iter().enumerate() { policies.push((format!("{a}&{b}&{c}"), once.intersect_destinations(third))); }
                policies.push((format!("{a}&{b}"), once));
            }
        }
        let mut differ = Vec::new();
        for (name, sent) in &policies {
            let arrived = parse_allowlist(&as_lines(sent).unwrap()).unwrap();
            for (host, port) in hosts {
                let (here, there) = (decide(Egress::Allowlist, sent, host, port), decide(Egress::Allowlist, &arrived, host, port));
                if here != there { differ.push(format!("{name} {host}:{port}: daemon {here:?}, door {there:?}")); }
            }
        }
        assert!(policies.len() > 250, "the control failed: too few policies were built: {}", policies.len());
        assert!(differ.is_empty(), "the door decides differently from the daemon for a policy it was handed: {differ:#?}");
    }

    #[test]
    fn a_long_lived_door_keeps_the_connection_audit_destination() {
        let root = crate::storage::scratch::root().join(format!("door-audit-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("daemon.log");
        let sent = Allowlist::default().with_connection_audit(&path, "session-audit", "call-audit");
        let arrived = parse_allowlist(&as_lines(&sent).unwrap()).unwrap();
        assert_eq!(arrived, sent);
        arrived.record_connection("example.com", 443, Some("8.8.8.8:443".parse().unwrap()), "connect").unwrap();
        let said = std::fs::read_to_string(path).unwrap();
        assert!(said.contains("session-audit") && said.contains("call-audit"), "{said}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn allowlist_delivery_is_inside_the_readiness_budget() {
        let (read, write) = pipe().unwrap();
        let writer = std::fs::File::from(write);
        let (sent, arrived) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(150);
            let result = write_allowlist(writer, &vec![b'x'; 1024 * 1024], deadline);
            sent.send(result).unwrap();
        });
        let measured = arrived.recv_timeout(std::time::Duration::from_millis(500));
        drop(read);
        worker.join().unwrap();
        eprintln!("blocked_allowlist_write_returned_within_budget={}", measured.is_ok());
        assert!(measured.is_ok(), "allowlist delivery stayed blocked beyond the readiness budget");
        assert!(measured.unwrap().is_err(), "a list that was never read was reported delivered");
    }

    #[test]
    fn readiness_wait_uses_only_the_remaining_setup_budget() {
        let (read, write) = pipe().unwrap();
        let worker = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(250));
            let _ = std::fs::File::from(write).write_all(&[DOOR_READY]);
        });
        let started = std::time::Instant::now();
        let result = await_ready(&read, started + std::time::Duration::from_millis(100));
        let elapsed = started.elapsed();
        drop(read);
        worker.join().unwrap();
        eprintln!("late_ready_refused={} elapsed={elapsed:?}", result.is_err());
        assert!(result.is_err(), "a late READY was accepted after the shared setup budget expired");
        assert!(elapsed < std::time::Duration::from_millis(200), "the readiness wait restarted the setup budget");
    }

    #[test]
    fn a_reading_door_receives_the_entire_allowlist() {
        let (read, write) = pipe().unwrap();
        let worker = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            std::fs::File::from(read).read_to_end(&mut bytes).unwrap();
            bytes
        });
        let payload = vec![b'x'; 128 * 1024];
        let result = write_allowlist(std::fs::File::from(write), &payload, std::time::Instant::now() + std::time::Duration::from_secs(2));
        let arrived = worker.join().unwrap();
        eprintln!("reading_door_complete_allowlist={}", arrived == payload);
        result.unwrap();
        assert_eq!(arrived, payload);
    }

    #[test]
    fn a_list_survives_the_trip_to_the_door_process() {
        let entries: Vec<String> = [
            "api.openrouter.ai:443",
            "*.github.com:443",
            "[::1]:8080",
            "127.0.0.1:18118",
            "EXAMPLE.com:80",
        ]
        .iter()
        .map(|e| e.to_string())
        .collect();
        let sent = Allowlist::parse(&entries).expect("the fixture itself must parse");

        let wire = as_lines(&sent).unwrap();
        let read_back: Vec<String> = wire
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect();
        let arrived = Allowlist::parse(&read_back).expect("the door must be able to parse it");

        assert_eq!(
            arrived, sent,
            "an allowlist entry did not survive the handover to the door \
             process. A lost entry is a REFUSAL, and a refusal reads to the \
             operator as a config mistake rather than as this bug. Sent:\n{wire}"
        );
        assert_eq!(arrived.rules.len(), entries.len(), "an entry went missing");
    }

    #[test]
    fn descriptors_already_on_the_low_numbers_reach_the_door_where_it_reads_them() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a listener");
        let (keep_read, _keep_write) = pipe().expect("a keepalive pipe");
        let (_ready_read, ready_write) = pipe().expect("a ready pipe");
        let identity = |fd: RawFd| {
            let mut seen: libc::stat = unsafe { std::mem::zeroed() };
            // SAFETY: a stat this frame owns; a closed descriptor is reported, not used.
            let read = unsafe { libc::fstat(fd, &mut seen) };
            (read, seen.st_dev, seen.st_ino)
        };
        let wanted = [
            identity(listener.as_raw_fd()),
            identity(keep_read.as_raw_fd()),
            identity(ready_write.as_raw_fd()),
        ];
        let sources = [listener.as_raw_fd(), keep_read.as_raw_fd(), ready_write.as_raw_fd()];
        // SAFETY: the child makes only raw syscalls on its own copies of the descriptors and leaves with `_exit`.
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0, "fork failed");
        if pid == 0 {
            // SAFETY: post-fork child; async-signal-safe calls only, then `_exit`.
            unsafe {
                let held = sources.map(|fd| libc::fcntl(fd, libc::F_DUPFD, 100));
                libc::dup2(held[1], 3);
                libc::dup2(held[0], 4);
                libc::dup2(held[2], 6);
                let code = match place_all([(4, LISTENER_FD), (3, KEEPALIVE_FD), (6, READY_FD)]) {
                    Err(_) => 9,
                    Ok(()) if identity(LISTENER_FD) != wanted[0] => 1,
                    Ok(()) if identity(KEEPALIVE_FD) != wanted[1] => 2,
                    Ok(()) if identity(READY_FD) != wanted[2] => 3,
                    Ok(()) => 0,
                };
                libc::_exit(code);
            }
        }
        let mut status = 0;
        // SAFETY: our own child and a status this frame owns.
        unsafe { libc::waitpid(pid, &mut status, 0) };
        assert!(libc::WIFEXITED(status), "the placing child did not exit: {status}");
        let named = ["", "the listener", "the keepalive", "the ready pipe"];
        let code = libc::WEXITSTATUS(status);
        assert_eq!(
            code,
            0,
            "with the keepalive already on 3 and the listener on 4, the door was not handed {} where it reads it",
            named.get(code as usize).copied().unwrap_or("its descriptors at all")
        );
    }

    #[test]
    fn handover_distinguishes_an_absent_setting_from_an_explicitly_closed_list() {
        for (list, allowed) in [(Allowlist::from_handover("unconfigured").unwrap(), true), (Allowlist::default(), false), (Allowlist::nothing(), false), (Allowlist::from_unreadable_configuration(), false)] {
            let arrived = parse_allowlist(&as_lines(&list).unwrap()).unwrap();
            assert_eq!(arrived.permits_full_egress("example.com", 443), allowed);
        }
    }
}

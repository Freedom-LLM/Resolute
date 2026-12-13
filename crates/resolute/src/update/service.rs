use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub(crate) fn detached_command(home: &std::path::Path, layout: &crate::storage::Layout, exe: &std::path::Path, purpose: &str) -> std::process::Command {
    detached_command_for_unit(home, exe, purpose, crate::setup::systemd::managing_unit(layout))
}

pub(crate) fn detached_command_for(home: &std::path::Path, exe: &std::path::Path, purpose: &str, unit: Option<String>) -> std::process::Command {
    detached_command_for_unit(home, exe, purpose, unit)
}

fn detached_command_for_unit(home: &std::path::Path, exe: &std::path::Path, purpose: &str, unit: Option<String>) -> std::process::Command {
    match unit {
        Some(unit) => {
            let mut command = std::process::Command::new("systemd-run");
            command.args(["--user", "--collect", "--quiet", &format!("--unit={unit}-{purpose}"), &format!("--setenv=RESOLUTE_HOME={}", home.display())]);
            if purpose == "settings-restart" { command.arg("--wait"); }
            command.arg(exe);
            command
        }
        None => {
            let mut command = std::process::Command::new(exe);
            command.env("RESOLUTE_HOME", home).process_group(0);
            command
        }
    }
}

pub struct Installed {
    pub layout: crate::storage::Layout,
    pub home: PathBuf,
    pub exe: PathBuf,
    pub stop_within: Duration,
}

impl Installed {
    fn daemon_state_on(&self, host: &dyn crate::setup::systemd::SystemdHost, unit_dir: &std::path::Path) -> Result<bool, String> {
        if self.checked_pid()?.is_some() { return Ok(true); }
        let socket = self.layout.socket();
        match std::fs::symlink_metadata(&socket) {
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(false),
            _ if crate::setup::systemd::waiting_unit_on(host, unit_dir, &self.layout).is_some_and(|unit| !host.service_is_active(&unit)) => Ok(false),
            _ => Err(format!("The daemon pidfile at {} does not name a running daemon, but the socket path {} still exists or cannot be checked. The operator must inspect `resolute daemon status` and repair the pidfile or socket path before updating; remove a stale socket only after confirming the daemon is stopped.", self.layout.pid().display(), socket.display())),
        }
    }

    fn checked_pid(&self) -> Result<Option<u32>, String> {
        let path = self.layout.pid();
        match std::fs::symlink_metadata(&path) {
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Ok(found) if found.is_file() && !found.file_type().is_symlink() => {}
            _ => {
                return Err(format!(
                    "The daemon pidfile at {} is not a readable ordinary file. The operator must inspect `resolute daemon status` and repair the pidfile path before another daemon is started.",
                    path.display()
                ));
            }
        }
        match crate::daemon::pidfile::daemon_at(&path) {
            crate::daemon::pidfile::Daemon::Live(pid) => Ok(Some(pid)),
            crate::daemon::pidfile::Daemon::NotRunning => Ok(None),
            crate::daemon::pidfile::Daemon::CannotTell(why) => Err(format!(
                "The daemon's state could not be read: {why}. The operator must repair the pidfile permissions or contents and inspect `resolute daemon status` before restarting it."
            )),
        }
    }

    fn stop_by_signal(&self, pid: u32) -> Result<(), String> {
        match crate::daemon::pidfile::signal_the_daemon(&self.layout.pid(), pid, libc::SIGTERM) {
            Ok(crate::daemon::pidfile::Signaled::Sent | crate::daemon::pidfile::Signaled::Gone) => {}
            Ok(crate::daemon::pidfile::Signaled::NotThisHomesDaemon) => return Err(format!(
                "{} Nothing was updated. The operator must clear the stale pidfile as said, then retry the update.",
                crate::daemon::pidfile::not_this_homes_daemon(pid, &self.layout.pid())
            )),
            Err(_) => return Err(format!(
                "the daemon at pid {pid} could not be signaled. The operator should inspect `resolute daemon status` and the daemon log, repair the daemon state or startup failure, then retry."
            )),
        }
        let deadline = Instant::now() + self.stop_within;
        while Instant::now() < deadline {
            match self.checked_pid()? {
                None => return Ok(()),
                Some(held) if held == pid => {}
                Some(_) => return Err("The daemon pidfile changed while the old daemon was stopping. The operator must inspect `resolute daemon status` before retrying the update.".into()),
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err(format!(
            "the daemon at pid {pid} was still running {} s after it was asked to stop. The operator should inspect `resolute daemon status` and the daemon log, repair the daemon state or startup failure, then retry.",
            self.stop_within.as_secs()
        ))
    }

    fn start_detached(&self) -> Result<(), String> {
        let mut command = std::process::Command::new(&self.exe);
        command
            .args(["daemon", "start"])
            .env("RESOLUTE_HOME", &self.home)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0);
        super::apply::spawn_once_written(&mut command)
            .map(|_| ())
            .map_err(|why| format!("{} daemon start did not run: {why}. The operator should inspect `resolute daemon status` and the daemon log, repair the daemon state or startup failure, then retry.", self.exe.display()))
    }
}

impl super::apply::Service for Installed {
    fn data_root(&self) -> Option<&std::path::Path> { Some(self.layout.root()) }
    fn disk_free_floor_bytes(&self) -> Result<u64, String> {
        crate::config::load_for_the_daemon(&self.home).map(|config| super::space::floor_bytes(&config))
            .map_err(|why| format!("The update disk-free floor could not be read ({why}). The operator should repair the daemon configuration and retry before replacing anything."))
    }
    fn daemon_running(&mut self) -> bool {
        self.checked_pid().map_or(true, |pid| pid.is_some())
    }

    fn daemon_state(&mut self) -> Result<bool, String> {
        self.daemon_state_on(&crate::setup::systemd::RealHost, &crate::setup::systemd::user_unit_dir()?)
    }

    fn restart(&mut self) -> Result<(), String> {
        let pid = self.checked_pid()?;
        let (working, unread) = crate::daemon::restart::turns(&self.layout);
        if !working.is_empty() || !unread.is_empty() {
            return Err(format!(
                "Update restart waits: a turn is in progress or session logs cannot be read ({}). The operator should retry after the sessions finish and their logs can be read.",
                working
                    .iter()
                    .chain(unread.iter())
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        crate::daemon::restart::backup_wait(&self.layout).and_then(|()| crate::daemon::restart::sign_in_wait(&self.layout)).map_err(|why| format!("Update restart waits: {why} The operator must resolve the reported blocker and retry the update restart."))?;
        crate::daemon::carried::a_restart_of(pid, self.layout.root()).map_err(|why| format!("The update restart could not record where the dashboard listens ({why}), so the restarted dashboard could come back on another port. The operator must repair permissions in {} and retry the update.", self.layout.root().display()))?;
        match crate::setup::systemd::managing_unit(&self.layout) {
            Some(unit) => {
                if let Err(why) = crate::setup::systemd::refresh_after_upgrade(&self.exe, Some(&unit)) {
                    eprintln!("Unit refresh reported: {why} The updater will still request the service restart; readiness checks decide whether the new binary is running or rollback is required.");
                }
                crate::setup::systemd::restart_after_upgrade(&unit).map_err(|why| {
                    crate::daemon::carried::a_restart_did_not_happen(self.layout.root());
                    format!("The updated daemon service could not be restarted: {why}. The operator must repair the user service and run `resolute daemon status` before retrying the update.")
                })
            },
            None => {
                pid.map_or(Ok(()), |pid| self.stop_by_signal(pid)).inspect_err(|_| crate::daemon::carried::a_restart_did_not_happen(self.layout.root()))?;
                self.start_detached()
            }
        }
    }

    fn answering_pid(&mut self) -> Option<u32> {
        self.answering_pid_within(Duration::from_millis(250))
            .ok()
            .flatten()
    }

    fn answering_pid_within(&mut self, within: Duration) -> Result<Option<u32>, String> {
        use crate::daemon::protocol::{ClientMessage, ServerMessage, encode};
        use std::io::{Read, Write};
        use std::os::fd::{FromRawFd, OwnedFd};
        use std::os::unix::ffi::OsStrExt;
        self.checked_pid()?;
        let deadline = Instant::now() + within;
        let path = self.layout.socket();
        let bytes = path.as_os_str().as_bytes();
        // SAFETY: an all-zero sockaddr_un is valid before its family and path are filled.
        let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        if bytes.len() >= address.sun_path.len() || bytes.contains(&0) {
            return Err(format!(
                "The daemon socket path {} cannot be represented as a local socket address. The operator must shorten or repair daemon.socket_path and retry.",
                path.display()
            ));
        }
        address.sun_family = libc::AF_UNIX as libc::sa_family_t;
        for (slot, byte) in address.sun_path.iter_mut().zip(bytes) {
            *slot = *byte as libc::c_char;
        }
        // SAFETY: socket creates a new local descriptor with nonblocking I/O and no borrowed memory.
        let fd = unsafe {
            libc::socket(
                libc::AF_UNIX,
                libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                0,
            )
        };
        if fd < 0 {
            return Err(format!(
                "The updater's daemon probe could not open a socket: {}. The operator should inspect the account's file-descriptor limits and retry.",
                std::io::Error::last_os_error()
            ));
        }
        // SAFETY: fd is a newly created descriptor and this is its sole owner.
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        loop {
            if Instant::now() >= deadline {
                return Ok(None);
            }
            // SAFETY: the address is initialized, remains live for connect, and has the supplied size.
            let connected = unsafe {
                libc::connect(
                    fd,
                    (&address as *const libc::sockaddr_un).cast(),
                    std::mem::size_of_val(&address) as libc::socklen_t,
                )
            };
            let why = std::io::Error::last_os_error();
            if connected == 0 || why.raw_os_error() == Some(libc::EISCONN) {
                break;
            }
            match why.raw_os_error() {
                Some(libc::ENOENT | libc::ECONNREFUSED) => return Ok(None),
                Some(libc::EAGAIN | libc::EINPROGRESS | libc::EALREADY | libc::EINTR) => {
                    std::thread::sleep(
                        Duration::from_millis(2)
                            .min(deadline.saturating_duration_since(Instant::now())),
                    )
                }
                _ => {
                    return Err(format!(
                        "The updater could not connect to {}: {why}. The operator should repair the socket's ownership and permissions and inspect `resolute daemon status`.",
                        path.display()
                    ));
                }
            }
        }
        let mut stream = std::os::unix::net::UnixStream::from(owned);
        let request = encode(&ClientMessage::DaemonStatus.to_json());
        let mut sent = 0;
        let mut pending = Vec::new();
        let mut received = 0;
        while Instant::now() < deadline {
            if sent < request.len() {
                match stream.write(&request.as_bytes()[sent..]) {
                    Ok(0) => return Ok(None),
                    Ok(count) => sent += count,
                    Err(why)
                        if matches!(
                            why.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                        ) => {}
                    Err(_) => return Ok(None),
                }
            } else {
                let mut bytes = [0u8; 4096];
                match stream.read(&mut bytes) {
                    Ok(0) => return Ok(None),
                    Ok(count) => {
                        received += count;
                        if received > 64 * 1024 {
                            return Err("The daemon wrote too much data for the updater's status probe. The Resolute maintainer must repair the daemon's status reply; the operator should inspect `resolute daemon status`.".into());
                        }
                        pending.extend_from_slice(&bytes[..count]);
                        while let Some(end) = pending.iter().position(|byte| *byte == b'\n') {
                            let line: Vec<_> = pending.drain(..=end).collect();
                            if let Ok(text) = std::str::from_utf8(&line)
                                && let Ok(ServerMessage::Reply { data }) =
                                    ServerMessage::parse(text)
                            {
                                if Instant::now() >= deadline {
                                    return Ok(None);
                                }
                                return Ok(data
                                    .get("pid")
                                    .and_then(serde_json::Value::as_u64)
                                    .and_then(|pid| u32::try_from(pid).ok()));
                            }
                        }
                    }
                    Err(why)
                        if matches!(
                            why.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                        ) => {}
                    Err(_) => return Ok(None),
                }
            }
            std::thread::sleep(
                Duration::from_millis(2).min(deadline.saturating_duration_since(Instant::now())),
            );
        }
        Ok(None)
    }
}

#[cfg(test)]
mod idle_socket_gate {
    use super::*;
    struct Host { listening: bool, active: bool }
    impl crate::setup::systemd::SystemdHost for Host {
        fn detected(&self) -> bool { true }
        fn binary_path(&self) -> PathBuf { PathBuf::from("resolute") }
        fn enable(&self, _: &std::path::Path, _: &[String], _: bool) -> Result<(), String> { Ok(()) }
        fn starts_at_login(&self, _: &str) -> bool { true }
        fn unit_search(&self, dir: &std::path::Path) -> Vec<PathBuf> { vec![dir.to_path_buf()] }
        fn socket_is_listening(&self, _: &str) -> bool { self.listening }
        fn service_is_active(&self, _: &str) -> bool { self.active }
    }
    #[test]
    fn idle_socket_activation_is_updateable_but_a_stale_socket_is_refused() {
        let root = crate::storage::scratch::root().join(format!("update-idle-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(root.join("data"));
        std::fs::create_dir_all(layout.root()).unwrap();
        let units = root.join("units");
        std::fs::create_dir_all(&units).unwrap();
        let unit = crate::setup::systemd::unit_name_for(&layout);
        for kind in ["socket", "service"] {
            std::fs::write(units.join(format!("{unit}.{kind}")), "[Unit]\n").unwrap();
        }
        let listener = std::os::unix::net::UnixListener::bind(layout.socket()).unwrap();
        let installed = Installed { home: root.clone(), layout, exe: PathBuf::from("resolute"), stop_within: Duration::from_secs(1) };
        assert_eq!(installed.daemon_state_on(&Host { listening: true, active: false }, &units), Ok(false));
        assert!(installed.daemon_state_on(&Host { listening: false, active: false }, &units).unwrap_err().contains("operator"));
        assert!(installed.daemon_state_on(&Host { listening: true, active: true }, &units).is_err());
        drop(listener);
        std::fs::remove_file(installed.layout.socket()).unwrap();
        assert_eq!(installed.daemon_state_on(&Host { listening: false, active: false }, &units), Ok(false));
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod detached_restart_tests {
    use super::*;

    #[test]
    fn settings_restart_waits_for_the_transient_service_but_updates_do_not() {
        let home = std::path::Path::new("/install");
        let exe = std::path::Path::new("/install/resolute");
        for (purpose, wait) in [("settings-restart", true), ("update", false)] {
            let command = detached_command_for_unit(home, exe, purpose, Some("resolute".into()));
            let args: Vec<_> = command.get_args().map(|arg| arg.to_string_lossy().to_string()).collect();
            assert_eq!(command.get_program(), "systemd-run");
            assert_eq!(args.iter().any(|arg| arg == "--wait"), wait);
            assert_eq!(args.last().unwrap(), "/install/resolute");
        }
    }
}

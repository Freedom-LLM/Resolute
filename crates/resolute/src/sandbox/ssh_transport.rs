mod broker;
mod handoff;

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use std::thread::JoinHandle;
use std::time::Duration;

pub struct ConfinedTransport {
    child: Child,
    stopping: Arc<AtomicBool>,
    child_handle: Option<Arc<OwnedFd>>,
    broker: Option<JoinHandle<()>>,
    watcher: Option<JoinHandle<()>>,
}

impl ConfinedTransport {
    pub fn child_mut(&mut self) -> &mut Child {
        &mut self.child
    }

    pub fn stop_process_group(&mut self) {
        self.stopping.store(true, Ordering::Release);
        if let Some(handle) = &self.child_handle {
            signal_transport(handle);
        }
        let _ = self.child.kill();
    }
}

impl Drop for ConfinedTransport {
    fn drop(&mut self) {
        self.stop_process_group();
        let _ = self.child.wait();
        if let Some(broker) = self.broker.take() {
            let _ = broker.join();
        }
        if let Some(watcher) = self.watcher.take() {
            let _ = watcher.join();
        }
        super::kill::forget_child(self.child.id());
    }
}

pub fn spawn_confined_transport(
    command: &mut Command,
    material: &Path,
    offer: &Path,
    resolute: &Path,
    relay: Option<&Path>,
    door_port: u16,
    stopping: Arc<AtomicBool>,
) -> io::Result<ConfinedTransport> {
    if command.get_program() != "/usr/bin/ssh" || door_port == 0 || stopping.load(Ordering::Acquire) {
        return Err(io::Error::other("The isolated SSH call has invalid or canceled launch material. The operator can approve a fresh SSH call."));
    }
    verify_material(material, offer, resolute, relay)?;
    let filesystem = super::landlock::Prepared::for_ssh_transport(material, offer, resolute)?;
    let standard = super::seccomp::filter_for(super::seccomp::Options {
        deny_host_ipc: true,
        ..super::seccomp::Options::standard()
    });
    let filter = broker::Filter::transport_socket_filter();
    let (parent, child_channel) = UnixStream::pair()?;
    parent.set_read_timeout(Some(Duration::from_secs(3)))?;
    let channel = child_channel.as_raw_fd();
    let material_env = command.get_envs().filter_map(|(name, value)| {
        matches!(name.to_str(), Some("RESOLUTE_CONNECT_MATERIAL" | "RESOLUTE_HOST_KEY_OFFER"))
            .then(|| value.map(|value| (name.to_owned(), value.to_owned()))).flatten()
    }).collect::<Vec<_>>();
    command.env_clear().envs(material_env).env("PATH", "/usr/bin:/bin").env("LC_ALL", "C");
    command.current_dir(material).process_group(0);
    // SAFETY: the child installs preallocated rules and filters, then transfers one descriptor on the inherited socket.
    unsafe {
        command.pre_exec(move || {
            filesystem.install_for_automatic_child()?;
            standard.install_here()?;
            let notification = filter.install_broker_filter()?;
            handoff::send_transport_descriptor(channel, notification.as_raw_fd())
        });
    }
    let child = super::kill::spawn_owned(command)?;
    drop(child_channel);
    let mut transport = ConfinedTransport { child, stopping, child_handle: None, broker: None, watcher: None };
    let notification = handoff::receive_transport_descriptor(&parent.into())?;
    let broker = broker::Broker::transport_socket_broker(notification, relay, door_port)?;
    let child_handle = Arc::new(pidfd(&transport.child)?);
    transport.child_handle = Some(Arc::clone(&child_handle));
    let stop = Arc::clone(&transport.stopping);
    let finished = Arc::new(AtomicBool::new(false));
    let broker_finished = Arc::clone(&finished);
    let broker_child = Arc::clone(&child_handle);
    transport.broker = Some(std::thread::Builder::new().name("ssh-transport-broker".into()).spawn(move || {
        if broker.run_transport_broker(Arc::clone(&stop)).is_err() || stop.load(Ordering::Acquire) {
            signal_transport(&broker_child);
        }
        broker_finished.store(true, Ordering::Release);
    })?);
    let stop = Arc::clone(&transport.stopping);
    transport.watcher = Some(std::thread::Builder::new().name("ssh-transport-cancellation".into()).spawn(move || {
        while !finished.load(Ordering::Acquire) {
            if stop.load(Ordering::Acquire) {
                signal_transport(&child_handle);
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    })?);
    Ok(transport)
}

fn verify_material(material: &Path, offer: &Path, resolute: &Path, relay: Option<&Path>) -> io::Result<()> {
    let dir = std::fs::symlink_metadata(material)?;
    let key_offer = std::fs::symlink_metadata(offer)?;
    // SAFETY: geteuid does not read or write through pointers.
    let uid = unsafe { libc::geteuid() };
    let relay_ok = relay.map(|path| {
        path.is_absolute() && std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_socket() && metadata.uid() == uid)
    }).unwrap_or(true);
    if !material.is_absolute() || !dir.is_dir() || dir.uid() != uid || dir.mode() & 0o077 != 0
        || offer.parent() != Some(material) || !key_offer.file_type().is_file() || key_offer.uid() != uid
        || key_offer.mode() & 0o077 != 0 || key_offer.nlink() != 1
        || !relay_ok || !trusted_executable(resolute)?
    {
        return Err(io::Error::other("The SSH transport material is not private to the call. The operator can retry from a confined session."));
    }
    Ok(())
}

fn trusted_executable(executable: &Path) -> io::Result<bool> {
    let executable = executable.canonicalize()?;
    let trusted = executable == std::env::current_exe()?.canonicalize()?;
    #[cfg(test)]
    let trusted = trusted
        || crate::security::door_server::built_test_executable()
            .and_then(|path| path.canonicalize().ok()).as_ref() == Some(&executable);
    Ok(trusted)
}

fn signal_transport(handle: &OwnedFd) {
    const PIDFD_SIGNAL_PROCESS_GROUP: libc::c_uint = 1 << 2;
    // SAFETY: the descriptor refers to the SSH process group leader created for this call.
    unsafe {
        let status = libc::syscall(libc::SYS_pidfd_send_signal, handle.as_raw_fd(), libc::SIGKILL,
            std::ptr::null::<libc::siginfo_t>(), PIDFD_SIGNAL_PROCESS_GROUP);
        if status < 0 {
            libc::syscall(libc::SYS_pidfd_send_signal, handle.as_raw_fd(), libc::SIGKILL,
                std::ptr::null::<libc::siginfo_t>(), 0u32);
        }
    }
}

fn pidfd(child: &Child) -> io::Result<OwnedFd> {
    // SAFETY: the unreaped Child keeps its PID from being reused through pidfd_open.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, child.id() as libc::pid_t, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the syscall returned a new process descriptor.
    Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::net::{Ipv4Addr, TcpListener};
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use std::os::unix::net::UnixListener;
    use std::process::Stdio;
    use std::time::Instant;

    #[test]
    fn confined_ssh_only_connects_to_its_relay_and_door_and_reaps_on_stop() {
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }
        let name = crate::mcp::tokens::random_hex_32().unwrap();
        let temp = Fixture(crate::storage::scratch::root().join(format!("rs-{}", &name[..12])));
        std::fs::DirBuilder::new().mode(0o700).create(&temp.0).unwrap();
        let root = temp.0.canonicalize().unwrap();
        let offer = root.join("offer");
        std::fs::write(&offer, "").unwrap();
        std::fs::set_permissions(&offer, std::fs::Permissions::from_mode(0o600)).unwrap();
        let relay_path = root.join("relay");
        let relay = UnixListener::bind(&relay_path).unwrap();
        let extra_relay = UnixListener::bind(root.join("other")).unwrap();
        let door = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let extra_door = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        extra_relay.set_nonblocking(true).unwrap();
        extra_door.set_nonblocking(true).unwrap();
        let port = door.local_addr().unwrap().port();
        let extra_port = extra_door.local_addr().unwrap().port();

        std::fs::write(root.join("probe.py"), format!(r#"
import os, socket, time
def denied(operation):
    try:
        operation()
    except PermissionError:
        return
    raise RuntimeError("confinement unexpectedly allowed the operation")
def connect(family, address):
    with socket.socket(family, socket.SOCK_STREAM) as client:
        client.connect(address)
        client.sendall(b"ok")
denied(lambda: socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
denied(lambda: connect(socket.AF_INET, ("127.0.0.1", {extra_port})))
denied(lambda: connect(socket.AF_UNIX, os.path.abspath("other")))
denied(lambda: open("probe.py", "a"))
denied(lambda: open("unexpected", "w"))
denied(lambda: open("/etc/shadow", "r"))
connect(socket.AF_INET, ("127.0.0.1", {port}))
connect(socket.AF_UNIX, os.path.abspath("relay"))
with open("offer", "w") as found:
    found.write("offer")
time.sleep(15)
"#)).unwrap();
        let mut command = Command::new("/usr/bin/ssh");
        command.args(["-F", "/dev/null", "-o", "ProxyCommand=/usr/bin/python3 probe.py", "fixture.invalid"])
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
        let stop = Arc::new(AtomicBool::new(false));
        let mut transport = spawn_confined_transport(&mut command, &root, &offer, &std::env::current_exe().unwrap(), Some(&relay_path), port, Arc::clone(&stop)).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while std::fs::read(&offer).unwrap().is_empty() {
            if let Some(status) = transport.child_mut().try_wait().unwrap() {
                let mut errors = String::new();
                transport.child_mut().stderr.take().unwrap().read_to_string(&mut errors).unwrap();
                panic!("ssh exited before the policy probe finished: {status}: {errors}");
            }
            assert!(Instant::now() < until, "SSH confinement probe stalled");
            std::thread::sleep(Duration::from_millis(20));
        }
        for mut fixture in [
            Box::new(door.accept().unwrap().0) as Box<dyn Read>,
            Box::new(relay.accept().unwrap().0),
        ] {
            let mut bytes = [0; 2];
            fixture.read_exact(&mut bytes).unwrap();
            assert_eq!(&bytes, b"ok");
        }
        assert!(extra_door.accept().is_err());
        assert!(extra_relay.accept().is_err());
        stop.store(true, Ordering::Release);
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(status) = transport.child_mut().try_wait().unwrap() {
                assert!(!status.success());
                break;
            }
            assert!(Instant::now() < until, "SSH child survived cancellation");
            std::thread::sleep(Duration::from_millis(20));
        }
        eprintln!("confined SSH probe passed (namespace={}, Landlock ABI {})",
            crate::sandbox::netns::network_isolation_available(), crate::sandbox::landlock::abi());
    }
}

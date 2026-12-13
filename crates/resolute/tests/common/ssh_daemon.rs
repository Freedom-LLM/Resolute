#![allow(dead_code)]
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub struct PausedHandshake<'a>(&'a Daemon);

impl Drop for PausedHandshake<'_> {
    fn drop(&mut self) {
        let pid = self.0.child.as_ref().expect("the paused disposable daemon must remain owned").id();
        // SAFETY: the borrowed disposable daemon has not been reaped and owns this process group.
        unsafe { libc::kill(-(pid as i32), libc::SIGCONT); }
    }
}

pub struct Daemon {
    root: PathBuf,
    child: Option<Child>,
    pub address: SocketAddr,
    pub public_key: String,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            // SAFETY: this daemon was launched as its own process group, which contains only the disposable fixture and its sessions.
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Daemon {
    pub fn pause_pre_authentication(&self) -> PausedHandshake<'_> {
        let pid = self.child.as_ref().expect("the disposable daemon must be running").id();
        // SAFETY: this live child was created as its own disposable process group and has not been reaped.
        let status = unsafe { libc::kill(-(pid as i32), libc::SIGSTOP) };
        assert_eq!(status, 0);
        PausedHandshake(self)
    }

    pub fn start() -> Result<Self, &'static str> {
        for program in ["/usr/sbin/sshd", "/usr/bin/ssh-keygen"] {
            if !std::path::Path::new(program).is_file() {
                return Err("OpenSSH server/client tools are not installed");
            }
        }
        let Some(ip) = crate::security::local::interface_addresses()
            .unwrap()
            .into_iter()
            .find(|ip| matches!(ip,IpAddr::V4(ip) if ip.is_private()))
        else {
            return Err("the host has no private IPv4 interface");
        };
        let base = resolute::storage::scratch::root();
        if crate::enforcement::free_bytes(&base) < crate::enforcement::SCRATCH_FLOOR + 65536 {
            return Err("the fixture filesystem is below the 10.5 GiB floor");
        }
        let mut template = base
            .join("ssh-host-key-XXXXXX")
            .as_os_str()
            .as_bytes()
            .to_vec();
        template.push(0);
        // SAFETY: the writable, terminated template remains live while mkdtemp creates its private directory atomically.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "{}", std::io::Error::last_os_error());
        template.pop();
        let root = PathBuf::from(std::ffi::OsString::from_vec(template));
        let reservation = TcpListener::bind((ip, 0)).unwrap();
        let address = reservation.local_addr().unwrap();
        let mut daemon = Self {
            root,
            child: None,
            address,
            public_key: String::new(),
        };
        let key = daemon.root.join("host");
        assert!(
            Command::new("/usr/bin/ssh-keygen")
                .args([
                    "-q",
                    "-t",
                    "ed25519",
                    "-N",
                    "",
                    "-C",
                    "transport-host",
                    "-f"
                ])
                .arg(&key)
                .status()
                .unwrap()
                .success()
        );
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
        daemon.public_key = std::fs::read_to_string(daemon.root.join("host.pub"))
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .to_owned();
        let config = daemon.root.join("sshd.conf");
        std::fs::write(&config,format!("Port {}\nListenAddress {ip}\nHostKey {}\nPidFile {}\nAuthorizedKeysFile none\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nUsePAM no\n",address.port(),key.display(),daemon.root.join("pid").display())).unwrap();
        drop(reservation);
        daemon.child = Some(
            Command::new("/usr/sbin/sshd")
                .process_group(0)
                .args(["-D", "-e", "-f"])
                .arg(config)
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            if TcpStream::connect_timeout(&address, Duration::from_millis(50)).is_ok() {
                break;
            }
            if daemon.child.as_mut().unwrap().try_wait().unwrap().is_some() {
                let output = daemon.child.take().unwrap().wait_with_output().unwrap();
                panic!(
                    "the disposable SSH daemon failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            assert!(
                Instant::now() < until,
                "the disposable SSH daemon never listened"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(daemon)
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }
}

impl Daemon {
    #[allow(dead_code)]
    pub fn authorize(&mut self, public_key: &str) {
        let authorized = self.root.join("authorized_keys");
        std::fs::write(&authorized, public_key).unwrap();
        std::fs::set_permissions(&authorized, std::fs::Permissions::from_mode(0o600)).unwrap();
        let remote = self.root.join("remote-home");
        std::fs::create_dir(&remote).unwrap();
        let quote = |value: &str| format!("'{}'", value.replace('\'', "'\\''"));
        let wrapper = self.root.join("remote-command");
        std::fs::write(&wrapper,format!("#!/bin/sh\nHOME={}\nexport HOME\ncd \"$HOME\" || exit 1\nprintf '%s\\n' \"$SSH_ORIGINAL_COMMAND\" >> {}\nexec /bin/sh -c \"$SSH_ORIGINAL_COMMAND\"\n",quote(&remote.to_string_lossy()),quote(&self.root.join("remote-commands").to_string_lossy()))).unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
        let config = self.root.join("sshd.conf");
        let mut text = std::fs::read_to_string(&config).unwrap().replace(
            "AuthorizedKeysFile none",
            &format!("AuthorizedKeysFile {}", authorized.display()),
        );
        text.push_str(&format!("StrictModes no\nPubkeyAuthentication yes\nPermitRootLogin yes\nForceCommand {}\nSubsystem sftp /usr/lib/openssh/sftp-server -d {}\n",wrapper.display(),remote.display()));
        std::fs::write(&config, text).unwrap();
        if let Some(mut child) = self.child.take() {
            // SAFETY: only the disposable daemon and its sessions were put into this group.
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        self.child = Some(
            Command::new("/usr/sbin/sshd")
                .process_group(0)
                .args(["-D", "-e", "-f"])
                .arg(config)
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            if TcpStream::connect_timeout(&self.address, Duration::from_millis(50)).is_ok() {
                break;
            }
            if self.child.as_mut().unwrap().try_wait().unwrap().is_some() {
                let output = self.child.take().unwrap().wait_with_output().unwrap();
                panic!(
                    "the disposable authenticated daemon failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            assert!(
                Instant::now() < until,
                "the authenticated daemon never listened"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

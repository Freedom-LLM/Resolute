#![allow(dead_code)]

use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};

pub fn a_terminal() -> (std::fs::File, OwnedFd) {
    let (mut leader, mut follower) = (0, 0);
    let opened = unsafe {
        libc::openpty(&mut leader, &mut follower, std::ptr::null_mut(), std::ptr::null(), std::ptr::null())
    };
    assert_eq!(opened, 0, "no pseudo-terminal could be opened: {}", std::io::Error::last_os_error());
    unsafe { (std::fs::File::from_raw_fd(leader), OwnedFd::from_raw_fd(follower)) }
}

pub struct Screen {
    leader: std::fs::File,
    pub said: String,
    from: usize,
}

impl Screen {
    pub fn on(leader: std::fs::File) -> Screen {
        Screen { leader, said: String::new(), from: 0 }
    }

    pub fn wait_for(&mut self, wanted: &str, within: Duration) -> bool {
        let flags = unsafe { libc::fcntl(self.leader.as_raw_fd(), libc::F_GETFL) };
        unsafe { libc::fcntl(self.leader.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) };
        let deadline = Instant::now() + within;
        let mut chunk = [0u8; 4096];
        loop {
            if let Some(at) = self.said[self.from..].find(wanted) {
                self.from += at + wanted.len();
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            match self.leader.read(&mut chunk) {
                Ok(0) => return false,
                Ok(n) => self.said.push_str(&String::from_utf8_lossy(&chunk[..n])),
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }

    pub fn type_in(&mut self, line: &str) {
        self.leader.write_all(format!("{line}\n").as_bytes()).unwrap();
    }
}

pub fn operator_command(root: &std::path::Path, cwd: &std::path::Path, args: &[&str]) -> std::process::Output {
    let (_leader, follower) = a_terminal();
    std::process::Command::new(env!("CARGO_BIN_EXE_resolute"))
        .args(args)
        .env("RESOLUTE_HOME", root)
        .env_remove(resolute::sandbox::kill::PROCESS_OWNER)
        .current_dir(cwd)
        .stdin(std::process::Stdio::from(follower))
        .output()
        .expect("the operator command did not run")
}

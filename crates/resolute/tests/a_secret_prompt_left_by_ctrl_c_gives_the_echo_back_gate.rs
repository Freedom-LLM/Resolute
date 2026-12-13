mod common;

use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

fn openpty() -> (OwnedFd, OwnedFd) {
    let mut master = -1;
    let mut slave = -1;
    let rc = unsafe {
        libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), std::ptr::null())
    };
    assert_eq!(rc, 0, "openpty failed: {}", std::io::Error::last_os_error());
    unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) }
}

fn echoes(fd: &OwnedFd) -> bool {
    let mut now: libc::termios = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::tcgetattr(fd.as_raw_fd(), &mut now) }, 0);
    now.c_lflag & libc::ECHO != 0
}

#[test]
fn a_secret_prompt_left_by_ctrl_c_gives_the_terminal_its_echo_back() {
    let fixture = common::Fixture::new("secret-echo");
    fixture.write_config("[mcp.servers.web]\ntransport = \"sse\"\nurl = \"http://127.0.0.1:9/sse\"\n");
    let (master, slave) = openpty();
    assert!(echoes(&slave), "the control failed: a fresh terminal does not echo");

    let mut command = std::process::Command::new(common::BIN);
    command
        .args(["mcp", "auth", "web"])
        .current_dir(fixture.project())
        .env("RESOLUTE_HOME", fixture.home())
        .env("NO_COLOR", "1")
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave.try_clone().unwrap());
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut command, || {
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = common::processes::Owned::adopt(command.spawn().expect("the binary did not run"));

    let mut screen = std::fs::File::from(master.try_clone().unwrap());
    let mut said = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !String::from_utf8_lossy(&said).contains("Credential for") && std::time::Instant::now() < deadline {
        let mut chunk = [0u8; 512];
        match screen.read(&mut chunk) {
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Ok(0) | Err(_) => break,
            Ok(n) => said.extend_from_slice(&chunk[..n]),
        }
    }
    assert!(
        String::from_utf8_lossy(&said).contains("Credential for"),
        "the control failed: the credential prompt never appeared: {}",
        String::from_utf8_lossy(&said)
    );
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(!echoes(&slave), "the control failed: the prompt did not hide what is typed");

    screen.write_all(b"\x03").unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut status = None;
    while status.is_none() && std::time::Instant::now() < deadline {
        status = child.try_wait().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(status.is_some(), "the control failed: Ctrl-C at the prompt did not end the command");
    assert!(
        echoes(&slave),
        "Ctrl-C at the credential prompt left the terminal with echo off, so what the operator \
         types next at the shell is not shown"
    );
}

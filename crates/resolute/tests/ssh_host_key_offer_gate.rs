use resolute::security;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};
#[path = "common/enforcement.rs"]
mod enforcement;
#[path = "common/ssh_daemon.rs"]
mod ssh_test_fixture;

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn run(
    daemon: &ssh_test_fixture::Daemon,
    known_hosts: &str,
    late_options: &[&str],
) -> (std::process::Output, serde_json::Value) {
    let offer = daemon.path("offer");
    std::fs::write(&offer, b"").unwrap();
    std::fs::set_permissions(&offer, std::fs::Permissions::from_mode(0o600)).unwrap();
    let known = daemon.path("known_hosts");
    std::fs::write(&known, known_hosts).unwrap();
    let executable = std::env::var("RESOLUTE_TEST_EXECUTABLE")
        .unwrap_or_else(|_| env!("CARGO_BIN_EXE_resolute").to_owned());
    let helper = format!("{} __ssh-host-key %{} %t %K", quote(&executable), 'I');
    let mut command = Command::new("/usr/bin/ssh");
    command
        .args([
            "-F",
            "/dev/null",
            "-oStrictHostKeyChecking=yes",
            "-oBatchMode=yes",
            "-oIdentityFile=none",
            "-oIdentityAgent=none",
            "-oPasswordAuthentication=no",
            "-oKbdInteractiveAuthentication=no",
            "-oGlobalKnownHostsFile=none",
            "-oHostKeyAlias=approved-peer",
            "-oUpdateHostKeys=no",
        ])
        .arg(format!("-oKnownHostsCommand={helper}"))
        .arg(format!("-oUserKnownHostsFile={}", known.display()))
        .arg("-p")
        .arg(daemon.address.port().to_string())
        .args(late_options)
        .arg(daemon.address.ip().to_string())
        .arg("true")
        .env("RESOLUTE_HOST_KEY_OFFER", &offer)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(8);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if std::time::Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the disposable SSH host-key check exceeded its deadline");
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let output = child.wait_with_output().unwrap();
    let bytes = std::fs::read(&offer).unwrap();
    let captured = serde_json::from_slice(&bytes).unwrap_or_else(|_| {
        panic!(
            "the house helper did not record the offered key: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    assert_eq!(
        std::fs::read_to_string(known).unwrap(),
        known_hosts,
        "strict verification changed the operator trust input"
    );
    (output, captured)
}

#[test]
fn the_house_helper_records_an_unknown_key_while_strict_ssh_refuses_it() {
    let Some(daemon) = disposable_ssh_daemon() else {
        return;
    };
    let (output, offer) = run(&daemon, "", &["-oStrictHostKeyChecking=no"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Host key verification failed"));
    assert_eq!(offer["type"], "ssh-ed25519");
    assert_eq!(offer["key"], daemon.public_key);
    eprintln!(
        "measured actual OpenSSH host-key offer capture with strict unknown-key refusal and a late model-style override"
    );
}

#[test]
fn a_known_key_reaches_authentication_and_a_changed_key_still_refuses() {
    let Some(daemon) = disposable_ssh_daemon() else {
        return;
    };
    let known = format!("approved-peer ssh-ed25519 {}\n", daemon.public_key);
    let (output, offer) = run(&daemon, &known, &[]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Permission denied (publickey)"),
        "the trusted key did not reach authentication: {stderr}"
    );
    assert!(!stderr.contains("Host key verification failed"));
    assert_eq!(offer["key"], daemon.public_key);
    let Some(other) = disposable_ssh_daemon() else {
        return;
    };
    let changed = format!("approved-peer ssh-ed25519 {}\n", other.public_key);
    let (output, offer) = run(&daemon, &changed, &[]);
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("REMOTE HOST IDENTIFICATION HAS CHANGED")
    );
    assert!(!output.status.success());
    assert_eq!(offer["key"], daemon.public_key);
    eprintln!(
        "measured known-key authentication control and changed-key refusal with the actual new public-key offer"
    );
}

#[test]
fn a_revoked_host_key_is_never_accepted_by_the_capture_helper() {
    let Some(daemon) = disposable_ssh_daemon() else {
        return;
    };
    let revoked = format!("@revoked approved-peer ssh-ed25519 {}\n", daemon.public_key);
    let (output, offer) = run(&daemon, &revoked, &[]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("REVOKED HOST KEY DETECTED"));
    assert_eq!(offer["key"], daemon.public_key);
    eprintln!(
        "measured revoked-key refusal while capturing the offered public key without trusting it"
    );
}

fn disposable_ssh_daemon() -> Option<ssh_test_fixture::Daemon> {
    match ssh_test_fixture::Daemon::start() {
        Ok(daemon) => Some(daemon),
        Err(reason) => {
            enforcement::stood_down("real SSH key exchange", Some(reason), "crates/resolute/ops/verify-ssh-transport-in-container.sh");
            None
        }
    }
}

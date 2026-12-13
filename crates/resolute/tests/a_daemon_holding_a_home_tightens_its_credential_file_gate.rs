mod common;

#[path = "common/source.rs"]
mod source;

use std::os::unix::fs::PermissionsExt;

use common::{Fixture, processes::Owned};

fn a_loose_credential_file(fixture: &Fixture) -> std::path::PathBuf {
    let path = resolute::storage::Layout::at(fixture.home()).secrets();
    std::fs::write(&path, "api_key = \"tk-left-loose\"\n").expect("a secrets file");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("mode 644");
    path
}

fn mode_of(path: &std::path::Path) -> u32 {
    std::fs::metadata(path).expect("the file is there").permissions().mode() & 0o777
}

fn start_daemon(fixture: &Fixture) -> Owned {
    Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["daemon", "start"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the daemon did not start"),
    )
}

#[test]
fn a_daemon_that_never_opens_a_session_still_tightens_the_credential_file() {
    let fixture = Fixture::new("daemon-tightens");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    let secrets = a_loose_credential_file(&fixture);
    assert_eq!(
        mode_of(&secrets),
        0o644,
        "the fixture did not leave the file loose, so tightening it proves nothing"
    );

    let _daemon = start_daemon(&fixture);
    let socket = fixture.home().join("resolute.sock");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline && !socket.exists() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        socket.exists(),
        "the daemon never opened its socket, so nothing here observed a running daemon"
    );

    let settled = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < settled && mode_of(&secrets) != 0o600 {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(
        mode_of(&secrets),
        0o600,
        "a daemon held this home open and left the operator's credential file \
         readable by every account on the machine. The loader says to `chmod 600` \
         it on every load; the product declines to do it unless a session is opened."
    );
}

#[test]
fn control_the_session_path_the_daemon_uses_tightens_it_too() {
    let fixture = Fixture::new("daemon-session-tightens");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    let secrets = a_loose_credential_file(&fixture);

    let prepared = resolute::cli::agent::prepare_with_pre_grants(
        &fixture.home(),
        &fixture.project(),
        None,
        None,
        &[],
        &[],
        None,
    );
    assert!(
        prepared.is_ok(),
        "the daemon's own session entry point refused, so this control measured \
         nothing"
    );
    assert_eq!(
        mode_of(&secrets),
        0o600,
        "the session path stopped tightening the credential file, so the daemon \
         test beside this one is not measuring the gap it claims to"
    );
}

#[test]
fn control_a_file_the_operator_set_tight_is_left_alone() {
    let fixture = Fixture::new("daemon-leaves-tight");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    let secrets = resolute::storage::Layout::at(fixture.home()).secrets();
    std::fs::write(&secrets, "api_key = \"tk-already-tight\"\n").unwrap();
    std::fs::set_permissions(&secrets, std::fs::Permissions::from_mode(0o600)).unwrap();
    let before = std::fs::read(&secrets).unwrap();

    let _ = resolute::cli::agent::prepare_with_pre_grants(
        &fixture.home(),
        &fixture.project(),
        None,
        None,
        &[],
        &[],
        None,
    );
    assert_eq!(mode_of(&secrets), 0o600);
    assert_eq!(
        std::fs::read(&secrets).unwrap(),
        before,
        "the sweep rewrote a file it only had to change the mode of"
    );
}

#[test]
fn a_permission_change_that_failed_is_not_answered_as_one_that_was_not_needed() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/storage/perms.rs");
    let text = source::strip_test_blocks(&common::reads::must_read(&path));
    assert!(
        text.contains("set_permissions"),
        "perms.rs no longer changes a mode at all, so this gate is watching the \
         wrong file"
    );
    assert!(
        text.contains("Outcome::Unchanged"),
        "the sweep has no answer for a mode it could not change. A failed \
         `set_permissions` answered as `AlreadyTight` tells every caller the file \
         needed nothing, so a credential file the daemon could not tighten is \
         reported as fine and stays world-readable."
    );
    let after = text
        .split("set_permissions(path, perms)")
        .nth(1)
        .expect("the call is there");
    let window: String = after.chars().take(400).collect();
    assert!(
        !window.contains("Outcome::AlreadyTight"),
        "the failure branch of `set_permissions` answers `AlreadyTight` again:\n{window}"
    );
}

#[test]
fn control_the_walk_can_see_the_answer_it_refuses() {
    let planted = "if std::fs::set_permissions(path, perms).is_err() { return Outcome::AlreadyTight; }";
    let after = planted
        .split("set_permissions(path, perms)")
        .nth(1)
        .expect("the call is there");
    assert!(
        after.contains("Outcome::AlreadyTight"),
        "the walk cannot see the answer it refuses even when it is put in front of \
         it, so its silence over the real file says nothing"
    );
}

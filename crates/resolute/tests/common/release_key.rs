use std::path::Path;
use std::process::{Command, Stdio};

pub fn signed_by_a_test_key(artifact: &Path, comment: &str) -> String {
    let held = artifact.with_file_name(format!(".test-release-key-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&held);
    std::fs::create_dir_all(&held).expect("a directory for the test key");
    let (key, public) = (held.join("test.key"), held.join("test.pub"));
    let made = Command::new("minisign").args(["-G", "-W", "-s"]).arg(&key).arg("-p").arg(&public).stdin(Stdio::null()).output().expect("minisign runs");
    assert!(made.status.success(), "the control failed: a test release key could not be made: {}", String::from_utf8_lossy(&made.stderr));
    let signed = Command::new("minisign")
        .arg("-S")
        .arg("-s")
        .arg(&key)
        .arg("-m")
        .arg(artifact)
        .arg("-x")
        .arg(format!("{}.minisig", artifact.display()))
        .arg("-c")
        .arg(comment)
        .stdin(Stdio::null())
        .output()
        .expect("minisign runs");
    assert!(signed.status.success(), "the control failed: the artifact could not be signed: {}", String::from_utf8_lossy(&signed.stderr));
    let line = std::fs::read_to_string(&public).expect("the test public key").lines().nth(1).expect("the key line").trim().to_string();
    let _ = std::fs::remove_dir_all(&held);
    line
}

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn installer() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("install").join("install.sh")
}

fn stub_dir(name: &str) -> PathBuf {
    let dir = resolute::storage::scratch::root().join(format!("installer-tty-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch");
    let stub = dir.join("resolute");
    std::fs::write(&stub, "#!/bin/sh\nif [ -t 0 ]; then echo \"setup read a terminal\"; else echo \"setup read no terminal\"; fi\n").expect("stub");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).expect("executable");
    dir
}

fn driver(dir: &Path) -> String {
    format!(
        "RESOLUTE_INSTALL_SOURCED=1 . '{}'; INSTALL_DIR='{}'; start_setup",
        installer().display(),
        dir.display()
    )
}

#[test]
fn setup_under_curl_pipe_sh_reads_the_terminal_the_operator_is_at() {
    let dir = stub_dir("pty");
    let inner = format!("echo 'the rest of the curl pipe' | sh -c \"{}\"", driver(&dir).replace('"', "\\\""));
    let out = Command::new("script")
        .args(["-qec", &inner, "/dev/null"])
        .stdin(Stdio::null())
        .output()
        .expect("script gives the run a terminal");
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(said.contains("setup read"), "the stub setup never ran, so this measured nothing: {said:?} {}", String::from_utf8_lossy(&out.stderr));
    assert!(
        said.contains("setup read a terminal"),
        "with the operator at a terminal and the installer's stdin on the curl pipe, setup was handed the pipe, so it says there is no terminal to configure from: {said:?}"
    );
}

#[test]
fn control_setup_with_no_terminal_at_all_still_runs() {
    let dir = stub_dir("none");
    let out = Command::new("setsid")
        .args(["-w", "sh", "-c", &driver(&dir)])
        .stdin(Stdio::null())
        .output()
        .expect("setsid runs the installer tail with no controlling terminal");
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(said.contains("setup read no terminal"), "with no terminal anywhere, setup should still be started and find none: {said:?} {}", String::from_utf8_lossy(&out.stderr));
}

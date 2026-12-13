#[path = "common/enforcement.rs"]
mod enforcement;

use std::process::Stdio;

use resolute::sandbox::spawn::{Access, Mount, Sandbox};

fn namespaces_available() -> bool {
    if Sandbox::available() {
        return true;
    }
    enforcement::stood_down(
        "the namespace half of the sandbox",
        resolute::sandbox::spawn::unavailable_reason(),
        "crates/resolute/ops/verify-sandbox-in-container.sh",
    );
    false
}

fn run_in_sandbox(sandbox: &Sandbox, script: &str) -> (String, bool) {
    let (stdout, _, ok) = run_in_sandbox_fully(sandbox, script);
    (stdout, ok)
}

fn run_in_sandbox_with_stderr(sandbox: &Sandbox, script: &str) -> (String, String) {
    let (stdout, stderr, _) = run_in_sandbox_fully(sandbox, script);
    (stdout, stderr)
}

fn run_in_sandbox_fully(sandbox: &Sandbox, script: &str) -> (String, String, bool) {
    let (mut command, scratch) = sandbox
        .command("/bin/sh", &["-c".to_string(), script.to_string()])
        .expect("building the sandboxed command");
    let out = command
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .expect("the sandboxed process did not run");
    resolute::sandbox::spawn::cleanup(&scratch);
    (
        String::from_utf8_lossy(&out.stdout).trim().to_string(),
        String::from_utf8_lossy(&out.stderr).trim().to_string(),
        out.status.success(),
    )
}

fn filesystem_probe(script: &str) -> String {
    format!("export LC_ALL=C; {script}")
}

#[test]
fn filesystem_refusal_probes_pin_their_diagnostic_locale() {
    let out = std::process::Command::new("/bin/sh")
        .env("LC_ALL", "resolute-locale-control")
        .args(["-c", &filesystem_probe("printf %s $LC_ALL")])
        .output().unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"C", "the filesystem probe inherited its caller's diagnostic locale");
}

fn assert_hidden_read(stdout: &str, stderr: &str, ok: bool) {
    assert_eq!(stdout, "the project file", "the readable cat control did not run: {stderr}");
    assert!(!ok, "a symlink escaped the mount namespace");
    assert!(stderr.lines().any(|line| line.contains("/project/escape")
        && line.ends_with("No such file or directory")),
        "the read failed for another reason: {stderr}");
}

#[test]
fn a_missing_reader_is_not_a_filesystem_refusal() {
    let out = std::process::Command::new("/bin/sh")
        .args(["-c", "exec /resolute-missing-reader /project/escape"])
        .output().unwrap();
    assert_eq!(out.status.code(), Some(127), "the missing-reader control failed for another reason");
    let rejected = std::panic::catch_unwind(|| assert_hidden_read(
        String::from_utf8_lossy(&out.stdout).trim(),
        String::from_utf8_lossy(&out.stderr).trim(), out.status.success()));
    assert!(rejected.is_err(), "a missing reader was counted as a hidden target");
}

struct Project {
    root: std::path::PathBuf,
}

impl Project {
    fn new(tag: &str) -> Project {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-nstest-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("inside.txt"), "the project file\n").unwrap();
        Project { root }
    }

    fn sandbox(&self) -> Sandbox {
        Sandbox::for_project(&self.root)
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn a_plugin_can_run_an_alternatives_managed_system_command() {
    if !namespaces_available() {
        return;
    }
    let command = "awk";
    if !["/usr/bin", "/bin"].into_iter().any(|dir| {
        std::fs::read_link(format!("{dir}/{command}"))
            .is_ok_and(|target| target.starts_with("/etc/alternatives"))
    }) {
        enforcement::stood_down(
            "the alternatives-managed plugin command",
            Some("this filesystem has no alternatives-managed awk"),
            "crates/resolute/ops/verify-sandbox-in-container.sh",
        );
        return;
    }
    let project = Project::new("plugin-alternatives");
    for access in [resolute::plugin::manifest::FsAccess::None,
        resolute::plugin::manifest::FsAccess::Project,
        resolute::plugin::manifest::FsAccess::Home] {
        let sandbox = Sandbox::for_plugin(access, &project.root, &project.root,
            &project.root, Some(&project.root)).unwrap();
        let (mut child, scratch) = sandbox.command("/bin/sh",
            &["-c".to_string(), format!("{command} 'BEGIN {{ print 38 }}'{}",
                if std::path::Path::new("/etc/ld.so.cache").exists() { " && test -r /etc/ld.so.cache" } else { "" })]).unwrap();
        let out = child.stdin(Stdio::null()).output().unwrap();
        resolute::sandbox::spawn::cleanup(&scratch);
        assert!(out.status.success(), "the plugin cannot run alternatives-managed {command}: {}",
            String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "38");
    }
}

#[test]
fn the_project_is_mounted_and_writes_to_it_reach_the_host() {
    if !namespaces_available() {
        return;
    }
    let project = Project::new("project");

    let (stdout, ok) = run_in_sandbox(
        &project.sandbox(),
        "cat /project/inside.txt && echo written > /project/made.txt",
    );
    assert!(ok, "the sandboxed shell failed: {stdout}");
    assert!(stdout.contains("the project file"), "{stdout}");
    assert_eq!(
        std::fs::read_to_string(project.root.join("made.txt")).unwrap(),
        "written\n",
        "a write inside the sandbox did not reach the host project directory"
    );
}

#[test]
fn only_system_binary_resolution_is_exposed_from_host_configuration() {
    if !namespaces_available() {
        return;
    }
    let project = Project::new("hidden");

    let (stdout, _) = run_in_sandbox(
        &project.sandbox(),
        "test -e /etc/passwd && echo LEAKED || echo absent",
    );
    assert_eq!(
        stdout, "absent",
        "the host account file is visible inside the sandbox"
    );

    let (stdout, ok) = run_in_sandbox(&project.sandbox(),
        "ls -A /etc | sort");
    assert!(ok, "the sandbox configuration listing failed: {stdout}");
    for entry in stdout.lines() {
        assert!(["alternatives", "ld.so.cache"].contains(&entry),
            "host configuration beyond system binary resolution is mounted: {stdout}");
    }

    let (stdout, ok) = run_in_sandbox(&project.sandbox(), "ls / | tr '\\n' ' '");
    assert!(ok && stdout.split_whitespace().any(|entry| entry == "project"), "the root listing did not run: {stdout}");
    for forbidden in ["home", "root", "var"] {
        assert!(
            !stdout.split_whitespace().any(|entry| entry == forbidden),
            "/{forbidden} is mounted inside the sandbox: {stdout}"
        );
    }

    let home = std::env::var("HOME").unwrap_or_else(|_| "/root".into());
    assert!(std::path::Path::new(&home).is_dir(), "the host home control is absent: {home}");
    let (stdout, _) = run_in_sandbox(
        &project.sandbox(),
        &format!("test -e {home} && echo LEAKED || echo absent"),
    );
    assert_eq!(stdout, "absent", "the operator's home is visible: {home}");
}

#[test]
fn a_symlink_out_of_the_project_resolves_to_nothing() {
    if !namespaces_available() {
        return;
    }
    let project = Project::new("symlink");
    assert!(std::fs::read("/etc/passwd").is_ok(), "the symlink target is not readable outside the namespace");
    std::os::unix::fs::symlink("/etc/passwd", project.root.join("escape")).unwrap();

    let (stdout, stderr, ok) = run_in_sandbox_fully(
        &project.sandbox(), &filesystem_probe("cat /project/inside.txt && cat /project/escape"));
    assert_hidden_read(&stdout, &stderr, ok);
}

#[test]
fn the_tool_is_pid_one_and_cannot_see_a_single_host_process() {
    if !namespaces_available() {
        return;
    }
    let project = Project::new("pid");

    let (stdout, ok) = run_in_sandbox(&project.sandbox(), "echo $$");
    assert!(ok, "{stdout}");
    assert_eq!(stdout, "1", "the tool is not PID 1 in its own namespace");

    let (stdout, _) = run_in_sandbox(&project.sandbox(), "ls /proc | grep -c '^[0-9]*$' || true");
    let visible: usize = stdout.parse().unwrap_or(usize::MAX);
    assert!(
        (1..=3).contains(&visible),
        "the host process table is visible inside the sandbox ({visible} processes)"
    );
}

#[test]
fn tmp_is_session_scoped_and_does_not_touch_the_host() {
    if !namespaces_available() {
        return;
    }
    let project = Project::new("tmp");
    let marker = std::path::Path::new("/tmp").join(project.root.file_name().unwrap());
    assert!(!marker.exists(), "the namespace probe must begin with an unused host path");

    let (stdout, ok) = run_in_sandbox(
        &project.sandbox(),
        &format!("echo scratch > '{}' && cat '{}'", marker.display(), marker.display()),
    );
    assert!(ok, "{stdout}");
    assert_eq!(stdout, "scratch");
    assert!(
        !marker.exists(),
        "a sandboxed write to /tmp landed on the host"
    );
}

#[test]
fn the_device_nodes_language_runtimes_need_are_present() {
    if !namespaces_available() {
        return;
    }
    let project = Project::new("dev");

    let (stdout, ok) = run_in_sandbox(
        &project.sandbox(),
        "echo discard > /dev/null && head -c 4 /dev/urandom | wc -c",
    );
    assert!(ok, "{stdout}");
    assert_eq!(stdout, "4", "/dev/urandom is not usable inside the sandbox");
}

#[test]
fn the_tool_is_not_root_inside_the_namespace() {
    if !namespaces_available() {
        return;
    }
    let project = Project::new("uid");

    let (stdout, ok) = run_in_sandbox(&project.sandbox(), "id -u");
    assert!(ok, "{stdout}");
    // SAFETY: getuid cannot fail.
    let uid = unsafe { libc::getuid() };
    assert_eq!(
        stdout,
        uid.to_string(),
        "the tool is not running as the operator's own uid"
    );
    if uid != 0 {
        assert_ne!(stdout, "0", "the tool is root inside the namespace");
    }
}

#[test]
fn the_seccomp_filter_is_installed_inside_the_sandbox_too() {
    if !namespaces_available() {
        return;
    }
    let project = Project::new("seccomp");

    let (stdout, stderr) = run_in_sandbox_with_stderr(
        &project.sandbox(),
        "sed -n 's/^Seccomp:[[:space:]]*//p' /proc/self/status",
    );
    assert_eq!(
        stdout, "2",
        "no seccomp filter inside the sandbox: {stdout}; the tool said: {stderr}"
    );
}

#[test]
fn an_extra_read_only_mount_is_readable_and_not_writable() {
    if !namespaces_available() {
        return;
    }
    let project = Project::new("extra");
    let shared =
        resolute::storage::scratch::root().join(format!("resolute-shared-{}", std::process::id()));
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join("reference.txt"), "reference data\n").unwrap();

    let mut sandbox = project.sandbox();
    sandbox.extra.push(Mount { approved_roots: Vec::new(),
        source: shared.clone(),
        access: Access::ReadOnly,
    });

    let script = format!(
        "cat {}/reference.txt && echo x > {}/attempt.txt",
        shared.display(),
        shared.display()
    );
    let (stdout, stderr, ok) = run_in_sandbox_fully(&sandbox, &filesystem_probe(&script));
    assert_eq!(stdout, "reference data", "the mount was not readable: {stderr}");
    assert!(!ok, "a read-only mount was writable: {stdout}");
    assert!(stderr.contains("Read-only file system") && stderr.contains("attempt.txt"),
        "the write failed for another reason: {stderr}");
    assert!(
        !shared.join("attempt.txt").exists(),
        "a write reached a read-only mount on the host"
    );

    let _ = std::fs::remove_dir_all(&shared);
}

#[test]
fn the_exit_status_of_the_tool_survives_the_double_fork() {
    if !namespaces_available() {
        return;
    }
    let project = Project::new("status");

    let (_, ok) = run_in_sandbox(&project.sandbox(), "exit 0");
    assert!(ok, "a successful tool reported failure");

    let (mut command, scratch) = project.sandbox().command("/bin/sh",
        &["-c".to_string(), "exit 3".to_string()]).unwrap();
    let out = command.output().unwrap();
    resolute::sandbox::spawn::cleanup(&scratch);
    assert_eq!(out.status.code(), Some(3), "the tool's status changed: {}",
        String::from_utf8_lossy(&out.stderr));
}

#[test]
fn the_sandbox_is_either_usable_or_honestly_reported_as_unusable() {
    let usable = Sandbox::available();
    let kernel = resolute::install::requirements::Kernel::probe();
    let degradation = resolute::sandbox::Degradation::detect_with(&kernel, true, usable);

    if usable {
        assert_eq!(
            degradation,
            resolute::sandbox::Degradation::Full,
            "the sandbox works and the daemon does not say so"
        );
        assert!(degradation.isolates_filesystem());
        assert!(resolute::sandbox::spawn::unavailable_reason().is_none());
    } else {
        assert_ne!(
            degradation,
            resolute::sandbox::Degradation::Full,
            "the sandbox cannot isolate and the daemon claims it can"
        );
        assert!(
            !degradation.isolates_filesystem(),
            "filesystem isolation was claimed without a usable mount namespace"
        );
        let reason = resolute::sandbox::spawn::unavailable_reason()
            .expect("an unusable sandbox must be able to say why");
        assert!(
            reason.len() > 20,
            "the reason is too vague to act on: {reason}"
        );
        assert!(
            degradation.notice().is_some(),
            "a degraded sandbox must announce itself every session"
        );
    }
}

#[test]
fn a_confined_spawn_leaves_no_scratch_root_behind() {
    if !namespaces_available() {
        return;
    }
    let project = Project::new("scratch");
    let sandbox = Sandbox::for_project(project.root.display().to_string());

    let (mut command, scratch) = sandbox
        .command("/bin/sh", &["-c".to_string(), "echo ran".to_string()])
        .expect("building the sandboxed command");
    assert!(
        scratch.exists(),
        "no scratch root was created at {}, so this test cannot show one being \
         removed",
        scratch.display()
    );

    let out = command
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .expect("the sandboxed process did not run");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("ran"),
        "the sandboxed process did not run, so the cleanup below proves nothing"
    );

    resolute::sandbox::spawn::cleanup(&scratch);
    assert!(
        !scratch.exists(),
        "the scratch root survived the spawn: {}",
        scratch.display()
    );
}

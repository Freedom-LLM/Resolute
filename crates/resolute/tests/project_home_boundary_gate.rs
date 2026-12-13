mod common;
#[path = "common/enforcement.rs"]
mod enforcement;

use common::{FakeProvider, Fixture, Reply, processes};
use resolute::sandbox::{landlock::Prepared, spawn::{Sandbox, ToolTree}};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn both_sandbox_paths_refuse_a_project_exposing_the_operator_home() {
    let fixture = Fixture::new("project-home-boundary");
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "environment_child", "--ignored", "--nocapture"])
        .env("HOME", &fixture.root).env("RESOLUTE_HOME", fixture.home())
        .env("BOUNDARY_ROOT", &fixture.root).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().unwrap();
    let done = processes::Owned::adopt(child).output().unwrap();
    eprint!("{}", String::from_utf8_lossy(&done.stderr));
    assert!(done.status.success(), "{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
}

#[test]
#[ignore = "invoked by the parent gate with an isolated environment"]
fn environment_child() {
    let root = std::path::PathBuf::from(std::env::var_os("BOUNDARY_ROOT").unwrap());
    let scratch = root.join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    let home = std::path::PathBuf::from(std::env::var_os("RESOLUTE_HOME").unwrap());
    let alias = root.join("alias");
    std::os::unix::fs::symlink(&home, &alias).unwrap();
    let mut failures = Vec::new();
    let inside = home.join("sessions");
    let folders = home.join("agent-folders");
    let own = folders.join("scout");
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::create_dir_all(&own).unwrap();
    for project in [&root, &home, &alias, &inside, &folders] {
        let namespace = ToolTree::prepared_for(project, &scratch, true, &[]);
        let landlock = Prepared::for_tool(project, &scratch, &[]);
        let command = Sandbox::for_session_tool(project, &scratch, &[]).command("/bin/sh", &["-c".into(), "true".into()]);
        eprintln!("project_home: {} namespace_refused={} command_refused={} landlock_refused={}", project.display(), namespace.is_err(), command.is_err(), landlock.is_err());
        if namespace.is_ok() || command.is_ok() || landlock.is_ok() {
            failures.push(project.display().to_string());
        }
    }
    let own_namespace = ToolTree::prepared_for(&own, &scratch, true, &[]);
    let own_landlock = Prepared::for_tool(&own, &scratch, &[]);
    eprintln!("an agent's own folder: namespace_refused={} landlock_refused={}", own_namespace.is_err(), own_landlock.is_err());
    assert!(own_namespace.is_ok() && own_landlock.is_ok(), "an agent's own folder inside Resolute's home is refused as a project: {:?} {:?}", own_namespace.err(), own_landlock.err());
    let project = root.join("project");
    assert!(ToolTree::prepared_for(&project, &scratch, true, &[]).is_ok());
    if resolute::sandbox::landlock::abi() >= 3 {
        assert!(Prepared::for_tool(&project, &scratch, &[]).unwrap().is_some());
    } else {
        enforcement::stood_down("Landlock narrower-project control", Some("Landlock ABI 3 is unavailable"), "crates/resolute/ops/verify-sandbox-in-container.sh");
    }
    if !Sandbox::available() {
        enforcement::stood_down("namespace narrower-project execution", resolute::sandbox::spawn::unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
    } else {
        let sandbox = Sandbox::for_session_tool(&project, &scratch, &[]);
        let (mut command, tree) = sandbox.command("/bin/sh", &["-c".into(), "printf allowed > namespace-control".into()]).unwrap();
        let output = command.output().unwrap();
        std::fs::remove_dir_all(tree).unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(std::fs::read_to_string(project.join("namespace-control")).unwrap(), "allowed");
    }
    assert!(failures.is_empty(), "a sandbox permits a protected project: {failures:?}");
}

#[test]
fn own_folder_exemptions_preserve_every_protected_home() {
    let fixture = Fixture::new("own-folder-homes");
    let mut failures = Vec::new();
    for case in ["nested-home", "nested-descendant", "missing-parent", "missing-home-spelling", "other-home", "symlink-home", "deeper-folder", "other-folders"] {
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "own_folder_environment_child", "--ignored", "--nocapture"])
            .env("HOME", fixture.root.join(case)).env_remove("RESOLUTE_HOME")
            .env("FOLDER_CASE", case).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let done = processes::Owned::adopt(child).output().unwrap();
        eprint!("{}", String::from_utf8_lossy(&done.stderr));
        if !done.status.success() { failures.push(case); }
    }
    assert!(failures.is_empty(), "folder cases failed: {failures:?}");
}

#[test]
#[ignore = "invoked by the parent gate with an isolated environment"]
fn own_folder_environment_child() {
    let root = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    let home = root.join(".resolute");
    let own = home.join("agent-folders/scout");
    let scratch = root.join("scratch");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::create_dir_all(&scratch).unwrap();
    let case = std::env::var("FOLDER_CASE").unwrap();
    let (project, allowed) = match case.as_str() {
        "nested-home" => {
            let secret = own.join("second-home");
            std::fs::create_dir_all(&secret).unwrap();
            // SAFETY: this isolated test process runs only this row before any worker starts.
            unsafe { std::env::set_var("RESOLUTE_HOME", &secret); }
            (own, false)
        }
        "nested-descendant" => {
            let project = own.join("work");
            let secret = project.join("second-home");
            std::fs::create_dir_all(&secret).unwrap();
            // SAFETY: this isolated test process runs only this row before any worker starts.
            unsafe { std::env::set_var("RESOLUTE_HOME", &secret); }
            (project, false)
        }
        "missing-parent" => {
            // SAFETY: this isolated test process runs only this row before any worker starts.
            unsafe { std::env::set_var("RESOLUTE_HOME", own.join("missing/../secret")); }
            (own, false)
        }
        "missing-home-spelling" => {
            // SAFETY: this isolated test process runs only this row before any worker starts.
            unsafe { std::env::set_var("RESOLUTE_HOME", home.join("missing/../agent-folders/scout")); }
            (own, false)
        }
        "other-home" => {
            let other = root.join("data-root");
            let folder = other.join("agent-folders/scout");
            std::fs::create_dir_all(&folder).unwrap();
            // SAFETY: this isolated test process runs only this row before any worker starts.
            unsafe { std::env::set_var("RESOLUTE_HOME", &other); }
            (folder, true)
        }
        "symlink-home" => {
            let alias = root.join("home-alias");
            std::os::unix::fs::symlink(&home, &alias).unwrap();
            // SAFETY: this isolated test process runs only this row before any worker starts.
            unsafe { std::env::set_var("RESOLUTE_HOME", &alias); }
            (alias.join("agent-folders/scout"), true)
        }
        "deeper-folder" => {
            let deep = own.join("deep");
            std::fs::create_dir_all(&deep).unwrap();
            (deep, true)
        }
        "other-folders" => {
            let other = home.join("other/agent-folders/scout");
            std::fs::create_dir_all(&other).unwrap();
            (other, false)
        }
        _ => panic!("unknown folder case"),
    };
    let namespace = ToolTree::prepared_for(&project, &scratch, true, &[]);
    let landlock = Prepared::for_tool(&project, &scratch, &[]);
    let command = Sandbox::for_session_tool(&project, &scratch, &[]).command("/bin/sh", &["-c".into(), "true".into()]);
    eprintln!("own_folder: case={case} expected_allowed={allowed} namespace_allowed={} landlock_allowed={} command_allowed={}", namespace.is_ok(), landlock.is_ok(), command.is_ok());
    assert_eq!(namespace.is_ok(), allowed, "namespace folder boundary");
    assert_eq!(landlock.is_ok(), allowed, "Landlock folder boundary");
    assert_eq!(command.is_ok(), allowed, "command folder boundary");
}

#[test]
fn an_automation_started_from_home_works_in_a_narrower_folder() {
    let provider = FakeProvider::start(vec![Reply::text("Scheduled result.")]);
    let fixture = Fixture::new("automation-home-boundary");
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n[dashboard]\nenabled = false\n[daemon]\nshutdown_grace_secs = 0\n", provider.base_url()));
    let store = resolute::storage::automations::Automations::at(fixture.home().join("automations"), resolute::storage::perms::Policy::default()).unwrap();
    let id = store.create(&resolute::storage::automations::Draft { name: "Folder control".into(), enabled: true, cron: "* * * * *".into(), instructions: "Report status".into(), delivery: "dashboard".into(), ..Default::default() }).unwrap();
    let daemon = processes::Owned::adopt(Command::new(common::BIN).args(["daemon", "start"])
        .env("HOME", &fixture.root).env("RESOLUTE_HOME", fixture.home()).current_dir(&fixture.root)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(35);
    let session = loop {
        if let Some(run) = store.runs(Some(id), 1).unwrap().into_iter().next()
            && run.detail.starts_with("s_") { break run.detail; }
        assert!(Instant::now() < deadline, "automation never opened a session");
        std::thread::sleep(Duration::from_millis(50));
    };
    let meta = resolute::session::Meta::read(&resolute::storage::Layout::at(fixture.home()), &session).unwrap();
    let project = Path::new(&meta.project_path).canonicalize().unwrap();
    drop(daemon);
    assert_ne!(project, fixture.root.canonicalize().unwrap(), "automation still works in HOME");
    assert!(!fixture.home().canonicalize().unwrap().starts_with(&project), "automation exposes the data root");
    assert!(project.is_dir());
    eprintln!("automation_home: project={} protected_home={}", project.display(), fixture.home().display());
}

#[test]
fn a_prepared_project_bind_refuses_a_replacement_with_the_protected_home() {
    if !Sandbox::available() {
        enforcement::stood_down("prepared project replacement namespace execution", resolute::sandbox::spawn::unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
        return;
    }
    let fixture = Fixture::new("prepared-project-replacement");
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "prepared_project_child", "--ignored", "--nocapture"])
        .env("RESOLUTE_HOME", fixture.home()).env("PREPARED_PROJECT_ROOT", &fixture.root)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let done = processes::Owned::adopt(child).output().unwrap();
    eprint!("{}", String::from_utf8_lossy(&done.stderr));
    assert!(done.status.success(), "{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
}

#[test]
#[ignore = "invoked by the parent gate with an isolated protected home"]
fn prepared_project_child() {
    use std::os::unix::process::CommandExt;
    let root = std::path::PathBuf::from(std::env::var_os("PREPARED_PROJECT_ROOT").unwrap());
    let home = std::path::PathBuf::from(std::env::var_os("RESOLUTE_HOME").unwrap());
    let project = root.join("project");
    let scratch = root.join("scratch");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&scratch).unwrap();
    std::fs::write(project.join("allowed"), "allowed").unwrap();
    std::fs::write(home.join("secret"), "protected").unwrap();
    let control = ToolTree::prepared_for(&project, &scratch, true, &[]).unwrap();
    let mut command = Command::new("/bin/cat");
    command.arg(project.join("allowed")).current_dir(&project).stdin(Stdio::null());
    // SAFETY: the child enters a prepared namespace tree using preallocated strings and kernel calls.
    unsafe { command.pre_exec(move || control.enter_here()); }
    let control = command.output().unwrap();
    assert!(control.status.success() && control.stdout == b"allowed", "the unchanged project bind failed its control");
    let tree = ToolTree::prepared_for(&project, &scratch, true, &[]).unwrap();
    std::fs::rename(&project, root.join("retained-project")).unwrap();
    std::os::unix::fs::symlink(&home, &project).unwrap();
    let mut command = Command::new("/bin/cat");
    command.arg(project.join("secret")).current_dir(&project).stdin(Stdio::null());
    // SAFETY: the child enters a prepared namespace tree using preallocated strings and kernel calls.
    unsafe { command.pre_exec(move || tree.enter_here()); }
    let attack = command.output();
    eprintln!("prepared_project: allowed_control=true replacement_launch_refused={} replacement_secret_readable={}", attack.is_err(), attack.as_ref().is_ok_and(|done| done.status.success()));
    assert!(attack.is_err(), "the prepared project bind followed a replacement into the protected home: {attack:?}");
}

#[test]
fn a_read_grant_replaced_before_preparation_cannot_expose_the_protected_home() {
    let fixture = Fixture::new("read-grant-replacement");
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "read_grant_child", "--ignored", "--nocapture"])
        .env("RESOLUTE_HOME", fixture.home()).env("READ_GRANT_ROOT", &fixture.root)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let done = processes::Owned::adopt(child).output().unwrap();
    eprint!("{}", String::from_utf8_lossy(&done.stderr));
    assert!(done.status.success(), "{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
}

#[test]
#[ignore = "invoked by the parent gate with an isolated protected home"]
fn read_grant_child() {
    use resolute::sandbox::grants::{Grant, Scope, paths_granted_to};
    let root = std::path::PathBuf::from(std::env::var_os("READ_GRANT_ROOT").unwrap());
    let home = std::path::PathBuf::from(std::env::var_os("RESOLUTE_HOME").unwrap());
    let project = root.join("project");
    let scratch = root.join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    std::fs::write(home.join("secret"), "protected").unwrap();
    let mut failures = Vec::new();
    for attempt in 0..16 {
        let evidence = root.join(format!("evidence-{attempt}"));
        std::fs::create_dir_all(&evidence).unwrap();
        let grant = Grant::session("Bash", Scope::new("evidence", format!("{}/**", evidence.display())), 1, "operator");
        let mounts = paths_granted_to("Bash", std::iter::once(&grant));
        assert_eq!(mounts.len(), 1, "the read control was not granted");
        assert!(ToolTree::prepared_for(&project, &scratch, true, &mounts).is_ok(), "an unchanged read grant was refused");
        std::fs::rename(&evidence, root.join(format!("retained-evidence-{attempt}"))).unwrap();
        match attempt % 3 {
            0 => std::os::unix::fs::symlink(&home, &evidence).unwrap(),
            1 => {},
            _ => std::os::unix::fs::symlink(home.join("secret"), &evidence).unwrap(),
        }
        let namespace = ToolTree::prepared_for(&project, &scratch, true, &mounts);
        let landlock = Prepared::for_tool(&project, &scratch, &mounts);
        eprintln!("read_grant: attempt={attempt} replacement={} allowed_control=true namespace_refused={} landlock_refused={}", attempt % 3, namespace.is_err(), landlock.is_err());
        if namespace.is_ok() || landlock.is_ok() { failures.push(attempt); }
    }
    assert!(failures.is_empty(), "read-grant replacements were admitted: {failures:?}");
}

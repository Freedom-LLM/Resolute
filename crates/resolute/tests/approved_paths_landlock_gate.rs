mod common;
#[path = "common/enforcement.rs"]
mod enforcement;
#[path = "common/processes.rs"]
mod processes;

use resolute::sandbox::{grants::{Grant, Scope, paths_granted_to}, landlock::Prepared, spawn::Mount};
use std::path::Path;
use std::process::{Command, Stdio};
use std::os::unix::process::CommandExt;

fn measured_here() -> bool {
    if resolute::sandbox::landlock::abi() >= 3 { return true; }
    enforcement::stood_down("approved path Landlock execution", Some("Landlock ABI 3 is unavailable"), "crates/resolute/ops/verify-sandbox-in-container.sh");
    false
}

fn read_with(project: &Path, scratch: &Path, mounts: &[Mount], path: &Path) -> std::process::Output {
    let prepared = Prepared::for_tool(project, scratch, mounts).unwrap().unwrap();
    let mut command = Command::new("/bin/cat");
    command.arg(path).current_dir(project).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // SAFETY: the child installs an already prepared ruleset using owned descriptors.
    unsafe { command.pre_exec(move || prepared.install_landlock_here()); }
    processes::Owned::adopt(command.spawn().unwrap()).output().unwrap()
}

#[test]
fn an_external_file_is_readable_only_on_the_launch_that_borrows_it() {
    if !measured_here() { return; }
    let fixture = common::Fixture::new("borrowed-file-landlock");
    let project = fixture.project().canonicalize().unwrap();
    let scratch = fixture.root.join("scratch");
    std::fs::create_dir(&scratch).unwrap();
    let path = fixture.root.join("outside");
    std::fs::write(&path, "approved").unwrap();
    let once = Grant::standing("Bash", Scope::new("evidence", path.display().to_string()));
    let mounts = paths_granted_to("Bash", [&once].into_iter());
    assert_eq!(mounts.len(), 1);
    let allowed = read_with(&project, &scratch, &mounts, &path);
    let later = read_with(&project, &scratch, &[], &path);
    eprintln!("borrowed path: approved={} later={}", allowed.status.success(), later.status.success());
    assert!(allowed.status.success(), "{allowed:?}");
    assert_eq!(allowed.stdout, b"approved");
    assert!(!later.status.success(), "{later:?}");
}

#[test]
fn directory_replacement_after_materialization_is_refused_at_rule_open() {
    if !measured_here() { return; }
    for link in [false, true] {
        let fixture = common::Fixture::new(if link { "linked-rule-root" } else { "replaced-rule-root" });
        let project = fixture.project().canonicalize().unwrap();
        let scratch = fixture.root.join("scratch");
        let approved = fixture.root.join("approved");
        std::fs::create_dir(&scratch).unwrap();
        std::fs::create_dir(&approved).unwrap();
        let approved = approved.canonicalize().unwrap();
        let grant = Grant::standing("Bash", Scope::new("evidence", format!("{}/**", approved.display())));
        let mounts = paths_granted_to("Bash", [&grant].into_iter());
        assert_eq!(mounts.len(), 1);
        assert!(Prepared::for_tool(&project, &scratch, &mounts).unwrap().is_some());
        std::fs::rename(&approved, fixture.root.join("retained")).unwrap();
        if link {
            let replacement = fixture.root.join("replacement");
            std::fs::create_dir(&replacement).unwrap();
            std::os::unix::fs::symlink(&replacement, &approved).unwrap();
        } else { std::fs::create_dir(&approved).unwrap(); }
        assert!(Prepared::for_tool(&project, &scratch, &mounts).is_err(), "a replaced approved root reached the Landlock ruleset");
    }
}

#[test]
fn a_rule_prepared_before_replacement_keeps_the_original_descriptor() {
    if !measured_here() { return; }
    let fixture = common::Fixture::new("held-grant-descriptor");
    let project = fixture.project().canonicalize().unwrap();
    let scratch = fixture.root.join("scratch");
    let approved = fixture.root.join("approved");
    std::fs::create_dir(&scratch).unwrap();
    std::fs::create_dir(&approved).unwrap();
    std::fs::write(approved.join("value"), "original").unwrap();
    let grant = Grant::standing("Bash", Scope::new("evidence", format!("{}/**", approved.display())));
    let mounts = paths_granted_to("Bash", [&grant].into_iter());
    let mut rules = Vec::new();
    for _ in 0..2 { rules.push(Prepared::for_tool(&project, &scratch, &mounts).unwrap().unwrap()); }
    let retained = fixture.root.join("retained");
    std::fs::rename(&approved, &retained).unwrap();
    std::fs::create_dir(&approved).unwrap();
    std::fs::write(approved.join("value"), "replacement").unwrap();
    for (prepared, path, allowed) in rules.into_iter().zip([retained.join("value"), approved.join("value")]).zip([true, false]).map(|((rules, path), allowed)| (rules, path, allowed)) {
        let mut command = Command::new("/bin/cat");
        command.arg(path).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        // SAFETY: the child installs an already prepared ruleset using owned descriptors.
        unsafe { command.pre_exec(move || prepared.install_landlock_here()); }
        let output = processes::Owned::adopt(command.spawn().unwrap()).output().unwrap();
        assert_eq!(output.status.success(), allowed, "{output:?}");
        if allowed { assert_eq!(output.stdout, b"original"); }
    }
}

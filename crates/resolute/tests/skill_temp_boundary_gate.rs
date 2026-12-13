mod common;

use common::{Fixture, processes};
use resolute::sandbox::manifest::Filesystem;
use resolute::skills::fence::{Call, Fence, Reach, Tightening, fenced_call_refusal};
use std::path::Path;
use std::process::{Command, Stdio};

fn isolated(value: Option<&str>) {
    let fixture = Fixture::new("skill-temp-boundary");
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "environment_child", "--ignored", "--nocapture"])
        .env("TEMP_CASE", value.unwrap_or("unset")).env("TEMP_ROOT", &fixture.root)
        .env("HOME", &fixture.root).env("RESOLUTE_HOME", fixture.home()).current_dir(fixture.project())
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    match value {
        None => { command.env_remove("TMPDIR"); }
        Some("custom") => { let dir = fixture.root.join("temporary"); std::fs::create_dir_all(&dir).unwrap(); command.env("TMPDIR", dir); }
        Some("home") => { command.env("TMPDIR", &fixture.root); }
        Some(value) => { command.env("TMPDIR", value); }
    }
    let output = processes::Owned::adopt(command.spawn().unwrap()).output().unwrap();
    eprint!("{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(), "{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
}

#[test]
fn an_empty_temporary_directory_does_not_grant_every_path() { isolated(Some("")); }
#[test]
fn an_unset_temporary_directory_uses_only_session_scratch() { isolated(None); }
#[test]
fn a_root_temporary_directory_does_not_grant_every_path() { isolated(Some("/")); }
#[test]
fn a_home_temporary_directory_does_not_grant_the_home() { isolated(Some("home")); }
#[test]
fn a_relative_temporary_directory_uses_only_session_scratch() { isolated(Some("relative")); }
#[test]
fn control_an_explicit_narrow_temporary_directory_is_allowed() { isolated(Some("custom")); }

#[test]
#[ignore = "invoked by the parent gate with an isolated environment"]
fn environment_child() {
    let root = std::path::PathBuf::from(std::env::var_os("TEMP_ROOT").unwrap());
    let case = std::env::var("TEMP_CASE").unwrap();
    let fences = [Fence { skill: "temporary".into(), reach: Reach::ThisTurn, tightening: Tightening { filesystem: Some(Filesystem { read: Vec::new(), write: Vec::new(), temp: true }), ..Default::default() } }];
    let allowed = |tool: &str, path: &Path| {
        let args = serde_json::json!({"path": path.to_str().unwrap(), "content": "sample"});
        fenced_call_refusal(&fences, &Call { tool, args: args.as_object().unwrap(), cwd: &root.join("project"), from_a_server: false, server_says_it_writes: false }).is_none()
    };
    let mut outside_allowed = false;
    for tool in ["Write", "Read"] {
        let system = allowed(tool, Path::new("/etc/unrelated-temp-control"));
        let outside = allowed(tool, &root.join("outside"));
        eprintln!("skill_temp: {case:?} {tool} system_allowed={system} outside_allowed={outside}");
        outside_allowed |= system || outside;
    }
    assert!(!outside_allowed, "temporary permission admits an unrelated path for {case:?}");
    let scratch = resolute::sandbox::netns::session_scratch().unwrap();
    assert!(scratch.is_absolute(), "session scratch is relative with TMPDIR={case:?}: {}", scratch.display());
    let narrow = if case == "custom" { root.join("temporary") } else { scratch.join("tmp") };
    for tool in ["Read", "Write"] {
        assert!(allowed(tool, &scratch.join("tmp/session-control")), "the session temporary control is refused for {case:?} {tool}");
        assert!(allowed(tool, &narrow.join("allowed")), "the narrow temporary control is refused for {case:?} {tool}");
        assert!(!allowed(tool, &root.join("outside")), "temporary permission admits a home path for {case:?} {tool}");
        assert!(!allowed(tool, &root.join("project/outside")), "temporary permission admits a project path for {case:?} {tool}");
        assert!(!allowed(tool, Path::new("/tmp/unrelated-temp-control")), "temporary permission admits unrelated global temp for {case:?} {tool}");
        assert!(!allowed(tool, Path::new("/etc/unrelated-temp-control")), "temporary permission admits a system path for {case:?} {tool}");
    }
    eprintln!("skill_temp: {case:?} narrow={} outside paths refused", narrow.display());
}

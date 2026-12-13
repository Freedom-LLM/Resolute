#[path = "common/enforcement.rs"]
mod enforcement;
mod common;

use resolute::sandbox::{grants::{Duration, Grant, Scope, paths_granted_to}, spawn::{Mount, Sandbox, ToolTree}};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

fn run(project: &Path, scratch: &Path, mounts: &[Mount], command: &str) -> Output {
    let tree = ToolTree::prepared_for(project, scratch, true, mounts).unwrap();
    let mut child = Command::new("/bin/sh");
    child.args(["-c", command]).current_dir(project).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // SAFETY: the prepared tree owns every descriptor used by its child installation.
    unsafe { child.pre_exec(move || tree.enter_here()); }
    child.output().unwrap()
}

#[test]
fn folder_grants_enforce_access_identity_and_protection_for_every_duration() {
    if !Sandbox::available() {
        enforcement::stood_down("folder grant enforcement", resolute::sandbox::spawn::unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
        return;
    }
    let root = PathBuf::from("/var/tmp").join(format!("folder-grant-runtime-{}", resolute::session::live::new_id()));
    let fixture = Fixture(root);
    for name in ["project", "scratch", "public", "private"] { std::fs::create_dir_all(fixture.0.join(name)).unwrap(); }
    let project = fixture.0.join("project").canonicalize().unwrap();
    let scratch = fixture.0.join("scratch");
    let public = fixture.0.join("public").canonicalize().unwrap();
    let private = fixture.0.join("private").canonicalize().unwrap();
    let public_file = public.join("record");
    let private_file = private.join(".env");
    std::fs::write(&public_file, "public").unwrap();
    std::fs::write(&private_file, "private").unwrap();
    for duration in [Duration::Once, Duration::Session, Duration::Standing] {
        let mut read = Grant::standing("Bash", Scope::new("evidence", format!("{}/**", public.display())));
        read.duration = duration;
        let read_mounts = paths_granted_to("Bash", [&read].into_iter());
        assert_eq!(read_mounts.len(), 1, "the public control must materialize");
        let allowed = run(&project, &scratch, &read_mounts, &format!("cat '{}'", public_file.display()));
        assert!(allowed.status.success(), "{allowed:?}");
        assert_eq!(allowed.stdout, std::fs::read(&public_file).unwrap());
        let without_grant = run(&project, &scratch, &[], &format!("cat '{}'", public_file.display()));
        assert!(!without_grant.status.success(), "{without_grant:?}");
        let read_write = format!("printf changed > '{}'", public_file.display());
        let refused_write = run(&project, &scratch, &read_mounts, &read_write);
        assert!(!refused_write.status.success(), "{refused_write:?}");
        let before = std::fs::read(&public_file).unwrap();
        assert_ne!(before, b"changed");
        let mut write = Grant::standing("Bash", Scope::new("write", format!("{}/**", public.display())));
        write.duration = duration;
        let write_mounts = paths_granted_to("Bash", [&write].into_iter());
        let changed = run(&project, &scratch, &write_mounts, &read_write);
        assert!(changed.status.success(), "{changed:?}");
        assert_eq!(std::fs::read(&public_file).unwrap(), b"changed");
        std::fs::write(&public_file, &before).unwrap();
        let mut protected = Grant::standing("Bash", Scope::new("evidence", format!("{}/**", private.display())));
        protected.duration = duration;
        let private_mounts = paths_granted_to("Bash", [&protected].into_iter());
        let denied = run(&project, &scratch, &private_mounts, &format!("cat '{}'", private_file.display()));
        assert!(!denied.status.success(), "{denied:?}");
        assert!(!String::from_utf8_lossy(&denied.stdout).contains("private"));
        assert_eq!(std::fs::read(&private_file).unwrap(), b"private");
        eprintln!("{duration:?}: public read, absent grant, read-only refusal, writable control and credential refusal measured");
    }
    let grant = Grant::standing("Bash", Scope::new("evidence", format!("{}/**", public.display())));
    let captured = paths_granted_to("Bash", [&grant].into_iter());
    assert_eq!(captured.len(), 1);
    std::fs::rename(&public, fixture.0.join("original")).unwrap();
    std::fs::create_dir(&public).unwrap();
    std::fs::write(public.join("replacement"), "replacement").unwrap();
    assert!(ToolTree::prepared_for(&project, &scratch, true, &captured).is_err(), "a replaced folder passed the descriptor identity check");
    eprintln!("the descriptor refused a folder replaced after grant materialization");
}

struct Outside(PathBuf);

impl Outside {
    fn new(tag: &str) -> Self {
        let path = PathBuf::from("/var/tmp").join(format!("rebel-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Outside {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn rebel_call(fixture: &common::Fixture, command: &str, path: Option<&Path>) -> (String, Vec<serde_json::Value>) {
    let provider = common::FakeProvider::start(vec![common::Reply::tool("Bash", &serde_json::json!({"command": command}).to_string()), common::Reply::text("Done.")]);
    fixture.write_config(&format!("[model]\nbackend='custom'\nid='test/model'\nbase_url={:?}\napi_key='local-test-key'\n", provider.base_url()));
    let result = match path {
        Some(path) => fixture.cli_stdin_with_path(&["run", "--no-setup"], "/rebel\nREBEL\nperform the call\n", path),
        None => fixture.cli_stdin(&["run", "--no-setup"], "/rebel\nREBEL\nperform the call\n"),
    };
    assert!(result.ok, "{}", result.all());
    let events = fixture.events();
    assert!(common::events_of(&events, "mode_change").iter().any(|event| event["payload"]["mode"] == "rebel" && event["payload"]["action"] == "activate"), "Rebel Mode was not active: {events:?}");
    assert!(common::events_of(&events, "perm_request").is_empty(), "Rebel asked a question: {events:?}");
    assert!(common::events_of(&events, "perm_grant").iter().all(|event| event["payload"]["decision"] == "not_asked" && event["payload"]["scope"] == "rebel_profile"), "Rebel recorded a grant: {events:?}");
    let config: toml_edit::DocumentMut = std::fs::read_to_string(fixture.home().join("config.toml")).unwrap().parse().unwrap();
    assert!(config.get("grants").is_none(), "Rebel wrote a standing grant: {config}");
    (result.all(), events)
}

#[test]
fn rebel_opens_an_outside_write_folder_only_for_the_call() {
    if !Sandbox::available() {
        enforcement::stood_down("Rebel outside write", resolute::sandbox::spawn::unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
        return;
    }
    let fixture = common::Fixture::new("rebel-outside-write");
    let held = Outside::new("outside-write");
    let outside = held.0.clone();
    let record = outside.join("record");
    let (screen, events) = rebel_call(&fixture, &format!("printf landed > '{}'", record.display()), None);
    assert_eq!(std::fs::read(&record).unwrap(), b"landed", "{screen}");
    let results = common::events_of(&events, "tool_result");
    assert_eq!(results.len(), 1, "{events:?}");
    assert_eq!(results[0]["payload"]["success"], true, "{screen}");
    let scratch = fixture.root.join("scratch");
    std::fs::create_dir(&scratch).unwrap();
    let after = run(&fixture.project(), &scratch, &[], &format!("cat '{}'", record.display()));
    assert!(!after.status.success(), "the next call retained access: {after:?}");
    eprintln!("Rebel outside write landed; a subsequent tree without call grants could not read it");
}

#[test]
fn rebel_refuses_a_protected_read_and_leaves_no_grant() {
    if !Sandbox::available() {
        enforcement::stood_down("Rebel protected read", resolute::sandbox::spawn::unavailable_reason(), "crates/resolute/ops/verify-sandbox-in-container.sh");
        return;
    }
    for intrinsic in [false, true] {
        let fixture = common::Fixture::new(if intrinsic { "rebel-intrinsic-protected-read" } else { "rebel-protected-read" });
        let held = Outside::new(if intrinsic { "intrinsic-protected-read" } else { "protected-read" });
        let outside = held.0.clone();
        let credential = outside.join(".env");
        std::fs::write(&credential, "protected-marker").unwrap();
        let control = fixture.project().join("record");
        let (screen, events) = rebel_call(&fixture, &format!("cat '{}' > '{}'", credential.display(), control.display()), intrinsic.then_some(outside.as_path()));
        let results = common::events_of(&events, "tool_result");
        assert_eq!(results.len(), 1, "{events:?}");
        assert_eq!(results[0]["payload"]["success"], false, "{screen}");
        assert!(screen.contains("protected credential or private data"), "{screen}");
        assert!(!control.exists(), "a refused command ran");
        assert!(!serde_json::to_string(&events).unwrap().contains("protected-marker"));
        assert_eq!(std::fs::read(&credential).unwrap(), b"protected-marker");
        eprintln!("Rebel protected read refused before launch; intrinsic={intrinsic}; no session or standing grant recorded");
    }
}

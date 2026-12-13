mod common;

use common::Fixture;
use std::path::Path;
use std::time::Duration;

fn fifo(at: &Path) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    let path = std::ffi::CString::new(at.to_string_lossy().as_bytes()).unwrap();
    // SAFETY: a valid C string and a literal mode; the call only creates a filesystem node and reports failure through its return value.
    let made = unsafe { libc::mkfifo(path.as_ptr(), 0o600) };
    assert_eq!(made, 0, "the control failed: no FIFO could be made at {}", at.display());
}

fn too_big(at: &Path) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::File::create(at).unwrap().set_len(64 * 1024 * 1024 + 1).unwrap();
}

fn within<T: Send + 'static>(what: &str, run: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, heard) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(run());
    });
    heard.recv_timeout(Duration::from_secs(10)).unwrap_or_else(|_| panic!("{what} waited on a file nobody writes to"))
}

#[test]
fn gate_an_agent_manifest_that_is_a_pipe_or_past_the_bound_is_refused_not_waited_on() {
    let fixture = Fixture::new("bound-agent-manifest");
    let pipe = fixture.root.join("pkg-pipe").join("resolute.toml");
    fifo(&pipe);
    let refused = fixture.cli(&["agent", "install", pipe.to_str().unwrap()]);
    assert!(!refused.ok, "a pipe was installed as a manifest: {}", refused.all());
    let big = fixture.root.join("pkg-big").join("resolute.toml");
    too_big(&big);
    let refused = fixture.cli(&["agent", "install", big.to_str().unwrap()]);
    assert!(!refused.ok && refused.all().contains("byte limit"), "a manifest past the bound was read whole: {}", refused.all());
}

#[test]
fn gate_a_team_manifest_that_is_a_pipe_or_past_the_bound_is_refused_not_waited_on() {
    let fixture = Fixture::new("bound-team-manifest");
    let pipe = fixture.root.join("team-pipe").join("team.toml");
    fifo(&pipe);
    let refused = fixture.cli(&["team", "install", pipe.to_str().unwrap()]);
    assert!(!refused.ok, "a pipe was installed as a team manifest: {}", refused.all());
    let big = fixture.root.join("team-big").join("team.toml");
    too_big(&big);
    let refused = fixture.cli(&["team", "install", big.to_str().unwrap()]);
    assert!(!refused.ok && refused.all().contains("byte limit"), "a team manifest past the bound was read whole: {}", refused.all());
}

#[test]
fn gate_a_skill_package_manifest_that_is_a_pipe_is_refused_not_waited_on() {
    let fixture = Fixture::new("bound-skill-manifest");
    let package = fixture.root.join("skill-pipe");
    fifo(&package.join("resolute.toml"));
    let refused = fixture.cli(&["skills", "test", package.to_str().unwrap()]);
    assert!(!refused.ok, "a pipe passed as a skill manifest: {}", refused.all());
}

#[test]
fn gate_a_project_toml_that_is_a_pipe_is_refused_not_waited_on() {
    let fixture = Fixture::new("bound-project-toml");
    let root = fixture.root.join("proj");
    fifo(&root.join(".resolute").join("project.toml"));
    let shown = fixture.cli(&["project", "show", root.to_str().unwrap()]);
    assert!(!shown.ok, "a pipe was read as a project file: {}", shown.all());
}

#[test]
fn gate_a_memory_index_and_a_topic_that_are_pipes_are_refused_not_waited_on() {
    let fixture = Fixture::new("bound-memory");
    let layout = resolute::storage::Layout::at(fixture.home());
    let project = fixture.project().to_string_lossy().into_owned();
    fifo(&resolute::memory::index_path(&layout, &project));
    let listed = fixture.cli(&["memory", "list"]);
    assert!(!listed.ok, "a pipe was read as the memory index: {}", listed.all());

    let other = Fixture::new("bound-memory-topic");
    let layout = resolute::storage::Layout::at(other.home());
    let project = other.project().to_string_lossy().into_owned();
    let index = resolute::memory::index_path(&layout, &project);
    std::fs::create_dir_all(index.parent().unwrap()).unwrap();
    std::fs::write(&index, "- [Pricing](pricing.md) - what it costs\n").unwrap();
    fifo(&index.parent().unwrap().join("pricing.md"));
    let shown = other.cli(&["memory", "show", "pricing"]);
    assert!(!shown.ok, "a pipe was read as a memory topic: {}", shown.all());
}

#[test]
fn gate_a_public_key_file_and_a_trust_record_that_are_pipes_are_refused_not_waited_on() {
    let fixture = Fixture::new("bound-keys");
    let key = fixture.root.join("keys-in").join("vendor.pub");
    fifo(&key);
    let root = fixture.home();
    let added = within("adding a key from a pipe", { let key = key.clone(); let root = root.clone(); move || resolute::skills::install::Keys::at(&root).add("vendor", &key) });
    assert!(added.is_err(), "a pipe was taken as a public key");
    let kept = resolute::skills::install::Keys::at(&root).dir().join("held.pub");
    fifo(&kept);
    let (stopped, _) = within("listing keys with a pipe among them", { let root = root.clone(); move || resolute::skills::install::Keys::at(&root).keys_and_what_stopped_the_read() });
    assert!(stopped.is_some(), "a pipe among the keys was listed as if it had been read");

    let skill = fixture.root.join("a-skill");
    fifo(&skill.join(resolute::skills::install::TRUST_FILE));
    let granted = within("reading a trust record that is a pipe", move || resolute::skills::install::granted_trust(&skill));
    assert!(granted.is_err(), "a pipe was read as a trust record: {granted:?}");
}

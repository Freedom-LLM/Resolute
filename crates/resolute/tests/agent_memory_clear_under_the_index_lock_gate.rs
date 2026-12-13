mod common;

use common::Fixture;

const AGENT: &str = "scout";

fn install(fixture: &Fixture, name: &str) -> common::Run {
    let dir = fixture.root.join(format!("pkg-{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\npersona = \"{name} validates every source.\"\n\n\
             [runtime]\nmodel = \"test/model\"\n\n[memory]\nscope = \"agent\"\n\n[schedule]\ntype = \"event-driven\"\n"
        ),
    )
    .unwrap();
    fixture.cli(&["agent", "install", dir.to_str().unwrap()])
}

fn partition(fixture: &Fixture) -> std::path::PathBuf {
    resolute::agents::Partitions::agent_dir(&resolute::storage::Layout::at(fixture.home()), AGENT)
}

fn with_memory(fixture: &Fixture) -> std::path::PathBuf {
    let dir = partition(fixture);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(resolute::memory::INDEX_FILE), "- [layout](layout.md) - how it is laid out\n").unwrap();
    std::fs::write(dir.join("layout.md"), "---\nname: layout\n---\nold entry\n").unwrap();
    dir
}

fn only_the_lock(fixture: &Fixture) -> std::path::PathBuf {
    let dir = partition(fixture);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(resolute::storage::lock::lock_name_of(resolute::memory::INDEX_FILE)), "").unwrap();
    dir
}

#[test]
fn gate_a_clear_waits_for_a_memory_write_in_progress_rather_than_clearing_under_it() {
    let fixture = Fixture::new("agent-memclear-held");
    assert!(install(&fixture, AGENT).ok, "the control failed: the install");
    let dir = with_memory(&fixture);
    let held = resolute::storage::lock::exclusive(&dir.join(resolute::memory::INDEX_FILE));
    assert!(held.was_taken(), "the control failed: the index lock was not taken");
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(1500));
        drop(held);
    });
    let started = std::time::Instant::now();
    let cleared = fixture.cli(&["agent", "memory", "clear", AGENT, "--yes"]);
    let waited = started.elapsed();
    releaser.join().unwrap();
    assert!(cleared.ok, "{}", cleared.all());
    assert!(waited >= std::time::Duration::from_millis(1000), "the clear ran while a memory write held the index ({waited:?}), so the write saves the old entries back after it");
    assert!(!dir.join("layout.md").exists() && !dir.join(resolute::memory::INDEX_FILE).exists(), "the clear did not clear after the write let go");
}

#[test]
fn gate_a_clear_keeps_the_lock_file_a_waiting_writer_holds() {
    let fixture = Fixture::new("agent-memclear-lockfile");
    assert!(install(&fixture, AGENT).ok, "the control failed: the install");
    let dir = with_memory(&fixture);
    let held = resolute::storage::lock::exclusive(&dir.join(resolute::memory::INDEX_FILE));
    drop(held);
    let lock = dir.join(resolute::storage::lock::lock_name_of(resolute::memory::INDEX_FILE));
    assert!(lock.exists(), "the control failed: taking the lock left no lock file");
    let cleared = fixture.cli(&["agent", "memory", "clear", AGENT, "--yes"]);
    assert!(cleared.ok, "{}", cleared.all());
    assert!(lock.exists(), "the clear deleted the lock file, so a writer waiting on it and a new one hold two different locks");
}

#[test]
fn gate_a_folder_holding_only_the_lock_is_not_memory_the_install_notice_reports() {
    let fixture = Fixture::new("agent-memclear-notice");
    only_the_lock(&fixture);
    let said = install(&fixture, AGENT).all();
    assert!(said.contains("Installed"), "the control failed: the install did not happen: {said}");
    assert!(!said.contains("Memory is already filed"), "the install said memory was filed under the name when only the lock file is there: {said}");
}

#[test]
fn gate_a_folder_holding_only_the_lock_is_none_written_in_status_and_nothing_to_clear() {
    let fixture = Fixture::new("agent-memclear-status");
    assert!(install(&fixture, AGENT).ok, "the control failed: the install");
    only_the_lock(&fixture);
    let status = fixture.cli(&["agent", "status", AGENT]).all();
    let line = status.lines().find(|line| line.starts_with("memory:")).unwrap_or_else(|| panic!("status has no memory line: {status}"));
    assert!(line.contains("none written"), "status reports memory where only the lock file is: {line}");
    let cleared = fixture.cli(&["agent", "memory", "clear", AGENT, "--yes"]);
    assert!(cleared.ok && cleared.all().contains("Nothing to clear"), "a clear with only the lock left did not say there was nothing: {}", cleared.all());
}

#[test]
fn gate_the_uninstall_of_an_agent_cleared_of_memory_does_not_say_it_preserved_any() {
    let fixture = Fixture::new("agent-memclear-uninstall");
    assert!(install(&fixture, AGENT).ok, "the control failed: the install");
    with_memory(&fixture);
    let cleared = fixture.cli(&["agent", "memory", "clear", AGENT, "--yes"]);
    assert!(cleared.ok, "{}", cleared.all());
    let removed = fixture.cli(&["agent", "uninstall", AGENT]);
    assert!(removed.ok, "{}", removed.all());
    assert!(!removed.all().contains("preserved"), "the uninstall said memory was preserved after it was cleared: {}", removed.all());
}

#[test]
fn gate_a_cut_short_uninstall_reports_only_memory_that_remains() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new("agent-memclear-removal-retry");
    assert!(install(&fixture, AGENT).ok, "the control failed: install");
    with_memory(&fixture);
    let cleared = fixture.cli(&["agent", "memory", "clear", AGENT, "--yes"]);
    assert!(cleared.ok, "{}", cleared.all());
    let intent = fixture.home().join(".agent-uninstall-scout.json");
    std::fs::write(&intent, r#"{"agent":"scout","remove_folder":false,"folder_tail":null}"#).unwrap();
    std::fs::set_permissions(&intent, std::fs::Permissions::from_mode(0o600)).unwrap();
    let removed = fixture.cli(&["agent", "uninstall", AGENT]);
    assert!(removed.ok, "{}", removed.all());
    assert!(!removed.all().contains("memory is preserved"), "retry claimed cleared memory: {}", removed.all());
    assert!(removed.stdout.contains("Removed `scout`"), "retry omitted the normal completion: {}", removed.all());
    assert!(removed.stdout.contains("device keys") && removed.stdout.contains("open tasks"), "retry omitted its counts: {}", removed.all());
    assert!(!intent.exists());
}

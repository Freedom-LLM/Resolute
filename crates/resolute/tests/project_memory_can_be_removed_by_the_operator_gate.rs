mod common;

use common::Fixture;

fn with_topics(fixture: &Fixture) -> std::path::PathBuf {
    fixture.write_config("[dashboard]\nenabled = false\n");
    let project = std::fs::canonicalize(fixture.project()).unwrap();
    let layout = resolute::storage::Layout::at(fixture.home());
    fixture.made_a_project(&fixture.project());
    let dir = resolute::memory::project_dir(&layout, &project.display().to_string());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(resolute::memory::INDEX_FILE),
        "- [stale](stale.md): a fact that went wrong\n- [layout](layout.md): where things are\n",
    )
    .unwrap();
    std::fs::write(dir.join("stale.md"), "---\nname: stale\n---\nTHE-WRONG-FACT\n").unwrap();
    std::fs::write(dir.join("layout.md"), "---\nname: layout\n---\nsrc holds the code\n").unwrap();
    dir
}

#[test]
fn gate_the_operator_removes_one_wrong_topic_from_project_memory() {
    let fixture = Fixture::new("memory-remove");
    let dir = with_topics(&fixture);
    let removed = fixture.cli(&["memory", "remove", "stale"]);
    let index = common::reads::absent_or_read(&dir.join(resolute::memory::INDEX_FILE));
    println!("{}", removed.all());
    assert!(removed.ok, "{}", removed.all());
    assert!(!dir.join("stale.md").exists(), "the topic file is still there: {}", removed.all());
    assert!(!index.contains("stale"), "the index still loads the removed topic: {index}");
    assert!(index.contains("layout"), "another topic went with it: {index}");
}

#[test]
fn gate_the_operator_clears_project_memory_after_saying_yes_and_not_otherwise() {
    let fixture = Fixture::new("memory-clear");
    let dir = with_topics(&fixture);
    let declined = fixture.cli_stdin(&["memory", "clear"], "n\n");
    assert!(dir.join("layout.md").exists(), "a declined clear deleted memory: {}", declined.all());
    let cleared = fixture.cli_stdin(&["memory", "clear"], "y\n");
    println!("{}\n{}", declined.all(), cleared.all());
    assert!(cleared.ok, "{}", cleared.all());
    let left: Vec<String> = common::reads::absent_or_list(&dir).iter().map(|entry| entry.file_name().to_string_lossy().into_owned()).filter(|name| name != &resolute::storage::lock::lock_name_of(resolute::memory::INDEX_FILE)).collect();
    assert!(left.is_empty(), "project memory is still on disk after a clear: {left:?} {}", cleared.all());
    assert!(cleared.all().contains("2"), "the clear does not say how many topics went: {}", cleared.all());
}

#[test]
fn gate_a_clear_counts_every_topic_it_deletes_including_one_the_index_does_not_list() {
    let fixture = Fixture::new("memory-clear-unlisted");
    let dir = with_topics(&fixture);
    std::fs::write(dir.join("unlisted.md"), "---\nname: unlisted\n---\nwritten by hand\n").unwrap();
    let cleared = fixture.cli_stdin(&["memory", "clear"], "y\n");
    let said = cleared.all();
    assert!(cleared.ok && !dir.join("unlisted.md").exists() && !dir.join(resolute::memory::INDEX_FILE).exists(), "the control failed: the clear did not clear: {said}");
    assert!(
        said.contains("all 3 memory topic(s)") && said.contains("Cleared 3"),
        "a clear that deletes three topic files said a different number: {said}"
    );
}

#[test]
fn gate_a_clear_waits_for_a_memory_write_in_progress_rather_than_clearing_under_it() {
    let fixture = Fixture::new("memory-clear-held");
    let dir = with_topics(&fixture);
    let held = resolute::storage::lock::exclusive(&dir.join(resolute::memory::INDEX_FILE));
    assert!(held.was_taken(), "the control failed: the index lock was not taken");
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(1500));
        drop(held);
    });
    let started = std::time::Instant::now();
    let cleared = fixture.cli(&["memory", "clear", "--yes"]);
    let waited = started.elapsed();
    releaser.join().unwrap();
    assert!(cleared.ok, "{}", cleared.all());
    assert!(waited >= std::time::Duration::from_millis(1000), "the clear ran while a memory write held the index ({waited:?}), so the write saves the old entries back after it");
    assert!(!dir.join("layout.md").exists(), "the clear did not clear after the write let go");
}

#[test]
fn gate_a_memory_every_session_shares_is_listed_shown_and_removed_from_a_project_folder() {
    let fixture = Fixture::new("memory-shared");
    let project_dir = with_topics(&fixture);
    let shared = resolute::memory::shared_dir(&resolute::storage::Layout::at(fixture.home()));
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join(resolute::memory::INDEX_FILE), "- [habit](habit.md): how reports are written\n").unwrap();
    std::fs::write(shared.join("habit.md"), "---\nname: habit\n---\nSHARED-FACT\n").unwrap();

    let listed = fixture.cli(&["memory", "list"]);
    assert!(listed.ok && listed.stdout.contains("habit") && listed.stdout.contains("--shared"), "the memory every session loads is not listed from a project folder: {}", listed.all());
    assert!(listed.stdout.contains("layout"), "the control failed: the project's own topics are not listed: {}", listed.all());

    let missed = fixture.cli(&["memory", "remove", "habit"]);
    assert!(!missed.ok, "the control failed: a shared topic was removed from the project shelf: {}", missed.all());
    assert!(missed.all().contains("resolute memory remove --shared habit"), "a remove that misses in the project does not name the shared shelf it is on: {}", missed.all());
    assert!(shared.join("habit.md").exists());

    let as_json = fixture.cli(&["memory", "list", "--json", "--shared"]);
    let read: serde_json::Value = serde_json::from_str(as_json.stdout.trim()).unwrap_or_else(|why| panic!("`memory list --json --shared` printed no JSON ({why}): {}", as_json.all()));
    assert_eq!(read["shelf"], "shared", "the shared shelf's JSON listing names no shelf: {read}");
    assert!(read.get("project").is_none(), "the shared shelf's JSON listing is labeled with the project: {read}");
    assert!(read["topics"].as_array().is_some_and(|topics| topics.iter().any(|topic| topic["topic"] == "habit")), "{read}");

    let shown = fixture.cli(&["memory", "show", "--shared", "habit"]);
    assert!(shown.ok && shown.stdout.contains("SHARED-FACT"), "{}", shown.all());

    let removed = fixture.cli(&["memory", "remove", "--shared", "habit"]);
    let index = common::reads::absent_or_read(&shared.join(resolute::memory::INDEX_FILE));
    assert!(removed.ok, "{}", removed.all());
    assert!(!shared.join("habit.md").exists() && !index.contains("habit"), "the shared topic is still loaded: {index}");
    assert!(project_dir.join("layout.md").exists(), "removing a shared topic touched the project's memory");
}

#[test]
fn project_identity_memory_a_project_clear_in_an_unregistered_folder_preserves_shared_memory() {
    let fixture = Fixture::new("unregistered-memory-clear");
    fixture.write_config("[dashboard]\nenabled = false\n");
    let folder=fixture.project().with_file_name("unregistered");
    std::fs::create_dir(&folder).unwrap();
    assert!(resolute::projects::identity::id_of(&fixture.home(),&folder).unwrap().is_none());
    let cli=|args:&[&str]| {
        let held=common::processes::Owned::adopt(std::process::Command::new(common::BIN).args(args).current_dir(&folder).env("RESOLUTE_HOME",fixture.home()).env("NO_COLOR","1").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap());
        let out=held.output().unwrap();
        common::Run { stdout:String::from_utf8_lossy(&out.stdout).into_owned(),stderr:String::from_utf8_lossy(&out.stderr).into_owned(),ok:out.status.success(),code:out.status.code() }
    };
    let shared = resolute::memory::shared_dir(&resolute::storage::Layout::at(fixture.home()));
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join(resolute::memory::INDEX_FILE), "- [kept](kept.md): shared memory\n").unwrap();
    std::fs::write(shared.join("kept.md"), "shared memory control").unwrap();
    let control = cli(&["memory", "show", "--shared", "kept"]);
    assert!(control.ok && control.stdout.contains("shared memory control"), "{}", control.all());
    let cleared = cli(&["memory", "clear", "--yes"]);
    assert!(!cleared.ok && cleared.all().contains("operator"), "{}", cleared.all());
    assert_eq!(std::fs::read_to_string(shared.join("kept.md")).unwrap(), "shared memory control");
    assert!(std::fs::read_to_string(shared.join(resolute::memory::INDEX_FILE)).unwrap().contains("kept"));
}

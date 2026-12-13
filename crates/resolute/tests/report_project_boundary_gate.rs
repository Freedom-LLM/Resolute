mod common;
use serde_json::json;

const MANIFEST: &str = "[project]\nname = 'ledger'\nsummary = 'A ledger'\n[[metric]]\nname = 'entries'\nreporter = 'worker'\ntype = 'number'\nsummary = 'Recorded entries'\n";

fn manifest_link(parent: bool) {
    let fixture = common::Fixture::new(if parent { "report-parent-link" } else { "report-leaf-link" });
    let root = fixture.project();
    let directory = root.join(".resolute");
    let outside = fixture.root.join("outside");
    std::fs::create_dir(&directory).unwrap();
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(directory.join("project.toml"), MANIFEST).unwrap();
    let args = json!({"metric":"entries","value":1}).as_object().unwrap().clone();
    let control = resolute::tools::report::run(&root, None, Some("worker"), "local", 1, &args).unwrap_err();
    assert!(control.contains("defines project `ledger`"), "regular manifest control failed: {control}");
    std::fs::write(outside.join("project.toml"), MANIFEST.replace("ledger", "private-manifest-sentinel")).unwrap();
    std::fs::remove_file(directory.join("project.toml")).unwrap();
    if parent {
        std::fs::remove_dir(&directory).unwrap();
        std::os::unix::fs::symlink(&outside, &directory).unwrap();
    } else {
        std::os::unix::fs::symlink(outside.join("project.toml"), directory.join("project.toml")).unwrap();
    }
    let fault = resolute::tools::report::run(&root, None, Some("worker"), "local", 1, &args).unwrap_err();
    assert!(fault.to_lowercase().contains("link") && !fault.contains("private-manifest-sentinel"), "Report loaded the linked manifest: {fault}");
    assert!(resolute::tools::report::load_project(&root).is_none(), "project loader followed a manifest link");
}

#[test]
fn report_refuses_a_linked_manifest_leaf() { manifest_link(false); }

#[test]
fn report_refuses_a_linked_manifest_directory() { manifest_link(true); }

#[test]
fn scoreboard_repair_refuses_a_linked_lock_without_creating_its_target() {
    let fixture = common::Fixture::new("scoreboard-repair-lock");
    let root = fixture.project();
    let directory = root.join(".resolute");
    std::fs::create_dir(&directory).unwrap();
    std::fs::write(directory.join("project.toml"), MANIFEST).unwrap();
    let history = directory.join(resolute::reporting::history::HISTORY_FILE);
    std::fs::write(&history, "not a metric\n").unwrap();
    let lock = resolute::storage::lock::lock_file_of(&history).unwrap();
    let outside = fixture.root.join("outside-lock");
    std::os::unix::fs::symlink(&outside, &lock).unwrap();
    let refused = fixture.cli(&["scoreboard", "--json"]);
    assert!(!outside.exists(), "repair created the outside lock target: {}", refused.all());
    assert!(refused.all().to_lowercase().contains("link"), "repair did not name its link refusal: {}", refused.all());
    assert_eq!(std::fs::read_to_string(&history).unwrap(), "not a metric\n");
    std::fs::remove_file(lock).unwrap();
    let control = fixture.cli(&["scoreboard", "--json"]);
    assert!(control.ok, "regular repair failed: {}", control.all());
    assert!(std::fs::read_to_string(history).unwrap().is_empty(), "normal repair did not rebuild history");
}

fn cli_manifest_link(parent: bool) {
    let fixture = common::Fixture::new(if parent { "cli-manifest-parent" } else { "cli-manifest-leaf" });
    let root = fixture.project();
    let directory = root.join(".resolute");
    let outside = fixture.root.join("outside");
    std::fs::create_dir(&directory).unwrap();
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(directory.join("project.toml"), MANIFEST).unwrap();
    let control = fixture.cli(&["scoreboard", "--json"]);
    assert!(control.ok && control.stdout.contains("ledger"), "regular CLI manifest failed: {}", control.all());
    std::fs::write(outside.join("project.toml"), MANIFEST.replace("ledger", "private-manifest-sentinel")).unwrap();
    std::fs::remove_file(directory.join("project.toml")).unwrap();
    if parent {
        std::fs::remove_dir(&directory).unwrap();
        std::os::unix::fs::symlink(&outside, &directory).unwrap();
    } else {
        std::os::unix::fs::symlink(outside.join("project.toml"), directory.join("project.toml")).unwrap();
    }
    let answer = fixture.cli(&["scoreboard", "--json"]);
    assert!(!answer.ok && answer.all().to_lowercase().contains("link") && !answer.all().contains("private-manifest-sentinel"), "CLI followed the manifest link: {}", answer.all());
}

#[test]
fn cli_scoreboard_refuses_a_linked_manifest_leaf() { cli_manifest_link(false); }

#[test]
fn cli_scoreboard_refuses_a_linked_manifest_directory() { cli_manifest_link(true); }

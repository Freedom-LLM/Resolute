mod common;

use common::Fixture;

fn inside_a_project(tag: &str) -> (Fixture, std::path::PathBuf, std::path::PathBuf) {
    let fixture = Fixture::new(tag);
    let root = std::fs::canonicalize(fixture.project()).unwrap();
    std::fs::create_dir_all(root.join(".resolute")).unwrap();
    fixture.made_a_project(&root);
    let below = root.join("src").join("deep");
    std::fs::create_dir_all(&below).unwrap();
    (fixture, root, below)
}

fn cli_in(fixture: &Fixture, dir: &std::path::Path, args: &[&str]) -> common::Run {
    let out = common::processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(args)
            .current_dir(dir)
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the command starts"),
    )
    .output()
    .expect("the command runs");
    common::Run {
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        ok: out.status.success(),
        code: out.status.code(),
    }
}

#[test]
fn memory_from_a_subdirectory_reads_the_project_it_is_inside() {
    let (fixture, root, below) = inside_a_project("memory-below-the-root");
    let layout = resolute::storage::Layout::at(fixture.home());
    let project = root.to_string_lossy().into_owned();
    let index = resolute::memory::index_path(&layout, &project);
    std::fs::create_dir_all(index.parent().unwrap()).unwrap();
    let mut topics = resolute::memory::Index::new();
    topics.upsert("build", "how the project builds");
    std::fs::write(&index, topics.render()).unwrap();
    std::fs::write(resolute::memory::topic_path(&layout, &project, "build").unwrap(), "cargo build\n").unwrap();

    let listed = cli_in(&fixture, &below, &["memory", "list"]);
    assert!(listed.ok && listed.stdout.contains("build"), "the project's memory was not listed from a directory inside it: {}", listed.all());
    let shown = cli_in(&fixture, &below, &["memory", "show", "build"]);
    assert!(shown.ok && shown.stdout.contains("cargo build"), "the project's topic was not shown from a directory inside it: {}", shown.all());
}

#[test]
fn config_check_does_not_call_a_project_value_a_default() {
    let (fixture, root, below) = inside_a_project("config-check-project-layer");
    let project_config = root.join(".resolute").join("config.toml");
    std::fs::write(&project_config, "max_turns = 3\n").unwrap();

    let read = cli_in(&fixture, &below, &["config", "get", "max_turns"]);
    assert!(read.stdout.contains('3'), "the control failed: the project layer is not in force here: {}", read.all());
    let checked = cli_in(&fixture, &below, &["config", "check"]);
    assert!(checked.ok, "{}", checked.all());
    assert!(!checked.all().contains("every setting is at its built-in default"), "a project value was called a default: {}", checked.all());
    assert!(checked.all().contains(&project_config.display().to_string()), "the check did not name the file a value comes from: {}", checked.all());
}

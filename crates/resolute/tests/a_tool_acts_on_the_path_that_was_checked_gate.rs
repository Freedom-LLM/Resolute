mod common;

use common::{FakeProvider, Fixture, Reply};

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

#[test]
fn a_write_to_a_home_relative_path_lands_where_it_was_checked() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", &serde_json::json!({"path": "~/project/notes.md", "content": "kept where it was approved"}).to_string()),
        Reply::text("Written."),
    ]);
    let fixture = Fixture::new("home-relative-write");
    fixture.write_config(&format!("{}\n[[grants]]\ntool = \"Write\"\nscope = \"write:**\"\n", model_config(&provider)));
    let root = fixture.root.display().to_string();
    let _daemon = fixture.start_daemon_with(&[("HOME", root.as_str())]);
    let run = fixture.cli_stdin(&["run", "write the notes"], "");
    assert!(provider.requests().len() >= 2, "the control failed: the Write was never answered:\n{}", run.all());
    let checked = fixture.project().join("notes.md");
    let typed = fixture.project().join("~");
    assert!(!typed.exists(), "the Write was approved for {} and made {} instead, a folder named `~` inside the project:\n{}", checked.display(), typed.display(), run.all());
    assert_eq!(common::reads::absent_or_read(&checked), "kept where it was approved", "the Write did not land at the path that was checked:\n{}", run.all());
}

#[test]
fn a_listing_of_a_home_relative_path_does_not_walk_a_tilde_link_out_of_the_project() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Glob", &serde_json::json!({"path": "~/project", "pattern": "**/*"}).to_string()),
        Reply::text("Listed."),
    ]);
    let fixture = Fixture::new("home-relative-glob");
    fixture.write_config(&model_config(&provider));
    let outside = fixture.root.join("elsewhere");
    std::fs::create_dir_all(outside.join("project")).unwrap();
    std::fs::write(outside.join("project").join("unapproved-marker.txt"), "outside").unwrap();
    std::fs::write(fixture.project().join("approved-marker.txt"), "inside").unwrap();
    std::os::unix::fs::symlink(&outside, fixture.project().join("~")).unwrap();
    let root = fixture.root.display().to_string();
    let _daemon = fixture.start_daemon_with(&[("HOME", root.as_str())]);
    let run = fixture.cli_stdin(&["run", "list the project"], "");
    let requests = provider.requests();
    assert!(requests.len() >= 2, "the control failed: the Glob was never answered:\n{}", run.all());
    let seen = requests[1].to_string();
    assert!(seen.contains("approved-marker"), "the control failed: the listing of the project did not reach the model: {seen}");
    assert!(!seen.contains("unapproved-marker"), "a Glob approved for the project listed a folder outside it through a link named `~`: {seen}");
}

#[test]
fn a_diff_of_home_relative_paths_compares_the_files_that_were_checked() {
    let provider = FakeProvider::start(vec![
        Reply::tool("Diff", &serde_json::json!({"source": "~/project/before.txt", "target": "~/project/after.txt"}).to_string()),
        Reply::text("Compared."),
    ]);
    let fixture = Fixture::new("home-relative-diff");
    fixture.write_config(&model_config(&provider));
    std::fs::write(fixture.project().join("before.txt"), "the first line\nan old middle line\n").unwrap();
    std::fs::write(fixture.project().join("after.txt"), "the first line\na changed middle line\n").unwrap();
    let root = fixture.root.display().to_string();
    let _daemon = fixture.start_daemon_with(&[("HOME", root.as_str())]);
    let run = fixture.cli_stdin(&["run", "compare the two files"], "");
    let requests = provider.requests();
    assert!(requests.len() >= 2, "the control failed: the Diff was never answered:\n{}", run.all());
    let seen = requests[1].to_string();
    assert!(seen.contains("changed middle line"), "a Diff approved for two files in the project did not compare them: {seen}");
}

use serde_json::json;

struct Laid {
    base: std::path::PathBuf,
    project: std::path::PathBuf,
}

impl Drop for Laid {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn a_project_with_links(tag: &str) -> Laid {
    let base = resolute::storage::scratch::root().join(format!("resolute-links-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let project = base.join("project");
    let elsewhere = base.join("elsewhere");
    std::fs::create_dir_all(project.join("inside")).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("kept.txt"), "MARKER-FROM-ELSEWHERE\n").unwrap();
    std::fs::write(project.join("inside").join("own.txt"), "MARKER-FROM-INSIDE\n").unwrap();
    std::os::unix::fs::symlink(&elsewhere, project.join("out_dir")).unwrap();
    std::os::unix::fs::symlink(elsewhere.join("kept.txt"), project.join("out_file.txt")).unwrap();
    std::os::unix::fs::symlink(project.join("inside"), project.join("in_dir")).unwrap();
    Laid { base, project }
}

fn run(tool: &str, args: serde_json::Value, laid: &Laid) -> serde_json::Value {
    let done = ordinary_call::run(tool, &args, &laid.project);
    assert!(done.success, "{tool} failed: {:?} {}", done.error, serde_json::Value::Object(done.result.clone()));
    serde_json::Value::Object(done.result)
}

#[test]
fn grep_does_not_read_through_a_link_out_of_the_project() {
    let laid = a_project_with_links("grep");
    let found = run("Grep", json!({"pattern": "MARKER", "path": "."}), &laid);
    let text = found.to_string();
    assert!(!text.contains("MARKER-FROM-ELSEWHERE"), "Grep read a file outside the project through a link: {found:#}");
    assert!(text.contains("out_dir") && text.contains("out_file.txt"), "Grep did not say which links it left alone: {found:#}");
    assert_eq!(found["links_to_directories_already_walked"], json!(["in_dir"]), "control: Grep did not name the link inside the project to a directory it had already searched: {found:#}");
    assert!(text.contains("inside/own.txt"), "control: Grep missed the project's own file: {found:#}");
}

#[test]
fn glob_does_not_list_through_a_link_out_of_the_project() {
    let laid = a_project_with_links("glob");
    let found = run("Glob", json!({"pattern": "**/*.txt"}), &laid);
    let files: Vec<String> = found["files"]
        .as_array()
        .map(|list| list.iter().filter_map(|f| f.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    assert!(!files.iter().any(|f| f.contains("kept.txt") || f == "out_file.txt"), "Glob listed files outside the project: {files:?}");
    assert!(files.iter().any(|f| f == "inside/own.txt"), "control: Glob missed the project's own file: {found:#}");
    assert_eq!(found["links_to_directories_already_walked"], json!(["in_dir"]), "control: Glob did not name the link inside the project to a directory it had already listed: {found:#}");
}

#[test]
fn tree_does_not_list_through_a_link_out_of_the_project() {
    let laid = a_project_with_links("tree");
    let found = run("Tree", json!({"path": "."}), &laid);
    let drawn = found["tree"].as_str().unwrap_or_default();
    assert!(!drawn.contains("kept.txt"), "Tree listed a file outside the project through a link:\n{drawn}");
    assert!(drawn.contains("out_dir [a link outside the project, not followed]"), "Tree did not say it left the link alone:\n{drawn}");
    assert!(drawn.contains("own.txt"), "control: Tree missed the project's own file:\n{drawn}");
}

#[test]
fn diff_does_not_compare_through_a_link_out_of_the_project() {
    let laid = a_project_with_links("diff");
    std::fs::create_dir_all(laid.project.join("other")).unwrap();
    std::fs::write(laid.project.join("other").join("own.txt"), "MARKER-FROM-INSIDE\n").unwrap();
    let found = run("Diff", json!({"source": "inside/", "target": "./"}), &laid);
    let text = found.to_string();
    assert!(!text.contains("kept.txt"), "Diff compared a file outside the project through a link: {found:#}");
    assert!(text.contains("not_followed"), "Diff did not say it left the link alone: {found:#}");
    assert!(text.contains("other/own.txt"), "control: Diff missed the project's own files: {found:#}");
}

#[path = "common/ordinary_call.rs"]
mod ordinary_call;

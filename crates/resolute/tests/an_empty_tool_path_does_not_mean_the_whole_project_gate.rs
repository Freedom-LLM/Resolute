use resolute::tools::call::{CallError, inspect};
use serde_json::json;

#[test]
fn an_empty_path_is_refused_instead_of_resolving_to_the_project_root() {
    let project = resolute::storage::scratch::root().join(format!(
        "resolute-empty-tool-path-{}-{}",
        std::process::id(),
        resolute::session::live::new_id()
    ));
    std::fs::create_dir_all(&project).expect("create project");

    for (tool, args) in [
        ("Write", json!({"path": "", "content": "changed"})),
        ("Patch", json!({"path": "", "patch": "@@ -1 +1 @@\n-old\n+new"})),
        ("Notebook", json!({"path": "", "action": "edit", "cell_index": 0, "content": "changed"})),
        ("Convert", json!({"source": "input.md", "target_format": "txt", "target_path": ""})),
        ("Grep", json!({"pattern": "needle", "path": ""})),
    ] {
        let error = inspect(tool, &args, &project, None)
            .expect_err("an empty path selected the whole project");
        assert!(matches!(error, CallError::Path { .. }), "{tool}: {error}");
        assert!(error.to_string().contains("path is empty"), "{tool}: {error}");
    }

    std::fs::remove_dir_all(project).expect("remove project");
}

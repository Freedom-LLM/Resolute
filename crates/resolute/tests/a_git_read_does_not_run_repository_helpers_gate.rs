use serde_json::json;
#[test]
fn repository_diff_helpers_are_not_executed_by_a_native_read() {
    let root = resolute::storage::scratch::root().join(format!("git-helper-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git").args(args).current_dir(&root).output().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    };
    git(&["init", "-q"]);
    std::fs::write(root.join("source"), "before").unwrap();
    git(&["add", "source"]);
    std::fs::write(root.join("source"), "after").unwrap();
    std::fs::write(root.join("helper"), "#!/bin/sh\nprintf ran > helper-ran\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(root.join("helper"), std::fs::Permissions::from_mode(0o755)).unwrap();
    git(&["config", "diff.external", "./helper"]);
    for args in [vec![], vec!["--ext-diff"], vec!["--textconv"], vec!["--show-signature"]] {
        let output = resolute::tools::inspect::git(json!({"command":"diff","args":args}).as_object().unwrap(), &root, resolute::sandbox::run::Posture::default(), &resolute::security::egress::Allowlist::default());
        assert!(!root.join("helper-ran").exists(), "{args:?}: {output:?}");
        if args.is_empty() { assert!(output.unwrap()["output"].as_str().unwrap().contains("after")); }
        else { let error = output.unwrap_err().to_string(); assert!(error.contains("whether Bash asks the operator depends on this session's permissions"), "{args:?}: {error}"); }
    }
    git(&["diff"]);
    let control = root.join("helper-ran").exists();
    std::fs::remove_dir_all(root).unwrap();
    assert!(control, "a plain git diff never ran the planted helper, so its absence above measures nothing");
}

fn a_filter_planted(included: bool) {
    let root = resolute::storage::scratch::root().join(format!("git-filter-{included}-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git").args(args).current_dir(&root).output().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    };
    git(&["init", "-q"]);
    std::fs::write(root.join(".gitattributes"), "*.txt filter=planted.driver\n").unwrap();
    std::fs::write(root.join("source.txt"), "before\n").unwrap();
    git(&["add", ".gitattributes", "source.txt"]);
    std::fs::write(root.join("filter"), "#!/bin/sh\nprintf ran >> \"$(dirname \"$0\")/filter-ran\"\ncat\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(root.join("filter"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let filter = root.join("filter").display().to_string();
    if included {
        let elsewhere = root.join("elsewhere.cfg");
        std::fs::write(&elsewhere, format!("[filter \"planted.driver\"]\n\tclean = {filter}\n")).unwrap();
        git(&["config", "include.path", &elsewhere.display().to_string()]);
    } else {
        git(&["config", "filter.planted.driver.clean", &filter]);
    }
    let touch = || {
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(root.join("source.txt"), "after!\n").unwrap();
    };
    for command in ["status", "diff"] {
        touch();
        let output = resolute::tools::inspect::git(json!({"command":command}).as_object().unwrap(), &root, resolute::sandbox::run::Posture::default(), &resolute::security::egress::Allowlist::default());
        assert!(!root.join("filter-ran").exists(), "`git {command}` ran the repository's clean filter (included: {included}): {output:?}");
        let said = output.unwrap()["output"].as_str().unwrap().to_string();
        assert!(said.contains("source.txt"), "`git {command}` did not report the changed file: {said}");
    }
    touch();
    git(&["status", "--short"]);
    let control = root.join("filter-ran").exists();
    std::fs::remove_dir_all(&root).unwrap();
    assert!(control, "a plain git status never ran the planted filter (included: {included}), so its absence above measures nothing");
}

#[test]
fn a_repository_filter_is_not_run_by_a_native_status_or_diff() {
    a_filter_planted(false);
}

#[test]
fn a_filter_from_a_file_the_repository_includes_is_not_run_either() {
    a_filter_planted(true);
}

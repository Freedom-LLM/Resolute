mod common;

use common::Fixture;
use std::path::Path;
use resolute::sandbox::spawn::Access;
use resolute::tools::call::{CallError, inspect};
use serde_json::json;

#[test]
fn linked_operator_paths_remain_protected() {
    let Some(case) = std::env::var_os("RESOLUTE_GATE_PATH_CASE") else {
        let mut refused = Vec::new();
        for case in ["home", "config", "relative-home", "relative-config", "git-parent", "git-link", "common-parent", "common-link", "namespace-parent", "namespace-link"] {
            let fixture = Fixture::new(case);
            let project = fixture.project();
            let home = project.join("operator-settings");
            std::fs::create_dir_all(&home).unwrap();
            std::fs::write(home.join("config.toml"), "secrets_file = \"keys.toml\"\n").unwrap();
            std::fs::write(home.join("keys.toml"), "held\n").unwrap();
            let alias = project.join("settings-link");
            std::os::unix::fs::symlink(&home, &alias).unwrap();
            let config_alias = project.join("config-link.toml");
            std::os::unix::fs::symlink(home.join("config.toml"), &config_alias).unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "linked_operator_paths_remain_protected", "--nocapture"])
                .env("RESOLUTE_GATE_PATH_CASE", case)
                .env("RESOLUTE_GATE_PROJECT", &project)
                .current_dir(&project)
                .env("RESOLUTE_HOME", if case == "relative-home" { Path::new("settings-link") } else { &alias })
                .env("RESOLUTE_CONFIG", match case { "config" => config_alias, "relative-config" => "config-link.toml".into(), "relative-home" => "settings-link/config.toml".into(), _ => alias.join("config.toml") })
                .env("HOME", fixture.home())
                .stdin(std::process::Stdio::null()).output().unwrap();
            eprintln!("{case}: {}", if output.status.success() { "protected destination refused; ordinary control accepted" } else { "protected destination accepted" });
            if !output.status.success() { refused.push(format!("{case}: {}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))); }
        }
        assert!(refused.is_empty(), "{}", refused.join("\n"));
        return;
    };
    let project = std::path::PathBuf::from(std::env::var_os("RESOLUTE_GATE_PROJECT").unwrap());
    let home = project.join("operator-settings").canonicalize().unwrap();
    let case = case.to_str().unwrap();
    if matches!(case, "home" | "config" | "relative-home" | "relative-config") {
        for path in [home.join("config.toml"), home.join("keys.toml")] {
            for (tool, args) in [
                ("Write", json!({"path":path, "content":"changed"})),
                ("Edit", json!({"path":path, "old_string":"held", "new_string":"changed"})),
            ] {
                assert!(matches!(inspect(tool, &args, &project, None), Err(CallError::OperatorsConfig { .. })), "{tool}: {} was not recognized as operator configuration", path.display());
            }
        }
        assert!(inspect("Write", &json!({"path":"ordinary.txt", "content":"ordinary"}), &project, None).is_ok());
        return;
    }
    if case.starts_with("namespace-") {
        let mut sandbox = resolute::sandbox::spawn::Sandbox::for_project(&project);
        sandbox.extra = vec![resolute::sandbox::spawn::Mount { approved_roots: Vec::new(),
            source: if case == "namespace-parent" { project.join("repo/../operator-settings") } else { project.join("settings-link") },
            access: Access::ReadWrite,
        }];
        std::fs::create_dir_all(project.join("repo")).unwrap();
        match sandbox.command("/bin/true", &[]) {
            Ok((_, root)) => {
                resolute::sandbox::spawn::cleanup(&root);
                panic!("a namespace plan granted write access to the operator home");
            }
            Err(error) => assert!(
                error.to_string().contains("Resolute's home") || error.to_string().contains("contains a parent component"),
                "the wrong refusal: {error}"
            ),
        }
        let ordinary = project.join("ordinary-directory");
        std::fs::create_dir(&ordinary).unwrap();
        let named = project.join("ordinary-link");
        std::os::unix::fs::symlink(&ordinary, &named).unwrap();
        sandbox.extra = vec![resolute::sandbox::spawn::Mount { approved_roots: Vec::new(), source: named, access: Access::ReadWrite }];
        let (_, root) = sandbox.command("/bin/true", &[]).expect("an ordinary linked directory remains writable");
        resolute::sandbox::spawn::cleanup(&root);
        return;
    }
    let repo = project.join("repo");
    let nested = repo.join("sub");
    std::fs::create_dir_all(&nested).unwrap();
    let linked = repo.join("metadata-link");
    std::os::unix::fs::symlink(&home, &linked).unwrap();
    match case {
        "git-parent" => std::fs::write(repo.join(".git"), "gitdir: ../operator-settings\n").unwrap(),
        "git-link" => std::fs::write(repo.join(".git"), "gitdir: metadata-link\n").unwrap(),
        "common-parent" | "common-link" => {
            std::fs::create_dir_all(repo.join(".git/objects")).unwrap();
            std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
            std::fs::write(repo.join(".git/commondir"), if case == "common-parent" { "../../operator-settings\n" } else { "../metadata-link\n" }).unwrap();
        }
        _ => panic!("unknown case"),
    }
    let mounts = resolute::tools::paths::the_enclosing_repository(&nested);
    assert!(mounts.iter().all(|mount| mount.access != Access::ReadWrite || mount.source.canonicalize().is_ok_and(|source| !source.starts_with(&home) && !home.starts_with(source))), "repository metadata granted write access to the operator home: {mounts:?}");
    std::fs::remove_file(repo.join(".git/commondir")).ok();
    if repo.join(".git").is_file() { std::fs::remove_file(repo.join(".git")).unwrap(); }
    std::fs::create_dir_all(repo.join(".git/objects")).unwrap();
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let control = resolute::tools::paths::the_enclosing_repository(&nested);
    assert!(control.iter().any(|mount| mount.access == Access::ReadOnly && mount.source == repo.join(".git")), "ordinary repository metadata was not lent to read: {control:?}");
    assert!(mounts.iter().chain(&control).all(|mount| mount.access == Access::ReadOnly), "repository metadata was lent read-write to a nested project whose writes are all refused: {mounts:?} {control:?}");
}

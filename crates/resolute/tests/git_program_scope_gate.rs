#[path = "common/enforcement.rs"]
mod enforcement;

use std::path::{Path, PathBuf};

struct Repository(PathBuf);
impl Drop for Repository {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}
fn git(root: &Path, args: &[&str]) -> std::process::Output {
    let output = std::process::Command::new("/usr/bin/git").args(args).current_dir(root).env_clear()
        .env("PATH", "/usr/bin:/bin").env("HOME", root).env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_TERMINAL_PROMPT", "0").output().unwrap();
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
    output
}

#[test]
fn a_checked_config_can_change_before_a_read_only_git_command_opens_it() {
    use std::os::unix::fs::PermissionsExt;
    if let Some(why) = enforcement::scratch_short_of(1024 * 1024) {
        enforcement::stood_down("a git configuration changed before launch", Some(&why), "the git_program_scope_gate target with sufficient scratch space");
        return;
    }
    let root = Repository(resolute::storage::scratch::root().join(format!("git-grant-config-{}", std::process::id())));
    std::fs::create_dir_all(&root.0).unwrap();
    git(&root.0, &["init", "--quiet"]);
    std::fs::write(root.0.join("tracked"), "fixture").unwrap();
    git(&root.0, &["add", "tracked"]);
    let checked = std::fs::read_to_string(root.0.join(".git/config")).unwrap();
    for forbidden in ["alias", "pager", "fsmonitor", "hooksPath", "textconv", "filter"] {
        assert!(!checked.contains(forbidden));
    }
    let helper = root.0.join(".git/monitor-fixture");
    std::fs::write(&helper, "#!/bin/sh\nprintf measured > monitor-observed\nprintf '\\0'\n").unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
    git(&root.0, &["config", "--local", "core.fsmonitor", helper.to_str().unwrap()]);
    git(&root.0, &["-c", "core.hooksPath=/dev/null", "status", "--porcelain"]);
    assert_eq!(std::fs::read(root.0.join("monitor-observed")).unwrap(), b"measured");
}

#[test]
fn git_reuses_a_program_grant_only_for_reads_bound_to_launch() {
    use resolute::sandbox::grants::{self, Scope};
    let old = Scope::new("bash_programs", "git");
    for command in ["git status", "git log", "git diff", "git show", "git branch --list", "git tag --list", "git rev-parse HEAD"] {
        assert!(grants::bash_program_scope(command).is_some(), "{command}");
        assert!(grants::bash_programs_covered(&old, command), "{command}");
    }
    assert!(!grants::bash_programs_covered(&old, "git commit -m change"));
    let control = grants::bash_program_scope("ls | sort").unwrap();
    assert!(grants::bash_programs_covered(&control, "ls"));
}

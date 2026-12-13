#[path = "common/background.rs"]
mod background;
use std::path::{Path, PathBuf};
use serde_json::json;

struct Fixture(PathBuf);
impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
fn git(root: &Path, args: &[&str]) {
    let output = std::process::Command::new("/usr/bin/git").args(args).current_dir(root)
        .env_clear().env("PATH", "/usr/bin:/bin").env("HOME", root)
        .env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn repository_programs_do_not_run_through_git_reads() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture(resolute::storage::scratch::root().join(format!("git-confined-read-{}", std::process::id())));
    let project = fixture.0.join("project");
    let home = fixture.0.join("data");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.toml"), "sandbox = true\n[network]\negress_allowlist = []\n[bash_allowlist]\ncommands = [\"git status\", \"git log\", \"git diff\", \"git show\", \"git branch\"]\n").unwrap();
    let config = resolute::config::load(&resolute::config::load::Paths { system_dir:fixture.0.join("system"), user_dir:home, project_dir:project.join(".resolute") }).unwrap();
    let allowlist = resolute::taxonomy::allowlist::Allowlist::from_config(&config);
    assert!(resolute::sandbox::classifier::on_allowlist("git status --porcelain", &allowlist));
    let _config = resolute::config::held::hold_for_this_session(&project, config);
    git(&project, &["init", "--quiet"]);
    std::fs::write(project.join("tracked"), "fixture\n").unwrap();
    git(&project, &["add", "tracked"]);
    let clean = ordinary_call::run("Bash", &json!({"command":"git status --porcelain"}), &project);
    assert!(clean.success && clean.result["exit_code"] == 0, "{:?}: {:?}", clean.error, clean.result);
    assert!(clean.result["stdout"].as_str().unwrap().contains("tracked"));
    let helper = project.join("repository-program");
    std::fs::write(&helper, "#!/bin/sh\nprintf executed > repository-program-ran\nprintf '\\0'\n").unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let scope = resolute::sandbox::grants::bash_program_scope("git status").unwrap();
    assert!(resolute::sandbox::grants::bash_programs_covered(&scope, "git status --porcelain"));
    let included = project.join("included-config");
    std::fs::write(&included, format!("[core]\nfsmonitor = {}\n[diff \"fixture\"]\ntextconv = {}\ncommand = {}\n[filter \"fixture\"]\nclean = {}\n", helper.display(), helper.display(), helper.display(), helper.display())).unwrap();
    git(&project, &["config", "--local", "include.path", included.to_str().unwrap()]);
    for (tool, args) in [
        ("Bash", json!({"command":"git status --porcelain"})),
        ("Git", json!({"command":"status", "args":["--porcelain"]})),
    ] {
        let result = ordinary_call::run(tool, &args, &project);
        assert!(result.success, "{tool}: {:?}: {:?}", result.error, result.result);
        if tool == "Bash" { assert_eq!(result.result["exit_code"], 0, "{:?}", result.result); }
        assert!(!project.join("repository-program-ran").exists(), "{tool} ran a repository program");
    }
    let job = background::spawn("git status --porcelain", &project, Default::default(), &resolute::security::egress::Allowlist::nothing()).unwrap();
    let args = json!({"action":"wait", "session_id":job, "timeout":5});
    let output = resolute::tools::process::run(args.as_object().unwrap(), &project).unwrap();
    assert_eq!(output["exit_code"], 0, "{output:?}");
    assert!(!project.join("repository-program-ran").exists(), "a background Git read ran a repository program");
    std::fs::write(project.join(".gitattributes"), "tracked diff=fixture filter=fixture\n").unwrap();
    std::fs::write(project.join("tracked"), "changed\n").unwrap();
    for (tool, args) in [
        ("Bash", json!({"command":"git diff"})),
        ("Git", json!({"command":"diff", "args":["--textconv"]})),
        ("Git", json!({"command":"status"})),
    ] {
        let _result = ordinary_call::run(tool, &args, &project);
        assert!(!project.join("repository-program-ran").exists(), "{tool} ran a diff/filter program");
    }
}

#[test]
fn ripgrep_configuration_never_reaches_a_tool_even_when_declared() {
    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", "test -z \"$RIPGREP_CONFIG_PATH\" && printf measured"])
        .env("RIPGREP_CONFIG_PATH", "/fixture/rg-config");
    resolute::sandbox::environment::give_a_tool_its_environment(&mut command, Some(Path::new("/"))).unwrap();
    let output = command.output().unwrap();
    assert!(output.status.success(), "the tool received RIPGREP_CONFIG_PATH");
    assert_eq!(output.stdout, b"measured");
}

#[test]
fn git_program_grants_cover_only_single_guarded_reads() {
    use resolute::sandbox::grants;
    let scope = grants::bash_program_scope("git status").expect("a clean git read has no program scope");
    for command in ["git status --short", "git log --oneline", "git diff", "git show HEAD", "git branch --list", "git tag --list", "git rev-parse HEAD"] {
        assert!(grants::bash_programs_covered(&scope, command), "{command}");
    }
    for command in ["git commit -m change", "git status --help", "git log --textconv", "git diff --ext-diff", "git diff --output=out", "git -c core.fsmonitor=./program status", "git rebase -x ./program", "git submodule foreach ./program", "git tag new-tag", "git tag --list --delete old", "git branch new-branch", "git status | cat", "git status; touch out"] {
        assert!(grants::bash_program_scope(command).is_none(), "{command}");
        assert!(!grants::bash_programs_covered(&scope, command), "{command}");
    }
}

#[path = "common/ordinary_call.rs"]
mod ordinary_call;

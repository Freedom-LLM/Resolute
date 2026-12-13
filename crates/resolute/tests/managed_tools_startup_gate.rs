use std::path::PathBuf;
use resolute::{install::tools, sandbox::run, security::egress::Allowlist};
struct Fixture(PathBuf);
impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

fn configuration(root: &std::path::Path) -> resolute::config::Config {
    let home = root.join("data");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.toml"), "sandbox = true\n[network]\negress_allowlist = []\n").unwrap();
    resolute::config::load(&resolute::config::load::Paths { system_dir:root.join("system"), user_dir:home, project_dir:root.join("project/.resolute") }).unwrap()
}

#[test]
fn managed_programs_never_shadow_the_system_path() {
    use std::os::unix::fs::PermissionsExt;
    let root = Fixture(resolute::storage::scratch::root().join(format!("managed-path-{}", std::process::id())));
    let project = root.0.join("project");
    let system = project.join("system-bin");
    std::fs::create_dir_all(&system).unwrap();
    let store = tools::Store::prepare_tools_store(&root.0.join("data")).unwrap();
    for (path, result) in [(system.join("fixture-command"), "system"), (store.root.join("bin/fixture-command"), "installed")] {
        std::fs::write(&path, format!("#!/bin/sh\nprintf {result}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let _config = resolute::config::held::hold_for_this_session(&project, configuration(&root.0));
    let _tools = tools::for_call(&root.0.join("data"), false).unwrap();
    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", "exec fixture-command"]).current_dir(&project).env("PATH", format!("{}:/usr/bin:/bin", system.display()));
    let output = run::bounded(command, std::time::Duration::from_secs(5), &Allowlist::nothing()).unwrap();
    assert_eq!(output.exit_code, Some(0));
    assert_eq!(output.stdout, b"system");
}

#[test]
fn system_python_sites_precede_managed_packages_and_user_startup_hooks_do_not_run() {
    let root = Fixture(resolute::storage::scratch::root().join(format!("managed-python-{}", std::process::id())));
    let project = root.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let store = tools::Store::prepare_tools_store(&root.0.join("data")).unwrap();
    let python = "/usr/bin/python3";
    let site = std::process::Command::new(python).args(["-s", "-c", "import site; print(site.getusersitepackages())"]).env("PYTHONUSERBASE", store.root.join("python")).output().unwrap();
    assert!(site.status.success());
    let site = PathBuf::from(String::from_utf8(site.stdout).unwrap().trim());
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(site.join("managed_python_fixture.py"), "VALUE = 'installed'\n").unwrap();
    let marker = project.join("startup-hook-ran");
    std::fs::write(site.join("startup.pth"), format!("import pathlib; pathlib.Path({:?}).write_text('ran')\n", marker.to_str().unwrap())).unwrap();
    let _config = resolute::config::held::hold_for_this_session(&project, configuration(&root.0));
    let _tools = tools::for_call(&root.0.join("data"), false).unwrap();
    let mut command = std::process::Command::new(python);
    command.args(["-c", "import site,sys,managed_python_fixture; u=site.getusersitepackages(); assert all(sys.path.index(p)<sys.path.index(u) for p in site.getsitepackages() if p in sys.path); print(managed_python_fixture.VALUE)"]).current_dir(&project);
    let output = run::bounded(command, std::time::Duration::from_secs(5), &Allowlist::nothing()).unwrap();
    assert!(!marker.exists(), "a managed user-site startup hook ran");
    assert_eq!(output.exit_code, Some(0), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(output.stdout, b"installed\n");
}

#[test]
fn native_writes_cannot_change_the_trusted_python_startup_or_published_tools() {
    let root = Fixture(resolute::storage::scratch::root().join(format!("managed-native-{}", std::process::id())));
    let home = root.0.join("data");
    let _tools = tools::for_call(&home, false).unwrap();
    let _config = resolute::config::held::hold_for_this_session(&home, configuration(&root.0));
    for relative in ["tools-runtime/sitecustomize.py", "tools/bin/modified", "tools-staging/review.json"] {
        let args = serde_json::json!({"path":relative,"content":"changed"});
        assert!(resolute::tools::call::inspect("Write", &args, &home, None).is_err(), "native Write reached {relative}");
    }
    assert!(resolute::tools::call::inspect("Write", &serde_json::json!({"path":"ordinary.txt","content":"control"}), &home, None).is_ok());
}

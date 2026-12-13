#[test]
fn doctor_names_agent_python_installs_and_operator_system_installs() {
    let shown = resolute::cli::doctor::render_at(&[], 120);
    assert!(shown.contains("nbconvert") && shown.contains("ipykernel"));
    assert!(shown.contains("pip install --user"));
    assert!(shown.contains("operator") && shown.contains("sudo apt install"));
}

#[test]
fn notebook_discovery_sees_the_persistent_user_bin() {
    use std::os::unix::fs::PermissionsExt;
    let home = resolute::storage::scratch::root().join(format!("dependency-discovery-{}", std::process::id()));
    let _tools = resolute::install::tools::for_call(&home, true).unwrap();
    let path = home.join("tools/python/bin/managed-discovery");
    std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(resolute::install::optional::on_path("managed-discovery"));
    std::fs::remove_dir_all(home).unwrap();
}

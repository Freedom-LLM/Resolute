use std::process::{Command, Stdio};

#[test]
fn a_home_that_cannot_be_made_is_named_on_run() {
    let root = resolute::storage::scratch::root().join(format!("resolute-gate-homeblocked-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("project")).unwrap();
    let blocker = root.join("blocker");
    std::fs::write(&blocker, "a file where a directory has to go\n").unwrap();
    let home = blocker.join("home");
    let out = Command::new(env!("CARGO_BIN_EXE_resolute"))
        .args(["run", "--no-setup", "say hello"])
        .current_dir(root.join("project"))
        .env("RESOLUTE_HOME", &home)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .expect("the binary did not run");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        said.contains("Cannot create home directory at") && said.contains(&home.display().to_string()),
        "the home could not be made and the run did not say so, naming whatever failed next instead:\n{said}"
    );
}

#[test]
fn setup_given_another_config_file_refuses_before_writing_the_home_one() {
    let root = resolute::storage::scratch::root().join(format!("resolute-gate-setupconfig-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("project")).unwrap();
    let home = root.join("home");
    let named = root.join("elsewhere.toml");
    std::fs::write(&named, "default_mode = \"delta\"\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_resolute"))
        .arg("--config")
        .arg(&named)
        .arg("setup")
        .current_dir(root.join("project"))
        .env("RESOLUTE_HOME", &home)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .expect("the binary did not run");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let home_config_written = home.join("config.toml").exists();
    let named_after = std::fs::read_to_string(&named).expect("the named config file reads");
    let _ = std::fs::remove_dir_all(&root);
    assert!(!out.status.success(), "setup ran under --config:\n{said}");
    assert!(!home_config_written, "setup read the named file and wrote the home's config.toml:\n{said}");
    assert_eq!(named_after, "default_mode = \"delta\"\n");
    assert!(said.contains("--config") && said.contains("resolute setup"), "the refusal does not say what to run instead:\n{said}");
}

#[test]
fn an_empty_config_variable_names_no_other_file_to_setup() {
    let root = resolute::storage::scratch::root().join(format!("resolute-gate-setupemptyconfig-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("project")).unwrap();
    let home = root.join("home");
    let out = Command::new(env!("CARGO_BIN_EXE_resolute"))
        .arg("setup")
        .current_dir(root.join("project"))
        .env("RESOLUTE_HOME", &home)
        .env("RESOLUTE_CONFIG", "")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .expect("the binary did not run");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let home_config_written = home.join("config.toml").exists();
    let _ = std::fs::remove_dir_all(&root);
    assert!(!said.contains("names another file"), "an empty RESOLUTE_CONFIG was taken for a file setup must not write:\n{said}");
    assert!(home_config_written, "the control failed: setup with no other file named did not write the home's config:\n{said}");
}

#[test]
fn setup_given_its_own_config_file_by_name_is_not_refused() {
    let root = resolute::storage::scratch::root().join(format!("resolute-gate-setupownconfig-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("project")).unwrap();
    std::fs::create_dir_all(root.join("home")).unwrap();
    let home = root.join("home");
    std::fs::write(home.join("config.toml"), "default_mode = \"delta\"\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_resolute"))
        .arg("--config")
        .arg(home.join("config.toml"))
        .arg("setup")
        .current_dir(root.join("project"))
        .env("RESOLUTE_HOME", &home)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .expect("the binary did not run");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let _ = std::fs::remove_dir_all(&root);
    assert!(!said.contains("names another file"), "setup refused a --config that names the very file it writes:\n{said}");
    assert!(out.status.success(), "the control failed: setup on its own config did not run:\n{said}");
}

#[test]
fn setup_given_its_own_config_file_before_it_exists_is_not_refused() {
    let root = resolute::storage::scratch::root().join(format!("resolute-gate-setupfreshconfig-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("project")).unwrap();
    std::fs::create_dir_all(root.join("home")).unwrap();
    let home = root.join("home");
    let out = Command::new(env!("CARGO_BIN_EXE_resolute"))
        .arg("setup")
        .current_dir(root.join("project"))
        .env("RESOLUTE_HOME", &home)
        .env("RESOLUTE_CONFIG", home.join("config.toml"))
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .expect("the binary did not run");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let written = home.join("config.toml").exists();
    let _ = std::fs::remove_dir_all(&root);
    assert!(!said.contains("names another file"), "setup on a fresh machine refused its own config named before it was written:\n{said}");
    assert!(written, "the control failed: setup wrote no config:\n{said}");
}

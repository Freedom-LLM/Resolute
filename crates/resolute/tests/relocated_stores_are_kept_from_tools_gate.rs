mod common;

use common::{Fixture, processes};
use std::process::{Command, Stdio};

#[test]
fn relocated_trusted_stores_are_kept_out_of_projects_and_grants() {
    let fixture = Fixture::new("relocated-store");
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "relocated_store_environment", "--ignored", "--nocapture"])
        .env("HOME", &fixture.root).env("RESOLUTE_HOME", fixture.home()).env_remove("RESOLUTE_CONFIG")
        .env("STORE_ROOT", &fixture.root)
        .env("RESOLUTE_TEST_NOTES", fixture.root.join("referenced-notes"))
        .env_remove("RESOLUTE_TEST_MISSING_STORE_PATH")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let done = processes::Owned::adopt(child).output().unwrap();
    eprint!("{}", String::from_utf8_lossy(&done.stdout));
    assert!(done.status.success(), "{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
}

#[test]
#[ignore = "invoked by the parent with an isolated environment"]
fn relocated_store_environment() {
    use resolute::sandbox::spawn::{Access, Mount, ToolTree};
    let root = std::path::PathBuf::from(std::env::var_os("STORE_ROOT").unwrap());
    let home = root.join("home");
    let project = root.join("project");
    let scratch = root.join("scratch");
    let other = root.join("other");
    std::fs::create_dir_all(&scratch).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    if std::env::var_os("STORE_SECRET_CASE").is_some() {
        std::fs::write(home.join("config.toml"), "[stores]\nnotes = \"secrets:notes_path\"\n").unwrap();
        let refusal = ToolTree::prepared_for(&other, &scratch, true, &[]).err().expect("a secret reference was treated as a literal store folder").to_string();
        assert!(refusal.contains("stores.notes") && refusal.contains(&home.join("config.toml").display().to_string()), "the unsupported secret reference has no named refusal: {refusal}");
        return;
    }
    let mut failures = Vec::new();
    for key in ["automations", "schedule", "prompts", "notes", "automation_results"] {
        let store = project.join("trusted");
        std::fs::create_dir_all(&store).unwrap();
        std::fs::write(home.join("config.toml"), format!("sandbox = true\n[stores]\n{key} = {:?}\n", store.display().to_string())).unwrap();
        let exposed = ToolTree::prepared_for(&project, &scratch, true, &[]);
        let grant = ToolTree::prepared_for(&other, &scratch, true, &[Mount { approved_roots: Vec::new(), source:store.clone(), access:Access::ReadWrite }]);
        let workspace = resolute::daemon::workspace::check_for_session(&home, &project.display().to_string());
        let control = ToolTree::prepared_for(&other, &scratch, true, &[]);
        println!("{key}: project refused={}, grant refused={}, workspace refused={}, unrelated project allowed={}", exposed.is_err(), grant.is_err(), workspace.is_err(), control.is_ok());
        if exposed.is_ok() || grant.is_ok() || workspace.is_ok() || control.is_err() { failures.push(key); }
    }
    assert!(failures.is_empty(), "relocated stores remain exposed or the unrelated control was refused: {failures:?}");
    let referenced = root.join("referenced-notes");
    std::fs::create_dir_all(&referenced).unwrap();
    std::fs::write(home.join("config.toml"), "[stores]\nnotes = \"${RESOLUTE_TEST_NOTES}\"\n").unwrap();
    assert!(ToolTree::prepared_for(&referenced, &scratch, true, &[]).is_err(), "the environment-resolved store was exposed as a project");
    assert!(ToolTree::prepared_for(&other, &scratch, true, &[Mount { approved_roots: Vec::new(), source: referenced.clone(), access: Access::ReadWrite }]).is_err(), "the environment-resolved store was exposed by a grant");
    std::fs::write(home.join("config.toml"), "[stores]\nnotes = \"${RESOLUTE_TEST_MISSING_STORE_PATH}\"\n").unwrap();
    let missing = ToolTree::prepared_for(&other, &scratch, true, &[]).err().expect("an unresolved store reference was accepted").to_string();
    assert!(missing.contains("RESOLUTE_TEST_MISSING_STORE_PATH") && missing.contains(&home.join("config.toml").display().to_string()), "the unresolved reference has no named refusal: {missing}");
    std::fs::write(home.join("config.toml"), "").unwrap();
    let secondary = root.join(".resolute");
    std::fs::create_dir_all(&secondary).unwrap();
    let configured = secondary.join("config.toml");
    std::fs::write(&configured, "[daemon]\ntotal_memory_budget_mb = 256\n").unwrap();
    let unrelated = ToolTree::prepared_for(&other, &scratch, true, &[]);
    assert!(unrelated.is_ok(), "an unrelated key in another home blocked the tool: {:?}", unrelated.err());
    std::fs::write(&configured, "").unwrap();
    std::fs::create_dir_all(secondary.join("secrets.toml")).unwrap();
    let unrelated = ToolTree::prepared_for(&other, &scratch, true, &[]);
    assert!(unrelated.is_ok(), "discovering stores read the other home's secrets: {:?}", unrelated.err());
    let protected = root.join("secondary-notes");
    std::fs::create_dir_all(&protected).unwrap();
    std::fs::write(&configured, format!("[stores]\nnotes = {:?}\n", protected.display().to_string())).unwrap();
    assert!(ToolTree::prepared_for(&protected, &scratch, true, &[]).is_err(), "the narrow read lost a relocated store");
    std::fs::write(&configured, "").unwrap();
    assert!(ToolTree::prepared_for(&protected, &scratch, true, &[]).is_ok(), "store protection did not refresh after an edit");
    for invalid in ["[stores", "[stores]\nnotes = 42\n"] {
        std::fs::write(&configured, invalid).unwrap();
        let refused = ToolTree::prepared_for(&other, &scratch, true, &[]).err().expect("a broken store declaration was accepted").to_string();
        assert!(refused.contains(&configured.display().to_string()), "a broken store declaration was not refused by filename: {refused}");
    }

}

#[test]
fn a_home_passed_to_the_workspace_protects_its_relocated_store() {
    let fixture = Fixture::new("explicit-store-home");
    let store = fixture.project().join("trusted");
    std::fs::create_dir_all(&store).unwrap();
    fixture.write_config(&format!("sandbox = true\n[stores]\nautomations = {:?}\n", store.display().to_string()));
    let refused = resolute::daemon::workspace::check_for_session(&fixture.home(), &fixture.project().display().to_string());
    assert!(refused.as_ref().is_err_and(|why| why.to_string().contains("trusted store") && why.to_string().contains(&store.display().to_string())), "a relocated store in a supplied home was not refused by name");
    let outside = fixture.root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    assert!(resolute::daemon::workspace::check_for_session(&fixture.home(), &outside.display().to_string()).is_ok(), "an unrelated project was refused");
}

#[test]
fn secret_store_references_are_refused_without_reading_the_secret_body() {
    let fixture = Fixture::new("secret-store-path");
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "relocated_store_environment", "--ignored", "--nocapture"])
        .env("HOME", &fixture.root).env("RESOLUTE_HOME", fixture.home()).env_remove("RESOLUTE_CONFIG")
        .env("STORE_ROOT", &fixture.root).env("STORE_SECRET_CASE", "1")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let done = processes::Owned::adopt(child).output().unwrap();
    assert!(done.status.success(), "{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
}

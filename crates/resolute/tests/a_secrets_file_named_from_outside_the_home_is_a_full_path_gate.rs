mod common;

use common::Fixture;

fn checked_with(fixture: &Fixture, named: &str) -> (bool, String) {
    let outside = fixture.root.join("elsewhere");
    std::fs::create_dir_all(&outside).unwrap();
    let config = outside.join("team.toml");
    std::fs::write(&config, format!("secrets_file = \"{named}\"\n")).unwrap();
    let run = fixture.cli(&["config", "check", "--config", config.to_str().unwrap()]);
    (run.ok, run.all())
}

#[test]
fn a_bare_secrets_file_in_a_configuration_outside_the_home_is_refused_with_the_full_path() {
    let fixture = Fixture::new("secrets-bare-outside");
    let (ok, said) = checked_with(&fixture, "keys.toml");
    let full = fixture.home().join("keys.toml");
    assert!(!ok, "a bare secrets_file in a --config outside the home was taken as it stood:\n{said}");
    assert!(
        said.contains(&full.display().to_string()) && said.contains("bare name"),
        "the refusal does not name the full path to write instead:\n{said}"
    );
}

#[test]
fn control_a_full_path_from_outside_the_home_is_read() {
    let fixture = Fixture::new("secrets-full-outside");
    let full = fixture.root.join("elsewhere").join("keys.toml");
    std::fs::create_dir_all(full.parent().unwrap()).unwrap();
    std::fs::write(&full, "").unwrap();
    std::fs::set_permissions(&full, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let (ok, said) = checked_with(&fixture, &full.display().to_string());
    assert!(ok, "a secrets_file given as a full path was refused:\n{said}");
    assert!(!said.contains("bare name"), "{said}");
}

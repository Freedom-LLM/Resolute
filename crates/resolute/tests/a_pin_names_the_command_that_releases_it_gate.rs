mod common;

use common::Fixture;

fn a_project_skill(fixture: &Fixture, name: &str) {
    let folder = fixture.project().join(".resolute").join("skills").join(name);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("resolute.toml"),
        format!("[skill]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"Fill forms\"\nwhen_to_use = \"Use when a form is to be filled.\"\nlicense = \"MIT\"\n"),
    )
    .unwrap();
}

#[test]
fn a_project_pin_names_the_release_that_reaches_the_project() {
    let fixture = Fixture::new("pin-names-its-release");
    a_project_skill(&fixture, "forms");
    let pinned = fixture.cli(&["skills", "pin", "forms@1.0.0", "--project"]);
    let said = pinned.all();
    assert_eq!(pinned.code(), 0, "the control failed: the project pin was refused:\n{said}");
    let named = said
        .split('`')
        .find(|part| part.starts_with("resolute skills unpin"))
        .unwrap_or_else(|| panic!("the pin names no command that releases it:\n{said}"))
        .to_string();
    let args: Vec<&str> = named.split_whitespace().skip(1).collect();
    let released = fixture.cli(&args);
    assert_eq!(
        released.code(),
        0,
        "the pin in the project names `{named}`, which does not release it:\n{}",
        released.all()
    );
    assert!(released.all().contains("Released the pin on `forms`"), "{}", released.all());
}

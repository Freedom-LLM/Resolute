mod common;

use common::Fixture;

#[test]
fn a_key_minted_for_an_agent_that_is_not_installed_says_the_door_will_refuse_it() {
    let fixture = Fixture::new("device-key-unknown-agent");
    let minted = fixture.cli_at_terminal(&["devices", "keys", "add", "porch", "--agent", "nobody-here"]);
    assert!(minted.ok, "{}", minted.all());
    let key = minted.stdout.trim();
    assert!(
        key.len() >= 32 && key.chars().all(|c| c.is_ascii_hexdigit()),
        "stdout is no longer the key alone, which a script reads: {:?}",
        minted.stdout
    );
    assert!(
        minted.stderr.contains("shown this once"),
        "the operator is not told the key is shown only once: {}",
        minted.all()
    );
    assert!(
        minted.stderr.contains("No agent named `nobody-here` is installed") && minted.stderr.contains("unknown_agent"),
        "a key was minted for an agent that is not installed and nothing said its wakes will be refused: {}",
        minted.all()
    );

    let listed = fixture.cli(&["devices", "keys", "list"]);
    assert!(listed.all().contains("porch"), "control: the key was not minted at all: {}", listed.all());

    let package = fixture.root.join("scout-package");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(
        package.join("resolute.toml"),
        "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Answers the door\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"keeper\"\npersona = \"Answer briefly.\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n",
    )
    .unwrap();
    let installed = fixture.cli(&["agent", "install", &package.display().to_string()]);
    assert!(installed.ok, "{}", installed.all());
    let known = fixture.cli_at_terminal(&["devices", "keys", "add", "porch-two", "--agent", "scout"]);
    assert!(known.ok, "{}", known.all());
    assert!(
        !known.stderr.contains("No agent named"),
        "a key for an installed agent was said to name one that is not installed: {}",
        known.all()
    );

    std::fs::create_dir_all(fixture.project().join(".resolute")).unwrap();
    fixture.made_a_project(&fixture.project());
    let inside = fixture.project().join("src");
    std::fs::create_dir_all(&inside).unwrap();
    let (_leader, follower) = common::terminal::a_terminal();
    let from_inside = std::process::Command::new(common::BIN)
        .args(["devices", "keys", "add", "porch-three", "--agent", "scout"])
        .current_dir(&inside)
        .env("RESOLUTE_HOME", fixture.home())
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::from(follower))
        .output()
        .expect("the binary runs");
    assert!(from_inside.status.success(), "{}", String::from_utf8_lossy(&from_inside.stderr));
    let book: serde_json::Value = serde_json::from_str(&common::reads::must_read(&fixture.home().join("device_keys.json"))).unwrap();
    let minted = book.as_array().unwrap().iter().find(|row| row["name"] == "porch-three").expect("the key from a subfolder");
    assert_eq!(
        minted["project"].as_str().unwrap(),
        fixture.project().canonicalize().unwrap().display().to_string(),
        "a key minted from a project's subfolder serves the subfolder, not the project a session there works in"
    );
}

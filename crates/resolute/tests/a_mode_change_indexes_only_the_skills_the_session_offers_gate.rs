mod common;

use common::{FakeProvider, Fixture, Reply};

fn install_skill(fixture: &Fixture, name: &str) {
    let dir = fixture.home().join("skills").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[skill]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"The {name} summary\"\n\
             when_to_use = \"Use when the {name} work comes up.\"\nlicense = \"AGPL-3.0\"\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("instructions.md"), "Do the work.\n").unwrap();
}

fn install_mode(fixture: &Fixture, name: &str) {
    let dir = fixture.home().join("modes").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[mode]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"A mode\"\n\
             license = \"AGPL-3.0\"\n[layers]\nfull = \"full.md\"\n[policy]\nenforce_gates = []\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("full.md"), "# The mode\n\nWork carefully.\n").unwrap();
}

#[test]
fn a_skill_installed_mid_session_is_not_indexed_by_a_mode_change_without_its_tool() {
    let provider = FakeProvider::start_holding(
        vec![Reply::text("First."), Reply::text("Second.")],
        0,
        std::time::Duration::from_secs(3),
    );
    let fixture = Fixture::new("modeindex");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    install_skill(&fixture, "early-skill");
    install_mode(&fixture, "careful");

    let run = std::thread::scope(|scope| {
        let running = scope.spawn(|| fixture.cli_stdin(&["run"], "first\n/mode careful\nsecond\n"));
        let begun = std::time::Instant::now();
        while provider.requests().is_empty() && begun.elapsed() < std::time::Duration::from_secs(60) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        install_skill(&fixture, "late-skill");
        running.join().unwrap()
    });
    let screen = run.all();
    let requests = provider.requests();
    assert!(screen.contains("Second."), "the second turn did not run: {screen}");
    assert_eq!(requests.len(), 2, "{screen}");
    let first = requests[0].to_string();
    let second = requests[1].to_string();
    assert!(first.contains("early-skill") && second.contains("early-skill"), "the control failed: a skill installed before the session is not in its index:\n{second}");
    assert!(second.contains("Work carefully"), "the control failed: the mode never turned on: {screen}");
    assert!(!first.contains("late-skill"), "the control failed: the late skill was there before the session started");
    assert!(
        !second.contains("late-skill"),
        "a mode change put a skill installed after the session started into the index, with no tool behind it:\n{second}"
    );
}

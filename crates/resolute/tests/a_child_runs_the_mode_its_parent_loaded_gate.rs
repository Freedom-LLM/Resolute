mod common;

use common::{FakeProvider, Fixture, Reply};

fn install_mode(fixture: &Fixture, temperature: &str, edition: &str) {
    let dir = fixture.home().join("modes").join("steady");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[mode]\nname = \"steady\"\nversion = \"1.0.0\"\nsummary = \"A mode\"\n\
             license = \"AGPL-3.0\"\n[layers]\nfull = \"full.md\"\n[policy]\nenforce_gates = []\n\
             [sampling]\ntemperature = {temperature}\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("full.md"), format!("# Steady\n\nHold steady, {edition} edition.\n")).unwrap();
}

#[test]
fn a_child_spawned_after_its_mode_changed_on_disk_runs_the_mode_its_parent_loaded() {
    let provider = FakeProvider::start_holding(
        vec![
            Reply::tool("Spawn", &serde_json::json!({"goal": "look around", "mode": "steady"}).to_string()),
            Reply::text("REPORT: looked."),
            Reply::text("Done."),
        ],
        0,
        std::time::Duration::from_secs(3),
    );
    let fixture = Fixture::new("child-mode-loaded");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [[grants]]\ntool = \"Spawn\"\nscope = \"neutral:**\"\n",
        provider.base_url()
    ));
    install_mode(&fixture, "0.25", "first");
    let run = std::thread::scope(|scope| {
        let running = scope.spawn(|| fixture.cli(&["run", "--no-setup", "get a second opinion"]));
        let begun = std::time::Instant::now();
        while provider.requests().is_empty() && begun.elapsed() < std::time::Duration::from_secs(60) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        install_mode(&fixture, "0.75", "second");
        running.join().unwrap()
    });
    let requests = provider.requests();
    assert!(requests.len() >= 2, "the child never asked the model, so nothing is measured:\n{}", run.all());
    let child = &requests[1];
    assert!(
        child.to_string().contains("first edition") && !child.to_string().contains("second edition"),
        "the child ran the mode as edited on disk after its parent loaded it, not as the parent loaded it:\n{child}"
    );
    assert_eq!(child["temperature"], 0.25, "the child ran at the edited temperature: {child}");
}

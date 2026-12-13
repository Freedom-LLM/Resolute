mod common;
use common::Fixture;

#[test]
fn a_daemon_landed_major_update_keeps_its_memory_warning_visible() {
    let started = std::time::Instant::now();
    let fixture = Fixture::new("update-memory-warning");
    fixture.write_config("sandbox = false\n");
    let layout = resolute::storage::Layout::at(fixture.home());
    let directory = layout.agents().join("scout");
    std::fs::create_dir_all(&directory).unwrap();
    let manifest = directory.join(resolute::agents::identity::MANIFEST_FILE);
    let text = "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"researcher\"\npersona = \"Checks sources.\"\n[runtime]\nmodel = \"test/model\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n";
    std::fs::write(&manifest, text).unwrap();
    let activated = fixture.cli(&["agent", "activate", "scout"]);
    assert!(activated.ok, "{}", activated.all());
    std::fs::write(&manifest, text.replace("1.0.0", "3.0.0")).unwrap();
    resolute::agents::index::apply(&layout, "scout", resolute::agents::lifecycle::Trigger::Update, Default::default()).unwrap();
    resolute::cli::team_cmd::land_held_updates(&layout);
    let events = std::fs::read_to_string(layout.agents().join("updates.jsonl")).unwrap();
    let event: serde_json::Value = serde_json::from_str(events.lines().last().unwrap()).unwrap();
    assert_eq!(event["status"], "landed");
    let warning = event["warning"].as_str().expect("a major update without migration must retain its warning");
    assert!(std::fs::read_to_string(layout.daemon_log()).unwrap().contains(warning));
    for _ in 0..2 {
        let status = fixture.cli(&["agent", "status", "scout"]);
        assert!(status.ok && status.all().contains(warning), "{}", status.all());
    }
    eprintln!("Daemon update warning measured in {:?}", started.elapsed());
}

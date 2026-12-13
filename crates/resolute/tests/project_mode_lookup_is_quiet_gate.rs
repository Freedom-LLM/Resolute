mod common;

#[test]
fn reading_project_configuration_leaves_mode_faults_for_session_start() {
    let fixture = common::Fixture::new("quiet-mode-config");
    let broken = fixture.home().join("modes/broken");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("resolute.toml"), "[mode invalid").unwrap();
    std::fs::create_dir_all(fixture.project().join(".resolute")).unwrap();
    std::fs::write(fixture.project().join(".resolute/config.toml"), "default_mode = 'code'\n").unwrap();
    let read = fixture.cli(&["config", "show"]);
    assert!(read.ok, "{}", read.all());
    assert!(!read.stderr.contains("broken"), "a configuration read emitted an unrelated mode fault: {}", read.stderr);
}

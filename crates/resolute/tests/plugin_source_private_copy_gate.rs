mod common;

#[test]
fn source_private_state_never_reaches_a_first_install_or_replaces_runtime_state() {
    let fixture = common::Fixture::new("plugin-private-copy");
    let source = fixture.home().join("source");
    let target = fixture.home().join("installed");
    std::fs::create_dir_all(source.join(".private-root")).unwrap();
    std::fs::write(source.join("server.py"), "code").unwrap();
    std::fs::write(source.join(".private-root/unsigned.py"), "unverified code").unwrap();
    resolute::storage::tree::copy_tree_keeping(&source, &target, Some(".private-root")).unwrap();
    assert!(!target.join(".private-root").exists(), "source private bytes were copied on first installation");
    std::fs::create_dir_all(target.join(".private-root")).unwrap();
    std::fs::write(target.join(".private-root/state"), "held state").unwrap();
    resolute::storage::tree::copy_tree_keeping(&source, &target, Some(".private-root")).unwrap();
    assert_eq!(std::fs::read_to_string(target.join(".private-root/state")).unwrap(), "held state");
    assert!(!target.join(".private-root/unsigned.py").exists());
    assert_eq!(std::fs::read_to_string(target.join("server.py")).unwrap(), "code");
}

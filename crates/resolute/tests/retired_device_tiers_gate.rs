use resolute::sandbox::tiers::{self, Declared};

#[test]
fn device_type_tables_and_their_mutation_routes_are_retired() {
    let control = Declared { device_server:false, configured:None, plugin:None };
    assert!(!control.a_device());
    let device = Declared { device_server:true, configured:Some("light".into()), plugin:None };
    assert!(device.a_device());
    assert!(tiers::a_safety_call_refused(Some(tiers::HARDWARE_WAKE), "retired-control").is_some());
    let source = include_str!("../src/sandbox/tiers.rs");
    for retired in ["DEVICE_TYPES", "device_tiers.json", "fn of_type", "fn set_a_types_tier"] {
        assert!(!source.contains(retired), "the retired device-type policy still ships: {retired}");
    }
}

#[test]
fn the_retired_tier_command_refuses_without_making_a_record() {
    let root=resolute::storage::scratch::root().join(format!("retired-device-policy-{}",std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let binary=env!("CARGO_BIN_EXE_resolute");
    assert!(std::process::Command::new(binary).arg("--version").env("RESOLUTE_HOME",&root).output().unwrap().status.success());
    let output=std::process::Command::new(binary).args(["devices","tier","light","comfort"]).env("RESOLUTE_HOME",&root).output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("not supported"),"{}",String::from_utf8_lossy(&output.stderr));
    assert!(!root.join("device_tiers.json").exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn retired_tiers_are_not_advertised_or_recorded_as_device_actions() {
    let cli=include_str!("../src/cli/mod.rs");
    let actions=cli.lines().find(|line| line.contains("(\"devices\", &[")).unwrap();
    assert!(actions.contains("\"approve\""));
    assert!(!actions.contains("\"tier\""));
    let dashboard=include_str!("../src/daemon/dashboard.rs");
    let answered=dashboard.lines().filter(|line| line.contains("\"tier\"")).collect::<Vec<_>>();
    assert_eq!(answered.len(),1,"the dashboard names the retired tier action in more than its refusal: {answered:?}");
    assert!(answered[0].contains("=> Err(") && answered[0].contains("not supported"),"the retired tier action is answered with something other than its refusal: {}",answered[0]);
    assert!(!dashboard.contains("\"tier\" => format!"));
}

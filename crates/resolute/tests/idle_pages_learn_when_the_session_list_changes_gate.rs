#[test]
fn idle_pages_learn_of_parent_and_child_lifecycle_changes() {
    let output = std::process::Command::new("python3")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/session_list_events_fixture.py"))
        .env("RESOLUTE_GATE_SCRATCH", resolute::storage::scratch::root())
        .arg(env!("CARGO_BIN_EXE_resolute"))
        .stdin(std::process::Stdio::null()).output().unwrap();
    println!("{}", String::from_utf8_lossy(&output.stdout));
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn a_kill_sets_its_flag_and_state_before_canceling_permission() {
    let source = include_str!("../src/daemon/registry.rs");
    let kill = source.split("pub fn kill(&self").nth(1).unwrap().split("fn nothing_here_to_wind_down").next().unwrap();
    let flag = kill.find("session.stop_for_good()").unwrap();
    let state = kill.find("session.set_state(crate::session::state::State::Killed)").unwrap();
    let cancel = kill.find("self.broker.cancel(id,").unwrap();
    assert!(flag < state && state < cancel, "permission cancellation preceded the terminal flag or state");
}

fn drive(limit: u32, concurrent: bool, inline: bool) {
    let mut command = std::process::Command::new("python3");
    command
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/daemon_admission_fixture.py"))
        .env("RESOLUTE_GATE_SCRATCH", resolute::storage::scratch::root())
        .arg(env!("CARGO_BIN_EXE_resolute")).arg(limit.to_string())
        .stdin(std::process::Stdio::null());
    if concurrent { command.arg("concurrent"); }
    if inline { command.arg("inline"); }
    let output = command.output().unwrap();
    println!("{}", String::from_utf8_lossy(&output.stdout));
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn one_slot_refuses_a_child_without_exceeding_the_limit() { drive(1, false, false); }

#[test]
fn two_slots_leave_capacity_for_a_child() { drive(2, false, false); }

#[test]
fn four_slots_count_parents_and_children_together() { drive(4, false, false); }

#[test]
fn competing_parents_cannot_take_the_reserved_child_slot() { drive(4, true, false); }

#[test]
fn four_slots_include_inline_children_too() { drive(4, false, true); }

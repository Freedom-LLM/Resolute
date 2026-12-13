fn drive(mode: &str) {
    let output = std::process::Command::new("python3")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/inline_child_fixture.py"))
        .env("RESOLUTE_GATE_SCRATCH", resolute::storage::scratch::root())
        .args([env!("CARGO_BIN_EXE_resolute"), mode])
        .stdin(std::process::Stdio::null()).output().unwrap();
    println!("{}", String::from_utf8_lossy(&output.stdout));
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn an_inline_child_is_visible_and_announces_its_own_question() { drive("control"); }

#[test]
fn an_inline_child_waiting_for_a_model_can_be_killed() { drive("model-kill"); }

#[test]
fn an_inline_child_owns_its_tool_process() { drive("tool-kill"); }

#[test]
fn parent_kill_reaches_an_inline_child() { drive("parent-kill"); }

#[test]
fn killing_an_inline_child_withdraws_its_question() { drive("permission-kill"); }

#[test]
fn returning_from_a_child_restores_parent_process_ownership() { drive("owner-restore"); }

#[test]
fn an_inline_child_applies_revocation_before_its_next_tool() { drive("revoke"); }

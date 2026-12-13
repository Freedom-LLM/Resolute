fn drive(mode: &str) {
    let output = std::process::Command::new("python3")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/headless_child_fixture.py"))
        .env("RESOLUTE_GATE_SCRATCH", resolute::storage::scratch::root())
        .args([env!("CARGO_BIN_EXE_resolute"), mode])
        .stdin(std::process::Stdio::null())
        .output()
        .expect("the child lifecycle fixture needs python3");
    println!("{}", String::from_utf8_lossy(&output.stdout));
    assert!(output.status.success(), "child lifecycle {mode}: {}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn a_watched_child_finishes_without_another_writer() { drive("control"); }

#[test]
fn a_child_waiting_for_its_model_can_be_killed() { drive("model-kill"); }

#[test]
fn killing_a_child_reaps_its_work() { drive("tool-kill"); }

#[test]
fn killing_the_parent_reaches_its_children() { drive("parent-kill"); }

#[test]
fn shutdown_counts_and_reaps_a_child_working_alone() { drive("shutdown"); }

#[test]
fn a_child_grant_can_be_revoked_before_its_next_use() { drive("revoke"); }

#[test]
fn a_revocation_sent_while_the_child_waits_on_its_model_is_queued_and_lands_before_its_next_tool() { drive("revoke-while-thinking"); }

#[test]
fn a_detached_start_receipt_does_not_free_the_child_slot() { drive("admission"); }

#[test]
fn a_surviving_child_announces_permission_after_its_parent_ends() { drive("orphan-permission"); }

#[test]
fn killing_a_child_withdraws_its_pending_permission() { drive("permission-kill"); }

#[test]
fn a_late_child_watcher_receives_the_pending_question() { drive("late-permission"); }

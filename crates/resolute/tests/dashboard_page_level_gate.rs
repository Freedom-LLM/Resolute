#[path = "common/processes.rs"]
mod processes;

use std::process::{Command, Stdio};

fn page_case(script: &str, name: &str) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let child = processes::Owned::adopt(Command::new("timeout").args(["--kill-after=2", "120", "node", script, name]).current_dir(root).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
    let output = child.output().unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{name}: {said}{}", String::from_utf8_lossy(&output.stderr));
    assert!(said.contains("PASS"), "{name} measured nothing: {said}");
    println!("{said}");
}

#[test]
fn a_model_pick_is_offered_only_at_admin() { page_case("dashboard/tests/page-level.cjs", "model"); }

#[test]
fn a_backup_now_is_offered_only_at_admin() { page_case("dashboard/tests/page-level.cjs", "backup-now"); }

#[test]
fn a_backup_form_is_offered_only_at_admin() { page_case("dashboard/tests/page-level.cjs", "backup-save"); }

#[test]
fn a_read_page_does_not_offer_a_new_session() { page_case("dashboard/tests/page-level.cjs", "new-session"); }

#[test]
fn a_read_page_opens_a_detached_sessions_log_instead_of_attaching() { page_case("dashboard/tests/page-level.cjs", "read-detached-row"); }

#[test]
fn a_write_setting_in_general_is_saved_at_write() { page_case("dashboard/tests/page-level.cjs", "write-saves-follow"); }

#[test]
fn a_session_nobody_named_is_shown_by_its_first_words() { page_case("dashboard/tests/page-level.cjs", "first-words-name"); }

#[test]
fn an_open_start_form_cannot_start_after_the_page_is_lowered() { page_case("dashboard/tests/page-level.cjs", "start"); }

#[test]
fn a_read_page_has_a_watch_only_composer() { page_case("dashboard/tests/page-level.cjs", "send"); }

#[test]
fn a_read_page_cannot_pin_from_the_session_menu() { page_case("dashboard/tests/page-level.cjs", "pin"); }

#[test]
fn a_read_page_cannot_rename_from_the_session_menu() { page_case("dashboard/tests/page-level.cjs", "rename"); }

#[test]
fn a_read_page_cannot_end_from_the_session_menu() { page_case("dashboard/tests/page-level.cjs", "stop"); }

#[test]
fn a_read_page_cannot_kill_from_the_session_menu() { page_case("dashboard/tests/page-level.cjs", "kill"); }

#[test]
fn a_widening_call_is_not_offered_once_below_admin() { page_case("dashboard/tests/page-level.cjs", "catastrophic"); }

#[test]
fn a_filter_waiver_is_not_offered_below_admin() { page_case("dashboard/tests/page-level.cjs", "waiver"); }

#[test]
fn an_ordinary_call_is_not_offered_once_below_write() { page_case("dashboard/tests/page-level.cjs", "ordinary"); }

#[test]
fn a_session_answer_keeps_the_file_and_the_folder_is_its_own_choice() { page_case("dashboard/tests/page-level.cjs", "session-folder"); }

#[test]
fn a_note_link_names_the_host_its_label_can_hide() { page_case("dashboard/tests/page-level.cjs", "link"); }

#[test]
fn the_page_reads_its_level_once_and_uses_only_recognized_answers() { page_case("dashboard/tests/page-level.cjs", "metadata"); }

#[test]
fn every_writing_control_asks_the_shared_level_helper() { page_case("dashboard/tests/writing-control-census.cjs", "census"); }

#[test]
fn an_external_deploy_cannot_be_sent_with_enter_below_admin() { page_case("dashboard/tests/page-level.cjs", "deploy"); }

#[test]
fn a_read_page_does_not_offer_the_file_picker_that_attaches() { page_case("dashboard/tests/page-level.cjs", "attach"); }

#[test]
fn a_folder_box_cannot_call_a_passed_writer_below_write() { page_case("dashboard/tests/page-level.cjs", "folder"); }

#[test]
fn read_can_attach_to_a_session_that_is_not_running() { page_case("dashboard/tests/page-level.cjs", "read-row"); }

#[test]
fn a_level_refresh_keeps_the_composer_enabled_until_the_answer_lowers_it() { page_case("dashboard/tests/page-level.cjs", "reconnect"); }

#[test]
fn mode_choices_need_the_level_of_every_action_they_send() { page_case("dashboard/tests/page-level.cjs", "mode-levels"); }

#[path = "common/reads.rs"]
mod reads;

fn page_write_settings(source: &str) -> Vec<String> {
    source.split_once("const WRITE_SETTINGS = [").unwrap().1.split_once(']').unwrap().0.split(',').map(|key| key.trim().trim_matches('\'').to_string()).collect()
}

#[test]
fn the_page_and_server_agree_which_settings_need_write() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let source = reads::must_read(&root.join("dashboard/src/components/PageActions.tsx"));
    let server: Vec<String> = resolute::daemon::levels::WRITE_SETTINGS.iter().map(|key| key.to_string()).collect();
    assert_eq!(page_write_settings(&source), server);
    assert_ne!(page_write_settings(&source.replace("'display.'", "'appearance.'")), server, "changing a real page prefix escaped the comparison");
}

#[test]
fn a_calendar_delete_is_not_offered_below_admin() { page_case("dashboard/tests/page-level.cjs", "calendar-delete"); }

#[test]
fn a_paired_device_short_of_admin_is_told_how_its_level_is_raised_not_to_unlock_the_page() { page_case("dashboard/tests/page-level.cjs", "paired-admin-hover"); }

#[test]
fn a_paired_device_short_of_write_is_told_the_command_with_its_own_id() { page_case("dashboard/tests/page-level.cjs", "paired-write-hover"); }

#[test]
fn host_key_trust_needs_admin_and_cannot_resume_or_widen_a_call() { page_case("dashboard/tests/page-level.cjs", "ssh-host-key-trust"); }

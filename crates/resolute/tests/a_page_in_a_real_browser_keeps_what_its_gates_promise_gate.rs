use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[path = "common/enforcement.rs"]
mod enforcement;

fn stood_down_by(stdout: &str, status: Option<i32>) -> Option<String> {
    if status != Some(3) {
        return None;
    }
    let line = stdout.lines().find(|line| line.contains("\"stood_down\""))?;
    let held: serde_json::Value = serde_json::from_str(line).ok()?;
    let down = held.get("stood_down")?;
    let tried = down["tried"].as_array().map(|a| a.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(" ; ")).unwrap_or_default();
    Some(format!(
        "Chromium could not be driven from this account (home {}). Tried: {}. It said: {}. {}",
        down["home"].as_str().unwrap_or("?"),
        tried,
        down["said"].as_str().unwrap_or("").trim(),
        down["hint"].as_str().unwrap_or("")
    ))
}
use std::sync::OnceLock;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("page_behavior_fixture.py")
}


fn verdicts() -> &'static serde_json::Value {
    static RUN: OnceLock<Result<serde_json::Value, String>> = OnceLock::new();
    match RUN.get_or_init(run_the_fixture) {
        Ok(held) => held,
        Err(why) => panic!("{why}"),
    }
}

fn run_the_fixture() -> Result<serde_json::Value, String> {
    let binary = std::env::var("RESOLUTE_BROWSER_BIN").unwrap_or_else(|_| env!("CARGO_BIN_EXE_resolute").to_string());
    let output = Command::new("timeout")
        .args(["--kill-after=5", "1500", "python3"])
        .arg(fixture())
        .arg(&binary)
        .env("RESOLUTE_GATE_SCRATCH", resolute::storage::scratch::root())
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("python3 could not run the fixture: {err}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    println!("{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
    if stdout.contains("\"browser_refused\"") {
        return Err(format!("the fixture refused the browser it reached, because it was not the one it started:\n{stdout}"));
    }
    if let Some(why) = stood_down_by(&stdout, output.status.code()) {
        enforcement::may_stand_down(enforcement::REQUIRE_BROWSER, "the page in a real browser", &why, "this gate on an account whose home is under /home");
        return Ok(serde_json::json!({ "stood_down": why }));
    }
    let said = match (stdout.find('{'), stdout.rfind('}')) {
        (Some(start), Some(end)) if start < end => &stdout[start..=end],
        _ => return Err(format!("the fixture printed no verdicts (exit {:?}), so no scenario here was measured:\n{stdout}", output.status.code())),
    };
    serde_json::from_str(said).map_err(|err| format!("the fixture's verdicts are not JSON ({err}), exit {:?}:\n{stdout}", output.status.code()))
}

fn holds(scenario: &str, expected: &[(&str, serde_json::Value)]) {
    if verdicts().get("stood_down").is_some() {
        return;
    }
    let got = verdicts()
        .get(scenario)
        .unwrap_or_else(|| panic!("the fixture never reached `{scenario}`"));
    let mut wrong = Vec::new();
    for (key, want) in expected {
        if got.get(key) != Some(want) {
            wrong.push(format!("{key}: wanted {want}, got {:?}", got.get(key)));
        }
    }
    assert!(wrong.is_empty(), "`{scenario}` in a real browser: {wrong:?}\n{got}");
}

fn t(v: bool) -> serde_json::Value { serde_json::Value::Bool(v) }

#[test]
fn the_model_picker_lists_switches_adds_and_does_not_offer_a_model_the_session_cannot_serve_on_a_real_page() {
    holds("model_picker_on_the_page", &[
        ("lists_the_installed_models", t(true)),
        ("switch_is_shown_after_the_daemon_confirms", t(true)),
        ("add_answer_is_shown", t(true)),
        ("a_model_added_after_the_session_started_is_not_offered_and_says_why", t(true)),
        ("the_session_stays_on_its_model", t(true)),
    ]);
}

#[test]
fn a_real_page_that_only_watches_says_so_and_cannot_change_mode_or_model() {
    holds("watching_page_cannot_change_mode_or_model", &[
        ("says_it_only_watches", t(true)),
        ("mode_switch_is_disabled", t(true)),
        ("model_switch_is_disabled", t(true)),
    ]);
}

#[test]
fn canaries_stop_on_a_real_page_asks_before_leaving_a_session_and_stops_an_ended_ones_straight_away() {
    holds("canaries_stop_on_the_page", &[
        ("watching_another_session_asks_first", t(true)),
        ("the_stop_lands_after_continue", t(true)),
        ("an_ended_sessions_canary_stops_straight_away", t(true)),
    ]);
}

#[test]
fn a_real_page_behind_a_forwarding_header_asks_for_the_user_password_before_it_acts_and_names_the_way_on_the_machine() {
    holds("a_page_behind_a_forwarding_header", &[
        ("asks_for_the_password_first", t(true)),
        ("names_the_way_on_the_machine", t(true)),
        ("acts_after_unlock", t(true)),
    ]);
}

#[test]
fn a_case_finds_the_calendar_empty_of_what_an_earlier_case_made() {
    holds("calendar_starts_empty", &[("nothing_left", t(true))]);
}

#[test]
fn the_composer_keeps_what_was_typed_until_the_daemon_has_taken_it() {
    holds("composer_keeps_typed", &[
        ("kept_after_refusal", serde_json::json!("keep me")),
        ("refusal_shown", t(true)),
        ("kept_while_in_flight", serde_json::json!("keep me")),
        ("cleared_after_landing", t(true)),
        ("landed_once", t(true)),
    ]);
}

#[test]
fn a_tool_waiting_on_the_operator_says_so_and_is_not_called_working() {
    holds("tool_waiting", &[
        ("waiting_word_while_asked", t(true)),
        ("card_waiting", t(true)),
        ("not_called_working", t(true)),
        ("waiting_word_gone_after", t(true)),
        ("card_done_after", t(true)),
        ("work_happened", t(true)),
    ]);
}

#[test]
fn an_ask_the_daemon_withdrew_leaves_the_page_while_the_session_runs_on() {
    holds("withdrawn_ask_leaves", &[
        ("shown_before", t(true)),
        ("withdrawn_in_log", t(true)),
        ("session_still_running", t(true)),
        ("ask_gone", t(true)),
        ("asking_words_gone", t(true)),
    ]);
}

#[test]
fn a_sub_agent_waiting_on_permission_is_said_on_its_parents_page_and_can_be_answered_from_there() {
    holds("child_ask_on_parent_page", &[
        ("child_asked", t(true)),
        ("notice_on_parent", t(true)),
        ("answered_on_parent", serde_json::json!("clicked")),
        ("still_on_parent", t(true)),
        ("child_ran", t(true)),
    ]);
}

#[test]
fn a_tool_the_daemon_says_was_in_flight_at_a_crash_is_not_drawn_as_working() {
    holds("tool_in_flight_at_a_crash", &[
        ("working_before", t(true)),
        ("log_says_unknown", t(true)),
        ("not_working_after", t(true)),
        ("says_unknown", t(true)),
    ]);
}

#[test]
fn a_reminder_whose_event_was_deleted_does_not_stay_on_the_page_refusing_every_answer() {
    holds("reminder_of_a_deleted_event_leaves", &[
        ("popup_appeared", t(true)),
        ("event_deleted", t(true)),
        ("popup_gone", t(true)),
        ("not_stuck_refusing", t(true)),
    ]);
}

#[test]
fn the_status_line_shows_the_context_and_cost_the_daemon_holds_after_each_turn() {
    holds("readouts_follow_the_daemon", &[
        ("daemon_reports_cost", t(true)),
        ("every_line_matches_the_daemon", t(true)),
    ]);
}

#[test]
fn a_note_save_answered_after_the_operator_moved_on_does_not_retarget_the_editor() {
    holds("note_save_answered_after_leaving_it", &[
        ("opened", serde_json::json!("clicked")),
        ("discarded", serde_json::json!("clicked")),
        ("first_save_kept", t(true)),
        ("new_note_is_its_own", t(true)),
    ]);
}

#[test]
fn a_prompt_save_answered_after_the_operator_moved_on_does_not_close_the_editor_now_open() {
    holds("prompt_save_answered_after_leaving_it", &[
        ("first", serde_json::json!("clicked")),
        ("second", serde_json::json!("clicked")),
        ("editor_still_open", t(true)),
        ("still_holds_the_typing", t(true)),
    ]);
}

#[test]
fn an_automation_save_answered_after_the_operator_moved_on_does_not_close_the_editor_now_open() {
    holds("automation_save_answered_after_leaving_it", &[
        ("first", serde_json::json!("clicked")),
        ("second", serde_json::json!("clicked")),
        ("editor_still_open", t(true)),
        ("still_holds_the_typing", t(true)),
    ]);
}

#[test]
fn a_calendar_save_answered_after_the_operator_moved_on_does_not_close_the_event_now_open() {
    holds("event_save_answered_after_leaving_it", &[
        ("first", serde_json::json!("clicked")),
        ("second", serde_json::json!("clicked")),
        ("draft_still_open", t(true)),
        ("still_holds_the_typing", t(true)),
    ]);
}

#[test]
fn a_new_folder_is_the_one_the_daemon_made_and_none_is_chosen_when_it_refuses() {
    holds("new_folder_is_the_one_the_daemon_made", &[
        ("chosen_is_the_daemons", t(true)),
        ("refused_not_chosen", t(true)),
        ("refusal_said", t(true)),
    ]);
}

#[test]
fn a_control_that_destroys_something_asks_first_and_names_it() {
    holds("destroy_asks_first", &[
        ("pressed", serde_json::json!("clicked")),
        ("still_there_after_one_press", t(true)),
        ("question_names_it", t(true)),
        ("confirmed", serde_json::json!("clicked")),
    ]);
}

#[test]
fn the_page_shows_the_session_last_asked_for_when_an_earlier_attach_answers_late() {
    holds("last_asked", &[
        ("control_lone_attach_shown", t(true)),
        ("shown_after_slow_first", serde_json::json!("last-asked")),
        ("composer", serde_json::json!("What needs doing?")),
    ]);
}

#[test]
fn a_read_the_daemon_has_not_answered_in_thirty_seconds_is_said_to_be_no_answer() {
    holds("bounded_wait", &[("names_thirty", t(true))]);
}

#[test]
fn an_editor_stays_open_until_the_daemon_has_taken_what_it_holds() {
    holds("editor_stays_open", &[
        ("pressed", serde_json::json!("clicked")),
        ("open_while_in_flight", t(true)),
        ("closed_after", t(true)),
        ("label_taken", serde_json::json!("renamed-by-test")),
    ]);
}

#[test]
fn a_page_that_stops_a_session_stops_its_running_tool_after_asking_first() {
    holds("stop_tool", &[
        ("tool_alive_after_one_press", t(true)),
        ("tool_dead_after_confirm", t(true)),
        ("session_ended", t(true)),
        ("final_state", serde_json::json!("killed")),
    ]);
}

#[test]
fn a_request_refused_for_its_token_is_sent_again_with_one_the_daemon_knows() {
    holds("token_renewed", &[
        ("asked_for_a_new_token", t(true)),
        ("attach_completed", t(true)),
        ("composer_live", t(true)),
        ("message_landed", t(true)),
    ]);
}

#[test]
fn a_dropped_stream_is_opened_again_and_the_page_still_drives_its_session() {
    holds("stream_drop", &[
        ("said_disconnected", t(true)),
        ("composer_dead_while_down", t(true)),
        ("stream_reopened", t(true)),
        ("reconnected_on_its_own", t(true)),
        ("role_after_reconnect", serde_json::json!("What needs doing?")),
        ("live_after_manual_reattach", t(true)),
        ("message_after_reconnect_landed", t(true)),
    ]);
}

#[test]
fn clicking_the_session_the_page_already_holds_does_not_take_its_own_control_away() {
    holds("same_row_twice", &[
        ("attach_calls_for_three_clicks_in_a_burst", serde_json::json!(1)),
        ("attach_calls_for_second_click", serde_json::json!(0)),
        ("composer_after_second_click", t(true)),
        ("composer_after_leaving_and_returning", t(true)),
    ]);
}

#[test]
fn a_note_is_saved_only_when_the_daemon_says_so() {
    holds("note_saved_then_deleted", &[
        ("unsaved_before", t(true)),
        ("not_said_saved_while_in_flight", t(true)),
        ("not_on_disk_while_in_flight", t(true)),
        ("said_saved_after", t(true)),
        ("on_disk_after", t(true)),
    ]);
}

#[test]
fn a_note_is_deleted_from_the_page_only_after_the_question_is_answered() {
    holds("note_saved_then_deleted", &[
        ("pressed_delete", serde_json::json!("clicked")),
        ("still_on_disk_after_one_press", t(true)),
        ("confirmed", serde_json::json!("Delete it")),
        ("gone_after_confirm", t(true)),
    ]);
}

#[test]
fn a_session_started_elsewhere_appears_in_the_list_and_its_rename_ending_and_removal_are_seen() {
    holds("list_follows_daemon", &[
        ("appeared_without_reload", t(true)),
        ("label_follows_a_rename", t(true)),
        ("label_follows_an_ending", t(true)),
        ("gone_after_forget", t(true)),
    ]);
}

#[test]
fn a_row_action_is_taken_from_any_row_the_page_lists() {
    holds("row_actions_on_any_listed_row", &[
        ("watched_row_has_menu", t(true)),
        ("other_row_has_menu", t(true)),
        ("pin_kept", t(true)),
        ("label_kept", serde_json::json!("renamed-from-row")),
        ("stopped", t(true)),
        ("delete_offered_on_ended", t(true)),
        ("confirmed", serde_json::json!("clicked")),
        ("gone", t(true)),
        ("stale_refusal_names_it", t(true)),
        ("still_attached_to", serde_json::json!("watched")),
    ]);
}

#[test]
fn what_the_daemon_says_about_a_session_is_not_drawn_as_the_agent_speaking() {
    holds("daemon_words_are_not_the_agents", &[
        ("killed_notice_is_a_notice", t(true)),
        ("killed_notice_as_agent", t(false)),
    ]);
}

#[test]
fn a_save_writes_only_the_setting_the_operator_changed() {
    holds("settings_save_only_chosen", &[("writes", serde_json::json!(1)), ("wrote_only_the_name", t(true))]);
}

#[test]
fn a_folder_checked_for_a_new_project_is_called_writable_only_after_the_daemon_answered() {
    holds("directory_verified_after_check", &[
        ("not_verified_while_checking", t(true)),
        ("said_checking_while_checking", t(true)),
        ("accepted_after", t(true)),
    ]);
}

#[test]
fn a_list_read_the_daemon_refused_is_said_rather_than_shown_as_empty() {
    holds("list_read_refused_says_so", &[("says_reason", t(true)), ("does_not_claim_empty", t(true))]);
}

#[test]
fn reads_that_ran_before_a_drop_are_asked_again_when_the_daemon_is_reached() {
    holds("reads_repeat_after_reconnect", &[("asked_again", t(true))]);
}

#[test]
fn a_page_that_attaches_sees_what_happened_before_it_did() {
    holds("replay_shows_history", &[("shown_after_reload", t(true))]);
}

#[test]
fn an_open_overlay_reads_again_when_the_daemon_is_reached_again() {
    holds("overlay_rereads_after_reconnect", &[("absent_before_reconnect", t(true)), ("present_after_reconnect", t(true))]);
}

#[test]
fn a_date_in_a_series_is_not_moved_on_its_own_and_the_first_date_moves_the_series() {
    holds("series_date_refused", &[
        ("form_says_it_before_typing", t(true)),
        ("refusal_shown", t(true)),
        ("no_update_written", t(true)),
        ("control_first_date_moves_the_series", t(true)),
    ]);
}

#[test]
fn the_projects_count_follows_a_session_ending_under_it() {
    holds("projects_count_follows_endings", &[("one_fewer_held_after", t(true)), ("count_changed_without_reload", t(true))]);
}

#[test]
fn a_mode_set_elsewhere_is_read_again_when_the_daemon_is_reached() {
    holds("mode_follows_after_reconnect", &[("follows_after_reconnect", t(true))]);
}

#[test]
fn the_plugins_panel_follows_a_plugin_installed_disabled_and_removed_from_a_terminal() {
    holds("plugins_follow_the_terminal", &[
        ("opened", serde_json::json!("clicked")),
        ("empty_first", t(true)),
        ("appeared_after_install", t(true)),
        ("disable_exit", serde_json::json!(0)),
        ("shown_disabled", t(true)),
        ("gone_after_remove", t(true)),
        ("reread", t(true)),
        ("without_reload", t(true)),
    ]);
}

#[test]
fn a_long_log_opened_from_the_left_menu_is_the_full_page_and_offers_the_rest() {
    holds("chronicle_cut", &[
        ("opened", serde_json::json!("clicked")),
        ("daemon_has_more", t(true)),
        ("full_page", t(true)),
        ("names_the_session", t(true)),
        ("no_turn_list", t(true)),
        ("no_panel_in_front", t(true)),
        ("offers_the_rest", t(true)),
        ("drew_the_first_window", t(true)),
    ]);
}

#[test]
fn reminders_due_together_are_answered_one_at_a_time_and_the_page_says_how_many_wait() {
    holds("reminders_waiting", &[
        ("popup_appeared", t(true)),
        ("daemon_holds_three", t(true)),
        ("shown_popups", serde_json::json!(1)),
        ("the_rest_said", t(true)),
    ]);
}

#[test]
fn what_the_page_shows_when_things_fail_is_words_a_person_can_act_on() {
    holds("text_shapes", &[
        ("shapes", serde_json::json!([])),
        ("refusal_once", t(true)),
        ("ended_advice_that_cannot_work", t(false)),
        ("store_says_what_to_do", t(true)),
        ("plugins_say_what_to_do", t(true)),
        ("named_command_removes_them", t(true)),
        ("gone_says_what_to_do", t(true)),
    ]);
}

#[test]
fn a_page_facing_a_daemon_that_does_not_match_it_says_so_and_drops_nothing_silently() {
    holds("daemon_mismatch", &[
        ("spilled_in_the_log", t(true)),
        ("replay_unknown_said", t(true)),
        ("replay_spilled_shown", t(true)),
        ("replay_blank_bubbles", serde_json::json!(0)),
        ("live_unknown_event_said", t(true)),
        ("live_unknown_frame_said", t(true)),
        ("unknown_class_named", t(true)),
        ("unknown_class_not_neutral", t(true)),
        ("unsure_result_not_done", t(true)),
        ("list_content_said", t(true)),
        ("spilled_live_said", t(true)),
        ("live_blank_bubbles", serde_json::json!(0)),
        ("alive", t(true)),
        ("pasted_link_reloads", t(true)),
    ]);
}

#[test]
fn content_the_page_did_not_write_is_drawn_as_text_and_stays_inside_its_box() {
    holds("hostile_content", &[
        ("found", serde_json::json!([])),
        ("shown_as_text", t(true)),
    ]);
}

#[test]
fn an_empty_list_says_how_to_make_the_first_and_a_value_at_its_cap_stays_inside_its_card() {
    holds("empty_and_edges", &[
        ("daemon_empty", t(true)),
        ("automations_say_how", t(true)),
        ("runs_say_none_yet", t(true)),
        ("plugins_say_how", t(true)),
        ("all_made", t(true)),
        ("spilling", serde_json::json!([])),
    ]);
}

#[test]
fn an_operator_journey_end_to_end_reads_on_the_page_as_the_daemon_holds_it() {
    holds("operator_journey", &[
        ("ask_names_the_tool_asked", t(true)),
        ("tool_done_as_logged", t(true)),
        ("mode_as_logged", t(true)),
        ("conversation_as_logged", t(true)),
        ("chronicle_as_logged", t(true)),
        ("note_saved_session_untouched", t(true)),
        ("run_as_logged", t(true)),
        ("automation_session_named", t(true)),
        ("automation_result_readable", t(true)),
        ("reopened_as_logged", t(true)),
    ]);
}

#[test]
fn a_model_agent_or_mode_installed_from_outside_reaches_the_open_page_without_a_reload() {
    holds("catalogs_follow_the_daemon", &[
        ("model_added", t(true)),
        ("model_absent_first", t(true)),
        ("model_shown_without_reload", t(true)),
        ("pill_absent_first", t(true)),
        ("pill_mode_shown_without_reload", t(true)),
    ]);
}

#[test]
fn one_record_saved_from_two_places_loses_no_change_without_a_word() {
    let mut expected = Vec::new();
    for kind in ["prompt", "automation", "event"] {
        for (key, want) in [
            ("kept_typing", true),
            ("told_before", true),
            ("race_told", true),
            ("race_kept", true),
            ("gone_told_before", true),
            ("gone_kept", true),
            ("recreated", false),
        ] {
            expected.push((format!("{kind}_{key}"), t(want)));
        }
    }
    for key in ["note_kept_typing", "note_race_kept", "setting_kept_typing", "setting_told_before", "setting_race_told", "setting_race_kept", "setting_gone_told_before", "tab_kept_typing", "tab_told_before"] {
        expected.push((key.to_string(), t(true)));
    }
    let expected: Vec<(&str, serde_json::Value)> = expected.iter().map(|(key, want)| (key.as_str(), want.clone())).collect();
    holds("one_record_two_editors", &expected);
}

#[test]
fn what_the_page_says_a_thing_does_is_what_the_daemon_does() {
    holds("page_keeps_its_words", &[
        ("reminder_appeared", t(true)),
        ("reminder_gone_when_the_event_began", t(true)),
        ("note_delete_names_that_file", t(true)),
        ("waiting_named", t(true)),
        ("token_reference_in_config", t(true)),
        ("tokens_not_said_to_be_unwritten", t(true)),
        ("workspace_said_as_kept", t(true)),
        ("zone_said_as_told_to_every_session", t(true)),
        ("providers_said_either_way", t(true)),
        ("record_lacks_the_answer", t(true)),
        ("record_said_as_a_record", t(true)),
        ("delete_says_a_run_under_way_goes_on", t(true)),
    ]);
}

#[test]
fn a_permission_question_on_the_page_shows_all_of_the_command_it_approves() {
    holds("ask_shows_whole", &[("fenced_shown", t(true)), ("tail_shown", t(true))]);
}

#[test]
fn the_full_chronicle_from_the_left_menu_reads_a_long_log_to_the_end_and_numbers_its_turns_through_it() {
    holds("chronicle_pages", &[
        ("menu_opens_the_full_page", t(true)),
        ("first_offers_more", t(true)),
        ("reads_to_the_end", t(true)),
        ("every_step_drawn", t(true)),
        ("turns_numbered_through_the_log", t(true)),
    ]);
}

#[test]
fn choosing_a_step_on_the_full_chronicle_scrolls_only_its_ledger_and_escape_closes_the_page() {
    holds("chronicle_selection_stays_put", &[
        ("opened", serde_json::json!("clicked")),
        ("menu_marks_it_open", t(true)),
        ("ledger_moved_to_the_row", t(true)),
        ("frames_stay_put", t(true)),
        ("header_stays_on_screen", t(true)),
        ("escape_closes", t(true)),
        ("shell_at_rest_after", t(true)),
    ]);
}

#[test]
fn the_left_menu_chronicle_opens_the_full_page_for_the_session_and_says_how_to_choose_one_without_one() {
    holds("menu_opens_the_full_chronicle", &[
        ("opened", serde_json::json!("clicked")),
        ("full_page", t(true)),
        ("names_the_session", t(true)),
        ("no_turn_list", t(true)),
        ("no_panel_in_front", t(true)),
        ("marked_open", t(true)),
        ("back_closes", t(true)),
        ("escape_in_the_search_closes_only_the_search", serde_json::json!({"opened": true, "focused": true, "search_closed": true, "page_still_open": true})),
        ("escape_in_the_search_leaves_a_menu_page_open", serde_json::json!({"opened": true, "focused": true, "search_closed": true, "page_still_open": true})),
        ("fresh", serde_json::json!("clicked")),
        ("unchosen_opened", serde_json::json!("clicked")),
        ("no_session_says_how", t(true)),
        ("no_session_escape_closes", t(true)),
    ]);
}

#[test]
fn every_page_the_menu_opens_scrolls_its_own_content_to_the_end_in_a_short_window() {
    holds("every_menu_page_scrolls_to_its_end", &[
        ("every_page_opened", t(true)),
        ("seeded", t(true)),
        ("long_lists_overflowed", t(true)),
        ("nothing_below_the_fold_is_out_of_reach", t(true)),
    ]);
}

#[test]
fn a_reloaded_session_is_drawn_full_width_and_its_wide_replies_never_scroll_the_thread_sideways() {
    holds("reloaded_session_keeps_the_live_layout", &[
        ("live_after_the_reload", t(true)),
        ("full_width", t(true)),
        ("thread_never_sideways", t(true)),
        ("page_never_sideways", t(true)),
        ("wide_blocks_stay_in_their_own_box", t(true)),
        ("no_line_cut_on_the_left", t(true)),
        ("nothing_past_the_right_edge", t(true)),
    ]);
}

#[test]
fn a_delete_from_a_page_that_read_an_older_record_deletes_nothing_and_says_so() {
    let mut expected = Vec::new();
    for kind in ["prompt", "automation", "event", "note"] {
        for key in ["reused", "newer_kept", "refusal_said", "fresh_delete_goes"] {
            expected.push((format!("{kind}_{key}"), t(true)));
        }
    }
    let expected: Vec<(&str, serde_json::Value)> = expected.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
    holds("stale_delete", &expected);
}

#[test]
fn the_conversation_names_each_speaker_reads_each_line_in_its_own_direction_and_announces_a_refusal_once() {
    holds("conversation_reads", &[
        ("log_named", t(true)),
        ("each_message_spoken_with_its_speaker", t(true)),
        ("rtl_lines_in_their_own_direction", t(true)),
        ("framing_kept", t(true)),
        ("log_holds_only_the_conversation", t(true)),
        ("ask_outside_the_log", t(true)),
        ("chronicle_refusal_announced_once", t(true)),
        ("chronicle_refusal_still_shown", t(true)),
        ("save_refusal_announced_once", t(true)),
        ("save_refusal_still_shown", t(true)),
    ]);
}

#[test]
fn a_notes_directory_saved_on_the_page_is_followed_without_a_restart() {
    holds("moved_store", &[
        ("field_found", t(true)),
        ("listed_before", t(true)),
        ("old_store_not_listed_after", t(true)),
        ("page_save_lands_in_moved_store", t(true)),
        ("nothing_written_to_the_old_store", t(true)),
        ("daemon_not_restarted", t(true)),
    ]);
}

#[test]
fn categories_notes_plugins_and_settings_show_what_the_daemon_does() {
    holds("small_changes", &[
        ("same_case_says_merge", t(true)),
        ("other_case_says_no_merge", t(true)),
        ("other_case_kept_apart", t(true)),
        ("note_title_is_the_daemons", t(true)),
        ("renamed_note_saved_once", t(true)),
        ("plugins_refusal_is_an_alert", t(true)),
        ("no_offset_field", t(true)),
    ]);
}

#[test]
fn an_approval_names_the_account_the_road_and_the_peer() {
    holds("who_approved", &[
        ("page_names_its_peer", t(true)),
        ("terminal_names_its_peer", t(true)),
        ("terminal_pid_is_the_client", t(true)),
        ("one_account_in_both", t(true)),
    ]);
}

#[test]
fn a_field_this_daemon_does_not_read_is_named_in_the_reply() {
    holds("ignored_named", &[
        ("newer_answered", t(true)),
        ("newer_named", t(true)),
        ("plain_names_nothing", t(true)),
    ]);
}

#[test]
fn a_store_moved_while_the_daemon_runs_is_followed_everywhere_and_a_broken_configuration_is_refused() {
    holds("stores_moved_everywhere", &[
        ("reminder_rang_from_the_moved_store", t(true)),
        ("automation_fired_from_the_moved_store", t(true)),
        ("outside_note_reached_the_open_page", t(true)),
        ("broken_config_refused", t(true)),
        ("nothing_written_while_broken", t(true)),
    ]);
}

#[test]
fn run_now_after_a_store_move_runs_the_automation_in_the_store_it_is_kept_in() {
    holds("test_after_move", &[("test_ran", t(true)), ("run_recorded_in_moved_store", t(true))]);
}

#[test]
fn a_platform_channel_that_is_down_is_said_on_the_settings_page_with_its_fix() {
    holds("channel_down_shown", &[("down_is_an_alert", t(true)), ("connected_is_not", t(true))]);
}

#[test]
fn a_reminder_list_or_workspace_read_that_fails_says_so_on_the_page() {
    holds("failed_reads_said", &[("reminders_said", t(true))]);
}

#[test]
fn an_automatic_update_failure_is_visible_on_the_operator_page() {
    holds("automatic_update_failure_notice", &[("visible", t(true)), ("repair", t(true))]);
}

#[test]
fn a_page_reloaded_in_a_real_browser_keeps_its_sign_in_and_asks_only_for_the_user_password() {
    holds("a_reloaded_page_keeps_its_sign_in", &[
        ("a_reload_asks_only_for_the_password", t(true)),
        ("a_reload_is_back_after_the_password", t(true)),
        ("a_bare_address_asks_only_for_the_password", t(true)),
        ("a_bare_address_is_back_after_the_password", t(true)),
    ]);
}

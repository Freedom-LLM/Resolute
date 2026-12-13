#[path = "common/processes.rs"]
mod processes;

use std::process::{Command, Stdio};

fn page_case(name: &str) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors().nth(2).expect("the repository root");
    let compiler = root.join("dashboard/node_modules/typescript");
    assert!(
        compiler.is_dir(),
        "{} is not there, and the page harness compiles the page with it. \
         crates/resolute/ops/build-dashboard.sh installs what the page needs.",
        compiler.display()
    );
    let held = processes::Owned::adopt(
        Command::new("timeout")
            .args(["--kill-after=2", "600", "node", "dashboard/tests/projects.cjs", name])
            .current_dir(root).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().expect("the project page harness starts"),
    );
    let output = held.output().expect("the project page harness finishes");
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{name}: {said}{}", String::from_utf8_lossy(&output.stderr));
    assert!(said.contains(&format!("PASS {name}:")), "{name} finished without saying what it measured: {said}");
    let mut read = 0;
    for line in said.lines().filter_map(|line| line.strip_prefix("SENT ")) {
        let sent: serde_json::Value = serde_json::from_str(line).expect("the page sent JSON");
        let message = resolute::daemon::protocol::ClientMessage::parse(line)
            .unwrap_or_else(|why| panic!("{name}: the page sent {line} and the daemon cannot read it: {why}"));
        let unread = resolute::daemon::protocol::fields_not_read(line);
        assert!(unread.is_empty(), "{name}: the page sent {line} and the daemon does not read {unread:?}");
        if let Some((action, _, args)) = message.project_action()
            && ["add", "assign", "check", "note"].contains(&action) {
                resolute::projects::action_from_args(action, args)
                    .unwrap_or_else(|why| panic!("{name}: the page sent {line} and the daemon refuses its shape: {why}"));
            }
        assert!(sent.get("by").is_none(), "{name}: the page sent {line}, which names who did it");
        read += 1;
    }
    println!("{said}\n{name}: {read} message(s) the page sent, each read by the daemon");
}

#[test]
fn a_board_that_lost_records_names_them_and_the_repair_on_the_page_and_the_list() {
    page_case("missingrecords");
}

#[test]
fn a_board_the_daemon_refused_names_its_project() {
    page_case("refusedNamed");
}

#[test]
fn a_project_definition_that_does_not_load_is_said_on_the_board_and_the_list() {
    page_case("definitionunread");
}

#[test]
fn a_phone_sees_the_whole_project_page_and_words_in_the_ring_fit_it() {
    page_case("phone");
}

#[test]
fn the_report_the_project_page_opens_is_scrolled_into_view_by_its_own_box_and_no_page_scrolls_its_frames() {
    page_case("staysput");
}

#[test]
fn a_record_of_coordinators_the_daemon_could_not_read_is_said_on_the_board_and_ask_is_not_offered() {
    page_case("coordinatorfile");
}

#[test]
fn a_moved_project_is_moved_or_missing_with_the_move_and_an_unwritable_folder_is_not_accepted() {
    page_case("missingfolder");
}

#[test]
fn remove_says_before_it_is_confirmed_that_it_deletes_the_share_and_after_it_whether_it_did() {
    page_case("removeshare");
}

#[test]
fn a_copy_of_a_project_in_place_is_a_copy_never_a_project_and_a_new_project_of_it_asks_a_name() {
    page_case("copyrows");
}

#[test]
fn a_project_held_for_the_operator_is_shown_and_accept_asks_the_user_password_and_sends_the_identity_the_page_showed() {
    page_case("heldaccept");
}

#[test]
fn a_move_goes_by_the_id_with_the_user_password_says_each_refusal_and_lists_what_to_grant_again() {
    page_case("moveflow");
    assert_eq!(
        resolute::daemon::levels::level_needed(&resolute::daemon::protocol::ClientMessage::ProjectMove { project_path: "/p".into(), to: "/q".into(), password: "typed".into() }),
        resolute::daemon::levels::Level::Admin,
        "a page below admin can move a project"
    );
}

#[test]
fn while_the_daemon_holds_the_move_a_moved_project_says_why_and_offers_no_move() {
    page_case("moveheld");
}

#[test]
fn each_project_row_and_its_actions_go_by_the_project_id() {
    page_case("rowsbyid");
}

#[test]
fn a_list_of_projects_the_daemon_could_not_read_is_said_on_the_projects_page() {
    page_case("projectsfile");
}

#[test]
fn a_session_the_daemon_would_not_start_in_a_new_project_is_said_on_its_page() {
    page_case("startrefused");
}

#[test]
fn a_card_with_no_check_says_why_it_cannot_be_added() {
    page_case("cardneedscheck");
}

#[test]
fn a_project_is_named_by_its_definition_on_its_card_and_its_page() {
    page_case("projectnames");
}

#[test]
fn the_project_page_says_a_sessions_state_in_words() {
    page_case("statesaid");
}

#[test]
fn the_project_page_lays_out_the_board_as_the_daemon_derived_it_and_reads_no_field_outside_the_contract() {
    page_case("layout");
}

#[test]
fn answering_from_the_project_page_opens_the_session_before_the_decision_is_sent() {
    page_case("opensfirst");
}

#[test]
fn the_page_says_how_a_coordinator_starts_and_makes_an_open_session_one() {
    page_case("coordinatorrole");
}

#[test]
fn the_header_says_the_sessions_open_and_what_each_is_doing() {
    page_case("workingcount");
}

#[test]
fn a_safety_question_on_the_project_page_is_plain_and_a_destructive_one_asks_the_user_password() {
    page_case("safetyasks");
}

#[test]
fn the_project_page_offers_a_grant_for_the_session_only_on_a_page_at_admin() {
    page_case("sessiongrant");
}

#[test]
fn adopting_a_folder_with_a_template_says_which_folders_it_adds() {
    page_case("templatefolders");
}

#[test]
fn the_board_is_drawn_by_goal_by_owner_and_by_time() {
    page_case("lenses");
}

#[test]
fn what_needs_you_answers_in_one_click_and_the_composer_sends_the_contract_messages() {
    page_case("actions");
}

#[test]
fn a_card_a_goal_and_each_where_we_are_card_open_their_own_full_report() {
    page_case("reports");
}

#[test]
fn a_project_changed_notification_rereads_this_board_and_no_other() {
    page_case("changed");
}

#[test]
fn a_board_the_daemon_refuses_is_said_in_its_own_words() {
    page_case("refused");
}

#[test]
fn the_project_page_ships_its_fonts_and_draws_glass_and_border_glow() {
    page_case("look");
}

#[test]
fn a_stopped_session_is_red_a_loose_question_holds_nothing_a_dropped_goal_is_gone_and_only_the_operator_answers() {
    page_case("rules");
}

#[test]
fn a_capped_unreadable_list_and_a_field_the_daemon_did_not_read_are_said() {
    page_case("replies");
}

#[test]
fn a_new_project_takes_a_name_or_a_folder_and_a_template_and_opens_its_page() {
    page_case("create");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors().nth(2).expect("the repository root");
    let form = std::fs::read_to_string(root.join("dashboard/src/components/NewProject.tsx")).expect("the new project form");
    let entry = regex::Regex::new(r"\{ id: '([a-z]+)', label: '[^']*', line: '([^']*)', folders: \[([^\]]*)\] \}").expect("the template pattern");
    let offered: Vec<(String, String, String)> = entry.captures_iter(&form).map(|held| (held[1].to_string(), held[2].to_string(), held[3].to_string())).collect();
    let named: Vec<&str> = resolute::projects::Template::ALL.iter().map(|(name, _)| *name).collect();
    assert_eq!(offered.iter().map(|(id, _, _)| id.as_str()).collect::<Vec<_>>(), named, "the form offers templates the daemon does not take, or leaves one out");
    let scratch = resolute::storage::scratch::root().join(format!("new-project-templates-{}", std::process::id()));
    let folder = scratch.join("Projects");
    std::fs::create_dir_all(&folder).expect("a projects folder");
    let folder_named = regex::Regex::new(r"([a-z]+)/").expect("folder pattern");
    for ((id, line, adds), (name, template)) in offered.iter().zip(resolute::projects::Template::ALL) {
        let (made, created) = resolute::projects::create_project(&scratch.join("data"), &folder, Some(&format!("from-{name}")), None, *template)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        assert!(created, "{name}: a fresh name was not created");
        let mut folders: Vec<String> = std::fs::read_dir(&made).expect("the project folder")
            .filter_map(Result::ok)
            .filter(|held| held.path().is_dir())
            .map(|held| held.file_name().to_string_lossy().to_string())
            .filter(|held| !held.starts_with('.'))
            .collect();
        folders.sort();
        let said: Vec<String> = folder_named.captures_iter(line).map(|held| held[1].to_string()).collect();
        let mut said_sorted = said.clone();
        said_sorted.sort();
        assert_eq!(said_sorted, folders, "{id}: the form says \"{line}\" and the daemon made {folders:?}");
        let mut listed: Vec<String> = folder_named.captures_iter(adds).map(|held| held[1].to_string()).collect();
        listed.sort();
        assert_eq!(listed, folders, "{id}: adopting a folder is said to add [{adds}] and the daemon made {folders:?}");
        println!("template {id}: the form says \"{line}\", the daemon made {folders:?}");
    }
    std::fs::remove_dir_all(&scratch).expect("the scratch goes");
}

#[test]
fn the_log_tab_lists_the_project_log_newest_first_and_pages_back() {
    page_case("logtab");
}

#[test]
fn a_new_project_says_its_board_is_empty_rather_than_counting_nothing() {
    page_case("empty");
}

#[test]
fn a_card_is_assigned_from_its_report_and_a_refusal_is_said_beside_the_control() {
    page_case("assign");
}

#[test]
fn each_check_passes_or_unpasses_with_its_proof_from_the_card() {
    page_case("checks");
}

#[test]
fn a_card_or_a_goal_is_dropped_only_after_a_confirmation_that_says_what_goes_with_it() {
    page_case("drop");
}

#[test]
fn what_the_operator_wants_done_goes_to_the_coordinator_and_the_page_says_so() {
    page_case("coordinator");
}

#[test]
fn a_permission_in_the_inbox_is_answered_in_place_with_the_session_prompt_and_a_refusal_is_said() {
    page_case("hostile");
}

#[test]
fn a_long_option_or_question_is_clamped_with_the_whole_text_one_click_away_and_no_two_buttons_read_the_same() {
    page_case("options");
}

#[test]
fn accept_shows_the_text_of_the_check_it_passes() {
    page_case("accept");
}

#[test]
fn every_name_is_marked_agent_or_person_and_the_daemons_own_record_is_drawn_as_resolute() {
    page_case("kinds");
}

#[test]
fn a_card_report_lists_the_files_its_sessions_wrote() {
    page_case("files");
}

#[test]
fn the_advanced_tab_reads_and_sets_what_the_project_may_set_and_says_a_refusal_beside_it() {
    page_case("advanced");
}

#[test]
fn the_coordinators_state_is_said_in_the_header_and_after_an_ask() {
    page_case("coordinatorStates");
}

#[test]
fn a_change_to_the_sessions_rereads_the_board_so_the_coordinator_state_is_current() {
    page_case("sessionsMoved");
}

#[test]
fn the_coordinators_change_is_drawn_from_the_daemons_frame_and_the_page_does_not_poll() {
    page_case("recheck");
}

#[test]
fn each_shift_author_is_marked_agent_or_person_in_the_time_lens_and_last_time() {
    page_case("authors");
}

#[test]
fn the_page_harness_renders_as_react_would_and_refuses_an_ambiguous_button() {
    page_case("renderer");
}

#[test]
fn a_card_percent_floors_as_every_percent_the_daemon_sends_does() {
    page_case("percent");
}

#[test]
fn an_open_card_is_read_again_when_the_board_changes_so_pass_and_assign_act_on_it_as_it_now_is() {
    page_case("cardfresh");
}

#[test]
fn a_permission_whose_item_carries_no_confirm_field_is_offered_no_grant_for_the_session() {
    page_case("absentconfirm");
}

#[test]
fn a_finished_board_does_not_forecast_another_shift() { page_case("finished"); }

#[test]
fn a_board_reply_missing_a_part_the_page_draws_is_said_to_be_incomplete() { page_case("partialboard"); }

#[test]
fn each_project_is_a_card_with_its_board_its_sessions_and_its_template_and_an_empty_list_invites_the_first() {
    page_case("projectcards");
}

#[test]
fn a_new_project_says_what_it_creates_and_can_start_a_session_at_once() {
    page_case("createstart");
}

#[test]
fn close_remove_and_delete_say_what_they_touch_and_delete_waits_for_the_typed_name() {
    page_case("lifecycle");
}

#[test]
fn a_goal_and_a_card_each_have_their_own_form_and_an_empty_board_offers_the_first_goal() {
    page_case("goalform");
}

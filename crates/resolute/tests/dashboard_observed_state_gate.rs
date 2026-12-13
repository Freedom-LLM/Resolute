#[path = "common/processes.rs"]
mod processes;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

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
            .args(["--kill-after=2", "600", "node", "dashboard/tests/observed-state.cjs", name])
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn().expect("the page behavior harness starts"),
    );
    let result = held.output().expect("the page behavior harness finishes");
    assert!(result.status.success(), "{name}: {}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    println!("{}", String::from_utf8_lossy(&result.stdout));
}

#[test]
fn a_file_attached_before_any_session_exists_is_held_and_kept_by_the_session_the_first_message_starts() {
    page_case("splashfiles");
}

#[test]
fn the_status_line_shows_the_live_token_rate_as_the_daemon_counted_it() {
    page_case("tokenrate");
}

#[test]
fn every_part_of_the_status_line_is_an_item_carrying_its_own_separator() {
    page_case("statusdots");
}

#[test]
fn every_count_the_page_prints_agrees_with_its_noun() {
    page_case("countsagree");
}

#[test]
fn at_phone_width_the_notes_folder_chips_take_their_own_row() {
    page_case("phonechips");
}

#[test]
fn at_phone_width_the_status_line_takes_its_own_row_and_draws_nothing_over_the_mode_pill() {
    page_case("phonestatus");
}

#[test]
fn a_silent_stream_reports_loss_but_intentional_cleanup_does_not() {
    page_case("silence");
}

#[test]
fn the_reason_a_page_is_disconnected_is_on_the_page() {
    page_case("status");
}

#[test]
fn a_disconnected_composer_keeps_the_draft_and_refuses_to_send() {
    page_case("composer");
}

#[test]
fn the_composer_receives_the_applications_observed_connection() {
    page_case("connection");
}

#[test]
fn reading_a_model_registry_reports_configuration_not_readiness() {
    page_case("model");
}

#[test]
fn the_rail_names_the_sessions_the_daemon_could_not_read_and_does_not_call_its_list_whole() {
    page_case("rail");
}

#[test]
fn the_projects_view_names_the_sessions_the_daemon_could_not_read_and_does_not_call_a_count_whole() {
    page_case("projects");
}

#[test]
fn the_model_picker_names_the_models_the_daemon_could_not_read() {
    page_case("models");
}

#[test]
fn a_page_of_automation_runs_is_not_read_as_every_run() {
    page_case("runs");
}

#[test]
fn the_mode_pickers_name_the_modes_the_daemon_could_not_load() {
    page_case("modes");
}

#[test]
fn a_question_from_a_session_the_page_moved_away_from_reaches_the_banner() {
    page_case("detachedasks");
}

#[test]
fn a_run_stopped_on_a_question_is_said_in_words() {
    page_case("runwords");
}

#[test]
fn the_rail_marks_the_session_that_waits_on_the_operator() {
    page_case("waitsonyou");
}

#[test]
fn a_sessions_state_is_said_in_words_not_as_its_code() {
    page_case("statesaid");
}

#[test]
fn a_failed_session_says_when_its_backend_was_never_reached_or_its_model_is_not_configured() {
    page_case("failedwhy");
}

#[test]
fn an_ask_for_a_call_that_names_no_path_is_worded_in_plain_punctuation() {
    page_case("noscopewords");
}

#[test]
fn a_sessions_last_activity_is_said_as_a_time_not_a_raw_timestamp() {
    page_case("projecttimes");
}

#[test]
fn a_permission_ask_carries_the_breakdown_and_opening_it_answers_nothing() {
    page_case("ask");
}

#[test]
fn what_a_session_grant_covers_shows_its_hidden_characters_marked_on_the_page() {
    page_case("scopemarked");
}

#[test]
fn an_ask_offers_a_grant_for_the_session_only_where_the_page_may_grant_it() {
    page_case("sessiongrant");
}

#[test]
fn a_folder_question_names_its_folder_once_and_offers_only_what_the_page_may_answer() {
    page_case("foldergrant");
}

#[test]
fn the_grants_panel_lists_the_grants_saved_for_every_session_and_where_they_came_from() {
    page_case("savedgrants");
}

#[test]
fn the_page_takes_a_scope_as_a_folder_question_exactly_where_the_daemon_does() {
    page_case("folderscope");
}

#[test]
fn a_question_at_every_page_level_names_only_the_answers_its_buttons_offer() {
    page_case("askwords");
}

#[test]
fn a_waiver_and_a_typed_confirmation_are_headed_as_the_terminal_heads_them() {
    page_case("askheadings");
}

#[test]
fn the_page_and_the_terminal_answer_and_describe_a_waiver_in_the_same_words() {
    page_case("samewords");
}

#[test]
fn leaving_a_session_keeps_on_the_page_a_question_it_still_waits_on() {
    page_case("detachrereads");
}

#[test]
fn a_decision_the_page_puts_says_what_the_terminal_says_and_what_it_did() {
    page_case("decisions");
}

#[test]
fn a_provider_check_says_which_endpoint_answered() {
    page_case("reach");
}

#[test]
fn new_session_opens_a_blank_chat_and_typing_starts_the_session() {
    page_case("newsession");
}

#[test]
fn a_live_session_shows_the_agent_it_runs_as() {
    page_case("runningas");
}

#[test]
fn a_live_session_shows_what_the_terminal_status_bar_shows() {
    page_case("sessionstatus");
}

#[test]
fn what_a_session_says_reaches_the_page_in_order_with_its_events() {
    page_case("heardsaid");
}

#[test]
fn the_status_line_shows_the_context_and_cost_the_terminal_bar_shows() {
    page_case("readouts");
}

#[test]
fn an_idle_dashboard_stream_answers_within_the_pages_silence_bound() {
    let home = resolute::storage::scratch::root().join(format!("dashboard-heartbeat-{}-{:?}", std::process::id(), std::thread::current().id()));
    std::fs::create_dir_all(&home).expect("a home for the surface");
    processes::scratch_until_thread_exit(home.clone());
    let layout = resolute::storage::Layout::at(&home);
    let registry = resolute::daemon::registry::Registry::new(home.clone(), resolute::daemon::perm::Broker::new());
    let mcp = Arc::new(resolute::mcp::listen::Control::new(registry.clone(), resolute::storage::Layout::at(&home), resolute::mcp::provider::Settings::default(), resolute::storage::perms::Policy::default()));
    let stores = Arc::new(resolute::storage::stores::Roots::under_home(&layout));
    stores.ensure().expect("the stores");
    let launch = resolute::daemon::browser::mint().expect("a launch token");
    let surface = Arc::new(resolute::daemon::browser::Surface {
        registry, mcp, stores,
        policy: resolute::storage::perms::Policy::default(),
        access: Arc::new(resolute::daemon::browser::Access::new(launch.clone(), resolute::daemon::browser::UNREACHED_GRACE)),
    });
    let token = surface.access.exchange_launch_token(&launch, String::new()).expect("an authorized browser");
    surface.access.find(&token).expect("the page just signed in").unlock_this_page();
    let log = Arc::new(resolute::daemon::log::DaemonLog::open(&home.join("daemon.log"), false).expect("a log"));
    let server = resolute::daemon::dashboard::serve("127.0.0.1", Some(0), log, Some(surface)).expect("the dashboard listens");
    let mut stream = TcpStream::connect(("127.0.0.1", server.port)).expect("connect");
    stream.set_read_timeout(Some(Duration::from_secs(3))).expect("a bounded read");
    write!(stream, "GET /api/stream HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-Resolute-Token: {token}\r\n\r\n", server.port).expect("request the stream");
    let mut reader = BufReader::new(stream);
    let mut header = String::new();
    for _ in 0..20 {
        let mut line = String::new();
        reader.read_line(&mut line).expect("the response headers arrive");
        header.push_str(&line);
        if line == "\r\n" { break; }
    }
    assert!(header.starts_with("HTTP/1.1 200 OK"), "{header}");
    let start = Instant::now();
    for _ in 0..2 {
        let mut heartbeat = [0];
        reader.read_exact(&mut heartbeat).expect("an idle stream must send a heartbeat before three seconds of silence");
        assert_eq!(heartbeat, [b'\n']);
    }
    assert!(start.elapsed() < Duration::from_secs(3), "two one-second heartbeats took {:?}", start.elapsed());
    println!("two heartbeats arrived in {:?}", start.elapsed());
}

#[test]
fn a_stub_the_page_has_outgrown_is_refused_by_name_at_load() {
    page_case("stubs");
}

#[test]
fn a_queued_start_a_kept_save_and_a_refused_run_are_drawn_as_the_daemon_answered() {
    page_case("outcomes");
}

#[test]
fn a_session_waiting_on_the_operators_answer_is_not_drawn_as_working() {
    page_case("asking");
}

#[test]
fn the_page_draws_no_success_pause_mode_duration_reminder_or_count_the_daemon_did_not_say() {
    page_case("unsaid");
}

#[test]
fn the_working_timer_counts_from_when_the_daemon_says_the_state_began() {
    page_case("statesecs");
}

#[test]
fn a_live_session_lists_the_grants_its_log_records_and_revokes_them_by_id() {
    page_case("grants");
}

#[test]
fn the_answer_to_a_secret_question_is_typed_masked_and_kept_nowhere_on_the_page() {
    page_case("secret");
}

#[test]
fn a_page_that_is_asked_a_question_answers_it_and_can_leave_it() {
    page_case("answering");
}

#[test]
fn a_read_only_watcher_sees_the_status_line_and_the_grants_the_session_holds() {
    page_case("watcher");
}

#[test]
fn a_session_s_last_words_are_drawn_once_and_a_close_that_says_more_is_drawn_after_them() {
    page_case("parting");
}

#[test]
fn a_call_waiting_for_a_tool_slot_is_drawn_as_queued() {
    page_case("queued");
}

#[test]
fn a_reused_call_id_puts_each_result_on_its_own_card() {
    page_case("reused");
}

#[test]
fn each_run_state_the_daemon_records_has_its_own_dot_and_the_run_says_why_it_ended() {
    page_case("rundots");
}

#[test]
fn an_ended_sessions_status_line_says_how_its_log_ended_and_not_that_it_could_not_be_read() {
    page_case("endedstatus");
}

#[test]
fn a_question_the_session_asked_is_not_left_standing_after_the_session_is_gone() {
    page_case("askingended");
}

#[test]
fn a_run_time_is_shown_on_the_utc_clock_the_cli_and_the_log_use() {
    page_case("runszone");
}

#[test]
fn a_mode_switch_the_daemon_half_did_is_shown_as_the_daemon_holds_it() {
    page_case("modepartial");
}

#[test]
fn a_session_that_ended_offers_no_revoke_the_daemon_would_refuse() {
    page_case("grantsended");
}

#[test]
fn an_event_moves_by_a_date_field_in_its_edit_form() {
    page_case("eventDate");
}

#[test]
fn neither_settings_nor_the_rail_carries_the_license_paragraph() {
    page_case("source");
}

#[test]
fn a_waiver_says_what_a_yes_does_and_that_each_run_is_still_asked_about() {
    page_case("waiver");
}

#[test]
fn a_permission_question_shows_the_whole_command_fenced_and_marks_what_would_mislead() {
    page_case("whole");
}

#[test]
fn a_field_the_daemon_did_not_read_is_named_and_a_slow_answer_does_not_invite_a_second_send() {
    page_case("ignoredfields");
}

#[test]
fn an_ask_the_daemon_no_longer_holds_leaves_the_page_when_it_attaches_again() {
    page_case("askreplay");
}

#[test]
fn a_command_in_the_refusal_a_page_is_given_is_shown_as_code() {
    page_case("refusedcode");
}

#[test]
fn a_session_that_ends_while_it_is_watched_says_it_ended_and_how() {
    page_case("endedwhilewatched");
}

#[test]
fn where_the_session_history_meets_the_live_feed_each_event_is_drawn_once() {
    page_case("seam");
}

#[test]
fn a_reopened_stream_reads_the_session_history_only_after_the_live_feed_is_re_attached() {
    page_case("reattach");
}

#[test]
fn an_answer_carries_back_the_number_of_the_question_it_was_typed_for() {
    page_case("answerid");
}

#[test]
fn a_reopened_stream_whose_re_attach_is_refused_still_reads_every_view_again() {
    page_case("reattachrefused");
}

#[test]
fn while_the_agent_works_the_composer_stops_the_turn_and_not_the_session() {
    page_case("turnstop");
}

#[test]
fn the_rail_light_says_working_or_waiting_for_you_from_the_open_session() {
    page_case("light");
}

#[test]
fn a_message_sent_mid_turn_shows_at_once_as_queued_and_once_only() {
    page_case("queuedmark");
}

#[test]
fn a_note_the_operator_did_not_type_is_never_drawn_as_theirs() {
    page_case("notesfrom");
}

#[test]
fn a_watching_page_names_who_holds_control_and_takes_it_in_one_click() {
    page_case("takecontrol");
}

#[test]
fn answering_one_question_never_erases_a_newer_one_for_the_same_session() {
    page_case("answeredkeepsnext");
}

#[test]
fn an_answer_given_on_this_page_is_never_drawn_as_settled_elsewhere_when_the_daemon_reports_it_twice() {
    page_case("ownanswertwice");
}

#[test]
fn an_agent_reply_is_rendered_as_markdown_and_the_operators_message_is_shown_as_typed() {
    page_case("agentmarkdown");
}

#[test]
fn what_an_agent_wrote_on_the_calendar_or_as_a_sessions_first_words_is_said_to_be_its() {
    page_case("agentwritten");
}

#[test]
fn an_askuser_question_is_drawn_once_at_reading_size_with_each_choice_once_as_its_button() {
    page_case("askuser");
}

#[test]
fn words_the_model_an_mcp_server_or_a_hook_said_are_drawn_with_their_own_speaker_not_as_resolutes() {
    page_case("voices");
}

#[test]
fn rebel_mode_is_in_the_mode_pill_draws_its_card_and_cheer_turns_the_chat_box_red_and_is_offered_on_every_permission_question() {
    page_case("rebelui");
}

#[test]
fn the_line_under_a_session_name_is_its_date_month_day_year_with_no_time() {
    page_case("sessiondate");
}

#[test]
fn the_page_never_scrolls_past_the_sidebar_and_the_conversation_is_the_one_scroller() {
    page_case("onescroll");
}

#[test]
fn files_go_both_ways_an_offered_file_shows_inline_with_a_download_and_a_pasted_or_dropped_file_reaches_the_agent() {
    page_case("files");
}

#[test]
fn no_queued_mark_outlives_its_turn_and_a_message_not_sent_is_not_drawn_as_waiting() {
    page_case("queuedrains");
}

#[test]
fn a_refused_send_or_an_error_frame_mid_turn_keeps_stop_and_the_working_light() {
    page_case("stopstays");
}

#[test]
fn a_session_a_program_holds_is_said_so_and_a_page_at_write_may_take_it() {
    page_case("takeprogram");
}

#[test]
fn the_chat_links_each_message_tool_card_and_permission_prompt_to_its_chronicle_step() {
    page_case("chroniclelinks");
}

#[test]
fn every_line_from_resolute_is_a_card_headed_resolute_in_its_own_color() {
    page_case("resolutecard");
}

#[test]
fn a_session_opened_with_a_conversation_is_drawn_full_width_from_its_first_render() {
    page_case("reloadedlive");
}

#[test]
fn there_is_no_chronicle_quick_peek_and_the_left_menu_opens_the_full_page() {
    page_case("peekcounts");
}

#[test]
fn a_note_from_resolute_marks_the_characters_that_change_how_it_reads() {
    page_case("notehidden");
}

#[test]
fn no_page_that_draws_a_permission_question_asks_for_a_pin() {
    page_case("nopins");
}

#[test]
fn every_surface_that_draws_model_or_tool_text_marks_hidden_characters_and_a_named_refusal_drops_only_its_copy() {
    page_case("lasthidden");
}

#[test]
fn the_paired_owners_chat_message_is_drawn_as_their_own_words_with_the_platform_beside_it() {
    page_case("ownerbubble");
}

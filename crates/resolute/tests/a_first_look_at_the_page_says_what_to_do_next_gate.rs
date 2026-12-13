#[path = "common/processes.rs"]
mod processes;

use std::process::{Command, Stdio};

fn page_case(name: &str) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the repository root");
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
            .spawn()
            .expect("the page behavior harness starts"),
    );
    let result = held.output().expect("the page behavior harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{name}: {said}");
    assert_eq!(said.matches("PASS ").count(), 1, "{name} passed without saying what it measured: {said}");
    println!("{said}");
}

#[test]
fn a_message_typed_before_any_session_exists_says_how_to_start_one() {
    page_case("firstsend");
}

#[test]
fn a_failure_the_daemon_repeats_with_a_sentence_in_front_is_shown_once() {
    page_case("failedonce");
}

#[test]
fn the_backups_tab_is_drawn_by_the_pages_own_styles() {
    page_case("backupsstyled");
}

#[test]
fn an_updates_tab_with_no_mode_chosen_says_how_to_choose_one() {
    page_case("updatesnext");
}

#[test]
fn an_empty_calendar_says_how_to_put_something_on_it() {
    page_case("emptycalendar");
}

#[test]
fn an_empty_models_card_says_in_what_order_a_first_model_is_set_up() {
    page_case("firstmodel");
}

#[test]
fn a_mode_chosen_before_any_session_exists_says_how_to_get_one() {
    page_case("modeneedssession");
}

#[test]
fn an_empty_plugins_page_says_how_a_first_plugin_is_built_and_installed() {
    page_case("emptyplugins");
}

#[test]
fn a_phone_opens_with_the_sidebar_folded_and_the_page_fits() {
    page_case("phonerail");
}

#[test]
fn the_default_mode_is_named_in_words_not_by_its_key() {
    page_case("modecopy");
}

#[test]
fn the_page_carries_its_own_icon() {
    page_case("favicon");
}

#[test]
fn a_session_row_keeps_its_name_in_view_beside_a_long_state() {
    page_case("sessionname");
}

#[test]
fn a_reopened_session_shows_what_it_holds_without_the_greeting() {
    page_case("reopened");
}

#[test]
fn on_a_phone_the_sidebar_folds_once_something_in_it_is_chosen() {
    page_case("phonechose");
}

#[test]
fn a_sidebar_taller_than_the_window_scrolls_inside_itself() {
    page_case("railscroll");
}

#[test]
fn a_sessions_menu_is_placed_on_the_screen_so_the_list_does_not_clip_it() {
    page_case("sessionmenu");
}

#[test]
fn a_page_refused_with_a_spent_or_stale_link_is_offered_pairing() {
    page_case("stalelink");
}

#[test]
fn sessions_in_one_directory_are_told_apart_without_their_raw_id() {
    page_case("samedir");
}

#[test]
fn sessions_that_started_in_the_same_minute_or_share_a_name_are_told_apart() {
    page_case("sameminute");
}

#[test]
fn an_automation_run_offers_its_session_rather_than_printing_its_id() {
    page_case("runsession");
}

#[test]
fn the_left_menu_chronicle_opens_the_full_page_where_a_turn_is_read_from_its_steps() {
    page_case("chronwords");
}

#[test]
fn a_session_that_has_ended_is_opened_to_be_read_rather_than_attached_to() {
    page_case("openended");
}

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
fn closing_an_overlay_gives_focus_back_to_what_opened_it() {
    page_case("overlayfocus");
}

#[test]
fn a_deploy_menu_with_nothing_to_choose_still_takes_focus_and_closes_on_escape() {
    page_case("deploykeys");
}

#[test]
fn every_label_reference_on_an_automation_card_names_something() {
    page_case("labelsresolve");
}

#[test]
fn every_field_has_a_name_and_the_hidden_file_field_is_no_tab_stop() {
    page_case("fieldnames");
}

#[test]
fn every_text_color_meets_aa_on_every_surface_in_both_themes() {
    page_case("contrasttokens");
}

#[test]
fn every_field_that_drops_its_outline_shows_focus_another_way() {
    page_case("focusrings");
}

#[test]
fn the_first_press_of_the_theme_switch_stores_the_theme() {
    page_case("firsttheme");
}

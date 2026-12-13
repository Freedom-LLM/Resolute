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
            .args(["--kill-after=2", "600", "node", "dashboard/tests/page-language.cjs", name])
            .current_dir(root).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().expect("the page language harness starts"),
    );
    let output = held.output().expect("the page language harness finishes");
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{name}: {said}{}", String::from_utf8_lossy(&output.stderr));
    assert!(said.contains(&format!("PASS {name}:")), "{name} finished without saying what it measured: {said}");
}

#[test]
fn control_a_component_without_the_shared_header_is_seen_to_have_none() {
    page_case("pagecontrol");
}

#[test]
fn settings_says_its_saved_state_beside_save_with_no_ring() {
    page_case("settingsquietstate");
}

#[test]
fn no_settings_section_repeats_its_name_under_its_header() {
    page_case("settingsnamedonce");
}

#[test]
fn a_schedule_event_with_no_color_is_drawn_readable() {
    page_case("scheduleuncolored");
}

#[test]
fn a_count_ring_of_one_says_its_noun_in_the_singular() {
    page_case("ringsingular");
}

#[test]
fn a_box_that_floats_over_the_page_is_opaque() {
    page_case("floatsopaque");
}

#[test]
fn an_installed_agent_has_a_switch_that_grants_and_revokes_the_shared_memory() {
    page_case("sharedmemoryswitch");
}

#[test]
fn the_pages_that_stay_dark_take_no_color_from_the_light_theme() {
    page_case("darkpagesinlight");
}

#[test]
fn plugins_is_drawn_in_the_project_pages_language() {
    page_case("pageplugins");
}

#[test]
fn skills_is_drawn_in_the_project_pages_language() {
    page_case("pageskills");
}

#[test]
fn canaries_is_drawn_in_the_project_pages_language() {
    page_case("pagecanaries");
}

#[test]
fn automations_is_drawn_in_the_project_pages_language() {
    page_case("pageautomations");
}

#[test]
fn schedule_is_drawn_in_the_project_pages_language() {
    page_case("pageschedule");
}

#[test]
fn the_prompt_library_is_drawn_in_the_project_pages_language() {
    page_case("pagelibrary");
}

#[test]
fn notes_is_drawn_in_the_project_pages_language() {
    page_case("pagenotes");
}

#[test]
fn the_full_chronicle_is_drawn_in_the_project_pages_language() {
    page_case("pagechroniclefull");
}

#[test]
fn settings_is_drawn_in_the_project_pages_language() {
    page_case("pagesettings");
}

#[test]
fn the_chat_and_the_rail_keep_their_own_ground_and_only_pages_wear_the_glow() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    let read = |rel: &str| std::fs::read_to_string(root.join(rel)).unwrap_or_else(|why| panic!("{rel} could not be read: {why}"));
    let app = read("dashboard/src/App.tsx");
    let overlay = read("dashboard/src/components/Overlay.tsx");
    let css = read("dashboard/src/styles.css");
    assert!(overlay.contains("<PageGlow />"), "the control failed: a page that opens over the chat no longer draws its glow, so this walk would pass for the wrong reason");
    assert!(!app.contains("<PageGlow />"), "the app shell draws the page glow, so the chat and the rail wear the pages' gradient instead of their own ground");
    let rules = |selector: &str| -> Vec<String> {
        let mut found = Vec::new();
        let mut from = 0;
        while let Some(at) = css[from..].find('{') {
            let head_start = css[..from + at].rfind('}').map(|close| close + 1).unwrap_or(0);
            let head = css[head_start..from + at].trim().to_string();
            let end = css[from + at..].find('}').map(|close| from + at + close).unwrap_or(css.len());
            if head.split(',').any(|part| part.trim().ends_with(selector) && !part.contains(".overlay") && !part.contains(".pp") && !part.contains(".chroniclePage")) {
                found.push(format!("{head} {}", &css[from + at..end]));
            }
            from = end + 1;
            if from >= css.len() { break; }
        }
        found
    };
    for selector in [".app", ".rail", ".navItem--on", ".sessionItem--on", ".tool", ".tool--said"] {
        for rule in rules(selector) {
            let grounds: Vec<&str> = rule.lines().map(str::trim).filter(|line| line.starts_with("background")).collect();
            assert!(grounds.iter().all(|line| !line.contains("--pp-ground") && !line.contains("linear-gradient") && !line.contains("--pp-card")), "`{selector}` outside the pages wears the pages' look, so the chat or the rail loses its own ground: {rule}");
        }
    }
    assert!(!rules(".rail").is_empty() && !rules(".tool--said").is_empty(), "the control failed: the walk found no rule for the rail or the bar Resolute's own lines are drawn in");
}

#[test]
fn a_command_named_on_the_page_shows_no_markdown_backticks() {
    page_case("commandsnotbackticks");
}

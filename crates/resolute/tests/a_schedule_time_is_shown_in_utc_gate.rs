#[path = "common/processes.rs"]
mod processes;

use std::process::{Command, Stdio};

#[test]
fn a_schedule_time_the_page_shows_names_its_zone_in_a_browser_zone_that_is_not_it() {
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
            .args(["--kill-after=2", "600", "node", "dashboard/tests/schedule-utc.cjs"])
            .current_dir(root)
            .env("TZ", "America/Denver")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the schedule harness starts"),
    );
    let result = held.output().expect("the schedule harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{said}");
    assert!(said.contains("shown in UTC") && said.contains("automation fires in the zone the daemon names"), "the harness passed without saying what it measured: {said}");
    println!("{said}");
    let editor = std::fs::read_to_string(root.join("dashboard/src/components/AutomationEditor.tsx"))
        .expect("the automation editor source");
    assert!(
        editor.contains("`at (${composed.zone ?? 'your time zone'})`"),
        "the editor's time field does not name the zone the daemon reads the schedule in"
    );
    assert!(!editor.contains("'at (UTC)'"), "the editor still says the time it takes is UTC");
}

#[test]
fn a_project_page_time_is_utc_and_says_so_as_the_projects_list_does_in_a_zone_that_is_not() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    assert!(root.join("dashboard/node_modules/typescript").is_dir(), "the page harness needs dashboard/node_modules; crates/resolute/ops/build-dashboard.sh installs it");
    let held = processes::Owned::adopt(
        Command::new("timeout")
            .args(["--kill-after=2", "600", "node", "dashboard/tests/project-times.cjs"])
            .current_dir(root)
            .env("TZ", "America/Denver")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the project times harness starts"),
    );
    let result = held.output().expect("the project times harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{said}");
    assert!(said.contains("project times are shown in UTC"), "the harness passed without saying what it measured: {said}");
    println!("{said}");
}

#[test]
fn a_calendar_time_kept_in_the_devices_zone_names_that_zone_everywhere_it_is_shown() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    assert!(root.join("dashboard/node_modules/typescript").is_dir(), "the page harness needs dashboard/node_modules; crates/resolute/ops/build-dashboard.sh installs it");
    let held = processes::Owned::adopt(
        Command::new("timeout")
            .args(["--kill-after=2", "600", "node", "dashboard/tests/calendar-zone.cjs"])
            .current_dir(root)
            .env("TZ", "America/Denver")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the calendar zone harness starts"),
    );
    let result = held.output().expect("the calendar zone harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{said}");
    assert!(said.contains("calendar times name their zone"), "the harness passed without saying what it measured: {said}");
    println!("{said}");
}

#[test]
fn the_calendar_shows_and_makes_times_in_the_operators_named_zone_not_the_browsers() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    assert!(root.join("dashboard/node_modules/typescript").is_dir(), "the page harness needs dashboard/node_modules; crates/resolute/ops/build-dashboard.sh installs it");
    let held = processes::Owned::adopt(
        Command::new("timeout")
            .args(["--kill-after=2", "600", "node", "dashboard/tests/operator-zone.cjs"])
            .current_dir(root)
            .env("TZ", "UTC")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the operator zone harness starts"),
    );
    let result = held.output().expect("the operator zone harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{said}");
    assert!(said.contains("PASS operatorzone"), "the harness passed without saying what it measured: {said}");
    println!("{said}");
}

#[test]
fn a_note_date_the_page_shows_is_the_day_in_utc_and_says_so() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the repository root");
    assert!(
        root.join("dashboard/node_modules/typescript").is_dir(),
        "dashboard/node_modules is not there, and the page harness compiles the page with it. \
         crates/resolute/ops/build-dashboard.sh installs what the page needs."
    );
    let held = processes::Owned::adopt(
        Command::new("timeout")
            .args(["--kill-after=2", "600", "node", "dashboard/tests/note-dates.cjs"])
            .current_dir(root)
            .env("TZ", "America/Denver")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the note dates harness starts"),
    );
    let result = held.output().expect("the note dates harness finishes");
    let said = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
    assert!(result.status.success(), "{said}");
    assert!(said.contains("PASS note dates:"), "the harness passed without saying what it measured: {said}");
    println!("{said}");
}

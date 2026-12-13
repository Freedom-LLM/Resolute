use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

#[path = "common/enforcement.rs"]
mod enforcement;

fn verdicts() -> &'static serde_json::Value {
    static RUN: OnceLock<serde_json::Value> = OnceLock::new();
    RUN.get_or_init(|| {
        let binary = std::env::var("RESOLUTE_BROWSER_BIN").unwrap_or_else(|_| env!("CARGO_BIN_EXE_resolute").to_string());
        let output = Command::new("timeout")
            .args(["--kill-after=5", "1800", "python3"])
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("page_scale_fixture.py"))
            .arg(&binary)
            .env("RESOLUTE_GATE_SCRATCH", resolute::storage::scratch::root())
            .stdin(Stdio::null())
            .output()
            .expect("python3 runs the scale fixture");
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        println!("{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
        assert!(
            !stdout.contains("\"browser_refused\""),
            "the scale fixture refused the browser it reached, because it was not the one it started:\n{stdout}"
        );
        if output.status.code() == Some(3)
            && let Some(line) = stdout.lines().find(|line| line.contains("\"stood_down\"")) {
                let held: serde_json::Value = serde_json::from_str(line).expect("the stand-down line is JSON");
                let why = format!("Chromium could not be driven from this account: {}", held["stood_down"]["said"].as_str().unwrap_or("").trim());
                enforcement::may_stand_down(enforcement::REQUIRE_BROWSER, "the page in a real browser at scale", &why, "this gate on an account whose home is under /home");
                return serde_json::json!({ "stood_down": why });
            }
        let start = stdout.find('{').expect("the scale fixture printed its measurements");
        let end = stdout.rfind('}').expect("the measurements close");
        serde_json::from_str(&stdout[start..=end]).expect("measurements are JSON")
    })
}

fn measured(surface: &str) -> Option<&'static serde_json::Value> {
    if verdicts().get("stood_down").is_some() {
        return None;
    }
    assert!(verdicts().get("harness_failure").is_none(), "the scale fixture failed: {}", verdicts());
    let got = verdicts().get(surface).unwrap_or_else(|| panic!("the scale fixture never measured `{surface}`: {}", verdicts()));
    assert!(got.get("harness_failure").is_none(), "`{surface}` was not measured: {got}");
    Some(got)
}

fn number(got: &serde_json::Value, key: &str) -> f64 {
    got[key].as_f64().unwrap_or_else(|| panic!("`{key}` is not a number in {got}"))
}

#[test]
fn every_surface_is_usable_at_scale_on_a_slow_machine() {
    for surface in ["load", "big", "Notes", "Library", "Automations", "Runs", "Schedule", "new", "chronicle"] {
        let Some(got) = measured(surface) else { return };
        assert_eq!(got["ok"], true, "`{surface}` never became usable at scale: {got}");
        assert!(number(got, "secs") <= 15.0, "`{surface}` took over 15 s to become usable at scale: {got}");
        assert!(number(got, "longest_task_ms") <= 1500.0, "`{surface}` froze the tab for over 1.5 s at scale: {got}");
    }
}

#[test]
fn the_chronicle_the_left_menu_opens_at_scale_is_the_full_page_with_its_steps() {
    let Some(got) = measured("chronicle") else { return };
    assert!(number(got, "rows") > 0.0, "the Chronicle the left menu opens on a large session drew no step: {got}");
}

#[test]
fn a_long_list_draws_a_window_and_every_row_stays_reachable() {
    let Some(rail) = measured("load") else { return };
    assert!(number(rail, "rows") <= 250.0, "the rail drew every one of thousands of sessions: {rail}");
    assert_eq!(rail["more"], "clicked", "the rail offered no way to the sessions past its window: {rail}");
    assert!(number(rail, "rows_after_more") > number(rail, "rows"), "showing more drew no more sessions: {rail}");
    let Some(notes) = measured("Notes") else { return };
    assert!(number(notes, "shown") <= 250.0, "the notes browser drew every one of thousands of notes: {notes}");
    assert_eq!(notes["more"], "clicked", "the notes browser offered no way to the notes past its window: {notes}");
    assert!(number(notes, "shown_after_more") > number(notes, "shown"), "showing more drew no more notes: {notes}");
    for (surface, seconds, longest) in [("rail_search", 8.0, 1500.0), ("notes_search", 8.0, 500.0), ("library_search", 8.0, 1500.0)] {
        let Some(got) = measured(surface) else { return };
        assert_eq!(got["ok"], true, "searching found nothing past the window: {surface} {got}");
        assert!(number(got, "secs") <= seconds, "typing into {surface} at scale took over {seconds} s: {got}");
        assert!(number(got, "longest_task_ms") <= longest, "a keystroke in {surface} froze the tab for over {longest} ms: {got}");
    }
}

#[test]
fn a_burst_of_changes_is_read_again_a_few_times_not_once_per_change() {
    for (storm, most) in [("session_storm", 25.0), ("prompt_storm", 25.0), ("notes_storm", 25.0)] {
        let Some(got) = measured(storm) else { return };
        assert_eq!(got["settled"], true, "after {storm} the page never showed the last change: {got}");
        assert_eq!(got["read_statuses"], serde_json::json!(["200"]), "a read during {storm} failed: {got}");
        assert!(number(got, "list_reads") <= most, "{storm} made the page read the whole list again {} times: {got}", got["list_reads"]);
        assert!(number(got, "list_reads") >= 1.0, "{storm} reached no read at all, so it measured nothing: {got}");
    }
    let Some(projects) = measured("projects_storm") else { return };
    assert_eq!(projects["statuses"], serde_json::json!(["200"]), "a projects read during a burst of sessions failed: {projects}");
    assert_eq!(projects["said_no_answer"], false, "the projects view said the daemon did not answer during a burst of sessions: {projects}");
    assert!(number(projects, "reads") <= 10.0 && number(projects, "reads") >= 1.0, "the projects view read every session again {} times for one burst: {projects}", projects["reads"]);
    assert!(projects["after"].as_str().unwrap_or_default().contains("120 sessions"), "the projects view did not show the burst it was told about: {projects}");
}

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

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("page_contention_fixture.py")
}

fn the_run(verdicts: &serde_json::Value, scenario: &str) -> serde_json::Value {
    let runs = verdicts.get(scenario).and_then(serde_json::Value::as_array).unwrap_or_else(|| panic!("the fixture never reached scenario {scenario}: {verdicts}"));
    assert_eq!(runs.len(), 1, "scenario {scenario} ran {} times, and this gate asks for one: {verdicts}", runs.len());
    let run = runs[0].clone();
    assert!(run.get("harness_failure").is_none(), "scenario {scenario} did not run to its end: {run}");
    run
}

#[test]
fn two_pages_on_one_session_answer_one_question_once_and_see_it_end_at_its_turn() {
    let binary = std::env::var("RESOLUTE_BROWSER_BIN").unwrap_or_else(|_| env!("CARGO_BIN_EXE_resolute").to_string());
    let output = Command::new("timeout")
        .args(["--kill-after=5", "300", "python3"])
        .arg(fixture())
        .arg(&binary)
        .arg("1")
        .env("RESOLUTE_GATE_SCRATCH", resolute::storage::scratch::root())
        .stdin(Stdio::null())
        .output()
        .expect("python3 runs the fixture");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    println!("{stdout}\n{stderr}");
    assert!(!stdout.contains("\"browser_refused\""), "the fixture refused the browser it reached, because it was not the one it started:\n{stdout}");
    if let Some(why) = stood_down_by(&stdout, output.status.code()) {
        enforcement::may_stand_down(enforcement::REQUIRE_BROWSER, "two pages on one session in a real browser", &why, "this gate on an account whose home is under /home");
        return;
    }
    let start = stdout.find('{').expect("the fixture printed its measurements");
    let end = stdout.rfind('}').expect("the measurements close");
    let verdicts: serde_json::Value = serde_json::from_str(&stdout[start..=end]).expect("the measurements are JSON");

    let answered = the_run(&verdicts, "A");
    assert_eq!(answered["clicks"]["one"][0], "clicked", "the control failed: the first page could not press Allow once: {answered}");
    assert_eq!(answered["clicks"]["two"][0], "clicked", "the control failed: the second page could not press Allow once: {answered}");
    assert_eq!(answered["perm_resolved"], 1, "two pages pressing Allow once together did not resolve the question exactly once: {answered}");
    assert_eq!(answered["perm_events"], serde_json::json!(["perm_request", "perm_grant"]), "the session log does not hold one question and one grant: {answered}");
    assert_eq!(answered["tool_results"], 1, "the allowed tool did not run exactly once: {answered}");
    assert_eq!(answered["written"], "written for A1", "the allowed write did not happen: {answered}");
    assert_eq!(answered["asks_left"], serde_json::json!([0, 0]), "a page still shows the question after it was answered: {answered}");
    assert_eq!(answered["refused"], serde_json::json!([null, null]), "a page was told its answer was refused: {answered}");

    let ended = the_run(&verdicts, "C");
    assert_eq!(ended["end_reply"]["closing"], "at_next_turn_boundary", "an end sent mid-turn is not answered as closing at the turn's end: {ended}");
    assert_eq!(ended["closed_before_release"], false, "the session closed while its turn was still held: {ended}");
    assert_eq!(ended["closed_state"], "completed", "the session did not close as completed: {ended}");
    assert_eq!(ended["session_end"], true, "the session log has no end: {ended}");
    assert_eq!(ended["events_after_end"], serde_json::json!([]), "the session log goes on after its end: {ended}");
    assert_eq!(ended["provider_calls"], 1, "the held turn was sent to the model more than once: {ended}");
    assert!(
        ended["page_after"][1].as_str().is_some_and(|said| said.starts_with("This session has ended")),
        "a watching page is not told the session ended: {ended}"
    );
    assert!(output.status.success(), "the fixture exited {:?}:\n{stdout}\n{stderr}", output.status.code());
}

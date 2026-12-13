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
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("browser_composer_fixture.py")
}


#[test]
fn a_page_that_only_watches_cannot_type_can_still_answer_and_a_double_enter_sends_once() {
    let binary = std::env::var("RESOLUTE_BROWSER_BIN").unwrap_or_else(|_| env!("CARGO_BIN_EXE_resolute").to_string());
    let scratch = resolute::storage::scratch::root();
    let output = Command::new("timeout")
        .args(["--kill-after=5", "240", "python3"])
        .arg(fixture())
        .arg(&binary)
        .env("RESOLUTE_GATE_SCRATCH", &scratch)
        .stdin(Stdio::null())
        .output()
        .expect("python3 runs the fixture");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    println!("{stdout}\n{stderr}");
    assert!(
        !stdout.contains("\"browser_refused\""),
        "the fixture refused the browser it reached, because it was not the one it started:\n{stdout}"
    );
    if let Some(why) = stood_down_by(&stdout, output.status.code()) {
        enforcement::may_stand_down(enforcement::REQUIRE_BROWSER, "the page in a real browser", &why, "this gate on an account whose home is under /home");
        return;
    }
    let json_start = stdout.find('{').expect("the fixture printed its verdicts");
    let json_end = stdout.rfind('}').expect("the verdicts close");
    let verdicts: serde_json::Value =
        serde_json::from_str(&stdout[json_start..=json_end]).expect("verdicts are JSON");
    let expected = [
        "first_visit_set_the_user_password",
        "read_only_composer_disabled",
        "permission_buttons_live_while_read_only",
        "click_from_read_only_page_resolved_permission",
        "still_read_only_after_answer",
        "closed_composer_disabled",
        "control_interactive_composer_enabled",
        "double_enter_during_a_slow_call_sends_once",
    ];
    let mut failed = Vec::new();
    for name in expected {
        if verdicts.get(name) != Some(&serde_json::Value::Bool(true)) {
            failed.push(format!("{name} = {:?}", verdicts.get(name)));
        }
    }
    assert!(
        output.status.success() && failed.is_empty(),
        "the page driven in a real browser did not behave (exit {:?}): {failed:?}\n{stdout}\n{stderr}",
        output.status.code()
    );
}

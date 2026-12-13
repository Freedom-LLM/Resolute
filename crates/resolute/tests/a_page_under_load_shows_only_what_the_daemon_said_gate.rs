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
    let _ = include_str!("page_load_fixture.py");
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("page_load_fixture.py")
}


#[test]
fn every_page_under_churn_shows_the_rows_the_daemon_has_and_nothing_it_never_said() {
    let binary = std::env::var("RESOLUTE_BROWSER_BIN").unwrap_or_else(|_| env!("CARGO_BIN_EXE_resolute").to_string());
    let output = Command::new("timeout")
        .args(["--kill-after=5", "600", "python3"])
        .arg(fixture())
        .arg(&binary)
        .args(["3", "3", "6"])
        .env("RESOLUTE_GATE_SCRATCH", resolute::storage::scratch::root())
        .stdin(Stdio::null())
        .output()
        .expect("python3 runs the fixture");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    println!("{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
    assert!(
        !stdout.contains("\"browser_refused\""),
        "the fixture refused the browser it reached, because it was not the one it started:\n{stdout}"
    );
    if let Some(why) = stood_down_by(&stdout, output.status.code()) {
        enforcement::may_stand_down(enforcement::REQUIRE_BROWSER, "pages in a real browser under load", &why, "this gate on an account whose home is under /home");
        return;
    }
    let start = stdout.find('{').expect("the fixture printed its results");
    let end = stdout.rfind('}').expect("the results close");
    let results: serde_json::Value = serde_json::from_str(&stdout[start..=end]).expect("results are JSON");
    let trials = results["trials"].as_array().expect("trials");
    assert_eq!(trials.len(), 3, "the fixture did not complete three trials:\n{stdout}");
    let mut wrong = Vec::new();
    let mut checks = 0usize;
    for trial in trials {
        assert!(trial["kills"].as_u64().unwrap_or(0) >= 1 && trial["ends"].as_u64().unwrap_or(0) >= 1, "a trial churned nothing, so agreement proves nothing: {trial}");
        if let Some(map) = trial["mid_churn_labels_never_said"].as_object() {
            for (page, labels) in map {
                wrong.push(format!("trial {} page {page} showed rows the daemon never had: {labels}", trial["trial"]));
            }
        }
        for page in trial["pages"].as_array().expect("pages") {
            checks += 1;
            let extra = page["extra"].as_array().map(|a| a.len()).unwrap_or(0);
            let missing = page["missing"].as_array().map(|a| a.len()).unwrap_or(0);
            if extra > 0 || missing > 0 {
                wrong.push(format!("trial {} {}: extra {} missing {}", trial["trial"], page["page"], page["extra"], page["missing"]));
            }
            if page["attached"].is_string() && page["attached_live_per_daemon"] != page["composer_live"] {
                wrong.push(format!("trial {} {}: composer says live={} while the daemon says live={}", trial["trial"], page["page"], page["composer_live"], page["attached_live_per_daemon"]));
            }
        }
    }
    assert!(checks >= 9, "only {checks} page reports, so agreement proves nothing");
    assert!(wrong.is_empty(), "a page showed something other than what the daemon said:\n  {}", wrong.join("\n  "));
}

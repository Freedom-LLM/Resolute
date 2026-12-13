use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

fn measured() -> &'static serde_json::Value {
    static RUN: OnceLock<serde_json::Value> = OnceLock::new();
    RUN.get_or_init(|| {
        let output = Command::new("timeout")
            .args(["--kill-after=5", "1200", "python3"])
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("daemon_scale_fixture.py"))
            .arg(env!("CARGO_BIN_EXE_resolute"))
            .env("RESOLUTE_GATE_SCRATCH", resolute::storage::scratch::root())
            .stdin(Stdio::null())
            .output()
            .expect("python3 runs the daemon scale fixture");
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        println!("{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
        let start = stdout.find('{').expect("the daemon scale fixture printed its measurements");
        let end = stdout.rfind('}').expect("the measurements close");
        let held: serde_json::Value = serde_json::from_str(&stdout[start..=end]).expect("measurements are JSON");
        assert!(held.get("harness_failure").is_none(), "the daemon scale fixture failed: {held}");
        held
    })
}

fn part(name: &str) -> &'static serde_json::Value {
    let got = measured().get(name).unwrap_or_else(|| panic!("the fixture never measured `{name}`: {}", measured()));
    assert!(got.get("harness_failure").is_none(), "`{name}` was not measured: {got}");
    got
}

#[test]
fn a_second_session_listing_reads_only_the_logs_that_changed() {
    let got = part("list_cache");
    for answer in ["list_all", "projects"] {
        let timed = &got[answer];
        let cold = timed["cold_secs"].as_f64().expect("a cold time");
        let ratio = timed["ratio"].as_f64().expect("a ratio");
        assert!(cold >= 0.3, "the first `{answer}` took {cold} s, so this home is too small to show what a second one costs: {got}");
        assert!(ratio <= 0.4, "a second `{answer}` over thousands of unchanged session logs cost {ratio} of the first, so it read them all again: {got}");
    }
}

#[test]
fn a_session_listing_kept_between_calls_still_follows_every_log_change() {
    let got = part("list_cache");
    for seen in ["appended_turns_seen", "appended_activity_seen", "removed_gone", "added_seen", "warm_equals_a_fresh_read"] {
        assert_eq!(got[seen], true, "`{seen}` failed, so the listing kept between calls disagrees with the logs on disk: {got}");
    }
    assert!(got["sessions_listed"].as_u64().unwrap_or(0) > 1000, "the listing held too few sessions to measure anything: {got}");
}

#[test]
fn a_long_session_shown_again_reads_only_what_was_added_to_its_log() {
    let got = part("tail");
    let cold = got["cold_secs"].as_f64().expect("a cold time");
    let ratio = got["ratio"].as_f64().expect("a ratio");
    assert!(cold >= 0.2, "the first read of a session of fifty thousand events took {cold} s, so it is too small to show what a second costs: {got}");
    assert!(ratio <= 0.4, "showing the same long session again cost {ratio} of the first, so its whole log was read again: {got}");
    assert!(got["events"].as_u64().unwrap_or(0) > 0 && got["older"].as_u64().unwrap_or(0) > 40000, "the tail is not the long session's: {got}");
    for seen in ["appended_seen", "older_grew", "equals_a_fresh_read"] {
        assert_eq!(got[seen], true, "`{seen}` failed, so the tail kept between reads disagrees with the log: {got}");
    }
}

#[test]
fn a_live_sessions_growing_log_is_read_on_from_where_it_was_left_and_not_again_from_the_start() {
    let got = part("growing");
    let cold = got["cold_secs"].as_f64().expect("a cold time");
    let ratio = got["ratio"].as_f64().expect("a ratio");
    assert!(cold >= 0.3, "the first listing took {cold} s, so this home is too small to show what a listing after an append costs: {got}");
    assert!(
        ratio <= 0.25,
        "listing again after a long live session's log grew by one turn cost {ratio} of a cold listing, so that whole log was parsed again: {got}"
    );
    assert_eq!(got["equals_a_fresh_read"], true, "a listing read on from where it was left disagrees with a fresh daemon's: {got}");
    assert!(got["sessions_listed"].as_u64().unwrap_or(0) > 1000, "too few sessions were listed to measure anything: {got}");
}

mod common;

use resolute::daemon::updates;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

static REQUESTS: AtomicUsize = AtomicUsize::new(0);
struct Unreachable;
impl resolute::update::release::Source for Unreachable {
    fn read_text(&mut self, _: &str) -> Result<String, String> {
        REQUESTS.fetch_add(1, Ordering::SeqCst);
        Err("fixture release host refused the request".into())
    }
    fn read_bytes(&mut self, _: &str) -> Result<Vec<u8>, String> {
        panic!("a check fetched an artifact")
    }
}
fn unreachable() -> Box<dyn resolute::update::release::Source + Send> {
    Box::new(Unreachable)
}

fn check(fixture: &common::Fixture, epoch: i64) {
    let layout = resolute::storage::Layout::at(fixture.home());
    std::fs::write(
        fixture.home().join("config.toml"),
        "[update]\nmode = \"prompted\"\n",
    )
    .unwrap();
    let config = resolute::config::load_for_the_daemon(&fixture.home()).unwrap();
    let log =
        resolute::daemon::log::DaemonLog::open(&fixture.root.join("daemon.log"), false).unwrap();
    let checking = Arc::new(AtomicBool::new(false));
    updates::check_and_act(
        &fixture.home(),
        &layout,
        Some(&config),
        epoch,
        &checking,
        &updates::Asking {
            location: Some("https://fixture.invalid".into()),
            source: unreachable,
        },
        &|_| {},
        &log,
    );
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while checking.load(Ordering::SeqCst) && std::time::Instant::now() < until {
        std::thread::yield_now();
    }
    assert!(!checking.load(Ordering::SeqCst), "the check did not finish");
}

#[test]
fn failed_attempts_keep_the_real_time_and_one_hour_retry_instead_of_backdating_a_day() {
    let fixture = common::Fixture::new("update-attempt-record");
    let epoch = 10 * updates::CHECK_EVERY_SECS;
    check(&fixture, epoch);
    let held = updates::update_status(&fixture.home(), None);
    assert_eq!(
        held["checked_at"], epoch,
        "a failed check was shown at a fabricated time: {held}"
    );
    assert_eq!(held["check_failures"], 1);
    assert_eq!(held["next_check_at"], epoch + 3600);
    assert_eq!(REQUESTS.load(Ordering::SeqCst), 1);
    check(&fixture, epoch + 3599);
    assert_eq!(
        REQUESTS.load(Ordering::SeqCst),
        1,
        "the failed check's retry limit was bypassed"
    );
    check(&fixture, epoch + 3600);
    assert_eq!(REQUESTS.load(Ordering::SeqCst), 2);
    assert_eq!(
        updates::update_status(&fixture.home(), None)["check_failures"],
        2
    );
}

#[test]
fn doctor_reads_the_saved_failure_and_names_the_operators_repair() {
    let fixture = common::Fixture::new("update-doctor-failure");
    std::fs::write(updates::known_file(&fixture.home()), serde_json::json!({"checked_at":1234,"check_failed":"The release check failed. The operator should run `resolute update check` after repairing connectivity.","check_failures":3,"next_check_at":4834}).to_string()).unwrap();
    let doctor = fixture.cli(&["doctor", "--json"]);
    let value: serde_json::Value = serde_json::from_str(&doctor.stdout).unwrap();
    let rows = value["checks"].as_array().unwrap();
    let row = rows.iter().find(|row| row["check"] == "Release check");
    assert!(
        row.is_some(),
        "doctor omitted the saved release-check failure: {}",
        doctor.all()
    );
    let row = row.unwrap();
    assert_eq!(row["status"], "YELLOW");
    assert!(row["current"].as_str().unwrap().contains("operator"));
    assert_eq!(
        updates::known_releases(&fixture.home()).checked_at,
        1234,
        "doctor rewrote an observation as a fresh check"
    );
}

fn release_row(fixture: &common::Fixture) -> serde_json::Value {
    let answer = fixture.cli(&["doctor", "--json"]);
    let value: serde_json::Value = serde_json::from_str(&answer.stdout).unwrap();
    value["checks"].as_array().unwrap().iter().find(|row| row["check"] == "Release check").unwrap().clone()
}

#[test]
fn updates_off_is_a_green_choice_even_with_a_saved_failure() {
    let fixture = common::Fixture::new("doctor-updates-off");
    std::fs::write(fixture.home().join("config.toml"), "[update]\nmode = \"off\"\n").unwrap();
    std::fs::write(updates::known_file(&fixture.home()), r#"{"check_failed":"old failure","check_failures":1}"#).unwrap();
    let row = release_row(&fixture);
    assert_eq!(row["status"], "GREEN", "{row}");
    assert!(row["current"].as_str().unwrap().contains("updates off (update.mode)"), "{row}");
}

#[test]
fn a_build_that_checks_nowhere_is_green_before_its_first_check() {
    assert!(resolute::update::release::compiled_location().is_none());
    let fixture = common::Fixture::new("doctor-no-release-location");
    std::fs::write(fixture.home().join("config.toml"), "[update]\nmode = \"prompted\"\n").unwrap();
    let row = release_row(&fixture);
    assert_eq!(row["status"], "GREEN", "{row}");
    assert!(row["current"].as_str().unwrap().contains("checks nowhere"), "{row}");
}

#[test]
fn an_unreadable_record_has_no_invented_zero_failure_reading() {
    let fixture = common::Fixture::new("doctor-unreadable-release-record");
    std::fs::write(fixture.home().join("config.toml"), "[update]\nmode = \"prompted\"\n").unwrap();
    std::fs::create_dir(updates::known_file(&fixture.home())).unwrap();
    let row = release_row(&fixture);
    assert_eq!(row["status"], "YELLOW", "{row}");
    assert!(!row["current"].as_str().unwrap().contains("0 consecutive"), "{row}");
    assert!(row["current"].as_str().unwrap().contains("could not be read"), "{row}");
}

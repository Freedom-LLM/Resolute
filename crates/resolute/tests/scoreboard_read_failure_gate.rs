mod common;
use common::Fixture;

fn unreadable_history() -> Fixture {
    let fixture = Fixture::new("scoreboard-history-failure");
    let config = fixture.project().join(".resolute");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("project.toml"), "[project]\nname='ledger'\nsummary='A ledger'\n[[role]]\nagent='bookkeeper'\nrole='Bookkeeper'\n[[metric]]\nname='ledger_lines'\nreporter='bookkeeper'\ntype='number'\nsummary='Ledger lines'\n").unwrap();
    fixture.made_a_project(&fixture.project());
    let session = fixture.home().join("sessions/s_project");
    std::fs::create_dir_all(&session).unwrap();
    let event = serde_json::json!({"seq":1,"ts":resolute::events::clock::now_iso8601(),"session":"s_project","type":"session_start","payload":{"project_path":fixture.project(),"model_id":"test/model","config_snapshot":{},"pid":1}});
    std::fs::write(session.join("events.jsonl"), format!("{event}\n")).unwrap();
    let control = fixture.cli(&["scoreboard", "--all", "--json"]);
    assert!(control.ok && control.stdout.contains("ledger"), "{}", control.all());
    let history = config.join("metrics.jsonl");
    if history.exists() { std::fs::remove_file(&history).unwrap(); }
    std::fs::create_dir(&history).unwrap();
    fixture
}

fn refuses(args: &[&str]) {
    let fixture = unreadable_history();
    let run = fixture.cli(args);
    assert_eq!(run.code(), 1, "{}", run.all());
    assert!(run.all().contains("Metric history was not loaded") && run.all().contains("metrics.jsonl"), "{}", run.all());
}

#[test]
fn the_project_scoreboard_reports_a_history_read_failure() {
    refuses(&["scoreboard"]);
    refuses(&["scoreboard", "--json"]);
}

#[test]
fn metric_detail_reports_a_history_read_failure() {
    refuses(&["scoreboard", "ledger_lines"]);
    refuses(&["scoreboard", "ledger_lines", "--json"]);
}

#[test]
fn metric_history_reports_a_history_read_failure() {
    refuses(&["scoreboard", "history", "ledger_lines"]);
    refuses(&["scoreboard", "history", "ledger_lines", "--json"]);
}

#[test]
fn the_combined_scoreboard_reports_a_history_read_failure() {
    refuses(&["scoreboard", "--all"]);
    refuses(&["scoreboard", "--all", "--json"]);
}

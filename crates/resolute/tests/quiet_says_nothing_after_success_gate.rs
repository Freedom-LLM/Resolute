mod common;

use common::Fixture;

#[test]
fn quiet_prints_nothing_when_the_command_did_what_it_was_asked() {
    let fixture = Fixture::new("quiet-success");

    let loud = fixture.cli(&["config", "set", "session_retention_days", "9"]);
    assert!(loud.ok, "{}", loud.all());
    assert!(
        !loud.stdout.trim().is_empty(),
        "config set says nothing without --quiet, so this measures nothing"
    );

    let quiet = fixture.cli(&["--quiet", "config", "set", "session_retention_days", "11"]);
    assert!(quiet.ok, "{}", quiet.all());
    assert_eq!(quiet.stdout, "", "--quiet printed on success");
    assert_eq!(quiet.stderr, "", "--quiet printed on success");

    let read = fixture.cli(&["config", "get", "session_retention_days"]);
    assert!(
        read.stdout.contains("11"),
        "--quiet left the work undone: {}",
        read.all()
    );
}

#[test]
fn quiet_still_says_why_a_command_failed() {
    let fixture = Fixture::new("quiet-failure");
    let loud = fixture.cli(&["mcp", "remove", "nowhere"]);
    let quiet = fixture.cli(&["mcp", "remove", "nowhere", "--quiet"]);
    assert!(!loud.ok && !quiet.ok, "{}\n{}", loud.all(), quiet.all());
    assert_eq!(quiet.stdout, "");
    assert_eq!(
        quiet.stderr.trim(),
        loud.all().trim(),
        "--quiet hid part of why the command failed"
    );
}

#[test]
fn quiet_is_refused_where_everything_printed_is_the_answer() {
    let fixture = Fixture::new("quiet-refused");
    let shown = fixture.cli(&["--quiet", "config", "show"]);
    assert!(!shown.ok, "--quiet config show ran: {}", shown.all());
    assert!(
        shown.stderr.contains("`config set`") && shown.stdout.is_empty(),
        "the refusal does not say which forms read --quiet: {}",
        shown.all()
    );

    let listed = fixture.cli(&["--quiet", "sessions"]);
    assert!(!listed.ok, "--quiet sessions ran: {}", listed.all());
    assert!(listed.stderr.contains("`--quiet`"), "{}", listed.all());
}

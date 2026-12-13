mod common;

use common::Fixture;

const LONG_AGO: u32 = 2020;

fn session(fixture: &Fixture, id: &str, asked: &str, state: &str, document: &[u8]) {
    session_at(fixture, id, asked, state, document, &format!("{LONG_AGO}-01-01"));
}

fn session_at(
    fixture: &Fixture,
    id: &str,
    asked: &str,
    state: &str,
    document: &[u8],
    day: &str,
) {
    let layout = resolute::storage::Layout::at(fixture.home());
    let policy = resolute::storage::perms::Policy::default();
    let mut log = resolute::events::log::EventLog::open(
        &layout,
        id,
        policy,
        resolute::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
    )
    .unwrap();
    let cabinet = resolute::context::cabinet::Cabinet::open(
        &layout,
        resolute::context::cabinet::Which::General,
        policy,
    )
    .unwrap();
    log.set_cabinet(cabinet, layout.clone());

    let payload = |value: serde_json::Value| value.as_object().cloned().unwrap();
    log.append(resolute::events::Event::new(
        0,
        format!("{day}T00:00:00Z"),
        id,
        "session_start",
        payload(serde_json::json!({
            "project_path": "/tmp/project",
            "model_id": "test/model",
            "pid": 1,
            "config_snapshot": {}
        })),
    ))
    .unwrap();
    log.append(resolute::events::Event::new(
        0,
        format!("{day}T00:00:01Z"),
        id,
        "user_msg",
        payload(serde_json::json!({"content": asked})),
    ))
    .unwrap();
    for (from, to) in [("created", "running"), ("running", state)] {
        log.append(resolute::events::Event::new(
            0,
            format!("{day}T00:00:02Z"),
            id,
            "session_state_change",
            payload(serde_json::json!({
                "from_state": from,
                "to_state": to,
                "reason": "operator_initiated"
            })),
        ))
        .unwrap();
    }
    if state != "running" {
        log.append(resolute::events::Event::new(
            0,
            format!("{day}T00:00:03Z"),
            id,
            "session_end",
            payload(serde_json::json!({
                "final_state": state,
                "total_turns": 1,
                "total_tool_calls": 0,
                "total_events": 3,
                "duration_sec": 1
            })),
        ))
        .unwrap();
    }

    let cabinet = resolute::context::cabinet::Cabinet::open(
        &layout,
        resolute::context::cabinet::Which::General,
        policy,
    )
    .unwrap();
    cabinet.file(&layout, id, document).unwrap();
}

const BIG: &[u8] = &[b'x'; 40_000];

fn on_disk(fixture: &Fixture, id: &str) -> bool {
    resolute::storage::Layout::at(fixture.home())
        .session(id)
        .exists()
}

#[test]
fn the_clean_command_is_routed_at_all() {
    let fixture = Fixture::new("clean-routed");
    let run = fixture.cli(&["sessions", "clean", "--dry-run"]);
    assert!(
        !run.all().contains("unexpected argument"),
        "`sessions clean` is not routed:\n{}",
        run.all()
    );
    assert!(run.ok, "{}", run.all());
}

#[test]
fn a_dry_run_deletes_nothing_and_says_so() {
    let fixture = Fixture::new("clean-dry");
    session(
        &fixture,
        "s_dry1111",
        "refactor the auth module",
        "completed",
        BIG,
    );

    let run = fixture.cli(&["sessions", "clean", "--dry-run"]);
    let text = run.all();
    println!("{text}");
    assert!(text.contains("refactor the auth module"), "{text}");
    assert!(text.contains("Nothing was deleted"), "{text}");
    assert!(text.contains("dry run"), "{text}");
    assert!(
        text.contains("Delete 1 session totaling "),
        "the confirmation does not say how many sessions and how much space: {text}"
    );
    assert!(
        !text.contains("totalling"),
        "the confirmation reaches the screen in two different spellings: {text}"
    );
    assert!(
        on_disk(&fixture, "s_dry1111"),
        "a dry run deleted the session"
    );
}

#[test]
fn nothing_is_deleted_without_a_yes() {
    let fixture = Fixture::new("clean-no");
    session(&fixture, "s_keep1111", "check the deploy", "completed", BIG);

    let run = fixture.cli_stdin(&["sessions", "clean"], "n\n");
    assert!(run.all().contains("Nothing was deleted"), "{}", run.all());
    assert!(on_disk(&fixture, "s_keep1111"), "a `no` deleted it anyway");

    let run = fixture.cli(&["sessions", "clean"]);
    assert!(run.all().contains("Nothing was deleted"), "{}", run.all());
    assert!(
        on_disk(&fixture, "s_keep1111"),
        "a session was deleted with nobody at the terminal to say yes"
    );
}

#[test]
fn a_confirmed_clean_removes_the_session_and_the_space_it_actually_held() {
    let fixture = Fixture::new("clean-yes");
    session(&fixture, "s_gone1111", "the big log read", "completed", BIG);
    let layout = resolute::storage::Layout::at(fixture.home());
    let hash = resolute::events::log::sha256_hex(BIG);
    let filed = resolute::context::cabinet::Cabinet::open(
        &layout,
        resolute::context::cabinet::Which::General,
        resolute::storage::perms::Policy::default(),
    )
    .unwrap()
    .path(&hash);
    assert!(filed.exists(), "the fixture filed nothing");

    let run = fixture.cli_stdin(&["sessions", "clean"], "yes\n");
    let text = run.all();
    assert!(text.contains("Deleted 1 session. Freed"), "{text}");
    assert!(text.contains("Freed"), "{text}");
    assert!(!on_disk(&fixture, "s_gone1111"), "{text}");
    assert!(
        !filed.exists(),
        "the session went and its document stayed in the file cabinet:\n{text}"
    );
    assert!(text.contains("Freed 41 KB"), "{text}");
}

#[test]
fn a_document_another_session_still_holds_survives_the_clean() {
    let fixture = Fixture::new("clean-shared");
    session(
        &fixture,
        "s_go111111",
        "the one to remove",
        "completed",
        BIG,
    );
    session(&fixture, "s_stay1111", "the one to keep", "running", BIG);

    let run = fixture.cli_stdin(&["sessions", "clean"], "yes\n");
    let text = run.all();
    assert!(!on_disk(&fixture, "s_go111111"), "{text}");
    assert!(
        on_disk(&fixture, "s_stay1111"),
        "a session that is still running was deleted:\n{text}"
    );
    let hash = resolute::events::log::sha256_hex(BIG);
    assert!(
        resolute::storage::Layout::at(fixture.home())
            .session_blob("s_stay1111", &hash)
            .exists(),
        "clearing one session gutted another:\n{text}"
    );
}

#[test]
fn the_state_filter_picks_only_what_it_names() {
    let fixture = Fixture::new("clean-state");
    session(&fixture, "s_kill1111", "the killed one", "killed", BIG);
    session(
        &fixture,
        "s_comp1111",
        "the completed one",
        "completed",
        BIG,
    );

    let run = fixture.cli_stdin(&["sessions", "clean", "--state", "killed"], "yes\n");
    let text = run.all();
    assert!(!on_disk(&fixture, "s_kill1111"), "{text}");
    assert!(
        on_disk(&fixture, "s_comp1111"),
        "the filter took a state it was not given:\n{text}"
    );
}

#[test]
fn an_unreadable_option_refuses_rather_than_cleaning_everything() {
    let fixture = Fixture::new("clean-badopt");
    session(
        &fixture,
        "s_safe1111",
        "not to be touched",
        "completed",
        BIG,
    );

    for args in [
        vec!["sessions", "clean", "--older-than", "a fortnight"],
        vec!["sessions", "clean", "--state", "running"],
        vec!["sessions", "clean", "--cascade"],
    ] {
        let run = fixture.cli_stdin(&args, "yes\n");
        assert!(!run.ok, "{args:?} was accepted:\n{}", run.all());
        assert!(
            run.all().contains("Nothing was deleted") || run.all().contains("needs"),
            "{args:?} said nothing useful:\n{}",
            run.all()
        );
        assert!(
            on_disk(&fixture, "s_safe1111"),
            "{args:?} cleaned a session it could not have matched"
        );
    }
}

#[test]
fn a_cascade_leaves_a_session_that_is_still_running_where_it_is() {
    let fixture = Fixture::new("clean-cascade-running");
    session(
        &fixture,
        "s_livepar1",
        "drive the migration",
        "running",
        BIG,
    );
    session(
        &fixture,
        "s_donechi1",
        "one that finished",
        "completed",
        BIG,
    );

    let run = fixture.cli_stdin(&["sessions", "clean", "--cascade", "s_livepar1"], "y\n");
    let text = run.all();
    assert!(
        on_disk(&fixture, "s_livepar1"),
        "a session that is still running was deleted by naming it to a cascade:\n{text}"
    );
    assert!(
        text.contains("s_livepar1"),
        "the session held back is not named:\n{text}"
    );
    assert!(
        text.contains("still running"),
        "the operator is not told why it stayed:\n{text}"
    );
}

#[test]
fn control_a_cascade_takes_one_that_has_finished() {
    let fixture = Fixture::new("clean-cascade-done");
    session(
        &fixture,
        "s_donepar1",
        "one that finished",
        "completed",
        BIG,
    );

    let run = fixture.cli_stdin(&["sessions", "clean", "--cascade", "s_donepar1"], "y\n");
    let text = run.all();
    assert!(
        !on_disk(&fixture, "s_donepar1"),
        "a cascade does not remove a session that has finished, so the refusal \
         above refuses everything and proves nothing:\n{text}"
    );
}

#[test]
fn a_cascade_from_a_session_this_machine_does_not_have_is_a_lookup_that_found_nothing() {
    let fixture = Fixture::new("clean-cascade-unknown");
    session(&fixture, "s_keptdone", "one that finished", "completed", BIG);
    let run = fixture.cli_stdin(&["sessions", "clean", "--cascade", "s_nosuchone"], "y\n");
    let text = run.all();
    assert_eq!(run.code, Some(5), "a cascade from a session nobody has exited as though it cleaned:\n{text}");
    assert!(text.contains("s_nosuchone"), "the refusal does not name the session it could not find:\n{text}");
    assert!(on_disk(&fixture, "s_keptdone"), "a refused cascade deleted something:\n{text}");
}

#[test]
fn with_no_age_given_a_session_younger_than_the_retention_is_kept() {
    let fixture = Fixture::new("clean-retention");
    session(&fixture, "s_old11111", "an old piece of work", "completed", BIG);
    session_at(
        &fixture,
        "s_new11111",
        "a piece of work from today",
        "completed",
        BIG,
        "2999-01-01",
    );

    let run = fixture.cli(&["sessions", "clean", "--dry-run"]);
    let text = run.all();
    assert!(text.contains("session_retention_days"), "the age used is not named: {text}");
    assert!(text.contains("an old piece of work"), "an old session was not offered: {text}");
    assert!(
        !text.contains("a piece of work from today"),
        "a session younger than `session_retention_days` was offered for deletion: {text}"
    );

    fixture.write_config("session_retention_days = 100000\n");
    let kept = fixture.cli(&["sessions", "clean", "--dry-run"]);
    assert!(
        !kept.all().contains("an old piece of work"),
        "a session younger than the configured `session_retention_days` was offered, \
         so the setting is not what decides the age: {}",
        kept.all()
    );
}

#[test]
fn a_cleaned_session_takes_its_pin_and_label_with_it() {
    let fixture = Fixture::new("clean-marks");
    session(&fixture, "s_pinned11", "a pinned piece of work", "completed", BIG);
    session(&fixture, "s_stays111", "a session that stays", "killed", BIG);
    let layout = resolute::storage::Layout::at(fixture.home());
    let policy = resolute::storage::perms::Policy::default();
    let file = resolute::daemon::marks::marks_file(&layout);
    let mut marks = resolute::daemon::marks::Marks::load(file.clone());
    marks.set_pinned("s_pinned11", true, policy).expect("the pin");
    marks.set_pinned("s_stays111", true, policy).expect("the other pin");

    let run = fixture.cli_stdin(&["sessions", "clean", "--state", "completed"], "yes\n");
    assert!(!on_disk(&fixture, "s_pinned11"), "{}", run.all());

    let held = resolute::daemon::marks::Marks::load(file);
    assert!(
        !held.of("s_pinned11").pinned,
        "the session was deleted and its pin is still held: {}",
        run.all()
    );
    assert!(
        held.of("s_stays111").pinned,
        "a session that was not cleaned lost its pin: {}",
        run.all()
    );
}

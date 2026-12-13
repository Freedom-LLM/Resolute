mod common;

use common::{FakeProvider, Fixture, Reply};

fn project_toml() -> String {
    String::from(
        "[project]\nname = \"ledger\"\nsummary = \"A ledger to keep\"\n\n\
         [[role]]\nagent = \"bookkeeper\"\nrole = \"Bookkeeper\"\n\n\
         [[metric]]\nname = \"ledger_lines\"\nreporter = \"bookkeeper\"\n\
         type = \"number\"\nsummary = \"the ledger lines\"\n\n",
    )
}

fn write_project(fixture: &Fixture) {
    let dir = fixture.project().join(".resolute");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("project.toml"), project_toml()).unwrap();
}

fn install_agent(fixture: &Fixture) {
    let dir = fixture.home().join("agents").join("bookkeeper");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"bookkeeper\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\n\
             summary = \"Keeps the ledger.\"\n\
             [identity]\nrole = \"keeps the ledger\"\npersona = \"You keep the ledger.\"\n\
             [memory]\nscope = \"agent\"\n\
             [schedule]\ntype = \"event-driven\"\n\
             [runtime]\n\
             [access]\nprojects = [{project:?}]\n",
            project = fixture.project().display().to_string(),
        ),
    )
    .unwrap();
}

fn config(fixture: &Fixture, provider: &FakeProvider) {
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{url}\"\n\
         api_key = \"tk-gate-rebuild-0001\"\n\n\
         [[grants]]\ntool = \"Report\"\nscope = \"write:**\"\n",
        url = provider.base_url(),
    ));
}

fn history_path(fixture: &Fixture) -> std::path::PathBuf {
    fixture.project().join(".resolute/metrics.jsonl")
}

fn holds_ledger_lines(history: &str, value: u32) -> bool {
    history
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .any(|entry| entry["metric"] == "ledger_lines" && entry["value"] == value)
}

fn shows_a_row_of(screen: &str, value: &str) -> bool {
    screen
        .lines()
        .any(|line| line.split_whitespace().nth(1) == Some(value))
}

fn report_and_lose_the_cache(fixture: &Fixture, value: u32) -> String {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Report",
            &format!("{{\"metric\": \"ledger_lines\", \"value\": {value}}}"),
        ),
        Reply::text("Reported."),
    ]);
    config(fixture, &provider);
    let run = fixture.cli_stdin(&["run", "--agent", "bookkeeper", "count the ledger"], "");
    run.all()
}

#[test]
fn gate_the_metric_history_comes_back_after_the_cache_is_lost() {
    let fixture = Fixture::new("metrics-rebuild");
    install_agent(&fixture);
    write_project(&fixture);

    let screen = report_and_lose_the_cache(&fixture, 41);

    let history = history_path(&fixture);
    let before = common::reads::absent_or_read(&history);
    assert!(
        before.contains("ledger_lines"),
        "the Report never wrote a history line, so nothing was lost and nothing \
         can be recovered:\n{screen}"
    );
    assert!(
        holds_ledger_lines(&before, 41),
        "the reported value is not in the history:\n{before}"
    );

    let events: Vec<serde_json::Value> = fixture.events();
    assert!(
        events
            .iter()
            .any(|e| e["type"].as_str() == Some("metric_reported")),
        "no `metric_reported` event reached the session log, so the source the \
         rebuild reads is empty and this gate would pass for the wrong reason"
    );

    std::fs::remove_file(&history).expect("the history file should exist to be removed");
    let _ = std::fs::remove_file(fixture.project().join(".resolute/scoreboard.json"));

    let run = fixture.cli(&["scoreboard", "history", "ledger_lines"]);
    let shown = run.all();
    assert_eq!(
        run.code(),
        0,
        "`resolute scoreboard history` failed after the cache was lost:\n{shown}"
    );
    assert!(
        shows_a_row_of(&shown, "41"),
        "the history is rebuildable from the session logs, and the \
         reported value did not come back:\n{shown}"
    );
    let after = common::reads::absent_or_read(&history);
    assert!(
        holds_ledger_lines(&after, 41),
        "the answer was rebuilt and the file was not, so `metrics.jsonl` is \
         still lost:\n{after}"
    );
}

#[test]
fn control_a_project_that_never_reported_rebuilds_to_nothing() {
    let fixture = Fixture::new("metrics-rebuild-control");
    install_agent(&fixture);
    write_project(&fixture);

    let history = history_path(&fixture);
    assert!(
        !history.exists(),
        "the fixture starts with a history file, so this control is not testing \
         the empty case"
    );

    let run = fixture.cli(&["scoreboard"]);
    let shown = run.all();
    assert_eq!(run.code(), 0, "`resolute scoreboard` failed:\n{shown}");
    assert!(
        shown.contains("ledger_lines"),
        "the declared metric is not on the board at all:\n{shown}"
    );
    assert!(
        !history.exists(),
        "a project with no reports was given a `metrics.jsonl`, so the rebuild \
         invents a file where the truth is that there is nothing to rebuild"
    );
}

#[test]
fn gate_a_torn_history_line_is_rebuilt_from_the_session_logs() {
    let fixture = Fixture::new("metrics-torn");
    install_agent(&fixture);
    write_project(&fixture);

    let screen = report_and_lose_the_cache(&fixture, 90731);
    let history = history_path(&fixture);
    let sound = common::reads::absent_or_read(&history);
    assert!(
        sound.contains("\"value\":90731"),
        "the Report never wrote a history line, so there is nothing to tear:\n{screen}"
    );

    let torn = &sound[..sound.len() - 12];
    std::fs::write(&history, torn).unwrap();
    assert!(
        !torn.contains("\"value\":90731"),
        "the tear did not remove the value, so a lenient read would still answer \
         with it and this gate would measure nothing:\n{torn}"
    );

    let run = fixture.cli(&["scoreboard", "history", "ledger_lines"]);
    let shown = run.all();
    assert_eq!(run.code(), 0, "{shown}");
    assert!(
        shown.contains("90731"),
        "a line that cannot be read whole left the reported value out of the \
         history, and the session logs still hold the event it was written \
         from:\n{shown}"
    );
    assert!(
        shown.contains("jsonl.unread"),
        "the command that moved the operator's lines aside did not say it had, nor \
         where they went:\n{shown}"
    );
    assert!(
        shown.contains("could not be read as a metric"),
        "the repair does not say why it moved anything:\n{shown}"
    );
    assert!(
        shown.contains("1 line(s)"),
        "the repair moved exactly one line and did not say so, so the number it \
         reports is not the number it moved:\n{shown}"
    );

    let after = common::reads::absent_or_read(&history);
    assert!(
        after.contains("\"value\":90731"),
        "the answer was rebuilt and the file was not, so the next read tears \
         again:\n{after}"
    );
}

#[test]
fn gate_a_rebuild_with_no_events_to_draw_on_keeps_every_line_it_can_read() {
    let fixture = Fixture::new("metrics-torn-orphan");
    install_agent(&fixture);
    write_project(&fixture);

    report_and_lose_the_cache(&fixture, 90731);
    let history = history_path(&fixture);
    let sound = common::reads::absent_or_read(&history);
    assert!(sound.contains("\"value\":90731"), "nothing was reported");

    let kept = format!("{sound}{{\"metric\": \"ledger_lines\"\n");
    std::fs::write(&history, &kept).unwrap();
    let toml = project_toml().replace("name = \"ledger\"", "name = \"ledgerbis\"");
    std::fs::write(fixture.project().join(".resolute/project.toml"), toml).unwrap();

    let run = fixture.cli(&["scoreboard", "history", "ledger_lines"]);
    let shown = run.all();
    assert_eq!(run.code(), 0, "{shown}");

    let after = common::reads::absent_or_read(&history);
    assert!(
        after.contains("\"value\":90731"),
        "a rebuild that matched no event replaced the cache with what the events \
         alone account for, so one unreadable line destroyed every sound line \
         beside it:\n{after}"
    );
    assert!(
        shown.contains("90731"),
        "the lines that did read were dropped from the answer as well, so the \
         operator is shown less than the file holds:\n{shown}"
    );
}

#[test]
fn gate_a_project_file_that_does_not_read_is_not_reported_as_missing() {
    let fixture = Fixture::new("metrics-bad-project");
    install_agent(&fixture);
    write_project(&fixture);

    let manifest = fixture.project().join(".resolute/project.toml");
    let toml = project_toml().replace("name = \"ledger\"", "name = \"Ledger Two\"");
    std::fs::write(&manifest, toml).unwrap();

    let run = fixture.cli(&["scoreboard"]);
    let shown = run.all();
    assert_eq!(
        run.code(),
        3,
        "a project file that is present but does not parse exits with the code for \
         a file that is not there, so a script branching on it goes and makes one \
         that already exists:\n{shown}"
    );
    assert!(
        shown.contains("Ledger Two"),
        "the refusal does not name what it could not read:\n{shown}"
    );
    assert!(
        !shown.contains("No project.toml"),
        "the file is there and was read; saying it is absent sends the operator to \
         create one that already exists:\n{shown}"
    );
    assert!(
        manifest.exists(),
        "the manifest the operator wrote was removed"
    );
}

#[test]
fn gate_a_line_no_event_backs_survives_the_rebuild() {
    let fixture = Fixture::new("metrics-partial");
    install_agent(&fixture);
    write_project(&fixture);

    report_and_lose_the_cache(&fixture, 90731);
    let history = history_path(&fixture);
    let backed = common::reads::absent_or_read(&history);
    assert!(backed.contains("\"value\":90731"), "nothing was reported");

    let unbacked = backed
        .trim_end()
        .replace("\"value\":90731", "\"value\":90732")
        .replace("\"seq\":", "\"seq\":100");
    let parsed: serde_json::Value = serde_json::from_str(&unbacked).unwrap();
    assert_eq!(
        parsed["value"], 90732,
        "the hand-made line is not a metric line, so this gate measures nothing"
    );

    let torn = format!("{unbacked}\n{backed}{{\"metric\": \"ledger_lines\"\n");
    std::fs::write(&history, torn).unwrap();

    let run = fixture.cli(&["scoreboard", "history", "ledger_lines"]);
    let shown = run.all();
    assert_eq!(run.code(), 0, "{shown}");
    assert!(
        shown.contains("90731"),
        "the value the session logs hold did not come back:\n{shown}"
    );
    assert!(
        shown.contains("90732"),
        "a sound line that no surviving event backs was dropped from the answer, \
         so a rebuild costs every report whose session log has been cleaned:\n{shown}"
    );

    let after = common::reads::absent_or_read(&history);
    assert!(
        after.contains("\"value\":90732"),
        "the rebuild replaced the cache with the events alone, so a sound line it \
         could not derive is gone from disk for good:\n{after}"
    );
    assert!(
        after.contains("\"value\":90731"),
        "the rebuilt file is missing the value the events do hold:\n{after}"
    );
}

#[test]
fn gate_a_project_file_that_cannot_be_read_is_not_reported_as_missing() {
    let fixture = Fixture::new("metrics-unreadable-project");
    install_agent(&fixture);
    write_project(&fixture);

    let manifest = fixture.project().join(".resolute/project.toml");
    std::fs::write(&manifest, [0x66, 0x6f, 0xff, 0x6f]).unwrap();

    let run = fixture.cli(&["scoreboard"]);
    let shown = run.all();
    assert_eq!(
        run.code(),
        3,
        "a project file that cannot be decoded was treated as absent:\n{shown}"
    );
    assert!(
        !shown.contains("No project.toml"),
        "the file is there; saying it is absent sends the operator to create one \
         that already exists:\n{shown}"
    );
}

#[test]
fn gate_scanning_many_directories_stays_quiet_about_the_ones_with_no_project() {
    let fixture = Fixture::new("metrics-all-quiet");
    fixture.made_a_project(&fixture.project());
    install_agent(&fixture);
    write_project(&fixture);
    report_and_lose_the_cache(&fixture, 90731);

    let with_project = fixture.cli(&["scoreboard", "--all"]);
    let listed = with_project.all();
    assert!(
        listed.contains("ledger"),
        "the scan does not find the project it was given, so removing it below \
         changes nothing and this gate measures nothing:\n{listed}"
    );

    std::fs::remove_file(fixture.project().join(".resolute/project.toml")).unwrap();
    let run = fixture.cli(&["scoreboard", "--all"]);
    let shown = run.all();
    assert_eq!(run.code(), 0, "{shown}");
    assert!(
        !shown.contains("No project.toml"),
        "a scan across every directory a session ran in complains once per \
         directory that holds no project, and most of them do not:\n{shown}"
    );
}

#[test]
fn gate_a_torn_cache_with_no_events_behind_it_still_answers_from_what_reads() {
    let fixture = Fixture::new("metrics-no-events");
    write_project(&fixture);

    let line = serde_json::json!({
        "metric": "ledger_lines",
        "value": 90733,
        "reporter": "bookkeeper",
        "project": "ledger",
        "session": "s_absent",
        "seq": 1,
        "ts": &resolute::events::clock::iso8601(1_577_923_200),
    });
    let history = history_path(&fixture);
    std::fs::create_dir_all(history.parent().unwrap()).unwrap();
    std::fs::write(
        &history,
        format!("{line}\n{{\"metric\": \"ledger_lines\"\n"),
    )
    .unwrap();

    let run = fixture.cli(&["scoreboard", "history", "ledger_lines"]);
    let shown = run.all();
    assert_eq!(run.code(), 0, "{shown}");
    assert!(
        shown.contains("90733"),
        "a torn line with no session log behind it took the sound line beside it \
         out of the answer, so the operator is shown less than the file \
         holds:\n{shown}"
    );

    let after = common::reads::absent_or_read(&history);
    assert!(
        readable(&after),
        "the file was left torn, so every later read tears again and a Report is \
         refused for as long as it stays that way:\n{after}"
    );
    assert!(
        after.contains("90733"),
        "the repair dropped the sound line:\n{after}"
    );
    let aside = history.with_extension("jsonl.unread");
    assert!(
        aside.exists(),
        "the lines the repair could not read were dropped with no copy kept, so a \
         read command destroyed what an operator might still have salvaged"
    );
    let salvage = std::fs::read_to_string(&aside).unwrap();
    assert!(
        salvage.contains("{\"metric\": \"ledger_lines\""),
        "the line the repair could not read was not kept aside:\n{salvage}"
    );
    assert!(
        !salvage.contains("90733"),
        "the salvage holds lines that read perfectly well, so it grows with every \
         repair and buries the ones an operator needs to see:\n{salvage}"
    );
}

fn readable(text: &str) -> bool {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .all(|line| serde_json::from_str::<serde_json::Value>(line).is_ok())
}

#[test]
fn gate_a_cache_with_bytes_that_are_not_text_keeps_the_lines_that_are() {
    let fixture = Fixture::new("metrics-undecodable");
    install_agent(&fixture);
    write_project(&fixture);

    report_and_lose_the_cache(&fixture, 90731);
    let history = history_path(&fixture);
    let sound = std::fs::read(&history).unwrap();
    let mut bytes = sound.clone();
    bytes.push(0xff);
    std::fs::write(&history, &bytes).unwrap();

    let run = fixture.cli(&["scoreboard", "history", "ledger_lines"]);
    let shown = run.all();
    assert_eq!(run.code(), 0, "{shown}");
    assert!(
        shown.contains("90731"),
        "a cache that cannot be decoded left the value the session logs hold out \
         of the answer:\n{shown}"
    );

    let after = std::fs::read(&history).unwrap();
    assert!(
        std::str::from_utf8(&after).is_ok(),
        "a cache that cannot be decoded was left exactly as it was, so the command \
         the refusals name does nothing and a Report stays refused for ever"
    );
    let aside = common::reads::absent_or_read_bytes(&history.with_extension("jsonl.unread"));
    assert!(
        aside.contains(&0xff),
        "the bytes an operator could still have salvaged are gone, and nothing \
         holds them"
    );
    assert_eq!(
        std::str::from_utf8(&after).expect("the cache is not text"),
        std::str::from_utf8(&sound).expect("the cache read before this one is not text"),
        "a line that is perfectly good text was moved aside because a different \
         chunk of the same file was not"
    );
    assert!(
        shown.contains("jsonl.unread"),
        "the command that moved bytes aside did not say where they went:\n{shown}"
    );
}

#[test]
fn gate_an_undecodable_cache_keeps_the_lines_that_do_read() {
    let fixture = Fixture::new("metrics-undecodable-mixed");
    install_agent(&fixture);
    write_project(&fixture);

    report_and_lose_the_cache(&fixture, 90791);
    let history = history_path(&fixture);
    let sound = common::reads::absent_or_read(&history);
    let unbacked = sound
        .trim_end()
        .replace("\"value\":90791", "\"value\":90792")
        .replace("\"seq\":", "\"seq\":100");
    let mut bytes = format!("{unbacked}\n{sound}").into_bytes();
    bytes.push(0xff);
    bytes.push(b'\n');
    std::fs::write(&history, &bytes).unwrap();

    let run = fixture.cli(&["scoreboard", "history", "ledger_lines"]);
    let shown = run.all();
    assert_eq!(run.code(), 0, "{shown}");
    assert!(
        shown.contains("90792"),
        "a line that reads perfectly well was thrown away because a different line \
         in the same file did not decode, and no event backs it:\n{shown}"
    );
    assert!(
        shown.contains("90791"),
        "the value the events hold did not come back:\n{shown}"
    );

    let aside = common::reads::absent_or_read_bytes(&history.with_extension("jsonl.unread"));
    assert!(
        aside.contains(&0xff),
        "the bytes that are not text were not kept aside"
    );
    let rebuilt = common::reads::absent_or_read_bytes(&history);
    assert!(
        std::str::from_utf8(&rebuilt).is_ok(),
        "the rebuilt file still holds bytes that are not text"
    );
    assert!(
        !String::from_utf8_lossy(&rebuilt).contains('\u{FFFD}'),
        "a byte that is not text was decoded to a replacement character and \
         written back as if it were data"
    );
}

#[test]
fn gate_a_rebuild_does_not_report_the_same_report_twice() {
    let fixture = Fixture::new("metrics-idempotent");
    install_agent(&fixture);
    write_project(&fixture);

    report_and_lose_the_cache(&fixture, 90731);
    let history = history_path(&fixture);
    let sound = common::reads::absent_or_read(&history);
    let lines = sound.lines().filter(|l| !l.trim().is_empty()).count();
    assert_eq!(
        lines, 1,
        "the fixture reported once and wrote {lines} lines"
    );

    std::fs::write(&history, format!("{sound}{{\"metric\": \"ledger_lines\"\n")).unwrap();
    let run = fixture.cli(&["scoreboard", "history", "ledger_lines"]);
    let shown = run.all();
    assert_eq!(run.code(), 0, "{shown}");
    assert!(
        shown.contains("1 report(s)"),
        "one report came back as something other than one report, so the cache \
         line and the event it was written from are counted as two:\n{shown}"
    );

    let after = common::reads::absent_or_read(&history);
    let kept = after.lines().filter(|l| !l.trim().is_empty()).count();
    assert_eq!(
        kept, 1,
        "one report is on disk {kept} times, so every rebuild grows the file:\n{after}"
    );

    std::fs::write(&history, format!("{after}{{\"metric\": \"ledger_lines\"\n")).unwrap();
    let again = fixture.cli(&["scoreboard", "history", "ledger_lines"]);
    let twice = common::reads::absent_or_read(&history);
    assert_eq!(
        twice.lines().filter(|l| !l.trim().is_empty()).count(),
        1,
        "a second rebuild of the same one report wrote it a second time:\n{}",
        again.all()
    );
}

#[test]
fn gate_a_manifest_the_operator_may_not_read_exits_as_a_permission_fault() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new("metrics-forbidden-project");
    install_agent(&fixture);
    write_project(&fixture);

    let manifest = fixture.project().join(".resolute/project.toml");
    std::fs::set_permissions(&manifest, std::fs::Permissions::from_mode(0o000)).unwrap();

    let run = fixture.cli(&["scoreboard"]);
    let shown = run.all();
    std::fs::set_permissions(&manifest, std::fs::Permissions::from_mode(0o600)).unwrap();

    // SAFETY: geteuid takes no argument, reads a value the kernel keeps for this
    // process, and cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        assert_ne!(
            run.code(),
            2,
            "this test runs as root, which reads a file nobody else can, so the \
             permission fault below is not what an ordinary operator would meet. \
             Root reading it and still failing means the fixture is broken rather \
             than the mode:\n{shown}"
        );
        return;
    }

    assert_eq!(
        run.code(),
        2,
        "a file the operator has no permission to read exits with a code that says \
         the project is misconfigured, and nothing about it is:\n{shown}"
    );
    assert!(
        !shown.contains("No project.toml"),
        "a file that is there but forbidden was called absent:\n{shown}"
    );
}

#[test]
fn gate_a_cache_of_nothing_but_torn_lines_is_still_repaired() {
    let fixture = Fixture::new("metrics-all-torn");
    write_project(&fixture);

    let history = history_path(&fixture);
    std::fs::create_dir_all(history.parent().unwrap()).unwrap();
    std::fs::write(&history, "{\"metric\": \"ledger_lines\"\n").unwrap();

    let run = fixture.cli(&["scoreboard", "history", "ledger_lines"]);
    let shown = run.all();
    assert_eq!(run.code(), 0, "{shown}");

    let after = common::reads::absent_or_read(&history);
    assert!(
        readable(&after),
        "a cache whose every line is torn was left exactly as it was, so a Report \
         stays refused for as long as it does and the command its refusal names \
         does nothing:\n{after}"
    );
    let aside = history.with_extension("jsonl.unread");
    assert!(
        common::reads::absent_or_read(&aside)
            .contains("ledger_lines"),
        "the only copy of what the repair could not read was not kept"
    );
}

#[test]
fn gate_a_repair_that_loses_nothing_keeps_the_earlier_salvage() {
    let fixture = Fixture::new("metrics-salvage");
    install_agent(&fixture);
    write_project(&fixture);

    report_and_lose_the_cache(&fixture, 90731);
    let history = history_path(&fixture);
    let sound = common::reads::absent_or_read(&history);
    std::fs::write(&history, format!("{sound}{{\"handwritten\": true\n")).unwrap();
    fixture.cli(&["scoreboard", "history", "ledger_lines"]);

    let aside = history.with_extension("jsonl.unread");
    let salvage = common::reads::absent_or_read(&aside);
    assert!(
        salvage.contains("handwritten"),
        "the line the repair could not read was not kept aside:\n{salvage}"
    );

    let repaired = common::reads::absent_or_read(&history);
    std::fs::write(&history, format!("{repaired}{{\"second\": true\n")).unwrap();
    fixture.cli(&["scoreboard", "history", "ledger_lines"]);
    let after = common::reads::absent_or_read(&aside);
    assert!(
        after.contains("handwritten") && after.contains("second"),
        "a second repair replaced the first repair's salvage instead of adding to \
         it, so the earlier lines are gone:\n{after}"
    );

    std::fs::remove_file(&history).unwrap();
    fixture.cli(&["scoreboard", "history", "ledger_lines"]);
    assert_eq!(
        common::reads::absent_or_read(&aside),
        after,
        "a later rebuild that lost nothing overwrote what earlier ones could not read"
    );
}

#[test]
fn gate_a_scan_the_operator_did_not_name_writes_nothing() {
    let fixture = Fixture::new("metrics-scan-readonly");
    fixture.made_a_project(&fixture.project());
    install_agent(&fixture);
    write_project(&fixture);
    report_and_lose_the_cache(&fixture, 90731);

    let history = history_path(&fixture);
    let torn = format!(
        "{}{{\"metric\": \"ledger_lines\"\n",
        common::reads::absent_or_read(&history)
    );
    std::fs::write(&history, &torn).unwrap();

    let run = fixture.cli(&["scoreboard", "--all"]);
    let shown = run.all();
    assert_eq!(run.code(), 0, "{shown}");
    assert!(
        shown.contains("90731"),
        "the scan did not answer from the events it could read:\n{shown}"
    );
    assert_eq!(
        common::reads::absent_or_read(&history),
        torn,
        "a scan across directories the operator never named repaired one of them, \
         so a read of many projects writes into every one of them"
    );
    assert!(
        !history.with_extension("jsonl.unread").exists(),
        "the scan left a salvage file in a directory the operator never named"
    );
}

#[test]
fn gate_the_event_carries_the_stamp_the_report_wrote() {
    let fixture = Fixture::new("metrics-stamp");
    install_agent(&fixture);
    write_project(&fixture);

    report_and_lose_the_cache(&fixture, 90761);
    let line: serde_json::Value = serde_json::from_str(
        common::reads::absent_or_read(&history_path(&fixture))
            .lines()
            .next()
            .expect("the report wrote no history line"),
    )
    .expect("the history line is not an object");

    let events: Vec<serde_json::Value> = fixture.events();
    let reported = events
        .iter()
        .find(|e| e["type"].as_str() == Some("metric_reported"))
        .expect("no metric_reported event reached the session log");

    assert_eq!(
        reported["payload"]["reported_seq"], line["seq"],
        "the event does not carry the sequence the history line holds, so the two \
         records of one report cannot be told from two reports:\n{reported}"
    );
    assert_eq!(
        reported["payload"]["reported_ts"], line["ts"],
        "the event does not carry the timestamp the history line holds:\n{reported}"
    );
    assert_ne!(
        reported["seq"], line["seq"],
        "the event and the report happen to share a sequence in this fixture, so \
         nothing above is measured"
    );
}

#[test]
fn gate_an_empty_cache_beside_events_is_rebuilt_rather_than_answered() {
    let fixture = Fixture::new("metrics-empty-cache");
    install_agent(&fixture);
    write_project(&fixture);

    report_and_lose_the_cache(&fixture, 90771);
    let history = history_path(&fixture);
    assert!(
        common::reads::absent_or_read(&history)
            .contains("90771"),
        "nothing was reported"
    );
    std::fs::write(&history, "").unwrap();

    let run = fixture.cli(&["scoreboard", "history", "ledger_lines"]);
    let shown = run.all();
    assert_eq!(run.code(), 0, "{shown}");
    assert!(
        shown.contains("90771"),
        "an empty cache read as a whole answer of nothing, so the events behind it \
         were never consulted:\n{shown}"
    );
    assert!(
        common::reads::absent_or_read(&history)
            .contains("90771"),
        "the answer was rebuilt and the file was left empty, so the next read pays \
         for it again"
    );
    assert!(
        !history.with_extension("jsonl.unread").exists(),
        "a rebuild that lost nothing left a salvage file, so an operator is sent \
         looking for lines that were never lost"
    );
}

#[test]
fn gate_a_later_repair_does_not_clobber_an_undecodable_salvage() {
    let fixture = Fixture::new("metrics-salvage-bytes");
    install_agent(&fixture);
    write_project(&fixture);

    report_and_lose_the_cache(&fixture, 90801);
    let history = history_path(&fixture);
    let sound = std::fs::read(&history).unwrap();
    let mut raw = sound.clone();
    raw.push(0xff);
    std::fs::write(&history, &raw).unwrap();
    fixture.cli(&["scoreboard", "history", "ledger_lines"]);

    let aside = history.with_extension("jsonl.unread");
    let first = common::reads::absent_or_read_bytes(&aside);
    assert!(
        std::str::from_utf8(&first).is_err(),
        "the salvage of an undecodable cache reads as text, so a later repair \
         reading it as text would not lose anything and this measures nothing"
    );

    let repaired = common::reads::absent_or_read(&history);
    std::fs::write(&history, format!("{repaired}{{\"torn\": true\n")).unwrap();
    fixture.cli(&["scoreboard", "history", "ledger_lines"]);

    let second = common::reads::absent_or_read_bytes(&aside);
    assert_eq!(
        second.get(..first.len()),
        Some(&first[..]),
        "a repair that could read the file replaced a salvage it could not read, \
         so the bytes the operator might still have recovered are gone"
    );
    assert!(
        String::from_utf8_lossy(&second).contains("torn"),
        "the second repair kept nothing of its own"
    );
}

#[test]
fn gate_a_bad_byte_inside_a_field_is_not_decoded_into_data() {
    let fixture = Fixture::new("metrics-bad-byte-inside");
    install_agent(&fixture);
    write_project(&fixture);

    report_and_lose_the_cache(&fixture, 90811);
    let history = history_path(&fixture);
    let sound = std::fs::read(&history).unwrap();
    let at = sound
        .windows(11)
        .position(|w| w == b"bookkeeper\"")
        .expect("the fixture line does not name the reporter");
    let mut planted = sound.clone();
    planted[at + 5] = 0xff;
    assert!(
        String::from_utf8_lossy(&planted).contains('\u{FFFD}'),
        "the plant is still valid text, so nothing about decoding is measured"
    );
    assert!(
        serde_json::from_str::<serde_json::Value>(String::from_utf8_lossy(&planted).trim_end())
            .is_ok(),
        "the plant does not read as an entry once decoded loosely, so it cannot be \
         promoted into the file and this gate measures nothing"
    );
    std::fs::write(&history, &planted).unwrap();

    let run = fixture.cli(&["scoreboard", "history", "ledger_lines"]);
    let shown = run.all();
    assert_eq!(run.code(), 0, "{shown}");

    let after = common::reads::absent_or_read_bytes(&history);
    assert!(
        !String::from_utf8_lossy(&after).contains('\u{FFFD}'),
        "a byte that is not text was decoded to a replacement character and written \
         back as if an operator had reported it:\n{}",
        String::from_utf8_lossy(&after)
    );
    assert!(
        !after.is_empty() && std::str::from_utf8(&after).is_ok(),
        "the cache was left in a state the next read cannot use"
    );
    assert!(
        common::reads::absent_or_read_bytes(&history.with_extension("jsonl.unread"))
            .contains(&0xff),
        "the bytes that are not text were not kept aside"
    );
    assert!(
        shown.contains("90811"),
        "the value the session logs hold did not come back:\n{shown}"
    );
}

#[test]
fn gate_a_repair_that_cannot_lock_leaves_the_file_and_says_so() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new("metrics-repair-locked");
    install_agent(&fixture);
    write_project(&fixture);

    report_and_lose_the_cache(&fixture, 90821);
    let history = history_path(&fixture);
    let torn = format!(
        "{}{{\"metric\": \"ledger_lines\"\n",
        common::reads::absent_or_read(&history)
    );
    std::fs::write(&history, &torn).unwrap();

    let lock = history.with_file_name("metrics.jsonl.lock");
    std::fs::write(&lock, "").unwrap();
    std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o000)).unwrap();
    let run = fixture.cli(&["scoreboard", "history", "ledger_lines"]);
    let shown = run.all();
    std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o600)).unwrap();

    assert_eq!(run.code(), 0, "{shown}");
    assert!(
        shown.contains("90821"),
        "a repair that could not take the lock also stopped answering:\n{shown}"
    );
    // SAFETY: geteuid takes no argument, reads a value the kernel keeps for this
    // process, and cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        assert!(
            !shown.contains("could not be locked"),
            "this test runs as root, which opens a lock file nobody else can, so \
             the refusal below is not what an ordinary operator would meet. Root \
             being refused means the fixture is broken rather than the mode:\n{shown}"
        );
        return;
    }
    assert!(
        shown.contains("could not be locked"),
        "the file was left as it was and nothing said so, so an operator sees a \
         cache that never gets repaired and no reason:\n{shown}"
    );
    assert_eq!(
        common::reads::absent_or_read(&history),
        torn,
        "the file was rewritten without the lock that serializes it"
    );
}

#[test]
fn gate_a_scan_and_a_single_project_read_agree_about_the_same_cache() {
    let fixture = Fixture::new("metrics-scan-agrees");
    fixture.made_a_project(&fixture.project());
    install_agent(&fixture);
    write_project(&fixture);

    report_and_lose_the_cache(&fixture, 90831);
    let history = history_path(&fixture);
    let backed = common::reads::absent_or_read(&history);
    let unbacked = backed
        .trim_end()
        .replace("\"value\":90831", "\"value\":90832")
        .replace("\"seq\":", "\"seq\":100")
        .replace("\"ts\":\"20", "\"ts\":\"21");
    let mut planted = format!("{backed}{unbacked}\n").into_bytes();
    planted.push(0xff);
    planted.push(b'\n');
    std::fs::write(&history, &planted).unwrap();

    let scan = fixture.cli(&["scoreboard", "--all"]);
    let scanned = scan.all();
    assert_eq!(scan.code(), 0, "{scanned}");
    assert!(
        scanned.contains("90832"),
        "the scan answered from the session logs alone because one byte of the \
         cache is not text, so it reports a different current value than a read of \
         the same project does:\n{scanned}"
    );

    let single = fixture.cli(&["scoreboard"]);
    let shown = single.all();
    assert!(
        shown.contains("90832"),
        "the single-project read does not hold the value this gate compares \
         against, so nothing is being compared:\n{shown}"
    );
}

#[test]
fn gate_a_salvage_that_cannot_be_written_leaves_both_files_alone() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new("metrics-salvage-forbidden");
    install_agent(&fixture);
    write_project(&fixture);

    report_and_lose_the_cache(&fixture, 90841);
    let history = history_path(&fixture);
    let aside = history.with_extension("jsonl.unread");

    let sound = common::reads::absent_or_read(&history);
    std::fs::write(&history, format!("{sound}{{\"earlier\": true\n")).unwrap();
    fixture.cli(&["scoreboard", "history", "ledger_lines"]);
    let earlier = common::reads::absent_or_read(&aside);
    assert!(
        earlier.contains("earlier"),
        "the first repair did not put anything aside, so there is no earlier salvage \
         for a second repair to destroy and this gate measures nothing:\n{earlier}"
    );

    std::fs::set_permissions(&aside, std::fs::Permissions::from_mode(0o000)).unwrap();
    let repaired = common::reads::absent_or_read(&history);
    let torn = format!("{repaired}{{\"later\": true\n");
    std::fs::write(&history, &torn).unwrap();

    let run = fixture.cli(&["scoreboard", "history", "ledger_lines"]);
    let shown = run.all();
    std::fs::set_permissions(&aside, std::fs::Permissions::from_mode(0o600)).unwrap();

    // SAFETY: geteuid takes no argument, reads a value the kernel keeps for this
    // process, and cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        assert_ne!(
            common::reads::absent_or_read(&aside),
            earlier,
            "this test runs as root, which writes a file nobody else can, so the \
             refusal below is not what an ordinary operator would meet. Root leaving \
             the salvage untouched means the fixture is broken rather than the \
             mode:\n{shown}"
        );
        return;
    }

    assert_eq!(
        common::reads::absent_or_read(&aside),
        earlier,
        "a salvage file the account cannot open was treated as empty and replaced, \
         destroying every line an earlier repair could not read"
    );
    assert_eq!(
        common::reads::absent_or_read(&history),
        torn,
        "the cache was rewritten while the lines it drops had nowhere to go"
    );
    assert!(
        shown.contains("jsonl.unread"),
        "the repair could not keep the lines it drops and did not name the file it \
         could not write:\n{shown}"
    );
    assert!(
        shown.contains("90841"),
        "a repair that had to refuse also stopped answering:\n{shown}"
    );
}

#[test]
fn gate_a_cache_missing_a_whole_report_is_reconciled_by_the_command_that_repairs() {
    let fixture = Fixture::new("metrics-short-cache");
    install_agent(&fixture);
    write_project(&fixture);

    report_and_lose_the_cache(&fixture, 91001);
    report_and_lose_the_cache(&fixture, 91002);
    let history = history_path(&fixture);
    let both = common::reads::absent_or_read(&history);
    assert!(
        both.contains("91001") && both.contains("91002"),
        "the two reports did not both reach the cache, so shortening it measures \
         nothing:\n{both}"
    );

    let first = both.lines().next().expect("a first line").to_string();
    std::fs::write(&history, format!("{first}\n")).unwrap();
    let short = common::reads::absent_or_read(&history);
    assert!(
        readable(&short),
        "the shortened cache does not read whole, so this gate measures the torn \
         path that is already covered rather than a valid short one:\n{short}"
    );
    assert!(
        !short.contains("91002"),
        "the shortened cache still holds the second report:\n{short}"
    );

    let run = fixture.cli(&["scoreboard", "history", "ledger_lines"]);
    let shown = run.all();
    assert_eq!(run.code(), 0, "{shown}");
    assert!(
        shown.contains("91002"),
        "a cache that reads whole but has lost a report answered from itself, so \
         the operator is shown a stale value with nothing said:\n{shown}"
    );

    let after = common::reads::absent_or_read(&history);
    assert!(
        after.contains("91001") && after.contains("91002"),
        "the answer was reconciled and the file was not, so the next read is stale \
         again:\n{after}"
    );
}

#[test]
fn gate_a_scan_says_which_projects_it_left_out_rather_than_claiming_there_are_none() {
    let fixture = Fixture::new("metrics-all-unreadable");
    fixture.made_a_project(&fixture.project());
    install_agent(&fixture);
    write_project(&fixture);
    report_and_lose_the_cache(&fixture, 91101);

    let found = fixture.cli(&["scoreboard", "--all"]);
    let listed = found.all();
    assert!(
        listed.contains("ledger"),
        "the scan does not find the project it was given, so breaking it below \
         changes nothing and this gate measures nothing:\n{listed}"
    );

    let manifest = fixture.project().join(".resolute/project.toml");
    std::fs::write(&manifest, "this is not a project manifest\n").unwrap();
    let run = fixture.cli(&["scoreboard", "--all"]);
    let shown = run.all();
    assert_ne!(
        run.code(),
        0,
        "the board left a project out and exited as a success, so a script reading it \
         takes a short report for a whole one:\n{shown}"
    );
    assert!(
        !shown.contains("No projects yet"),
        "every project a session ran in was skipped because its manifest could not \
         be read, and the scan told the operator they have no projects — a cause \
         nobody observed:\n{shown}"
    );
    assert!(
        shown.contains("project.toml"),
        "the scan left a discovered project out and did not name it or say why, so \
         the board is short with nothing to explain it:\n{shown}"
    );
}

#[test]
fn unread_evidence_keeps_its_bytes_private_and_out_of_the_display() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new("metrics-private-evidence");
    install_agent(&fixture);
    write_project(&fixture);
    report_and_lose_the_cache(&fixture, 90731);
    let key = "test-key-that-is-long-salvage";
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\napi_key = \"{key}\"\n"));
    let history = history_path(&fixture);
    let sound = std::fs::read(&history).unwrap();
    let mut unread = format!("unread {key}").into_bytes();
    unread.extend_from_slice(&[0xff, b'\n']);
    let mut bytes = sound.clone();
    bytes.extend_from_slice(&unread);
    std::fs::write(&history, bytes).unwrap();
    let run = fixture.cli(&["scoreboard", "history", "ledger_lines"]);
    assert_eq!(run.code(), 0, "{}", run.all());
    let aside = history.with_extension("jsonl.unread");
    let kept = std::fs::read(&aside).unwrap();
    assert!(
        kept.contains(&0xff),
        "the byte that is not text was not kept, so the salvage lost what only it \
         was holding"
    );
    assert!(
        kept.starts_with(b"unread "),
        "the readable part of the unread line was not kept: {}",
        String::from_utf8_lossy(&kept)
    );
    assert!(
        !kept.windows(key.len()).any(|held| held == key.as_bytes()),
        "the configured credential was copied into the salvage: {}",
        String::from_utf8_lossy(&kept)
    );
    assert_eq!(std::fs::metadata(&aside).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(
        std::fs::read(&history).unwrap(),
        sound,
        "the lines that did read were not left as they were"
    );
    assert!(!run.all().contains(key), "private evidence reached the display");
}

#[test]
fn gate_a_credential_its_unreadable_bytes_broke_apart_is_not_copied_aside() {
    let secret = "test-key-that-a-bad-byte-splits";
    let fixture = Fixture::new("metrics-split-secret");
    install_agent(&fixture);
    write_project(&fixture);
    fixture.write_config(&format!(
        "[secrets]\nprobe_key = \"{secret}\"\n\n\
         [model]\nbackend = \"custom\"\nid = \"probe/model\"\n\
         api_key = \"secrets:probe_key\"\n"
    ));

    let history = history_path(&fixture);
    std::fs::create_dir_all(history.parent().expect("a project directory")).unwrap();
    let (head, tail) = secret.split_at(10);
    let mut raw: Vec<u8> = Vec::new();
    raw.extend_from_slice(b"{\"project\":\"ledger\",\"kind\":\"turn\"}\n");
    raw.extend_from_slice(format!("split {head}").as_bytes());
    raw.extend_from_slice(&[0xff, 0xfe]);
    raw.extend_from_slice(format!("{tail} end\n").as_bytes());
    raw.extend_from_slice(format!("whole {secret}").as_bytes());
    raw.extend_from_slice(&[0xff, 0xfe]);
    raw.extend_from_slice(b" tail\n");
    raw.extend_from_slice(b"plain ");
    raw.extend_from_slice(&[0xff, 0xfe]);
    raw.extend_from_slice(b" bytes and no credential\n");
    std::fs::write(&history, &raw).unwrap();

    let run = fixture.cli(&["scoreboard", "show"]);
    assert_eq!(run.code(), 0, "{}", run.all());

    let aside = history.with_extension("jsonl.unread");
    let kept = std::fs::read(&aside).unwrap_or_else(|why| panic!("{}: {why}", aside.display()));
    let seen = |needle: &str| {
        kept.windows(needle.len())
            .any(|window| window == needle.as_bytes())
    };
    assert!(
        !seen(secret),
        "the whole credential is in the file the operator is told to keep: {:?}",
        String::from_utf8_lossy(&kept)
    );
    assert!(
        !(seen(head) && seen(tail)),
        "both halves of a credential its unreadable bytes broke apart are in the \
         file, so anything that drops those bytes reads the credential back: {:?}",
        String::from_utf8_lossy(&kept)
    );
    assert!(
        seen("REDACTED"),
        "a credential the unreadable bytes left whole was copied without being \
         redacted: {:?}",
        String::from_utf8_lossy(&kept)
    );
    assert!(
        seen("bytes and no credential"),
        "a line whose unreadable bytes hold no credential was dropped along with \
         the one that did: {:?}",
        String::from_utf8_lossy(&kept)
    );
    assert!(
        run.all().contains("not copied"),
        "a line was withheld and the operator is not told:\n{}",
        run.all()
    );
    assert!(
        run.all().contains("redacted where its bytes can be read"),
        "the file holds a redacted credential and the notice over it does not say \
         the file is redacted at all:\n{}",
        run.all()
    );
}

#[test]
fn gate_a_retired_metric_keeps_the_history_it_had() {
    let fixture = Fixture::new("metrics-retired");
    install_agent(&fixture);
    write_project(&fixture);
    let screen = report_and_lose_the_cache(&fixture, 37);
    assert!(holds_ledger_lines(&common::reads::absent_or_read(&history_path(&fixture)), 37), "the control failed: nothing was reported:\n{screen}");

    std::fs::write(
        fixture.project().join(".resolute/project.toml"),
        project_toml().replace("ledger_lines", "ledger_pages"),
    )
    .unwrap();

    let run = fixture.cli(&["scoreboard", "history", "ledger_lines"]);
    let shown = run.all();
    assert_eq!(run.code(), 0, "the reports of a metric taken out of the project file cannot be shown:\n{shown}");
    assert!(shows_a_row_of(&shown, "37"), "{shown}");
    assert!(shown.contains("no longer declared"), "the history of a retired metric is not said to be one:\n{shown}");

    let never = fixture.cli(&["scoreboard", "history", "never_reported"]);
    assert_ne!(never.code(), 0, "the control failed: a metric nothing declared or reported was answered:\n{}", never.all());
}

#[test]
fn gate_a_committed_metric_reaches_the_session_log_when_the_scoreboard_cannot_be_rewritten() {
    let fixture = Fixture::new("metrics-unrefreshed");
    install_agent(&fixture);
    write_project(&fixture);
    std::fs::create_dir_all(fixture.project().join(".resolute/scoreboard.json/held")).unwrap();

    let screen = report_and_lose_the_cache(&fixture, 7);

    assert!(
        holds_ledger_lines(&common::reads::absent_or_read(&history_path(&fixture)), 7),
        "the control failed: the metric was never committed, so its receipt measures nothing:\n{screen}"
    );
    let events: Vec<serde_json::Value> = fixture.events();
    let result = events
        .iter()
        .rev()
        .find(|e| e["type"] == "tool_result" && e["payload"]["tool"] == "Report")
        .expect("the Report call left no result");
    assert!(
        events.iter().any(|e| e["type"] == "metric_reported"),
        "a metric committed to the history has no `metric_reported` record because its scoreboard could not be rewritten"
    );
    assert!(
        result["payload"]["result"]["warning"].as_str().is_some_and(|warning| warning.contains("Do not report it again")),
        "the control failed: the scoreboard was rewritten after all, so this measured nothing: {result}"
    );
}

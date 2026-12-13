mod common;

use common::Fixture;

fn event(seq: u64, session: &str, kind: &str) -> String {
    format!(
        "{{\"seq\":{seq},\"ts\":\"2026-01-01T00:00:0{}Z\",\"session\":\"{session}\",\
         \"type\":\"{kind}\",\"payload\":{{\"model_id\":\"probe\",\"tokens_in\":10,\
         \"tokens_out\":2}}}}",
        seq % 10
    )
}

fn session_log(fixture: &Fixture, id: &str, lines: &[String]) {
    let dir = fixture.home().join("sessions").join(id);
    std::fs::create_dir_all(&dir).expect("a session directory");
    std::fs::write(dir.join("events.jsonl"), format!("{}\n", lines.join("\n")))
        .expect("a session log");
}

fn rig(tag: &str) -> Fixture {
    let fixture = Fixture::new(tag);
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    session_log(
        &fixture,
        "s_whole",
        &[
            event(0, "s_whole", "session_start"),
            event(1, "s_whole", "model_turn"),
        ],
    );
    session_log(
        &fixture,
        "s_torn",
        &[
            event(0, "s_torn", "session_start"),
            event(1, "s_torn", "model_turn"),
            "THIS LINE IS NOT JSON {{{".to_string(),
            event(3, "s_torn", "model_turn"),
        ],
    );
    session_log(
        &fixture,
        "s_twice",
        &[
            event(0, "s_twice", "session_start"),
            event(1, "s_twice", "model_turn"),
            event(1, "s_twice", "model_turn"),
            event(1, "s_twice", "model_turn"),
        ],
    );
    fixture
}

#[test]
fn a_line_a_report_could_not_read_is_said_and_the_command_exits_saying_so() {
    let fixture = rig("reportstorn");
    let run = fixture.cli(&["usage", "s_torn"]);
    let out = run.all();

    assert!(
        out.contains("Total turns: 2"),
        "the two readable turns were not counted, so nothing below is about a \
         tolerated row:\n{out}"
    );
    assert!(
        out.contains("could not be read"),
        "a line of the log was passed over and the figures are presented as the \
         whole of it:\n{out}"
    );
    assert_ne!(
        run.code(),
        0,
        "a report that could not read part of its source exits as though it \
         read all of it:\n{out}"
    );
}

#[test]
fn a_sequence_number_used_twice_is_counted_once_and_said() {
    let fixture = rig("reportstwice");
    let run = fixture.cli(&["usage", "s_twice"]);
    let out = run.all();

    assert!(
        out.contains("Total turns: 1"),
        "three lines carrying one sequence number were counted as three \
         turns:\n{out}"
    );
    assert!(
        out.contains("repeat a sequence number"),
        "the repeated lines were dropped and the operator was not told the log \
         holds them:\n{out}"
    );
    assert_ne!(run.code(), 0, "{out}");
}

#[test]
fn the_session_listing_says_which_logs_are_not_whole() {
    let fixture = rig("reportslisting");
    let out = fixture.cli(&["sessions", "--all"]).all();

    assert!(
        out.contains("s_torn") && out.contains("s_twice") && out.contains("s_whole"),
        "the listing did not read the sessions, so nothing below is about \
         it:\n{out}"
    );
    assert!(
        out.contains("`s_torn`'s log is not whole"),
        "a session whose log has a line nobody can read is listed with a turn \
         count and nothing else:\n{out}"
    );
    assert!(
        out.contains("`s_twice`'s log is not whole"),
        "a session whose log repeats a sequence number is listed with a turn \
         count and nothing else:\n{out}"
    );
    assert!(
        !out.contains("`s_whole`'s log is not whole"),
        "a session whose log is whole is reported as torn:\n{out}"
    );
}

#[test]
fn control_a_whole_log_is_reported_without_a_word_and_exits_zero() {
    let fixture = rig("reportswhole");
    let run = fixture.cli(&["usage", "s_whole"]);
    let out = run.all();

    assert!(out.contains("Total turns: 1"), "{out}");
    assert!(
        !out.contains("not whole"),
        "a log with nothing wrong with it is reported as torn, so the gates \
         above would fire for any log at all:\n{out}"
    );
    assert_eq!(run.code(), 0, "{out}");
}

#[test]
fn the_session_listing_says_the_same_while_a_daemon_is_answering_it() {
    let fixture = rig("reportsdaemon");
    std::fs::create_dir_all(fixture.home().join("sessions").join("s_hidden").join("events.jsonl"))
        .expect("a session whose log cannot be read");
    let daemon = fixture.start_daemon();

    let asked = resolute::cli::client::Client::connect(&fixture.home().join("resolute.sock"))
        .map_err(|why| why.to_string())
        .and_then(|client| {
            client.request(&resolute::daemon::protocol::ClientMessage::List { all: true }, |frame| match frame {
                resolute::daemon::protocol::ServerMessage::Reply { data } => Some(Ok(data.clone())),
                _ => None,
            })
        });
    assert!(
        asked.as_ref().ok().and_then(|data| data["sessions"].as_array()).is_some_and(|rows| !rows.is_empty()),
        "the daemon does not answer a listing with the sessions, so the command answers \
         from the files on disk and nothing below is about the daemon's answer: {asked:?}"
    );
    let document = fixture.cli(&["sessions", "--all", "--json"]);
    let parsed: serde_json::Value = serde_json::from_str(&document.stdout)
        .unwrap_or_else(|err| panic!("the listing is not JSON ({err}):\n{}", document.all()));
    let unreadable = parsed["unreadable"].as_array().cloned().unwrap_or_default();
    assert!(
        unreadable.iter().any(|entry| entry.as_str().is_some_and(|e| e.starts_with("s_hidden ("))),
        "the daemon's listing left out a session whose log could not be read and \
         said nothing:\n{}",
        document.all()
    );
    let torn = parsed["sessions"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["id"] == "s_torn")
        .unwrap_or_else(|| panic!("the daemon did not list the sessions:\n{}", document.all()));
    assert!(
        torn["not_whole"].is_string(),
        "the daemon's listing shows a torn log as whole: {torn}"
    );
    assert_ne!(document.code(), 0, "{}", document.all());

    let table = fixture.cli(&["sessions", "--all"]);
    let out = table.all();
    daemon.stop();
    assert!(
        out.contains("s_whole") && out.contains("s_torn"),
        "the daemon did not list the sessions, so nothing below is about it:\n{out}"
    );
    assert!(
        out.contains("`s_torn`'s log is not whole"),
        "while a daemon answers, a session whose log has a line nobody can read is \
         listed with a turn count and nothing else:\n{out}"
    );
    assert!(
        out.contains("s_hidden") && out.contains("could not be read"),
        "while a daemon answers, a session whose log could not be read is left out \
         of the listing without a word:\n{out}"
    );
    assert!(
        !out.contains("`s_whole`'s log is not whole"),
        "a session whose log is whole is reported as torn:\n{out}"
    );
    assert_ne!(
        table.code(),
        0,
        "a listing that could not read a session exits as though it read them all:\n{out}"
    );
}

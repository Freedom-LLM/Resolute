#[path = "common/reads.rs"]
mod reads;

use resolute::daemon::protocol::ClientMessage;

const CONN: &str = "crates/resolute/src/daemon/conn.rs";
const CANVAS: &str = "dashboard/src/components/Canvas.tsx";

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn read(rel: &str) -> String {
    reads::must_read(&repository_root().join(rel))
}

#[test]
fn a_page_can_ask_for_the_events_of_a_session() {
    let asked = ClientMessage::SessionEvents {
        session_id: "s_abcdef01".into(),
        from_seq: Some(7),
    };
    let wire = asked.to_json();
    assert_eq!(wire["type"], "session.events");
    assert_eq!(wire["session_id"], "s_abcdef01");
    assert_eq!(wire["from_seq"], 7);

    let parsed = ClientMessage::parse(&wire.to_string()).expect("the daemon reads it back");
    assert_eq!(
        parsed, asked,
        "the message a page sends and the message the daemon reads are not the same \
         one, so a page asking for a session's events is answered about something else"
    );

    let without = ClientMessage::parse(
        &serde_json::json!({"type": "session.events", "session_id": "s_abcdef01"}).to_string(),
    )
    .expect("a page may ask without naming where to start");
    assert_eq!(
        without,
        ClientMessage::SessionEvents {
            session_id: "s_abcdef01".into(),
            from_seq: None,
        }
    );
}

#[test]
fn the_daemon_answers_with_events_and_says_what_it_left_out() {
    let conn = read(CONN);
    let body = conn
        .split("ClientMessage::SessionEvents {")
        .nth(1)
        .and_then(|tail| tail.split_once("ClientMessage::ChronicleSteps"))
        .map(|(body, _)| body.to_string())
        .expect("the daemon answers a page asking for a session's events");
    assert!(
        body.contains("redacted_events_for_a_page(&layout, session_id, from_seq.unwrap_or(0))"),
        "the answer to a page is not the one measured below:\n{body}"
    );
    let redacted = conn
        .split("pub fn redacted_events_for_a_page(")
        .nth(1)
        .and_then(|tail| tail.split_once("\n}\n"))
        .map(|(body, _)| body.to_string())
        .expect("the page's events pass the session's redaction");
    assert!(
        redacted.contains("events_for_a_page(&layout.session_events(session), from)?"),
        "the redacted answer is not built from the reader measured below:\n{redacted}"
    );

    let dir = resolute::storage::scratch::root()
        .join(format!("events-for-a-page-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("events.jsonl");
    let event = |seq: usize| format!("{{\"seq\":{seq},\"type\":\"user_msg\"}}");
    let mut lines: Vec<String> = (0..3).map(event).collect();
    lines.insert(1, "{\"seq\": 99, torn".to_string());
    lines.insert(2, "[1, 2]".to_string());
    lines.push(String::new());
    std::fs::write(&log, lines.join("\n") + "\n").unwrap();

    let all = resolute::daemon::conn::events_for_a_page(&log, 0).unwrap();
    assert_eq!(all["events"].as_array().map(Vec::len), Some(3), "{all}");
    assert_eq!(all["older"], 0, "{all}");
    assert_eq!(
        all["unreadable"], 2,
        "lines the page cannot be shown are dropped without a count, so a damaged \
         log reads as a short one: {all}"
    );
    let later = resolute::daemon::conn::events_for_a_page(&log, 2).unwrap();
    assert_eq!(later["events"].as_array().map(Vec::len), Some(1), "{later}");

    let long: Vec<String> = (0..resolute::daemon::conn::EVENTS_REPLAYED + 5).map(event).collect();
    std::fs::write(&log, long.join("\n") + "\n").unwrap();
    let capped = resolute::daemon::conn::events_for_a_page(&log, 0).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        capped["events"].as_array().map(Vec::len),
        Some(resolute::daemon::conn::EVENTS_REPLAYED),
        "the answer carries every event a session ever wrote"
    );
    assert_eq!(capped["older"], 5, "the answer does not say how many it left out");
    assert_eq!(capped["events"][0]["seq"], 5, "the answer does not keep the newest events");
}

#[test]
fn the_page_says_what_the_replay_left_out() {
    let canvas = read(CANVAS);
    for shown in ["held.older", "held.unreadable", "{replayGaps}"] {
        assert!(
            canvas.contains(shown),
            "the page does not use `{shown}`, so a session it could only partly rebuild \
             reads as a complete one"
        );
    }
}

#[test]
fn one_handler_renders_a_session_whether_it_is_live_or_replayed() {
    let canvas = read(CANVAS);
    assert!(
        canvas.contains("function applyEvent(raw: unknown)"),
        "the page has no one place that turns an event into what is shown, so a \
         replayed session and a live one are rendered by two different readers"
    );
    assert_eq!(
        canvas.matches("applyEvent(").count(),
        3,
        "an event from the stream and an event from the rebuild do not both go \
         through the one reader"
    );
    assert_eq!(
        canvas.matches("applyMessage(message)").count(),
        2,
        "the live stream and the messages held during a rebuild do not both go \
         through the one dispatcher"
    );
    assert!(
        canvas.contains("type: 'session.events'"),
        "the page never asks what happened before it opened, so attaching to a \
         running session shows an empty transcript"
    );
}

#[test]
fn what_arrives_during_a_replay_is_shown_after_it_rather_than_before() {
    let canvas = read(CANVAS);
    assert!(
        canvas.contains("if (replaying) {") && canvas.contains("waiting.push(message)"),
        "a message that arrives while the page is rebuilding the transcript is shown \
         straight away, so it lands above the history it belongs after"
    );
    assert!(
        canvas.contains("for (const message of waiting.splice(0)) applyMessage(message)"),
        "what arrived during the rebuild is never shown at all"
    );
    let held = canvas
        .find("replaying = false")
        .expect("the page stops holding messages at some point");
    let drained = canvas
        .find("waiting.splice(0)")
        .expect("the page shows what it held");
    assert!(
        held < drained,
        "the page drains what it held before it stops holding, so a message can be \
         held after the drain and never shown"
    );
}

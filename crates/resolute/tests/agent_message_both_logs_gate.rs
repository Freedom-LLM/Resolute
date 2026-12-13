mod common;

use common::{FakeProvider, Fixture, Reply};

fn model_config(provider: &FakeProvider) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"test-key\"\n",
        provider.base_url()
    )
}

fn install_agent(fixture: &Fixture, name: &str) {
    let dir = fixture.root.join(format!("pkg-{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\n\
             persona = \"{name} validates every source before surfacing a claim.\"\n\n\
             [runtime]\nmodel = \"test/model\"\n\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n"
        ),
    )
    .unwrap();
    let installed = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(installed.ok, "agent install failed: {}", installed.all());
}

fn all_events(fixture: &Fixture) -> Vec<(String, serde_json::Value)> {
    let mut out = Vec::new();
    for entry in common::reads::absent_or_list(&fixture.home().join("sessions")) {
        if !entry.path().is_dir() {
            continue;
        }
        let id = entry.file_name().to_string_lossy().to_string();
        let text = common::reads::absent_or_read(&entry.path().join("events.jsonl"));
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            out.push((id.clone(), serde_json::from_str(line).expect("event JSON")));
        }
    }
    out
}

const FRESH: &str = "The cinnabar pricing table is ready for review.";
const OLD: &str = "The vermilion survey needs a second reader.";
const TWO_DAYS: u64 = 2 * 86_400;

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn queue_an_old_message(fixture: &Fixture, to: &str, from: &str, sent_ts: u64) {
    let dir = fixture.home().join("agents").join(to);
    std::fs::create_dir_all(&dir).unwrap();
    let line = serde_json::json!({
        "from": from,
        "to": to,
        "message_type": "question",
        "content": OLD,
        "priority": 0,
        "sent_ts": sent_ts,
    });
    std::fs::write(dir.join("message_queue.jsonl"), format!("{line}\n")).unwrap();
}

fn messages_in<'a>(
    events: &'a [(String, serde_json::Value)],
    session: &str,
) -> Vec<&'a serde_json::Value> {
    events
        .iter()
        .filter(|(id, e)| id == session && e["type"] == "agent_message")
        .map(|(_, e)| e)
        .collect()
}

#[test]
fn an_async_message_lands_in_both_logs_backdated_with_a_delivery_stamp() {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "SendMessage",
            &serde_json::json!({
                "recipient": "scout",
                "message_type": "status",
                "content": FRESH,
            })
            .to_string(),
        ),
        Reply::text("Noted, I will review both."),
        Reply::text("Sent."),
    ]);
    let fixture = Fixture::new("message-both-logs");
    fixture.write_config(&model_config(&provider));
    install_agent(&fixture, "scout");
    let activated = fixture.cli(&["agent", "activate", "scout"]);
    assert!(activated.ok, "agent activate failed: {}", activated.all());

    let sent_ts = now_secs() - TWO_DAYS;
    let backdated = resolute::events::clock::iso8601(sent_ts as i64);
    queue_an_old_message(&fixture, "scout", "auditor", sent_ts);

    let run = fixture.cli_stdin(&["run", "tell scout the table is ready"], "y\n");
    println!("{}", run.all());

    let events = all_events(&fixture);

    let woken: Vec<&(String, serde_json::Value)> = events
        .iter()
        .filter(|(_, e)| {
            e["type"] == "session_start" && e["payload"]["wake_reason"] == "agent_message"
        })
        .collect();
    assert_eq!(
        woken.len(),
        1,
        "exactly one session should have woken on an agent message: {events:#?}"
    );
    let (woken_session, start) = (woken[0].0.clone(), woken[0].1.clone());

    let (sender_session, sent) = events
        .iter()
        .find(|(id, e)| {
            id != &woken_session && e["type"] == "agent_message" && e["payload"]["content"] == FRESH
        })
        .unwrap_or_else(|| panic!("the sender's copy was not written: {events:#?}"));
    assert_ne!(sender_session, &woken_session);
    assert_eq!(sent["payload"]["delivery"], "async", "{sent}");
    assert!(
        sent["payload"].get("delivered_ts").is_none(),
        "the sender's copy claimed a delivery that had not happened yet: {sent}"
    );

    let delivered = messages_in(&events, &woken_session);
    assert_eq!(
        delivered.len(),
        2,
        "every agent_message is written to the recipient's log too, and this \
         wake delivered two. The recipient's log holds: {delivered:#?}"
    );

    let old = delivered
        .iter()
        .find(|e| e["payload"]["content"] == OLD)
        .unwrap_or_else(|| panic!("the two-day-old message was not recorded: {delivered:#?}"));

    assert_eq!(
        old["ts"], backdated,
        "the recipient's copy was stamped when it was read, not when it was sent: {old}"
    );
    assert!(
        old["ts"].as_str() < start["ts"].as_str(),
        "the event is meant to predate the session that received it: {old} vs {start}"
    );

    let delivered_ts = old["payload"]["delivered_ts"]
        .as_str()
        .unwrap_or_else(|| panic!("no delivered_ts on the recipient's copy: {old}"));
    assert!(
        delivered_ts > backdated.as_str(),
        "delivered_ts is not after the send: {delivered_ts} vs {backdated}"
    );
    assert!(
        delivered_ts >= start["ts"].as_str().unwrap_or_default(),
        "the message was delivered before the session that delivered it started: \
         {delivered_ts} vs {start}"
    );

    let seqs: Vec<i64> = delivered.iter().filter_map(|e| e["seq"].as_i64()).collect();
    assert!(
        seqs.windows(2).all(|w| w[0] < w[1]) && seqs[0] > start["seq"].as_i64().unwrap_or(0),
        "the recipient's copies are out of log order: {seqs:?}"
    );

    let fresh_copy = delivered
        .iter()
        .find(|e| e["payload"]["content"] == FRESH)
        .unwrap_or_else(|| panic!("the fresh message reached no recipient log: {delivered:#?}"));
    for field in [
        "sender",
        "recipient",
        "message_type",
        "content",
        "priority",
        "delivery",
    ] {
        assert_eq!(
            fresh_copy["payload"][field], sent["payload"][field],
            "the two logs disagree about `{field}`: {fresh_copy} vs {sent}"
        );
    }
    assert!(
        fresh_copy["payload"]["delivered_ts"].is_string(),
        "the recipient's copy of a delivered message carries no delivery stamp: {fresh_copy}"
    );

    let held = std::fs::read_to_string(
        fixture
            .home()
            .join("agents")
            .join("scout")
            .join("message_queue.jsonl"),
    )
    .unwrap_or_default();
    assert!(
        held.trim().is_empty(),
        "the queue still holds a message already written into the recipient's log: {held}"
    );
}

#[test]
fn an_undelivered_message_is_in_one_log_and_still_in_the_queue() {
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "SendMessage",
            &serde_json::json!({
                "recipient": "scout",
                "message_type": "status",
                "content": FRESH,
            })
            .to_string(),
        ),
        Reply::text("Sent."),
    ]);
    let fixture = Fixture::new("message-undelivered");
    fixture.write_config(&model_config(&provider));
    install_agent(&fixture, "scout");

    let sent_ts = now_secs() - TWO_DAYS;
    queue_an_old_message(&fixture, "scout", "auditor", sent_ts);

    let run = fixture.cli_stdin(&["run", "tell scout the table is ready"], "y\n");
    println!("{}", run.all());

    let events = all_events(&fixture);
    let messages: Vec<&serde_json::Value> = events
        .iter()
        .filter(|(_, e)| e["type"] == "agent_message")
        .map(|(_, e)| e)
        .collect();
    assert_eq!(
        messages.len(),
        1,
        "nothing was woken, so only the sender's copy may exist: {messages:#?}"
    );
    assert_eq!(messages[0]["payload"]["content"], FRESH);
    assert!(
        messages[0]["payload"].get("delivered_ts").is_none(),
        "an undelivered message was stamped as delivered: {}",
        messages[0]
    );
    assert!(
        !events.iter().any(
            |(_, e)| e["type"] == "session_start" && e["payload"].get("wake_reason").is_some()
        ),
        "a registered agent must not be woken: {events:#?}"
    );

    let held = std::fs::read_to_string(
        fixture
            .home()
            .join("agents")
            .join("scout")
            .join("message_queue.jsonl"),
    )
    .unwrap_or_default();
    assert_eq!(
        held.lines().filter(|l| !l.trim().is_empty()).count(),
        2,
        "an undelivered message was cleared from the queue: {held}"
    );
}

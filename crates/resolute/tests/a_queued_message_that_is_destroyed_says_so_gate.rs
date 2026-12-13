#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

use serde_json::{Map, Value, json};

use resolute::agents::bus::{self, Queue, QueueLimits};
use resolute::storage::Layout;
use resolute::storage::perms::Policy;

const BUS: &str = "crates/resolute/src/agents/bus.rs";
const TOOL: &str = "crates/resolute/src/tools/message.rs";
const WAKE: &str = "crates/resolute/src/agents/wake.rs";

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn read(rel: &str) -> String {
    source::strip_test_blocks(&reads::must_read(&repository_root().join(rel)))
}

struct Rig {
    layout: Layout,
    dir: std::path::PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn rig(tag: &str) -> Rig {
    let dir = resolute::storage::scratch::root().join(format!(
        "queued-message-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch home");
    let layout = Layout::at(&dir);
    Rig { layout, dir }
}

fn install(layout: &Layout, name: &str) {
    let dir = resolute::agents::identity::install_dir(layout, name).expect("an agent directory");
    std::fs::create_dir_all(&dir).expect("the agent directory");
    std::fs::write(
        dir.join(resolute::agents::identity::MANIFEST_FILE),
        format!(
            "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\npersona = \"It checks.\"\n\n\
             [runtime]\nmodel = \"test/model\"\n\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n"
        ),
    )
    .expect("the agent manifest");
}

fn args(recipient: &str, content: &str) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("recipient".into(), json!(recipient));
    m.insert("message_type".into(), json!("status"));
    m.insert("content".into(), json!(content));
    m
}

fn tight() -> QueueLimits {
    QueueLimits {
        max_message_queue: 2,
        ..QueueLimits::default()
    }
}

fn events_of(layout: &Layout, session_id: &str) -> Vec<Value> {
    let path = layout.session_events(session_id);
    let body = reads::absent_or_read(&path);
    body.lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect()
}

fn send(rig: &Rig, from_session: &str, content: &str) -> Map<String, Value> {
    resolute::tools::message::run(
        &rig.layout,
        Policy::default(),
        resolute::tools::message::OPERATOR,
        &args("scout", content),
        tight(),
        Some(from_session),
    )
    .expect("the send is accepted")
}

#[test]
fn the_session_that_sent_a_message_the_queue_then_dropped_is_told_in_its_own_log() {
    let rig = rig("dropped");
    install(&rig.layout, "scout");

    send(&rig, "s_first", "the first");
    send(&rig, "s_second", "the second");
    let displacing = send(&rig, "s_third", "the third");

    assert_eq!(
        Queue::load(&rig.layout, "scout").len(),
        2,
        "the queue did not hold at its capacity, so nothing was dropped and this gate \
         is not measuring what it claims to"
    );

    let told = events_of(&rig.layout, "s_first");
    let correction = told
        .iter()
        .find(|event| event["type"] == json!(bus::NOT_DELIVERED_EVENT))
        .unwrap_or_else(|| {
            panic!(
                "the session that sent the dropped message has no record that it was \
                 dropped, so its own log still says the message was queued and an \
                 operator reading it concludes the message arrived: {told:#?}"
            )
        });
    assert_eq!(correction["payload"]["recipient"], json!("scout"));
    assert!(
        correction["payload"]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("capacity"),
        "the record does not say why the message was not delivered: {correction:#?}"
    );

    assert!(
        displacing.contains_key("displaced"),
        "the sender that displaced somebody else's message was told it delivered \
         asynchronously and nothing else, so the only party present when the message \
         was destroyed was not told: {displacing:#?}"
    );
}

#[test]
fn the_session_that_sent_a_message_that_expired_undelivered_is_told_in_its_own_log() {
    let rig = rig("expired");
    install(&rig.layout, "scout");

    let limits = QueueLimits::default();
    let long_ago = 1u64;
    let mut queue = Queue::load(&rig.layout, "scout");
    queue.push(
        resolute::agents::comms::Message { approval: None,
            from: "auditor".to_string(),
            to: "scout".to_string(),
            message_type: resolute::agents::comms::MessageType::Status,
            content: "sent a long time ago".to_string(),
            priority: 0,
            platform_origin: false, sent_from_session: Some("s_ancient".to_string()),
        },
        long_ago,
        &limits,
    );
    queue
        .save(&rig.layout, "scout", Policy::default())
        .expect("the queue is written");

    send(&rig, "s_now", "something recent");

    let told = events_of(&rig.layout, "s_ancient");
    let correction = told
        .iter()
        .find(|event| event["type"] == json!(bus::NOT_DELIVERED_EVENT))
        .unwrap_or_else(|| {
            panic!(
                "a message that expired undelivered left no record in the log of the \
                 session that sent it: {told:#?}"
            )
        });
    assert!(
        correction["payload"]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("expired"),
        "the record does not say the message expired: {correction:#?}"
    );
}

#[test]
fn control_a_message_that_is_delivered_leaves_no_correction_behind() {
    let rig = rig("kept");
    install(&rig.layout, "scout");

    let out = send(&rig, "s_only", "the only one");
    assert_eq!(out["delivery"], json!("async"));
    assert!(
        !out.contains_key("displaced"),
        "a send that displaced nothing reported that it did: {out:#?}"
    );
    assert!(
        events_of(&rig.layout, "s_only")
            .iter()
            .all(|event| event["type"] != json!(bus::NOT_DELIVERED_EVENT)),
        "a message that is sitting in the queue was recorded as not delivered"
    );
    assert_eq!(Queue::load(&rig.layout, "scout").len(), 1);
}

#[test]
fn a_queue_line_without_a_sending_session_still_loads() {
    let rig = rig("older");
    install(&rig.layout, "scout");
    let path = bus::queue_path(&rig.layout, "scout").expect("a queue path");
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("the queue directory");
    std::fs::write(
        &path,
        "{\"from\":\"auditor\",\"to\":\"scout\",\"message_type\":\"status\",\
         \"content\":\"no sending session in this line\",\"priority\":0,\"sent_ts\":99}\n",
    )
    .expect("a queue line");

    let queue = Queue::load(&rig.layout, "scout");
    assert_eq!(
        queue.len(),
        1,
        "a queue line that names no sending session is dropped by the reader, so \
         every message waiting in a queue file that omits the field is destroyed \
         on load"
    );
    assert_eq!(queue.messages[0].message.sent_from_session, None);
}

#[test]
fn neither_place_that_queues_a_message_throws_away_what_it_learned() {
    for (rel, what) in [(TOOL, "the message tool"), (WAKE, "a completion message")] {
        let source = read(rel);
        for call in ["queue.expire(", "queue.push("] {
            let at = source
                .find(call)
                .unwrap_or_else(|| panic!("{what} does not queue through `{call}`"));
            let line_start = source[..at].rfind('\n').map(|n| n + 1).unwrap_or(0);
            let line = &source[line_start..at];
            assert!(
                line.contains('=') || line.contains("extend"),
                "{what} calls `{call}` and binds nothing, so the record of what the \
                 queue destroyed is composed and discarded in the same statement"
            );
        }
        assert!(
            source.contains("say_it_was_not_delivered("),
            "{what} never says a queued message was not delivered"
        );
    }
}

#[test]
fn a_dropped_message_reaches_the_daemon_log_as_well_as_the_senders_own() {
    let told = read(BUS);
    let at = told
        .find("pub fn say_it_was_not_delivered(")
        .expect("something says a queued message was not delivered");
    let body = &told[at..(at + 1600).min(told.len())];
    assert!(
        body.contains("crate::daemon::log::note(layout,"),
        "a destroyed message is not written where an operator with no session id can \
         find it:\n{body}"
    );
    assert!(
        body.contains("sent_from_session"),
        "the correction is not aimed at the session that sent the message:\n{body}"
    );
    assert!(
        body.contains("still says the message was queued"),
        "when the sending session cannot be told, nothing says so, and the failure to \
         correct the record is itself unrecorded:\n{body}"
    );
}
